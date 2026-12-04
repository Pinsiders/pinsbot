//! Replying to the original post through the official X API (`POST /2/tweets`), signed with
//! the bot account's own OAuth 1.0a keys. In `log` mode the reply is only logged.

use std::time::Duration;

use serde_json::{Value, json};

use crate::config::ReplyMode;
use crate::oauth1::{self, Credentials};

pub struct Replier {
    mode: ReplyMode,
    http: reqwest::Client,
    base: String,
    creds: Option<Credentials>,
}

impl Replier {
    pub fn new(mode: ReplyMode, base: &str, creds: Option<Credentials>) -> Result<Self, String> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).user_agent("pinmaker-mvp").build().map_err(|e| e.to_string())?;
        if mode == ReplyMode::Post && creds.is_none() {
            return Err("posting replies needs the X API keys".into());
        }
        Ok(Self { mode, http, base: base.trim_end_matches('/').to_string(), creds })
    }

    /// Replies to `to_post`. Returns the new post's id when one was posted. Never retried:
    /// X would show a retry as a second reply.
    pub async fn reply(&self, to_post: &str, text: &str) -> Result<Option<String>, String> {
        if self.mode == ReplyMode::Log {
            tracing::info!("reply to {to_post} (log mode, not posted): {text}");
            return Ok(None);
        }
        let creds = self.creds.as_ref().ok_or("no X API keys")?;
        let url = format!("{}/2/tweets", self.base);
        let auth = oauth1::authorization(creds, "POST", &url, &[], &oauth1::nonce(), pinmaker_popdex::ws::now_ms() / 1000);
        let body = json!({"text": text, "reply": {"in_reply_to_tweet_id": to_post}});
        let resp = self.http.post(&url).header(reqwest::header::AUTHORIZATION, auth).json(&body).send().await.map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let v: Value = resp.json().await.unwrap_or(Value::Null);
        if !(200..300).contains(&status) {
            let detail = v["detail"].as_str().or_else(|| v["title"].as_str()).unwrap_or("no detail");
            return Err(format!("X API returned {status}: {detail}"));
        }
        Ok(v["data"]["id"].as_str().map(str::to_string))
    }
}
