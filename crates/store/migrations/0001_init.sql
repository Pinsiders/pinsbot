-- Pinmaker persistence. Wallets and agent addresses are lowercase 0x hex.

CREATE TABLE users (
    wallet        TEXT PRIMARY KEY,
    created_ms    BIGINT NOT NULL,
    last_login_ms BIGINT NOT NULL
);

-- Agent keys, sealed with envelope encryption (see crypto.rs). The plaintext key never
-- reaches the database.
CREATE TABLE agents (
    address       TEXT PRIMARY KEY,
    wallet        TEXT NOT NULL REFERENCES users (wallet),
    role          TEXT NOT NULL CHECK (role IN ('trading', 'safety')),
    status        TEXT NOT NULL CHECK (status IN ('pending', 'active', 'revoked', 'expired')),
    kek_id        TEXT NOT NULL,
    wrapped_dek   BYTEA NOT NULL,
    sealed_key    BYTEA NOT NULL,
    expires_at_ms BIGINT NOT NULL,
    created_ms    BIGINT NOT NULL,
    updated_ms    BIGINT NOT NULL
);
CREATE INDEX agents_wallet ON agents (wallet);
CREATE UNIQUE INDEX agents_one_live_per_role ON agents (wallet, role) WHERE status IN ('pending', 'active');

CREATE TABLE sessions (
    id          BIGSERIAL PRIMARY KEY,
    wallet      TEXT NOT NULL REFERENCES users (wallet),
    mode        TEXT NOT NULL CHECK (mode IN ('paper', 'live')),
    config      TEXT NOT NULL,
    state       TEXT NOT NULL,
    started_ms  BIGINT NOT NULL,
    stopped_ms  BIGINT,
    stop_reason TEXT,
    stats       TEXT
);
CREATE INDEX sessions_wallet ON sessions (wallet, started_ms DESC);
CREATE UNIQUE INDEX sessions_one_running ON sessions (wallet) WHERE stopped_ms IS NULL;

CREATE TABLE fills (
    session_id BIGINT NOT NULL REFERENCES sessions (id),
    exec_id    TEXT NOT NULL,
    wallet     TEXT NOT NULL,
    market     TEXT NOT NULL,
    side       SMALLINT NOT NULL CHECK (side IN (-1, 1)),
    px         DOUBLE PRECISION NOT NULL,
    qty        DOUBLE PRECISION NOT NULL,
    fee        DOUBLE PRECISION NOT NULL,
    maker      BOOLEAN NOT NULL,
    ts_ms      BIGINT NOT NULL,
    mid        DOUBLE PRECISION,
    markout_5s DOUBLE PRECISION,
    PRIMARY KEY (session_id, exec_id)
);
CREATE INDEX fills_wallet_ts ON fills (wallet, ts_ms);

-- Append-only, hash-chained: hash = sha256(prev_hash || seq || ts_ms || wallet || kind || detail).
-- detail is stored as the exact JSON text that was hashed.
CREATE TABLE audit_log (
    seq       BIGINT PRIMARY KEY,
    ts_ms     BIGINT NOT NULL,
    wallet    TEXT,
    kind      TEXT NOT NULL,
    detail    TEXT NOT NULL,
    prev_hash BYTEA NOT NULL,
    hash      BYTEA NOT NULL
);
CREATE INDEX audit_wallet ON audit_log (wallet, seq);

CREATE FUNCTION audit_log_append_only() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'audit_log is append-only';
END
$$;
CREATE TRIGGER audit_log_no_update BEFORE UPDATE OR DELETE ON audit_log
    FOR EACH ROW EXECUTE FUNCTION audit_log_append_only();
CREATE TRIGGER audit_log_no_truncate BEFORE TRUNCATE ON audit_log
    FOR EACH STATEMENT EXECUTE FUNCTION audit_log_append_only();

CREATE TABLE siwe_nonces (
    nonce     TEXT PRIMARY KEY,
    issued_ms BIGINT NOT NULL,
    used_ms   BIGINT
);
