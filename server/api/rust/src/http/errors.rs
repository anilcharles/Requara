//! Error answers as the Go server writes them (httpError and serverError).

use axum::{
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};

/// `{"error": msg}` with the status, as Go's httpError (json.Encoder adds the newline).
pub fn http_error(status: StatusCode, msg: &str) -> Response {
    let body = format!("{{\"error\":{}}}\n", go_json_string(msg));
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

/// A JSON string as Go's encoding/json writes it: <, > and & and U+2028/2029 escaped as
/// four-digit unicode escapes, control characters other than newline, return and tab likewise.
pub fn go_json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Go's writeJSON: the value as Go's encoder writes it (HTML-escaped, newline at
/// the end) with the status and application/json.
pub fn write_json<T: serde::Serialize>(status: StatusCode, v: &T) -> Response {
    let body = match go_json(v) {
        Ok(s) => s + "\n",
        Err(e) => return server_error(&e),
    };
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

/// The value as Go's json.Marshal writes it.
pub fn go_json<T: serde::Serialize>(v: &T) -> serde_json::Result<String> {
    serde_json::to_string(v).map(|s| go_escape(&s))
}

/// Escapes what Go's encoder escapes outside of strings' own escapes. These
/// characters only occur inside JSON strings, so a plain replace is exact.
fn go_escape(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        match c {
            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out
}

/// The answer for an unexpected failure. The cause goes to the log only.
pub fn server_error(err: &dyn std::fmt::Display) -> Response {
    tracing::error!(error = %err, "request failed");
    http_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Something went wrong on our side",
    )
}
