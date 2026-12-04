//! Real-time mentions through the X Activity API (XAA): X pushes each event the moment it
//! happens, so nothing is polled on the fast path.
//!
//! - Subscriptions: `post.mention.create` (the bot's handle in a post's text) and, unless
//!   `MVP_STREAM_REPLIES=off`, `post.reply.create` (a reply addressed to the bot; X does not
//!   count the automatic "Replying to" handles as a mention). Both filter on the bot's user
//!   id. They are private events, so they are created with the bot's own user token. They
//!   never expire and are reused on the next start (matched by event type and user id).
//! - Delivery: the persistent HTTP stream `GET /2/activity/stream`, with the app's Bearer
//!   token. One JSON object per line, and a `\r\n` keep-alive at least every 20 s, so 30 s
//!   of silence means the connection is dead and it is reopened.
//! - After a drop, the reconnect asks for the minutes missed (`backfill_minutes`, 1 to 5);
//!   the backstop poll covers anything longer. Repeats are dropped by the claim log.
//! - Billing: every delivered post event is billed as a post read (pay-per-use, checked
//!   2026-11-26), whoever wrote it; the author allowlist is applied after delivery.
//!
//! Event shape (X's event payload reference): `{"data": {"event_type", "filter": {"user_id"},
//! "tag", "payload": <post>, "includes": {"users": [...]}}}`.

use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::mentions::{MentionRef, snowflake_ms};
use crate::xapi::{self, Includes, Post, Subscription, XApi, XError};

/// The tag on this bot's subscriptions.
pub const TAG: &str = "pinmaker-mvp";
pub const MENTION: &str = "post.mention.create";
pub const REPLY: &str = "post.reply.create";
/// X sends a keep-alive at least every 20 s.
const STALL: Duration = Duration::from_secs(30);

/// Makes sure the app is subscribed to `events` for `user_id`, creating what is missing.
pub async fn ensure(x: &XApi, user_id: &str, events: &[&str]) -> Result<Vec<Subscription>, XError> {
    let existing = match x.subscriptions().await {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("could not list Activity API subscriptions ({e}); creating them");
            vec![]
        }
    };
    let mut out = Vec::new();
    for ev in events {
        if let Some(s) = existing.iter().find(|s| s.event_type == *ev && s.user_id == user_id) {
            out.push(s.clone());
            continue;
        }
        let id = match x.subscribe(ev, user_id, TAG).await {
            Ok(id) => id,
            Err(XError::Http { status, detail }) if status == 409 || detail.to_lowercase().contains("duplicate") => {
                tracing::info!("{ev} subscription for {user_id} already exists");
                String::new()
            }
            Err(e) => return Err(e),
        };
        out.push(Subscription { id, event_type: ev.to_string(), user_id: user_id.to_string(), tag: Some(TAG.into()) });
    }
    Ok(out)
}

#[derive(Deserialize)]
struct Envelope {
    data: Option<Event>,
    #[serde(default)]
    errors: Vec<Value>,
}

#[derive(Deserialize)]
struct Event {
    event_type: String,
    #[serde(default)]
    filter: Value,
    payload: Option<Post>,
    #[serde(default)]
    includes: Includes,
}

/// The mention in one stream line, if it is a mention or reply event for `bot_id`.
/// Keep-alives, other events and errors yield nothing.
pub fn mention_in(line: &str, bot_id: &str) -> Option<MentionRef> {
    let env: Envelope = match serde_json::from_str(line) {
        Ok(e) => e,
        Err(e) => {
            tracing::debug!("activity stream line not read ({e}): {}", line.chars().take(200).collect::<String>());
            return None;
        }
    };
    if !env.errors.is_empty() {
        let errors = serde_json::Value::Array(env.errors);
        tracing::warn!("activity stream reported: {errors}");
    }
    let ev = env.data?;
    if ev.event_type != MENTION && ev.event_type != REPLY {
        return None;
    }
    if ev.filter["user_id"].as_str().is_some_and(|u| u != bot_id) {
        return None;
    }
    Some(ev.payload?.into_mention(&ev.includes, false))
}

/// Why the stream stopped for good.
#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    /// X refused the Bearer token (401 or 403), or the app has no Activity API access.
    Refused(String),
    /// The receiver is gone (shutting down).
    Closed,
}

enum Drop {
    Closed,
    Lost(String),
}

async fn read(resp: &mut reqwest::Response, bot_id: &str, tx: &mpsc::Sender<MentionRef>) -> Drop {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let chunk = match tokio::time::timeout(STALL, resp.chunk()).await {
            Err(_) => return Drop::Lost(format!("no data or keep-alive for {} s", STALL.as_secs())),
            Ok(Err(e)) => return Drop::Lost(e.to_string()),
            Ok(Ok(None)) => return Drop::Lost("X closed the stream".into()),
            Ok(Ok(Some(c))) => c,
        };
        buf.extend_from_slice(&chunk);
        while let Some(end) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            if line.is_empty() {
                continue; // keep-alive
            }
            if let Some(m) = mention_in(line, bot_id) {
                if let Some(ms) = snowflake_ms(&m.id) {
                    tracing::info!("mention {} pushed {} ms after it was posted", m.id, pinmaker_popdex::ws::now_ms() - ms);
                }
                if tx.send(m).await.is_err() {
                    return Drop::Closed;
                }
            }
        }
        if buf.len() > 8 << 20 {
            return Drop::Lost("a line over 8 MB".into());
        }
    }
}

