# Sending email

Send with `POST /v1/emails`. `POST /v1/send` is the same endpoint under its old name. The field names follow Resend's, so an existing integration mostly needs a new base URL and key.

```bash
curl -sS http://127.0.0.1:8110/v1/emails \
  -H "X-API-Key: $SELFMAIL_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "from": "Acme <billing@example.com>",
    "to": ["ada@example.org"],
    "cc": "accounts@example.org",
    "reply_to": "support@example.com",
    "subject": "Your invoice",
    "html": "<p>Invoice attached.</p>",
    "tags": [{"name": "kind", "value": "invoice"}]
  }'
```

The code is in [`src/api/emails.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/api/emails.rs) (the endpoints), [`src/emails.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/emails.rs) (validation and building the message) and [`src/delivery/mod.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/delivery/mod.rs) (the queue worker).

## Fields

| Field | Type | Notes |
| --- | --- | --- |
| `from` | string | `"Name <addr>"` or a bare address. Defaults to the default sender in Settings (`SMTP_FROM`). |
| `to` | string or array | Required key. Can be empty if `cc` or `bcc` has someone. |
| `cc`, `bcc` | string or array | Bcc addresses go in the envelope only, never in the headers. |
| `reply_to` | string or array | Also accepted as `replyTo`. |
| `subject` | string | Required, unless the template has one. |
| `text`, `html` | string | At least one, unless a template provides them. With only `html`, selfmail writes a plain-text part for you. |
| `template` | number or string | A stored template's id (number) or name (string). See [Templates](templates.md). |
| `template_id` | number | Same as `template` with an id. |
| `variables` | object | Values for `{{ }}` tags in subject, HTML and text. |
| `headers` | object | Extra headers, name to value. See [Custom headers](#custom-headers). |
| `attachments` | array | `{filename, content, content_type?}`, with `content` in base64. |
| `tags` | array | `{name, value}` pairs for your own bookkeeping. Stored and returned with the email. |
| `scheduled_at` | string | When to send. Also accepted as `scheduledAt`. See [Scheduling](#scheduling). |
| `track_opens` | bool | Default `false`. See [Tracking](#open-and-click-tracking). |
| `track_clicks` | bool | Default `false`. |

Limits:

- 50 recipients per email across `to`, `cc` and `bcc`. For more, use a [batch](#batch-sending) or a [broadcast](broadcasts.md).
- 40 MB of attachments per email, after base64 decoding. The whole request can be up to 64 MiB.
- Every address must parse. Display names are fine: `"Ada Lovelace <ada@example.org>"`.

Everything that can be checked is checked before the email is queued. A bad request gets `400` with a sentence, and nothing is queued:

```json
{"error":"at most 50 recipients per email (got 51) — use a broadcast or a batch"}
```

A body that isn't JSON gets `400`, one with a wrong type (say `to` as a number) gets `422`, and a missing `Content-Type: application/json` gets `415`. Those three come back as plain text, not JSON.

## The response

```json
{"duplicate":false,"id":42,"status":"queued"}
```

`202 Accepted` means the email is stored and on the queue. It does not mean anyone has it yet. The worker usually picks it up within a second or two, and the outcome shows up in the email's `status`, its timeline, and [webhooks](webhooks.md).

`status` is `queued`, or `scheduled` if you set `scheduled_at` in the future.

## Email states

| Status | Final | Meaning |
| --- | --- | --- |
| `scheduled` | | Waiting for its `scheduled_at` |
| `queued` | | Waiting for the worker |
| `sending` | | Being handed over right now |
| `deferred` | | A temporary failure. It will be tried again at `next_attempt_at` |
| `sent` | yes | Your relay accepted it. From here the relay owns delivery (relay mode) |
| `delivered` | yes | The recipient's own server accepted it (direct mode). Also used when some recipients got it and the rest were given up on or suppressed |
| `bounced` | yes | Every recipient's server refused it permanently (direct mode) |
| `failed` | yes | The relay refused it, it couldn't be built, there was no way to deliver, or it was still failing after the last retry |
| `suppressed` | yes | Every recipient is on the suppression list |
| `canceled` | yes | Canceled before it was sent |

`sent` and `delivered` differ because a relay only tells selfmail that it accepted the email. Only in [direct mode](delivery.md) does selfmail talk to the recipient's server and know it arrived.

When an email reaches a final state, its body and attachments are deleted. The addresses, subject, status, detail and timeline stay. That's also why a `failed` email can't be retried: there's nothing left to send.

## Retries

A temporary failure (a `4xx` reply, a timeout, a connection refused) moves the email to `deferred` and schedules another attempt:

| After attempt | Wait |
| --- | --- |
| 1 | 1 minute |
| 2 | 5 minutes |
| 3 | 15 minutes |
| 4 | 30 minutes |
| 5 | 1 hour |
| 6 | 2 hours |
| 7 | 4 hours |
| 8 | 8 hours |
| 9 | 12 hours |

After the tenth attempt, about 28 hours in, selfmail gives up: the email becomes `failed`, or `delivered` if some recipients already had it.

Each deferral fires `email.deferred` with the reason and the wait. In direct mode only the recipients still waiting are retried; ones already accepted aren't sent a second copy.

A permanent refusal (`5xx`) is final straight away. From a relay that's `failed`. From a recipient's server in direct mode it's a bounce, and if the reply says the mailbox doesn't exist, the address goes on the suppression list.

Every attempt uses the same `Message-ID`, generated on the first one, so a retry is recognisably the same email.

On `docker stop` or Ctrl-C, selfmail stops taking new emails and gives the ones in progress up to 25 seconds to finish. An email still `sending` after that, or after a crash, is queued again at the next start. If the relay had already accepted it, that one email is sent twice. A duplicate is the better failure than a lost email.

## Scheduling

Set `scheduled_at` to send later:

| Format | Example | Read as |
| --- | --- | --- |
| RFC 3339 | `2026-12-24T09:00:00+01:00` | That instant |
| Date and time | `2026-12-24 09:00`, `2026-12-24 09:00:00`, `2026-12-24T09:00` | UTC |
| Relative | `in 10 minutes`, `in 2 hours`, `in 1 day` | From now. Units: second, minute, hour, day (or sec, min, hr), singular or plural |

A time that's already passed sends straight away. Anything else unreadable is a `400`.

A scheduled email has its body stored until it goes, so `GET /v1/emails/:id` shows the `text`, `html` and attachment names, which is a handy check before it goes out. Cancel it to stop it.

## Idempotency

Send an `Idempotency-Key` header (1 to 256 characters) to make a request safe to repeat:

```bash
curl -sS http://127.0.0.1:8110/v1/emails \
  -H "X-API-Key: $SELFMAIL_KEY" \
  -H "Content-Type: application/json" \
  -H "Idempotency-Key: order-1042-receipt" \
  -d '{"to": "ada@example.org", "subject": "Receipt for order 1042", "text": "Thanks!"}'
```

The first call queues the email. Any later call with the same key from the same API key returns `200` with the first email's id and current status, and `"duplicate": true`. Nothing new is queued.

- Keys are per API key, so two apps can't collide.
- Keys don't expire.
- The body isn't compared. A different email sent with a used key returns the old one, so derive keys from what makes the email unique (an order id, a user id and an event).

## Batch sending

`POST /v1/emails/batch` takes an array of 1 to 100 emails, each in the same shape as a single send:

```bash
curl -sS http://127.0.0.1:8110/v1/emails/batch \
  -H "X-API-Key: $SELFMAIL_KEY" \
  -H "Content-Type: application/json" \
  -d '[
    {"to": "ada@example.org", "subject": "Your report", "text": "Attached soon."},
    {"to": "grace@example.org", "subject": "Your report", "text": "Attached soon."}
  ]'
