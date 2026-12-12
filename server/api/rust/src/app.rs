//! The HTTP routes. Phase 0 answers only /healthz; every other path is a 404 here
//! until its phase ports it (parity/routes.json lists them all), or the web UI
//! when REQUARA_STATIC_DIR is set (static_files.rs).

use std::path::PathBuf;
use std::sync::LazyLock;

use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{MethodFilter, MethodRouter, on},
};
use tower_http::catch_panic::CatchPanicLayer;

use crate::static_files;

/// The router of the Rust server, without the web UI.
pub fn router() -> Router {
    router_with(None)
}

/// The router of the Rust server. With static_dir set, every path no route
/// answers is the built web UI in that directory, as the Go server serves it.
pub fn router_with(static_dir: Option<PathBuf>) -> Router {
    let router = Router::new().route("/healthz", get_only(on(MethodFilter::GET, healthz)));
    let router = match static_dir {
        Some(dir) => router.fallback(move |req: Request| {
            let dir = dir.clone();
            async move {
                // The route list decides: an API path is never the app shell.
                if is_route_path(req.uri().path()) {
                    not_found().await
                } else {
                    static_files::serve(&dir, req).await
                }
            }
        }),
        None => router.fallback(not_found),
    };
    router
        // Recoverer: a panic in a handler is a 500, not a dropped connection.
        .layer(CatchPanicLayer::new())
}

/// A GET route as chi's r.Get registers it: axum would also answer HEAD from the
/// GET handler, chi answers HEAD and every other method with its 405 (Allow: GET).
fn get_only(route: MethodRouter) -> MethodRouter {
    route
        .on(MethodFilter::HEAD, method_not_allowed_get)
        .fallback(method_not_allowed_get)
}

/// chi's methodNotAllowedHandler: 405, an Allow header, no body.
async fn method_not_allowed_get() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(header::ALLOW, HeaderValue::from_static("GET"))],
    )
        .into_response()
}

const TEXT: HeaderValue = HeaderValue::from_static("text/plain; charset=utf-8");

async fn healthz() -> Response {
    ([(header::CONTENT_TYPE, TEXT)], "ok").into_response()
}

/// The route patterns of the Go router (parity/routes.json), split into segments.
static ROUTE_PATTERNS: LazyLock<Vec<Vec<String>>> = LazyLock::new(|| {
    #[derive(serde::Deserialize)]
    struct Route {
        path: String,
    }
    let routes: Vec<Route> = serde_json::from_str(include_str!("../parity/routes.json"))
        .expect("parity/routes.json is a list of routes");
    routes
        .into_iter()
        .map(|r| r.path.split('/').map(str::to_string).collect())
        .collect()
});

/// Whether a path is one the Go router has a route for, whatever the method.
fn is_route_path(path: &str) -> bool {
    let segs: Vec<&str> = path.split('/').collect();
    ROUTE_PATTERNS
        .iter()
        .any(|pattern| matches_pattern(pattern, &segs))
}

/// chi's matching for one pattern: a fixed segment, a {param} (not empty), or a
/// trailing * that takes the rest (possibly nothing).
fn matches_pattern(pattern: &[String], segs: &[&str]) -> bool {
    let last = pattern.len().saturating_sub(1);
    for (i, want) in pattern.iter().enumerate() {
        if want == "*" && i == last {
            return segs.len() >= pattern.len();
        }
        let Some(got) = segs.get(i) else {
            return false;
        };
        let ok = if want.starts_with('{') && want.ends_with('}') {
            !got.is_empty()
        } else {
            want == got
        };
        if !ok {
            return false;
        }
    }
    segs.len() == pattern.len()
}

/// The same text and headers as the Go server's chi router (http.NotFound).
async fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        [
            (header::CONTENT_TYPE, TEXT),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
        ],
        "404 page not found\n",
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    async fn send(method: &str, path: &str) -> Response {
        router()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn healthz_answers_like_the_go_server() {
        let resp = send("GET", "/healthz").await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()[header::CONTENT_TYPE],
            "text/plain; charset=utf-8"
        );
        let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"ok");
    }

    #[tokio::test]
    async fn other_methods_on_healthz_are_the_chi_405() {
        for m in ["HEAD", "POST", "DELETE"] {
            let resp = send(m, "/healthz").await;
            assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED, "{m}");
            assert_eq!(resp.headers()[header::ALLOW], "GET", "{m}");
            assert!(resp.headers().get(header::CONTENT_TYPE).is_none(), "{m}");
            let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
            assert!(body.is_empty(), "{m}");
        }
    }

    #[test]
    fn route_paths_are_api_paths_whatever_the_method() {
        assert!(is_route_path("/api/me"));
        assert!(is_route_path("/api/requests/abc/send"));
        assert!(is_route_path("/mock/slug/some/deep/path"));
        assert!(is_route_path("/healthz"));
        assert!(!is_route_path("/api/me/"));
        assert!(!is_route_path("/api"));
        assert!(!is_route_path("/apis/123"));
        assert!(!is_route_path("/settings/keys"));
    }

    #[tokio::test]
    async fn the_web_ui_never_answers_an_api_path() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), b"app").unwrap();
        let resp = router_with(Some(dir.path().to_path_buf()))
            .oneshot(
                Request::builder()
                    .uri("/api/me")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let resp = router_with(Some(dir.path().to_path_buf()))
            .oneshot(
                Request::builder()
                    .uri("/apis/1")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn unported_paths_are_the_go_404() {
        let resp = send("GET", "/api/me").await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(resp.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"404 page not found\n");
    }
}
