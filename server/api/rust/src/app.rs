//! The HTTP routes. Phase 0 answers only /healthz; every other path is a 404 here
//! until its phase ports it (parity/routes.json lists them all).

use axum::{
    Router,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{MethodFilter, MethodRouter, on},
};
use tower_http::catch_panic::CatchPanicLayer;

/// The router of the Rust server.
pub fn router() -> Router {
    Router::new()
        .route("/healthz", get_only(on(MethodFilter::GET, healthz)))
        .fallback(not_found)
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

    #[tokio::test]
    async fn unported_paths_are_the_go_404() {
        let resp = send("GET", "/api/me").await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(resp.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"404 page not found\n");
    }
}
