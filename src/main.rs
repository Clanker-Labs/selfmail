//! selfmail — a self-hosted mail server and email platform.
//!
//! Three listeners, kept apart on purpose:
//! - the private one (API + platform) for your network only;
//! - the public one, holding just tracking pixels and unsubscribe pages,
//!   because those links live in emails and recipients must reach them;
//! - inbound SMTP, for mail addressed to your domains.
//!
//! Outbound mail goes through a persistent queue, delivered either via an
//! upstream relay (the default — a residential IP's mail is silently dropped by
//! large providers) or directly to each recipient's MX.

mod api;
mod broadcasts;
mod config;
mod db;
mod delivery;
mod dkim;
mod dns;
mod emails;
mod events;
mod inbound;
mod keys;
mod platform;
mod settings;
mod smtp_server;
mod templates;
mod tracking;

use anyhow::Result;
use axum::Router;
use std::sync::Arc;
use tokio::sync::{Mutex, Notify, RwLock};
use tower_http::trace::TraceLayer;

#[derive(Clone)]
pub struct AppState {
    pub pool: sqlx::SqlitePool,
    pub cfg: Arc<config::Config>,
    pub settings: Arc<RwLock<settings::Settings>>,
    /// Signs tracking and unsubscribe links.
    pub secret: Arc<Vec<u8>>,
    pub http: reqwest::Client,
    pub wake_sender: Arc<Notify>,
    pub wake_webhooks: Arc<Notify>,
    pub wake_broadcasts: Arc<Notify>,
    pub relay: Arc<Mutex<Option<(String, delivery::relay::Transport)>>>,
    pub resolver: Arc<dns::Resolver>,
}

impl AppState {
    pub async fn settings(&self) -> settings::Settings {
        self.settings.read().await.clone()
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "selfmail=info,tower_http=warn".into()),
        )
        .init();

    let cfg = config::Config::from_env()?;
    let pool = db::connect(&cfg.database_url).await?;

    if let Some(key) = &cfg.bootstrap_api_key {
        if keys::ensure_bootstrap(&pool, key).await? {
            tracing::info!("bootstrap API key registered from SELFMAIL_BOOTSTRAP_API_KEY");
        }
    }

    let s = settings::load(&pool).await?;
    if !s.can_send() {
        tracing::warn!(
            "no way to deliver yet — set an SMTP relay or direct delivery in the platform \
             (or SMTP_HOST); sends are accepted and fail with a clear reason until then"
        );
    }

    let state = AppState {
        secret: Arc::new(settings::secret(&pool).await?),
        pool,
        cfg: Arc::new(cfg.clone()),
        settings: Arc::new(RwLock::new(s)),
        http: reqwest::Client::builder().build()?,
        wake_sender: Arc::new(Notify::new()),
        wake_webhooks: Arc::new(Notify::new()),
        wake_broadcasts: Arc::new(Notify::new()),
        relay: Arc::new(Mutex::new(None)),
        resolver: Arc::new(dns::resolver()),
    };

    // On shutdown the sender stops taking new emails and finishes the ones in
    // flight, so nothing a relay already accepted is sent again on restart.
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let sender = tokio::spawn(delivery::worker(state.clone(), stop_rx));
    tokio::spawn(events::worker(state.clone()));
    tokio::spawn(broadcasts::worker(state.clone()));
    if let Some(bind) = cfg.public_bind.clone() {
        let public = tracking::router().layer(TraceLayer::new_for_http()).with_state(state.clone());
        tokio::spawn(async move {
            match tokio::net::TcpListener::bind(&bind).await {
                Ok(l) => {
                    tracing::info!("public links (tracking, unsubscribe) on {bind}");
                    if let Err(e) = axum::serve(l, public).await {
                        tracing::error!("public listener stopped: {e}");
                    }
                }
                Err(e) => tracing::error!("cannot listen on {bind}: {e}"),
            }
        });
    }
    if let Some(bind) = cfg.smtp_bind.clone() {
        let st = state.clone();
        tokio::spawn(async move {
            if let Err(e) = smtp_server::serve(st, bind).await {
                tracing::error!("inbound SMTP stopped: {e:#}");
            }
        });
    }

    let app = Router::new()
        .merge(platform::router())
        .merge(api::router())
        .layer(TraceLayer::new_for_http())
        .with_state(state.clone());

    let listener = tokio::net::TcpListener::bind(&cfg.bind).await?;
    tracing::info!("selfmail API + platform on {}", cfg.bind);
    axum::serve(listener, app).with_graceful_shutdown(shutdown_signal()).await?;

    tracing::info!("shutting down: finishing sends in progress");
    let _ = stop_tx.send(true);
    if tokio::time::timeout(std::time::Duration::from_secs(25), sender).await.is_err() {
        tracing::warn!("sends still in progress after 25s; they will be retried on the next start");
    }
    Ok(())
}

/// Ctrl-C, or SIGTERM from `docker stop` (selfmail is PID 1 in the container).
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = term => {}
    }
}
