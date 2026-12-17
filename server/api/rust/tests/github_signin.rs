//! GitHub sign-in end to end through the router (internal/api/signin.go, signin_test.go): /auth/login
//! sends the browser to GitHub, /auth/callback trades the code at a fake GitHub, makes the account and
//! a session, and the session cookie works on /api/me. The refusals are Go's TestCallbackRefusals.
//! Needs REQUARA_TEST_DATABASE_URL (a role that may CREATE DATABASE); without it the tests print a skip.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode, Uri, header},
    response::IntoResponse,
};
use requara_server::{
    app, auth::manager::Manager, config_providers::AuthProvider, db, routes::AppState,
};
use sqlx::{Connection, PgConnection, PgPool};
use tower::ServiceExt;

const FRONTEND: &str = "http://app.test";

async fn fake_github() -> String {
    let app = Router::new().fallback(|uri: Uri| async move {
        let json = [(header::CONTENT_TYPE, "application/json")];
        let body = match uri.path() {
            "/login/oauth/access_token" => r#"{"access_token":"gho_test","token_type":"bearer"}"#,
            "/api/v3/user" => r#"{"id":4242,"login":"octo","name":"Octo Cat"}"#,
            "/api/v3/user/emails" => {
                r#"[{"email":"octo@example.com","primary":true,"verified":true}]"#
            }
            "/api/v3/user/orgs" | "/api/v3/user/teams" => "[]",
            _ => return StatusCode::NOT_FOUND.into_response(),
        };
        (json, body).into_response()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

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
    let gh = fake_github().await;
    let provider = AuthProvider {
        id: "github".into(),
        kind: "github".into(),
        name: "GitHub".into(),
        client_id: "cid".into(),
        client_secret: "secret".into(),
        github_url: gh.clone(),
        github_api: format!("{gh}/api/v3"),
        scopes: ["read:user", "user:email", "read:org"]
            .map(String::from)
            .to_vec(),
        ..Default::default()
    };
    let state = Arc::new(AppState {
        pool: pool.clone(),
        frontend_url: FRONTEND.into(),
        org_name: "Test".into(),
        publisher_groups: vec![],
        admin_groups: vec![],
        admins: vec![],
        allowed_domains: vec!["example.com".to_string()],
        admin: Default::default(),
        services: Default::default(),
        public_url: String::new(),
        hub: requara_server::events::Hub::new(),
        bao: None,
        signin: Manager::new(
            vec![provider],
            FRONTEND,
            vec![7; 32],
            reqwest::Client::new(),
        ),
    });
    Some(Env {
        pool,
        router: app::router_with_state(None, Some(state)),
        db_name,
    })
}

struct Answer {
    status: StatusCode,
    location: String,
    cookies: Vec<String>,
    body: String,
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

    async fn get(&self, path: &str, cookie: Option<&str>) -> Answer {
        let mut req = Request::builder().uri(path);
        if let Some(c) = cookie {
            req = req.header("cookie", c);
        }
        let mut req = req.body(Body::empty()).unwrap();
        req.extensions_mut()
            .insert(ConnectInfo("10.0.0.9:5555".parse::<SocketAddr>().unwrap()));
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let location = res
            .headers()
            .get(header::LOCATION)
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default();
        let cookies = res
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        Answer {
            status,
            location,
            cookies,
            body: String::from_utf8_lossy(&bytes).into_owned(),
        }
    }

    async fn count(&self, sql: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

fn cookie_value(a: &Answer, name: &str) -> Option<String> {
    a.cookies
        .iter()
        .find_map(|c| c.strip_prefix(&format!("{name}=")))
        .map(|rest| rest.split(';').next().unwrap().to_string())
}

fn query_of(location: &str, key: &str) -> String {
    url::Url::parse(location)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

/// The error a failed sign-in sends back to the sign-in page.
fn sign_in_error(a: &Answer) -> String {
    assert_eq!(a.status, StatusCode::FOUND, "{}", a.body);
    assert!(
        a.location.starts_with(&format!("{FRONTEND}/signin?error=")),
        "{}",
        a.location
    );
    query_of(&a.location, "error")
}

async fn begin(env: &Env) -> (String, String) {
    let a = env.get("/auth/login?provider=github", None).await;
    assert_eq!(a.status, StatusCode::FOUND);
    assert!(
        a.location.contains("/login/oauth/authorize?"),
        "{}",
        a.location
    );
    // what a real GitHub would refuse if it were wrong
    assert_eq!(query_of(&a.location, "client_id"), "cid");
    assert_eq!(
        query_of(&a.location, "redirect_uri"),
        format!("{FRONTEND}/auth/callback")
    );
    assert_eq!(
        query_of(&a.location, "scope"),
        "read:user user:email read:org"
    );
    assert_eq!(query_of(&a.location, "code_challenge_method"), "S256");
    let login = cookie_value(&a, "requara_login").expect("a login-state cookie");
    (
        format!("requara_login={login}"),
        query_of(&a.location, "state"),
    )
}

#[tokio::test]
async fn a_github_sign_in_makes_the_account_and_a_working_session() {
    let Some(env) = setup("gh_signin").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let (cookie, state) = begin(&env).await;
    let a = env
        .get(
            &format!("/auth/callback?code=the-code&state={state}"),
            Some(&cookie),
        )
        .await;
    assert_eq!(a.status, StatusCode::FOUND, "{}", a.body);
    assert!(a.location.starts_with(FRONTEND), "{}", a.location);
    assert!(!a.location.contains("error="), "{}", a.location);
    let session = cookie_value(&a, "requara_session").expect("a session cookie");
    assert!(
        a.cookies
            .iter()
            .any(|c| c.starts_with("requara_login=") && c.contains("Max-Age=0")),
        "the login-state cookie is cleared"
    );
    assert_eq!(env.count("SELECT count(*) FROM sessions").await, 1);
    let (email, verified, provider): (String, bool, String) =
        sqlx::query_as("SELECT email, email_verified, provider FROM users")
            .fetch_one(&env.pool)
            .await
            .unwrap();
    assert_eq!((email.as_str(), verified), ("octo@example.com", true));
    assert_eq!(provider, "github");
    // the cookie works on a call that needs no workspace
    let me = env
        .get("/api/me", Some(&format!("requara_session={session}")))
        .await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.body);
    let me: serde_json::Value = serde_json::from_str(&me.body).unwrap();
    assert_eq!(me["email"], "octo@example.com");
    assert_eq!(me["username"], "octo");
    assert_eq!(me["identityProvider"], "GitHub");
    // the sign-in is audited
    for _ in 0..50 {
        if env.count("SELECT count(*) FROM audit_events WHERE action = 'auth.signin' AND outcome = 'success'").await == 1 {
            env.drop_db().await;
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("no auth.signin success row");
}

#[tokio::test]
async fn callback_refusals_are_gos() {
    let Some(env) = setup("gh_refusals").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    // No sign-in was started in this browser.
    let a = env.get("/auth/callback?code=c&state=s", None).await;
    assert_eq!(sign_in_error(&a), "sign-in expired, please try again");
    // A forged login-state cookie.
    let a = env
        .get(
            "/auth/callback?code=c&state=s",
            Some("requara_login=Zm9yZ2Vk.Zm9yZ2Vk"),
        )
        .await;
    assert_eq!(sign_in_error(&a), "bad state signature");
    // Another sign-in's state.
    let (cookie, state) = begin(&env).await;
    let a = env
        .get(
            &format!("/auth/callback?code=c&state=not-{state}"),
            Some(&cookie),
        )
        .await;
    assert_eq!(sign_in_error(&a), "state mismatch");
    // The person said no at the provider.
    let q = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("state", &state)
        .append_pair("error", "access_denied")
        .append_pair("error_description", "The user denied access")
        .finish();
    let a = env.get(&format!("/auth/callback?{q}"), Some(&cookie)).await;
    assert_eq!(
        sign_in_error(&a),
        "GitHub: access_denied The user denied access"
    );
    assert!(
        a.cookies
            .iter()
            .any(|c| c.starts_with("requara_login=") && c.contains("Max-Age=0"))
    );
    for _ in 0..50 {
        if env.count("SELECT count(*) FROM audit_events WHERE action = 'auth.signin' AND outcome = 'failure' AND actor_kind = 'anonymous'").await == 4 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(
        env.count("SELECT count(*) FROM audit_events WHERE action = 'auth.signin' AND outcome = 'failure' AND actor_kind = 'anonymous'").await,
        4
    );
    assert_eq!(
        env.count("SELECT count(*) FROM users").await
            + env.count("SELECT count(*) FROM sessions").await,
        0
    );
    env.drop_db().await;
}
