//! Broadcasts (campaigns) and the suppression list.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use lettre::message::Mailbox;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;

use super::{bad, not_found, ApiErr, ApiResult, Auth};
use crate::emails::{self, NewEmail, Payload};
use crate::tracking::UNSUBSCRIBE_PLACEHOLDER;
use crate::{broadcasts, db, AppState};

const COLUMNS: &str = "b.id, b.name, b.audience_id, a.name AS audience, b.tag, b.from_addr, b.reply_to, b.subject, \
    b.html, b.text, b.status, b.scheduled_at, b.started_at, b.finished_at, b.track_opens, b.track_clicks, \
    b.recipients, b.created_at, b.updated_at";

async fn stats(state: &AppState, id: i64) -> ApiResult<Value> {
    let r = sqlx::query(
        "SELECT COUNT(*) AS total,
                SUM(status IN ('queued', 'sending', 'deferred', 'scheduled')) AS pending,
                SUM(status IN ('sent', 'delivered')) AS delivered,
                SUM(status IN ('failed', 'bounced')) AS failed,
                SUM(status = 'suppressed') AS suppressed,
                SUM(status = 'canceled') AS canceled,
                SUM(opens > 0) AS opened,
                SUM(clicks > 0) AS clicked
         FROM emails WHERE broadcast_id = ?1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;
    let unsub: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT ev.email_id) FROM email_events ev JOIN emails e ON e.id = ev.email_id
         WHERE e.broadcast_id = ?1 AND ev.type = 'contact.unsubscribed'",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;
    let n = |k: &str| r.get::<Option<i64>, _>(k).unwrap_or(0);
    let delivered = n("delivered");
    let rate = |x: i64| if delivered > 0 { (x as f64 / delivered as f64 * 1000.0).round() / 10.0 } else { 0.0 };
    Ok(json!({
        "emails": n("total"),
        "pending": n("pending"),
        "delivered": delivered,
        "failed": n("failed"),
        "suppressed": n("suppressed"),
        "canceled": n("canceled"),
        "opened": n("opened"),
        "clicked": n("clicked"),
        "unsubscribed": unsub,
        "open_rate": rate(n("opened")),
        "click_rate": rate(n("clicked")),
    }))
}

fn view(r: &sqlx::sqlite::SqliteRow) -> Value {
    json!({
        "id": r.get::<i64, _>("id"),
        "name": r.get::<String, _>("name"),
        "audience_id": r.get::<Option<i64>, _>("audience_id"),
        "audience": r.get::<Option<String>, _>("audience"),
        "tag": r.get::<Option<String>, _>("tag"),
        "from": r.get::<String, _>("from_addr"),
        "reply_to": r.get::<Option<String>, _>("reply_to"),
        "subject": r.get::<String, _>("subject"),
        "html": r.get::<Option<String>, _>("html"),
        "text": r.get::<Option<String>, _>("text"),
        "status": r.get::<String, _>("status"),
        "scheduled_at": r.get::<Option<String>, _>("scheduled_at"),
        "started_at": r.get::<Option<String>, _>("started_at"),
        "finished_at": r.get::<Option<String>, _>("finished_at"),
        "track_opens": r.get::<bool, _>("track_opens"),
        "track_clicks": r.get::<bool, _>("track_clicks"),
        "recipients": r.get::<i64, _>("recipients"),
        "created_at": r.get::<String, _>("created_at"),
        "updated_at": r.get::<String, _>("updated_at"),
    })
}

async fn load(state: &AppState, id: i64) -> ApiResult<sqlx::sqlite::SqliteRow> {
    sqlx::query(&format!("SELECT {COLUMNS} FROM broadcasts b LEFT JOIN audiences a ON a.id = b.audience_id WHERE b.id = ?1"))
        .bind(id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| not_found("broadcast"))
}

pub async fn list(_: Auth, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let rows = sqlx::query(&format!(
        "SELECT {COLUMNS} FROM broadcasts b LEFT JOIN audiences a ON a.id = b.audience_id ORDER BY b.id DESC LIMIT 200"
    ))
    .fetch_all(&state.pool)
    .await?;
    let mut out = Vec::new();
    for r in &rows {
        let mut v = view(r);
        if let Some(o) = v.as_object_mut() {
            o.remove("html");
            o.remove("text");
        }
        v["stats"] = stats(&state, r.get("id")).await?;
        out.push(v);
    }
    Ok(Json(json!(out)))
}

