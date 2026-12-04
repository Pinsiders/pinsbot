//! Real-time mentions through the X Activity API (XAA): X pushes each event the moment it
//! happens, so nothing is polled on the fast path.
//!
//! - Subscriptions: `post.mention.create` (the bot's handle in a post's text) and, unless
//!   `MVP_STREAM_REPLIES=off`, `post.reply.create` (a reply addressed to the bot; X does not
//!   count the automatic "Replying to" handles as a mention). Both filter on the bot's user
//!   id. They are private events, so they are created with the bot's own user token. They
//!   never expire and are reused on the next start (matched by event type and user id).
//! - Delivery: the persistent HTTP stream `GET /2/activity/stream` (`push.rs`), with the
//!   app's Bearer token.
//! - After a drop, the reconnect asks for the minutes missed (`backfill_minutes`, 1 to 5);
//!   the backstop poll covers anything longer. Repeats are dropped by the claim log.
//! - Billing: every delivered post event is billed as a post read (pay-per-use, checked
//!   2026-11-26), whoever wrote it and whatever it says: the Activity API cannot filter by
//!   author or words. The Filtered Stream (`filtered.rs`) can, which is why it is the
//!   default source.
//!
//! Event shape (X's event payload reference): `{"data": {"event_type", "filter": {"user_id"},
//! "tag", "payload": <post>, "includes": {"users": [...]}}}`.

use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::mentions::MentionRef;
use crate::push::{self, Feed, Link, Stop};
use crate::xapi::{Includes, Post, Subscription, XApi, XError};

/// The tag on this bot's subscriptions.
pub const TAG: &str = "pinmaker-mvp";
pub const MENTION: &str = "post.mention.create";
pub const REPLY: &str = "post.reply.create";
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

/// Holds the Activity API stream open and forwards each mention or reply event for
/// `bot_id`; see `push::hold` for reconnects. After a drop the reconnect asks for the
/// minutes missed.
pub async fn run(base: &str, bearer: &str, bot_id: &str, tx: mpsc::Sender<MentionRef>, on_link: impl Fn(Link)) -> Stop {
    let feed = Feed { name: "activity stream", url: format!("{}/2/activity/stream", base.trim_end_matches('/')), query: vec![], bearer, backfill: true };
    push::hold(feed, |line| mention_in(line, bot_id), tx, on_link).await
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