/// Holds the stream open and forwards each mention until a stop condition, reconnecting in
/// between with X's recommended backoff: linear from 250 ms (to 16 s) after a network drop,
/// doubling from 5 s (to 320 s) after an HTTP error, doubling from 60 s after a 429.
/// `on_state` is told when the stream connects and drops.
pub async fn run(base: &str, bearer: &str, bot_id: &str, tx: mpsc::Sender<MentionRef>, on_state: impl Fn(bool) + Send) -> Stop {
    let http = match reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).user_agent("pinmaker-mvp").build() {
        Ok(h) => h,
        Err(e) => return Stop::Refused(e.to_string()),
    };
    let url = format!("{}/2/activity/stream", base.trim_end_matches('/'));
    let mut lost_at_ms: Option<i64> = None;
    let mut wait = Duration::ZERO;
    loop {
        // on the first connection the start-up poll covers the recent past instead
        let backfill = lost_at_ms.map(|t| ((pinmaker_popdex::ws::now_ms() - t) / 60_000 + 1).clamp(1, 5));
        let mut rb = http.get(&url).bearer_auth(bearer);
        if let Some(b) = backfill {
            rb = rb.query(&[("backfill_minutes", b)]);
        }
        match rb.send().await {
            Ok(mut resp) if resp.status().is_success() => {
                tracing::info!("activity stream connected{}", backfill.map(|b| format!(" with {b} min of backfill")).unwrap_or_default());
                on_state(true);
                let opened = Instant::now();
                let why = read(&mut resp, bot_id, &tx).await;
                on_state(false);
                match why {
                    Drop::Closed => return Stop::Closed,
                    Drop::Lost(e) => tracing::warn!("activity stream dropped: {e}"),
                }
                lost_at_ms = Some(pinmaker_popdex::ws::now_ms());
                if opened.elapsed() > Duration::from_secs(60) {
                    wait = Duration::ZERO;
                }
                wait = (wait + Duration::from_millis(250)).min(Duration::from_secs(16));
            }
            Ok(resp) => {
                let status = resp.status().as_u16();
                let body = resp.text().await.unwrap_or_default();
                let why = format!("HTTP {status}: {}", xapi::detail(&body));
                tracing::warn!("activity stream refused: {why}");
                wait = match status {
                    401 | 403 => return Stop::Refused(why),
                    429 => (wait * 2).clamp(Duration::from_secs(60), Duration::from_secs(900)),
                    _ => (wait * 2).clamp(Duration::from_secs(5), Duration::from_secs(320)),
                };
            }
            Err(e) => {
                tracing::warn!("activity stream connect failed: {e}");
                wait = (wait + Duration::from_millis(250)).min(Duration::from_secs(16));
            }
        }
        if tx.is_closed() {
            return Stop::Closed;
        }
        tokio::time::sleep(wait).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_mention_and_reply_events_and_ignores_the_rest() {
        let ev = r#"{"data":{"event_uuid":"1","created_at":"2026-11-27T10:00:00.000Z","filter":{"user_id":"7"},"event_type":"post.mention.create","tag":"pinmaker-mvp",
            "payload":{"id":"1900000000000000001","text":"@PinBot long btc 20$","author_id":"111","created_at":"2026-11-27T10:00:00.000Z","entities":{"mentions":[]}},
            "includes":{"users":[{"id":"111","username":"ana"}]}}}"#;
        let m = mention_in(ev, "7").unwrap();
        assert_eq!(
            (m.id.as_str(), m.author_id.as_str(), m.author_handle.as_str(), m.text.as_str()),
            ("1900000000000000001", "111", "ana", "@PinBot long btc 20$")
        );
        assert_eq!(m.created_secs, Some(1_741_830_274), "the time comes from the post id");
        assert!(!m.repost && !m.full_text, "a stream text without note text may be cut short");

        let reply = ev.replace("post.mention.create", "post.reply.create");
        assert!(mention_in(&reply, "7").is_some(), "a reply addressed to the bot counts");
        assert!(mention_in(&ev.replace("post.mention.create", "profile.update.bio"), "7").is_none());
        assert!(mention_in(ev, "8").is_none(), "another account's subscription");
        let repost = ev.replace(r#""entities""#, r#""referenced_tweets":[{"type":"retweeted","id":"5"}],"entities""#);
        assert!(mention_in(&repost, "7").unwrap().repost);
        assert!(mention_in(r#"{"errors":[{"title":"ConnectionException"}]}"#, "7").is_none());
        assert!(mention_in("not json", "7").is_none());
    }
}
