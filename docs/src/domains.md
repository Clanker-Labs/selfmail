# Domains and DNS

Add each domain you send from. selfmail makes a DKIM key for it, tells you which DNS records to publish and checks whether they're live. Without these records, Gmail and Outlook put your mail in spam or refuse it.

Adding a domain also lets selfmail receive mail for it. See [Receiving email](receiving.md).

![The Domains page with each record and its status](../assets/img/domains.jpg)

## Add a domain

In the platform, open **Domains** and click *Add domain*. Or use the API:

```bash
curl -X POST http://127.0.0.1:8110/v1/domains \
  -H "X-API-Key: smk_..." \
  -H "Content-Type: application/json" \
  -d '{"name": "example.com"}'
```

selfmail generates the key, runs a first DNS check and returns `201` with the records:

```json
{
  "checks": { "dkim": false, "dmarc": false, "mx": false, "spf": false },
  "created_at": "2026-12-09 10:00:00",
  "dkim_selector": "selfmail",
  "id": 1,
  "inbound": true,
  "last_checked_at": "2026-12-09 10:00:00",
  "name": "example.com",
  "records": [
    {
      "found": null,
      "name": "selfmail._domainkey.example.com",
      "ok": false,
      "priority": null,
      "purpose": "DKIM — proves messages from this domain were signed by this server",
      "required": true,
      "type": "TXT",
      "value": "v=DKIM1; k=rsa; p=MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA..."
    }
  ],
  "status": "pending",
  "verified_at": null
}
```

The example shows only the first record; the real response lists all of them. If the first DNS check takes longer than 20 seconds, you still get `201`, with every record marked as not found. Run the check again later.

| Field | Meaning |
| --- | --- |
| `name` | Trimmed, lowercased, trailing dot removed. Must be a valid hostname with at least two labels |
| `inbound` | Whether selfmail accepts mail for this domain. Defaults to `true` |
| `status` | `verified` once SPF and DKIM are found, otherwise `pending` |
| `checks` | The result of the last check for each record type |
| `records` | What to publish. `found` shows what DNS returned when it doesn't match |
| `verified_at` | When it first verified. Cleared if a later check fails |

Adding a domain that already exists returns `409`.

## The records

All records go in your domain's DNS. Names are fully qualified.

| Type | Name | Value | Required |
| --- | --- | --- | --- |
| TXT | `selfmail._domainkey.example.com` | `v=DKIM1; k=rsa; p=<public key>` | Yes |
| TXT | `example.com` | Your SPF record (see below) | Yes |
| TXT | `_dmarc.example.com` | `v=DMARC1; p=none; rua=mailto:postmaster@example.com` | No, but recommended |
| MX | `example.com` | Priority `10`, selfmail's hostname | Only if you receive mail |

### DKIM

selfmail signs outgoing mail with an RSA-2048 key under the selector `selfmail`. Receivers fetch the public key from `selfmail._domainkey.<domain>` and check the signature. This is what proves the mail really came from you.

