//! Who is calling (identify and authenticate in internal/api/server.go): the
//! session cookie, a desktop session token, an API key or an admin token.
//! Hashes and prefixes are the same as Go's, so a session made by the Go
//! server works here.

use axum::http::{HeaderMap, Method, StatusCode};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};

/// The session cookie name (Go's sessionCookie).
pub const SESSION_COOKIE: &str = "requara_session";
/// Instance-wide admin tokens (Go's adminTokenPrefix).
pub const ADMIN_TOKEN_PREFIX: &str = "sa_";
/// Desktop session tokens (Go's desktopTokenPrefix).
pub const DESKTOP_TOKEN_PREFIX: &str = "sd_";
/// API keys.
pub const API_KEY_PREFIX: &str = "rk_";
/// The header requara-cli mcp sends (Go's mcpClientHeader).
pub const MCP_CLIENT_HEADER: &str = "x-requara-client";
pub const MCP_OFF_MESSAGE: &str =
    "MCP access is off for your account. Turn it on in Requara under Settings → MCP access.";

/// Go's hashToken: sha256 of the token, as stored in the hash columns.
pub fn hash_token(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

const ADMIN_TOKEN_REFUSED: &str = "Invalid, expired or revoked admin token";
const API_KEY_REFUSED: &str = "Invalid, expired or revoked API key";
const SESSION_ENDED: &str = "Your session ended. Sign in again.";

/// Go answers any failed lookup or scan of the credential with 401 and the
/// branch's message; the database error goes nowhere in the answer.
fn unauthorized(msg: &str) -> Refusal {
    (StatusCode::UNAUTHORIZED, msg.to_string())
}

/// Who is calling. Kind is "user" or "token" (admin token).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Principal {
    pub kind: String,
    pub is_admin: bool,
    pub token_id: String,
    pub token_name: String,
    pub user_id: String,
    pub email: String,
    pub name: String,
    pub username: String,
    pub roles: Vec<String>,
    pub groups: Vec<String>,
    pub prefs: serde_json::Map<String, serde_json::Value>,
    pub workspace_id: String,
    /// owner | editor | viewer
    pub member_role: String,
    /// Set for cookie and desktop sessions.
    pub session_hash: Option<Vec<u8>>,
    /// Set for API keys.
    pub key_scopes: Option<Vec<String>>,
    pub key_id: String,
    /// "mcp" when the call comes through requara-cli mcp, "chat" when Ask Requara makes it.
    pub client: String,
    pub monitor_id: String,
}

impl Principal {
    /// Go's CanEdit.
    pub fn can_edit(&self) -> bool {
        self.member_role == "owner" || self.member_role == "editor"
    }
}

/// An answer that stops the call: status and message.
pub type Refusal = (StatusCode, String);

/// Go's keyAllows: maps API-key scopes to calls.
pub fn key_allows(scopes: &[String], method: &Method, path: &str) -> bool {
    let has = |s: &str| scopes.iter().any(|x| x == s);
    let get = *method == Method::GET;
    if has("full access") {
        return true;
    }
    if path.starts_with("/api/me/") && *method != Method::GET {
        return false;
    }
    if path.ends_with("/send") || (path.starts_with("/api/collections/") && path.ends_with("/run"))
    {
        return has("runs:write");
    }
    if path.starts_with("/api/history") && get {
        return has("history:read") || has("metrics:read");
    }
    if path.starts_with("/api/mocks/calls") {
        return has("metrics:read") || has("collections:read");
    }
    if path.starts_with("/api/environments") && get {
        return has("environments:read");
    }
    if path.starts_with("/api/environments") {
        return has("environments:write");
    }
    if get {
        return has("collections:read");
    }
    has("collections:write")
}

/// Go's isMCP: the X-Requara-Client header says mcp (case-insensitive, trimmed).
pub fn is_mcp(headers: &HeaderMap) -> bool {
    headers
        .get(MCP_CLIENT_HEADER)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("mcp"))
}

/// Go's noWorkspaceOK: calls that work before someone belongs to a workspace.
pub fn no_workspace_ok(path: &str) -> bool {
    matches!(
        path,
        "/api/me" | "/api/me/preferences" | "/api/workspaces" | "/api/instance"
    )
}

/// The cookie value named `name` in a Cookie header, if any.
pub fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| {
            let (k, v) = pair.trim().split_once('=')?;
            (k == name).then_some(v)
        })
}

