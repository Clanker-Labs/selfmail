//! Sending and inspecting emails.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::Row;

use super::{bad, not_found, ApiErr, ApiResult, Auth};
use crate::emails::{self, Attachment, NewEmail, Payload, Tag, COLUMNS};
use crate::{db, templates, AppState};

#[derive(Deserialize)]
#[serde(untagged)]
pub enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

impl OneOrMany {
    fn into_vec(self) -> Vec<String> {
        match self {
            OneOrMany::One(s) if s.trim().is_empty() => vec![],
            OneOrMany::One(s) => vec![s],
            OneOrMany::Many(v) => v,
        }
    }
}

fn list_of(v: Option<OneOrMany>) -> Vec<String> {
    v.map(OneOrMany::into_vec).unwrap_or_default()
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum TemplateRef {
    Id(i64),
    Name(String),
}

/// A send request. Field names follow Resend's so moving an integration over is
/// mostly a matter of changing the base URL.
#[derive(Deserialize)]
pub struct SendRequest {
    #[serde(default)]
    pub from: Option<String>,
    pub to: OneOrMany,
    #[serde(default)]
    pub cc: Option<OneOrMany>,
    #[serde(default)]
    pub bcc: Option<OneOrMany>,
    #[serde(default, alias = "replyTo")]
    pub reply_to: Option<OneOrMany>,
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub html: Option<String>,
    #[serde(default)]
    pub template: Option<TemplateRef>,
    #[serde(default, alias = "template_id")]
    pub template_id: Option<i64>,
    #[serde(default)]
    pub variables: Option<Map<String, Value>>,
    #[serde(default)]
    pub headers: Option<Map<String, Value>>,
    #[serde(default)]
    pub attachments: Option<Vec<Attachment>>,
    #[serde(default)]
    pub tags: Option<Vec<Tag>>,
    #[serde(default, alias = "scheduledAt")]
    pub scheduled_at: Option<String>,
    #[serde(default)]
    pub track_opens: Option<bool>,
    #[serde(default)]
    pub track_clicks: Option<bool>,
}

/// Turn a request into a validated `NewEmail`, rendering a template if one is
/// named. Request fields win over the template's.
async fn prepare(state: &AppState, key_id: i64, req: SendRequest, idem: Option<String>) -> ApiResult<NewEmail> {
    let settings = state.settings().await;
    let vars = req.variables.unwrap_or_default();

    let template_ref = req.template.or(req.template_id.map(TemplateRef::Id));
    // Without a template or variables there is nothing to fill in, and a
    // literal `{{ }}` in the body (a code sample, say) must go out as written.
    let templated = template_ref.is_some() || !vars.is_empty();
    let (t_subject, t_html, t_text) = match template_ref {
        Some(t) => {
            let row = match &t {
                TemplateRef::Id(id) => sqlx::query("SELECT subject, html, text FROM templates WHERE id = ?1").bind(id),
                TemplateRef::Name(n) => sqlx::query("SELECT subject, html, text FROM templates WHERE name = ?1").bind(n),
            }
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(|| bad("no such template"))?;
            (
                Some(row.get::<String, _>("subject")).filter(|s| !s.is_empty()),
                row.get::<Option<String>, _>("html"),
                row.get::<Option<String>, _>("text"),
            )
        }
        None => (None, None, None),
    };

    let subject = req.subject.or(t_subject).unwrap_or_default();
    let html = req.html.or(t_html);
    let text = req.text.or(t_text);
    // Variables work with or without a stored template.
    let (subject, html, text) = if templated {
        (
            templates::render(&subject, &vars, false),
            html.map(|h| templates::render(&h, &vars, true)),
            text.map(|t| templates::render(&t, &vars, false)),
        )
    } else {
        (subject, html, text)
    };

    let mut headers = Vec::new();
    for (k, v) in req.headers.unwrap_or_default() {
        let v = match v {
            Value::String(s) => s,
            other => other.to_string(),
        };
        headers.push((k, v));
    }

    let scheduled_at = match req.scheduled_at.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(s) => Some(db::parse_when(s).map_err(bad)?),
        None => None,
    };

    let e = NewEmail {
        api_key_id: Some(key_id),
        from: req.from.filter(|f| !f.trim().is_empty()).unwrap_or(settings.default_from.clone()),
        to: req.to.into_vec(),
        cc: list_of(req.cc),
        bcc: list_of(req.bcc),
        reply_to: list_of(req.reply_to),
        subject,
        payload: Payload { text, html, headers, attachments: req.attachments.unwrap_or_default() },
        tags: req.tags.unwrap_or_default(),
        scheduled_at,
        idempotency_key: idem,
        track_opens: req.track_opens.unwrap_or(false),
        track_clicks: req.track_clicks.unwrap_or(false),
        ..Default::default()
    };
    emails::validate(&e).map_err(bad)?;
    Ok(e)
}

