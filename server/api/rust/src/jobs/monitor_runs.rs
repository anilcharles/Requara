//! Which monitors are running: how many scheduled ones at once, how long one may take, and that no
//! monitor runs twice at the same time, on this server or another one on the same database.

use std::collections::HashSet;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sqlx::{Connection, PgConnection, PgPool};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;

/// How many scheduled monitors one server runs at once.
pub const AT_ONCE: usize = 8;
/// The longest a run may take.
pub const LONGEST: Duration = Duration::from_secs(10 * 60);
/// How long the lock connection may take to answer before it is given up.
const LOCK_ANSWER: Duration = Duration::from_secs(10);

pub struct MonitorRuns {
    slots: Arc<Semaphore>,
    at_once: usize,
    /// The longest a run may take: LONGEST, less in tests.
    pub longest: Duration,
    tasks: Mutex<JoinSet<()>>,
    locks: Arc<Locks>,
}

impl Default for MonitorRuns {
    fn default() -> Self {
        Self::new(AT_ONCE, LONGEST)
    }
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl MonitorRuns {
    pub fn new(at_once: usize, longest: Duration) -> Self {
        Self {
            slots: Arc::new(Semaphore::new(at_once)),
            at_once,
            longest,
            tasks: Default::default(),
            locks: Default::default(),
        }
    }

    /// Waits until another scheduled monitor may run.
    pub async fn slot(&self) -> OwnedSemaphorePermit {
        let slot = self.slots.clone().acquire_owned().await;
        slot.expect("the semaphore is never closed")
    }

    /// Runs a scheduled monitor beside the others. It gives its slot back when it is done.
    pub fn start(
        &self,
        slot: OwnedSemaphorePermit,
        run: impl Future<Output = ()> + Send + 'static,
    ) {
        let mut tasks = locked(&self.tasks);
        while let Some(done) = tasks.try_join_next() {
            if let Err(e) = done
                && e.is_panic()
            {
                tracing::error!(error = %e, "monitor run failed");
            }
        }
        tasks.spawn(async move {
            run.await;
            drop(slot);
        });
    }

    /// Waits until no scheduled monitor is running.
    pub async fn idle(&self) {
        let all = self.slots.acquire_many(self.at_once as u32).await;
        drop(all.expect("the semaphore is never closed"));
    }

    /// Ends the scheduled runs, for a server that stops.
    pub fn stop(&self) {
        locked(&self.tasks).abort_all();
    }

    /// Marks the monitor as running until the lock is released or dropped. None when it already
    /// runs, here or on another server.
    pub async fn lock(&self, pool: &PgPool, id: &str) -> Result<Option<RunLock>, sqlx::Error> {
        if !locked(&self.locks.running).insert(id.to_string()) {
            return Ok(None);
        }
        let lock = RunLock {
            locks: Some(self.locks.clone()),
            id: id.to_string(),
        };
        if self.locks.take(pool, id).await? {
            return Ok(Some(lock));
        }
        lock.release().await;
        Ok(None)
    }
}

/// The monitors this server runs. Each also has an advisory lock in the database, which other
/// servers see and which Postgres frees when the server goes away. All of them are held by one
/// connection beside the pool's, open only while something runs: with one each, a few long runs
/// would leave no connections for anything else.
#[derive(Default)]
struct Locks {
    running: Mutex<HashSet<String>>,
    held: tokio::sync::Mutex<Held>,
}

/// The connection and the monitors whose lock it took. A lock taken twice must be freed twice, so
/// a monitor that is in running but still waits for its turn here is not among them.
#[derive(Default)]
struct Held {
    conn: Option<PgConnection>,
    taken: HashSet<String>,
}

async fn answer<T>(query: impl Future<Output = Result<T, sqlx::Error>>) -> Result<T, sqlx::Error> {
    match tokio::time::timeout(LOCK_ANSWER, query).await {
        Ok(r) => r,
        Err(_) => Err(sqlx::Error::PoolTimedOut),
    }
}

async fn try_lock(conn: &mut PgConnection, id: &str) -> Result<bool, sqlx::Error> {
    let sql = "SELECT pg_try_advisory_lock(hashtextextended('requara:monitor:' || $1, 0))";
    answer(sqlx::query_scalar(sql).bind(id).fetch_one(conn)).await
}

impl Locks {
    async fn take(&self, pool: &PgPool, id: &str) -> Result<bool, sqlx::Error> {
        let mut held = self.held.lock().await;
        if let Some(c) = held.conn.as_mut()
            && let Ok(got) = try_lock(c, id).await
        {
            if got {
                held.taken.insert(id.to_string());
            }
            return Ok(got);
        }
        // No connection yet, or it broke and its locks went with it: take those again, too.
        held.conn = None;
        let mut fresh = answer(PgConnection::connect_with(&pool.connect_options())).await?;
        for other in &held.taken {
            try_lock(&mut fresh, other).await?;
        }
        let got = try_lock(&mut fresh, id).await?;
        held.conn = Some(fresh);
        if got {
            held.taken.insert(id.to_string());
        }
        Ok(got)
    }

    async fn release(&self, id: &str) {
        let mut held = self.held.lock().await;
        held.taken.remove(id);
        if let Some(c) = held.conn.as_mut() {
            let sql = "SELECT pg_advisory_unlock(hashtextextended('requara:monitor:' || $1, 0))";
            if answer(sqlx::query(sql).bind(id).execute(c)).await.is_err() {
                held.conn = None;
            }
        }
        let last = {
            let mut running = locked(&self.running);
            running.remove(id);
            running.is_empty()
        };
        if last && let Some(c) = held.conn.take() {
            let _ = answer(c.close()).await;
        }
    }
}

/// A monitor that is running.
pub struct RunLock {
    /// None once released.
    locks: Option<Arc<Locks>>,
    id: String,
}

impl RunLock {
    pub async fn release(mut self) {
        if let Some(locks) = self.locks.clone() {
            locks.release(&self.id).await;
            self.locks = None;
        }
    }
}

/// A run that was cut off (its caller hung up, the server stops) is released beside it.
impl Drop for RunLock {
    fn drop(&mut self) {
        if let Some(locks) = self.locks.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let id = std::mem::take(&mut self.id);
            runtime.spawn(async move { locks.release(&id).await });
        }
    }
}
