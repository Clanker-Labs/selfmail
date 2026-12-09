# Quickstart

This page gets you from a running selfmail to an email sent from code. It assumes you've [installed](install.md) it and finished the setup wizard, so there's a working way to deliver mail.

## 1. Get an API key

Open the platform at `http://127.0.0.1:8110`, go to **API keys** and create one for your app. It's shown once. Keys look like `smk_` followed by 64 hex characters.

The bootstrap key from `.env` works too, but a key per app means you can revoke one without breaking the others.

```bash
export SELFMAIL_KEY=smk_...
```

Every `/v1` call needs the key, either as `X-API-Key: smk_...` or as `Authorization: Bearer smk_...`.

## 2. Send an email

```bash
curl -sS http://127.0.0.1:8110/v1/emails \
  -H "X-API-Key: $SELFMAIL_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "from": "Acme <hello@example.com>",
    "to": "ada@example.org",
    "subject": "Welcome to Acme",
    "html": "<p>Thanks for signing up, Ada.</p>"
  }'
```

```json
{"duplicate":false,"id":1,"status":"queued"}
```

The `202 Accepted` means the email is safely on the queue, not that it has arrived. The queue worker picks it up within a second or two. `from` is optional: leave it out and the default sender from Settings is used.

Other containers on the `ecosystem` network can call `http://selfmail:8110` instead of `127.0.0.1`.

## 3. Check what happened

```bash
curl -sS http://127.0.0.1:8110/v1/emails/1 -H "X-API-Key: $SELFMAIL_KEY"
```

A few seconds later `status` is `sent` (your relay accepted it) or `delivered` (in direct mode, the recipient's server accepted it). `detail` holds the last server reply and `events` the timeline:

```json
{
  "detail": "relay smtp.example.net: 250 2.0.0 OK: queued as 4XbL2k",
  "events": [
    {"created_at": "2026-12-09 10:15:01", "data": {"email_id": 1, "from": "Acme <hello@example.com>", "scheduled_at": null, "subject": "Welcome to Acme", "to": ["ada@example.org"]}, "type": "email.queued"},
    {"created_at": "2026-12-09 10:15:02", "data": {"detail": "relay smtp.example.net: 250 2.0.0 OK: queued as 4XbL2k", "email_id": 1, "from": "Acme <hello@example.com>", "message_id": "<1.8c1d4f2a9b3e7a60@mail.example.com>", "subject": "Welcome to Acme", "to": ["ada@example.org"]}, "type": "email.sent"}
  ],
  "id": 1,
  "status": "sent",
  "subject": "Welcome to Acme",
  "to": ["ada@example.org"]
}
```

(Trimmed. The full list of fields is in the [API reference](api.md#emails).)

If it says `failed`, `detail` says why, for example the relay refusing the login. [Sending email](sending.md#email-states) lists every status.

## 4. Send from your app

Node 18 or later, with the built-in `fetch`:

```js
const res = await fetch("http://127.0.0.1:8110/v1/emails", {
  method: "POST",
  headers: {
    "X-API-Key": process.env.SELFMAIL_KEY,
    "Content-Type": "application/json",
    "Idempotency-Key": `welcome-${user.id}`,
  },
  body: JSON.stringify({
    from: "Acme <hello@example.com>",
    to: user.email,
    subject: "Welcome to Acme",
    html: `<p>Thanks for signing up, ${user.firstName}.</p>`,
  }),
});
if (!res.ok) throw new Error(`selfmail: ${res.status} ${await res.text()}`);
const { id } = await res.json();
```

Python, with `requests`:

```python
import os
import requests

res = requests.post(
    "http://127.0.0.1:8110/v1/emails",
    headers={
        "X-API-Key": os.environ["SELFMAIL_KEY"],
        "Idempotency-Key": f"welcome-{user.id}",
    },
    json={
        "from": "Acme <hello@example.com>",
        "to": user.email,
        "subject": "Welcome to Acme",
        "text": f"Thanks for signing up, {user.first_name}.",
    },
    timeout=10,
)
res.raise_for_status()
email_id = res.json()["id"]
```

The `Idempotency-Key` header makes a retried request safe: if your code sends the same key twice, the second call returns the first email instead of queueing another. See [Idempotency](sending.md#idempotency).

When a request is wrong, the response is `400` with a sentence saying what to fix:

```json
{"error":"`subject` is required"}
```

`401` means the key is missing, revoked or wrong.

## 5. Get told instead of polling

Rather than asking for the status, have selfmail tell you. Add a webhook:

```bash
curl -sS http://127.0.0.1:8110/v1/webhooks \
  -H "X-API-Key: $SELFMAIL_KEY" \
  -H "Content-Type: application/json" \
  -d '{"url": "https://app.example.com/hooks/selfmail", "events": ["email.delivered", "email.sent", "email.bounced", "email.failed"]}'
```

The response holds the signing secret, shown once. [Webhooks](webhooks.md) shows how to check the signature.

## Next

- [Templates](templates.md): keep the email's content on the server and send by name.
- [Domains and DNS](domains.md): publish DKIM and SPF so receivers trust your mail. Do this before sending to real people.
- [Audiences and broadcasts](broadcasts.md): newsletters and announcements.
