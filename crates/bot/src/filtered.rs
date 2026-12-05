//! Real-time trades through X's Filtered Stream, the default source. X filters by *who*, the
//! bot filters by *what*: the rule delivers every post that mentions the bot from a user who can
//! trade (`from:<id>`), minus reposts and quotes, and the parser decides whether it is a trade.
//! No keywords, so turbo tokens (`l10b50`), every market code and every new PopDEX market get
//! through; strangers, reposts and quotes are never delivered and cost nothing. A registered
//! user's mention that is not a trade is delivered ($0.005) and gets no reply.
//!
//! - Rules may be 1,024 characters on pay-per-use, and 1,000 rules are allowed: about 34
//!   authors per rule (user ids, which never change), so about 34,000 users. The groups stay
//!   stable (`regroup`): a sign-up joins the first rule with room and a leave edits only its
//!   rule, so one change touches one rule. Users follow the rules (`RuleBook`) without a restart.
//! - The stream has no backfill on pay-per-use (Enterprise only). After a drop, and at start,
//!   recent search (`GET /2/tweets/search/recent`, 512 characters a query) covers the gap with
//!   the same filter, each rule split into queries that fit (`Coverage`). Someone who was just
//!   added gets one search of their own a little later, for posts made while X applied the rule.
//! - Delivery: `GET /2/tweets/search/stream` (`push.rs`), the app's Bearer token. X gives its
//!   P99 delay as about 4 to 5 s.

use std::collections::HashSet;
use std::sync::RwLock;

use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::mentions::MentionRef;
use crate::push::{self, Feed, Link, Stop};
use crate::xapi::{Includes, Post, XApi, XError};

/// The tag on this bot's rules. Any rule whose tag starts with `TAG_PREFIX` is this bot's.
pub const TAG_PREFIX: &str = "bot";
pub const TAG: &str = "bot trades";
/// The longest Filtered Stream rule on pay-per-use.
pub const MAX_RULE: usize = 1_024;
/// The longest recent search query on pay-per-use (the catch-up search).
pub const MAX_QUERY: usize = 512;

fn head(handle: &str) -> String {
    format!("@{handle} -is:retweet -is:quote")
}

fn text(head: &str, ids: &[String]) -> String {
    let from: Vec<String> = ids.iter().map(|id| format!("from:{id}")).collect();
    format!("{head} ({})", from.join(" OR "))
}

/// `ids` split into groups whose text fits in `max` characters, in order.
fn pack(head: &str, ids: &[String], max: usize) -> Result<Vec<Vec<String>>, String> {
    let mut out: Vec<Vec<String>> = Vec::new();
    for id in ids {
        if out.last_mut().is_some_and(|g| {
            g.push(id.clone());
            let fits = text(head, g).len() <= max;
            if !fits {
                g.pop();
            }
            fits
        }) {
            continue;
        }
        if text(head, std::slice::from_ref(id)).len() > max {
            return Err(format!("a rule for {id} would be over {max} characters"));
        }
        out.push(vec![id.clone()]);
    }
    Ok(out)
}

/// The author groups for `authors`, keeping `current` stable: an author who stays keeps their
/// group, a new one joins the first group with room (or a new group), empty groups go. So a
/// sign-up or a leave changes one rule, not all of them.
pub fn regroup(handle: &str, current: &[Vec<String>], authors: &[String]) -> Result<Vec<Vec<String>>, String> {
    let wanted: HashSet<&String> = authors.iter().collect();
    let mut groups: Vec<Vec<String>> = current.iter().map(|g| g.iter().filter(|id| wanted.contains(id)).cloned().collect()).collect();
    let placed: HashSet<String> = groups.iter().flatten().cloned().collect();
    let mut new: Vec<String> = authors.iter().filter(|id| !placed.contains(*id)).cloned().collect();
    new.sort();
    new.dedup();
    let h = head(handle);
    'next: for id in new {
        for g in groups.iter_mut() {
            g.push(id.clone());
            if text(&h, g).len() <= MAX_RULE {
                continue 'next;
            }
            g.pop();
        }
        groups.extend(pack(&h, std::slice::from_ref(&id), MAX_RULE)?);
    }
    groups.retain(|g| !g.is_empty());
    Ok(groups)
}

/// The rule texts for `authors`, packed from scratch. No authors, no rules.
pub fn rules(handle: &str, authors: &[String]) -> Result<Vec<String>, String> {
    let h = head(handle);
    Ok(regroup(handle, &[], authors)?.iter().map(|g| text(&h, g)).collect())
}

