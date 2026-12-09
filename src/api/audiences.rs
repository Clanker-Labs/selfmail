//! Audiences and their contacts.

use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::IntoResponse,
    Json,
};
use lettre::Address;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::Row;

use super::{bad, not_found, ApiResult, Auth};
use crate::{db, AppState};

pub async fn list(_: Auth, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let rows = sqlx::query(
        "SELECT a.id, a.name, a.created_at,
                (SELECT COUNT(*) FROM contacts c WHERE c.audience_id = a.id) AS total,
                (SELECT COUNT(*) FROM contacts c WHERE c.audience_id = a.id AND c.unsubscribed = 0) AS subscribed
         FROM audiences a ORDER BY a.name",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(json!(rows
        .iter()
        .map(|r| json!({
            "id": r.get::<i64, _>("id"),
            "name": r.get::<String, _>("name"),
            "contacts": r.get::<i64, _>("total"),
            "subscribed": r.get::<i64, _>("subscribed"),
            "created_at": r.get::<String, _>("created_at"),
        }))
        .collect::<Vec<_>>())))
}

#[derive(Deserialize)]
pub struct AudienceBody {
    pub name: String,
}

pub async fn create(_: Auth, State(state): State<AppState>, Json(b): Json<AudienceBody>) -> ApiResult<impl IntoResponse> {
    if b.name.trim().is_empty() {
        return Err(bad("an audience needs a name"));
    }
    let id = sqlx::query("INSERT INTO audiences (name) VALUES (?1)")
        .bind(b.name.trim())
        .execute(&state.pool)
        .await?
        .last_insert_rowid();
    Ok((StatusCode::CREATED, Json(json!({ "id": id, "name": b.name.trim() }))))
}

pub async fn rename(
    _: Auth,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<AudienceBody>,
) -> ApiResult<StatusCode> {
    if b.name.trim().is_empty() {
        return Err(bad("an audience needs a name"));
    }
    let n = sqlx::query("UPDATE audiences SET name = ?2 WHERE id = ?1")
        .bind(id)
        .bind(b.name.trim())
        .execute(&state.pool)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(not_found("audience"));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    let n = sqlx::query("DELETE FROM audiences WHERE id = ?1").bind(id).execute(&state.pool).await?.rows_affected();
    if n == 0 {
        return Err(not_found("audience"));
    }
    Ok(StatusCode::NO_CONTENT)
}

fn contact_view(r: &sqlx::sqlite::SqliteRow) -> Value {
    json!({
        "id": r.get::<i64, _>("id"),
        "email": r.get::<String, _>("email"),
        "first_name": r.get::<Option<String>, _>("first_name"),
        "last_name": r.get::<Option<String>, _>("last_name"),
        "tags": db::from_json::<Vec<String>>(Some(&r.get::<String, _>("tags"))),
        "data": serde_json::from_str::<Value>(&r.get::<String, _>("data")).unwrap_or(json!({})),
        "unsubscribed": r.get::<bool, _>("unsubscribed"),
        "unsubscribed_at": r.get::<Option<String>, _>("unsubscribed_at"),
        "created_at": r.get::<String, _>("created_at"),
    })
}

#[derive(Deserialize)]
pub struct ContactQuery {
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    /// `subscribed` or `unsubscribed`.
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub before: Option<i64>,
    #[serde(default)]
    pub limit: Option<i64>,
}

const CONTACT_COLUMNS: &str = "id, email, first_name, last_name, tags, data, unsubscribed, unsubscribed_at, created_at";

/// 404 for an audience that doesn't exist, rather than an empty list that
/// looks like an empty audience.
async fn ensure_audience(state: &AppState, aid: i64) -> ApiResult<()> {
    let exists: Option<i64> = sqlx::query_scalar("SELECT id FROM audiences WHERE id = ?1")
        .bind(aid)
        .fetch_optional(&state.pool)
        .await?;
    exists.map(|_| ()).ok_or_else(|| not_found("audience"))
}

