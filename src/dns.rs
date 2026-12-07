//! DNS: MX lookups for direct delivery, and checking that a domain's records
//! are published the way selfmail told the operator to publish them.

use hickory_resolver::{
    config::{ResolverConfig, ResolverOpts},
    error::ResolveErrorKind,
    proto::op::ResponseCode,
    TokioAsyncResolver,
};
use serde::Serialize;

use crate::settings::Settings;

pub type Resolver = TokioAsyncResolver;

pub fn resolver() -> Resolver {
    TokioAsyncResolver::tokio_from_system_conf().unwrap_or_else(|e| {
        tracing::warn!("no usable system DNS config ({e}); using Cloudflare's resolvers");
        TokioAsyncResolver::tokio(ResolverConfig::cloudflare(), ResolverOpts::default())
    })
}

pub enum MxError {
    /// The domain does not exist, or publishes a null MX: mail can never be
    /// delivered, so retrying is pointless.
    Permanent(String),
    /// DNS trouble. Worth retrying.
    Transient(String),
}

/// Mail exchangers for a domain, best first. With no MX records the domain
/// itself is the exchanger (RFC 5321 §5.1, the "implicit MX").
pub async fn mx_hosts(r: &Resolver, domain: &str) -> Result<Vec<String>, MxError> {
    match r.mx_lookup(format!("{domain}.")).await {
        Ok(lookup) => {
            let mut mx: Vec<(u16, String)> = lookup
                .iter()
                .map(|m| (m.preference(), m.exchange().to_utf8().trim_end_matches('.').to_string()))
                .collect();
            mx.sort();
            // RFC 7505 null MX: "this domain accepts no mail".
            if mx.len() == 1 && mx[0].1.is_empty() {
                return Err(MxError::Permanent(format!("{domain} accepts no mail (null MX)")));
            }
            Ok(mx.into_iter().map(|(_, h)| h).filter(|h| !h.is_empty()).collect())
        }
        Err(e) => match e.kind() {
            ResolveErrorKind::NoRecordsFound { response_code, .. } => {
                if *response_code == ResponseCode::NXDomain {
                    Err(MxError::Permanent(format!("domain {domain} does not exist")))
                } else {
                    Ok(vec![domain.to_string()])
                }
            }
            _ => Err(MxError::Transient(format!("DNS lookup for {domain} failed: {e}"))),
        },
    }
}

pub async fn txt(r: &Resolver, name: &str) -> Vec<String> {
    match r.txt_lookup(format!("{name}.")).await {
        Ok(l) => l
            .iter()
            // A long record arrives as several strings; they are one value.
            .map(|t| t.txt_data().iter().map(|d| String::from_utf8_lossy(d).to_string()).collect::<String>())
            .collect(),
        Err(_) => vec![],
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct Record {
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// Fully qualified.
    pub name: String,
    pub value: String,
    pub priority: Option<u16>,
    pub purpose: &'static str,
    pub required: bool,
    pub ok: bool,
    /// What DNS currently says, when it says something else.
    pub found: Option<String>,
}

pub struct DomainKeys<'a> {
    pub name: &'a str,
    pub selector: &'a str,
    pub public_key: &'a str,
    pub inbound: bool,
}

/// The relay's SPF include, for the relays people actually use. Guessing
/// wrong would be worse than saying "ask your relay", so unknown hosts get a
/// placeholder.
fn relay_spf(host: &str) -> Option<&'static str> {
    let h = host.to_ascii_lowercase();
    let known: &[(&str, &str)] = &[
        ("gmail", "include:_spf.google.com"),
        ("google", "include:_spf.google.com"),
        ("office365", "include:spf.protection.outlook.com"),
        ("outlook", "include:spf.protection.outlook.com"),
        ("sendgrid", "include:sendgrid.net"),
        ("mailgun", "include:mailgun.org"),
        ("amazonaws", "include:amazonses.com"),
        ("brevo", "include:spf.brevo.com"),
        ("sendinblue", "include:spf.brevo.com"),
        ("postmarkapp", "include:spf.mtasv.net"),
        ("messagingengine", "include:spf.messagingengine.com"),
        ("fastmail", "include:spf.messagingengine.com"),
        ("mailjet", "include:spf.mailjet.com"),
        ("smtp2go", "include:spf.smtp2go.com"),
        ("protonmail", "include:_spf.protonmail.ch"),
    ];
    known.iter().find(|(k, _)| h.contains(k)).map(|(_, v)| *v)
}

