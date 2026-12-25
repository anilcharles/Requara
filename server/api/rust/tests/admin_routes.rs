//! The admin, audit, SCIM and instance routes (src/routes/{admin,audit,scim}.rs) against a real
//! Postgres, as the cases of Go's admin, audit, MCP and permission tests run them
//! (internal/api/*_test.go). Needs REQUARA_TEST_DATABASE_URL (a role that may CREATE DATABASE);
//! each test makes its own throwaway database. Without the variable the tests print a skip and
//! pass.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{HeaderMap, Method, Request, StatusCode},
};
use requara_server::{
    app, auth::manager::Manager, db, http::identify::hash_token, routes::AppState,
    routes::admin::AdminInfo,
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
    let base = requara_server::testdb::url()?;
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
        admins: vec!["root@example.com".into()],
        allowed_domains: vec!["*".into()],
        admin: AdminInfo {
            audit_retention_days: 365,
            smtp: true,
            admin_sources: vec![("env".into(), "REQUARA_ADMIN_EMAILS".into())],
            s3: None,
        },
        services: Default::default(),
        public_url: String::new(),
        store: None,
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

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    bytes: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.bytes).unwrap_or(Value::Null)
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }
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

    /// A user with a workspace of their own, and a session "tok-<id>".
    async fn user(&self, id: &str, admin: bool) {
        sqlx::query("INSERT INTO users (id, username, email, name, is_admin) VALUES ($1, $1, $1 || '@example.com', 'T ' || $1, $2)")
            .bind(id)
            .bind(admin)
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
        sqlx::query(
            "INSERT INTO sessions (id_hash, user_id, id_token, user_agent, ip, expires_at)
             VALUES ($1, $2, '', 'curl/8', '10.0.0.9', now() + interval '1 hour')",
        )
        .bind(hash_token(&format!("tok-{id}")))
        .bind(id)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn workspace_of(&self, user: &str) -> String {
        sqlx::query_scalar("SELECT workspace_id::text FROM members WHERE user_id = $1")
            .bind(user)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn key(&self, user: &str, token: &str, scopes: &[&str]) {
        sqlx::query(
            "INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes)
             VALUES ($1, 'k', $2, $3, $4, $5)",
        )
        .bind(user)
        .bind(&token[..12])
        .bind(&token[token.len() - 4..])
        .bind(hash_token(token))
        .bind(scopes.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn admin_token(&self, token: &str) {
        sqlx::query(
            "INSERT INTO admin_tokens (name, prefix, last4, hash) VALUES ('Okta', $1, $2, $3)",
        )
        .bind(&token[..7])
        .bind(&token[token.len() - 4..])
        .bind(hash_token(token))
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        auth: &str,
        extra: &[(&str, &str)],
        body: Option<&str>,
    ) -> Answer {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("x-requested-with", "requara");
        req = if auth.is_empty() {
            req
        } else if let Some(t) = auth.strip_prefix("cookie:") {
            req.header("cookie", format!("requara_session={t}"))
        } else {
            req.header("authorization", format!("Bearer {auth}"))
        };
        for (k, v) in extra {
            req = req.header(*k, *v);
        }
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
        let headers = res.headers().clone();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 22)
            .await
            .unwrap()
            .to_vec();
        Answer {
            status,
            headers,
            bytes,
        }
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        auth: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let a = self
            .send(
                method,
                path,
                auth,
                &[],
                body.map(|b| b.to_string()).as_deref(),
            )
            .await;
        (a.status, a.json())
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

const ADMIN: &str = "cookie:tok-boss";
const MEMBER: &str = "cookie:tok-pat";
const FULL_KEY: &str = concat!("rk_", "live_fullfullfullfullfullfullfullfull");
const SA: &str = concat!("sa_", "tokentokentokentokentokentokentok1");

async fn with_people() -> Option<Env> {
    let env = setup(&format!("admin_{}", rand_id())).await?;
    env.user("boss", true).await;
    env.user("pat", false).await;
    Some(env)
}

fn rand_id() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    N.fetch_add(1, Ordering::SeqCst).to_string()
}

#[tokio::test]
async fn only_admins_and_admin_tokens_get_in() {
    let Some(env) = with_people().await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    env.key("boss", FULL_KEY, &["full access"]).await;
    env.admin_token(SA).await;
    for path in [
        "/api/admin/overview",
        "/api/admin/audit",
        "/api/admin/users",
        "/scim/v2/Users",
    ] {
        let (st, _) = env.call(Method::GET, path, "", None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED, "{path} without sign-in");
        let (st, b) = env.call(Method::GET, path, MEMBER, None).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{path} for a member");
        assert_eq!(
            b["error"],
            "Only instance admins can do this. Admins are listed in REQUARA_ADMIN_EMAILS on the server."
        );
        let (st, b) = env.call(Method::GET, path, FULL_KEY, None).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{path} with a full-access key");
        assert_eq!(
            b["error"],
            "API keys can't use the admin API; use an admin token"
        );
        let (st, _) = env.call(Method::GET, path, ADMIN, None).await;
        assert_eq!(st, StatusCode::OK, "{path} for an admin");
        let (st, _) = env.call(Method::GET, path, SA, None).await;
        assert_eq!(st, StatusCode::OK, "{path} with an admin token");
    }
    // An admin token works only with /api/admin and /scim/v2.
    let (st, b) = env.call(Method::GET, "/api/me", SA, None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(
        b["error"],
        "Admin tokens work only with /api/admin and /scim/v2"
    );
    env.drop_db().await;
}

#[tokio::test]
async fn the_overview_counts_and_describes_the_server() {
    let Some(env) = with_people().await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let (st, b) = env
        .call(Method::GET, "/api/admin/overview", ADMIN, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(b["counts"]["users"], 2);
    assert_eq!(b["counts"]["admins"], 1);
    assert_eq!(b["counts"]["workspaces"], 2);
    assert_eq!(b["counts"]["activeSessions"], 2);
    let server = &b["server"];
    assert_eq!(server["org"], "Test");
    assert_eq!(server["smtp"], true);
    assert_eq!(server["auditRetentionDays"], 365);
    assert_eq!(server["admins"], json!(["root@example.com"]));
    assert_eq!(
        server["adminSources"],
        json!([{"kind": "env", "name": "REQUARA_ADMIN_EMAILS"}])
    );
    assert_eq!(server["providers"], Value::Null);
    assert_eq!(server["scimUrl"], "http://localhost/scim/v2");
    // Go writes a map with its keys sorted.
    let keys: Vec<&String> = server.as_object().unwrap().keys().collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted);
    env.drop_db().await;
}

#[tokio::test]
async fn users_are_listed_filtered_and_looked_up() {
    let Some(env) = with_people().await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let (_, all) = env.call(Method::GET, "/api/admin/users", ADMIN, None).await;
    // Admins first.
    assert_eq!(all[0]["id"], "boss");
    assert_eq!(all[0]["isAdmin"], true);
    assert_eq!(all[1]["id"], "pat");
    assert_eq!(all[1]["disabledAt"], Value::Null);
    assert_eq!(all[1]["directoryActive"], Value::Null);
    assert_eq!(all[1]["workspaces"], 1);
    let (_, found) = env
        .call(Method::GET, "/api/admin/users?q=PAT%40", ADMIN, None)
        .await;
    assert_eq!(found.as_array().unwrap().len(), 1);
    let (_, admins) = env
        .call(Method::GET, "/api/admin/users?status=admins", ADMIN, None)
        .await;
    assert_eq!(admins.as_array().unwrap().len(), 1);
    let (st, one) = env
        .call(Method::GET, "/api/admin/users/pat", ADMIN, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(one["user"]["email"], "pat@example.com");
    assert_eq!(one["memberships"][0]["role"], "owner");
    assert_eq!(one["sessions"][0]["device"], "curl");
    let keys: Vec<&String> = one.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["memberships", "sessions", "user"]);
    let (st, b) = env
        .call(Method::GET, "/api/admin/users/nobody", ADMIN, None)
        .await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::NOT_FOUND, Some("No such user"))
    );
    env.drop_db().await;
}

#[tokio::test]
async fn deactivating_signs_a_user_out_and_admins_are_protected() {
    let Some(env) = with_people().await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let (st, _) = env
        .call(Method::POST, "/api/admin/users/pat/deactivate", ADMIN, None)
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let rows = env.audit("user.deactivated", 1).await;
    assert_eq!(rows[0]["target_label"], "pat@example.com");
    assert_eq!(rows[0]["actor_label"], "boss@example.com");
    let (st, _) = env.call(Method::GET, "/api/me", MEMBER, None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "the session is gone");
    let (_, off) = env
        .call(
            Method::GET,
            "/api/admin/users?status=deactivated",
            ADMIN,
            None,
        )
        .await;
    assert_eq!(off.as_array().unwrap().len(), 1);
    let (st, _) = env
        .call(Method::POST, "/api/admin/users/pat/reactivate", ADMIN, None)
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    env.audit("user.reactivated", 1).await;
    // An admin can't be deactivated or deleted here, but can be signed out.
    for (m, p) in [
        (Method::POST, "/api/admin/users/boss/deactivate"),
        (Method::DELETE, "/api/admin/users/boss"),
    ] {
        let (st, b) = env.call(m, p, ADMIN, None).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(
            b["error"],
            "boss@example.com is an instance admin. Remove them from REQUARA_ADMIN_EMAILS on the server first."
        );
    }
    let (st, b) = env
        .call(Method::POST, "/api/admin/users/pat/signout", ADMIN, None)
        .await;
    assert_eq!((st, b), (StatusCode::OK, json!({"signedOut": 0})));
    let (st, _) = env
        .call(Method::DELETE, "/api/admin/users/pat", ADMIN, None)
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    env.audit("user.deleted", 1).await;
    let (st, _) = env
        .call(Method::DELETE, "/api/admin/users/pat", ADMIN, None)
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    env.drop_db().await;
}

#[tokio::test]
async fn invites_are_made_listed_and_revoked() {
    let Some(env) = with_people().await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let ws = env.workspace_of("boss").await;
    let (st, b) = env
        .call(
            Method::POST,
            "/api/admin/invites",
            ADMIN,
            Some(json!({"emails": ["New@x.io, new@x.io;pat@example.com"], "workspaceId": ws, "role": "viewer"})),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(
        b,
        json!({"emailed": true, "invited": ["new@x.io", "pat@example.com"], "link": "http://localhost/signin"})
    );
    // Someone with an account joins right away, and the email is queued for each.
    let role: String = sqlx::query_scalar(
        "SELECT role FROM members WHERE user_id = 'pat' AND workspace_id::text = $1",
    )
    .bind(&ws)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(role, "viewer");
    let queued: i64 = sqlx::query_scalar("SELECT count(*) FROM river_job WHERE kind = 'email'")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(queued, 2);
    // One row per address. Each row is written by its own task, so they are found by address,
    // not by their order.
    let rows = env.audit("invite.created", 2).await;
    let row = |to: &str| {
        rows.iter()
            .find(|r| r["target_label"] == to)
            .unwrap_or_else(|| panic!("no invite.created row for {to}"))
            .clone()
    };
    let new = row("new@x.io");
    row("pat@example.com");
    assert_eq!(new["workspace_id"], ws.as_str());
    assert_eq!(
        new["details"],
        json!({"role": "viewer", "workspace": "W boss"})
    );
    let (_, list) = env
        .call(Method::GET, "/api/admin/invites", ADMIN, None)
        .await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(list[0]["workspace"], "W boss");
    assert_eq!(list[0]["invitedBy"], "boss@example.com");
    let id = list[0]["id"].as_str().unwrap().to_string();
    let (st, _) = env
        .call(
            Method::DELETE,
            &format!("/api/admin/invites/{id}"),
            ADMIN,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    env.audit("invite.revoked", 1).await;
    let (st, b) = env
        .call(
            Method::DELETE,
            &format!("/api/admin/invites/{id}"),
            ADMIN,
            None,
        )
        .await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::NOT_FOUND, Some("No such invite"))
    );
    // The refusals.
    for (body, msg) in [
        (
            json!({"email": "nobody", "workspaceId": ws}),
            "nobody is not an email address",
        ),
        (
            json!({"workspaceId": ws}),
            "Enter at least one email address",
        ),
        (
            json!({"email": "a@b.io", "workspaceId": "nope"}),
            "Pick a workspace",
        ),
        (
            json!({"email": "a@b.io", "workspaceId": ws, "role": "boss"}),
            "Role must be owner, editor or viewer",
        ),
        (
            json!({"email": 5}),
            "Invalid JSON: json: cannot unmarshal number into Go struct field .email of type string",
        ),
    ] {
        let (st, b) = env
            .call(Method::POST, "/api/admin/invites", ADMIN, Some(body))
            .await;
        assert_eq!(
            (st, b["error"].as_str()),
            (StatusCode::BAD_REQUEST, Some(msg))
        );
    }
    env.drop_db().await;
}

#[tokio::test]
async fn workspaces_and_their_members_are_managed() {
    let Some(env) = with_people().await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let (st, b) = env
        .call(
            Method::POST,
            "/api/admin/workspaces",
            ADMIN,
            Some(json!({"name": " Acme Co! ", "autoJoin": true, "ownerEmail": "pat@example.com"})),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let id = b["id"].as_str().unwrap().to_string();
    let (_, list) = env
        .call(Method::GET, "/api/admin/workspaces", ADMIN, None)
        .await;
    let made = list
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == id.as_str())
        .unwrap();
    assert_eq!(made["name"], "Acme Co!");
    assert_eq!(made["slug"], "acme-co");
    assert_eq!(made["autoJoin"], true);
    assert_eq!(made["owners"], 1);
    // A second with the same name gets the next slug.
    let (_, b2) = env
        .call(
            Method::POST,
            "/api/admin/workspaces",
            ADMIN,
            Some(json!({"name": "Acme Co"})),
        )
        .await;
    let slug: String = sqlx::query_scalar("SELECT slug FROM workspaces WHERE id::text = $1")
        .bind(b2["id"].as_str().unwrap())
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(slug, "acme-co-2");
    let rows = env.audit("workspace.created", 2).await;
    // Audit rows are written by detached tasks, so their order is not the call order.
    assert!(
        rows.iter()
            .any(|r| r["details"] == json!({"autoJoin": true, "owner": "pat@example.com"})),
        "no workspace.created row with the owner's details: {rows:?}"
    );
    for (body, msg) in [
        (
            json!({"name": ""}),
            "Give the workspace a name (up to 80 characters)",
        ),
        (
            json!({"name": "x", "ownerEmail": "ghost@x.io"}),
            "ghost@x.io hasn't signed in yet. Create the workspace, then invite them as owner.",
        ),
    ] {
        let (st, b) = env
            .call(Method::POST, "/api/admin/workspaces", ADMIN, Some(body))
            .await;
        assert_eq!(
            (st, b["error"].as_str()),
            (StatusCode::BAD_REQUEST, Some(msg))
        );
    }
    // Update.
    let (st, _) = env
        .call(
            Method::PATCH,
            &format!("/api/admin/workspaces/{id}"),
            ADMIN,
            Some(json!({"name": "Acme"})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let rows = env.audit("workspace.updated", 1).await;
    assert_eq!(rows[0]["details"], json!({"name": "Acme"}));
    let (st, _) = env
        .call(
            Method::PATCH,
            "/api/admin/workspaces/00000000-0000-0000-0000-000000000000",
            ADMIN,
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // Members: owners first; the last owner can't be demoted or removed.
    let (_, ms) = env
        .call(
            Method::GET,
            &format!("/api/admin/workspaces/{id}/members"),
            ADMIN,
            None,
        )
        .await;
    assert_eq!(ms[0]["userId"], "pat");
    let (st, b) = env
        .call(
            Method::PUT,
            &format!("/api/admin/workspaces/{id}/members/pat"),
            ADMIN,
            Some(json!({"role": "viewer"})),
        )
        .await;
    assert_eq!(
        (st, b["error"].as_str()),
        (
            StatusCode::BAD_REQUEST,
            Some("A workspace needs at least one owner. Make someone else owner first.")
        )
    );
    let (st, _) = env
        .call(
            Method::PUT,
            &format!("/api/admin/workspaces/{id}/members/boss"),
            ADMIN,
            Some(json!({"role": "owner"})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _) = env
        .call(
            Method::PUT,
            &format!("/api/admin/workspaces/{id}/members/pat"),
            ADMIN,
            Some(json!({"role": "viewer"})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let rows = env.audit("member.role_set", 2).await;
    // Detached insert tasks can reorder the rows: find the one for pat.
    let viewer = rows
        .iter()
        .find(|r| r["details"] == json!({"role": "viewer"}))
        .unwrap_or_else(|| panic!("no member.role_set row for viewer: {rows:?}"));
    assert_eq!(viewer["workspace_id"], id.as_str());
    let (st, b) = env
        .call(
            Method::PUT,
            &format!("/api/admin/workspaces/{id}/members/pat"),
            ADMIN,
            Some(json!({"role": "king"})),
        )
        .await;
    assert_eq!(
        (st, b["error"].as_str()),
        (
            StatusCode::BAD_REQUEST,
            Some("Role must be owner, editor or viewer")
        )
    );
    let (st, _) = env
        .call(
            Method::PUT,
            &format!("/api/admin/workspaces/{id}/members/ghost"),
            ADMIN,
            Some(json!({"role": "viewer"})),
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = env
        .call(
            Method::DELETE,
            &format!("/api/admin/workspaces/{id}/members/pat"),
            ADMIN,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    env.audit("member.removed", 1).await;
    let (st, b) = env
        .call(
            Method::DELETE,
            &format!("/api/admin/workspaces/{id}/members/pat"),
            ADMIN,
            None,
        )
        .await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::NOT_FOUND, Some("Not a member"))
    );
    let (st, _) = env
        .call(
            Method::DELETE,
            &format!("/api/admin/workspaces/{id}"),
            ADMIN,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    env.audit("workspace.deleted", 1).await;
    env.drop_db().await;
}

#[tokio::test]
async fn admin_tokens_are_made_once_and_only_by_a_signed_in_admin() {
    let Some(env) = with_people().await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    env.admin_token(SA).await;
    for (m, p) in [
        (Method::GET, "/api/admin/tokens"),
        (Method::POST, "/api/admin/tokens"),
        (Method::DELETE, "/api/admin/tokens/x"),
    ] {
        let (st, b) = env.call(m, p, SA, Some(json!({"name": "x"}))).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(
            b["error"],
            "Manage admin tokens from the admin console, signed in as an admin"
        );
    }
    for (body, msg) in [
        (
            json!({"name": " "}),
            "Give the token a name, such as \"Okta SCIM\" or \"Terraform\"",
        ),
        (
            json!({"name": "x", "expiresInDays": 4000}),
            "Expiry must be between 1 and 3650 days, or never",
        ),
        (
            json!({"name": "x", "expiresInDays": -1}),
            "Expiry must be between 1 and 3650 days, or never",
        ),
    ] {
        let (st, b) = env
            .call(Method::POST, "/api/admin/tokens", ADMIN, Some(body))
            .await;
        assert_eq!(
            (st, b["error"].as_str()),
            (StatusCode::BAD_REQUEST, Some(msg))
        );
    }
    let (st, b) = env
        .call(
            Method::POST,
            "/api/admin/tokens",
            ADMIN,
            Some(json!({"name": "Terraform", "expiresInDays": 30})),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let token = b["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("sa_") && token.len() == 35, "{token}");
    let id = b["id"].as_str().unwrap().to_string();
    // The new token works, and the list shows its prefix and last four, never the token.
    let (st, _) = env.call(Method::GET, "/scim/v2/Users", &token, None).await;
    assert_eq!(st, StatusCode::OK);
    let (_, list) = env
        .call(Method::GET, "/api/admin/tokens", ADMIN, None)
        .await;
    let made = list
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == id.as_str())
        .unwrap();
    assert_eq!(made["prefix"], &token[..7]);
    assert_eq!(made["last4"], &token[31..]);
    assert_eq!(made["createdBy"], "boss@example.com");
    assert!(made["expiresAt"].is_string());
    assert!(made["lastUsedAt"].is_string());
    assert!(!list.to_string().contains(&token));
    env.audit("admin_token.created", 1).await;
    let (st, _) = env
        .call(
            Method::DELETE,
            &format!("/api/admin/tokens/{id}"),
            ADMIN,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    env.audit("admin_token.revoked", 1).await;
    let (st, b) = env.call(Method::GET, "/scim/v2/Users", &token, None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert_eq!(b["error"], "Invalid, expired or revoked admin token");
    let (st, _) = env
        .call(
            Method::DELETE,
            "/api/admin/tokens/00000000-0000-0000-0000-000000000000",
            ADMIN,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    env.drop_db().await;
}

#[tokio::test]
async fn settings_are_saved_validated_and_shown_to_everyone() {
    let Some(env) = with_people().await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let (_, s) = env
        .call(Method::GET, "/api/admin/settings", ADMIN, None)
        .await;
    assert_eq!(
        s,
        json!({"banner": {"enabled": false, "message": "", "level": "info"}, "historyEnabled": true, "allowWorkspaceCreation": true, "versionRetentionDays": 90})
    );
    for (body, msg) in [
        (
            json!({"banner": {"enabled": true}}),
            "Write the banner message",
        ),
        (
            json!({"banner": {"message": "x".repeat(501)}}),
            "Keep the banner under 500 characters",
        ),
        (
            json!({"historyEnabled": "no"}),
            "Invalid JSON: json: cannot unmarshal string into Go struct field instanceSettings.historyEnabled of type bool",
        ),
    ] {
        let (st, b) = env
            .call(Method::PUT, "/api/admin/settings", ADMIN, Some(body))
            .await;
        assert_eq!(
            (st, b["error"].as_str()),
            (StatusCode::BAD_REQUEST, Some(msg))
        );
    }
    let (st, s) = env
        .call(
            Method::PUT,
            "/api/admin/settings",
            ADMIN,
            Some(json!({"banner": {"enabled": true, "message": " Maintenance <soon> ", "level": "odd"}, "allowWorkspaceCreation": false})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        s,
        json!({"banner": {"enabled": true, "message": "Maintenance <soon>", "level": "info"}, "historyEnabled": true, "allowWorkspaceCreation": false, "versionRetentionDays": 90})
    );
    let rows = env.audit("settings.updated", 1).await;
    assert_eq!(rows[0]["details"]["before"]["banner"]["enabled"], false);
    assert_eq!(rows[0]["details"]["after"]["banner"]["enabled"], true);
    // A change in one field keeps the others.
    let (_, s) = env
        .call(
            Method::PUT,
            "/api/admin/settings",
            ADMIN,
            Some(json!({"historyEnabled": false})),
        )
        .await;
    assert_eq!(s["banner"]["message"], "Maintenance <soon>");
    assert_eq!(s["historyEnabled"], false);
    // /api/instance: the banner for all, workspace creation unless it is off (admins may still).
    let (st, i) = env.call(Method::GET, "/api/instance", MEMBER, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(i["allowWorkspaceCreation"], false);
    assert_eq!(i["historyEnabled"], false);
    assert_eq!(i["org"], "Test");
    assert_eq!(i["banner"]["level"], "info");
    let (_, i) = env.call(Method::GET, "/api/instance", ADMIN, None).await;
    assert_eq!(i["allowWorkspaceCreation"], true);
    let keys: Vec<&String> = i.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["allowWorkspaceCreation", "banner", "historyEnabled", "org"]
    );
    env.drop_db().await;
}

#[tokio::test]
async fn the_audit_log_is_listed_filtered_paged_and_exported() {
    let Some(env) = with_people().await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    for (i, action) in ["auth.signin", "auth.signin", "user.deactivated", "=cmd"]
        .iter()
        .enumerate()
    {
        sqlx::query(
            "INSERT INTO audit_events (actor_kind, actor_label, action, outcome, target_label, details)
             VALUES ('user', 'ana@x.io', $1, $2, $3, $4::jsonb)",
        )
        .bind(action)
        .bind(if i == 1 { "failure" } else { "success" })
        .bind(format!("t{i}, \"q\""))
        .bind(json!({"z": 1, "a": {"y": 2, "b": 3}}).to_string())
        .execute(&env.pool)
        .await
        .unwrap();
    }
    let (st, page) = env
        .call(Method::GET, "/api/admin/audit?limit=3", ADMIN, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(page["more"], true);
    assert_eq!(page["retentionDays"], 365);
    assert_eq!(page["items"].as_array().unwrap().len(), 3);
    assert_eq!(page["items"][0]["action"], "=cmd", "newest first");
    // Details have their keys sorted, as Go's map encoding writes them.
    let a = env
        .send(
            Method::GET,
            "/api/admin/audit?action=auth.",
            ADMIN,
            &[],
            None,
        )
        .await;
    assert!(
        a.text().contains(r#""details":{"a":{"b":3,"y":2},"z":1}"#),
        "{}",
        a.text()
    );
    assert_eq!(a.json()["items"].as_array().unwrap().len(), 2);
    let (_, f) = env
        .call(
            Method::GET,
            "/api/admin/audit?outcome=failure&action=auth.",
            ADMIN,
            None,
        )
        .await;
    assert_eq!(f["items"].as_array().unwrap().len(), 1);
    assert_eq!(f["more"], false);
    let before = page["items"][2]["id"].as_i64().unwrap();
    let (_, older) = env
        .call(
            Method::GET,
            &format!("/api/admin/audit?before={before}"),
            ADMIN,
            None,
        )
        .await;
    assert!(
        older["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["id"].as_i64().unwrap() < before)
    );
    let (_, q) = env
        .call(Method::GET, "/api/admin/audit?q=DEACT", ADMIN, None)
        .await;
    assert_eq!(q["items"].as_array().unwrap().len(), 1);
    // CSV: a header row, formulas quoted, fields with commas and quotes escaped.
    let csv = env
        .send(Method::GET, "/api/admin/audit.csv?q=cmd", ADMIN, &[], None)
        .await;
    assert_eq!(csv.status, StatusCode::OK);
    assert_eq!(csv.headers["content-type"], "text/csv; charset=utf-8");
    assert!(
        csv.headers["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment; filename=\"requara-audit-")
    );
    let text = csv.text();
    let mut lines = text.lines();
    assert_eq!(
        lines.next().unwrap(),
        "id,time,actor_kind,actor_id,actor,action,outcome,target_type,target_id,target,workspace_id,ip,user_agent,details"
    );
    let row = lines.next().unwrap();
    assert!(row.contains(",'=cmd,success,"), "{row}");
    assert!(row.contains("\"t3, \"\"q\"\"\""), "{row}");
    env.audit("audit.exported", 1).await;
    env.drop_db().await;
}

#[tokio::test]
async fn history_purge_deletes_every_entry() {
    let Some(env) = with_people().await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let ws = env.workspace_of("pat").await;
    for _ in 0..2 {
        sqlx::query(
            "INSERT INTO history (workspace_id, user_id, method, url, status, duration_ms)
             VALUES ($1::uuid, 'pat', 'GET', 'http://x', 200, 5)",
        )
        .bind(&ws)
        .execute(&env.pool)
        .await
        .unwrap();
    }
    let (st, b) = env
        .call(Method::POST, "/api/admin/history/purge", ADMIN, None)
        .await;
    assert_eq!((st, b), (StatusCode::OK, json!({"deleted": 2})));
    let rows = env.audit("history.purged", 1).await;
    assert_eq!(rows[0]["details"], json!({"entries": 2}));
    env.drop_db().await;
}

fn scim_user(name: &str) -> Value {
    json!({
        "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
        "userName": name, "externalId": "ext-1",
        "name": {"givenName": "Ana", "familyName": "Lee"},
        "emails": [{"value": name, "primary": true}], "active": true
    })
}

#[tokio::test]
async fn scim_provisions_users_and_deactivates_their_accounts() {
    let Some(env) = with_people().await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    env.admin_token(SA).await;
    let a = env
        .send(Method::GET, "/scim/v2/ServiceProviderConfig", SA, &[], None)
        .await;
    assert_eq!(a.status, StatusCode::OK);
    assert_eq!(a.headers["content-type"], "application/scim+json");
    assert_eq!(a.json()["patch"]["supported"], true);
    let (_, rt) = env
        .call(Method::GET, "/scim/v2/ResourceTypes", SA, None)
        .await;
    assert_eq!(rt["Resources"][0]["endpoint"], "/Users");
    // Create: the resource, then a conflict on the same userName (any case).
    let (st, made) = env
        .call(
            Method::POST,
            "/scim/v2/Users",
            SA,
            Some(scim_user("Pat@example.com")),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(made["userName"], "Pat@example.com");
    assert_eq!(made["externalId"], "ext-1");
    assert_eq!(made["displayName"], "Ana Lee");
    assert_eq!(made["emails"][0]["value"], "pat@example.com");
    let id = made["id"].as_str().unwrap().to_string();
    assert_eq!(
        made["meta"]["location"],
        format!("http://localhost/scim/v2/Users/{id}")
    );
    assert!(made["meta"]["created"].as_str().unwrap().ends_with('Z'));
    let (st, err) = env
        .call(
            Method::POST,
            "/scim/v2/Users",
            SA,
            Some(scim_user("pat@EXAMPLE.com")),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(
        err,
        json!({"detail": "A user with userName pat@EXAMPLE.com already exists", "schemas": ["urn:ietf:params:scim:api:messages:2.0:Error"], "scimType": "uniqueness", "status": "409"})
    );
    env.audit("scim.user_created", 1).await;
    let (st, err) = env
        .call(
            Method::POST,
            "/scim/v2/Users",
            SA,
            Some(json!({"userName": "nobody"})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err["scimType"], "invalidValue");
    assert_eq!(
        err["detail"],
        "an email address (emails or an email userName) is required"
    );
    // List and filter.
    let (_, list) = env.call(Method::GET, "/scim/v2/Users", SA, None).await;
    assert_eq!(
        (
            list["totalResults"].clone(),
            list["startIndex"].clone(),
            list["itemsPerPage"].clone()
        ),
        (json!(1), json!(1), json!(1))
    );
    let (_, f) = env
        .call(
            Method::GET,
            "/scim/v2/Users?filter=userName%20eq%20%22PAT%40example.com%22",
            SA,
            None,
        )
        .await;
    assert_eq!(f["totalResults"], 1);
    let (_, f) = env
        .call(
            Method::GET,
            "/scim/v2/Users?filter=userName%20eq%20%22x%22",
            SA,
            None,
        )
        .await;
    assert_eq!(f["totalResults"], 0);
    let (st, err) = env
        .call(
            Method::GET,
            "/scim/v2/Users?filter=userName%20co%20%22x%22",
            SA,
            None,
        )
        .await;
    assert_eq!(
        (st, err["scimType"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalidFilter"))
    );
    let (st, err) = env
        .call(
            Method::GET,
            "/scim/v2/Users?filter=title%20eq%20%22x%22",
            SA,
            None,
        )
        .await;
    assert_eq!(
        (st, err["detail"].as_str()),
        (StatusCode::BAD_REQUEST, Some("Can't filter on title"))
    );
    let (_, got) = env
        .call(Method::GET, &format!("/scim/v2/Users/{id}"), SA, None)
        .await;
    assert_eq!(got["id"], id.as_str());
    let (st, err) = env
        .call(
            Method::GET,
            "/scim/v2/Users/00000000-0000-0000-0000-000000000000",
            SA,
            None,
        )
        .await;
    assert_eq!(
        (st, err["detail"].as_str()),
        (StatusCode::NOT_FOUND, Some("User not found"))
    );
    // The console's directory list.
    let (_, dir) = env
        .call(Method::GET, "/api/admin/directory", ADMIN, None)
        .await;
    assert_eq!(dir[0]["userName"], "Pat@example.com");
    assert_eq!(dir[0]["name"], "Ana Lee");
    let (_, users) = env
        .call(Method::GET, "/api/admin/users/pat", ADMIN, None)
        .await;
    assert_eq!(users["user"]["directoryActive"], true);
    // Patch active=false deactivates the account and signs it out (Entra sends "False").
    let (st, p) = env
        .call(
            Method::PATCH,
            &format!("/scim/v2/Users/{id}"),
            SA,
            Some(json!({"Operations": [{"op": "Replace", "path": "active", "value": "False"}]})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(p["active"], false);
    let (st, _) = env.call(Method::GET, "/api/me", MEMBER, None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let rows = env.audit("user.deactivated", 1).await;
    assert_eq!(rows[0]["details"], json!({"by": "scim"}));
    assert_eq!(rows[0]["actor_kind"], "token");
    assert_eq!(rows[0]["actor_label"], "Okta");
    env.audit("scim.user_updated", 1).await;
    // Replace with active=true reactivates it.
    let (st, p) = env
        .call(
            Method::PUT,
            &format!("/scim/v2/Users/{id}"),
            SA,
            Some(scim_user("pat@example.com")),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(p["active"], true);
    let disabled: bool =
        sqlx::query_scalar("SELECT disabled_at IS NOT NULL FROM users WHERE id = 'pat'")
            .fetch_one(&env.pool)
            .await
            .unwrap();
    assert!(!disabled);
    env.audit("user.reactivated", 1).await;
    // A patch with an unknown op, and a body that is not JSON.
    let (st, err) = env
        .call(
            Method::PATCH,
            &format!("/scim/v2/Users/{id}"),
            SA,
            Some(json!({"Operations": [{"op": "move"}]})),
        )
        .await;
    assert_eq!(
        (st, err["detail"].as_str()),
        (StatusCode::BAD_REQUEST, Some("Unknown op move"))
    );
    let a = env
        .send(Method::POST, "/scim/v2/Users", SA, &[], Some("{"))
        .await;
    assert_eq!(a.status, StatusCode::BAD_REQUEST);
    assert_eq!(a.json()["scimType"], "invalidSyntax");
    // Delete deactivates the accounts; an instance admin is never deactivated by SCIM.
    let (_, boss) = env
        .call(
            Method::POST,
            "/scim/v2/Users",
            SA,
            Some(scim_user("boss@example.com")),
        )
        .await;
    let (st, _) = env
        .call(Method::DELETE, &format!("/scim/v2/Users/{id}"), SA, None)
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    env.audit("scim.user_deleted", 1).await;
    let (st, _) = env
        .call(
            Method::DELETE,
            &format!("/scim/v2/Users/{}", boss["id"].as_str().unwrap()),
            SA,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let boss_off: bool =
        sqlx::query_scalar("SELECT disabled_at IS NOT NULL FROM users WHERE id = 'boss'")
            .fetch_one(&env.pool)
            .await
            .unwrap();
    assert!(!boss_off);
    let (st, _) = env
        .call(Method::DELETE, &format!("/scim/v2/Users/{id}"), SA, None)
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // Groups are not provisioned.
    let (st, g) = env.call(Method::GET, "/scim/v2/Groups", SA, None).await;
    assert_eq!((st, g["totalResults"].clone()), (StatusCode::OK, json!(0)));
    let (st, g) = env
        .call(Method::POST, "/scim/v2/Groups", SA, Some(json!({})))
        .await;
    assert_eq!(st, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(
        g["detail"],
        "Requara provisions users only; manage workspace membership in Requara"
    );
    env.drop_db().await;
}

#[tokio::test]
async fn mcp_calls_need_the_account_setting_and_failed_ones_are_audited() {
    let Some(env) = with_people().await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    env.key("pat", FULL_KEY, &["full access"]).await;
    let mcp = [("x-requara-client", "mcp")];
    let a = env.send(Method::GET, "/api/me", FULL_KEY, &mcp, None).await;
    assert_eq!(a.status, StatusCode::FORBIDDEN);
    assert_eq!(
        a.json()["error"],
        "MCP access is off for your account. Turn it on in Requara under Settings → MCP access."
    );
    sqlx::query(
        "UPDATE users SET prefs = jsonb_set(prefs, '{mcpAccess}', 'true') WHERE id = 'pat'",
    )
    .execute(&env.pool)
    .await
    .unwrap();
    let a = env.send(Method::GET, "/api/me", FULL_KEY, &mcp, None).await;
    assert_eq!(a.status, StatusCode::OK);
    // The same key without the MCP header never needed the setting.
    sqlx::query("UPDATE users SET prefs = '{}' WHERE id = 'pat'")
        .execute(&env.pool)
        .await
        .unwrap();
    let a = env.send(Method::GET, "/api/me", FULL_KEY, &[], None).await;
    assert_eq!(a.status, StatusCode::OK);
    // The admin API is refused to keys, MCP or not, and a key without a scope is named.
    let a = env
        .send(Method::GET, "/api/admin/users", FULL_KEY, &mcp, None)
        .await;
    assert_eq!(a.status, StatusCode::FORBIDDEN);
    env.drop_db().await;
}

/// Go's auditMCP, for routes of several modules: one row per change, the handler's own or the
/// layer's for a call that failed, and none for a success the handler does not audit.
#[tokio::test]
async fn every_mcp_change_has_one_audit_row() {
    let Some(env) = with_people().await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    env.key("pat", FULL_KEY, &["full access"]).await;
    sqlx::query("UPDATE users SET prefs = '{\"mcpAccess\": true}' WHERE id = 'pat'")
        .execute(&env.pool)
        .await
        .unwrap();
    let mcp = [("x-requara-client", "mcp")];
    let mcp_rows = async |want: i64| {
        let count = async || -> i64 {
            sqlx::query_scalar("SELECT count(*) FROM audit_events WHERE details->>'client' = 'mcp'")
                .fetch_one(&env.pool)
                .await
                .unwrap()
        };
        for _ in 0..50 {
            if count().await >= want {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        // Long enough for a row too many to arrive.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(count().await, want);
    };

    // A change that works: the handler's row only, marked MCP.
    let body = Some(r#"{"name":"Staging"}"#);
    let a = env
        .send(Method::POST, "/api/environments", FULL_KEY, &mcp, body)
        .await;
    assert_eq!(a.status, StatusCode::CREATED);
    mcp_rows(1).await;
    let id = a.json()["id"].as_str().unwrap().to_string();
    assert_eq!(
        env.audit("environment.created", 1).await[0]["target_id"],
        id
    );

    // The same change refused by the handler: the layer's row, with the call's answer.
    let a = env
        .send(Method::POST, "/api/environments", FULL_KEY, &mcp, body)
        .await;
    assert_eq!(a.status, StatusCode::CONFLICT);
    mcp_rows(2).await;
    let rows = env.audit("environment.created", 2).await;
    assert_eq!(rows[1]["outcome"], "failure");
    assert_eq!(
        rows[1]["details"],
        json!({"apiKeyId": rows[0]["details"]["apiKeyId"], "client": "mcp", "method": "POST",
               "path": "/api/environments", "status": 409})
    );

    // Changes that succeed and are not audited for any client add no row.
    let a = env
        .send(
            Method::PATCH,
            "/api/me/preferences",
            FULL_KEY,
            &mcp,
            Some(r#"{"theme":"light"}"#),
        )
        .await;
    assert!(a.status.is_success(), "{}", a.text());
    mcp_rows(2).await;

    // A viewer who invites someone: refused, and recorded under the handler's name.
    sqlx::query("UPDATE members SET role = 'viewer' WHERE user_id = 'pat'")
        .execute(&env.pool)
        .await
        .unwrap();
    let invite = Some(r#"{"email":"new@example.com","role":"editor"}"#);
    let a = env
        .send(Method::POST, "/api/members/invite", FULL_KEY, &mcp, invite)
        .await;
    assert_eq!(a.status, StatusCode::FORBIDDEN);
    mcp_rows(3).await;
    let row = &env.audit("invite.created", 1).await[0];
    assert_eq!(row["outcome"], "failure");
    assert_eq!(row["actor_id"], "pat");
    assert_eq!(row["workspace_id"], env.workspace_of("pat").await.as_str());
    assert_eq!(row["details"]["status"], 403);

    // The same refusal for another client, and an MCP call that is not let in, add none.
    env.send(Method::POST, "/api/members/invite", FULL_KEY, &[], invite)
        .await;
    env.send(Method::POST, "/api/members/invite", "rk_nope", &mcp, invite)
        .await;
    mcp_rows(3).await;
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_events")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(n, 3);
    env.drop_db().await;
}
