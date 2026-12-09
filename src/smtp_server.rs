//! Inbound SMTP: receive mail for your domains.
//!
//! A small, strict receiver. It accepts a recipient only if the domain is
//! registered here with inbound enabled — it is never an open relay — stores
//! the message, and fires `email.received`. STARTTLS is offered when a
//! certificate is configured. There is no spam filtering: put this behind
//! your own filter, or treat webhooks from it as untrusted input.

use anyhow::{anyhow, Context, Result};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, Semaphore};
use tokio_rustls::TlsAcceptor;

use crate::{emails, events, AppState};

const MAX_CONNECTIONS: usize = 100;
const MAX_RECIPIENTS: usize = 100;
const MAX_ERRORS: u32 = 10;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_LINE: u64 = 4096;

pub async fn serve(state: AppState, bind: String) -> Result<()> {
    let tls = TlsFiles::from_config(&state);
    if tls.is_none() {
        tracing::info!("inbound SMTP without STARTTLS (set SELFMAIL_TLS_CERT and SELFMAIL_TLS_KEY to offer it)");
    }
    let tls = Arc::new(tls);
    let listener = TcpListener::bind(&bind).await.with_context(|| format!("cannot listen on {bind}"))?;
    tracing::info!("inbound SMTP on {bind}");
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let (mut sock, peer) = match listener.accept().await {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("smtp accept: {e}");
                continue;
            }
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            let _ = sock.write_all(b"421 4.3.2 Too many connections, try again later\r\n").await;
            continue;
        };
        let state = state.clone();
        let tls = tls.clone();
        tokio::spawn(async move {
            let _permit = permit;
            if let Err(e) = handle(state, sock, peer, tls).await {
                tracing::debug!("smtp session with {peer}: {e:#}");
            }
        });
    }
}

/// Certificate files, reloaded whenever they change on disk — so a renewed
/// certificate is picked up without restarting the server.
struct TlsFiles {
    cert: PathBuf,
    key: PathBuf,
    cached: Mutex<Option<(SystemTime, TlsAcceptor)>>,
}

impl TlsFiles {
    fn from_config(state: &AppState) -> Option<Self> {
        let (c, k) = (state.cfg.tls_cert.as_ref()?, state.cfg.tls_key.as_ref()?);
        Some(Self { cert: c.into(), key: k.into(), cached: Mutex::new(None) })
    }

    async fn acceptor(&self) -> Result<TlsAcceptor> {
        let modified = std::fs::metadata(&self.cert)?.modified()?.max(std::fs::metadata(&self.key)?.modified()?);
        let mut cached = self.cached.lock().await;
        if let Some((t, a)) = cached.as_ref() {
            if *t == modified {
                return Ok(a.clone());
            }
        }
        let certs = rustls_pemfile::certs(&mut std::io::BufReader::new(std::fs::File::open(&self.cert)?))
            .collect::<Result<Vec<_>, _>>()?;
        let key = rustls_pemfile::private_key(&mut std::io::BufReader::new(std::fs::File::open(&self.key)?))?
            .ok_or_else(|| anyhow!("no private key in {}", self.key.display()))?;
        // ring, not aws-lc: it is the provider lettre already links, so the
        // binary carries one crypto library instead of two.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(certs, key)?;
        let a = TlsAcceptor::from(Arc::new(config));
        *cached = Some((modified, a.clone()));
        Ok(a)
    }
}

struct Session {
    peer: SocketAddr,
    hostname: String,
    max_bytes: usize,
    helo: Option<String>,
    mail_from: Option<String>,
    rcpts: Vec<(String, i64)>,
    tls: bool,
    errors: u32,
}

enum End<S> {
    Closed,
    StartTls(S),
}

