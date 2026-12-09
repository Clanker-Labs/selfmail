//! The outbound queue worker.
//!
//! Claims due emails, builds each one, hands it to the relay or (in direct
//! mode) to every recipient domain's MX, and records what happened. Temporary
//! failures are retried with backoff for about a day; permanent ones are final.

pub mod direct;
pub mod relay;

use anyhow::Result;
use serde_json::json;
use sqlx::Row;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::emails::{self, EmailRow, Payload};
use crate::{db, events, AppState};

/// Seconds to wait before attempt n+1. Ten attempts over ~28 hours, which is
/// roughly what a conventional MTA does before it gives up and bounces.
const BACKOFF: &[i64] = &[60, 300, 900, 1800, 3600, 7200, 14400, 28800, 43200];

/// How many emails are in flight at once.
const CONCURRENCY: usize = 8;

pub async fn worker(state: AppState, mut stop: tokio::sync::watch::Receiver<bool>) {
    // Anything still "sending" was interrupted by a restart: try it again.
    if let Err(e) = sqlx::query("UPDATE emails SET status = 'queued' WHERE status = 'sending'")
        .execute(&state.pool)
        .await
    {
        tracing::error!("could not requeue interrupted sends: {e}");
    }
    let mut window: VecDeque<Instant> = VecDeque::new();
    // A tick waits for every send it started, so stopping between ticks
    // never cuts one off.
    while !*stop.borrow() {
        match tick(&state, &mut window).await {
            // A full batch means there is probably more; go again straight away.
            Ok(n) if n >= CONCURRENCY => continue,
            Ok(_) => {}
            Err(e) => tracing::error!("delivery worker: {e:#}"),
        }
        tokio::select! {
            _ = state.wake_sender.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            _ = stop.changed() => {}
        }
    }
}

async fn tick(state: &AppState, window: &mut VecDeque<Instant>) -> Result<usize> {
    let settings = state.settings().await;
    let mut budget = CONCURRENCY;
    if settings.send_rate_per_minute > 0 {
        while window.front().is_some_and(|t| t.elapsed() > Duration::from_secs(60)) {
            window.pop_front();
        }
        budget = budget.min((settings.send_rate_per_minute as usize).saturating_sub(window.len()));
        if budget == 0 {
            return Ok(0);
        }
    }

    let ids: Vec<i64> = sqlx::query_scalar(
        "UPDATE emails SET status = 'sending'
         WHERE id IN (SELECT id FROM emails
                      WHERE status IN ('queued', 'deferred', 'scheduled') AND next_attempt_at <= ?1
                      ORDER BY next_attempt_at, id LIMIT ?2)
         RETURNING id",
    )
    .bind(db::now())
    .bind(budget as i64)
    .fetch_all(&state.pool)
    .await?;

    let n = ids.len();
    let mut set = tokio::task::JoinSet::new();
    for id in ids {
        window.push_back(Instant::now());
        let state = state.clone();
        set.spawn(async move {
            if let Err(e) = process(&state, id).await {
                tracing::error!("email {id}: {e:#}");
                // Never leave a row stuck in "sending", and say so.
                let detail = format!("internal error: {e:#}");
                if finish(&state, id, "failed", &detail).await.is_ok() {
                    let mut data = match emails::get(&state.pool, id).await {
                        Ok(Some(row)) => event_data(&row),
                        _ => json!({ "email_id": id }),
                    };
                    data["detail"] = json!(detail);
                    events::emit_logged(&state, "email.failed", Some(id), data).await;
                }
            }
        });
    }
    while set.join_next().await.is_some() {}
    Ok(n)
}

/// What one delivery attempt did, per recipient.
#[derive(Default, Debug)]
pub struct Outcome {
    pub accepted: Vec<String>,
    /// Permanent refusals: recipient, reason.
    pub rejected: Vec<(String, String)>,
    /// Temporary failures, worth retrying: recipient, reason.
    pub deferred: Vec<(String, String)>,
    /// The accepting server's last reply, for the record.
    pub response: String,
}

