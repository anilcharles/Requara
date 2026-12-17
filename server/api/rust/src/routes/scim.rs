//! SCIM 2.0 user provisioning (internal/api/scim.go; RFC 7643 and 7644) at /scim/v2, for Okta,
//! Entra ID, OneLogin, JumpCloud and others. Callers authenticate with an admin token. A
//! provisioned user is an entry in the company directory: while active it lets that email sign
//! in; when the directory deactivates or deletes it, the matching Requara accounts are
//! deactivated and signed out. Instance admins are never deactivated by SCIM.

use std::net::SocketAddr;
use std::sync::{Arc, LazyLock};

use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, Path, RawQuery, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::{MethodFilter, any, on},
};
use regex::Regex;
use serde_json::{Map, Value, json};
use sqlx::{Row, postgres::PgRow};

use super::AppState;
use super::admin::{Call, admin_call, query_get, smap, ts};
use super::gofields::{Fields, kind};
use crate::http::{
    audit::AuditEntry,
    body::{BodyError, decode_json},
    errors::{server_error, write_json},
};

const USER_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
const LIST_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:ListResponse";
const ERROR_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:Error";

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/scim/v2/ServiceProviderConfig",
            on(MethodFilter::GET, service_provider_config),
        )
        .route(
            "/scim/v2/ResourceTypes",
            on(MethodFilter::GET, resource_types),
        )
        .route(
            "/scim/v2/Users",
            on(MethodFilter::GET, list_users).on(MethodFilter::POST, create_user),
        )
        .route(
            "/scim/v2/Users/{id}",
            on(MethodFilter::GET, get_user)
                .on(MethodFilter::PUT, replace_user)
                .on(MethodFilter::PATCH, patch_user)
                .on(MethodFilter::DELETE, delete_user),
        )
        .route("/scim/v2/Groups", any(groups))
        .route("/scim/v2/Groups/{*rest}", any(groups))
}

/// Go's scimJSON: the body as application/scim+json.
fn scim_json(status: StatusCode, v: &Value) -> Response {
    let mut r = write_json(status, v);
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/scim+json"),
    );
    r
}

fn scim_error(status: StatusCode, scim_type: &str, detail: &str) -> Response {
    let mut pairs = vec![
        ("schemas", json!([ERROR_SCHEMA])),
        ("status", json!(status.as_u16().to_string())),
        ("detail", json!(detail)),
    ];
    if !scim_type.is_empty() {
        pairs.push(("scimType", json!(scim_type)));
    }
    scim_json(status, &smap(pairs))
}

/// A directory entry.
#[derive(Debug, Clone, Default)]
pub struct DirUser {
    pub id: String,
    pub external_id: String,
    pub user_name: String,
    pub email: String,
    pub name: String,
    pub given_name: String,
    pub family_name: String,
    pub active: bool,
    /// The columns as ts() formats them (UTC, microseconds).
    pub created: String,
    pub updated: String,
}

fn dir_cols() -> String {
    format!(
        "id::text AS id, external_id, user_name, email, name, given_name, family_name, active, {} AS created, {} AS updated",
        ts("created_at"),
        ts("updated_at")
    )
}

fn dir_from(r: &PgRow) -> Result<DirUser, sqlx::Error> {
    Ok(DirUser {
        id: r.try_get("id")?,
        external_id: r.try_get("external_id")?,
        user_name: r.try_get("user_name")?,
        email: r.try_get("email")?,
        name: r.try_get("name")?,
        given_name: r.try_get("given_name")?,
        family_name: r.try_get("family_name")?,
        active: r.try_get("active")?,
        created: r.try_get("created")?,
        updated: r.try_get("updated")?,
    })
}

/// The provisioned users for the admin console.
pub async fn list_directory(s: &AppState) -> Result<Vec<DirUser>, sqlx::Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {} FROM directory_users ORDER BY lower(user_name) LIMIT 2000",
        dir_cols()
    )))
    .fetch_all(&s.pool)
    .await?;
    rows.iter().map(dir_from).collect()
}

