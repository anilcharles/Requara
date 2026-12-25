//! The route groups ported from internal/api, each in its own module. A group
//! adds its routes in `mount` (one line per group); the shared state is
//! `AppState`. Groups are ported in turn (#782 auth, account and version;
//! #783, #784, #785 the rest).

use crate::azure_blob::AzureBlob;
use crate::config::Storage;
use crate::secrets::Store;
use crate::storage::{Objects, S3};
use anyhow::Context;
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
pub mod admin;
pub mod apis;
pub mod apis_source;
pub mod ask;
pub mod audit;
pub mod call;
pub mod collections;
pub mod cookies;
pub mod downloads;
pub mod email;
pub mod environments;
pub mod gofields;
pub mod history;
pub mod import_export;
pub mod import_file;
pub mod item_versions;
pub mod keys;
pub mod login;
pub mod mocks;
pub mod monitors;
pub mod oauth2;
pub mod requests;
pub mod runs;
pub mod saml;
pub mod scim;
pub mod send;
pub mod signin;
pub mod slug;
pub mod sync_requests;
pub mod variables;
pub mod version;
pub mod versions;
pub mod workspaces;

/// What the handlers share: the database and the settings Go keeps in its
/// Server (cfg, db, signin).
pub struct AppState {
    pub pool: PgPool,
    pub frontend_url: String,
    pub org_name: String,
    pub publisher_groups: Vec<String>,
    pub admin_groups: Vec<String>,
    /// Instance admins' emails (lower-case): REQUARA_ADMIN_EMAILS, its _FILE and OpenBao.
    pub admins: Vec<String>,
    pub allowed_domains: Vec<String>,
    pub signin: Manager,
    /// What the admin console shows from the server's configuration (admin.rs).
    pub admin: admin::AdminInfo,
    /// Where mock servers are reachable: REQUARA_PUBLIC_URL, without a trailing slash.
    pub public_url: String,
    /// Live events for the browsers of a workspace (mock calls).
    pub hub: Arc<crate::events::Hub>,
    /// The secrets provider, which encrypts secret variables with a key per workspace. None
    /// where there is none (tests).
    pub store: Option<Arc<crate::secrets::Store>>,
    /// Object storage, the request runner and the mail settings.
    pub services: crate::services::Services,
}

impl AppState {
    /// Go's IsAdminEmail.
    pub fn is_admin_email(&self, email: &str) -> bool {
        let e = email.trim().to_lowercase();
        self.admins.contains(&e)
    }
}

/// Go's SyncAdmins: makes the admin flags in the database match the admin list at start. People
/// added become admins (when their email is verified), people removed stop being admins, and an
/// admin is never left disabled. Returns how many flags changed.
pub async fn sync_admins(pool: &PgPool, admins: &[String]) -> Result<u64, sqlx::Error> {
    let changed = sqlx::query(
        "UPDATE users SET is_admin = (email_verified AND lower(email) = ANY($1))
         WHERE is_admin <> (email_verified AND lower(email) = ANY($1))",
    )
    .bind(admins)
    .execute(pool)
    .await?
    .rows_affected();
    sqlx::query("UPDATE users SET disabled_at = NULL WHERE is_admin AND disabled_at IS NOT NULL")
        .execute(pool)
        .await?;
    Ok(changed)
}

/// Go's loadAdmins: the emails from the three sources, added up. A list may be
/// separated by commas, spaces or new lines; lines starting with # are skipped.
pub fn parse_admins(sources: &[(&str, &str)]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for (name, raw) in sources {
        for line in raw.split('\n') {
            if line.trim().starts_with('#') {
                continue;
            }
            for e in crate::config::list(line) {
                let e = e.trim().to_lowercase();
                if e.is_empty() {
                    continue;
                }
                match e.find('@') {
                    Some(at) if at > 0 && at < e.len() - 1 => {}
                    _ => return Err(format!("{name}: {e:?} is not an email address")),
                }
                if !out.contains(&e) {
                    out.push(e);
                }
            }
        }
    }
    Ok(out)
}

