# selfmail

A self-hosted mail server and email platform. Send transactional mail from
your apps, receive mail for your domains, and run newsletters, all from one
binary with a SQLite file and a web control panel.

Rust (axum + lettre) · SQLite · one binary · a built-in control panel.

**Docs: [clanker-labs.github.io/selfmail](https://clanker-labs.github.io/selfmail/)**:
guides for each feature, the full API reference and how it works inside.

```bash
curl -fsSL https://raw.githubusercontent.com/Clanker-Labs/selfmail/master/install.sh | bash
```

Then open `http://127.0.0.1:8110` and the setup wizard walks you through the
rest.

---

## What it does

**Sending** (the Resend side)
- `POST /v1/emails` with to/cc/bcc, reply-to, HTML and text, attachments,
  custom headers and tags. A text part is generated from the HTML if you
  leave it out.
- A persistent queue: mail survives restarts, failures are retried with
  backoff for about a day, and you can schedule a send for later or cancel it.
- Batch sends (up to 100 per call) and `Idempotency-Key` so a retried request
  never sends twice.
- Templates with `{{ variables }}` and fallbacks (`{{ first_name | there }}`).
- Signed webhooks for every event (queued, sent, delivered, bounced, opened,
  clicked, received, unsubscribed…), using the Standard Webhooks format.
- Per-domain DKIM signing, with the exact DNS records to publish and a check
  that tells you which ones are live.

**Being a mail server**
- Inbound SMTP for your domains (STARTTLS when you give it a certificate).
  Received mail is stored, browsable in the platform, and pushed to your
  webhooks as `email.received`.
- Optional direct delivery: send straight to each recipient's MX instead of
  through a relay. Per-recipient results, so one bad address doesn't fail the
  others, and hard bounces are suppressed automatically.

**Marketing** (the Mailchimp side)
- Audiences of contacts with tags and custom fields; CSV import and export.
- Broadcasts: one email to an audience (or a tag inside it), personalised per
  contact, sent now or scheduled, with a test send first.
- One-click unsubscribe (RFC 8058 `List-Unsubscribe` headers plus a page),
  open and click tracking, per-broadcast stats, and a suppression list.

**The platform**
- A control panel compiled into the binary: a first-run wizard, then a page
  for everything above. No separate frontend to deploy.

## Relay or direct?

Relay is the default and the right choice for most people. Mail sent straight
from a home connection is usually dropped by Gmail and Outlook without any
bounce, however correct your DNS is, and most ISPs block port 25 anyway.

So by default selfmail keeps the API, queue, logs and DKIM local and hands
delivery to an SMTP relay that has a reputation (your mail provider, SES,
Brevo, Mailgun, Postmark…).

Switch to direct delivery only on a server with:
- outbound port 25 open,
- a static IP that isn't on a blocklist,
- reverse DNS (PTR) for that IP set to selfmail's hostname.

Either way, add your domain and publish its SPF and DKIM records, or receivers
will treat your mail as suspicious.

## Ports

selfmail opens three listeners and keeps them apart on purpose:

| Port | What | Who should reach it |
| --- | --- | --- |
| 8110 | API + platform | Your network only. Never expose it. |
| 8111 | Tracking pixels, click redirects, unsubscribe pages | The internet. These links live inside your emails. Holds nothing else. |
| 2525 | Inbound SMTP | The internet, if you receive mail: forward port 25 to it. |

Set `SELFMAIL_PUBLIC_URL` (or the Public URL in the platform) to the address
where port 8111 is reachable, usually through your reverse proxy. Broadcasts
need it, because every broadcast carries an unsubscribe link.

## Configuration

Everything marked *platform* can also be changed in the platform's Settings
page. Saved there, it overrides the environment and needs no restart.

| Variable | Default | Purpose |
| --- | --- | --- |
| `SMTP_HOST` | – | Upstream relay. Without it, in relay mode, sends fail with a clear reason. *platform* |
| `SMTP_PORT` | 587 | 587 for STARTTLS, 465 for implicit TLS. *platform* |
| `SMTP_USERNAME` / `SMTP_PASSWORD` | – | Relay credentials. *platform* |
| `SMTP_FROM` | `selfmail <noreply@localhost>` | Default sender. *platform* |
| `SMTP_INSECURE` | false | Accept an untrusted certificate. Only for a LAN relay you control. *platform* |
| `SELFMAIL_DELIVERY` | relay | `relay` or `direct`. *platform* |
| `SELFMAIL_HOSTNAME` | domain of `SMTP_FROM` | HELO name, MX target, Message-ID domain. *platform* |
| `SELFMAIL_PUBLIC_URL` | – | Where port 8111 is reachable from the internet. *platform* |
| `SELFMAIL_SEND_RATE` | 0 (no limit) | Max emails per minute. Worth setting for direct delivery from a new IP. *platform* |
| `SELFMAIL_BOOTSTRAP_API_KEY` | – | Registered at startup so the service is usable right away. |
| `SELFMAIL_PORT` | 8110 | API + platform. |
| `SELFMAIL_PUBLIC_PORT` | 8111 | Public links. `off` to disable. |
| `SELFMAIL_SMTP_PORT` | 2525 | Inbound SMTP. `off` to disable. |
| `SELFMAIL_TLS_CERT` / `SELFMAIL_TLS_KEY` | – | PEM files. Enables STARTTLS on inbound SMTP. |
| `SELFMAIL_MAX_MESSAGE_MB` | 25 | Largest message accepted by inbound SMTP. |
| `SELFMAIL_DATABASE_URL` | `sqlite:///data/selfmail.db?mode=rwc` | SQLite file. |

## API

Authenticate with `Authorization: Bearer <key>` or `X-API-Key: <key>`.

```bash
curl -X POST http://127.0.0.1:8110/v1/emails \
  -H "Authorization: Bearer $SELFMAIL_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "from": "Acme <hello@acme.com>",
    "to": ["ada@example.com"],
    "subject": "Your invoice",
    "html": "<p>Hi {{name}}, it is attached.</p>",
    "variables": {"name": "Ada"},
    "attachments": [{"filename": "invoice.pdf", "content": "<base64>"}],
    "tags": [{"name": "kind", "value": "invoice"}],
    "scheduled_at": "2026-12-24T09:00:00Z"
  }'
# → 202 {"id": 42, "status": "scheduled"}
```

Send a saved template instead of a body with `"template": "welcome"` (name or
id) plus `variables`. Track engagement per email with `track_opens` /
`track_clicks`.

| Area | Endpoints |
| --- | --- |
| Emails | `POST /v1/emails` · `POST /v1/emails/batch` · `GET /v1/emails` (filter by `status`, `q`, `broadcast_id`) · `GET /v1/emails/:id` (with its event timeline) · `POST /v1/emails/:id/cancel` · `POST /v1/emails/:id/retry` |
| Domains | `GET/POST /v1/domains` · `GET/PATCH/DELETE /v1/domains/:id` · `POST /v1/domains/:id/verify` · `GET /v1/domains/:id/zone` |
| Inbound | `GET /v1/inbound` · `GET/DELETE /v1/inbound/:id` · `GET /v1/inbound/:id/raw` · `GET /v1/inbound/:id/attachments/:n` |
| Audiences | `GET/POST /v1/audiences` · `PATCH/DELETE /v1/audiences/:id` · `GET/POST /v1/audiences/:id/contacts` · `PATCH/DELETE /v1/audiences/:id/contacts/:cid` · `GET /v1/audiences/:id/tags` · `GET /v1/audiences/:id/export` |
| Broadcasts | `GET/POST /v1/broadcasts` · `GET/PATCH/DELETE /v1/broadcasts/:id` · `POST /v1/broadcasts/:id/send` · `…/cancel` · `…/test` |
| Suppressions | `GET/POST /v1/suppressions` · `DELETE /v1/suppressions/:email` |
| Templates | `GET/POST /v1/templates` · `GET/PUT/DELETE /v1/templates/:id` · `POST /v1/templates/render` |
| Webhooks | `GET/POST /v1/webhooks` · `PATCH/DELETE /v1/webhooks/:id` · `GET /v1/webhooks/:id/deliveries` · `POST /v1/webhooks/:id/test` · `GET /v1/events` |
| Keys | `GET/POST /v1/keys` · `POST /v1/keys/:id/revoke` |
| Settings | `GET/PUT /v1/settings` · `POST /v1/settings/test-relay` · `GET /v1/stats` |
| Health | `GET /health` |

### Webhooks

Each delivery is a POST with `webhook-id`, `webhook-timestamp` and
`webhook-signature` headers, per the
[Standard Webhooks](https://www.standardwebhooks.com) spec. Verify them with
any Standard Webhooks library and the `whsec_…` secret you get when creating
the endpoint. Failed deliveries are retried with backoff and listed in the
platform.

### Upgrading from 0.1

- `POST /v1/send` still works but now queues: it returns `202` with
  `{"id", "status": "queued"}` right away instead of waiting for the relay.
  A refused send no longer comes back as `502`; follow it with
  `GET /v1/emails/:id` or a webhook.
- `GET /v1/messages` still works; `GET /v1/emails` has more detail.
- Existing message history is migrated automatically.
- The old dashboard is replaced by the platform, which asks for an API key.

## Design notes

- **Keys are stored as SHA-256 hashes** and compared in constant time.
- **Bodies are kept only until an email is done.** Once it is delivered or
  has finally failed, the body and attachments are dropped. The log is an
  audit trail, not an archive. Received mail is kept until you delete it.
- **Inbound SMTP is not an open relay.** It only accepts mail for domains you
  added with receiving turned on.
- **Tracking and unsubscribe links are signed.** Nobody can unsubscribe
  someone else, and click links only redirect to URLs that were in the email.
- **Hard bounces only.** An address is suppressed for "user unknown"-style
  failures, not for a full mailbox or a temporary error.
- **The platform holds no secrets.** It's static files; every action it
  takes uses the API key you sign in with, kept in your browser. Received
  HTML is shown in a sandboxed frame with remote images blocked by default.

## Development

```bash
cargo run           # migrations run at startup
cargo test
docker compose up -d --build
```

The platform is plain HTML, CSS and JS in `platform/`, embedded at compile
time. Edit and rebuild; there is no frontend build step.

The website lives in `docs/`: Markdown pages in `docs/src`, a landing page in
`docs/static`, and `docs/build.py`, which needs only Python 3 and
[pandoc](https://pandoc.org/installing.html):

```bash
python3 docs/build.py                       # writes _site/
python3 -m http.server -d _site 8000        # http://127.0.0.1:8000
```

The `docs` workflow builds it on every pull request and publishes it to
GitHub Pages on merge to `master`.
