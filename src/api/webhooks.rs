//! Webhook endpoints: where events are POSTed.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;

use super::{bad, not_found, ApiResult, Auth};
use crate::{db, events, AppState};

fn check_events(evs: &[String]) -> ApiResult<()> {
    if evs.is_empty() {
        return Err(bad("subscribe to at least one event, or \"*\" for all"));
    }
    for e in evs {
        if e != "*" && !events::TYPES.contains(&e.as_str()) {
            return Err(bad(format!("unknown event `{e}` — see GET /v1/events")));
        }
    }
    Ok(())
}

fn check_url(u: &str) -> ApiResult<()> {
    let url = url::Url::parse(u).map_err(|e| bad(format!("not a URL: {e}")))?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(bad("webhook URLs must be http(s)"));
    }
    Ok(())
}

pub async fn event_types(_: Auth) -> Json<Value> {
    Json(json!(events::TYPES))
}

pub async fn list(_: Auth, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let rows = sqlx::query(
        "SELECT w.id, w.url, w.events, w.enabled, w.created_at,
                (SELECT COUNT(*) FROM webhook_deliveries d WHERE d.webhook_id = w.id AND d.status = 'failed') AS failed,
                (SELECT COUNT(*) FROM webhook_deliveries d WHERE d.webhook_id = w.id AND d.status = 'pending') AS pending,
                (SELECT COUNT(*) FROM webhook_deliveries d WHERE d.webhook_id = w.id AND d.status = 'delivered') AS delivered
         FROM webhooks w ORDER BY w.id DESC",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|r| json!({
            "id": r.get::<i64, _>("id"),
            "url": r.get::<String, _>("url"),
            "events": db::from_json::<Vec<String>>(Some(&r.get::<String, _>("events"))),
            "enabled": r.get::<bool, _>("enabled"),
            "created_at": r.get::<String, _>("created_at"),
            "deliveries": { "delivered": r.get::<i64, _>("delivered"), "pending": r.get::<i64, _>("pending"), "failed": r.get::<i64, _>("failed") },
        }))
        .collect::<Vec<_>>())))
}

#[derive(Deserialize)]
pub struct CreateHook {
    pub url: String,
    #[serde(default)]
    pub events: Option<Vec<String>>,
}

pub async fn create(_: Auth, State(state): State<AppState>, Json(h): Json<CreateHook>) -> ApiResult<impl IntoResponse> {
    check_url(&h.url)?;
    let evs = h.events.unwrap_or_else(|| vec!["*".into()]);
    check_events(&evs)?;
    let secret = events::new_secret();
    let id = sqlx::query("INSERT INTO webhooks (url, events, secret) VALUES (?1, ?2, ?3)")
        .bind(h.url.trim())
        .bind(db::to_json(&evs))
        .bind(&secret)
        .execute(&state.pool)
        .await?
        .last_insert_rowid();
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": id,
            "secret": secret,
            "note": "Verify deliveries with this secret (Standard Webhooks). It is shown once.",
        })),
    ))
}

#[derive(Deserialize)]
pub struct UpdateHook {
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub events: Option<Vec<String>>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

pub async fn update(
    _: Auth,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(h): Json<UpdateHook>,
) -> ApiResult<StatusCode> {
    if let Some(u) = &h.url {
        check_url(u)?;
    }
    if let Some(e) = &h.events {
        check_events(e)?;
    }
    let n = sqlx::query(
        "UPDATE webhooks SET url = COALESCE(?2, url), events = COALESCE(?3, events), enabled = COALESCE(?4, enabled)
         WHERE id = ?1",
    )
    .bind(id)
    .bind(h.url.as_deref().map(str::trim))
    .bind(h.events.as_ref().map(db::to_json))
    .bind(h.enabled)
    .execute(&state.pool)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(not_found("webhook"));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    let n = sqlx::query("DELETE FROM webhooks WHERE id = ?1").bind(id).execute(&state.pool).await?.rows_affected();
    if n == 0 {
        return Err(not_found("webhook"));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn deliveries(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let exists: Option<i64> = sqlx::query_scalar("SELECT id FROM webhooks WHERE id = ?1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await?;
    if exists.is_none() {
        return Err(not_found("webhook"));
    }
    let rows = sqlx::query(
        "SELECT id, event_type, status, attempts, response_code, last_error, created_at, delivered_at, next_attempt_at
         FROM webhook_deliveries WHERE webhook_id = ?1 ORDER BY id DESC LIMIT 100",
    )
    .bind(id)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|r| json!({
            "id": r.get::<i64, _>("id"),
            "event": r.get::<String, _>("event_type"),
            "status": r.get::<String, _>("status"),
            "attempts": r.get::<i64, _>("attempts"),
            "response_code": r.get::<Option<i64>, _>("response_code"),
            "error": r.get::<Option<String>, _>("last_error"),
            "created_at": r.get::<String, _>("created_at"),
            "delivered_at": r.get::<Option<String>, _>("delivered_at"),
            "next_attempt_at": r.get::<String, _>("next_attempt_at"),
        }))
        .collect::<Vec<_>>())))
}

/// Send a signed `ping` right now and report what the endpoint said — so a
/// receiver can be checked without waiting for real mail.
pub async fn test(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let r = sqlx::query("SELECT url, secret FROM webhooks WHERE id = ?1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| not_found("webhook"))?;
    let body = json!({ "type": "ping", "created_at": chrono::Utc::now().to_rfc3339(), "data": { "webhook_id": id } })
        .to_string();
    let msg_id = format!("msg_ping_{}", chrono::Utc::now().timestamp_millis());
    let res = events::post(&state.http, &r.get::<String, _>("url"), &r.get::<String, _>("secret"), &msg_id, &body).await;
    Ok(Json(match res {
        Ok(code) => json!({ "ok": true, "status": code }),
        Err((code, err)) => json!({ "ok": false, "status": code, "error": err }),
    }))
}
