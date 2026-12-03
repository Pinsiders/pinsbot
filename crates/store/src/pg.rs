//! Postgres backend (sqlx). Migrations are embedded and run on connect.

use async_trait::async_trait;
use serde_json::Value;
use sqlx::Row;
use sqlx::postgres::{PgPool, PgPoolOptions, PgRow};

use crate::{
    AUDIT_GENESIS, AgentRecord, AgentRole, AgentStatus, AuditEntry, Error, FillRecord, FillTotals, Result, Sealed, SessionMode, SessionRecord, Store, XLink,
    XMention, XSettings, XUsage, audit_hash,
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

fn link_from(r: &PgRow) -> Result<XLink> {
    Ok(XLink { x_user_id: r.try_get("x_user_id")?, wallet: r.try_get("wallet")?, handle: r.try_get("handle")?, linked_ms: r.try_get("linked_ms")? })
}

fn mention_from(r: &PgRow) -> Result<XMention> {
    Ok(XMention {
        tweet_id: r.try_get("tweet_id")?,
        author_id: r.try_get("author_id")?,
        author_handle: r.try_get("author_handle")?,
        wallet: r.try_get("wallet")?,
        text: r.try_get("text")?,
        created_ms: r.try_get("created_ms")?,
        received_ms: r.try_get("received_ms")?,
        command: r.try_get("command")?,
        outcome: r.try_get("outcome")?,
        reply_text: r.try_get("reply_text")?,
        reply_id: r.try_get("reply_id")?,
        card: r.try_get("card")?,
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

    async fn fill_totals(&self, wallet: &str, since_ms: i64, mode: Option<SessionMode>, market: Option<&str>) -> Result<FillTotals> {
        let r = sqlx::query(
            "SELECT COUNT(*)::BIGINT AS n, \
                    COALESCE(SUM(px * qty), 0) AS vol, \
                    COALESCE(SUM(CASE WHEN maker THEN px * qty ELSE 0 END), 0) AS mvol, \
                    COALESCE(SUM(fee), 0) AS fees, \
                    COALESCE(SUM(markout_5s), 0) AS mo, \
                    COALESCE(SUM(CASE WHEN markout_5s IS NOT NULL THEN px * qty ELSE 0 END), 0) AS movol, \
                    COALESCE(SUM(CASE WHEN markout_5s IS NOT NULL THEN fee ELSE 0 END), 0) AS mofees \
             FROM fills f WHERE f.wallet = $1 AND f.ts_ms >= $2 \
               AND ($3::TEXT IS NULL OR EXISTS (SELECT 1 FROM sessions s WHERE s.id = f.session_id AND s.mode = $3)) \
               AND ($4::TEXT IS NULL OR f.market = $4)",
        )
        .bind(wallet)
        .bind(since_ms)
        .bind(mode.map(SessionMode::as_str))
        .bind(market)
        .fetch_one(&self.pool)
        .await?;
        Ok(FillTotals {
            fills: r.try_get::<i64, _>("n")? as u64,
            volume_usd: r.try_get("vol")?,
            maker_volume_usd: r.try_get("mvol")?,
            fees_usd: r.try_get("fees")?,
            markout_usd: r.try_get("mo")?,
            markout_volume_usd: r.try_get("movol")?,
            markout_fees_usd: r.try_get("mofees")?,
        })
    }

    async fn x_issue_code(&self, code: &str, wallet: &str, now_ms: i64, ttl_ms: i64) -> Result<()> {
        sqlx::query("INSERT INTO x_link_codes (code, wallet, created_ms, expires_ms) VALUES ($1, $2, $3, $4)")
            .bind(code)
            .bind(wallet)
            .bind(now_ms)
            .bind(now_ms + ttl_ms)
            .execute(&self.pool)
            .await
            .map_err(|e| conflict_or(e, "code exists (or user missing)"))?;
        Ok(())
    }

    async fn x_redeem_code(&self, code: &str, x_user_id: &str, handle: &str, now_ms: i64) -> Result<Option<XLink>> {
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query("UPDATE x_link_codes SET used_ms = $2 WHERE code = $1 AND used_ms IS NULL AND expires_ms >= $2 RETURNING wallet")
            .bind(code)
            .bind(now_ms)
            .fetch_optional(&mut *tx)
            .await?;
        let Some(row) = row else { return Ok(None) };
        let wallet: String = row.try_get("wallet")?;
        sqlx::query("DELETE FROM x_links WHERE x_user_id = $1 OR wallet = $2").bind(x_user_id).bind(&wallet).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO x_links (x_user_id, wallet, handle, linked_ms) VALUES ($1, $2, $3, $4)")
            .bind(x_user_id)
            .bind(&wallet)
            .bind(handle)
            .bind(now_ms)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Some(XLink { x_user_id: x_user_id.to_string(), wallet, handle: handle.to_string(), linked_ms: now_ms }))
    }

    async fn x_link_by_user(&self, x_user_id: &str) -> Result<Option<XLink>> {
        sqlx::query("SELECT * FROM x_links WHERE x_user_id = $1").bind(x_user_id).fetch_optional(&self.pool).await?.as_ref().map(link_from).transpose()
    }

    async fn x_link_by_wallet(&self, wallet: &str) -> Result<Option<XLink>> {
        sqlx::query("SELECT * FROM x_links WHERE wallet = $1").bind(wallet).fetch_optional(&self.pool).await?.as_ref().map(link_from).transpose()
    }

    async fn x_unlink(&self, wallet: &str) -> Result<bool> {
        let r = sqlx::query("DELETE FROM x_links WHERE wallet = $1").bind(wallet).execute(&self.pool).await?;
        Ok(r.rows_affected() > 0)
    }

    async fn x_settings(&self, wallet: &str) -> Result<XSettings> {
        let row = sqlx::query("SELECT settings FROM x_settings WHERE wallet = $1").bind(wallet).fetch_optional(&self.pool).await?;
        match row {
            Some(r) => serde_json::from_str(&r.try_get::<String, _>("settings")?).map_err(|e| Error::Invalid(format!("x settings: {e}"))),
            None => Ok(XSettings::default()),
        }
    }

    async fn x_put_settings(&self, wallet: &str, s: &XSettings, now_ms: i64) -> Result<()> {
        sqlx::query(
            "INSERT INTO x_settings (wallet, settings, updated_ms) VALUES ($1, $2, $3) \
             ON CONFLICT (wallet) DO UPDATE SET settings = $2, updated_ms = $3",
        )
        .bind(wallet)
        .bind(serde_json::to_string(s).map_err(|e| Error::Invalid(e.to_string()))?)
        .bind(now_ms)
        .execute(&self.pool)
        .await
        .map_err(|e| conflict_or(e, "user missing"))?;
        Ok(())
    }

    async fn x_claim_mention(&self, m: &XMention) -> Result<bool> {
        let r = sqlx::query(
            "INSERT INTO x_mentions (tweet_id, author_id, author_handle, wallet, text, created_ms, received_ms, command, outcome, reply_text, reply_id, card) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) ON CONFLICT DO NOTHING",
        )
        .bind(&m.tweet_id)
        .bind(&m.author_id)
        .bind(&m.author_handle)
        .bind(&m.wallet)
        .bind(&m.text)
        .bind(m.created_ms)
        .bind(m.received_ms)
        .bind(&m.command)
        .bind(&m.outcome)
        .bind(&m.reply_text)
        .bind(&m.reply_id)
        .bind(&m.card)
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected() == 1)
    }

    async fn x_finish_mention(&self, tweet_id: &str, m: &XMention) -> Result<()> {
        sqlx::query("UPDATE x_mentions SET wallet = $2, command = $3, outcome = $4, reply_text = $5, reply_id = $6, card = $7 WHERE tweet_id = $1")
            .bind(tweet_id)
            .bind(&m.wallet)
            .bind(&m.command)
            .bind(&m.outcome)
            .bind(&m.reply_text)
            .bind(&m.reply_id)
            .bind(&m.card)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn x_mentions_for(&self, author_id: &str, limit: i64) -> Result<Vec<XMention>> {
        sqlx::query("SELECT * FROM x_mentions WHERE author_id = $1 ORDER BY received_ms DESC, length(tweet_id) DESC, tweet_id DESC LIMIT $2")
            .bind(author_id)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(mention_from)
            .collect()
    }

    async fn x_usage(&self, since_ms: i64) -> Result<XUsage> {
        let r = sqlx::query(
            "SELECT count(*) AS mentions, count(reply_id) AS replies, count(reply_id) FILTER (WHERE card IS NOT NULL) AS cards FROM x_mentions WHERE received_ms >= $1",
        )
        .bind(since_ms)
        .fetch_one(&self.pool)
        .await?;
        let n = |k: &str| r.try_get::<i64, _>(k).map(|v| v.max(0) as u64);
        Ok(XUsage { mentions: n("mentions")?, replies: n("replies")?, cards: n("cards")? })
    }

    async fn x_cursor(&self) -> Result<Option<String>> {
        Ok(sqlx::query("SELECT since_id FROM x_cursor WHERE id = 1").fetch_optional(&self.pool).await?.map(|r| r.try_get("since_id")).transpose()?)
    }

    async fn x_set_cursor(&self, since_id: &str) -> Result<()> {
        sqlx::query("INSERT INTO x_cursor (id, since_id) VALUES (1, $1) ON CONFLICT (id) DO UPDATE SET since_id = $1")
            .bind(since_id)
            .execute(&self.pool)
            .await?;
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
