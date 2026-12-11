//! The backup taken before an older schema is migrated (internal/db/backup.go
//! and backup_methods.go). A failed backup stops start-up before any migration.
//! The file and database methods are ported; s3 and sftp are refused until
//! they are (the Go server keeps them).

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::LazyLock,
};

use anyhow::{Context, Result, bail};
use futures::future::BoxFuture;
use regex::Regex;
use sqlx::{AssertSqlSafe, Connection, PgConnection};

use crate::migrate;

/// Something that can take a backup of the database before a migration.
pub trait Saver: Send + Sync {
    fn method(&self) -> &'static str;
    /// Backs up `source` as `name`; returns where the backup went and how to go back.
    fn save<'a>(
        &'a self,
        db_url: &'a str,
        source: &'a str,
        name: &'a str,
    ) -> BoxFuture<'a, Result<(String, String)>>;
}

/// The backup method chosen by REQUARA_BACKUP_METHOD. None for "off".
pub fn new(method: &str, dir: &str, keep: usize) -> Result<Option<Box<dyn Saver>>> {
    match method {
        "file" => {
            if dir.is_empty() {
                bail!("REQUARA_BACKUP_DIR must be set for the file backup method");
            }
            Ok(Some(Box::new(FileBackup {
                dir: PathBuf::from(dir),
                keep,
                pg_dump: "pg_dump".into(),
            })))
        }
        "database" => Ok(Some(Box::new(DatabaseBackup))),
        "off" => Ok(None),
        "s3" | "sftp" => bail!(
            "REQUARA_BACKUP_METHOD {method}: not in the Rust server yet; use file, database or off, or the Go server"
        ),
        other => bail!("REQUARA_BACKUP_METHOD {other:?}: use file, database, s3, sftp or off"),
    }
}

/// Backs up the database when its schema is older than this build. Returns where
/// the backup went, or None when none was needed (fresh or current schema, or no backup method).
pub async fn backup_if_older(
    db_url: &str,
    backup: Option<&dyn Saver>,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<Option<String>> {
    let Some(backup) = backup else {
        return Ok(None);
    };
    let latest = migrate::latest_version(&migrate::embedded()?);
    let mut conn = PgConnection::connect(db_url).await.context("postgres")?;
    let source: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&mut conn)
        .await?;
    let version = migrate::schema_version(&mut conn).await;
    let _ = conn.close().await;
    let version = match version? {
        Some(v) if v < latest => v,
        _ => return Ok(None),
    };
    let name = backup_name(&source, version, now);
    tracing::info!(database = %source, schema_version = version, target_version = latest, method = backup.method(), backup = %name,
        "database schema is older than this version; backing it up before migrating");
    let (where_, restore) = backup.save(db_url, &source, &name).await?;
    tracing::info!(method = backup.method(), backup = %where_, go_back = %restore, "database backup taken");
    Ok(Some(where_))
}

/// <db>_backup_v<version>_<UTC time>, shortened to fit Postgres' 63-byte names.
pub fn backup_name(source: &str, version: i64, now: chrono::DateTime<chrono::Utc>) -> String {
    let suffix = format!("_backup_v{version}_{}", now.format("%Y%m%d%H%M%S"));
    let max = 63 - suffix.len();
    let mut source = source;
    if source.len() > max {
        source = &source[..max];
    }
    format!("{source}{suffix}")
}

/// Writes a pg_dump custom-format archive into dir, keeping the newest `keep` (0 = all).
pub struct FileBackup {
    pub dir: PathBuf,
    pub keep: usize,
    pub pg_dump: String,
}

impl Saver for FileBackup {
    fn method(&self) -> &'static str {
        "file"
    }

    fn save<'a>(
        &'a self,
        db_url: &'a str,
        source: &'a str,
        name: &'a str,
    ) -> BoxFuture<'a, Result<(String, String)>> {
        Box::pin(async move {
            std::fs::create_dir_all(&self.dir)
                .with_context(|| format!("backup directory {}", self.dir.display()))?;
            let final_path = self.dir.join(format!("{name}.dump"));
            let tmp = self.dir.join(format!("{name}.dump.partial"));
            // Probe: the directory must be writable by this process before pg_dump runs.
            std::fs::File::create(&tmp).with_context(|| format!("backup directory {} is not writable by this server; chown it to that user, or set REQUARA_BACKUP_METHOD", self.dir.display()))?;
            let (url, password) = strip_password(db_url)?;
            let mut cmd = tokio::process::Command::new(&self.pg_dump);
            cmd.args(["--format=custom", "--no-owner"])
                .arg(format!("--file={}", tmp.display()))
                .arg(format!("--dbname={url}"))
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            if let Some(p) = password {
                cmd.env("PGPASSWORD", p); // the password stays out of the command line
            }
            let out = cmd
                .output()
                .await
                .with_context(|| format!("pg_dump {source}"))?;
            if !out.status.success() {
                let _ = std::fs::remove_file(&tmp);
                bail!(
                    "pg_dump {source}: {}: {}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
            std::fs::rename(&tmp, &final_path)?;
            self.prune(source, &final_path);
            let restore = format!(
                "stop the server, then restore with: pg_restore --clean --if-exists --no-owner -d <database url> {}; then start the previous image (e.g. :latest)",
                final_path.display()
            );
            Ok((final_path.display().to_string(), restore))
        })
    }
}

