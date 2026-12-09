# Configuration

selfmail has two kinds of configuration:

- **Startup settings** come from environment variables and are read once, when the process starts: ports, the database, TLS files. Changing them needs a restart.
- **Runtime settings** are what you tune while it runs: the relay, delivery mode, hostname, public URL, rate limit. You can set them in the platform's Settings page (or `PUT /v1/settings`) and they apply immediately. Each one also has an environment variable that acts as its default.

With Docker Compose, put variables in the `.env` file next to `docker-compose.yml`. The compose file passes the ones below to the container.

## Startup settings

| Variable | Default | What it does |
| --- | --- | --- |
| `SELFMAIL_PORT` | `8110` | API and platform. Can't be turned off |
| `SELFMAIL_PUBLIC_PORT` | `8111` | Tracking pixels, click redirects and unsubscribe pages. `off` or `0` disables it |
| `SELFMAIL_SMTP_PORT` | `2525` | Inbound SMTP. `off` or `0` disables receiving |
| `SELFMAIL_DATABASE_URL` | `sqlite:///data/selfmail.db?mode=rwc` | Where the SQLite file lives. Its folder is created if needed |
| `SELFMAIL_BOOTSTRAP_API_KEY` | none | An API key registered at startup, so the install is usable before anyone opens the platform |
| `SELFMAIL_TLS_CERT` | none | PEM certificate chain for STARTTLS on inbound SMTP |
| `SELFMAIL_TLS_KEY` | none | Its private key. STARTTLS is offered only when both are set |
| `SELFMAIL_MAX_MESSAGE_MB` | `25` | Largest message inbound SMTP accepts |
| `SELFMAIL_DIRECT_PORT` | `25` | Port used to reach recipients' mail servers in direct mode. Only change it for testing |
| `SELFMAIL_DIRECT_MX` | none | Send all direct-mode mail to this host instead of looking up MX records. For testing, or to pin a smarthost |
| `RUST_LOG` | `selfmail=info,tower_http=warn` | Log filter. The compose file sets `selfmail=info` |

Every listener binds to `0.0.0.0` inside the container. The compose file publishes them on `127.0.0.1` only; see [Deployment](deployment.md) for opening them up.

A port or a number that can't be read stops selfmail at startup with a message naming the variable.

### The bootstrap key

`SELFMAIL_BOOTSTRAP_API_KEY` is registered under the name `bootstrap` the first time selfmail starts with it. After that:

- restarting with the same value does nothing;
- revoking it in the platform sticks: it isn't recreated on the next start, and a warning is logged until you remove it from the environment;
- changing the value adds a second key; the old one keeps working until you revoke it.

The install script generates one and writes it to `.env`.

## Runtime settings

Each setting is resolved in this order:

1. a value saved from the platform or `PUT /v1/settings`;
2. otherwise the environment variable;
3. otherwise the default.

So an install configured only through `.env` keeps working, and anything you save in the platform overrides `.env` from then on. Once a setting has been saved, changing its environment variable has no effect. Saved settings live in the database, in the `settings` table.

| Setting | Variable | Default | What it does |
| --- | --- | --- | --- |
| `delivery_mode` | `SELFMAIL_DELIVERY` | `relay` | `relay` hands mail to an SMTP server; `direct` delivers to each recipient's mail server. See [Relay or direct delivery](delivery.md) |
| `smtp_host` | `SMTP_HOST` | empty | The relay. In relay mode, without one, emails fail with a clear reason |
| `smtp_port` | `SMTP_PORT` | `587` | 465 means TLS from the first byte; any other port must offer STARTTLS |
| `smtp_username` | `SMTP_USERNAME` | empty | Leave empty for a relay that doesn't need a login |
| `smtp_password` | `SMTP_PASSWORD` | empty | Never returned by the API, only whether it's set |
| `smtp_insecure` | `SMTP_INSECURE` | `false` | Accept the relay's certificate even if it's invalid or for another name. Only for a relay on your own network. The variable must be exactly `true` |
| `default_from` | `SMTP_FROM` | `selfmail <noreply@localhost>` | The sender when a request doesn't give one |
| `hostname` | `SELFMAIL_HOSTNAME` | the domain of `SMTP_FROM`, or `localhost` | This server's name: used in `HELO`, in Message-IDs, and as the target of your domains' MX records |
| `public_url` | `SELFMAIL_PUBLIC_URL` | empty | How recipients reach the public port, e.g. `https://links.example.com`. Tracking and unsubscribe links are built from it; without it they're left out, and broadcasts can't be sent |
| `send_rate_per_minute` | `SELFMAIL_SEND_RATE` | `0` | Most emails sent per minute, over a sliding window. `0` means no limit |
| `setup_complete` | none | `false` | The platform shows its setup wizard until this is `true` |

Some details:

- `hostname` is lowercased and a trailing dot is removed. `public_url` loses any trailing `/`.
- When saved through the API, `delivery_mode` must be `relay` or `direct`, `public_url` must be an http(s) URL and `default_from` must be an address. Values from environment variables aren't checked the same way: an unknown `SELFMAIL_DELIVERY` acts like `relay`.
- `SMTP_PORT` and `SELFMAIL_SEND_RATE` fall back to their defaults if they aren't numbers, without an error. Check the Settings page if a value doesn't seem to apply.
- A relay is reconnected when any relay setting changes. Otherwise the connection pool is reused between sends.

`GET /health` and `GET /v1/settings` show the values in effect.

## TLS for inbound SMTP

Set `SELFMAIL_TLS_CERT` and `SELFMAIL_TLS_KEY` to PEM files and selfmail offers STARTTLS to servers that deliver to it. Without them, mail is still accepted, unencrypted.

The files are read when a client asks for STARTTLS, and read again whenever either file's modification time changes. A renewed certificate is picked up without a restart, so you can point these at the files your reverse proxy or certbot already renews. In Docker, mount them read-only:

```yaml
    environment:
      SELFMAIL_TLS_CERT: /tls/fullchain.pem
      SELFMAIL_TLS_KEY: /tls/privkey.pem
    volumes:
      - ./tls:/tls:ro
```

The certificate should be for the server's `hostname`, the name your MX records point to.

Outgoing connections have their own TLS rules: the relay must offer TLS (implicit on 465, STARTTLS elsewhere), while direct delivery uses TLS whenever the receiving server offers it, without checking its certificate, as mail servers do between each other.

## Logs

selfmail logs to stdout. `RUST_LOG` takes the usual `tracing` filter syntax:

```bash
RUST_LOG=selfmail=debug                    # more detail, such as why an inbound SMTP session ended
RUST_LOG=selfmail=info,tower_http=debug    # also log every HTTP request
```

With Docker, read them with `docker compose logs -f selfmail`.

## Example `.env`

```bash
SELFMAIL_BOOTSTRAP_API_KEY=smk_...

# Relay. All of these can be set in the platform instead.
SMTP_HOST=smtp-relay.brevo.com
SMTP_PORT=587
SMTP_USERNAME=you@example.com
SMTP_PASSWORD=...
SMTP_FROM=Example <hello@example.com>

SELFMAIL_HOSTNAME=mail.example.com
SELFMAIL_PUBLIC_URL=https://links.example.com
```
