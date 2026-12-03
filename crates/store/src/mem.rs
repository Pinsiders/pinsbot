//! In-memory store with the same rules as Postgres (tests and local paper runs).

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::Value;

use crate::{
    AUDIT_GENESIS, AgentRecord, AgentStatus, AuditEntry, Error, FillRecord, FillTotals, Result, SessionMode, SessionRecord, Store, XLink, XMention, XSettings,
    XUsage, audit_hash,
};

#[derive(Default)]
struct Inner {
    users: HashMap<String, (i64, i64)>,
    agents: Vec<AgentRecord>,
    sessions: Vec<SessionRecord>,
    fills: Vec<FillRecord>,
    audit: Vec<AuditEntry>,
    nonces: HashMap<String, (i64, Option<i64>)>,
    x_links: Vec<XLink>,
    /// code -> (wallet, expires_ms, used_ms)
    x_codes: HashMap<String, (String, i64, Option<i64>)>,
    x_settings: HashMap<String, XSettings>,
    x_mentions: Vec<XMention>,
    x_cursor: Option<String>,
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

    async fn fill_totals(&self, wallet: &str, since_ms: i64, mode: Option<SessionMode>, market: Option<&str>) -> Result<FillTotals> {
        let g = self.lock();
        let mut t = FillTotals::default();
        let in_mode = |sid: i64| mode.is_none_or(|m| g.sessions.iter().any(|s| s.id == sid && s.mode == m));
        for f in g.fills.iter().filter(|f| f.wallet == wallet && f.ts_ms >= since_ms && in_mode(f.session_id) && market.is_none_or(|m| f.market == m)) {
            let notional = f.px * f.qty;
            t.fills += 1;
            t.volume_usd += notional;
            if f.maker {
                t.maker_volume_usd += notional;
            }
            t.fees_usd += f.fee;
            if let Some(m) = f.markout_5s {
                t.markout_usd += m;
                t.markout_volume_usd += notional;
                t.markout_fees_usd += f.fee;
            }
        }
        Ok(t)
    }

    async fn x_issue_code(&self, code: &str, wallet: &str, now_ms: i64, ttl_ms: i64) -> Result<()> {
        let mut g = self.lock();
        if !g.users.contains_key(wallet) {
            return Err(Error::NotFound(format!("user {wallet}")));
        }
        if g.x_codes.contains_key(code) {
            return Err(Error::Conflict("code exists".into()));
        }
        g.x_codes.insert(code.to_string(), (wallet.to_string(), now_ms + ttl_ms, None));
        Ok(())
    }

    async fn x_redeem_code(&self, code: &str, x_user_id: &str, handle: &str, now_ms: i64) -> Result<Option<XLink>> {
        let mut g = self.lock();
        let wallet = match g.x_codes.get_mut(code) {
            Some((wallet, expires, used @ None)) if now_ms <= *expires => {
                *used = Some(now_ms);
                wallet.clone()
            }
            _ => return Ok(None),
        };
        g.x_links.retain(|l| l.x_user_id != x_user_id && l.wallet != wallet);
        let link = XLink { x_user_id: x_user_id.to_string(), wallet, handle: handle.to_string(), linked_ms: now_ms };
        g.x_links.push(link.clone());
        Ok(Some(link))
    }

    async fn x_link_by_user(&self, x_user_id: &str) -> Result<Option<XLink>> {
        Ok(self.lock().x_links.iter().find(|l| l.x_user_id == x_user_id).cloned())
    }

    async fn x_link_by_wallet(&self, wallet: &str) -> Result<Option<XLink>> {
        Ok(self.lock().x_links.iter().find(|l| l.wallet == wallet).cloned())
    }

    async fn x_unlink(&self, wallet: &str) -> Result<bool> {
        let mut g = self.lock();
        let n = g.x_links.len();
        g.x_links.retain(|l| l.wallet != wallet);
        Ok(g.x_links.len() != n)
    }

    async fn x_settings(&self, wallet: &str) -> Result<XSettings> {
        Ok(self.lock().x_settings.get(wallet).cloned().unwrap_or_default())
    }

    async fn x_put_settings(&self, wallet: &str, s: &XSettings, _now_ms: i64) -> Result<()> {
        let mut g = self.lock();
        if !g.users.contains_key(wallet) {
            return Err(Error::NotFound(format!("user {wallet}")));
        }
        g.x_settings.insert(wallet.to_string(), s.clone());
        Ok(())
    }

    async fn x_claim_mention(&self, m: &XMention) -> Result<bool> {
        let mut g = self.lock();
        if g.x_mentions.iter().any(|x| x.tweet_id == m.tweet_id) {
            return Ok(false);
        }
        g.x_mentions.push(m.clone());
        Ok(true)
    }

    async fn x_finish_mention(&self, tweet_id: &str, m: &XMention) -> Result<()> {
        let mut g = self.lock();
        let x = g.x_mentions.iter_mut().find(|x| x.tweet_id == tweet_id).ok_or_else(|| Error::NotFound(format!("mention {tweet_id}")))?;
        *x = m.clone();
        Ok(())
    }

    async fn x_mentions_for(&self, author_id: &str, limit: i64) -> Result<Vec<XMention>> {
        let g = self.lock();
        let mut v: Vec<_> = g.x_mentions.iter().filter(|m| m.author_id == author_id).cloned().collect();
        // newest first; posts from the same millisecond by post id (ids grow with time)
        v.sort_by(|a, b| (b.received_ms, b.tweet_id.len(), &b.tweet_id).cmp(&(a.received_ms, a.tweet_id.len(), &a.tweet_id)));
        v.truncate(limit.max(0) as usize);
        Ok(v)
    }

    async fn x_usage(&self, since_ms: i64) -> Result<XUsage> {
        let g = self.lock();
        let recent = g.x_mentions.iter().filter(|m| m.received_ms >= since_ms);
        let mut u = XUsage::default();
        for m in recent {
            u.mentions += 1;
            if m.reply_id.is_some() {
                u.replies += 1;
                u.cards += u64::from(m.card.is_some());
            }
        }
        Ok(u)
    }

    async fn x_cursor(&self) -> Result<Option<String>> {
        Ok(self.lock().x_cursor.clone())
    }

    async fn x_set_cursor(&self, since_id: &str) -> Result<()> {
        self.lock().x_cursor = Some(since_id.to_string());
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
