//! SyncAdmins at start (internal/api/signin.go), against a real Postgres. Needs
//! REQUARA_TEST_DATABASE_URL (a role that may CREATE DATABASE); without it the test prints a skip and passes.

use requara_server::{db, routes::sync_admins};
use sqlx::{Connection, PgConnection};

async fn admin_conn(base: &str) -> PgConnection {
    let mut u = url::Url::parse(base).expect("REQUARA_TEST_DATABASE_URL");
    u.set_path("/postgres");
    PgConnection::connect(u.as_str())
        .await
        .expect("connect to postgres")
}

#[tokio::test]
async fn admin_flags_follow_the_list_and_admins_are_not_left_disabled() {
    let Ok(base) = std::env::var("REQUARA_TEST_DATABASE_URL") else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let db_name = format!("requara_rs_sync_admins_{}", std::process::id());
    let mut admin = admin_conn(&base).await;
    for sql in [
        format!("DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"),
        format!("CREATE DATABASE \"{db_name}\""),
    ] {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut admin)
            .await
            .unwrap();
    }
    let mut u = url::Url::parse(&base).unwrap();
    u.set_path(&format!("/{db_name}"));
    let pool = db::start(u.as_str(), None).await.unwrap();
    // id, email, verified, is_admin, disabled
    for (id, email, verified, is_admin, disabled) in [
        ("new", "New@Acme.com", true, false, false),
        ("unverified", "unverified@acme.com", false, false, false),
        ("gone", "gone@acme.com", true, true, false),
        ("stays", "stays@acme.com", true, true, false),
        ("locked", "locked@acme.com", true, false, true),
        ("lockedadmin", "lockedadmin@acme.com", true, true, true),
    ] {
        sqlx::query(
            "INSERT INTO users (id, username, email, name, email_verified, is_admin, disabled_at)
             VALUES ($1, $1, $2, $1, $3, $4, CASE WHEN $5 THEN now() END)",
        )
        .bind(id)
        .bind(email)
        .bind(verified)
        .bind(is_admin)
        .bind(disabled)
        .execute(&pool)
        .await
        .unwrap();
    }
    let list: Vec<String> = [
        "new@acme.com",
        "unverified@acme.com",
        "stays@acme.com",
        "lockedadmin@acme.com",
    ]
    .map(String::from)
    .to_vec();
    let changed = sync_admins(&pool, &list).await.unwrap();
    let rows: Vec<(String, bool, bool)> =
        sqlx::query_as("SELECT id, is_admin, disabled_at IS NOT NULL FROM users ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    let got: Vec<(&str, bool, bool)> = rows.iter().map(|(i, a, d)| (i.as_str(), *a, *d)).collect();
    assert_eq!(
        got,
        vec![
            ("gone", false, false),
            ("locked", false, true),
            ("lockedadmin", true, false),
            ("new", true, false),
            ("stays", true, false),
            ("unverified", false, false),
        ]
    );
    assert_eq!(changed, 2, "new became an admin, gone stopped being one");
    // a second run changes nothing
    assert_eq!(sync_admins(&pool, &list).await.unwrap(), 0);
    // an empty list removes every admin
    assert_eq!(sync_admins(&pool, &[]).await.unwrap(), 3);
    pool.close().await;
    let _ = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"
    )))
    .execute(&mut admin)
    .await;
}
