//! The public surface: open pixels, click redirects and unsubscribe pages.
//!
//! These URLs end up in people's inboxes, so they must be reachable from the
//! internet — and that is all this listener serves. Every link carries an HMAC
//! of what it points at, so nobody can forge an unsubscribe for someone else
//! or turn the click redirect into an open redirect.

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
    Router,
};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;
use sqlx::Row;
use subtle::ConstantTimeEq;

use crate::{db, events, templates::escape_html, AppState};

/// Stand-in for the per-email unsubscribe URL. Broadcasts are rendered before
/// their emails have ids; delivery swaps in the real, signed link.
pub const UNSUBSCRIBE_PLACEHOLDER: &str = "__SELFMAIL_UNSUBSCRIBE_URL__";

pub fn token(secret: &[u8], msg: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("any key length");
    mac.update(msg.as_bytes());
    hex::encode(&mac.finalize().into_bytes()[..16])
}

fn check(secret: &[u8], msg: &str, presented: &str) -> bool {
    bool::from(token(secret, msg).as_bytes().ct_eq(presented.as_bytes()))
}

pub fn unsubscribe_url(base: &str, secret: &[u8], email_id: i64) -> String {
    format!("{base}/u/{email_id}/{}", token(secret, &format!("u:{email_id}")))
}

fn open_url(base: &str, secret: &[u8], email_id: i64) -> String {
    format!("{base}/t/o/{email_id}/{}", token(secret, &format!("o:{email_id}")))
}

fn click_url(base: &str, secret: &[u8], email_id: i64, target: &str) -> String {
    let tok = token(secret, &format!("c:{email_id}:{target}"));
    let encoded: String = url::form_urlencoded::byte_serialize(target.as_bytes()).collect();
    format!("{base}/t/c/{email_id}/{tok}?u={encoded}")
}

/// Route every http(s) link in `html` through the click tracker.
pub fn track_clicks(html: &str, base: &str, secret: &[u8], email_id: i64) -> String {
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r#"(?i)(<a\b[^>]*?\bhref\s*=\s*)(["'])(https?://[^"']+)(["'])"#).unwrap()
    });
    re.replace_all(html, |c: &regex::Captures| {
        // The browser would decode &amp; before following the link; so must we.
        let target = c[3].replace("&amp;", "&");
        let tracked = click_url(base, secret, email_id, &target).replace('&', "&amp;");
        format!("{}{}{}{}", &c[1], &c[2], tracked, &c[4])
    })
    .to_string()
}

