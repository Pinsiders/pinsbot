//! The whole flow, per mention:
//! mention (X's Filtered Stream with a catch-up search, or the Activity API stream with a
//! poll of the mentions timeline) -> trade or not -> claim -> parse -> resolve -> execute
//! (the author's own PopDEX account) -> reply (X API, never mentioning anyone). X is the only
//! source and the only destination. Reposts, quote posts and edited versions are never traded. Anything that is not a trade gets no reply, and X accounts nobody linked on
//! the site are ignored.
//!
//! Built for speed:
//! - Every ready user's venue is already warm (`accounts.rs`): reaching it is one lookup.
//! - Two queues over all posts and all people (`lanes.rs`): trades first, earliest post
//!   first, taken by [`WORKERS`] workers as fast as they free up; then replies, by one worker
//!   of their own, helped by the trade workers only while no trade waits. A trade never waits
//!   for a reply. One person's commands never run at the same time, so `long` then `close`
//!   never swap.
//! - The command is read from the post X delivered. The post is read again by id
//!   (`GET /2/tweets/:id`) only when that text is not a complete command and may have been
//!   cut short (a long post delivered without its note text).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::oneshot;
use tracing::Instrument;

use crate::accounts::Accounts;
use crate::command::{Action, Parsed, parse};
use crate::lanes::{Lanes, Queues};
use crate::maker::{self, ACCOUNT_RETRY_MS, End, MARGIN_ROOM, MAX_PARALLEL, Makers, Run, Siblings, Step, quote_fits};
use crate::markets::Market;
use crate::mentions::{MentionRef, snowflake_ms};
use crate::onboarding::Onboarding;
use crate::reply::Replier;
use crate::resolve::{Resolver, Size, sizing};
use crate::signals::{Push, Signals};
use crate::stages::Stages;
use crate::state::ClaimLog;
use crate::venues::{Fill, LimitState, Placed, Pnl, Resting};
use crate::watch::{RETRY_MS, Watch, Watched, backup_interval_ms, distance, reached};
use crate::xapi::{Since, XApi, XError};

/// Pages of 100 read per poll at most.
const MAX_PAGES: usize = 5;
/// Longest wait for reading a post by id when it is needed.
const READ_WAIT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Default, Serialize)]
pub struct Health {
    pub last_poll_ms: i64,
    pub last_error: Option<String>,
    pub stream_connected: bool,
    pub handled: u64,
    /// Time from a mention reaching this process to its reply being sent, last one.
    pub last_handle_ms: Option<u64>,
}

/// Workers shared by the two queues, trades before replies (`lanes.rs`); one more only ever
/// replies. A trade mostly waits on the network (about 0.3 s a PopDEX call), so this many
/// run at once on a few threads; PopDEX's budget per IP (about 1,200 weight a minute, 10 to
/// 12 a trade) is the real ceiling, and a trade waits for it rather than failing.
pub const WORKERS: usize = 32;

/// Who waits for a mention's outcome (the backstop poll and the tests): its reply text when
/// it was claimed, None when it was skipped.
type Done = Option<oneshot::Sender<Option<String>>>;

/// A mention waiting for a trade worker.
pub struct TradeJob {
    m: MentionRef,
    done: Done,
    queued: Instant,
}

/// An executed mention waiting for its reply.
pub struct ReplyJob {
    m: MentionRef,
    text: String,
    exclude: Vec<String>,
    queued: Instant,
    executed: Instant,
    waited: Duration,
    checks: Duration,
    execute: Duration,
    fast: bool,
    done: Done,
}

/// What the trade step did with a mention.
enum Traded {
    /// Not handled (not claimed).
    Skipped,
    /// Claimed, with nothing to answer.
    Silent,
    /// Executed (or refused with a reason): the reply to send, and a limit order left on the
    /// book for the watcher.
    Done { text: String, exclude: Vec<String>, checks: Duration, execute: Duration, fast: bool, watch: Option<Box<Watched>> },
}

/// What the trade step did: the reply, a limit order left on the book, and market making
/// started.
pub struct Executed {
    pub text: String,
    /// (the order, its market, the venue's label)
    pub resting: Option<(Resting, String, &'static str)>,
    /// Market making legs to hand to their service (`maker.rs`), without their post yet.
    pub maker: Vec<Run>,
}

impl From<String> for Executed {
    fn from(text: String) -> Self {
        Self { text, resting: None, maker: Vec::new() }
    }
}

enum Work {
    Trade(String, TradeJob),
    Reply(String, ReplyJob),
}

/// Frees an author in a queue when dropped, even when the work panicked (a panic would
/// otherwise leave them busy, and every later post of theirs unhandled), and wakes the
/// workers for what waited behind them.
struct Release<'a> {
    app: &'a App,
    author: String,
    trade: bool,
}

/// Marks a market making check as over when dropped, even when it panicked.
struct Checked<'a> {
    makers: &'a Makers,
    author: String,
}

impl Drop for Checked<'_> {
    fn drop(&mut self) {
        self.makers.done(&self.author);
    }
}

impl Drop for Release<'_> {
    fn drop(&mut self) {
        {
            let mut q = self.app.queues();
            if self.trade {
                q.trade_done(&self.author);
            } else {
                q.reply_done(&self.author);
            }
        }
        self.app.lanes.work.notify_one();
        self.app.lanes.reply.notify_one();
    }
}

pub struct App {
    pub bot_handle: String,
    /// The bot's numeric X id: whose mentions are read, and whose own posts are never
    /// commands.
    pub bot_user_id: String,
    pub max_age_secs: i64,
    /// The share of a position's value its fees take (the Builder fee plus PopDEX's taker
    /// fee), kept free when a size is fitted to the balance.
    pub fee_room: f64,
    pub x: Arc<XApi>,
    pub resolver: Resolver,
    /// Each ready user's own venues, by X user id.
    pub accounts: Arc<Accounts>,
    pub onboarding: Arc<Onboarding>,
    pub replier: Replier,
    pub claims: Mutex<ClaimLog>,
    pub health: Mutex<Health>,
    /// Where the next poll starts: a time on start, then the newest mention id seen.
    pub since: Mutex<Since>,
    /// After a 429 the poll waits until X's reset time (ms since the epoch).
    pub resume_at_ms: Mutex<i64>,
    /// The trade queue and the reply queue, over all posts and all people.
    pub lanes: Lanes<TradeJob, ReplyJob>,
    /// The limit orders on the book that the watcher follows (`watch.rs`).
    pub watch: Watch,
    /// The market making runs (`maker.rs`).
    pub makers: Makers,
    /// Live prices for market making, pushed over WebSockets (`signals.rs`).
    pub signals: Arc<Signals>,
    /// Orders and fills of the market making wallets, pushed by PopDEX.
    pub mm_push: Arc<Push>,
}

