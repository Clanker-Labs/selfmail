# Audiences and broadcasts

An **audience** is a list of contacts. A **broadcast** is one email sent to everyone in an audience, or to everyone with a given tag, personalised for each contact. This is the newsletter side of selfmail, the part that works like Mailchimp.

Every broadcast email goes through the same queue as your other mail, so it gets the same retries, rate limit, suppression list and DKIM signing.

## Before you start

Broadcasts need two things set up first:

- **A way to deliver**: a relay or direct delivery. See [Relay or direct delivery](delivery.md).
- **A public URL** (Settings → *Public URL*, or `SELFMAIL_PUBLIC_URL`). Every broadcast email has an unsubscribe link, and open and click tracking use links too. They point at selfmail's public port (8111), so recipients have to be able to reach it. See [Deployment](deployment.md).

selfmail refuses to send a broadcast until both are in place.

## Audiences

![An audience with its contacts and tags](../assets/img/audience.jpg)

```bash
curl -X POST http://127.0.0.1:8110/v1/audiences \
  -H "X-API-Key: smk_..." \
  -H "Content-Type: application/json" \
  -d '{"name": "Newsletter"}'
```

```json
{ "id": 1, "name": "Newsletter" }
```

`GET /v1/audiences` lists them with their counts:

```json
[{ "contacts": 1250, "created_at": "2026-12-01 09:00:00", "id": 1, "name": "Newsletter", "subscribed": 1198 }]
```

Rename one with `PATCH /v1/audiences/:id` and `{"name": "..."}`. Deleting an audience deletes its contacts. Broadcasts that used it keep their history; one still sending stops with the status `failed`.

## Contacts

A contact belongs to one audience. The same address can be in several audiences; each is a separate contact.

| Field | Type | |
| --- | --- | --- |
| `email` | string | Required. Stored lowercased, unique within the audience |
| `first_name`, `last_name` | string | Optional |
| `tags` | string[] | Labels a broadcast can target. Trimmed, de-duplicated and sorted |
| `data` | object | Anything else. Each key becomes a template variable |
| `unsubscribed` | bool | New contacts are subscribed unless you say otherwise |

### Add or update contacts

Post one contact, or an array of up to 50,000 for an import:

```bash
curl -X POST http://127.0.0.1:8110/v1/audiences/1/contacts \
  -H "X-API-Key: smk_..." \
  -H "Content-Type: application/json" \
  -d '[
    {"email": "ada@example.org", "first_name": "Ada", "tags": ["beta"], "data": {"plan": "pro"}},
    {"email": "grace@example.org", "first_name": "Grace"},
    {"email": "not an address"}
  ]'
```

```json
{
  "created": 1,
  "id": null,
  "skipped": [{ "email": "not an address", "error": "Invalid input" }],
  "updated": 1
}
```

Returns `201`. When you post a single contact, `id` is its id, and an invalid address returns `400` instead of being skipped. `email` must be a bare address like `ada@example.org`, without a display name.

An address that's already in the audience is updated, not duplicated:

- Fields you leave out keep their current value.
- `tags` and `data` replace the old values when you send them. They aren't merged.
- An unsubscribed contact stays unsubscribed. Only an explicit `"unsubscribed": false` subscribes them again, so re-importing an old list can't undo anyone's unsubscribe.

The whole request is one transaction.

### List and search

```bash
curl "http://127.0.0.1:8110/v1/audiences/1/contacts?tag=beta&status=subscribed" -H "X-API-Key: smk_..."
```

| Parameter | Does |
| --- | --- |
| `q` | Search email, first and last name |
| `tag` | Only contacts with this tag |
| `status` | `subscribed` or `unsubscribed` |
| `limit` | 1 to 1000, default 100 |
| `before` | Contacts with an id lower than this. Pass the previous page's `next_before` |

```json
{
  "data": [
    {
      "created_at": "2026-12-01 09:00:00",
      "data": { "plan": "pro" },
      "email": "ada@example.org",
      "first_name": "Ada",
      "id": 7,
      "last_name": null,
      "tags": ["beta"],
      "unsubscribed": false,
      "unsubscribed_at": null
    }
  ],
  "next_before": null
}
```

### Change or remove one

```bash
curl -X PATCH http://127.0.0.1:8110/v1/audiences/1/contacts/7 \
  -H "X-API-Key: smk_..." \
  -H "Content-Type: application/json" \
  -d '{"tags": ["beta", "vip"]}'
```

