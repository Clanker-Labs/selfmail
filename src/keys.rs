//! API keys.
//!
//! A key is shown exactly once, at creation. Only a SHA-256 hash is stored, so
//! a leaked database does not hand over working credentials. Verification is
//! constant-time — comparing hashes with `==` leaks their length and content
//! through timing, which is the whole reason `subtle` exists.

use anyhow::Result;
use rand::RngCore;
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool};
use subtle::ConstantTimeEq;

/// Keys are prefixed so they are recognisable in logs and greppable in a leak.
const PREFIX: &str = "smk_";

pub fn generate() -> String {
    let mut raw = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut raw);
    format!("{PREFIX}{}", hex::encode(raw))
}

pub fn hash(key: &str) -> String {
    hex::encode(Sha256::digest(key.as_bytes()))
}

#[derive(Debug, serde::Serialize)]
pub struct ApiKey {
    pub id: i64,
    pub name: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
    pub revoked: bool,
    pub sends: i64,
}

pub async fn create(pool: &SqlitePool, name: &str) -> Result<(ApiKey, String)> {
    let key = generate();
    let digest = hash(&key);
    let id = sqlx::query("INSERT INTO api_keys (name, key_hash) VALUES (?1, ?2)")
        .bind(name)
        .bind(&digest)
        .execute(pool)
        .await?
        .last_insert_rowid();

    Ok((
        ApiKey {
            id,
            name: name.to_string(),
            created_at: chrono::Utc::now().to_rfc3339(),
            last_used_at: None,
            revoked: false,
            sends: 0,
        },
        key,
    ))
}

pub async fn list(pool: &SqlitePool) -> Result<Vec<ApiKey>> {
    let rows = sqlx::query(
        r#"SELECT k.id, k.name, k.created_at, k.last_used_at, k.revoked,
                  (SELECT COUNT(*) FROM emails m WHERE m.api_key_id = k.id) AS sends
           FROM api_keys k ORDER BY k.id DESC"#,
    )
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| ApiKey {
            id: r.get("id"),
            name: r.get("name"),
            created_at: r.get("created_at"),
            last_used_at: r.try_get("last_used_at").ok(),
            revoked: r.get::<i64, _>("revoked") != 0,
            sends: r.get("sends"),
        })
        .collect())
}

pub async fn revoke(pool: &SqlitePool, id: i64) -> Result<bool> {
    let n = sqlx::query("UPDATE api_keys SET revoked = 1 WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await?
        .rows_affected();
    Ok(n > 0)
}

/// Resolve a presented key to its id, or None. Constant-time against every
/// stored hash so a caller cannot learn which prefix was "close".
pub async fn verify(pool: &SqlitePool, presented: &str) -> Result<Option<i64>> {
    let digest = hash(presented);
    let rows = sqlx::query("SELECT id, key_hash FROM api_keys WHERE revoked = 0")
        .fetch_all(pool)
        .await?;

    let mut found: Option<i64> = None;
    for r in rows {
        let stored: String = r.get("key_hash");
        // Check every row rather than breaking early: an early exit would make
        // the response time depend on which key matched.
        if bool::from(stored.as_bytes().ct_eq(digest.as_bytes())) {
            found = Some(r.get("id"));
        }
    }
    if let Some(id) = found {
        sqlx::query("UPDATE api_keys SET last_used_at = CURRENT_TIMESTAMP WHERE id = ?1")
            .bind(id)
            .execute(pool)
            .await?;
    }
    Ok(found)
}

/// Keys that still work. Zero means a fresh install: the platform may mint the
/// first key without presenting one.
pub async fn active_count(pool: &SqlitePool) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT COUNT(*) FROM api_keys WHERE revoked = 0").fetch_one(pool).await?)
}

/// Ensure a bootstrap key exists so a fresh install is usable without opening
/// the dashboard first. Idempotent: if the key already resolves, do nothing.
pub async fn ensure_bootstrap(pool: &SqlitePool, key: &str) -> Result<bool> {
    if verify(pool, key).await?.is_some() {
        return Ok(false);
    }
    // Already there but revoked: leave it revoked. Revoking must stick.
    let inserted = sqlx::query("INSERT OR IGNORE INTO api_keys (name, key_hash) VALUES ('bootstrap', ?1)")
        .bind(hash(key))
        .execute(pool)
        .await?
        .rows_affected()
        > 0;
    if !inserted {
        tracing::warn!("SELFMAIL_BOOTSTRAP_API_KEY was revoked and stays revoked; remove it from the environment");
    }
    Ok(inserted)
}
