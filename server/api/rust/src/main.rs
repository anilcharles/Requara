//! The Rust server (phase 0 of #668). Run it from server/api, beside the Go server:
//!   cd server/api && cargo run --manifest-path rust/Cargo.toml
//! It reads the same settings as the Go server and listens on REQUARA_ADDR.

use std::path::PathBuf;

use anyhow::{Context, Result};
use requara_server::{app, backup, config, db};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    if let Err(e) = run().await {
        tracing::error!(error = %format!("{e:#}"), "requara stopped");
        std::process::exit(1);
    }
    Ok(())
}

async fn run() -> Result<()> {
    let cfg = config::load().await?;
    tracing::info!(env = %cfg.env, "secrets loaded from OpenBao");
    let backup = backup::new(&cfg.backup_method, &cfg.backup_dir, cfg.backup_keep)?;
    let pool = db::start(&cfg.database_url, backup.as_deref()).await?;

    let addr = listen_addr(&cfg.addr);
    let listener = TcpListener::bind(&addr)
        .await
        .with_context(|| format!("listen on {addr}"))?;
    tracing::info!(addr = %addr, app = %cfg.frontend_url, "requara listening (rust)");
    let static_dir = cfg.static_dir.as_ref().map(PathBuf::from);
    if let Some(dir) = &static_dir {
        tracing::info!(dir = %dir.display(), "serving the web UI");
    }
    let state = std::sync::Arc::new(requara_server::routes::build_state(&cfg, pool.clone()).await?);
    let changed = requara_server::routes::sync_admins(&pool, &state.admins).await?;
    tracing::info!(configured = state.admins.len(), changed, "instance admins");
    let router = app::router_with_state(static_dir, Some(state));
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    tracing::info!("requara shutting down");
    pool.close().await;
    Ok(())
}

/// Go's ":8080" listens on every address; Rust needs one, so ":" means all IPv4 addresses.
fn listen_addr(addr: &str) -> String {
    match addr.strip_prefix(':') {
        Some(port) => format!("0.0.0.0:{port}"),
        None => addr.to_string(),
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
}

#[cfg(test)]
mod tests {
    use super::listen_addr;

    #[test]
    fn go_style_addresses() {
        assert_eq!(listen_addr(":8080"), "0.0.0.0:8080");
        assert_eq!(listen_addr("127.0.0.1:18090"), "127.0.0.1:18090");
    }
}
