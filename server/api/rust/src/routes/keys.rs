//! The signed-in person's sessions and API keys (internal/api/account.go:
//! listSessions, deleteSession, deleteOtherSessions, listKeys, createKey,
//! revokeKey). Cookie and desktop sessions only: an API key is refused.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{MethodFilter, on},
};
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{Map, json};
use sqlx::Row;

use super::{AppState, authenticate, go_time, remote_addr, user_agent};
use crate::http::{
    audit::{self, AuditEntry},
    body::{MAX_JSON_BODY, decode_json},
    errors::{http_error, server_error, write_json},
    identify::{Principal, hash_token},
};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/me/sessions",
            on(MethodFilter::GET, list_sessions).on(MethodFilter::DELETE, delete_other_sessions),
        )
        .route(
            "/api/me/sessions/{id}",
            on(MethodFilter::DELETE, delete_session),
        )
        .route(
            "/api/me/keys",
            on(MethodFilter::GET, list_keys).on(MethodFilter::POST, create_key),
        )
        .route("/api/me/keys/{id}", on(MethodFilter::DELETE, revoke_key))
}

/// Go's authenticate, then sessionOnly.
async fn session_caller(
    s: &AppState,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<(Principal, Vec<u8>), Response> {
    let p = authenticate(&s.pool, method, uri.path(), headers).await?;
    match p.session_hash.clone() {
        Some(h) => Ok((p, h)),
        None => Err(http_error(
            StatusCode::FORBIDDEN,
            "Manage keys and sessions from the Requara app, not with an API key",
        )),
    }
}

const TS: &str = "'YYYY-MM-DD\"T\"HH24:MI:SS.US'";

#[derive(Serialize)]
struct Session {
    id: String,
    device: String,
    ip: String,
    #[serde(rename = "createdAt")]
    created_at: String,
    #[serde(rename = "lastSeenAt")]
    last_seen_at: String,
    current: bool,
}

/// Go's device: a User-Agent as "Chrome on macOS".
pub(super) fn device(ua: &str) -> String {
    let has = |x: &str| ua.contains(x);
    let browser = if has("Edg/") {
        "Edge"
    } else if has("Firefox/") {
        "Firefox"
    } else if has("Chrome/") {
        "Chrome"
    } else if has("Safari/") {
        "Safari"
    } else if has("curl/") {
        return "curl".into();
    } else {
        "Browser"
    };
    let os = if has("iPhone") {
        "iPhone"
    } else if has("iPad") {
        "iPad"
    } else if has("Android") {
        "Android"
    } else if has("Mac OS X") {
        "macOS"
    } else if has("Windows") {
        "Windows"
    } else if has("Linux") {
        "Linux"
    } else {
        "unknown OS"
    };
    format!("{browser} on {os}")
}

async fn list_sessions(
    State(s): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let (p, hash) = match session_caller(&s, &method, &uri, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT encode(id_hash,'hex') AS id, user_agent, ip,
                to_char(created_at AT TIME ZONE 'UTC', {TS}) AS created,
                to_char(last_seen_at AT TIME ZONE 'UTC', {TS}) AS seen,
                id_hash = $2 AS current
         FROM sessions WHERE user_id = $1 AND expires_at > now() ORDER BY last_seen_at DESC"
    )))
    .bind(&p.user_id)
    .bind(&hash)
    .fetch_all(&s.pool)
    .await;
    let rows = match rows {
        Ok(r) => r,
        Err(e) => return server_error(&e),
    };
    let mut out = Vec::new();
    for r in rows {
        let ua: String = r.try_get("user_agent").unwrap_or_default();
        let made = (|| -> Result<Session, sqlx::Error> {
            Ok(Session {
                id: r.try_get("id")?,
                device: device(&ua),
                ip: r.try_get("ip")?,
                created_at: go_time(&r.try_get::<String, _>("created")?),
                last_seen_at: go_time(&r.try_get::<String, _>("seen")?),
                current: r.try_get("current")?,
            })
        })();
        match made {
            Ok(x) => out.push(x),
            Err(e) => return server_error(&e),
        }
    }
    write_json(StatusCode::OK, &out)
}

