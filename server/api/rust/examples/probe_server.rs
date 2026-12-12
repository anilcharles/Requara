//! The Rust server with the test routes of http::probe (#921), for checking a
//! session cookie or API key made by the Go server against Rust, through
//! dev/scripts/strangler_proxy.py. Dev only; it is not part of the shipped server.
//!
//!   cargo run --example probe_server -- <database url> <listen address>
//!
//! It runs the start-up (migrations) on the database like the server would, so give it
//! a throwaway or a copy. Nothing is claimed in parity/claims.json: the proxy takes a claims
//! file of its own (dev/scripts/e2e_rust_auth.py writes one).

use std::net::SocketAddr;

use requara_server::{app, backup, db, http::probe};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(url), Some(addr)) = (args.first(), args.get(1)) else {
        anyhow::bail!("usage: probe_server <database url> <listen address, e.g. 127.0.0.1:8090>");
    };
    let backup = backup::new("off", "", 5)?;
    let pool = db::start(url, backup.as_deref()).await?;
    let router = app::router().merge(probe::router(pool));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("probe server on http://{addr}");
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}
