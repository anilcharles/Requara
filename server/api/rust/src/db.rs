//! Start-up database work (internal/db/db.go and backup.go): back up an older
//! schema, open the pool, migrate. A failed backup stops here, before any migration.

use anyhow::{Context, Result, bail};
use sqlx::{PgPool, postgres::PgPoolOptions};

use crate::{backup, migrate, river};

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
    // River's job tables, as the Go server's start-up makes them (internal/db/db.go).
    if let Err(e) = river::migrate(&pool).await {
        pool.close().await;
        return Err(e.context("river migrate"));
    }
    Ok(pool)
}

/// The database setting as a postgres:// URL. Go's pgx takes a URL or a libpq
/// key=value string ("host=db user=requara password='a b' dbname=requara");
/// the second is turned into the first here, so the pool, pg_dump and the
/// backup all get a URL. Values are never echoed in errors (one is the password).
pub fn to_url(setting: &str) -> Result<String> {
    build(setting, &|path| std::path::Path::new(path).is_dir())
}

/// The socket directories pgx tries, in its order, when the setting names no host.
const SOCKET_DIRS: [&str; 3] = ["/var/run/postgresql", "/private/tmp", "/tmp"];

/// The first socket directory that exists, as pgx's defaultHost checks it (the
/// directory, not the socket file).
fn default_socket_dir(exists: &dyn Fn(&str) -> bool) -> Option<&'static str> {
    SOCKET_DIRS.into_iter().find(|dir| exists(dir))
}

/// True for a leading "scheme://" (letters, digits, + - .), as in a URL.
fn is_url_setting(s: &str) -> bool {
    match s.split_once("://") {
        Some((scheme, _)) => {
            scheme
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        }
        None => false,
    }
}

fn build(setting: &str, socket_exists: &dyn Fn(&str) -> bool) -> Result<String> {
    let setting = setting.trim();
    if is_url_setting(setting) {
        if setting.starts_with("postgres://") || setting.starts_with("postgresql://") {
            return Ok(setting.to_string());
        }
        // The scheme is not echoed either: a URL in this setting may hold a password.
        bail!(
            "the database setting is a URL with a scheme the Rust server does not read; use postgres:// or key=value"
        );
    }
    let pairs = parse_dsn(setting)?;
    let mut url = url::Url::parse("postgres://localhost").expect("base url");
    let mut query: Vec<(String, String)> = Vec::new();
    let mut host: Option<String> = None;
    let mut port: Option<u16> = None;
    let mut host_given = false;
    for (key, value) in pairs {
        if key == "host" {
            host_given = true;
        }
        match key.as_str() {
            "host" if value.contains(',') => {
                bail!("the database setting lists several hosts; the Rust server takes one")
            }
            // A socket directory goes in the query, as sqlx reads it.
            "host" if value.starts_with('/') => query.push((key, value)),
            "host" => host = Some(value),
            "port" => {
                port =
                    Some(value.parse().map_err(|_| {
                        anyhow::anyhow!("the database setting's port is not a number")
                    })?);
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
    match host {
        // An IPv6 address goes in brackets, as in a URL.
        Some(h) => {
            let h = if h.contains(':') && !h.starts_with('[') {
                format!("[{h}]")
            } else {
                h
            };
            url.set_host(Some(&h))
                .map_err(|_| anyhow::anyhow!("the database setting's host is not valid"))?
        }
        // No host: pgx tries the local socket before TCP localhost.
        None if !host_given => {
            if let Some(dir) = default_socket_dir(socket_exists) {
                query.push(("host".to_string(), dir.to_string()));
            }
        }
        None => {}
    }
    if let Some(port) = port {
        let _ = url.set_port(Some(port));
    }
    if !query.is_empty() {
        // Percent-encoded, not form-encoded: pg_dump (libpq) reads a '+' as a plus.
        let q = query
            .iter()
            .map(|(k, v)| {
                format!(
                    "{}={}",
                    percent_encoding::utf8_percent_encode(k, percent_encoding::NON_ALPHANUMERIC),
                    percent_encoding::utf8_percent_encode(v, percent_encoding::NON_ALPHANUMERIC)
                )
            })
            .collect::<Vec<_>>()
            .join("&");
        url.set_query(Some(&q));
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

    #[test]
    fn a_password_with_a_scheme_like_text_is_kept() {
        let url = to_url("host=db dbname=x password=ab://cd").unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        let pw = percent_encoding::percent_decode_str(parsed.password().unwrap())
            .decode_utf8()
            .unwrap();
        assert_eq!(pw, "ab://cd");
        assert_eq!(parsed.host_str(), Some("db"));
    }

    #[test]
    fn other_schemes_are_refused_without_echoing_them() {
        let err = to_url("mysql://u:hunter2@h/db").unwrap_err();
        assert!(!format!("{err:#}").contains("hunter2"));
        assert!(!format!("{err:#}").contains("mysql"));
    }

    #[test]
    fn an_ipv6_host_is_bracketed() {
        let url = to_url("host=::1 port=5433 dbname=app").unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        assert_eq!(parsed.host_str(), Some("[::1]"));
        assert_eq!(parsed.port(), Some(5433));
        assert_eq!(
            to_url("host=[::1] dbname=app").unwrap(),
            url::Url::parse(&to_url("host=::1 dbname=app").unwrap())
                .unwrap()
                .to_string()
        );
    }

    #[test]
    fn no_host_uses_the_first_socket_directory_that_exists_as_pgx_does() {
        let only_tmp = |p: &str| p == "/tmp";
        assert_eq!(default_socket_dir(&only_tmp), Some("/tmp"));
        let both = |p: &str| p == "/tmp" || p == "/private/tmp";
        assert_eq!(default_socket_dir(&both), Some("/private/tmp"));
        let url = build("dbname=app", &only_tmp).unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        let host = parsed
            .query_pairs()
            .find(|(k, _)| k == "host")
            .map(|(_, v)| v.into_owned());
        assert_eq!(host, Some("/tmp".to_string()));
        // No socket directory at all: localhost over TCP, as pgx does.
        assert!(!build("dbname=app", &|_| false).unwrap().contains("host="));
    }

    #[test]
    fn query_values_keep_spaces_as_percent_escapes() {
        let url =
            to_url("host=db dbname=app options='-c search_path=app' application_name='my app'")
                .unwrap();
        assert!(!url.contains('+'), "{url}");
        let parsed = url::Url::parse(&url).unwrap();
        let options = parsed
            .query_pairs()
            .find(|(k, _)| k == "options")
            .unwrap()
            .1
            .into_owned();
        assert_eq!(options, "-c search_path=app");
        let app = parsed
            .query_pairs()
            .find(|(k, _)| k == "application_name")
            .unwrap()
            .1
            .into_owned();
        assert_eq!(app, "my app");
    }
}