pub async fn contacts(
    _: Auth,
    State(state): State<AppState>,
    Path(aid): Path<i64>,
    Query(q): Query<ContactQuery>,
) -> ApiResult<Json<Value>> {
    ensure_audience(&state, aid).await?;
    let limit = q.limit.unwrap_or(100).clamp(1, 1000);
    let like = q.q.as_ref().map(|s| db::like(s));
    let unsub = match q.status.as_deref() {
        Some("subscribed") => Some(false),
        Some("unsubscribed") => Some(true),
        _ => None,
    };
    let rows = sqlx::query(&format!(
        "SELECT {CONTACT_COLUMNS} FROM contacts
         WHERE audience_id = ?1
           AND (?2 IS NULL OR email LIKE ?2 ESCAPE '\\' OR first_name LIKE ?2 ESCAPE '\\' OR last_name LIKE ?2 ESCAPE '\\')
           AND (?3 IS NULL OR EXISTS (SELECT 1 FROM json_each(contacts.tags) WHERE value = ?3))
           AND (?4 IS NULL OR unsubscribed = ?4)
           AND (?5 IS NULL OR id < ?5)
         ORDER BY id DESC LIMIT ?6"
    ))
    .bind(aid)
    .bind(&like)
    .bind(&q.tag)
    .bind(unsub)
    .bind(q.before)
    .bind(limit)
    .fetch_all(&state.pool)
    .await?;
    let data: Vec<Value> = rows.iter().map(contact_view).collect();
    let next = if data.len() as i64 == limit { data.last().and_then(|v| v["id"].as_i64()) } else { None };
    Ok(Json(json!({ "data": data, "next_before": next })))
}

#[derive(Deserialize, Clone)]
pub struct ContactBody {
    pub email: String,
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub last_name: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub data: Option<Map<String, Value>>,
    #[serde(default)]
    pub unsubscribed: Option<bool>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum OneOrMany {
    One(ContactBody),
    Many(Vec<ContactBody>),
}

/// Add contacts — one, or a list for an import. An address already in the
/// audience is updated, not duplicated, and is never silently resubscribed:
/// only an explicit `"unsubscribed": false` does that.
pub async fn add_contacts(
    _: Auth,
    State(state): State<AppState>,
    Path(aid): Path<i64>,
    Json(body): Json<OneOrMany>,
) -> ApiResult<impl IntoResponse> {
    ensure_audience(&state, aid).await?;
    let (list, single) = match body {
        OneOrMany::One(c) => (vec![c], true),
        OneOrMany::Many(v) => (v, false),
    };
    if list.len() > 50_000 {
        return Err(bad("import at most 50,000 contacts per request"));
    }
    let (mut created, mut updated) = (0, 0);
    let mut skipped = Vec::new();
    let mut last_id = None;
    let mut tx = state.pool.begin().await?;
    for c in list {
        let email = c.email.trim().to_ascii_lowercase();
        if let Err(e) = email.parse::<Address>() {
            skipped.push(json!({ "email": c.email, "error": e.to_string() }));
            continue;
        }
        let tags = c.tags.as_deref().map(clean_tags);
        let existing: Option<i64> = sqlx::query_scalar("SELECT id FROM contacts WHERE audience_id = ?1 AND email = ?2")
            .bind(aid)
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await?;
        match existing {
            Some(id) => {
                sqlx::query(
                    "UPDATE contacts SET first_name = COALESCE(?2, first_name), last_name = COALESCE(?3, last_name),
                         tags = COALESCE(?4, tags), data = COALESCE(?5, data),
                         unsubscribed = COALESCE(?6, unsubscribed),
                         unsubscribed_at = CASE WHEN ?6 = 0 THEN NULL WHEN ?6 = 1 THEN COALESCE(unsubscribed_at, ?7) ELSE unsubscribed_at END
                     WHERE id = ?1",
                )
                .bind(id)
                .bind(&c.first_name)
                .bind(&c.last_name)
                .bind(&tags)
                .bind(c.data.as_ref().map(db::to_json))
                .bind(c.unsubscribed)
                .bind(db::now())
                .execute(&mut *tx)
                .await?;
                updated += 1;
                last_id = Some(id);
            }
            None => {
                let unsub = c.unsubscribed.unwrap_or(false);
                let id = sqlx::query(
                    "INSERT INTO contacts (audience_id, email, first_name, last_name, tags, data, unsubscribed, unsubscribed_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                )
                .bind(aid)
                .bind(&email)
                .bind(&c.first_name)
                .bind(&c.last_name)
                .bind(tags.unwrap_or_else(|| "[]".into()))
                .bind(c.data.as_ref().map(db::to_json).unwrap_or_else(|| "{}".into()))
                .bind(unsub)
                .bind(if unsub { Some(db::now()) } else { None })
                .execute(&mut *tx)
                .await?
                .last_insert_rowid();
                created += 1;
                last_id = Some(id);
            }
        }
    }
    tx.commit().await?;
    if single {
        if let Some(e) = skipped.first() {
            return Err(bad(format!("invalid address: {}", e["error"].as_str().unwrap_or(""))));
        }
    }
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": if single { last_id } else { None }, "created": created, "updated": updated, "skipped": skipped })),
    ))
}

