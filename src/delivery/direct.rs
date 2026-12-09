//! Direct mode: be the MTA. Look up each recipient domain's MX and deliver
//! there over port 25, using STARTTLS when the receiver offers it.
//!
//! Only sensible on a host with a clean, static IP, port 25 open outbound and
//! reverse DNS matching the configured hostname. From a home connection this
//! mail will mostly vanish — that is why relay mode is the default.

use lettre::{
    transport::smtp::{
        client::{Tls, TlsParameters},
        extension::ClientId,
        AsyncSmtpTransport,
    },
    AsyncTransport, Tokio1Executor,
};
use std::time::Duration;

use super::{relay::envelope, Outcome};
use crate::{dns, emails, settings::Settings, AppState};

pub async fn send(state: &AppState, s: &Settings, from: &str, rcpts: &[String], raw: &[u8]) -> Outcome {
    let mut by_domain: Vec<(String, Vec<String>)> = Vec::new();
    for r in rcpts {
        let d = emails::domain_of(r);
        match by_domain.iter_mut().find(|(k, _)| *k == d) {
            Some((_, v)) => v.push(r.clone()),
            None => by_domain.push((d, vec![r.clone()])),
        }
    }
    let mut out = Outcome::default();
    for (domain, rs) in by_domain {
        let o = deliver_domain(state, s, &domain, from, &rs, raw).await;
        out.accepted.extend(o.accepted);
        out.rejected.extend(o.rejected);
        out.deferred.extend(o.deferred);
        if !o.response.is_empty() {
            if !out.response.is_empty() {
                out.response.push_str("; ");
            }
            out.response.push_str(&o.response);
        }
    }
    out
}

async fn deliver_domain(state: &AppState, s: &Settings, domain: &str, from: &str, rcpts: &[String], raw: &[u8]) -> Outcome {
    let mut o = Outcome::default();
    let looked_up = match &state.cfg.direct_mx {
        Some(h) => Ok(vec![h.clone()]),
        None => dns::mx_hosts(&state.resolver, domain).await,
    };
    let hosts = match looked_up {
        Ok(h) if !h.is_empty() => h,
        Ok(_) => vec![domain.to_string()],
        Err(dns::MxError::Permanent(why)) => {
            o.rejected = rcpts.iter().map(|r| (r.clone(), why.clone())).collect();
            return o;
        }
        Err(dns::MxError::Transient(why)) => {
            o.deferred = rcpts.iter().map(|r| (r.clone(), why.clone())).collect();
            return o;
        }
    };

    let mut pending: Vec<String> = rcpts.to_vec();
    let mut last_err = String::from("no mail exchanger answered");
    for host in hosts {
        if pending.is_empty() {
            break;
        }
        let transport = match transport(&host, s, state.cfg.direct_port) {
            Ok(t) => t,
            Err(e) => {
                last_err = format!("{host}: {e}");
                continue;
            }
        };
        // One transaction per recipient: SMTP accepts or refuses recipients one
        // by one, and a single unknown mailbox must not sink its neighbours.
        // The pooled connection is reused across them.
        let mut still = Vec::new();
        let mut host_down = false;
        for rcpt in pending.drain(..) {
            if host_down {
                still.push(rcpt);
                continue;
            }
            let env = match envelope(from, std::slice::from_ref(&rcpt)) {
                Ok(e) => e,
                Err(e) => {
                    o.rejected.push((rcpt, e.to_string()));
                    continue;
                }
            };
            match transport.send_raw(&env, raw).await {
                Ok(resp) => {
                    o.response = format!("{host}: {} {}", resp.code(), resp.message().collect::<Vec<_>>().join(" "));
                    o.accepted.push(rcpt);
                }
                Err(e) if e.is_permanent() => o.rejected.push((rcpt, format!("{host}: {e}"))),
                // 4xx: this server wants us to come back later (greylisting,
                // full mailbox). Another MX would most likely say the same.
                Err(e) if e.is_transient() => o.deferred.push((rcpt, format!("{host}: {e}"))),
                // Could not talk to it at all: try the next exchanger.
                Err(e) => {
                    last_err = format!("{host}: {e}");
                    host_down = true;
                    still.push(rcpt);
                }
            }
        }
        pending = still;
    }
    o.deferred.extend(pending.into_iter().map(|r| (r, last_err.clone())));
    o
}

fn transport(host: &str, s: &Settings, port: u16) -> anyhow::Result<AsyncSmtpTransport<Tokio1Executor>> {
    // Opportunistic TLS without certificate checks is how MTAs talk to each
    // other: MX certificates rarely match their names, and refusing to deliver
    // over a mismatched certificate would mean delivering in plaintext instead.
    let tls = TlsParameters::builder(host.to_string())
        .dangerous_accept_invalid_certs(true)
        .dangerous_accept_invalid_hostnames(true)
        .build()?;
    Ok(AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)
        .port(port)
        .hello_name(ClientId::Domain(s.hostname.clone()))
        .tls(Tls::Opportunistic(tls))
        .timeout(Some(Duration::from_secs(60)))
        .build())
}
