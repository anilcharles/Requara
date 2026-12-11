//! Runs the server's database start-up (backup if the schema is older, then the
//! migrations) against one database, without OpenBao. Used to check a copy of a
//! real database before the server runs against it:
//!
//!   cargo run --example start_db -- <database url> [file|database|off] [backup dir]
//!
//! It changes the database it is given, the way the server would: take a copy first.

use requara_server::{backup, db};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let url = args.first().ok_or_else(|| {
        anyhow::anyhow!("usage: start_db <database url> [file|database|off] [backup dir]")
    })?;
    let method = args.get(1).map(String::as_str).unwrap_or("off");
    let dir = args.get(2).map(String::as_str).unwrap_or("");
    let backup = backup::new(method, dir, 5)?;
    let pool = db::start(url, backup.as_deref()).await?;
    pool.close().await;
    println!("started: schema is current");
    Ok(())
}
