//! The router answers every route in routes.json (route patterns), the record of what the server
//! answers, with its parameters filled in. A new route goes into that file too: the web UI
//! fallback leaves the paths in it alone.

use axum::{body::Body, http::Request, http::StatusCode};
use serde::Deserialize;
use tower::ServiceExt;

#[derive(Deserialize)]
struct Route {
    method: String,
    path: String,
}

/// A pattern (/api/requests/{id}) with a sample value for each {param} and *.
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
fn patterns_are_filled() {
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
        store: None,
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
async fn the_router_answers_every_route() {
    let routes: Vec<Route> = serde_json::from_str(include_str!("../routes.json")).unwrap();
    assert!(!routes.is_empty());
    for c in routes {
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
            "{} {} is in routes.json but the router answers 404",
            c.method,
            c.path
        );
    }
}