async fn delete_session(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let (p, _) = match session_caller(&s, &method, &uri, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(e) =
        sqlx::query("DELETE FROM sessions WHERE user_id=$1 AND encode(id_hash,'hex')=$2")
            .bind(&p.user_id)
            .bind(&id)
            .execute(&s.pool)
            .await
    {
        return server_error(&e);
    }
    audit::write(
        &s.pool,
        None,
        Some(&p),
        &remote_addr(&headers, Some(peer)),
        &user_agent(&headers),
        AuditEntry {
            action: "session.revoked".into(),
            target_type: "user".into(),
            target_id: p.user_id.clone(),
            target_label: p.email.clone(),
            ..Default::default()
        },
    )
    .await;
    StatusCode::NO_CONTENT.into_response()
}

async fn delete_other_sessions(
    State(s): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let (p, hash) = match session_caller(&s, &method, &uri, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match sqlx::query("DELETE FROM sessions WHERE user_id=$1 AND id_hash <> $2")
        .bind(&p.user_id)
        .bind(&hash)
        .execute(&s.pool)
        .await
    {
        Ok(r) => write_json(StatusCode::OK, &json!({"signedOut": r.rows_affected()})),
        Err(e) => server_error(&e),
    }
}

const VALID_SCOPES: &[&str] = &[
    "collections:read",
    "collections:write",
    "environments:read",
    "environments:write",
    "history:read",
    "runs:write",
    "metrics:read",
    "full access",
];

const KEY_COLS: &str = "id::text AS id, name, prefix, last4, scopes,
    to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') AS expires,
    to_char(last_used_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') AS used,
    to_char(revoked_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') AS revoked,
    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') AS created";

#[derive(Serialize)]
struct ApiKey {
    id: String,
    name: String,
    prefix: String,
    last4: String,
    scopes: Vec<String>,
    #[serde(rename = "expiresAt")]
    expires_at: Option<String>,
    #[serde(rename = "lastUsedAt")]
    last_used_at: Option<String>,
    #[serde(rename = "revokedAt")]
    revoked_at: Option<String>,
    #[serde(rename = "createdAt")]
    created_at: String,
}

fn key_from(r: &sqlx::postgres::PgRow) -> Result<ApiKey, sqlx::Error> {
    let t = |c: &str| -> Result<Option<String>, sqlx::Error> {
        Ok(r.try_get::<Option<String>, _>(c)?.map(|v| go_time(&v)))
    };
    Ok(ApiKey {
        id: r.try_get("id")?,
        name: r.try_get("name")?,
        prefix: r.try_get("prefix")?,
        last4: r.try_get("last4")?,
        scopes: r.try_get("scopes")?,
        expires_at: t("expires")?,
        last_used_at: t("used")?,
        revoked_at: t("revoked")?,
        created_at: go_time(&r.try_get::<String, _>("created")?),
    })
}

async fn list_keys(
    State(s): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let (p, _) = match session_caller(&s, &method, &uri, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {KEY_COLS} FROM api_keys WHERE user_id=$1
         ORDER BY revoked_at NULLS FIRST, created_at DESC"
    )))
    .bind(&p.user_id)
    .fetch_all(&s.pool)
    .await;
    match rows.and_then(|rows| {
        rows.iter()
            .map(key_from)
            .collect::<Result<Vec<_>, sqlx::Error>>()
    }) {
        Ok(keys) => write_json(StatusCode::OK, &keys),
        Err(e) => server_error(&e),
    }
}

const BASE62: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// Go's newKey: rk_live_ and 32 base62 characters.
fn new_key() -> String {
    let mut rng = rand::rng();
    let tail: String = (0..32)
        .map(|_| BASE62[rng.random_range(0..BASE62.len())] as char)
        .collect();
    format!("rk_live_{tail}")
}

#[derive(Deserialize)]
struct KeyIn {
    name: Option<String>,
    scopes: Option<Vec<String>>,
    #[serde(rename = "expiresInDays")]
    expires_in_days: Option<i64>,
}

/// Go's createKey checks on the name and scopes; the message is Go's.
fn check_key(name: &str, scopes: &[String]) -> Result<(), String> {
    if name.is_empty() {
        return Err("Give the key a name".into());
    }
    if scopes.is_empty() {
        return Err("Pick at least one scope".into());
    }
    for sc in scopes {
        if !VALID_SCOPES.contains(&sc.as_str()) {
            return Err(format!("Unknown scope {sc}"));
        }
    }
    Ok(())
}

async fn create_key(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let (p, _) = match session_caller(&s, &method, &uri, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let body = match super::account::read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let input: Option<KeyIn> = match decode_json(&body, MAX_JSON_BODY) {
        Ok(v) => v,
        Err((status, msg)) => return http_error(status, &msg),
    };
    let input = input.unwrap_or(KeyIn {
        name: None,
        scopes: None,
        expires_in_days: None,
    });
    let name = input.name.unwrap_or_default().trim().to_string();
    let scopes = input.scopes.unwrap_or_default();
    if let Err(msg) = check_key(&name, &scopes) {
        return http_error(StatusCode::BAD_REQUEST, &msg);
    }
    let days = input
        .expires_in_days
        .unwrap_or(0)
        .clamp(0, i64::from(i32::MAX));
    let key = new_key();
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes, expires_at)
         VALUES ($1,$2,$3,$4,$5,$6, CASE WHEN $7 > 0 THEN now() + make_interval(days => $7::int) END)
         RETURNING {KEY_COLS}"
    )))
    .bind(&p.user_id)
    .bind(&name)
    .bind(&key[..12])
    .bind(&key[key.len() - 4..])
    .bind(hash_token(&key))
    .bind(&scopes)
    .bind(days)
    .fetch_one(&s.pool)
    .await;
    let k = match row.and_then(|r| key_from(&r)) {
        Ok(k) => k,
        Err(e) => return server_error(&e),
    };
    let mut details = Map::new();
    details.insert("scopes".into(), json!(k.scopes));
    audit::write(
        &s.pool,
        None,
        Some(&p),
        &remote_addr(&headers, Some(peer)),
        &user_agent(&headers),
        AuditEntry {
            action: "api_key.created".into(),
            target_type: "api_key".into(),
            target_id: k.id.clone(),
            target_label: k.name.clone(),
            details,
            ..Default::default()
        },
    )
    .await;
    // The full key is returned exactly once; only its hash is stored.
    write_json(
        StatusCode::CREATED,
        &json!({"apiKey": serde_json::to_value(&k).unwrap_or_default(), "key": key}),
    )
}

