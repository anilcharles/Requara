//! Sessions, API keys and audit rows through the shared request plumbing (#921), against a
//! real Postgres. The rows a Go server makes (sessions, api_keys, users, members) are
//! written here with the Go hashes, and each refusal is checked against the status and the
//! text Go sends (internal/api/server.go identify and authenticate). The same checks run
//! against the real Go server in dev/scripts/e2e_rust_auth.py.
//!
//! Needs REQUARA_TEST_DATABASE_URL (a role that may CREATE DATABASE); each test makes its
//! own throwaway database. Without the variable the tests print a skip and pass.

use std::time::Duration;

use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use requara_server::{
    app, db,
    http::{identify::hash_token, probe},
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
    let router = app::router().merge(probe::router(pool.clone()));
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

    async fn sql(&self, q: &str, binds: &[&str]) {
        let mut query = sqlx::query(sqlx::AssertSqlSafe(q.to_string()));
        for b in binds {
            query = query.bind(b.to_string());
        }
        query.execute(&self.pool).await.unwrap();
    }

    /// A user in a workspace with the given role.
    async fn user(&self, id: &str, role: &str, prefs: Value) -> String {
        sqlx::query(
            "INSERT INTO users (id, username, email, name, prefs) VALUES ($1, $1, $1 || '@example.com', 'T ' || $1, $2::jsonb)",
        )
        .bind(id)
        .bind(prefs.to_string())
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
        sqlx::query("INSERT INTO members (workspace_id, user_id, role) VALUES ($1::uuid, $2, $3)")
            .bind(&ws)
            .bind(id)
            .bind(role)
            .execute(&self.pool)
            .await
            .unwrap();
        ws
    }

    /// A session as the Go server stores it: the hash of the cookie value.
    async fn session(&self, user: &str, token: &str, expires: &str) {
        sqlx::query(
            "INSERT INTO sessions (id_hash, user_id, id_token, expires_at) VALUES ($1, $2, '', now() + $3::interval)",
        )
        .bind(hash_token(token))
        .bind(user)
        .bind(expires)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn key(&self, user: &str, token: &str, scopes: &[&str], expires: &str, revoked: bool) {
        sqlx::query(
            "INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes, expires_at, revoked_at)
             VALUES ($1, 'k', $2, $3, $4, $5, now() + $6::interval, CASE WHEN $7 THEN now() END)",
        )
        .bind(user)
        .bind(&token[..12.min(token.len())])
        .bind(&token[token.len() - 4..])
        .bind(hash_token(token))
        .bind(scopes.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        .bind(expires)
        .bind(revoked)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> (StatusCode, String) {
        let mut req = Request::builder().method(method).uri(path);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let body = body
            .map(|b| Body::from(b.to_string()))
            .unwrap_or_else(Body::empty);
        let res = self
            .router
            .clone()
            .oneshot(req.body(body).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    /// The audit rows of an action (the writer is detached from the request, so wait for it).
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

fn err(msg: &str) -> String {
    format!("{{\"error\":\"{msg}\"}}\n")
}

const COOKIE: &str = "requara_session=cookie-token-1";

#[tokio::test]
async fn a_go_session_cookie_is_accepted_and_refused_as_go_does() {
    let Some(env) = setup("probe_cookie").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let ws = env.user("alice", "owner", json!({})).await;
    env.session("alice", "cookie-token-1", "1 hour").await;
    env.session("alice", "cookie-expired", "-1 hour").await;
    env.sql("INSERT INTO users (id, username, email, name, disabled_at) VALUES ('bob','bob','bob@example.com','Bob', now())", &[]).await;
    env.session("bob", "cookie-disabled", "1 hour").await;

    let (s, b) = env
        .call(Method::GET, "/api/me", &[("cookie", COOKIE)], None)
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let me: Value = serde_json::from_str(&b).unwrap();
    assert_eq!(me["id"], "alice");
    assert_eq!(me["email"], "alice@example.com");
    assert_eq!(me["workspaceId"], ws.as_str());
    assert_eq!(me["memberRole"], "owner");
    assert_eq!(me["canEdit"], true);
    assert_eq!(me["isAdmin"], false);

    let gone = "Your session ended. Sign in again.";
    for (cookie, why) in [
        ("requara_session=nope", "unknown"),
        ("requara_session=cookie-expired", "expired"),
        ("requara_session=cookie-disabled", "disabled user"),
    ] {
        let (s, b) = env
            .call(Method::GET, "/api/me", &[("cookie", cookie)], None)
            .await;
        assert_eq!((s, b), (StatusCode::UNAUTHORIZED, err(gone)), "{why}");
    }
    let (s, b) = env.call(Method::GET, "/api/me", &[], None).await;
    assert_eq!((s, b), (StatusCode::UNAUTHORIZED, err("Sign in required")));
    // CSRF: a cookie write needs X-Requested-With.
    let body = Some(json!({"name": "E"}));
    let (s, b) = env
        .call(
            Method::POST,
            "/api/environments",
            &[("cookie", COOKIE)],
            body.clone(),
        )
        .await;
    assert_eq!(
        (s, b),
        (
            StatusCode::FORBIDDEN,
            err("Missing X-Requested-With header")
        )
    );
    let (s, _) = env
        .call(
            Method::POST,
            "/api/environments",
            &[("cookie", COOKIE), ("x-requested-with", "requara")],
            body,
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    // A desktop token is the same session, sent as a header, without the CSRF check.
    env.session("alice", "sd_desktop-token", "1 hour").await;
    let (s, _) = env
        .call(
            Method::POST,
            "/api/environments",
            &[("authorization", "Bearer sd_desktop-token")],
            Some(json!({"name": "D"})),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let (s, b) = env
        .call(
            Method::GET,
            "/api/me",
            &[("authorization", "Bearer sd_unknown")],
            None,
        )
        .await;
    assert_eq!((s, b), (StatusCode::UNAUTHORIZED, err(gone)));
    // An admin token is refused on the app API.
    sqlx::query("INSERT INTO admin_tokens (name, prefix, last4, hash) VALUES ('t', 'sa_aaaaaaaaaa', 'aaaa', $1)")
        .bind(hash_token("sa_admin-token"))
        .execute(&env.pool)
        .await
        .unwrap();
    let (s, b) = env
        .call(
            Method::GET,
            "/api/me",
            &[("authorization", "Bearer sa_admin-token")],
            None,
        )
        .await;
    assert_eq!(
        (s, b),
        (
            StatusCode::FORBIDDEN,
            err("Admin tokens work only with /api/admin and /scim/v2")
        )
    );
    let (s, b) = env
        .call(
            Method::GET,
            "/api/me",
            &[("authorization", "Bearer sa_wrong")],
            None,
        )
        .await;
    assert_eq!(
        (s, b),
        (
            StatusCode::UNAUTHORIZED,
            err("Invalid, expired or revoked admin token")
        )
    );
    env.drop_db().await;
}

#[tokio::test]
async fn a_go_api_key_is_accepted_and_refused_as_go_does() {
    let Some(env) = setup("probe_key").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let ws = env.user("carol", "editor", json!({})).await;
    env.key(
        "carol",
        concat!("rk_", "live_read0000aaaa"),
        &["collections:read"],
        "1 day",
        false,
    )
    .await;
    env.key(
        "carol",
        concat!("rk_", "live_hist0000bbbb"),
        &["history:read"],
        "1 day",
        false,
    )
    .await;
    env.key(
        "carol",
        concat!("rk_", "live_full0000cccc"),
        &["full access"],
        "1 day",
        false,
    )
    .await;
    env.key(
        "carol",
        concat!("rk_", "live_old00000dddd"),
        &["full access"],
        "-1 day",
        false,
    )
    .await;
    env.key(
        "carol",
        concat!("rk_", "live_gone0000eeee"),
        &["full access"],
        "1 day",
        true,
    )
    .await;
    let bearer = |k: &str| format!("Bearer {k}");

    let (s, b) = env
        .call(
            Method::GET,
            "/api/me",
            &[(
                "authorization",
                &bearer(concat!("rk_", "live_read0000aaaa")),
            )],
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let me: Value = serde_json::from_str(&b).unwrap();
    assert_eq!(
        (me["id"].as_str(), me["workspaceId"].as_str()),
        (Some("carol"), Some(ws.as_str()))
    );
    assert_eq!(me["memberRole"], "editor");

    for key in [
        concat!("rk_", "live_nope00000000"),
        concat!("rk_", "live_old00000dddd"),
        concat!("rk_", "live_gone0000eeee"),
    ] {
        let (s, b) = env
            .call(
                Method::GET,
                "/api/me",
                &[("authorization", &bearer(key))],
                None,
            )
            .await;
        assert_eq!(
            (s, b),
            (
                StatusCode::UNAUTHORIZED,
                err("Invalid, expired or revoked API key")
            ),
            "{key}"
        );
    }
    // A key without the scope: 403, whatever else is wrong with the call.
    let scope = err("This API key doesn't have the scope for this call");
    let (s, b) = env
        .call(
            Method::GET,
            "/api/me",
            &[(
                "authorization",
                &bearer(concat!("rk_", "live_hist0000bbbb")),
            )],
            None,
        )
        .await;
    assert_eq!((s, b), (StatusCode::FORBIDDEN, scope.clone()));
    let (s, b) = env
        .call(
            Method::POST,
            "/api/environments",
            &[(
                "authorization",
                &bearer(concat!("rk_", "live_read0000aaaa")),
            )],
            Some(json!({"name": "E"})),
        )
        .await;
    assert_eq!((s, b), (StatusCode::FORBIDDEN, scope));
    // A disabled owner takes the key down with them.
    env.sql(
        "UPDATE users SET disabled_at = now() WHERE id = 'carol'",
        &[],
    )
    .await;
    let (s, b) = env
        .call(
            Method::GET,
            "/api/me",
            &[(
                "authorization",
                &bearer(concat!("rk_", "live_full0000cccc")),
            )],
            None,
        )
        .await;
    assert_eq!(
        (s, b),
        (
            StatusCode::UNAUTHORIZED,
            err("Invalid, expired or revoked API key")
        )
    );
    env.drop_db().await;
}

#[tokio::test]
async fn audit_rows_carry_the_key_and_the_mcp_mark_as_go_writes_them() {
    let Some(env) = setup("probe_audit").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let ws = env.user("dana", "owner", json!({"mcpAccess": true})).await;
    let viewer_ws = env.user("vic", "viewer", json!({})).await;
    env.user("erin", "owner", json!({})).await;
    env.key(
        "dana",
        concat!("rk_", "live_full0000cccc"),
        &["full access"],
        "1 day",
        false,
    )
    .await;
    env.key(
        "erin",
        concat!("rk_", "live_full0000ffff"),
        &["full access"],
        "1 day",
        false,
    )
    .await;
    env.key(
        "vic",
        concat!("rk_", "live_full0000gggg"),
        &["full access"],
        "1 day",
        false,
    )
    .await;
    let key_id: String = sqlx::query_scalar("SELECT id::text FROM api_keys WHERE user_id = 'dana'")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    let auth = concat!("Bearer rk_", "live_full0000cccc");

    // A handler row through a key, then through MCP: one row each, the second marked mcp.
    let (s, _) = env
        .call(
            Method::POST,
            "/api/environments",
            &[("authorization", auth)],
            Some(json!({"name": "Plain"})),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let (s, _) = env
        .call(
            Method::POST,
            "/api/environments",
            &[("authorization", auth), ("x-requara-client", "mcp")],
            Some(json!({"name": "ViaMcp"})),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let rows = env.audit("environment.created", 2).await;
    assert_eq!(
        rows.len(),
        2,
        "the MCP wrapper adds no second row when the handler wrote one"
    );
    for (row, label, details) in [
        (&rows[0], "Plain", json!({"apiKeyId": key_id})),
        (
            &rows[1],
            "ViaMcp",
            json!({"apiKeyId": key_id, "client": "mcp"}),
        ),
    ] {
        assert_eq!(row["actor_kind"], "user");
        assert_eq!(row["actor_id"], "dana");
        assert_eq!(row["actor_label"], "dana@example.com");
        assert_eq!(row["outcome"], "success");
        assert_eq!(row["target_type"], "environment");
        assert_eq!(row["target_label"], label);
        assert_eq!(row["workspace_id"], ws.as_str());
        assert_eq!(row["details"], details);
    }

    // A failed MCP write the handler did not audit gets Go's general row.
    let (s, _) = env
        .call(
            Method::PATCH,
            "/api/collections/c1",
            &[("authorization", auth), ("x-requara-client", "mcp")],
            Some(json!({"name": "New"})),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let rows = env.audit("collection.renamed", 1).await;
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row["outcome"], "failure");
    assert_eq!(
        (row["target_type"].as_str(), row["target_id"].as_str()),
        (Some("collection"), Some("c1"))
    );
    assert_eq!(row["workspace_id"], ws.as_str());
    assert_eq!(
        row["details"],
        json!({"apiKeyId": key_id, "client": "mcp", "method": "PATCH", "path": "/api/collections/c1", "status": 404})
    );
    // The same failed write from a plain client leaves no row.
    let (s, _) = env
        .call(
            Method::PATCH,
            "/api/collections/c1",
            &[("authorization", auth)],
            Some(json!({"name": "New"})),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(env.audit("collection.renamed", 0).await.len(), 1);

    // MCP access is a preference: off, the call is refused before anything is written.
    let (s, b) = env
        .call(
            Method::POST,
            "/api/environments",
            &[
                ("authorization", concat!("Bearer rk_", "live_full0000ffff")),
                ("x-requara-client", "mcp"),
            ],
            Some(json!({"name": "X"})),
        )
        .await;
    assert_eq!(
        (s, b),
        (
            StatusCode::FORBIDDEN,
            err(
                "MCP access is off for your account. Turn it on in Requara under Settings → MCP access."
            )
        )
    );
    // PATCH is the collections route only; Go answers 405 elsewhere, and no row is written.
    let (s, _) = env
        .call(
            Method::PATCH,
            "/api/me",
            &[("authorization", auth), ("x-requara-client", "mcp")],
            Some(json!({"name": "x"})),
        )
        .await;
    assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED);
    // A body over the limit is Go's 413.
    let big = json!({"name": "x".repeat(6 << 20)});
    let (s, b) = env
        .call(
            Method::POST,
            "/api/environments",
            &[("authorization", auth)],
            Some(big),
        )
        .await;
    assert_eq!(
        (s, b),
        (
            StatusCode::PAYLOAD_TOO_LARGE,
            err("The request is too large: it can be up to 5 MB")
        )
    );
    // A viewer may not change the workspace.
    let (s, b) = env
        .call(
            Method::POST,
            "/api/environments",
            &[("authorization", concat!("Bearer rk_", "live_full0000gggg"))],
            Some(json!({"name": "X"})),
        )
        .await;
    assert_eq!(
        (s, b),
        (
            StatusCode::FORBIDDEN,
            err("You have view-only access to this workspace")
        )
    );
    // X-Workspace must name one of the caller's own.
    let (s, b) = env
        .call(
            Method::GET,
            "/api/me",
            &[("authorization", auth), ("x-workspace", &viewer_ws)],
            None,
        )
        .await;
    assert_eq!(
        (s, b),
        (
            StatusCode::FORBIDDEN,
            err("You're not a member of that workspace")
        )
    );
    env.drop_db().await;
}
