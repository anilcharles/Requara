//! GET /api/me and PATCH /api/me/preferences (internal/api/account.go: me,
//! updatePrefs). The sessions, keys, workspaces and members routes follow in
//! their own groups.

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    extract::State,
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::{MethodFilter, on},
};
use serde_json::{Map, Value, json};
use sqlx::Row;

use super::{AppState, authenticate, go_time};
use crate::app::get_only;
use crate::auth::claims::matches;
use crate::http::{
    body::{MAX_JSON_BODY, decode_json},
    errors::{http_error, server_error, write_json},
    identify::Principal,
};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/me", get_only(on(MethodFilter::GET, me)))
        .route("/api/me/preferences", on(MethodFilter::PATCH, update_prefs))
}

/// Go's canPublish: owners, and editors in a publisher group.
pub(super) fn can_publish(p: &Principal, publisher_groups: &[String]) -> bool {
    let mut who = p.roles.clone();
    who.extend(p.groups.iter().cloned());
    p.member_role == "owner" || (p.can_edit() && matches(&who, publisher_groups))
}

/// Go writes a map with its keys sorted, and jsonb hands them back in its own
/// order, so a value read from the database is put in Go's order.
fn sorted(v: Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<String> = m.keys().cloned().collect();
            keys.sort();
            let mut m = m;
            let mut out = Map::new();
            for k in keys {
                if let Some(v) = m.remove(&k) {
                    out.insert(k, sorted(v));
                }
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.into_iter().map(sorted).collect()),
        v => v,
    }
}

async fn me(
    State(s): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let p = match authenticate(&s.pool, &method, uri.path(), &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    let row = sqlx::query(
        "SELECT to_char(last_login_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') AS last_login, provider
         FROM users WHERE id = $1",
    )
    .bind(&p.user_id)
    .fetch_optional(&s.pool)
    .await
    .ok()
    .flatten();
    let last_login_raw = row
        .as_ref()
        .and_then(|r| r.try_get::<String, _>("last_login").ok());
    let last_login_known = last_login_raw.is_some();
    let last_login = last_login_raw
        .map(|t| go_time(&t))
        .unwrap_or_else(|| "0001-01-01T00:00:00Z".into());
    let provider_id: String = row
        .as_ref()
        .and_then(|r| r.try_get("provider").ok())
        .unwrap_or_default();
    let info = s.signin.info(&provider_id);
    // Go reads last_login_at and provider in one scan: a NULL time loses both.
    let info = if last_login_known { info } else { None };
    let (name, account_url) = match info {
        Some(i) if !i.name.is_empty() => (i.name.clone(), i.account_url.clone()),
        Some(i) => ("your identity provider".to_string(), i.account_url.clone()),
        None => ("your identity provider".to_string(), String::new()),
    };
    // Go writes the map with its keys sorted.
    write_json(
        StatusCode::OK,
        &json!({
            "accountUrl": account_url,
            "canEdit": p.can_edit(),
            "canPublish": can_publish(&p, &s.publisher_groups),
            "email": p.email,
            "groups": p.groups,
            "id": p.user_id,
            "identityProvider": name,
            "isAdmin": p.is_admin,
            "lastLoginAt": last_login,
            "memberRole": p.member_role,
            "name": p.name,
            "prefs": sorted(Value::Object(p.prefs.clone())),
            "roles": p.roles,
            "username": p.username,
            "workspaceId": p.workspace_id,
        }),
    )
}

/// The preferences a person may set.
const PREF_KEYS: &[&str] = &[
    "theme",
    "density",
    "codeFont",
    "codeFontSize",
    "defaultEnvironmentId",
    "activeEnvironmentId",
    "sendWithCmdEnter",
    "saveResponses",
    "defaultTimeoutMs",
    "notifyPublished",
    "notifyMockStopped",
    "weeklyDigest",
    "workspaceId",
    "mcpAccess",
];

/// Checks a preferences change; the message is Go's.
fn check_prefs(input: &Map<String, Value>) -> Result<(), String> {
    // Go ranges a map in no set order; the first in key order is as good.
    let mut keys: Vec<&String> = input.keys().collect();
    keys.sort();
    for k in keys {
        if !PREF_KEYS.contains(&k.as_str()) {
            return Err(format!("Unknown preference {k}"));
        }
    }
    if let Some(v) = input.get("mcpAccess")
        && !v.is_boolean()
    {
        return Err("mcpAccess is true or false".into());
    }
    Ok(())
}

/// Reads a request body up to the JSON limit; one byte over the limit shows it is over.
/// The refusal is Go's: 413 for a large body, 400 for one cut short.
pub(super) async fn read_body(body: Body) -> Result<axum::body::Bytes, Response> {
    match axum::body::to_bytes(body, MAX_JSON_BODY + 1).await {
        Ok(b) => Ok(b),
        Err(e) => {
            let mut text = e.to_string();
            let mut src = std::error::Error::source(&e);
            while let Some(s) = src {
                text.push_str(&s.to_string());
                src = s.source();
            }
            Err(if text.contains("length limit") {
                http_error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    &format!(
                        "The request is too large: it can be up to {} MB",
                        MAX_JSON_BODY >> 20
                    ),
                )
            } else {
                http_error(
                    StatusCode::BAD_REQUEST,
                    "The request was cut short before all of it arrived",
                )
            })
        }
    }
}

