//! The instance admin API (internal/api/admin.go): /api/admin/* (users, invites, workspaces,
//! members, directory, settings, history purge, admin tokens, overview) and GET /api/instance.
//! Instance admins come from the server's configuration; nothing here can make someone an
//! admin. Callers are admins with a session, or admin tokens; API keys never work here.
//!
//! JSON that Go writes from a map has its keys sorted; the maps here are written the same way
//! (smap), and the structs keep their declared order.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, Path, RawQuery, State},
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{MethodFilter, on},
};
use rand::Rng;
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use sqlx::{Row, postgres::PgRow};

use super::gofields::{Fields, read_object};
use super::{AppState, authenticate, go_time, remote_addr, slug, user_agent};
use crate::http::{
    audit::{self, AuditEntry},
    body::MAX_JSON_BODY,
    errors::{http_error, server_error, write_json},
    guards,
    identify::{self, Principal, hash_token},
};
use crate::jobs::{args::KIND_EMAIL, queue};

/// What the admin console shows that only the server's own configuration decides, beyond what
/// AppState already holds (Go's cfg).
#[derive(Debug, Clone, Default)]
pub struct AdminInfo {
    /// REQUARA_AUDIT_RETENTION_DAYS (0 keeps the log forever).
    pub audit_retention_days: i64,
    /// Whether SMTP is set up: invites are emailed.
    pub smtp: bool,
    /// Where the admin list came from: (kind, name) with kind env, file or openbao.
    pub admin_sources: Vec<(String, String)>,
    /// The S3 storage the request history keeps large bodies in.
    pub s3: Option<S3Config>,
}

#[derive(Debug, Clone)]
pub struct S3Config {
    pub endpoint: String,
    pub access_key: String,
    pub secret_key: String,
    pub bucket: String,
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/admin/overview", on(MethodFilter::GET, overview))
        .route("/api/admin/users", on(MethodFilter::GET, users))
        .route(
            "/api/admin/users/{id}",
            on(MethodFilter::GET, user).on(MethodFilter::DELETE, delete_user),
        )
        .route(
            "/api/admin/users/{id}/deactivate",
            on(MethodFilter::POST, deactivate_user),
        )
        .route(
            "/api/admin/users/{id}/reactivate",
            on(MethodFilter::POST, reactivate_user),
        )
        .route(
            "/api/admin/users/{id}/signout",
            on(MethodFilter::POST, sign_out_user),
        )
        .route(
            "/api/admin/invites",
            on(MethodFilter::GET, invites).on(MethodFilter::POST, invite),
        )
        .route(
            "/api/admin/invites/{id}",
            on(MethodFilter::DELETE, revoke_invite),
        )
        .route(
            "/api/admin/workspaces",
            on(MethodFilter::GET, workspaces).on(MethodFilter::POST, create_workspace_route),
        )
        .route(
            "/api/admin/workspaces/{id}",
            on(MethodFilter::PATCH, update_workspace).on(MethodFilter::DELETE, delete_workspace),
        )
        .route(
            "/api/admin/workspaces/{id}/members",
            on(MethodFilter::GET, workspace_members),
        )
        .route(
            "/api/admin/workspaces/{id}/members/{user_id}",
            on(MethodFilter::PUT, set_member).on(MethodFilter::DELETE, remove_member),
        )
        .route("/api/admin/directory", on(MethodFilter::GET, directory))
        .route(
            "/api/admin/settings",
            on(MethodFilter::GET, get_settings).on(MethodFilter::PUT, put_settings),
        )
        .route(
            "/api/admin/history/purge",
            on(MethodFilter::POST, purge_history),
        )
        .route(
            "/api/admin/tokens",
            on(MethodFilter::GET, tokens).on(MethodFilter::POST, create_token),
        )
        .route(
            "/api/admin/tokens/{id}",
            on(MethodFilter::DELETE, revoke_token),
        )
        .route("/api/instance", on(MethodFilter::GET, instance))
}

// ----- shared by the admin, audit and SCIM routes -----

/// A caller let in by Go's adminOnly, with what an audit row needs about the request.
pub(super) struct Call {
    pub p: Principal,
    ip: String,
    ua: String,
}

impl Call {
    /// Go's s.audit with this caller as the actor.
    pub async fn audit(&self, s: &AppState, e: AuditEntry) {
        audit::write(&s.pool, None, Some(&self.p), &self.ip, &self.ua, e).await;
    }

    /// Several rows, written in the order given.
    pub async fn audit_many(&self, s: &AppState, rows: Vec<AuditEntry>) {
        audit::write_many(&s.pool, None, Some(&self.p), &self.ip, &self.ua, rows).await;
    }
}

/// Go's adminOnly: instance admins through a session, or admin tokens.
pub(super) async fn admin_call(
    s: &AppState,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    peer: SocketAddr,
) -> Result<Call, Response> {
    let refuse = |(status, msg): identify::Refusal| http_error(status, &msg);
    let p = identify::identify(&s.pool, headers, method, uri.path())
        .await
        .map_err(refuse)?;
    guards::admin_only(&p).map_err(refuse)?;
    Ok(Call {
        p,
        ip: remote_addr(headers, Some(peer)),
        ua: user_agent(headers),
    })
}

/// The SQL that formats a timestamp column for go_time.
pub(super) fn ts(col: &str) -> String {
    format!("to_char({col} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US')")
}

pub(super) fn tsv(r: &PgRow, c: &str) -> Result<String, sqlx::Error> {
    Ok(go_time(&r.try_get::<String, _>(c)?))
}

pub(super) fn tsn(r: &PgRow, c: &str) -> Result<Option<String>, sqlx::Error> {
    Ok(r.try_get::<Option<String>, _>(c)?.map(|v| go_time(&v)))
}

/// A Go map[string]any as JSON: the keys sorted.
pub(super) fn smap(pairs: Vec<(&str, Value)>) -> Value {
    let mut pairs = pairs;
    pairs.sort_by(|a, b| a.0.cmp(b.0));
    Value::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// Go's json for a decoded map[string]any: every object's keys sorted, a whole number without
/// a fraction.
pub(super) fn deep_sorted(v: Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<String> = m.keys().cloned().collect();
            keys.sort();
            let mut out = Map::new();
            let mut m = m;
            for k in keys {
                if let Some(v) = m.remove(&k) {
                    out.insert(k, deep_sorted(v));
                }
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.into_iter().map(deep_sorted).collect()),
        Value::Number(n) => match n.as_f64() {
            Some(f) if !n.is_i64() && !n.is_u64() && f.fract() == 0.0 && f.abs() < 1e15 => {
                json!(f as i64)
            }
            _ => Value::Number(n),
        },
        v => v,
    }
}

async fn body_object(body: Body, go_type: &str) -> Result<Map<String, Value>, Response> {
    let bytes = super::account::read_body(body).await?;
    match read_object(&bytes, MAX_JSON_BODY, go_type) {
        Ok(m) => Ok(m.unwrap_or_default()),
        Err((status, msg)) => Err(http_error(status, &msg)),
    }
}

