# The platform

The platform is selfmail's control panel. It's served at `/` on the private port (8110), compiled into the binary, and talks to the same [API](api.md) your apps use. There's nothing separate to deploy.

## Signing in

The platform asks for an API key and keeps it in your browser's local storage. It never stores secrets on the server side; every action it takes is an API call with your key.

- On a fresh install with no key, it offers to create the admin key. It's shown once.
- If you set `SELFMAIL_BOOTSTRAP_API_KEY`, sign in with that.
- Sign out from Settings. If the key is revoked, the platform sends you back to the sign-in screen.

Give each app its own key from the **API keys** page, so you can revoke one without touching the others.

## Setup wizard

On first sign-in the wizard walks through delivery, the public URL, your domain and a real test email.

![The setup wizard](../assets/img/wizard.jpg)

The relay step has a *Test connection* button that connects and logs in to the relay without sending anything. The test email in step 4 goes through the normal queue, so a success there means the whole path works.

You can run the wizard again from **Settings**.

## Pages

| Page | What you do there |
| --- | --- |
| Overview | Delivered and failed counts for 30 days, a 14-day chart, the queue, unread inbound mail and a setup checklist |
| Emails | Search and filter everything sent, open an email to see its timeline, cancel or retry it, send one by hand |
| Inbox | Read mail received for your domains, download attachments or the raw `.eml`, reply |
| Audiences | Create lists, add contacts, import and export CSV, filter by tag |
| Broadcasts | Write a broadcast with a live preview, send a test, send now or schedule it, then follow its stats |
| Templates | Edit templates with a live preview and copy a ready-made API call |
| Domains | Add domains, copy DNS records, download a zone file, check DNS |
| Webhooks | Add endpoints, send a test event, see recent deliveries, pause or delete |
| Suppressions | See who selfmail won't send to and why, add or remove addresses |
| API keys | Create and revoke keys, see when each was last used |
| Settings | Delivery, relay, hostname, rate limit, public URL. Saved here, they override environment variables without a restart |

![A broadcast being written, with a live preview](../assets/img/broadcast-editor.jpg)

![An email in the inbox](../assets/img/inbox.jpg)

## Safety

Received mail is written by strangers, so the platform treats it as hostile:

- Every value shown is escaped.
- HTML mail renders in a sandboxed frame with scripts off and its own content security policy.
- Remote images are blocked until you tick *Load remote images*, because loading them tells the sender you opened the email.

The platform itself is served with a strict content security policy (scripts only from selfmail itself), `X-Frame-Options: DENY`, `nosniff` and `no-referrer`.

Keep port 8110 off the internet anyway. It's the admin side of your mail server.

## Changing it

The platform is three files in [`platform/`](https://github.com/Clanker-Labs/selfmail/tree/master/platform): `index.html`, `style.css` and `app.js`. They're plain HTML, CSS and JavaScript with no framework and no build step, embedded into the binary at compile time by [`src/platform.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/platform.rs). Edit them and run `cargo build`.