pub type State = axum::extract::State<Arc<AppState>>;

/// Reads the sign-in providers the way Go's loadProviders does (OpenBao's
/// "auth" and "oidc" secrets are optional; config::load has read them) and builds the shared state.
pub async fn build_state(cfg: &crate::config::Config, pool: PgPool) -> anyhow::Result<AppState> {
    let secrets = &cfg.secrets;
    let store = Store::open(cfg.provider, pool.clone()).await?;
    let getenv = |k: &str| std::env::var(k).unwrap_or_default();
    let providers = crate::config_providers::parse_providers(getenv, &secrets.auth, &secrets.oidc)
        .map_err(anyhow::Error::msg)?;
    let (_, publisher_groups) = crate::config_providers::group_settings(getenv);
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let key = secrets.session.get("hash_key").cloned().unwrap_or_default();
    if key.len() < 32 {
        anyhow::bail!("session hash_key in {} is too short", cfg.provider.name());
    }
    let bao_admins = secrets.admins.get("emails").map_or("", String::as_str);
    let env_admins = getenv("REQUARA_ADMIN_EMAILS");
    let file_path = getenv("REQUARA_ADMIN_EMAILS_FILE");
    let file_admins = if file_path.is_empty() {
        String::new()
    } else {
        std::fs::read_to_string(&file_path)
            .map_err(|e| anyhow::anyhow!("REQUARA_ADMIN_EMAILS_FILE: {e}"))?
    };
    let (admin_kind, admin_secret) = if cfg.provider.is_bao() {
        ("openbao", format!("secret/requara/{}/admins", cfg.env))
    } else {
        ("secrets", "the admins secret".to_string())
    };
    let admins = parse_admins(&[
        ("REQUARA_ADMIN_EMAILS", &env_admins),
        (&file_path, &file_admins),
        (&admin_secret, bao_admins),
    ])
    .map_err(anyhow::Error::msg)?;
    if admins.is_empty() {
        tracing::warn!(
            "no instance admins: set REQUARA_ADMIN_EMAILS or REQUARA_ADMIN_EMAILS_FILE to manage users, workspaces and the audit log"
        );
    }
    let (admin_groups, _) = crate::config_providers::group_settings(getenv);
    // Where the admin list came from, for the admin console (Go's AdminSources).
    let mut admin_sources: Vec<(String, String)> = Vec::new();
    for (kind, name, raw) in [
        (
            "env",
            "REQUARA_ADMIN_EMAILS".to_string(),
            env_admins.as_str(),
        ),
        ("file", file_path.clone(), file_admins.as_str()),
        (admin_kind, admin_secret.clone(), bao_admins),
    ] {
        if parse_admins(&[(name.as_str(), raw)]).is_ok_and(|l| !l.is_empty()) {
            admin_sources.push((kind.into(), name));
        }
    }
    // Both were read at start (config::load); a missing smtp addr only turns email off.
    let smtp = &secrets.smtp;
    let setting = |m: &std::collections::HashMap<String, String>, k: &str| {
        m.get(k).cloned().unwrap_or_default()
    };
    if setting(smtp, "addr").is_empty() && providers.iter().any(|p| p.kind == "email") {
        anyhow::bail!(
            "the email sign-in provider needs SMTP: set addr in {} secret/requara/{}/smtp",
            cfg.provider.name(),
            cfg.env
        );
    }
    let objects = match cfg.storage {
        Storage::S3 => Objects::S3(
            S3::new(
                &setting(&secrets.s3, "endpoint"),
                &setting(&secrets.s3, "access_key"),
                &setting(&secrets.s3, "secret_key"),
                &setting(&secrets.s3, "bucket"),
                false,
            )
            .await?,
        ),
        Storage::Azure => {
            let container = setting(&secrets.blob, "container");
            Objects::Azure(
                AzureBlob::new(
                    &setting(&secrets.blob, "url"),
                    if container.is_empty() {
                        "requara-bodies"
                    } else {
                        &container
                    },
                    &setting(&secrets.blob, "account_key"),
                    &|k| Some(getenv(k)),
                )
                .await
                .context("Azure Blob storage")?,
            )
        }
    };
    let services = crate::services::Services {
        objects: Some(Arc::new(objects)),
        runner: crate::runner::native::Runner::from_env(cfg.allow_private_network, getenv),
        smtp: crate::jobs::Smtp {
            addr: setting(smtp, "addr"),
            from: setting(smtp, "from"),
        },
        ask: crate::services::Ask {
            env: cfg.env.clone(),
            ..Default::default()
        },
        monitors: Default::default(),
    };
    let admin = admin::AdminInfo {
        audit_retention_days: cfg.audit_retention_days,
        smtp: smtp.get("addr").is_some_and(|a| !a.is_empty()),
        admin_sources,
    };
    let signin = Manager::new(providers, &cfg.frontend_url, key.into_bytes(), http);
    signin.warm_up();
    signin.warm_up_saml();
    Ok(AppState {
        pool,
        frontend_url: cfg.frontend_url.clone(),
        org_name: cfg.org_name.clone(),
        publisher_groups,
        admin_groups,
        admins,
        allowed_domains: cfg.allowed_domains.clone(),
        signin,
        admin,
        public_url: cfg.public_url.trim_end_matches('/').to_string(),
        hub: crate::events::Hub::new(),
        store: Some(Arc::new(store)),
        services,
    })
}

