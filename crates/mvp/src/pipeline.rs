//! The whole flow, one mention at a time:
//! mention (twitterapi.io) -> claim -> read (FxTwitter) -> parse -> resolve -> execute
//! (PopDEX) -> reply (official X API).

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use serde::Serialize;

use crate::command::{Action, parse};
use crate::fx::FxClient;
use crate::markets::Markets;
use crate::mentions::{FeedError, MentionFeed, MentionRef};
use crate::reply::Replier;
use crate::resolve::{Resolver, leverage};
use crate::state::ClaimLog;
use crate::venues::{Fill, Venue, is_active};

/// Pages of 20 read per poll at most.
const MAX_PAGES: usize = 5;
/// Each poll re-reads this far back, so a mention indexed late is not missed; the claim log
/// drops the repeats.
const OVERLAP_SECS: i64 = 60;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Health {
    pub last_poll_ms: i64,
    pub last_error: Option<String>,
    pub handled: u64,
}

pub struct App {
    pub bot_handle: String,
    pub bot_user_id: Option<String>,
    pub allowed_authors: HashSet<String>,
    pub max_age_secs: i64,
    pub max_leverage: u32,
    pub mentions: MentionFeed,
    pub fx: FxClient,
    pub resolver: Resolver,
    pub popdex: Arc<dyn Venue>,
    pub markets: Markets,
    pub replier: Replier,
    pub claims: Mutex<ClaimLog>,
    pub health: Mutex<Health>,
    /// Where the next poll starts (seconds since the epoch).
    pub since_secs: Mutex<i64>,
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
    let note = if f.confirmed { "" } else { " Sent; PopDEX has not confirmed it yet." };
    format!("{what} on {venue}: {verb} {} at ~{}.{note}", qty_words(f.qty), price_words(f.px))
}

impl App {
    fn now_secs() -> i64 {
        pinmaker_popdex::ws::now_ms() / 1000
    }

    /// One poll: read new mentions and handle each, oldest first. Returns how many were
    /// handled (claimed).
    pub async fn poll_once(&self) -> usize {
        let since = *self.since_secs.lock().expect("since lock");
        let started = Self::now_secs();
        let batch = match self.mentions.since(since, MAX_PAGES).await {
            Ok(b) => b,
            Err(e) => {
                if e == FeedError::OutOfCredits {
                    tracing::error!("{e}: top up at twitterapi.io; polling continues but finds nothing");
                } else {
                    tracing::warn!("mention poll failed: {e}");
                }
                let mut h = self.health.lock().expect("health lock");
                h.last_error = Some(e.to_string());
                return 0;
            }
        };
        let mut n = 0;
        for m in batch {
            if self.handle(&m).await.is_some() {
                n += 1;
            }
        }
        *self.since_secs.lock().expect("since lock") = started - OVERLAP_SECS;
        let mut h = self.health.lock().expect("health lock");
        h.last_poll_ms = pinmaker_popdex::ws::now_ms();
        h.last_error = None;
        h.handled += n as u64;
        n
    }

    /// Handles one mention end to end. Returns the reply text when the mention was claimed
    /// (it is then never handled again), None when it was skipped.
    pub async fn handle(&self, m: &MentionRef) -> Option<String> {
        let own = self.bot_user_id.as_deref() == Some(m.author_id.as_str()) || m.author_handle.eq_ignore_ascii_case(&self.bot_handle);
        if own || m.repost {
            return None;
        }
        // Only listed accounts may trade; everyone else is ignored without a reply.
        if !self.allowed_authors.contains(&m.author_id) {
            tracing::info!("mention {} from {} ignored: not an allowed author", m.id, m.author_id);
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

        // Read the post through FxTwitter; if that fails, fall back to the text the mention
        // feed already returned (same post, so the command cannot change).
        let (text, created) = match self.fx.status(&m.id).await {
            Ok(p) if p.author_id.is_empty() || p.author_id == m.author_id => (p.text, p.created_secs.or(m.created_secs)),
            Ok(p) => {
                tracing::warn!("mention {}: author mismatch between twitterapi.io ({}) and FxTwitter ({}); not executing", m.id, m.author_id, p.author_id);
                return Some(String::new());
            }
            Err(e) => {
                tracing::warn!("mention {}: {e}; using the mention feed's text", m.id);
                (m.text.clone(), m.created_secs)
            }
        };
        if created.is_some_and(|c| Self::now_secs() - c > self.max_age_secs) {
            tracing::info!("mention {} is older than {} s; not executing", m.id, self.max_age_secs);
            return Some(String::new());
        }

        let reply = self.execute(&text).await;
        match self.replier.reply(&m.id, &reply).await {
            Ok(Some(id)) => tracing::info!("replied to {} with {id}", m.id),
            Ok(None) => {}
            Err(e) => tracing::warn!("reply to {} failed: {e}", m.id),
        }
        Some(reply)
    }

    /// Parse, resolve and execute; always returns the reply text.
    pub async fn execute(&self, text: &str) -> String {
        let parsed = parse(text);
        let intent = match self.resolver.intent(parsed, text).await {
            Ok(i) => i,
            Err(why) => return format!("Not executed: {why}. Try: long btc 10$ 2x"),
        };
        if !intent.from_model.is_empty() {
            tracing::info!("model supplied {:?} for {text:?}", intent.from_model);
        }
        if !is_active(intent.exchange) {
            return format!("{} is not active yet; PopDEX only for now. Nothing was executed.", intent.exchange.name());
        }
        let info = self.markets.get(intent.market);
        let venue = self.popdex.label();
        let name = intent.market.name();
        match intent.action {
            Action::Close => match self.popdex.close(info).await {
                Ok(f) => filled(&f, venue, &format!("Closed {name}")),
                Err(e) => format!("Not executed: {e}."),
            },
            side_action => {
                let usd = intent.usd.unwrap_or_default();
                let available = if intent.leverage.is_some() {
                    f64::INFINITY
                } else {
                    match self.popdex.available_usd().await {
                        Ok(a) => a,
                        Err(e) => return format!("Not executed: could not read the balance ({e})."),
                    }
                };
                let (lev, implied) = match leverage(usd, intent.leverage, available, info.max_leverage, self.max_leverage) {
                    Ok(l) => l,
                    Err(why) => return format!("Not executed: {why}."),
                };
                let side: i8 = if side_action == Action::Long { 1 } else { -1 };
                let what = format!(
                    "{} {name} ${usd:.2} at {lev}x{}",
                    if side > 0 { "Long" } else { "Short" },
                    if implied { " (implied by size over balance)" } else { "" }
                );
                match self.popdex.open(info, side, usd, lev).await {
                    Ok(f) => filled(&f, venue, &what),
                    Err(e) => format!("Not executed: {e}."),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_words() {
        assert_eq!(price_words(61_240.4), "61,240");
        assert_eq!(price_words(123.456), "123.46");
        assert_eq!(qty_words(-0.0049), "0.0049");
        let f = Fill { qty: 0.0049, px: 60_010.0, tx: None, confirmed: true };
        assert_eq!(filled(&f, "PopDEX paper", "Long BTC $300.00 at 5x"), "Long BTC $300.00 at 5x on PopDEX paper: bought 0.0049 at ~60,010.");
    }
}
