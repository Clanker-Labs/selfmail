# Relay or direct delivery

selfmail queues, builds and signs every email itself. The last hop, getting it to the recipient's mail server, works one of two ways:

- **Relay** (the default): hand every email to an SMTP server you have an account with, such as your mail provider, Amazon SES, Brevo or Mailgun. It delivers from its own IP addresses.
- **Direct**: selfmail looks up each recipient's MX records and delivers to them over port 25 itself, like any mail server.

Choose in Settings → *Sending* (*Through a relay* or *Directly*), or with `SELFMAIL_DELIVERY=relay|direct`. A value saved in the platform wins over the environment variable, and it takes effect without a restart.

## Which one to use

Use a **relay** unless you know your server meets the conditions for direct delivery. Gmail, Outlook and Yahoo judge mail largely by the reputation of the IP it comes from. Mail from a home connection, or from a fresh VPS IP, is often dropped without a bounce. A relay's IPs already have a reputation.

Use **direct** when all of these are true:

- Outbound port 25 is open. Most home ISPs and many cloud providers block it. Test it with `nc -vz gmail-smtp-in.l.google.com 25`.
- The IP is static and not on a blocklist.
- Its reverse DNS (PTR record) is selfmail's hostname, and that hostname resolves back to the IP. You set the PTR with your hosting provider.
- SPF and DKIM are published and verified for each domain you send from. See [Domains and DNS](domains.md).

Then set a rate limit and keep volume low at first. A new IP that sends thousands of emails in its first hour looks like a spammer.

