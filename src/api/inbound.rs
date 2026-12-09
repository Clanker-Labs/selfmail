//! Received mail.

use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;

use super::{not_found, ApiResult, Auth};
use crate::{db, inbound, AppState};

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub before: Option<i64>,
    #[serde(default)]
    pub limit: Option<i64>,
}

pub async fn list(_: Auth, State(state): State<AppState>, Query(q): Query<ListQuery>) -> ApiResult<Json<Value>> {
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let like = q.q.as_ref().map(|s| db::like(s));
    let rows = sqlx::query(
        "SELECT id, mail_from, rcpt_to, from_header, subject, size, tls, read, remote_addr, created_at
         FROM inbound_emails
         WHERE (?1 IS NULL OR from_header LIKE ?1 ESCAPE '\\' OR subject LIKE ?1 ESCAPE '\\' OR rcpt_to LIKE ?1 ESCAPE '\\' OR mail_from LIKE ?1 ESCAPE '\\')
           AND (?2 IS NULL OR id < ?2)
         ORDER BY id DESC LIMIT ?3",
    )
    .bind(&like)
    .bind(q.before)
    .bind(limit)
    .fetch_all(&state.pool)
    .await?;
    let data: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<i64, _>("id"),
                "mail_from": r.get::<String, _>("mail_from"),
                "rcpt_to": db::from_json::<Vec<String>>(Some(&r.get::<String, _>("rcpt_to"))),
                "from": r.get::<Option<String>, _>("from_header"),
                "subject": r.get::<Option<String>, _>("subject"),
                "size": r.get::<i64, _>("size"),
                "tls": r.get::<bool, _>("tls"),
                "read": r.get::<bool, _>("read"),
                "remote_addr": r.get::<Option<String>, _>("remote_addr"),
                "created_at": r.get::<String, _>("created_at"),
            })
        })
        .collect();
    let next = if data.len() as i64 == limit { data.last().and_then(|v| v["id"].as_i64()) } else { None };
    Ok(Json(json!({ "data": data, "next_before": next })))
}

async fn raw(state: &AppState, id: i64) -> ApiResult<(Vec<u8>, sqlx::sqlite::SqliteRow)> {
    let r = sqlx::query("SELECT raw, mail_from, rcpt_to, remote_addr, helo, tls, created_at FROM inbound_emails WHERE id = ?1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| not_found("message"))?;
    Ok((r.get("raw"), r))
}

pub async fn show(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let (bytes, r) = raw(&state, id).await?;
    sqlx::query("UPDATE inbound_emails SET read = 1 WHERE id = ?1").bind(id).execute(&state.pool).await?;
    let mut v = inbound::parsed(&bytes);
    v["id"] = json!(id);
    v["mail_from"] = json!(r.get::<String, _>("mail_from"));
    v["rcpt_to"] = json!(db::from_json::<Vec<String>>(Some(&r.get::<String, _>("rcpt_to"))));
    v["remote_addr"] = json!(r.get::<Option<String>, _>("remote_addr"));
    v["helo"] = json!(r.get::<Option<String>, _>("helo"));
    v["tls"] = json!(r.get::<bool, _>("tls"));
    v["created_at"] = json!(r.get::<String, _>("created_at"));
    Ok(Json(v))
}

pub async fn download(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<impl IntoResponse> {
    let (bytes, _) = raw(&state, id).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "message/rfc822".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"message-{id}.eml\"")),
        ],
        bytes,
    ))
}

pub async fn attachment(
    _: Auth,
    State(state): State<AppState>,
    Path((id, n)): Path<(i64, usize)>,
) -> ApiResult<impl IntoResponse> {
    let (bytes, _) = raw(&state, id).await?;
    let (name, ct, data) = inbound::attachment(&bytes, n).ok_or_else(|| not_found("attachment"))?;
    let safe: String = name.chars().filter(|c| !c.is_control() && *c != '"' && *c != '\\').collect();
    Ok((
        [
            (header::CONTENT_TYPE, ct),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{safe}\"")),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
        ],
        data,
    ))
}

pub async fn delete(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    let n = sqlx::query("DELETE FROM inbound_emails WHERE id = ?1").bind(id).execute(&state.pool).await?.rows_affected();
    if n == 0 {
        return Err(not_found("message"));
    }
    Ok(StatusCode::NO_CONTENT)
}
