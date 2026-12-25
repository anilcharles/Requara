//! The Requara server. dev/scripts/server.sh runs it on your machine.
//! Its settings are REQUARA_* environment variables; it listens on REQUARA_ADDR.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use requara_server::{
    app, backup, config, db,
    jobs::{self, schedule},
    routes::sync_requests::SavedRequests,
    secrets::{Provider, Store, transfer},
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
    let done = match std::env::args().nth(1).as_deref() {
        None => run().await,
        Some("migrate-secrets") => migrate_secrets().await,
        Some(other) => Err(anyhow::anyhow!(
            "unknown command {other:?}: run without one to serve, or migrate-secrets"
        )),
    };
    if let Err(e) = done {
        tracing::error!(error = %format!("{e:#}"), "requara stopped");
        std::process::exit(1);
    }
    Ok(())
}

/// Moves what is saved from the provider REQUARA_SECRETS_FROM names to the configured one
/// (secrets::transfer). The server may keep running.
async fn migrate_secrets() -> Result<()> {
    let from = std::env::var("REQUARA_SECRETS_FROM")
        .ok()
        .filter(|v| !v.is_empty())
        .context("set REQUARA_SECRETS_FROM to the provider the secrets were saved with")?;
    let from = Provider::parse(&from)?;
    let cfg = config::load().await?;
    // The server's own start brings the database up to date.
    let pool = db::start(&cfg.database_url, None).await?;
    let to = Store::open(cfg.provider, pool.clone()).await?;
    let from = transfer::source(from, pool.clone(), &|k| std::env::var(k).ok()).await?;
    let paths: Vec<String> = requara_ask::provider::Kind::ALL
        .iter()
        .map(|k| format!("requara/{}/ask/{}", cfg.env, k.id()))
        .collect();
    let moved = transfer::run(&pool, &from, &to, &paths).await?;
    println!(
        "Moved {} environment secrets and {} Ask Requara keys from {} to {}; {} were already there.",
        moved.secrets,
        moved.keys,
        from.name(),
        to.name(),
        moved.already
    );
    if !moved.unreadable.is_empty() {
        anyhow::bail!(
            "{} secrets can't be read by either provider and were left as they are: {}",
            moved.unreadable.len(),
            moved.unreadable.join(", ")
        );
    }
    Ok(())
}

async fn run() -> Result<()> {
    // The signal is caught from the first line, as Go's run does: a stop during start-up ends
    // the start instead of being lost until the server listens.
    let (stop, stopping) = watch::channel(false);
    // One budget for the whole stop, from the signal, as Go's one 10-second context for
    // srv.Shutdown and jobClient.Stop.
    let deadline: std::sync::Arc<std::sync::OnceLock<tokio::time::Instant>> = Default::default();
    let set_deadline = deadline.clone();
    let caught: std::sync::Arc<std::sync::OnceLock<&'static str>> = Default::default();
    let set_caught = caught.clone();
    tokio::spawn(async move {
        let signal = shutdown_signal().await;
        let _ = set_caught.set(signal);
        let _ = set_deadline.set(tokio::time::Instant::now() + SHUTDOWN);
        let _ = stop.send(true);
    });
    let started = tokio::select! {
        r = start() => r?,
        _ = stopped(stopping.clone()) => {
            // Go's start-up steps fail with the cancelled context.
            anyhow::bail!("context canceled");
        }
    };
    serve(started, stopping, deadline, caught).await
}

/// What start-up made, for serving.
struct Started {
    cfg: config::Config,
    pool: sqlx::PgPool,
    state: std::sync::Arc<requara_server::routes::AppState>,
    static_dir: Option<PathBuf>,
    job_client: jobs::Client,
}

