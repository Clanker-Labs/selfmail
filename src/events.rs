//! Events and webhooks.
//!
//! Something happens (an email is delivered, opened, received…) → `emit` writes
//! it to the email's timeline and queues one delivery per subscribed webhook.
//! A worker POSTs them with retries.
//!
//! Deliveries are signed per the Standard Webhooks spec (the scheme Svix and
//! Resend use): headers `webhook-id`, `webhook-timestamp`, `webhook-signature:
//! v1,<base64 HMAC-SHA256 of "id.timestamp.body">`, keyed with the base64 part
//! of a `whsec_…` secret. Any Standard Webhooks library verifies them as-is.

use anyhow::Result;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde_json::{json, Value};
use sha2::Sha256;
use sqlx::Row;
use std::time::Duration;

use crate::{db, AppState};

/// Every event type selfmail emits. Webhooks subscribe to a subset or `*`.
pub const TYPES: &[&str] = &[
    "email.queued",
    "email.scheduled",
    "email.canceled",
    "email.sent",
    "email.delivered",
    "email.deferred",
    "email.bounced",
    "email.failed",
    "email.suppressed",
    "email.opened",
    "email.clicked",
    "email.received",
    "contact.unsubscribed",
];

/// Backoff between webhook attempts, in seconds. ~1 day in total, then give up.
const BACKOFF: &[i64] = &[10, 60, 300, 1800, 7200, 21600, 43200];

pub fn new_secret() -> String {
    let mut raw = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut raw);
    format!("whsec_{}", B64.encode(raw))
}

/// `v1,<sig>` for a payload, per Standard Webhooks.
pub fn sign(secret: &str, msg_id: &str, timestamp: i64, body: &str) -> String {
    let key = B64
        .decode(secret.trim_start_matches("whsec_"))
        .unwrap_or_else(|_| secret.as_bytes().to_vec());
    let mut mac = Hmac::<Sha256>::new_from_slice(&key).expect("hmac takes any key length");
    mac.update(format!("{msg_id}.{timestamp}.{body}").as_bytes());
    format!("v1,{}", B64.encode(mac.finalize().into_bytes()))
}

/// Record an event and queue it for every webhook that wants it.
/// `email_id` attaches it to an email's timeline.
pub async fn emit(state: &AppState, kind: &str, email_id: Option<i64>, data: Value) -> Result<()> {
    if let Some(id) = email_id {
        sqlx::query("INSERT INTO email_events (email_id, type, data) VALUES (?1, ?2, ?3)")
            .bind(id)
            .bind(kind)
            .bind(data.to_string())
            .execute(&state.pool)
            .await?;
    }
    let hooks = sqlx::query("SELECT id, events FROM webhooks WHERE enabled = 1")
        .fetch_all(&state.pool)
        .await?;
    let payload = json!({ "type": kind, "created_at": chrono::Utc::now().to_rfc3339(), "data": data });
    let mut queued = false;
    for h in hooks {
        let events: Vec<String> = db::from_json(h.try_get::<String, _>("events").ok().as_deref());
        if events.iter().any(|e| e == "*" || e == kind) {
            sqlx::query("INSERT INTO webhook_deliveries (webhook_id, event_type, payload) VALUES (?1, ?2, ?3)")
                .bind(h.get::<i64, _>("id"))
                .bind(kind)
                .bind(payload.to_string())
                .execute(&state.pool)
                .await?;
            queued = true;
        }
    }
    if queued {
        state.wake_webhooks.notify_one();
    }
    Ok(())
}

/// Log-and-continue wrapper: losing a webhook is bad, failing the thing that
/// caused it (a delivery, an inbound message) because of it is worse.
pub async fn emit_logged(state: &AppState, kind: &str, email_id: Option<i64>, data: Value) {
    if let Err(e) = emit(state, kind, email_id, data).await {
        tracing::error!("could not record event {kind}: {e:#}");
    }
}

pub async fn worker(state: AppState) {
    loop {
        if let Err(e) = tick(&state).await {
            tracing::error!("webhook worker: {e:#}");
        }
        tokio::select! {
            _ = state.wake_webhooks.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
        }
    }
}

async fn tick(state: &AppState) -> Result<()> {
    let due = sqlx::query(
        "SELECT d.id, d.payload, d.attempts, d.event_type, w.url, w.secret
         FROM webhook_deliveries d JOIN webhooks w ON w.id = d.webhook_id
         WHERE d.status = 'pending' AND d.next_attempt_at <= ?1 AND w.enabled = 1
         ORDER BY d.id LIMIT 50",
    )
    .bind(db::now())
    .fetch_all(&state.pool)
    .await?;

    let mut set = tokio::task::JoinSet::new();
    for row in due {
        let state = state.clone();
        set.spawn(async move {
            let id: i64 = row.get("id");
            let attempts: i64 = row.get::<i64, _>("attempts") + 1;
            let url: String = row.get("url");
            let secret: String = row.get("secret");
            let body: String = row.get("payload");
            let result = post(&state.http, &url, &secret, &format!("msg_{id}"), &body).await;
            let q = match result {
                Ok(code) => sqlx::query(
                    "UPDATE webhook_deliveries SET status = 'delivered', attempts = ?2, response_code = ?3,
                     last_error = NULL, delivered_at = ?4 WHERE id = ?1",
                )
                .bind(id)
                .bind(attempts)
                .bind(code as i64)
                .bind(db::now()),
                Err((code, err)) => {
                    let (status, next) = match BACKOFF.get(attempts as usize - 1) {
                        Some(secs) => ("pending", db::in_secs(*secs)),
                        None => ("failed", db::now()),
                    };
                    sqlx::query(
                        "UPDATE webhook_deliveries SET status = ?2, attempts = ?3, response_code = ?4,
                         last_error = ?5, next_attempt_at = ?6 WHERE id = ?1",
                    )
                    .bind(id)
                    .bind(status)
                    .bind(attempts)
                    .bind(code.map(|c| c as i64))
                    .bind(err)
                    .bind(next)
                }
            };
            if let Err(e) = q.execute(&state.pool).await {
                tracing::error!("webhook delivery {id}: could not record result: {e}");
            }
        });
    }
    while set.join_next().await.is_some() {}
    Ok(())
}

/// POST one signed delivery. Any 2xx is success.
pub async fn post(
    http: &reqwest::Client,
    url: &str,
    secret: &str,
    msg_id: &str,
    body: &str,
) -> std::result::Result<u16, (Option<u16>, String)> {
    let ts = chrono::Utc::now().timestamp();
    let res = http
        .post(url)
        .header("content-type", "application/json")
        .header("user-agent", "selfmail-webhooks")
        .header("webhook-id", msg_id)
        .header("webhook-timestamp", ts.to_string())
        .header("webhook-signature", sign(secret, msg_id, ts, body))
        .body(body.to_string())
        .timeout(Duration::from_secs(15))
        .send()
        .await;
    match res {
        Ok(r) if r.status().is_success() => Ok(r.status().as_u16()),
        Ok(r) => {
            let code = r.status().as_u16();
            let text: String = r.text().await.unwrap_or_default().chars().take(300).collect();
            Err((Some(code), format!("HTTP {code}: {text}")))
        }
        Err(e) => Err((None, e.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The worked example from the Standard Webhooks spec, so a signature that
    /// verifies here verifies in every library that implements it.
    #[test]
    fn matches_standard_webhooks_reference() {
        let sig = sign(
            "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw",
            "msg_p5jXN8AQM9LWM0D4loKWxJek",
            1614265330,
            r#"{"test": 2432232314}"#,
        );
        assert_eq!(sig, "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE=");
    }
}
