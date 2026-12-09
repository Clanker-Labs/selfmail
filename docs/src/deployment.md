# Deployment

A checklist for running selfmail for real, then the details.

1. Keep port 8110 private.
2. Put port 8111 behind HTTPS and set the public URL.
3. If you receive mail: forward port 25 to 2525, add a TLS certificate, publish MX records.
4. If you deliver directly: check port 25 outbound, set reverse DNS, set a rate limit.
5. Back up the database.

## The public port behind a reverse proxy

Port 8111 serves only tracking pixels, click redirects and unsubscribe pages. It has to be reachable from the internet because those links are inside your emails. Serve it over HTTPS on its own hostname, then set that URL as the **Public URL** in Settings (or `SELFMAIL_PUBLIC_URL`).

Caddy:

```
mail.example.com {
    reverse_proxy 127.0.0.1:8111
}
```

nginx:

```
server {
    listen 443 ssl;
    server_name mail.example.com;
    # ssl_certificate / ssl_certificate_key …

    location / {
        proxy_pass http://127.0.0.1:8111;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    }
}
```

Don't proxy port 8110 the same way. If you need the platform from outside your network, use a VPN or an SSH tunnel:

```bash
ssh -L 8110:127.0.0.1:8110 you@your-server
```

## Receiving mail

1. Publish port 25 to selfmail's 2525. In `docker-compose.yml`, change `"127.0.0.1:2525:2525"` to `"25:2525"`.
2. Point your domain's MX record at selfmail's hostname (the Domains page lists the exact record).
3. Give selfmail a certificate so senders can use STARTTLS. Mount it and set the two paths:

```yaml
    environment:
      SELFMAIL_TLS_CERT: /tls/fullchain.pem
      SELFMAIL_TLS_KEY: /tls/privkey.pem
    volumes:
      - ./tls:/tls:ro
```

The certificate is reloaded when the file changes, so renewing it (for example with certbot or your proxy's ACME client) needs no restart.

selfmail only accepts mail for domains you added with receiving turned on. It does no spam filtering, so if your address is public, expect spam. See [Receiving email](receiving.md).

## Direct delivery

Only switch to direct delivery when all of these are true:

- Outbound port 25 is open. Test it: `nc -vz gmail-smtp-in.l.google.com 25`.
- The server's IP is static and not on a blocklist.
- Its reverse DNS (PTR) is selfmail's hostname. You set this with your hosting provider, not in your domain's DNS.
- SPF and DKIM are published and verified on the Domains page.

Then set a rate limit (Settings → *Max emails per minute*, or `SELFMAIL_SEND_RATE`). A new IP that sends thousands of emails at once looks like a spammer. See [Relay or direct delivery](delivery.md).

## Backups

Everything is in one SQLite database: `/data/selfmail.db` in the container, on the `selfmail-data` volume. It runs in WAL mode, so copy it while selfmail is stopped, and copy the `-wal` and `-shm` files with it:

```bash
docker compose stop selfmail
docker run --rm -v selfmail_selfmail-data:/data -v "$PWD":/backup debian:bookworm-slim \
  sh -c 'cp /data/selfmail.db* /backup/'
docker compose start selfmail
```

Queued mail waits while it's stopped and goes out when it starts again. If you'd rather not stop it, `sqlite3 selfmail.db ".backup backup.db"` makes a consistent copy of a live database.

The DKIM private keys are in the database, so keep backups somewhere safe.

## Upgrades

```bash
cd ~/apps/selfmail
git pull
docker compose up -d --build
```

Database migrations run automatically at start. Read [Upgrading from 0.1](upgrading.md) if you're coming from the relay-only version.

## Health checks

`GET /health` on port 8110 returns `{"status": "ok", …}` with the version and whether sending is configured. The Docker image uses it for its `HEALTHCHECK`. Port 8111 also answers `/health` with `ok`, which is handy for your proxy.

## Resource use

selfmail is a single process and the database is its only state. The queue works on up to 8 emails at once. A small VPS is enough for most setups; how fast a large broadcast goes out depends on your relay's limits and your rate limit more than on selfmail.
