//! The sessions and API key routes (src/routes/keys.rs) against a real Postgres, as the cases of
//! Go's account and permissions tests (internal/api/account_test.go, permissions_test.go) run them.
//! Needs REQUARA_TEST_DATABASE_URL (a role that may CREATE DATABASE); each test makes its own
//! throwaway database. Without the variable the tests print a skip and pass.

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

    async fn key(&self, user: &str, token: &str, scopes: &[&str], revoked: bool) -> String {
        sqlx::query_scalar(
            "INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes, revoked_at)
             VALUES ($1, 'k', $2, $3, $4, $5, CASE WHEN $6 THEN now() END) RETURNING id::text",
        )
        .bind(user)
        .bind(&token[..12])
        .bind(&token[token.len() - 4..])
        .bind(hash_token(token))
        .bind(scopes.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        .bind(revoked)
        .fetch_one(&self.pool)
        .await
        .unwrap()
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

const FULL: &str = concat!("rk_", "live_fullfullfullfullfullfullfullfull");
const REFUSED: &str = "Manage keys and sessions from the Requara app, not with an API key";

#[tokio::test]
async fn sessions_are_listed_and_ended_as_go_does() {
    let Some(env) = setup("keys_sessions").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    env.user("u1").await;
    env.user("u2").await;
    env.session("u1", "tok-a", "1 hour").await;
    env.session("u1", "tok-b", "1 hour").await;
    env.session("u1", "tok-c", "-1 hour").await;
    env.session("u2", "tok-z", "1 hour").await;
    let (st, list) = env
        .call(Method::GET, "/api/me/sessions", "cookie:tok-a", None)
        .await;
    assert_eq!(st, StatusCode::OK);
    let items = list.as_array().unwrap();
    assert_eq!(
        items.len(),
        2,
        "the expired and the other user's are left out: {list}"
    );
    assert_eq!(items.iter().filter(|s| s["current"] == true).count(), 1);
    assert_eq!(items[0]["device"], "Firefox on macOS");
    assert_eq!(items[0]["ip"], "10.0.0.9");
    // one session by id
    let b = hex::encode(hash_token("tok-b"));
    let (st, _) = env
        .call(
            Method::DELETE,
            &format!("/api/me/sessions/{b}"),
            "cookie:tok-a",
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    env.audit("session.revoked", 1).await;
    let (st, _) = env.call(Method::GET, "/api/me", "cookie:tok-b", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    // all the others: the expired one counts, the other user's does not
    let (st, out) = env
        .call(Method::DELETE, "/api/me/sessions", "cookie:tok-a", None)
        .await;
    assert_eq!((st, out), (StatusCode::OK, json!({"signedOut": 1})));
    let (st, _) = env.call(Method::GET, "/api/me", "cookie:tok-z", None).await;
    assert_eq!(st, StatusCode::OK);
    env.drop_db().await;
}

#[tokio::test]
async fn an_api_key_cannot_manage_keys_or_sessions() {
    let Some(env) = setup("keys_refused").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    env.user("u1").await;
    env.key("u1", FULL, &["full access"], false).await;
    for (m, p) in [
        (Method::GET, "/api/me/sessions"),
        (Method::DELETE, "/api/me/sessions"),
        (Method::DELETE, "/api/me/sessions/abc"),
        (Method::GET, "/api/me/keys"),
        (Method::POST, "/api/me/keys"),
        (Method::DELETE, "/api/me/keys/abc"),
    ] {
        let (st, out) = env.call(m.clone(), p, FULL, None).await;
        assert_eq!(
            (st, out["error"].as_str()),
            (StatusCode::FORBIDDEN, Some(REFUSED)),
            "{m} {p}"
        );
    }
    env.drop_db().await;
}

#[tokio::test]
async fn keys_are_made_checked_and_work_as_a_bearer() {
    let Some(env) = setup("keys_create").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    env.user("u1").await;
    env.session("u1", "tok-a", "1 hour").await;
    let c = "cookie:tok-a";
    for (body, msg) in [
        (
            json!({"name": "  ", "scopes": ["full access"]}),
            "Give the key a name",
        ),
        (json!({"name": "a"}), "Pick at least one scope"),
        (
            json!({"name": "a", "scopes": []}),
            "Pick at least one scope",
        ),
        (
            json!({"name": "a", "scopes": ["environments:delete"]}),
            "Unknown scope environments:delete",
        ),
    ] {
        let (st, out) = env.call(Method::POST, "/api/me/keys", c, Some(body)).await;
        assert_eq!(
            (st, out["error"].as_str()),
            (StatusCode::BAD_REQUEST, Some(msg))
        );
    }
    let (st, out) = env
        .call(
            Method::POST,
            "/api/me/keys",
            c,
            Some(json!({"name": " ci ", "scopes": ["collections:read"], "expiresInDays": 7})),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "{out}");
    let key = out["key"].as_str().unwrap().to_string();
    assert!(key.starts_with("rk_live_") && key.len() == 40);
    assert_eq!(out["apiKey"]["name"], "ci");
    assert_eq!(out["apiKey"]["prefix"], key[..12]);
    assert_eq!(out["apiKey"]["last4"], key[36..]);
    assert!(out["apiKey"]["expiresAt"].is_string());
    assert!(out["apiKey"]["revokedAt"].is_null());
    let (st, me) = env.call(Method::GET, "/api/me", &key, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(me["id"], "u1");
    let rows = env.audit("api_key.created", 1).await;
    assert_eq!(rows[0]["details"]["scopes"], json!(["collections:read"]));
    assert_eq!(rows[0]["target_label"], "ci");
    // listed, never with the key itself
    let (_, list) = env.call(Method::GET, "/api/me/keys", c, None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert!(list[0].get("key").is_none());
    env.drop_db().await;
}

#[tokio::test]
async fn a_key_is_revoked_then_removed_and_other_keys_are_left_alone() {
    let Some(env) = setup("keys_revoke").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    env.user("u1").await;
    env.user("u2").await;
    env.session("u1", "tok-a", "1 hour").await;
    let c = "cookie:tok-a";
    let mine = env
        .key(
            "u1",
            concat!("rk_", "live_mine00000000000000000000000000mine"),
            &["full access"],
            false,
        )
        .await;
    let theirs = env
        .key(
            "u2",
            concat!("rk_", "live_them00000000000000000000000000them"),
            &["full access"],
            false,
        )
        .await;
    let (st, _) = env
        .call(Method::DELETE, &format!("/api/me/keys/{mine}"), c, None)
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let revoked: Option<String> =
        sqlx::query_scalar("SELECT revoked_at::text FROM api_keys WHERE id = $1::uuid")
            .bind(&mine)
            .fetch_one(&env.pool)
            .await
            .unwrap();
    assert!(revoked.is_some(), "an active key is marked, not removed");
    env.audit("api_key.revoked", 1).await;
    // revoked already: removed, and no second row
    let (st, _) = env
        .call(Method::DELETE, &format!("/api/me/keys/{mine}"), c, None)
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM api_keys WHERE id = $1::uuid")
        .bind(&mine)
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(env.audit("api_key.revoked", 1).await.len(), 1);
    // another person's key: 204 and nothing changed
    let (st, _) = env
        .call(Method::DELETE, &format!("/api/me/keys/{theirs}"), c, None)
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let alive: Option<String> =
        sqlx::query_scalar("SELECT revoked_at::text FROM api_keys WHERE id = $1::uuid")
            .bind(&theirs)
            .fetch_one(&env.pool)
            .await
            .unwrap();
    assert!(alive.is_none());
    env.drop_db().await;
}
