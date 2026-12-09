//! The private HTTP surface: the JSON API under /v1 and the platform.
//!
//! Every /v1 route but the setup probe needs an API key, presented as
//! `Authorization: Bearer <key>` or `X-API-Key: <key>`.

mod audiences;
mod broadcasts;
mod domains;
mod emails;
mod inbound;
mod keys;
mod settings;
mod templates;
mod webhooks;

use axum::{
    async_trait,
    extract::{DefaultBodyLimit, FromRequestParts, State},
    http::{request::Parts, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::json;

use crate::AppState;

/// An error as the API reports it: a status and a sentence.
#[derive(Debug)]
pub struct ApiErr(pub StatusCode, pub String);

pub type ApiResult<T> = Result<T, ApiErr>;

impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for ApiErr {
    fn from(e: anyhow::Error) -> Self {
        tracing::error!("internal error: {e:#}");
        ApiErr(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"))
    }
}

impl From<sqlx::Error> for ApiErr {
    fn from(e: sqlx::Error) -> Self {
        anyhow::Error::from(e).into()
    }
}

pub fn bad(msg: impl std::fmt::Display) -> ApiErr {
    ApiErr(StatusCode::BAD_REQUEST, msg.to_string())
}

pub fn not_found(what: &str) -> ApiErr {
    ApiErr(StatusCode::NOT_FOUND, format!("no such {what}"))
}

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

/// A verified API key; its id. Taking this as a handler argument is what makes
/// a route authenticated.
pub struct Auth(pub i64);

#[async_trait]
impl FromRequestParts<AppState> for Auth {
    type Rejection = ApiErr;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Self> {
        let key = presented_key(&parts.headers).ok_or_else(|| {
            ApiErr(
                StatusCode::UNAUTHORIZED,
                "missing API key — send Authorization: Bearer <key> or X-API-Key".into(),
            )
        })?;
        match crate::keys::verify(&state.pool, &key).await? {
            Some(id) => Ok(Auth(id)),
            None => Err(ApiErr(StatusCode::UNAUTHORIZED, "invalid or revoked API key".into())),
        }
    }
}

pub fn router() -> Router<AppState> {
    let v1 = Router::new()
        .route("/setup", get(settings::setup_status))
        .route("/setup/first-key", post(settings::first_key))
        .route("/settings", get(settings::get_settings).put(settings::put_settings))
        .route("/settings/test-relay", post(settings::test_relay))
        .route("/stats", get(settings::stats))
        .route("/send", post(emails::send))
        .route("/emails", get(emails::list).post(emails::send))
        .route("/emails/batch", post(emails::batch))
        .route("/emails/:id", get(emails::show))
        .route("/emails/:id/cancel", post(emails::cancel))
        .route("/emails/:id/retry", post(emails::retry))
        .route("/messages", get(emails::legacy_messages))
        .route("/domains", get(domains::list).post(domains::create))
        .route("/domains/:id", get(domains::show).patch(domains::update).delete(domains::delete))
        .route("/domains/:id/verify", post(domains::verify))
        .route("/domains/:id/zone", get(domains::zone))
        .route("/inbound", get(inbound::list))
        .route("/inbound/:id", get(inbound::show).delete(inbound::delete))
        .route("/inbound/:id/raw", get(inbound::download))
        .route("/inbound/:id/attachments/:n", get(inbound::attachment))
        .route("/audiences", get(audiences::list).post(audiences::create))
        .route("/audiences/:id", axum::routing::patch(audiences::rename).delete(audiences::delete))
        .route("/audiences/:id/contacts", get(audiences::contacts).post(audiences::add_contacts))
        .route(
            "/audiences/:id/contacts/:cid",
            axum::routing::patch(audiences::update_contact).delete(audiences::delete_contact),
        )
        .route("/audiences/:id/tags", get(audiences::tags))
        .route("/audiences/:id/export", get(audiences::export))
        .route("/broadcasts", get(broadcasts::list).post(broadcasts::create))
        .route("/broadcasts/:id", get(broadcasts::show).patch(broadcasts::update).delete(broadcasts::delete))
        .route("/broadcasts/:id/send", post(broadcasts::send))
        .route("/broadcasts/:id/cancel", post(broadcasts::cancel))
        .route("/broadcasts/:id/test", post(broadcasts::test))
        .route("/suppressions", get(broadcasts::suppressions).post(broadcasts::suppress))
        .route("/suppressions/:email", axum::routing::delete(broadcasts::unsuppress))
        .route("/keys", get(keys::list).post(keys::create))
        .route("/keys/:id/revoke", post(keys::revoke))
        .route("/templates", get(templates::list).post(templates::create))
        .route("/templates/render", post(templates::render))
        .route(
            "/templates/:id",
            get(templates::show).put(templates::update).delete(templates::delete),
        )
        .route("/webhooks", get(webhooks::list).post(webhooks::create))
        .route("/webhooks/:id", axum::routing::patch(webhooks::update).delete(webhooks::delete))
        .route("/webhooks/:id/deliveries", get(webhooks::deliveries))
        .route("/webhooks/:id/test", post(webhooks::test))
        .route("/events", get(webhooks::event_types))
        // Attachments arrive base64-encoded inside JSON; 40 MB of attachments
        // is ~54 MB of request.
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024));

    Router::new()
        .route("/health", get(health))
        .nest("/v1", v1)
}

async fn health(State(state): State<AppState>) -> impl IntoResponse {
    let s = state.settings().await;
    Json(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "delivery_mode": s.delivery_mode,
        "can_send": s.can_send(),
        "smtp_configured": !s.smtp_host.is_empty(),
        "smtp_host": s.smtp_host,
    }))
}
