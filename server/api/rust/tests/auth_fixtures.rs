//! The Go server's sign-in provider fixtures (rust/fixtures/auth, written by
//! internal/config's TestExportProviderFixtures) must parse the same way here.

use std::collections::HashMap;

use requara_server::config_providers::{detect_product, parse_providers};
use serde::Deserialize;
use serde_json::Value;

fn fixture(name: &str) -> String {
    let path = format!("{}/fixtures/auth/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    // oidc.json is stored with "~" for "." (the Go writer does this), so that
    // secret scanners do not read its signed tokens as JWTs.
    if name == "oidc.json" {
        text.replace('~', ".")
    } else {
        text
    }
}

#[derive(Deserialize)]
struct ProviderCase {
    name: String,
    env: HashMap<String, String>,
    secrets: Option<HashMap<String, String>>,
    legacy: Option<HashMap<String, String>>,
    providers: Option<Vec<Value>>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct ProductCase {
    name: String,
    urls: Vec<String>,
    product: Value,
}

#[test]
fn providers_match_the_go_fixtures() {
    let cases: Vec<ProviderCase> = serde_json::from_str(&fixture("providers.json")).unwrap();
    assert!(cases.len() > 30, "the fixture set looks truncated");
    for c in cases {
        let env = c.env;
        let secrets = c.secrets.unwrap_or_default();
        let legacy = c.legacy.unwrap_or_default();
        let got = parse_providers(
            |k| env.get(k).cloned().unwrap_or_default(),
            &secrets,
            &legacy,
        );
        match (c.error, got) {
            (Some(want), Err(got)) => assert_eq!(got, want, "{}", c.name),
            (None, Ok(ps)) => {
                let got: Vec<Value> = ps
                    .iter()
                    .map(|p| serde_json::to_value(p).unwrap())
                    .collect();
                assert_eq!(
                    Value::Array(got),
                    Value::Array(c.providers.unwrap()),
                    "{}",
                    c.name
                );
            }
            (want, got) => panic!("{}: want error {want:?}, got {got:?}", c.name),
        }
    }
}

#[test]
fn products_match_the_go_fixtures() {
    let cases: Vec<ProductCase> = serde_json::from_str(&fixture("products.json")).unwrap();
    for c in cases {
        let urls: Vec<&str> = c.urls.iter().map(String::as_str).collect();
        let got = serde_json::to_value(detect_product(&urls)).unwrap();
        assert_eq!(got, c.product, "{}", c.name);
    }
}
mod github {
    use std::{collections::HashMap, sync::Arc};

    use axum::{
        Router,
        http::{StatusCode, Uri, header},
        response::IntoResponse,
    };
    use requara_server::{
        auth::{
            LoginState,
            claims::Claims,
            claims::{claim_strings, matches},
            github::GitHubProvider,
        },
        config_providers::AuthProvider,
    };
    use serde::Deserialize;
    use serde_json::{Map, Value, json};

    use super::fixture;

    #[derive(Deserialize)]
    struct Resp {
        status: u16,
        body: Value,
    }

    #[derive(Deserialize)]
    struct Case {
        name: String,
        allowed_orgs: Option<Vec<String>>,
        responses: HashMap<String, Resp>,
        claims: Option<Value>,
        error: Option<String>,
    }

    #[derive(Deserialize)]
    struct AuthorizeCase {
        name: String,
        state: String,
        verifier: String,
        login_hint: String,
        url: String,
    }

    /// A fake GitHub that answers the fixture's responses, as the Go test server does.
    async fn fake_github(responses: HashMap<String, (u16, String)>) -> String {
        let responses = Arc::new(responses);
        let app = Router::new().fallback(move |uri: Uri| {
            let responses = responses.clone();
            async move {
                let path = uri.path().to_string();
                let json = [(header::CONTENT_TYPE, "application/json")];
                if path == "/login/oauth/access_token" {
                    return (
                        json,
                        r#"{"access_token":"gho_test","token_type":"bearer"}"#.to_string(),
                    )
                        .into_response();
                }
                match responses.get(&path) {
                    Some((status, body)) => {
                        (StatusCode::from_u16(*status).unwrap(), json, body.clone()).into_response()
                    }
                    None => StatusCode::NOT_FOUND.into_response(),
                }
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    pub fn claims_json(c: &Claims) -> Value {
        json!({
            "subject": c.subject,
            "email": c.email,
            "name": c.name,
            "username": c.username,
            "given_name": c.given_name,
            "family_name": c.family_name,
            "roles": c.roles,
            "groups": c.groups,
            "email_verified": c.email_verified,
        })
    }

    #[tokio::test]
    async fn github_sign_in_matches_the_go_fixtures() {
        let cases: Vec<Case> = serde_json::from_str(&fixture("github.json")).unwrap();
        assert!(cases.len() >= 8, "the fixture set looks truncated");
        for c in cases {
            let responses: HashMap<String, (u16, String)> = c
                .responses
                .into_iter()
                .map(|(k, r)| (k, (r.status, r.body.to_string())))
                .collect();
            let base = fake_github(responses).await;
            let cfg = AuthProvider {
                id: "github".into(),
                kind: "github".into(),
                name: "GitHub".into(),
                client_id: "cid".into(),
                client_secret: "secret".into(),
                github_url: base.clone(),
                github_api: format!("{base}/api/v3"),
                scopes: ["read:user", "user:email", "read:org"]
                    .map(String::from)
                    .to_vec(),
                allowed_orgs: c.allowed_orgs.unwrap_or_default(),
                ..Default::default()
            };
            let p = GitHubProvider::new(
                cfg,
                "http://requara.test/auth/callback",
                reqwest::Client::new(),
            );
            let st = LoginState {
                state: "st".into(),
                verifier: "v".repeat(43),
                ..Default::default()
            };
            let got = p.exchange("the-code", &st).await;
            match (c.error, c.claims, got) {
                (Some(want), _, Err(got)) => assert_eq!(got, want, "{}", c.name),
                (None, Some(want), Ok(cl)) => assert_eq!(claims_json(&cl), want, "{}", c.name),
                (want_err, _, got) => panic!("{}: want error {want_err:?}, got {got:?}", c.name),
            }
        }
    }

    #[test]
    fn github_authorize_urls_match_the_go_fixtures() {
        let cases: Vec<AuthorizeCase> =
            serde_json::from_str(&fixture("github_authorize.json")).unwrap();
        for c in cases {
            let p = GitHubProvider::new(
                AuthProvider {
                    id: "github".into(),
                    kind: "github".into(),
                    client_id: "cid".into(),
                    github_url: "https://github.com".into(),
                    scopes: ["read:user", "user:email", "read:org"]
                        .map(String::from)
                        .to_vec(),
                    ..Default::default()
                },
                "https://requara.example.com/auth/callback",
                reqwest::Client::new(),
            );
            let st = LoginState {
                state: c.state,
                verifier: c.verifier,
                ..Default::default()
            };
            assert_eq!(p.auth_url(&st, &c.login_hint), c.url, "{}", c.name);
        }
    }

    #[test]
    fn claims_helpers_match_the_go_fixtures() {
        let fx: Value = serde_json::from_str(&fixture("claims.json")).unwrap();
        for c in fx["claim_strings"].as_array().unwrap() {
            let claims: Map<String, Value> = c["claims"].as_object().unwrap().clone();
            let paths: Vec<String> = serde_json::from_value(c["paths"].clone()).unwrap();
            let want: Vec<String> = serde_json::from_value(c["want"].clone()).unwrap();
            assert_eq!(claim_strings(&claims, &paths), want, "{}", c["name"]);
        }
        for c in fx["matches"].as_array().unwrap() {
            let values: Vec<String> =
                serde_json::from_value(c["values"].clone()).unwrap_or_default();
            let wanted: Vec<String> =
                serde_json::from_value(c["wanted"].clone()).unwrap_or_default();
            assert_eq!(
                matches(&values, &wanted),
                c["want"].as_bool().unwrap(),
                "{}",
                c["name"]
            );
        }
    }
}
mod oidc {
    use std::sync::Arc;

    use axum::{
        Router,
        http::{HeaderMap, StatusCode, Uri, header},
        response::IntoResponse,
    };
    use requara_server::{
        auth::{LoginState, oidc::OidcProvider},
        config_providers::AuthProvider,
    };
    use serde::Deserialize;
    use serde_json::{Map, Value, json};

    use super::{fixture, github::claims_json};

    #[derive(Deserialize)]
    struct Case {
        name: String,
        #[serde(default)]
        skip_issuer_check: bool,
        #[serde(default)]
        trust_email: bool,
        roles_claims: Option<Vec<String>>,
        groups_claims: Option<Vec<String>>,
        id_token: Option<String>,
        userinfo: Option<Map<String, Value>>,
        claims: Option<Value>,
        error: Option<String>,
        signing_algs: Option<Vec<String>>,
        #[serde(default)]
        error_only: bool,
    }

    #[derive(Deserialize)]
    struct File {
        jwks: Value,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    struct AuthorizeCase {
        name: String,
        state: String,
        nonce: String,
        verifier: String,
        login_hint: String,
        url: String,
    }

    #[derive(Deserialize)]
    struct LogoutCase {
        name: String,
        discovered: bool,
        id_token: String,
        return_to: String,
        url: String,
    }

    #[derive(Clone)]
    struct Fake {
        jwks: Arc<Value>,
        id_token: Option<String>,
        userinfo: Option<Value>,
        /// Answer the first JWKS request with no keys (a key the cache lacks).
        empty_first_jwks: bool,
        jwks_calls: Arc<std::sync::atomic::AtomicUsize>,
        signing_algs: Option<Vec<String>>,
    }

    /// The fake identity provider: discovery (issuer https://idp.test, the other
    /// endpoints on this server), token, JWKS and userinfo.
    async fn fake_oidc(f: Fake) -> String {
        let app = Router::new().fallback(move |uri: Uri, headers: HeaderMap| {
            let f = f.clone();
            async move {
                let base = format!(
                    "http://{}",
                    headers
                        .get(header::HOST)
                        .and_then(|h| h.to_str().ok())
                        .unwrap_or_default()
                );
                let json_body = |v: Value| {
                    ([(header::CONTENT_TYPE, "application/json")], v.to_string()).into_response()
                };
                match uri.path() {
                    "/.well-known/openid-configuration" => json_body(json!({
                        "issuer": "https://idp.test",
                        "authorization_endpoint": "https://idp.test/authorize",
                        "token_endpoint": format!("{base}/token"),
                        "userinfo_endpoint": format!("{base}/userinfo"),
                        "jwks_uri": format!("{base}/jwks"),
                        "end_session_endpoint": "https://idp.test/logout",
                        "response_types_supported": ["code"],
                        "subject_types_supported": ["public"],
                        "id_token_signing_alg_values_supported": f.signing_algs.clone().unwrap_or_else(|| vec!["RS256".to_string()]),
                    })),
                    "/token" => {
                        let mut res = json!({"access_token": "at", "token_type": "Bearer"});
                        if let Some(t) = &f.id_token {
                            res["id_token"] = json!(t);
                        }
                        json_body(res)
                    }
                    "/jwks" => {
                        let n = f
                            .jwks_calls
                            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        if f.empty_first_jwks && n == 0 {
                            json_body(json!({"keys": []}))
                        } else {
                            json_body((*f.jwks).clone())
                        }
                    }
                    "/userinfo" => match &f.userinfo {
                        Some(v) => json_body(v.clone()),
                        None => StatusCode::NOT_FOUND.into_response(),
                    },
                    _ => (StatusCode::NOT_FOUND, "").into_response(),
                }
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn provider(base: &str, c: &Case) -> OidcProvider {
        OidcProvider::new(
            AuthProvider {
                id: "acme".into(),
                kind: "oidc".into(),
                name: "Acme".into(),
                client_id: "cid".into(),
                client_secret: "secret".into(),
                issuer: "https://idp.test".into(),
                discovery_url: base.into(),
                skip_issuer_check: c.skip_issuer_check,
                trust_email: c.trust_email,
                scopes: ["openid", "profile", "email"].map(String::from).to_vec(),
                roles_claims: c.roles_claims.clone().unwrap_or_default(),
                groups_claims: c.groups_claims.clone().unwrap_or_default(),
                ..Default::default()
            },
            "http://requara.test/auth/callback",
            reqwest::Client::new(),
        )
    }

    #[tokio::test]
    async fn oidc_sign_in_matches_the_go_fixtures() {
        let file: File = serde_json::from_str(&fixture("oidc.json")).unwrap();
        assert!(file.cases.len() >= 8, "the fixture set looks truncated");
        let jwks = Arc::new(file.jwks);
        for c in &file.cases {
            let base = fake_oidc(Fake {
                jwks: jwks.clone(),
                id_token: c.id_token.clone(),
                userinfo: c.userinfo.clone().map(Value::Object),
                empty_first_jwks: false,
                jwks_calls: Default::default(),
                signing_algs: c.signing_algs.clone(),
            })
            .await;
            let p = provider(&base, c);
            let st = LoginState {
                state: "st".into(),
                nonce: "nonce-1".into(),
                verifier: "v".repeat(43),
            };
            let got = p.exchange("the-code", &st).await.map(|(cl, _)| cl);
            if c.error_only {
                assert!(got.is_err(), "{}", c.name);
                continue;
            }
            match (&c.error, &c.claims, got) {
                (Some(want), _, Err(got)) => assert_eq!(&got, want, "{}", c.name),
                (None, Some(want), Ok(cl)) => assert_eq!(&claims_json(&cl), want, "{}", c.name),
                (want_err, _, got) => panic!("{}: want error {want_err:?}, got {got:?}", c.name),
            }
        }
    }

    #[tokio::test]
    async fn oidc_authorize_and_logout_match_the_go_fixtures() {
        let jwks = Arc::new(
            serde_json::from_str::<File>(&fixture("oidc.json"))
                .unwrap()
                .jwks,
        );
        let base = fake_oidc(Fake {
            jwks,
            id_token: None,
            userinfo: None,
            empty_first_jwks: false,
            jwks_calls: Default::default(),
            signing_algs: None,
        })
        .await;
        let default_case = Case {
            name: String::new(),
            skip_issuer_check: false,
            trust_email: false,
            roles_claims: None,
            groups_claims: Some(vec!["groups".into()]),
            id_token: None,
            userinfo: None,
            claims: None,
            error: None,
            signing_algs: None,
            error_only: false,
        };

        let authz: Vec<AuthorizeCase> =
            serde_json::from_str(&fixture("oidc_authorize.json")).unwrap();
        for c in authz {
            let p = provider(&base, &default_case);
            let st = LoginState {
                state: c.state,
                nonce: c.nonce,
                verifier: c.verifier,
            };
            let got = p.auth_url(&st, &c.login_hint).await.unwrap();
            assert_eq!(got, c.url, "{}", c.name);
        }

        // The logout URL needs discovery first, as the Go provider has it.
        let reached = provider(&base, &default_case);
        reached
            .auth_url(
                &LoginState {
                    state: "st".into(),
                    nonce: "nonce-1".into(),
                    verifier: "v".repeat(43),
                },
                "",
            )
            .await
            .unwrap();
        let logout: Vec<LogoutCase> = serde_json::from_str(&fixture("oidc_logout.json")).unwrap();
        for c in logout {
            let p = if c.discovered {
                &reached
            } else {
                &provider(&base, &default_case)
            };
            assert_eq!(p.logout_url(&c.id_token, &c.return_to), c.url, "{}", c.name);
        }
    }

    /// The provider's keys change: the first key set has no key for the token's
    /// kid, so the sign-in fetches the keys again and accepts the token.
    #[tokio::test]
    async fn oidc_refetches_keys_for_an_unknown_kid() {
        let file: File = serde_json::from_str(&fixture("oidc.json")).unwrap();
        let case = file
            .cases
            .iter()
            .find(|c| c.name == "ID token and userinfo map to the claims")
            .unwrap();
        let calls: Arc<std::sync::atomic::AtomicUsize> = Default::default();
        let base = fake_oidc(Fake {
            jwks: Arc::new(file.jwks.clone()),
            id_token: case.id_token.clone(),
            userinfo: None,
            empty_first_jwks: true,
            jwks_calls: calls.clone(),
            signing_algs: None,
        })
        .await;
        let p = provider(&base, case);
        let st = LoginState {
            state: "st".into(),
            nonce: "nonce-1".into(),
            verifier: "v".repeat(43),
        };
        let (cl, _) = p
            .exchange("the-code", &st)
            .await
            .expect("the token is accepted after the refetch");
        assert_eq!(cl.subject, "u1");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    /// The provider's keys change: the first key set has no key for a token
    /// without a kid. The sign-in fetches the keys again, exactly once, and accepts it.
    #[tokio::test]
    async fn oidc_refetches_once_for_a_token_without_a_kid() {
        let file: File = serde_json::from_str(&fixture("oidc.json")).unwrap();
        let case = file
            .cases
            .iter()
            .find(|c| c.name == "a token without a kid verifies with the provider's keys")
            .unwrap();
        let calls: Arc<std::sync::atomic::AtomicUsize> = Default::default();
        let base = fake_oidc(Fake {
            jwks: Arc::new(file.jwks.clone()),
            id_token: case.id_token.clone(),
            userinfo: None,
            empty_first_jwks: true,
            jwks_calls: calls.clone(),
            signing_algs: None,
        })
        .await;
        let p = provider(&base, case);
        let st = LoginState {
            state: "st".into(),
            nonce: "nonce-1".into(),
            verifier: "v".repeat(43),
        };
        let (cl, _) = p
            .exchange("the-code", &st)
            .await
            .expect("the token verifies after one refetch");
        assert_eq!(cl.subject, "u1");
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "discovery plus one refetch"
        );
    }

    /// An expired token without a kid is refused by its claims, not its signature,
    /// so it causes no refetch of the keys.
    #[tokio::test]
    async fn oidc_does_not_refetch_for_an_expired_token_without_a_kid() {
        let file: File = serde_json::from_str(&fixture("oidc.json")).unwrap();
        let case = file
            .cases
            .iter()
            .find(|c| c.name == "an expired token without a kid is refused")
            .unwrap();
        let calls: Arc<std::sync::atomic::AtomicUsize> = Default::default();
        let base = fake_oidc(Fake {
            jwks: Arc::new(file.jwks.clone()),
            id_token: case.id_token.clone(),
            userinfo: None,
            empty_first_jwks: false,
            jwks_calls: calls.clone(),
            signing_algs: None,
        })
        .await;
        let p = provider(&base, case);
        let st = LoginState {
            state: "st".into(),
            nonce: "nonce-1".into(),
            verifier: "v".repeat(43),
        };
        assert!(p.exchange("the-code", &st).await.is_err());
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "discovery only, no refetch"
        );
    }
}
