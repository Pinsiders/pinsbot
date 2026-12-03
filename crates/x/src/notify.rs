//! Report by DM. X allows one automated reply per post, so a session started by post cannot
//! announce its own end under that post. A user who turns on "report by DM" on the site gets
//! the Report card in a DM when the session finishes; everyone can still post `report`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use pinmaker_engine::SessionSnapshot;
use pinmaker_engine::types::Origin;
use serde_json::json;
use tokio::sync::broadcast;

use crate::client::costs;
use crate::executor::{Executor, Reply};
use crate::worker::{CardCache, Spend};

#[async_trait]
pub trait DmSink: Send + Sync {
    async fn dm(&self, user_id: &str, reply: &Reply) -> Result<(), String>;
}

/// Keeps DMs in memory and logs them (simulator, dry run, tests).
#[derive(Default)]
pub struct LogDm {
    pub sent: Mutex<Vec<(String, Reply)>>,
}

#[async_trait]
impl DmSink for LogDm {
    async fn dm(&self, user_id: &str, reply: &Reply) -> Result<(), String> {
        tracing::info!("x dm to {user_id}: {}{}", reply.text, if reply.card.is_some() { " [card]" } else { "" });
        self.sent.lock().expect("dm lock").push((user_id.to_string(), reply.clone()));
        Ok(())
    }
}

pub struct Notifier {
    pub executor: Arc<Executor>,
    pub sink: Arc<dyn DmSink>,
    pub spend: Arc<Mutex<Spend>>,
    pub cards: Option<Arc<CardCache>>,
}

impl Notifier {
    /// Follows the engine's snapshots; acts once per finished session that a post started.
    pub async fn run(self, mut rx: broadcast::Receiver<SessionSnapshot>) {
        let mut seen: VecDeque<i64> = VecDeque::new();
        loop {
            let s = match rx.recv().await {
                Ok(s) => s,
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!("x: report notifier skipped {n} snapshots");
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            };
            if !s.state.is_final() || s.config.origin != Origin::X || seen.contains(&s.id) {
                continue;
            }
            seen.push_back(s.id);
            if seen.len() > 1000 {
                seen.pop_front();
            }
            self.on_finished(&s, pinmaker_popdex::ws::now_ms()).await;
        }
    }

    /// Sends the Report card by DM if the user asked for it and is not muted. Returns whether
    /// a DM went out.
    pub async fn on_finished(&self, s: &SessionSnapshot, now: i64) -> bool {
        let store = &self.executor.store;
        let Some(link) = store.x_link_by_wallet(&s.wallet).await.ok().flatten() else { return false };
        let settings = store.x_settings(&s.wallet).await.unwrap_or_default();
        if !settings.dm_reports || settings.muted {
            return false;
        }
        if !self.spend.lock().expect("spend lock").allows(now, costs::DM + costs::ALT_TEXT) {
            return false;
        }
        let reply = match self.executor.report_for_snapshot(&link.handle, s) {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("x: report card for session {} failed: {e}", s.id);
                return false;
            }
        };
        if let (Some(cache), Some(card)) = (&self.cards, &reply.card) {
            cache.keep(&card.id, card.png.clone());
        }
        match self.sink.dm(&link.x_user_id, &reply).await {
            Ok(()) => {
                self.spend.lock().expect("spend lock").add(now, costs::DM + costs::ALT_TEXT);
                let _ = store.audit(now, Some(&s.wallet), "x.dm_report", &json!({"session": s.id})).await;
                true
            }
            Err(e) => {
                // most often: the user does not accept DMs from the bot
                tracing::warn!("x: report DM for session {} failed: {e}", s.id);
                false
            }
        }
    }
}
