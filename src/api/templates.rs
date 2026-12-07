//! Stored templates.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::{bad, not_found, ApiErr, ApiResult, Auth};
use crate::{db, templates, AppState};

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    name: String,
    subject: String,
    html: Option<String>,
    text: Option<String>,
    created_at: String,
    updated_at: String,
}

impl Row {
    fn view(&self) -> Value {
        let mut vars = templates::variables(&self.subject);
        for v in templates::variables(self.html.as_deref().unwrap_or(""))
            .into_iter()
            .chain(templates::variables(self.text.as_deref().unwrap_or("")))
        {
            if !vars.contains(&v) {
                vars.push(v);
            }
        }
        json!({
            "id": self.id, "name": self.name, "subject": self.subject, "html": self.html, "text": self.text,
            "variables": vars, "created_at": self.created_at, "updated_at": self.updated_at,
        })
    }
}

#[derive(Deserialize)]
pub struct TemplateBody {
    pub name: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub html: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
}

fn check(t: &TemplateBody) -> ApiResult<()> {
    if t.name.trim().is_empty() {
        return Err(bad("a template needs a name"));
    }
    if t.html.as_deref().unwrap_or("").is_empty() && t.text.as_deref().unwrap_or("").is_empty() {
        return Err(bad("a template needs `html` or `text`"));
    }
    Ok(())
}

fn conflict(e: sqlx::Error) -> ApiErr {
    match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            ApiErr(StatusCode::CONFLICT, "a template with that name already exists".into())
        }
        _ => e.into(),
    }
}

const SELECT: &str = "SELECT id, name, subject, html, text, created_at, updated_at FROM templates";

pub async fn list(_: Auth, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let rows = sqlx::query_as::<_, Row>(&format!("{SELECT} ORDER BY name")).fetch_all(&state.pool).await?;
    Ok(Json(json!(rows.iter().map(Row::view).collect::<Vec<_>>())))
}

pub async fn show(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let r = sqlx::query_as::<_, Row>(&format!("{SELECT} WHERE id = ?1"))
        .bind(id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| not_found("template"))?;
    Ok(Json(r.view()))
}

pub async fn create(_: Auth, State(state): State<AppState>, Json(t): Json<TemplateBody>) -> ApiResult<impl IntoResponse> {
    check(&t)?;
    let id = sqlx::query("INSERT INTO templates (name, subject, html, text) VALUES (?1, ?2, ?3, ?4)")
        .bind(t.name.trim())
        .bind(&t.subject)
        .bind(&t.html)
        .bind(&t.text)
        .execute(&state.pool)
        .await
        .map_err(conflict)?
        .last_insert_rowid();
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

pub async fn update(
    _: Auth,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(t): Json<TemplateBody>,
) -> ApiResult<Json<Value>> {
    check(&t)?;
    let n = sqlx::query(
        "UPDATE templates SET name = ?2, subject = ?3, html = ?4, text = ?5, updated_at = ?6 WHERE id = ?1",
    )
    .bind(id)
    .bind(t.name.trim())
    .bind(&t.subject)
    .bind(&t.html)
    .bind(&t.text)
    .bind(db::now())
    .execute(&state.pool)
    .await
    .map_err(conflict)?
    .rows_affected();
    if n == 0 {
        return Err(not_found("template"));
    }
    Ok(Json(json!({ "id": id })))
}

pub async fn delete(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    let n = sqlx::query("DELETE FROM templates WHERE id = ?1").bind(id).execute(&state.pool).await?.rows_affected();
    if n == 0 {
        return Err(not_found("template"));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct RenderBody {
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub html: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub variables: Map<String, Value>,
}

/// Render without sending — the platform's live preview uses the same engine
/// as a real send, so what you see is what goes out.
pub async fn render(_: Auth, Json(b): Json<RenderBody>) -> Json<Value> {
    Json(json!({
        "subject": templates::render(&b.subject, &b.variables, false),
        "html": b.html.map(|h| templates::render(&h, &b.variables, true)),
        "text": b.text.map(|t| templates::render(&t, &b.variables, false)),
    }))
}
