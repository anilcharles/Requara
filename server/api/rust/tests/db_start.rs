//! Start-up against a real Postgres. These tests need REQUARA_TEST_DATABASE_URL
//! (a URL of a role that may CREATE DATABASE); each test makes its own
//! throwaway database and drops it. They never touch another database.
//! Without the variable they print a skip and pass.

use anyhow::{Result, bail};
use futures::future::BoxFuture;
use requara_server::{backup, db, migrate};
use sqlx::{Connection, PgConnection, PgPool};

/// A fresh database on the test server, and its URL. None when the test server isn't configured.
async fn fresh_db(name: &str) -> Option<(String, String)> {
    let base = requara_server::testdb::url()?;
    let db_name = format!("requara_rs_{name}_{}", std::process::id());
    let mut admin_url = url::Url::parse(&base).expect("REQUARA_TEST_DATABASE_URL");
    admin_url.set_path("/postgres");
    let mut admin = PgConnection::connect(admin_url.as_str())
        .await
        .expect("connect to postgres");
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"
    )))
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE DATABASE \"{db_name}\""
    )))
    .execute(&mut admin)
    .await
    .unwrap();
    let _ = admin.close().await;
    let mut url = url::Url::parse(&base).unwrap();
    url.set_path(&format!("/{db_name}"));
    Some((url.to_string(), db_name))
}

async fn drop_db(db_name: &str) {
    let base = std::env::var("REQUARA_TEST_DATABASE_URL").unwrap();
    let mut admin_url = url::Url::parse(&base).unwrap();
    admin_url.set_path("/postgres");
    let mut admin = PgConnection::connect(admin_url.as_str()).await.unwrap();
    let _ = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"
    )))
    .execute(&mut admin)
    .await;
    let _ = admin.close().await;
}

async fn versions(url: &str) -> Vec<i64> {
    let mut conn = PgConnection::connect(url).await.unwrap();
    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT version_id FROM goose_db_version WHERE is_applied ORDER BY version_id",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    let _ = conn.close().await;
    rows
}

/// A backup that records the call and succeeds, or fails when `fail` is set.
struct Stub {
    fail: bool,
    calls: std::sync::Mutex<Vec<String>>,
}

impl backup::Saver for Stub {
    fn method(&self) -> &'static str {
        "stub"
    }
    fn save<'a>(
        &'a self,
        _db_url: &'a str,
        source: &'a str,
        name: &'a str,
    ) -> BoxFuture<'a, Result<(String, String)>> {
        Box::pin(async move {
            self.calls.lock().unwrap().push(format!("{source}->{name}"));
            if self.fail {
                bail!("stub backup failed on purpose");
            }
            Ok((name.to_string(), "stub".to_string()))
        })
    }
}

/// Migrates db_url only up to version `upto`, as an older build would have.
async fn migrate_to(db_url: &str, upto: i64) {
    let pool = PgPool::connect(db_url).await.unwrap();
    let older: Vec<_> = migrate::embedded()
        .unwrap()
        .into_iter()
        .filter(|m| m.version <= upto)
        .collect();
    migrate::up(&pool, &older).await.unwrap();
    pool.close().await;
}

#[tokio::test]
async fn fresh_database_gets_every_migration_and_a_second_start_changes_nothing() {
    let Some((url, name)) = fresh_db("fresh").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let pool = db::start(&url, None).await.unwrap();
    pool.close().await;
    assert_eq!(versions(&url).await, vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);

    let pool = db::start(&url, None).await.unwrap();
    pool.close().await;
    assert_eq!(
        versions(&url).await,
        vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
        "a second start adds nothing"
    );
    drop_db(&name).await;
}

