//! The SAML routes (src/routes/saml.rs) through the router, against a real Postgres and the Go
//! sidecar (built from cmd/spec-tools; needs the Go toolchain). The provider is the sidecar's
//! test identity provider, set up by certificate and SSO URL. The refusals are those of Go's
//! FinishSAML. A signed response is only valid at the fixture's own time (see
//! cmd/spec-tools/saml_accept_test.go), so accepting one is checked live against Keycloak by
//! dev/scripts/e2e_rust_saml.py, not here.
//!
//! Needs REQUARA_TEST_DATABASE_URL (a role that may CREATE DATABASE); without it the tests print
//! a skip and pass.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode, header},
};
use requara_server::{
    app, auth::manager::Manager, config_providers::AuthProvider, db, routes::AppState,
};
use sqlx::{Connection, PgConnection, PgPool};
use tower::ServiceExt;

const FRONTEND: &str = "https://requara.test";

fn api_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn saml_dir() -> PathBuf {
    api_dir().join("cmd/spec-tools/testdata/saml")
}

/// Builds the sidecar once and points the server at it.
fn sidecar() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let bin = std::env::temp_dir().join(format!("spec-tools-saml-{}", std::process::id()));
        let status = Command::new("go")
            .args(["build", "-o"])
            .arg(&bin)
            .arg("./cmd/spec-tools")
            .current_dir(api_dir())
            .status()
            .expect("go build");
        assert!(status.success(), "building cmd/spec-tools failed");
        // Set once, before any request runs.
        unsafe { std::env::set_var("REQUARA_SPEC_TOOLS", &bin) };
    });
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

fn list(s: &str) -> Vec<String> {
    s.split([',', ' '])
        .filter(|x| !x.is_empty())
        .map(String::from)
        .collect()
}

