//! Configuration, read once from the environment at startup.

use anyhow::{Context, Result};

#[derive(Clone, Debug)]
pub struct Config {
    pub bind: String,
    pub database_url: String,
    /// Upstream SMTP relay. Sending mail straight from a home IP is almost
    /// always silently discarded by large providers, so selfmail relays through
    /// a host with reputation rather than pretending otherwise.
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_username: Option<String>,
    pub smtp_password: Option<String>,
    /// STARTTLS on 587 (the default) vs implicit TLS on 465.
    pub smtp_implicit_tls: bool,
    /// Accept an untrusted certificate — for a LAN relay you control, never
    /// for anything reachable from the internet.
    pub smtp_danger_accept_invalid_certs: bool,
    pub default_from: String,
    /// Bootstrap key printed once on first run so the service is usable
    /// immediately; leave empty to mint keys through the dashboard instead.
    pub bootstrap_api_key: Option<String>,
}

fn env_opt(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let port = env_opt("SELFMAIL_PORT").unwrap_or_else(|| "8110".into());
        let smtp_port: u16 = env_opt("SMTP_PORT")
            .unwrap_or_else(|| "587".into())
            .parse()
            .context("SMTP_PORT must be a number")?;

        Ok(Self {
            bind: format!("0.0.0.0:{port}"),
            database_url: env_opt("SELFMAIL_DATABASE_URL")
                .unwrap_or_else(|| "sqlite:///data/selfmail.db?mode=rwc".into()),
            smtp_host: env_opt("SMTP_HOST").unwrap_or_default(),
            smtp_port,
            smtp_username: env_opt("SMTP_USERNAME"),
            smtp_password: env_opt("SMTP_PASSWORD"),
            smtp_implicit_tls: smtp_port == 465
                || env_opt("SMTP_IMPLICIT_TLS").is_some_and(|v| v == "true"),
            smtp_danger_accept_invalid_certs: env_opt("SMTP_INSECURE")
                .is_some_and(|v| v == "true"),
            default_from: env_opt("SMTP_FROM")
                .unwrap_or_else(|| "selfmail <noreply@localhost>".into()),
            bootstrap_api_key: env_opt("SELFMAIL_BOOTSTRAP_API_KEY"),
        })
    }

    /// Whether outbound mail can actually be delivered. When false the service
    /// still runs and records attempts, so callers get a clear, honest error
    /// rather than a connection timeout.
    pub fn smtp_ready(&self) -> bool {
        !self.smtp_host.is_empty()
    }
}
