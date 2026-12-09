# Install

selfmail ships as a Docker image built from this repository. You can also build the binary yourself.

## With the install script

On a machine with Docker and the Compose plugin:

```bash
curl -fsSL https://raw.githubusercontent.com/Clanker-Labs/selfmail/master/install.sh | bash
```

The script:

1. clones the repository into `~/apps/selfmail` (or updates it if it's already there),
2. writes a `.env` with a generated bootstrap API key and prints the key,
3. builds the image and starts it with `docker compose up -d --build`.

It's safe to run again: an existing `.env` is kept. Set `SELFMAIL_DIR` to install somewhere else.

## With Docker Compose by hand

```bash
git clone https://github.com/Clanker-Labs/selfmail.git
cd selfmail
docker network create ecosystem 2>/dev/null || true
docker compose up -d --build
```

The compose file joins an external network called `ecosystem` so other containers can reach selfmail as `selfmail:8110`. Create it once as above, or remove the `ecosystem` lines from `docker-compose.yml` if you don't need it.

Put a bootstrap key in `.env` so you can sign in right away:

```bash
echo "SELFMAIL_BOOTSTRAP_API_KEY=smk_$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')" >> .env
```

If you skip this, the platform lets you create the first key in the browser instead.

Data lives in the `selfmail-data` volume, in `/data/selfmail.db`.

## From source

You need a recent stable Rust toolchain.

```bash
git clone https://github.com/Clanker-Labs/selfmail.git
cd selfmail
cargo build --release
SELFMAIL_DATABASE_URL="sqlite://selfmail.db" ./target/release/selfmail
```

The default database path is `/data/selfmail.db`, which suits the container. Outside Docker, point `SELFMAIL_DATABASE_URL` somewhere writable. The file is created on first run and migrations run at every start.

## First run

Open [http://127.0.0.1:8110](http://127.0.0.1:8110).

- If you set a bootstrap key, paste it to sign in.
- If no key exists yet, the platform offers to create the admin key. It's shown once, so copy it.

Then the setup wizard asks five things:

1. **Sending**: through a relay (recommended) or directly. For a relay, enter its host, port and login, and use *Test connection*.
2. **Public links**: the URL where port 8111 is reachable. Broadcasts need it for unsubscribe links.
3. **Domain**: add the domain you send from. You get its DNS records, with copy buttons and a zone file.
4. **Test**: send a real email through the queue and watch the result.
5. **Done**: a curl snippet to send from your app.

Everything here can be changed later under Settings, and you can run the wizard again from there.

## Open the right ports

All three ports are bound to `127.0.0.1` in the compose file. Open them on purpose:

| Port | Open it when | How |
| --- | --- | --- |
| 8110 | Never to the internet | Reach it over your LAN, a VPN or an SSH tunnel |
| 8111 | You send broadcasts or track opens/clicks | Put it behind your reverse proxy with HTTPS, see [Deployment](deployment.md) |
| 2525 | You receive mail | Publish it as `25:2525` and point your MX records at the server |

## Next

- [Quickstart](quickstart.md): send from code.
- [Domains and DNS](domains.md): get DKIM and SPF right before sending for real.
- [Configuration](configuration.md): every setting.