/// An RFC 3339 time with whole seconds in UTC, from a ts() value.
fn rfc3339_seconds(sql: &str) -> String {
    match sql.get(..19) {
        Some(head) => format!("{head}Z"),
        None => sql.to_string(),
    }
}

fn resource(s: &AppState, u: &DirUser) -> Value {
    let formatted = if u.name.is_empty() {
        format!("{} {}", u.given_name, u.family_name)
            .trim()
            .to_string()
    } else {
        u.name.clone()
    };
    let mut pairs = vec![
        ("schemas", json!([USER_SCHEMA])),
        ("id", json!(u.id)),
        ("userName", json!(u.user_name)),
        ("displayName", json!(formatted)),
        (
            "name",
            smap(vec![
                ("givenName", json!(u.given_name)),
                ("familyName", json!(u.family_name)),
                ("formatted", json!(formatted)),
            ]),
        ),
        (
            "emails",
            json!([smap(vec![
                ("value", json!(u.email)),
                ("primary", json!(true)),
                ("type", json!("work")),
            ])]),
        ),
        ("active", json!(u.active)),
        (
            "meta",
            smap(vec![
                ("resourceType", json!("User")),
                ("created", json!(rfc3339_seconds(&u.created))),
                ("lastModified", json!(rfc3339_seconds(&u.updated))),
                (
                    "location",
                    json!(format!("{}/scim/v2/Users/{}", s.frontend_url, u.id)),
                ),
            ]),
        ),
    ];
    if !u.external_id.is_empty() {
        pairs.push(("externalId", json!(u.external_id)));
    }
    smap(pairs)
}

/// Go's scimBool: true and false, and Entra ID's "True" and "False" strings.
fn scim_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(x) => match x.to_lowercase().as_str() {
            "1" | "t" | "true" => Some(true),
            "0" | "f" | "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").trim().to_string()
}

/// Go's applyUser: copies SCIM attributes onto u. path is "" for a whole resource.
fn apply_user(u: &mut DirUser, path: &str, v: &Value) {
    match path.to_lowercase().as_str() {
        "" => {
            if let Value::Object(m) = v {
                for (k, val) in m {
                    if k != "schemas" && k != "id" && k != "meta" {
                        apply_user(u, k, val);
                    }
                }
            }
        }
        "username" => u.user_name = text(v),
        "externalid" => u.external_id = text(v),
        "displayname" => u.name = text(v),
        "active" => {
            if let Some(b) = scim_bool(v) {
                u.active = b;
            }
        }
        "name" => {
            if let Value::Object(m) = v {
                for (k, val) in m {
                    apply_user(u, &format!("name.{k}"), val);
                }
            }
        }
        "name.givenname" => u.given_name = text(v),
        "name.familyname" => u.family_name = text(v),
        "name.formatted" => {
            if u.name.is_empty() {
                u.name = text(v);
            }
        }
        "emails" | "emails[type eq \"work\"].value" | "emails[primary eq true].value" => match v {
            Value::String(x) => u.email = x.trim().to_string(),
            Value::Array(items) => {
                for (i, e) in items.iter().enumerate() {
                    let m = e.as_object();
                    let primary = m
                        .and_then(|m| m.get("primary"))
                        .and_then(scim_bool)
                        .unwrap_or(false);
                    if primary || i == 0 {
                        let val = m.and_then(|m| m.get("value")).map(text).unwrap_or_default();
                        if !val.is_empty() {
                            u.email = val;
                        }
                    }
                }
            }
            _ => {}
        },
        _ => {}
    }
}

fn normalize(u: &mut DirUser) -> Result<(), &'static str> {
    u.user_name = u.user_name.trim().to_string();
    if u.user_name.is_empty() {
        return Err("userName is required");
    }
    if u.email.is_empty() && u.user_name.contains('@') {
        u.email = u.user_name.clone();
    }
    u.email = u.email.trim().to_lowercase();
    if !u.email.contains('@') {
        return Err("an email address (emails or an email userName) is required");
    }
    Ok(())
}

