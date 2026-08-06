# selfmail

A small **mail relay for a private network**. Services on your LAN POST a
message with an API key; selfmail relays it through an upstream SMTP host,
records the attempt, and shows you what happened.

Rust (axum + lettre) · SQLite · one binary · a dashboard.

```bash
curl -fsSL https://raw.githubusercontent.com/guilyx/selfmail/master/install.sh | bash
```

That clones the repo, generates a bootstrap API key, and starts the service on
`http://127.0.0.1:8110`.

---

## Why it relays instead of delivering

Outbound SMTP straight from a residential IP is **silently discarded** by Gmail
and Outlook regardless of how correct your SPF, DKIM and DMARC are — and port 25
is usually blocked by consumer ISPs anyway. The failure mode is the worst kind:
no bounce, no error, the mail simply never arrives.

So selfmail does the honest thing — it keeps the API and the audit trail local
and hands actual delivery to a host with reputation. Point `SMTP_HOST` at any
relay you like.

## Configuration

| Variable | Purpose |
| --- | --- |
| `SMTP_HOST` | Upstream relay. **Without it the service still runs**, serves the dashboard, and fails sends with a clear reason. |
| `SMTP_PORT` | 587 (STARTTLS, default) or 465 (implicit TLS — detected automatically). |
| `SMTP_USERNAME` / `SMTP_PASSWORD` | Relay credentials, if it needs them. |
| `SMTP_FROM` | Default `From` when a caller doesn't supply one. |
| `SMTP_INSECURE` | Accept an untrusted certificate. For a LAN relay you control — never for anything internet-facing. |
| `SELFMAIL_BOOTSTRAP_API_KEY` | Registered on first run so the service is usable before you open the dashboard. |
| `SELFMAIL_PORT` | Default 8110. |

## API

Authenticate with `Authorization: Bearer <key>` or `X-API-Key: <key>`.

```bash
curl -X POST http://127.0.0.1:8110/v1/send \
  -H "Authorization: Bearer $SELFMAIL_API_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"to":"you@example.com","subject":"Disk is filling up","text":"92% used on /"}'
```

| Method | Path | Purpose |
| --- | --- | --- |
| `POST` | `/v1/send` | Send. Provide `text` **or** `html`; `from` is optional. |
| `GET` | `/v1/messages` | Recent attempts, successful and failed. |
| `GET` | `/v1/keys` | List keys. |
| `POST` | `/v1/keys` | Mint a key — returned **once**. |
| `POST` | `/v1/keys/:id/revoke` | Revoke. |
| `GET` | `/health` | Liveness + whether SMTP is configured. |

A send returns `202` when the relay accepts it and `502` when it refuses, with
the relay's own message. Either way the attempt is recorded.

## Design notes

- **Keys are stored as SHA-256 hashes**, never plaintext, and verified in
  constant time — comparing with `==` leaks content through timing.
- **Message bodies are not stored.** The log is an audit trail (who sent what,
  when, and whether it worked), not a mail archive; keeping bodies would be a
  liability nobody asked for.
- **Failed sends are recorded too.** A failure you can't see is worse than one
  that fails loudly.
- **The dashboard is unauthenticated by design** — it binds to a private
  network, and every action it performs still carries an API key you supply.
  Do not expose the port publicly.

## Development

```bash
cargo run           # needs a local sqlite; migrations run at startup
docker compose up -d --build
```
