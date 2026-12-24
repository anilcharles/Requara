//! Tests for auth.rs. Go's answers are in rust/fixtures/runner (written by
//! server/api/internal/runner/export_fixtures_test.go); the other tests port
//! the Go auth tests (auth_test.go, oauth_code_test.go) that cover auth.go.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::NaiveDateTime;
use md5::Md5;
use serde_json::Value;
use sha2::Digest;

use super::*;

const JWT: &str = include_str!("../../../fixtures/runner/auth-jwt.json");
const AWS_QUERY: &str = include_str!("../../../fixtures/runner/auth-aws-query.json");
const AWS_SIGN: &str = include_str!("../../../fixtures/runner/auth-aws-sign.json");
const DIGEST: &str = include_str!("../../../fixtures/runner/auth-digest.json");
const PKCE: &str = include_str!("../../../fixtures/runner/auth-pkce.json");
const AUTHORIZE: &str = include_str!("../../../fixtures/runner/auth-authorize.json");
const TOKEN: &str = include_str!("../../../fixtures/runner/auth-token-request.json");

fn cases(text: &str) -> Vec<Value> {
    serde_json::from_str(text).expect("fixture parses")
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

#[test]
fn jwt_matches_go() {
    for c in cases(JWT) {
        let got = jwt_sign(s(&c, "alg"), s(&c, "secret"), s(&c, "payload"), 0);
        match c.get("error").and_then(Value::as_str) {
            Some(e) => assert_eq!(got.unwrap_err(), e, "{}", s(&c, "payload")),
            None => assert_eq!(got.unwrap(), s(&c, "token"), "{}", s(&c, "alg")),
        }
    }
}

#[test]
fn jwt_adds_iat_when_missing() {
    let tok = jwt_sign("HS256", "k", r#"{"sub":"ana"}"#, 1700000000).unwrap();
    let body = tok.split('.').nth(1).unwrap();
    let json = String::from_utf8(URL_SAFE_NO_PAD.decode(body).unwrap()).unwrap();
    assert_eq!(json, r#"{"iat":1700000000,"sub":"ana"}"#);
}

#[test]
fn aws_canonical_query_matches_go() {
    for c in cases(AWS_QUERY) {
        assert_eq!(
            aws_canonical_query(s(&c, "raw")),
            s(&c, "canonical"),
            "{}",
            s(&c, "raw")
        );
    }
}

#[test]
fn aws_sign_matches_go() {
    for c in cases(AWS_SIGN) {
        let name = s(&c, "name");
        let url = url::Url::parse(s(&c, "url")).unwrap();
        let host = match url.port() {
            Some(p) => format!("{}:{p}", url.host_str().unwrap()),
            None => url.host_str().unwrap().to_string(),
        };
        let headers: Vec<(String, String)> = c
            .get("headers")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let req = AwsRequest {
            method: s(&c, "method"),
            host: &host,
            path: url.path(),
            raw_query: url.query().unwrap_or(""),
            headers: &headers,
            body: s(&c, "body").as_bytes(),
        };
        let creds = AwsCredentials {
            access_key: s(&c, "accessKey"),
            secret_key: s(&c, "secretKey"),
            session_token: s(&c, "sessionToken"),
            region: s(&c, "region"),
            service: s(&c, "service"),
        };
        let now = NaiveDateTime::parse_from_str(s(&c, "now"), "%Y%m%dT%H%M%SZ")
            .unwrap()
            .and_utc();
        let got: HashMap<String, String> = aws_sign(&req, &creds, now).into_iter().collect();
        let get = |k: &str| got.get(k).map(String::as_str).unwrap_or("");
        assert_eq!(get("X-Amz-Date"), s(&c, "amzDate"), "{name}");
        assert_eq!(
            get("X-Amz-Content-Sha256"),
            s(&c, "contentSha256"),
            "{name}"
        );
        assert_eq!(
            get("X-Amz-Security-Token"),
            s(&c, "securityToken"),
            "{name}"
        );
        assert_eq!(get("Authorization"), s(&c, "authorization"), "{name}");
    }
}

#[test]
fn digest_matches_go() {
    for c in cases(DIGEST) {
        let got = digest_with_cnonce(
            s(&c, "challenge"),
            s(&c, "method"),
            s(&c, "uri"),
            s(&c, "username"),
            s(&c, "password"),
            s(&c, "cnonce"),
        );
        match c.get("error").and_then(Value::as_str) {
            Some(e) => assert_eq!(got.unwrap_err(), e, "{}", s(&c, "name")),
            None => assert_eq!(got.unwrap(), s(&c, "out"), "{}", s(&c, "name")),
        }
    }
}

/// Ports TestDigest: the answer is checked the way a server computes it.
#[test]
fn digest_answer_checks_out_for_the_server() {
    let challenge = r#"Digest realm="test", qop="auth", nonce="abc123", opaque="op""#;
    let auth = digest_authorization(challenge, "GET", "/secret?x=1", "ana", "pw").unwrap();
    let mut p: HashMap<String, String> = HashMap::new();
    for part in split_params(auth.strip_prefix("Digest ").unwrap()) {
        let (k, v) = part.split_once('=').unwrap();
        p.insert(k.trim().to_string(), v.trim().trim_matches('"').to_string());
    }
    let h = |s: &str| hex::encode(Md5::digest(s.as_bytes()));
    let want = h(&format!(
        "{}:abc123:00000001:{}:auth:{}",
        h("ana:test:pw"),
        p["cnonce"],
        h("GET:/secret?x=1")
    ));
    assert_eq!(p["response"], want);
    assert!(auth.contains(r#"opaque="op""#));
}

#[test]
fn pkce_matches_go() {
    for c in cases(PKCE) {
        assert_eq!(
            pkce_challenge(s(&c, "method"), s(&c, "verifier")),
            s(&c, "out")
        );
    }
}

#[test]
fn authorize_url_matches_go() {
    for c in cases(AUTHORIZE) {
        let a = OAuth2 {
            auth_url: s(&c, "authUrl").into(),
            client_id: s(&c, "clientId").into(),
            scope: s(&c, "scope").into(),
            audience: s(&c, "audience").into(),
            pkce: s(&c, "pkce").into(),
            ..Default::default()
        };
        let got = authorize_url(
            &a,
            &Vars::new(),
            s(&c, "redirectUri"),
            s(&c, "state"),
            s(&c, "verifier"),
        );
        match c.get("error").and_then(Value::as_str) {
            Some(e) => assert_eq!(got.unwrap_err(), e),
            None => assert_eq!(got.unwrap(), s(&c, "out")),
        }
    }
}

/// What the fake token endpoint saw in the last request.
#[derive(Clone, Default)]
struct Hit {
    form: String,
    authorization: String,
    content_type: String,
    accept: String,
}

#[derive(Clone)]
struct Fake {
    reply: Arc<Mutex<String>>,
    hit: Arc<Mutex<Hit>>,
    calls: Arc<Mutex<u32>>,
}

fn new_fake(reply: &str) -> Fake {
    Fake {
        reply: Arc::new(Mutex::new(reply.to_string())),
        hit: Arc::new(Mutex::new(Hit::default())),
        calls: Arc::new(Mutex::new(0)),
    }
}

/// The answers the Go test server gives, by name.
fn replies(name: &str) -> (StatusCode, &'static str) {
    match name {
        "ok" => (
            StatusCode::OK,
            r#"{"access_token":"tok-1","token_type":"Bearer","scope":"read","refresh_token":"ref-1","id_token":"idt"}"#,
        ),
        "form" => (
            StatusCode::OK,
            "access_token=tok-form&token_type=bearer&scope=read",
        ),
        "denied" => (
            StatusCode::UNAUTHORIZED,
            r#"{"error":"invalid_client","error_description":"bad secret"}"#,
        ),
        "no-desc" => (StatusCode::BAD_REQUEST, r#"{"error":"invalid_grant"}"#),
        "plain-500" => (StatusCode::INTERNAL_SERVER_ERROR, "boom"),
        "empty" => (StatusCode::OK, r#"{"token_type":"Bearer"}"#),
        "upper" => (
            StatusCode::OK,
            r#"{"ACCESS_TOKEN":"tok-up","Token_Type":"bearer","SCOPE":"read"}"#,
        ),
        "typed" => (StatusCode::OK, r#"{"access_token":"tok-t","scope":5}"#),
        _ => (StatusCode::OK, "<html>nope</html>"),
    }
}

async fn token(State(f): State<Fake>, headers: HeaderMap, body: String) -> (StatusCode, String) {
    let form: Form = url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect();
    let header = |n: &str| {
        headers
            .get(n)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    };
    *f.hit.lock().unwrap() = Hit {
        form: encode_form(&form),
        authorization: header("authorization"),
        content_type: header("content-type"),
        accept: header("accept"),
    };
    *f.calls.lock().unwrap() += 1;
    let name = f.reply.lock().unwrap().clone();
    let (status, body) = replies(&name);
    (status, body.to_string())
}

/// Serves the fake token endpoint on a local port and returns its URL.
async fn start(f: Fake) -> String {
    let app = Router::new().route("/token", post(token)).with_state(f);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}/token")
}

#[tokio::test]
async fn token_requests_match_go() {
    let f = new_fake("ok");
    let url = start(f.clone()).await;
    let client = reqwest::Client::new();
    for c in cases(TOKEN) {
        let name = s(&c, "name");
        *f.reply.lock().unwrap() = s(&c, "reply").to_string();
        *f.hit.lock().unwrap() = Hit::default();
        let auth = &c["auth"];
        let a = OAuth2 {
            grant_type: s(auth, "grantType").into(),
            token_url: url.clone(),
            client_id: s(auth, "clientId").into(),
            client_secret: s(auth, "clientSecret").into(),
            client_auth: s(auth, "clientAuth").into(),
            scope: s(auth, "scope").into(),
            ..Default::default()
        };
        let got = if c["exchange"].as_bool() == Some(true) {
            exchange_code(
                &client,
                &a,
                &Vars::new(),
                s(&c, "code"),
                s(&c, "verifier"),
                s(&c, "redirectUri"),
                1000,
            )
            .await
        } else {
            request_token(
                &client,
                &a,
                &Vars::new(),
                form(&[("grant_type", s(&c, "grant"))]),
                1000,
            )
            .await
        };
        let hit = f.hit.lock().unwrap().clone();
        assert_eq!(hit.form, s(&c["request"], "form"), "{name}");
        assert_eq!(
            hit.authorization,
            s(&c["request"], "authorization"),
            "{name}"
        );
        assert_eq!(hit.content_type, s(&c["request"], "contentType"), "{name}");
        assert_eq!(hit.accept, s(&c["request"], "accept"), "{name}");
        match c.get("error").and_then(Value::as_str) {
            Some(e) => assert_eq!(got.unwrap_err(), e, "{name}"),
            None => assert_eq!(
                serde_json::to_value(got.unwrap()).unwrap(),
                c["tokens"],
                "{name}"
            ),
        }
    }
}

/// Ports TestOAuth2ClientCredentials: one fetch serves every call until the token expires.
#[tokio::test]
async fn client_credentials_token_is_cached_until_it_expires() {
    let f = new_fake("ok");
    let a = OAuth2 {
        grant_type: "client_credentials".into(),
        token_url: start(f.clone()).await,
        client_id: "cid-cache".into(),
        client_secret: "s3cret".into(),
        ..Default::default()
    };
    let client = reqwest::Client::new();
    let vars = Vars::new();
    assert_eq!(
        oauth2_token(&client, &a, &vars, 1000).await.unwrap(),
        "tok-1"
    );
    assert_eq!(
        oauth2_token(&client, &a, &vars, 1100).await.unwrap(),
        "tok-1"
    );
    assert_eq!(*f.calls.lock().unwrap(), 1);
    // The answer has no expires_in, so it is kept for 300 s less the 30 s margin.
    oauth2_token(&client, &a, &vars, 1300).await.unwrap();
    assert_eq!(*f.calls.lock().unwrap(), 2);
}

#[tokio::test]
async fn expired_sign_in_token_is_refreshed() {
    let f = new_fake("ok");
    let a = OAuth2 {
        grant_type: "authorization_code".into(),
        token: "old".into(),
        refresh_token: "ref-old".into(),
        expires_at: 500,
        token_url: start(f.clone()).await,
        client_id: "cid-refresh".into(),
        ..Default::default()
    };
    let client = reqwest::Client::new();
    assert_eq!(
        oauth2_token(&client, &a, &Vars::new(), 1000).await.unwrap(),
        "tok-1"
    );
    let hit = f.hit.lock().unwrap().clone();
    assert_eq!(
        hit.form,
        "client_id=cid-refresh&grant_type=refresh_token&refresh_token=ref-old"
    );

    *f.reply.lock().unwrap() = "denied".into();
    let a = OAuth2 {
        client_id: "cid-refresh-2".into(),
        ..a
    };
    let err = oauth2_token(&client, &a, &Vars::new(), 1000)
        .await
        .unwrap_err();
    assert_eq!(
        err,
        "OAuth 2.0 token request: invalid_client bad secret. Sign in again with Get new access token"
    );
}

#[tokio::test]
async fn expired_token_without_refresh_says_so() {
    let client = reqwest::Client::new();
    let a = OAuth2 {
        grant_type: "authorization_code".into(),
        token: "old".into(),
        expires_at: 500,
        ..Default::default()
    };
    assert_eq!(
        oauth2_token(&client, &a, &Vars::new(), 1000)
            .await
            .unwrap_err(),
        "OAuth 2.0: the access token has expired. Get a new one in the Auth tab"
    );
    let none = OAuth2 {
        grant_type: "authorization_code".into(),
        ..Default::default()
    };
    assert!(
        oauth2_token(&client, &none, &Vars::new(), 1000)
            .await
            .unwrap_err()
            .starts_with("OAuth 2.0: there's no access token yet.")
    );
    let odd = OAuth2 {
        grant_type: "implicit".into(),
        ..Default::default()
    };
    assert_eq!(
        oauth2_token(&client, &odd, &Vars::new(), 1000)
            .await
            .unwrap_err(),
        r#"OAuth 2.0: grant type "implicit" isn't supported"#
    );
}

#[tokio::test]
async fn manual_token_is_substituted_and_sent_as_is() {
    let client = reqwest::Client::new();
    let vars: Vars = HashMap::from([("tok".to_string(), "abc".to_string())]);
    let a = OAuth2 {
        token: "{{tok}}".into(),
        ..Default::default()
    };
    assert_eq!(oauth2_token(&client, &a, &vars, 0).await.unwrap(), "abc");
}

#[test]
fn query_unescape_keeps_raw_bytes() {
    assert_eq!(query_unescape("%FF").unwrap(), vec![0xFF]);
    assert_eq!(query_unescape("a+b%20c").unwrap(), b"a b c".to_vec());
    assert!(query_unescape("%G1").is_none());
}

#[test]
fn jwt_payload_accepts_what_go_accepts() {
    let deep = format!("{}1{}", "[".repeat(5000), "]".repeat(5000));
    let payload = format!(r#"{{"sub":"\udc00","deep":{deep}}}"#);
    assert!(jwt_sign("HS256", "k", &payload, 1).is_ok());
    let err = jwt_sign("HS256", "k", r#"{"n":1e400}"#, 1).unwrap_err();
    assert!(err.contains("cannot unmarshal number 1e400"), "{err}");
}

#[test]
fn token_answer_that_is_deep_or_invalid_json() {
    // 10000 levels: Go accepts it (the token is read), and a stack overflow must not happen.
    let deep = format!(
        r#"{{"x":{}1{},"access_token":"ok"}}"#,
        "[".repeat(9999),
        "]".repeat(9999)
    );
    assert!(deep.len() > 4096);
    let (tok, bad) = read_token_fields(deep.as_bytes());
    assert_eq!(tok.access_token, "ok");
    assert!(!bad);
    // Text Go's scanner refuses is not a token answer.
    for text in [
        r#"{"access_token":"x"]"#,
        r#"{"access_token":"x" "b":1}"#,
        r#"{"access_token":"x"} junk"#,
    ] {
        let (tok, bad) = read_token_fields(text.as_bytes());
        assert!(bad, "{text}");
        assert!(tok.access_token.is_empty(), "{text}");
    }
}

/// Go's TestDigestEscapesQuotedValues (#856): a quote or backslash in the username
/// still gives a valid quoted-string.
#[test]
fn digest_escapes_quoted_values_as_go_does() {
    let out = digest_with_cnonce(
        r#"Digest realm="test", qop="auth", nonce="abc""#,
        "GET",
        "/x",
        r#"a"b\c"#,
        "pw",
        "cn",
    )
    .unwrap();
    assert!(out.contains(r#"username="a\"b\\c""#), "{out}");
    assert!(out.contains(r#"realm="test""#), "{out}");
}

/// Mirrors Go's TestAuthorizeURLFixtures: AuthorizeURL accepted and refused, as
/// written in fixtures/runner/authorize-urls.json (#858).
#[test]
fn authorize_urls_match_go_url_parse() {
    let cases: serde_json::Value =
        serde_json::from_str(include_str!("../../../fixtures/runner/authorize-urls.json")).unwrap();
    let cases = cases.as_array().expect("authorize url cases");
    assert!(!cases.is_empty());
    for c in cases {
        let input = c["in"].as_str().unwrap();
        let a = OAuth2 {
            auth_url: input.into(),
            client_id: "cid".into(),
            ..Default::default()
        };
        let got = authorize_url(&a, &HashMap::new(), "http://127.0.0.1/cb", "st", "");
        if c["ok"].as_bool().unwrap() {
            assert_eq!(
                got.as_deref(),
                Ok(c["out"].as_str().unwrap()),
                "input {input:?}"
            );
        } else {
            assert!(
                got.is_err(),
                "input {input:?} should be refused, got {got:?}"
            );
        }
    }
}