/// Go's syncAccounts: applies a directory entry to the Requara accounts with its email:
/// deactivated entries deactivate and sign out those accounts.
async fn sync_accounts(s: &AppState, call: &Call, u: &DirUser, deleted: bool) {
    let by = || {
        let mut d = Map::new();
        d.insert("by".into(), json!("scim"));
        d
    };
    let entry = |action: &str, id: &str| AuditEntry {
        action: action.into(),
        target_type: "user".into(),
        target_id: id.into(),
        target_label: u.email.clone(),
        details: by(),
        ..Default::default()
    };
    if !u.active || deleted {
        let ids: Vec<String> = match sqlx::query_scalar(
            "UPDATE users SET disabled_at = COALESCE(disabled_at, now())
             WHERE lower(email) = $1 AND NOT is_admin AND disabled_at IS NULL RETURNING id",
        )
        .bind(&u.email)
        .fetch_all(&s.pool)
        .await
        {
            Ok(ids) => ids,
            Err(_) => return,
        };
        let mut rows = Vec::new();
        for id in ids {
            let _ = sqlx::query("DELETE FROM sessions WHERE user_id = $1")
                .bind(&id)
                .execute(&s.pool)
                .await;
            rows.push(entry("user.deactivated", &id));
        }
        call.audit_many(s, rows).await;
        return;
    }
    let ids: Vec<String> = match sqlx::query_scalar(
        "UPDATE users SET disabled_at = NULL WHERE lower(email) = $1 AND disabled_at IS NOT NULL RETURNING id",
    )
    .bind(&u.email)
    .fetch_all(&s.pool)
    .await
    {
        Ok(ids) => ids,
        Err(_) => return,
    };
    let rows = ids.iter().map(|id| entry("user.reactivated", id)).collect();
    call.audit_many(s, rows).await;
}

async fn scim_get(s: &AppState, id: &str) -> Result<DirUser, sqlx::Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {} FROM directory_users WHERE id::text = $1",
        dir_cols()
    )))
    .bind(id)
    .fetch_one(&s.pool)
    .await?;
    dir_from(&row)
}

static FILTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)^\s*([a-z.]+)\s+eq\s+"((?:[^"\\]|\\.)*)"\s*$"#).expect("regex")
});

/// Go's strconv.Atoi: None when it is not a whole number that fits.
fn atoi(s: &str) -> Option<i64> {
    s.parse::<i64>().ok()
}

macro_rules! admin {
    ($s:expr, $method:expr, $uri:expr, $headers:expr, $peer:expr) => {
        match admin_call(&$s, &$method, &$uri, &$headers, $peer).await {
            Ok(c) => c,
            Err(r) => return r,
        }
    };
}

async fn list_users(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let _call = admin!(s, method, uri, headers, peer);
    let start = atoi(&query_get(&raw, "startIndex")).unwrap_or(0).max(1);
    let count = match atoi(&query_get(&raw, "count")) {
        Some(c) if (0..=200).contains(&c) => c,
        _ => 100,
    };
    let mut filter: Option<String> = None;
    let mut cond = "true";
    let f = query_get(&raw, "filter");
    if !f.is_empty() {
        let Some(m) = FILTER.captures(&f) else {
            return scim_error(
                StatusCode::BAD_REQUEST,
                "invalidFilter",
                "Only \x60<attribute> eq \"value\"\x60 filters are supported",
            );
        };
        filter = Some(m[2].replace("\\\"", "\""));
        cond = match m[1].to_lowercase().as_str() {
            "username" => "lower(user_name) = lower($1)",
            "externalid" => "external_id = $1",
            "emails.value" | "emails" | "email" => "lower(email) = lower($1)",
            "id" => "id::text = $1",
            _ => {
                return scim_error(
                    StatusCode::BAD_REQUEST,
                    "invalidFilter",
                    &format!("Can't filter on {}", &m[1]),
                );
            }
        };
    }
    let count_sql = format!("SELECT count(*) FROM directory_users WHERE {cond}");
    let mut q = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(count_sql));
    if let Some(a) = &filter {
        q = q.bind(a.clone());
    }
    let total = match q.fetch_one(&s.pool).await {
        Ok(t) => t,
        Err(e) => return server_error(&e),
    };
    let list_sql = format!(
        "SELECT {} FROM directory_users WHERE {cond} ORDER BY created_at, id LIMIT {count} OFFSET {}",
        dir_cols(),
        start - 1
    );
    let mut q = sqlx::query(sqlx::AssertSqlSafe(list_sql));
    if let Some(a) = &filter {
        q = q.bind(a.clone());
    }
    let users = match q
        .fetch_all(&s.pool)
        .await
        .and_then(|rows| rows.iter().map(dir_from).collect::<Result<Vec<_>, _>>())
    {
        Ok(u) => u,
        Err(e) => return server_error(&e),
    };
    let res: Vec<Value> = users.iter().map(|u| resource(&s, u)).collect();
    scim_json(
        StatusCode::OK,
        &smap(vec![
            ("schemas", json!([LIST_SCHEMA])),
            ("totalResults", json!(total)),
            ("startIndex", json!(start)),
            ("itemsPerPage", json!(res.len())),
            ("Resources", json!(res)),
        ]),
    )
}

