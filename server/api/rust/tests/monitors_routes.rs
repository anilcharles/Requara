//! The monitor routes (src/routes/monitors.rs) against a real Postgres, as Go's monitors.go behaves. Needs
//! REQUARA_TEST_DATABASE_URL; without it the test prints a skip and passes.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{Method, Request, StatusCode},
};
use requara_server::{
    app, auth::manager::Manager, db, http::identify::hash_token, routes::AppState,
};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, PgPool};
use tower::ServiceExt;

struct Env {
    pool: PgPool,
    router: Router,
    db_name: String,
}

async fn admin_conn(base: &str) -> PgConnection {
    let mut u = url::Url::parse(base).expect("REQUARA_TEST_DATABASE_URL");
    u.set_path("/postgres");
    PgConnection::connect(u.as_str())
        .await
        .expect("connect to postgres")
}

async fn setup(name: &str) -> Option<Env> {
    let base = std::env::var("REQUARA_TEST_DATABASE_URL").ok()?;
    let db_name = format!("requara_rs_{name}_{}", std::process::id());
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
    let _ = admin.close().await;
    let mut u = url::Url::parse(&base).unwrap();
    u.set_path(&format!("/{db_name}"));
    let pool = db::start(u.as_str(), None).await.unwrap();
    let state: Arc<AppState> = Arc::new(AppState {
        pool: pool.clone(),
        frontend_url: "http://localhost".into(),
        org_name: "Test".into(),
        publisher_groups: vec![],
        admin_groups: vec![],
        admins: vec![],
        allowed_domains: vec![],
        admin: Default::default(),
        services: Default::default(),
        public_url: String::new(),
        bao: None,
        hub: requara_server::events::Hub::new(),
        signin: Manager::new(
            vec![],
            "http://localhost",
            vec![0; 32],
            reqwest::Client::new(),
        ),
    });
    let router = app::router_with_state(None, Some(state));
    Some(Env {
        pool,
        router,
        db_name,
    })
}

