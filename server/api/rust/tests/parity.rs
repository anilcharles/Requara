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

#[tokio::test]
async fn the_router_answers_every_claimed_route() {
    for c in read("claims.json") {
        let req = Request::builder()
            .method(c.method.as_str())
            .uri(concrete(&c.path))
            .body(Body::empty())
            .unwrap();
        let resp = requara_server::app::router().oneshot(req).await.unwrap();
        assert_ne!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "{} {} is claimed but answers 404",
            c.method,
            c.path
        );
    }
}
