//! Outbound mail, via an upstream SMTP relay.

use anyhow::{anyhow, Result};
use lettre::{
    message::{header::ContentType, Mailbox, Message},
    transport::smtp::{authentication::Credentials, client::TlsParameters, AsyncSmtpTransport},
    AsyncTransport, Tokio1Executor,
};

use crate::config::Config;

#[derive(Clone)]
pub struct Mailer {
    transport: Option<AsyncSmtpTransport<Tokio1Executor>>,
    default_from: String,
}

impl Mailer {
    pub fn new(cfg: &Config) -> Result<Self> {
        if !cfg.smtp_ready() {
            // Deliberately not an error: the service should start, serve the
            // dashboard and report *why* sending is unavailable.
            return Ok(Self { transport: None, default_from: cfg.default_from.clone() });
        }

        let tls = TlsParameters::builder(cfg.smtp_host.clone())
            .dangerous_accept_invalid_certs(cfg.smtp_danger_accept_invalid_certs)
            .build()?;

        let mut builder = if cfg.smtp_implicit_tls {
            AsyncSmtpTransport::<Tokio1Executor>::relay(&cfg.smtp_host)?.tls(
                lettre::transport::smtp::client::Tls::Wrapper(tls),
            )
        } else {
            AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&cfg.smtp_host)?.tls(
                lettre::transport::smtp::client::Tls::Required(tls),
            )
        };
        builder = builder.port(cfg.smtp_port);

        if let (Some(u), Some(p)) = (&cfg.smtp_username, &cfg.smtp_password) {
            builder = builder.credentials(Credentials::new(u.clone(), p.clone()));
        }

        Ok(Self { transport: Some(builder.build()), default_from: cfg.default_from.clone() })
    }

    pub fn ready(&self) -> bool {
        self.transport.is_some()
    }

    pub async fn send(
        &self,
        to: &str,
        subject: &str,
        body: &str,
        html: bool,
        from: Option<&str>,
    ) -> Result<String> {
        let transport = self
            .transport
            .as_ref()
            .ok_or_else(|| anyhow!("SMTP is not configured — set SMTP_HOST (see README)"))?;

        let from_mbox: Mailbox = from
            .unwrap_or(&self.default_from)
            .parse()
            .map_err(|e| anyhow!("invalid From address: {e}"))?;
        let to_mbox: Mailbox = to.parse().map_err(|e| anyhow!("invalid To address: {e}"))?;

        let email = Message::builder()
            .from(from_mbox)
            .to(to_mbox)
            .subject(subject)
            .header(if html { ContentType::TEXT_HTML } else { ContentType::TEXT_PLAIN })
            .body(body.to_string())?;

        let resp = transport.send(email).await?;
        Ok(resp
            .message()
            .collect::<Vec<_>>()
            .join(" ")
            .trim()
            .to_string())
    }
}