async fn get_user(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let _call = admin!(s, method, uri, headers, peer);
    match scim_get(&s, &id).await {
        Ok(u) => scim_json(StatusCode::OK, &resource(&s, &u)),
        Err(_) => scim_error(StatusCode::NOT_FOUND, "", "User not found"),
    }
}

/// Go's decodeSCIM: a SCIM body of at most 1 MB, and what does not decode answered in SCIM's
/// error shape.
async fn decode_scim(body: Body) -> Result<Value, Response> {
    const MAX: usize = 1 << 20;
    let bytes = match axum::body::to_bytes(body, MAX + 1).await {
        Ok(b) => b,
        Err(e) => {
            let mut t = e.to_string();
            let mut src = std::error::Error::source(&e);
            while let Some(x) = src {
                t.push_str(&x.to_string());
                src = x.source();
            }
            return Err(if t.contains("length limit") {
                scim_error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "",
                    "The request is too large: it can be up to 1 MB",
                )
            } else {
                let (status, msg) = crate::http::body::read_failure(&e);
                let kind = if status == StatusCode::BAD_REQUEST {
                    "invalidSyntax"
                } else {
                    ""
                };
                scim_error(status, kind, msg)
            });
        }
    };
    decode_json::<Value>(&bytes, MAX).map_err(|(status, msg): BodyError| {
        if status == StatusCode::BAD_REQUEST {
            scim_error(status, "invalidSyntax", &msg)
        } else {
            scim_error(status, "", &msg)
        }
    })
}

/// Go's readSCIM: a JSON object (null is an empty one).
async fn read_scim(body: Body) -> Result<Value, Response> {
    let v = decode_scim(body).await?;
    match v {
        Value::Null | Value::Object(_) => Ok(v),
        other => Err(scim_error(
            StatusCode::BAD_REQUEST,
            "invalidSyntax",
            &format!(
                "Invalid JSON: json: cannot unmarshal {} into Go value of type map[string]interface {{}}",
                kind(&other)
            ),
        )),
    }
}

async fn create_user(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    let input = match read_scim(body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut u = DirUser {
        active: true,
        ..Default::default()
    };
    apply_user(&mut u, "", &input);
    if let Err(m) = normalize(&mut u) {
        return scim_error(StatusCode::BAD_REQUEST, "invalidValue", m);
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO directory_users (external_id, user_name, email, name, given_name, family_name, active)
         VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING RETURNING {}",
        dir_cols()
    )))
    .bind(&u.external_id)
    .bind(&u.user_name)
    .bind(&u.email)
    .bind(&u.name)
    .bind(&u.given_name)
    .bind(&u.family_name)
    .bind(u.active)
    .fetch_one(&s.pool)
    .await
    .and_then(|r| dir_from(&r));
    let created = match row {
        Ok(c) => c,
        Err(_) => {
            return scim_error(
                StatusCode::CONFLICT,
                "uniqueness",
                &format!("A user with userName {} already exists", u.user_name),
            );
        }
    };
    let mut d = Map::new();
    d.insert("active".into(), json!(created.active));
    call.audit(
        &s,
        AuditEntry {
            action: "scim.user_created".into(),
            target_type: "directory_user".into(),
            target_id: created.id.clone(),
            target_label: created.email.clone(),
            details: d,
            ..Default::default()
        },
    )
    .await;
    sync_accounts(&s, &call, &created, false).await;
    scim_json(StatusCode::CREATED, &resource(&s, &created))
}

