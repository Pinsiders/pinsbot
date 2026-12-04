//! Replying to the original post through the official X API (`POST /2/tweets`), signed with
//! the bot account's own OAuth 1.0a keys. In `log` mode the reply is only logged.

use std::sync::Arc;

use crate::config::ReplyMode;
use crate::xapi::XApi;

pub struct Replier {
    mode: ReplyMode,
    x: Arc<XApi>,
}

impl Replier {
    pub fn new(mode: ReplyMode, x: Arc<XApi>) -> Self {
        Self { mode, x }
    }

    /// Replies to `to_post`. Returns the new post's id when one was posted. Never retried:
    /// X would show a retry as a second reply.
    pub async fn reply(&self, to_post: &str, text: &str) -> Result<Option<String>, String> {
        if self.mode == ReplyMode::Log {
            tracing::info!("reply to {to_post} (log mode, not posted): {text}");
            return Ok(None);
        }
        self.x.reply(to_post, text).await.map(Some).map_err(|e| e.to_string())
    }
}