/// The catch-up queries for these groups: the same filter, each group split to fit a search.
pub fn queries(handle: &str, groups: &[Vec<String>]) -> Result<Vec<String>, String> {
    let h = head(handle);
    let mut out = Vec::new();
    for g in groups {
        out.extend(pack(&h, g, MAX_QUERY)?.iter().map(|q| text(&h, q)));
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
    groups: RwLock<Vec<Vec<String>>>,
    wanted: RwLock<Vec<(String, String)>>,
    ids: RwLock<HashSet<String>>,
}

impl RuleBook {
    pub fn new(handle: &str) -> Self {
        Self { handle: handle.to_string(), groups: RwLock::default(), wanted: RwLock::default(), ids: RwLock::default() }
    }

    /// The catch-up queries for everyone (each rule split to fit a search).
    pub fn queries(&self) -> Vec<String> {
        queries(&self.handle, &self.groups.read().expect("rules lock")).unwrap_or_default()
    }

    /// The catch-up queries for these authors only.
    pub fn queries_for(&self, authors: &[String]) -> Vec<String> {
        let mut ids = authors.to_vec();
        ids.sort();
        queries(&self.handle, &[ids]).unwrap_or_default()
    }

    pub fn is_ours(&self, rule_id: &str) -> bool {
        self.ids.read().expect("rules lock").contains(rule_id)
    }

    /// Sets the rules for `authors` (everyone who can trade now), changing as few rules as
    /// possible. Nobody ready, no rules. Returns how many rules there are and who was added.
    pub async fn refresh(&self, x: &XApi, authors: &[String]) -> Result<(usize, Vec<String>), String> {
        let before: HashSet<String> = self.groups.read().expect("rules lock").iter().flatten().cloned().collect();
        let groups = regroup(&self.handle, &self.groups.read().expect("rules lock"), authors)?;
        let h = head(&self.handle);
        let wanted: Vec<(String, String)> = groups.iter().map(|g| (text(&h, g), TAG.to_string())).collect();
        let ids = sync(x, &wanted).await.map_err(|e| e.to_string())?;
        let added: Vec<String> = groups.iter().flatten().filter(|id| !before.contains(*id)).cloned().collect();
        let n = wanted.len();
        *self.groups.write().expect("rules lock") = groups;
        *self.wanted.write().expect("rules lock") = wanted;
        *self.ids.write().expect("rules lock") = ids;
        Ok((n, added))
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
            tracing::warn!("filtered stream line not read ({e}): {}", line.chars().take(200).collect::<String>());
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
    if !ours && env.data.is_some() {
        // never silent: a post the bot drops here is a post the search must catch
        let rules: Vec<String> = env.matching_rules.iter().map(|r| r["id"].to_string()).collect();
        tracing::warn!("filtered stream delivered a post matched only by rule(s) {} this bot does not hold; left to the search", rules.join(", "));
    }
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
/// Besides the gaps (the start, a drop), the search keeps watching while the stream is up: a
/// stream can stay connected and still not deliver a post, and that must never lose a trade.
/// The claim log handles a post the stream and the search both bring exactly once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coverage {
    /// Posts from this time on (seconds) may have been missed.
    gap_from: Option<i64>,
    /// The stream has been connected since this time.
    up_since: Option<i64>,
    /// What the last successful search could see (seconds): the safety net goes on from here.
    watched_to: Option<i64>,
}

impl Coverage {
    /// On start nothing has been seen since `from_secs`.
    pub fn starting(from_secs: i64) -> Self {
        Self { gap_from: Some(from_secs), up_since: None, watched_to: None }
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

    /// Where a catch-up search at `now_secs` should start: the earlier of a gap and what the
    /// last search saw, once that is old enough for X to have indexed what follows.
    pub fn pending(&self, now_secs: i64) -> Option<i64> {
        let from = match (self.gap_from, self.watched_to) {
            (Some(gap), Some(seen)) => gap.min(seen),
            (gap, seen) => gap.or(seen)?,
        };
        (from < now_secs - SEARCH_LAG_SECS).then_some(from)
    }

    /// A catch-up search that started at `round_secs` succeeded. It saw posts up to about
    /// `round_secs - SEARCH_LAG_SECS` (the next one starts there, overlapping what X may not
    /// have indexed yet); if the stream has been up since before that, the gap is closed.
    pub fn searched(&mut self, round_secs: i64) {
        let seen_to = round_secs - SEARCH_LAG_SECS;
        self.watched_to = Some(seen_to);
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
    fn a_stream_line_with_empty_objects_is_read() {
        // as the Filtered Stream sends a short post on 2026-12-04: fields that do not apply are
        // empty objects, which used to make every delivered post unreadable
        let line = r#"{"data":{"article":{},"author_id":"111","created_at":"2026-12-04T16:17:14.000Z","edit_history_tweet_ids":["2128886353337467066"],
            "entities":{"cashtags":[{"start":0,"end":4,"tag":"BTC"}],"mentions":[{"start":0,"end":12,"username":"BigAccount_","id":"555"},{"start":13,"end":21,"username":"pinsbot","id":"999"}]},
            "id":"2128886353337467066","in_reply_to_user_id":"555","note_tweet":{},"referenced_tweets":[{"type":"replied_to","id":"2128871999451590734"}],
            "text":"@BigAccount_ @pinsbot l7b500"},"includes":{"users":[{"id":"111","name":"Ana","username":"ana"}]},
            "matching_rules":[{"id":"2128876604277538816","tag":"bot trades"}]}"#;
        let book = RuleBook::new("pinsbot");
        book.set(vec![], HashSet::from(["2128876604277538816".to_string()]));
        let m = mention_in(line, &book).expect("read, and ours");
        assert_eq!((m.text.as_str(), m.author_handle.as_str(), m.full_text), ("@BigAccount_ @pinsbot l7b500", "ana", true));
        assert_eq!(
            mention_in(&line.replace("\"note_tweet\":{}", "\"note_tweet\":{\"text\":\"@pinsbot l2e40 (long note)\"}"), &book).unwrap().text,
            "@pinsbot l2e40 (long note)",
            "a real note is the whole post"
        );
    }

    fn ids(range: std::ops::Range<u64>) -> Vec<String> {
        range.map(|i| (1_900_000_000_000_000_000_u64 + i).to_string()).collect()
    }

    #[test]
    fn rules_carry_no_keywords_and_cover_every_author_once() {
        let authors = ids(0..100);
        let r = rules("PinBot", &authors).unwrap();
        assert_eq!(r.len(), 3, "about 34 authors a rule");
        assert!(r.iter().all(|x| x.len() <= MAX_RULE));
        for a in &authors {
            assert_eq!(r.iter().filter(|x| x.contains(&format!("from:{a}"))).count(), 1, "{a} is in exactly one rule");
        }
        assert!(r[0].starts_with("@PinBot -is:retweet -is:quote (from:"), "who, not what: {}", r[0]);
        assert_eq!(rules("PinBot", &authors).unwrap(), r, "the same list gives the same rules, so a restart changes nothing");
        assert!(rules("PinBot", &[]).unwrap().is_empty(), "nobody ready, no rules");
    }

    #[test]
    fn a_sign_up_or_a_leave_changes_one_rule() {
        let authors = ids(0..100);
        let before = regroup("PinBot", &[], &authors).unwrap();
        let mut more = authors.clone();
        more.push(ids(500..501)[0].clone());
        let after = regroup("PinBot", &before, &more).unwrap();
        assert_eq!(after.iter().zip(&before).filter(|(a, b)| a != b).count() + after.len() - before.len(), 1, "one group changed or one added");
        let mut fewer = authors.clone();
        fewer.remove(5);
        let after = regroup("PinBot", &before, &fewer).unwrap();
        assert_eq!(after.iter().zip(&before).filter(|(a, b)| a != b).count(), 1, "only the leaver's group changed");
    }

    #[test]
    fn catch_up_queries_fit_a_search() {
        let groups = regroup("PinBot", &[], &ids(0..100)).unwrap();
        let q = queries("PinBot", &groups).unwrap();
        assert!(q.iter().all(|x| x.len() <= MAX_QUERY) && q.len() >= 6, "{} queries", q.len());
        let all: usize = q.iter().map(|x| x.matches("from:").count()).sum();
        assert_eq!(all, 100);
    }

    #[test]
    fn only_posts_our_rules_matched_are_read() {
        let ours = RuleBook::new("PinBot");
        ours.set(vec![], ["r1".to_string()].into());
        let line = r#"{"data":{"id":"1900000000000000001","text":"@PinBot long btc 20$","author_id":"111","edit_history_tweet_ids":["1900000000000000001"]},
            "includes":{"users":[{"id":"111","username":"ana"}]},"matching_rules":[{"id":"r1","tag":"bot trades"}]}"#;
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
        // the gap is closed, but a connected stream can still miss a post: the search keeps watching
        assert_eq!(c.pending(1_699), None, "nothing X has indexed yet");
        assert_eq!(c.pending(1_731), Some(1_670), "the safety net goes on from what the last search saw");
        c.searched(1_731);
        assert_eq!(c.pending(1_762), Some(1_701), "each round overlaps what X may not have indexed");
        c.searched(1_990);
        c.link(Link::Down { alive_ms: 2_000_000 }, 2_001);
        assert_eq!(c.pending(2_001), Some(1_960), "a drop: searched from the earlier of what the search saw and the last byte");
        c.link(Link::Down { alive_ms: 2_100_000 }, 2_101);
        assert_eq!(c.pending(2_200), Some(1_960), "a second drop keeps the earlier start");
    }
}
