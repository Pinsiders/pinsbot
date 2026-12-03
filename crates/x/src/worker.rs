//! The loop: read new mentions, process each exactly once (oldest first), post at most one
//! reply, move the cursor. Where mentions come from and where replies go are traits, so the
//! same loop runs on X's API (phase B), on a simulator (tests, `pinmaker x-sim`), or in dry
//! run (real mentions read, replies logged and never posted, nothing acted on).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::mpsc;

use crate::client::costs;
use crate::executor::{Executor, Mention, Reply};

const DAY_MS: i64 = 86_400_000;

/// What the bot has spent on X today (UTC), against a daily cap. Shared by the reply loop and
/// the DM notifier; seeded from the store at start, so a restart does not reset it.
#[derive(Debug)]
pub struct Spend {
    cap_usd: f64,
    day: i64,
    usd: f64,
    warned: bool,
}

impl Spend {
    pub fn capped(cap_usd: f64) -> Self {
        Self { cap_usd, day: i64::MIN, usd: 0.0, warned: false }
    }
    pub fn unlimited() -> Self {
        Self::capped(f64::INFINITY)
    }
    fn roll(&mut self, now: i64) {
        let d = now.div_euclid(DAY_MS);
        if d != self.day {
            self.day = d;
            self.usd = 0.0;
            self.warned = false;
        }
    }
    pub fn add(&mut self, now: i64, usd: f64) {
        self.roll(now);
        self.usd += usd;
    }
    pub fn spent(&mut self, now: i64) -> f64 {
        self.roll(now);
        self.usd
    }
    /// Whether `usd` more still fits today. The first refusal of the day is logged.
    pub fn allows(&mut self, now: i64, usd: f64) -> bool {
        self.roll(now);
        let ok = self.usd + usd <= self.cap_usd;
        if !ok && !self.warned {
            self.warned = true;
            tracing::warn!("x: daily spend cap ${:.2} reached (${:.3} today); pausing until 00:00 UTC", self.cap_usd, self.usd);
        }
        ok
    }
}

/// Recent card images by id (the post they answer, or `s{session}` for a DM report), for
/// the cabinet and `/api/x/cards`.
#[derive(Default)]
pub struct CardCache {
    inner: Mutex<VecDeque<(String, Vec<u8>)>>,
}

impl CardCache {
    pub fn keep(&self, id: &str, png: Vec<u8>) {
        let mut c = self.inner.lock().expect("cards lock");
        c.retain(|(k, _)| k != id);
        c.push_back((id.to_string(), png));
        while c.len() > 200 {
            c.pop_front();
        }
    }
    pub fn get(&self, id: &str) -> Option<Vec<u8>> {
        self.inner.lock().expect("cards lock").iter().find(|(k, _)| k == id).map(|(_, v)| v.clone())
    }
}

#[async_trait]
pub trait MentionSource: Send + Sync {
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
    pub spend: Arc<Mutex<Spend>>,
    pub cards: Option<Arc<CardCache>>,
}

/// Room to keep for one more reply: the reply and its card's alt text.
const ONE_REPLY: f64 = costs::REPLY + costs::ALT_TEXT;

impl Worker {
    fn spend(&self) -> std::sync::MutexGuard<'_, Spend> {
        self.spend.lock().expect("spend lock")
    }

    /// Today's spend so far, from the mention records (reads, posted replies, cards).
    pub async fn seed_spend(&self, now: i64) {
        let day_start = now - now.rem_euclid(DAY_MS);
        match self.executor.store.x_usage(day_start).await {
            Ok(u) => {
                let usd = u.mentions as f64 * costs::MENTION_READ + u.replies as f64 * costs::REPLY + u.cards as f64 * costs::ALT_TEXT;
                self.spend().add(now, usd);
                tracing::info!("x: ${usd:.3} spent on X today so far");
            }
            Err(e) => tracing::warn!("x: could not read today's usage: {e}"),
        }
    }

    /// One round: fetch, process, reply, advance the cursor. Returns how many were processed.
    /// Over the daily cap it reads nothing; the cursor stops at the last post handled, and
    /// what is left becomes too old to act on by the time the cap resets.
    pub async fn step(&mut self, now: i64) -> usize {
        if !self.spend().allows(now, ONE_REPLY) {
            return 0;
        }
        let since = self.executor.store.x_cursor().await.ok().flatten();
        let batch = match self.source.fetch(since.as_deref()).await {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!("x: fetching mentions failed: {e}");
                return 0;
            }
        };
        self.spend().add(now, batch.len() as f64 * costs::MENTION_READ);
        let mut n = 0;
        let mut cursor = since;
        for m in batch {
            if m.author_id != self.bot_user_id && !self.spend().allows(now, ONE_REPLY) {
                break;
            }
            if cursor.as_deref().is_none_or(|c| newer(&m.tweet_id, c)) {
                cursor = Some(m.tweet_id.clone());
            }
            if m.author_id == self.bot_user_id {
                continue;
            }
            let Some((handled, rec)) = self.executor.process(&m, now).await else { continue };
            n += 1;
            if let Some(reply) = &handled.reply {
                if let (Some(cache), Some(card)) = (&self.cards, &reply.card) {
                    cache.keep(&card.id, card.png.clone());
                }
                match self.sink.reply(&m.tweet_id, reply).await {
                    Ok(Some(id)) => {
                        self.spend().add(now, costs::REPLY + if reply.card.is_some() { costs::ALT_TEXT } else { 0.0 });
                        self.executor.record_reply_id(&rec, &id).await;
                    }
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
        self.seed_spend(pinmaker_popdex::ws::now_ms()).await;
        let mut tick = tokio::time::interval(self.poll);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            self.step(pinmaker_popdex::ws::now_ms()).await;
        }
    }
}
