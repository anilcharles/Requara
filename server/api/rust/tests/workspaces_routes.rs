//! The workspace and member routes (src/routes/workspaces.rs) against a real Postgres, as Go's workspaces.go behaves. Needs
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
    #[allow(dead_code)]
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
        public_url: String::new(),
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

#[allow(dead_code)]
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

#[tokio::test]
async fn workspaces_and_members_answer_as_go_does() {
    let Some(env) = setup("workspaces").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    // workspaces_test.go: owner u1, plain member u2 (editor) added below
    env.user("u1").await;
    env.user("u2").await;
    env.session("u1", "t1", "1 hour").await;
    env.session("u2", "t2", "1 hour").await;
    let (a, b) = ("cookie:t1", "cookie:t2");
    let ws1: String =
        sqlx::query_scalar("SELECT workspace_id::text FROM members WHERE user_id='u1'")
            .fetch_one(&env.pool)
            .await
            .unwrap();
    sqlx::query("DELETE FROM members WHERE user_id = 'u2'")
        .execute(&env.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO members (workspace_id, user_id, role) VALUES ($1::uuid, 'u2', 'editor')",
    )
    .bind(&ws1)
    .execute(&env.pool)
    .await
    .unwrap();

    // create: a name is needed, the creator owns it
    let (st, v) = env
        .call(
            Method::POST,
            "/api/workspaces",
            a,
            Some(json!({"name": "  "})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(
        v["error"],
        "Give the workspace a name (up to 80 characters)"
    );
    let (st, v) = env
        .call(
            Method::POST,
            "/api/workspaces",
            a,
            Some(json!({"name": " Team "})),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(
        (v["name"].as_str(), v["role"].as_str()),
        (Some("Team"), Some("owner"))
    );
    let (st, v) = env.call(Method::GET, "/api/workspaces", a, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v.as_array().unwrap().len(), 2);

    // members: invite is owner-only and lists as pending
    let (st, _) = env
        .call(
            Method::POST,
            "/api/members/invite",
            b,
            Some(json!({"email": "x@y.io", "role": "viewer"})),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, v) = env
        .call(
            Method::POST,
            "/api/members/invite",
            a,
            Some(json!({"email": "nope", "role": "viewer"})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(
        v["error"],
        "Enter an email and pick Owner, Can edit or Can view"
    );
    let (st, _) = env
        .call(
            Method::POST,
            "/api/members/invite",
            a,
            Some(json!({"email": " New@Y.io ", "role": "viewer"})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, v) = env.call(Method::GET, "/api/members", a, None).await;
    assert_eq!(st, StatusCode::OK);
    let list = v.as_array().unwrap();
    assert_eq!(list.len(), 3);
    assert_eq!(list[2]["email"], "new@y.io");
    assert_eq!(list[2]["pending"], true);
    let (st, v) = env
        .call(
            Method::DELETE,
            "/api/members/invite?email=zzz@y.io",
            a,
            None,
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (
            StatusCode::NOT_FOUND,
            Some("No pending invite for zzz@y.io")
        )
    );
    let (st, _) = env
        .call(
            Method::DELETE,
            "/api/members/invite?email=NEW@y.io",
            a,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);

    // roles: the last owner stays, others can't change roles, a member may leave
    let (st, v) = env
        .call(
            Method::PATCH,
            "/api/members/u1",
            a,
            Some(json!({"role": "viewer"})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(
        v["error"],
        "A workspace needs at least one owner. Make someone else owner first."
    );
    let (st, v) = env
        .call(
            Method::PATCH,
            "/api/members/u2",
            a,
            Some(json!({"role": "boss"})),
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (
            StatusCode::BAD_REQUEST,
            Some("Role must be owner, editor or viewer")
        )
    );
    let (st, _) = env
        .call(
            Method::PATCH,
            "/api/members/u2",
            b,
            Some(json!({"role": "owner"})),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, v) = env
        .call(
            Method::PATCH,
            "/api/members/ghost",
            a,
            Some(json!({"role": "viewer"})),
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (
            StatusCode::NOT_FOUND,
            Some("Not a member of this workspace")
        )
    );
    let (st, _) = env
        .call(
            Method::PATCH,
            "/api/members/u2",
            a,
            Some(json!({"role": "viewer"})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _) = env.call(Method::DELETE, "/api/members/u1", b, None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = env.call(Method::DELETE, "/api/members/u2", b, None).await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let actions: Vec<String> = sqlx::query_scalar("SELECT action FROM audit_events")
        .fetch_all(&env.pool)
        .await
        .unwrap_or_default();
    for want in [
        "workspace.created",
        "invite.created",
        "invite.revoked",
        "member.role_set",
        "member.left",
    ] {
        assert!(actions.iter().any(|a| a == want), "{want} in {actions:?}");
    }
    env.drop_db().await;
}
