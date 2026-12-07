//! Relay mode: hand the message to an upstream SMTP host with reputation.

use anyhow::{anyhow, Result};
use lettre::{
    address::Envelope,
    transport::smtp::{
        authentication::Credentials,
        client::{Tls, TlsParameters},
        AsyncSmtpTransport,
    },
    Address, AsyncTransport, Tokio1Executor,
};
use std::time::Duration;

use super::Outcome;
use crate::{settings::Settings, AppState};

pub type Transport = AsyncSmtpTransport<Tokio1Executor>;

/// Everything that, if changed, needs a new connection pool.
fn fingerprint(s: &Settings) -> String {
    format!("{}|{}|{}|{}|{}", s.smtp_host, s.smtp_port, s.smtp_username, s.smtp_password, s.smtp_insecure)
}

pub fn build(s: &Settings) -> Result<Transport> {
    if s.smtp_host.is_empty() {
        return Err(anyhow!("no SMTP relay configured — set one in Settings (or SMTP_HOST)"));
    }
    let tls = TlsParameters::builder(s.smtp_host.clone())
        .dangerous_accept_invalid_certs(s.smtp_insecure)
        // Without this, "insecure" still fails for a relay addressed by IP or
        // by a name its certificate does not carry — the usual LAN case.
        .dangerous_accept_invalid_hostnames(s.smtp_insecure)
        .build()?;
    // 465 is implicit TLS; everything else negotiates STARTTLS, and refuses to
    // continue without it: relay credentials must not cross the network in clear.
    let tls = if s.smtp_port == 465 { Tls::Wrapper(tls) } else { Tls::Required(tls) };
    let mut b = Transport::builder_dangerous(&s.smtp_host)
        .port(s.smtp_port)
        .tls(tls)
        .timeout(Some(Duration::from_secs(60)));
    if !s.smtp_username.is_empty() {
        b = b.credentials(Credentials::new(s.smtp_username.clone(), s.smtp_password.clone()));
    }
    Ok(b.build())
}

/// The relay transport for the current settings, rebuilt only when they change
/// so the connection pool survives between sends.
async fn transport(state: &AppState, s: &Settings) -> Result<Transport> {
    let fp = fingerprint(s);
    let mut cached = state.relay.lock().await;
    if let Some((f, t)) = cached.as_ref() {
        if *f == fp {
            return Ok(t.clone());
        }
    }
    let t = build(s)?;
    *cached = Some((fp, t.clone()));
    Ok(t)
}

pub async fn send(state: &AppState, s: &Settings, from: &str, rcpts: &[String], raw: &[u8]) -> Outcome {
    let mut o = Outcome::default();
    let all = |why: String| rcpts.iter().map(|r| (r.clone(), why.clone())).collect::<Vec<_>>();

    let envelope = match envelope(from, rcpts) {
        Ok(e) => e,
        Err(e) => {
            o.rejected = all(e.to_string());
            return o;
        }
    };
    let t = match transport(state, s).await {
        Ok(t) => t,
        Err(e) => {
            o.rejected = all(e.to_string());
            return o;
        }
    };
    match t.send_raw(&envelope, raw).await {
        Ok(resp) => {
            o.accepted = rcpts.to_vec();
            o.response = format!(
                "relay {}: {} {}",
                s.smtp_host,
                resp.code(),
                resp.message().collect::<Vec<_>>().join(" ")
            );
        }
        // 5xx from the relay: it will not take this message, retrying won't help.
        Err(e) if e.is_permanent() => o.rejected = all(format!("relay refused: {e}")),
        // 4xx, timeouts, connection trouble: worth another go.
        Err(e) => o.deferred = all(format!("relay unavailable: {e}")),
    }
    o
}

pub fn envelope(from: &str, rcpts: &[String]) -> Result<Envelope> {
    let from: Address = from.parse().map_err(|e| anyhow!("bad sender {from}: {e}"))?;
    let to = rcpts
        .iter()
        .map(|r| r.parse::<Address>().map_err(|e| anyhow!("bad recipient {r}: {e}")))
        .collect::<Result<Vec<_>>>()?;
    Ok(Envelope::new(Some(from), to)?)
}

/// Connect and authenticate without sending anything — the platform's
/// "test connection" button.
pub async fn test(s: &Settings) -> Result<()> {
    let t = build(s)?;
    match t.test_connection().await {
        Ok(true) => Ok(()),
        Ok(false) => Err(anyhow!("the relay did not answer as expected")),
        Err(e) => Err(anyhow!("{e}")),
    }
}
