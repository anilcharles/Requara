//! The environment and variable routes (src/routes/environments.rs) against a real Postgres, as Go's
//! environments_test.go runs them (cases that need no OpenBao). Needs REQUARA_TEST_DATABASE_URL; without it
//! the test prints a skip and passes.

use std::net::SocketAddr;
use std::sync::Arc;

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
        public_url: String::new(),
        hub: requara_server::events::Hub::new(),
        bao: None,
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
}

#[tokio::test]
async fn environments_and_variables_behave_as_go_does() {
    let Some(env) = setup("environments").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    env.user("u1").await;
    env.session("u1", "t1", "1 hour").await;
    let a = "cookie:t1";
    let (st, v) = env
        .call(
            Method::POST,
            "/api/environments",
            a,
            Some(json!({"name": " "})),
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("Give the environment a name"))
    );
    let (st, v) = env
        .call(
            Method::POST,
            "/api/environments",
            a,
            Some(json!({"name": "Staging"})),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let id = v["id"].as_str().unwrap().to_string();
    let (st, v) = env
        .call(
            Method::POST,
            "/api/environments",
            a,
            Some(json!({"name": "Staging"})),
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (
            StatusCode::CONFLICT,
            Some("An environment with that name already exists")
        )
    );
    let (_, list) = env.call(Method::GET, "/api/environments", a, None).await;
    assert_eq!(list["activeId"], id);
    assert_eq!(list["items"][0]["color"], "#1677FF");
    // a full save replaces the list; a stored secret stays with keep
    let path = format!("/api/environments/{id}/variables");
    sqlx::query("INSERT INTO env_vars (env_id, key, value, ciphertext, kind, enabled, sort) VALUES ($1::uuid, 'api_key', '', 'vault:v1:abc', 'secret', true, 0)")
        .bind(&id)
        .execute(&env.pool)
        .await
        .unwrap();
    let (st, vars) = env
        .call(
            Method::PUT,
            &path,
            a,
            Some(json!([
                {"key": "api_key", "kind": "secret", "keep": true, "enabled": true},
                {"key": "base", "value": "https://x", "enabled": true}
            ])),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(vars[0]["value"], "");
    assert_eq!(vars[0]["hasValue"], true);
    let ct: String = sqlx::query_scalar("SELECT ciphertext FROM env_vars WHERE key = 'api_key'")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(ct, "vault:v1:abc");
    let (st, v) = env
        .call(
            Method::PUT,
            &path,
            a,
            Some(json!([{"key": "t", "value": "1"}, {"key": "t", "value": "2"}])),
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("Variable t appears twice"))
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM env_vars")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(n, 2, "a refused save changes nothing");
    // patch: rename (a swap), enabled, remove
    let (st, vars) = env
        .call(
            Method::PATCH,
            &path,
            a,
            Some(json!({"set": {"one": "1", "two": "2"}, "order": ["one", "two"]})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(vars.as_array().unwrap().len(), 4);
    let (st, vars) = env
        .call(
            Method::PATCH,
            &path,
            a,
            Some(json!({"rename": {"one": "two", "two": "one"}, "enabled": {"base": false}, "remove": ["api_key"]})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let by: Vec<(String, String, bool)> = vars
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            (
                v["key"].as_str().unwrap().into(),
                v["value"].as_str().unwrap().into(),
                v["enabled"].as_bool().unwrap(),
            )
        })
        .collect();
    assert!(
        by.contains(&("two".into(), "1".into(), true))
            && by.contains(&("one".into(), "2".into(), true))
    );
    assert!(by.contains(&("base".into(), "https://x".into(), false)));
    assert_eq!(by.len(), 3);
    let (st, v) = env
        .call(
            Method::PATCH,
            &path,
            a,
            Some(json!({"rename": {"one": "base"}})),
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (
            StatusCode::CONFLICT,
            Some("A variable named base already exists")
        )
    );
    let (st, v) = env
        .call(
            Method::PATCH,
            &path,
            a,
            Some(json!({"secrets": {"nothing": ""}})),
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (
            StatusCode::BAD_REQUEST,
            Some("Give the secret nothing a value")
        )
    );
    // update and delete
    let (st, _) = env
        .call(
            Method::PATCH,
            &format!("/api/environments/{id}"),
            a,
            Some(json!({"name": "Prod"})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, v) = env
        .call(
            Method::PATCH,
            "/api/environments/00000000-0000-0000-0000-000000000000",
            a,
            Some(json!({})),
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::NOT_FOUND, Some("Environment not found"))
    );
    let (st, _) = env
        .call(Method::DELETE, &format!("/api/environments/{id}"), a, None)
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    env.drop_db().await;
}
