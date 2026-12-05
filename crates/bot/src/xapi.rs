//! The official X API v2: the only X service this MVP talks to. It reads mentions, reads a
//! post when needed, manages the Activity API subscriptions and posts the reply. The
//! real-time stream itself is in `activity.rs`.
//!
//! | Call | Endpoint | Auth |
//! |---|---|---|
//! | Who the keys belong to (start-up) | `GET /2/users/me` | bot user (OAuth 1.0a) |
//! | Mentions, the backstop poll | `GET /2/users/:id/mentions` | bot user |
//! | One post, only when a delivered text is not a complete command | `GET /2/tweets/:id` | bot user |
//! | List subscriptions | `GET /2/activity/subscriptions` | app (Bearer) |
//! | Subscribe to mentions and replies (private events need user context) | `POST /2/activity/subscriptions` | bot user |
//! | Reply | `POST /2/tweets` | bot user |
//! | Filtered Stream rules | `GET`, `POST /2/tweets/search/stream/rules` | app |
//! | Catch-up after a stream drop, same filter as the rules | `GET /2/tweets/search/recent` | app |
//!
//! Field names: X's guides say `tweet.fields` and `referenced_tweets`, while its generated
//! reference says `post.fields` and `referenced_posts`. Requests use the guides' names and
//! switch once if X refuses them; responses are read under either name.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::mentions::{MentionRef, format_time, parse_time, snowflake_secs};
use crate::oauth1::{self, Credentials};

pub const API_BASE: &str = "https://api.x.com";

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum XError {
    #[error("X refused the credentials: {0}")]
    Unauthorized(String),
    /// Includes "you may not reply to this post" and a missing API access level.
    #[error("X refused: {0}")]
    Forbidden(String),
    #[error("rate limited by X")]
    RateLimited { reset_ms: Option<i64> },
    #[error("X returned {status}: {detail}")]
    Http { status: u16, detail: String },
    #[error("network: {0}")]
    Network(String),
    #[error("unexpected response from X: {0}")]
    Decode(String),
}

/// The words X put in an error body: `detail`, `errors[0].message`, `title` or `message`.
pub(crate) fn detail(body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let pick = |x: &Value| x.as_str().map(str::to_string);
    pick(&v["detail"])
        .or_else(|| pick(&v["errors"][0]["message"]))
        .or_else(|| pick(&v["errors"][0]["detail"]))
        .or_else(|| pick(&v["title"]))
        .or_else(|| pick(&v["message"]))
        .unwrap_or_else(|| body.chars().take(200).collect())
}

/// Where a mentions read starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Since {
    /// Strictly newer than this post id (the cursor after the first read).
    Id(String),
    /// Posted at or after this time, in seconds (first start: nothing older is fetched or
    /// paid for).
    Time(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Auth {
    /// The bot account's OAuth 1.0a keys.
    User,
    /// The app's Bearer token.
    App,
}

/// A post as X API v2 returns it, in a page, a lookup or an Activity API event payload.
#[derive(Debug, Deserialize)]
pub(crate) struct Post {
    id: String,
    #[serde(default)]
    text: String,
    author_id: Option<String>,
    created_at: Option<String>,
    #[serde(default, alias = "referenced_posts")]
    referenced_tweets: Vec<Ref>,
    #[serde(alias = "note_post")]
    note_tweet: Option<Note>,
    /// Every version of the post, oldest first: an edit's first id is not its own.
    #[serde(default, alias = "edit_history_post_ids")]
    edit_history_tweet_ids: Vec<String>,
    in_reply_to_user_id: Option<String>,
    #[serde(default)]
    entities: Entities,
}

#[derive(Debug, Deserialize)]
struct Ref {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Debug, Default, Deserialize)]
struct Entities {
    #[serde(default)]
    mentions: Vec<Mention>,
}

