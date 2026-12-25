//! The work main starts on a timer.

use std::future::Future;
use std::time::Duration;

use sqlx::PgPool;

/// Go's every: runs f once per interval, first after one interval, until the task is aborted.
/// A run that takes longer than the interval delays the next one instead of stacking them up.
pub async fn every<F, Fut>(interval: Duration, mut f: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = ()>,
{
    let mut tick = tokio::time::interval(interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await; // the first tick is immediate
    loop {
        tick.tick().await;
        f().await;
    }
}

/// Go's Prune: drops audit events older than the retention (0 keeps them forever) and expired
/// sign-in state, and request versions past the admin's time. Errors are logged (audit) or ignored, and the next run tries again.
pub async fn prune(pool: &PgPool, audit_retention_days: i64) {
    if audit_retention_days > 0 {
        let res = sqlx::query(
            "DELETE FROM audit_events WHERE at < now() - make_interval(days => $1::int)",
        )
        .bind(audit_retention_days)
        .execute(pool)
        .await;
        match res {
            Err(e) => tracing::error!(error = %e, "audit prune"),
            Ok(r) if r.rows_affected() > 0 => tracing::info!(
                deleted = r.rows_affected(),
                retention_days = audit_retention_days,
                "audit log pruned"
            ),
            Ok(_) => {}
        }
    }
    for sql in [
        "DELETE FROM auth_states WHERE expires_at < now()",
        "DELETE FROM email_logins WHERE expires_at < now() - interval '1 day'",
        "DELETE FROM desktop_codes WHERE expires_at < now()",
        "DELETE FROM sessions WHERE expires_at < now()",
    ] {
        let _ = sqlx::query(sql).execute(pool).await;
    }
    crate::routes::versions::prune(pool).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[tokio::test]
    async fn every_waits_one_interval_before_the_first_run() {
        let n = Arc::new(AtomicUsize::new(0));
        let seen = n.clone();
        let task = tokio::spawn(every(Duration::from_millis(200), move || {
            let n = n.clone();
            async move {
                n.fetch_add(1, Ordering::SeqCst);
            }
        }));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(seen.load(Ordering::SeqCst), 0);
        tokio::time::timeout(Duration::from_secs(30), async {
            while seen.load(Ordering::SeqCst) < 2 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("it runs again after each interval");
        task.abort();
    }
}
