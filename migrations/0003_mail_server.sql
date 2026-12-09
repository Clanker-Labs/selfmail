-- Sending/receiving domains. Each gets its own DKIM key, generated here; the
-- private half never leaves this database.
CREATE TABLE IF NOT EXISTS domains (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    name             TEXT    NOT NULL UNIQUE COLLATE NOCASE,
    dkim_selector    TEXT    NOT NULL,
    dkim_private_key TEXT    NOT NULL,
    dkim_public_key  TEXT    NOT NULL,
    -- Accept inbound mail addressed to this domain.
    inbound          INTEGER NOT NULL DEFAULT 1,
    spf_ok           INTEGER NOT NULL DEFAULT 0,
    dkim_ok          INTEGER NOT NULL DEFAULT 0,
    dmarc_ok         INTEGER NOT NULL DEFAULT 0,
    mx_ok            INTEGER NOT NULL DEFAULT 0,
    last_checked_at  TEXT,
    verified_at      TEXT,
    created_at       TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP
);

-- Mail received over SMTP. Unlike outbound bodies this has to be kept: it is
-- the whole point of receiving it.
CREATE TABLE IF NOT EXISTS inbound_emails (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    domain_id   INTEGER REFERENCES domains(id) ON DELETE SET NULL,
    mail_from   TEXT    NOT NULL,
    rcpt_to     TEXT    NOT NULL,
    from_header TEXT,
    to_header   TEXT,
    subject     TEXT,
    message_id  TEXT,
    size        INTEGER NOT NULL,
    raw         BLOB    NOT NULL,
    remote_addr TEXT,
    helo        TEXT,
    tls         INTEGER NOT NULL DEFAULT 0,
    read        INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX IF NOT EXISTS idx_inbound_created ON inbound_emails(created_at DESC);
