//! Real-time trades through X's Filtered Stream, the default source. X applies the rules
//! before delivery, so the only posts ever delivered, and so ever billed, are trades: posts
//! that mention the bot, contain an action word (`long`, `short`, `close`) **and** a market
//! the parser reads, and come from a user who can trade (`from:<id>`), minus reposts and
//! quotes. Users link X on the site, so no other post is ever needed. With the local model
//! on, an action word **or** a market is enough ([`Match::Either`]), so the model can fill the
//! other.
//!
//! Chatter, questions, strangers and reposts are never read and cost nothing. The rules follow
//! the users (`RuleBook`): someone who finishes setup is added, someone who leaves is removed,
//! without a restart.
//!
//! - Rules are kept within 512 characters (X's limit for a recent search query on
//!   self-serve; a rule may be 1,024), so the same text serves the catch-up search. About 10
//!   authors fit in one rule; pay-per-use allows 1,000 rules.
//! - The stream has no backfill on pay-per-use (Enterprise only). After a drop, and at
//!   start, recent search (`GET /2/tweets/search/recent`) with the same rules covers the gap,
//!   so chatter is not read there either. `Coverage` tracks the gap.
//! - Delivery: `GET /2/tweets/search/stream` (`push.rs`), the app's Bearer token. X gives
//!   its P99 delay as about 4 to 5 s.

use std::collections::HashSet;
use std::sync::RwLock;

use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::command::ACTION_WORDS;
use crate::markets::Market;
use crate::mentions::MentionRef;
use crate::push::{self, Feed, Link, Stop};
use crate::xapi::{Includes, Post, XApi, XError};

/// The tag on this bot's rules. Any rule whose tag starts with `TAG_PREFIX` is this bot's.
pub const TAG_PREFIX: &str = "redart";
pub const TAG: &str = "redart trades";
/// The longest rule, so it also works as a recent search query on self-serve.
pub const MAX_RULE: usize = 512;

/// What a post must contain to be delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Match {
    /// An action word and a market: only posts that can run as written (the default).
    ActionAndMarket,
    /// An action word or a market: posts missing one of them too, for the local model to
    /// fill (only when `REDART_MODEL_URL` is set).
    Either,
}

fn any_of(words: &[&str]) -> String {
    let quoted: Vec<String> =
        words.iter().map(|w| if w.chars().all(|c| c.is_ascii_alphanumeric() || c == '$') { w.to_string() } else { format!("\"{w}\"") }).collect();
    format!("({})", quoted.join(" OR "))
}

/// The trade rules for `handle` and `authors`: one shared head, the authors split across as
/// many rules as needed. No authors, no rules.
pub fn rules(handle: &str, authors: &[String], need: Match) -> Result<Vec<String>, String> {
    let words = match need {
        Match::ActionAndMarket => format!("{} {}", any_of(&ACTION_WORDS), any_of(&Market::WORDS)),
        Match::Either => any_of(&ACTION_WORDS.iter().chain(Market::WORDS.iter()).copied().collect::<Vec<_>>()),
    };
    let head = format!("@{handle} {words} -is:retweet -is:quote");
    let rule = |from: &[String]| format!("{head} ({})", from.join(" OR "));
    let mut ids: Vec<&String> = authors.iter().collect();
    ids.sort();
    let mut out = Vec::new();
    let mut group: Vec<String> = Vec::new();
    for id in ids {
        group.push(format!("from:{id}"));
        if rule(&group).len() > MAX_RULE {
            let last = group.pop().unwrap_or_default();
            if group.is_empty() {
                return Err(format!("a Filtered Stream rule for {id} would be over {MAX_RULE} characters"));
            }
            out.push(rule(&group));
            group = vec![last];
        }
    }
    if !group.is_empty() {
        out.push(rule(&group));
    }
    Ok(out)
}

fn ours(tag: &Option<String>) -> bool {
    tag.as_deref().is_some_and(|t| t.starts_with(TAG_PREFIX))
}

/// Makes the app's rules carry exactly `wanted` (value, tag): adds what is missing, then
/// deletes this bot's stale rules. Other rules are left alone, with a warning: what they match
/// is delivered and billed too, and ignored here. Returns the ids of the rules that carry
/// `wanted`.
pub async fn sync(x: &XApi, wanted: &[(String, String)]) -> Result<HashSet<String>, XError> {
    let have = x.stream_rules().await?;
    let wanted_value = |v: &String| wanted.iter().any(|(w, _)| w == v);
    let mut ids: HashSet<String> = have.iter().filter(|(_, v, _)| wanted_value(v)).map(|(id, _, _)| id.clone()).collect();
    let missing: Vec<(String, String)> = wanted.iter().filter(|(w, _)| !have.iter().any(|(_, v, _)| v == w)).cloned().collect();
    if !missing.is_empty() {
        ids.extend(x.add_rules(&missing).await?);
    }
    let stale: Vec<String> = have.iter().filter(|(_, v, t)| !wanted_value(v) && ours(t)).map(|(id, _, _)| id.clone()).collect();
    if !stale.is_empty() {
        x.delete_rules(&stale).await?;
    }
    for (id, value, _) in have.iter().filter(|(_, v, t)| !wanted_value(v) && !ours(t)) {
        tracing::warn!("Filtered Stream rule {id} is not this bot's ({value}); what it matches is delivered and billed too, and ignored here");
    }
    Ok(ids)
}