/// Go's identify: who is calling, or the refusal. Scope and CSRF checks happen
/// here as in Go. The admin-token check (a token may not use the app API) is
/// in `authenticate`, not here.
pub async fn identify(
    pool: &PgPool,
    headers: &HeaderMap,
    method: &Method,
    path: &str,
) -> Result<Principal, Refusal> {
    let bearer = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let mut p = Principal {
        kind: "user".into(),
        ..Default::default()
    };
    let mut prefs_raw: Option<String> = None;

    match bearer {
        Some(t) if t.starts_with(ADMIN_TOKEN_PREFIX) => {
            let row = sqlx::query(
                "UPDATE admin_tokens SET last_used_at = now()
                 WHERE hash = $1 AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > now())
                 RETURNING id::text AS id, name",
            )
            .bind(hash_token(t))
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
            let row = row.ok_or_else(|| unauthorized(ADMIN_TOKEN_REFUSED))?;
            p.token_id = row
                .try_get("id")
                .map_err(|_| unauthorized(ADMIN_TOKEN_REFUSED))?;
            p.token_name = row
                .try_get("name")
                .map_err(|_| unauthorized(ADMIN_TOKEN_REFUSED))?;
            p.kind = "token".into();
            p.is_admin = true;
            return Ok(p);
        }
        Some(t) if t.starts_with(API_KEY_PREFIX) => {
            let row = sqlx::query(
                "SELECT k.id::text AS key_id, k.scopes, u.id, u.email, u.name, u.username,
                        u.roles, u.groups, u.prefs::text AS prefs, u.is_admin
                 FROM api_keys k JOIN users u ON u.id = k.user_id
                 WHERE k.hash = $1 AND k.revoked_at IS NULL AND (k.expires_at IS NULL OR k.expires_at > now())
                   AND u.disabled_at IS NULL",
            )
            .bind(hash_token(t))
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
            let row = row.ok_or_else(|| unauthorized(API_KEY_REFUSED))?;
            let scopes: Vec<String> = row
                .try_get("scopes")
                .map_err(|_| unauthorized(API_KEY_REFUSED))?;
            if !key_allows(&scopes, method, path) {
                return Err((
                    StatusCode::FORBIDDEN,
                    "This API key doesn't have the scope for this call".into(),
                ));
            }
            fill_user(&mut p, &row, &mut prefs_raw).map_err(|_| unauthorized(API_KEY_REFUSED))?;
            p.key_id = row
                .try_get("key_id")
                .map_err(|_| unauthorized(API_KEY_REFUSED))?;
            p.key_scopes = Some(scopes);
            let _ = sqlx::query(
                "UPDATE api_keys SET last_used_at = now()
                 WHERE id = $1::uuid AND (last_used_at IS NULL OR last_used_at < now() - interval '1 minute')",
            )
            .bind(&p.key_id)
            .execute(pool)
            .await;
        }
        Some(t) if t.starts_with(DESKTOP_TOKEN_PREFIX) => {
            // Same sessions table as the browser, sent as a header: no CSRF check.
            let hash = hash_token(t);
            let row = session_user(pool, &hash).await.ok().flatten();
            let row = row.ok_or_else(|| unauthorized(SESSION_ENDED))?;
            fill_user(&mut p, &row, &mut prefs_raw).map_err(|_| unauthorized(SESSION_ENDED))?;
            p.session_hash = Some(hash.clone());
            touch_session(pool, &hash).await;
        }
        _ => {
            let Some(cookie) = cookie_value(headers, SESSION_COOKIE) else {
                return Err((StatusCode::UNAUTHORIZED, "Sign in required".into()));
            };
            let hash = hash_token(cookie);
            let row = session_user(pool, &hash).await.ok().flatten();
            let row = row.ok_or_else(|| unauthorized(SESSION_ENDED))?;
            // CSRF: cookie-authenticated writes must come from our own app.
            let safe = matches!(*method, Method::GET | Method::HEAD);
            if !safe
                && headers
                    .get("x-requested-with")
                    .and_then(|v| v.to_str().ok())
                    != Some("requara")
            {
                return Err((
                    StatusCode::FORBIDDEN,
                    "Missing X-Requested-With header".into(),
                ));
            }
            fill_user(&mut p, &row, &mut prefs_raw).map_err(|_| unauthorized(SESSION_ENDED))?;
            p.session_hash = Some(hash.clone());
            touch_session(pool, &hash).await;
        }
    }

    // Go: json.Unmarshal of prefs ignores errors; a nil map becomes {}.
    p.prefs = prefs_raw
        .and_then(|s| serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&s).ok())
        .unwrap_or_default();
    if super::mcp::in_chat() {
        p.client = "chat".into();
    } else if is_mcp(headers) {
        p.client = "mcp".into();
        let on = p
            .prefs
            .get("mcpAccess")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !on {
            return Err((StatusCode::FORBIDDEN, MCP_OFF_MESSAGE.into()));
        }
    }
    Ok(p)
}

