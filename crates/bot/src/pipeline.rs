//! The whole flow, per mention:
//! mention (X's Filtered Stream with a catch-up search, or the Activity API stream with a
//! poll of the mentions timeline) -> trade or not -> claim -> parse -> resolve -> execute
//! (the author's own PopDEX account) -> reply (X API, never mentioning anyone). X is the only
//! source and the only destination. Reposts, quote posts and edited versions are never traded. Anything that is not a trade gets no reply, and X accounts nobody linked on
//! the site are ignored.
//!
//! Built for speed:
//! - Every ready user's venue is already warm (`accounts.rs`): reaching it is one lookup.
//! - Mentions from different authors run at the same time; one author's commands run in the
//!   order they were posted (a per-author queue), so `long` then `close` never swap.
//! - The command is read from the post X delivered. The post is read again by id
//!   (`GET /2/tweets/:id`) only when that text is not a complete command and may have been
//!   cut short (a long post delivered without its note text).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::{mpsc, oneshot};
use tracing::Instrument;

use crate::accounts::Accounts;
use crate::command::{Action, parse};
use crate::mentions::MentionRef;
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

type Job = (MentionRef, Option<oneshot::Sender<Option<String>>>);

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
    /// One queue per author, each drained by its own task.
    pub queues: Mutex<HashMap<String, mpsc::UnboundedSender<Job>>>,
}

