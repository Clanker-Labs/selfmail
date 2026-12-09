# Webhooks

When something happens to an email (delivered, bounced, opened, received…), selfmail POSTs a JSON event to the URLs you register. Deliveries are signed with the [Standard Webhooks](https://www.standardwebhooks.com) scheme, the one Svix and Resend use, so any library for it verifies them as-is. Failed deliveries are retried for about 20 hours.

The code is in [`src/events.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/events.rs) (recording, signing, the delivery worker) and [`src/api/webhooks.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/api/webhooks.rs) (the endpoints).

## Add an endpoint

In the platform, use **Webhooks → Add endpoint**. Or with the API:

```bash
curl -sS http://127.0.0.1:8110/v1/webhooks \
  -H "X-API-Key: $SELFMAIL_KEY" \
  -H "Content-Type: application/json" \
  -d '{"url": "https://app.example.com/hooks/selfmail", "events": ["email.delivered", "email.bounced", "email.failed"]}'
```

```json
{"id":1,"note":"Verify deliveries with this secret (Standard Webhooks). It is shown once.","secret":"whsec_3q2+7w8yQkq0bJ1n8cS9Xg4o0d5tY6uV"}
```

- `url` must be `http` or `https`. selfmail makes the request, so `localhost` means selfmail's own machine or container, not yours.
- `events` is a list of event types, or `["*"]` for all of them. Leaving it out means all. `GET /v1/events` lists the types.
- The `secret` is shown once. Store it with your app; you need it to check signatures.

## Events

| Event | Fires when | `data` |
| --- | --- | --- |
| `email.queued` | An email sent through the API is queued | `email_id`, `from`, `to`, `subject`, `scheduled_at` (null) |
| `email.scheduled` | An email sent through the API is queued for later | Same as `email.queued` |
| `email.canceled` | An email is canceled before it goes | `email_id` |
| `email.sent` | Your relay accepted it (relay mode) | base, `detail` |
| `email.delivered` | The recipient's server accepted it (direct mode), or the last retry gave up after some recipients had it | base, `detail` |
| `email.deferred` | A temporary failure; another try is scheduled | base, `reason`, `attempt`, `retry_in_seconds` |
| `email.bounced` | A recipient's server refused it for good (direct mode). Once per recipient | base, `recipient`, `reason`, `hard` |
| `email.failed` | The email ended as failed | `email_id`, `detail`, and `from`, `to`, `subject`, `message_id` when known |
| `email.suppressed` | Recipients were skipped because they're on the suppression list | `email_id`, `recipients`, `subject` |
| `email.opened` | The open pixel loaded for the first time | `email_id`, `from`, `to`, `subject`, `broadcast_id` |
| `email.clicked` | A tracked link was clicked. Every click | Same as `email.opened`, plus `link` |
| `email.received` | Mail arrived for one of your domains | The parsed message, see [Receiving email](receiving.md) |
| `contact.unsubscribed` | A contact used the unsubscribe link in a broadcast | `email_id`, `contact_id`, `email`, `broadcast_id` |

"base" is `email_id`, `from`, `to` (an array), `subject` and `message_id`.

A few details:

- Emails sent as part of a broadcast don't fire `email.queued`; the broadcast itself records that. They do fire everything after it.
- `hard` on `email.bounced` is `true` when the reply means the address doesn't exist (`5.1.1`, "user unknown" and the like). Those addresses go on the suppression list.
- In relay mode a refusal is `email.failed`, not `email.bounced`: the relay said no, not the recipient's server.
- Bounces that arrive later as an email (from your relay, after it accepted the message) aren't parsed. If you receive mail for the bounce address, they show up as `email.received`.

Every event about an email is also stored on that email's timeline, under `events` in `GET /v1/emails/:id`. `email.received` isn't, because there's no sent email to attach it to.

## The request

```http
POST /hooks/selfmail HTTP/1.1
content-type: application/json
user-agent: selfmail-webhooks
webhook-id: msg_118
webhook-timestamp: 1765275302
webhook-signature: v1,K2E5V5e3P0yq7Ixe3TQX3B6Yk0w3Rr1J5m7mNw0b9vU=
```

```json
{
  "created_at": "2026-12-09T10:15:02.418263114+00:00",
  "data": {
    "detail": "relay smtp.example.net: 250 2.0.0 OK: queued as 4XbL2k",
    "email_id": 42,
    "from": "Acme <hello@example.com>",
    "message_id": "<42.8c1d4f2a9b3e7a60@mail.example.com>",
    "subject": "Welcome to Acme",
    "to": ["ada@example.org"]
  },
  "type": "email.sent"
}
```

| Header | Value |
| --- | --- |
| `webhook-id` | `msg_` and the delivery's id. The same on every retry of that delivery, so use it to drop duplicates |
| `webhook-timestamp` | Unix seconds when this attempt was signed |
| `webhook-signature` | `v1,` and the base64 HMAC-SHA256 signature. The header can hold several space-separated signatures; today there's one |

`created_at` is when the event happened, in RFC 3339. It stays the same across retries.

## Check the signature

The signature is an HMAC-SHA256 of `<webhook-id>.<webhook-timestamp>.<raw body>`, keyed with the base64-decoded part of the secret after `whsec_`, then base64-encoded.

Three things matter:

1. Sign the **raw body bytes**. Parsing the JSON and serialising it again changes the bytes and the signature won't match.
2. Compare in constant time.
3. Reject old timestamps, so a captured request can't be replayed later. Five minutes is the usual window.

Node, with Express:

```js
import crypto from "node:crypto";
import express from "express";

const secret = Buffer.from(process.env.SELFMAIL_WEBHOOK_SECRET.replace(/^whsec_/, ""), "base64");
const TOLERANCE = 5 * 60; // seconds

function verify(headers, body) {
  const id = headers["webhook-id"];
  const ts = headers["webhook-timestamp"];
  const sigs = headers["webhook-signature"];
  if (!id || !ts || !sigs) return false;
  const t = Number(ts);
  if (!Number.isInteger(t) || Math.abs(Date.now() / 1000 - t) > TOLERANCE) return false;
  const expected = crypto.createHmac("sha256", secret).update(`${id}.${ts}.`).update(body).digest();
  return sigs.split(" ").some((entry) => {
    const [version, sig] = entry.split(",");
    if (version !== "v1" || !sig) return false;
    const got = Buffer.from(sig, "base64");
    return got.length === expected.length && crypto.timingSafeEqual(got, expected);
  });
}

const app = express();

// express.raw keeps the body as a Buffer, exactly as it was sent.
app.post("/hooks/selfmail", express.raw({ type: "application/json" }), (req, res) => {
  if (!verify(req.headers, req.body)) return res.status(401).end();
  const event = JSON.parse(req.body.toString("utf8"));
  // Answer quickly and do slow work elsewhere: selfmail waits 15 seconds at most.
  console.log(event.type, event.data.email_id);
  res.status(204).end();
});

app.listen(3000);
```

Python, with Flask:

```python
import base64
import hashlib
import hmac
import os
import time

from flask import Flask, abort, request

SECRET = base64.b64decode(os.environ["SELFMAIL_WEBHOOK_SECRET"].removeprefix("whsec_"))
TOLERANCE = 5 * 60  # seconds


def verify(headers, body: bytes) -> bool:
    msg_id = headers.get("webhook-id")
    ts = headers.get("webhook-timestamp")
    sigs = headers.get("webhook-signature")
    if not (msg_id and ts and sigs):
        return False
    try:
        if abs(time.time() - int(ts)) > TOLERANCE:
            return False
    except ValueError:
        return False
    signed = f"{msg_id}.{ts}.".encode() + body
    expected = base64.b64encode(hmac.new(SECRET, signed, hashlib.sha256).digest()).decode()
    for entry in sigs.split():
        version, _, sig = entry.partition(",")
        if version == "v1" and hmac.compare_digest(sig, expected):
            return True
    return False


app = Flask(__name__)


@app.post("/hooks/selfmail")
def selfmail_hook():
    body = request.get_data()  # the raw bytes
    if not verify(request.headers, body):
        abort(401)
    event = request.get_json()
    print(event["type"], event["data"].get("email_id"))
    return "", 204
```

Both are checked against the worked example in the Standard Webhooks spec, which selfmail's own test suite also uses. If you'd rather not write this, the `standardwebhooks` packages on npm and PyPI do the same check.

## Retries

Any `2xx` answer counts as delivered. Anything else, a timeout (15 seconds) or a connection error is retried:

| After attempt | Wait |
| --- | --- |
| 1 | 10 seconds |
| 2 | 1 minute |
| 3 | 5 minutes |
| 4 | 30 minutes |
| 5 | 2 hours |
| 6 | 6 hours |
| 7 | 12 hours |

After the eighth attempt, about 20 hours after the event, the delivery is marked `failed` and not tried again.

Write your handler with these in mind:

- **Duplicates happen.** If your endpoint did the work but answered too slowly, the event comes again. Drop repeats by `webhook-id`.
- **Order isn't guaranteed.** Deliveries go out in parallel, and a retried one can arrive after newer events. Use `created_at`, or fetch the email's current status, rather than assuming the last event you saw is the latest.
- **Answer fast.** Return `2xx` as soon as the event is stored, and process it afterwards.

## Delivery log

```bash
curl -sS http://127.0.0.1:8110/v1/webhooks/1/deliveries -H "X-API-Key: $SELFMAIL_KEY"
```

Returns the latest 100 deliveries to that endpoint, newest first:

```json
[
  {
    "attempts": 2,
    "created_at": "2026-12-09 10:15:02",
    "delivered_at": "2026-12-09 10:15:13",
    "error": null,
    "event": "email.sent",
    "id": 118,
    "next_attempt_at": "2026-12-09 10:15:12",
    "response_code": 200,
    "status": "delivered"
  }
]
```

`status` is `pending` (waiting for its next attempt), `delivered` or `failed`. `error` holds the last failure, including the start of your endpoint's response body, which usually says what went wrong. The platform's Webhooks page shows the same log.

`GET /v1/webhooks` lists your endpoints with a count of delivered, pending and failed deliveries for each.

## Test an endpoint

```bash
curl -sS -X POST http://127.0.0.1:8110/v1/webhooks/1/test -H "X-API-Key: $SELFMAIL_KEY"
```

This sends a signed `ping` right away and tells you what came back:

```json
{"ok":true,"status":204}
```

```json
{"error":"HTTP 401: invalid signature","ok":false,"status":401}
```

The ping body is `{"type": "ping", "created_at": "...", "data": {"webhook_id": 1}}`, signed like any other event. It isn't retried and doesn't appear in the delivery log. Make sure your handler answers `2xx` to event types it doesn't know, so pings and future events don't pile up as failures.

## Change, pause, delete

```bash
curl -sS -X PATCH http://127.0.0.1:8110/v1/webhooks/1 \
  -H "X-API-Key: $SELFMAIL_KEY" \
  -H "Content-Type: application/json" \
  -d '{"enabled": false}'
```

`PATCH` takes any of `url`, `events` and `enabled`, and returns `204`.

- A paused endpoint gets no new events. Deliveries that were already waiting for a retry are held and go out when you enable it again. Delete the endpoint if you want those dropped.
- `DELETE /v1/webhooks/:id` removes the endpoint and its delivery log. `204`.
- The secret can't be shown again or changed. To rotate it, add a second endpoint with the same URL, switch your app to the new secret (or accept both for a while), then delete the old one.