async fn handle(state: AppState, sock: TcpStream, peer: SocketAddr, tls: Arc<Option<TlsFiles>>) -> Result<()> {
    let mut sess = Session {
        peer,
        hostname: state.settings().await.hostname,
        max_bytes: state.cfg.max_message_bytes,
        helo: None,
        mail_from: None,
        rcpts: vec![],
        tls: false,
        errors: 0,
    };
    let offer_tls = tls.is_some();
    match run(&state, &mut sess, sock, offer_tls, true).await? {
        End::Closed => Ok(()),
        End::StartTls(sock) => {
            let acceptor = (*tls).as_ref().expect("offered only when configured").acceptor().await?;
            let stream = acceptor.accept(sock).await.context("TLS handshake")?;
            // RFC 3207: forget everything learned before the handshake.
            sess.tls = true;
            sess.helo = None;
            sess.mail_from = None;
            sess.rcpts.clear();
            run(&state, &mut sess, stream, false, false).await.map(|_| ())
        }
    }
}

async fn reply<S: AsyncRead + AsyncWrite + Unpin>(io: &mut BufReader<S>, msg: &str) -> Result<()> {
    let w = io.get_mut();
    w.write_all(msg.as_bytes()).await?;
    w.write_all(b"\r\n").await?;
    w.flush().await?;
    Ok(())
}

async fn read_line<S: AsyncRead + Unpin>(io: &mut BufReader<S>, limit: u64, buf: &mut Vec<u8>) -> Result<bool> {
    buf.clear();
    let n = tokio::time::timeout(COMMAND_TIMEOUT, (&mut *io).take(limit).read_until(b'\n', buf))
        .await
        .map_err(|_| anyhow!("timed out"))??;
    Ok(n > 0)
}

/// `<addr>` out of `FROM:<addr> SIZE=123`, plus the parameters.
fn path_arg<'a>(arg: &'a str, prefix: &str) -> Option<(String, &'a str)> {
    let rest = arg.get(..prefix.len()).filter(|p| p.eq_ignore_ascii_case(prefix)).map(|_| &arg[prefix.len()..])?;
    let rest = rest.trim_start();
    if let Some(inner) = rest.strip_prefix('<') {
        let end = inner.find('>')?;
        Some((inner[..end].trim().to_string(), inner[end + 1..].trim()))
    } else {
        let (addr, params) = rest.split_once(' ').unwrap_or((rest, ""));
        Some((addr.trim().to_string(), params.trim()))
    }
}