pub async fn show(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let mut v = view(&load(&state, id).await?);
    v["stats"] = stats(&state, id).await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct BroadcastBody {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub audience_id: Option<i64>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub reply_to: Option<String>,
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub html: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    /// Copy a stored template's content into the broadcast.
    #[serde(default)]
    pub template_id: Option<i64>,
    #[serde(default)]
    pub track_opens: Option<bool>,
    #[serde(default)]
    pub track_clicks: Option<bool>,
}

async fn with_template(state: &AppState, mut b: BroadcastBody) -> ApiResult<BroadcastBody> {
    if let Some(tid) = b.template_id {
        let t = sqlx::query("SELECT subject, html, text FROM templates WHERE id = ?1")
            .bind(tid)
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(|| bad("no such template"))?;
        b.subject = b.subject.or(Some(t.get::<String, _>("subject")).filter(|s| !s.is_empty()));
        b.html = b.html.or(t.get("html"));
        b.text = b.text.or(t.get("text"));
    }
    if let Some(f) = &b.from {
        f.parse::<Mailbox>().map_err(|e| bad(format!("invalid `from`: {e}")))?;
    }
    if let Some(r) = b.reply_to.as_ref().filter(|r| !r.trim().is_empty()) {
        r.parse::<Mailbox>().map_err(|e| bad(format!("invalid `reply_to`: {e}")))?;
    }
    Ok(b)
}

pub async fn create(_: Auth, State(state): State<AppState>, Json(b): Json<BroadcastBody>) -> ApiResult<impl IntoResponse> {
    let b = with_template(&state, b).await?;
    let from = b.from.clone().unwrap_or(state.settings().await.default_from);
    let id = sqlx::query(
        "INSERT INTO broadcasts (name, audience_id, tag, from_addr, reply_to, subject, html, text, track_opens, track_clicks)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )
    .bind(b.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "Untitled broadcast".into()))
    .bind(b.audience_id)
    .bind(b.tag.clone().filter(|t| !t.trim().is_empty()))
    .bind(&from)
    .bind(b.reply_to.clone().filter(|r| !r.trim().is_empty()))
    .bind(b.subject.clone().unwrap_or_default())
    .bind(&b.html)
    .bind(&b.text)
    .bind(b.track_opens.unwrap_or(true))
    .bind(b.track_clicks.unwrap_or(true))
    .execute(&state.pool)
    .await?
    .last_insert_rowid();
    Ok((StatusCode::CREATED, Json(view(&load(&state, id).await?))))
}

pub async fn update(
    _: Auth,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<BroadcastBody>,
) -> ApiResult<Json<Value>> {
    let status: String = load(&state, id).await?.get("status");
    if status != "draft" {
        return Err(ApiErr(StatusCode::CONFLICT, format!("only a draft can be edited (this one is {status})")));
    }
    let b = with_template(&state, b).await?;
    sqlx::query(
        "UPDATE broadcasts SET name = COALESCE(?2, name), audience_id = COALESCE(?3, audience_id),
             tag = CASE WHEN ?4 IS NULL THEN tag WHEN ?4 = '' THEN NULL ELSE ?4 END,
             from_addr = COALESCE(?5, from_addr),
             reply_to = CASE WHEN ?6 IS NULL THEN reply_to WHEN ?6 = '' THEN NULL ELSE ?6 END,
             subject = COALESCE(?7, subject), html = COALESCE(?8, html), text = COALESCE(?9, text),
             track_opens = COALESCE(?10, track_opens), track_clicks = COALESCE(?11, track_clicks), updated_at = ?12
         WHERE id = ?1",
    )
    .bind(id)
    .bind(&b.name)
    .bind(b.audience_id)
    .bind(&b.tag)
    .bind(&b.from)
    .bind(&b.reply_to)
    .bind(&b.subject)
    .bind(&b.html)
    .bind(&b.text)
    .bind(b.track_opens)
    .bind(b.track_clicks)
    .bind(db::now())
    .execute(&state.pool)
    .await?;
    Ok(Json(view(&load(&state, id).await?)))
}

pub async fn delete(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    let status: String = load(&state, id).await?.get("status");
    if status == "sending" || status == "scheduled" {
        return Err(ApiErr(StatusCode::CONFLICT, "cancel it first".into()));
    }
    sqlx::query("DELETE FROM broadcasts WHERE id = ?1").bind(id).execute(&state.pool).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
pub struct SendBody {
    #[serde(default)]
    pub scheduled_at: Option<String>,
}

/// Everything that must hold before a broadcast may go out.
async fn ready(state: &AppState, r: &sqlx::sqlite::SqliteRow) -> ApiResult<i64> {
    let s = state.settings().await;
    if s.public_url.is_empty() {
        return Err(bad(
            "set a public URL in Settings first — every broadcast carries an unsubscribe link, and it has to point somewhere recipients can reach",
        ));
    }
    if !s.can_send() {
        return Err(bad("no way to deliver yet — set up a relay or direct delivery in Settings"));
    }
    if r.get::<String, _>("subject").trim().is_empty() {
        return Err(bad("the broadcast has no subject"));
    }
    if r.get::<Option<String>, _>("html").unwrap_or_default().trim().is_empty()
        && r.get::<Option<String>, _>("text").unwrap_or_default().trim().is_empty()
    {
        return Err(bad("the broadcast has no content"));
    }
    let aid = r.get::<Option<i64>, _>("audience_id").ok_or_else(|| bad("choose an audience"))?;
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM contacts WHERE audience_id = ?1 AND unsubscribed = 0
           AND (?2 IS NULL OR EXISTS (SELECT 1 FROM json_each(contacts.tags) WHERE value = ?2))",
    )
    .bind(aid)
    .bind(r.get::<Option<String>, _>("tag"))
    .fetch_one(&state.pool)
    .await?;
    if n == 0 {
        return Err(bad("nobody to send to: the audience (or tag) has no subscribed contacts"));
    }
    Ok(n)
}

pub async fn send(
    _: Auth,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    // An empty body means "now". A body we can't read is an error, never
    // "now": guessing wrong here would mail a whole audience early.
    let body: SendBody = if body.iter().all(u8::is_ascii_whitespace) {
        SendBody { scheduled_at: None }
    } else {
        serde_json::from_slice(&body).map_err(|e| bad(format!("invalid JSON body: {e}")))?
    };
    let r = load(&state, id).await?;
    let status: String = r.get("status");
    if status != "draft" {
        return Err(ApiErr(StatusCode::CONFLICT, format!("this broadcast is already {status}")));
    }
    let audience_size = ready(&state, &r).await?;
    let when = match body.scheduled_at.filter(|s| !s.trim().is_empty()) {
        Some(s) => Some(db::parse_when(&s).map_err(bad)?),
        None => None,
    };
    let next = if when.is_some_and(|t| t > chrono::Utc::now()) { "scheduled" } else { "sending" };
    sqlx::query(
        "UPDATE broadcasts SET status = ?2, scheduled_at = ?3, started_at = CASE WHEN ?2 = 'sending' THEN ?4 END,
             updated_at = ?4 WHERE id = ?1 AND status = 'draft'",
    )
    .bind(id)
    .bind(next)
    .bind(when.map(db::fmt))
    .bind(db::now())
    .execute(&state.pool)
    .await?;
    state.wake_broadcasts.notify_one();
    Ok(Json(json!({ "id": id, "status": next, "recipients": audience_size })))
}

/// Stop a broadcast. Emails already handed off are gone; everything still
/// waiting in the queue is canceled. A scheduled one goes back to draft.
pub async fn cancel(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let status: String = load(&state, id).await?.get("status");
    let next = match status.as_str() {
        "scheduled" => "draft",
        "sending" | "sent" => "canceled",
        other => return Err(ApiErr(StatusCode::CONFLICT, format!("nothing to cancel: it is {other}"))),
    };
    let mut tx = state.pool.begin().await?;
    let stopped = sqlx::query(
        "UPDATE emails SET status = 'canceled', payload = NULL, detail = 'broadcast canceled'
         WHERE broadcast_id = ?1 AND status IN ('queued', 'deferred', 'scheduled')",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    // A sent broadcast with nothing left in the queue went out in full:
    // calling it canceled would be wrong.
    if status == "sent" && stopped == 0 {
        return Err(ApiErr(StatusCode::CONFLICT, "nothing to cancel: every email has already gone out".into()));
    }
    sqlx::query("UPDATE broadcasts SET status = ?2, updated_at = ?3 WHERE id = ?1")
        .bind(id)
        .bind(next)
        .bind(db::now())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({ "id": id, "status": next, "emails_canceled": stopped })))
}

