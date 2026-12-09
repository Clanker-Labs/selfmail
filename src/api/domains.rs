//! Domains: DKIM keys, the DNS records to publish, and checking them.

use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{bad, not_found, ApiErr, ApiResult, Auth};
use crate::{db, dkim, dns, AppState};

#[derive(sqlx::FromRow)]
pub struct DomainRow {
    pub id: i64,
    pub name: String,
    pub dkim_selector: String,
    pub dkim_public_key: String,
    pub inbound: bool,
    pub spf_ok: bool,
    pub dkim_ok: bool,
    pub dmarc_ok: bool,
    pub mx_ok: bool,
    pub last_checked_at: Option<String>,
    pub verified_at: Option<String>,
    pub created_at: String,
}

const SELECT: &str = "SELECT id, name, dkim_selector, dkim_public_key, inbound, spf_ok, dkim_ok, dmarc_ok, mx_ok, \
    last_checked_at, verified_at, created_at FROM domains";

impl DomainRow {
    fn keys(&self) -> dns::DomainKeys<'_> {
        dns::DomainKeys {
            name: &self.name,
            selector: &self.dkim_selector,
            public_key: &self.dkim_public_key,
            inbound: self.inbound,
        }
    }

    fn view(&self, records: Vec<dns::Record>) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            // Verified = receivers can authenticate mail from it. DMARC and MX
            // are recommended, not required.
            "status": if self.spf_ok && self.dkim_ok { "verified" } else { "pending" },
            "inbound": self.inbound,
            "checks": { "spf": self.spf_ok, "dkim": self.dkim_ok, "dmarc": self.dmarc_ok, "mx": self.mx_ok },
            "dkim_selector": self.dkim_selector,
            "records": records,
            "last_checked_at": self.last_checked_at,
            "verified_at": self.verified_at,
            "created_at": self.created_at,
        })
    }
}

async fn load(state: &AppState, id: i64) -> ApiResult<DomainRow> {
    sqlx::query_as::<_, DomainRow>(&format!("{SELECT} WHERE id = ?1"))
        .bind(id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| not_found("domain"))
}

fn valid_domain(name: &str) -> bool {
    let labels: Vec<&str> = name.split('.').collect();
    labels.len() >= 2
        && name.len() <= 253
        && labels.iter().all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

pub async fn list(_: Auth, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let s = state.settings().await;
    let rows = sqlx::query_as::<_, DomainRow>(&format!("{SELECT} ORDER BY name")).fetch_all(&state.pool).await?;
    Ok(Json(json!(rows
        .iter()
        .map(|d| {
            let mut recs = dns::records(&d.keys(), &s);
            for r in recs.iter_mut() {
                r.ok = match r.purpose.split(' ').next().unwrap_or("") {
                    "DKIM" => d.dkim_ok,
                    "SPF" => d.spf_ok,
                    "DMARC" => d.dmarc_ok,
                    "MX" => d.mx_ok,
                    _ => false,
                };
            }
            d.view(recs)
        })
        .collect::<Vec<_>>())))
}

#[derive(Deserialize)]
pub struct CreateDomain {
    pub name: String,
    #[serde(default)]
    pub inbound: Option<bool>,
}

pub async fn create(_: Auth, State(state): State<AppState>, Json(req): Json<CreateDomain>) -> ApiResult<impl IntoResponse> {
    let name = req.name.trim().trim_end_matches('.').to_ascii_lowercase();
    if !valid_domain(&name) {
        return Err(bad(format!("\"{name}\" is not a domain name")));
    }
    // RSA key generation takes a moment; keep it off the async threads.
    let (private, public) = tokio::task::spawn_blocking(dkim::generate)
        .await
        .map_err(|e| anyhow::anyhow!(e))??;
    let id = sqlx::query(
        "INSERT INTO domains (name, dkim_selector, dkim_private_key, dkim_public_key, inbound)
         VALUES (?1, 'selfmail', ?2, ?3, ?4)",
    )
    .bind(&name)
    .bind(&private)
    .bind(&public)
    .bind(req.inbound.unwrap_or(true))
    .execute(&state.pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            ApiErr(StatusCode::CONFLICT, format!("{name} is already set up"))
        }
        _ => e.into(),
    })?
    .last_insert_rowid();
    // The domain exists now whatever DNS says. If the first check times
    // out, return it unchecked rather than an error for something created.
    let view = match verify_inner(&state, id).await {
        Ok(v) => v,
        Err(ApiErr(StatusCode::GATEWAY_TIMEOUT, _)) => stored_view(&state, id).await?,
        Err(e) => return Err(e),
    };
    Ok((StatusCode::CREATED, Json(view)))
}

pub async fn show(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    Ok(Json(stored_view(&state, id).await?))
}

/// The view from the last check's stored results, without looking up DNS.
async fn stored_view(state: &AppState, id: i64) -> ApiResult<Value> {
    let d = load(state, id).await?;
    let s = state.settings().await;
    let mut recs = dns::records(&d.keys(), &s);
    for r in recs.iter_mut() {
        r.ok = match r.purpose.split(' ').next().unwrap_or("") {
            "DKIM" => d.dkim_ok,
            "SPF" => d.spf_ok,
            "DMARC" => d.dmarc_ok,
            "MX" => d.mx_ok,
            _ => false,
        };
    }
    Ok(d.view(recs))
}

async fn verify_inner(state: &AppState, id: i64) -> ApiResult<Value> {
    let d = load(state, id).await?;
    let s = state.settings().await;
    let check = tokio::time::timeout(std::time::Duration::from_secs(20), dns::check(&state.resolver, &d.keys(), &s))
        .await
        .map_err(|_| ApiErr(StatusCode::GATEWAY_TIMEOUT, "DNS lookups timed out — try again".into()))?;
    let verified = check.spf && check.dkim;
    sqlx::query(
        "UPDATE domains SET spf_ok = ?2, dkim_ok = ?3, dmarc_ok = ?4, mx_ok = ?5, last_checked_at = ?6,
             verified_at = CASE WHEN ?7 THEN COALESCE(verified_at, ?6) ELSE NULL END
         WHERE id = ?1",
    )
    .bind(id)
    .bind(check.spf)
    .bind(check.dkim)
    .bind(check.dmarc)
    .bind(check.mx)
    .bind(db::now())
    .bind(verified)
    .execute(&state.pool)
    .await?;
    let d = load(state, id).await?;
    Ok(d.view(check.records))
}

pub async fn verify(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    Ok(Json(verify_inner(&state, id).await?))
}

#[derive(Deserialize)]
pub struct UpdateDomain {
    pub inbound: bool,
}

pub async fn update(
    _: Auth,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<UpdateDomain>,
) -> ApiResult<StatusCode> {
    let n = sqlx::query("UPDATE domains SET inbound = ?2 WHERE id = ?1")
        .bind(id)
        .bind(req.inbound)
        .execute(&state.pool)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(not_found("domain"));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    let n = sqlx::query("DELETE FROM domains WHERE id = ?1").bind(id).execute(&state.pool).await?.rows_affected();
    if n == 0 {
        return Err(not_found("domain"));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// The records as a BIND zone file, for one-click import at most DNS hosts.
pub async fn zone(_: Auth, State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<impl IntoResponse> {
    let d = load(&state, id).await?;
    let s = state.settings().await;
    let body = dns::zone_file(&dns::records(&d.keys(), &s));
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{}.zone\"", d.name)),
        ],
        body,
    ))
}
