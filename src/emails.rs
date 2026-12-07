//! Outbound emails: the stored shape, putting one on the queue, and turning a
//! stored row into the bytes that go on the wire.

use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use chrono::{DateTime, Utc};
use lettre::message::{
    header::{ContentType, HeaderName, HeaderValue},
    Attachment as LettreAttachment, Mailbox, Message, MultiPart, SinglePart,
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::Row;

use crate::{db, events, AppState};

/// Bodies and attachments. Kept only until the email reaches a final state.
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Payload {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub html: Option<String>,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Attachment {
    pub filename: String,
    /// Base64.
    pub content: String,
    #[serde(default)]
    pub content_type: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Tag {
    pub name: String,
    #[serde(default)]
    pub value: String,
}

#[derive(Debug, Default)]
pub struct NewEmail {
    pub api_key_id: Option<i64>,
    pub broadcast_id: Option<i64>,
    pub contact_id: Option<i64>,
    pub from: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub reply_to: Vec<String>,
    pub subject: String,
    pub payload: Payload,
    pub tags: Vec<Tag>,
    pub scheduled_at: Option<DateTime<Utc>>,
    pub idempotency_key: Option<String>,
    pub track_opens: bool,
    pub track_clicks: bool,
}

#[derive(sqlx::FromRow, Debug, Clone)]
pub struct EmailRow {
    pub id: i64,
    pub api_key_id: Option<i64>,
    pub broadcast_id: Option<i64>,
    pub contact_id: Option<i64>,
    pub from_addr: String,
    pub to_addrs: String,
    pub cc_addrs: String,
    pub bcc_addrs: String,
    pub reply_to: String,
    pub subject: String,
    pub payload: Option<String>,
    pub tags: String,
    pub message_id: Option<String>,
    pub status: String,
    pub detail: Option<String>,
    pub attempts: i64,
    pub pending_rcpts: Option<String>,
    pub next_attempt_at: String,
    pub scheduled_at: Option<String>,
    pub track_opens: bool,
    pub track_clicks: bool,
    pub opens: i64,
    pub clicks: i64,
    pub created_at: String,
    pub sent_at: Option<String>,
}

/// Columns for `EmailRow`, so every query selects the same shape.
pub const COLUMNS: &str = "id, api_key_id, broadcast_id, contact_id, from_addr, to_addrs, cc_addrs, \
    bcc_addrs, reply_to, subject, payload, tags, message_id, status, detail, attempts, pending_rcpts, \
    next_attempt_at, scheduled_at, track_opens, track_clicks, opens, clicks, created_at, sent_at";

/// States an email does not leave.
pub const FINAL: &[&str] = &["sent", "delivered", "bounced", "failed", "suppressed", "canceled"];

impl EmailRow {
    pub fn to(&self) -> Vec<String> {
        db::from_json(Some(&self.to_addrs))
    }
    pub fn cc(&self) -> Vec<String> {
        db::from_json(Some(&self.cc_addrs))
    }
    pub fn bcc(&self) -> Vec<String> {
        db::from_json(Some(&self.bcc_addrs))
    }

    /// Every envelope recipient, bare addresses.
    pub fn all_rcpts(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for a in self.to().into_iter().chain(self.cc()).chain(self.bcc()) {
            let bare = bare_address(&a);
            if !v.iter().any(|x| x.eq_ignore_ascii_case(&bare)) {
                v.push(bare);
            }
        }
        v
    }

    pub fn view(&self) -> Value {
        json!({
            "id": self.id,
            "api_key_id": self.api_key_id,
            "from": self.from_addr,
            "to": self.to(),
            "cc": self.cc(),
            "bcc": self.bcc(),
            "reply_to": db::from_json::<Vec<String>>(Some(&self.reply_to)),
            "subject": self.subject,
            "status": self.status,
            "detail": self.detail,
            "attempts": self.attempts,
            "tags": db::from_json::<Vec<Tag>>(Some(&self.tags)),
            "message_id": self.message_id,
            "scheduled_at": self.scheduled_at,
            "next_attempt_at": if FINAL.contains(&self.status.as_str()) { None } else { Some(&self.next_attempt_at) },
            "broadcast_id": self.broadcast_id,
            "contact_id": self.contact_id,
            "track_opens": self.track_opens,
            "track_clicks": self.track_clicks,
            "opens": self.opens,
            "clicks": self.clicks,
            "created_at": self.created_at,
            "sent_at": self.sent_at,
        })
    }
}

pub async fn get(pool: &sqlx::SqlitePool, id: i64) -> Result<Option<EmailRow>> {
    Ok(sqlx::query_as::<_, EmailRow>(&format!("SELECT {COLUMNS} FROM emails WHERE id = ?1"))
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

/// `"Ada <ada@example.com>"` → `"ada@example.com"`.
pub fn bare_address(s: &str) -> String {
    match s.parse::<Mailbox>() {
        Ok(m) => m.email.to_string(),
        Err(_) => s.trim().trim_matches(|c| c == '<' || c == '>').to_string(),
    }
}

pub fn domain_of(addr: &str) -> String {
    bare_address(addr).rsplit('@').next().unwrap_or("").to_ascii_lowercase()
}

/// Headers a caller may not set, because selfmail sets them from the request's
/// own fields and two sources of truth would disagree.
const RESERVED_HEADERS: &[&str] = &[
    "from", "to", "cc", "bcc", "reply-to", "subject", "date", "message-id",
    "mime-version", "content-type", "content-transfer-encoding", "dkim-signature",
];

/// Check everything that can be checked before queueing, so a malformed send
/// fails at the API with a 400 instead of becoming a "failed" row later.
pub fn validate(e: &NewEmail) -> Result<()> {
    e.from.parse::<Mailbox>().map_err(|err| anyhow!("invalid `from` address \"{}\": {err}", e.from))?;
    let n = e.to.len() + e.cc.len() + e.bcc.len();
    if e.to.is_empty() && e.cc.is_empty() && e.bcc.is_empty() {
        bail!("at least one recipient is required in `to`, `cc` or `bcc`");
    }
    if n > 50 {
        bail!("at most 50 recipients per email (got {n}) — use a broadcast or a batch");
    }
    for a in e.to.iter().chain(&e.cc).chain(&e.bcc).chain(&e.reply_to) {
        a.parse::<Mailbox>().map_err(|err| anyhow!("invalid address \"{a}\": {err}"))?;
    }
    if e.subject.trim().is_empty() {
        bail!("`subject` is required");
    }
    if e.payload.text.is_none() && e.payload.html.is_none() {
        bail!("provide `text`, `html` or a `template`");
    }
    for (k, _) in &e.payload.headers {
        if RESERVED_HEADERS.contains(&k.to_ascii_lowercase().as_str()) {
            bail!("header `{k}` is set from the request's own fields and cannot be overridden");
        }
        HeaderName::new_from_ascii(k.clone()).map_err(|_| anyhow!("invalid header name `{k}`"))?;
    }
    let mut total = 0usize;
    for a in &e.payload.attachments {
        let bytes = B64
            .decode(a.content.trim())
            .map_err(|_| anyhow!("attachment `{}`: content must be base64", a.filename))?;
        total += bytes.len();
        if let Some(ct) = &a.content_type {
            ContentType::parse(ct).map_err(|_| anyhow!("attachment `{}`: bad content_type", a.filename))?;
        }
    }
    if total > 40 * 1024 * 1024 {
        bail!("attachments total more than 40 MB");
    }
    Ok(())
}

pub struct Queued {
    pub id: i64,
    pub status: String,
    /// The idempotency key matched an earlier request; nothing new was queued.
    pub duplicate: bool,
}

/// Put an email on the queue. Validation is the caller's job (`validate`).
pub async fn enqueue(state: &AppState, e: &NewEmail) -> Result<Queued> {
    if let (Some(key_id), Some(idem)) = (e.api_key_id, &e.idempotency_key) {
        if let Some(r) = sqlx::query("SELECT id, status FROM emails WHERE api_key_id = ?1 AND idempotency_key = ?2")
            .bind(key_id)
            .bind(idem)
            .fetch_optional(&state.pool)
            .await?
        {
            return Ok(Queued { id: r.get("id"), status: r.get("status"), duplicate: true });
        }
    }

    let (status, next) = match e.scheduled_at {
        Some(t) if t > Utc::now() => ("scheduled", db::fmt(t)),
        _ => ("queued", db::now()),
    };
    let res = sqlx::query(
        "INSERT INTO emails (api_key_id, broadcast_id, contact_id, from_addr, to_addrs, cc_addrs, bcc_addrs,
             reply_to, subject, payload, tags, status, next_attempt_at, scheduled_at, idempotency_key,
             track_opens, track_clicks)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
    )
    .bind(e.api_key_id)
    .bind(e.broadcast_id)
    .bind(e.contact_id)
    .bind(&e.from)
    .bind(db::to_json(&e.to))
    .bind(db::to_json(&e.cc))
    .bind(db::to_json(&e.bcc))
    .bind(db::to_json(&e.reply_to))
    .bind(&e.subject)
    .bind(db::to_json(&e.payload))
    .bind(db::to_json(&e.tags))
    .bind(status)
    .bind(&next)
    .bind(e.scheduled_at.map(db::fmt))
    .bind(&e.idempotency_key)
    .bind(e.track_opens)
    .bind(e.track_clicks)
    .execute(&state.pool)
    .await;

    let id = match res {
        Ok(r) => r.last_insert_rowid(),
        // Two requests with the same idempotency key raced; the other won.
        Err(sqlx::Error::Database(d)) if d.is_unique_violation() => {
            let r = sqlx::query("SELECT id, status FROM emails WHERE api_key_id = ?1 AND idempotency_key = ?2")
                .bind(e.api_key_id)
                .bind(&e.idempotency_key)
                .fetch_one(&state.pool)
                .await?;
            return Ok(Queued { id: r.get("id"), status: r.get("status"), duplicate: true });
        }
        Err(err) => return Err(err.into()),
    };

    // Per-recipient broadcast rows would flood the timeline with "queued"; the
    // broadcast itself records that.
    if e.broadcast_id.is_none() {
        let kind = if status == "scheduled" { "email.scheduled" } else { "email.queued" };
        events::emit_logged(
            state,
            kind,
            Some(id),
            json!({ "email_id": id, "from": e.from, "to": e.to, "subject": e.subject, "scheduled_at": e.scheduled_at }),
        )
        .await;
    }
    if status == "queued" {
        state.wake_sender.notify_one();
    }
    Ok(Queued { id, status: status.into(), duplicate: false })
}

pub fn new_message_id(id: i64, hostname: &str) -> String {
    let mut raw = [0u8; 8];
    rand::thread_rng().fill_bytes(&mut raw);
    format!("<{id}.{}@{hostname}>", hex::encode(raw))
}

/// A plain-text alternative for HTML-only mail. Spam filters score HTML-only
/// messages worse, and some people read mail as text.
pub fn html_to_text(html: &str) -> String {
    use std::sync::OnceLock;
    static RE: OnceLock<[regex::Regex; 5]> = OnceLock::new();
    let [drop, link, breaks, tags, blank] = RE.get_or_init(|| {
        [
            regex::Regex::new(r"(?is)<(head|style|script)[^>]*>.*?</(head|style|script)>").unwrap(),
            regex::Regex::new(r#"(?is)<a\s[^>]*href\s*=\s*["']([^"']+)["'][^>]*>(.*?)</a>"#).unwrap(),
            regex::Regex::new(r"(?i)<br\s*/?>|</(p|div|h[1-6]|li|tr|table)>").unwrap(),
            regex::Regex::new(r"(?s)<[^>]+>").unwrap(),
            regex::Regex::new(r"\n[ \t]*\n([ \t]*\n)+").unwrap(),
        ]
    });
    let s = drop.replace_all(html, "");
    let s = link.replace_all(&s, |c: &regex::Captures| {
        let text = tags.replace_all(&c[2], "").trim().to_string();
        if text.is_empty() || text == c[1].trim() { c[1].to_string() } else { format!("{text} ({})", &c[1]) }
    });
    let s = breaks.replace_all(&s, "\n");
    let s = tags.replace_all(&s, "");
    let s = s
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    let s: String = s.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n");
    blank.replace_all(s.trim(), "\n\n").to_string()
}

/// Build the MIME message. `extra_headers` are ones selfmail adds itself
/// (List-Unsubscribe); `html` may already have tracking applied.
pub fn build_message(
    e: &EmailRow,
    p: &Payload,
    html: Option<&str>,
    message_id: &str,
    extra_headers: &[(String, String)],
) -> Result<Message> {
    let mut b = Message::builder()
        .from(e.from_addr.parse::<Mailbox>()?)
        .subject(e.subject.clone())
        .message_id(Some(message_id.to_string()))
        .date_now();
    for a in e.to() {
        b = b.to(a.parse()?);
    }
    for a in e.cc() {
        b = b.cc(a.parse()?);
    }
    // Bcc goes into the envelope only; lettre drops the header when formatting.
    for a in e.bcc() {
        b = b.bcc(a.parse()?);
    }
    for a in db::from_json::<Vec<String>>(Some(&e.reply_to)) {
        b = b.reply_to(a.parse()?);
    }
    for (k, v) in p.headers.iter().chain(extra_headers) {
        let name = HeaderName::new_from_ascii(k.clone()).map_err(|_| anyhow!("invalid header name `{k}`"))?;
        b = b.raw_header(HeaderValue::new(name, v.clone()));
    }

    let text = p.text.clone().or_else(|| html.map(html_to_text));
    let body: MultiPart = match (text, html) {
        (Some(t), Some(h)) => MultiPart::alternative_plain_html(t, h.to_string()),
        (Some(t), None) => MultiPart::mixed().singlepart(SinglePart::plain(t)),
        (None, Some(h)) => MultiPart::mixed().singlepart(SinglePart::html(h.to_string())),
        (None, None) => bail!("email has no body"),
    };

    if p.attachments.is_empty() {
        // A lone body part does not need a multipart wrapper.
        return Ok(match (&p.text, html) {
            (Some(t), None) => b.singlepart(SinglePart::plain(t.clone()))?,
            _ => b.multipart(body)?,
        });
    }
    let mut mixed = MultiPart::mixed().multipart(body);
    for a in &p.attachments {
        let bytes = B64.decode(a.content.trim())?;
        let ct = a
            .content_type
            .as_deref()
            .and_then(|c| ContentType::parse(c).ok())
            .unwrap_or_else(|| ContentType::parse(guess_type(&a.filename)).unwrap());
        mixed = mixed.singlepart(LettreAttachment::new(a.filename.clone()).body(bytes, ct));
    }
    Ok(b.multipart(mixed)?)
}

/// Content type from a filename, for attachments sent without one. A PDF
/// labelled application/octet-stream opens as a download prompt instead of a
/// preview in most mail clients.
fn guess_type(filename: &str) -> &'static str {
    let ext = filename.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "ics" => "text/calendar",
        "json" => "application/json",
        "xml" => "application/xml",
        "zip" => "application/zip",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_becomes_readable_text() {
        let t = html_to_text(
            "<html><head><style>p{}</style></head><body><h1>Hi&nbsp;there</h1><p>Read <a href=\"https://x.test/a\">the post</a>.</p><p>Bye</p></body></html>",
        );
        assert_eq!(t, "Hi there\nRead the post (https://x.test/a).\nBye");
    }

    #[test]
    fn bare_addresses() {
        assert_eq!(bare_address("Ada <ada@example.com>"), "ada@example.com");
        assert_eq!(bare_address("ada@example.com"), "ada@example.com");
        assert_eq!(domain_of("Ada <ada@Example.COM>"), "example.com");
    }
}
