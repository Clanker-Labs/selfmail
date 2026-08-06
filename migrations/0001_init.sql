-- API keys: only the hash is stored; the key itself is shown once at creation.
CREATE TABLE IF NOT EXISTS api_keys (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    name         TEXT    NOT NULL,
    key_hash     TEXT    NOT NULL UNIQUE,
    created_at   TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    last_used_at TEXT,
    revoked      INTEGER NOT NULL DEFAULT 0
);

-- Every send attempt, successful or not. The body is not stored: this is an
-- audit trail, not a mail archive, and keeping message bodies around is a
-- liability nobody asked for.
CREATE TABLE IF NOT EXISTS messages (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    api_key_id  INTEGER REFERENCES api_keys(id) ON DELETE SET NULL,
    to_addr     TEXT    NOT NULL,
    from_addr   TEXT    NOT NULL,
    subject     TEXT    NOT NULL,
    status      TEXT    NOT NULL,
    detail      TEXT,
    created_at  TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX IF NOT EXISTS idx_messages_created ON messages(created_at DESC);
