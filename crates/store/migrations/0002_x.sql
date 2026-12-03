-- Pinmaker on X: linked accounts, one-time link codes, per-wallet settings, processed
-- mentions (idempotency across restarts) and the mentions cursor.

-- One X account per wallet and one wallet per X account. Identity is X's numeric user id.
CREATE TABLE x_links (
    x_user_id TEXT PRIMARY KEY,
    wallet    TEXT NOT NULL UNIQUE REFERENCES users (wallet),
    handle    TEXT NOT NULL,
    linked_ms BIGINT NOT NULL
);

CREATE TABLE x_link_codes (
    code       TEXT PRIMARY KEY,
    wallet     TEXT NOT NULL REFERENCES users (wallet),
    created_ms BIGINT NOT NULL,
    expires_ms BIGINT NOT NULL,
    used_ms    BIGINT
);
CREATE INDEX x_link_codes_wallet ON x_link_codes (wallet);

-- Settings as JSON text, so new fields need no migration.
CREATE TABLE x_settings (
    wallet     TEXT PRIMARY KEY REFERENCES users (wallet),
    settings   TEXT NOT NULL,
    updated_ms BIGINT NOT NULL
);

-- A mention is claimed before it is acted on, so a crash never acts twice.
CREATE TABLE x_mentions (
    tweet_id      TEXT PRIMARY KEY,
    author_id     TEXT NOT NULL,
    author_handle TEXT,
    wallet        TEXT,
    text          TEXT NOT NULL,
    created_ms    BIGINT NOT NULL,
    received_ms   BIGINT NOT NULL,
    command       TEXT,
    outcome       TEXT NOT NULL,
    reply_text    TEXT,
    reply_id      TEXT,
    card          TEXT
);
CREATE INDEX x_mentions_author ON x_mentions (author_id, received_ms DESC);

CREATE TABLE x_cursor (
    id       SMALLINT PRIMARY KEY CHECK (id = 1),
    since_id TEXT NOT NULL
);
