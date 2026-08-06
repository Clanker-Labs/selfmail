//! selfmail — a small mail relay for a private network.
//!
//! Services on the LAN POST a message with an API key; selfmail relays it
//! through an upstream SMTP host and records the attempt. It deliberately does
//! not try to deliver mail itself: outbound SMTP from a residential IP is
//! silently discarded by every large provider, so the honest design is to relay
//! through a host with reputation and keep the mailbox/API surface local.

mod config;
mod keys;
mod mailer;
mod web;

use anyhow::Result;
use axum::{
    routing::{get, post},
    Router,
};
use sqlx::sqlite::SqlitePoolOptions;
use std::sync::Arc;
use tower_http::trace::TraceLayer;

#[derive(Clone)]
pub struct AppState {
    pub pool: sqlx::SqlitePool,
    pub mailer: mailer::Mailer,
    pub cfg: Arc<config::Config>,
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

    // The sqlite file may live on a fresh volume; make sure its directory exists.
    if let Some(path) = cfg.database_url.strip_prefix("sqlite://") {
        if let Some(dir) = std::path::Path::new(path.split('?').next().unwrap_or(path)).parent() {
            let _ = std::fs::create_dir_all(dir);
        }
    }

    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect(&cfg.database_url)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;

    if let Some(key) = &cfg.bootstrap_api_key {
        if keys::ensure_bootstrap(&pool, key).await? {
            tracing::info!("bootstrap API key registered from SELFMAIL_BOOTSTRAP_API_KEY");
        }
    }

    let mailer = mailer::Mailer::new(&cfg)?;
    if !mailer.ready() {
        tracing::warn!(
            "SMTP_HOST is not set — selfmail will serve the API and dashboard but \
             every send will fail with a clear error until a relay is configured"
        );
    }

    let state = AppState { pool, mailer, cfg: Arc::new(cfg.clone()) };

    let app = Router::new()
        .route("/", get(web::dashboard))
        .route("/health", get(web::health))
        .route("/v1/send", post(web::send))
        .route("/v1/messages", get(web::messages))
        .route("/v1/keys", get(web::list_keys).post(web::create_key))
        .route("/v1/keys/:id/revoke", post(web::revoke_key))
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(&cfg.bind).await?;
    tracing::info!("selfmail listening on {}", cfg.bind);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
