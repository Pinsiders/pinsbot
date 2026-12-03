//! Postgres backend (sqlx). Migrations are embedded and run on connect.

use async_trait::async_trait;
use serde_json::Value;
use sqlx::Row;
use sqlx::postgres::{PgPool, PgPoolOptions, PgRow};

use crate::{
    AUDIT_GENESIS, AgentRecord, AgentRole, AgentStatus, AuditEntry, Error, FillRecord, Result, Sealed, SessionMode, SessionRecord,
    Store, audit_hash,
};

/// Serializes audit appends so sequence numbers and the hash chain never fork.
const AUDIT_LOCK_KEY: i64 = 0x5049_4e4d_4155_4454; // "PINMAUDT"

#[derive(Clone)]
pub struct PgStore {
    pool: PgPool,
}

fn conflict_or(e: sqlx::Error, what: &str) -> Error {
    match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => Error::Conflict(what.to_string()),
        sqlx::Error::Database(d) if d.is_foreign_key_violation() => Error::NotFound(what.to_string()),
        _ => Error::Db(e),
    }
}

fn agent_from(r: &PgRow) -> Result<AgentRecord> {
    Ok(AgentRecord {
        address: r.try_get("address")?,
        wallet: r.try_get("wallet")?,
        role: AgentRole::parse(r.try_get::<&str, _>("role")?)?,
        status: AgentStatus::parse(r.try_get::<&str, _>("status")?)?,
        sealed: Sealed { kek_id: r.try_get("kek_id")?, wrapped_dek: r.try_get("wrapped_dek")?, ciphertext: r.try_get("sealed_key")? },
        expires_at_ms: r.try_get("expires_at_ms")?,
        created_ms: r.try_get("created_ms")?,
        updated_ms: r.try_get("updated_ms")?,
    })
}

fn json_col(r: &PgRow, col: &str) -> Result<Option<Value>> {
    let s: Option<String> = r.try_get(col)?;
    s.map(|s| serde_json::from_str(&s).map_err(|e| Error::Invalid(format!("{col}: {e}")))).transpose()
}

fn session_from(r: &PgRow) -> Result<SessionRecord> {
    Ok(SessionRecord {
        id: r.try_get("id")?,
        wallet: r.try_get("wallet")?,
        mode: SessionMode::parse(r.try_get::<&str, _>("mode")?)?,
        config: json_col(r, "config")?.unwrap_or(Value::Null),
        state: r.try_get("state")?,
        started_ms: r.try_get("started_ms")?,
        stopped_ms: r.try_get("stopped_ms")?,
        stop_reason: r.try_get("stop_reason")?,
        stats: json_col(r, "stats")?,
    })
}

fn fill_from(r: &PgRow) -> Result<FillRecord> {
    Ok(FillRecord {
        session_id: r.try_get("session_id")?,
        exec_id: r.try_get("exec_id")?,
        wallet: r.try_get("wallet")?,
        market: r.try_get("market")?,
        side: r.try_get::<i16, _>("side")? as i8,
        px: r.try_get("px")?,
        qty: r.try_get("qty")?,
        fee: r.try_get("fee")?,
        maker: r.try_get("maker")?,
        ts_ms: r.try_get("ts_ms")?,
        mid: r.try_get("mid")?,
        markout_5s: r.try_get("markout_5s")?,
    })
}

fn audit_from(r: &PgRow) -> Result<AuditEntry> {
    Ok(AuditEntry {
        seq: r.try_get("seq")?,
        ts_ms: r.try_get("ts_ms")?,
        wallet: r.try_get("wallet")?,
        kind: r.try_get("kind")?,
        detail: r.try_get("detail")?,
        prev_hash: r.try_get("prev_hash")?,
        hash: r.try_get("hash")?,
    })
}

const SESSION_COLS: &str = "id, wallet, mode, config, state, started_ms, stopped_ms, stop_reason, stats";

impl PgStore {
    pub async fn connect(url: &str) -> Result<Self> {
        let pool = PgPoolOptions::new().max_connections(8).connect(url).await?;
        sqlx::migrate!("./migrations").run(&pool).await?;
        Ok(Self { pool })
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }
}