async fn process(state: &AppState, id: i64) -> Result<()> {
    let Some(mut e) = emails::get(&state.pool, id).await? else { return Ok(()) };
    let Some(payload_json) = e.payload.as_deref() else {
        return fail(state, &e, "message body is no longer stored").await;
    };
    let payload: Payload = serde_json::from_str(payload_json)?;
    let settings = state.settings().await;

    let mut rcpts: Vec<String> = match &e.pending_rcpts {
        Some(p) => db::from_json(Some(p)),
        None => e.all_rcpts(),
    };
    if rcpts.is_empty() {
        return fail(state, &e, "no recipients").await;
    }

    // The suppression list is checked here, not at enqueue time, so it also
    // stops mail that was queued or scheduled before the address was added.
    let suppressed: Vec<String> = sqlx::query_scalar(
        "SELECT value FROM json_each(?1) WHERE lower(value) IN (SELECT lower(email) FROM suppressions)",
    )
    .bind(db::to_json(&rcpts))
    .fetch_all(&state.pool)
    .await?;
    if !suppressed.is_empty() {
        rcpts.retain(|r| !suppressed.contains(r));
        events::emit_logged(
            state,
            "email.suppressed",
            Some(id),
            json!({ "email_id": id, "recipients": suppressed, "subject": e.subject }),
        )
        .await;
        if rcpts.is_empty() {
            let detail = format!("not sent: {} on the suppression list", suppressed.join(", "));
            return finish(state, id, if e.sent_at.is_some() { "delivered" } else { "suppressed" }, &detail).await;
        }
    }

    if !settings.can_send() {
        return fail(state, &e, "no way to deliver: set an SMTP relay or switch to direct delivery in Settings").await;
    }

    // One Message-ID for every attempt, so a retry is recognisably the same mail.
    let message_id = match &e.message_id {
        Some(m) => m.clone(),
        None => {
            let m = emails::new_message_id(e.id, &settings.hostname);
            sqlx::query("UPDATE emails SET message_id = ?2 WHERE id = ?1").bind(id).bind(&m).execute(&state.pool).await?;
            m
        }
    };
    // Events from this attempt carry it too.
    e.message_id = Some(message_id.clone());

    let (payload, extra_headers) = personalise(state, &settings, &e, payload);
    let mut message = match emails::build_message(&e, &payload, &message_id, &extra_headers) {
        Ok(m) => m,
        Err(err) => return fail(state, &e, &format!("could not build the message: {err}")).await,
    };
    let from = emails::bare_address(&e.from_addr);

    // Sign with the sender domain's key when it is one of ours. Before the
    // DNS record is published this signature simply fails to verify, which
    // receivers treat the same as no signature — so signing early costs nothing.
    let from_domain = emails::domain_of(&from);
    if let Some(d) = sqlx::query("SELECT dkim_selector, dkim_private_key FROM domains WHERE name = ?1")
        .bind(&from_domain)
        .fetch_optional(&state.pool)
        .await?
    {
        let selector: String = d.get("dkim_selector");
        let key: String = d.get("dkim_private_key");
        if let Err(err) = crate::dkim::sign(&mut message, &from_domain, &selector, &key) {
            tracing::warn!("email {id}: not DKIM-signed: {err:#}");
        }
    }
    let raw = message.formatted();

    let outcome = if settings.direct() {
        direct::send(state, &settings, &from, &rcpts, &raw).await
    } else {
        relay::send(state, &settings, &from, &rcpts, &raw).await
    };
    record(state, &e, outcome, &settings.delivery_mode).await
}

/// Per-email touches that need the email's id: the signed unsubscribe link
/// (and its List-Unsubscribe headers, which Gmail and Yahoo require of bulk
/// senders), click tracking and the open pixel. All need a public URL; without
/// one they are left out rather than pointing somewhere unreachable.
fn personalise(
    state: &AppState,
    s: &crate::settings::Settings,
    e: &EmailRow,
    mut p: Payload,
) -> (Payload, Vec<(String, String)>) {
    use crate::tracking::{self, UNSUBSCRIBE_PLACEHOLDER};
    let base = s.public_url.as_str();
    let mut headers = Vec::new();
    let unsub = if base.is_empty() { String::new() } else { tracking::unsubscribe_url(base, &state.secret, e.id) };
    if let Some(html) = p.html.take() {
        let mut html = html;
        if !base.is_empty() && e.track_clicks {
            html = tracking::track_clicks(&html, base, &state.secret, e.id);
        }
        if !base.is_empty() && e.track_opens {
            html = tracking::add_open_pixel(&html, base, &state.secret, e.id);
        }
        p.html = Some(html.replace(UNSUBSCRIBE_PLACEHOLDER, &unsub));
    }
    p.text = p.text.map(|t| t.replace(UNSUBSCRIBE_PLACEHOLDER, &unsub));
    if e.contact_id.is_some() && !unsub.is_empty() {
        headers.push(("List-Unsubscribe".to_string(), format!("<{unsub}>")));
        headers.push(("List-Unsubscribe-Post".to_string(), "List-Unsubscribe=One-Click".to_string()));
    }
    (p, headers)
}

/// A refusal that means the address will never work, as opposed to a policy
/// or reputation refusal that might clear. Only these go on the suppression
/// list: suppressing someone because their server disliked us once would be
/// wrong.
fn is_hard_bounce(reason: &str) -> bool {
    let r = reason.to_ascii_lowercase();
    ["5.1.1", "5.1.0", "5.1.2", "5.1.10", "does not exist", "user unknown", "unknown user", "no such user",
     "mailbox not found", "mailbox unavailable", "recipient address rejected", "accepts no mail"]
        .iter()
        .any(|k| r.contains(k))
}