#[derive(Debug, Deserialize)]
struct Mention {
    id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Note {
    /// The Filtered Stream sends fields that do not apply as empty objects (`"note_tweet":
    /// {}`, `"article": {}`), so a note may come without text: then it is no note at all.
    #[serde(default)]
    text: String,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct Includes {
    #[serde(default)]
    users: Vec<User>,
}

#[derive(Debug, Deserialize)]
struct User {
    id: Option<String>,
    #[serde(default)]
    username: String,
}

impl Post {
    /// `asked_for_notes`: the request asked for `note_tweet`, so the text is the whole post
    /// whether or not one came back.
    pub(crate) fn into_mention(self, includes: &Includes, asked_for_notes: bool) -> MentionRef {
        let note = self.note_tweet.map(|n| n.text).filter(|t| !t.trim().is_empty());
        let author_id = self.author_id.unwrap_or_default();
        let author_handle = includes.users.iter().find(|u| u.id.as_deref() == Some(author_id.as_str())).map(|u| u.username.clone()).unwrap_or_default();
        let mut others: Vec<String> = self.entities.mentions.iter().filter_map(|m| m.id.clone()).chain(self.in_reply_to_user_id.clone()).collect();
        others.retain(|id| !id.is_empty() && *id != author_id);
        others.sort();
        others.dedup();
        MentionRef {
            repost: self.referenced_tweets.iter().any(|r| r.kind == "retweeted") || self.text.starts_with("RT @"),
            quote: self.referenced_tweets.iter().any(|r| r.kind == "quoted"),
            edited: self.edit_history_tweet_ids.first().is_some_and(|first| *first != self.id),
            others,
            full_text: asked_for_notes || note.is_some(),
            created_secs: snowflake_secs(&self.id).or_else(|| self.created_at.as_deref().and_then(parse_time)),
            text: note.unwrap_or(self.text),
            author_id,
            author_handle,
            id: self.id,
        }
    }
}

#[derive(Debug, Deserialize)]
struct Page {
    #[serde(default)]
    data: Vec<Post>,
    #[serde(default)]
    includes: Includes,
    #[serde(default)]
    meta: Meta,
}

#[derive(Debug, Default, Deserialize)]
struct Meta {
    next_token: Option<String>,
}

/// Oldest first (ids are snowflakes: a longer id is newer), each id once.
fn oldest_first(mut posts: Vec<MentionRef>) -> Vec<MentionRef> {
    posts.sort_by(|a, b| (a.id.len(), &a.id).cmp(&(b.id.len(), &b.id)));
    posts.dedup_by(|a, b| a.id == b.id);
    posts
}

/// One Activity API subscription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subscription {
    pub id: String,
    pub event_type: String,
    pub user_id: String,
    pub tag: Option<String>,
}

fn subscription(v: &Value) -> Option<Subscription> {
    Some(Subscription {
        id: v["subscription_id"].as_str()?.to_string(),
        event_type: v["event_type"].as_str().unwrap_or_default().to_string(),
        user_id: v["filter"]["user_id"].as_str().unwrap_or_default().to_string(),
        tag: v["tag"].as_str().map(str::to_string),
    })
}

pub struct XApi {
    http: reqwest::Client,
    base: String,
    creds: Credentials,
    bearer: Option<String>,
    /// X refused `tweet.fields`: use the `post.*` names from now on.
    post_names: AtomicBool,
}

impl XApi {
    pub fn new(base: &str, creds: Credentials, bearer: Option<String>) -> Result<Self, String> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).user_agent("bot").build().map_err(|e| e.to_string())?;
        Ok(Self { http, base: base.trim_end_matches('/').to_string(), creds, bearer, post_names: AtomicBool::new(false) })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn bearer(&self) -> Option<&str> {
        self.bearer.as_deref()
    }

