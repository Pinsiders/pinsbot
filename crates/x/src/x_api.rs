//! The worker's source and sinks on X's real API: mentions in, replies (and DM reports) out.

use std::sync::Arc;

use async_trait::async_trait;

use crate::client::{MediaCategory, Since, XClient, XError, XPost};
use crate::executor::{Mention, Reply};
use crate::notify::DmSink;
use crate::worker::{MentionSource, ReplySink};

impl From<XPost> for Mention {
    fn from(p: XPost) -> Self {
        Self { tweet_id: p.id, author_id: p.author_id, author_handle: p.author_handle, text: p.text, created_ms: p.created_ms, repost: p.repost }
    }
}

/// Polls the bot's mentions. With no cursor yet (first start) it reads only posts from the
/// last `first_window_ms`, so nothing old is fetched, paid for or acted on.
pub struct XApiSource {
    pub client: Arc<XClient>,
    pub bot_user_id: String,
    pub first_window_ms: i64,
    /// Pages of 100 per poll at most (a cost bound for bursts).
    pub max_pages: usize,
    paused_until_ms: i64,
}

impl XApiSource {
    pub fn new(client: Arc<XClient>, bot_user_id: &str, first_window_ms: i64) -> Self {
        Self { client, bot_user_id: bot_user_id.to_string(), first_window_ms, max_pages: 3, paused_until_ms: 0 }
    }
}

#[async_trait]
impl MentionSource for XApiSource {
    async fn fetch(&mut self, since_id: Option<&str>) -> Result<Vec<Mention>, String> {
        let now = pinmaker_popdex::ws::now_ms();
        if now < self.paused_until_ms {
            return Ok(vec![]);
        }
        let since = since_id.map_or(Since::Time(now - self.first_window_ms), |id| Since::Id(id.to_string()));
        match self.client.mentions(&self.bot_user_id, &since, self.max_pages).await {
            Ok(b) => {
                if b.truncated {
                    tracing::warn!("x: more than {} mentions arrived since the last poll; the oldest of them are skipped", self.max_pages * 100);
                }
                Ok(b.posts.into_iter().map(Mention::from).collect())
            }
            Err(XError::RateLimited { reset_ms }) => {
                self.paused_until_ms = reset_ms.filter(|r| *r > now).unwrap_or(now + 60_000);
                Err(format!("rate limited by X; next read in {} s", (self.paused_until_ms - now) / 1000))
            }
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Posts replies, uploading the card (with its alt text) when the reply carries one. A
/// failed upload still sends the text; a reply is never retried (X would show it twice).
pub struct XApiReplier {
    pub client: Arc<XClient>,
}

async fn upload(client: &XClient, reply: &Reply, cat: MediaCategory) -> Option<String> {
    let card = reply.card.as_ref()?;
    match client.upload_image(&card.png, cat).await {
        Ok(id) => {
            if let Err(e) = client.set_alt_text(&id, &card.alt).await {
                tracing::warn!("x: alt text for card {} failed: {e}", card.id);
            }
            Some(id)
        }
        Err(e) => {
            tracing::warn!("x: card {} upload failed, sending text only: {e}", card.id);
            None
        }
    }
}

#[async_trait]
impl ReplySink for XApiReplier {
    async fn reply(&self, to_tweet: &str, reply: &Reply) -> Result<Option<String>, String> {
        let media: Vec<String> = upload(&self.client, reply, MediaCategory::PostImage).await.into_iter().collect();
        self.client.reply(&reply.text, to_tweet, &media).await.map(Some).map_err(|e| e.to_string())
    }
}

/// Sends DM reports the user turned on in the site settings.
pub struct XApiDm {
    pub client: Arc<XClient>,
}

#[async_trait]
impl DmSink for XApiDm {
    async fn dm(&self, user_id: &str, reply: &Reply) -> Result<(), String> {
        let media = upload(&self.client, reply, MediaCategory::DmImage).await;
        self.client.dm(user_id, &reply.text, media.as_deref()).await.map(|_| ()).map_err(|e| e.to_string())
    }
}