fn qty_words(q: f64) -> String {
    let s = format!("{:.6}", q.abs());
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn price_words(px: f64) -> String {
    if px >= 1_000.0 {
        let whole = px.round() as u64;
        let s = whole.to_string();
        let mut out = String::new();
        for (i, c) in s.chars().enumerate() {
            if i > 0 && (s.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(c);
        }
        out
    } else {
        format!("{px:.2}")
    }
}

fn filled(f: &Fill, venue: &str, what: &str) -> String {
    let verb = if f.qty > 0.0 { "bought" } else { "sold" };
    let note = if f.confirmed { String::new() } else { format!(" Sent; {} has not confirmed it yet.", venue.trim_end_matches(" paper")) };
    format!("{what} on {venue}: {verb} {} at ~{}.{note}", qty_words(f.qty), price_words(f.px))
}

impl App {
    fn now_secs() -> i64 {
        bot_popdex::ws::now_ms() / 1000
    }

    /// Queues `m` on its author's queue and returns at once. The receiver yields the reply
    /// text when the mention was claimed, None when it was skipped. Authors nobody linked get
    /// no queue and no reply.
    pub fn dispatch(self: &Arc<Self>, m: MentionRef) -> oneshot::Receiver<Option<String>> {
        let (done, rx) = oneshot::channel();
        if !self.onboarding.allowed(&m.author_id) || (!self.accounts.has_venue(&m.author_id) && self.accounts.users.by_x(&m.author_id).is_none()) {
            let _ = done.send(None);
            return rx;
        }
        let mut queues = self.queues.lock().expect("queues lock");
        let tx = queues.entry(m.author_id.clone()).or_insert_with(|| {
            let (tx, mut jobs) = mpsc::unbounded_channel::<Job>();
            let app = self.clone();
            tokio::spawn(async move {
                while let Some((m, done)) = jobs.recv().await {
                    let r = app.handle(&m).await;
                    if let Some(d) = done {
                        let _ = d.send(r);
                    }
                }
            });
            tx
        });
        if let Err(mpsc::error::SendError((m, d))) = tx.send((m, Some(done))) {
            tracing::error!("queue for {} is gone; mention {} not handled", m.author_id, m.id);
            if let Some(d) = d {
                let _ = d.send(None);
            }
        }
        rx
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

    /// Handles one mention end to end. Returns the reply text when the mention was claimed
    /// (it is then never handled again), None when it was skipped.
    pub async fn handle(&self, m: &MentionRef) -> Option<String> {
        let started = Instant::now();
        let own = self.bot_user_id == m.author_id || (!m.author_handle.is_empty() && m.author_handle.eq_ignore_ascii_case(&self.bot_handle));
        // reposts, quote posts and edited versions are never commands (an edit has a new id,
        // so trading it would trade the same command twice)
        if own || m.repost || m.quote || m.edited {
            return None;
        }
        // a blocked user gets nothing at all (they are out of the stream rules too)
        let user = self.accounts.users.by_x(&m.author_id);
        if user.as_ref().is_some_and(|u| u.is_blocked()) {
            return None;
        }
        let parsed = parse(&m.text, self.accounts.catalog());
        let linked = self.onboarding.allowed(&m.author_id) && (self.accounts.has_venue(&m.author_id) || user.is_some());
        // A turbo try the bot cannot read: no reply, and a strike; the second one blocks.
        if let Some(why) = &parsed.mistake {
            if linked && !m.created_secs.is_some_and(|c| Self::now_secs() - c > self.max_age_secs) {
                return self.strike(m, why);
            }
            return None;
        }
        // Anything that is not a trade (or a try at one), and any post naming two exchanges,
        // get no reply, no second read and no model call. They are not claimed either, so a
        // full-text copy from another source can still be handled.
        if !parsed.is_trade() {
            tracing::info!("mention {} is not a trade; no reply", m.id);
            return None;
        }
        // Only linked X accounts still on the allowlist trade, each on its own account; the
        // rest get no reply.
        if !linked {
            return None;
        }
        match self.claims.lock().expect("claims lock").claim(&m.id) {
            Ok(true) => {}
            Ok(false) => return None,
            Err(e) => {
                tracing::error!("could not record mention {}: {e}; not executing it", m.id);
                return None;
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
                    return Some(String::new());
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
                return Some(String::new());
            }
            // the whole balance only on the whole post: a cut-short text may have lost its amount
            if !whole && full.whole_balance() {
                tracing::info!("mention {} opens with the whole balance but its full text could not be read; not executing", m.id);
                return Some(String::new());
            }
        }
        if created.is_some_and(|c| Self::now_secs() - c > self.max_age_secs) {
            tracing::info!("mention {} is older than {} s; not executing", m.id, self.max_age_secs);
            return Some(String::new());
        }

        // a linked account that cannot trade on the venue it asked for gets the reason
        let ready = started.elapsed();
        // the venue's own timing lines carry the post's id through this span
        let reply = self.execute(&m.author_id, &text).instrument(tracing::info_span!("mention", id = %m.id)).await;
        let executed = started.elapsed();
        let exclude: Vec<String> = m.others.iter().filter(|id| **id != self.bot_user_id).cloned().collect();
        match self.replier.reply(&m.id, &reply, &exclude).await {
            Ok(Some(id)) => tracing::info!("replied to {} with {id}", m.id),
            Ok(None) => {}
            Err(e) => tracing::warn!("reply to {} failed: {e}", m.id),
        }
        let total = started.elapsed();
        tracing::info!(
            "mention {} handled in {} ms (checks {} ms, execute {} ms, reply {} ms{})",
            m.id,
            total.as_millis(),
            ready.as_millis(),
            (executed - ready).as_millis(),
            (total - executed).as_millis(),
            if fast { "" } else { ", post read by id" }
        );
        let mut h = self.health.lock().expect("health lock");
        h.handled += 1;
        h.last_handle_ms = Some(total.as_millis() as u64);
        Some(reply)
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
    pub async fn execute(&self, author_id: &str, text: &str) -> String {
        let mut t = Stages::start();
        let reply = self.execute_timed(author_id, text, &mut t).await;
        tracing::info!("trade: {}", t.line());
        reply
    }

    async fn execute_timed(&self, author_id: &str, text: &str, t: &mut Stages) -> String {
        let parsed = parse(text, self.accounts.catalog());
        let intent = self.resolver.intent(parsed, text).await;
        t.mark("command read");
        let intent = match intent {
            Ok(i) => i,
            Err(why) => return format!("Not executed: {why}. Try: long btc 10$ 2x"),
        };
        if !intent.from_model.is_empty() {
            tracing::info!("model supplied {:?} for {text:?}", intent.from_model);
        }
        let venue = match self.accounts.pick(author_id, intent.exchange, bot_popdex::ws::now_ms()) {
            Ok(v) => v,
            Err(why) => return format!("Not executed: {why}."),
        };
        let spec = match venue.spec(&intent.market) {
            Ok(s) => s,
            Err(why) => return format!("Not executed: {why}."),
        };
        let label = venue.label();
        let name = intent.market.name();
        match intent.action {
            Action::Close => {
                let closed = venue.close(&intent.market).await;
                t.mark(format!("{label} close"));
                match closed {
                    Ok(f) => filled(&f, label, &format!("Closed {name}")),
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
                        Err(e) => return format!("Not executed: could not read the balance ({e})."),
                    }
                };
                let s = match sizing(size, intent.leverage, available, spec.max_leverage, self.fee_room) {
                    Ok(s) => s,
                    Err(why) => return format!("Not executed: {why}."),
                };
                let side: i8 = if side_action == Action::Long { 1 } else { -1 };
                let note = if let Some(pct) = s.share {
                    let share = if pct >= 100.0 { "all".to_string() } else { format!("{pct}%") };
                    format!(" ({share} of your ${available:.2} balance)")
                } else if s.shrunk {
                    format!(" (cut from ${:.2} to fit your ${available:.2} balance)", intent.usd.unwrap_or_default())
                } else if s.implied {
                    " (size over balance)".to_string()
                } else {
                    String::new()
                };
                let opened = venue.open(&intent.market, side, s.usd, s.leverage).await;
                t.mark(format!("{label} open"));
                match opened {
                    Ok(f) => {
                        let lev = match f.leverage {
                            Some(kept) if kept > s.leverage => format!("{kept}x (kept: an open position)"),
                            // the change was refused after the order had gone: it went at this
                            Some(kept) if kept != s.leverage => format!("{kept}x (PopDEX did not raise it)"),
                            _ => format!("{}x", s.leverage),
                        };
                        filled(&f, label, &format!("{} {name} ${:.2} at {lev}{note}", if side > 0 { "Long" } else { "Short" }, s.usd))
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
    format!("Not executed: {public}.")
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_refusal_shows_the_code_and_never_the_account() {
        let raw = "PopDEX rejected the transaction: [10402] Operation not supported | OrderCreate account=0xd20296aE61E638Fb352f67144690313cB28c7E6b symbol=20000 order=1242040915061637127 client_oid=bot-1796401198338 qty=0 price=0";
        assert_eq!(refused("1795229570859229185", raw), "Not executed: PopDEX rejected the transaction: [10402] Operation not supported.");
    }
    use super::*;

    #[test]
    fn reply_words() {
        assert_eq!(price_words(61_240.4), "61,240");
        assert_eq!(price_words(123.456), "123.46");
        assert_eq!(qty_words(-0.0049), "0.0049");
        let f = Fill { qty: 0.0049, px: 60_010.0, tx: None, confirmed: true, leverage: None };
        assert_eq!(filled(&f, "PopDEX paper", "Long BTC $300.00 at 5x"), "Long BTC $300.00 at 5x on PopDEX paper: bought 0.0049 at ~60,010.");
    }
}