    async fn call(&self, method: Method, path: &str, query: &[(String, String)], body: Option<&Value>, auth: Auth) -> Result<Value, XError> {
        let url = format!("{}{path}", self.base);
        let header = match (auth, self.bearer.as_deref()) {
            (Auth::App, Some(token)) => format!("Bearer {token}"),
            (Auth::App, None) => return Err(XError::Unauthorized("no X_BEARER_TOKEN set".into())),
            (Auth::User, _) => oauth1::authorization(&self.creds, method.as_str(), &url, query, &oauth1::nonce(), bot_popdex::ws::now_ms() / 1000),
        };
        // the query string is built with the same encoding the signature used
        let full = if query.is_empty() {
            url
        } else {
            format!("{url}?{}", query.iter().map(|(k, v)| format!("{}={}", oauth1::encode(k), oauth1::encode(v))).collect::<Vec<_>>().join("&"))
        };
        let mut rb = self.http.request(method, &full).header(reqwest::header::AUTHORIZATION, header);
        if let Some(b) = body {
            rb = rb.json(b);
        }
        let resp = rb.send().await.map_err(|e| XError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let reset_ms = resp.headers().get("x-rate-limit-reset").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<i64>().ok()).map(|s| s * 1000);
        let text = resp.text().await.map_err(|e| XError::Network(e.to_string()))?;
        match status {
            200..=299 if text.trim().is_empty() => Ok(Value::Null),
            200..=299 => serde_json::from_str(&text).map_err(|e| XError::Decode(e.to_string())),
            401 => Err(XError::Unauthorized(detail(&text))),
            403 => Err(XError::Forbidden(detail(&text))),
            429 => Err(XError::RateLimited { reset_ms }),
            s => Err(XError::Http { status: s, detail: detail(&text) }),
        }
    }

    /// A GET that asks for post fields, retried once with the `post.*` names if X refuses the
    /// `tweet.*` ones.
    async fn get_posts(&self, path: &str, auth: Auth, query: impl Fn(bool) -> Vec<(String, String)>) -> Result<Value, XError> {
        let post = self.post_names.load(Ordering::Relaxed);
        match self.call(Method::GET, path, &query(post), None, auth).await {
            Err(XError::Http { status: 400, detail }) if !post && detail.contains("tweet") => {
                tracing::warn!("X refused tweet.* field names ({detail}); switching to post.*");
                self.post_names.store(true, Ordering::Relaxed);
                self.call(Method::GET, path, &query(true), None, auth).await
            }
            other => other,
        }
    }

    /// The post fields every read asks for (the full text of long posts included), under the
    /// names X currently takes.
    pub fn fields(&self) -> Vec<(String, String)> {
        Self::post_fields(self.post_names.load(Ordering::Relaxed))
    }

    fn post_fields(post_names: bool) -> Vec<(String, String)> {
        let (fields, list) = if post_names {
            ("post.fields", "created_at,author_id,referenced_posts,note_post,edit_history_post_ids,in_reply_to_user_id,entities")
        } else {
            ("tweet.fields", "created_at,author_id,referenced_tweets,note_tweet,edit_history_tweet_ids,in_reply_to_user_id,entities")
        };
        vec![(fields.into(), list.into()), ("expansions".into(), "author_id".into()), ("user.fields".into(), "username".into())]
    }

    /// The account the keys belong to: (user id, username).
    pub async fn me(&self) -> Result<(String, String), XError> {
        let v = self.call(Method::GET, "/2/users/me", &[], None, Auth::User).await?;
        match (v["data"]["id"].as_str(), v["data"]["username"].as_str()) {
            (Some(id), Some(u)) => Ok((id.to_string(), u.to_string())),
            _ => Err(XError::Decode("no id in /2/users/me".into())),
        }
    }

    /// Mentions of `user_id` newer than `since`, oldest first, reading at most `max_pages`
    /// pages of 100 (X returns newest first and pages backwards). Billed per post returned;
    /// an empty read costs nothing.
    pub async fn mentions(&self, user_id: &str, since: &Since, max_pages: usize) -> Result<Vec<MentionRef>, XError> {
        let path = format!("/2/users/{user_id}/mentions");
        let mut out: Vec<MentionRef> = Vec::new();
        let mut token: Option<String> = None;
        for _ in 0..max_pages.max(1) {
            let query = |post: bool| {
                let mut q = Self::post_fields(post);
                q.push(("max_results".into(), "100".into()));
                match since {
                    Since::Id(id) => q.push(("since_id".into(), id.clone())),
                    Since::Time(secs) => q.push(("start_time".into(), format_time(*secs))),
                }
                if let Some(t) = &token {
                    q.push(("pagination_token".into(), t.clone()));
                }
                q
            };
            let v = self.get_posts(&path, Auth::User, query).await?;
            let page: Page = serde_json::from_value(v).map_err(|e| XError::Decode(e.to_string()))?;
            out.extend(page.data.into_iter().map(|p| p.into_mention(&page.includes, true)));
            token = page.meta.next_token;
            if token.is_none() {
                break;
            }
        }
        Ok(oldest_first(out))
    }