fn idempotency_key(headers: &HeaderMap) -> ApiResult<Option<String>> {
    match headers.get("idempotency-key").map(|v| v.to_str()) {
        None => Ok(None),
        Some(Ok(v)) if !v.trim().is_empty() && v.len() <= 256 => Ok(Some(v.trim().to_string())),
        Some(_) => Err(bad("Idempotency-Key must be 1–256 visible characters")),
    }
}

pub async fn send(
    Auth(key_id): Auth,
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<SendRequest>,
) -> ApiResult<impl IntoResponse> {
    let idem = idempotency_key(&headers)?;
    let e = prepare(&state, key_id, req, idem).await?;
    let q = emails::enqueue(&state, &e).await?;
    let code = if q.duplicate { StatusCode::OK } else { StatusCode::ACCEPTED };
    Ok((code, Json(json!({ "id": q.id, "status": q.status, "duplicate": q.duplicate }))))
}

/// Up to 100 emails in one call. All are validated before any is queued, so a
/// bad entry fails the whole batch instead of leaving it half sent.
pub async fn batch(
    Auth(key_id): Auth,
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(reqs): Json<Vec<SendRequest>>,
) -> ApiResult<impl IntoResponse> {
    if reqs.is_empty() || reqs.len() > 100 {
        return Err(bad("a batch holds 1 to 100 emails"));
    }
    let idem = idempotency_key(&headers)?;
    let mut prepared = Vec::with_capacity(reqs.len());
    for (i, r) in reqs.into_iter().enumerate() {
        let key = idem.as_ref().map(|k| format!("{k}:{i}"));
        let e = prepare(&state, key_id, r, key)
            .await
            .map_err(|ApiErr(c, m)| ApiErr(c, format!("email {i}: {m}")))?;
        prepared.push(e);
    }
    let mut data = Vec::new();
    for e in &prepared {
        let q = emails::enqueue(&state, e).await?;
        data.push(json!({ "id": q.id, "status": q.status }));
    }
    Ok((StatusCode::ACCEPTED, Json(json!({ "data": data }))))
}

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub broadcast_id: Option<i64>,
    #[serde(default)]
    pub before: Option<i64>,
    #[serde(default)]
    pub limit: Option<i64>,
}

pub async fn list(_: Auth, State(state): State<AppState>, Query(q): Query<ListQuery>) -> ApiResult<Json<Value>> {
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let like = q.q.as_ref().map(|s| db::like(s));
    let rows = sqlx::query_as::<_, emails::EmailRow>(&format!(
        "SELECT {COLUMNS} FROM emails
         WHERE (?1 IS NULL OR status = ?1)
           AND (?2 IS NULL OR to_addrs LIKE ?2 ESCAPE '\\' OR subject LIKE ?2 ESCAPE '\\' OR from_addr LIKE ?2 ESCAPE '\\')
           AND (?3 IS NULL OR broadcast_id = ?3)
           AND (?4 IS NULL OR id < ?4)
         ORDER BY id DESC LIMIT ?5"
    ))
    .bind(&q.status)
    .bind(&like)
    .bind(q.broadcast_id)
    .bind(q.before)
    .bind(limit)
    .fetch_all(&state.pool)
    .await?;
    let next = if rows.len() as i64 == limit { rows.last().map(|r| r.id) } else { None };
    Ok(Json(json!({ "data": rows.iter().map(|r| r.view()).collect::<Vec<_>>(), "next_before": next })))
}