pub fn add_open_pixel(html: &str, base: &str, secret: &[u8], email_id: i64) -> String {
    let img = format!(
        r#"<img src="{}" width="1" height="1" alt="" style="display:block;width:1px;height:1px;border:0" />"#,
        open_url(base, secret, email_id)
    );
    match html.to_ascii_lowercase().rfind("</body>") {
        Some(i) => format!("{}{img}{}", &html[..i], &html[i..]),
        None => format!("{html}{img}"),
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/t/o/:id/:tok", get(open))
        .route("/t/c/:id/:tok", get(click))
        .route("/u/:id/:tok", get(unsubscribe_page).post(unsubscribe))
        .route("/u/test", get(test_unsubscribe).post(test_unsubscribe))
        .route("/health", get(|| async { "ok" }))
}

/// The smallest transparent GIF.
const PIXEL: &[u8] = &[
    0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff,
    0xff, 0x21, 0xf9, 0x04, 0x01, 0x00, 0x00, 0x00, 0x00, 0x2c, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00,
    0x00, 0x02, 0x02, 0x44, 0x01, 0x00, 0x3b,
];

async fn open(State(state): State<AppState>, Path((id, tok)): Path<(i64, String)>) -> Response {
    let pixel = ([(header::CONTENT_TYPE, "image/gif"), (header::CACHE_CONTROL, "no-store, max-age=0")], PIXEL);
    // Answer with the pixel either way: a broken image in someone's mail
    // because a token did not check out helps nobody.
    if check(&state.secret, &format!("o:{id}"), &tok) {
        let before: Option<i64> = sqlx::query_scalar("UPDATE emails SET opens = opens + 1 WHERE id = ?1 RETURNING opens - 1")
            .bind(id)
            .fetch_optional(&state.pool)
            .await
            .ok()
            .flatten();
        // Webhook on the first open only; mail clients and privacy proxies
        // re-fetch images constantly, and each fetch is not news.
        if before == Some(0) {
            events::emit_logged(&state, "email.opened", Some(id), event_base(&state, id).await).await;
        }
    }
    pixel.into_response()
}

#[derive(Deserialize)]
struct ClickQuery {
    u: String,
}

async fn click(
    State(state): State<AppState>,
    Path((id, tok)): Path<(i64, String)>,
    Query(q): Query<ClickQuery>,
) -> Response {
    if !check(&state.secret, &format!("c:{id}:{}", q.u), &tok)
        || !(q.u.starts_with("http://") || q.u.starts_with("https://"))
    {
        return (StatusCode::NOT_FOUND, "This link is not valid.").into_response();
    }
    if sqlx::query("UPDATE emails SET clicks = clicks + 1 WHERE id = ?1").bind(id).execute(&state.pool).await.is_ok() {
        let mut data = event_base(&state, id).await;
        data["link"] = json!(q.u);
        events::emit_logged(&state, "email.clicked", Some(id), data).await;
    }
    Redirect::to(&q.u).into_response()
}

async fn event_base(state: &AppState, id: i64) -> serde_json::Value {
    let row = sqlx::query("SELECT from_addr, to_addrs, subject, broadcast_id FROM emails WHERE id = ?1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await
        .ok()
        .flatten();
    match row {
        Some(r) => json!({
            "email_id": id,
            "from": r.get::<String, _>("from_addr"),
            "to": db::from_json::<Vec<String>>(Some(&r.get::<String, _>("to_addrs"))),
            "subject": r.get::<String, _>("subject"),
            "broadcast_id": r.get::<Option<i64>, _>("broadcast_id"),
        }),
        None => json!({ "email_id": id }),
    }
}

fn page(title: &str, body: &str) -> Html<String> {
    Html(format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title><style>body{{font:17px/1.6 -apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;background:#f4f5f8;color:#1b1d29;margin:0;display:grid;place-items:center;min-height:100vh}}
main{{background:#fff;border-radius:16px;padding:32px 28px;max-width:420px;margin:16px;box-shadow:0 8px 30px rgba(0,0,0,.07)}}h1{{font-size:1.35rem;margin:0 0 10px}}
button{{font:inherit;font-weight:600;border:0;border-radius:10px;padding:12px 20px;background:#1b1d29;color:#fff;cursor:pointer;margin-top:12px}}p{{margin:8px 0}}.muted{{color:#6b6f80;font-size:.9rem}}</style></head>
<body><main>{body}</main></body></html>"#
    ))
}

/// What an unsubscribe link resolves to.
struct Target {
    contact_id: Option<i64>,
    address: String,
    audience: Option<String>,
    broadcast_id: Option<i64>,
}

async fn resolve(state: &AppState, id: i64, tok: &str) -> Option<Target> {
    if !check(&state.secret, &format!("u:{id}"), tok) {
        return None;
    }
    let r = sqlx::query(
        "SELECT e.contact_id, e.to_addrs, e.broadcast_id, c.email, a.name AS audience
         FROM emails e LEFT JOIN contacts c ON c.id = e.contact_id LEFT JOIN audiences a ON a.id = c.audience_id
         WHERE e.id = ?1",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await
    .ok()??;
    let to: Vec<String> = db::from_json(Some(&r.get::<String, _>("to_addrs")));
    Some(Target {
        contact_id: r.get("contact_id"),
        address: r.get::<Option<String>, _>("email").or_else(|| to.first().map(|a| crate::emails::bare_address(a)))?,
        audience: r.get("audience"),
        broadcast_id: r.get("broadcast_id"),
    })
}

/// Where the unsubscribe link in a broadcast test points. It unsubscribes no one.
async fn test_unsubscribe() -> Html<String> {
    page(
        "Unsubscribe (test)",
        "<h1>This was a test email</h1><p>In a real send, this link takes the recipient to a page where they can unsubscribe. Nothing was changed.</p>",
    )
}

async fn unsubscribe_page(State(state): State<AppState>, Path((id, tok)): Path<(i64, String)>) -> Response {
    let Some(t) = resolve(&state, id, &tok).await else {
        return (StatusCode::NOT_FOUND, page("Link not valid", "<h1>This link is not valid</h1><p>It may have been mistyped.</p>"))
            .into_response();
    };
    let list = t.audience.map(|a| format!(" from <b>{}</b>", escape_html(&a))).unwrap_or_default();
    page(
        "Unsubscribe",
        &format!(
            r#"<h1>Unsubscribe?</h1><p>Stop sending email to <b>{}</b>{list}.</p>
<form method="post"><button type="submit">Unsubscribe</button></form>"#,
            escape_html(&t.address)
        ),
    )
    .into_response()
}

/// Both the confirmation form and RFC 8058 one-click (`List-Unsubscribe=One-Click`
/// POSTed by the mail client) land here.
async fn unsubscribe(State(state): State<AppState>, Path((id, tok)): Path<(i64, String)>, body: Bytes) -> Response {
    let Some(t) = resolve(&state, id, &tok).await else {
        return (StatusCode::NOT_FOUND, "This link is not valid.").into_response();
    };
    let result = match t.contact_id {
        Some(cid) => sqlx::query(
            "UPDATE contacts SET unsubscribed = 1, unsubscribed_at = COALESCE(unsubscribed_at, ?2) WHERE id = ?1",
        )
        .bind(cid)
        .bind(db::now())
        .execute(&state.pool)
        .await
        .map(|_| ()),
        // Not a list member (a one-off email): suppress the address outright.
        None => sqlx::query("INSERT OR IGNORE INTO suppressions (email, reason) VALUES (lower(?1), 'unsubscribed')")
            .bind(&t.address)
            .execute(&state.pool)
            .await
            .map(|_| ()),
    };
    if let Err(e) = result {
        tracing::error!("unsubscribe for email {id}: {e}");
        return (StatusCode::INTERNAL_SERVER_ERROR, page("Try again", "<h1>Something went wrong</h1><p>Please try again in a moment.</p>"))
            .into_response();
    }
    events::emit_logged(
        &state,
        "contact.unsubscribed",
        Some(id),
        json!({ "email_id": id, "contact_id": t.contact_id, "email": t.address, "broadcast_id": t.broadcast_id }),
    )
    .await;
    if body.as_ref() == b"List-Unsubscribe=One-Click" {
        return (StatusCode::OK, "unsubscribed").into_response();
    }
    page(
        "Unsubscribed",
        &format!(
            "<h1>You're unsubscribed</h1><p><b>{}</b> will not get these emails any more.</p><p class=\"muted\">Clicked by mistake? Reply to any of our emails and we'll add you back.</p>",
            escape_html(&t.address)
        ),
    )
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_only_web_links() {
        let html = r#"<a href="https://x.test/a?b=1&amp;c=2">x</a> <a href='mailto:a@b.c'>m</a> <a class="k" href="http://y.test">y</a> <a href="__SELFMAIL_UNSUBSCRIBE_URL__">u</a>"#;
        let out = track_clicks(html, "https://m.test", b"k", 7);
        assert!(out.contains("https://m.test/t/c/7/"));
        assert!(out.contains("u=https%3A%2F%2Fx.test%2Fa%3Fb%3D1%26c%3D2"), "{out}");
        assert!(out.contains("mailto:a@b.c"));
        assert!(out.contains(UNSUBSCRIBE_PLACEHOLDER));
        assert_eq!(out.matches("/t/c/7/").count(), 2);
    }

    #[test]
    fn tokens_bind_to_their_target() {
        let t = token(b"k", "c:7:https://x.test");
        assert!(check(b"k", "c:7:https://x.test", &t));
        assert!(!check(b"k", "c:7:https://evil.test", &t));
        assert!(!check(b"other", "c:7:https://x.test", &t));
    }

    #[test]
    fn pixel_goes_inside_the_body() {
        let out = add_open_pixel("<html><body><p>hi</p></BODY></html>", "https://m.test", b"k", 3);
        assert!(out.contains("<p>hi</p><img src=\"https://m.test/t/o/3/"));
        assert!(out.ends_with("</BODY></html>"));
    }
}
