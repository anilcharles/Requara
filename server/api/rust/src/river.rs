//! River's job-queue tables (River v0.51.2, its main line), created the way River's own migrator
//! creates them: each up migration runs in one transaction and is recorded in river_migration,
//! so the Go server's migrator sees the same schema and skips what is done.
//!
//! Rust instances serialise on an advisory lock. Go's migrator takes no lock, so a Go and a Rust
//! server that start together on a fresh database can collide on one migration: one of them
//! fails inside its transaction, which rolls back. A failed migration is therefore retried,
//! re-checking what is applied, so the server that lost the race finds the migration done.

use std::time::Duration;

use anyhow::Result;
use sqlx::PgPool;

/// One River migration: its version (the file number) and its SQL.
pub struct Migration {
    pub version: i64,
    pub sql: &'static str,
}

/// River's main-line up migrations, in order. The files are copied from River's module.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: include_str!("../river/migrations/001_create_river_migration.up.sql"),
    },
    Migration {
        version: 2,
        sql: include_str!("../river/migrations/002_initial_schema.up.sql"),
    },
    Migration {
        version: 3,
        sql: include_str!("../river/migrations/003_river_job_tags_non_null.up.sql"),
    },
    Migration {
        version: 4,
        sql: include_str!("../river/migrations/004_pending_and_more.up.sql"),
    },
    Migration {
        version: 5,
        sql: include_str!("../river/migrations/005_migration_unique_client.up.sql"),
    },
    Migration {
        version: 6,
        sql: include_str!("../river/migrations/006_bulk_unique.up.sql"),
    },
    Migration {
        version: 7,
        sql: include_str!(
            "../river/migrations/007_notification_outbox_sqlite_jsonb_and_sql_cleanup.up.sql"
        ),
    },
    Migration {
        version: 8,
        sql: include_str!("../river/migrations/008_job_id_autoincrement.up.sql"),
    },
];

/// River's placeholder for the schema name; the default schema is written as nothing.
const SCHEMA_TEMPLATE: &str = "/* TEMPLATE: schema */";

/// Applies every River migration the database does not have yet. A migration that fails (for
/// example because the Go server ran it at the same moment) is retried a few times.
pub async fn migrate(pool: &PgPool) -> Result<()> {
    const ATTEMPTS: u64 = 5;
    for m in MIGRATIONS {
        let mut attempt = 1;
        loop {
            match apply(pool, m).await {
                Ok(()) => break,
                Err(e) if attempt < ATTEMPTS => {
                    tracing::warn!(version = m.version, attempt, error = %format!("{e:#}"), "river migration failed, retrying");
                    tokio::time::sleep(Duration::from_millis(200 * attempt)).await;
                    attempt += 1;
                }
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

async fn apply(pool: &PgPool, m: &Migration) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('requara-river-migrate'))")
        .execute(&mut *tx)
        .await?;
    if !applied(&mut tx, m.version).await? {
        let sql = m.sql.replace(SCHEMA_TEMPLATE, "");
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await?;
        record(&mut tx, m.version).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Whether river_migration has the line column (River added it in migration 005).
async fn has_line(conn: &mut sqlx::PgConnection) -> Result<bool> {
    let has: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM information_schema.columns \
         WHERE table_schema = current_schema() AND table_name = 'river_migration' AND column_name = 'line')",
    )
    .fetch_one(conn)
    .await?;
    Ok(has)
}

async fn applied(conn: &mut sqlx::PgConnection, version: i64) -> Result<bool> {
    if !sqlx::query_scalar::<_, bool>("SELECT to_regclass('river_migration') IS NOT NULL")
        .fetch_one(&mut *conn)
        .await?
    {
        return Ok(false);
    }
    if has_line(&mut *conn).await? {
        let done: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM river_migration WHERE line = 'main' AND version = $1)",
        )
        .bind(version)
        .fetch_one(conn)
        .await?;
        Ok(done)
    } else {
        let done: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM river_migration WHERE version = $1)")
                .bind(version)
                .fetch_one(conn)
                .await?;
        Ok(done)
    }
}

async fn record(conn: &mut sqlx::PgConnection, version: i64) -> Result<()> {
    if has_line(&mut *conn).await? {
        sqlx::query("INSERT INTO river_migration (line, version) VALUES ('main', $1) ON CONFLICT DO NOTHING")
            .bind(version)
            .execute(conn)
            .await?;
    } else {
        sqlx::query("INSERT INTO river_migration (version) VALUES ($1)")
            .bind(version)
            .execute(conn)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_run_in_order_from_one() {
        for (i, m) in MIGRATIONS.iter().enumerate() {
            assert_eq!(m.version, i as i64 + 1);
            assert!(!m.sql.trim().is_empty());
        }
        assert_eq!(
            MIGRATIONS.len(),
            8,
            "River v0.51.2 has eight main-line migrations"
        );
    }
}
