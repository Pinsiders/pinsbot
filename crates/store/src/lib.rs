//! Pinmaker persistence: users, sealed agent keys, sessions, fills, sign-in nonces, and
//! an append-only, hash-chained audit log.
//!
//! [`Store`] has two backends: [`MemStore`] (tests, local paper runs) and [`PgStore`]
//! (Postgres via sqlx; the audit table rejects UPDATE, DELETE and TRUNCATE in the
//! database itself).

pub mod crypto;
mod mem;
mod pg;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

pub use crypto::{MasterKey, Sealed};
pub use mem::MemStore;
pub use pg::PgStore;

#[derive(Debug, Error)]
pub enum Error {
    #[error("database: {0}")]
    Db(#[from] sqlx::Error),
    #[error("migration: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("crypto: {0}")]
    Crypto(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("invalid: {0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentRole {
    Trading,
    Safety,
}

impl AgentRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trading => "trading",
            Self::Safety => "safety",
        }
    }
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "trading" => Ok(Self::Trading),
            "safety" => Ok(Self::Safety),
            _ => Err(Error::Invalid(format!("agent role {s:?}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentStatus {
    /// Key generated, approval not yet seen on PopDEX.
    Pending,
    Active,
    Revoked,
    Expired,
}

impl AgentStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::Revoked => "revoked",
            Self::Expired => "expired",
        }
    }
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "pending" => Ok(Self::Pending),
            "active" => Ok(Self::Active),
            "revoked" => Ok(Self::Revoked),
            "expired" => Ok(Self::Expired),
            _ => Err(Error::Invalid(format!("agent status {s:?}"))),
        }
    }
    pub fn is_live(self) -> bool {
        matches!(self, Self::Pending | Self::Active)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRecord {
    pub address: String,
    pub wallet: String,
    pub role: AgentRole,
    pub status: AgentStatus,
    pub sealed: Sealed,
    pub expires_at_ms: i64,
    pub created_ms: i64,
    pub updated_ms: i64,
}

impl AgentRecord {
    pub fn aad(&self) -> Vec<u8> {
        crypto::agent_aad(&self.wallet, &self.address, self.role.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionMode {
    Paper,
    Live,
}

impl SessionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Paper => "paper",
            Self::Live => "live",
        }
    }
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "paper" => Ok(Self::Paper),
            "live" => Ok(Self::Live),
            _ => Err(Error::Invalid(format!("session mode {s:?}"))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SessionRecord {
    pub id: i64,
    pub wallet: String,
    pub mode: SessionMode,
    pub config: Value,
    pub state: String,
    pub started_ms: i64,
    pub stopped_ms: Option<i64>,
    pub stop_reason: Option<String>,
    pub stats: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FillRecord {
    pub session_id: i64,
    pub exec_id: String,
    pub wallet: String,
    pub market: String,
    /// +1 bought, -1 sold
    pub side: i8,
    pub px: f64,
    pub qty: f64,
    /// USD, positive = paid
    pub fee: f64,
    pub maker: bool,
    pub ts_ms: i64,
    /// Venue mid when the fill was observed.
    pub mid: Option<f64>,
    /// USD: side * (mid 5 s later - px) * qty. Positive = the fill was good for the user.
    pub markout_5s: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AuditEntry {
    pub seq: i64,
    pub ts_ms: i64,
    pub wallet: Option<String>,
    pub kind: String,
    /// Exact JSON text that was hashed.
    pub detail: String,
    #[serde(serialize_with = "ser_hex")]
    pub prev_hash: Vec<u8>,
    #[serde(serialize_with = "ser_hex")]
    pub hash: Vec<u8>,
}

fn ser_hex<S: serde::Serializer>(v: &[u8], s: S) -> std::result::Result<S::Ok, S::Error> {
    s.serialize_str(&hex::encode(v))
}

pub const AUDIT_GENESIS: [u8; 32] = [0u8; 32];

/// sha256(prev_hash || seq || ts_ms || wallet || 0x00 || kind || 0x00 || detail).
pub fn audit_hash(prev: &[u8], seq: i64, ts_ms: i64, wallet: Option<&str>, kind: &str, detail: &str) -> [u8; 32] {
    let mut buf = Vec::with_capacity(prev.len() + 32 + kind.len() + detail.len());
    buf.extend_from_slice(prev);
    buf.extend_from_slice(&seq.to_be_bytes());
    buf.extend_from_slice(&ts_ms.to_be_bytes());
    buf.extend_from_slice(wallet.unwrap_or("").as_bytes());
    buf.push(0);
    buf.extend_from_slice(kind.as_bytes());
    buf.push(0);
    buf.extend_from_slice(detail.as_bytes());
    crypto::sha256(&buf)
}

/// Checks the whole chain. Returns the number of entries, or the first bad sequence number.
pub fn verify_audit_chain(entries: &[AuditEntry]) -> std::result::Result<usize, i64> {
    let mut prev = AUDIT_GENESIS.to_vec();
    for (i, e) in entries.iter().enumerate() {
        let expected_seq = i as i64 + 1;
        if e.seq != expected_seq || e.prev_hash != prev || e.hash != audit_hash(&prev, e.seq, e.ts_ms, e.wallet.as_deref(), &e.kind, &e.detail) {
            return Err(e.seq);
        }
        prev.clone_from(&e.hash);
    }
    Ok(entries.len())
}

pub fn normalize_wallet(w: &str) -> Result<String> {
    let w = w.trim().to_lowercase();
    if w.len() != 42 || !w.starts_with("0x") || !w[2..].bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Invalid(format!("not an address: {w:?}")));
    }
    Ok(w)
}

#[async_trait]
pub trait Store: Send + Sync {
    async fn upsert_user(&self, wallet: &str, now_ms: i64) -> Result<()>;

    /// Fails with `Conflict` if the wallet already has a live (pending or active) agent in that role.
    async fn insert_agent(&self, a: &AgentRecord) -> Result<()>;
    async fn agents(&self, wallet: &str) -> Result<Vec<AgentRecord>>;
    async fn set_agent_status(&self, address: &str, status: AgentStatus, expires_at_ms: Option<i64>, now_ms: i64) -> Result<()>;

    /// Fails with `Conflict` if the wallet already has a running session.
    async fn create_session(&self, wallet: &str, mode: SessionMode, config: &Value, started_ms: i64) -> Result<i64>;
    async fn set_session_state(&self, id: i64, state: &str) -> Result<()>;
    async fn finish_session(&self, id: i64, stopped_ms: i64, state: &str, reason: &str, stats: &Value) -> Result<()>;
    async fn session(&self, id: i64) -> Result<SessionRecord>;
    async fn sessions(&self, wallet: &str, limit: i64) -> Result<Vec<SessionRecord>>;
    async fn running_sessions(&self) -> Result<Vec<SessionRecord>>;

    /// Idempotent on (session_id, exec_id): returns false for a duplicate.
    async fn insert_fill(&self, f: &FillRecord) -> Result<bool>;
    async fn set_markout(&self, session_id: i64, exec_id: &str, markout_5s: f64) -> Result<()>;
    async fn fills(&self, wallet: &str, since_ms: i64, limit: i64) -> Result<Vec<FillRecord>>;

    async fn audit(&self, ts_ms: i64, wallet: Option<&str>, kind: &str, detail: &Value) -> Result<AuditEntry>;
    async fn audit_for(&self, wallet: &str, limit: i64) -> Result<Vec<AuditEntry>>;
    async fn audit_all(&self) -> Result<Vec<AuditEntry>>;

    async fn issue_nonce(&self, nonce: &str, now_ms: i64) -> Result<()>;
    /// True once per nonce, and only within `max_age_ms` of issue.
    async fn consume_nonce(&self, nonce: &str, now_ms: i64, max_age_ms: i64) -> Result<bool>;
}
