//! Database plumbing and the small helpers every module needs: one time format,
//! JSON columns.
//!
//! Times are stored as `YYYY-MM-DD HH:MM:SS` in UTC — the format SQLite's own
//! `CURRENT_TIMESTAMP` produces — so `next_attempt_at <= ?` compares correctly
//! as plain text and defaults written by SQLite match values written here.

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use serde::{de::DeserializeOwned, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::str::FromStr;

const FMT: &str = "%Y-%m-%d %H:%M:%S";

pub async fn connect(url: &str) -> Result<SqlitePool> {
    // The sqlite file may live on a fresh volume; make sure its directory exists.
    if let Some(path) = url.strip_prefix("sqlite://") {
        if let Some(dir) = std::path::Path::new(path.split('?').next().unwrap_or(path)).parent() {
            let _ = std::fs::create_dir_all(dir);
        }
    }
    // WAL + a busy timeout: the queue workers, the SMTP listener and the API all
    // write concurrently, and without these SQLite answers "database is locked"
    // instead of waiting its turn.
    let opts = SqliteConnectOptions::from_str(url)
        .with_context(|| format!("bad SELFMAIL_DATABASE_URL: {url}"))?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(std::time::Duration::from_secs(15))
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new().max_connections(8).connect_with(opts).await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}

pub fn fmt(t: DateTime<Utc>) -> String {
    t.format(FMT).to_string()
}

pub fn now() -> String {
    fmt(Utc::now())
}

pub fn in_secs(secs: i64) -> String {
    fmt(Utc::now() + Duration::seconds(secs))
}

/// Parse a time a caller handed us. Accepts RFC 3339 (`2026-12-24T09:00:00Z`),
/// the storage format, or a relative phrase like `in 10 minutes` — the last one
/// because "send this in an hour" should not need date arithmetic in a shell.
pub fn parse_when(s: &str) -> Result<DateTime<Utc>> {
    let s = s.trim();
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Ok(t.with_timezone(&Utc));
    }
    for f in [FMT, "%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M"] {
        if let Ok(t) = NaiveDateTime::parse_from_str(s, f) {
            return Ok(t.and_utc());
        }
    }
    let lower = s.to_ascii_lowercase();
    let mut words = lower.split_whitespace();
    if words.next() == Some("in") {
        if let (Some(n), Some(unit)) = (words.next(), words.next()) {
            let n: i64 = n.parse().map_err(|_| anyhow!("cannot read \"{s}\" as a time"))?;
            let d = match unit.trim_end_matches('s') {
                "second" | "sec" => Duration::seconds(n),
                "minute" | "min" => Duration::minutes(n),
                "hour" | "hr" => Duration::hours(n),
                "day" => Duration::days(n),
                _ => return Err(anyhow!("unknown unit in \"{s}\"")),
            };
            return Ok(Utc::now() + d);
        }
    }
    Err(anyhow!(
        "cannot read \"{s}\" as a time — use RFC 3339 (2026-12-24T09:00:00Z) or \"in 10 minutes\""
    ))
}

pub fn to_json<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

/// Read a JSON column, falling back to the type's default for NULL or garbage
/// rather than failing a whole listing over one bad row.
pub fn from_json<T: DeserializeOwned + Default>(s: Option<&str>) -> T {
    s.and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default()
}

/// A LIKE pattern that finds `s` anywhere, with `%`, `_` and `\` in it taken
/// literally. Use with `ESCAPE '\'`.
pub fn like(s: &str) -> String {
    let mut out = String::from("%");
    for c in s.trim().chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_formats_callers_use() {
        assert_eq!(fmt(parse_when("2026-12-24T09:00:00Z").unwrap()), "2026-12-24 09:00:00");
        assert_eq!(fmt(parse_when("2026-12-24T10:00:00+01:00").unwrap()), "2026-12-24 09:00:00");
        assert_eq!(fmt(parse_when("2026-12-24 09:00").unwrap()), "2026-12-24 09:00:00");
        let soon = parse_when("in 10 minutes").unwrap();
        let delta = soon - Utc::now();
        assert!(delta > Duration::minutes(9) && delta <= Duration::minutes(10));
        assert!(parse_when("next tuesday").is_err());
    }

    #[test]
    fn like_escapes_wildcards() {
        assert_eq!(super::like(" 50%_off "), "%50\\%\\_off%");
        assert_eq!(super::like("a\\b"), "%a\\\\b%");
    }
}
