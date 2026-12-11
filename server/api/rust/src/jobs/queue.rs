//! The queue: River's table and rules, as River v0.51.2 uses them. Inserting a job writes the
//! same row River's Insert does (default queue, priority, five attempts' worth of retries
//! before a discard). The client polls for available jobs, runs them with five workers, and
//! records each outcome the way River does: completed, retryable with a back-off, or
//! discarded after the last attempt. Errors are appended to the job's errors list.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use chrono::{Local, Utc};
use serde::Serialize;
use serde_json::json;
use sqlx::{Executor, PgPool, Postgres};
use tokio::{
    sync::{Semaphore, watch},
    task::JoinHandle,
};

use super::{
    Smtp,
    args::{EmailArgs, KIND_EMAIL, KIND_PUBLISHED, PublishedArgs},
    email, published,
};

/// River's default queue name.
pub const QUEUE: &str = "default";
/// The most jobs run at once (River's MaxWorkers for the default queue).
pub const MAX_WORKERS: usize = 5;
/// How often the rescuer and the cleaner run (River's maintenance runs about once a minute).
const MAINTENANCE: Duration = Duration::from_secs(60);
/// A job still running after this is taken back (River's RescueStuckJobsAfter default).
pub const STUCK_AFTER: Duration = Duration::from_secs(60 * 60);
/// How often the client looks for new jobs.
const POLL: Duration = Duration::from_millis(500);
/// River's default MaxAttempts.
const MAX_ATTEMPTS: i16 = 25;

/// Queues one job of the given kind with River's defaults, and returns its id. It works
/// on a pool or inside a transaction, as River's InsertTx does.
pub async fn insert<'c, E>(exec: E, kind: &str, args: &impl Serialize) -> Result<i64>
where
    E: Executor<'c, Database = Postgres>,
{
    let args = serde_json::to_string(args)?;
    let id = sqlx::query_scalar(
        "INSERT INTO river_job (args, kind, max_attempts, metadata, priority, queue, scheduled_at, state, tags) \
         VALUES ($1::text::jsonb, $2, $3, '{}'::jsonb, 1, $4, now(), 'available', '{}') RETURNING id",
    )
    .bind(args)
    .bind(kind)
    .bind(MAX_ATTEMPTS)
    .bind(QUEUE)
    .fetch_one(exec)
    .await?;
    Ok(id)
}

/// A running job client. Stop it with stop; it finishes the jobs it has started first.
pub struct Client {
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl Client {
    pub(super) fn start(pool: PgPool, smtp: Smtp) -> Self {
        let (stop, rx) = watch::channel(false);
        let task = tokio::spawn(run(pool, smtp, rx));
        Self { stop, task }
    }

    /// Stops taking jobs and waits until the running ones have finished.
    pub async fn stop(self) {
        let _ = self.stop.send(true);
        let _ = self.task.await;
    }
}

/// A job as the client fetched it.
#[derive(Debug, Clone)]
struct Job {
    id: i64,
    kind: String,
    args: String,
    attempt: i16,
    max_attempts: i16,
}

async fn run(pool: PgPool, smtp: Smtp, mut stop: watch::Receiver<bool>) {
    let slots = Arc::new(Semaphore::new(MAX_WORKERS));
    let client_id = format!("requara-rs-{}", uuid::Uuid::new_v4());
    let mut tick = tokio::time::interval(POLL);
    let mut last_maintenance: Option<Instant> = None;
    loop {
        tokio::select! {
            _ = stop.changed() => break,
            _ = tick.tick() => {}
        }
        if last_maintenance.is_none_or(|t| t.elapsed() >= MAINTENANCE) {
            last_maintenance = Some(Instant::now());
            if let Err(e) = rescue_stuck(&pool, STUCK_AFTER).await {
                tracing::warn!(error = %format!("{e:#}"), "rescuing stuck jobs");
            }
            if let Err(e) = clean(&pool).await {
                tracing::warn!(error = %format!("{e:#}"), "cleaning finished jobs");
            }
        }
        if let Err(e) = promote(&pool).await {
            tracing::warn!(error = %format!("{e:#}"), "moving due retries to available");
        }
        let free = slots.available_permits();
        if free == 0 {
            continue;
        }
        let jobs = match fetch(&pool, free, &client_id).await {
            Ok(jobs) => jobs,
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "fetching jobs");
                continue;
            }
        };
        for job in jobs {
            let permit = Arc::clone(&slots)
                .acquire_owned()
                .await
                .expect("semaphore is never closed");
            let (pool, smtp) = (pool.clone(), smtp.clone());
            tokio::spawn(async move {
                let _permit = permit;
                run_job(&pool, &smtp, job).await;
            });
        }
    }
    // Wait for the running jobs: they hold every permit until they finish.
    let _ = slots.acquire_many(MAX_WORKERS as u32).await;
}

/// Moves retryable and scheduled jobs that are due to available (River's maintenance does
/// this too; doing it again is harmless).
/// Takes back jobs left in 'running' after a crash or a worker that never returned: they are
/// retried, discarded when no attempt is left, or cancelled when a cancel was asked for
/// (River's rescuer does the same). Returns how many were taken back.
pub async fn rescue_stuck(pool: &PgPool, after: Duration) -> Result<u64> {
    let n = sqlx::query(
        "UPDATE river_job SET \
           state = CASE WHEN metadata ? 'cancel_attempted_at' THEN 'cancelled' \
                        WHEN attempt >= max_attempts THEN 'discarded' ELSE 'retryable' END::river_job_state, \
           finalized_at = CASE WHEN metadata ? 'cancel_attempted_at' OR attempt >= max_attempts \
                               THEN now() ELSE NULL END, \
           scheduled_at = now(), \
           errors = array_append(COALESCE(errors, '{}'), jsonb_build_object( \
             'at', now()::text, 'attempt', attempt, \
             'error', 'rescued: the job was still running after the rescue period', 'trace', '')) \
         WHERE state = 'running' AND attempted_at < now() - make_interval(secs => $1::float8)",
    )
    .bind(after.as_secs_f64())
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n)
}

