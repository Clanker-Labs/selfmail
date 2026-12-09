//! Static configuration, read once from the environment at startup.
//!
//! Only what cannot change while the process runs lives here: ports, paths,
//! the database. Everything an operator tunes (relay, hostname, delivery mode,
//! public URL) is a runtime setting — see `settings.rs` — so it can be set from
//! the platform without a restart. The env vars for those still work and act as
//! the defaults.

use anyhow::{Context, Result};

#[derive(Clone, Debug)]
pub struct Config {
    /// The private surface: API + platform. Never expose it publicly.
    pub bind: String,
    /// The public surface: open/click tracking and unsubscribe pages. These
    /// links are in emails, so recipients must be able to reach them. Holds
    /// nothing else. `None` disables it.
    pub public_bind: Option<String>,
    /// Inbound SMTP. `None` disables receiving.
    pub smtp_bind: Option<String>,
    pub database_url: String,
    /// PEM certificate + key for STARTTLS on the inbound listener.
    pub tls_cert: Option<String>,
    pub tls_key: Option<String>,
    /// Port used when delivering directly to a recipient's MX. Always 25 in
    /// production; overridable so the whole loop can be tested locally.
    pub direct_port: u16,
    /// Skip the MX lookup and hand every direct delivery to this host. For
    /// testing the whole loop locally, or pinning a known exchanger.
    pub direct_mx: Option<String>,
    /// Largest message accepted by the inbound listener.
    pub max_message_bytes: usize,
    /// Registered on first run so the service is usable before the platform is
    /// opened.
    pub bootstrap_api_key: Option<String>,
}

pub fn env_opt(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

fn port_bind(var: &str, default: Option<&str>) -> Result<Option<String>> {
    let raw = match env_opt(var) {
        Some(v) => v,
        None => match default {
            Some(d) => d.to_string(),
            None => return Ok(None),
        },
    };
    if raw == "0" || raw.eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    let port: u16 = raw.parse().with_context(|| format!("{var} must be a port number or \"off\""))?;
    Ok(Some(format!("0.0.0.0:{port}")))
}

impl Config {
    pub fn from_env() -> Result<Self> {
        Ok(Self {
            bind: port_bind("SELFMAIL_PORT", Some("8110"))?.context("SELFMAIL_PORT cannot be off")?,
            public_bind: port_bind("SELFMAIL_PUBLIC_PORT", Some("8111"))?,
            smtp_bind: port_bind("SELFMAIL_SMTP_PORT", Some("2525"))?,
            database_url: env_opt("SELFMAIL_DATABASE_URL")
                .unwrap_or_else(|| "sqlite:///data/selfmail.db?mode=rwc".into()),
            tls_cert: env_opt("SELFMAIL_TLS_CERT"),
            tls_key: env_opt("SELFMAIL_TLS_KEY"),
            direct_port: env_opt("SELFMAIL_DIRECT_PORT")
                .map(|v| v.parse())
                .transpose()
                .context("SELFMAIL_DIRECT_PORT must be a number")?
                .unwrap_or(25),
            direct_mx: env_opt("SELFMAIL_DIRECT_MX"),
            max_message_bytes: env_opt("SELFMAIL_MAX_MESSAGE_MB")
                .map(|v| v.parse::<usize>())
                .transpose()
                .context("SELFMAIL_MAX_MESSAGE_MB must be a number")?
                .unwrap_or(25)
                * 1024
                * 1024,
            bootstrap_api_key: env_opt("SELFMAIL_BOOTSTRAP_API_KEY"),
        })
    }
}