fn bad(msg: &str) -> Response {
    http_error(StatusCode::BAD_REQUEST, msg)
}

fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

fn entry(action: &str, target_type: &str, target_id: &str, target_label: &str) -> AuditEntry {
    AuditEntry {
        action: action.into(),
        target_type: target_type.into(),
        target_id: target_id.into(),
        target_label: target_label.into(),
        ..Default::default()
    }
}

fn details(pairs: Vec<(&str, Value)>) -> Map<String, Value> {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

macro_rules! admin {
    ($s:expr, $method:expr, $uri:expr, $headers:expr, $peer:expr) => {
        match admin_call(&$s, &$method, &$uri, &$headers, $peer).await {
            Ok(c) => c,
            Err(r) => return r,
        }
    };
}

// ----- overview -----

#[derive(Serialize)]
struct Counts {
    users: i64,
    #[serde(rename = "activeUsers30d")]
    active_users: i64,
    deactivated: i64,
    admins: i64,
    workspaces: i64,
    apis: i64,
    requests: i64,
    #[serde(rename = "sends24h")]
    sends_24h: i64,
    #[serde(rename = "pendingInvites")]
    invites: i64,
    #[serde(rename = "activeSessions")]
    sessions: i64,
    #[serde(rename = "signIns24h")]
    sign_ins_24h: i64,
    #[serde(rename = "failedSignIns24h")]
    failed_logins: i64,
}

#[derive(Serialize)]
struct Prov {
    id: String,
    name: String,
    #[serde(rename = "type")]
    kind: String,
    public: bool,
    #[serde(rename = "trustEmail")]
    trust_email: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    issuer: String,
    #[serde(rename = "allowedOrgs", skip_serializing_if = "String::is_empty")]
    orgs: String,
}

/// A Go slice as JSON: null when it is nil, which here is empty.
fn list_or_null<T: Serialize>(v: &[T]) -> Value {
    if v.is_empty() {
        Value::Null
    } else {
        serde_json::to_value(v).unwrap_or(Value::Null)
    }
}

/// Go's serverInfo: the configuration admins can see but only change on the server.
fn server_info(s: &AppState) -> Value {
    let providers: Vec<Prov> = s
        .signin
        .providers()
        .iter()
        .filter_map(|i| s.signin.info(&i.id))
        .map(|p| Prov {
            id: p.id.clone(),
            name: p.name.clone(),
            kind: p.kind.clone(),
            public: p.public(),
            trust_email: p.trust_email,
            issuer: p.issuer.clone(),
            orgs: p.allowed_orgs.join(", "),
        })
        .collect();
    // Go's SAMLProviders: where each SAML provider's identity provider is pointed.
    let saml: Vec<Value> = s
        .signin
        .providers()
        .iter()
        .filter_map(|i| s.signin.info(&i.id))
        .filter(|p| p.kind == "saml")
        .map(|p| {
            let meta = format!("{}/auth/saml/{}/metadata", s.frontend_url, p.id);
            json!({
                "id": p.id,
                "name": p.name,
                "entityId": if p.saml_entity_id.is_empty() { meta.clone() } else { p.saml_entity_id.clone() },
                "acsUrl": format!("{}/auth/saml/{}/acs", s.frontend_url, p.id),
                "metadataUrl": meta,
            })
        })
        .collect();
    let sources: Vec<Value> = s
        .admin
        .admin_sources
        .iter()
        .map(|(k, n)| json!({"kind": k, "name": n}))
        .collect();
    smap(vec![
        ("version", json!(super::version::VERSION)),
        ("org", json!(s.org_name)),
        ("url", json!(s.frontend_url)),
        ("providers", list_or_null(&providers)),
        ("saml", list_or_null(&saml)),
        (
            "oauthCallback",
            json!(format!("{}/auth/callback", s.frontend_url)),
        ),
        ("allowedDomains", list_or_null(&s.allowed_domains)),
        ("admins", list_or_null(&s.admins)),
        ("adminSources", list_or_null(&sources)),
        ("adminGroups", list_or_null(&s.admin_groups)),
        ("publisherGroups", list_or_null(&s.publisher_groups)),
        ("smtp", json!(s.admin.smtp)),
        ("auditRetentionDays", json!(s.admin.audit_retention_days)),
        ("scimUrl", json!(format!("{}/scim/v2", s.frontend_url))),
    ])
}

async fn overview(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let _call = admin!(s, method, uri, headers, peer);
    let row = sqlx::query(
        "SELECT
        (SELECT count(*) FROM users),
        (SELECT count(*) FROM users WHERE last_login_at > now() - interval '30 days' AND disabled_at IS NULL),
        (SELECT count(*) FROM users WHERE disabled_at IS NOT NULL),
        (SELECT count(*) FROM users WHERE is_admin),
        (SELECT count(*) FROM workspaces),
        (SELECT count(*) FROM apis),
        (SELECT count(*) FROM requests),
        (SELECT count(*) FROM history WHERE created_at > now() - interval '24 hours'),
        (SELECT count(*) FROM invites),
        (SELECT count(*) FROM sessions WHERE expires_at > now()),
        (SELECT count(*) FROM audit_events WHERE action = 'auth.signin' AND outcome = 'success' AND at > now() - interval '24 hours'),
        (SELECT count(*) FROM audit_events WHERE action = 'auth.signin' AND outcome = 'failure' AND at > now() - interval '24 hours')",
    )
    .fetch_one(&s.pool)
    .await;
    let row = match row {
        Ok(r) => r,
        Err(e) => return server_error(&e),
    };
    let n = |i: usize| row.try_get::<i64, _>(i).unwrap_or(0);
    let counts = Counts {
        users: n(0),
        active_users: n(1),
        deactivated: n(2),
        admins: n(3),
        workspaces: n(4),
        apis: n(5),
        requests: n(6),
        sends_24h: n(7),
        invites: n(8),
        sessions: n(9),
        sign_ins_24h: n(10),
        failed_logins: n(11),
    };
    write_json(
        StatusCode::OK,
        &smap(vec![
            ("counts", serde_json::to_value(&counts).unwrap_or_default()),
            ("server", server_info(&s)),
        ]),
    )
}

// ----- users -----

#[derive(Serialize)]
struct AdminUser {
    id: String,
    name: String,
    email: String,
    username: String,
    provider: String,
    #[serde(rename = "emailVerified")]
    email_verified: bool,
    #[serde(rename = "isAdmin")]
    is_admin: bool,
    #[serde(rename = "disabledAt")]
    disabled_at: Option<String>,
    #[serde(rename = "createdAt")]
    created_at: String,
    #[serde(rename = "lastLoginAt")]
    last_login_at: String,
    workspaces: i32,
    sessions: i32,
    #[serde(rename = "directoryActive")]
    directory: Option<bool>,
}

fn admin_user_cols() -> String {
    format!(
        "u.id, u.name, u.email, u.username, u.provider, u.email_verified, u.is_admin, {} AS disabled, {} AS created, {} AS login,
        (SELECT count(*) FROM members m WHERE m.user_id = u.id)::int AS workspaces,
        (SELECT count(*) FROM sessions x WHERE x.user_id = u.id AND x.expires_at > now())::int AS sessions,
        (SELECT d.active FROM directory_users d WHERE lower(d.email) = lower(u.email) ORDER BY d.active DESC LIMIT 1) AS directory",
        ts("u.disabled_at"),
        ts("u.created_at"),
        ts("u.last_login_at")
    )
}

fn admin_user_from(r: &PgRow) -> Result<AdminUser, sqlx::Error> {
    Ok(AdminUser {
        id: r.try_get("id")?,
        name: r.try_get("name")?,
        email: r.try_get("email")?,
        username: r.try_get("username")?,
        provider: r.try_get("provider")?,
        email_verified: r.try_get("email_verified")?,
        is_admin: r.try_get("is_admin")?,
        disabled_at: tsn(r, "disabled")?,
        created_at: tsv(r, "created")?,
        last_login_at: tsv(r, "login")?,
        workspaces: r.try_get("workspaces")?,
        sessions: r.try_get("sessions")?,
        directory: r.try_get("directory")?,
    })
}

/// Go's url.Values.Get on a raw query.
pub(super) fn query_get(raw: &Option<String>, key: &str) -> String {
    url::form_urlencoded::parse(raw.as_deref().unwrap_or("").as_bytes())
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

async fn users(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let _call = admin!(s, method, uri, headers, peer);
    let filter = match query_get(&raw, "status").as_str() {
        "active" => "u.disabled_at IS NULL",
        "deactivated" => "u.disabled_at IS NOT NULL",
        "admins" => "u.is_admin",
        _ => "true",
    };
    let q = query_get(&raw, "q").trim().to_string();
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {} FROM users u
        WHERE {filter} AND ($1 = '' OR u.name ILIKE '%'||$1||'%' OR u.email ILIKE '%'||$1||'%')
        ORDER BY u.is_admin DESC, lower(u.name) LIMIT 1000",
        admin_user_cols()
    )))
    .bind(&q)
    .fetch_all(&s.pool)
    .await;
    match rows.and_then(|rows| {
        rows.iter()
            .map(admin_user_from)
            .collect::<Result<Vec<_>, _>>()
    }) {
        Ok(out) => write_json(StatusCode::OK, &out),
        Err(e) => server_error(&e),
    }
}

