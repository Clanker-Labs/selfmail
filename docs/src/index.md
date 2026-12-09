# Introduction

selfmail is a self-hosted mail server with an HTTP API. It sends transactional email for your apps, receives mail for your domains, and runs newsletters. It's one Rust binary with a SQLite file and a web control panel built in.

If you've used Resend, Postmark or Mailchimp, most of it will feel familiar. The difference is that it runs on your hardware and your data stays there.

## What you get

**Sending**

- A JSON API for to/cc/bcc, HTML and text, attachments, tags and custom headers
- A persistent queue: mail survives restarts and temporary failures retry for about a day
- Scheduled sends, batch sends (100 per call) and idempotency keys
- Templates stored on the server, with variables and fallbacks

**Being a mail server**

- Per-domain DKIM signing, with the DNS records to publish and a check that shows which are live
- Inbound SMTP for your own domains, readable in the platform and pushed to your app as a webhook
- Optional direct delivery to each recipient's mail server, with hard-bounce suppression

**Marketing**

- Audiences of contacts with tags and custom fields, CSV import and export
- Broadcasts: one personalised email to a whole audience or a tag inside it
- Open and click tracking, one-click unsubscribe and a suppression list

**Around it**

- Signed webhooks for every event, in the [Standard Webhooks](https://www.standardwebhooks.com) format
- A control panel with a setup wizard, so you don't have to edit config files

![The selfmail platform overview](../assets/img/overview.jpg)

## How it's put together

selfmail opens three ports and keeps them apart:

| Port | What | Who should reach it |
| --- | --- | --- |
| 8110 | API and platform | Your network only |
| 8111 | Tracking pixels, click redirects, unsubscribe pages | The internet (these links are in your emails) |
| 2525 | Inbound SMTP | The internet, if you receive mail |

Outgoing mail goes through a queue. By default the last hop is an SMTP relay (your mail provider, SES, Brevo…), because mail sent straight from a home connection is usually dropped without a bounce. You can switch to direct delivery on a server that's set up for it. See [Relay or direct delivery](delivery.md).

## Where to start

1. [Install](install.md) selfmail with Docker. It takes a few minutes.
2. Follow the [Quickstart](quickstart.md) to send your first email from code.
3. Add your domain in [Domains and DNS](domains.md) so receivers trust your mail.

The [API reference](api.md) lists every endpoint. [How it works](architecture.md) explains the internals and points to the code.
