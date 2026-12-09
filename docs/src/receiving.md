# Receiving email

selfmail runs an SMTP server on port 2525 that accepts mail for your domains. Received mail shows up in the platform's **Inbox**, is available from the API, and is pushed to your app as an `email.received` [webhook](webhooks.md).

Use it for support addresses, replies to your newsletters, inbound parsing ("reply to this email to comment"), or as a catch-all for a domain.

## Set it up

1. **Add the domain** on the Domains page with receiving on (the default). See [Domains and DNS](domains.md).
2. **Set the hostname** to a name that resolves to your server, like `mail.example.com` (Settings → *Hostname*).
3. **Publish the MX record** the Domains page shows: `example.com MX 10 mail.example.com`.
4. **Open port 25** and send it to selfmail's 2525. In `docker-compose.yml`:

   ```yaml
   ports:
     - "25:2525"
   ```

5. **Add a certificate** so senders can encrypt the connection:

   ```yaml
   environment:
     SELFMAIL_TLS_CERT: /tls/fullchain.pem
     SELFMAIL_TLS_KEY: /tls/privkey.pem
   volumes:
     - ./tls:/tls:ro
   ```

   The certificate must be valid for the hostname. selfmail reloads it when the file changes, so renewals need no restart.

Then send a message to any address at your domain from another account and watch the Inbox.

Mail servers deliver on port 25 only. Your server's provider has to allow inbound port 25; most VPS providers do, most home ISPs don't.

### Settings

| Env var | Default | Does |
| --- | --- | --- |
| `SELFMAIL_SMTP_PORT` | `2525` | Port to listen on. `off` or `0` turns receiving off |
| `SELFMAIL_TLS_CERT` | none | PEM certificate chain for STARTTLS |
| `SELFMAIL_TLS_KEY` | none | PEM private key |
| `SELFMAIL_MAX_MESSAGE_MB` | `25` | Largest message accepted |

## What it accepts

selfmail accepts a recipient only if it's at a domain you've added with receiving on. It isn't an open relay: a recipient at any other domain gets `550 5.7.1 Relaying denied`, and the message goes to the recipients that were accepted.

Within a domain it accepts every address. There's no list of mailboxes, so `anything@example.com` is accepted. Filter by recipient in your app or webhook handler if you need to.

The server supports:

| Extension | Notes |
| --- | --- |
| `STARTTLS` | Offered only when a certificate is set |
| `SIZE` | Advertises the size limit; too-large messages get `552` |
| `PIPELINING`, `8BITMIME`, `SMTPUTF8`, `ENHANCEDSTATUSCODES` | |

There's no `AUTH`. Port 2525 is for receiving mail from other servers, not for your apps to send through. Apps use the [HTTP API](sending.md).

### Limits

| Limit | Value |
| --- | --- |
| Open connections | 100. More get `421` and should retry later |
| Recipients per message | 100. More get `452` |
| Message size | `SELFMAIL_MAX_MESSAGE_MB`, 25 MB by default |
| Errors per connection | 10, then the connection is closed |
| Idle time per command | 5 minutes |
| Command line length | 4 KB |

If the message can't be stored, the sender gets `451` and tries again later, so nothing is lost.

selfmail adds its own `Received` header to the top of each message with the sender's HELO name, IP, and whether TLS was used.

### No spam filtering

selfmail doesn't check SPF, DKIM or DMARC on incoming mail and doesn't filter spam. Once an address is public, expect spam.

Treat everything in a received message as written by a stranger, including the `From` header, which anyone can fake. If you act on received mail automatically, check the sender another way first, for example a token in the reply address.

