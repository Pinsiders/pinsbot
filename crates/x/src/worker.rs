//! The loop: read new mentions, process each exactly once (oldest first), post at most one
//! reply, move the cursor. Where mentions come from and where replies go are traits, so the
//! same loop runs on X's API (phase B), on a simulator (tests, `pinmaker x-sim`), or in dry
//! run (real mentions read, replies logged and never posted, nothing acted on).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::mpsc;

use crate::executor::{Executor, Mention, Reply};

#[async_trait]
pub trait MentionSource: Send {
    /// Mentions newer than `since_id`, oldest first.
    async fn fetch(&mut self, since_id: Option<&str>) -> Result<Vec<Mention>, String>;
}

#[async_trait]
pub trait ReplySink: Send + Sync {
    /// Posts `reply` as a reply to `to_tweet`; returns the new post's id when there is one.
    async fn reply(&self, to_tweet: &str, reply: &Reply) -> Result<Option<String>, String>;
}

/// Mentions pushed in by a test or the simulator.
pub struct SimSource {
    rx: mpsc::Receiver<Mention>,
}

impl SimSource {
    pub fn new() -> (mpsc::Sender<Mention>, Self) {
        let (tx, rx) = mpsc::channel(256);
        (tx, Self { rx })
    }
}

#[async_trait]
impl MentionSource for SimSource {
    async fn fetch(&mut self, _since_id: Option<&str>) -> Result<Vec<Mention>, String> {
        let mut out = Vec::new();
        while let Ok(m) = self.rx.try_recv() {
            out.push(m);
        }
        Ok(out)
    }
}

/// Keeps replies in memory (tests, simulator, dry run) and logs them.
#[derive(Default)]
pub struct LogReplier {
    pub sent: Mutex<VecDeque<(String, Reply)>>,
}

#[async_trait]
impl ReplySink for LogReplier {
    async fn reply(&self, to_tweet: &str, reply: &Reply) -> Result<Option<String>, String> {
        tracing::info!("x reply to {to_tweet}: {}{}", reply.text, if reply.card.is_some() { " [card]" } else { "" });
        let mut q = self.sent.lock().expect("replier lock");
        q.push_back((to_tweet.to_string(), reply.clone()));
        while q.len() > 500 {
            q.pop_front();
        }
        Ok(None)
    }
}

/// X post ids are numbers that grow with time; compare them as numbers.
pub fn newer(a: &str, b: &str) -> bool {
    match (a.parse::<u128>(), b.parse::<u128>()) {
        (Ok(x), Ok(y)) => x > y,
        _ => a > b,
    }
}

pub struct Worker {
    pub executor: Arc<Executor>,
    pub source: Box<dyn MentionSource>,
    pub sink: Arc<dyn ReplySink>,
    /// The bot's own X user id: its own posts are never commands.
    pub bot_user_id: String,
    pub poll: Duration,
}

impl Worker {
    /// One round: fetch, process, reply, advance the cursor. Returns how many were processed.
    pub async fn step(&mut self, now: i64) -> usize {
        let since = self.executor.store.x_cursor().await.ok().flatten();
        let batch = match self.source.fetch(since.as_deref()).await {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!("x: fetching mentions failed: {e}");
                return 0;
            }
        };
        let mut n = 0;
        let mut cursor = since;
        for m in batch {
            if cursor.as_deref().is_none_or(|c| newer(&m.tweet_id, c)) {
                cursor = Some(m.tweet_id.clone());
            }
            if m.author_id == self.bot_user_id {
                continue;
            }
            let Some((handled, rec)) = self.executor.process(&m, now).await else { continue };
            n += 1;
            if let Some(reply) = &handled.reply {
                match self.sink.reply(&m.tweet_id, reply).await {
                    Ok(Some(id)) => self.executor.record_reply_id(&rec, &id).await,
                    Ok(None) => {}
                    Err(e) => tracing::warn!("x: reply to {} failed: {e}", m.tweet_id),
                }
            }
        }
        if let Some(c) = cursor {
            let _ = self.executor.store.x_set_cursor(&c).await;
        }
        n
    }

    pub async fn run(mut self) {
        let mut tick = tokio::time::interval(self.poll);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            self.step(pinmaker_popdex::ws::now_ms()).await;
        }
    }
}
