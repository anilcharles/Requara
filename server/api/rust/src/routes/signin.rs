//! The sign-in routes that need no provider round trip (internal/api/account.go:
//! providers, desktopToken, logout). login, callback, SAML and the email links
//! are not ported yet.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{MethodFilter, on},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::Row;

use super::{AppState, go_time, random_token, remote_addr, user_agent};
use crate::app::get_only;
use crate::http::{
    audit::{self, AuditEntry},
    errors::{http_error, server_error, write_json},
    identify::{DESKTOP_TOKEN_PREFIX, SESSION_COOKIE, cookie_value, hash_token},
};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/auth/providers",
            get_only(on(MethodFilter::GET, providers)),
        )
        .route("/auth/desktop/token", on(MethodFilter::POST, desktop_token))
        .route("/auth/logout", on(MethodFilter::POST, logout))
}

/// The ways to sign in, for the web sign-in page and the desktop app.
async fn providers(State(s): State<Arc<AppState>>) -> Response {
    write_json(
        StatusCode::OK,
        &json!({"org": s.org_name, "providers": s.signin.providers()}),
    )
}

#[derive(Deserialize)]
struct TokenIn {
    code: Option<String>,
    verifier: Option<String>,
}

/// Trades a one-time desktop sign-in code for a session token. The app proves
/// it started the sign-in with the PKCE verifier (S256).
async fn desktop_token(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let bad = || http_error(StatusCode::BAD_REQUEST, "code and verifier are required");
    // Go's decoder stops after the first JSON value, so it never holds a large
    // body; a real request is about 150 bytes. Over the cap is not a request
    // Go could decode into the struct either: the same 400.
    let Ok(body) = axum::body::to_bytes(body, crate::http::body::MAX_JSON_BODY).await else {
        return bad();
    };
    let mut de = serde_json::Deserializer::from_slice(&body);
    let Ok(input) = TokenIn::deserialize(&mut de) else {
        return bad();
    };
    let (code, verifier) = (
        input.code.unwrap_or_default(),
        input.verifier.unwrap_or_default(),
    );
    if code.is_empty() || verifier.len() < 43 {
        return bad();
    }
    let row = sqlx::query(
        "DELETE FROM desktop_codes WHERE code_hash = $1 AND expires_at > now()
         RETURNING user_id, id_token, challenge, provider",
    )
    .bind(hash_token(&code))
    .fetch_optional(&s.pool)
    .await;
    let Ok(Some(row)) = row else {
        return http_error(
            StatusCode::UNAUTHORIZED,
            "Sign-in code expired or already used. Sign in again.",
        );
    };
    let (user_id, id_token, challenge, provider): (String, String, String, String) = match (
        row.try_get("user_id"),
        row.try_get("id_token"),
        row.try_get("challenge"),
        row.try_get("provider"),
    ) {
        (Ok(a), Ok(b), Ok(c), Ok(d)) => (a, b, c, d),
        _ => {
            return http_error(
                StatusCode::UNAUTHORIZED,
                "Sign-in code expired or already used. Sign in again.",
            );
        }
    };
    if !pkce_matches(&verifier, &challenge) {
        return http_error(
            StatusCode::UNAUTHORIZED,
            "Sign-in verification failed. Sign in again.",
        );
    }
    let token = format!("{DESKTOP_TOKEN_PREFIX}{}", random_token(32));
    let ua = format!("Requara Desktop · {}", user_agent(&headers));
    let inserted = sqlx::query(
        "INSERT INTO sessions (id_hash, user_id, id_token, user_agent, ip, provider, expires_at)
         VALUES ($1,$2,$3,$4,$5,$6, now() + interval '30 days')
         RETURNING to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') AS expires",
    )
    .bind(hash_token(&token))
    .bind(&user_id)
    .bind(&id_token)
    .bind(&ua)
    .bind(remote_addr(&headers, Some(peer)))
    .bind(&provider)
    .fetch_one(&s.pool)
    .await;
    match inserted.and_then(|r| r.try_get::<String, _>("expires")) {
        Ok(expires) => write_json(
            StatusCode::OK,
            &json!({"expiresAt": go_time(&expires), "token": token}),
        ),
        Err(e) => server_error(&e),
    }
}

/// base64url(sha256(verifier)) equals the challenge, compared in constant time.
fn pkce_matches(verifier: &str, challenge: &str) -> bool {
    let want = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let (a, b) = (want.as_bytes(), challenge.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Ends the Requara session and returns the provider's logout address.
async fn logout(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let remote = remote_addr(&headers, Some(peer));
    let ua = user_agent(&headers);
    let return_to = format!("{}/signin", s.frontend_url);
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|b| b.starts_with(DESKTOP_TOKEN_PREFIX));
    if let Some(bearer) = bearer {
        let (id_token, provider) = end_session(&s, bearer, &remote, &ua, "desktop").await;
        let url = s.signin.logout_url(&provider, &id_token, &return_to);
        return write_json(StatusCode::OK, &json!({"logoutUrl": url}));
    }
    if headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        != Some("requara")
    {
        return http_error(StatusCode::FORBIDDEN, "Missing X-Requested-With header");
    }
    let (mut id_token, mut provider) = (String::new(), String::new());
    if let Some(cookie) = cookie_value(&headers, SESSION_COOKIE) {
        (id_token, provider) = end_session(&s, cookie, &remote, &ua, "web").await;
    }
    let url = s.signin.logout_url(&provider, &id_token, &return_to);
    let mut res = write_json(StatusCode::OK, &json!({"logoutUrl": url}));
    res.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_static("requara_session=; Path=/; Max-Age=0; HttpOnly"),
    );
    res.into_response()
}

/// Deletes the session (Go ignores a failure), writes the sign-out audit row
/// when there was one, and returns its id token and provider.
async fn end_session(
    s: &AppState,
    token: &str,
    remote: &str,
    ua: &str,
    client: &str,
) -> (String, String) {
    let row = sqlx::query(
        "DELETE FROM sessions WHERE id_hash = $1 RETURNING id_token, provider, user_id",
    )
    .bind(hash_token(token))
    .fetch_optional(&s.pool)
    .await
    .ok()
    .flatten();
    let Some(row) = row else {
        return (String::new(), String::new());
    };
    let id_token: String = row.try_get("id_token").unwrap_or_default();
    let provider: String = row.try_get("provider").unwrap_or_default();
    let uid: String = row.try_get("user_id").unwrap_or_default();
    if !uid.is_empty() {
        let mut details = serde_json::Map::new();
        details.insert("client".into(), client.into());
        audit::write(
            &s.pool,
            None,
            None,
            remote,
            ua,
            AuditEntry {
                action: "auth.signout".into(),
                actor_kind: "user".into(),
                actor_id: uid,
                details,
                ..Default::default()
            },
        )
        .await;
    }
    (id_token, provider)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_is_the_s256_of_the_verifier() {
        // RFC 7636, appendix B.
        let v = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let c = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert!(pkce_matches(v, c));
        assert!(!pkce_matches(
            v,
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cN"
        ));
        assert!(!pkce_matches(v, ""));
    }
}
