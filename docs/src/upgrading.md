# Upgrading from 0.1

selfmail 0.1 was a relay: `POST /v1/send` handed the email to your SMTP provider and waited for the answer. 0.2 puts every email on a queue first. Most clients keep working unchanged, but one thing behaves differently, and it's the thing you're most likely to rely on.

## What changed

### Sending is queued

| | 0.1 | 0.2 |
| --- | --- | --- |
| `POST /v1/send` returns | after the relay answered | as soon as the email is stored |
| Success | `202` with `"status": "sent"` and the relay's reply in `detail` | `202` with `"status": "queued"` |
| Relay refuses the email | `502` with `{"error": "relay refused the message: …"}` | still `202`; the email later becomes `failed` |
| Relay down or slow | `502` | still `202`; the email is retried for about 28 hours |
| Bad request | `400` | `400`, with more checks up front (addresses, subject, size) |

If your code treated `202` as "delivered" and `502` as "try again later", it now gets `202` for both. A temporary failure is retried by selfmail, so you don't need your own retry loop for those. A permanent one shows up afterwards, in one of two places:

- **The email's status.** `GET /v1/emails/:id` with the id from the response. `sent` and `delivered` mean it went; `failed` and `bounced` mean it didn't, with the reason in `detail`.
- **A webhook.** Subscribe to `email.failed` and `email.bounced` (or `email.sent`) and selfmail tells you as it happens. See [Webhooks](webhooks.md).

`/v1/send` itself stays. It's now the same endpoint as `POST /v1/emails`, so everything new (arrays of recipients, cc and bcc, templates, attachments, scheduling, idempotency keys) works on it too.

### Everything else

- **Your data is migrated.** On first start, 0.2 copies every row of the old `messages` table into the new `emails` table with the same ids, then drops `messages`. API keys are kept as they are. `GET /v1/messages` still answers in the 0.1 shape, reading from the new table.
- **The dashboard is now the platform.** `http://<host>:8110/` serves the new control panel. Sign in with an API key, such as your bootstrap key from `.env`. The setup wizard opens on first sign-in, with your relay settings from `.env` already filled in. See [The platform](platform.md).
- **Two new ports.** 8111 serves tracking and unsubscribe links and 2525 receives mail. The compose file publishes both on `127.0.0.1` only, so nothing new is exposed until you choose to. If something else on the host already uses them, change `SELFMAIL_PUBLIC_PORT` and `SELFMAIL_SMTP_PORT`, or set either to `off`.
- **`/health` has more fields.** `version`, `delivery_mode` and `can_send` are new. `status`, `smtp_configured` and `smtp_host` are still there.
- **`SMTP_IMPLICIT_TLS` is gone.** Port 465 always means TLS from the first byte, and every other port requires STARTTLS, as before. If you used `SMTP_IMPLICIT_TLS=true` on another port, switch your relay to 465 or to STARTTLS.
- **Settings can be changed live.** The relay settings still come from `.env`, but anything you save in the platform's Settings page overrides `.env` from then on. See [Configuration](configuration.md).

New environment variables, all optional: `SELFMAIL_PUBLIC_PORT`, `SELFMAIL_SMTP_PORT`, `SELFMAIL_DELIVERY`, `SELFMAIL_HOSTNAME`, `SELFMAIL_PUBLIC_URL`, `SELFMAIL_SEND_RATE`, `SELFMAIL_TLS_CERT`, `SELFMAIL_TLS_KEY`, `SELFMAIL_MAX_MESSAGE_MB`, `SELFMAIL_DIRECT_PORT` and `SELFMAIL_DIRECT_MX`. The [Configuration](configuration.md) page explains each one.

## Upgrade steps

1. **Back up the database.** The migration can't be undone, and 0.1 can't read the new schema. Stop selfmail and copy the database as [Deployment](deployment.md#backups) describes.

2. **Get the new version.** In your install directory (`~/apps/selfmail` if you used the install script):

   ```bash
   git pull
   ```

   Or run the install script again: it updates the checkout and keeps your `.env`.

3. **Use the new compose file.** If you edited `docker-compose.yml`, merge your changes into the new one, which adds the two ports and the new variables. If you didn't, `git pull` already updated it.

4. **Rebuild and start.**

   ```bash
   docker compose up -d --build
   docker compose logs -f selfmail
   ```

   The migration runs before anything else; the log then shows the three listeners starting. If the migration fails, selfmail stops with the error instead of starting.

5. **Check it.** `curl http://127.0.0.1:8110/health` should report `"version": "0.2.0"` and `"can_send": true`. Then open the platform, sign in with your bootstrap key and finish the wizard. Its test email confirms the relay still works.

6. **Update your clients**, if they depend on the result of the send. See below.

Your old messages are under **Emails** in the platform, and in `GET /v1/emails`.

### Going back

Restore the backup from step 1 and check out the old version. Mail sent with 0.2 since the upgrade won't be in the restored database.

## Updating client code

Before, a client could learn the outcome from the response:

```js
// 0.1
const res = await fetch(`${SELFMAIL}/v1/send`, {
  method: "POST",
  headers: { "Authorization": `Bearer ${KEY}`, "Content-Type": "application/json" },
  body: JSON.stringify({ to: "ada@example.org", subject: "Your receipt", text: "Thanks!" }),
});
if (res.status === 502) {
  // relay refused or was down: retry later or alert someone
}
```

Now the response only says the email was accepted. Keep its id, and let selfmail retry temporary failures:

```js
// 0.2
const res = await fetch(`${SELFMAIL}/v1/emails`, {
  method: "POST",
  headers: {
    "Authorization": `Bearer ${KEY}`,
    "Content-Type": "application/json",
    "Idempotency-Key": `receipt-${order.id}`, // safe to retry this request
  },
  body: JSON.stringify({ to: "ada@example.org", subject: "Your receipt", text: "Thanks!" }),
});
if (!res.ok) {
  // 400: the request itself is wrong. 401: the key. Fix and resend.
  throw new Error(await res.text());
}
const { id } = await res.json(); // e.g. store it with the order
```

To find out how it went, either ask later:

```js
const email = await (await fetch(`${SELFMAIL}/v1/emails/${id}`, {
  headers: { "Authorization": `Bearer ${KEY}` },
})).json();
// email.status: queued, sending, deferred, sent, delivered, bounced, failed…
```

or, better, add a webhook for `email.failed` and `email.bounced` and handle them when they arrive. The `email_id` in each event matches the `id` you stored. [Webhooks](webhooks.md) shows a receiver that checks signatures.

If your client only checks for an error status and doesn't care about the outcome, it needs no change.