pub(crate) fn qty_words(q: f64) -> String {
    let s = format!("{:.6}", q.abs());
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// `v` with `decimals` places and thousands separators: 1,552.10
pub(crate) fn with_commas(v: f64, decimals: usize) -> String {
    let fixed = format!("{:.*}", decimals, v.abs());
    let (whole, frac) = fixed.split_once('.').map_or((fixed.as_str(), None), |(w, f)| (w, Some(f)));
    let mut out = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    if v < 0.0 { format!("-{out}") } else { out }
}

/// A price as traders read it: 50,583.00, 61.84, 0.01235 (four significant digits under 1).
pub(crate) fn price_words(px: f64) -> String {
    if px >= 1.0 || px <= 0.0 {
        with_commas(px, 2)
    } else {
        let places = (3 - px.log10().floor() as i32).max(2) as usize;
        let s = format!("{px:.places$}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// +$3.64, -$1.20, and under a cent up to four places (-$0.003), so a small loss never reads
/// as nothing
pub(crate) fn signed_usd(v: f64) -> String {
    let sign = if v < 0.0 { "-" } else { "+" };
    if v == 0.0 {
        "$0.00".into()
    } else if v.abs() >= 0.01 {
        format!("{sign}${}", with_commas(v.abs(), 2))
    } else {
        format!("{sign}${}", format!("{:.4}", v.abs()).trim_end_matches('0'))
    }
}

/// 5.83 s, 1 min 05 s, 2 h 13 min, 1 d 4 h: a limit can take long to fill
pub(crate) fn duration_words(ms: i64) -> String {
    let ms = ms.max(0);
    if ms < 60_000 {
        format!("{:.2} s", ms as f64 / 1000.0)
    } else if ms < 3_600_000 {
        format!("{} min {:02} s", ms / 60_000, ms % 60_000 / 1000)
    } else if ms < 86_400_000 {
        format!("{} h {} min", ms / 3_600_000, ms % 3_600_000 / 60_000)
    } else {
        format!("{} d {} h", ms / 86_400_000, ms % 86_400_000 / 3_600_000)
    }
}

/// 📈 PnL: +$3.64 · ROE +7.28%
fn pnl_line(p: &Pnl) -> String {
    let trend = if p.usd < 0.0 { "📉" } else { "📈" };
    let mut line = format!("\n{trend} PnL: {}", signed_usd(p.usd));
    if let Some(roe) = p.roe_pct {
        // two places under 10%, so a small move never reads as 0.0%
        let places = if roe.abs() < 10.0 { 2 } else { 1 };
        line.push_str(&format!(" · ROE {}{roe:.places$}%", if roe < 0.0 { "" } else { "+" }));
    }
    line
}

/// The first letter in capitals, for a line of its own.
fn sentence(s: &str) -> String {
    let mut c = s.trim().trim_end_matches('.').chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The timing line: from the post to the fill (the venue's time), never to the reply.
fn timing_line(f: &Fill, posted_ms: Option<i64>, venue: &str) -> String {
    match (f.confirmed, f.filled_at_ms.zip(posted_ms)) {
        (true, Some((filled, posted))) => format!("\n⚡ Post to fill: {}", duration_words(filled - posted)),
        (true, None) => String::new(),
        (false, _) => format!("\n⏳ Sent; {} has not confirmed it yet", venue.trim_end_matches(" paper")),
    }
}

/// The reply to an opened position, one line for each thing.
fn opened_reply(f: &Fill, venue: &str, name: &str, usd: f64, leverage: u32, notes: &[String], posted_ms: Option<i64>) -> String {
    let (dot, side, verb) = if f.qty > 0.0 { ("🟢", "Long", "Bought") } else { ("🔴", "Short", "Sold") };
    let approx = if f.confirmed { "" } else { "~" };
    let mut r =
        format!("{dot} {side} {name} · {leverage}x\n💵 Size: ${}\n🎯 {verb} {} {name} at {approx}{}", with_commas(usd, 2), qty_words(f.qty), price_words(f.px));
    for n in notes {
        r.push_str(&format!("\n📝 {n}"));
    }
    r.push_str(&timing_line(f, posted_ms, venue));
    r.push_str(&format!("\n🏦 {venue}"));
    r
}

/// The reply to a closed position, with its PnL.
fn closed_reply(f: &Fill, venue: &str, name: &str, posted_ms: Option<i64>) -> String {
    let (was, verb) = if f.qty < 0.0 { ("long", "Sold") } else { ("short", "Bought") };
    let approx = if f.confirmed { "" } else { "~" };
    let mut r = format!("✅ Closed {name} {was}\n🎯 {verb} {} {name} at {approx}{}", qty_words(f.qty), price_words(f.px));
    if let Some(p) = &f.pnl {
        r.push_str(&pnl_line(p));
    }
    r.push_str(&timing_line(f, posted_ms, venue));
    r.push_str(&format!("\n🏦 {venue}"));
    r
}

/// The reply to a limit order put on the book: what waits, and that a reply follows its fill.
fn limit_placed_reply(r: &Resting, venue: &str, name: &str, usd: Option<f64>, notes: &[String], posted_ms: Option<i64>) -> String {
    let buy = r.qty > 0.0;
    let verb = if buy { "Buy" } else { "Sell" };
    let order = format!("🎯 {verb} {} {name} at {}", qty_words(r.qty), price_words(r.price));
    let mut out = if r.closing {
        format!("📌 Limit close: {name} {}\n{order}", if buy { "short" } else { "long" })
    } else {
        let size = usd.unwrap_or(r.qty.abs() * r.price);
        format!("📌 Limit {} {name} · {}x\n💵 Size: ${}\n{order}", if buy { "long" } else { "short" }, r.leverage.unwrap_or(1), with_commas(size, 2))
    };
    for n in notes {
        out.push_str(&format!("\n📝 {n}"));
    }
    out.push_str("\n⏳ On the book; a reply follows here when it fills");
    if let Some(posted) = posted_ms {
        out.push_str(&format!("\n⚡ Post to order: {}", duration_words(r.placed_at_ms - posted)));
    }
    out.push_str(&format!("\n🏦 {venue}"));
    out
}

/// The watcher's reply when a limit order filled.
fn limit_filled_reply(w: &Watched, f: &Fill) -> String {
    let name = &w.market;
    let buy = f.qty > 0.0;
    let head = if w.resting.closing {
        format!("✅ Limit filled: closed {name} {}", if buy { "short" } else { "long" })
    } else {
        format!("✅ Limit filled: {} {name} · {}x", if buy { "Long" } else { "Short" }, w.resting.leverage.unwrap_or(1))
    };
    let mut out = format!("{head}\n🎯 {} {} {name} at {}", if buy { "Bought" } else { "Sold" }, qty_words(f.qty), price_words(f.px));
    if let Some(p) = &f.pnl {
        out.push_str(&pnl_line(p));
    }
    if let (Some(at), Some(posted)) = (f.filled_at_ms, w.posted_ms) {
        out.push_str(&format!("\n⏱ Post to fill: {}", duration_words(at - posted)));
    }
    out.push_str(&format!("\n🏦 {}", w.venue));
    out
}

/// The watcher's reply when a limit order ended without filling in full.
fn limit_ended_reply(w: &Watched, reason: &str, filled: Option<&Fill>) -> String {
    let r = &w.resting;
    let what = if r.closing {
        "close"
    } else if r.qty > 0.0 {
        "long"
    } else {
        "short"
    };
    let mut out = format!("⚪ Limit ended: {what} {} at {}\n📝 {} cancelled it ({reason})", w.market, price_words(r.price), w.venue);
    if let Some(f) = filled {
        let verb = if f.qty > 0.0 { "Bought" } else { "Sold" };
        out.push_str(&format!("\n🎯 {verb} {} of {} {} at {} before that", qty_words(f.qty), qty_words(r.qty), w.market, price_words(f.px)));
    }
    out.push_str(&format!("\n🏦 {}", w.venue));
    out
}

/// The reply to `cancel <market>`.
fn cancelled_reply(name: &str, venue: &str) -> String {
    format!("🗑 Cancelled your open {name} orders\n🏦 {venue}")
}

/// The reply when nothing was executed: the reason, and how to write it when that helps.
fn not_executed(why: &str, example: Option<&str>) -> String {
    let mut r = format!("⛔ Not executed\n📝 {}", sentence(why));
    if let Some(e) = example {
        r.push_str(&format!("\n💡 Try: {e}"));
    }
    r
}

impl App {
    fn now_secs() -> i64 {
        bot_popdex::ws::now_ms() / 1000
    }

    /// The queues; still usable after a panic elsewhere (the data stays consistent: every
    /// change to it is a single call).
    fn queues(&self) -> MutexGuard<'_, Queues<TradeJob, ReplyJob>> {
        self.lanes.queues.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues `m` for a trade worker, by the time it was posted, and returns at once. The
    /// receiver yields the reply text once the reply is sent when the mention was claimed,
    /// None when it was skipped. Authors nobody linked are not queued.
    pub fn dispatch(self: &Arc<Self>, m: MentionRef) -> oneshot::Receiver<Option<String>> {
        let (done, rx) = oneshot::channel();
        if !self.onboarding.allowed(&m.author_id) || (!self.accounts.has_venue(&m.author_id) && self.accounts.users.by_x(&m.author_id).is_none()) {
            let _ = done.send(None);
            return rx;
        }
        self.start_workers();
        let posted = snowflake_ms(&m.id).or(m.created_secs.map(|s| s * 1000)).unwrap_or_else(bot_popdex::ws::now_ms);
        let author = m.author_id.clone();
        self.queues().push_trade(posted, &author, TradeJob { m, done: Some(done), queued: Instant::now() });
        self.lanes.work.notify_one();
        rx
    }

    /// The workers, once: [`WORKERS`] shared by the two queues, one for replies only, and the
    /// limit watcher. Start-up calls it too, so orders kept from before a restart are followed.
    pub fn start_workers(self: &Arc<Self>) {
        let app = self.clone();
        self.lanes.started.call_once(move || {
            for _ in 0..WORKERS {
                tokio::spawn(app.clone().worker());
            }
            tokio::spawn(app.clone().reply_worker());
            tokio::spawn(app.clone().watcher());
            tokio::spawn(app.maker_service());
        });
    }

    /// The market making service (`maker.rs`): each tick, the legs due for a check (at their
    /// time, or at once when their fair price moved), each in a task of its own (at most
    /// [`MAX_PARALLEL`] at once). It never takes a trade worker; its replies go to the reply
    /// queue.
    async fn maker_service(self: Arc<Self>) {
        // runs kept from before: their fills come pushed again
        for author in self.makers.users() {
            if let Ok(v) = self.accounts.pick(&author, None, bot_popdex::ws::now_ms())
                && let Some(w) = v.account_address()
            {
                self.mm_push.track(&w);
            }
        }
        // and they gain the markets they lack, once PopDEX's markets are loaded
        let app = self.clone();
        tokio::spawn(async move {
            for _ in 0..60 {
                if app.complete_runs().await {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        });
        let mut tick = tokio::time::interval(self.makers.settings.tick);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            if self.makers.is_empty() {
                continue;
            }
            for key in self.makers.due(bot_popdex::ws::now_ms(), MAX_PARALLEL, &self.signals) {
                let app = self.clone();
                tokio::spawn(async move { app.maker_check(key).await });
            }
        }
    }

    /// Runs kept from before that lack some of `BOT_MAKER_MARKETS` (a run started when it
    /// quoted one market) gain a leg in each, without stopping: the legs they have go on as
    /// they are, and the new ones start now, under the same post. True when none lacks one
    /// any more, or none can gain one (market making off).
    pub async fn complete_runs(&self) -> bool {
        let s = &self.makers.settings;
        if !s.on {
            return true;
        }
        let mut done = true;
        for author in self.makers.users() {
            let legs = self.makers.legs(&author);
            let Some(first) = legs.first().cloned() else { continue };
            let missing: Vec<&String> = s.markets.iter().filter(|m| !legs.iter().any(|l| &l.market == *m)).collect();
            if missing.is_empty() {
                continue;
            }
            let now = bot_popdex::ws::now_ms();
            let Ok(venue) = self.accounts.pick(&author, None, now) else { continue };
            let balance = match venue.available_usd().await {
                Ok(b) => b,
                Err(e) => {
                    tracing::info!("market making of {author}: markets not added yet ({e})");
                    done = false;
                    continue;
                }
            };
            for m in missing {
                let market = Market::new(m);
                let sp = match venue.spec(&market) {
                    Ok(sp) => sp,
                    Err(e) => {
                        tracing::info!("market making of {author}: {m} not added yet ({e})");
                        done = false;
                        continue;
                    }
                };
                let lev = s.leverage.min(sp.max_leverage).max(1);
                let quote = s.quote_usd.max(sp.min_notional).min(quote_fits(balance / s.markets.len() as f64, lev));
                if quote < sp.min_notional {
                    tracing::info!("market making of {author}: the balance does not carry {m} too");
                    continue;
                }
                let got = async {
                    let held = venue.position_qty(&market).await?;
                    let lev = venue.set_leverage(&market, lev).await?;
                    Ok::<(f64, u32), String>((held, lev))
                }
                .await;
                let (held, lev) = match got {
                    Ok(x) => x,
                    Err(e) => {
                        tracing::warn!("market making of {author}: {m} not added yet ({e})");
                        done = false;
                        continue;
                    }
                };
                let mut run = Run::new(&author, market.name(), venue.label(), lev, now, balance, quote, held);
                run.min_quote = sp.min_notional;
                run.cap_usd = quote_fits(balance / s.markets.len() as f64, lev);
                run.post_id = first.post_id.clone();
                run.exclude = first.exclude.clone();
                tracing::info!("market making of {author}: {m} added to the run kept from before, at {lev}x, ${quote} quotes");
                self.makers.put(run);
            }
        }
        done
    }

    /// One check of a leg, in its turn: it goes on, or the whole run ends with a reply under
    /// the post that started it.
    async fn maker_check(&self, key: String) {
        let _done = Checked { makers: &self.makers, author: key.clone() };
        let turn = self.makers.turn(&key);
        let in_turn = turn.lock().await;
        // stopped meanwhile
        let Some(mut run) = self.makers.get(&key) else { return };
        let author = run.author_id.clone();
        let now = bot_popdex::ws::now_ms();
        let venue = match self.accounts.pick(&author, None, now) {
            Ok(v) => v,
            // kept, never dropped: its quotes are still on the book and only this account can
            // take them off. Looked at again in a minute (an account still loading after a
            // restart, an approval renewed in the app)
            Err(e) => {
                if run.errors == 0 {
                    tracing::warn!("market making of {author} on {}: the account cannot be used now ({e}); kept, tried again in a minute", run.market);
                }
                run.errors = run.errors.saturating_add(1);
                run.last_error = Some(e);
                run.next_check_ms = now + ACCOUNT_RETRY_MS;
                self.makers.put(run);
                return;
            }
        };
        // the rest of the run, for a refusal to measure the balance by: one leg refused while the
        // others hold the margin is not a spent balance
        let legs = self.makers.legs(&author);
        let sib = Siblings { legs: legs.len(), margin_usd: legs.iter().filter(|l| l.key() != key).map(Run::margin_usd).sum() };
        match maker::step(&mut run, venue.as_ref(), now, &self.makers.settings, &self.signals, &self.mm_push, sib).await {
            Step::Continue => self.makers.put(run),
            Step::End(why) => {
                tracing::info!("market making of {author} ended on {}: {why:?}", run.market);
                // kept as it is now and its turn let go: the run is ended in one place for the
                // user, which takes every leg in its own turn (this one too). Two legs that end
                // at once then give one reply, not one each with half the figures
                self.makers.put(run);
                drop(in_turn);
                if let Some((post, exclude, text)) = self.end_run(&author, &why, venue.as_ref()).await {
                    self.queue_reply_to(&post, &author, &exclude, text);
                }
            }
        }
    }

    /// Ends all of `author`'s legs, each in its turn, one end at a time per user: a second end
    /// that comes meanwhile (another leg spent, a `make stop`) finds nothing left and says
    /// nothing. Returns (post, excluded, reply), or None when nothing ran.
    async fn end_run(&self, author: &str, why: &End, venue: &dyn crate::venues::Venue) -> Option<(String, Vec<String>, String)> {
        let ending = self.makers.ending(author);
        let _one_end = ending.lock().await;
        let mut legs = Vec::new();
        let mut closed = Vec::new();
        for leg in self.makers.legs(author) {
            let k = leg.key();
            let turn = self.makers.turn(&k);
            let _turn = turn.lock().await;
            let Some(mut run) = self.makers.get(&k) else { continue };
            closed.push(maker::finish(&mut run, venue).await);
            self.makers.remove(&k);
            legs.push(run);
        }
        let first = legs.first()?.clone();
        if let Some(w) = venue.account_address() {
            self.mm_push.untrack(&w);
        }
        Some((first.post_id.clone(), first.exclude.clone(), maker::ended_reply(&legs, why, &closed, bot_popdex::ws::now_ms())))
    }

    /// Ends `author`'s market making as their own `make stop` would: every leg's quotes
    /// cancelled, what each holds closed, and the reply under the post that started it. For the
    /// admin endpoint, when the user cannot post (the owner's call on 2026-12-09). Returns the
    /// reply, or None when nothing runs.
    pub async fn stop_run(&self, author: &str) -> Result<Option<String>, String> {
        let venue = self.accounts.pick(author, None, bot_popdex::ws::now_ms())?;
        let Some((post, exclude, text)) = self.end_run(author, &End::User, venue.as_ref()).await else { return Ok(None) };
        self.queue_reply_to(&post, author, &exclude, text.clone());
        Ok(Some(text))
    }

    /// Before a trade of `author`'s own in one of their run's markets: that leg's quotes are
    /// pulled and it places none for a while, so their order never meets them; then it goes on,
    /// with what the account holds apart from it read again. It never stops for this.
    /// A limit of the user's own filled in one of their run's markets, after the pause its
    /// placing gave: that leg reads the position again before its next quote, so it counts the
    /// fill as theirs. A close's fill may have taken the leg's part (a close limit takes the
    /// position as it was when placed): then the leg keeps no more than the position holds on
    /// its side.
    async fn maker_note_fill(&self, author: &str, market: &str, closing: bool) {
        let key = maker::key(author, market);
        if self.makers.get(&key).is_none() {
            return;
        }
        let turn = self.makers.turn(&key);
        let _turn = turn.lock().await;
        let Some(mut run) = self.makers.get(&key) else { return };
        run.rebase = true;
        run.held_unsure |= closing;
        self.makers.put(run);
    }

    /// `closes`: their trade is a close, which takes the whole position, the leg's part with it.
    async fn maker_yield(&self, author: &str, market: &str, closes: bool) {
        let key = maker::key(author, market);
        if self.makers.get(&key).is_none() {
            return;
        }
        let turn = self.makers.turn(&key);
        let _turn = turn.lock().await;
        let Some(mut run) = self.makers.get(&key) else { return };
        let Ok(venue) = self.accounts.pick(author, None, bot_popdex::ws::now_ms()) else { return };
        let ids: Vec<u128> = run.quotes.iter().map(|q| q.id).collect();
        if !ids.is_empty() {
            match venue.maker_orders(&Market::new(market), &ids, &[]).await {
                Ok(_) => run.leaving.append(&mut run.quotes),
                Err(e) => tracing::warn!("market making of {author} on {market}: quotes not pulled before their own trade: {e}"),
            }
        }
        let now = bot_popdex::ws::now_ms();
        run.yield_until_ms = now + self.makers.settings.yield_ms;
        run.next_check_ms = run.yield_until_ms;
        run.rebase = true;
        run.user_closed |= closes;
        tracing::info!("market making of {author} on {market}: quotes pulled for their own trade there; it goes on after");
        self.makers.put(run);
    }

    /// `make start` and `make stop`: no market and no leverage after them; a run quotes every
    /// market of `BOT_MAKER_MARKETS` at `BOT_MAKER_LEVERAGE`.
    async fn make_command(&self, author_id: &str, p: Parsed, t: &mut Stages) -> Executed {
        if let Some(problem) = p.problems.first() {
            return not_executed(&format!("I found {problem}"), Some("make start")).into();
        }
        let s = &self.makers.settings;
        // a run kept from before can always be stopped
        if !s.on && p.action == Some(Action::MakeStart) {
            return not_executed("market making is not switched on yet", None).into();
        }
        let now = bot_popdex::ws::now_ms();
        let venue = match self.accounts.pick(author_id, p.exchange, now) {
            Ok(v) => v,
            Err(why) => return not_executed(&why, None).into(),
        };
        if p.action == Some(Action::MakeStop) {
            let Some((_, _, text)) = self.end_run(author_id, &End::User, venue.as_ref()).await else {
                return not_executed("market making is not running", Some("make start")).into();
            };
            t.mark("market making stopped");
            return text.into();
        }
        if !self.makers.legs(author_id).is_empty() {
            return not_executed("market making already runs; make stop ends it first", None).into();
        }
        // the markets PopDEX lists now, each with its spec
        let listed: Vec<(Market, crate::venues::Spec)> =
            s.markets.iter().filter_map(|m| venue.spec(&Market::new(m)).ok().map(|sp| (Market::new(m), sp))).collect();
        if listed.is_empty() {
            return not_executed("none of the market making markets is listed right now", None).into();
        }
        let balance = match venue.available_usd().await {
            Ok(b) => b,
            Err(e) => return not_executed(&format!("could not read your account ({e})"), None).into(),
        };
        t.mark("balance read");
        // as many markets as the balance carries a quote in, in the order set
        let lev_of = |sp: &crate::venues::Spec| s.leverage.min(sp.max_leverage).max(1);
        let mut n = listed.len();
        let per_leg = |n: usize, sp: &crate::venues::Spec| s.quote_usd.max(sp.min_notional).min(quote_fits(balance / n as f64, lev_of(sp)));
        while n > 1 && listed[..n].iter().any(|(_, sp)| per_leg(n, sp) < sp.min_notional) {
            n -= 1;
        }
        let (first_market, first_spec) = &listed[0];
        if per_leg(n, first_spec) < first_spec.min_notional {
            let need = first_spec.min_notional * MARGIN_ROOM / f64::from(lev_of(first_spec));
            return not_executed(
                &format!(
                    "market making at {}x needs ${} available for ${} quotes on {}",
                    lev_of(first_spec),
                    with_commas(need, 2),
                    with_commas(first_spec.min_notional, 2),
                    maker::market_name(first_market.name())
                ),
                None,
            )
            .into();
        }
        let chosen = &listed[..n];
        // each market's position read and leverage set, all at once
        let mut set = tokio::task::JoinSet::new();
        for (i, (m, sp)) in chosen.iter().enumerate() {
            let (venue, m, lev) = (venue.clone(), m.clone(), lev_of(sp));
            set.spawn(async move {
                let got = async {
                    let held = venue.position_qty(&m).await?;
                    let lev = venue.set_leverage(&m, lev).await?;
                    Ok::<(f64, u32), String>((held, lev))
                }
                .await;
                (i, got)
            });
        }
        let mut reads: Vec<Result<(f64, u32), String>> = vec![Err("not read".into()); chosen.len()];
        while let Some(joined) = set.join_next().await {
            if let Ok((i, got)) = joined {
                reads[i] = got;
            }
        }
        t.mark("positions read and leverage set");
        let mut legs = Vec::new();
        let mut notes = Vec::new();
        for ((m, sp), got) in chosen.iter().zip(reads) {
            let (held, lev) = match got {
                Ok(x) => x,
                Err(e) => {
                    tracing::warn!("market making of {author_id}: {} left out: {e}", m.name());
                    notes.push(format!("{} left out for now: {e}", maker::market_name(m.name())));
                    continue;
                }
            };
            if lev != lev_of(sp) {
                notes.push(format!("{}: kept {lev}x, you hold an open position", maker::market_name(m.name())));
            }
            let mut run = Run::new(author_id, m.name(), venue.label(), lev, now, balance, per_leg(n, sp), held);
            run.min_quote = sp.min_notional;
            run.cap_usd = quote_fits(balance / n as f64, lev);
            legs.push(run);
        }
        if legs.is_empty() {
            return refused(author_id, notes.first().map_or("PopDEX refused", String::as_str)).into();
        }
        if n < listed.len() {
            notes.push(format!("Your balance carries {n} of the {} markets", listed.len()));
        }
        if let Some(w) = venue.account_address() {
            self.mm_push.track(&w);
        }
        Executed { text: maker::started_reply(&legs, &notes, s), resting: None, maker: legs }
    }

    /// The limit watcher (`watch.rs`): each tick, the orders the price reached or whose timer
    /// ran out, one account per tick through background reads; the news goes to the reply
    /// queue. It never takes a trade worker.
    async fn watcher(self: Arc<Self>) {
        let mut tick = tokio::time::interval(self.watch.tick());
        // after a slow check, the next tick waits its turn: no burst of checks to catch up
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            if self.watch.is_empty() {
                continue;
            }
            let now = bot_popdex::ws::now_ms();
            for w in self.watch.expire(now) {
                tracing::info!("limit order {} of {} followed for 7 days: left on {}", w.resting.order_id, w.author_id, w.venue);
            }
            let due: Vec<Watched> = self
                .watch
                .all()
                .into_iter()
                .filter(|w| {
                    let price = self.accounts.pick(&w.author_id, None, now).ok().and_then(|v| v.price(&Market::new(&w.market)));
                    w.due(now, price)
                })
                .collect();
            // one account per tick: the one checked longest ago
            let Some(author) = due.iter().min_by_key(|w| w.checked_ms).map(|w| w.author_id.clone()) else { continue };
            let mine: Vec<Watched> = due.into_iter().filter(|w| w.author_id == author).collect();
            self.check_limits(&author, mine, now).await;
        }
    }

    /// One account's due orders: the open list once, then how each one that left it ended.
    async fn check_limits(&self, author: &str, orders: Vec<Watched>, now: i64) {
        let venue = match self.accounts.pick(author, None, now) {
            Ok(v) => v,
            Err(e) => {
                for w in &orders {
                    self.watch.remove(w.resting.order_id);
                }
                tracing::warn!("stopped following {} limit order(s) of {author}: {e}", orders.len());
                return;
            }
        };
        let open = match venue.open_order_ids().await {
            Ok(ids) => ids,
            Err(e) => {
                // the budget was hot or the read failed: try again a little later
                for w in &orders {
                    self.watch.checked(w.resting.order_id, now, now + RETRY_MS, false);
                }
                tracing::debug!("limit check for {author} put off: {e}");
                return;
            }
        };
        for w in orders {
            let id = w.resting.order_id;
            let market = Market::new(&w.market);
            let price = venue.price(&market);
            let at_limit = price.is_some_and(|(bid, ask)| reached(&w.resting, bid, ask));
            if open.contains(&id) {
                let away = price.map_or(0.0, |(bid, ask)| distance(&w.resting, bid, ask));
                self.watch.checked(id, now, now + backup_interval_ms(away), at_limit);
                continue;
            }
            match venue.limit_outcome(&market, &w.resting).await {
                Ok(LimitState::Filled(f)) => {
                    // a fill is always told, even if a cancel came in meanwhile
                    self.watch.take(id);
                    tracing::info!("limit order {id} of {author} filled: {} at {}", f.qty, f.px);
                    self.maker_note_fill(author, &w.market, w.resting.closing).await;
                    self.queue_reply(&w, limit_filled_reply(&w, &f));
                }
                Ok(LimitState::Cancelled { reason, filled }) => {
                    tracing::info!("limit order {id} of {author} ended: {reason}");
                    if filled.is_some() {
                        self.maker_note_fill(author, &w.market, w.resting.closing).await;
                    }
                    // not when the user's own `cancel` let it go meanwhile: they have their reply
                    if self.watch.take(id).is_some() {
                        self.queue_reply(&w, limit_ended_reply(&w, &reason, filled.as_ref()));
                    }
                }
                Ok(LimitState::Open) | Err(_) => self.watch.checked(id, now, now + RETRY_MS, at_limit),
            }
        }
    }

    /// Puts a watcher's reply on the reply queue, under the post that placed the order.
    fn queue_reply(&self, w: &Watched, text: String) {
        self.queue_reply_to(&w.post_id, &w.author_id, &w.exclude, text);
    }

    /// Puts a reply of a service (the watcher, market making) on the reply queue, under
    /// `post_id`.
    fn queue_reply_to(&self, post_id: &str, author_id: &str, exclude: &[String], text: String) {
        let m = MentionRef { id: post_id.to_string(), author_id: author_id.to_string(), ..Default::default() };
        let now = Instant::now();
        let r = ReplyJob {
            m,
            text,
            exclude: exclude.to_vec(),
            queued: now,
            executed: now,
            waited: Duration::ZERO,
            checks: Duration::ZERO,
            execute: Duration::ZERO,
            fast: true,
            done: None,
        };
        self.queues().push_reply(author_id, r);
        self.lanes.reply.notify_one();
        self.lanes.work.notify_one();
    }

    /// A shared worker: the earliest-posted trade it may run, else a reply, else it waits.
    /// After each reply it looks at the trades again first. Each job runs as its own task,
    /// so a panic in one never takes the worker with it.
    async fn worker(self: Arc<Self>) {
        loop {
            let next = {
                let mut q = self.queues();
                match q.next_trade() {
                    Some((author, job)) => Some(Work::Trade(author, job)),
                    None => q.next_reply().map(|(author, r)| Work::Reply(author, r)),
                }
            };
            let app = self.clone();
            let ran = match next {
                Some(Work::Trade(author, job)) => tokio::spawn(async move { app.run_trade(author, job).await }).await,
                Some(Work::Reply(author, r)) => tokio::spawn(async move { app.send_reply(author, r).await }).await,
                None => {
                    self.lanes.work.notified().await;
                    Ok(())
                }
            };
            if let Err(e) = ran {
                tracing::error!("a worker's job failed: {e}");
            }
        }
    }

    /// The reply worker: replies only, whatever the trades are doing.
    async fn reply_worker(self: Arc<Self>) {
        loop {
            let next = self.queues().next_reply();
            let app = self.clone();
            let ran = match next {
                Some((author, r)) => tokio::spawn(async move { app.send_reply(author, r).await }).await,
                None => {
                    self.lanes.reply.notified().await;
                    Ok(())
                }
            };
            if let Err(e) = ran {
                tracing::error!("the reply worker's job failed: {e}");
            }
        }
    }

    /// Runs one trade, then hands its reply to the reply queue: the worker is free at once.
    async fn run_trade(&self, author: String, job: TradeJob) {
        let waited = job.queued.elapsed();
        let release = Release { app: self, author: author.clone(), trade: true };
        let traded = self.trade(&job.m).await;
        // the author's next post may run now
        drop(release);
        match traded {
            Traded::Skipped => {
                if let Some(d) = job.done {
                    let _ = d.send(None);
                }
            }
            Traded::Silent => {
                if let Some(d) = job.done {
                    let _ = d.send(Some(String::new()));
                }
            }
            Traded::Done { text, exclude, checks, execute, fast, watch } => {
                tracing::info!(
                    "mention {} executed: waited {} ms for a worker, {} ms in all; reply queued",
                    job.m.id,
                    waited.as_millis(),
                    (checks + execute).as_millis()
                );
                let r = ReplyJob { m: job.m, text, exclude, queued: job.queued, executed: Instant::now(), waited, checks, execute, fast, done: job.done };
                self.queues().push_reply(&author, r);
                self.lanes.reply.notify_one();
                self.lanes.work.notify_one();
                // a limit left on the book: the watcher follows it from here
                if let Some(w) = watch {
                    tracing::info!("limit order {} of {} on {}: followed until it fills", w.resting.order_id, w.author_id, w.market);
                    self.watch.add(*w);
                }
            }
        }
    }

    /// Sends one reply and reports the mention's times end to end.
    async fn send_reply(&self, author: String, r: ReplyJob) {
        let waited_for_reply = r.executed.elapsed();
        let sending = Instant::now();
        let release = Release { app: self, author, trade: false };
        match self.replier.reply(&r.m.id, &r.text, &r.exclude).await {
            Ok(Some(id)) => tracing::info!("replied to {} with {id}", r.m.id),
            Ok(None) => {}
            Err(e) => tracing::warn!("reply to {} failed: {e}", r.m.id),
        }
        let reply = sending.elapsed();
        // the author's next reply may go now
        drop(release);
        let total = r.queued.elapsed();
        tracing::info!(
            "mention {} handled in {} ms (queued {} ms, checks {} ms, execute {} ms, reply queued {} ms, reply {} ms{})",
            r.m.id,
            total.as_millis(),
            r.waited.as_millis(),
            r.checks.as_millis(),
            r.execute.as_millis(),
            waited_for_reply.as_millis(),
            reply.as_millis(),
            if r.fast { "" } else { ", post read by id" }
        );
        {
            let mut h = self.health.lock().expect("health lock");
            h.handled += 1;
            h.last_handle_ms = Some(total.as_millis() as u64);
        }
        if let Some(d) = r.done {
            let _ = d.send(Some(r.text));
        }
    }

    /// On the way out: waits until every queued trade and reply is done, at most `limit` (a
    /// deploy stops the process, and a claimed post is never handled again, so a reply cut
    /// off here would be lost).
    pub async fn drain(&self, limit: Duration) {
        let until = Instant::now() + limit;
        // market making checks under way finish too, and no new one starts
        while !self.makers.stop_checks() && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let mut left = self.queues().in_flight();
        if left != (0, 0) {
            tracing::info!("finishing {} trade(s) and {} reply(ies) before stopping", left.0, left.1);
        }
        while left != (0, 0) && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(50)).await;
            left = self.queues().in_flight();
        }
        if left != (0, 0) {
            tracing::warn!("stopping with {} trade(s) and {} reply(ies) not done after {} s", left.0, left.1, limit.as_secs());
        }
    }

    /// One backstop poll: read the mentions newer than the cursor, dispatch each, wait for
    /// all of them. Returns how many were handled (claimed).
    pub async fn poll_once(self: &Arc<Self>) -> usize {
        let now = bot_popdex::ws::now_ms();
        if now < *self.resume_at_ms.lock().expect("resume lock") {
            return 0;
        }
        let since = self.since.lock().expect("since lock").clone();
        let batch = match self.x.mentions(&self.bot_user_id, &since, MAX_PAGES).await {
            Ok(b) => b,
            Err(e) => {
                if let XError::RateLimited { reset_ms } = &e {
                    let until = reset_ms.unwrap_or(now + 60_000).max(now + 1_000);
                    *self.resume_at_ms.lock().expect("resume lock") = until;
                    tracing::warn!("mention poll rate limited by X; paused for {} s", (until - now) / 1000);
                } else {
                    tracing::warn!("mention poll failed: {e}");
                }
                self.health.lock().expect("health lock").last_error = Some(e.to_string());
                return 0;
            }
        };
        if let Some(newest) = batch.last() {
            *self.since.lock().expect("since lock") = Since::Id(newest.id.clone());
        }
        let pending: Vec<_> = batch.into_iter().map(|m| self.dispatch(m)).collect();
        let mut n = 0;
        for rx in pending {
            if matches!(rx.await, Ok(Some(_))) {
                n += 1;
            }
        }
        let mut h = self.health.lock().expect("health lock");
        h.last_poll_ms = now;
        h.last_error = None;
        n
    }

    /// One catch-up round for the Filtered Stream: recent search with each rule's text from
    /// `since_secs`, every post dispatched, all awaited. Only posts the rules match are read
    /// and billed. Returns how many were handled (claimed).
    pub async fn catch_up(self: &Arc<Self>, queries: &[String], since_secs: i64) -> Result<usize, XError> {
        let now = bot_popdex::ws::now_ms();
        let mut batch = Vec::new();
        for q in queries {
            match self.x.search_recent(q, since_secs, MAX_PAGES).await {
                Ok(b) => batch.extend(b),
                Err(e) => {
                    tracing::warn!("catch-up search failed: {e}");
                    self.health.lock().expect("health lock").last_error = Some(e.to_string());
                    return Err(e);
                }
            }
        }
        let pending: Vec<_> = batch.into_iter().map(|m| self.dispatch(m)).collect();
        let mut n = 0;
        for rx in pending {
            if matches!(rx.await, Ok(Some(_))) {
                n += 1;
            }
        }
        let mut h = self.health.lock().expect("health lock");
        h.last_poll_ms = now;
        h.last_error = None;
        Ok(n)
    }

    /// The trade step of one mention: checks, claim, execute. The reply is sent by the reply
    /// queue. A claimed mention is never handled again.
    async fn trade(&self, m: &MentionRef) -> Traded {
        let started = Instant::now();
        let own = self.bot_user_id == m.author_id || (!m.author_handle.is_empty() && m.author_handle.eq_ignore_ascii_case(&self.bot_handle));
        // reposts, quote posts and edited versions are never commands (an edit has a new id,
        // so trading it would trade the same command twice)
        if own || m.repost || m.quote || m.edited {
            return Traded::Skipped;
        }
        // a blocked user gets nothing at all (they are out of the stream rules too)
        let user = self.accounts.users.by_x(&m.author_id);
        if user.as_ref().is_some_and(|u| u.is_blocked()) {
            return Traded::Skipped;
        }
        let parsed = parse(&m.text, self.accounts.catalog());
        let linked = self.onboarding.allowed(&m.author_id) && (self.accounts.has_venue(&m.author_id) || user.is_some());
        // A turbo try the bot cannot read: no reply, and a strike; the second one blocks.
        if let Some(why) = &parsed.mistake {
            if linked && !m.created_secs.is_some_and(|c| Self::now_secs() - c > self.max_age_secs) {
                return self.strike(m, why).map_or(Traded::Skipped, |_| Traded::Silent);
            }
            return Traded::Skipped;
        }
        // Anything that is not a trade (or a try at one) gets no reply, no second read and no
        // model call. They are not claimed either, so a
        // full-text copy from another source can still be handled.
        if !parsed.is_trade() {
            tracing::info!("mention {} is not a trade; no reply", m.id);
            return Traded::Skipped;
        }
        // Only linked X accounts still on the allowlist trade, each on its own account; the
        // rest get no reply.
        if !linked {
            return Traded::Skipped;
        }
        match self.claims.lock().expect("claims lock").claim(&m.id) {
            Ok(true) => {}
            Ok(false) => return Traded::Skipped,
            Err(e) => {
                tracing::error!("could not record mention {}: {e}; not executing it", m.id);
                return Traded::Skipped;
            }
        }

        // The fast path: the delivered text is the whole post, or already a complete
        // command. Otherwise read the post by id (a long post can arrive cut short), falling
        // back to the delivered text if X cannot be reached in time.
        // an open with no amount uses the whole balance, so it runs only on the whole post
        let fast = m.full_text || (parsed.complete() && !parsed.whole_balance());
        let (text, created, whole) = if fast {
            (m.text.clone(), m.created_secs, true)
        } else {
            match tokio::time::timeout(READ_WAIT, self.x.post(&m.id)).await {
                Ok(Ok(p)) if p.author_id == m.author_id => (p.text, m.created_secs.or(p.created_secs), true),
                Ok(Ok(p)) => {
                    tracing::warn!("mention {}: X now gives author {} instead of {}; not executing", m.id, p.author_id, m.author_id);
                    return Traded::Silent;
                }
                Ok(Err(e)) => {
                    tracing::warn!("mention {}: could not read the post ({e}); using the delivered text", m.id);
                    (m.text.clone(), m.created_secs, false)
                }
                Err(_) => {
                    tracing::warn!("mention {}: reading the post took over {} s; using the delivered text", m.id, READ_WAIT.as_secs());
                    (m.text.clone(), m.created_secs, false)
                }
            }
        };
        // the full text is not a command after all: nothing is executed and nothing is answered
        if !fast {
            let full = parse(&text, self.accounts.catalog());
            if full.mistake.is_some() || !full.is_trade() {
                tracing::info!("mention {} is not a command in full; no reply", m.id);
                return Traded::Silent;
            }
            // the whole balance only on the whole post: a cut-short text may have lost its amount
            if !whole && full.whole_balance() {
                tracing::info!("mention {} opens with the whole balance but its full text could not be read; not executing", m.id);
                return Traded::Silent;
            }
        }
        if created.is_some_and(|c| Self::now_secs() - c > self.max_age_secs) {
            tracing::info!("mention {} is older than {} s; not executing", m.id, self.max_age_secs);
            return Traded::Silent;
        }

        // a linked account that cannot trade on the venue it asked for gets the reason
        let checks = started.elapsed();
        // the venue's own timing lines carry the post's id through this span
        let posted_ms = snowflake_ms(&m.id);
        let done = self.execute(&m.author_id, &text, posted_ms).instrument(tracing::info_span!("mention", id = %m.id)).await;
        let execute = started.elapsed() - checks;
        let exclude: Vec<String> = m.others.iter().filter(|id| **id != self.bot_user_id).cloned().collect();
        let now = bot_popdex::ws::now_ms();
        let watch = done.resting.map(|(resting, market, venue)| {
            Box::new(Watched {
                post_id: m.id.clone(),
                author_id: m.author_id.clone(),
                exclude: exclude.clone(),
                market,
                venue: venue.into(),
                posted_ms,
                next_check_ms: now + backup_interval_ms(0.05),
                checked_ms: now,
                reached_checked_ms: 0,
                resting,
            })
        });
        // market making started: its service takes it from here, before the author's next post
        for mut run in done.maker {
            run.post_id = m.id.clone();
            run.exclude = exclude.clone();
            tracing::info!("market making of {} on {} at {}x: {} quotes", m.author_id, run.market, run.leverage, run.quote_usd);
            self.makers.put(run);
        }
        Traded::Done { text: done.text, exclude, checks, execute, fast, watch }
    }

    /// Records a strike for a command the bot could not read, once per post (the claim log
    /// keeps a post seen by the stream and a search from counting twice). No reply. The
    /// second strike blocks the user, which takes them out of the stream rules at once.
    fn strike(&self, m: &MentionRef, why: &str) -> Option<String> {
        match self.claims.lock().expect("claims lock").claim(&m.id) {
            Ok(true) => {}
            Ok(false) => return None,
            Err(e) => {
                tracing::error!("could not record mention {}: {e}; not counting it", m.id);
                return None;
            }
        }
        match self.accounts.users.strike(&m.author_id, &m.id, &m.text, why, bot_popdex::ws::now_ms()) {
            Ok(Some((n, true))) => {
                tracing::warn!("mention {} could not be read ({why}); strike {n}: @{} is now blocked", m.id, m.author_handle);
                self.onboarding.changed.notify_one();
            }
            Ok(Some((n, false))) => tracing::info!("mention {} could not be read ({why}); strike {n} for @{}", m.id, m.author_handle),
            Ok(None) => {}
            Err(e) => tracing::error!("could not record a strike for mention {}: {e}", m.id),
        }
        Some(String::new())
    }

    /// Parse, resolve and execute on the author's venue for it; always returns the reply text.
    /// Logs how long each stage took.
    pub async fn execute(&self, author_id: &str, text: &str, posted_ms: Option<i64>) -> Executed {
        let mut t = Stages::start();
        let done = self.execute_timed(author_id, text, posted_ms, &mut t).await;
        tracing::info!("trade: {}", t.line());
        done
    }

    async fn execute_timed(&self, author_id: &str, text: &str, posted_ms: Option<i64>, t: &mut Stages) -> Executed {
        let parsed = parse(text, self.accounts.catalog());
        if matches!(parsed.action, Some(Action::MakeStart | Action::MakeStop)) {
            t.mark("command read");
            return self.make_command(author_id, parsed, t).await;
        }
        let intent = self.resolver.intent(parsed, text).await;
        t.mark("command read");
        let intent = match intent {
            Ok(i) => i,
            Err(why) => return not_executed(&why, Some("long btc 10$ 2x")).into(),
        };
        if !intent.from_model.is_empty() {
            tracing::info!("model supplied {:?} for {text:?}", intent.from_model);
        }
        let venue = match self.accounts.pick(author_id, intent.exchange, bot_popdex::ws::now_ms()) {
            Ok(v) => v,
            Err(why) => return not_executed(&why, None).into(),
        };
        let spec = match venue.spec(&intent.market) {
            Ok(s) => s,
            Err(why) => return not_executed(&why, None).into(),
        };
        let label = venue.label();
        let name = intent.market.name();
        // market making on this market stops first: the user's order never meets its quotes
        // a close takes the leg's part now; a close limit only when it fills (told by the
        // watcher, or below when it fills at once)
        self.maker_yield(author_id, name, intent.action == Action::Close && intent.limit.is_none()).await;
        match intent.action {
            Action::MakeStart | Action::MakeStop => not_executed("market making is its own command, such as make start btc 10x", None).into(),
            Action::Cancel => {
                let cancelled = venue.cancel_all(&intent.market).await;
                t.mark(format!("{label} cancel"));
                match cancelled {
                    Ok(()) => {
                        // the orders cancelled need no reply of their own
                        let n = self.watch.drop_market(author_id, name);
                        tracing::info!("{author_id} cancelled their {name} orders; {n} followed order(s) let go");
                        cancelled_reply(name, label).into()
                    }
                    Err(e) => refused(author_id, &e).into(),
                }
            }
            Action::Close => match intent.limit {
                None => {
                    let closed = venue.close(&intent.market).await;
                    t.mark(format!("{label} close"));
                    match closed {
                        Ok(f) => closed_reply(&f, label, name, posted_ms).into(),
                        Err(e) => refused(author_id, &e).into(),
                    }
                }
                Some(price) => {
                    let placed = venue.close_limit(&intent.market, price).await;
                    t.mark(format!("{label} limit close"));
                    match placed {
                        Ok(Placed::Filled(f)) => {
                            self.maker_note_fill(author_id, name, true).await;
                            closed_reply(&f, label, name, posted_ms).into()
                        }
                        Ok(Placed::Resting(r)) => {
                            let text = limit_placed_reply(&r, label, name, None, &[], posted_ms);
                            Executed { text, resting: Some((r, name.to_string(), label)), maker: Vec::new() }
                        }
                        Err(e) => refused(author_id, &e).into(),
                    }
                }
            },
            side_action => {
                let size = Size::of(intent.usd, intent.pct);
                let available = if !size.needs_balance(intent.leverage) {
                    f64::INFINITY
                } else {
                    // the venue reads its leverage on the market meanwhile, for the open below
                    let (balance, ()) = tokio::join!(venue.available_usd(), venue.prepare(&intent.market));
                    t.mark("balance and leverage read");
                    match balance {
                        Ok(a) => a,
                        Err(e) => return not_executed(&format!("could not read the balance ({e})"), None).into(),
                    }
                };
                let s = match sizing(size, intent.leverage, available, spec.max_leverage, self.fee_room) {
                    Ok(s) => s,
                    Err(why) => return not_executed(&why, None).into(),
                };
                let side: i8 = if side_action == Action::Long { 1 } else { -1 };
                let mut notes = Vec::new();
                if let Some(pct) = s.share {
                    let share = if pct >= 100.0 { "All".to_string() } else { format!("{pct}%") };
                    notes.push(format!("{share} of your ${} balance", with_commas(available, 2)));
                } else if s.shrunk {
                    notes.push(format!("Cut from ${} to fit your ${} balance", with_commas(intent.usd.unwrap_or_default(), 2), with_commas(available, 2)));
                } else if s.implied {
                    notes.push(format!("Larger than your balance, so {}x", s.leverage));
                }
                if let Some(price) = intent.limit {
                    let placed = venue.open_limit(&intent.market, side, s.usd, s.leverage, price).await;
                    t.mark(format!("{label} limit open"));
                    return match placed {
                        Ok(Placed::Resting(r)) => {
                            let text = limit_placed_reply(&r, label, name, Some(s.usd), &notes, posted_ms);
                            Executed { text, resting: Some((r, name.to_string(), label)), maker: Vec::new() }
                        }
                        Ok(Placed::Filled(f)) => {
                            notes.push(format!("Limit {} was through the price: filled at once", price_words(price)));
                            opened_reply(&f, label, name, s.usd, f.leverage.unwrap_or(s.leverage), &notes, posted_ms).into()
                        }
                        Err(e) => refused(author_id, &e).into(),
                    };
                }
                let opened = venue.open(&intent.market, side, s.usd, s.leverage).await;
                t.mark(format!("{label} open"));
                match opened {
                    Ok(f) => {
                        let leverage = match f.leverage {
                            Some(kept) if kept > s.leverage => {
                                notes.push(format!("Kept {kept}x: you hold an open {name} position"));
                                kept
                            }
                            // the change was refused after the order had gone: it went at this
                            Some(kept) if kept != s.leverage => {
                                notes.push(format!("{label} kept {kept}x instead of {}x", s.leverage));
                                kept
                            }
                            _ => s.leverage,
                        };
                        opened_reply(&f, label, name, s.usd, leverage, &notes, posted_ms).into()
                    }
                    Err(e) => refused(author_id, &e).into(),
                }
            }
        }
    }
}

/// A venue's refusal, for a public reply: its code and message only. The raw event PopDEX
/// appends after " | " (the account, order and client ids) goes to the log, never to X.
fn refused(author_id: &str, e: &str) -> String {
    tracing::warn!("trade for {author_id} not executed: {e}");
    let public = e.split(" | ").next().unwrap_or(e).trim();
    not_executed(public, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::venues::Pnl;

    #[test]
    fn a_refusal_shows_the_code_and_never_the_account() {
        let raw = "PopDEX rejected the transaction: [10402] Operation not supported | OrderCreate account=0xd20296aE61E638Fb352f67144690313cB28c7E6b symbol=20000 order=1242040915061637127 client_oid=bot-1796401198338 qty=0 price=0";
        assert_eq!(refused("1795229570859229185", raw), "⛔ Not executed\n📝 PopDEX rejected the transaction: [10402] Operation not supported");
    }

    #[test]
    fn numbers_read_as_traders_read_them() {
        assert_eq!(price_words(61_240.4), "61,240.40");
        assert_eq!(price_words(123.456), "123.46");
        assert_eq!(price_words(0.0123456), "0.01235");
        assert_eq!(price_words(0.00001234), "0.00001234");
        assert_eq!(qty_words(-0.0049), "0.0049");
        assert_eq!(with_commas(1_000_000.0, 2), "1,000,000.00");
        assert_eq!(
            (signed_usd(3.64), signed_usd(-1.2), signed_usd(-0.003), signed_usd(0.0)),
            ("+$3.64".into(), "-$1.20".into(), "-$0.003".into(), "$0.00".into())
        );
        assert_eq!((duration_words(5_830), duration_words(65_400), duration_words(-20)), ("5.83 s".into(), "1 min 05 s".into(), "0.00 s".into()));
        assert_eq!(sentence("the smallest BTC trade is $15."), "The smallest BTC trade is $15");
    }

    #[test]
    fn an_open_reply_has_a_line_for_each_thing_and_the_post_to_fill_time() {
        let f = Fill { qty: 0.644, px: 1552.1, confirmed: true, filled_at_ms: Some(10_000 + 5_830), ..Fill::default() };
        assert_eq!(
            opened_reply(&f, "PopDEX", "ETH", 1000.0, 20, &[], Some(10_000)),
            "🟢 Long ETH · 20x\n💵 Size: $1,000.00\n🎯 Bought 0.644 ETH at 1,552.10\n⚡ Post to fill: 5.83 s\n🏦 PopDEX"
        );
        let short = Fill { qty: -0.016, px: 3000.0, confirmed: false, ..Fill::default() };
        assert_eq!(
            opened_reply(&short, "PopDEX", "ETH", 50.0, 1, &["All of your $50.00 balance".into()], Some(10_000)),
            "🔴 Short ETH · 1x\n💵 Size: $50.00\n🎯 Sold 0.016 ETH at ~3,000.00\n📝 All of your $50.00 balance\n⏳ Sent; PopDEX has not confirmed it yet\n🏦 PopDEX"
        );
    }

    #[test]
    fn a_close_reply_gives_the_pnl_and_the_post_to_fill_time() {
        let win =
            Fill { qty: -0.644, px: 1562.1, confirmed: true, filled_at_ms: Some(15_300), pnl: Some(Pnl { usd: 3.64, roe_pct: Some(7.28) }), ..Fill::default() };
        assert_eq!(
            closed_reply(&win, "PopDEX", "ETH", Some(10_000)),
            "✅ Closed ETH long\n🎯 Sold 0.644 ETH at 1,562.10\n📈 PnL: +$3.64 · ROE +7.28%\n⚡ Post to fill: 5.30 s\n🏦 PopDEX"
        );
        let loss =
            Fill { qty: 0.01, px: 50_500.0, confirmed: true, filled_at_ms: Some(16_000), pnl: Some(Pnl { usd: -6.0, roe_pct: Some(-1.2) }), ..Fill::default() };
        assert!(
            closed_reply(&loss, "PopDEX", "BTC", Some(10_000))
                .contains("✅ Closed BTC short\n🎯 Bought 0.01 BTC at 50,500.00\n📉 PnL: -$6.00 · ROE -1.20%\n⚡ Post to fill: 6.00 s")
        );
    }

    #[test]
    fn a_limit_s_replies_one_line_each() {
        assert_eq!((duration_words(2 * 3_600_000 + 13 * 60_000), duration_words(26 * 3_600_000)), ("2 h 13 min".into(), "1 d 2 h".into()));
        let r = Resting { order_id: 7, qty: 0.0084, price: 59_000.0, placed_at_ms: 14_900, closing: false, leverage: Some(25), entry: None };
        assert_eq!(
            limit_placed_reply(&r, "PopDEX", "BTC", Some(500.0), &[], Some(10_000)),
            "📌 Limit long BTC · 25x\n💵 Size: $500.00\n🎯 Buy 0.0084 BTC at 59,000.00\n⏳ On the book; a reply follows here when it fills\n⚡ Post to order: 4.90 s\n🏦 PopDEX"
        );
        let w = Watched {
            post_id: "1".into(),
            author_id: "ana".into(),
            exclude: vec![],
            market: "BTC".into(),
            venue: "PopDEX".into(),
            posted_ms: Some(10_000),
            resting: r,
            next_check_ms: 0,
            checked_ms: 0,
            reached_checked_ms: 0,
        };
        let f = Fill { qty: 0.0084, px: 59_000.0, confirmed: true, filled_at_ms: Some(10_000 + 2 * 3_600_000 + 13 * 60_000), ..Fill::default() };
        assert_eq!(limit_filled_reply(&w, &f), "✅ Limit filled: Long BTC · 25x\n🎯 Bought 0.0084 BTC at 59,000.00\n⏱ Post to fill: 2 h 13 min\n🏦 PopDEX");
        let part = Fill { qty: 0.004, px: 59_000.0, ..Fill::default() };
        assert_eq!(
            limit_ended_reply(&w, "ReduceOnlyNoPosition", Some(&part)),
            "⚪ Limit ended: long BTC at 59,000.00\n📝 PopDEX cancelled it (ReduceOnlyNoPosition)\n🎯 Bought 0.004 of 0.0084 BTC at 59,000.00 before that\n🏦 PopDEX"
        );
        assert_eq!(cancelled_reply("ETH", "PopDEX"), "🗑 Cancelled your open ETH orders\n🏦 PopDEX");
    }

    #[test]
    fn a_reply_fits_in_a_post() {
        let f = Fill { qty: 19.99, px: 50_583.0, confirmed: true, filled_at_ms: Some(70_000), ..Fill::default() };
        let notes = ["Cut from $1,000,000.00 to fit your $999,999.99 balance".to_string(), "Kept 100x: you hold an open BTC position".to_string()];
        let r = opened_reply(&f, "PopDEX paper", "kPEPE", 1_000_000.0, 100, &notes, Some(1_000));
        // X counts an emoji as two characters
        let weighted: usize = r.chars().map(|c| if (c as u32) > 0x2000 { 2 } else { 1 }).sum();
        assert!(weighted <= 280, "{weighted}: {r}");
    }
}