#[derive(Serialize)]
struct Membership {
    #[serde(rename = "workspaceId")]
    workspace_id: String,
    name: String,
    role: String,
}

#[derive(Serialize)]
struct SessionRow {
    device: String,
    ip: String,
    #[serde(rename = "createdAt")]
    created: String,
    #[serde(rename = "lastSeenAt")]
    last_seen: String,
}

async fn user(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let _call = admin!(s, method, uri, headers, peer);
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {} FROM users u WHERE u.id = $1",
        admin_user_cols()
    )))
    .bind(&id)
    .fetch_one(&s.pool)
    .await
    .and_then(|r| admin_user_from(&r));
    let u = match row {
        Ok(u) => u,
        Err(_) => return http_error(StatusCode::NOT_FOUND, "No such user"),
    };
    let memberships: Vec<Membership> = sqlx::query(
        "SELECT w.id::text AS id, w.name, m.role FROM members m JOIN workspaces w ON w.id = m.workspace_id WHERE m.user_id = $1 ORDER BY w.name",
    )
    .bind(&u.id)
    .fetch_all(&s.pool)
    .await
    .map(|rows| {
        rows.iter()
            .filter_map(|r| {
                Some(Membership {
                    workspace_id: r.try_get("id").ok()?,
                    name: r.try_get("name").ok()?,
                    role: r.try_get("role").ok()?,
                })
            })
            .collect()
    })
    .unwrap_or_default();
    let sessions: Vec<SessionRow> = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT user_agent, ip, {} AS created, {} AS seen FROM sessions WHERE user_id = $1 AND expires_at > now() ORDER BY last_seen_at DESC",
        ts("created_at"),
        ts("last_seen_at")
    )))
    .bind(&u.id)
    .fetch_all(&s.pool)
    .await
    .map(|rows| {
        rows.iter()
            .filter_map(|r| {
                let ua: String = r.try_get("user_agent").ok()?;
                let device = if ua.starts_with("Requara Desktop") {
                    "Requara Desktop".to_string()
                } else {
                    super::keys::device(&ua)
                };
                Some(SessionRow {
                    device,
                    ip: r.try_get("ip").ok()?,
                    created: tsv(r, "created").ok()?,
                    last_seen: tsv(r, "seen").ok()?,
                })
            })
            .collect()
    })
    .unwrap_or_default();
    write_json(
        StatusCode::OK,
        &smap(vec![
            ("user", serde_json::to_value(&u).unwrap_or_default()),
            (
                "memberships",
                serde_json::to_value(&memberships).unwrap_or_default(),
            ),
            (
                "sessions",
                serde_json::to_value(&sessions).unwrap_or_default(),
            ),
        ]),
    )
}

/// Go's userTarget: the user an admin action is about. Admins are managed on the server, so
/// they can't be deactivated or deleted from here.
async fn user_target(
    s: &AppState,
    id: &str,
    allow_admin: bool,
) -> Result<(String, String), Response> {
    let row = sqlx::query("SELECT id, email, is_admin FROM users WHERE id = $1")
        .bind(id)
        .fetch_one(&s.pool)
        .await;
    let Ok(row) = row else {
        return Err(http_error(StatusCode::NOT_FOUND, "No such user"));
    };
    let uid: String = row.try_get("id").unwrap_or_default();
    let email: String = row.try_get("email").unwrap_or_default();
    let is_admin: bool = row.try_get("is_admin").unwrap_or(false);
    if is_admin && !allow_admin {
        return Err(bad(&format!(
            "{email} is an instance admin. Remove them from REQUARA_ADMIN_EMAILS on the server first."
        )));
    }
    Ok((uid, email))
}

async fn deactivate_user(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    let (id, email) = match user_target(&s, &id, false).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(e) =
        sqlx::query("UPDATE users SET disabled_at = COALESCE(disabled_at, now()) WHERE id = $1")
            .bind(&id)
            .execute(&s.pool)
            .await
    {
        return server_error(&e);
    }
    let _ = sqlx::query("DELETE FROM sessions WHERE user_id = $1")
        .bind(&id)
        .execute(&s.pool)
        .await;
    call.audit(&s, entry("user.deactivated", "user", &id, &email))
        .await;
    no_content()
}

async fn reactivate_user(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    let (id, email) = match user_target(&s, &id, true).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(e) = sqlx::query("UPDATE users SET disabled_at = NULL WHERE id = $1")
        .bind(&id)
        .execute(&s.pool)
        .await
    {
        return server_error(&e);
    }
    call.audit(&s, entry("user.reactivated", "user", &id, &email))
        .await;
    no_content()
}

