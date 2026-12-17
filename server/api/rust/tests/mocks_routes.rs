//! The mock server routes (src/routes/mocks.rs) against a real Postgres, as Go's mocks.go behaves. Needs
//! REQUARA_TEST_DATABASE_URL (a role that may CREATE DATABASE); without it the test prints a skip and passes.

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
    hub: Arc<requara_server::events::Hub>,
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
    let hub = requara_server::events::Hub::new();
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
        hub: hub.clone(),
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
        hub,
    })
}

impl Env {
    async fn raw(
        &self,
        method: Method,
        path: &str,
        hdr: &[(&str, &str)],
    ) -> (StatusCode, String, axum::http::HeaderMap) {
        let mut req = Request::builder().method(method).uri(path);
        for (k, v) in hdr {
            req = req.header(*k, *v);
        }
        let mut req = req.body(Body::empty()).unwrap();
        req.extensions_mut()
            .insert(ConnectInfo("10.0.0.9:5555".parse::<SocketAddr>().unwrap()));
        let res = self.router.clone().oneshot(req).await.unwrap();
        let (st, h) = (res.status(), res.headers().clone());
        let b = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        (st, String::from_utf8_lossy(&b).into_owned(), h)
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        hdr: &[(&str, &str)],
        body: Vec<u8>,
    ) -> (StatusCode, String) {
        let mut req = Request::builder().method(method).uri(path);
        for (k, v) in hdr {
            req = req.header(*k, *v);
        }
        let mut req = req.body(Body::from(body)).unwrap();
        req.extensions_mut()
            .insert(ConnectInfo("10.0.0.9:5555".parse::<SocketAddr>().unwrap()));
        let res = self.router.clone().oneshot(req).await.unwrap();
        let st = res.status();
        let b = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        (st, String::from_utf8_lossy(&b).into_owned())
    }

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

const SPEC: &str = r#"{"openapi":"3.0.3","info":{"title":"T","version":"1.0.0"},"paths":{"/pets":{"get":{"responses":{"200":{"description":"ok","content":{"application/json":{"example":{"id":1}}}}}}}}}"#;

#[tokio::test]
async fn mocks_are_managed_and_served_as_go_does() {
    let Some(env) = setup("mocks").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    env.user("u1").await;
    env.session("u1", "tok", "1 hour").await;
    let ws: String = sqlx::query_scalar("SELECT id::text FROM workspaces LIMIT 1")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    let api: String = sqlx::query_scalar(
        "INSERT INTO apis (workspace_id, name, slug, draft_spec, draft_version) VALUES ($1::uuid, 'Pets', 'pets', $2::jsonb, '1.0.0') RETURNING id::text",
    )
    .bind(&ws)
    .bind(SPEC)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    let a = "cookie:tok";
    // refusals
    let (st, v) = env
        .call(
            Method::POST,
            "/api/mocks",
            a,
            Some(json!({"apiId": "nope"})),
        )
        .await;
    assert_eq!(
        (st, v),
        (StatusCode::BAD_REQUEST, json!({"error": "Pick an API"}))
    );
    let (st, v) = env
        .call(
            Method::POST,
            "/api/mocks",
            a,
            Some(json!({"apiId": api, "errorRate": 101})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(v["error"], "Latency is 0–10000 ms and error rate 0–100%");
    // create: the name defaults to the API's and the slug is unique
    let (st, v) = env
        .call(Method::POST, "/api/mocks", a, Some(json!({"apiId": api})))
        .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(v["url"], "/mock/pets-mock");
    let id = v["id"].as_str().unwrap().to_string();
    let (_, v2) = env
        .call(Method::POST, "/api/mocks", a, Some(json!({"apiId": api})))
        .await;
    assert_eq!(v2["url"], "/mock/pets-mock-2");
    let (st, list) = env
        .call(Method::GET, "/api/mocks?tz=Nowhere/Land", a, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(list[0]["apiName"], "Pets");
    assert_eq!(list[0]["apiVersion"], "1.0.0");
    assert_eq!(list[0]["callsToday"], 0);
    // the public endpoint answers from the spec, with CORS, and records the call
    let (st, body, h) = env.raw(Method::GET, "/mock/pets-mock/pets", &[]).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(body.trim(), "{\n  \"id\": 1\n}");
    assert_eq!(h["x-requara-mock"], "true");
    assert_eq!(h["access-control-allow-origin"], "*");
    let (st, _, _) = env.raw(Method::OPTIONS, "/mock/pets-mock/pets", &[]).await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, body, h) = env.raw(Method::GET, "/mock/none/pets", &[]).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        "{\"detail\":\"\",\"status\":404,\"title\":\"Mock server not found\"}\n"
    );
    assert_eq!(h["content-type"], "application/problem+json");
    let (st, calls) = env.call(Method::GET, "/api/mocks/calls", a, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(calls[0]["path"], "/pets");
    assert_eq!(calls[0]["status"], 200);
    assert_eq!(calls[0]["mockName"], "Pets mock");
    // stopped mocks answer 503; the update and delete answers
    let (st, _) = env
        .call(
            Method::PATCH,
            &format!("/api/mocks/{id}"),
            a,
            Some(json!({"enabled": false})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _, _) = env.raw(Method::GET, "/mock/pets-mock/pets", &[]).await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
    // a name that is sent is trimmed and may not be blank (issue #994)
    let name = || async {
        sqlx::query_scalar::<_, String>("SELECT name FROM mock_servers WHERE id::text=$1")
            .bind(&id)
            .fetch_one(&env.pool)
            .await
            .unwrap()
    };
    for blank in ["", "   "] {
        let (st, v) = env
            .call(
                Method::PATCH,
                &format!("/api/mocks/{id}"),
                a,
                Some(json!({"name": blank, "enabled": true})),
            )
            .await;
        assert_eq!(
            (st, v),
            (
                StatusCode::BAD_REQUEST,
                json!({"error": "Give the mock server a name"})
            ),
            "{blank:?}"
        );
        assert_eq!(name().await, "Pets mock");
    }
    let (st, _, _) = env.raw(Method::GET, "/mock/pets-mock/pets", &[]).await;
    assert_eq!(
        st,
        StatusCode::SERVICE_UNAVAILABLE,
        "a refused change changed enabled"
    );
    let (st, _) = env
        .call(
            Method::PATCH,
            &format!("/api/mocks/{id}"),
            a,
            Some(json!({"name": "  Pets  "})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert_eq!(name().await, "Pets");
    let (st, _) = env
        .call(
            Method::PATCH,
            &format!("/api/mocks/{id}"),
            a,
            Some(json!({"latencyMs": 0})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert_eq!(name().await, "Pets", "a name left out stays");
    let (st, v) = env
        .call(
            Method::PATCH,
            "/api/mocks/00000000-0000-0000-0000-000000000000",
            a,
            Some(json!({})),
        )
        .await;
    assert_eq!(
        (st, v),
        (
            StatusCode::NOT_FOUND,
            json!({"error": "Mock server not found"})
        )
    );
    let (st, _) = env
        .call(Method::DELETE, &format!("/api/mocks/{id}"), a, None)
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM mock_calls")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "calls go with their mock");
    env.drop_db().await;
}

const POST_SPEC: &str = r#"{"openapi":"3.0.3","info":{"title":"T","version":"1.0.0"},"paths":{"/pets":{"post":{"responses":{"201":{"description":"ok","content":{"application/json":{"example":{"name":"example"}}}}}}}}}"#;

#[tokio::test]
async fn mocks_limit_bodies_and_record_hang_ups_as_go_does() {
    let Some(env) = setup("mocklimits").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    env.user("u1").await;
    env.session("u1", "tok", "1 hour").await;
    let ws: String = sqlx::query_scalar("SELECT id::text FROM workspaces LIMIT 1")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    let api: String = sqlx::query_scalar(
        "INSERT INTO apis (workspace_id, name, slug, draft_spec, draft_version) VALUES ($1::uuid, 'Pets', 'pets', $2::jsonb, '1.0.0') RETURNING id::text",
    )
    .bind(&ws)
    .bind(POST_SPEC)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    let auth = [
        ("x-requested-with", "requara"),
        ("cookie", "requara_session=tok"),
    ];
    // a create body over 5 MB is 413, not a cut-short 400
    let (st, body) = env
        .send(Method::POST, "/api/mocks", &auth, vec![b' '; (5 << 20) + 2])
        .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(
        body.contains("The request is too large: it can be up to 5 MB"),
        "{body}"
    );
    let (st, _) = env
        .send(
            Method::POST,
            "/api/mocks",
            &auth,
            json!({"apiId": api, "latencyMs": 2000})
                .to_string()
                .into_bytes(),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    // a caller that hangs up during the delay is published as status 499
    let mut sub = env.hub.subscribe(&ws);
    let call = env.send(
        Method::POST,
        "/mock/pets-mock/pets",
        &[],
        br#"{"name":"y"}"#.to_vec(),
    );
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(200), call)
            .await
            .is_err()
    );
    let ev = tokio::time::timeout(std::time::Duration::from_secs(2), sub.rx.recv())
        .await
        .expect("an event")
        .expect("open");
    let ev = String::from_utf8_lossy(&ev).into_owned();
    assert!(ev.contains("499") && ev.contains("mock_call"), "{ev}");
    // a body over 1 MiB is cut to its first 1 MiB, as Go's LimitReader does
    sqlx::query("UPDATE mock_servers SET latency_ms = 0")
        .execute(&env.pool)
        .await
        .unwrap();
    let mut big = br#"{"name":"y"}"#.to_vec();
    big.resize((1 << 20) + 10, b' ');
    let (st, body) = env
        .send(Method::POST, "/mock/pets-mock/pets", &[], big)
        .await;
    assert_eq!(st, StatusCode::CREATED);
    assert!(body.contains("\"name\": \"y\""), "{body}");
    env.drop_db().await;
}