pub async fn show(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let e = emails::get(&state.pool, id).await?.ok_or_else(|| not_found("email"))?;
    let events = sqlx::query("SELECT type, data, created_at FROM email_events WHERE email_id = ?1 ORDER BY id")
        .bind(id)
        .fetch_all(&state.pool)
        .await?
        .into_iter()
        .map(|r| {
            json!({
                "type": r.get::<String, _>("type"),
                "data": serde_json::from_str::<Value>(&r.get::<String, _>("data")).unwrap_or(Value::Null),
                "created_at": r.get::<String, _>("created_at"),
            })
        })
        .collect::<Vec<_>>();
    let mut v = e.view();
    v["events"] = json!(events);
    // While it is still pending the body exists; show it so a scheduled email
    // can be checked before it goes.
    if let Some(p) = e.payload.as_deref().and_then(|p| serde_json::from_str::<Payload>(p).ok()) {
        v["text"] = json!(p.text);
        v["html"] = json!(p.html);
        v["attachments"] = json!(p.attachments.iter().map(|a| &a.filename).collect::<Vec<_>>());
    }
    Ok(Json(v))
}

/// Stop an email that has not gone yet.
pub async fn cancel(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let n = sqlx::query(
        "UPDATE emails SET status = 'canceled', payload = NULL, detail = 'canceled before sending'
         WHERE id = ?1 AND status IN ('scheduled', 'queued', 'deferred')",
    )
    .bind(id)
    .execute(&state.pool)
    .await?
    .rows_affected();
    if n == 0 {
        return match emails::get(&state.pool, id).await? {
            None => Err(not_found("email")),
            Some(e) => Err(ApiErr(StatusCode::CONFLICT, format!("email is already {}", e.status))),
        };
    }
    crate::events::emit_logged(&state, "email.canceled", Some(id), json!({ "email_id": id })).await;
    Ok(Json(json!({ "id": id, "status": "canceled" })))
}

/// Try a deferred email now instead of waiting out its backoff.
pub async fn retry(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let n = sqlx::query("UPDATE emails SET next_attempt_at = ?2 WHERE id = ?1 AND status = 'deferred'")
        .bind(id)
        .bind(db::now())
        .execute(&state.pool)
        .await?
        .rows_affected();
    if n == 0 {
        let exists: Option<i64> = sqlx::query_scalar("SELECT id FROM emails WHERE id = ?1")
            .bind(id)
            .fetch_optional(&state.pool)
            .await?;
        if exists.is_none() {
            return Err(not_found("email"));
        }
        return Err(ApiErr(
            StatusCode::CONFLICT,
            "only a deferred email can be retried — a failed one no longer has its body".into(),
        ));
    }
    state.wake_sender.notify_one();
    Ok(Json(json!({ "id": id, "status": "deferred", "retrying": true })))
}

/// The pre-queue `/v1/messages` shape, for callers written against it.
pub async fn legacy_messages(_: Auth, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let rows = sqlx::query_as::<_, emails::EmailRow>(&format!("SELECT {COLUMNS} FROM emails ORDER BY id DESC LIMIT 200"))
        .fetch_all(&state.pool)
        .await?;
    Ok(Json(json!(rows
        .iter()
        .map(|r| json!({
            "id": r.id,
            "to_addr": r.to().join(", "),
            "subject": r.subject,
            "status": r.status,
            "detail": r.detail,
            "created_at": r.created_at,
        }))
        .collect::<Vec<_>>())))
}
