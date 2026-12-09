//! Reading received mail: the summary stored alongside the raw message, the
//! webhook payload, and the full parsed view the API serves.

use mail_parser::{Address, MessageParser, MimeHeaders};
use serde_json::{json, Value};

pub struct Summary {
    pub from: Option<String>,
    pub to: Option<String>,
    pub subject: Option<String>,
    pub message_id: Option<String>,
}

fn addr_list(a: Option<&Address>) -> Option<String> {
    let a = a?;
    let list: Vec<String> = a
        .iter()
        .map(|x| match (x.name(), x.address()) {
            (Some(n), Some(e)) => format!("{n} <{e}>"),
            (None, Some(e)) => e.to_string(),
            (Some(n), None) => n.to_string(),
            (None, None) => String::new(),
        })
        .filter(|s| !s.is_empty())
        .collect();
    Some(list.join(", ")).filter(|s| !s.is_empty())
}

pub fn summary(raw: &[u8]) -> Summary {
    match MessageParser::default().parse(raw) {
        Some(m) => Summary {
            from: addr_list(m.from()),
            to: addr_list(m.to()),
            subject: m.subject().map(str::to_string),
            message_id: m.message_id().map(str::to_string),
        },
        None => Summary { from: None, to: None, subject: None, message_id: None },
    }
}

/// Bodies are capped in webhook payloads; the whole message is always
/// available from the API.
const WEBHOOK_BODY_CAP: usize = 256 * 1024;

fn cap(s: Option<std::borrow::Cow<str>>) -> Option<String> {
    s.map(|s| {
        if s.len() <= WEBHOOK_BODY_CAP {
            s.to_string()
        } else {
            let mut end = WEBHOOK_BODY_CAP;
            while !s.is_char_boundary(end) {
                end -= 1;
            }
            s[..end].to_string()
        }
    })
}

/// The `email.received` payload.
pub fn event_data(id: i64, raw: &[u8]) -> Value {
    let mut v = parsed(raw);
    v["id"] = json!(id);
    v["inbound_id"] = json!(id);
    if let Some(m) = MessageParser::default().parse(raw) {
        v["text"] = json!(cap(m.body_text(0)));
        v["html"] = json!(cap(m.body_html(0)));
    }
    v
}

/// Headers, bodies and attachment metadata.
pub fn parsed(raw: &[u8]) -> Value {
    let Some(m) = MessageParser::default().parse(raw) else {
        return json!({ "error": "could not parse this message", "size": raw.len() });
    };
    let attachments: Vec<Value> = m
        .attachments()
        .enumerate()
        .map(|(i, a)| {
            json!({
                "index": i,
                "filename": a.attachment_name(),
                "content_type": a.content_type().map(|c| match &c.c_subtype {
                    Some(sub) => format!("{}/{}", c.c_type, sub),
                    None => c.c_type.to_string(),
                }),
                "size": a.contents().len(),
            })
        })
        .collect();
    let headers: Vec<Value> = m.headers_raw().map(|(k, v)| json!({ "name": k, "value": v.trim() })).collect();
    json!({
        "from": addr_list(m.from()),
        "to": addr_list(m.to()),
        "cc": addr_list(m.cc()),
        "subject": m.subject(),
        "message_id": m.message_id(),
        "date": m.date().map(|d| d.to_rfc3339()),
        "text": m.body_text(0),
        "html": m.body_html(0),
        "attachments": attachments,
        "headers": headers,
        "size": raw.len(),
    })
}

/// One attachment's bytes: (filename, content type, data).
pub fn attachment(raw: &[u8], index: usize) -> Option<(String, String, Vec<u8>)> {
    let m = MessageParser::default().parse(raw)?;
    let a = m.attachments().nth(index)?;
    let ct = a
        .content_type()
        .map(|c| match &c.c_subtype {
            Some(sub) => format!("{}/{}", c.c_type, sub),
            None => c.c_type.to_string(),
        })
        .unwrap_or_else(|| "application/octet-stream".into());
    Some((a.attachment_name().unwrap_or("attachment").to_string(), ct, a.contents().to_vec()))
}
