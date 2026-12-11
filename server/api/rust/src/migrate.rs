//! Schema migrations, run the way the Go server runs them (goose v3): the same
//! SQL files, each applied in its own transaction, recorded in the goose_db_version
//! table, so an install moves between the two servers with no step in between.
//! Only the "-- +goose Up" section of each file runs.

use anyhow::{Context, Result, bail};
use sqlx::{Acquire, AssertSqlSafe, PgConnection, PgPool};

include!(concat!(env!("OUT_DIR"), "/migrations.rs"));

/// One migration: its goose version (the number before the first "_" of the file
/// name) and the SQL of its Up section.
#[derive(Debug, Clone, PartialEq)]
pub struct Migration {
    pub version: i64,
    pub name: String,
    pub up: String,
}

/// The migrations compiled into this binary, oldest first.
pub fn embedded() -> Result<Vec<Migration>> {
    MIGRATIONS
        .iter()
        .map(|(name, text)| parse(name, text))
        .collect()
}

/// The newest migration version in the binary (0 when there are none).
pub fn latest_version(migrations: &[Migration]) -> i64 {
    migrations.iter().map(|m| m.version).max().unwrap_or(0)
}

/// Reads one migration file. Refuses the goose annotations the Rust runner
/// does not implement, so a migration can't run differently in the two servers.
pub fn parse(name: &str, text: &str) -> Result<Migration> {
    let head = name.split('_').next().unwrap_or_default();
    let version: i64 = head
        .parse()
        .with_context(|| format!("migration {name}: no version number"))?;
    let mut up = String::new();
    let mut in_up = false;
    let mut seen_up = false;
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("-- +goose") {
            match rest.trim() {
                "Up" => {
                    in_up = true;
                    seen_up = true;
                }
                "Down" => in_up = false,
                "NO TRANSACTION" | "StatementBegin" | "StatementEnd" => {
                    bail!(
                        "migration {name}: \"-- +goose {}\" is not supported by the Rust server yet",
                        rest.trim()
                    )
                }
                _ => {}
            }
            continue;
        }
        if in_up {
            up.push_str(line);
            up.push('\n');
        }
    }
    if !seen_up {
        bail!("migration {name}: no \"-- +goose Up\" line");
    }
    Ok(Migration {
        version,
        name: name.to_string(),
        up,
    })
}

/// The schema version the database reports (goose's max applied version). None
/// for a database that was never migrated, as in the Go server.
pub async fn schema_version(conn: &mut PgConnection) -> Result<Option<i64>> {
    let exists: bool =
        sqlx::query_scalar("SELECT to_regclass('public.goose_db_version') IS NOT NULL")
            .fetch_one(&mut *conn)
            .await?;
    if !exists {
        return Ok(None);
    }
    let v: Option<i64> =
        sqlx::query_scalar("SELECT max(version_id) FROM goose_db_version WHERE is_applied")
            .fetch_one(&mut *conn)
            .await?;
    Ok(v.filter(|v| *v != 0))
}

/// Applies every migration newer than the database's version. Running it again
/// changes nothing.
pub async fn up(pool: &PgPool, migrations: &[Migration]) -> Result<()> {
    let mut conn = pool.acquire().await?;
    let exists: bool =
        sqlx::query_scalar("SELECT to_regclass('public.goose_db_version') IS NOT NULL")
            .fetch_one(&mut *conn)
            .await?;
    if !exists {
        // The same table goose creates, with its version 0 row.
        sqlx::raw_sql(
            "CREATE TABLE goose_db_version (
                 id serial NOT NULL,
                 version_id bigint NOT NULL,
                 is_applied boolean NOT NULL,
                 tstamp timestamp NULL DEFAULT now(),
                 PRIMARY KEY (id))",
        )
        .execute(&mut *conn)
        .await?;
        sqlx::query("INSERT INTO goose_db_version (version_id, is_applied) VALUES (0, true)")
            .execute(&mut *conn)
            .await?;
    }
    let current = schema_version(&mut conn).await?.unwrap_or(0);
    for m in migrations.iter().filter(|m| m.version > current) {
        let mut tx = conn.begin().await?;
        sqlx::raw_sql(AssertSqlSafe(m.up.as_str()))
            .execute(&mut *tx)
            .await
            .with_context(|| format!("migrate {}", m.name))?;
        sqlx::query("INSERT INTO goose_db_version (version_id, is_applied) VALUES ($1, true)")
            .bind(m.version)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        tracing::info!(migration = %m.name, "migrated");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_migrations_are_the_go_ones() {
        let all = embedded().unwrap();
        assert_eq!(all.len(), 6, "the six migrations of internal/db/migrations");
        assert_eq!(all[0].version, 1);
        assert_eq!(all[0].name, "00001_init.sql");
        assert_eq!(latest_version(&all), 6);
        for w in all.windows(2) {
            assert!(w[0].version < w[1].version, "versions are increasing");
        }
        assert!(
            all.iter().all(|m| !m.up.contains("-- +goose Down")),
            "Down sections are not run"
        );
    }

    #[test]
    fn only_the_up_section_is_kept() {
        let text = "-- +goose Up\nCREATE TABLE a (id int);\n\n-- +goose Down\nDROP TABLE a;\n";
        let m = parse("00007_add.sql", text).unwrap();
        assert_eq!(m.version, 7);
        assert_eq!(m.up, "CREATE TABLE a (id int);\n\n");
    }

    #[test]
    fn unsupported_annotations_are_refused() {
        assert!(
            parse(
                "00008_x.sql",
                "-- +goose Up\n-- +goose NO TRANSACTION\nSELECT 1;\n"
            )
            .is_err()
        );
        assert!(
            parse(
                "00008_x.sql",
                "-- +goose Up\n-- +goose StatementBegin\nSELECT 1;\n"
            )
            .is_err()
        );
        assert!(parse("00008_x.sql", "SELECT 1;\n").is_err(), "no Up line");
        assert!(parse("init.sql", "-- +goose Up\n").is_err(), "no version");
    }
}
