//! The result of a send (Go's Result in internal/runner/runner.go). The send
//! pipeline itself is ported in later slices of #800; this slice holds the
//! shape a client reads, with Go's json tags. Lists are never null: a request
//! that fails early still answers [] for them, as Go does.

use serde::Serialize;

use super::spec::KV;
use super::sse::SseEvent;
use super::timings::Phase;
use crate::sandbox::types::TestResult;

/// Go's Result: what a send answers. Cookies, the jar's real values and the
/// variable changes come in the send slice.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Result {
    pub status: i64,
    pub status_text: String,
    pub duration_ms: i64,
    pub size_bytes: i64,
    pub request_headers: Vec<KV>,
    pub request_body: String,
    pub headers: Vec<KV>,
    pub body: String,
    pub truncated: bool,
    pub timeline: Vec<Phase>,
    pub tests: Vec<TestResult>,
    pub logs: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub script_error: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    pub url: String,
    pub method: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<SseEvent>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub stream_ended: String,
}

impl Result {
    /// The answer before anything was sent: the method upper-cased, and every list empty.
    pub fn new(method: &str) -> Self {
        Result {
            status: 0,
            status_text: String::new(),
            duration_ms: 0,
            size_bytes: 0,
            request_headers: Vec::new(),
            request_body: String::new(),
            headers: Vec::new(),
            body: String::new(),
            truncated: false,
            timeline: Vec::new(),
            tests: Vec::new(),
            logs: Vec::new(),
            script_error: String::new(),
            error: String::new(),
            url: String::new(),
            method: method.to_uppercase(),
            events: Vec::new(),
            stream_ended: String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_result_has_empty_lists_not_null() {
        let r = Result::new("get");
        let v = serde_json::to_value(&r).expect("serializes");
        assert_eq!(v["method"], "GET");
        for key in ["requestHeaders", "headers", "timeline", "tests", "logs"] {
            assert_eq!(v[key], serde_json::json!([]), "{key} must be []");
        }
        assert!(v.get("scriptError").is_none());
        assert!(v.get("error").is_none());
        assert!(v.get("events").is_none());
        assert!(v.get("streamEnded").is_none());
        assert_eq!(v["statusText"], "");
    }

    #[test]
    fn phase_keeps_go_names() {
        let p = Phase {
            name: "DNS",
            start_ms: 1.5,
            ms: 2.0,
        };
        let v = serde_json::to_value(&p).expect("serializes");
        assert_eq!(
            v,
            serde_json::json!({"name": "DNS", "startMs": 1.5, "ms": 2.0})
        );
    }
}