```

```json
{"data":[{"id":43,"status":"queued"},{"id":44,"status":"queued"}]}
```

All of them are checked before any is queued, so one bad entry fails the whole batch with its position in the message (`"email 1: invalid address ..."`), and you never end up with half a batch sent.

With an `Idempotency-Key`, entry *n* uses the key `<your key>:<n>`. A repeated batch returns the same ids.

## Templates and variables

Name a stored template and pass variables:

```json
{
  "to": "ada@example.org",
  "template": "welcome",
  "variables": {"first_name": "Ada", "plan": "Pro"}
}
```

Fields in the request win over the template's, so you can override the subject for one send. Variables also work without a stored template, on the `subject`, `html` and `text` you send. [Templates](templates.md) has the syntax.

## Attachments

```json
{
  "to": "ada@example.org",
  "subject": "Invoice 1042",
  "text": "Your invoice is attached.",
  "attachments": [
    {"filename": "invoice-1042.pdf", "content": "JVBERi0xLjcKJ..."}
  ]
}
```

`content` is the file in standard base64 (`base64 -w0 invoice.pdf` on Linux). `content_type` is optional. Without it, the type is guessed from the extension (`pdf`, `png`, `jpg`, `csv`, `ics`, `docx`, `xlsx` and a few more), falling back to `application/octet-stream`. Getting the type right matters: most mail apps preview a PDF labelled `application/pdf` and only offer to download one that isn't.

## Custom headers

```json
"headers": {"X-Entity-Ref-ID": "order-1042", "List-Id": "Receipts <receipts.example.com>"}
```

Values that aren't strings are written as their JSON text. These headers are reserved, because selfmail sets them from the request's own fields: `From`, `To`, `Cc`, `Bcc`, `Reply-To`, `Subject`, `Date`, `Message-ID`, `MIME-Version`, `Content-Type`, `Content-Transfer-Encoding` and `DKIM-Signature`. Setting one is a `400`.

## Open and click tracking

Both are off by default for API sends. Turn them on per email with `"track_opens": true` and `"track_clicks": true`. They only work when a [public URL](configuration.md) is set, because the links point at port 8111. Without one, the flags are ignored.

- **Opens**: a 1×1 image is added before `</body>` of the HTML part. The count goes up on every load. `email.opened` fires on the first one only.
- **Clicks**: every `http` and `https` link in the HTML part goes through a redirect on the public port. Each click is counted and fires `email.clicked` with the link. Each redirect is signed, so it can't be used to send people to other sites.

The text part is never changed. Open counts are a rough signal: some mail apps block images, and Apple Mail fetches every image whether or not the email is read.

## DKIM and the suppression list

Two things happen at send time without you asking:

- If the `from` domain is one you added under [Domains](domains.md), the email is DKIM-signed with that domain's key.
- Recipients on the suppression list are dropped and `email.suppressed` fires. If nobody is left, the email ends as `suppressed`. The list is checked when the email goes, not when it's queued, so an address suppressed after a send was scheduled is still skipped. See [Suppression list](broadcasts.md#suppression-list).

## Cancel and retry

```bash
curl -sS -X POST http://127.0.0.1:8110/v1/emails/42/cancel -H "X-API-Key: $SELFMAIL_KEY"
```

Cancel works on `scheduled`, `queued` and `deferred` emails and returns `{"id":42,"status":"canceled"}`. Anything else is a `409` that says the email's status. `email.canceled` fires.

```bash
curl -sS -X POST http://127.0.0.1:8110/v1/emails/42/retry -H "X-API-Key: $SELFMAIL_KEY"
```

Retry skips the rest of a `deferred` email's wait and tries now. It returns `{"id":42,"retrying":true,"status":"deferred"}`. Other statuses get a `409`.

Both return `404` for an id that doesn't exist.

## Finding emails

`GET /v1/emails` lists the newest first:

| Parameter | What it does |
| --- | --- |
| `status` | Only this status, e.g. `failed` |
| `q` | Text found in the recipients, the sender or the subject |
| `broadcast_id` | Only the emails of one broadcast |
| `limit` | 1 to 500, default 50 |
| `before` | An id. Only emails older than it |

```bash
curl -sS "http://127.0.0.1:8110/v1/emails?status=failed&limit=20" -H "X-API-Key: $SELFMAIL_KEY"
```

The response is `{"data": [...], "next_before": 123}`. To get the next page, pass `next_before` as `before`. It's `null` on the last page.

`GET /v1/emails/:id` returns one email with its timeline under `events`, plus `text`, `html` and `attachments` while the body is still stored. The [API reference](api.md#emails) lists every field.

## Rate limit

Set a maximum number of emails per minute in **Settings** (*Max emails per minute*), or with `SELFMAIL_SEND_RATE`. `0`, the default, means no limit. Some relays cap you per minute and start refusing past it; set this a little under their limit.

The limit is a rolling 60-second window over everything selfmail sends, broadcasts included. Emails over the limit are not rejected: they wait in the queue. Separately, at most 8 emails are handed over at once.
