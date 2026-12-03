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

// -- X (Twitter) -------------------------------------------------------------------------

/// An X account linked to a wallet. Identity is the numeric user id; the handle is for display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XLink {
    pub x_user_id: String,
    pub wallet: String,
    pub handle: String,
    pub linked_ms: i64,
}

/// What a mention may do for this wallet, set on the site. Caps bound every command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct XSettings {
    pub mode: SessionMode,
    pub margin_usd: f64,
    pub leverage: u8,
    pub loss_limit_pct: f64,
    pub order_usd: f64,
    /// Largest volume target one command may ask for.
    pub max_target_usd: f64,
    /// Most volume that commands may start in one UTC day.
    pub daily_cap_usd: f64,
    pub trades_enabled: bool,
    pub max_trade_usd: f64,
    /// The user asked for no replies (X's opt-out rule).
    pub muted: bool,
    /// Send the end-of-session report by DM.
    pub dm_reports: bool,
}

impl Default for XSettings {
    fn default() -> Self {
        Self {
            mode: SessionMode::Paper,
            margin_usd: 500.0,
            leverage: 3,
            loss_limit_pct: 5.0,
            order_usd: 25.0,
            max_target_usd: 100_000.0,
            daily_cap_usd: 250_000.0,
            trades_enabled: false,
            max_trade_usd: 100.0,
            muted: false,
            dm_reports: false,
        }
    }
}

/// A mention the bot has seen, with what it did about it.
/// What X bills for, counted from the mention records since a time: posts read, replies
/// posted, and posted replies that carried an image (alt text is billed).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct XUsage {
    pub mentions: u64,
    pub replies: u64,
    pub cards: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct XMention {
    pub tweet_id: String,
    pub author_id: String,
    pub author_handle: Option<String>,
    pub wallet: Option<String>,
    pub text: String,
    pub created_ms: i64,
    pub received_ms: i64,
    pub command: Option<String>,
    /// "processing" while claimed, then "done", "refused", "error" or "ignored".
    pub outcome: String,
    pub reply_text: Option<String>,
    pub reply_id: Option<String>,
    /// The image card attached to the reply, if any (e.g. "report:42", "stats:epoch").
    pub card: Option<String>,
}

/// Sums over a wallet's fills since a time (stats replies).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct FillTotals {
    pub fills: u64,
    pub volume_usd: f64,
    pub maker_volume_usd: f64,
    pub fees_usd: f64,
    pub markout_usd: f64,
    pub markout_volume_usd: f64,
    pub markout_fees_usd: f64,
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

    /// Sums the wallet's fills since `since_ms`, only from sessions in `mode` and in `market`
    /// when given.
    async fn fill_totals(&self, wallet: &str, since_ms: i64, mode: Option<SessionMode>, market: Option<&str>) -> Result<FillTotals>;

    // -- X ---------------------------------------------------------------------------------
    async fn x_issue_code(&self, code: &str, wallet: &str, now_ms: i64, ttl_ms: i64) -> Result<()>;
    /// Consumes a fresh, unused code and links `x_user_id` to its wallet, replacing any older
    /// link of either side. None if the code is unknown, used or expired.
    async fn x_redeem_code(&self, code: &str, x_user_id: &str, handle: &str, now_ms: i64) -> Result<Option<XLink>>;
    async fn x_link_by_user(&self, x_user_id: &str) -> Result<Option<XLink>>;
    async fn x_link_by_wallet(&self, wallet: &str) -> Result<Option<XLink>>;
    /// Removes the wallet's link; false if there was none.
    async fn x_unlink(&self, wallet: &str) -> Result<bool>;
    async fn x_settings(&self, wallet: &str) -> Result<XSettings>;
    async fn x_put_settings(&self, wallet: &str, s: &XSettings, now_ms: i64) -> Result<()>;
    /// Claims a mention before acting on it; false if it was seen before (never act twice).
    async fn x_claim_mention(&self, m: &XMention) -> Result<bool>;
    async fn x_finish_mention(&self, tweet_id: &str, m: &XMention) -> Result<()>;
    async fn x_mentions_for(&self, author_id: &str, limit: i64) -> Result<Vec<XMention>>;
    async fn x_usage(&self, since_ms: i64) -> Result<XUsage>;
    async fn x_cursor(&self) -> Result<Option<String>>;
    async fn x_set_cursor(&self, since_id: &str) -> Result<()>;
}