Takes the same fields as adding, except `email`, with the same rules, and returns the updated contact. `DELETE /v1/audiences/1/contacts/7` removes it (`204`).

### Tags

`GET /v1/audiences/1/tags` lists the tags in use and how many subscribed contacts have each. That's what a broadcast can target.

```json
[{ "subscribed": 412, "tag": "beta" }, { "subscribed": 38, "tag": "vip" }]
```

### Import a CSV

In the platform, open the audience and click *Import*. Pick a file or paste the text. selfmail reads it in your browser and posts it to the API above.

```text
email,first_name,last_name,tags,plan
ada@example.org,Ada,Lovelace,beta;vip,pro
grace@example.org,Grace,Hopper,,free
```

- The first row must be a header. Commas or semicolons both work.
- `email`, `first_name`, `last_name` and `tags` are recognised, as are common variants like `E-mail`, `First name` and `Surname`. Separate tags with `;`.
- Every other column goes into `data`, so `plan` above becomes `{{plan}}` in a broadcast.
- Without a header row naming an email column, the columns are read as email, first name, last name.

For contacts that are already in the audience, the file's extra columns replace their saved `data`. A file with no extra columns leaves `data` as it is.

### Export

```bash
curl http://127.0.0.1:8110/v1/audiences/1/export -H "X-API-Key: smk_..." -o newsletter.csv
```

Every contact, unsubscribed ones included, with the columns `email,first_name,last_name,tags,unsubscribed,created_at`. Tags are joined with `;`. Custom `data` isn't exported.

You can import an export as it is. `created_at` is ignored. In `unsubscribed`, `true` unsubscribes the contact and `false` is ignored, so an old export can't subscribe anyone again.

## Write a broadcast

In the platform, **Broadcasts** → *New broadcast* opens an editor with a live preview. From the API:

```bash
curl -X POST http://127.0.0.1:8110/v1/broadcasts \
  -H "X-API-Key: smk_..." \
  -H "Content-Type: application/json" \
  -d '{
    "name": "December update",
    "audience_id": 1,
    "tag": "beta",
    "from": "Acme <news@example.com>",
    "reply_to": "hello@example.com",
    "subject": "What we shipped in December, {{ first_name | friend }}",
    "html": "<p>Hi {{ first_name | there }},</p><p>You are on the {{plan}} plan.</p>"
  }'
```

Returns `201` with the broadcast in `draft`.

| Field | Default | |
| --- | --- | --- |
| `name` | `Untitled broadcast` | Only you see it |
| `audience_id` | none | Required before sending |
| `tag` | none | Only contacts with this tag. Empty means everyone |
| `from` | The default sender from Settings | Use a domain you've [verified](domains.md) |
| `reply_to` | none | |
| `subject` | empty | Required before sending. Can use variables |
| `html`, `text` | none | At least one is required before sending. Send both if you can |
| `template_id` | none | Copy subject, HTML and text from a stored [template](templates.md). Fields you also send win |
| `track_opens` | `true` | |
| `track_clicks` | `true` | |

Change a draft with `PATCH /v1/broadcasts/:id`. Only the fields you send change; send `""` for `tag` or `reply_to` to clear them. Once a broadcast is scheduled or sending, it can't be edited (`409`).

### Variables

Broadcasts use the same syntax as [templates](templates.md). For each contact, these are available:

| Variable | Value |
| --- | --- |
| `{{email}}` | The contact's address |
| `{{first_name}}`, `{{last_name}}` | Empty if not set |
| `{{unsubscribe_url}}` | This recipient's unsubscribe link |
| `{{anything}}` | Each key in the contact's `data`. Nested objects work as `{{company.name}}` |

`{{ first_name | there }}` uses the fallback when the value is missing or empty. A variable that doesn't exist renders as nothing, so one contact without a first name doesn't stop the broadcast. Values are HTML-escaped in the HTML body.

When a contact has a name, the email is addressed to `Ada Lovelace <ada@example.org>` rather than the bare address.

### The unsubscribe link

Every broadcast email has one. If your content uses `{{unsubscribe_url}}`, that's the link. If it doesn't, selfmail adds a short footer: a small centred line before `</body>` in the HTML, and `Unsubscribe: <link>` at the end of the text.