/// Deletes finished jobs past River's retention: completed and cancelled after a day,
/// discarded after a week. A thousand rows at most per run. Returns how many were deleted.
pub async fn clean(pool: &PgPool) -> Result<u64> {
    let n = sqlx::query(
        "DELETE FROM river_job WHERE id IN (SELECT id FROM river_job WHERE \
           (state IN ('completed', 'cancelled') AND finalized_at < now() - interval '24 hours') OR \
           (state = 'discarded' AND finalized_at < now() - interval '7 days') LIMIT 1000)",
    )
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n)
}

async fn promote(pool: &PgPool) -> Result<()> {
    sqlx::query(
        "UPDATE river_job SET state = 'available' \
         WHERE state IN ('retryable', 'scheduled') AND scheduled_at <= now()",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Takes up to limit available jobs of the kinds this client runs, marking them running.
async fn fetch(pool: &PgPool, limit: usize, client_id: &str) -> Result<Vec<Job>> {
    let kinds = vec![KIND_EMAIL.to_string(), KIND_PUBLISHED.to_string()];
    let rows: Vec<(i64, String, String, i16, i16)> = sqlx::query_as(
        "WITH locked AS ( \
           SELECT id FROM river_job \
           WHERE state = 'available' AND queue = $1 AND kind = ANY($2::text[]) AND scheduled_at <= now() \
           ORDER BY priority ASC, scheduled_at ASC, id ASC \
           LIMIT $3 FOR UPDATE SKIP LOCKED) \
         UPDATE river_job SET state = 'running', attempt = river_job.attempt + 1, attempted_at = now(), \
           attempted_by = array_append(COALESCE(river_job.attempted_by, '{}'), $4) \
         FROM locked WHERE river_job.id = locked.id \
         RETURNING river_job.id, river_job.kind, river_job.args::text, river_job.attempt, river_job.max_attempts",
    )
    .bind(QUEUE)
    .bind(kinds)
    .bind(limit as i64)
    .bind(client_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, kind, args, attempt, max_attempts)| Job {
            id,
            kind,
            args,
            attempt,
            max_attempts,
        })
        .collect())
}

async fn run_job(pool: &PgPool, smtp: &Smtp, job: Job) {
    let result = work(pool, smtp, &job).await;
    let recorded = match result {
        Ok(()) => complete(pool, job.id).await,
        Err(e) => {
            tracing::warn!(job = job.id, kind = %job.kind, attempt = job.attempt, error = %format!("{e:#}"), "job failed");
            fail(pool, &job, &format!("{e:#}")).await
        }
    };
    if let Err(e) = recorded {
        tracing::error!(job = job.id, error = %format!("{e:#}"), "recording a job's outcome");
    }
}

async fn work(pool: &PgPool, smtp: &Smtp, job: &Job) -> Result<()> {
    match job.kind.as_str() {
        KIND_EMAIL => {
            let args: EmailArgs = serde_json::from_str(&job.args)?;
            email::send(&smtp.addr, &smtp.from, &args, Local::now().fixed_offset()).await
        }
        KIND_PUBLISHED => {
            let args: PublishedArgs = serde_json::from_str(&job.args)?;
            published::run(pool, &args).await
        }
        other => Err(anyhow!("unknown job kind {other:?}")),
    }
}

async fn complete(pool: &PgPool, id: i64) -> Result<()> {
    sqlx::query("UPDATE river_job SET state = 'completed', finalized_at = now() WHERE id = $1 AND state = 'running'")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Records a failed attempt. The job is retried after River's back-off, or discarded
/// once it has used its last attempt.
async fn fail(pool: &PgPool, job: &Job, message: &str) -> Result<()> {
    let attempt_error = json!({
        "at": Utc::now().to_rfc3339(),
        "attempt": job.attempt,
        "error": message,
        "trace": "",
    })
    .to_string();
    if job.attempt >= job.max_attempts {
        sqlx::query(
            "UPDATE river_job SET state = 'discarded', finalized_at = now(), \
             errors = array_append(COALESCE(errors, '{}'), $2::text::jsonb) WHERE id = $1 AND state = 'running'",
        )
        .bind(job.id)
        .bind(attempt_error)
        .execute(pool)
        .await?;
    } else {
        sqlx::query(
            "UPDATE river_job SET state = 'retryable', scheduled_at = now() + make_interval(secs => $3::float8), \
             errors = array_append(COALESCE(errors, '{}'), $2::text::jsonb) WHERE id = $1 AND state = 'running'",
        )
        .bind(job.id)
        .bind(attempt_error)
        .bind(retry_delay_secs(job.attempt))
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// River's default back-off: attempt⁴ seconds plus a few, so the retries spread out.
pub fn retry_delay_secs(attempt: i16) -> f64 {
    f64::from(attempt).powi(4) + 3.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_off_grows_with_each_attempt() {
        assert_eq!(retry_delay_secs(1), 4.0);
        assert_eq!(retry_delay_secs(2), 19.0);
        assert!(retry_delay_secs(3) > retry_delay_secs(2));
    }
}