static BACKUP_FILE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.+)_backup_v\d+_(\d{14})\.dump$").expect("regex"));

impl FileBackup {
    /// Deletes the oldest backups of source beyond `keep`, after `newest` was written.
    /// Failures are logged only: the new backup is what matters for the migration.
    fn prune(&self, source: &str, newest: &Path) {
        if self.keep == 0 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            tracing::warn!(dir = %self.dir.display(), "could not list old backups");
            return;
        };
        let mut old: Vec<(String, String, PathBuf)> = Vec::new();
        for e in entries.flatten() {
            let file = e.file_name().to_string_lossy().into_owned();
            let path = e.path();
            let Some(m) = BACKUP_FILE.captures(&file) else {
                continue;
            };
            if !e.file_type().map(|t| t.is_file()).unwrap_or(false) || path == newest {
                continue;
            }
            if !is_backup_of(source, &file, &m[1]) {
                continue;
            }
            old.push((file.clone(), m[2].to_string(), path));
        }
        // Newest first, by the timestamp in the name.
        old.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
        for (_, _, path) in old.iter().skip(self.keep - 1) {
            match std::fs::remove_file(path) {
                Ok(()) => {
                    tracing::info!(file = %path.display(), keep = self.keep, "old backup deleted")
                }
                Err(e) => {
                    tracing::warn!(file = %path.display(), error = %e, "could not delete old backup")
                }
            }
        }
    }
}

/// Whether a file (its database part is `db`) is a backup of source.
fn is_backup_of(source: &str, file: &str, db: &str) -> bool {
    if db == source {
        return true;
    }
    file.trim_end_matches(".dump").len() == 63 && source.starts_with(db)
}

/// Copies the database to a new one on the same server (CREATE DATABASE ... TEMPLATE).
/// Postgres only copies a database nobody is connected to, and the user needs CREATEDB.
pub struct DatabaseBackup;

impl Saver for DatabaseBackup {
    fn method(&self) -> &'static str {
        "database"
    }

    fn save<'a>(
        &'a self,
        db_url: &'a str,
        source: &'a str,
        name: &'a str,
    ) -> BoxFuture<'a, Result<(String, String)>> {
        Box::pin(async move {
            let mut url = url::Url::parse(db_url).context("database url")?;
            // Connect to the maintenance database: a database can't be copied while connected to it.
            url.set_path("/postgres");
            let mut admin = PgConnection::connect(url.as_str())
                .await
                .context("connect to the postgres database to take the backup")?;
            let sql = format!(
                "CREATE DATABASE {} TEMPLATE {}",
                quote_ident(name),
                quote_ident(source)
            );
            let res = sqlx::raw_sql(AssertSqlSafe(sql.as_str()))
                .execute(&mut admin)
                .await;
            let _ = admin.close().await;
            match res {
                Ok(_) => Ok((
                    name.to_string(),
                    format!("point REQUARA_DATABASE at {name} (or drop it after a good restore)"),
                )),
                Err(e) => {
                    if let Some(db) = e.as_database_error()
                        && db.code().as_deref() == Some("55006")
                    {
                        bail!(
                            "copy {source} to {name}: other sessions are connected to {source} (stop other Requara servers first): {e}"
                        );
                    }
                    Err(e).with_context(|| format!("copy {source} to {name}"))
                }
            }
        })
    }
}

fn quote_ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// The URL without its password, and the password (for PGPASSWORD).
fn strip_password(db_url: &str) -> Result<(String, Option<String>)> {
    let mut u = url::Url::parse(db_url).context("database url")?;
    let password = u.password().map(str::to_string);
    if password.is_some() {
        let _ = u.set_password(None);
    }
    Ok((u.to_string(), password))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn names_match_the_go_server() {
        let now = chrono::Utc.with_ymd_and_hms(2026, 12, 11, 9, 8, 7).unwrap();
        assert_eq!(
            backup_name("requara", 3, now),
            "requara_backup_v3_20261211090807"
        );
        let long = "x".repeat(70);
        assert_eq!(backup_name(&long, 3, now).len(), 63);
    }

    #[test]
    fn only_our_backups_are_pruned() {
        assert!(is_backup_of(
            "requara",
            "requara_backup_v3_20261211090807.dump",
            "requara"
        ));
        assert!(!is_backup_of(
            "other",
            "requara_backup_v3_20261211090807.dump",
            "requara"
        ));
    }

    #[test]
    fn method_names() {
        assert!(new("off", "", 5).unwrap().is_none());
        assert_eq!(new("file", "/tmp/x", 5).unwrap().unwrap().method(), "file");
        assert_eq!(
            new("database", "", 0).unwrap().unwrap().method(),
            "database"
        );
        assert!(new("file", "", 5).is_err());
        assert!(new("s3", "", 5).is_err());
        assert!(new("nope", "", 5).is_err());
    }

    #[test]
    fn password_leaves_the_url() {
        let (url, pw) = strip_password("postgres://u:secret@h:5432/db").unwrap();
        assert_eq!(pw.as_deref(), Some("secret"));
        assert!(!url.contains("secret"));
    }
}