    /// Posts matching `query` (search syntax, the same as a Filtered Stream rule) posted at or
    /// after `since_secs`, oldest first, at most `max_pages` pages of 100. Billed per post
    /// returned: posts the query does not match are never read or paid for.
    pub async fn search_recent(&self, query: &str, since_secs: i64, max_pages: usize) -> Result<Vec<MentionRef>, XError> {
        let mut out: Vec<MentionRef> = Vec::new();
        let mut token: Option<String> = None;
        for _ in 0..max_pages.max(1) {
            let q = |post: bool| {
                let mut q = Self::post_fields(post);
                q.extend([("query".into(), query.to_string()), ("max_results".into(), "100".into()), ("start_time".into(), format_time(since_secs))]);
                if let Some(t) = &token {
                    q.push(("next_token".into(), t.clone()));
                }
                q
            };
            let v = self.get_posts("/2/tweets/search/recent", Auth::App, q).await?;
            let page: Page = serde_json::from_value(v).map_err(|e| XError::Decode(e.to_string()))?;
            out.extend(page.data.into_iter().map(|p| p.into_mention(&page.includes, true)));
            token = page.meta.next_token;
            if token.is_none() {
                break;
            }
        }
        Ok(oldest_first(out))
    }

    /// The app's Filtered Stream rules: (id, value, tag).
    pub async fn stream_rules(&self) -> Result<Vec<(String, String, Option<String>)>, XError> {
        let v = self.call(Method::GET, "/2/tweets/search/stream/rules", &[], None, Auth::App).await?;
        Ok(v["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| Some((r["id"].as_str()?.to_string(), r["value"].as_str()?.to_string(), r["tag"].as_str().map(str::to_string))))
            .collect())
    }

    /// Adds (value, tag) rules; returns their ids. X validates each rule, and a refused one
    /// is an error.
    pub async fn add_rules(&self, rules: &[(String, String)]) -> Result<Vec<String>, XError> {
        let body = json!({"add": rules.iter().map(|(value, tag)| json!({"value": value, "tag": tag})).collect::<Vec<_>>()});
        let v = self.call(Method::POST, "/2/tweets/search/stream/rules", &[], Some(&body), Auth::App).await?;
        let summary = &v["meta"]["summary"];
        if summary["not_created"].as_u64().unwrap_or(0) + summary["invalid"].as_u64().unwrap_or(0) > 0 {
            return Err(XError::Http { status: 400, detail: detail(&v.to_string()) });
        }
        Ok(v["data"].as_array().into_iter().flatten().filter_map(|r| r["id"].as_str().map(str::to_string)).collect())
    }

    pub async fn delete_rules(&self, ids: &[String]) -> Result<(), XError> {
        self.call(Method::POST, "/2/tweets/search/stream/rules", &[], Some(&json!({"delete": {"ids": ids}})), Auth::App).await.map(|_| ())
    }

    /// One post by id, with its full text.
    pub async fn post(&self, id: &str) -> Result<MentionRef, XError> {
        let v = self.get_posts(&format!("/2/tweets/{id}"), Auth::User, Self::post_fields).await?;
        if v["data"].is_null() {
            // a deleted or protected post comes back as 200 with only `errors`
            return Err(XError::Http { status: 404, detail: detail(&v.to_string()) });
        }
        let includes: Includes = serde_json::from_value(v["includes"].clone()).unwrap_or_default();
        let post: Post = serde_json::from_value(v["data"].clone()).map_err(|e| XError::Decode(e.to_string()))?;
        Ok(post.into_mention(&includes, true))
    }

    /// Replies to `to_post`; returns the new post's id. Never retried: X would show a retry
    /// as a second reply. The text goes through [`reply_body`], so it never mentions anyone,
    /// and `exclude` (everyone in the thread but the author) keeps them out of "Replying to".
    pub async fn reply(&self, to_post: &str, text: &str, exclude: &[String]) -> Result<String, XError> {
        let body = reply_body(to_post, text, exclude);
        let v = self.call(Method::POST, "/2/tweets", &[], Some(&body), Auth::User).await?;
        v["data"]["id"].as_str().map(str::to_string).ok_or_else(|| XError::Decode("no post id".into()))
    }

    /// The app's Activity API subscriptions.
    pub async fn subscriptions(&self) -> Result<Vec<Subscription>, XError> {
        let v = self.call(Method::GET, "/2/activity/subscriptions", &[], None, Auth::App).await?;
        Ok(v["data"].as_array().into_iter().flatten().filter_map(subscription).collect())
    }

    /// Subscribes the app to `event_type` for `user_id`, delivered to the stream (no webhook)
    /// and without an expiry. Returns the subscription id.
    pub async fn subscribe(&self, event_type: &str, user_id: &str, tag: &str) -> Result<String, XError> {
        let body = json!({"event_type": event_type, "filter": {"user_id": user_id}, "tag": tag});
        let v = self.call(Method::POST, "/2/activity/subscriptions", &[], Some(&body), Auth::User).await?;
        // the reference nests it under `subscription`; the quickstart shows it directly
        let d = &v["data"];
        let s = if d["subscription"].is_object() { &d["subscription"] } else { d };
        s["subscription_id"].as_str().map(str::to_string).ok_or_else(|| XError::Decode("no subscription_id".into()))
    }
}

/// Whether X would turn this word into a link: a scheme, `www.`, or a domain such as
/// `api.popdex.xyz` (X links bare domains too).
fn looks_like_link(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    if lower.contains("://") || lower.contains("www.") {
        return true;
    }
    let t = lower.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let host = t.split('/').next().unwrap_or("");
    let labels: Vec<&str> = host.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        && labels.last().is_some_and(|tld| tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic()))
}