Broadcast emails also carry `List-Unsubscribe` and `List-Unsubscribe-Post: List-Unsubscribe=One-Click` headers (RFC 8058). Gmail and Yahoo require these from bulk senders, and use them for their own *Unsubscribe* button. Both headers are covered by the DKIM signature.

## Send a test

```bash
curl -X POST http://127.0.0.1:8110/v1/broadcasts/3/test \
  -H "X-API-Key: smk_..." \
  -H "Content-Type: application/json" \
  -d '{"to": "you@example.com"}'
```

Sends one copy to `to` with `[Test]` in front of the subject. Variables are filled in from the audience's first contact, so you see real values. If the audience is empty, it uses Ada Lovelace and your test address. Returns the queued email's `{id, status}`.

The unsubscribe link in a test goes to a page that says it's a test. It doesn't unsubscribe or suppress anyone.

## Send or schedule

```bash
# Now
curl -X POST http://127.0.0.1:8110/v1/broadcasts/3/send -H "X-API-Key: smk_..."

# Later
curl -X POST http://127.0.0.1:8110/v1/broadcasts/3/send \
  -H "X-API-Key: smk_..." \
  -H "Content-Type: application/json" \
  -d '{"scheduled_at": "2026-12-24T09:00:00Z"}'
```

```json
{ "id": 3, "recipients": 412, "status": "scheduled" }
```

`scheduled_at` takes RFC 3339, `YYYY-MM-DD HH:MM` (UTC), or `in 2 hours` / `in 30 minutes` / `in 1 day`. A time in the past sends now. A body that isn't valid JSON returns `400` and sends nothing. `recipients` is the number of subscribed contacts at that moment.

Before it accepts the send, selfmail checks, in this order, and returns `400` with the reason if one fails:

1. A public URL is set.
2. There's a way to deliver.
3. The broadcast has a subject.
4. It has HTML or text.
5. It has an audience.
6. The audience (or tag) has at least one subscribed contact.

Sending a broadcast that isn't a draft returns `409`.

### What happens next

A sending broadcast is turned into one email per contact, 200 contacts at a time, and each goes into the queue. Contacts are picked when their batch is made, so someone who unsubscribes partway through isn't mailed. If selfmail restarts mid-broadcast, it carries on from where it stopped.

| Status | Meaning |
| --- | --- |
| `draft` | Editable |
| `scheduled` | Waiting for `scheduled_at` |
| `sending` | Being turned into emails |
| `sent` | Every email is in the queue. Delivery may still be going on; see the stats |
| `canceled` | Stopped |
| `failed` | Its audience was deleted while it was sending |

### Cancel

```bash
curl -X POST http://127.0.0.1:8110/v1/broadcasts/3/cancel -H "X-API-Key: smk_..."
```

```json
{ "emails_canceled": 180, "id": 3, "status": "canceled" }
```

- A **scheduled** broadcast goes back to `draft`, so you can edit it and send it again.
- A **sending** broadcast becomes `canceled`. Its emails that haven't gone out yet are canceled too. Emails already handed to a relay or delivered can't be called back.
- A **sent** broadcast can still have emails waiting for a retry. Canceling cancels those and marks it `canceled`. If none are left, it stays `sent` and you get `409`.

Anything else returns `409`. To delete a scheduled or sending broadcast, cancel it first.

## Results

