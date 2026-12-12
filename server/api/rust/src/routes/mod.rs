//! The route groups ported from internal/api, each in its own module. A group
//! adds its routes in `mount` (one line per group); the shared state is
//! `AppState`. Groups are ported in turn (#782 auth, account and version;
//! #783, #784, #785 the rest).

use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    Router,
    http::{HeaderMap, Method, header},
    response::Response,
};
use sqlx::PgPool;

use crate::auth::manager::Manager;
use crate::http::{errors::http_error, identify, workspace};

pub mod account;
pub mod signin;
pub mod version;

/// What the handlers share: the database and the settings Go keeps in its
/// Server (cfg, db, signin).
pub struct AppState {
    pub pool: PgPool,
    pub frontend_url: String,
    pub org_name: String,
    pub publisher_groups: Vec<String>,
    pub signin: Manager,
}

pub type State = axum::extract::State<Arc<AppState>>;

/// Reads the sign-in providers the way Go's loadProviders does (OpenBao's
/// "auth" and "oidc" secrets are optional) and builds the shared state.
pub async fn build_state(cfg: &crate::config::Config, pool: PgPool) -> anyhow::Result<AppState> {
    use std::collections::HashMap;
    let (role_id, secret_id) = crate::bao::credentials()?;
    let client =
        crate::bao::Client::login(&crate::config::bao_addr(), &role_id, &secret_id).await?;
    let read = |name: String| {
        let client = &client;
        let env = cfg.env.clone();
        async move {
            client
                .kv(&format!("requara/{env}/{name}"))
                .await
                .unwrap_or_else(|_| HashMap::new())
        }
    };
    let secrets = read("auth".into()).await;
    let legacy = read("oidc".into()).await;
    let getenv = |k: &str| std::env::var(k).unwrap_or_default();
    let providers = crate::config_providers::parse_providers(getenv, &secrets, &legacy)
        .map_err(anyhow::Error::msg)?;
    let (_, publisher_groups) = crate::config_providers::group_settings(getenv);
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let signin = Manager::new(providers, &cfg.frontend_url, http);
    signin.warm_up();
    Ok(AppState {
        pool,
        frontend_url: cfg.frontend_url.clone(),
        org_name: cfg.org_name.clone(),
        publisher_groups,
        signin,
    })
}

/// Adds the routes of every ported group.
pub fn mount(router: Router, state: Arc<AppState>) -> Router {
    let routes = Router::new()
        .merge(version::routes())
        .merge(signin::routes())
        .merge(account::routes())
        .with_state(state);
    router.merge(routes)
}

/// chi's RealIP: the caller's address from True-Client-IP, X-Real-IP or the
/// first X-Forwarded-For entry, else the socket's address (with its port).
pub fn remote_addr(headers: &HeaderMap, peer: Option<SocketAddr>) -> String {
    let get = |n: &str| {
        headers
            .get(n)
            .and_then(|v| v.to_str().ok())
            .filter(|v| !v.is_empty())
    };
    // The first header present wins; a value that is not an IP address leaves
    // the socket's address, as chi does (it does not try the next header).
    let from_header = get("true-client-ip")
        .or_else(|| get("x-real-ip"))
        .map(str::to_string)
        .or_else(|| get("x-forwarded-for").map(|v| v.split(',').next().unwrap_or("").to_string()));
    if let Some(v) = from_header
        && v.parse::<std::net::IpAddr>().is_ok()
    {
        return v;
    }
    peer.map(|p| p.to_string()).unwrap_or_default()
}

pub fn user_agent(headers: &HeaderMap) -> String {
    headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string()
}

/// Go's urlQuery.
pub fn url_query(s: &str) -> String {
    s.replace(' ', "+")
        .replace('&', "%26")
        .replace('#', "%23")
        .replace('?', "%3F")
}

/// Go's randomToken: n random bytes as hex.
pub fn random_token(n: usize) -> String {
    use rand::RngCore;
    let mut b = vec![0u8; n];
    rand::rng().fill_bytes(&mut b);
    hex::encode(b)
}

/// A time as Go's encoding/json writes it: RFC 3339 in the server's local
/// zone ("Z" when that is UTC), nanoseconds without trailing zeros. `sql` is
/// `to_char(col AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US')`.
pub fn go_time(sql: &str) -> String {
    use chrono::{Local, NaiveDateTime, SecondsFormat};
    match NaiveDateTime::parse_from_str(sql, "%Y-%m-%dT%H:%M:%S%.f") {
        Ok(t) => {
            let s = t
                .and_utc()
                .with_timezone(&Local)
                .to_rfc3339_opts(SecondsFormat::Nanos, true);
            // "...SS.nnnnnnnnn<zone>": Go drops the zeros at the end of the fraction.
            let (head, rest) = s.split_at(19);
            let (frac, zone) = rest[1..].split_at(9);
            match frac.trim_end_matches('0') {
                "" => format!("{head}{zone}"),
                f => format!("{head}.{f}{zone}"),
            }
        }
        Err(_) => sql.to_string(),
    }
}

/// Go's authenticate middleware, for a handler: who is calling and which
/// workspace they act in, or the refusal as the answer.
pub async fn authenticate(
    state: &AppState,
    method: &Method,
    path: &str,
    headers: &HeaderMap,
) -> Result<identify::Principal, Response> {
    let refuse = |(status, msg): identify::Refusal| http_error(status, &msg);
    let mut p = identify::identify(&state.pool, headers, method, path)
        .await
        .map_err(refuse)?;
    if p.kind == "token" {
        return Err(http_error(
            axum::http::StatusCode::FORBIDDEN,
            "Admin tokens work only with /api/admin and /scim/v2",
        ));
    }
    workspace::resolve_workspace(
        &state.pool,
        &mut p,
        headers,
        identify::no_workspace_ok(path),
    )
    .await
    .map_err(refuse)?;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_time_has_no_trailing_zeros() {
        let t = go_time("2026-12-12T10:00:00.120000");
        assert!(t.contains(":00.12") && !t.contains(".120"), "{t}");
        assert!(!go_time("2026-12-12T10:00:00.000000").contains('.'));
    }

    #[test]
    fn url_query_is_gos() {
        assert_eq!(url_query("a b&c#d?e"), "a+b%26c%23d%3Fe");
    }

    #[test]
    fn remote_addr_follows_chi_realip() {
        let mut h = HeaderMap::new();
        let peer: SocketAddr = "10.0.0.1:5555".parse().unwrap();
        assert_eq!(remote_addr(&h, Some(peer)), "10.0.0.1:5555");
        h.insert("x-forwarded-for", "1.2.3.4, 5.6.7.8".parse().unwrap());
        assert_eq!(remote_addr(&h, Some(peer)), "1.2.3.4");
        h.insert("x-real-ip", "9.9.9.9".parse().unwrap());
        assert_eq!(remote_addr(&h, Some(peer)), "9.9.9.9");
        h.insert("x-real-ip", "not an ip".parse().unwrap());
        assert_eq!(remote_addr(&h, Some(peer)), "10.0.0.1:5555");
        h.remove("x-real-ip");
        h.insert("x-forwarded-for", " 1.2.3.4".parse().unwrap());
        assert_eq!(remote_addr(&h, Some(peer)), "10.0.0.1:5555");
    }
}
