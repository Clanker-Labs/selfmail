//! API key management.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use serde_json::json;

use super::{bad, not_found, ApiResult, Auth};
use crate::{keys, AppState};

#[derive(Deserialize)]
pub struct CreateKey {
    pub name: String,
}

pub async fn create(_: Auth, State(state): State<AppState>, Json(req): Json<CreateKey>) -> ApiResult<impl IntoResponse> {
    if req.name.trim().is_empty() {
        return Err(bad("a key needs a name"));
    }
    let (k, plaintext) = keys::create(&state.pool, req.name.trim()).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "key": k,
            "api_key": plaintext,
            "note": "Copy this now — it is not stored and cannot be shown again.",
        })),
    ))
}

pub async fn list(_: Auth, State(state): State<AppState>) -> ApiResult<impl IntoResponse> {
    Ok(Json(keys::list(&state.pool).await?))
}

pub async fn revoke(Auth(me): Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<impl IntoResponse> {
    // Revoking the key you are holding locks you out of your own platform.
    if me == id && keys::active_count(&state.pool).await? <= 1 {
        return Err(bad("this is the last working key — create another before revoking it"));
    }
    if keys::revoke(&state.pool, id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(not_found("key"))
    }
}
