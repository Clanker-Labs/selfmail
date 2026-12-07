//! Runtime settings: what an operator tunes, editable from the platform.
//!
//! Resolution order, per field: a value saved from the platform, else the env
//! var, else a default. So an existing env-configured install keeps working
//! untouched, and the platform can override any of it without a restart.

use anyhow::{anyhow, bail, Result};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::{Row, SqlitePool};

use crate::config::env_opt;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    /// `relay`: hand everything to an upstream SMTP host (the safe default —
    /// mail from a residential IP is silently dropped by large providers).
    /// `direct`: be the MTA — look up each recipient's MX and deliver there.
    pub delivery_mode: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_username: String,
    pub smtp_password: String,
    /// Accept an untrusted relay certificate. For a LAN relay you control,
    /// never for anything on the internet.
    pub smtp_insecure: bool,
    pub default_from: String,
    /// This server's fully-qualified name: the HELO name, the target of your
    /// domains' MX records, and the right-hand side of Message-IDs.
    pub hostname: String,
    /// Base URL of the public listener, as recipients reach it. Tracking and
    /// unsubscribe links are built from it; without it they are left out.
    pub public_url: String,
    /// Outbound cap. 0 = no cap. Matters in direct mode: a new IP that sends
    /// ten thousand messages in its first minute is a spammer by any measure.
    pub send_rate_per_minute: u32,
    /// The platform shows its setup wizard until this is true.
    pub setup_complete: bool,
}

/// Fields the platform may write. Anything else in a PUT is refused, not
/// silently ignored: a typo should be an error.
const EDITABLE: &[&str] = &[
    "delivery_mode",
    "smtp_host",
    "smtp_port",
    "smtp_username",
    "smtp_password",
    "smtp_insecure",
    "default_from",
    "hostname",
    "public_url",
    "send_rate_per_minute",
    "setup_complete",
];

fn env_defaults() -> Value {
    let smtp_port: u16 = env_opt("SMTP_PORT").and_then(|v| v.parse().ok()).unwrap_or(587);
    let default_from =
        env_opt("SMTP_FROM").unwrap_or_else(|| "selfmail <noreply@localhost>".into());
    let hostname = env_opt("SELFMAIL_HOSTNAME").unwrap_or_else(|| {
        // Best guess: the domain of the default sender, if it is a real one.
        default_from
            .rsplit('@')
            .next()
            .map(|d| d.trim_end_matches('>').trim().to_string())
            .filter(|d| d.contains('.'))
            .unwrap_or_else(|| "localhost".into())
    });
    let delivery_mode = env_opt("SELFMAIL_DELIVERY").unwrap_or_else(|| "relay".into());
    serde_json::json!({
        "delivery_mode": delivery_mode,
        "smtp_host": env_opt("SMTP_HOST").unwrap_or_default(),
        "smtp_port": smtp_port,
        "smtp_username": env_opt("SMTP_USERNAME").unwrap_or_default(),
        "smtp_password": env_opt("SMTP_PASSWORD").unwrap_or_default(),
        "smtp_insecure": env_opt("SMTP_INSECURE").is_some_and(|v| v == "true"),
        "default_from": default_from,
        "hostname": hostname,
        "public_url": env_opt("SELFMAIL_PUBLIC_URL").unwrap_or_default(),
        "send_rate_per_minute": env_opt("SELFMAIL_SEND_RATE").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0),
        "setup_complete": false,
    })
}

async fn stored(pool: &SqlitePool) -> Result<Map<String, Value>> {
    let rows = sqlx::query("SELECT key, value FROM settings WHERE key NOT LIKE '\\_%' ESCAPE '\\'")
        .fetch_all(pool)
        .await?;
    let mut map = Map::new();
    for r in rows {
        let k: String = r.get("key");
        let v: String = r.get("value");
        if let Ok(v) = serde_json::from_str(&v) {
            map.insert(k, v);
        }
    }
    Ok(map)
}

fn merge(stored: Map<String, Value>) -> Result<Settings> {
    let mut base = env_defaults();
    let obj = base.as_object_mut().expect("defaults are an object");
    for (k, v) in stored {
        obj.insert(k, v);
    }
    let mut s: Settings = serde_json::from_value(base)?;
    s.public_url = s.public_url.trim().trim_end_matches('/').to_string();
    s.hostname = s.hostname.trim().trim_end_matches('.').to_ascii_lowercase();
    Ok(s)
}

pub async fn load(pool: &SqlitePool) -> Result<Settings> {
    merge(stored(pool).await?)
}

impl Settings {
    pub fn direct(&self) -> bool {
        self.delivery_mode == "direct"
    }

    /// Whether outbound mail has somewhere to go.
    pub fn can_send(&self) -> bool {
        self.direct() || !self.smtp_host.is_empty()
    }

    /// For the API: the password is write-only.
    pub fn redacted(&self) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        if let Some(o) = v.as_object_mut() {
            o.remove("smtp_password");
            o.insert("smtp_password_set".into(), Value::Bool(!self.smtp_password.is_empty()));
        }
        v
    }
}

/// Validate and save a partial update. The whole result is checked before
/// anything is written, so a bad field leaves the stored settings untouched.
pub async fn update(pool: &SqlitePool, patch: &Map<String, Value>) -> Result<Settings> {
    for k in patch.keys() {
        if !EDITABLE.contains(&k.as_str()) {
            bail!("unknown setting `{k}`");
        }
    }
    let mut next = stored(pool).await?;
    for (k, v) in patch {
        next.insert(k.clone(), v.clone());
    }
    let merged = merge(next).map_err(|e| anyhow!("invalid settings: {e}"))?;
    if merged.delivery_mode != "relay" && merged.delivery_mode != "direct" {
        bail!("delivery_mode must be \"relay\" or \"direct\"");
    }
    if !merged.public_url.is_empty() {
        let u = url::Url::parse(&merged.public_url)
            .map_err(|e| anyhow!("public_url is not a URL: {e}"))?;
        if u.scheme() != "http" && u.scheme() != "https" {
            bail!("public_url must be http(s)");
        }
    }
    merged
        .default_from
        .parse::<lettre::message::Mailbox>()
        .map_err(|e| anyhow!("default_from is not an address: {e}"))?;

    let mut tx = pool.begin().await?;
    for (k, v) in patch {
        sqlx::query("INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
            .bind(k)
            .bind(v.to_string())
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(merged)
}

/// The server secret that signs tracking and unsubscribe links. Generated on
/// first run and kept in the database, so links in already-sent mail keep
/// working across restarts and there is nothing to configure.
pub async fn secret(pool: &SqlitePool) -> Result<Vec<u8>> {
    if let Some(r) = sqlx::query("SELECT value FROM settings WHERE key = '_secret'")
        .fetch_optional(pool)
        .await?
    {
        let v: String = r.get("value");
        return Ok(hex::decode(v.trim_matches('"'))?);
    }
    let mut raw = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut raw);
    sqlx::query("INSERT OR IGNORE INTO settings (key, value) VALUES ('_secret', ?1)")
        .bind(hex::encode(raw))
        .execute(pool)
        .await?;
    // Re-read: if two starts raced, both use the row that won.
    let r = sqlx::query("SELECT value FROM settings WHERE key = '_secret'").fetch_one(pool).await?;
    let v: String = r.get("value");
    Ok(hex::decode(v.trim_matches('"'))?)
}
