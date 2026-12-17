//! The routes the Rust server claims (route patterns, as in parity/routes.json,
//! the list the Go router generates) exist there, and the router answers each
//! claimed route with its parameters filled in.

use std::path::PathBuf;

use axum::{body::Body, http::Request, http::StatusCode};
use serde::Deserialize;
use tower::ServiceExt;

#[derive(Deserialize)]
struct Route {
    method: String,
    path: String,
}

fn read(name: &str) -> Vec<Route> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("parity")
        .join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Claims are route patterns (GET /api/requests/{id}); each {param} and * is
/// filled with the sample value dev/scripts/route_diff.py's concrete() uses.
fn concrete(pattern: &str) -> String {
    pattern
        .split('/')
        .map(|seg| {
            if seg == "*" || (seg.starts_with('{') && seg.ends_with('}')) {
                "parity-sample"
            } else {
                seg
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

#[test]
fn patterns_are_filled_like_route_diff() {
    assert_eq!(concrete("/healthz"), "/healthz");
    assert_eq!(
        concrete("/api/requests/{id}/send"),
        "/api/requests/parity-sample/send"
    );
    assert_eq!(
        concrete("/mock/{slug}/*"),
        "/mock/parity-sample/parity-sample"
    );
}

#[test]
fn every_claimed_route_is_in_the_go_route_list() {
    let all = read("routes.json");
    let claims = read("claims.json");
    assert!(!claims.is_empty());
    for c in &claims {
        assert!(
            all.iter().any(|r| r.method == c.method && r.path == c.path),
            "{} {} is claimed by the Rust server but is not in routes.json",
            c.method,
            c.path
        );
    }
}

/// The router as the server builds it: the route groups are mounted with a state.
/// The pool connects lazily, so a route that needs the database answers 500, not 404.
fn router() -> axum::Router {
    use requara_server::{app, auth::manager::Manager, routes::AppState};
    let pool = sqlx::postgres::PgPoolOptions::new()
        .acquire_timeout(std::time::Duration::from_millis(200))
        .connect_lazy("postgres://parity@127.0.0.1:1/parity")
        .unwrap();
    let state = std::sync::Arc::new(AppState {
        pool,
        frontend_url: "http://localhost".into(),
        org_name: "Test".into(),
        publisher_groups: vec![],
        admin_groups: vec![],
        admins: vec![],
        allowed_domains: vec![],
        public_url: String::new(),
        bao: None,
        hub: requara_server::events::Hub::new(),
        admin: Default::default(),
        services: Default::default(),
        signin: Manager::new(
            vec![],
            "http://localhost",
            vec![0; 32],
            reqwest::Client::new(),
        ),
    });
    app::router_with_state(None, Some(state))
}

#[tokio::test]
async fn the_router_answers_every_claimed_route() {
    for c in read("claims.json") {
        // Like Go, the downloads route answers the router's own 404 text for a file that is
        // not one of the release's, so it is asked for one that is.
        let path = c.path.replace("{file}", "requara-cli-checksums.txt");
        let req = Request::builder()
            .method(c.method.as_str())
            .uri(concrete(&path))
            .body(Body::empty())
            .unwrap();
        let resp = router().oneshot(req).await.unwrap();
        // A handler may answer 404 for an unknown thing (a SAML provider id); only the
        // router's own "404 page not found" means the route is missing.
        let status = resp.status();
        let body = axum::body::to_bytes(resp.into_body(), 1 << 16)
            .await
            .unwrap();
        assert!(
            !(status == StatusCode::NOT_FOUND && &body[..] == b"404 page not found\n"),
            "{} {} is claimed but the router answers 404",
            c.method,
            c.path
        );
    }
}
