//! The HTTP routes (parity/routes.json lists them all). Every other path is a 404,
//! or the web UI when REQUARA_STATIC_DIR is set (static_files.rs).

use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use axum::{
    Router,
    extract::Request,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{MethodFilter, MethodRouter, on},
};
use tower_http::catch_panic::CatchPanicLayer;

use crate::routes::{self, AppState};
use crate::static_files;

/// The router of the Rust server, without the web UI.
pub fn router() -> Router {
    router_with(None)
}

/// The router of the Rust server. With static_dir set, every path no route
/// answers is the built web UI in that directory, as the Go server serves it.
pub fn router_with(static_dir: Option<PathBuf>) -> Router {
    router_with_state(static_dir, None)
}

/// The router with the route groups ported so far mounted (routes::mount);
/// without state only /healthz answers.
pub fn router_with_state(static_dir: Option<PathBuf>, state: Option<Arc<AppState>>) -> Router {
    let mut router = Router::new().route("/healthz", get_only(on(MethodFilter::GET, healthz)));
    if let Some(state) = state {
        router = routes::mount(router, state);
    }
    let router = match static_dir {
        Some(dir) => router.fallback(move |req: Request| {
            let dir = dir.clone();
            async move {
                // The route list decides: a path of a route is never the app shell.
                if let Some(allowed) = method_mismatch(req.method().as_str(), req.uri().path()) {
                    method_not_allowed(allowed)
                } else if is_route_path(req.uri().path()) {
                    not_found().await
                } else {
                    static_files::serve(&dir, req).await
                }
            }
        }),
        None => router.fallback(|req: Request| async move {
            match method_mismatch(req.method().as_str(), req.uri().path()) {
                Some(allowed) => method_not_allowed(allowed),
                None => not_found().await,
            }
        }),
    };
    router
        // Go's requestLog, inside Recoverer as in Go's r.Use order.
        .layer(axum::middleware::from_fn(
            crate::http::request_log::request_log,
        ))
        // Recoverer: a panic in a handler is a 500, not a dropped connection.
        .layer(CatchPanicLayer::new())
}

/// A GET route as chi's r.Get registers it: axum would also answer HEAD from the
/// GET handler, chi answers HEAD and every other method with its 405 (Allow: GET).
pub(crate) fn get_only<S: Clone + Send + Sync + 'static>(
    route: MethodRouter<S>,
) -> MethodRouter<S> {
    route
        .on(MethodFilter::HEAD, method_not_allowed_get)
        .fallback(method_not_allowed_get)
}

/// chi's methodNotAllowedHandler: 405, an Allow header, no body.
async fn method_not_allowed_get() -> Response {
    method_not_allowed(&["GET".to_string()])
}

/// The 405 chi sends for a path that has a route, with one Allow header per method.
fn method_not_allowed(allowed: &[String]) -> Response {
    let mut h = HeaderMap::new();
    for m in allowed {
        if let Ok(v) = HeaderValue::from_str(m) {
            h.append(header::ALLOW, v);
        }
    }
    (StatusCode::METHOD_NOT_ALLOWED, h).into_response()
}

const TEXT: HeaderValue = HeaderValue::from_static("text/plain; charset=utf-8");

async fn healthz() -> Response {
    ([(header::CONTENT_TYPE, TEXT)], "ok").into_response()
}

/// A route pattern of the Go router: its segments and the methods registered on it.
struct Pattern {
    segs: Vec<String>,
    methods: Vec<String>,
}

/// The route patterns of the Go router (parity/routes.json) and the ones only this server has
/// (parity/rust_only.json), split into segments,
/// with the methods each pattern has (sorted).
static ROUTE_PATTERNS: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    #[derive(serde::Deserialize)]
    struct Route {
        method: String,
        path: String,
    }
    let list = |text: &str| -> Vec<Route> {
        serde_json::from_str(text).expect("the parity route lists are lists of routes")
    };
    let mut routes = list(include_str!("../parity/routes.json"));
    routes.extend(list(include_str!("../parity/rust_only.json")));
    let mut by_path: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> =
        Default::default();
    for r in routes {
        by_path.entry(r.path).or_default().insert(r.method);
    }
    by_path
        .into_iter()
        .map(|(path, methods)| Pattern {
            segs: path.split('/').map(str::to_string).collect(),
            methods: methods.into_iter().collect(),
        })
        .collect()
});

/// Whether a path is one the Go router has a route for, whatever the method.
fn is_route_path(path: &str) -> bool {
    matching_pattern(path).is_some()
}

/// The pattern chi picks for a path, when the path matches one: static segments
/// rank before {params}, and a trailing * ranks last.
fn matching_pattern(path: &str) -> Option<&'static Pattern> {
    let segs: Vec<&str> = path.split('/').collect();
    ROUTE_PATTERNS
        .iter()
        .filter(|p| matches_pattern(&p.segs, &segs))
        .min_by_key(|p| {
            p.segs
                .iter()
                .map(|s| {
                    if s == "*" {
                        2
                    } else if s.starts_with('{') && s.ends_with('}') {
                        1
                    } else {
                        0
                    }
                })
                .collect::<Vec<u8>>()
        })
}

/// The methods of the route a path matches, when the request's method is not one of them:
/// chi answers that with a 405 and an Allow header.
fn method_mismatch(method: &str, path: &str) -> Option<&'static [String]> {
    let pattern = matching_pattern(path)?;
    (!pattern.methods.iter().any(|m| m == method)).then_some(pattern.methods.as_slice())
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
    async fn a_wrong_method_on_a_route_is_the_chi_405_with_allow() {
        let resp = send("POST", "/api/version").await;
        assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(resp.headers()[header::ALLOW], "GET");
        assert!(resp.headers().get(header::CONTENT_TYPE).is_none());
        let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
        assert!(body.is_empty());

        let resp = send("HEAD", "/api/version").await;
        assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);

        // Every method the route has is listed, one Allow header each.
        let resp = send("POST", "/api/requests/parity-sample").await;
        assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);
        let allow: Vec<_> = resp
            .headers()
            .get_all(header::ALLOW)
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect();
        assert!(allow.contains(&"GET".to_string()), "{allow:?}");
        assert!(!allow.contains(&"POST".to_string()), "{allow:?}");
    }

    #[tokio::test]
    async fn a_wrong_method_on_a_route_is_405_with_the_web_ui_too() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), b"app").unwrap();
        let app = || router_with(Some(dir.path().to_path_buf()));
        let req = |m: &str, p: &str| {
            Request::builder()
                .method(m)
                .uri(p)
                .body(axum::body::Body::empty())
                .unwrap()
        };
        let resp = app().oneshot(req("POST", "/api/version")).await.unwrap();
        assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(resp.headers()[header::ALLOW], "GET");
        // A path no route has is not the 405: POST never reaches the app shell.
        let resp = app().oneshot(req("POST", "/apis")).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let resp = app().oneshot(req("POST", "/api/nope")).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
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
