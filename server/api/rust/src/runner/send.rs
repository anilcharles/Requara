//! The result of a send (Go's Result in internal/runner/runner.go). The send
//! pipeline itself is ported in later slices of #800; this slice holds the
//! shape a client reads, with Go's json tags. Lists are never null: a request
//! that fails early still answers [] for them, as Go does.

use serde::Serialize;

use super::spec::KV;
use super::sse::SseEvent;
use super::timings::Phase;
use crate::sandbox::types::TestResult;

/// Go's Result: what a send answers. Named SendResult so it never shadows std's Result. Cookies, the jar's real values and the
/// variable changes come in the send slice.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendResult {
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
    /// Set-Cookie the response sent, secrets masked.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cookies: Vec<super::body::Cookie>,
    /// The same cookies with their real values, for the cookie jar. Never shown.
    #[serde(skip)]
    pub jar_cookies: Vec<super::body::Cookie>,
    /// Variables the scripts set; the caller persists them.
    #[serde(skip)]
    pub env_changes: std::collections::BTreeMap<String, String>,
    #[serde(skip)]
    pub global_changes: std::collections::BTreeMap<String, String>,
    #[serde(skip)]
    pub collection_changes: std::collections::BTreeMap<String, String>,
}

impl SendResult {
    /// The answer before anything was sent: the method upper-cased, and every list empty.
    pub fn new(method: &str) -> Self {
        SendResult {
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
            cookies: Vec::new(),
            jar_cookies: Vec::new(),
            env_changes: Default::default(),
            global_changes: Default::default(),
            collection_changes: Default::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_result_has_empty_lists_not_null() {
        let r = SendResult::new("get");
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

    #[test]
    fn events_use_go_at_ms_key() {
        let mut r = SendResult::new("get");
        r.events.push(SseEvent {
            id: String::new(),
            event: "tick".into(),
            data: "1".into(),
            retry: 0,
            at_ms: 2.5,
        });
        let v = serde_json::to_value(&r).expect("serializes");
        assert_eq!(v["events"][0]["atMs"], 2.5);
        assert_eq!(v["events"][0]["event"], "tick");
        assert!(v["events"][0].get("at_ms").is_none());
        assert!(v["events"][0].get("id").is_none());
    }
}
