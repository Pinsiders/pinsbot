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
use crate::command::{Action, parse};
use crate::lanes::{Lanes, Queues};
use crate::mentions::{MentionRef, snowflake_ms};
use crate::onboarding::Onboarding;
use crate::reply::Replier;
use crate::resolve::{Resolver, Size, sizing};
use crate::stages::Stages;
use crate::state::ClaimLog;
use crate::venues::Fill;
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
    /// Executed (or refused with a reason): the reply to send.
    Done { text: String, exclude: Vec<String>, checks: Duration, execute: Duration, fast: bool },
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
}

fn qty_words(q: f64) -> String {
    let s = format!("{:.6}", q.abs());
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// `v` with `decimals` places and thousands separators: 1,552.10
fn with_commas(v: f64, decimals: usize) -> String {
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
fn price_words(px: f64) -> String {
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
fn signed_usd(v: f64) -> String {
    let sign = if v < 0.0 { "-" } else { "+" };
    if v == 0.0 {
        "$0.00".into()
    } else if v.abs() >= 0.01 {
        format!("{sign}${}", with_commas(v.abs(), 2))
    } else {
        format!("{sign}${}", format!("{:.4}", v.abs()).trim_end_matches('0'))
    }
}

/// 5.83 s, or 1 min 05 s
fn duration_words(ms: i64) -> String {
    let ms = ms.max(0);
    if ms < 60_000 { format!("{:.2} s", ms as f64 / 1000.0) } else { format!("{} min {:02} s", ms / 60_000, ms % 60_000 / 1000) }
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
    if let Some(p) = f.pnl {
        let trend = if p.usd < 0.0 { "📉" } else { "📈" };
        r.push_str(&format!("\n{trend} PnL: {}", signed_usd(p.usd)));
        if let Some(roe) = p.roe_pct {
            // two places under 10%, so a small move never reads as 0.0%
            let places = if roe.abs() < 10.0 { 2 } else { 1 };
            r.push_str(&format!(" · ROE {}{roe:.places$}%", if roe < 0.0 { "" } else { "+" }));
        }
    }
    r.push_str(&timing_line(f, posted_ms, venue));
    r.push_str(&format!("\n🏦 {venue}"));
    r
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

    /// The workers, once: [`WORKERS`] shared by the two queues and one for replies only.
    fn start_workers(self: &Arc<Self>) {
        let app = self.clone();
        self.lanes.started.call_once(move || {
            for _ in 0..WORKERS {
                tokio::spawn(app.clone().worker());
            }
            tokio::spawn(app.reply_worker());
        });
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
            Traded::Done { text, exclude, checks, execute, fast } => {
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
        // Anything that is not a trade (or a try at one), and any post naming two exchanges,
        // get no reply, no second read and no model call. They are not claimed either, so a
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
        // the full text names two exchanges, or is not a command after all: nothing is
        // executed and nothing is answered
        if !fast {
            let full = parse(&text, self.accounts.catalog());
            if full.exchange_conflict || full.mistake.is_some() || !full.is_trade() {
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
        let text = self.execute(&m.author_id, &text, snowflake_ms(&m.id)).instrument(tracing::info_span!("mention", id = %m.id)).await;
        let execute = started.elapsed() - checks;
        let exclude: Vec<String> = m.others.iter().filter(|id| **id != self.bot_user_id).cloned().collect();
        Traded::Done { text, exclude, checks, execute, fast }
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
    pub async fn execute(&self, author_id: &str, text: &str, posted_ms: Option<i64>) -> String {
        let mut t = Stages::start();
        let reply = self.execute_timed(author_id, text, posted_ms, &mut t).await;
        tracing::info!("trade: {}", t.line());
        reply
    }

    async fn execute_timed(&self, author_id: &str, text: &str, posted_ms: Option<i64>, t: &mut Stages) -> String {
        let parsed = parse(text, self.accounts.catalog());
        let intent = self.resolver.intent(parsed, text).await;
        t.mark("command read");
        let intent = match intent {
            Ok(i) => i,
            Err(why) => return not_executed(&why, Some("long btc 10$ 2x")),
        };
        if !intent.from_model.is_empty() {
            tracing::info!("model supplied {:?} for {text:?}", intent.from_model);
        }
        let venue = match self.accounts.pick(author_id, intent.exchange, bot_popdex::ws::now_ms()) {
            Ok(v) => v,
            Err(why) => return not_executed(&why, None),
        };
        let spec = match venue.spec(&intent.market) {
            Ok(s) => s,
            Err(why) => return not_executed(&why, None),
        };
        let label = venue.label();
        let name = intent.market.name();
        match intent.action {
            Action::Close => {
                let closed = venue.close(&intent.market).await;
                t.mark(format!("{label} close"));
                match closed {
                    Ok(f) => closed_reply(&f, label, name, posted_ms),
                    Err(e) => refused(author_id, &e),
                }
            }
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
                        Err(e) => return not_executed(&format!("could not read the balance ({e})"), None),
                    }
                };
                let s = match sizing(size, intent.leverage, available, spec.max_leverage, self.fee_room) {
                    Ok(s) => s,
                    Err(why) => return not_executed(&why, None),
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
                        opened_reply(&f, label, name, s.usd, leverage, &notes, posted_ms)
                    }
                    Err(e) => refused(author_id, &e),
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
    fn a_reply_fits_in_a_post() {
        let f = Fill { qty: 19.99, px: 50_583.0, confirmed: true, filled_at_ms: Some(70_000), ..Fill::default() };
        let notes = ["Cut from $1,000,000.00 to fit your $999,999.99 balance".to_string(), "Kept 100x: you hold an open BTC position".to_string()];
        let r = opened_reply(&f, "PopDEX paper", "kPEPE", 1_000_000.0, 100, &notes, Some(1_000));
        // X counts an emoji as two characters
        let weighted: usize = r.chars().map(|c| if (c as u32) > 0x2000 { 2 } else { 1 }).sum();
        assert!(weighted <= 280, "{weighted}: {r}");
    }
}