/// Copies the user columns of a row (the SELECT shape of identify) into p.
fn fill_user(
    p: &mut Principal,
    row: &sqlx::postgres::PgRow,
    prefs: &mut Option<String>,
) -> Result<(), sqlx::Error> {
    p.user_id = row.try_get("id")?;
    p.email = row.try_get("email")?;
    p.name = row.try_get("name")?;
    p.username = row.try_get("username")?;
    p.roles = row.try_get("roles")?;
    p.groups = row.try_get("groups")?;
    *prefs = row.try_get("prefs")?;
    p.is_admin = row.try_get("is_admin")?;
    Ok(())
}

async fn session_user(
    pool: &PgPool,
    hash: &[u8],
) -> Result<Option<sqlx::postgres::PgRow>, sqlx::Error> {
    sqlx::query(
        "SELECT u.id, u.email, u.name, u.username, u.roles, u.groups, u.prefs::text AS prefs, u.is_admin
         FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.id_hash = $1 AND s.expires_at > now() AND u.disabled_at IS NULL",
    )
    .bind(hash)
    .fetch_optional(pool)
    .await
}

/// last_seen_at, at most once a minute, as Go does. A failure is ignored.
async fn touch_session(pool: &PgPool, hash: &[u8]) {
    let _ = sqlx::query(
        "UPDATE sessions SET last_seen_at = now() WHERE id_hash = $1 AND last_seen_at < now() - interval '1 minute'",
    )
    .bind(hash)
    .execute(pool)
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn hash_is_sha256_hex_bytes() {
        // sha256("abc")
        assert_eq!(
            hex(&hash_token("abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn key_scopes_map_to_calls_as_go_does() {
        let runs = s(&["runs:write"]);
        assert!(key_allows(&runs, &Method::POST, "/api/requests/1/send"));
        assert!(key_allows(&runs, &Method::POST, "/api/collections/1/run"));
        assert!(!key_allows(
            &s(&["collections:write"]),
            &Method::POST,
            "/api/requests/1/send"
        ));
        assert!(key_allows(
            &s(&["history:read"]),
            &Method::GET,
            "/api/history"
        ));
        assert!(!key_allows(
            &s(&["history:read"]),
            &Method::DELETE,
            "/api/history"
        ));
        assert!(key_allows(
            &s(&["collections:write"]),
            &Method::DELETE,
            "/api/history"
        ));
        assert!(key_allows(
            &s(&["metrics:read"]),
            &Method::GET,
            "/api/mocks/calls"
        ));
        assert!(key_allows(
            &s(&["environments:read"]),
            &Method::GET,
            "/api/environments"
        ));
        assert!(!key_allows(
            &s(&["environments:read"]),
            &Method::PUT,
            "/api/environments/1"
        ));
        assert!(key_allows(
            &s(&["environments:write"]),
            &Method::PUT,
            "/api/environments/1"
        ));
        assert!(key_allows(
            &s(&["collections:read"]),
            &Method::GET,
            "/api/collections"
        ));
        assert!(!key_allows(
            &s(&["collections:read"]),
            &Method::POST,
            "/api/collections"
        ));
        assert!(!key_allows(
            &s(&["collections:write"]),
            &Method::PATCH,
            "/api/me/preferences"
        ));
        assert!(key_allows(
            &s(&["full access"]),
            &Method::PATCH,
            "/api/me/preferences"
        ));
    }

    #[test]
    fn no_workspace_paths() {
        assert!(no_workspace_ok("/api/me"));
        assert!(no_workspace_ok("/api/workspaces"));
        assert!(!no_workspace_ok("/api/collections"));
    }

    #[test]
    fn mcp_header_is_trimmed_and_case_blind() {
        let mut h = HeaderMap::new();
        h.insert(MCP_CLIENT_HEADER, " MCP ".parse().unwrap());
        assert!(is_mcp(&h));
        h.insert(MCP_CLIENT_HEADER, "web".parse().unwrap());
        assert!(!is_mcp(&h));
    }

    #[test]
    fn cookie_is_found_among_others() {
        let mut h = HeaderMap::new();
        h.insert(
            axum::http::header::COOKIE,
            "a=1; requara_session=abc; b=2".parse().unwrap(),
        );
        assert_eq!(cookie_value(&h, SESSION_COOKIE), Some("abc"));
        assert_eq!(cookie_value(&h, "missing"), None);
    }
}
