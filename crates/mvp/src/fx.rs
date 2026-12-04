//! Reading a post through FxTwitter v2 (`GET https://api.fxtwitter.com/2/status/{id}`).
//!
//! Public, keyless, rate limited to 1,000 requests a minute per IP, no published SLA.
//! A 401 means private or unavailable, a 404 not found.

use std::time::Duration;

use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FxPost {
    pub id: String,
    pub text: String,
    pub author_id: String,
    pub author_handle: String,
    pub created_secs: Option<i64>,
}

#[derive(Deserialize)]
struct Envelope {
    code: u16,
    message: Option<String>,
    status: Option<Status>,
}

#[derive(Deserialize)]
struct Status {
    id: String,
    #[serde(default)]
    text: String,
    created_timestamp: Option<i64>,
    author: Option<Author>,
}

#[derive(Deserialize)]
struct Author {
    id: Option<String>,
    screen_name: Option<String>,
}

pub struct FxClient {
    http: reqwest::Client,
    base: String,
}

impl FxClient {
    pub fn new(base: &str) -> Result<Self, String> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(4)).user_agent("pinmaker-mvp").build().map_err(|e| e.to_string())?;
        Ok(Self { http, base: base.trim_end_matches('/').to_string() })
    }

    pub async fn status(&self, id: &str) -> Result<FxPost, String> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err("not a post id".into());
        }
        let resp = self.http.get(format!("{}/2/status/{id}", self.base)).send().await.map_err(|e| format!("FxTwitter: {e}"))?;
        let http_status = resp.status().as_u16();
        let env: Envelope = resp.json().await.map_err(|e| format!("FxTwitter returned {http_status}: {e}"))?;
        match (env.code, env.status) {
            (200, Some(s)) => {
                let a = s.author.unwrap_or(Author { id: None, screen_name: None });
                Ok(FxPost {
                    id: s.id,
                    text: s.text,
                    author_id: a.id.unwrap_or_default(),
                    author_handle: a.screen_name.unwrap_or_default(),
                    created_secs: s.created_timestamp,
                })
            }
            (code, _) => Err(format!("FxTwitter {code}: {}", env.message.unwrap_or_default())),
        }
    }
}
