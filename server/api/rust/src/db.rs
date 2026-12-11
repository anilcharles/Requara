//! Start-up database work (internal/db/db.go and backup.go): back up an older
//! schema, open the pool, migrate. A failed backup stops here, before any migration.

use anyhow::{Context, Result};
use sqlx::{PgPool, postgres::PgPoolOptions};

use crate::{backup, migrate};

/// Backs up (when the backup method is set and the schema is older), opens the
/// pool and applies the migrations. Returns the pool.
pub async fn start(db_url: &str, backup: Option<&dyn backup::Saver>) -> Result<PgPool> {
    backup::backup_if_older(db_url, backup, chrono::Utc::now())
        .await
        .context("backup before migration failed, not migrating")?;
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(db_url)
        .await
        .context("postgres")?;
    let migrations = migrate::embedded()?;
    if let Err(e) = migrate::up(&pool, &migrations).await {
        pool.close().await;
        return Err(e);
    }
    Ok(pool)
}