async fn revoke_key(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let (p, _) = match session_caller(&s, &method, &uri, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    // Revoking an active key marks it; deleting an already revoked or expired key removes it.
    let marked = sqlx::query(
        "UPDATE api_keys SET revoked_at = now()
         WHERE id::text=$1 AND user_id=$2 AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > now())",
    )
    .bind(&id)
    .bind(&p.user_id)
    .execute(&s.pool)
    .await;
    match marked {
        Err(e) => return server_error(&e),
        Ok(r) if r.rows_affected() == 0 => {
            if let Err(e) = sqlx::query("DELETE FROM api_keys WHERE id::text=$1 AND user_id=$2")
                .bind(&id)
                .bind(&p.user_id)
                .execute(&s.pool)
                .await
            {
                return server_error(&e);
            }
        }
        Ok(_) => {
            audit::write(
                &s.pool,
                None,
                Some(&p),
                &remote_addr(&headers, Some(peer)),
                &user_agent(&headers),
                AuditEntry {
                    action: "api_key.revoked".into(),
                    target_type: "api_key".into(),
                    target_id: id,
                    ..Default::default()
                },
            )
            .await;
        }
    }
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_names_browser_and_system() {
        assert_eq!(
            device("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Gecko/20100101 Firefox/120.0"),
            "Firefox on macOS"
        );
        assert_eq!(device("curl/8.4.0"), "curl");
        assert_eq!(device(""), "Browser on unknown OS");
        assert_eq!(
            device("Mozilla/5.0 (Windows NT 10.0) Chrome/1 Edg/1"),
            "Edge on Windows"
        );
    }

    #[test]
    fn new_keys_have_gos_shape() {
        let k = new_key();
        assert_eq!(k.len(), 40);
        assert!(k.starts_with("rk_live_"));
        assert!(k[8..].bytes().all(|b| BASE62.contains(&b)));
    }

    #[test]
    fn key_checks_use_gos_messages() {
        let ok = vec!["full access".to_string()];
        assert_eq!(check_key("", &ok), Err("Give the key a name".into()));
        assert_eq!(check_key("a", &[]), Err("Pick at least one scope".into()));
        assert_eq!(
            check_key("a", &["x".to_string()]),
            Err("Unknown scope x".into())
        );
        assert_eq!(check_key("a", &ok), Ok(()));
    }
}
