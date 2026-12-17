//! OAuth 2.0 for a request's Auth tab (src/routes/oauth2.rs, Go's internal/api/oauth2.go):
//! the authorize URL and the code exchange, with the collection's and the environment's
//! variables filled in on the server, against a real Postgres, a fake OpenBao and a token
//! endpoint on localhost. Needs REQUARA_TEST_DATABASE_URL.

mod support;

use std::sync::{Arc, Mutex};

use axum::{Router, body::Bytes, http::HeaderMap, response::IntoResponse};
use requara_server::runner::{pipeline::Runner, spec::Auth};
use serde_json::{Value, json};
use support::{Env, setup};

const MCP: (&str, &str) = ("x-requara-client", "mcp");
const STATE: &str = "state-0123456789abcdef";
const VERIFIER: &str = "verifier-0123456789abcdefghijklmnopqrstuvwxyz0123";

/// What the token endpoint got: the Authorization header and the form.
#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Vec<(String, String)>>>);

/// A token endpoint: the code "good" gets tokens, any other code invalid_grant.
async fn token_endpoint() -> (String, Seen) {
    let seen = Seen::default();
    let log = seen.clone();
    let app = Router::new().fallback(move |h: HeaderMap, body: Bytes| async move {
        let form = String::from_utf8_lossy(&body).into_owned();
        let auth = h
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        log.0.lock().unwrap().push((auth, form.clone()));
        let json = [("content-type", "application/json")];
        if form.contains("code=good") {
            let tok = r#"{"access_token":"at-1","refresh_token":"rt-1","token_type":"Bearer","expires_in":0}"#;
            (json, tok).into_response()
        } else {
            let err = r#"{"error":"invalid_grant","error_description":"bad code"}"#;
            (axum::http::StatusCode::BAD_REQUEST, json, err).into_response()
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/token"), seen)
}

async fn post(
    e: &Env,
    token: &str,
    path: &str,
    body: Value,
    headers: &[(&str, &str)],
) -> (u16, String) {
    let (st, raw) = e.raw(token, "POST", path, Some(body), headers).await;
    (st.as_u16(), raw)
}

/// The environment Staging with the client's id and secret, the secret sealed.
async fn environment(e: &Env, token: &str) -> String {
    let (st, raw) = post(
        e,
        token,
        "/api/environments",
        json!({"name": "Staging"}),
        &[],
    )
    .await;
    assert_eq!(st, 201, "{raw}");
    let id = serde_json::from_str::<Value>(&raw).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let vars = json!([
        {"key": "client_id", "value": "app-1", "enabled": true},
        {"key": "client_secret", "value": "shh-secret-value", "kind": "secret", "enabled": true},
    ]);
    let (st, v) = e
        .call(
            token,
            "PUT",
            &format!("/api/environments/{id}/variables"),
            Some(vars),
        )
        .await;
    assert_eq!(st.as_u16(), 200, "{v}");
    id
}

fn auth(token_url: &str) -> Value {
    json!({"type": "oauth2", "grantType": "authorization_code",
        "authUrl": "https://id.example.com/authorize?{{tenant}}=1", "tokenUrl": token_url,
        "clientId": "{{client_id}}", "clientSecret": "{{client_secret}}", "scope": "read write"})
}

#[tokio::test]
async fn the_authorize_url_is_filled_in_on_the_server() {
    let Some(e) = setup("oauth2_authorize").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let env = environment(&e, &owner).await;
    let (st, raw) = post(&e, &owner, "/api/collections", json!({"name": "C"}), &[]).await;
    assert_eq!(st, 201, "{raw}");
    let coll = serde_json::from_str::<Value>(&raw).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let settings = json!({"variables": [{"key": "tenant", "value": "acme", "enabled": true}],
        "auth": {"type": "inherit"}});
    let (st, v) = e
        .call(
            &owner,
            "PUT",
            &format!("/api/collections/{coll}/settings"),
            Some(settings),
        )
        .await;
    assert_eq!(st.as_u16(), 200, "{v}");

    let body = |state: &str, verifier: &str, redirect: &str| {
        json!({"auth": auth(""), "environmentId": env, "collectionId": coll,
            "redirectUri": redirect, "state": state, "codeVerifier": verifier})
    };
    let cb = "http://localhost:5173/oauth2/callback";
    let (st, raw) = post(
        &e,
        &owner,
        "/api/oauth2/authorize",
        body(STATE, VERIFIER, cb),
        &[],
    )
    .await;
    assert_eq!(st, 200, "{raw}");
    // Go's url.Values.Encode sorts the pairs; its encoder writes & as &.
    assert_eq!(
        raw,
        "{\"url\":\"https://id.example.com/authorize?acme=1\\u0026client_id=app-1\\u0026code_challenge=P86swXNbO7GG6yhfRqYnOwFhjbBS8imhr537DoLT6KQ\\u0026code_challenge_method=S256\\u0026redirect_uri=http%3A%2F%2Flocalhost%3A5173%2Foauth2%2Fcallback\\u0026response_type=code\\u0026scope=read+write\\u0026state=state-0123456789abcdef\"}\n"
    );
    assert!(!raw.contains("shh-secret-value"));

    // Go's checks, in Go's order.
    let refusals = [
        (
            body("short", VERIFIER, cb),
            "state must be at least 16 characters and codeVerifier 43 to 128",
        ),
        (
            body(STATE, "short", cb),
            "state must be at least 16 characters and codeVerifier 43 to 128",
        ),
        (
            body(STATE, &"v".repeat(129), cb),
            "state must be at least 16 characters and codeVerifier 43 to 128",
        ),
        (
            body(STATE, VERIFIER, "ftp://x/cb"),
            "redirectUri must be an http or https URL",
        ),
        (
            body(STATE, VERIFIER, "http:///cb"),
            "redirectUri must be an http or https URL",
        ),
        (
            body(STATE, VERIFIER, "/oauth2/callback"),
            "redirectUri must be an http or https URL",
        ),
    ];
    for (b, msg) in refusals {
        let (st, v) = e
            .call(&owner, "POST", "/api/oauth2/authorize", Some(b))
            .await;
        assert_eq!((st.as_u16(), v["error"].as_str().unwrap()), (400, msg));
    }
    let mut no_url = body(STATE, VERIFIER, cb);
    no_url["auth"]["authUrl"] = json!("");
    let (st, v) = e
        .call(&owner, "POST", "/api/oauth2/authorize", Some(no_url))
        .await;
    assert_eq!(st.as_u16(), 400);
    assert_eq!(
        v["error"],
        "OAuth 2.0: set the authorization URL, for example https://auth.example.com/authorize"
    );
    let mut no_client = body(STATE, VERIFIER, cb);
    no_client["environmentId"] = json!("");
    no_client["auth"]["clientId"] = json!("");
    let (st, v) = e
        .call(&owner, "POST", "/api/oauth2/authorize", Some(no_client))
        .await;
    assert_eq!(
        (st.as_u16(), v["error"].as_str().unwrap()),
        (400, "OAuth 2.0: set the client ID")
    );
    // Nothing is stored, so nothing is audited.
    e.audits("action LIKE 'oauth2.%'", &[], 0).await;
    e.done().await;
}

#[tokio::test]
async fn the_code_is_traded_with_the_secret_the_browser_never_sees() {
    let Some(e) = setup("oauth2_token").await else {
        return;
    };
    let (ws, owner) = e.one_workspace().await;
    let env = environment(&e, &owner).await;
    let (url, seen) = token_endpoint().await;
    let body = |code: &str| {
        json!({"auth": auth(&url), "environmentId": env,
            "redirectUri": "http://localhost:5173/oauth2/callback", "codeVerifier": VERIFIER, "code": code})
    };
    let (st, raw) = post(&e, &owner, "/api/oauth2/token", body("good"), &[]).await;
    assert_eq!(st, 200, "{raw}");
    assert_eq!(
        raw,
        "{\"accessToken\":\"at-1\",\"refreshToken\":\"rt-1\",\"tokenType\":\"Bearer\"}\n"
    );
    let (basic, form) = seen.0.lock().unwrap().last().unwrap().clone();
    // The client secret went to the token endpoint (Basic auth), filled in on the server.
    use base64::Engine;
    let want = base64::engine::general_purpose::STANDARD.encode("app-1:shh-secret-value");
    assert_eq!(basic, format!("Basic {want}"));
    assert_eq!(
        form,
        format!(
            "code=good&code_verifier={VERIFIER}&grant_type=authorization_code&redirect_uri=http%3A%2F%2Flocalhost%3A5173%2Foauth2%2Fcallback"
        )
    );

    let (st, v) = e
        .call(&owner, "POST", "/api/oauth2/token", Some(body("bad")))
        .await;
    assert_eq!(
        (st.as_u16(), v["error"].as_str().unwrap()),
        (502, "OAuth 2.0 token request: invalid_grant bad code")
    );
    let (st, v) = e
        .call(&owner, "POST", "/api/oauth2/token", Some(body("")))
        .await;
    assert_eq!(
        (st.as_u16(), v["error"].as_str().unwrap()),
        (502, "OAuth 2.0: the sign-in page didn't send a code")
    );
    let mut bad_redirect = body("good");
    bad_redirect["redirectUri"] = json!("javascript:alert(1)");
    let (st, v) = e
        .call(&owner, "POST", "/api/oauth2/token", Some(bad_redirect))
        .await;
    assert_eq!(
        (st.as_u16(), v["error"].as_str().unwrap()),
        (400, "redirectUri must be an http or https URL")
    );
    let (st, raw) = e.raw(&owner, "GET", "/api/oauth2/token", None, &[]).await;
    assert_eq!((st.as_u16(), raw.as_str()), (405, ""));

    // A viewer may fetch a token: it changes nothing stored.
    let viewer = e.user("vic").await;
    e.join(&ws, "vic", "viewer").await;
    let (st, raw) = post(&e, &viewer, "/api/oauth2/token", body("good"), &[]).await;
    assert_eq!(st, 200, "{raw}");

    // An API key needs collections:write (Go's keyAllows), and MCP needs a full access key here.
    let key = e.key("olivia").await;
    let read_key = "rk_test_read";
    sqlx::query("INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ('vic', 'r', 'rk_test', 'xxxx', $1, '{\"collections:read\"}')")
        .bind(requara_server::http::identify::hash_token(read_key))
        .execute(&e.pool)
        .await
        .unwrap();
    let (st, _) = post(&e, read_key, "/api/oauth2/token", body("good"), &[]).await;
    assert_eq!(st, 403);

    // Through MCP a success adds no row; a failure adds one, named for the step, without secrets.
    let (st, _) = post(&e, &key, "/api/oauth2/token", body("good"), &[MCP]).await;
    assert_eq!(st, 200);
    e.audits("action LIKE 'oauth2.%'", &[], 0).await;
    let (st, _) = post(&e, &key, "/api/oauth2/token", body("bad"), &[MCP]).await;
    assert_eq!(st, 502);
    e.audits(
        "action = 'oauth2.token_requested' AND outcome = 'failure' AND target_type = 'oauth2' AND details->>'client' = 'mcp' AND (details->>'status')::int = 502",
        &[],
        1,
    )
    .await;
    assert_eq!(
        e.count("audit_events WHERE details::text LIKE '%shh-secret%'", &[])
            .await,
        0
    );
    e.done().await;
}

/// Go's dialer refuses an internal address written as the token URL's host; reqwest never
/// asks the guard's resolver for one, so the runner checks it first.
#[tokio::test]
async fn a_token_url_on_an_internal_address_is_refused() {
    let a = Auth {
        kind: "oauth2".into(),
        token_url: "http://169.254.169.254/token".into(),
        client_id: "app".into(),
        ..Default::default()
    };
    let err = Runner::default()
        .exchange_code(
            &a,
            &Default::default(),
            "code",
            VERIFIER,
            "http://localhost/cb",
        )
        .await
        .unwrap_err();
    assert_eq!(
        err,
        "OAuth 2.0 token request failed: Blocked: 169.254.169.254 is a private or internal address. Requara only calls public hosts."
    );
}

/// The same refusal for the token a send fetches itself (client credentials, password,
/// refresh): the send stops with Go's message and nothing goes out.
#[tokio::test]
async fn a_send_whose_token_url_is_an_internal_address_is_refused() {
    let spec = requara_server::runner::spec::Spec {
        method: "GET".into(),
        url: "https://example.com/".into(),
        auth: Auth {
            kind: "oauth2".into(),
            grant_type: "client_credentials".into(),
            token_url: "http://169.254.169.254/token".into(),
            client_id: "app".into(),
            client_secret: "s".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let res = Runner::default()
        .send(spec, Default::default(), vec![])
        .await;
    assert_eq!(
        res.error,
        "OAuth 2.0 token request failed: Blocked: 169.254.169.254 is a private or internal address. Requara only calls public hosts."
    );
    assert_eq!(res.status, 0);
}