/// The reply text with nothing X would turn into a mention or a link. Every `@` is dropped,
/// with the full-width `＠` X also reads as one, so a reply never mentions anyone, whatever a
/// parser problem or a venue error put in it. Anything that looks like a link is replaced: a
/// reply with a link is billed as a post with a URL ($0.20 instead of $0.01).
pub fn reply_text(text: &str) -> String {
    let no_at: String = text.chars().filter(|c| !matches!(c, '@' | '\u{FF20}')).collect();
    // line by line, so a reply keeps its lines and a word never runs into the next line
    no_at
        .split('\n')
        .map(|line| line.split(' ').map(|w| if looks_like_link(w) { "(link removed)".to_string() } else { no_long_hex(w) }).collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A reply is public: an address, order id or hash (`0x` and 16 or more hex digits) never
/// goes out in one, whatever wrote the text. Those stay in the bot's log.
fn no_long_hex(word: &str) -> String {
    let b = word.as_bytes();
    let mut out = String::with_capacity(word.len());
    // copied in slices between the ids, so multi-byte characters (an emoji) stay whole: every
    // cut falls on an ASCII byte
    let (mut i, mut copied) = (0, 0);
    while i < b.len() {
        if b[i] == b'0' && b.get(i + 1).is_some_and(|c| *c == b'x' || *c == b'X') {
            let digits = b[i + 2..].iter().take_while(|c| c.is_ascii_hexdigit()).count();
            if digits >= 16 {
                out.push_str(&word[copied..i]);
                out.push_str("(id removed)");
                i += 2 + digits;
                copied = i;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&word[copied..]);
    out
}

/// The body of a reply to `to_post`: the text through [`reply_text`], and `exclude` (the
/// user ids X would otherwise add to "Replying to") when there are any.
pub fn reply_body(to_post: &str, text: &str, exclude: &[String]) -> Value {
    let mut reply = json!({"in_reply_to_tweet_id": to_post});
    if !exclude.is_empty() {
        reply["exclude_reply_user_ids"] = json!(exclude);
    }
    json!({"text": reply_text(text), "reply": reply})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_never_mentions_anyone_or_carries_a_link() {
        let t = reply_text(
            "Not executed: request failed (https://api.popdex.xyz/v1/x). @bob ＠eve x@y see pinsider.bot. Long BTC $300.00 at 5x: bought 0.0049 at ~60,010. e.g. U.S.",
        );
        assert!(!t.contains('@') && !t.contains('\u{FF20}'), "{t}");
        assert!(!t.contains("popdex.xyz") && !t.contains("pinsider.org") && !t.contains("http"), "{t}");
        assert!(t.contains("$300.00 at 5x: bought 0.0049 at ~60,010.") && t.contains("e.g. U.S."), "numbers and abbreviations stay: {t}");
        let leak = reply_text(
            "Not executed: account=0xd20296aE61E638Fb352f67144690313cB28c7E6b tx 0x517d546bc06ec0ef4435f81d714e11e44154bf50f5c7ed207afc5daf47b76116, fee 0x10.",
        );
        assert!(!leak.contains("d20296") && !leak.contains("517d546"), "no address or hash in a public reply: {leak}");
        assert!(leak.contains("account=(id removed)") && leak.ends_with("fee 0x10."), "short hex stays: {leak}");
        // a multi-line reply with emojis goes out exactly as written (an id still goes)
        let card = "🟢 Long ETH · 20x\n💵 Size: $1,000.00\n🎯 Bought 0.644 ETH at 1,552.10\n⚡ Post to fill: 5.83 s\n🏦 PopDEX";
        assert_eq!(reply_text(card), card);
        assert_eq!(reply_text("⛔ Not executed\n📝 tx 0x517d546bc06ec0ef4435f81d714e11e4 ✅"), "⛔ Not executed\n📝 tx (id removed) ✅");
        let b = reply_body("190", "@ana long btc", &["7".into(), "8".into()]);
        assert_eq!(b, json!({"text": "ana long btc", "reply": {"in_reply_to_tweet_id": "190", "exclude_reply_user_ids": ["7", "8"]}}));
        assert_eq!(reply_body("190", "ok", &[]), json!({"text": "ok", "reply": {"in_reply_to_tweet_id": "190"}}), "no empty exclude list");
    }

    #[test]
    fn quotes_edits_and_the_rest_of_the_thread_are_read() {
        let p: Post = serde_json::from_value(json!({"id": "1900000000000000009", "text": "@bigaccount @pinsbot lb50", "author_id": "111",
            "in_reply_to_user_id": "555", "edit_history_tweet_ids": ["1900000000000000001", "1900000000000000009"],
            "entities": {"mentions": [{"username": "bigaccount", "id": "555"}, {"username": "pinsbot", "id": "999"}, {"username": "ana", "id": "111"}]},
            "referenced_tweets": [{"type": "quoted", "id": "5"}]}))
        .unwrap();
        let m = p.into_mention(&Includes::default(), false);
        assert!(m.quote && m.edited);
        assert_eq!(m.others, ["555", "999"], "everyone but the author, once each");
        let p: Post =
            serde_json::from_value(json!({"id": "1900000000000000001", "text": "x", "author_id": "111", "edit_history_tweet_ids": ["1900000000000000001"]}))
                .unwrap();
        let m = p.into_mention(&Includes::default(), false);
        assert!(!m.edited && !m.quote && m.others.is_empty(), "an original post");
    }

    #[test]
    fn error_details_come_from_the_body() {
        assert_eq!(detail(r#"{"title":"Forbidden","detail":"You are not allowed to reply"}"#), "You are not allowed to reply");
        assert_eq!(detail(r#"{"errors":[{"message":"Rate limit exceeded"}]}"#), "Rate limit exceeded");
        assert_eq!(detail("plain text"), "plain text");
    }

    #[test]
    fn posts_read_under_either_name() {
        let includes: Includes = serde_json::from_value(json!({"users": [{"id": "111", "username": "ana"}]})).unwrap();
        let p: Post = serde_json::from_value(json!({"id": "1900000000000000001", "text": "@pinbot long btc", "author_id": "111",
            "note_post": {"text": "@pinbot long btc 20$ and a long story"}, "referenced_posts": [{"type": "retweeted", "id": "1"}]}))
        .unwrap();
        let m = p.into_mention(&includes, false);
        assert_eq!((m.author_handle.as_str(), m.text.as_str()), ("ana", "@pinbot long btc 20$ and a long story"));
        assert!(m.repost && m.full_text);
        let p: Post = serde_json::from_value(json!({"id": "1900000000000000002", "text": "@pinbot long btc", "author_id": "222"})).unwrap();
        let m = p.into_mention(&includes, false);
        assert!(!m.full_text && !m.repost && m.author_handle.is_empty());
    }
}
