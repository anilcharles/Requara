//! The Rust request plumbing must answer as the Go functions do (#797, #823, #824).
//! Fixtures are written from the real Go code by
//! server/api/internal/api/export_fixtures_test.go (`-update-http`).
//!
//! Go test mapping:
//! - key_allows.json: TestKeyAllows (permissions_test.go), widened to every scope, method and path pair
//! - http_error.json: httpError / writeJSON bodies
//! - decode_body.json: decodeBody (readJSON, readJSONLimit)
//! - guards.json: requireEdit and sessionOnly (adminOnly needs the identify database; its texts are
//!   checked in src/http/guards.rs)
//! - mcp_action.json: mcpAction (server.go)

use axum::body::to_bytes;
use axum::http::{Method, StatusCode};
use requara_server::http::{
    body::decode_json,
    errors::{http_error, write_json},
    guards::{require_edit, session_only},
    identify::{Principal, key_allows},
    mcp::mcp_action,
};
use serde::Deserialize;
use std::path::PathBuf;

fn load<T: for<'a> Deserialize<'a>>(name: &str) -> T {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/http")
        .join(name);
    serde_json::from_slice(&std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display())))
        .unwrap()
}

#[derive(Deserialize)]
struct KeyCase {
    scopes: Vec<String>,
    method: String,
    path: String,
    want: bool,
}

#[test]
fn key_allows_matches_go() {
    let cases: Vec<KeyCase> = load("key_allows.json");
    assert!(!cases.is_empty());
    for c in cases {
        let m: Method = c.method.parse().unwrap();
        assert_eq!(
            key_allows(&c.scopes, &m, &c.path),
            c.want,
            "{:?} {} {}",
            c.scopes,
            c.method,
            c.path
        );
    }
}

#[derive(Deserialize)]
struct ErrCase {
    status: u16,
    msg: String,
    body: String,
}

#[tokio::test]
async fn http_error_is_byte_for_byte_go() {
    let cases: Vec<ErrCase> = load("http_error.json");
    for c in cases {
        let r = http_error(StatusCode::from_u16(c.status).unwrap(), &c.msg);
        assert_eq!(r.status().as_u16(), c.status);
        assert_eq!(r.headers()["content-type"], "application/json");
        let b = to_bytes(r.into_body(), usize::MAX).await.unwrap();
        assert_eq!(String::from_utf8(b.to_vec()).unwrap(), c.body);
    }
}

#[derive(Deserialize)]
struct BodyCase {
    #[serde(default)]
    body: String,
    #[serde(default)]
    prefix: String,
    #[serde(default)]
    fill: String,
    #[serde(default)]
    repeat: usize,
    #[serde(default)]
    suffix: String,
    max: usize,
    status: u16,
    msg: String,
}

#[test]
fn decode_body_matches_go() {
    let cases: Vec<BodyCase> = load("decode_body.json");
    for c in cases {
        let input = if c.repeat > 0 {
            format!("{}{}{}", c.prefix, c.fill.repeat(c.repeat), c.suffix)
        } else {
            c.body.clone()
        };
        let r: Result<std::collections::HashMap<String, serde_json::Value>, _> =
            decode_json(input.as_bytes(), c.max);
        match r {
            Ok(_) => assert_eq!(c.status, 0, "{:?}", c.body),
            Err((s, m)) => {
                assert_eq!(s.as_u16(), c.status, "{:?}", c.body);
                // The decoder's own wording (a bad character, a wrong type) is Go's
                // encoding/json text and cannot be the same; the fixed texts are exact.
                let fixed = c.msg.starts_with("The request is too large")
                    || c.msg == "Invalid JSON: the body is empty"
                    || c.msg == "Invalid JSON: the body ends before the JSON does";
                if fixed {
                    assert_eq!(m, c.msg, "{:?}", c.body);
                } else {
                    assert!(m.starts_with("Invalid JSON: "), "{:?}", c.body);
                    assert!(c.msg.starts_with("Invalid JSON: "), "{:?}", c.body);
                }
            }
        }
    }
}

#[derive(Deserialize)]
struct JsonCase {
    value: serde_json::Value,
    status: u16,
    body: String,
}

#[tokio::test]
async fn write_json_is_byte_for_byte_go() {
    let cases: Vec<JsonCase> = load("write_json.json");
    for c in cases {
        let r = write_json(StatusCode::from_u16(c.status).unwrap(), &c.value);
        assert_eq!(r.status().as_u16(), c.status);
        assert_eq!(r.headers()["content-type"], "application/json");
        let b = to_bytes(r.into_body(), usize::MAX).await.unwrap();
        assert_eq!(String::from_utf8(b.to_vec()).unwrap(), c.body);
    }
}

#[derive(Deserialize)]
struct GuardCase {
    guard: String,
    role: String,
    session: bool,
    status: u16,
    body: String,
}

#[test]
fn guards_match_go() {
    let cases: Vec<GuardCase> = load("guards.json");
    for c in cases {
        let (status, msg) = match c.guard.as_str() {
            "requireEdit" => {
                let p = Principal {
                    member_role: c.role.clone(),
                    ..Default::default()
                };
                match require_edit(&p) {
                    Ok(()) => (200, String::new()),
                    Err((s, m)) => (s.as_u16(), m),
                }
            }
            _ => {
                let p = Principal {
                    session_hash: c.session.then(|| b"h".to_vec()),
                    ..Default::default()
                };
                match session_only(&p) {
                    Ok(()) => (204, String::new()),
                    Err((s, m)) => (s.as_u16(), m),
                }
            }
        };
        assert_eq!(
            status,
            if c.status == 0 { 200 } else { c.status },
            "{} {}",
            c.guard,
            c.role
        );
        if status >= 400 {
            let want: serde_json::Value = serde_json::from_str(&c.body).unwrap();
            assert_eq!(want["error"], msg);
        }
    }
}

#[derive(Deserialize)]
struct ActCase {
    method: String,
    path: String,
    #[serde(rename = "userId")]
    user_id: String,
    action: String,
    #[serde(rename = "targetType")]
    target_type: String,
    id: String,
    call: bool,
}

#[test]
fn mcp_action_matches_go() {
    let cases: Vec<ActCase> = load("mcp_action.json");
    for c in cases {
        let p = Principal {
            user_id: c.user_id.clone(),
            ..Default::default()
        };
        let a = mcp_action(&c.method, &c.path, &p);
        assert_eq!(
            (a.action, a.target_type, a.id, a.call),
            (c.action, c.target_type, c.id, c.call),
            "{} {}",
            c.method,
            c.path
        );
    }
}
