//! The provider sign-in (internal/api/account.go login, internal/api/signin.go
//! callback, completeSignIn, joinDecision, signInFailed): /auth/login sends the
//! browser to the provider, /auth/callback finishes the sign-in. SAML and the
//! email links follow in their own slices.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    Router,
    extract::{ConnectInfo, RawQuery, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{MethodFilter, on},
};
use serde_json::{Map, Value};
use sqlx::{Postgres, Transaction};

use super::{AppState, random_token, remote_addr, url_query, user_agent};
use crate::app::get_only;
use crate::auth::manager::{STATE_COOKIE, SignInResult};
use crate::http::{
    audit::{self, AuditEntry},
    errors::server_error,
    identify::{SESSION_COOKIE, cookie_value, hash_token},
};

/// The role a new member gets in an "everyone joins" workspace.
const AUTO_JOIN_ROLE: &str = "viewer";

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/auth/login", get_only(on(MethodFilter::GET, login)))
        .route("/auth/callback", get_only(on(MethodFilter::GET, callback)))
}

/// Go's http.Redirect for a GET: the Location (non-ASCII bytes hex-escaped), a
/// small HTML body, and the cookies to set.
pub fn redirect(to: &str, cookies: &[String]) -> Response {
    redirect_for(true, to, cookies)
}

/// Go writes the HTML body only for GET and HEAD; `get` is false for a POST.
pub fn redirect_for(get: bool, to: &str, cookies: &[String]) -> Response {
    let mut loc = String::new();
    for b in to.bytes() {
        // Go's header writer sends a newline as a space.
        if b == b'\r' || b == b'\n' {
            loc.push(' ');
        } else if b >= 0x80 {
            loc.push_str(&format!("%{b:02X}"));
        } else {
            loc.push(b as char);
        }
    }
    let esc = to
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&#34;")
        .replace('\'', "&#39;");
    let mut res = if get {
        (
            StatusCode::FOUND,
            [(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            )],
            format!("<a href=\"{esc}\">Found</a>.\n\n"),
        )
            .into_response()
    } else {
        StatusCode::FOUND.into_response()
    };
    if let Ok(v) = HeaderValue::from_str(&loc) {
        res.headers_mut().insert(header::LOCATION, v);
    }
    for c in cookies {
        if let Ok(v) = HeaderValue::from_str(c) {
            res.headers_mut().append(header::SET_COOKIE, v);
        }
    }
    res
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn parse_query(raw: Option<String>) -> Vec<(String, String)> {
    url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

fn secure(s: &AppState) -> bool {
    s.frontend_url.starts_with("https://")
}

async fn login(State(s): State<Arc<AppState>>, RawQuery(raw): RawQuery) -> Response {
    let q = parse_query(raw);
    match s.signin.begin(&q, secure(&s), now_unix()).await {
        Ok(b) => {
            if let Some((flow, state, ttl)) = &b.stored {
                let put = sqlx::query(
                    "INSERT INTO auth_states (id, state, expires_at) VALUES ($1, $2::text::jsonb, now() + $3 * interval '1 second')",
                )
                .bind(flow)
                .bind(String::from_utf8_lossy(state).into_owned())
                .bind(*ttl as f64)
                .execute(&s.pool)
                .await;
                if let Err(e) = put {
                    return failed_redirect(&s, &e.to_string());
                }
            }
            redirect(&b.to, &b.cookie.into_iter().collect::<Vec<_>>())
        }
        Err(e) => failed_redirect(&s, &e),
    }
}

fn failed_redirect(s: &AppState, msg: &str) -> Response {
    redirect_for(
        true,
        &format!("{}/signin?error={}", s.frontend_url, url_query(msg)),
        &[],
    )
}

async fn callback(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let q = parse_query(raw);
    let cookie = cookie_value(&headers, STATE_COOKIE).map(str::to_string);
    // Go clears the login cookie as soon as it has one, whatever comes next.
    let mut cookies = Vec::new();
    if cookie.is_some() {
        cookies.push(format!("{STATE_COOKIE}=; Path=/auth; Max-Age=0"));
    }
    let ctx = Ctx {
        remote: remote_addr(&headers, Some(peer)),
        ua: user_agent(&headers),
        get: true,
    };
    match s.signin.finish(cookie.as_deref(), &q, now_unix()).await {
        Ok(res) => complete_sign_in(&s, &ctx, res, cookies).await,
        Err(msg) => sign_in_failed(&s, &ctx, None, &msg, cookies).await,
    }
}

/// What the audit and the session rows record about the request.
pub struct Ctx {
    pub remote: String,
    pub ua: String,
    /// The request is a GET (a POST's redirect has no body).
    pub get: bool,
}

/// Sends the browser back to where the sign-in started with the reason, and
/// records the failure (Go's signInFailed).
pub async fn sign_in_failed(
    s: &AppState,
    ctx: &Ctx,
    res: Option<&SignInResult>,
    msg: &str,
    cookies: Vec<String>,
) -> Response {
    let mut details = Map::new();
    details.insert("reason".into(), Value::String(msg.to_string()));
    let mut e = AuditEntry {
        action: "auth.signin".into(),
        outcome: "failure".into(),
        actor_kind: "anonymous".into(),
        ..Default::default()
    };
    if let Some(r) = res {
        e.actor_id = r.claims.subject.clone();
        e.actor_label = r.claims.email.clone();
        details.insert("provider".into(), Value::String(r.provider.clone()));
    }
    e.details = details;
    audit::write(&s.pool, None, None, &ctx.remote, &ctx.ua, e).await;
    if let Some(r) = res
        && r.desktop_port != 0
    {
        return redirect_for(
            ctx.get,
            &format!(
                "http://127.0.0.1:{}/callback?error={}",
                r.desktop_port,
                crate::auth::query::query_escape(msg)
            ),
            &cookies,
        );
    }
    redirect_for(
        ctx.get,
        &format!("{}/signin?error={}", s.frontend_url, url_query(msg)),
        &cookies,
    )
}

/// Whether someone who signed in may use this install (Go's joinDecision):
/// (allowed, why not).
pub async fn join_decision(
    s: &AppState,
    tx: &mut Transaction<'_, Postgres>,
    subject: &str,
    email: &str,
    verified: bool,
) -> Result<(bool, String), sqlx::Error> {
    let disabled: Option<bool> =
        sqlx::query_scalar("SELECT disabled_at IS NOT NULL FROM users WHERE id = $1")
            .bind(subject)
            .fetch_optional(&mut **tx)
            .await?;
    if disabled == Some(true) {
        return Ok((
            false,
            "Your Requara account was deactivated. Ask an admin to reactivate it.".into(),
        ));
    }
    if s.is_admin_email(email) {
        if verified {
            return Ok((true, String::new()));
        }
        tracing::warn!(
            subject,
            "admin email signed in without a verified email; not treated as admin"
        );
    }
    let active: Option<Option<bool>> = sqlx::query_scalar(
        "SELECT active FROM directory_users WHERE lower(email) = lower($1) OR lower(user_name) = lower($1)
         ORDER BY active DESC LIMIT 1",
    )
    .bind(email)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(Some(active)) = active {
        return Ok(if active {
            (true, String::new())
        } else {
            (
                false,
                "Your account was deactivated in your company directory.".into(),
            )
        });
    }
    let domain = email
        .to_lowercase()
        .split_once('@')
        .map(|(_, d)| d.to_string())
        .unwrap_or_default();
    if s.allowed_domains.iter().any(|d| d == "*" || *d == domain) {
        return Ok((true, String::new()));
    }
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM users WHERE id = $1)
             OR EXISTS (SELECT 1 FROM invites WHERE lower(email) = lower($2))",
    )
    .bind(subject)
    .bind(email)
    .fetch_one(&mut **tx)
    .await?;
    if !ok {
        return Ok((
            false,
            format!(
                "{email} isn't part of {} on Requara. Ask an admin to invite you.",
                s.org_name
            ),
        ));
    }
    Ok((true, String::new()))
}

