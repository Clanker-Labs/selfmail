# How it works

selfmail is one Rust process with one SQLite file. This page describes what runs inside it, how an email moves through it, and where each part lives in the code, for when you want to change something or understand why it behaves the way it does.

The stack: [axum](https://github.com/tokio-rs/axum) for HTTP, [sqlx](https://github.com/launchbadge/sqlx) on SQLite, [lettre](https://github.com/lettre/lettre) for building and sending mail, [mail-parser](https://github.com/stalwartlabs/mail-parser) for reading it, [hickory-resolver](https://github.com/hickory-dns/hickory-dns) for DNS and rustls for TLS.

## Inside the process

At startup [`main.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/main.rs) reads the configuration, opens the database and runs any pending migrations, registers the bootstrap key, then starts:

| Task | What it does |
| --- | --- |
| Private listener (8110) | The `/v1` API, `/health` and the platform |
| Public listener (8111) | Open pixels, click redirects, unsubscribe pages, and nothing else |
| SMTP listener (2525) | Receives mail for your domains |
| Delivery worker | Takes due emails off the queue and delivers them |
| Webhook worker | POSTs queued events to your webhooks, with retries |
| Broadcast worker | Starts scheduled broadcasts and turns each one into ordinary emails |

Each worker polls the database on a short timer (2 seconds for delivery, 5 for the other two) and is also woken straight away when an API call gives it work, so a new email starts going out as soon as it's queued. The public and SMTP listeners can be turned off; see [Configuration](configuration.md).

## Life of an email

```text
POST /v1/emails
  │  validate, render the template, store the row with its body
  ▼
scheduled ──(its time comes)──┐
queued ◄──────────────────────┘
  │  the delivery worker claims it
  ▼
sending
  │  drop suppressed recipients, build the MIME message,
  │  add tracking and unsubscribe links, DKIM-sign,
  │  hand it to the relay or to each recipient's MX
  ├──► sent        the relay accepted it (relay mode)
  ├──► delivered   the recipient's server accepted it (direct mode)
  ├──► bounced     every recipient's server refused it (direct mode)
  ├──► failed      the relay refused it, or it couldn't be built
  ├──► suppressed  every recipient is on the suppression list
  └──► deferred    a temporary failure: wait, then back to sending
                   after 10 attempts (about 28 hours) it ends as failed,
                   or delivered if some recipients already got it
```

Some details that matter:

- **Claiming.** The worker moves due rows to `sending` with a single `UPDATE … RETURNING`, so no email is picked up twice. It takes up to 8 at a time, fewer if the rate limit says so, and delivers them concurrently.
- **Retries.** A deferred email waits 1 minute, then 5, 15 and 30 minutes, then 1, 2, 4, 8 and 12 hours. In direct mode only the recipients that haven't been reached yet are retried; the others are remembered in `pending_rcpts`.
- **Message-ID.** Generated on the first attempt as `<id.random@hostname>` and kept for every retry, so a retry is recognisably the same message.
- **Suppressions** are checked at this step, not when the email is queued, so adding an address also stops mail that's already waiting for it.
- **Bodies are temporary.** The body and attachments are kept only until the email reaches a final state, then deleted. selfmail keeps a record of what it sent, not an archive of it.
- **Stopping.** On SIGTERM (`docker stop`) or Ctrl-C the API stops, the worker takes no new emails, and sends in progress get up to 25 seconds to finish. The compose file gives the container 30 seconds before it's killed.
- **Restarts.** An email left in `sending` by a crash, or by a send that outlasted those 25 seconds, is put back in the queue at startup. If the relay had already accepted it, it will be sent again.

Each step records an event on the email's timeline (`email_events`) and queues one delivery per matching webhook. The [Webhooks](webhooks.md) page lists them.

## Broadcasts

A broadcast isn't sent by a separate system. When it starts, the broadcast worker reads its audience 200 contacts at a time and queues one ordinary email per contact, rendered with that contact's fields. Those emails then go through the queue like any other, so they get the same retries, rate limit, suppression check and tracking.

The worker records the last contact it queued (`expanded_until`), so a restart in the middle of a large broadcast carries on where it stopped instead of starting over. When every contact has been queued the broadcast is `sent`, even if some of its emails are still on their way.

Unsubscribe links are added at delivery time, not when the broadcast is rendered, because each link has to be signed with its email's id, which doesn't exist until the email is queued. Rendering puts a placeholder in; delivery replaces it.

## Receiving

The SMTP listener speaks enough ESMTP for real mail servers: `PIPELINING`, `SIZE`, `8BITMIME`, `SMTPUTF8`, `ENHANCEDSTATUSCODES` and `STARTTLS` when a certificate is configured. It accepts a recipient only if the domain is registered with inbound turned on, so it can't be used as an open relay. Messages are stored whole, with a `Received:` header added, and announced as `email.received`.

Limits: 100 connections at once, 100 recipients per message, 10 errors per session, 5 minutes per command. There's no spam filtering. See [Receiving email](receiving.md).

## The code

Everything is under [`src/`](https://github.com/Clanker-Labs/selfmail/tree/master/src).

| File | What's in it |
| --- | --- |
| [`main.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/main.rs) | Startup: shared state, the three listeners, the workers |
| [`config.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/config.rs) | Startup settings, read from the environment once |
| [`settings.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/settings.rs) | Runtime settings: environment defaults plus values saved from the platform; the link-signing secret |
| [`db.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/db.rs) | Database connection and migrations, the time format, parsing `scheduled_at`, JSON columns |
| [`keys.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/keys.rs) | API keys: generation, hashing, constant-time checks, the bootstrap key |
| [`emails.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/emails.rs) | The email row, validation, queueing with idempotency, building the MIME message |
| [`delivery/mod.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/delivery/mod.rs) | The delivery worker: claiming, suppressions, tracking, DKIM, outcomes and retries |
| [`delivery/relay.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/delivery/relay.rs) | Relay mode: the SMTP client, its TLS rules and connection pool |
| [`delivery/direct.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/delivery/direct.rs) | Direct mode: MX lookup and per-recipient delivery |
| [`dkim.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/dkim.rs) | DKIM key generation and signing |
| [`dns.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/dns.rs) | MX lookups, the records a domain should publish, checking them, zone files |
| [`smtp_server.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/smtp_server.rs) | The inbound SMTP listener |
| [`inbound.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/inbound.rs) | Parsing received mail for the API and webhooks |
| [`events.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/events.rs) | Event types, recording events, the webhook worker, signatures |
| [`broadcasts.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/broadcasts.rs) | The broadcast worker, per-contact rendering, the unsubscribe footer |
| [`templates.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/templates.rs) | The `{{ }}` template language |
| [`tracking.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/tracking.rs) | The public listener: open pixel, click redirect, unsubscribe; link tokens |
| [`platform.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/platform.rs) | Serves the platform's files, compiled into the binary |
| [`api/mod.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/api/mod.rs) | The `/v1` router, the API key check, the error type |
| [`api/*.rs`](https://github.com/Clanker-Labs/selfmail/tree/master/src/api) | One file of handlers per resource: emails, templates, domains, inbound, audiences, broadcasts, webhooks, keys, settings |

Outside `src/`:

- [`migrations/`](https://github.com/Clanker-Labs/selfmail/tree/master/migrations) holds the database schema, applied in order at startup and compiled into the binary.
- [`platform/`](https://github.com/Clanker-Labs/selfmail/tree/master/platform) is the control panel: `index.html`, `app.js` and `style.css`, no build step.
- [`docs/`](https://github.com/Clanker-Labs/selfmail/tree/master/docs) is this site.

## Data model

| Table | What it holds |
| --- | --- |
| `api_keys` | Name, SHA-256 hash, when it was last used, whether it's revoked |
| `settings` | Runtime settings saved from the platform, as JSON values. Keys starting with `_` are internal, like the link-signing secret |
| `emails` | Every outbound email: addresses, subject, status, attempts, the body while it's pending, Message-ID, open and click counts |
| `email_events` | Each email's timeline: one row per event, with its data |
| `templates` | Stored templates |
| `webhooks` | Endpoints, the events they want, their signing secrets |
| `webhook_deliveries` | One row per event per webhook: payload, status, attempts, last response |
| `domains` | Your domains, their DKIM keys and the result of the last DNS check |
| `inbound_emails` | Received mail, stored raw, with the envelope and a few parsed headers for listing |
| `audiences` | Lists of contacts |
| `contacts` | Email, names, tags and custom `data` per audience; unsubscribed or not |
| `broadcasts` | Content, audience and tag, status, and how far expansion has got |
| `suppressions` | Addresses never to send to, with a reason |

Addresses, tags and custom data are stored as JSON text. Times are text in `YYYY-MM-DD HH:MM:SS` UTC, the format SQLite's own `CURRENT_TIMESTAMP` uses, so they sort and compare correctly as plain strings.

## Why it's built this way

**SQLite.** One file to back up, nothing else to run. It's opened in WAL mode with a 15-second busy timeout, so the API, the workers and the SMTP listener can all write at once without "database is locked" errors.

**Relay by default.** Large mailbox providers silently drop mail from residential IPs and from servers without matching reverse DNS. Most people running selfmail are on exactly that kind of connection, so the safe default is to hand mail to a provider with a good reputation. Direct delivery is there for servers set up for it. See [Relay or direct delivery](delivery.md).

**Three ports.** The private port is the admin side: it can send mail as you and read your inbox. The links in your emails, though, have to work for anyone who receives them. Putting those on their own listener, which serves nothing else, means you can expose them to the internet without exposing the API.

**Signed links.** Every tracking and unsubscribe link carries an HMAC-SHA256 of what it does (which email, which target URL), truncated to 32 hex characters and checked in constant time. Nothing has to be stored per link, nobody can unsubscribe someone else by changing an id, and the click redirect can't be pointed at an arbitrary site. The secret is generated on first run and kept in the database, so links in mail you've already sent keep working after restarts and upgrades.

**Hashed API keys.** Keys are 256 random bits, so a plain SHA-256 is enough: there's nothing to brute-force. A leaked database doesn't hand out working keys, and every stored hash is compared in constant time.

**Templates render at queue time.** What's queued is exactly what will be sent, editing a template never changes mail already waiting, and a scheduled email can be inspected before it goes.

**No build step for the platform.** It's three static files included in the binary at compile time, so there's nothing extra to deploy and the platform always matches the API it talks to.