/// Turn an attempt's outcome into the email's next state.
async fn record(state: &AppState, e: &EmailRow, o: Outcome, mode: &str) -> Result<()> {
    let id = e.id;
    let base = event_data(e);

    // A relay saying no is a failure of the send; only a recipient's own
    // server saying no is a bounce.
    for (rcpt, reason) in o.rejected.iter().filter(|_| mode == "direct") {
        let mut data = base.clone();
        data["recipient"] = json!(rcpt);
        data["reason"] = json!(reason);
        data["hard"] = json!(is_hard_bounce(reason));
        events::emit_logged(state, "email.bounced", Some(id), data).await;
        if is_hard_bounce(reason) {
            sqlx::query("INSERT OR IGNORE INTO suppressions (email, reason, detail) VALUES (lower(?1), 'bounced', ?2)")
                .bind(rcpt)
                .bind(reason)
                .execute(&state.pool)
                .await?;
        }
    }

    let any_accepted = !o.accepted.is_empty() || e.sent_at.is_some();
    if !o.accepted.is_empty() && e.sent_at.is_none() {
        sqlx::query("UPDATE emails SET sent_at = ?2 WHERE id = ?1").bind(id).bind(db::now()).execute(&state.pool).await?;
    }

    if o.deferred.is_empty() {
        let mut parts = Vec::new();
        if !o.accepted.is_empty() {
            parts.push(o.response.clone());
        }
        if !o.rejected.is_empty() {
            parts.push(
                o.rejected.iter().map(|(r, why)| format!("{r}: {why}")).collect::<Vec<_>>().join("; "),
            );
        }
        let detail = parts.join(" — ");
        // "sent" = handed to the relay, which now owns delivery. "delivered" =
        // the recipient's own server accepted it. Only direct mode knows that.
        let status = match (any_accepted, mode) {
            (true, "direct") => "delivered",
            (true, _) => "sent",
            (false, "direct") => "bounced",
            (false, _) => "failed",
        };
        finish(state, id, status, &detail).await?;
        let mut data = base.clone();
        data["detail"] = json!(detail);
        let kind = match status {
            "delivered" => "email.delivered",
            "sent" => "email.sent",
            "failed" => "email.failed",
            _ => return Ok(()), // bounces were emitted per recipient above
        };
        events::emit_logged(state, kind, Some(id), data).await;
        return Ok(());
    }

    // Something is left to retry.
    let attempts = e.attempts + 1;
    let reason = o.deferred.iter().map(|(r, why)| format!("{r}: {why}")).collect::<Vec<_>>().join("; ");
    let pending: Vec<&String> = o.deferred.iter().map(|(r, _)| r).collect();
    match BACKOFF.get(attempts as usize - 1) {
        Some(wait) => {
            sqlx::query(
                "UPDATE emails SET status = 'deferred', attempts = ?2, pending_rcpts = ?3, detail = ?4,
                 next_attempt_at = ?5 WHERE id = ?1",
            )
            .bind(id)
            .bind(attempts)
            .bind(db::to_json(&pending))
            .bind(&reason)
            .bind(db::in_secs(*wait))
            .execute(&state.pool)
            .await?;
            let mut data = base;
            data["reason"] = json!(reason);
            data["attempt"] = json!(attempts);
            data["retry_in_seconds"] = json!(wait);
            events::emit_logged(state, "email.deferred", Some(id), data).await;
        }
        None => {
            sqlx::query("UPDATE emails SET attempts = ?2 WHERE id = ?1").bind(id).bind(attempts).execute(&state.pool).await?;
            let detail = format!("gave up after {attempts} attempts — {reason}");
            // Some recipients got it earlier: the email was delivered, just
            // not to everyone. The detail names who was given up on.
            let (status, kind) = if any_accepted { ("delivered", "email.delivered") } else { ("failed", "email.failed") };
            finish(state, id, status, &detail).await?;
            let mut data = base;
            data["detail"] = json!(detail);
            events::emit_logged(state, kind, Some(id), data).await;
        }
    }
    Ok(())
}

/// The fields every email.* event carries.
fn event_data(e: &EmailRow) -> serde_json::Value {
    json!({ "email_id": e.id, "from": e.from_addr, "to": e.to(), "subject": e.subject, "message_id": e.message_id })
}

async fn fail(state: &AppState, e: &EmailRow, detail: &str) -> Result<()> {
    finish(state, e.id, "failed", detail).await?;
    let mut data = event_data(e);
    data["detail"] = json!(detail);
    events::emit_logged(state, "email.failed", Some(e.id), data)
    .await;
    Ok(())
}

/// Move an email to a final state and drop its body.
pub async fn finish(state: &AppState, id: i64, status: &str, detail: &str) -> Result<()> {
    sqlx::query(
        "UPDATE emails SET status = ?2, detail = ?3, payload = NULL, pending_rcpts = NULL WHERE id = ?1",
    )
    .bind(id)
    .bind(status)
    .bind(detail)
    .execute(&state.pool)
    .await?;
    Ok(())
}