The platform shows received HTML in a sandboxed frame with scripts off and remote images blocked until you allow them. See [The platform](platform.md#safety).

## Read it in the platform

The **Inbox** lists received mail, newest first, with unread messages in bold. Open one to see the rendered message, its headers and attachments. From there you can reply (it opens a new email, sent through the queue like any other), download the raw `.eml`, or delete it.

## Read it from the API

### List

```bash
curl "http://127.0.0.1:8110/v1/inbound?q=invoice&limit=20" -H "X-API-Key: smk_..."
```

```json
{
  "data": [
    {
      "created_at": "2026-12-09 10:21:44",
      "from": "Ada Lovelace <ada@example.org>",
      "id": 42,
      "mail_from": "ada@example.org",
      "rcpt_to": ["support@example.com"],
      "read": false,
      "remote_addr": "203.0.113.7",
      "size": 18342,
      "subject": "Invoice question",
      "tls": true
    }
  ],
  "next_before": null
}
```

| Parameter | Does |
| --- | --- |
| `q` | Search the From header, subject, recipients and envelope sender |
| `limit` | 1 to 500, default 50 |
| `before` | Return messages with an id lower than this. Pass the previous page's `next_before` |

`next_before` is set when the page is full, so there may be more.

`mail_from` and `rcpt_to` are the SMTP envelope: who the sending server said it was from, and who it was delivered to. They can differ from the `From` and `To` headers, for example for Bcc recipients or mailing lists.

### One message

```bash
curl http://127.0.0.1:8110/v1/inbound/42 -H "X-API-Key: smk_..."
```

Returns the parsed message and marks it read:

| Field | |
| --- | --- |
| `from`, `to`, `cc` | Headers as text, like `Ada <ada@example.org>, bob@example.org` |
| `subject`, `message_id`, `date` | `date` is RFC 3339 |
| `text`, `html` | The bodies. Either can be `null` |
| `attachments` | `[{index, filename, content_type, size}]` |
| `headers` | Every header in order, `[{name, value}]` |
| `mail_from`, `rcpt_to` | The envelope |
| `remote_addr`, `helo`, `tls` | Where it came from |
| `size`, `id`, `created_at` | |

### Attachments and the raw message

```bash
# Attachment by index, with its own filename and content type
curl -OJ http://127.0.0.1:8110/v1/inbound/42/attachments/0 -H "X-API-Key: smk_..."

# The whole message as received, including selfmail's Received header
curl -o message.eml http://127.0.0.1:8110/v1/inbound/42/raw -H "X-API-Key: smk_..."
```

The raw message is kept exactly as it arrived, so you can parse it yourself or import it into another mail client.

### Delete

```bash
curl -X DELETE http://127.0.0.1:8110/v1/inbound/42 -H "X-API-Key: smk_..."
```

Returns `204`. Received mail is otherwise kept until you delete it.

## Get it pushed to your app

Subscribe a [webhook](webhooks.md) to `email.received` to get each message as it arrives, without polling. The payload has the parsed message, the envelope and attachment metadata. Bodies over 256 KB are cut short in the webhook; fetch `GET /v1/inbound/:id` for the whole message and `/attachments/:n` for attachment contents.

```json
{
  "type": "email.received",
  "created_at": "2026-12-09T10:21:44.512093+00:00",
  "data": {
    "id": 42,
    "inbound_id": 42,
    "mail_from": "ada@example.org",
    "rcpt_to": ["support@example.com"],
    "from": "Ada Lovelace <ada@example.org>",
    "to": "support@example.com",
    "subject": "Invoice question",
    "text": "Hi, about invoice 1043...",
    "attachments": [{ "index": 0, "filename": "invoice.pdf", "content_type": "application/pdf", "size": 48211 }]
  }
}
```

The payload is shortened here; it also has `cc`, `message_id`, `date`, `html`, `headers` and `size`.

## Endpoints

| Method | Path | Does |
| --- | --- | --- |
| `GET` | `/v1/inbound` | List received mail |
| `GET` | `/v1/inbound/:id` | One message, parsed. Marks it read |
| `GET` | `/v1/inbound/:id/raw` | The message as an `.eml` file |
| `GET` | `/v1/inbound/:id/attachments/:n` | One attachment |
| `DELETE` | `/v1/inbound/:id` | Delete it |

The SMTP server is [`src/smtp_server.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/smtp_server.rs). Parsing is in [`src/inbound.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/inbound.rs) and the API in [`src/api/inbound.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/api/inbound.rs).