async fn sign_out_user(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    let (id, email) = match user_target(&s, &id, true).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let n = match sqlx::query("DELETE FROM sessions WHERE user_id = $1")
        .bind(&id)
        .execute(&s.pool)
        .await
    {
        Ok(r) => r.rows_affected(),
        Err(e) => return server_error(&e),
    };
    let mut e = entry("user.signed_out", "user", &id, &email);
    e.details = details(vec![("sessions", json!(n))]);
    call.audit(&s, e).await;
    write_json(StatusCode::OK, &json!({"signedOut": n}))
}

/// Removes the account, its sessions, keys and history. Workspace content they created stays.
async fn delete_user(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    let (id, email) = match user_target(&s, &id, false).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(e) = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(&id)
        .execute(&s.pool)
        .await
    {
        return server_error(&e);
    }
    call.audit(&s, entry("user.deleted", "user", &id, &email))
        .await;
    no_content()
}

// ----- invites -----

#[derive(Serialize)]
struct AdminInvite {
    id: String,
    email: String,
    role: String,
    #[serde(rename = "workspaceId")]
    workspace_id: String,
    workspace: String,
    #[serde(rename = "invitedBy")]
    invited_by: String,
    #[serde(rename = "createdAt")]
    created_at: String,
}

async fn invites(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let _call = admin!(s, method, uri, headers, peer);
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT i.id::text AS id, i.email, i.role, w.id::text AS ws, w.name, COALESCE(u.email, '') AS by, {} AS created
        FROM invites i JOIN workspaces w ON w.id = i.workspace_id LEFT JOIN users u ON u.id = i.invited_by
        ORDER BY i.created_at DESC",
        ts("i.created_at")
    )))
    .fetch_all(&s.pool)
    .await;
    let out = rows.and_then(|rows| {
        rows.iter()
            .map(|r| {
                Ok(AdminInvite {
                    id: r.try_get("id")?,
                    email: r.try_get("email")?,
                    role: r.try_get("role")?,
                    workspace_id: r.try_get("ws")?,
                    workspace: r.try_get("name")?,
                    invited_by: r.try_get("by")?,
                    created_at: tsv(r, "created")?,
                })
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()
    });
    match out {
        Ok(v) => write_json(StatusCode::OK, &v),
        Err(e) => server_error(&e),
    }
}

const INVITE_TYPE: &str = "struct { Emails []string \"json:\\\"emails\\\"\"; Email string \"json:\\\"email\\\"\"; WorkspaceID string \"json:\\\"workspaceId\\\"\"; Role string \"json:\\\"role\\\"\" }";

/// Invites someone to a workspace, emailing them when SMTP is set up. The sign-in link is
/// returned so it can be shared another way.
async fn invite(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    let obj = match body_object(body, INVITE_TYPE).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    let f = Fields::new(&obj, "", "");
    let parsed = (|| -> Result<_, String> {
        Ok((
            f.strings("emails")?.unwrap_or_default(),
            f.string("email")?.unwrap_or_default(),
            f.string("workspaceId")?.unwrap_or_default(),
            f.string("role")?.unwrap_or_default(),
        ))
    })();
    let (mut raw_emails, email, workspace_id, mut role) = match parsed {
        Ok(v) => v,
        Err(m) => return bad(&m),
    };
    if !email.is_empty() {
        raw_emails.push(email);
    }
    if role.is_empty() {
        role = "editor".into();
    }
    if !["owner", "editor", "viewer"].contains(&role.as_str()) {
        return bad("Role must be owner, editor or viewer");
    }
    let mut emails: Vec<String> = Vec::new();
    for e in &raw_emails {
        for one in e.split([',', ' ', '\n', ';']).filter(|p| !p.is_empty()) {
            let one = one.trim().to_lowercase();
            match one.find('@') {
                Some(at) if at > 0 && at != one.len() - 1 => {}
                _ => return bad(&format!("{one} is not an email address")),
            }
            if !emails.contains(&one) {
                emails.push(one);
            }
        }
    }
    if emails.is_empty() {
        return bad("Enter at least one email address");
    }
    let ws_name: Option<String> =
        sqlx::query_scalar("SELECT name FROM workspaces WHERE id::text = $1")
            .bind(&workspace_id)
            .fetch_optional(&s.pool)
            .await
            .ok()
            .flatten();
    let Some(ws_name) = ws_name else {
        return bad("Pick a workspace");
    };
    let by: Option<String> = (call.p.kind == "user").then(|| call.p.user_id.clone());
    let link = format!("{}/signin", s.frontend_url);
    let result: Result<(), Response> = async {
        let mut tx = s.pool.begin().await.map_err(|e| server_error(&e))?;
        for email in &emails {
            sqlx::query(
                "INSERT INTO invites (workspace_id, email, role, invited_by) VALUES ($1::uuid,$2,$3,$4)
                 ON CONFLICT (workspace_id, email) DO UPDATE SET role = $3",
            )
            .bind(&workspace_id)
            .bind(email)
            .bind(&role)
            .bind(&by)
            .execute(&mut *tx)
            .await
            .map_err(|e| server_error(&e))?;
            // Someone who already has an account joins right away.
            let _ = sqlx::query(
                "INSERT INTO members (workspace_id, user_id, role)
                 SELECT $1::uuid, id, $3 FROM users WHERE lower(email) = $2
                 ON CONFLICT (workspace_id, user_id) DO NOTHING",
            )
            .bind(&workspace_id)
            .bind(email)
            .bind(&role)
            .execute(&mut *tx)
            .await;
            if s.admin.smtp {
                let mail = crate::jobs::EmailArgs {
                    to: email.clone(),
                    subject: format!("You're invited to {ws_name} on Requara"),
                    body: format!(
                        "You've been invited to the {ws_name} workspace of {} on Requara.\n\nSign in with {email}: {link}\n",
                        s.org_name
                    ),
                };
                queue::insert(&mut *tx, KIND_EMAIL, &mail)
                    .await
                    .map_err(|e| server_error(&format!("{e:#}")))?;
            }
        }
        tx.commit().await.map_err(|e| server_error(&e))
    }
    .await;
    if let Err(r) = result {
        return r;
    }
    let rows: Vec<AuditEntry> = emails
        .iter()
        .map(|email| {
            let mut e = entry("invite.created", "invite", "", email);
            e.workspace_id = workspace_id.clone();
            e.details = details(vec![("role", json!(role)), ("workspace", json!(ws_name))]);
            e
        })
        .collect();
    call.audit_many(&s, rows).await;
    write_json(
        StatusCode::CREATED,
        &smap(vec![
            ("invited", json!(emails)),
            ("link", json!(link)),
            ("emailed", json!(s.admin.smtp)),
        ]),
    )
}

async fn revoke_invite(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    let row = sqlx::query(
        "DELETE FROM invites WHERE id::text = $1 RETURNING email, workspace_id::text AS ws",
    )
    .bind(&id)
    .fetch_one(&s.pool)
    .await;
    let Ok(row) = row else {
        return http_error(StatusCode::NOT_FOUND, "No such invite");
    };
    let mut e = entry(
        "invite.revoked",
        "invite",
        "",
        &row.try_get::<String, _>("email").unwrap_or_default(),
    );
    e.workspace_id = row.try_get("ws").unwrap_or_default();
    call.audit(&s, e).await;
    no_content()
}

// ----- workspaces -----

#[derive(Serialize)]
struct AdminWorkspace {
    id: String,
    name: String,
    slug: String,
    #[serde(rename = "autoJoin")]
    auto_join: bool,
    members: i32,
    owners: i32,
    apis: i32,
    requests: i32,
    invites: i32,
    #[serde(rename = "createdAt")]
    created_at: String,
}

async fn workspaces(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let _call = admin!(s, method, uri, headers, peer);
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT w.id::text AS id, w.name, w.slug, w.auto_join,
               (SELECT count(*) FROM members m WHERE m.workspace_id = w.id)::int AS members,
               (SELECT count(*) FROM members m WHERE m.workspace_id = w.id AND m.role = 'owner')::int AS owners,
               (SELECT count(*) FROM apis a WHERE a.workspace_id = w.id)::int AS apis,
               (SELECT count(*) FROM requests q WHERE q.workspace_id = w.id)::int AS requests,
               (SELECT count(*) FROM invites i WHERE i.workspace_id = w.id)::int AS invites,
               {} AS created
        FROM workspaces w ORDER BY lower(w.name)",
        ts("w.created_at")
    )))
    .fetch_all(&s.pool)
    .await;
    let out = rows.and_then(|rows| {
        rows.iter()
            .map(|r| {
                Ok(AdminWorkspace {
                    id: r.try_get("id")?,
                    name: r.try_get("name")?,
                    slug: r.try_get("slug")?,
                    auto_join: r.try_get("auto_join")?,
                    members: r.try_get("members")?,
                    owners: r.try_get("owners")?,
                    apis: r.try_get("apis")?,
                    requests: r.try_get("requests")?,
                    invites: r.try_get("invites")?,
                    created_at: tsv(r, "created")?,
                })
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()
    });
    match out {
        Ok(v) => write_json(StatusCode::OK, &v),
        Err(e) => server_error(&e),
    }
}

/// Go's createWorkspace: a workspace with a unique slug and, when owner is set, that user as
/// its owner.
pub(super) async fn create_workspace(
    s: &AppState,
    name: &str,
    auto_join: bool,
    owner: &str,
) -> Result<String, sqlx::Error> {
    let base = slug::slug_or(name, "workspace");
    let mut tx = s.pool.begin().await?;
    let mut made: Option<String> = None;
    for _ in 0..slug::TRIES {
        let taken: Vec<String> =
            sqlx::query_scalar("SELECT slug FROM workspaces WHERE starts_with(slug, $1)")
                .bind(&base)
                .fetch_all(&mut *tx)
                .await?;
        made = sqlx::query_scalar(
            "INSERT INTO workspaces (name, slug, auto_join) VALUES ($1, $2, $3)
             ON CONFLICT (slug) DO NOTHING RETURNING id::text",
        )
        .bind(name)
        .bind(slug::free(&base, &taken))
        .bind(auto_join)
        .fetch_optional(&mut *tx)
        .await?;
        if made.is_some() {
            break;
        }
    }
    let id = made.ok_or_else(|| slug::none_free(&base))?;
    if !owner.is_empty() {
        sqlx::query(
            "INSERT INTO members (workspace_id, user_id, role) VALUES ($1::uuid, $2, 'owner')",
        )
        .bind(&id)
        .bind(owner)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(id)
}

const CREATE_WS_TYPE: &str = "struct { Name string \"json:\\\"name\\\"\"; AutoJoin bool \"json:\\\"autoJoin\\\"\"; OwnerEmail string \"json:\\\"ownerEmail\\\"\" }";

async fn create_workspace_route(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    let obj = match body_object(body, CREATE_WS_TYPE).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    let f = Fields::new(&obj, "", "");
    let parsed = (|| -> Result<_, String> {
        Ok((
            f.string("name")?.unwrap_or_default(),
            f.boolean("autoJoin")?.unwrap_or(false),
            f.string("ownerEmail")?.unwrap_or_default(),
        ))
    })();
    let (name, auto_join, owner_email) = match parsed {
        Ok(v) => v,
        Err(m) => return bad(&m),
    };
    let name = name.trim().to_string();
    if name.is_empty() || name.len() > 80 {
        return bad("Give the workspace a name (up to 80 characters)");
    }
    let mut owner = String::new();
    if !owner_email.is_empty() {
        let found: Option<String> = sqlx::query_scalar(
            "SELECT id FROM users WHERE lower(email) = lower($1) AND disabled_at IS NULL ORDER BY last_login_at DESC LIMIT 1",
        )
        .bind(&owner_email)
        .fetch_optional(&s.pool)
        .await
        .ok()
        .flatten();
        match found {
            Some(id) => owner = id,
            None => {
                return bad(&format!(
                    "{owner_email} hasn't signed in yet. Create the workspace, then invite them as owner."
                ));
            }
        }
    }
    let id = match create_workspace(&s, &name, auto_join, &owner).await {
        Ok(id) => id,
        Err(e) => return server_error(&e),
    };
    let mut e = entry("workspace.created", "workspace", &id, &name);
    e.workspace_id = id.clone();
    e.details = details(vec![
        ("autoJoin", json!(auto_join)),
        ("owner", json!(owner_email)),
    ]);
    call.audit(&s, e).await;
    write_json(StatusCode::CREATED, &json!({"id": id}))
}

const UPDATE_WS_TYPE: &str =
    "struct { Name *string \"json:\\\"name\\\"\"; AutoJoin *bool \"json:\\\"autoJoin\\\"\" }";

async fn update_workspace(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    let obj = match body_object(body, UPDATE_WS_TYPE).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    let f = Fields::new(&obj, "", "");
    let parsed = (|| -> Result<_, String> { Ok((f.string("name")?, f.boolean("autoJoin")?)) })();
    let (name, auto_join) = match parsed {
        Ok(v) => v,
        Err(m) => return bad(&m),
    };
    let name = name.map(|n| n.trim().to_string());
    if let Some(n) = &name
        && (n.is_empty() || n.len() > 80)
    {
        return bad("Give the workspace a name (up to 80 characters)");
    }
    let updated: Option<String> = sqlx::query_scalar(
        "UPDATE workspaces SET name = COALESCE($2, name), auto_join = COALESCE($3, auto_join)
         WHERE id::text = $1 RETURNING name",
    )
    .bind(&id)
    .bind(&name)
    .bind(auto_join)
    .fetch_optional(&s.pool)
    .await
    .ok()
    .flatten();
    let Some(label) = updated else {
        return http_error(StatusCode::NOT_FOUND, "No such workspace");
    };
    let mut changes = Map::new();
    if let Some(n) = &name {
        changes.insert("name".into(), json!(n));
    }
    if let Some(a) = auto_join {
        changes.insert("autoJoin".into(), json!(a));
    }
    let mut e = entry("workspace.updated", "workspace", &id, &label);
    e.workspace_id = id.clone();
    e.details = changes;
    call.audit(&s, e).await;
    no_content()
}

async fn delete_workspace(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    let name: Option<String> =
        sqlx::query_scalar("DELETE FROM workspaces WHERE id::text = $1 RETURNING name")
            .bind(&id)
            .fetch_optional(&s.pool)
            .await
            .ok()
            .flatten();
    let Some(name) = name else {
        return http_error(StatusCode::NOT_FOUND, "No such workspace");
    };
    call.audit(&s, entry("workspace.deleted", "workspace", &id, &name))
        .await;
    no_content()
}

#[derive(Serialize)]
struct WsMember {
    #[serde(rename = "userId")]
    user_id: String,
    name: String,
    email: String,
    role: String,
    disabled: bool,
    since: String,
}

async fn workspace_members(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let _call = admin!(s, method, uri, headers, peer);
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT u.id, u.name, u.email, m.role, u.disabled_at IS NOT NULL AS disabled, {} AS since
        FROM members m JOIN users u ON u.id = m.user_id WHERE m.workspace_id::text = $1
        ORDER BY CASE m.role WHEN 'owner' THEN 0 WHEN 'editor' THEN 1 ELSE 2 END, lower(u.name)",
        ts("m.created_at")
    )))
    .bind(&id)
    .fetch_all(&s.pool)
    .await;
    let out = rows.and_then(|rows| {
        rows.iter()
            .map(|r| {
                Ok(WsMember {
                    user_id: r.try_get("id")?,
                    name: r.try_get("name")?,
                    email: r.try_get("email")?,
                    role: r.try_get("role")?,
                    disabled: r.try_get("disabled")?,
                    since: tsv(r, "since")?,
                })
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()
    });
    match out {
        Ok(v) => write_json(StatusCode::OK, &v),
        Err(e) => server_error(&e),
    }
}

pub(super) const BAD_ROLE: &str = "Role must be owner, editor or viewer";
const LAST_OWNER: &str = "A workspace needs at least one owner. Make someone else owner first.";

/// Go's keepAnOwner: refuses to demote or remove a workspace's last owner.
pub(super) async fn keep_an_owner(
    s: &AppState,
    ws: &str,
    user_id: &str,
) -> Result<(), &'static str> {
    let row = sqlx::query(
        "SELECT EXISTS (SELECT 1 FROM members WHERE workspace_id::text = $1 AND user_id = $2 AND role = 'owner') AS is_owner,
         (SELECT count(*) FROM members WHERE workspace_id::text = $1 AND role = 'owner') AS owners",
    )
    .bind(ws)
    .bind(user_id)
    .fetch_one(&s.pool)
    .await;
    if let Ok(row) = row {
        let is_owner: bool = row.try_get("is_owner").unwrap_or(false);
        let owners: i64 = row.try_get("owners").unwrap_or(0);
        if is_owner && owners <= 1 {
            return Err(LAST_OWNER);
        }
    }
    Ok(())
}

