//! Background work on the River job queue (internal/jobs/jobs.go): email for publish
//! notifications and workspace invites.
//!
//! The queue is River's own: the same river_job table, job kinds and arguments, so a job
//! queued by either server is run by the other. The Go server's start-up creates the River
//! tables (River's migrator runs in internal/db); this module does not migrate, and refuses
//! to start without them.

pub mod args;
pub mod email;
pub mod monitor_runs;
pub mod published;
pub mod queue;
pub mod schedule;
mod smtp;

use anyhow::{Result, bail};
use sqlx::PgPool;

pub use args::{EmailArgs, PublishedArgs};
pub use queue::Client;

/// Where mail goes: the SMTP server (host:port) and the From header.
#[derive(Debug, Clone, Default)]
pub struct Smtp {
    pub addr: String,
    pub from: String,
}

/// Starts the job client: it polls the queue and runs the jobs, up to five at a time, until
/// stop is called. It needs the River tables (river_job) to be there.
pub async fn start(pool: PgPool, smtp: Smtp) -> Result<Client> {
    let present: bool = sqlx::query_scalar("SELECT to_regclass('river_job') IS NOT NULL")
        .fetch_one(&pool)
        .await?;
    if !present {
        bail!(
            "the job queue tables (river_job) are missing; the Go server's migration creates them"
        );
    }
    Ok(Client::start(pool, smtp))
}