#[derive(Deserialize)]
pub struct TestBody {
    pub to: String,
}

/// One rendered copy to a test address, personalised as the audience's first
/// contact so merge fields show real values.
pub async fn test(
    Auth(key): Auth,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(t): Json<TestBody>,
) -> ApiResult<Json<Value>> {
    let r = load(&state, id).await?;
    let sample = sqlx::query("SELECT email, first_name, last_name, data FROM contacts WHERE audience_id = ?1 ORDER BY id LIMIT 1")
        .bind(r.get::<Option<i64>, _>("audience_id"))
        .fetch_optional(&state.pool)
        .await?;
    let vars = match &sample {
        Some(c) => broadcasts::contact_vars(
            &c.get::<String, _>("email"),
            c.get::<Option<String>, _>("first_name").as_deref(),
            c.get::<Option<String>, _>("last_name").as_deref(),
            &c.get::<String, _>("data"),
        ),
        None => broadcasts::contact_vars(&t.to, Some("Ada"), Some("Lovelace"), "{}"),
    };
    let (subject, html, text) = broadcasts::render(
        &r.get::<String, _>("subject"),
        r.get::<Option<String>, _>("html").as_deref(),
        r.get::<Option<String>, _>("text").as_deref(),
        &vars,
    );
    let base = state.settings().await.public_url;
    let test_link = if base.is_empty() { "#".to_string() } else { format!("{}/u/test", base.trim_end_matches('/')) };
    let html = html.map(|h| h.replace(UNSUBSCRIBE_PLACEHOLDER, &test_link));
    let text = text.map(|t| t.replace(UNSUBSCRIBE_PLACEHOLDER, &test_link));
    let e = NewEmail {
        api_key_id: Some(key),
        from: r.get("from_addr"),
        to: vec![t.to.clone()],
        reply_to: r.get::<Option<String>, _>("reply_to").into_iter().collect(),
        subject: format!("[Test] {subject}"),
        payload: Payload { html, text, ..Default::default() },
        ..Default::default()
    };
    emails::validate(&e).map_err(bad)?;
    let q = emails::enqueue(&state, &e).await?;
    Ok(Json(json!({ "id": q.id, "status": q.status })))
}

