//! Broadcasts: one message to an audience, personalised per contact.
//!
//! A sending broadcast is expanded into ordinary queued emails a batch at a
//! time, so it shares the queue's retries, rate cap, suppression list and
//! tracking. Expansion remembers where it got to, so a restart resumes it.

use anyhow::Result;
use serde_json::{json, Map, Value};
use sqlx::Row;
use std::time::Duration;

use crate::emails::{self, NewEmail, Payload};
use crate::tracking::UNSUBSCRIBE_PLACEHOLDER;
use crate::{db, templates, AppState};

const BATCH: i64 = 200;

pub async fn worker(state: AppState) {
    loop {
        if let Err(e) = tick(&state).await {
            tracing::error!("broadcast worker: {e:#}");
        }
        tokio::select! {
            _ = state.wake_broadcasts.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
        }
    }
}

async fn tick(state: &AppState) -> Result<()> {
    sqlx::query(
        "UPDATE broadcasts SET status = 'sending', started_at = ?1
         WHERE status = 'scheduled' AND (scheduled_at IS NULL OR scheduled_at <= ?1)",
    )
    .bind(db::now())
    .execute(&state.pool)
    .await?;
    let sending: Vec<i64> = sqlx::query_scalar("SELECT id FROM broadcasts WHERE status = 'sending'")
        .fetch_all(&state.pool)
        .await?;
    for id in sending {
        // Keep going until this broadcast is fully queued, yielding between
        // batches so the delivery worker can start on what is already there.
        while expand(state, id).await? {
            tokio::task::yield_now().await;
        }
    }
    Ok(())
}

/// The contacts a broadcast goes to, after `after`. Unsubscribed contacts and,
/// when the broadcast targets a tag, contacts without it are left out.
const RECIPIENTS: &str = "SELECT id, email, first_name, last_name, data FROM contacts
     WHERE audience_id = ?1 AND unsubscribed = 0 AND id > ?2
       AND (?3 IS NULL OR EXISTS (SELECT 1 FROM json_each(contacts.tags) WHERE value = ?3))
     ORDER BY id LIMIT ?4";

/// Variables a broadcast can use: the contact's fields, everything in its
/// `data`, and `unsubscribe_url`.
pub fn contact_vars(email: &str, first: Option<&str>, last: Option<&str>, data: &str) -> Map<String, Value> {
    let mut vars: Map<String, Value> = serde_json::from_str(data).unwrap_or_default();
    vars.insert("email".into(), json!(email));
    vars.insert("first_name".into(), json!(first.unwrap_or("")));
    vars.insert("last_name".into(), json!(last.unwrap_or("")));
    vars.insert("unsubscribe_url".into(), json!(UNSUBSCRIBE_PLACEHOLDER));
    vars
}

/// Rendered (subject, html, text) for one recipient, with an unsubscribe link
/// added if the content does not already carry one. Every marketing email
/// must have one; making it the author's job means it gets forgotten.
pub fn render(subject: &str, html: Option<&str>, text: Option<&str>, vars: &Map<String, Value>) -> (String, Option<String>, Option<String>) {
    let subject = templates::render(subject, vars, false);
    let html = html.map(|h| {
        let mut out = templates::render(h, vars, true);
        if !out.contains(UNSUBSCRIBE_PLACEHOLDER) {
            let footer = format!(
                r#"<p style="margin:32px 0 0;font-size:12px;color:#8a8f98;text-align:center">Don't want these emails? <a href="{UNSUBSCRIBE_PLACEHOLDER}" style="color:#8a8f98">Unsubscribe</a></p>"#
            );
            out = match out.to_ascii_lowercase().rfind("</body>") {
                Some(i) => format!("{}{footer}{}", &out[..i], &out[i..]),
                None => format!("{out}{footer}"),
            };
        }
        out
    });
    let text = text.map(|t| {
        let mut out = templates::render(t, vars, false);
        if !out.contains(UNSUBSCRIBE_PLACEHOLDER) {
            out.push_str(&format!("\n\n--\nUnsubscribe: {UNSUBSCRIBE_PLACEHOLDER}\n"));
        }
        out
    });
    (subject, html, text)
}

