//! The few X API v2 calls the bot makes, signed with the bot account's OAuth 1.0a keys:
//! read its mentions, reply (with an image card when the reply carries one), set the image's
//! alt text, and send a DM a user asked for. Nothing else: no likes, follows, searches or
//! posts that are not replies.
//!
//! Field names: X's guides say `tweet.fields` and `referenced_tweets`, while its generated
//! reference says `post.fields` and `referenced_posts`. Requests use the guides' names and
//! switch once if X refuses them; responses are read under either name.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::oauth1::{self, Credentials};

pub const API_BASE: &str = "https://api.x.com";

/// What X charges per call (pay-per-use, checked 2026-11-26), for the spend guard.
pub mod costs {
    /// Each post a mentions read returns, at the owned-read rate (the bot account owns the app).
    pub const MENTION_READ: f64 = 0.001;
    /// A reply to a post that mentioned the bot ("summoned").
    pub const REPLY: f64 = 0.010;
    /// Alt text on an uploaded image (Media Metadata).
    pub const ALT_TEXT: f64 = 0.005;
    pub const DM: f64 = 0.015;
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum XError {
    #[error("X refused the credentials: {0}")]
    Unauthorized(String),
    /// Includes "you may not reply to this post" (X allows replies only to posts that mention
    /// the bot) and DMs the user does not accept.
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

/// The words X put in an error body: `detail`, `title`, `errors[0].message` or `message`.
fn detail(body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let pick = |x: &Value| x.as_str().map(str::to_string);
    pick(&v["detail"])
        .or_else(|| pick(&v["errors"][0]["message"]))
        .or_else(|| pick(&v["errors"][0]["detail"]))
        .or_else(|| pick(&v["title"]))
        .or_else(|| pick(&v["message"]))
        .unwrap_or_else(|| body.chars().take(200).collect())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XPost {
    pub id: String,
    pub author_id: String,
    pub author_handle: Option<String>,
    /// The full text (a long post's note text when there is one).
    pub text: String,
    pub created_ms: i64,
    /// A repost of someone else's post: never a command from this author.
    pub repost: bool,
}

/// Where a mentions read starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Since {
    /// Strictly newer than this post id (the stored cursor).
    Id(String),
    /// Posted at or after this time (first start: nothing older is fetched or paid for).
    Time(i64),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MentionsBatch {
    /// Oldest first.
    pub posts: Vec<XPost>,
    /// More were waiting than `max_pages` allowed.
    pub truncated: bool,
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

#[derive(Debug, Deserialize)]
struct Post {
    id: String,
    #[serde(default)]
    text: String,
    author_id: Option<String>,
    created_at: Option<String>,
    #[serde(default, alias = "referenced_posts")]
    referenced_tweets: Vec<Ref>,
    #[serde(alias = "note_post")]
    note_tweet: Option<Note>,
}

#[derive(Debug, Deserialize)]
struct Ref {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Debug, Deserialize)]
struct Note {
    text: String,
}

#[derive(Debug, Default, Deserialize)]
struct Includes {
    #[serde(default)]
    users: Vec<User>,
}

#[derive(Debug, Deserialize)]
struct User {
    id: String,
    username: String,
}

#[derive(Debug, Default, Deserialize)]
struct Meta {
    next_token: Option<String>,
}

/// `2026-11-26T11:21:13.000Z` to ms since the epoch (UTC only, as X sends it).
pub fn parse_time(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || !s.ends_with('Z') {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r).and_then(|x| x.parse::<i64>().ok());
    let (y, mo, d, h, mi, se) = (num(0..4)?, num(5..7)?, num(8..10)?, num(11..13)?, num(14..16)?, num(17..19)?);
    let ms = match s.get(19..s.len() - 1) {
        Some("") => 0,
        Some(f) if f.starts_with('.') => {
            let digits: String = f[1..].chars().take(3).collect();
            digits.parse::<i64>().ok()? * 10_i64.pow(3 - digits.len() as u32)
        }
        _ => return None,
    };
    // days from civil (Howard Hinnant)
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((((days * 24 + h) * 60 + mi) * 60 + se) * 1000 + ms)
}

/// ms since the epoch to `2026-11-26T11:21:13Z`.
pub fn format_time(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // civil from days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(mo <= 2);
    format!("{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCategory {
    PostImage,
    DmImage,
}

pub struct XClient {
    http: reqwest::Client,
    base: String,
    creds: Credentials,
    /// X refused `tweet.fields`: use the `post.*` names from now on.
    post_names: AtomicBool,
}

impl XClient {
    pub fn new(creds: Credentials, base: &str) -> Result<Self, XError> {
        let http =
            reqwest::Client::builder().timeout(Duration::from_secs(20)).user_agent("pinmaker-bot").build().map_err(|e| XError::Network(e.to_string()))?;
        Ok(Self { http, base: base.trim_end_matches('/').to_string(), creds, post_names: AtomicBool::new(false) })
    }

    async fn call(&self, method: Method, path: &str, query: &[(String, String)], body: Option<&Value>) -> Result<Value, XError> {
        let url = format!("{}{path}", self.base);
        let now = pinmaker_popdex::ws::now_ms() / 1000;
        let auth = oauth1::authorization(&self.creds, method.as_str(), &url, query, &oauth1::nonce(), now);
        // the query string is built with the same encoding the signature used
        let full = if query.is_empty() {
            url.clone()
        } else {
            format!("{url}?{}", query.iter().map(|(k, v)| format!("{}={}", oauth1::encode(k), oauth1::encode(v))).collect::<Vec<_>>().join("&"))
        };
        let mut rb = self.http.request(method, &full).header(reqwest::header::AUTHORIZATION, auth);
        if let Some(b) = body {
            rb = rb.json(b);
        }
        let resp = rb.send().await.map_err(|e| XError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let reset_ms = resp.headers().get("x-rate-limit-reset").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<i64>().ok()).map(|s| s * 1000);
        let text = resp.text().await.map_err(|e| XError::Network(e.to_string()))?;
        match status {
            200..=299 => {
                if text.trim().is_empty() {
                    Ok(Value::Null)
                } else {
                    serde_json::from_str(&text).map_err(|e| XError::Decode(e.to_string()))
                }
            }
            401 => Err(XError::Unauthorized(detail(&text))),
            403 => Err(XError::Forbidden(detail(&text))),
            429 => Err(XError::RateLimited { reset_ms }),
            s => Err(XError::Http { status: s, detail: detail(&text) }),
        }
    }

    /// The account the keys belong to: (user id, username).
    pub async fn me(&self) -> Result<(String, String), XError> {
        let v = self.call(Method::GET, "/2/users/me", &[], None).await?;
        match (v["data"]["id"].as_str(), v["data"]["username"].as_str()) {
            (Some(id), Some(u)) => Ok((id.to_string(), u.to_string())),
            _ => Err(XError::Decode("no id in /2/users/me".into())),
        }
    }

    fn mentions_query(&self, since: &Since, page: Option<&str>) -> Vec<(String, String)> {
        let post = self.post_names.load(Ordering::Relaxed);
        let fields = if post { "post.fields" } else { "tweet.fields" };
        let list = if post { "created_at,author_id,referenced_posts,note_post" } else { "created_at,author_id,referenced_tweets,note_tweet" };
        let mut q = vec![
            ("max_results".to_string(), "100".to_string()),
            ("expansions".to_string(), "author_id".to_string()),
            (fields.to_string(), list.to_string()),
            ("user.fields".to_string(), "username".to_string()),
        ];
        match since {
            Since::Id(id) => q.push(("since_id".into(), id.clone())),
            Since::Time(ms) => q.push(("start_time".into(), format_time(*ms))),
        }
        if let Some(p) = page {
            q.push(("pagination_token".into(), p.to_string()));
        }
        q
    }

    /// Mentions of `user_id` newer than `since`, oldest first, reading at most `max_pages`
    /// pages of 100 (X returns newest first and pages backwards).
    pub async fn mentions(&self, user_id: &str, since: &Since, max_pages: usize) -> Result<MentionsBatch, XError> {
        let path = format!("/2/users/{user_id}/mentions");
        let mut posts: Vec<XPost> = Vec::new();
        let mut token: Option<String> = None;
        let mut truncated = false;
        for page_no in 0..max_pages.max(1) {
            let q = self.mentions_query(since, token.as_deref());
            let v = match self.call(Method::GET, &path, &q, None).await {
                Err(XError::Http { status: 400, detail }) if !self.post_names.load(Ordering::Relaxed) && detail.contains("tweet") => {
                    tracing::warn!("x: mentions refused tweet.* field names ({detail}); switching to post.*");
                    self.post_names.store(true, Ordering::Relaxed);
                    self.call(Method::GET, &path, &self.mentions_query(since, token.as_deref()), None).await?
                }
                other => other?,
            };
            let page: Page = serde_json::from_value(v).map_err(|e| XError::Decode(e.to_string()))?;
            for p in page.data {
                let handle = page.includes.users.iter().find(|u| Some(&u.id) == p.author_id.as_ref()).map(|u| u.username.clone());
                posts.push(XPost {
                    repost: p.referenced_tweets.iter().any(|r| r.kind == "retweeted"),
                    text: p.note_tweet.map_or(p.text, |n| n.text),
                    created_ms: p.created_at.as_deref().and_then(parse_time).unwrap_or(0),
                    author_id: p.author_id.unwrap_or_default(),
                    author_handle: handle,
                    id: p.id,
                });
            }
            token = page.meta.next_token;
            if token.is_none() {
                break;
            }
            if page_no + 1 == max_pages.max(1) {
                truncated = true;
            }
        }
        posts.sort_by(|a, b| a.id.len().cmp(&b.id.len()).then_with(|| a.id.cmp(&b.id)));
        posts.dedup_by(|a, b| a.id == b.id);
        Ok(MentionsBatch { posts, truncated })
    }

    /// One-shot image upload (PNG, up to 5 MB); returns the media id.
    pub async fn upload_image(&self, png: &[u8], category: MediaCategory) -> Result<String, XError> {
        let cat = match category {
            MediaCategory::PostImage => "tweet_image",
            MediaCategory::DmImage => "dm_image",
        };
        let v = self.call(Method::POST, "/2/media/upload", &[], Some(&json!({"media": B64.encode(png), "media_category": cat}))).await?;
        v["data"]["id"].as_str().map(str::to_string).ok_or_else(|| XError::Decode("no media id".into()))
    }

    pub async fn set_alt_text(&self, media_id: &str, alt: &str) -> Result<(), XError> {
        let text: String = alt.chars().take(1000).collect();
        self.call(Method::POST, "/2/media/metadata", &[], Some(&json!({"id": media_id, "metadata": {"alt_text": {"text": text}}}))).await.map(|_| ())
    }

    /// Replies to `to_post`; returns the new post's id.
    pub async fn reply(&self, text: &str, to_post: &str, media_ids: &[String]) -> Result<String, XError> {
        let mut body = json!({"text": text, "reply": {"in_reply_to_tweet_id": to_post}});
        if !media_ids.is_empty() {
            body["media"] = json!({"media_ids": media_ids});
        }
        let v = self.call(Method::POST, "/2/tweets", &[], Some(&body)).await?;
        v["data"]["id"].as_str().map(str::to_string).ok_or_else(|| XError::Decode("no post id".into()))
    }

    /// A DM to `user_id` (who asked for it on the site); returns the DM event id.
    pub async fn dm(&self, user_id: &str, text: &str, media_id: Option<&str>) -> Result<String, XError> {
        let mut body = json!({"text": text});
        if let Some(m) = media_id {
            body["attachments"] = json!([{"media_id": m}]);
        }
        let v = self.call(Method::POST, &format!("/2/dm_conversations/with/{user_id}/messages"), &[], Some(&body)).await?;
        v["data"]["dm_event_id"].as_str().map(str::to_string).ok_or_else(|| XError::Decode("no dm event id".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_round_trip() {
        let t = parse_time("2026-11-26T11:21:13.000Z").unwrap();
        assert_eq!(t, 1_795_692_073_000);
        assert_eq!(format_time(t), "2026-11-26T11:21:13Z");
        assert_eq!(parse_time("2026-11-26T11:21:13Z"), Some(t));
        assert_eq!(parse_time("2026-11-26T11:21:13.5Z"), Some(t + 500));
        assert_eq!(parse_time("2024-02-29T00:00:00.000Z").map(format_time).as_deref(), Some("2024-02-29T00:00:00Z"));
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_time("2026-11-26 11:21:13"), None);
    }

    #[test]
    fn error_details_come_from_the_body() {
        assert_eq!(detail(r#"{"title":"Forbidden","detail":"You are not allowed to reply"}"#), "You are not allowed to reply");
        assert_eq!(detail(r#"{"errors":[{"message":"Rate limit exceeded"}]}"#), "Rate limit exceeded");
        assert_eq!(detail("plain text"), "plain text");
    }
}