async fn run<S: AsyncRead + AsyncWrite + Unpin>(
    state: &AppState,
    sess: &mut Session,
    stream: S,
    offer_tls: bool,
    greet: bool,
) -> Result<End<S>> {
    let mut io = BufReader::new(stream);
    if greet {
        reply(&mut io, &format!("220 {} ESMTP selfmail", sess.hostname)).await?;
    }
    let mut line = Vec::new();
    loop {
        if sess.errors >= MAX_ERRORS {
            reply(&mut io, "421 4.7.0 Too many errors, closing connection").await?;
            return Ok(End::Closed);
        }
        if !read_line(&mut io, MAX_LINE, &mut line).await? {
            return Ok(End::Closed);
        }
        if !line.ends_with(b"\n") {
            sess.errors += 1;
            reply(&mut io, "500 5.5.2 Line too long").await?;
            // Swallow the rest of the oversized line.
            while !line.ends_with(b"\n") && read_line(&mut io, MAX_LINE, &mut line).await? {}
            continue;
        }
        let text = String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_string();
        let (verb, arg) = text.split_once(' ').map(|(v, a)| (v, a.trim())).unwrap_or((text.as_str(), ""));
        match verb.to_ascii_uppercase().as_str() {
            "EHLO" | "HELO" if arg.is_empty() => {
                sess.errors += 1;
                reply(&mut io, "501 5.5.4 Say who you are").await?;
            }
            "EHLO" => {
                sess.helo = Some(arg.to_string());
                sess.mail_from = None;
                sess.rcpts.clear();
                let mut lines = vec![
                    format!("250-{} greets {}", sess.hostname, arg),
                    "250-PIPELINING".into(),
                    format!("250-SIZE {}", sess.max_bytes),
                    "250-8BITMIME".into(),
                    "250-SMTPUTF8".into(),
                ];
                if offer_tls && !sess.tls {
                    lines.push("250-STARTTLS".into());
                }
                lines.push("250 ENHANCEDSTATUSCODES".into());
                reply(&mut io, &lines.join("\r\n")).await?;
            }
            "HELO" => {
                sess.helo = Some(arg.to_string());
                sess.mail_from = None;
                sess.rcpts.clear();
                reply(&mut io, &format!("250 {}", sess.hostname)).await?;
            }
            "STARTTLS" if offer_tls && !sess.tls => {
                reply(&mut io, "220 2.0.0 Ready to start TLS").await?;
                // Anything the client pipelined after STARTTLS is discarded with
                // the buffer, as RFC 3207 requires (CVE-2011-0411 style injection).
                return Ok(End::StartTls(io.into_inner()));
            }
            "STARTTLS" => reply(&mut io, "502 5.5.1 STARTTLS not available").await?,
            "MAIL" => {
                if sess.helo.is_none() {
                    sess.errors += 1;
                    reply(&mut io, "503 5.5.1 Send EHLO first").await?;
                    continue;
                }
                let Some((addr, params)) = path_arg(arg, "FROM:") else {
                    sess.errors += 1;
                    reply(&mut io, "501 5.5.4 Syntax: MAIL FROM:<address>").await?;
                    continue;
                };
                let declared = params
                    .split_whitespace()
                    .find_map(|p| p.strip_prefix("SIZE=").or_else(|| p.strip_prefix("size=")))
                    .and_then(|n| n.parse::<usize>().ok());
                if declared.is_some_and(|n| n > sess.max_bytes) {
                    reply(&mut io, "552 5.3.4 Message too big").await?;
                    continue;
                }
                sess.mail_from = Some(addr);
                sess.rcpts.clear();
                reply(&mut io, "250 2.1.0 OK").await?;
            }
            "RCPT" => {
                if sess.mail_from.is_none() {
                    sess.errors += 1;
                    reply(&mut io, "503 5.5.1 Send MAIL first").await?;
                    continue;
                }
                let Some((addr, _)) = path_arg(arg, "TO:") else {
                    sess.errors += 1;
                    reply(&mut io, "501 5.5.4 Syntax: RCPT TO:<address>").await?;
                    continue;
                };
                if sess.rcpts.len() >= MAX_RECIPIENTS {
                    reply(&mut io, "452 4.5.3 Too many recipients").await?;
                    continue;
                }
                let domain = emails::domain_of(&addr);
                let id: Option<i64> = sqlx::query_scalar("SELECT id FROM domains WHERE name = ?1 AND inbound = 1")
                    .bind(&domain)
                    .fetch_optional(&state.pool)
                    .await?;
                match id {
                    Some(id) => {
                        sess.rcpts.push((addr, id));
                        reply(&mut io, "250 2.1.5 OK").await?;
                    }
                    None => {
                        sess.errors += 1;
                        reply(&mut io, "550 5.7.1 Relaying denied: not a domain handled here").await?;
                    }
                }
            }
            "DATA" => {
                if sess.rcpts.is_empty() {
                    sess.errors += 1;
                    reply(&mut io, "503 5.5.1 No valid recipients").await?;
                    continue;
                }
                reply(&mut io, "354 End data with <CR><LF>.<CR><LF>").await?;
                let mut data = Vec::new();
                let mut too_big = false;
                // Lines over 1 MiB arrive in pieces; only the first piece of
                // a line can be the end marker or carry a stuffed dot.
                let mut line_start = true;
                loop {
                    if !read_line(&mut io, 1 << 20, &mut line).await? {
                        return Ok(End::Closed);
                    }
                    let at_start = std::mem::replace(&mut line_start, line.ends_with(b"\n"));
                    if at_start && (line == b".\r\n" || line == b".\n") {
                        break;
                    }
                    // Dot-unstuffing (RFC 5321 §4.5.2).
                    let chunk = if at_start && line.first() == Some(&b'.') { &line[1..] } else { &line[..] };
                    if data.len() + chunk.len() > sess.max_bytes {
                        too_big = true;
                    } else if !too_big {
                        data.extend_from_slice(chunk);
                    }
                }
                if too_big {
                    reply(&mut io, "552 5.3.4 Message too big").await?;
                } else {
                    match store(state, sess, data).await {
                        Ok(id) => reply(&mut io, &format!("250 2.0.0 OK: queued as {id}")).await?,
                        Err(e) => {
                            tracing::error!("inbound from {}: could not store: {e:#}", sess.peer);
                            reply(&mut io, "451 4.3.0 Could not store the message, try again later").await?;
                        }
                    }
                }
                sess.mail_from = None;
                sess.rcpts.clear();
            }
            "RSET" => {
                sess.mail_from = None;
                sess.rcpts.clear();
                reply(&mut io, "250 2.0.0 OK").await?;
            }
            "NOOP" => reply(&mut io, "250 2.0.0 OK").await?,
            "VRFY" => reply(&mut io, "252 2.5.2 Cannot verify, but will accept and attempt delivery").await?,
            "HELP" => reply(&mut io, "214 2.0.0 See RFC 5321").await?,
            "QUIT" => {
                reply(&mut io, "221 2.0.0 Bye").await?;
                return Ok(End::Closed);
            }
            _ => {
                sess.errors += 1;
                reply(&mut io, "500 5.5.2 Command not recognised").await?;
            }
        }
    }
}