async fn start() -> Result<Started> {
    let cfg = config::load().await?;
    tracing::info!(env = %cfg.env, "secrets loaded from {}", cfg.provider.name());
    let backup = backup::new_with(
        &cfg.backup_method,
        &cfg.backup_dir,
        cfg.backup_keep,
        &cfg.backup_s3,
        &cfg.backup_sftp,
    )?;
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
    if let ("dev", Some(store)) = (cfg.env.as_str(), &state.store) {
        seed::run(
            &pool,
            store.as_ref(),
            &cfg.public_url,
            &state.admins,
            &SavedRequests,
        )
        .await?;
        seed::invite(&pool, &cfg.demo_invites).await?;
    }
    let job_client = jobs::start(pool.clone(), state.services.smtp.clone()).await?;
    Ok(Started {
        cfg,
        pool,
        state,
        static_dir,
        job_client,
    })
}

async fn serve(
    started: Started,
    stopping: watch::Receiver<bool>,
    deadline: std::sync::Arc<std::sync::OnceLock<tokio::time::Instant>>,
    caught: std::sync::Arc<std::sync::OnceLock<&'static str>>,
) -> Result<()> {
    let Started {
        cfg,
        pool,
        state,
        static_dir,
        job_client,
    } = started;
    let addr = cfg.addr.clone();
    let listener = listen(&addr)
        .await
        .with_context(|| format!("listen on {addr}"))?;
    // Every minute: run the monitors that are due.
    let monitors = {
        let state = state.clone();
        tokio::spawn(schedule::every(Duration::from_secs(60), move || {
            requara_server::routes::monitors::run_due_monitors(state.clone())
        }))
    };
    let running_monitors = state.services.monitors.clone();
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

    {
        // Without this line a stopped server's log just ends on its last request.
        let (stopping, caught) = (stopping.clone(), caught.clone());
        tokio::spawn(async move {
            stopped(stopping).await;
            let signal = caught.get().copied().unwrap_or("");
            tracing::info!(signal, "requara shutting down");
        });
    }
    let deadline = move || {
        *deadline
            .get()
            .unwrap_or(&(tokio::time::Instant::now() + SHUTDOWN))
    };
    let router = app::router_with_state(static_dir, Some(state));
    tracing::info!(addr = %addr, app = %cfg.frontend_url, "requara listening (rust)");
    // Go's HTTPServer: the router with the slow-client limits.
    let serving = requara_server::serve::serve(
        listener,
        router,
        requara_server::serve::Limits::default(),
        stopped(stopping.clone()),
    );
    // An open stream (mock calls) would keep the server up for good: Go's Shutdown gives up
    // after 10 seconds too.
    tokio::select! {
        r = serving => r?,
        _ = async { stopped(stopping).await; tokio::time::sleep_until(deadline()).await } => {}
    }
    monitors.abort();
    running_monitors.stop();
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

/// Go's ":8080" listens on every address, IPv6 and IPv4: one IPv6 socket that also takes
/// IPv4, or IPv4 alone where the host has no IPv6. Any other address is bound as written.
async fn listen(addr: &str) -> Result<TcpListener> {
    let Some(port) = addr.strip_prefix(':') else {
        return Ok(TcpListener::bind(addr).await?);
    };
    // An empty port is any free port, as Go's net.Listen picks one.
    let port: u16 = if port.is_empty() { 0 } else { port.parse()? };
    match dual_stack(port) {
        Ok(l) => Ok(l),
        Err(_) => Ok(TcpListener::bind(("0.0.0.0", port)).await?),
    }
}

fn dual_stack(port: u16) -> std::io::Result<TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};
    let s = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    s.set_only_v6(false)?;
    s.set_reuse_address(true)?;
    s.set_nonblocking(true)?;
    let any = std::net::SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, port));
    s.bind(&any.into())?;
    s.listen(1024)?;
    TcpListener::from_std(s.into())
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
    use super::listen;
    use tokio::net::TcpStream;

    #[tokio::test]
    async fn a_port_alone_listens_on_ipv4_and_ipv6() {
        let l = listen(":").await.unwrap();
        let port = l.local_addr().unwrap().port();
        TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        // A host without IPv6 falls back to IPv4 only.
        if l.local_addr().unwrap().is_ipv6() {
            TcpStream::connect(("::1", port)).await.unwrap();
        }
    }

    #[tokio::test]
    async fn an_address_is_bound_as_written() {
        let l = listen("127.0.0.1:0").await.unwrap();
        assert!(l.local_addr().unwrap().ip().is_loopback());
    }
}
