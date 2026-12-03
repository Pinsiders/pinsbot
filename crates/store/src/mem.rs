//! In-memory store with the same rules as Postgres (tests and local paper runs).

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::Value;

use crate::{
    AUDIT_GENESIS, AgentRecord, AgentStatus, AuditEntry, Error, FillRecord, Result, SessionMode, SessionRecord, Store, audit_hash,
};

#[derive(Default)]
struct Inner {
    users: HashMap<String, (i64, i64)>,
    agents: Vec<AgentRecord>,
    sessions: Vec<SessionRecord>,
    fills: Vec<FillRecord>,
    audit: Vec<AuditEntry>,
    nonces: HashMap<String, (i64, Option<i64>)>,
}

#[derive(Default)]
pub struct MemStore {
    inner: Mutex<Inner>,
}

impl MemStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("store lock")
    }
}

#[async_trait]
impl Store for MemStore {
    async fn upsert_user(&self, wallet: &str, now_ms: i64) -> Result<()> {
        let mut g = self.lock();
        g.users.entry(wallet.to_string()).and_modify(|u| u.1 = now_ms).or_insert((now_ms, now_ms));
        Ok(())
    }

    async fn insert_agent(&self, a: &AgentRecord) -> Result<()> {
        let mut g = self.lock();
        if !g.users.contains_key(&a.wallet) {
            return Err(Error::NotFound(format!("user {}", a.wallet)));
        }
        if g.agents.iter().any(|x| x.address == a.address) {
            return Err(Error::Conflict(format!("agent {} exists", a.address)));
        }
        if a.status.is_live() && g.agents.iter().any(|x| x.wallet == a.wallet && x.role == a.role && x.status.is_live()) {
            return Err(Error::Conflict(format!("{} already has a live {} agent", a.wallet, a.role.as_str())));
        }
        g.agents.push(a.clone());
        Ok(())
    }

    async fn agents(&self, wallet: &str) -> Result<Vec<AgentRecord>> {
        let mut v: Vec<_> = self.lock().agents.iter().filter(|a| a.wallet == wallet).cloned().collect();
        v.sort_by_key(|a| std::cmp::Reverse(a.created_ms));
        Ok(v)
    }

    async fn set_agent_status(&self, address: &str, status: AgentStatus, expires_at_ms: Option<i64>, now_ms: i64) -> Result<()> {
        let mut g = self.lock();
        let a = g.agents.iter_mut().find(|a| a.address == address).ok_or_else(|| Error::NotFound(format!("agent {address}")))?;
        a.status = status;
        if let Some(e) = expires_at_ms {
            a.expires_at_ms = e;
        }
        a.updated_ms = now_ms;
        Ok(())
    }

    async fn create_session(&self, wallet: &str, mode: SessionMode, config: &Value, started_ms: i64) -> Result<i64> {
        let mut g = self.lock();
        if !g.users.contains_key(wallet) {
            return Err(Error::NotFound(format!("user {wallet}")));
        }
        if g.sessions.iter().any(|s| s.wallet == wallet && s.stopped_ms.is_none()) {
            return Err(Error::Conflict(format!("{wallet} already has a running session")));
        }
        let id = g.sessions.len() as i64 + 1;
        g.sessions.push(SessionRecord {
            id,
            wallet: wallet.to_string(),
            mode,
            config: config.clone(),
            state: "starting".into(),
            started_ms,
            stopped_ms: None,
            stop_reason: None,
            stats: None,
        });
        Ok(id)
    }

    async fn set_session_state(&self, id: i64, state: &str) -> Result<()> {
        let mut g = self.lock();
        let s = g.sessions.iter_mut().find(|s| s.id == id).ok_or_else(|| Error::NotFound(format!("session {id}")))?;
        s.state = state.to_string();
        Ok(())
    }