/// Finishes a sign-in of any provider (Go's completeSignIn): the user row,
/// workspace memberships, then a desktop code or a session cookie.
pub async fn complete_sign_in(
    s: &AppState,
    ctx: &Ctx,
    res: SignInResult,
    mut cookies: Vec<String>,
) -> Response {
    let cl = &res.claims;
    let mut tx = match s.pool.begin().await {
        Ok(t) => t,
        Err(e) => return server_error(&e),
    };
    match join_decision(s, &mut tx, &cl.subject, &cl.email, cl.email_verified).await {
        Err(e) => return server_error(&e),
        Ok((false, why)) => {
            drop(tx);
            return sign_in_failed(s, ctx, Some(&res), &why, cookies).await;
        }
        Ok((true, _)) => {}
    }
    let is_admin = cl.email_verified && s.is_admin_email(&cl.email);
    let up = sqlx::query(
        "INSERT INTO users (id, username, email, name, roles, groups, provider, email_verified, is_admin) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
         ON CONFLICT (id) DO UPDATE SET username=$2, email=$3, name=$4, roles=$5, groups=$6, provider=$7,
             email_verified=$8, is_admin=$9, last_login_at=now()",
    )
    .bind(&cl.subject)
    .bind(&cl.username)
    .bind(&cl.email)
    .bind(&cl.name)
    .bind(&cl.roles)
    .bind(&cl.groups)
    .bind(&res.provider)
    .bind(cl.email_verified)
    .bind(is_admin)
    .execute(&mut *tx)
    .await;
    if let Err(e) = up {
        return server_error(&e);
    }
    // New people join every workspace an admin marked "everyone joins" as
    // viewers; members of REQUARA_ADMIN_GROUPS (matched against roles and
    // groups) as owners.
    let mut who = cl.roles.clone();
    who.extend(cl.groups.iter().cloned());
    let role = if crate::auth::claims::matches(&who, &s.admin_groups) {
        "owner"
    } else {
        AUTO_JOIN_ROLE
    };
    let joined = sqlx::query(
        "INSERT INTO members (workspace_id, user_id, role)
         SELECT id, $1, $2 FROM workspaces WHERE auto_join
         ON CONFLICT (workspace_id, user_id) DO NOTHING",
    )
    .bind(&cl.subject)
    .bind(role)
    .execute(&mut *tx)
    .await;
    if let Err(e) = joined {
        return server_error(&e);
    }
    // Go ignores the result of these two.
    let _ = sqlx::query(
        "INSERT INTO members (workspace_id, user_id, role)
         SELECT i.workspace_id, $1, i.role FROM invites i WHERE lower(i.email) = lower($2)
         ON CONFLICT DO NOTHING",
    )
    .bind(&cl.subject)
    .bind(&cl.email)
    .execute(&mut *tx)
    .await;
    let _ = sqlx::query("DELETE FROM invites WHERE lower(email) = lower($1)")
        .bind(&cl.email)
        .execute(&mut *tx)
        .await;

    let mut details = Map::new();
    details.insert("provider".into(), Value::String(res.provider.clone()));
    details.insert("client".into(), Value::String("web".into()));
    details.insert("admin".into(), Value::Bool(is_admin));
    let mut signed_in = AuditEntry {
        action: "auth.signin".into(),
        actor_kind: "user".into(),
        actor_id: cl.subject.clone(),
        actor_label: cl.email.clone(),
        details,
        ..Default::default()
    };
    if res.desktop_port != 0 {
        // Desktop sign-in: hand the app a one-time code on its loopback
        // address. It trades the code (plus the PKCE verifier) for a session.
        let code = random_token(32);
        let ins = sqlx::query(
            "INSERT INTO desktop_codes (code_hash, user_id, id_token, challenge, provider, expires_at)
             VALUES ($1,$2,$3,$4,$5, now() + interval '2 minutes')",
        )
        .bind(hash_token(&code))
        .bind(&cl.subject)
        .bind(&res.id_token)
        .bind(&res.desktop_challenge)
        .bind(&res.provider)
        .execute(&mut *tx)
        .await;
        if let Err(e) = ins {
            return server_error(&e);
        }
        if let Err(e) = tx.commit().await {
            return server_error(&e);
        }
        signed_in
            .details
            .insert("client".into(), Value::String("desktop".into()));
        audit::write(&s.pool, None, None, &ctx.remote, &ctx.ua, signed_in).await;
        return redirect_for(
            ctx.get,
            &format!("http://127.0.0.1:{}/callback?code={code}", res.desktop_port),
            &cookies,
        );
    }

    let token = random_token(32);
    let ins = sqlx::query(
        "INSERT INTO sessions (id_hash, user_id, id_token, user_agent, ip, provider, expires_at)
         VALUES ($1,$2,$3,$4,$5,$6, now() + interval '12 hours')",
    )
    .bind(hash_token(&token))
    .bind(&cl.subject)
    .bind(&res.id_token)
    .bind(&ctx.ua)
    .bind(&ctx.remote)
    .bind(&res.provider)
    .execute(&mut *tx)
    .await;
    if let Err(e) = ins {
        return server_error(&e);
    }
    if let Err(e) = tx.commit().await {
        return server_error(&e);
    }
    audit::write(&s.pool, None, None, &ctx.remote, &ctx.ua, signed_in).await;
    cookies.push(format!(
        "{SESSION_COOKIE}={token}; Path=/; Max-Age=43200; HttpOnly;{} SameSite=Lax",
        if secure(s) { " Secure;" } else { "" }
    ));
    redirect_for(
        ctx.get,
        &format!("{}{}", s.frontend_url, res.redirect),
        &cookies,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_is_gos() {
        let r = redirect_for(
            true,
            "http://app/signin?error=a+b&x=\"y\"",
            &["c=1; Path=/".into()],
        );
        assert_eq!(r.status(), StatusCode::FOUND);
        assert_eq!(
            r.headers()[header::LOCATION],
            "http://app/signin?error=a+b&x=\"y\""
        );
        assert_eq!(r.headers()[header::SET_COOKIE], "c=1; Path=/");
    }

    #[test]
    fn a_newline_in_the_target_is_a_space_in_location() {
        let r = redirect("http://app/signin?error=line1\nline2", &[]);
        assert_eq!(
            r.headers()[header::LOCATION],
            "http://app/signin?error=line1 line2"
        );
    }

    #[test]
    fn query_keeps_the_first_value() {
        let q = parse_query(Some("a=1&a=2&b=%20x".into()));
        assert_eq!(crate::auth::manager::first(&q, "a"), "1");
        assert_eq!(crate::auth::manager::first(&q, "b"), " x");
        assert_eq!(crate::auth::manager::first(&q, "c"), "");
    }
}