impl Env {
    async fn drop_db(self) {
        let Env { pool, db_name, .. } = self;
        pool.close().await;
        let base = std::env::var("REQUARA_TEST_DATABASE_URL").unwrap();
        let mut admin = admin_conn(&base).await;
        let _ = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"
        )))
        .execute(&mut admin)
        .await;
        let _ = admin.close().await;
    }

    async fn user(&self, id: &str) {
        sqlx::query("INSERT INTO users (id, username, email, name) VALUES ($1, $1, $1 || '@example.com', 'T ' || $1)")
            .bind(id)
            .execute(&self.pool)
            .await
            .unwrap();
        let ws: String = sqlx::query_scalar(
            "INSERT INTO workspaces (name, slug) VALUES ('W ' || $1, 'w-' || $1) RETURNING id::text",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO members (workspace_id, user_id, role) VALUES ($1::uuid, $2, 'owner')",
        )
        .bind(ws)
        .bind(id)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn session(&self, user: &str, token: &str, expires: &str) {
        sqlx::query(
            "INSERT INTO sessions (id_hash, user_id, id_token, user_agent, ip, expires_at)
             VALUES ($1, $2, '', 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Gecko/20100101 Firefox/120.0', '10.0.0.9', now() + $3::interval)",
        )
        .bind(hash_token(token))
        .bind(user)
        .bind(expires)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        auth: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("x-requested-with", "requara");
        req = if let Some(t) = auth.strip_prefix("cookie:") {
            req.header("cookie", format!("requara_session={t}"))
        } else {
            req.header("authorization", format!("Bearer {auth}"))
        };
        let mut req = req
            .body(
                body.map(|b| Body::from(b.to_string()))
                    .unwrap_or_else(Body::empty),
            )
            .unwrap();
        req.extensions_mut()
            .insert(ConnectInfo("10.0.0.9:5555".parse::<SocketAddr>().unwrap()));
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn audit(&self, action: &str, want: usize) -> Vec<Value> {
        for _ in 0..50 {
            let rows: Vec<Value> = sqlx::query_scalar(
                "SELECT to_jsonb(a) - 'id' - 'at' FROM audit_events a WHERE action = $1 ORDER BY id",
            )
            .bind(action)
            .fetch_all(&self.pool)
            .await
            .unwrap();
            if rows.len() >= want {
                return rows;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("no {want} audit row(s) for {action}");
    }
}

#[tokio::test]
async fn monitors_are_managed_as_go_does() {
    let Some(env) = setup("monitors").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    env.user("u1").await;
    env.session("u1", "tok", "1 hour").await;
    let a = "cookie:tok";
    let (st, v) = env
        .call(
            Method::POST,
            "/api/monitors",
            a,
            Some(json!({"intervalMin": 1, "target": "scratch"})),
        )
        .await;
    assert_eq!(
        (st, v),
        (
            StatusCode::BAD_REQUEST,
            json!({"error": "Run every 5 minutes to 7 days"})
        )
    );
    let (st, v) = env
        .call(
            Method::POST,
            "/api/monitors",
            a,
            Some(json!({"notify": "a@b.c, nope", "target": "scratch"})),
        )
        .await;
    assert_eq!(
        (st, v),
        (
            StatusCode::BAD_REQUEST,
            json!({"error": "nope is not an email address"})
        )
    );
    let (st, v) = env
        .call(Method::POST, "/api/monitors", a, Some(json!({})))
        .await;
    assert_eq!(
        (st, v),
        (
            StatusCode::BAD_REQUEST,
            json!({"error": "Pick a collection to monitor"})
        )
    );
    let (st, v) = env
        .call(
            Method::POST,
            "/api/monitors",
            a,
            Some(json!({"target": "scratch", "environmentId": "not-a-uuid"})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(
        v["error"],
        "Couldn't create the monitor: ERROR: invalid input syntax for type uuid: \"not-a-uuid\" (SQLSTATE 22P02)"
    );
    let (st, v) = env
        .call(
            Method::POST,
            "/api/monitors",
            a,
            Some(json!({"target": "scratch", "name": "  Nightly ", "notify": "a@b.c"})),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let id = v["id"].as_str().unwrap().to_string();
    // a target must be scratch or a collection of this workspace
    let ws: String = sqlx::query_scalar("SELECT id::text FROM workspaces LIMIT 1")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    let other: String = sqlx::query_scalar(
        "INSERT INTO workspaces (name, slug) VALUES ('Other', 'other') RETURNING id::text",
    )
    .fetch_one(&env.pool)
    .await
    .unwrap();
    let mine: String = sqlx::query_scalar(
        "INSERT INTO collections (workspace_id, name) VALUES ($1::uuid, 'Mine') RETURNING id::text",
    )
    .bind(&ws)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    let foreign: String = sqlx::query_scalar(
        "INSERT INTO collections (workspace_id, name) VALUES ($1::uuid, 'Foreign') RETURNING id::text",
    )
    .bind(&other)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    let (st, v) = env
        .call(
            Method::POST,
            "/api/monitors",
            a,
            Some(json!({"target": foreign})),
        )
        .await;
    assert_eq!(
        (st, v),
        (
            StatusCode::BAD_REQUEST,
            json!({"error": "Target not found"})
        )
    );
    let (st, _) = env
        .call(
            Method::POST,
            "/api/monitors",
            a,
            Some(json!({"target": mine, "name": "Own"})),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    // a stray row with a foreign target lists as Scratch, not the foreign name
    sqlx::query("INSERT INTO monitors (workspace_id, name, target) VALUES ($1::uuid, 'Stray', $2)")
        .bind(&ws)
        .bind(&foreign)
        .execute(&env.pool)
        .await
        .unwrap();
    let (st, list) = env.call(Method::GET, "/api/monitors", a, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 3);
    assert_eq!(list[1]["targetName"], "Mine");
    assert_eq!(list[2]["targetName"], "Scratch");
    assert_eq!(list[0]["name"], "Nightly");
    assert_eq!(list[0]["targetName"], "Scratch");
    assert_eq!(list[0]["intervalMin"], 60);
    assert_eq!(list[0]["enabled"], true);
    assert_eq!(list[0]["lastRunAt"], Value::Null);
    assert_eq!(list[0]["environmentId"], Value::Null);
    assert!(list[0]["nextRunAt"].as_str().unwrap().contains('T'));
    let (st, _) = env
        .call(
            Method::PATCH,
            &format!("/api/monitors/{id}"),
            a,
            Some(json!({"enabled": false, "intervalMin": 30})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (_, list) = env.call(Method::GET, "/api/monitors", a, None).await;
    assert_eq!(
        (list[0]["enabled"].clone(), list[0]["intervalMin"].clone()),
        (json!(false), json!(30))
    );
    let (st, v) = env
        .call(
            Method::PATCH,
            "/api/monitors/00000000-0000-0000-0000-000000000000",
            a,
            Some(json!({})),
        )
        .await;
    assert_eq!(
        (st, v),
        (StatusCode::NOT_FOUND, json!({"error": "Monitor not found"}))
    );
    sqlx::query("INSERT INTO monitor_runs (monitor_id, results) VALUES ($1::uuid, '[{\"name\": \"a\"}]'::jsonb)")
        .bind(&id)
        .execute(&env.pool)
        .await
        .unwrap();
    let (st, runs) = env
        .call(Method::GET, &format!("/api/monitors/{id}/runs"), a, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(runs[0]["results"], json!([{"name": "a"}]));
    let (_, list) = env.call(Method::GET, "/api/monitors", a, None).await;
    assert_eq!(list[0]["lastPassed"], 0);
    let (st, _) = env
        .call(Method::DELETE, &format!("/api/monitors/{id}"), a, None)
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _) = env
        .call(Method::DELETE, &format!("/api/monitors/{id}"), a, None)
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    env.audit("monitor.created", 1).await;
    env.audit("monitor.updated", 1).await;
    env.audit("monitor.deleted", 1).await;
    env.drop_db().await;
}
