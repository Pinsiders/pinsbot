//! Mention monitoring through twitterapi.io (`GET /twitter/user/mentions`), and nothing else
//! from it: the post itself is read through FxTwitter, and replies go through the official X
//! API.
//!
//! Billing: every call costs at least 15 credits ($0.00015), even when empty, so the poll
//! interval is the cost knob (`MVP_POLL_MS`, default 5 s: about $2.60 a day empty).

use std::time::Duration;

use serde::Deserialize;

/// A post that mentions the bot, as twitterapi.io reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionRef {
    pub id: String,
    pub author_id: String,
    pub author_handle: String,
    /// The text twitterapi.io returned; used only if FxTwitter cannot be read.
    pub text: String,
    /// Seconds since the epoch, when the date could be read.
    pub created_secs: Option<i64>,
    pub repost: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FeedError {
    /// 402: out of credits. Retrying cannot succeed until the account is topped up.
    OutOfCredits,
    /// 429: too many requests per second.
    RateLimited,
    Other(String),
}

impl std::fmt::Display for FeedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutOfCredits => write!(f, "twitterapi.io is out of credits"),
            Self::RateLimited => write!(f, "rate limited by twitterapi.io"),
            Self::Other(e) => write!(f, "{e}"),
        }
    }
}

#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    tweets: Vec<Tweet>,
    #[serde(default)]
    has_next_page: bool,
    #[serde(default)]
    next_cursor: Option<String>,
    status: Option<String>,
    msg: Option<String>,
}

#[derive(Deserialize)]
struct Tweet {
    id: String,
    #[serde(default)]
    text: String,
    #[serde(rename = "createdAt")]
    created_at: Option<String>,
    author: Option<Author>,
    retweeted_tweet: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Author {
    id: Option<String>,
    #[serde(rename = "userName")]
    user_name: Option<String>,
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// Reads X's classic form (`Tue Dec 10 07:00:30 +0000 2024`) or RFC 3339 in UTC
/// (`2026-11-26T11:21:13.000Z`). The docs do not pin the format, so both are accepted.
pub fn parse_created(s: &str) -> Option<i64> {
    let p: Vec<&str> = s.split_whitespace().collect();
    if p.len() == 6 && p[4] == "+0000" {
        let mon = MONTHS.iter().position(|m| *m == p[1])? as i64 + 1;
        let hms: Vec<i64> = p[3].split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
        let (d, y): (i64, i64) = (p[2].parse().ok()?, p[5].parse().ok()?);
        return Some(days_from_civil(y, mon, d) * 86_400 + hms.first()? * 3600 + hms.get(1)? * 60 + hms.get(2)?);
    }
    let b = s.as_bytes();
    if b.len() >= 20 && b[4] == b'-' && b[10] == b'T' && s.ends_with('Z') {
        let n = |r: std::ops::Range<usize>| s.get(r).and_then(|x| x.parse::<i64>().ok());
        return Some(days_from_civil(n(0..4)?, n(5..7)?, n(8..10)?) * 86_400 + n(11..13)? * 3600 + n(14..16)? * 60 + n(17..19)?);
    }
    None
}

pub struct MentionFeed {
    http: reqwest::Client,
    base: String,
    key: String,
    handle: String,
}

impl MentionFeed {
    pub fn new(base: &str, key: &str, handle: &str) -> Result<Self, String> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().map_err(|e| e.to_string())?;
        Ok(Self { http, base: base.trim_end_matches('/').to_string(), key: key.to_string(), handle: handle.to_string() })
    }

    /// Mentions posted at or after `since_secs`, oldest first, reading at most `max_pages`
    /// pages of 20 (the endpoint pages newest first).
    pub async fn since(&self, since_secs: i64, max_pages: usize) -> Result<Vec<MentionRef>, FeedError> {
        let url = format!("{}/twitter/user/mentions", self.base);
        let mut out: Vec<MentionRef> = Vec::new();
        let mut cursor = String::new();
        for _ in 0..max_pages.max(1) {
            let q = [("userName", self.handle.clone()), ("sinceTime", since_secs.to_string()), ("cursor", cursor.clone())];
            let resp = self.http.get(&url).header("x-api-key", &self.key).query(&q).send().await.map_err(|e| FeedError::Other(e.to_string()))?;
            match resp.status().as_u16() {
                200 => {}
                402 => return Err(FeedError::OutOfCredits),
                429 => return Err(FeedError::RateLimited),
                s => return Err(FeedError::Other(format!("twitterapi.io returned {s}"))),
            }
            let page: Page = resp.json().await.map_err(|e| FeedError::Other(format!("unexpected twitterapi.io response: {e}")))?;
            if page.status.as_deref() == Some("error") {
                return Err(FeedError::Other(page.msg.unwrap_or_else(|| "twitterapi.io error".into())));
            }
            for t in page.tweets {
                let author = t.author.unwrap_or(Author { id: None, user_name: None });
                out.push(MentionRef {
                    created_secs: t.created_at.as_deref().and_then(parse_created),
                    repost: t.retweeted_tweet.as_ref().is_some_and(|v| !v.is_null()),
                    author_id: author.id.unwrap_or_default(),
                    author_handle: author.user_name.unwrap_or_default(),
                    text: t.text,
                    id: t.id,
                });
            }
            // the documented stop rule: no next page, no cursor, or the same cursor back
            match page.next_cursor.filter(|c| page.has_next_page && !c.is_empty() && *c != cursor) {
                Some(c) => cursor = c,
                None => break,
            }
        }
        out.sort_by(|a, b| (a.id.len(), &a.id).cmp(&(b.id.len(), &b.id)));
        out.dedup_by(|a, b| a.id == b.id);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_date_forms() {
        assert_eq!(parse_created("Thu Nov 26 11:21:13 +0000 2026"), Some(1_795_692_073));
        assert_eq!(parse_created("2026-11-26T11:21:13.000Z"), Some(1_795_692_073));
        assert_eq!(parse_created("yesterday"), None);
    }
}