![A sent broadcast's results](../assets/img/broadcast-report.jpg)

`GET /v1/broadcasts/3` returns the broadcast with a `stats` object. The list endpoint includes it too.

```json
{
  "clicked": 51,
  "click_rate": 12.6,
  "canceled": 0,
  "delivered": 404,
  "emails": 412,
  "failed": 3,
  "open_rate": 48.3,
  "opened": 195,
  "pending": 2,
  "suppressed": 3,
  "unsubscribed": 4
}
```

| Field | Counts emails that are |
| --- | --- |
| `emails` | All of them |
| `pending` | Queued, scheduled, sending or deferred |
| `delivered` | `sent` or `delivered` |
| `failed` | `failed` or `bounced` |
| `suppressed` | Not sent because the address is on the suppression list |
| `canceled` | Canceled |
| `opened`, `clicked` | Opened or clicked at least once |
| `unsubscribed` | Followed by an unsubscribe |

`open_rate` and `click_rate` are percentages of `delivered`, to one decimal place. Each email in the broadcast is also on the Emails page, marked *broadcast*. `GET /v1/emails?broadcast_id=3` lists just this broadcast's emails.

## Tracking

Tracking needs a public URL and only works in the HTML body.

- **Opens**: a 1×1 image is added before `</body>`. The first time it loads, selfmail sends an `email.opened` [webhook](webhooks.md); later loads only add to the count.
- **Clicks**: every `http` and `https` link in an `<a href>` is sent through selfmail, which records the click and redirects (`303`) to the original address. Each click sends an `email.clicked` webhook with the `link`. `mailto:` links and the unsubscribe link aren't changed.

Every tracking link carries a signature, so nobody can make selfmail redirect to a site of their choosing or count clicks that didn't happen.

Opens are approximate. Apple Mail and some corporate filters load every image as the mail arrives, which counts as an open, and clients that block images never count one. Clicks are more reliable.

Turn either off per broadcast with `track_opens` and `track_clicks`.

## Unsubscribes

The unsubscribe link opens a page on selfmail's public port asking the recipient to confirm. Mail clients that use the one-click header skip the page.

Either way, the contact is marked unsubscribed **in that audience only**. If the same address is in another audience, it stays subscribed there. selfmail sends a `contact.unsubscribed` webhook with the contact's id and address.

To subscribe someone again, for example when they ask you to, send `{"unsubscribed": false}` to the contact. Don't do it without their say-so.

## Suppression list

The suppression list is addresses selfmail won't send anything to: broadcasts and one-off emails alike. It's checked when each email is delivered, so adding an address also stops mail that's already queued or scheduled for it.

Addresses get there three ways:

| `reason` | How |
| --- | --- |
| `bounced` | A hard bounce in [direct mode](delivery.md#hard-bounces) |
| `unsubscribed` | Someone used the unsubscribe link in an email that wasn't sent to a contact |
| `manual` | You added it, or any reason you give when adding |

```bash
# List, optionally searching
curl "http://127.0.0.1:8110/v1/suppressions?q=example.org" -H "X-API-Key: smk_..."

# Add
curl -X POST http://127.0.0.1:8110/v1/suppressions \
  -H "X-API-Key: smk_..." \
  -H "Content-Type: application/json" \
  -d '{"email": "someone@example.org", "reason": "asked by phone"}'

# Remove
curl -X DELETE http://127.0.0.1:8110/v1/suppressions/someone@example.org -H "X-API-Key: smk_..."
```

The list returns up to 1,000 entries, newest first, as `[{email, reason, detail, created_at}]`. Adding returns `201`; adding an address that's already there updates its reason. Removing returns `204`, or `404` if it wasn't on the list.

When an email has a suppressed recipient, that recipient is skipped and an `email.suppressed` webhook is sent. If no recipients are left, the email ends with the status `suppressed`.

## Endpoints

| Method | Path | Does |
| --- | --- | --- |
| `GET` `POST` | `/v1/audiences` | List, create |
| `PATCH` `DELETE` | `/v1/audiences/:id` | Rename, delete with its contacts |
| `GET` `POST` | `/v1/audiences/:id/contacts` | List, add or update |
| `PATCH` `DELETE` | `/v1/audiences/:id/contacts/:cid` | Change, remove |
| `GET` | `/v1/audiences/:id/tags` | Tags with subscribed counts |
| `GET` | `/v1/audiences/:id/export` | CSV |
| `GET` `POST` | `/v1/broadcasts` | List (latest 200), create |
| `GET` `PATCH` `DELETE` | `/v1/broadcasts/:id` | Show with stats, edit a draft, delete |
| `POST` | `/v1/broadcasts/:id/test` | Send a test |
| `POST` | `/v1/broadcasts/:id/send` | Send now or schedule |
| `POST` | `/v1/broadcasts/:id/cancel` | Cancel |
| `GET` `POST` | `/v1/suppressions` | List, add |
| `DELETE` | `/v1/suppressions/:email` | Remove |

The code: [`src/api/audiences.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/api/audiences.rs), [`src/api/broadcasts.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/api/broadcasts.rs) (also the suppression list), [`src/broadcasts.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/broadcasts.rs) for turning a broadcast into emails, and [`src/tracking.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/tracking.rs) for tracking and unsubscribe pages.