#[derive(Deserialize)]
pub struct SuppressionQuery {
    #[serde(default)]
    pub q: Option<String>,
}

pub async fn suppressions(
    _: Auth,
    State(state): State<AppState>,
    Query(q): Query<SuppressionQuery>,
) -> ApiResult<Json<Value>> {
    let like = q.q.as_ref().map(|s| db::like(s));
    let rows = sqlx::query(
        "SELECT email, reason, detail, created_at FROM suppressions WHERE (?1 IS NULL OR email LIKE ?1 ESCAPE '\\')
         ORDER BY created_at DESC LIMIT 1000",
    )
    .bind(&like)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(json!(rows
        .iter()
        .map(|r| json!({
            "email": r.get::<String, _>("email"),
            "reason": r.get::<String, _>("reason"),
            "detail": r.get::<Option<String>, _>("detail"),
            "created_at": r.get::<String, _>("created_at"),
        }))
        .collect::<Vec<_>>())))
}

#[derive(Deserialize)]
pub struct SuppressBody {
    pub email: String,
    #[serde(default)]
    pub reason: Option<String>,
}

pub async fn suppress(_: Auth, State(state): State<AppState>, Json(b): Json<SuppressBody>) -> ApiResult<impl IntoResponse> {
    let email = b.email.trim().to_ascii_lowercase();
    email.parse::<lettre::Address>().map_err(|e| bad(format!("invalid address: {e}")))?;
    sqlx::query(
        "INSERT INTO suppressions (email, reason) VALUES (?1, ?2)
         ON CONFLICT(email) DO UPDATE SET reason = excluded.reason",
    )
    .bind(&email)
    .bind(b.reason.unwrap_or_else(|| "manual".into()))
    .execute(&state.pool)
    .await?;
    Ok((StatusCode::CREATED, Json(json!({ "email": email }))))
}

pub async fn unsuppress(_: Auth, State(state): State<AppState>, Path(email): Path<String>) -> ApiResult<StatusCode> {
    let n = sqlx::query("DELETE FROM suppressions WHERE lower(email) = lower(?1)")
        .bind(email.trim())
        .execute(&state.pool)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(not_found("suppressed address"));
    }
    Ok(StatusCode::NO_CONTENT)
}