| | Relay | Direct |
| --- | --- | --- |
| Needs | An SMTP account | Port 25, a clean static IP, PTR record |
| Deliverability | The relay's reputation | Yours, built up over time |
| Final status | `sent` (the relay has it) | `delivered` (the recipient's server has it) |
| Bounces | Reported by the relay, usually by email to the sender | Reported per recipient as `email.bounced` events |
| Hard-bounce suppression | No | Yes |
| Cost | Whatever the relay charges | Nothing |

## Relay mode

### Settings

| Setting | Env var | Default |
| --- | --- | --- |
| SMTP host | `SMTP_HOST` | none |
| SMTP port | `SMTP_PORT` | `587` |
| Username | `SMTP_USERNAME` | none |
| Password | `SMTP_PASSWORD` | none |
| Accept an untrusted certificate | `SMTP_INSECURE=true` | off |

Without a host, nothing can be sent in relay mode. Emails are still accepted, then fail with a message saying no relay is set.

### TLS

- Port **465**: TLS from the first byte (implicit TLS).
- Any other port: selfmail requires STARTTLS. If the relay doesn't offer it, the send fails rather than sending your password in clear.

*Accept an untrusted certificate* skips certificate and hostname checks. It's meant for a relay on your own network that has a self-signed certificate or is reached by IP. Don't turn it on for a relay on the internet.

### Test the connection

The wizard and Settings page have a *Test connection* button. It connects and logs in, and sends nothing. From the API:

```bash
curl -X POST http://127.0.0.1:8110/v1/settings/test-relay -H "X-API-Key: smk_..."
```

```json
{ "detail": "connected to smtp-relay.brevo.com:587", "ok": true }
```

To test settings before saving them, send them in the body. Anything left out uses the saved value, and an empty password keeps the saved one:

```bash
curl -X POST http://127.0.0.1:8110/v1/settings/test-relay \
  -H "X-API-Key: smk_..." \
  -H "Content-Type: application/json" \
  -d '{"smtp_host": "smtp.example.net", "smtp_port": 465, "smtp_username": "me", "smtp_password": "..."}'
```

### What happens to each email

selfmail sends the email to the relay in one SMTP transaction with all its recipients. Connections are pooled and reused, and the pool is rebuilt when you change the relay settings.

| Relay answers | Email becomes | Event |
| --- | --- | --- |
| Accepted | `sent` | `email.sent` |
| 4xx, timeout, connection refused | `deferred`, retried later | `email.deferred` |
| 5xx | `failed` | `email.failed` |

`sent` means the relay took it. Whether it then reached the inbox is between the relay and the recipient. If the recipient's server refuses it later, the relay usually sends a bounce email to the sender address, and most relays also report it in their own dashboard or webhooks.

A relay refusing the email isn't treated as a bounce, and nobody is added to the suppression list. The relay said no to selfmail, not the recipient's server.

## Direct mode

### How it delivers

1. Recipients are grouped by domain.
2. For each domain, selfmail looks up the MX records and tries them in priority order. If there are none, it tries the domain itself, as the SMTP standard says.
3. It connects on port 25, says `EHLO <hostname>` and uses STARTTLS when the server offers it.
4. It sends one transaction per recipient on the same connection, so one unknown mailbox doesn't fail the others.

TLS is opportunistic and certificates aren't checked. That's normal between mail servers: MX certificates often don't match their names, and refusing them would mean sending in clear instead.

### Outcomes

| What happened | Recipient is | Notes |
| --- | --- | --- |
| Server accepted | Accepted | |
| Server answered 5xx | Rejected | An `email.bounced` event |
| Server answered 4xx | Deferred | Greylisting, full mailbox. The next MX isn't tried; it would likely say the same |
| Couldn't connect | Tried at the next MX | Deferred if none answer |
| Domain doesn't exist, or has a null MX | Rejected | Retrying can't help |
| DNS lookup failed | Deferred | |

When every recipient has an answer, the email becomes:

- `delivered` if at least one recipient accepted it,
- `bounced` if every recipient was rejected.

The `detail` field lists who refused it and why. If some recipients are deferred, only those are retried; the ones already accepted don't get a second copy.

### Hard bounces

A rejection that means the address can never work adds the recipient to the suppression list with the reason `bounced`. selfmail won't send to it again until you remove it. It counts as hard when the server's reply contains any of:

- the status codes `5.1.0`, `5.1.1`, `5.1.2` or `5.1.10`,
- `does not exist`, `user unknown`, `unknown user`, `no such user`, `mailbox not found`, `mailbox unavailable`, `recipient address rejected` or `accepts no mail`.

Other 5xx replies, like a spam or policy refusal, are reported as bounces with `"hard": false` but don't suppress anyone. A server refusing you once because of your reputation says nothing about the address.

### Hostname

selfmail's hostname (Settings → *Hostname*, or `SELFMAIL_HOSTNAME`) is used for:

- the `EHLO` greeting when delivering,
- the right-hand side of every `Message-ID`,
- the target of your domains' MX records, and the SPF suggestion in direct mode.

If you don't set it, it's the domain of the default sender address. Set it to a real name, like `mail.example.com`, with an A record pointing at the server and a matching PTR record.

### Testing locally

Two variables let you try direct mode without port 25 or real DNS:

| Env var | Does |
| --- | --- |
| `SELFMAIL_DIRECT_PORT` | Deliver to this port instead of 25 |
| `SELFMAIL_DIRECT_MX` | Skip the MX lookup and deliver everything to this host |

Point both at another selfmail's inbound port, or at a tool like Mailpit, to watch the whole path work.

## Retries

Both modes use the same queue. A deferred email is tried again after a growing wait: 1 minute, 5 minutes, 15 minutes, 30 minutes, then 1, 2, 4, 8 and 12 hours. That's 10 attempts over about 28 hours. After the last one, it becomes `failed`, or `delivered` if some recipients already accepted it.

You can make a deferred email retry now from the Emails page, or with `POST /v1/emails/:id/retry`. See [Sending email](sending.md).

## Rate limit

Settings → *Max emails per minute*, or `SELFMAIL_SEND_RATE`. `0` means no limit. The queue counts sends over a sliding 60-second window and waits when it reaches the limit. It applies to everything, including broadcasts, and works with up to 8 emails at a time.

The code is in [`src/delivery/`](https://github.com/Clanker-Labs/selfmail/tree/master/src/delivery): [`mod.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/delivery/mod.rs) is the queue worker, [`relay.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/delivery/relay.rs) and [`direct.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/delivery/direct.rs) are the two modes.
