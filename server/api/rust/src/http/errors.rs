//! Error answers as the Go server writes them (httpError and serverError).

use axum::{
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};

/// `{"error": msg}` with the status, as Go's httpError (json.Encoder adds the newline).
pub fn http_error(status: StatusCode, msg: &str) -> Response {
    let body = serde_json::json!({ "error": msg }).to_string() + "\n";
    (
        status,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        body,
    )
        .into_response()
}

/// The answer for an unexpected failure. The cause goes to the log only.
pub fn server_error(err: &dyn std::fmt::Display) -> Response {
    tracing::error!(error = %err, "request failed");
    http_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Something went wrong on our side",
    )
}