    async fn finish_session(&self, id: i64, stopped_ms: i64, state: &str, reason: &str, stats: &Value) -> Result<()> {
        let mut g = self.lock();
        let s = g.sessions.iter_mut().find(|s| s.id == id).ok_or_else(|| Error::NotFound(format!("session {id}")))?;
        s.state = state.to_string();
        s.stopped_ms = Some(stopped_ms);
        s.stop_reason = Some(reason.to_string());
        s.stats = Some(stats.clone());
        Ok(())
    }

    async fn session(&self, id: i64) -> Result<SessionRecord> {
        self.lock().sessions.iter().find(|s| s.id == id).cloned().ok_or_else(|| Error::NotFound(format!("session {id}")))
    }

    async fn sessions(&self, wallet: &str, limit: i64) -> Result<Vec<SessionRecord>> {
        let g = self.lock();
        Ok(g.sessions.iter().rev().filter(|s| s.wallet == wallet).take(limit.max(0) as usize).cloned().collect())
    }

    async fn running_sessions(&self) -> Result<Vec<SessionRecord>> {
        Ok(self.lock().sessions.iter().filter(|s| s.stopped_ms.is_none()).cloned().collect())
    }

    async fn insert_fill(&self, f: &FillRecord) -> Result<bool> {
        let mut g = self.lock();
        if g.fills.iter().any(|x| x.session_id == f.session_id && x.exec_id == f.exec_id) {
            return Ok(false);
        }
        g.fills.push(f.clone());
        Ok(true)
    }

    async fn set_markout(&self, session_id: i64, exec_id: &str, markout_5s: f64) -> Result<()> {
        let mut g = self.lock();
        if let Some(f) = g.fills.iter_mut().find(|x| x.session_id == session_id && x.exec_id == exec_id) {
            f.markout_5s = Some(markout_5s);
        }
        Ok(())
    }

    async fn fills(&self, wallet: &str, since_ms: i64, limit: i64) -> Result<Vec<FillRecord>> {
        let g = self.lock();
        let mut v: Vec<_> = g.fills.iter().filter(|f| f.wallet == wallet && f.ts_ms >= since_ms).cloned().collect();
        v.sort_by_key(|f| std::cmp::Reverse(f.ts_ms));
        v.truncate(limit.max(0) as usize);
        Ok(v)
    }

    async fn audit(&self, ts_ms: i64, wallet: Option<&str>, kind: &str, detail: &Value) -> Result<AuditEntry> {
        let mut g = self.lock();
        let (seq, prev) = g.audit.last().map_or((1, AUDIT_GENESIS.to_vec()), |e| (e.seq + 1, e.hash.clone()));
        let detail = detail.to_string();
        let hash = audit_hash(&prev, seq, ts_ms, wallet, kind, &detail).to_vec();
        let e = AuditEntry { seq, ts_ms, wallet: wallet.map(str::to_string), kind: kind.to_string(), detail, prev_hash: prev, hash };
        g.audit.push(e.clone());
        Ok(e)
    }

    async fn audit_for(&self, wallet: &str, limit: i64) -> Result<Vec<AuditEntry>> {
        let g = self.lock();
        Ok(g.audit.iter().rev().filter(|e| e.wallet.as_deref() == Some(wallet)).take(limit.max(0) as usize).cloned().collect())
    }

    async fn audit_all(&self) -> Result<Vec<AuditEntry>> {
        Ok(self.lock().audit.clone())
    }

    async fn issue_nonce(&self, nonce: &str, now_ms: i64) -> Result<()> {
        let mut g = self.lock();
        if g.nonces.contains_key(nonce) {
            return Err(Error::Conflict("nonce exists".into()));
        }
        g.nonces.insert(nonce.to_string(), (now_ms, None));
        Ok(())
    }

    async fn consume_nonce(&self, nonce: &str, now_ms: i64, max_age_ms: i64) -> Result<bool> {
        let mut g = self.lock();
        match g.nonces.get_mut(nonce) {
            Some((issued, used @ None)) if now_ms - *issued <= max_age_ms => {
                *used = Some(now_ms);
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}