/// Keep the message and tell subscribers. Returns the stored id.
async fn store(state: &AppState, sess: &Session, data: Vec<u8>) -> Result<i64> {
    // Our own trace header, as every MTA adds (RFC 5321 §4.4).
    let received = format!(
        "Received: from {} ({})\r\n\tby {} (selfmail) with {};\r\n\t{}\r\n",
        sess.helo.as_deref().unwrap_or("unknown"),
        sess.peer.ip(),
        sess.hostname,
        if sess.tls { "ESMTPS" } else { "ESMTP" },
        chrono::Utc::now().to_rfc2822(),
    );
    let mut raw = received.into_bytes();
    raw.extend_from_slice(&data);

    let parsed = crate::inbound::summary(&raw);
    let rcpts: Vec<&String> = sess.rcpts.iter().map(|(a, _)| a).collect();
    let id = sqlx::query(
        "INSERT INTO inbound_emails (domain_id, mail_from, rcpt_to, from_header, to_header, subject, message_id,
             size, raw, remote_addr, helo, tls)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
    )
    .bind(sess.rcpts.first().map(|(_, d)| *d))
    .bind(sess.mail_from.as_deref().unwrap_or(""))
    .bind(crate::db::to_json(&rcpts))
    .bind(&parsed.from)
    .bind(&parsed.to)
    .bind(&parsed.subject)
    .bind(&parsed.message_id)
    .bind(raw.len() as i64)
    .bind(&raw)
    .bind(sess.peer.ip().to_string())
    .bind(&sess.helo)
    .bind(sess.tls)
    .execute(&state.pool)
    .await?
    .last_insert_rowid();

    let mut data = crate::inbound::event_data(id, &raw);
    data["mail_from"] = serde_json::json!(sess.mail_from);
    data["rcpt_to"] = serde_json::json!(rcpts);
    events::emit_logged(state, "email.received", None, data).await;
    tracing::info!("received message {id} for {:?} from {}", rcpts, sess.peer.ip());
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::path_arg;

    #[test]
    fn parses_paths() {
        assert_eq!(path_arg("FROM:<a@b.c> SIZE=10", "FROM:"), Some(("a@b.c".into(), "SIZE=10")));
        assert_eq!(path_arg("from: <a@b.c>", "FROM:"), Some(("a@b.c".into(), "")));
        assert_eq!(path_arg("FROM:<>", "FROM:"), Some(("".into(), "")));
        assert_eq!(path_arg("TO:x@y.z", "TO:"), Some(("x@y.z".into(), "")));
        assert_eq!(path_arg("TO <x@y.z>", "TO:"), None);
    }
}