const SET_MEMBER_TYPE: &str = "struct { Role string \"json:\\\"role\\\"\" }";

async fn set_member(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path((ws, uid)): Path<(String, String)>,
    body: Body,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    let obj = match body_object(body, SET_MEMBER_TYPE).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    let role = match Fields::new(&obj, "", "").string("role") {
        Ok(v) => v.unwrap_or_default(),
        Err(m) => return bad(&m),
    };
    let email: Option<String> = sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
        .bind(&uid)
        .fetch_optional(&s.pool)
        .await
        .ok()
        .flatten();
    let Some(email) = email else {
        return http_error(StatusCode::NOT_FOUND, "No such user");
    };
    if !["owner", "editor", "viewer"].contains(&role.as_str()) {
        return bad(BAD_ROLE);
    }
    if role != "owner"
        && let Err(m) = keep_an_owner(&s, &ws, &uid).await
    {
        return bad(m);
    }
    if let Err(e) = sqlx::query(
        "INSERT INTO members (workspace_id, user_id, role) VALUES ($1::uuid, $2, $3)
         ON CONFLICT (workspace_id, user_id) DO UPDATE SET role = $3",
    )
    .bind(&ws)
    .bind(&uid)
    .bind(&role)
    .execute(&s.pool)
    .await
    {
        return server_error(&e);
    }
    let mut e = entry("member.role_set", "user", &uid, &email);
    e.workspace_id = ws.clone();
    e.details = details(vec![("role", json!(role))]);
    call.audit(&s, e).await;
    no_content()
}