The key is long. Some DNS providers want it split into several quoted strings of up to 255 characters; the [zone file](#zone-file) does this for you.

### SPF

SPF lists the servers allowed to send as your domain. What selfmail suggests depends on how it delivers:

- **Relay mode** with a relay it recognises: `v=spf1 include:<relay> ~all`.
- **Relay mode** with a relay it doesn't recognise: `v=spf1 include:<your relay's SPF domain> ~all`. Get the include from your relay's documentation.
- **Direct mode**: `v=spf1 a:<hostname> mx ~all`, or `v=spf1 a mx ~all` if the hostname is the domain itself.

Relays selfmail recognises from the SMTP host name:

| SMTP host contains | Include |
| --- | --- |
| `gmail`, `google` | `include:_spf.google.com` |
| `office365`, `outlook` | `include:spf.protection.outlook.com` |
| `sendgrid` | `include:sendgrid.net` |
| `mailgun` | `include:mailgun.org` |
| `amazonaws` (SES) | `include:amazonses.com` |
| `brevo`, `sendinblue` | `include:spf.brevo.com` |
| `postmarkapp` | `include:spf.mtasv.net` |
| `messagingengine`, `fastmail` | `include:spf.messagingengine.com` |
| `mailjet` | `include:spf.mailjet.com` |
| `smtp2go` | `include:spf.smtp2go.com` |
| `protonmail` | `include:_spf.protonmail.ch` |

A domain can only have one SPF record. If you already have one, add the include to it rather than publishing a second.

### DMARC

DMARC tells receivers what to do with mail that fails SPF and DKIM, and where to send reports. Start with `p=none`, which only collects reports. Move to `p=quarantine` or `p=reject` once you're sure everything you send passes.

### MX

The MX record sends mail for your domain to selfmail. It points at selfmail's hostname (Settings → *Hostname*, or `SELFMAIL_HOSTNAME`), so set that first, and give the hostname an A record pointing at your server. selfmail only lists the MX record when receiving is on for the domain.

Publishing it moves all mail for the domain to selfmail. Don't publish it on a domain whose mail is handled somewhere else, like Google Workspace.

## Check DNS

DNS changes can take from a few minutes to a few hours to show up. Run the check again from the Domains page, or:

```bash
curl -X POST http://127.0.0.1:8110/v1/domains/1/verify -H "X-API-Key: smk_..."
```

It returns the same view as above, with fresh results, or `504` if the lookups take longer than 20 seconds. `GET /v1/domains/1` returns the results of the last check without looking anything up.

What each check looks for:

| Record | Passes when |
| --- | --- |
| DKIM | A TXT record at the selector name contains `p=<this domain's key>` (whitespace ignored) |
| SPF | The domain has a TXT record starting with `v=spf1` |
| DMARC | `_dmarc.<domain>` has a TXT record starting with `v=DMARC1` |
| MX | One of the domain's MX hosts is selfmail's hostname |

The SPF check only looks for an SPF record, not at what it says. If you already had one, make sure it includes your relay or your server.

A domain is **verified** when SPF and DKIM both pass. DMARC and MX don't count towards it.

## Zone file

Most DNS hosts, Cloudflare included, can import a BIND zone file. Download one from the Domains page, or:

```bash
curl http://127.0.0.1:8110/v1/domains/1/zone -H "X-API-Key: smk_..." -o example.com.zone
```

```text
; selfmail DNS records
selfmail._domainkey.example.com.	3600	IN	TXT	"v=DKIM1; k=rsa; p=MIIBIjANBg..." "...IDAQAB"
example.com.	3600	IN	TXT	"v=spf1 include:spf.brevo.com ~all"
_dmarc.example.com.	3600	IN	TXT	"v=DMARC1; p=none; rua=mailto:postmaster@example.com"
example.com.	3600	IN	MX	10 mail.example.com.
```

Long TXT values are split into strings of 250 characters. If the SPF value still has a placeholder in it, that line is commented out so the import doesn't publish a broken record.

## DKIM signing

Every email whose `From` domain exactly matches a domain on this page is signed with that domain's key. That's true whether or not the domain is verified yet. A signature that can't be checked because the record isn't published yet is treated the same as no signature, so signing early does no harm.

A few things to know:

- Matching is exact. Mail from `news.example.com` isn't signed with the key for `example.com`. Add the subdomain as its own domain.
- Signing uses relaxed/relaxed canonicalisation, which survives the small changes relays make to whitespace and line folding.
- The signed headers are `From`, `To`, `Cc`, `Subject`, `Date`, `Message-ID`, `Reply-To`, `MIME-Version`, `Content-Type`, `List-Unsubscribe` and `List-Unsubscribe-Post`, when present.
- If you use a relay that signs with its own key as well, that's fine. Receivers check each signature.

The private keys are stored in the database. Back it up, and keep the backup safe (see [Deployment](deployment.md#backups)).

## Turn receiving off or on

```bash
curl -X PATCH http://127.0.0.1:8110/v1/domains/1 \
  -H "X-API-Key: smk_..." \
  -H "Content-Type: application/json" \
  -d '{"inbound": false}'
```

Returns `204`. With receiving off, selfmail refuses mail for the domain and stops listing the MX record. Sending and signing are not affected.

## Delete a domain

```bash
curl -X DELETE http://127.0.0.1:8110/v1/domains/1 -H "X-API-Key: smk_..."
```

Returns `204`. The DKIM key is deleted with it, and mail from the domain goes out unsigned from then on. If you add the domain again, it gets a new key and you have to publish a new DKIM record.

## Endpoints

| Method | Path | Does |
| --- | --- | --- |
| `GET` | `/v1/domains` | List domains with their last check results |
| `POST` | `/v1/domains` | Add a domain. Body: `name`, optional `inbound` |
| `GET` | `/v1/domains/:id` | One domain, last check results |
| `PATCH` | `/v1/domains/:id` | Body: `{"inbound": bool}` |
| `DELETE` | `/v1/domains/:id` | Remove the domain and its key |
| `POST` | `/v1/domains/:id/verify` | Check DNS now |
| `GET` | `/v1/domains/:id/zone` | The records as a zone file |

The code is in [`src/api/domains.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/api/domains.rs), [`src/dns.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/dns.rs) and [`src/dkim.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/dkim.rs).
