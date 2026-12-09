//! Settings, first-run setup and the overview numbers.

use axum::{extract::State, http::StatusCode, response::IntoResponse, Json};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::Row;

use super::{bad, ApiErr, ApiResult, Auth};
use crate::{delivery::relay, keys, settings, AppState};

/// Unauthenticated on purpose: the platform needs to know, before it has a key,
/// whether this is a fresh install. It reveals nothing a key would protect.
pub async fn setup_status(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let s = state.settings().await;
    Ok(Json(json!({
        "has_keys": keys::active_count(&state.pool).await? > 0,
        "setup_complete": s.setup_complete,
        "can_send": s.can_send(),
        "delivery_mode": s.delivery_mode,
        "version": env!("CARGO_PKG_VERSION"),
    })))
}

#[derive(Deserialize)]
pub struct FirstKey {
    #[serde(default)]
    pub name: Option<String>,
}

/// Mint the very first key without presenting one — only while no working key
/// exists. The check and the insert are one statement, so two browsers racing
/// through setup cannot both win.
pub async fn first_key(State(state): State<AppState>, Json(req): Json<FirstKey>) -> ApiResult<impl IntoResponse> {
    let key = keys::generate();
    let name = req.name.unwrap_or_else(|| "admin".into());
    let n = sqlx::query(
        "INSERT INTO api_keys (name, key_hash)
         SELECT ?1, ?2 WHERE NOT EXISTS (SELECT 1 FROM api_keys WHERE revoked = 0)",
    )
    .bind(&name)
    .bind(keys::hash(&key))
    .execute(&state.pool)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(ApiErr(
            StatusCode::FORBIDDEN,
            "a key already exists — sign in with it (the bootstrap key is in .env)".into(),
        ));
    }
    Ok((
        StatusCode::CREATED,
        Json(json!({ "api_key": key, "name": name, "note": "Copy this now — it is not stored and cannot be shown again." })),
    ))
}

pub async fn get_settings(_: Auth, State(state): State<AppState>) -> Json<Value> {
    Json(state.settings().await.redacted())
}

pub async fn put_settings(
    _: Auth,
    State(state): State<AppState>,
    Json(patch): Json<Map<String, Value>>,
) -> ApiResult<Json<Value>> {
    let mut patch = patch;
    // The platform sends an empty password field to mean "leave it alone".
    if patch.get("smtp_password").is_some_and(|v| v.as_str() == Some("")) {
        patch.remove("smtp_password");
    }
    let next = settings::update(&state.pool, &patch).await.map_err(bad)?;
    *state.settings.write().await = next.clone();
    state.wake_sender.notify_one();
    Ok(Json(next.redacted()))
}

#[derive(Deserialize, Default)]
pub struct TestRelay {
    #[serde(flatten)]
    pub overrides: Map<String, Value>,
}

/// Try the relay with the saved settings, or with unsaved ones from the form —
/// so the wizard can check credentials before committing them.
pub async fn test_relay(
    _: Auth,
    State(state): State<AppState>,
    body: Option<Json<TestRelay>>,
) -> ApiResult<Json<Value>> {
    let mut s = state.settings().await;
    if let Some(Json(t)) = body {
        let o = &t.overrides;
        if let Some(v) = o.get("smtp_host").and_then(Value::as_str) {
            s.smtp_host = v.trim().to_string();
        }
        if let Some(v) = o.get("smtp_port").and_then(Value::as_u64) {
            s.smtp_port = u16::try_from(v).ok().filter(|p| *p > 0).ok_or_else(|| bad("smtp_port must be 1-65535"))?;
        }
        if let Some(v) = o.get("smtp_username").and_then(Value::as_str) {
            s.smtp_username = v.to_string();
        }
        if let Some(v) = o.get("smtp_password").and_then(Value::as_str).filter(|v| !v.is_empty()) {
            s.smtp_password = v.to_string();
        }
        if let Some(v) = o.get("smtp_insecure").and_then(Value::as_bool) {
            s.smtp_insecure = v;
        }
    }
    match relay::test(&s).await {
        Ok(()) => Ok(Json(json!({ "ok": true, "detail": format!("connected to {}:{}", s.smtp_host, s.smtp_port) }))),
        Err(e) => Ok(Json(json!({ "ok": false, "detail": format!("{e:#}") }))),
    }
}

/// The overview page in one call.
pub async fn stats(_: Auth, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let pool = &state.pool;
    let by_status = sqlx::query(
        "SELECT status, COUNT(*) AS n FROM emails WHERE created_at >= datetime('now', '-30 days') GROUP BY status",
    )
    .fetch_all(pool)
    .await?;
    let mut statuses = Map::new();
    for r in by_status {
        statuses.insert(r.get("status"), json!(r.get::<i64, _>("n")));
    }
    let daily = sqlx::query(
        "SELECT substr(created_at, 1, 10) AS day,
                SUM(status IN ('sent', 'delivered')) AS ok,
                SUM(status IN ('failed', 'bounced')) AS bad,
                SUM(opens > 0) AS opened
         FROM emails WHERE created_at >= datetime('now', '-14 days')
         GROUP BY day ORDER BY day",
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| {
        json!({
            "day": r.get::<String, _>("day"),
            "delivered": r.get::<i64, _>("ok"),
            "failed": r.get::<i64, _>("bad"),
            "opened": r.get::<i64, _>("opened"),
        })
    })
    .collect::<Vec<_>>();
    let scalar = |sql: &'static str| async move {
        sqlx::query_scalar::<_, i64>(sql).fetch_one(pool).await.unwrap_or(0)
    };
    Ok(Json(json!({
        "last_30_days": statuses,
        "daily": daily,
        "queue": scalar("SELECT COUNT(*) FROM emails WHERE status IN ('queued', 'deferred', 'sending')").await,
        "scheduled": scalar("SELECT COUNT(*) FROM emails WHERE status = 'scheduled'").await,
        "inbound_7_days": scalar("SELECT COUNT(*) FROM inbound_emails WHERE created_at >= datetime('now', '-7 days')").await,
        "inbound_unread": scalar("SELECT COUNT(*) FROM inbound_emails WHERE read = 0").await,
        "domains": scalar("SELECT COUNT(*) FROM domains").await,
        "domains_verified": scalar("SELECT COUNT(*) FROM domains WHERE spf_ok = 1 AND dkim_ok = 1").await,
        "contacts": scalar("SELECT COUNT(*) FROM contacts WHERE unsubscribed = 0").await,
        "audiences": scalar("SELECT COUNT(*) FROM audiences").await,
        "broadcasts_sent": scalar("SELECT COUNT(*) FROM broadcasts WHERE status IN ('sending', 'sent')").await,
        "suppressed": scalar("SELECT COUNT(*) FROM suppressions").await,
        "webhook_failures": scalar("SELECT COUNT(*) FROM webhook_deliveries WHERE status = 'failed' AND created_at >= datetime('now', '-7 days')").await,
    })))
}