/// The rules this bot wants now, and the ids X gave them.
pub struct RuleBook {
    handle: String,
    need: Match,
    wanted: RwLock<Vec<(String, String)>>,
    ids: RwLock<HashSet<String>>,
}

impl RuleBook {
    pub fn new(handle: &str, need: Match) -> Self {
        Self { handle: handle.to_string(), need, wanted: RwLock::default(), ids: RwLock::default() }
    }

    /// The rule texts, for the catch-up search.
    pub fn queries(&self) -> Vec<String> {
        self.wanted.read().expect("rules lock").iter().map(|(v, _)| v.clone()).collect()
    }

    pub fn is_ours(&self, rule_id: &str) -> bool {
        self.ids.read().expect("rules lock").contains(rule_id)
    }

    /// Sets the rules for `authors` (everyone who can trade now). Nobody ready, no rules.
    pub async fn refresh(&self, x: &XApi, authors: &[String]) -> Result<usize, String> {
        let wanted: Vec<(String, String)> = rules(&self.handle, authors, self.need)?.into_iter().map(|r| (r, TAG.to_string())).collect();
        let ids = sync(x, &wanted).await.map_err(|e| e.to_string())?;
        let n = wanted.len();
        *self.wanted.write().expect("rules lock") = wanted;
        *self.ids.write().expect("rules lock") = ids;
        Ok(n)
    }

    /// For tests: rules as if X had them under these ids.
    pub fn set(&self, wanted: Vec<(String, String)>, ids: HashSet<String>) {
        *self.wanted.write().expect("rules lock") = wanted;
        *self.ids.write().expect("rules lock") = ids;
    }
}

#[derive(Deserialize)]
struct Envelope {
    data: Option<Post>,
    #[serde(default)]
    includes: Includes,
    #[serde(default)]
    matching_rules: Vec<Value>,
    #[serde(default)]
    errors: Vec<Value>,
}

/// The post in one stream line, if one of this bot's rules matched it.
pub fn mention_in(line: &str, book: &RuleBook) -> Option<MentionRef> {
    let env: Envelope = match serde_json::from_str(line) {
        Ok(e) => e,
        Err(e) => {
            tracing::debug!("filtered stream line not read ({e}): {}", line.chars().take(200).collect::<String>());
            return None;
        }
    };
    if !env.errors.is_empty() {
        let errors = Value::Array(env.errors);
        tracing::warn!("filtered stream reported: {errors}");
    }
    let ours = env.matching_rules.iter().any(|r| {
        let id = r["id"].as_str().map(str::to_string).or_else(|| r["id"].as_u64().map(|n| n.to_string()));
        id.is_some_and(|id| book.is_ours(&id))
    });
    // the stream asks for the full text of long posts, so the text is the whole post
    ours.then(|| env.data.map(|p| p.into_mention(&env.includes, true))).flatten()
}

/// Holds the Filtered Stream open and forwards each post one of this bot's rules matched;
/// see `push::hold` for reconnects. There is no backfill on pay-per-use: the caller catches up
/// with recent search (`Coverage`).
pub async fn run(x: &XApi, bearer: &str, book: std::sync::Arc<RuleBook>, tx: mpsc::Sender<MentionRef>, on_link: impl Fn(Link)) -> Stop {
    let feed = Feed { name: "filtered stream", url: format!("{}/2/tweets/search/stream", x.base()), query: x.fields(), bearer, backfill: false };
    push::hold(feed, |line| mention_in(line, &book), tx, on_link).await
}

/// Recent search may not show a post the moment it is posted (X has to index it first), so a
/// search is trusted only up to 30 s before it ran, and only searches a stretch that ended
/// at least that long ago.
pub const SEARCH_LAG_SECS: i64 = 30;
/// A drop is searched from a little before the last byte the stream sent.
const MARGIN_SECS: i64 = 10;

/// Which stretch of time may hold trades the stream did not deliver, for the catch-up search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coverage {
    /// Posts from this time on (seconds) may have been missed.
    gap_from: Option<i64>,
    /// The stream has delivered everything since this time.
    up_since: Option<i64>,
}

