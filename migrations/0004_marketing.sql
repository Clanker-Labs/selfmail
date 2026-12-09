CREATE TABLE IF NOT EXISTS audiences (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT    NOT NULL,
    created_at TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS contacts (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    audience_id     INTEGER NOT NULL REFERENCES audiences(id) ON DELETE CASCADE,
    email           TEXT    NOT NULL COLLATE NOCASE,
    first_name      TEXT,
    last_name       TEXT,
    -- JSON array of strings: segments a broadcast can target.
    tags            TEXT    NOT NULL DEFAULT '[]',
    -- JSON object: anything else, available to templates as variables.
    data            TEXT    NOT NULL DEFAULT '{}',
    unsubscribed    INTEGER NOT NULL DEFAULT 0,
    unsubscribed_at TEXT,
    created_at      TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (audience_id, email)
);
CREATE INDEX IF NOT EXISTS idx_contacts_audience ON contacts(audience_id, id);

CREATE TABLE IF NOT EXISTS broadcasts (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    name           TEXT    NOT NULL,
    audience_id    INTEGER REFERENCES audiences(id) ON DELETE SET NULL,
    -- Only contacts carrying this tag, when set.
    tag            TEXT,
    from_addr      TEXT    NOT NULL,
    reply_to       TEXT,
    subject        TEXT    NOT NULL,
    html           TEXT,
    text           TEXT,
    status         TEXT    NOT NULL DEFAULT 'draft',
    scheduled_at   TEXT,
    started_at     TEXT,
    finished_at    TEXT,
    track_opens    INTEGER NOT NULL DEFAULT 1,
    track_clicks   INTEGER NOT NULL DEFAULT 1,
    -- Expansion into per-recipient emails is resumable: the last contact id
    -- done. A restart mid-broadcast carries on instead of starting over.
    expanded_until INTEGER NOT NULL DEFAULT 0,
    recipients     INTEGER NOT NULL DEFAULT 0,
    created_at     TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at     TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP
);

-- Addresses never mailed again: hard bounces, manual blocks. Checked at
-- delivery time, so it also stops mail queued before the address was added.
CREATE TABLE IF NOT EXISTS suppressions (
    email      TEXT PRIMARY KEY COLLATE NOCASE,
    reason     TEXT NOT NULL,
    detail     TEXT,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX IF NOT EXISTS idx_emails_broadcast ON emails(broadcast_id);