/// What to publish for a domain, given how this server sends.
pub fn records(d: &DomainKeys, s: &Settings) -> Vec<Record> {
    let spf = if s.direct() {
        if s.hostname == d.name { "v=spf1 a mx ~all".to_string() } else { format!("v=spf1 a:{} mx ~all", s.hostname) }
    } else {
        match relay_spf(&s.smtp_host) {
            Some(inc) => format!("v=spf1 {inc} ~all"),
            None => "v=spf1 include:<your relay's SPF domain> ~all".to_string(),
        }
    };
    let mut out = vec![
        Record {
            kind: "TXT",
            name: format!("{}._domainkey.{}", d.selector, d.name),
            value: crate::dkim::dns_value(d.public_key),
            priority: None,
            purpose: "DKIM — proves messages from this domain were signed by this server",
            required: true,
            ok: false,
            found: None,
        },
        Record {
            kind: "TXT",
            name: d.name.to_string(),
            value: spf,
            priority: None,
            purpose: "SPF — lists who may send as this domain",
            required: true,
            ok: false,
            found: None,
        },
        Record {
            kind: "TXT",
            name: format!("_dmarc.{}", d.name),
            value: format!("v=DMARC1; p=none; rua=mailto:postmaster@{}", d.name),
            priority: None,
            purpose: "DMARC — tells receivers what to do with mail that fails the above. Start at p=none",
            required: false,
            ok: false,
            found: None,
        },
    ];
    if d.inbound {
        out.push(Record {
            kind: "MX",
            name: d.name.to_string(),
            value: s.hostname.clone(),
            priority: Some(10),
            purpose: "MX — routes mail for this domain to this server",
            required: false,
            ok: false,
            found: None,
        });
    }
    out
}

pub struct Check {
    pub spf: bool,
    pub dkim: bool,
    pub dmarc: bool,
    pub mx: bool,
    pub records: Vec<Record>,
}

/// Look every record up and mark which are in place.
pub async fn check(r: &Resolver, d: &DomainKeys<'_>, s: &Settings) -> Check {
    let mut records = records(d, s);
    let squash = |v: &str| v.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    let (mut spf, mut dkim, mut dmarc, mut mx) = (false, false, false, false);
    for rec in records.iter_mut() {
        match (rec.kind, rec.purpose.split(' ').next().unwrap_or("")) {
            ("TXT", "DKIM") => {
                let found = txt(r, &rec.name).await;
                let want = format!("p={}", d.public_key);
                rec.ok = found.iter().any(|v| squash(v).contains(&want));
                rec.found = found.into_iter().next();
                dkim = rec.ok;
            }
            ("TXT", "SPF") => {
                let found: Vec<String> = txt(r, &rec.name).await.into_iter().filter(|v| v.starts_with("v=spf1")).collect();
                rec.ok = !found.is_empty();
                rec.found = found.into_iter().next();
                spf = rec.ok;
            }
            ("TXT", "DMARC") => {
                let found: Vec<String> =
                    txt(r, &rec.name).await.into_iter().filter(|v| v.to_ascii_uppercase().starts_with("V=DMARC1")).collect();
                rec.ok = !found.is_empty();
                rec.found = found.into_iter().next();
                dmarc = rec.ok;
            }
            ("MX", _) => {
                if let Ok(lookup) = r.mx_lookup(format!("{}.", d.name)).await {
                    let hosts: Vec<String> =
                        lookup.iter().map(|m| m.exchange().to_utf8().trim_end_matches('.').to_ascii_lowercase()).collect();
                    rec.ok = hosts.iter().any(|h| *h == s.hostname);
                    rec.found = Some(hosts.join(", ")).filter(|h| !h.is_empty());
                }
                mx = rec.ok;
            }
            _ => {}
        }
        if rec.ok || rec.found.as_deref() == Some(rec.value.as_str()) {
            rec.found = None;
        }
    }
    Check { spf, dkim, dmarc, mx, records }
}

/// The records as a BIND zone snippet — most DNS hosts (Cloudflare included)
/// import this directly, which beats copying four values by hand.
pub fn zone_file(records: &[Record]) -> String {
    let mut out = String::from("; selfmail DNS records\n");
    for r in records {
        let value = match r.kind {
            "TXT" => {
                // TXT strings are limited to 255 bytes; split a long DKIM key.
                let chunks: Vec<String> = r
                    .value
                    .as_bytes()
                    .chunks(250)
                    .map(|c| format!("\"{}\"", String::from_utf8_lossy(c)))
                    .collect();
                chunks.join(" ")
            }
            "MX" => format!("{} {}.", r.priority.unwrap_or(10), r.value),
            _ => r.value.clone(),
        };
        // A placeholder is not a record: comment it out so the import does
        // not publish something broken.
        let comment = if r.value.contains('<') { "; fill in, then uncomment: " } else { "" };
        out.push_str(&format!("{comment}{}.\t3600\tIN\t{}\t{}\n", r.name, r.kind, value));
    }
    out
}