/// Go's scimSave.
async fn save(s: &AppState, call: &Call, mut u: DirUser, mut before: DirUser) -> Response {
    if let Err(m) = normalize(&mut u) {
        return scim_error(StatusCode::BAD_REQUEST, "invalidValue", m);
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE directory_users SET external_id=$2, user_name=$3, email=$4, name=$5, given_name=$6, family_name=$7, active=$8, updated_at=now()
         WHERE id::text = $1 RETURNING {}",
        dir_cols()
    )))
    .bind(&u.id)
    .bind(&u.external_id)
    .bind(&u.user_name)
    .bind(&u.email)
    .bind(&u.name)
    .bind(&u.given_name)
    .bind(&u.family_name)
    .bind(u.active)
    .fetch_one(&s.pool)
    .await
    .and_then(|r| dir_from(&r));
    let Ok(saved) = row else {
        return scim_error(StatusCode::NOT_FOUND, "", "User not found");
    };
    let mut d = Map::new();
    d.insert("active".into(), json!(saved.active));
    call.audit(
        s,
        AuditEntry {
            action: "scim.user_updated".into(),
            target_type: "directory_user".into(),
            target_id: saved.id.clone(),
            target_label: saved.email.clone(),
            details: d,
            ..Default::default()
        },
    )
    .await;
    if saved.active != before.active || saved.email != before.email {
        if saved.email != before.email && saved.active {
            // The old address no longer belongs to the directory.
            before.active = false;
            sync_accounts(s, call, &before, false).await;
        }
        sync_accounts(s, call, &saved, false).await;
    }
    scim_json(StatusCode::OK, &resource(s, &saved))
}

