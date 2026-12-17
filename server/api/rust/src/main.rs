//! The Rust server (phase 0 of #668). Run it from server/api, beside the Go server:
//!   cd server/api && cargo run --manifest-path rust/Cargo.toml
//! It reads the same settings as the Go server and listens on REQUARA_ADDR.

use std::future::IntoFuture;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use requara_server::{
    app, backup, config, db,
    jobs::{self, schedule},
    routes::sync_requests::SavedRequests,
    seed,
};
use tokio::net::TcpListener;
use tokio::sync::watch;

/// How long a stopping server waits, in all, for open requests and then for running jobs.
const SHUTDOWN: Duration = Duration::from_secs(10);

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

    let static_dir = cfg.static_dir.as_ref().map(PathBuf::from);
    if let Some(dir) = &static_dir {
        tracing::info!(dir = %dir.display(), "serving the web UI");
    }
    let state = std::sync::Arc::new(requara_server::routes::build_state(&cfg, pool.clone()).await?);
    let changed = requara_server::routes::sync_admins(&pool, &state.admins).await?;
    tracing::info!(configured = state.admins.len(), changed, "instance admins");
    // The demo workspace is for development only: an install (REQUARA_ENV=prod, as the Helm
    // chart and the compose bundle set it) starts empty.
    if let ("dev", Some(bao)) = (cfg.env.as_str(), &state.bao) {
        seed::run(
            &pool,
            bao.as_ref(),
            &cfg.public_url,
            &state.admins,
            &SavedRequests,
        )
        .await?;
        seed::invite(&pool, &cfg.demo_invites).await?;
    }
    let addr = listen_addr(&cfg.addr);
    let listener = TcpListener::bind(&addr)
        .await
        .with_context(|| format!("listen on {addr}"))?;
    let job_client = jobs::start(pool.clone(), state.services.smtp.clone()).await?;
    // Every minute: run the monitors that are due.
    let monitors = {
        let state = state.clone();
        tokio::spawn(schedule::every(Duration::from_secs(60), move || {
            requara_server::routes::monitors::run_due_monitors(state.clone())
        }))
    };
    // Daily: drop audit events past REQUARA_AUDIT_RETENTION_DAYS and expired sign-in state.
    let daily = {
        let (pool, days) = (pool.clone(), cfg.audit_retention_days);
        tokio::spawn(async move {
            schedule::prune(&pool, days).await;
            schedule::every(Duration::from_secs(24 * 60 * 60), || {
                schedule::prune(&pool, days)
            })
            .await;
        })
    };

    let (stop, stopping) = watch::channel(false);
    // One budget for the whole stop, from the signal, as Go's one 10-second context for
    // srv.Shutdown and jobClient.Stop.
    let deadline: std::sync::Arc<std::sync::OnceLock<tokio::time::Instant>> = Default::default();
    let set_deadline = deadline.clone();
    tokio::spawn(async move {
        let signal = shutdown_signal().await;
        tracing::info!(signal, "requara shutting down");
        let _ = set_deadline.set(tokio::time::Instant::now() + SHUTDOWN);
        let _ = stop.send(true);
    });
    let deadline = move || {
        *deadline
            .get()
            .unwrap_or(&(tokio::time::Instant::now() + SHUTDOWN))
    };
    let router = app::router_with_state(static_dir, Some(state));
    tracing::info!(addr = %addr, app = %cfg.frontend_url, "requara listening (rust)");
    let serving = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(stopped(stopping.clone()))
    .into_future();
    // An open stream (mock calls) would keep the server up for good: Go's Shutdown gives up
    // after 10 seconds too.
    tokio::select! {
        r = serving => r?,
        _ = async { stopped(stopping).await; tokio::time::sleep_until(deadline()).await } => {}
    }
    monitors.abort();
    daily.abort();
    let deadline = deadline();
    if tokio::time::timeout_at(deadline, job_client.stop())
        .await
        .is_err()
    {
        tracing::warn!("stopped with jobs still running; they are retried later");
    }
    let _ = tokio::time::timeout_at(deadline, pool.close()).await;
    Ok(())
}

/// Resolves once the server was told to stop.
async fn stopped(mut stopping: watch::Receiver<bool>) {
    let _ = stopping.wait_for(|s| *s).await;
}

/// Go's ":8080" listens on every address; Rust needs one, so ":" means all IPv4 addresses.
fn listen_addr(addr: &str) -> String {
    match addr.strip_prefix(':') {
        Some(port) => format!("0.0.0.0:{port}"),
        None => addr.to_string(),
    }
}

/// Waits for the signal that stops the server and names it as Go does.
async fn shutdown_signal() -> &'static str {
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
        _ = ctrl_c => "interrupt",
        _ = term => "terminated",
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
