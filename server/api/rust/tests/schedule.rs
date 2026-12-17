//! The daily clean-up (src/jobs/schedule.rs prune, Go's Server.Prune) against a real Postgres.
//! Needs REQUARA_TEST_DATABASE_URL; without it the test prints a skip and passes.

use requara_server::{db, jobs::schedule::prune};
use sqlx::{Connection, PgConnection, PgPool};

async fn run_sql(url: &str, sql: String) {
    let mut conn = PgConnection::connect(url).await.expect("connect");
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(&mut conn)
        .await
        .unwrap();
    let _ = conn.close().await;
}

async fn left(pool: &PgPool, sql: &'static str) -> Vec<String> {
    sqlx::query_scalar(sql).fetch_all(pool).await.unwrap()
}

#[tokio::test]
async fn prune_drops_old_audit_events_and_expired_sign_in_state() {
    let Ok(base) = std::env::var("REQUARA_TEST_DATABASE_URL") else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let name = format!("requara_rs_prune_{}", std::process::id());
    let mut url = url::Url::parse(&base).unwrap();
    url.set_path("/postgres");
    let admin = url.to_string();
    run_sql(
        &admin,
        format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)"),
    )
    .await;
    run_sql(&admin, format!("CREATE DATABASE \"{name}\"")).await;
    url.set_path(&format!("/{name}"));
    let pool = db::start(url.as_str(), None).await.unwrap();

    for sql in [
        "INSERT INTO audit_events (action, outcome, actor_kind, at) VALUES ('old', 'success', 'system', now() - interval '31 days'), ('new', 'success', 'system', now() - interval '29 days')",
        "INSERT INTO users (id, username, email, name) VALUES ('u', 'u', 'u@example.test', 'U')",
        "INSERT INTO sessions (id_hash, user_id, id_token, user_agent, ip, expires_at) VALUES ('\\x01', 'u', '', 'gone', '', now() - interval '1 minute'), ('\\x02', 'u', '', 'kept', '', now() + interval '1 hour')",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }

    // 0 keeps the audit log forever; expired sessions go all the same.
    prune(&pool, 0).await;
    const EVENTS: &str = "SELECT action FROM audit_events ORDER BY action";
    assert_eq!(left(&pool, EVENTS).await, ["new", "old"]);
    assert_eq!(
        left(&pool, "SELECT user_agent FROM sessions").await,
        ["kept"]
    );
    prune(&pool, 30).await;
    assert_eq!(left(&pool, EVENTS).await, ["new"]);

    pool.close().await;
    run_sql(
        &admin,
        format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)"),
    )
    .await;
}