async fn replace_user(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    let before = match scim_get(&s, &id).await {
        Ok(b) => b,
        Err(_) => return scim_error(StatusCode::NOT_FOUND, "", "User not found"),
    };
    let input = match read_scim(body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut u = DirUser {
        id: before.id.clone(),
        active: true,
        ..Default::default()
    };
    apply_user(&mut u, "", &input);
    save(&s, &call, u, before).await
}

const PATCH_TYPE: &str = "struct { Operations []struct { Op string \"json:\\\"op\\\"\"; Path string \"json:\\\"path\\\"\"; Value interface {} \"json:\\\"value\\\"\" } \"json:\\\"Operations\\\"\" }";

async fn patch_user(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    let before = match scim_get(&s, &id).await {
        Ok(b) => b,
        Err(_) => return scim_error(StatusCode::NOT_FOUND, "", "User not found"),
    };
    let doc = match decode_scim(body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let bad_syntax = |m: String| scim_error(StatusCode::BAD_REQUEST, "invalidSyntax", &m);
    let mut ops: Vec<(String, String, Value)> = Vec::new();
    match &doc {
        Value::Null => {}
        Value::Object(m) => {
            let f = Fields::new(m, "", "");
            match f.get("Operations") {
                None | Some(Value::Null) => {}
                Some(Value::Array(items)) => {
                    for it in items {
                        match it {
                            Value::Null => ops.push((String::new(), String::new(), Value::Null)),
                            Value::Object(o) => {
                                let of = Fields::new(o, "", "Operations.");
                                let parsed = (|| -> Result<_, String> {
                                    Ok((
                                        of.string("op")?.unwrap_or_default(),
                                        of.string("path")?.unwrap_or_default(),
                                        of.get("value").cloned().unwrap_or(Value::Null),
                                    ))
                                })();
                                match parsed {
                                    Ok(t) => ops.push(t),
                                    Err(m) => return bad_syntax(m),
                                }
                            }
                            other => {
                                return bad_syntax(format!(
                                    "Invalid JSON: json: cannot unmarshal {} into Go struct field .Operations of type struct {{ Op string \"json:\\\"op\\\"\"; Path string \"json:\\\"path\\\"\"; Value interface {{}} \"json:\\\"value\\\"\" }}",
                                    kind(other)
                                ));
                            }
                        }
                    }
                }
                Some(other) => {
                    return bad_syntax(format!(
                        "Invalid JSON: json: cannot unmarshal {} into Go struct field .Operations of type []struct {{ Op string \"json:\\\"op\\\"\"; Path string \"json:\\\"path\\\"\"; Value interface {{}} \"json:\\\"value\\\"\" }}",
                        kind(other)
                    ));
                }
            }
        }
        other => {
            return bad_syntax(format!(
                "Invalid JSON: json: cannot unmarshal {} into Go value of type {PATCH_TYPE}",
                kind(other)
            ));
        }
    }
    let mut u = before.clone();
    for (op, path, value) in &ops {
        match op.to_lowercase().as_str() {
            "replace" | "add" => apply_user(&mut u, path, value),
            "remove" => {
                // Removing attributes Requara needs (userName, email) isn't allowed; names can go.
                match path.to_lowercase().as_str() {
                    "name.givenname" => u.given_name.clear(),
                    "name.familyname" => u.family_name.clear(),
                    "displayname" => u.name.clear(),
                    "externalid" => u.external_id.clear(),
                    _ => {}
                }
            }
            _ => return bad_syntax(format!("Unknown op {op}")),
        }
    }
    save(&s, &call, u, before).await
}

async fn delete_user(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let call = admin!(s, method, uri, headers, peer);
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM directory_users WHERE id::text = $1 RETURNING {}",
        dir_cols()
    )))
    .bind(&id)
    .fetch_optional(&s.pool)
    .await;
    let u = match row {
        Err(e) => return server_error(&e),
        Ok(None) => return scim_error(StatusCode::NOT_FOUND, "", "User not found"),
        Ok(Some(r)) => match dir_from(&r) {
            Ok(u) => u,
            Err(e) => return server_error(&e),
        },
    };
    call.audit(
        &s,
        AuditEntry {
            action: "scim.user_deleted".into(),
            target_type: "directory_user".into(),
            target_id: u.id.clone(),
            target_label: u.email.clone(),
            ..Default::default()
        },
    )
    .await;
    sync_accounts(&s, &call, &u, true).await;
    StatusCode::NO_CONTENT.into_response()
}

/// Groups aren't provisioned: workspace membership is managed in Requara.
async fn groups(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let _call = admin!(s, method, uri, headers, peer);
    if method == Method::GET {
        return scim_json(
            StatusCode::OK,
            &smap(vec![
                ("schemas", json!([LIST_SCHEMA])),
                ("totalResults", json!(0)),
                ("startIndex", json!(1)),
                ("itemsPerPage", json!(0)),
                ("Resources", json!([])),
            ]),
        );
    }
    scim_error(
        StatusCode::NOT_IMPLEMENTED,
        "",
        "Requara provisions users only; manage workspace membership in Requara",
    )
}

async fn service_provider_config(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let _call = admin!(s, method, uri, headers, peer);
    scim_json(
        StatusCode::OK,
        &smap(vec![
            (
                "schemas",
                json!(["urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig"]),
            ),
            (
                "documentationUri",
                json!(
                    "https://github.com/anilcharles/requara/blob/main/server/deploy/README.md#scim-provisioning"
                ),
            ),
            ("patch", smap(vec![("supported", json!(true))])),
            (
                "bulk",
                smap(vec![
                    ("supported", json!(false)),
                    ("maxOperations", json!(0)),
                    ("maxPayloadSize", json!(0)),
                ]),
            ),
            (
                "filter",
                smap(vec![("supported", json!(true)), ("maxResults", json!(200))]),
            ),
            ("changePassword", smap(vec![("supported", json!(false))])),
            ("sort", smap(vec![("supported", json!(false))])),
            ("etag", smap(vec![("supported", json!(false))])),
            (
                "authenticationSchemes",
                json!([smap(vec![
                    ("type", json!("oauthbearertoken")),
                    ("name", json!("Admin token")),
                    ("primary", json!(true)),
                    (
                        "description",
                        json!("An admin token from the Requara admin console (Bearer sa_…)"),
                    ),
                ])]),
            ),
        ]),
    )
}