#[derive(Deserialize)]
pub struct ContactPatch {
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub last_name: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub data: Option<Map<String, Value>>,
    #[serde(default)]
    pub unsubscribed: Option<bool>,
}

/// Trimmed, non-empty, sorted and unique, as JSON: the same tags always
/// store the same way, so filters and counts match.
fn clean_tags(tags: &[String]) -> String {
    let mut t: Vec<String> = tags.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    t.sort();
    t.dedup();
    db::to_json(&t)
}

pub async fn update_contact(
    _: Auth,
    State(state): State<AppState>,
    Path((aid, cid)): Path<(i64, i64)>,
    Json(p): Json<ContactPatch>,
) -> ApiResult<Json<Value>> {
    let n = sqlx::query(
        "UPDATE contacts SET first_name = COALESCE(?3, first_name), last_name = COALESCE(?4, last_name),
             tags = COALESCE(?5, tags), data = COALESCE(?6, data), unsubscribed = COALESCE(?7, unsubscribed),
             unsubscribed_at = CASE WHEN ?7 = 0 THEN NULL WHEN ?7 = 1 THEN COALESCE(unsubscribed_at, ?8) ELSE unsubscribed_at END
         WHERE id = ?2 AND audience_id = ?1",
    )
    .bind(aid)
    .bind(cid)
    .bind(&p.first_name)
    .bind(&p.last_name)
    .bind(p.tags.as_deref().map(clean_tags))
    .bind(p.data.as_ref().map(db::to_json))
    .bind(p.unsubscribed)
    .bind(db::now())
    .execute(&state.pool)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(not_found("contact"));
    }
    let r = sqlx::query(&format!("SELECT {CONTACT_COLUMNS} FROM contacts WHERE id = ?1"))
        .bind(cid)
        .fetch_one(&state.pool)
        .await?;
    Ok(Json(contact_view(&r)))
}

pub async fn delete_contact(
    _: Auth,
    State(state): State<AppState>,
    Path((aid, cid)): Path<(i64, i64)>,
) -> ApiResult<StatusCode> {
    let n = sqlx::query("DELETE FROM contacts WHERE id = ?2 AND audience_id = ?1")
        .bind(aid)
        .bind(cid)
        .execute(&state.pool)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(not_found("contact"));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Tags in use in an audience, with how many subscribed contacts carry each —
/// what a broadcast can target.
pub async fn tags(_: Auth, State(state): State<AppState>, Path(aid): Path<i64>) -> ApiResult<Json<Value>> {
    ensure_audience(&state, aid).await?;
    let rows = sqlx::query(
        "SELECT t.value AS tag, COUNT(*) AS n FROM contacts c, json_each(c.tags) t
         WHERE c.audience_id = ?1 AND c.unsubscribed = 0 GROUP BY t.value ORDER BY t.value",
    )
    .bind(aid)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(json!(rows
        .iter()
        .map(|r| json!({ "tag": r.get::<String, _>("tag"), "subscribed": r.get::<i64, _>("n") }))
        .collect::<Vec<_>>())))
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// The whole audience as CSV — your list is yours to take elsewhere.
pub async fn export(_: Auth, State(state): State<AppState>, Path(aid): Path<i64>) -> ApiResult<impl IntoResponse> {
    ensure_audience(&state, aid).await?;
    let rows = sqlx::query(&format!("SELECT {CONTACT_COLUMNS} FROM contacts WHERE audience_id = ?1 ORDER BY id"))
        .bind(aid)
        .fetch_all(&state.pool)
        .await?;
    let mut out = String::from("email,first_name,last_name,tags,unsubscribed,created_at\n");
    for r in &rows {
        let tags: Vec<String> = db::from_json(Some(&r.get::<String, _>("tags")));
        out.push_str(
            &[
                csv_field(&r.get::<String, _>("email")),
                csv_field(&r.get::<Option<String>, _>("first_name").unwrap_or_default()),
                csv_field(&r.get::<Option<String>, _>("last_name").unwrap_or_default()),
                csv_field(&tags.join(";")),
                r.get::<bool, _>("unsubscribed").to_string(),
                r.get::<String, _>("created_at"),
            ]
            .join(","),
        );
        out.push('\n');
    }
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"audience-{aid}.csv\"")),
        ],
        out,
    ))
}