impl Coverage {
    /// On start nothing has been seen since `from_secs`.
    pub fn starting(from_secs: i64) -> Self {
        Self { gap_from: Some(from_secs), up_since: None }
    }

    pub fn link(&mut self, link: Link, now_secs: i64) {
        match link {
            Link::Up => self.up_since = Some(now_secs),
            Link::Down { alive_ms } => {
                self.up_since = None;
                self.gap_from.get_or_insert(alive_ms / 1000 - MARGIN_SECS);
            }
        }
    }

    /// Where a catch-up search at `now_secs` should start, when one is needed and the gap
    /// is old enough to search.
    pub fn pending(&self, now_secs: i64) -> Option<i64> {
        self.gap_from.filter(|from| *from < now_secs - SEARCH_LAG_SECS)
    }

    /// A catch-up search that started at `round_secs` succeeded. It saw posts up to about
    /// `round_secs - SEARCH_LAG_SECS`; if the stream has been up since before that, the gap
    /// is closed.
    pub fn searched(&mut self, round_secs: i64) {
        let seen_to = round_secs - SEARCH_LAG_SECS;
        match (self.gap_from, self.up_since) {
            (_, Some(up)) if up <= seen_to => self.gap_from = None,
            (Some(from), _) => self.gap_from = Some(from.max(seen_to)),
            (None, _) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_fit_the_search_limit_and_cover_every_author() {
        let authors: Vec<String> = (0..100).map(|i| format!("{}", 1_900_000_000_000_000_000_u64 + i)).collect();
        let r = rules("PinBot", &authors, Match::ActionAndMarket).unwrap();
        assert!(r.len() >= 5 && r.len() <= 10, "{} rules", r.len());
        assert!(r.iter().all(|x| x.len() <= MAX_RULE));
        for a in &authors {
            assert_eq!(r.iter().filter(|x| x.contains(&format!("from:{a}"))).count(), 1, "{a} is in exactly one rule");
        }
        let first = &r[0];
        assert!(first.starts_with("@PinBot (long OR short OR close) (btc OR bitcoin OR "), "an action word and a market: {first}");
        assert!(first.contains("\"s&p\"") && first.contains("$btc") && first.contains("-is:retweet -is:quote"), "{first}");
        assert_eq!(rules("PinBot", &authors, Match::ActionAndMarket).unwrap(), r, "the same list gives the same rules, so a restart changes nothing");
        assert!(rules("PinBot", &[], Match::ActionAndMarket).unwrap().is_empty(), "nobody ready, no rules");
        let loose = rules("PinBot", &authors[..1], Match::Either).unwrap();
        assert!(loose[0].starts_with("@PinBot (long OR short OR close OR btc OR "), "with the model, either is enough: {}", loose[0]);
    }

    #[test]
    fn only_posts_our_rules_matched_are_read() {
        let ours = RuleBook::new("PinBot", Match::ActionAndMarket);
        ours.set(vec![], ["r1".to_string()].into());
        let line = r#"{"data":{"id":"1900000000000000001","text":"@PinBot long btc 20$","author_id":"111","edit_history_tweet_ids":["1900000000000000001"]},
            "includes":{"users":[{"id":"111","username":"ana"}]},"matching_rules":[{"id":"r1","tag":"redart trades"}]}"#;
        let m = mention_in(line, &ours).unwrap();
        assert_eq!((m.author_id.as_str(), m.author_handle.as_str(), m.full_text), ("111", "ana", true));
        assert!(mention_in(&line.replace(r#""id":"r1""#, r#""id":"other""#), &ours).is_none(), "another rule's match");
        assert!(mention_in(r#"{"errors":[{"title":"operational-disconnect"}]}"#, &ours).is_none());
    }

    #[test]
    fn the_gap_closes_once_search_and_stream_overlap() {
        let mut c = Coverage::starting(1_000);
        assert_eq!(c.pending(1_600), Some(1_000), "on start the last minutes are searched");
        c.searched(1_600);
        assert_eq!(c.pending(1_631), Some(1_570), "the stream is not up: keep searching from what the search could see");
        c.link(Link::Up, 1_620);
        c.searched(1_640);
        assert_eq!(c.pending(1_700), Some(1_610), "the stream is up, but not yet since before what the search saw");
        c.searched(1_700);
        assert_eq!(c.pending(1_800), None, "closed: nothing is searched while the stream is up");
        c.link(Link::Down { alive_ms: 2_000_000 }, 2_001);
        assert_eq!(c.pending(2_001), None, "too fresh to search yet");
        assert_eq!(c.pending(2_030), Some(1_990), "a drop is searched from just before the last byte");
        c.link(Link::Down { alive_ms: 2_100_000 }, 2_101);
        assert_eq!(c.pending(2_200), Some(1_990), "a second drop keeps the earlier start");
    }
}