async fn remove_member(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path((ws, uid)): Path<(String, String)>,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    if let Err(m) = keep_an_owner(&s, &ws, &uid).await {
        return bad(m);
    }
    let email: Option<String> = sqlx::query_scalar(
        "DELETE FROM members m USING users u WHERE m.workspace_id::text = $1 AND m.user_id = $2 AND u.id = m.user_id
         RETURNING u.email",
    )
    .bind(&ws)
    .bind(&uid)
    .fetch_optional(&s.pool)
    .await
    .ok()
    .flatten();
    let Some(email) = email else {
        return http_error(StatusCode::NOT_FOUND, "Not a member");
    };
    let mut e = entry("member.removed", "user", &uid, &email);
    e.workspace_id = ws.clone();
    call.audit(&s, e).await;
    no_content()
}

// ----- the company directory (SCIM), for the console -----

async fn directory(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let _call = admin!(s, method, uri, headers, peer);
    let users = match super::scim::list_directory(&s).await {
        Ok(u) => u,
        Err(e) => return server_error(&e),
    };
    let out: Vec<Value> = users
        .iter()
        .map(|u| {
            let name = if u.name.trim().is_empty() {
                format!("{} {}", u.given_name, u.family_name)
            } else {
                u.name.clone()
            };
            smap(vec![
                ("id", json!(u.id)),
                ("userName", json!(u.user_name)),
                ("email", json!(u.email)),
                ("name", json!(name.trim())),
                ("active", json!(u.active)),
                ("externalId", json!(u.external_id)),
                ("updatedAt", json!(go_time(&u.updated))),
            ])
        })
        .collect();
    write_json(StatusCode::OK, &out)
}

// ----- admin tokens -----

#[derive(Serialize)]
struct AdminToken {
    id: String,
    name: String,
    prefix: String,
    last4: String,
    #[serde(rename = "createdBy")]
    created_by: String,
    #[serde(rename = "expiresAt")]
    expires_at: Option<String>,
    #[serde(rename = "lastUsedAt")]
    last_used_at: Option<String>,
    #[serde(rename = "revokedAt")]
    revoked_at: Option<String>,
    #[serde(rename = "createdAt")]
    created_at: String,
}

/// Go's sessionAdminOnly: admin tokens can't mint or revoke admin tokens.
fn session_admin_only(call: &Call) -> Result<(), Response> {
    if call.p.kind != "user" {
        return Err(http_error(
            StatusCode::FORBIDDEN,
            "Manage admin tokens from the admin console, signed in as an admin",
        ));
    }
    Ok(())
}