async fn update_prefs(
    State(s): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let p = match authenticate(&s.pool, &method, uri.path(), &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    // Authenticated first, then read, as Go does.
    let body = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    // A body of null is a nil map in Go: it changes nothing.
    let input: Option<Map<String, Value>> = match decode_json(&body, MAX_JSON_BODY) {
        Ok(v) => v,
        Err((status, msg)) => return http_error(status, &msg),
    };
    let input = input.unwrap_or_default();
    if let Err(msg) = check_prefs(&input) {
        return http_error(StatusCode::BAD_REQUEST, &msg);
    }
    let raw = serde_json::to_string(&input).unwrap_or_else(|_| "{}".into());
    let out = sqlx::query(
        "UPDATE users SET prefs = prefs || $2::jsonb WHERE id = $1 RETURNING prefs::text AS prefs",
    )
    .bind(&p.user_id)
    .bind(&raw)
    .fetch_one(&s.pool)
    .await
    .and_then(|r| r.try_get::<String, _>("prefs"));
    match out {
        Ok(text) => (
            [(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            )],
            text,
        )
            .into_response(),
        Err(e) => server_error(&e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefs(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn unknown_preference_is_named() {
        assert_eq!(
            check_prefs(&prefs(json!({"theme": "dark", "nope": 1}))),
            Err("Unknown preference nope".into())
        );
        assert_eq!(check_prefs(&prefs(json!({"theme": "dark"}))), Ok(()));
    }

    #[test]
    fn mcp_access_is_a_boolean() {
        assert_eq!(
            check_prefs(&prefs(json!({"mcpAccess": "yes"}))),
            Err("mcpAccess is true or false".into())
        );
        assert_eq!(check_prefs(&prefs(json!({"mcpAccess": true}))), Ok(()));
    }

    #[test]
    fn publishing_needs_owner_or_a_publisher_group() {
        let groups = vec!["api-designer".to_string()];
        let mut p = Principal {
            member_role: "editor".into(),
            ..Default::default()
        };
        assert!(!can_publish(&p, &groups));
        p.groups = vec!["/eng/api-designer".into()];
        assert!(can_publish(&p, &groups));
        p.member_role = "viewer".into();
        assert!(!can_publish(&p, &groups));
        p.member_role = "owner".into();
        p.groups.clear();
        assert!(can_publish(&p, &groups));
    }

    #[test]
    fn prefs_come_back_in_go_key_order() {
        let v = sorted(json!({"theme": "dark", "codeFont": "x", "a": {"z": 1, "b": 2}}));
        assert_eq!(
            serde_json::to_string(&v).unwrap(),
            r#"{"a":{"b":2,"z":1},"codeFont":"x","theme":"dark"}"#
        );
    }
}
