-- Runtime settings, editable from the platform. Values are JSON. Keys starting
-- with an underscore are internal (the HMAC secret) and never served.
CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- The outbound queue. Replaces `messages`: an email is now a row that moves
-- through queued -> sending -> sent/delivered/failed, with retries in between.
--
-- `payload` (bodies, attachments) is kept only while the email still has to be
-- delivered, then dropped. Retries and scheduled sends need the body; an audit
-- trail does not.
CREATE TABLE IF NOT EXISTS emails (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    api_key_id       INTEGER REFERENCES api_keys(id) ON DELETE SET NULL,
    -- Set for the per-recipient emails a broadcast expands into.
    broadcast_id     INTEGER,
    contact_id       INTEGER,
    from_addr        TEXT    NOT NULL,
    to_addrs         TEXT    NOT NULL DEFAULT '[]',
    cc_addrs         TEXT    NOT NULL DEFAULT '[]',
    bcc_addrs        TEXT    NOT NULL DEFAULT '[]',
    reply_to         TEXT    NOT NULL DEFAULT '[]',
    subject          TEXT    NOT NULL,
    payload          TEXT,
    tags             TEXT    NOT NULL DEFAULT '[]',
    message_id       TEXT,
    status           TEXT    NOT NULL,
    detail           TEXT,
    attempts         INTEGER NOT NULL DEFAULT 0,
    -- Recipients still owed a delivery attempt (direct mode delivers per
    -- domain, so one email can be half delivered). NULL = all of them.
    pending_rcpts    TEXT,
    next_attempt_at  TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    scheduled_at     TEXT,
    idempotency_key  TEXT,
    track_opens      INTEGER NOT NULL DEFAULT 0,
    track_clicks     INTEGER NOT NULL DEFAULT 0,
    opens            INTEGER NOT NULL DEFAULT 0,
    clicks           INTEGER NOT NULL DEFAULT 0,
    created_at       TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    sent_at          TEXT,
    UNIQUE (api_key_id, idempotency_key)
);

INSERT INTO emails (id, api_key_id, from_addr, to_addrs, subject, status, detail, created_at, sent_at)
SELECT id, api_key_id, from_addr, json_array(to_addr), subject, status, detail, created_at,
       CASE WHEN status = 'sent' THEN created_at END
FROM messages;

DROP TABLE messages;

CREATE INDEX IF NOT EXISTS idx_emails_due     ON emails(status, next_attempt_at);
CREATE INDEX IF NOT EXISTS idx_emails_created ON emails(created_at DESC);

-- What happened to an email, in order: the timeline in the platform and the
-- source of webhook events.
CREATE TABLE IF NOT EXISTS email_events (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    email_id   INTEGER NOT NULL REFERENCES emails(id) ON DELETE CASCADE,
    type       TEXT    NOT NULL,
    data       TEXT    NOT NULL DEFAULT '{}',
    created_at TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX IF NOT EXISTS idx_email_events_email ON email_events(email_id);

CREATE TABLE IF NOT EXISTS templates (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT    NOT NULL UNIQUE,
    subject    TEXT    NOT NULL DEFAULT '',
    html       TEXT,
    text       TEXT,
    created_at TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP
);

-- The secret is stored in plaintext because it has to be: it signs every
-- delivery. It is shown once at creation and never served again.
CREATE TABLE IF NOT EXISTS webhooks (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    url        TEXT    NOT NULL,
    events     TEXT    NOT NULL DEFAULT '["*"]',
    secret     TEXT    NOT NULL,
    enabled    INTEGER NOT NULL DEFAULT 1,
    created_at TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS webhook_deliveries (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    webhook_id      INTEGER NOT NULL REFERENCES webhooks(id) ON DELETE CASCADE,
    event_type      TEXT    NOT NULL,
    payload         TEXT    NOT NULL,
    status          TEXT    NOT NULL DEFAULT 'pending',
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    response_code   INTEGER,
    last_error      TEXT,
    created_at      TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    delivered_at    TEXT
);
CREATE INDEX IF NOT EXISTS idx_webhook_deliveries_due ON webhook_deliveries(status, next_attempt_at);
