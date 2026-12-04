//! Replying to the original post through the official X API (`POST /2/tweets`), signed with
//! the bot account's own OAuth 1.0a keys. In `log` mode the reply is only logged.
//!
//! The bot only ever replies, to a post that mentioned it, passed every check and was
//! claimed; it never posts on its own. The text never mentions anyone (`xapi::reply_text`)
//! and the reply excludes everyone in the thread but the author.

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

    /// Replies to `to_post`, leaving `exclude` out of "Replying to". Returns the new post's id
    /// when one was posted. Never retried: X would show a retry as a second reply.
    pub async fn reply(&self, to_post: &str, text: &str, exclude: &[String]) -> Result<Option<String>, String> {
        if self.mode == ReplyMode::Log {
            tracing::info!("reply to {to_post} (log mode, not posted): {}", crate::xapi::reply_text(text));
            return Ok(None);
        }
        self.x.reply(to_post, text, exclude).await.map(Some).map_err(|e| e.to_string())
    }
}