/// Queue the next batch. Returns whether there may be more.
async fn expand(state: &AppState, id: i64) -> Result<bool> {
    let Some(b) = sqlx::query(
        "SELECT audience_id, tag, from_addr, reply_to, subject, html, text, track_opens, track_clicks,
                expanded_until, status
         FROM broadcasts WHERE id = ?1",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await?
    else {
        return Ok(false);
    };
    if b.get::<String, _>("status") != "sending" {
        return Ok(false);
    }
    let Some(audience_id) = b.get::<Option<i64>, _>("audience_id") else {
        sqlx::query("UPDATE broadcasts SET status = 'failed', finished_at = ?2 WHERE id = ?1")
            .bind(id)
            .bind(db::now())
            .execute(&state.pool)
            .await?;
        return Ok(false);
    };
    let contacts = sqlx::query(RECIPIENTS)
        .bind(audience_id)
        .bind(b.get::<i64, _>("expanded_until"))
        .bind(b.get::<Option<String>, _>("tag"))
        .bind(BATCH)
        .fetch_all(&state.pool)
        .await?;

    let subject: String = b.get("subject");
    let html: Option<String> = b.get("html");
    let text: Option<String> = b.get("text");
    let reply_to: Option<String> = b.get("reply_to");
    let mut last = b.get::<i64, _>("expanded_until");
    let mut queued = 0i64;
    for c in &contacts {
        let cid: i64 = c.get("id");
        let email: String = c.get("email");
        let vars = contact_vars(
            &email,
            c.get::<Option<String>, _>("first_name").as_deref(),
            c.get::<Option<String>, _>("last_name").as_deref(),
            &c.get::<String, _>("data"),
        );
        let (subject, html, text) = render(&subject, html.as_deref(), text.as_deref(), &vars);
        let name = [c.get::<Option<String>, _>("first_name"), c.get::<Option<String>, _>("last_name")]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        // "Ada Lovelace <ada@…>" when we know the name: it reads as personal
        // mail and is less likely to be flagged than a bare address.
        let to = if name.trim().is_empty() || name.contains(['"', '<', '>', ',']) {
            email.clone()
        } else {
            format!("{} <{email}>", name.trim())
        };
        let e = NewEmail {
            broadcast_id: Some(id),
            contact_id: Some(cid),
            from: b.get("from_addr"),
            to: vec![to],
            reply_to: reply_to.iter().cloned().collect(),
            subject,
            payload: Payload { text, html, ..Default::default() },
            track_opens: b.get("track_opens"),
            track_clicks: b.get("track_clicks"),
            ..Default::default()
        };
        last = cid;
        // One contact with a broken address must not stall the rest.
        if let Err(err) = emails::validate(&e) {
            tracing::warn!("broadcast {id}: skipping contact {cid}: {err}");
            continue;
        }
        emails::enqueue(state, &e).await?;
        queued += 1;
    }

    let done = (contacts.len() as i64) < BATCH;
    sqlx::query(
        "UPDATE broadcasts SET expanded_until = ?2, recipients = recipients + ?3,
             status = CASE WHEN ?4 THEN 'sent' ELSE status END,
             finished_at = CASE WHEN ?4 THEN ?5 ELSE finished_at END
         WHERE id = ?1 AND status = 'sending'",
    )
    .bind(id)
    .bind(last)
    .bind(queued)
    .bind(done)
    .bind(db::now())
    .execute(&state.pool)
    .await?;
    Ok(!done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_an_unsubscribe_link_when_missing() {
        let vars = contact_vars("a@b.c", Some("Ada"), None, r#"{"plan":"pro"}"#);
        let (s, h, t) = render("Hi {{first_name}}", Some("<body><p>{{plan}}</p></body>"), Some("{{plan}}"), &vars);
        assert_eq!(s, "Hi Ada");
        let h = h.unwrap();
        assert!(h.contains("<p>pro</p>") && h.contains(UNSUBSCRIBE_PLACEHOLDER) && h.ends_with("</body>"));
        assert!(t.unwrap().contains(UNSUBSCRIBE_PLACEHOLDER));
    }

    #[test]
    fn keeps_the_authors_own_unsubscribe_link() {
        let vars = contact_vars("a@b.c", None, None, "{}");
        let (_, h, _) = render("x", Some(r#"<a href="{{unsubscribe_url}}">leave</a>"#), None, &vars);
        assert_eq!(h.unwrap().matches(UNSUBSCRIBE_PLACEHOLDER).count(), 1);
    }
}
