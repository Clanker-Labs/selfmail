# API reference

Every endpoint selfmail has, grouped by resource. The guides explain the ideas behind them; this page lists what goes in and what comes out.

The API lives on the private port, under `/v1`:

```text
http://<your-server>:8110/v1
```

Requests and responses are JSON unless noted. The handlers are in [`src/api/`](https://github.com/Clanker-Labs/selfmail/tree/master/src/api) and the routes are listed in [`src/api/mod.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/api/mod.rs).

## Basics

### Authentication

Every `/v1` route needs an API key, except `GET /v1/setup` and `POST /v1/setup/first-key`. Send it either way:

```bash
curl -H "Authorization: Bearer smk_..." http://localhost:8110/v1/emails
curl -H "X-API-Key: smk_..." http://localhost:8110/v1/emails
```

If both headers are present, `X-API-Key` wins. `Bearer ` is matched case-sensitively. A missing, wrong or revoked key gets a `401`:

```json
{ "error": "invalid or revoked API key" }
```

Keys look like `smk_` followed by 64 hex characters. Only a SHA-256 hash is stored, so a key is shown once, when it's created. All keys have the same rights.

### Errors

Errors from selfmail itself are JSON with one field:

```json
{ "error": "`subject` is required" }
```

| Status | Meaning |
| --- | --- |
| 400 | The request is wrong. The message says what to fix |
| 401 | No key, or the key doesn't work |
| 403 | Only from `POST /v1/setup/first-key`, when a key already exists |
| 404 | No such resource (`no such email`, `no such template`…) |
| 409 | The resource is in the wrong state for this, or a name is taken |
| 500 | Something broke on the server. The message has the cause, and it's logged |
| 504 | Only from domain checks, when DNS lookups take more than 20 seconds |

Requests that can't be read at all are rejected before they reach selfmail's code, and those errors are **plain text**, not JSON:

| Status | When |
| --- | --- |
| 415 | A JSON body sent without `Content-Type: application/json` |
| 400 | The body isn't valid JSON, a query parameter has the wrong type, or an id in the path isn't a number |
| 422 | Valid JSON in the wrong shape: a missing required field, a string where a number goes |
| 413 | The body is over 64 MiB |

Check the status code first and only parse the body as JSON for errors selfmail itself returns.

### Pagination

Lists that can grow without limit (emails, inbound mail, contacts) page by id, newest first:

```json
{ "data": [ ... ], "next_before": 1234 }
```

Pass `next_before` back as `?before=1234` to get the next page. It's `null` when there's nothing more. `limit` sets the page size; each endpoint has its own default and maximum. Smaller lists (templates, domains, webhooks…) come back as a plain array.

### Times

Stored times are UTC, formatted `YYYY-MM-DD HH:MM:SS`. Two places use RFC 3339 instead: `created_at` in webhook payloads and in the response to `POST /v1/keys`.

Where you pass a time (`scheduled_at`), any of these work:

- RFC 3339: `2026-12-24T09:00:00Z`, `2026-12-24T10:00:00+01:00`
- No zone, read as UTC: `2026-12-24 09:00`, `2026-12-24 09:00:00`, `2026-12-24T09:00`
- Relative: `in 30 seconds`, `in 10 minutes`, `in 2 hours`, `in 3 days`

A time in the past means "now".

### Key order

Response objects come out with their keys in alphabetical order. The examples here are ordered for reading.

## Emails

See [Sending email](sending.md) for the full story: the queue, retries, scheduling and idempotency.

An email moves through these states:

| Status | Meaning |
| --- | --- |
| `scheduled` | Waiting for its `scheduled_at` |
| `queued` | Waiting for the sender |
| `sending` | Being delivered right now |
| `deferred` | A temporary failure; it will be retried at `next_attempt_at` |
| `sent` | Accepted by the relay, which now owns delivery (relay mode) |
| `delivered` | Accepted by the recipient's own server (direct mode) |
| `bounced` | Refused by every recipient's server (direct mode) |
| `failed` | Refused by the relay, impossible to build, or given up on after about 28 hours |
| `suppressed` | Every recipient is on the suppression list |
| `canceled` | Canceled before it went |

The last six are final. Once an email is final, its body and attachments are deleted; the metadata and timeline stay.

### POST /v1/emails

Queue one email. Returns as soon as it's stored; delivery happens in the background.

| Field | Type | Notes |
| --- | --- | --- |
| `to` | string or array | Required (it may be empty if `cc` or `bcc` has someone) |
| `from` | string | `"Name <addr>"` or `addr`. Defaults to the `default_from` setting |
| `cc`, `bcc` | string or array | |
| `reply_to` | string or array | `replyTo` also works |
| `subject` | string | Required, unless the template has one |
| `text`, `html` | string | At least one, unless a template provides them. Without `text`, one is made from `html` |
| `template` | number or string | A stored template, by id or by name |
| `template_id` | number | Same as `template` with an id |
| `variables` | object | Values for `{{ }}` tags in `subject`, `html` and `text`, with or without a template. With neither, `{{ }}` is sent as written |
| `headers` | object | Extra headers. `From`, `To`, `Cc`, `Bcc`, `Reply-To`, `Subject`, `Date`, `Message-ID`, `MIME-Version`, `Content-Type`, `Content-Transfer-Encoding` and `DKIM-Signature` are refused |
| `attachments` | array | `[{ "filename", "content" (base64), "content_type"? }]`. 40 MB in total. The type is guessed from the file name if omitted |
| `tags` | array | `[{ "name", "value" }]`, stored with the email and shown in the platform |
| `scheduled_at` | string | When to send. `scheduledAt` also works. See [Times](#times) |
| `track_opens` | bool | Add an open pixel. Default `false`. Needs a public URL |
| `track_clicks` | bool | Route links through the click tracker. Default `false`. Needs a public URL |

At most 50 recipients across `to`, `cc` and `bcc`. Fields in the request win over the template's.

Send an `Idempotency-Key` header (1–256 characters) to make retries safe. A second request with the same key from the same API key returns the first email instead of queueing another, without comparing bodies.

```bash
curl -X POST http://localhost:8110/v1/emails \
  -H "Authorization: Bearer $SELFMAIL_KEY" \
  -H "Content-Type: application/json" \
  -H "Idempotency-Key: order-1042-receipt" \
  -d '{
    "from": "Shop <orders@example.com>",
    "to": ["ada@example.org"],
    "subject": "Your receipt",
    "html": "<p>Thanks for your order.</p>"
  }'
```

`202 Accepted`:

```json
{ "id": 42, "status": "queued", "duplicate": false }
```

`status` is `scheduled` when `scheduled_at` is in the future. A repeated idempotency key returns `200 OK` with the first email's id and current status, and `"duplicate": true`.

`400` covers everything that can be checked up front: bad addresses, a missing subject or body, an unknown template, a reserved header, attachments that aren't base64 or are too big, an unreadable `scheduled_at`.

### POST /v1/emails/batch

Queue 1 to 100 emails in one call. The body is an array of the same objects `POST /v1/emails` takes. Every entry is checked before any is queued, so one bad entry fails the whole batch, with its index in the message (`email 3: invalid address …`).

With an `Idempotency-Key`, entry *i* uses the key `<key>:<i>`.

`202 Accepted`:

```json
{ "data": [ { "id": 43, "status": "queued" }, { "id": 44, "status": "queued" } ] }
```

### GET /v1/emails

List emails, newest first.

| Parameter | Notes |
| --- | --- |
| `status` | One of the statuses above |
| `q` | Matches the subject, sender or recipients |
| `broadcast_id` | Only the emails a broadcast sent |
| `before` | Paging, see [Pagination](#pagination) |
| `limit` | Default 50, at most 500 |

```json
{
  "data": [
    {
      "id": 42,
      "from": "Shop <orders@example.com>",
      "to": ["ada@example.org"],
      "cc": [],
      "bcc": [],
      "reply_to": [],
      "subject": "Your receipt",
      "status": "sent",
      "detail": "relay smtp.example.net: 250 2.0.0 Ok: queued as 4XyZ",
      "attempts": 0,
      "tags": [],
      "message_id": "<42.9f3c1a7e5b2d8c40@mail.example.com>",
      "scheduled_at": null,
      "next_attempt_at": null,
      "broadcast_id": null,
      "contact_id": null,
      "api_key_id": 1,
      "track_opens": false,
      "track_clicks": false,
      "opens": 0,
      "clicks": 0,
      "created_at": "2026-12-09 10:15:02",
      "sent_at": "2026-12-09 10:15:03"
    }
  ],
  "next_before": null
}
```

`detail` is the last thing that happened in words: the server's reply, the reason for a deferral or a failure. `attempts` counts failed attempts. `next_attempt_at` is `null` once the email is final.

### GET /v1/emails/:id

One email, with its timeline. While it hasn't gone yet, the body is included too, so you can check a scheduled email before it leaves.

```json
{
  "id": 42,
  "status": "sent",
  "...": "the same fields as in the list",
  "events": [
    { "type": "email.queued", "data": { "email_id": 42, "...": "..." }, "created_at": "2026-12-09 10:15:02" },
    { "type": "email.sent", "data": { "email_id": 42, "detail": "..." }, "created_at": "2026-12-09 10:15:03" }
  ]
}
```

While the email is still pending, `text`, `html` and `attachments` (file names) are added. `404` if there's no such email.

### POST /v1/emails/:id/cancel

Stop an email that's `scheduled`, `queued` or `deferred`. Its body is deleted.

```json
{ "id": 42, "status": "canceled" }
```

`409` if it's already in another state (`email is already sent`), `404` if it doesn't exist.

### POST /v1/emails/:id/retry

Try a `deferred` email now instead of waiting for its next attempt.

```json
{ "id": 42, "status": "deferred", "retrying": true }
```

`409` for any other state: a `failed` email no longer has its body, so send it again instead. `404` if it doesn't exist.

## Templates

See [Templates](templates.md) for the `{{ }}` syntax.

A template looks like this everywhere it's returned:

```json
{
  "id": 3,
  "name": "welcome",
  "subject": "Welcome, {{ first_name | there }}",
  "html": "<p>Hi {{ first_name | there }}, your plan is {{ plan }}.</p>",
  "text": null,
  "variables": ["first_name", "plan"],
  "created_at": "2026-12-09 10:00:00",
  "updated_at": "2026-12-09 10:00:00"
}
```

`variables` lists every variable the subject and bodies use, so whoever writes the send call knows what to pass.

### GET /v1/templates

All templates, by name.

### POST /v1/templates

```json
{ "name": "welcome", "subject": "Welcome", "html": "<p>Hi {{ first_name }}</p>", "text": "Hi {{ first_name }}" }
```

`name` is required and unique. One of `html` or `text` is required. `subject` may be empty, in which case each send must give one.

`201 Created` with `{ "id": 3 }`. `409` if the name is taken.

### GET /v1/templates/:id

One template. `404` if missing.

### PUT /v1/templates/:id

Replace a template. Takes the same body as `POST` and replaces every field, so send all of them. Returns `{ "id": 3 }`. `409` if the new name is taken.

### DELETE /v1/templates/:id

`204 No Content`. Emails already queued from it are unaffected: a template is rendered when the email is queued.

### POST /v1/templates/render

Render without sending, with the same engine sends use. The platform's live preview calls this.

```json
{ "subject": "Hi {{ name }}", "html": "<b>{{ name }}</b>", "text": null, "variables": { "name": "Ada" } }
```

```json
{ "subject": "Hi Ada", "html": "<b>Ada</b>", "text": null }
```

## Domains

See [Domains and DNS](domains.md).

A domain looks like this:

```json
{
  "id": 1,
  "name": "example.com",
  "status": "verified",
  "inbound": true,
  "checks": { "spf": true, "dkim": true, "dmarc": false, "mx": true },
  "dkim_selector": "selfmail",
  "records": [
    {
      "type": "TXT",
      "name": "selfmail._domainkey.example.com",
      "value": "v=DKIM1; k=rsa; p=MIIBIjANBgkq...",
      "priority": null,
      "purpose": "DKIM — proves messages from this domain were signed by this server",
      "required": true,
      "ok": true,
      "found": null
    }
  ],
  "last_checked_at": "2026-12-09 10:20:11",
  "verified_at": "2026-12-09 10:20:11",
  "created_at": "2026-12-09 10:02:45"
}
```

`status` is `verified` when SPF and DKIM are both in place, `pending` otherwise. DMARC and MX are recommended, not required. `records` lists DKIM, SPF and DMARC, plus MX when `inbound` is on. After a live check, `found` shows what DNS returned when it isn't what selfmail asked for.

### GET /v1/domains

All domains, by name, with the results of their last check.

### POST /v1/domains

```json
{ "name": "example.com", "inbound": true }
```

Generates a 2048-bit DKIM key, stores the domain and checks its DNS once. `inbound` defaults to `true`. `201 Created` with the domain. If the DNS check times out, the domain is still created and returned unchecked.

`400` for something that isn't a domain name, `409` if it's already there.

### GET /v1/domains/:id

One domain, with the results of its last check. Doesn't look anything up.

### PATCH /v1/domains/:id

```json
{ "inbound": false }
```

Turn receiving on or off for this domain. `204 No Content`.

### DELETE /v1/domains/:id

`204 No Content`. The DKIM key is deleted with it. Mail received for it stays in the inbox.

### POST /v1/domains/:id/verify

Look up every record now and store the results. Returns the domain. `504` if DNS takes more than 20 seconds.

### GET /v1/domains/:id/zone

The records as a BIND zone file (`text/plain`, downloaded as `<domain>.zone`). Most DNS hosts can import it. A record with a placeholder in it, like an SPF include selfmail can't guess, is commented out.

## Inbound

Mail received over SMTP for your domains. See [Receiving email](receiving.md).

### GET /v1/inbound

| Parameter | Notes |
| --- | --- |
| `q` | Matches the sender, envelope sender, recipients and subject |
| `before`, `limit` | Paging. `limit` defaults to 50, at most 500 |

```json
{
  "data": [
    {
      "id": 7,
      "mail_from": "bounce@lists.example.org",
      "rcpt_to": ["hello@example.com"],
      "from": "Ada <ada@example.org>",
      "subject": "Question about pricing",
      "size": 4821,
      "tls": true,
      "read": false,
      "remote_addr": "203.0.113.9",
      "created_at": "2026-12-09 11:02:13"
    }
  ],
  "next_before": null
}
```

`mail_from` and `rcpt_to` are the SMTP envelope; `from` is the message's `From:` header.

### GET /v1/inbound/:id

The parsed message. Opening it marks it read.

```json
{
  "id": 7,
  "mail_from": "bounce@lists.example.org",
  "rcpt_to": ["hello@example.com"],
  "from": "Ada <ada@example.org>",
  "to": "hello@example.com",
  "cc": null,
  "subject": "Question about pricing",
  "message_id": "CAF=abc123@mail.example.org",
  "date": "2026-12-09T11:02:10Z",
  "text": "Hi, ...",
  "html": "<div>Hi, ...</div>",
  "attachments": [ { "index": 0, "filename": "quote.pdf", "content_type": "application/pdf", "size": 48213 } ],
  "headers": [ { "name": "Received", "value": "from ..." } ],
  "size": 4821,
  "remote_addr": "203.0.113.9",
  "helo": "mail.example.org",
  "tls": true,
  "created_at": "2026-12-09 11:02:13"
}
```

`to` and `cc` are the header values as one string. `html` comes straight from the sender: treat it as hostile if you display it.

### GET /v1/inbound/:id/raw

The original message as received, `message/rfc822`, downloaded as `message-<id>.eml`.

### GET /v1/inbound/:id/attachments/:n

Attachment number `n` (its `index` above), with its own content type, as a download. `404` if there's no such attachment.

### DELETE /v1/inbound/:id

`204 No Content`.

## Audiences and contacts

See [Audiences and broadcasts](broadcasts.md).

### GET /v1/audiences

```json
[ { "id": 1, "name": "Newsletter", "contacts": 1204, "subscribed": 1187, "created_at": "2026-12-01 09:00:00" } ]
```

### POST /v1/audiences

```json
{ "name": "Newsletter" }
```

`201 Created` with `{ "id": 1, "name": "Newsletter" }`.

### PATCH /v1/audiences/:id

Rename: `{ "name": "Weekly" }`. `204 No Content`.

### DELETE /v1/audiences/:id

`204 No Content`. Its contacts are deleted with it. Broadcasts that used it stay, without an audience.

### GET /v1/audiences/:id/contacts

| Parameter | Notes |
| --- | --- |
| `q` | Matches email, first and last name |
| `tag` | Only contacts with this tag |
| `status` | `subscribed` or `unsubscribed` |
| `before`, `limit` | Paging. `limit` defaults to 100, at most 1000 |

This and the other `/contacts`, `/tags` and `/export` routes return `404` if the audience doesn't exist.

```json
{
  "data": [
    {
      "id": 31,
      "email": "ada@example.org",
      "first_name": "Ada",
      "last_name": "Lovelace",
      "tags": ["beta", "pro"],
      "data": { "plan": "pro" },
      "unsubscribed": false,
      "unsubscribed_at": null,
      "created_at": "2026-12-01 09:00:00"
    }
  ],
  "next_before": null
}
```

### POST /v1/audiences/:id/contacts

Add one contact, or up to 50,000 in an array for an import.

```json
{ "email": "ada@example.org", "first_name": "Ada", "tags": ["beta"], "data": { "plan": "pro" } }
```

`email` must be a plain address, without a display name; it's lowercased. An address already in the audience is updated, not duplicated:

- fields you leave out keep their values;
- `tags` and `data` replace what was there;
- an unsubscribed contact stays unsubscribed unless you send `"unsubscribed": false`.

Tags are trimmed, sorted and de-duplicated; empty ones are dropped.

`201 Created`:

```json
{ "id": 31, "created": 1, "updated": 0, "skipped": [] }
```

`id` is set for a single contact and `null` for an array. In an array, invalid addresses are skipped and listed in `skipped` as `{ "email", "error" }`; a single invalid address is a `400`. `404` if the audience doesn't exist.

### PATCH /v1/audiences/:id/contacts/:cid

Change any of `first_name`, `last_name`, `tags`, `data`, `unsubscribed`. Fields you leave out are kept. Returns the contact.

### DELETE /v1/audiences/:id/contacts/:cid

`204 No Content`.

### GET /v1/audiences/:id/tags

The tags in use and how many subscribed contacts have each. This is what a broadcast can target.

```json
[ { "tag": "beta", "subscribed": 210 }, { "tag": "pro", "subscribed": 98 } ]
```

### GET /v1/audiences/:id/export

The whole audience as CSV, downloaded as `audience-<id>.csv`:

```text
email,first_name,last_name,tags,unsubscribed,created_at
ada@example.org,Ada,Lovelace,beta;pro,false,2026-12-01 09:00:00
```

Tags are joined with `;`.

## Broadcasts

See [Audiences and broadcasts](broadcasts.md).

A broadcast is `draft` until it's sent, then `scheduled`, `sending` and `sent`. `sent` means every recipient's email has been queued; the emails themselves may still be going out. It can also end `canceled`, or `failed` if its audience was deleted while it was sending.

```json
{
  "id": 5,
  "name": "December update",
  "audience_id": 1,
  "audience": "Newsletter",
  "tag": null,
  "from": "Ada at Example <news@example.com>",
  "reply_to": null,
  "subject": "What's new in December, {{ first_name | friend }}",
  "html": "<p>...</p>",
  "text": null,
  "status": "sent",
  "scheduled_at": null,
  "started_at": "2026-12-09 12:00:00",
  "finished_at": "2026-12-09 12:00:04",
  "track_opens": true,
  "track_clicks": true,
  "recipients": 1187,
  "created_at": "2026-12-08 16:40:00",
  "updated_at": "2026-12-09 12:00:00",
  "stats": {
    "emails": 1187, "pending": 0, "delivered": 1179, "failed": 3, "suppressed": 5, "canceled": 0,
    "opened": 512, "clicked": 140, "unsubscribed": 4, "open_rate": 43.4, "click_rate": 11.9
  }
}
```

Rates are percentages of delivered emails, to one decimal.

### GET /v1/broadcasts

The latest 200 broadcasts with their stats, without `html` and `text`.

### POST /v1/broadcasts

| Field | Notes |
| --- | --- |
| `name` | Defaults to "Untitled broadcast" |
| `audience_id` | Who it goes to |
| `tag` | Only contacts with this tag |
| `from` | Defaults to the `default_from` setting |
| `reply_to` | One address |
| `subject`, `html`, `text` | Can use `{{ }}` tags: `email`, `first_name`, `last_name`, `unsubscribe_url` and anything in the contact's `data` |
| `template_id` | Copy a template's subject and bodies into the broadcast, for any of them you didn't give |
| `track_opens`, `track_clicks` | Default `true` |

Everything can be filled in later. `201 Created` with the broadcast, without `stats`.

### GET /v1/broadcasts/:id

One broadcast with its stats.

### PATCH /v1/broadcasts/:id

Change any field of a draft. Fields you leave out are kept; an empty `tag` or `reply_to` clears it. Returns the broadcast. `409` if it isn't a draft.

### DELETE /v1/broadcasts/:id

`204 No Content`. `409` while it's `scheduled` or `sending`: cancel it first. The emails it sent stay.

### POST /v1/broadcasts/:id/send

Send now, with an empty body, or later:

```json
{ "scheduled_at": "2026-12-24T09:00:00Z" }
```

```json
{ "id": 5, "status": "scheduled", "recipients": 1187 }
```

`recipients` is how many subscribed contacts it will go to right now. Before anything happens, selfmail checks that there's a public URL (for the unsubscribe links), a way to deliver, a subject, some content, an audience and at least one subscribed contact. Any of those missing is a `400` that says which. A body that isn't valid JSON is also a `400`: it never falls back to sending now. `409` if it isn't a draft.

### POST /v1/broadcasts/:id/cancel

A `scheduled` broadcast goes back to `draft`. A `sending` one becomes `canceled`, and every one of its emails that's still waiting is canceled. A `sent` one is canceled the same way if any of its emails are still waiting; if none are, it's `409` and it stays `sent`. Emails already handed over can't be recalled.

```json
{ "id": 5, "status": "canceled", "emails_canceled": 312 }
```

`409` for any other state.

### POST /v1/broadcasts/:id/test

```json
{ "to": "me@example.com" }
```

Sends one copy now, subject prefixed with `[Test] `, personalised as the audience's first contact (or "Ada Lovelace" if it's empty). Its unsubscribe link goes to a page that explains it's a test and changes nothing. Returns the queued email's `{ "id", "status" }`.

## Suppressions

Addresses selfmail won't send to. Checked when each email goes out, so adding one also stops mail already queued for it. See [Sending email](sending.md).

### GET /v1/suppressions

Newest first, at most 1000. `?q=` matches part of the address.

```json
[ { "email": "gone@example.org", "reason": "bounced", "detail": "mx.example.org: 550 5.1.1 User unknown", "created_at": "2026-12-09 10:30:00" } ]
```

`reason` is `bounced` (a hard bounce in direct mode), `unsubscribed` (unsubscribed from a one-off email), `manual`, or whatever you set.

### POST /v1/suppressions

```json
{ "email": "someone@example.org", "reason": "asked us to stop" }
```

`email` must be a plain address. `reason` defaults to `manual`. Adding an address that's already there updates its reason. `201 Created` with `{ "email": "someone@example.org" }`.

### DELETE /v1/suppressions/:email

Remove an address, so selfmail sends to it again. `204 No Content`, or `404` if it isn't on the list.

## Webhooks

See [Webhooks](webhooks.md) for the payloads and how to verify signatures.

### GET /v1/events

The event types you can subscribe to:

```json
["email.queued", "email.scheduled", "email.canceled", "email.sent", "email.delivered", "email.deferred",
 "email.bounced", "email.failed", "email.suppressed", "email.opened", "email.clicked", "email.received",
 "contact.unsubscribed"]
```

### GET /v1/webhooks

```json
[
  {
    "id": 2,
    "url": "https://app.example.com/hooks/selfmail",
    "events": ["*"],
    "enabled": true,
    "created_at": "2026-12-09 09:00:00",
    "deliveries": { "delivered": 1520, "pending": 0, "failed": 2 }
  }
]
```

The secret is never returned after creation.

### POST /v1/webhooks

```json
{ "url": "https://app.example.com/hooks/selfmail", "events": ["email.bounced", "email.received"] }
```

`events` defaults to `["*"]`, every event. `201 Created`:

```json
{ "id": 2, "secret": "whsec_kq0x...", "note": "Verify deliveries with this secret (Standard Webhooks). It is shown once." }
```

`400` for a URL that isn't http(s) or an unknown event type.

### PATCH /v1/webhooks/:id

Change any of `url`, `events`, `enabled`. `204 No Content`. A disabled webhook gets no new deliveries, and ones already pending wait until it's enabled again.

### DELETE /v1/webhooks/:id

`204 No Content`. Its delivery history goes with it.

### GET /v1/webhooks/:id/deliveries

The latest 100 deliveries:

```json
[
  {
    "id": 881,
    "event": "email.delivered",
    "status": "delivered",
    "attempts": 1,
    "response_code": 200,
    "error": null,
    "created_at": "2026-12-09 10:15:04",
    "delivered_at": "2026-12-09 10:15:04",
    "next_attempt_at": "2026-12-09 10:15:04"
  }
]
```

`status` is `pending`, `delivered` or `failed` (gave up after 8 attempts). `404` if the webhook doesn't exist.

### POST /v1/webhooks/:id/test

Send a signed `ping` event right away and report what the endpoint answered. Not recorded as a delivery.

```json
{ "ok": false, "status": 401, "error": "HTTP 401: bad signature" }
```

`status` is `null` when the endpoint couldn't be reached at all.

## API keys

### GET /v1/keys

```json
[ { "id": 2, "name": "web app", "created_at": "2026-12-09 09:00:00", "last_used_at": "2026-12-09 10:15:02", "revoked": false, "sends": 1530 } ]
```

`sends` counts the emails sent with the key.

### POST /v1/keys

```json
{ "name": "web app" }
```

`201 Created`. The key is in `api_key` and is shown only this once:

```json
{
  "key": { "id": 2, "name": "web app", "created_at": "2026-12-09T09:00:00.512339817+00:00", "last_used_at": null, "revoked": false, "sends": 0 },
  "api_key": "smk_3f9a...",
  "note": "Copy this now — it is not stored and cannot be shown again."
}
```

### POST /v1/keys/:id/revoke

`204 No Content`. The key stops working immediately and can't be restored. You can't revoke the key you're using if it's the last working one (`400`): create another first.

## Settings and setup

These are what the platform's Settings page and setup wizard use. See [Configuration](configuration.md) for what each setting does.

### GET /v1/setup

No key needed. Tells the platform whether this is a fresh install.

```json
{ "has_keys": true, "setup_complete": false, "can_send": true, "delivery_mode": "relay", "version": "0.2.0" }
```

### POST /v1/setup/first-key

No key needed, but only works while no working key exists. Body: `{ "name": "admin" }` or `{}`; it must be JSON.

`201 Created` with `{ "api_key": "smk_...", "name": "admin", "note": "..." }`. `403` once any working key exists, including a bootstrap key from the environment.

### GET /v1/settings

```json
{
  "delivery_mode": "relay",
  "smtp_host": "smtp.example.net",
  "smtp_port": 587,
  "smtp_username": "selfmail",
  "smtp_password_set": true,
  "smtp_insecure": false,
  "default_from": "Example <hello@example.com>",
  "hostname": "mail.example.com",
  "public_url": "https://links.example.com",
  "send_rate_per_minute": 0,
  "setup_complete": true
}
```

The relay password is never returned, only whether one is set.

### PUT /v1/settings

Change some settings. Send only the fields you're changing:

```json
{ "public_url": "https://links.example.com", "send_rate_per_minute": 300 }
```

Returns all settings, as `GET` does. Takes effect right away, no restart.

Everything is checked before anything is saved: an unknown field, a value of the wrong type, a `delivery_mode` other than `relay` or `direct`, a `public_url` that isn't http(s) or a `default_from` that isn't an address is a `400` and changes nothing. An empty `smtp_password` means "leave it as it is".

### POST /v1/settings/test-relay

Connect and log in to the relay without sending anything. With no body, it tests the saved settings. Pass any of `smtp_host`, `smtp_port`, `smtp_username`, `smtp_password`, `smtp_insecure` to test those instead, before saving them.

```json
{ "ok": true, "detail": "connected to smtp.example.net:587" }
```

`200` whether or not the connection worked; `ok` and `detail` tell you how it went. `400` only for an `smtp_port` outside 1–65535.

## Stats

### GET /v1/stats

Everything the platform's overview shows, in one call.

```json
{
  "last_30_days": { "sent": 4210, "failed": 12, "canceled": 3 },
  "daily": [ { "day": "2026-12-09", "delivered": 312, "failed": 1, "opened": 140 } ],
  "queue": 4,
  "scheduled": 1,
  "inbound_7_days": 38,
  "inbound_unread": 5,
  "domains": 2,
  "domains_verified": 1,
  "contacts": 1187,
  "audiences": 1,
  "broadcasts_sent": 6,
  "suppressed": 17,
  "webhook_failures": 0
}
```

`last_30_days` counts emails by status; statuses with no emails are left out. `daily` covers the last 14 days that had any email, with `delivered` counting `sent` and `delivered`. `queue` is `queued`, `deferred` and `sending` together. `contacts` counts subscribed contacts across all audiences. `webhook_failures` counts deliveries that gave up in the last 7 days.

## Health

### GET /health

On the private port, no key needed. For monitoring and container health checks.

```json
{ "status": "ok", "version": "0.2.0", "delivery_mode": "relay", "can_send": true, "smtp_configured": true, "smtp_host": "smtp.example.net" }
```

`can_send` is `false` when there's nowhere to deliver to yet: relay mode without a relay host. The public port has its own `GET /health` that answers the plain text `ok`.

## Public routes

These are served on the public port (8111), not under `/v1`, and need no key. selfmail puts them in emails; you don't call them yourself. Each URL carries an HMAC token (32 hex characters) of what it points at, so they can't be forged or guessed. The code is in [`src/tracking.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/tracking.rs).

### GET /t/o/:id/:token

The open pixel: a 1×1 transparent GIF. Counts an open when the token is valid and fires `email.opened` on the first one. Answers with the GIF either way, so a bad token never shows a broken image.

### GET /t/c/:id/:token?u=:url

The click redirect. Counts a click, fires `email.clicked` with the link, then `303` to `u`. The token covers the exact URL, so it can't be turned into an open redirect: a token that doesn't match, or a target that isn't http(s), gets a `404`.

### GET /u/:id/:token

The unsubscribe page: "Stop sending email to *address*?" with one button.

### POST /u/:id/:token

Unsubscribes. For a broadcast email, the contact is unsubscribed from that audience only. For any other email, the address goes on the suppression list with reason `unsubscribed`. Fires `contact.unsubscribed`.

Mail clients that support one-click unsubscribe (RFC 8058) POST `List-Unsubscribe=One-Click` here and get a plain `200 unsubscribed`. The button on the page gets a confirmation page.

### GET /u/test

Where the unsubscribe link in a broadcast test email points. It shows a page saying so and changes nothing. `POST` does the same.

## Legacy routes

Kept so clients written for selfmail 0.1 keep working. See [Upgrading from 0.1](upgrading.md).

### POST /v1/send

The same as `POST /v1/emails`, with the same body and the same response. A 0.1 client's `{ "to", "subject", "text" | "html", "from" }` still works, but the response is now `202` with `"status": "queued"`, not the result of the delivery.

### GET /v1/messages

The latest 200 emails in the 0.1 shape:

```json
[ { "id": 42, "to_addr": "ada@example.org", "subject": "Your receipt", "status": "sent", "detail": "...", "created_at": "2026-12-09 10:15:02" } ]
```

Several recipients are joined with `, ` in `to_addr`.