async fn resource_types(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let _call = admin!(s, method, uri, headers, peer);
    scim_json(
        StatusCode::OK,
        &smap(vec![
            ("schemas", json!([LIST_SCHEMA])),
            ("totalResults", json!(1)),
            (
                "Resources",
                json!([smap(vec![
                    (
                        "schemas",
                        json!(["urn:ietf:params:scim:schemas:core:2.0:ResourceType"]),
                    ),
                    ("id", json!("User")),
                    ("name", json!("User")),
                    ("endpoint", json!("/Users")),
                    ("schema", json!(USER_SCHEMA)),
                ])]),
            ),
        ]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user() -> DirUser {
        DirUser {
            active: true,
            ..Default::default()
        }
    }

    #[test]
    fn a_whole_resource_fills_the_user() {
        let mut u = user();
        apply_user(
            &mut u,
            "",
            &json!({
                "schemas": ["x"], "id": "ignored",
                "userName": " Ana@Acme.com ", "externalId": "ext-1",
                "name": {"givenName": "Ana", "familyName": "Lee"},
                "emails": [{"value": "ana@acme.com", "primary": true}],
                "active": "False"
            }),
        );
        assert_eq!(u.user_name, "Ana@Acme.com");
        assert_eq!(u.external_id, "ext-1");
        assert_eq!(
            (u.given_name.as_str(), u.family_name.as_str()),
            ("Ana", "Lee")
        );
        assert_eq!(u.email, "ana@acme.com");
        assert!(!u.active);
        assert_eq!(u.id, "");
    }

    #[test]
    fn a_patch_path_sets_one_attribute() {
        let mut u = user();
        apply_user(&mut u, "name.givenName", &json!("Ana"));
        apply_user(&mut u, "active", &json!(false));
        apply_user(&mut u, "emails[type eq \"work\"].value", &json!(" a@b.io "));
        assert_eq!(u.given_name, "Ana");
        assert!(!u.active);
        assert_eq!(u.email, "a@b.io");
    }

    #[test]
    fn name_formatted_only_fills_an_empty_display_name() {
        let mut u = user();
        apply_user(&mut u, "name.formatted", &json!("Ana Lee"));
        assert_eq!(u.name, "Ana Lee");
        apply_user(&mut u, "name.formatted", &json!("Other"));
        assert_eq!(u.name, "Ana Lee");
    }

    #[test]
    fn normalize_takes_the_email_from_an_email_user_name() {
        let mut u = user();
        u.user_name = " Ana@Acme.com ".into();
        normalize(&mut u).unwrap();
        assert_eq!(u.email, "ana@acme.com");
        let mut none = user();
        assert_eq!(normalize(&mut none), Err("userName is required"));
        let mut bad = user();
        bad.user_name = "ana".into();
        assert_eq!(
            normalize(&mut bad),
            Err("an email address (emails or an email userName) is required")
        );
    }

    #[test]
    fn the_filter_takes_attribute_eq_quoted_value() {
        let m = FILTER.captures(r#"userName eq "a\"b@x.io""#).unwrap();
        assert_eq!(&m[1], "userName");
        assert_eq!(m[2].replace("\\\"", "\""), "a\"b@x.io");
        assert!(FILTER.captures("userName co \"x\"").is_none());
    }

    #[test]
    fn times_are_whole_seconds_in_utc() {
        assert_eq!(
            rfc3339_seconds("2026-12-12T10:00:00.123456"),
            "2026-12-12T10:00:00Z"
        );
    }

    #[test]
    fn entra_strings_are_booleans() {
        assert_eq!(scim_bool(&json!("True")), Some(true));
        assert_eq!(scim_bool(&json!("false")), Some(false));
        assert_eq!(scim_bool(&json!("maybe")), None);
        assert_eq!(scim_bool(&json!(1)), None);
    }
}
