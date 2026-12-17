//! The Rust server with the sessions and API key routes (routes::keys) and an empty list of
//! sign-in providers, for checking them against the Go server through
//! dev/scripts/strangler_proxy.py (dev/scripts/e2e_rust_keys.py). Dev only; not part of the
//! shipped server.
//!
//!   cargo run --example keys_server -- <database url> <listen address>
//!
//! It runs the start-up (migrations) on the database like the server would, so give it a
//! throwaway or a copy.

use std::net::SocketAddr;
use std::sync::Arc;

use requara_server::{app, auth::manager::Manager, backup, db, routes::AppState};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(url), Some(addr)) = (args.first(), args.get(1)) else {
        anyhow::bail!("usage: keys_server <database url> <listen address, e.g. 127.0.0.1:8090>");
    };
    let backup = backup::new("off", "", 5)?;
    let pool = db::start(url, backup.as_deref()).await?;
    let state = Arc::new(AppState {
        pool,
        frontend_url: "http://localhost".into(),
        org_name: String::new(),
        publisher_groups: vec![],
        admin_groups: vec![],
        admins: vec![],
        allowed_domains: vec![],
        admin: Default::default(),
        services: Default::default(),
        public_url: String::new(),
        hub: requara_server::events::Hub::new(),
        bao: None,
        signin: Manager::new(
            vec![],
            "http://localhost",
            vec![0; 32],
            reqwest::Client::new(),
        ),
    });
    let router = app::router_with_state(None, Some(state));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("keys server on http://{addr}");
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}