#[tokio::test]
async fn older_schema_is_backed_up_before_it_is_migrated() {
    let Some((url, name)) = fresh_db("older").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    migrate_to(&url, 5).await;
    let stub = Stub {
        fail: false,
        calls: Default::default(),
    };
    let pool = db::start(&url, Some(&stub)).await.unwrap();
    pool.close().await;
    assert_eq!(
        stub.calls.lock().unwrap().len(),
        1,
        "one backup, of the database at version 5"
    );
    assert_eq!(versions(&url).await, vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    drop_db(&name).await;
}

#[tokio::test]
async fn a_failed_backup_stops_start_up_before_any_migration() {
    let Some((url, name)) = fresh_db("failed").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    migrate_to(&url, 5).await;
    let stub = Stub {
        fail: true,
        calls: Default::default(),
    };
    let Err(err) = db::start(&url, Some(&stub)).await else {
        panic!("start must fail");
    };
    assert!(
        format!("{err:#}").contains("backup before migration failed"),
        "{err:#}"
    );
    assert_eq!(
        versions(&url).await,
        vec![0, 1, 2, 3, 4, 5],
        "migration 6 was not applied"
    );
    drop_db(&name).await;
}

#[tokio::test]
async fn the_version_table_is_created_as_goose_creates_it() {
    let Some((url, name)) = fresh_db("table").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let pool = db::start(&url, None).await.unwrap();
    let cols: Vec<(String, String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT column_name::text, data_type::text, is_nullable::text, is_identity::text, identity_generation::text
         FROM information_schema.columns WHERE table_name = 'goose_db_version' ORDER BY ordinal_position",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    pool.close().await;
    let s = |v: &str| v.to_string();
    assert_eq!(
        cols,
        vec![
            (
                s("id"),
                s("integer"),
                s("NO"),
                s("YES"),
                Some(s("BY DEFAULT"))
            ),
            (s("version_id"), s("bigint"), s("NO"), s("NO"), None),
            (s("is_applied"), s("boolean"), s("NO"), s("NO"), None),
            (
                s("tstamp"),
                s("timestamp without time zone"),
                s("NO"),
                s("NO"),
                None
            ),
        ]
    );
    drop_db(&name).await;
}

#[tokio::test]
async fn a_missing_older_migration_stops_it_as_goose_does() {
    let Some((url, name)) = fresh_db("missing").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    // Applied 1, 2 and 4..6 but not 3: goose refuses to go on.
    let pool = PgPool::connect(&url).await.unwrap();
    let all = migrate::embedded().unwrap();
    migrate::up(&pool, &all).await.unwrap();
    sqlx::query("DELETE FROM goose_db_version WHERE version_id = 3")
        .execute(&pool)
        .await
        .unwrap();
    let err = migrate::up(&pool, &all).await.unwrap_err();
    pool.close().await;
    let msg = format!("{err:#}");
    assert!(
        msg.contains("found 1 missing migrations before current version 10"),
        "{msg}"
    );
    assert!(msg.contains("version 3: 00003_auth_providers.sql"), "{msg}");
    assert_eq!(
        versions(&url).await,
        vec![0, 1, 2, 4, 5, 6, 7, 8, 9, 10],
        "nothing was run"
    );
    drop_db(&name).await;
}

#[tokio::test]
async fn the_version_table_is_found_on_the_search_path_not_only_in_public() {
    let Some((url, name)) = fresh_db("schema").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    // The database's own schema comes first, as with a "$user" schema.
    let mut conn = PgConnection::connect(&url).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE SCHEMA app; ALTER DATABASE \"{name}\" SET search_path = app, public"
    )))
    .execute(&mut conn)
    .await
    .unwrap();
    let _ = conn.close().await;

    migrate_to(&url, 5).await;
    let mut conn = PgConnection::connect(&url).await.unwrap();
    let schema: String = sqlx::query_scalar(
        "SELECT table_schema::text FROM information_schema.tables WHERE table_name = 'goose_db_version'",
    )
    .fetch_one(&mut conn)
    .await
    .unwrap();
    assert_eq!(schema, "app");
    assert_eq!(migrate::schema_version(&mut conn).await.unwrap(), Some(5));
    let _ = conn.close().await;

    // The older schema is seen (and backed up), and a second start changes nothing.
    let stub = Stub {
        fail: false,
        calls: Default::default(),
    };
    db::start(&url, Some(&stub)).await.unwrap().close().await;
    assert_eq!(stub.calls.lock().unwrap().len(), 1);
    db::start(&url, Some(&stub)).await.unwrap().close().await;
    assert_eq!(
        stub.calls.lock().unwrap().len(),
        1,
        "current schema: no backup"
    );
    assert_eq!(versions(&url).await, vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    drop_db(&name).await;
}

#[tokio::test]
async fn a_key_value_database_setting_starts_like_a_url() {
    let Some((url, name)) = fresh_db("dsn").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let u = url::Url::parse(&url).unwrap();
    let dsn = format!(
        "host={} port={} user={} password='{}' dbname={name}",
        u.host_str().unwrap(),
        u.port().unwrap_or(5432),
        u.username(),
        u.password().unwrap_or_default()
    );
    db::start(&dsn, None).await.unwrap().close().await;
    assert_eq!(versions(&url).await, vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    drop_db(&name).await;
}