/// Adds the routes of every ported group.
pub fn mount(router: Router, state: Arc<AppState>) -> Router {
    // The routes themselves, for the MCP layer's read of what a change replaces and for the chat.
    let me: crate::http::mcpredact::Routes = Default::default();
    let routes = Router::new()
        .merge(version::routes())
        .merge(downloads::routes())
        .merge(signin::routes())
        .merge(login::routes())
        .merge(email::routes())
        .merge(saml::routes())
        .merge(account::routes())
        .merge(keys::routes())
        .merge(monitors::routes())
        .merge(admin::routes())
        .merge(audit::routes())
        .merge(scim::routes())
        .merge(mocks::routes())
        .merge(workspaces::routes())
        .merge(environments::routes())
        .merge(collections::routes())
        .merge(versions::routes())
        .merge(item_versions::routes())
        .merge(requests::routes())
        .merge(send::routes())
        .merge(runs::routes())
        .merge(history::routes())
        .merge(cookies::routes())
        .merge(oauth2::routes())
        .layer(axum::middleware::from_fn_with_state(
            (state.clone(), me.clone()),
            crate::http::mcp::audit_layer,
        ))
        .merge(apis::routes())
        .merge(apis_source::routes())
        .merge(import_export::routes())
        .merge(ask::routes(me.clone()))
        .with_state(state);
    let _ = me.set(routes.clone());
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
    pool: &sqlx::PgPool,
    method: &Method,
    path: &str,
    headers: &HeaderMap,
) -> Result<identify::Principal, Response> {
    let refuse = |(status, msg): identify::Refusal| http_error(status, &msg);
    let mut p = identify::identify(pool, headers, method, path)
        .await
        .map_err(refuse)?;
    if p.kind == "token" {
        return Err(http_error(
            axum::http::StatusCode::FORBIDDEN,
            "Admin tokens work only with /api/admin and /scim/v2",
        ));
    }
    workspace::resolve_workspace(pool, &mut p, headers, identify::no_workspace_ok(path))
        .await
        .map_err(refuse)?;
    crate::http::mcp::let_in(&p);
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admins_add_up_from_every_source() {
        let got = parse_admins(&[
            ("env", "Ana@Acme.com, ops@acme.com"),
            ("file", "# comment\nana@acme.com\nnew@acme.com ok@x.io"),
        ])
        .unwrap();
        assert_eq!(
            got,
            ["ana@acme.com", "ops@acme.com", "new@acme.com", "ok@x.io"]
        );
        assert!(parse_admins(&[("env", "nobody")]).is_err());
    }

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
