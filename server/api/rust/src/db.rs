//! Start-up database work (internal/db/db.go and backup.go): back up an older
//! schema, open the pool, migrate. A failed backup stops here, before any migration.

use anyhow::{Context, Result, bail};
use sqlx::{PgPool, postgres::PgPoolOptions};

use crate::{backup, migrate};

/// Backs up (when the backup method is set and the schema is older), opens the
/// pool and applies the migrations. Returns the pool.
pub async fn start(db_url: &str, backup: Option<&dyn backup::Saver>) -> Result<PgPool> {
    check_url(db_url)?;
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

/// Only a postgres:// URL is read. Go's pgx also takes a libpq key=value string
/// ("host=db user=… dbname=…"); that is refused here, by name, never echoed
/// (it holds the password).
pub fn check_url(db_url: &str) -> Result<()> {
    let scheme = db_url.split_once("://").map(|(s, _)| s);
    if !matches!(scheme, Some("postgres" | "postgresql")) {
        bail!(
            "the database setting (url in OpenBao secret/requara/<env>/postgres) is not a postgres:// URL; \
             the Rust server does not read key=value connection strings yet: write it as postgres://user:password@host:port/database"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_postgres_urls_are_read() {
        assert!(check_url("postgres://u:p@h:5432/db").is_ok());
        assert!(check_url("postgresql://u@h/db?sslmode=disable").is_ok());
        let err = check_url("host=db user=u password=hunter2 dbname=requara").unwrap_err();
        assert!(
            !format!("{err:#}").contains("hunter2"),
            "the secret is not echoed"
        );
        assert!(check_url("mysql://u@h/db").is_err());
    }
}
