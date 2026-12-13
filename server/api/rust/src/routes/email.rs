//! The email sign-in links (internal/api/signin.go: emailFlow, emailStart,
//! emailVerify): GET /auth/email, POST /auth/email/start, POST /auth/email/verify.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, RawQuery, State},
    http::{HeaderMap, StatusCode, header},
    response::Response,
    routing::{MethodFilter, on},
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sqlx::PgPool;

use super::login::{Ctx, complete_sign_in, sign_in_failed};
use super::{AppState, random_token, remote_addr, user_agent};
use crate::app::get_only;
use crate::http::{
    audit::{self, AuditEntry},
    body::{MAX_JSON_BODY, decode_json},
    errors::{http_error, server_error, write_json},
    identify::hash_token,
};

/// How long a sign-in link works.
const EMAIL_LINK_MINUTES: i64 = 15;
const LINK_GONE: &str = "This sign-in link expired or was already used. Request a new one.";
/// Go's ParseForm reads at most 10 MB.
pub(super) const MAX_FORM_BODY: usize = 10 << 20;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/auth/email", get_only(on(MethodFilter::GET, flow)))
        .route("/auth/email/start", on(MethodFilter::POST, start))
        .route("/auth/email/verify", on(MethodFilter::POST, verify))
}

pub(super) fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Go's StateStore.Get: the stored state while it is valid.
async fn state_get(pool: &PgPool, id: &str) -> Option<Vec<u8>> {
    sqlx::query_scalar::<_, String>(
        "SELECT state::text FROM auth_states WHERE id = $1 AND expires_at > now()",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .map(String::into_bytes)
}

/// Go's StateStore.Take: reads and deletes.
pub(super) async fn state_take(pool: &PgPool, id: &str) -> Option<Vec<u8>> {
    sqlx::query_scalar::<_, String>(
        "DELETE FROM auth_states WHERE id = $1 AND expires_at > now() RETURNING state::text",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .map(String::into_bytes)
}

fn query_get(raw: Option<String>, key: &str) -> String {
    url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes())
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

/// Tells the email sign-in page whether its flow (or link) is still valid.
async fn flow(State(s): State<Arc<AppState>>, RawQuery(raw): RawQuery) -> Response {
    let token = query_get(raw.clone(), "token");
    if !token.is_empty() {
        // The confirm step: show which address the link is for.
        let email: Option<String> = sqlx::query_scalar(
            "SELECT email FROM email_logins WHERE token_hash = $1 AND expires_at > now()",
        )
        .bind(hash_token(&token))
        .fetch_optional(&s.pool)
        .await
        .ok()
        .flatten();
        return match email {
            Some(email) => write_json(StatusCode::OK, &json!({"email": email, "org": s.org_name})),
            None => http_error(StatusCode::GONE, LINK_GONE),
        };
    }
    let stored = state_get(&s.pool, &query_get(raw, "flow")).await;
    match s.signin.email_flow(stored, now_unix()) {
        Ok((_, desktop)) => write_json(
            StatusCode::OK,
            &json!({"desktop": desktop, "org": s.org_name}),
        ),
        Err(e) => http_error(StatusCode::GONE, &e),
    }
}

#[derive(Deserialize)]
struct StartIn {
    flow: Option<String>,
    email: Option<String>,
}

/// Sends a one-time sign-in link. It answers the same way whether or not the
/// address may join, so it can't be used to find out who has an account.
async fn start(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        != Some("requara")
    {
        return http_error(StatusCode::FORBIDDEN, "Missing X-Requested-With header");
    }
    let input: StartIn = match read_json(body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let flow_id = input.flow.unwrap_or_default();
    let email = input.email.unwrap_or_default().trim().to_lowercase();
    let bad = match email.find('@') {
        None => true,
        Some(at) => at == 0 || at == email.len() - 1 || email.contains([' ', '\r', '\n', '<', '>']),
    };
    if bad {
        return http_error(StatusCode::BAD_REQUEST, "Enter your email address");
    }
    let ctx = Ctx {
        remote: remote_addr(&headers, Some(peer)),
        ua: user_agent(&headers),
        get: false,
    };
    let stored = state_get(&s.pool, &flow_id).await;
    let provider = match s.signin.email_flow(stored, now_unix()) {
        Ok((p, _)) => p,
        Err(e) => return http_error(StatusCode::GONE, &e),
    };
    let sent = json!({"expiresInMinutes": EMAIL_LINK_MINUTES, "sent": true});
    let recent: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM email_logins WHERE lower(email) = $1 AND created_at > now() - interval '10 minutes'",
    )
    .bind(&email)
    .fetch_one(&s.pool)
    .await
    .unwrap_or(0);
    if recent >= 5 {
        return http_error(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many sign-in links requested. Wait a few minutes and try again.",
        );
    }
    let mut tx = match s.pool.begin().await {
        Ok(t) => t,
        Err(e) => return server_error(&e),
    };
    let subject = format!("{provider}:{email}");
    let (ok, why) = match super::login::join_decision(&s, &mut tx, &subject, &email, true).await {
        Ok(v) => v,
        Err(e) => return server_error(&e),
    };
    if !ok {
        let mut details = Map::new();
        details.insert("reason".into(), Value::String(why));
        audit::write(
            &s.pool,
            None,
            None,
            &ctx.remote,
            &ctx.ua,
            AuditEntry {
                action: "auth.email_link".into(),
                outcome: "failure".into(),
                actor_kind: "anonymous".into(),
                actor_label: email,
                details,
                ..Default::default()
            },
        )
        .await;
        return write_json(StatusCode::OK, &sent);
    }
    let token = random_token(32);
    let ins = sqlx::query(
        "INSERT INTO email_logins (token_hash, email, flow_id, expires_at) VALUES ($1,$2,$3, now() + interval '15 minutes')",
    )
    .bind(hash_token(&token))
    .bind(&email)
    .bind(&flow_id)
    .execute(&mut *tx)
    .await;
    if let Err(e) = ins {
        return server_error(&e);
    }
    let link = format!("{}/signin/email?token={token}", s.frontend_url);
    let mail = crate::jobs::EmailArgs {
        to: email.clone(),
        subject: "Your Requara sign-in link".into(),
        body: format!(
            "Sign in to {} on Requara:\n\n{link}\n\nThe link works once and expires in {EMAIL_LINK_MINUTES} minutes. If you didn't ask for it, ignore this email.\n",
            s.org_name
        ),
    };
    if let Err(e) = crate::jobs::queue::insert(&mut *tx, crate::jobs::args::KIND_EMAIL, &mail).await
    {
        return server_error(&e);
    }
    if let Err(e) = tx.commit().await {
        return server_error(&e);
    }
    audit::write(
        &s.pool,
        None,
        None,
        &ctx.remote,
        &ctx.ua,
        AuditEntry {
            action: "auth.email_link".into(),
            actor_kind: "anonymous".into(),
            actor_label: email,
            ..Default::default()
        },
    )
    .await;
    write_json(StatusCode::OK, &sent)
}

/// Go's readJSON: at most 5 MB, answered as decodeBody says.
async fn read_json<T: serde::de::DeserializeOwned>(body: Body) -> Result<T, Response> {
    let bytes = match axum::body::to_bytes(body, MAX_JSON_BODY + 1).await {
        Ok(b) => b,
        Err(e) => return Err(body_error(&e)),
    };
    decode_json(&bytes, MAX_JSON_BODY).map_err(|(status, msg)| http_error(status, &msg))
}

fn body_error(e: &dyn std::error::Error) -> Response {
    let mut text = e.to_string();
    let mut src = e.source();
    while let Some(s) = src {
        text.push_str(&s.to_string());
        src = s.source();
    }
    if text.contains("length limit") {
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
    }
}

fn origin_of(u: &str) -> String {
    match url::Url::parse(u) {
        Ok(p) => format!(
            "{}://{}",
            p.scheme(),
            p.host_str().map_or(String::new(), |h| match p.port() {
                Some(port) => format!("{h}:{port}"),
                None => h.to_string(),
            })
        ),
        Err(_) => u.to_string(),
    }
}

/// The "Continue" button on the page the link opens: a plain form POST that
/// is only accepted from Requara's own origin, so mail scanners that open
/// links can't use the link up.
async fn verify(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Some(o) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
        && !o.is_empty()
        && o != origin_of(&s.frontend_url)
    {
        return http_error(
            StatusCode::FORBIDDEN,
            &format!("Sign-in links must be confirmed on {}", s.frontend_url),
        );
    }
    let is_form = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';').next().is_some_and(|m| {
                m.trim()
                    .eq_ignore_ascii_case("application/x-www-form-urlencoded")
            })
        });
    let bytes = match axum::body::to_bytes(body, MAX_FORM_BODY + 1).await {
        Ok(b) if b.len() <= MAX_FORM_BODY => b,
        Ok(_) => return http_error(StatusCode::PAYLOAD_TOO_LARGE, "The form is too large"),
        Err(_) => {
            return http_error(
                StatusCode::BAD_REQUEST,
                "The request was cut short before all of it arrived",
            );
        }
    };
    let token = if is_form {
        url::form_urlencoded::parse(&bytes)
            .find(|(k, _)| k == "token")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default()
    } else {
        String::new()
    };
    let ctx = Ctx {
        remote: remote_addr(&headers, Some(peer)),
        ua: user_agent(&headers),
        get: false,
    };
    let row: Option<(String, String)> = sqlx::query_as(
        "DELETE FROM email_logins WHERE token_hash = $1 AND expires_at > now() RETURNING email, flow_id",
    )
    .bind(hash_token(&token))
    .fetch_optional(&s.pool)
    .await
    .ok()
    .flatten();
    let Some((email, flow_id)) = row else {
        return sign_in_failed(&s, &ctx, None, LINK_GONE, vec![]).await;
    };
    let stored = state_take(&s.pool, &flow_id).await;
    match s.signin.finish_email(stored, &email, now_unix()) {
        Ok(res) => complete_sign_in(&s, &ctx, res, vec![]).await,
        Err(msg) => sign_in_failed(&s, &ctx, None, &msg, vec![]).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_is_scheme_and_host() {
        assert_eq!(
            origin_of("http://localhost:18782"),
            "http://localhost:18782"
        );
        assert_eq!(
            origin_of("https://app.example.com/x"),
            "https://app.example.com"
        );
    }

    #[test]
    fn query_get_takes_the_first() {
        assert_eq!(query_get(Some("flow=a&flow=b".into()), "flow"), "a");
        assert_eq!(query_get(None, "flow"), "");
    }
}
