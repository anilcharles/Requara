//! Start-up database work (internal/db/db.go and backup.go): back up an older
//! schema, open the pool, migrate. A failed backup stops here, before any migration.

use anyhow::{Context, Result, bail};
use sqlx::{PgPool, postgres::PgPoolOptions};

use crate::{backup, migrate};

/// Backs up (when the backup method is set and the schema is older), opens the
/// pool and applies the migrations. Returns the pool.
pub async fn start(db_url: &str, backup: Option<&dyn backup::Saver>) -> Result<PgPool> {
    let db_url = &to_url(db_url)?;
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

/// The database setting as a postgres:// URL. Go's pgx takes a URL or a libpq
/// key=value string ("host=db user=requara password='a b' dbname=requara");
/// the second is turned into the first here, so the pool, pg_dump and the
/// backup all get a URL. Values are never echoed in errors (one is the password).
pub fn to_url(setting: &str) -> Result<String> {
    let setting = setting.trim();
    if let Some((scheme, _)) = setting.split_once("://") {
        if matches!(scheme, "postgres" | "postgresql") {
            return Ok(setting.to_string());
        }
        bail!("the database setting is a {scheme}:// URL; use postgres:// or key=value");
    }
    let pairs = parse_dsn(setting)?;
    let mut url = url::Url::parse("postgres://localhost").expect("base url");
    let mut query: Vec<(String, String)> = Vec::new();
    for (key, value) in pairs {
        match key.as_str() {
            "host" if value.contains(',') => {
                bail!("the database setting lists several hosts; the Rust server takes one")
            }
            // A socket directory goes in the query, as sqlx reads it.
            "host" if value.starts_with('/') => query.push((key, value)),
            "host" => url
                .set_host(Some(&value))
                .map_err(|_| anyhow::anyhow!("the database setting's host is not valid"))?,
            "port" => {
                let port: u16 = value
                    .parse()
                    .map_err(|_| anyhow::anyhow!("the database setting's port is not a number"))?;
                let _ = url.set_port(Some(port));
            }
            "user" => {
                let _ = url.set_username(&value);
            }
            "password" => {
                let _ = url.set_password(Some(&value));
            }
            "dbname" => url.set_path(&format!("/{value}")),
            "sslmode" | "sslrootcert" | "sslcert" | "sslkey" | "application_name" | "options"
            | "hostaddr" => query.push((key, value)),
            other => bail!(
                "the database setting has \"{other}\", which the Rust server does not read yet; \
                 use host, port, user, password, dbname, sslmode, sslrootcert, sslcert, sslkey, \
                 application_name, options or hostaddr"
            ),
        }
    }
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    Ok(url.to_string())
}

/// libpq's conninfo syntax: key = value pairs separated by spaces; a value
/// may be in single quotes; a backslash escapes the next character.
fn parse_dsn(s: &str) -> Result<Vec<(String, String)>> {
    let bad =
        || anyhow::anyhow!("the database setting is neither a postgres:// URL nor key=value pairs");
    let mut out = Vec::new();
    let mut chars = s.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        if chars.peek().is_none() {
            break;
        }
        let mut key = String::new();
        while let Some(c) = chars.next_if(|c| *c != '=' && !c.is_whitespace()) {
            key.push(c);
        }
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        if key.is_empty() || chars.next() != Some('=') {
            return Err(bad());
        }
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        let mut value = String::new();
        if chars.next_if_eq(&'\'').is_some() {
            loop {
                match chars.next().ok_or_else(bad)? {
                    '\'' => break,
                    '\\' => value.push(chars.next().ok_or_else(bad)?),
                    c => value.push(c),
                }
            }
        } else {
            while let Some(c) = chars.next_if(|c| !c.is_whitespace()) {
                if c == '\\' {
                    value.push(chars.next().ok_or_else(bad)?);
                } else {
                    value.push(c);
                }
            }
        }
        out.push((key, value));
    }
    if out.is_empty() {
        return Err(bad());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_kept() {
        let u = "postgres://u:p%40ss@h:5432/db?sslmode=disable";
        assert_eq!(to_url(u).unwrap(), u);
        assert!(to_url("postgresql://u@h/db").is_ok());
        assert!(to_url("mysql://u@h/db").is_err());
    }

    #[test]
    fn key_value_settings_become_urls_as_pgx_reads_them() {
        assert_eq!(
            to_url("host=db port=5433 user=requara password=s3cret dbname=requara sslmode=disable")
                .unwrap(),
            "postgres://requara:s3cret@db:5433/requara?sslmode=disable"
        );
        // Quotes, escapes and spaces round =, and characters a URL must escape.
        let url = to_url(r"host = db  user=u password='p@ss w\'rd/%' dbname=app").unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        let pw = percent_encoding::percent_decode_str(parsed.password().unwrap())
            .decode_utf8()
            .unwrap();
        assert_eq!(pw, "p@ss w'rd/%");
        assert_eq!(parsed.host_str(), Some("db"));
        assert_eq!(parsed.path(), "/app");
        // A socket directory goes in the query.
        assert_eq!(
            to_url("host=/var/run/postgresql dbname=app").unwrap(),
            "postgres://localhost/app?host=%2Fvar%2Frun%2Fpostgresql"
        );
    }

    #[test]
    fn what_is_not_read_is_refused_without_echoing_values() {
        for bad in [
            "host=a,b dbname=x password=hunter2",
            "host=db port=x password=hunter2",
            "host=db target_session_attrs=any password=hunter2",
            "password='hunter2",
            "just words hunter2",
            "",
        ] {
            let err = to_url(bad).unwrap_err();
            assert!(!format!("{err:#}").contains("hunter2"), "{bad}: {err:#}");
        }
    }
}
