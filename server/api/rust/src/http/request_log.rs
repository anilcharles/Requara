//! Go's requestLog: one info line per request with method, path, status and
//! duration. Streams (paths ending in /stream) are not logged.

use axum::{extract::Request, middleware::Next, response::Response};
use std::time::Instant;

pub async fn request_log(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let start = Instant::now();
    let res = next.run(req).await;
    if !path.ends_with("/stream") {
        tracing::info!(
            method = %method,
            path = %path,
            status = res.status().as_u16(),
            ms = start.elapsed().as_millis() as u64,
            "http"
        );
    }
    res
}
