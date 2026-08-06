//! HTTP surface: the send API, key management, and a server-rendered dashboard.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse},
    Json,
};
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::{keys, AppState};

/// Bearer token, or the `X-API-Key` header. Both are common in the wild and
/// supporting each costs nothing.
fn presented_key(headers: &HeaderMap) -> Option<String> {
    if let Some(v) = headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
        return Some(v.trim().to_string());
    }
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|v| v.trim().to_string())
}

async fn authorize(state: &AppState, headers: &HeaderMap) -> Result<i64, (StatusCode, Json<ApiError>)> {
    let key = presented_key(headers).ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(ApiError::new("missing API key — send Authorization: Bearer <key> or X-API-Key")),
        )
    })?;
    match keys::verify(&state.pool, &key).await {
        Ok(Some(id)) => Ok(id),
        Ok(None) => Err((StatusCode::UNAUTHORIZED, Json(ApiError::new("invalid or revoked API key")))),
        Err(e) => Err((StatusCode::INTERNAL_SERVER_ERROR, Json(ApiError::new(e.to_string())))),
    }
}

#[derive(Serialize)]
pub struct ApiError {
    pub error: String,
}
impl ApiError {
    fn new(msg: impl Into<String>) -> Self {
        Self { error: msg.into() }
    }
}

pub async fn health(State(state): State<AppState>) -> impl IntoResponse {
    Json(serde_json::json!({
        "status": "ok",
        "smtp_configured": state.mailer.ready(),
        "smtp_host": state.cfg.smtp_host,
    }))
}

#[derive(Deserialize)]
pub struct SendRequest {
    pub to: String,
    pub subject: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub html: Option<String>,
    #[serde(default)]
    pub from: Option<String>,
}

#[derive(Serialize)]
pub struct SendResponse {
    pub id: i64,
    pub status: String,
    pub detail: String,
}

pub async fn send(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<SendRequest>,
) -> impl IntoResponse {
    let key_id = match authorize(&state, &headers).await {
        Ok(id) => id,
        Err(e) => return e.into_response(),
    };

    let (body, is_html) = match (&req.html, &req.text) {
        (Some(h), _) => (h.clone(), true),
        (None, Some(t)) => (t.clone(), false),
        (None, None) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(ApiError::new("provide either `text` or `html`")),
            )
                .into_response()
        }
    };

    let from = req.from.clone().unwrap_or_else(|| state.cfg.default_from.clone());
    let result = state
        .mailer
        .send(&req.to, &req.subject, &body, is_html, req.from.as_deref())
        .await;

    // Record the attempt either way — a failed send you can't see is worse
    // than one that failed loudly.
    let (status, detail) = match &result {
        Ok(d) => ("sent", d.clone()),
        Err(e) => ("failed", e.to_string()),
    };
    let id = sqlx::query(
        "INSERT INTO messages (api_key_id, to_addr, from_addr, subject, status, detail)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )
    .bind(key_id)
    .bind(&req.to)
    .bind(&from)
    .bind(&req.subject)
    .bind(status)
    .bind(&detail)
    .execute(&state.pool)
    .await
    .map(|r| r.last_insert_rowid())
    .unwrap_or(0);

    match result {
        Ok(detail) => (
            StatusCode::ACCEPTED,
            Json(SendResponse { id, status: "sent".into(), detail }),
        )
            .into_response(),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(ApiError::new(format!("relay refused the message: {e}"))),
        )
            .into_response(),
    }
}

#[derive(Serialize)]
pub struct MessageRow {
    pub id: i64,
    pub to_addr: String,
    pub subject: String,
    pub status: String,
    pub detail: Option<String>,
    pub created_at: String,
}

pub async fn messages(State(state): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    if let Err(e) = authorize(&state, &headers).await {
        return e.into_response();
    }
    match sqlx::query(
        "SELECT id, to_addr, subject, status, detail, created_at
         FROM messages ORDER BY id DESC LIMIT 200",
    )
    .fetch_all(&state.pool)
    .await
    {
        Ok(rows) => Json(
            rows.into_iter()
                .map(|r| MessageRow {
                    id: r.get("id"),
                    to_addr: r.get("to_addr"),
                    subject: r.get("subject"),
                    status: r.get("status"),
                    detail: r.try_get("detail").ok(),
                    created_at: r.get("created_at"),
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(ApiError::new(e.to_string()))).into_response(),
    }
}

#[derive(Deserialize)]
pub struct CreateKeyRequest {
    pub name: String,
}

pub async fn create_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateKeyRequest>,
) -> impl IntoResponse {
    if let Err(e) = authorize(&state, &headers).await {
        return e.into_response();
    }
    match keys::create(&state.pool, &req.name).await {
        Ok((k, plaintext)) => (
            StatusCode::CREATED,
            Json(serde_json::json!({
                "key": k,
                "api_key": plaintext,
                "note": "Copy this now — it is not stored and cannot be shown again.",
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(ApiError::new(e.to_string()))).into_response(),
    }
}

pub async fn list_keys(State(state): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    if let Err(e) = authorize(&state, &headers).await {
        return e.into_response();
    }
    match keys::list(&state.pool).await {
        Ok(k) => Json(k).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(ApiError::new(e.to_string()))).into_response(),
    }
}

pub async fn revoke_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> impl IntoResponse {
    if let Err(e) = authorize(&state, &headers).await {
        return e.into_response();
    }
    match keys::revoke(&state.pool, id).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => (StatusCode::NOT_FOUND, Json(ApiError::new("no such key"))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(ApiError::new(e.to_string()))).into_response(),
    }
}

/// The dashboard is served unauthenticated on purpose: selfmail binds to a
/// private network only, and gating the *page* while the API needs a key adds a
/// login to maintain for no security gain. Every action it performs still
/// carries a key, entered by the operator and kept in the browser session.
pub async fn dashboard(State(state): State<AppState>) -> Html<String> {
    let smtp = if state.mailer.ready() {
        format!("relaying via {}:{}", state.cfg.smtp_host, state.cfg.smtp_port)
    } else {
        "SMTP not configured — set SMTP_HOST".to_string()
    };
    Html(include_str!("dashboard.html").replace("{{SMTP_STATUS}}", &smtp))
}