async fn tokens(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    if let Err(r) = session_admin_only(&call) {
        return r;
    }
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT t.id::text AS id, t.name, t.prefix, t.last4, COALESCE(u.email, '') AS by,
                {} AS expires, {} AS used, {} AS revoked, {} AS created
        FROM admin_tokens t LEFT JOIN users u ON u.id = t.created_by
        ORDER BY t.revoked_at NULLS FIRST, t.created_at DESC",
        ts("t.expires_at"),
        ts("t.last_used_at"),
        ts("t.revoked_at"),
        ts("t.created_at")
    )))
    .fetch_all(&s.pool)
    .await;
    let out = rows.and_then(|rows| {
        rows.iter()
            .map(|r| {
                Ok(AdminToken {
                    id: r.try_get("id")?,
                    name: r.try_get("name")?,
                    prefix: r.try_get("prefix")?,
                    last4: r.try_get("last4")?,
                    created_by: r.try_get("by")?,
                    expires_at: tsn(r, "expires")?,
                    last_used_at: tsn(r, "used")?,
                    revoked_at: tsn(r, "revoked")?,
                    created_at: tsv(r, "created")?,
                })
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()
    });
    match out {
        Ok(v) => write_json(StatusCode::OK, &v),
        Err(e) => server_error(&e),
    }
}

const CREATE_TOKEN_TYPE: &str = "struct { Name string \"json:\\\"name\\\"\"; ExpiresInDays int \"json:\\\"expiresInDays\\\"\" }";

const BASE62: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// Go's adminTokenPrefix and 32 base62 characters.
fn new_admin_token() -> String {
    let mut rng = rand::rng();
    let tail: String = (0..32)
        .map(|_| BASE62[rng.random_range(0..BASE62.len())] as char)
        .collect();
    format!("{}{tail}", identify::ADMIN_TOKEN_PREFIX)
}

async fn create_token(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    if let Err(r) = session_admin_only(&call) {
        return r;
    }
    let obj = match body_object(body, CREATE_TOKEN_TYPE).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    let f = Fields::new(&obj, "", "");
    let parsed = (|| -> Result<_, String> { Ok((f.string("name")?, f.int("expiresInDays")?)) })();
    let (name, days) = match parsed {
        Ok(v) => (v.0.unwrap_or_default().trim().to_string(), v.1.unwrap_or(0)),
        Err(m) => return bad(&m),
    };
    if name.is_empty() {
        return bad("Give the token a name, such as \"Okta SCIM\" or \"Terraform\"");
    }
    if !(0..=3650).contains(&days) {
        return bad("Expiry must be between 1 and 3650 days, or never");
    }
    let token = new_admin_token();
    let id: Result<String, _> = sqlx::query_scalar(
        "INSERT INTO admin_tokens (name, prefix, last4, hash, created_by, expires_at)
         VALUES ($1,$2,$3,$4,$5, CASE WHEN $6 > 0 THEN now() + make_interval(days => $6::int) END) RETURNING id::text",
    )
    .bind(&name)
    .bind(&token[..7])
    .bind(&token[token.len() - 4..])
    .bind(hash_token(&token))
    .bind(&call.p.user_id)
    .bind(days as i32)
    .fetch_one(&s.pool)
    .await;
    let id = match id {
        Ok(id) => id,
        Err(e) => return server_error(&e),
    };
    let mut e = entry("admin_token.created", "admin_token", &id, &name);
    e.details = details(vec![("expiresInDays", json!(days))]);
    call.audit(&s, e).await;
    // The full token is shown exactly once; only its hash is stored.
    write_json(
        StatusCode::CREATED,
        &smap(vec![("id", json!(id)), ("token", json!(token))]),
    )
}

async fn revoke_token(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    if let Err(r) = session_admin_only(&call) {
        return r;
    }
    let name: Option<String> = sqlx::query_scalar(
        "UPDATE admin_tokens SET revoked_at = COALESCE(revoked_at, now()) WHERE id::text = $1 RETURNING name",
    )
    .bind(&id)
    .fetch_optional(&s.pool)
    .await
    .ok()
    .flatten();
    let Some(name) = name else {
        return http_error(StatusCode::NOT_FOUND, "No such token");
    };
    call.audit(&s, entry("admin_token.revoked", "admin_token", &id, &name))
        .await;
    no_content()
}

// ----- runtime settings -----

/// The settings admins change from the console. Everything about sign-in and admins stays in
/// the server's environment.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Banner {
    pub enabled: bool,
    pub message: String,
    /// info | warning | danger
    pub level: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct InstanceSettings {
    pub banner: Banner,
    #[serde(rename = "historyEnabled")]
    pub history_enabled: bool,
    #[serde(rename = "allowWorkspaceCreation")]
    pub allow_workspace_creation: bool,
    /// How long old versions and deleted items are kept, in days; 0 keeps them for good.
    #[serde(rename = "versionRetentionDays")]
    pub version_retention_days: i64,
}

impl Default for InstanceSettings {
    fn default() -> Self {
        InstanceSettings {
            banner: Banner {
                enabled: false,
                message: String::new(),
                level: "info".into(),
            },
            history_enabled: true,
            allow_workspace_creation: true,
            version_retention_days: 90,
        }
    }
}

/// reflect's name of the struct, and the name Go uses for it in a field error.
const SETTINGS_TYPE: &str = "api.instanceSettings";
const SETTINGS_STRUCT: &str = "instanceSettings";
const BANNER_TYPE: &str = "struct { Enabled bool \"json:\\\"enabled\\\"\"; Message string \"json:\\\"message\\\"\"; Level string \"json:\\\"level\\\"\" }";

impl InstanceSettings {
    /// What Go's json.Unmarshal does over the settings it already holds: a field in the
    /// document replaces its value, the others stay. The first value of the wrong type is
    /// the error; every other field is still read.
    pub fn overlay(&mut self, doc: &Map<String, Value>) -> Result<(), String> {
        let mut first: Option<String> = None;
        let mut note = |r: Result<(), String>| {
            if let Err(m) = r {
                first.get_or_insert(m);
            }
        };
        let f = Fields::new(doc, SETTINGS_STRUCT, "");
        match f.get("banner") {
            None | Some(Value::Null) => {}
            Some(Value::Object(b)) => {
                let bf = Fields::new(b, "", "banner.");
                match bf.boolean("enabled") {
                    Ok(Some(v)) => self.banner.enabled = v,
                    Ok(None) => {}
                    Err(m) => note(Err(m)),
                }
                match bf.string("message") {
                    Ok(Some(v)) => self.banner.message = v,
                    Ok(None) => {}
                    Err(m) => note(Err(m)),
                }
                match bf.string("level") {
                    Ok(Some(v)) => self.banner.level = v,
                    Ok(None) => {}
                    Err(m) => note(Err(m)),
                }
            }
            Some(v) => note(Err(format!(
                "Invalid JSON: json: cannot unmarshal {} into Go struct field {SETTINGS_STRUCT}.banner of type {BANNER_TYPE}",
                super::gofields::kind(v)
            ))),
        }
        match f.boolean("historyEnabled") {
            Ok(Some(v)) => self.history_enabled = v,
            Ok(None) => {}
            Err(m) => note(Err(m)),
        }
        match f.int("versionRetentionDays") {
            Ok(Some(v)) => self.version_retention_days = v,
            Ok(None) => {}
            Err(m) => note(Err(m)),
        }
        match f.boolean("allowWorkspaceCreation") {
            Ok(Some(v)) => self.allow_workspace_creation = v,
            Ok(None) => {}
            Err(m) => note(Err(m)),
        }
        match first {
            Some(m) => Err(m),
            None => Ok(()),
        }
    }
}

/// Go's s.settings: the saved settings over the defaults.
pub async fn load_settings(s: &AppState) -> InstanceSettings {
    settings_of(&s.pool).await
}

/// [load_settings] for what has only the database.
pub async fn settings_of(pool: &PgPool) -> InstanceSettings {
    let mut st = InstanceSettings::default();
    let raw: Option<String> =
        sqlx::query_scalar("SELECT value::text FROM instance_settings WHERE key = 'settings'")
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
    if let Some(Value::Object(doc)) = raw.and_then(|r| serde_json::from_str::<Value>(&r).ok()) {
        let _ = st.overlay(&doc);
    }
    st
}

async fn get_settings(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let _call = admin!(s, method, uri, headers, peer);
    write_json(StatusCode::OK, &load_settings(&s).await)
}

async fn put_settings(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    let mut input = load_settings(&s).await;
    let before = input.clone();
    let obj = match body_object(body, SETTINGS_TYPE).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    if let Err(m) = input.overlay(&obj) {
        return bad(&m);
    }
    input.banner.message = input.banner.message.trim().to_string();
    if input.banner.message.len() > 500 {
        return bad("Keep the banner under 500 characters");
    }
    if !["info", "warning", "danger"].contains(&input.banner.level.as_str()) {
        input.banner.level = "info".into();
    }
    if input.banner.enabled && input.banner.message.is_empty() {
        return bad("Write the banner message");
    }
    if !(0..=3650).contains(&input.version_retention_days) {
        return bad("Keep versions for 0 to 3650 days; 0 keeps them for good");
    }
    let raw = serde_json::to_string(&input).unwrap_or_default();
    let by = if call.p.kind == "token" {
        format!("token:{}", call.p.token_name)
    } else {
        call.p.email.clone()
    };
    if let Err(e) = sqlx::query(
        "INSERT INTO instance_settings (key, value, updated_by, updated_at) VALUES ('settings', $1::text::jsonb, $2, now())
         ON CONFLICT (key) DO UPDATE SET value = $1::text::jsonb, updated_by = $2, updated_at = now()",
    )
    .bind(&raw)
    .bind(&by)
    .execute(&s.pool)
    .await
    {
        return server_error(&e);
    }
    // A shorter time to keep versions takes effect now, not at the next daily run.
    if input.version_retention_days != before.version_retention_days {
        super::versions::prune(&s.pool).await;
    }
    let mut e = entry("settings.updated", "settings", "", "");
    e.details = details(vec![
        ("before", serde_json::to_value(&before).unwrap_or_default()),
        ("after", serde_json::to_value(&input).unwrap_or_default()),
    ]);
    call.audit(&s, e).await;
    write_json(StatusCode::OK, &input)
}

/// Deletes everyone's request history (and stored bodies).
async fn purge_history(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    let rows = sqlx::query("DELETE FROM history RETURNING COALESCE(body_object, '') AS obj")
        .fetch_all(&s.pool)
        .await;
    let rows = match rows {
        Ok(r) => r,
        Err(e) => return server_error(&e),
    };
    let n = rows.len() as i64;
    let objects: Vec<String> = rows
        .iter()
        .filter_map(|r| r.try_get::<String, _>("obj").ok())
        .filter(|o| !o.is_empty())
        .collect();
    if let (false, Some(cfg)) = (objects.is_empty(), s.admin.s3.clone()) {
        tokio::spawn(async move {
            let Ok(store) = crate::storage::S3::new(
                &cfg.endpoint,
                &cfg.access_key,
                &cfg.secret_key,
                &cfg.bucket,
                false,
            )
            .await
            else {
                return;
            };
            for o in objects {
                let _ = store.delete(&o).await;
            }
        });
    }
    let mut e = entry("history.purged", "", "", "");
    e.details = details(vec![("entries", json!(n))]);
    call.audit(&s, e).await;
    write_json(StatusCode::OK, &json!({"deleted": n}))
}

/// What every signed-in client shows: the banner, and whether people may create workspaces.
async fn instance(
    State(s): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let p = match authenticate(&s.pool, &method, uri.path(), &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    let st = load_settings(&s).await;
    let mut out = vec![
        ("org", json!(s.org_name)),
        (
            "allowWorkspaceCreation",
            json!(st.allow_workspace_creation || p.is_admin),
        ),
        ("historyEnabled", json!(st.history_enabled)),
    ];
    if st.banner.enabled {
        out.push((
            "banner",
            serde_json::to_value(&st.banner).unwrap_or_default(),
        ));
    }
    write_json(StatusCode::OK, &smap(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_are_written_with_sorted_keys() {
        let v = smap(vec![("b", json!(1)), ("a", json!(2))]);
        assert_eq!(v.to_string(), r#"{"a":2,"b":1}"#);
    }

    #[test]
    fn decoded_details_sort_every_level_and_drop_zero_fractions() {
        let v = deep_sorted(json!({"z": {"b": 1, "a": 2.0}, "a": [{"y": 1, "x": 2}]}));
        assert_eq!(v.to_string(), r#"{"a":[{"x":2,"y":1}],"z":{"a":2,"b":1}}"#);
    }

    #[test]
    fn settings_overlay_keeps_what_the_document_leaves_out() {
        let mut st = InstanceSettings::default();
        let doc = json!({"banner": {"enabled": true, "message": "Hi"}, "historyEnabled": false});
        st.overlay(doc.as_object().unwrap()).unwrap();
        assert!(st.banner.enabled);
        assert_eq!(st.banner.message, "Hi");
        assert_eq!(st.banner.level, "info");
        assert!(!st.history_enabled);
        assert!(st.allow_workspace_creation);
    }

    #[test]
    fn settings_overlay_names_the_field_of_the_wrong_type() {
        let mut st = InstanceSettings::default();
        let doc = json!({"banner": {"enabled": "yes"}, "historyEnabled": false});
        let err = st.overlay(doc.as_object().unwrap()).unwrap_err();
        assert_eq!(
            err,
            "Invalid JSON: json: cannot unmarshal string into Go struct field .banner.enabled of type bool"
        );
        // The other fields were still read.
        assert!(!st.history_enabled);
    }

    #[test]
    fn admin_tokens_have_the_prefix_and_32_characters() {
        let t = new_admin_token();
        assert!(t.starts_with("sa_"));
        assert_eq!(t.len(), 35);
    }

    #[test]
    fn invite_emails_split_on_the_separators_go_uses() {
        let parts: Vec<&str> = "a@x.io, b@x.io;c@x.io\nd@x.io"
            .split([',', ' ', '\n', ';'])
            .filter(|p| !p.is_empty())
            .collect();
        assert_eq!(parts, ["a@x.io", "b@x.io", "c@x.io", "d@x.io"]);
    }
}