#[async_trait]
impl Store for PgStore {
    async fn upsert_user(&self, wallet: &str, now_ms: i64) -> Result<()> {
        sqlx::query("INSERT INTO users (wallet, created_ms, last_login_ms) VALUES ($1, $2, $2) ON CONFLICT (wallet) DO UPDATE SET last_login_ms = $2")
            .bind(wallet)
            .bind(now_ms)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn insert_agent(&self, a: &AgentRecord) -> Result<()> {
        sqlx::query(
            "INSERT INTO agents (address, wallet, role, status, kek_id, wrapped_dek, sealed_key, expires_at_ms, created_ms, updated_ms) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(&a.address)
        .bind(&a.wallet)
        .bind(a.role.as_str())
        .bind(a.status.as_str())
        .bind(&a.sealed.kek_id)
        .bind(&a.sealed.wrapped_dek)
        .bind(&a.sealed.ciphertext)
        .bind(a.expires_at_ms)
        .bind(a.created_ms)
        .bind(a.updated_ms)
        .execute(&self.pool)
        .await
        .map_err(|e| conflict_or(e, &format!("{} already has a live {} agent (or user missing)", a.wallet, a.role.as_str())))?;
        Ok(())
    }

    async fn agents(&self, wallet: &str) -> Result<Vec<AgentRecord>> {
        sqlx::query("SELECT * FROM agents WHERE wallet = $1 ORDER BY created_ms DESC")
            .bind(wallet)
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(agent_from)
            .collect()
    }

    async fn set_agent_status(&self, address: &str, status: AgentStatus, expires_at_ms: Option<i64>, now_ms: i64) -> Result<()> {
        let r = sqlx::query("UPDATE agents SET status = $2, expires_at_ms = COALESCE($3, expires_at_ms), updated_ms = $4 WHERE address = $1")
            .bind(address)
            .bind(status.as_str())
            .bind(expires_at_ms)
            .bind(now_ms)
            .execute(&self.pool)
            .await?;
        if r.rows_affected() == 0 {
            return Err(Error::NotFound(format!("agent {address}")));
        }
        Ok(())
    }

    async fn create_session(&self, wallet: &str, mode: SessionMode, config: &Value, started_ms: i64) -> Result<i64> {
        let r = sqlx::query("INSERT INTO sessions (wallet, mode, config, state, started_ms) VALUES ($1, $2, $3, 'starting', $4) RETURNING id")
            .bind(wallet)
            .bind(mode.as_str())
            .bind(config.to_string())
            .bind(started_ms)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| conflict_or(e, &format!("{wallet} already has a running session (or user missing)")))?;
        Ok(r.try_get("id")?)
    }

    async fn set_session_state(&self, id: i64, state: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET state = $2 WHERE id = $1").bind(id).bind(state).execute(&self.pool).await?;
        Ok(())
    }

    async fn finish_session(&self, id: i64, stopped_ms: i64, state: &str, reason: &str, stats: &Value) -> Result<()> {
        sqlx::query("UPDATE sessions SET state = $2, stopped_ms = $3, stop_reason = $4, stats = $5 WHERE id = $1")
            .bind(id)
            .bind(state)
            .bind(stopped_ms)
            .bind(reason)
            .bind(stats.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn session(&self, id: i64) -> Result<SessionRecord> {
        let q = sqlx::AssertSqlSafe(format!("SELECT {SESSION_COLS} FROM sessions WHERE id = $1"));
        let r = sqlx::query(q).bind(id).fetch_optional(&self.pool).await?.ok_or_else(|| Error::NotFound(format!("session {id}")))?;
        session_from(&r)
    }

    async fn sessions(&self, wallet: &str, limit: i64) -> Result<Vec<SessionRecord>> {
        let q = sqlx::AssertSqlSafe(format!("SELECT {SESSION_COLS} FROM sessions WHERE wallet = $1 ORDER BY id DESC LIMIT $2"));
        sqlx::query(q).bind(wallet).bind(limit).fetch_all(&self.pool).await?.iter().map(session_from).collect()
    }

    async fn running_sessions(&self) -> Result<Vec<SessionRecord>> {
        let q = sqlx::AssertSqlSafe(format!("SELECT {SESSION_COLS} FROM sessions WHERE stopped_ms IS NULL ORDER BY id"));
        sqlx::query(q).fetch_all(&self.pool).await?.iter().map(session_from).collect()
    }

    async fn insert_fill(&self, f: &FillRecord) -> Result<bool> {
        let r = sqlx::query(
            "INSERT INTO fills (session_id, exec_id, wallet, market, side, px, qty, fee, maker, ts_ms, mid, markout_5s) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) ON CONFLICT DO NOTHING",
        )
        .bind(f.session_id)
        .bind(&f.exec_id)
        .bind(&f.wallet)
        .bind(&f.market)
        .bind(i16::from(f.side))
        .bind(f.px)
        .bind(f.qty)
        .bind(f.fee)
        .bind(f.maker)
        .bind(f.ts_ms)
        .bind(f.mid)
        .bind(f.markout_5s)
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected() == 1)
    }

    async fn set_markout(&self, session_id: i64, exec_id: &str, markout_5s: f64) -> Result<()> {
        sqlx::query("UPDATE fills SET markout_5s = $3 WHERE session_id = $1 AND exec_id = $2")
            .bind(session_id)
            .bind(exec_id)
            .bind(markout_5s)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn fills(&self, wallet: &str, since_ms: i64, limit: i64) -> Result<Vec<FillRecord>> {
        sqlx::query("SELECT * FROM fills WHERE wallet = $1 AND ts_ms >= $2 ORDER BY ts_ms DESC LIMIT $3")
            .bind(wallet)
            .bind(since_ms)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(fill_from)
            .collect()
    }

    async fn audit(&self, ts_ms: i64, wallet: Option<&str>, kind: &str, detail: &Value) -> Result<AuditEntry> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(AUDIT_LOCK_KEY).execute(&mut *tx).await?;
        let last = sqlx::query("SELECT seq, hash FROM audit_log ORDER BY seq DESC LIMIT 1").fetch_optional(&mut *tx).await?;
        let (seq, prev) = match last {
            Some(r) => (r.try_get::<i64, _>("seq")? + 1, r.try_get::<Vec<u8>, _>("hash")?),
            None => (1, AUDIT_GENESIS.to_vec()),
        };
        let detail = detail.to_string();
        let hash = audit_hash(&prev, seq, ts_ms, wallet, kind, &detail).to_vec();
        sqlx::query("INSERT INTO audit_log (seq, ts_ms, wallet, kind, detail, prev_hash, hash) VALUES ($1, $2, $3, $4, $5, $6, $7)")
            .bind(seq)
            .bind(ts_ms)
            .bind(wallet)
            .bind(kind)
            .bind(&detail)
            .bind(&prev)
            .bind(&hash)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(AuditEntry { seq, ts_ms, wallet: wallet.map(str::to_string), kind: kind.to_string(), detail, prev_hash: prev, hash })
    }

    async fn audit_for(&self, wallet: &str, limit: i64) -> Result<Vec<AuditEntry>> {
        sqlx::query("SELECT * FROM audit_log WHERE wallet = $1 ORDER BY seq DESC LIMIT $2")
            .bind(wallet)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(audit_from)
            .collect()
    }

    async fn audit_all(&self) -> Result<Vec<AuditEntry>> {
        sqlx::query("SELECT * FROM audit_log ORDER BY seq").fetch_all(&self.pool).await?.iter().map(audit_from).collect()
    }

    async fn issue_nonce(&self, nonce: &str, now_ms: i64) -> Result<()> {
        sqlx::query("INSERT INTO siwe_nonces (nonce, issued_ms) VALUES ($1, $2)")
            .bind(nonce)
            .bind(now_ms)
            .execute(&self.pool)
            .await
            .map_err(|e| conflict_or(e, "nonce exists"))?;
        Ok(())
    }

    async fn consume_nonce(&self, nonce: &str, now_ms: i64, max_age_ms: i64) -> Result<bool> {
        let r = sqlx::query("UPDATE siwe_nonces SET used_ms = $2 WHERE nonce = $1 AND used_ms IS NULL AND $2 - issued_ms <= $3")
            .bind(nonce)
            .bind(now_ms)
            .bind(max_age_ms)
            .execute(&self.pool)
            .await?;
        Ok(r.rows_affected() == 1)
    }
}