async fn setup(name: &str) -> Option<Env> {
    let base = std::env::var("REQUARA_TEST_DATABASE_URL").ok()?;
    sidecar();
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
    let cert = std::fs::read_to_string(saml_dir().join("idp-cert.pem")).unwrap();
    let corp = AuthProvider {
        id: "corp".into(),
        kind: "saml".into(),
        name: "Corp SSO".into(),
        trust_email: true,
        saml_sso_url: "https://idp.example/sso".into(),
        saml_idp_entity_id: "https://idp.example".into(),
        saml_idp_cert: cert,
        saml_email_attrs: list("email,mail"),
        saml_name_attrs: list("displayName,name"),
        saml_groups_attrs: list("groups"),
        ..Default::default()
    };
    let other = AuthProvider {
        id: "okta".into(),
        kind: "saml".into(),
        name: "Okta".into(),
        ..corp.clone()
    };
    let state = Arc::new(AppState {
        pool: pool.clone(),
        frontend_url: FRONTEND.into(),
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
            vec![corp, other],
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
    content_type: String,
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

    async fn call(&self, method: &str, path: &str, form: Option<&str>) -> Answer {
        let mut req = Request::builder().method(method).uri(path);
        if form.is_some() {
            req = req.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        }
        let mut req = req
            .body(Body::from(form.unwrap_or("").to_string()))
            .unwrap();
        req.extensions_mut()
            .insert(ConnectInfo("10.0.0.9:5555".parse::<SocketAddr>().unwrap()));
        let res = self.router.clone().oneshot(req).await.unwrap();
        let get = |h| {
            res.headers()
                .get(h)
                .map(|v| v.to_str().unwrap().to_string())
                .unwrap_or_default()
        };
        let (status, location, content_type) = (
            res.status(),
            get(header::LOCATION),
            get(header::CONTENT_TYPE),
        );
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        Answer {
            status,
            location,
            content_type,
            body: String::from_utf8_lossy(&bytes).into_owned(),
        }
    }
}

fn query_of(location: &str, key: &str) -> String {
    url::Url::parse(location)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

fn sign_in_error(a: &Answer) -> String {
    assert_eq!(a.status, StatusCode::FOUND, "{}", a.body);
    assert!(
        a.location.starts_with(&format!("{FRONTEND}/signin?error=")),
        "{}",
        a.location
    );
    query_of(&a.location, "error")
}

fn form(relay: &str) -> String {
    let fixture = std::fs::read_to_string(saml_dir().join("response-signed.form")).unwrap();
    let response = url::form_urlencoded::parse(fixture.trim().as_bytes())
        .find(|(k, _)| k == "SAMLResponse")
        .map(|(_, v)| v.into_owned())
        .unwrap();
    url::form_urlencoded::Serializer::new(String::new())
        .append_pair("SAMLResponse", &response)
        .append_pair("RelayState", relay)
        .finish()
}

#[tokio::test]
async fn login_goes_to_the_identity_provider_and_keeps_the_state() {
    let Some(env) = setup("saml_login").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let a = env
        .call("GET", "/auth/login?provider=corp&redirect=/apis", None)
        .await;
    assert_eq!(a.status, StatusCode::FOUND, "{}", a.body);
    assert!(
        a.location.starts_with("https://idp.example/sso?"),
        "{}",
        a.location
    );
    assert!(!query_of(&a.location, "SAMLRequest").is_empty());
    let relay = query_of(&a.location, "RelayState");
    assert!(!relay.is_empty());
    let stored: String = sqlx::query_scalar("SELECT state::text FROM auth_states WHERE id = $1")
        .bind(&relay)
        .fetch_one(&env.pool)
        .await
        .unwrap();
    let st: serde_json::Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(st["p"], "corp");
    assert_eq!(st["r"], "/apis");
    assert!(
        st["sr"].as_str().unwrap().starts_with("id-"),
        "the AuthnRequest ID is kept: {st}"
    );
    env.drop_db().await;
}

#[tokio::test]
async fn metadata_names_the_acs_and_an_unknown_provider_is_404() {
    let Some(env) = setup("saml_metadata").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let a = env.call("GET", "/auth/saml/corp/metadata", None).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    assert_eq!(a.content_type, "application/samlmetadata+xml");
    assert!(a.body.starts_with("<?xml"), "{}", a.body);
    assert!(
        a.body.contains(&format!("{FRONTEND}/auth/saml/corp/acs")),
        "{}",
        a.body
    );
    let a = env.call("GET", "/auth/saml/nope/metadata", None).await;
    assert_eq!(a.status, StatusCode::NOT_FOUND);
    assert_eq!(a.body, "{\"error\":\"no such SAML provider\"}\n");
    env.drop_db().await;
}

#[tokio::test]
async fn acs_refusals_are_gos() {
    let Some(env) = setup("saml_acs").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let a = env
        .call("POST", "/auth/saml/nope/acs", Some(&form("x")))
        .await;
    assert_eq!(
        sign_in_error(&a),
        "that sign-in option is no longer available"
    );
    let a = env
        .call("POST", "/auth/saml/corp/acs", Some("SAMLResponse=x"))
        .await;
    assert_eq!(
        sign_in_error(&a),
        "start signing in from Requara: sign-ins started at Corp SSO aren't accepted"
    );
    let a = env
        .call("POST", "/auth/saml/corp/acs", Some(&form("never-stored")))
        .await;
    assert_eq!(sign_in_error(&a), "sign-in expired, please try again");
    // a sign-in started for another provider
    let login = env.call("GET", "/auth/login?provider=okta", None).await;
    let relay = query_of(&login.location, "RelayState");
    let a = env
        .call("POST", "/auth/saml/corp/acs", Some(&form(&relay)))
        .await;
    assert_eq!(sign_in_error(&a), "state mismatch");
    // the state was used up by that try
    let a = env
        .call("POST", "/auth/saml/okta/acs", Some(&form(&relay)))
        .await;
    assert_eq!(sign_in_error(&a), "sign-in expired, please try again");
    // a real sign-in, answered with a response that is not valid now
    let login = env.call("GET", "/auth/login?provider=corp", None).await;
    let relay = query_of(&login.location, "RelayState");
    let a = env
        .call("POST", "/auth/saml/corp/acs", Some(&form(&relay)))
        .await;
    let msg = sign_in_error(&a);
    assert!(
        msg.starts_with("Corp SSO sign-in response rejected: "),
        "{msg}"
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM auth_states")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "each response is accepted once");
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(users, 0);
    env.drop_db().await;
}
