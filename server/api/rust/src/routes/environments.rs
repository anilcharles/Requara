//! Environments and their variables (internal/api/environments.go: the environment and
//! variable routes). Secret values are write-only: they are encrypted with the workspace's
//! OpenBao Transit key and never come back in an answer or an audit row.

use std::collections::{BTreeMap, HashMap, HashSet};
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
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::{PgPool, Row};

use super::gofields::{Fields, read_object};
use super::{AppState, authenticate, item_versions, remote_addr, user_agent};
use crate::http::{
    audit::{self, AuditEntry},
    body::{MAX_JSON_BODY, decode_json},
    errors::{http_error, server_error, write_json},
    guards::require_edit,
    identify::Principal,
};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/environments",
            on(MethodFilter::GET, list_environments).on(MethodFilter::POST, create_environment),
        )
        .route(
            "/api/environments/{id}",
            on(MethodFilter::PATCH, update_environment)
                .on(MethodFilter::DELETE, delete_environment),
        )
        .route(
            "/api/environments/{id}/variables",
            on(MethodFilter::GET, list_variables)
                .on(MethodFilter::PUT, save_variables)
                .on(MethodFilter::PATCH, patch_variables),
        )
}

fn transit_key(ws: &str) -> String {
    format!("ws-{ws}")
}

fn unique_violation(e: &sqlx::Error) -> bool {
    e.as_database_error()
        .and_then(|d| d.code())
        .is_some_and(|c| c == "23505")
}

async fn caller(
    s: &AppState,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Principal, Response> {
    authenticate(&s.pool, method, uri.path(), headers).await
}

/// Authenticate, then requireEdit.
async fn editor(
    s: &AppState,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Principal, Response> {
    let p = caller(s, method, uri, headers).await?;
    require_edit(&p).map_err(|(st, m)| http_error(st, &m))?;
    Ok(p)
}

/// The body as the decoded JSON value (Go's readJSON, before it fills a struct).
async fn body_value(body: Body) -> Result<Value, Response> {
    let bytes = super::account::read_body(body).await?;
    decode_json(&bytes, MAX_JSON_BODY).map_err(|(st, m)| http_error(st, &m))
}

/// A body that must be one JSON object (null changes nothing), as Go fills a struct from it.
async fn body_object(body: Body, go_type: &str) -> Result<Map<String, Value>, Response> {
    let bytes = super::account::read_body(body).await?;
    match read_object(&bytes, MAX_JSON_BODY, go_type) {
        Ok(m) => Ok(m.unwrap_or_default()),
        Err((status, msg)) => Err(http_error(status, &msg)),
    }
}

fn bad_json(msg: String) -> Response {
    http_error(StatusCode::BAD_REQUEST, &msg)
}

const CREATE_TYPE: &str = "struct { Name string; Color string }";
const UPDATE_TYPE: &str =
    "struct { Name *string \"json:\\\"name\\\"\"; Color *string \"json:\\\"color\\\"\" }";
const VAR_TYPE: &str = "struct { Key string \"json:\\\"key\\\"\"; Value string \"json:\\\"value\\\"\"; Kind string \"json:\\\"kind\\\"\"; Enabled bool \"json:\\\"enabled\\\"\"; Keep bool \"json:\\\"keep\\\"\" }";
const PATCH_TYPE: &str = "struct { Set map[string]string \"json:\\\"set\\\"\"; Secrets map[string]string \"json:\\\"secrets\\\"\"; Script map[string]string \"json:\\\"script\\\"\"; Remove []string \"json:\\\"remove\\\"\"; Rename map[string]string \"json:\\\"rename\\\"\"; Enabled map[string]bool \"json:\\\"enabled\\\"\"; Order []string \"json:\\\"order\\\"\" }";

fn kind_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// A map[string]T field of the patch body: a null value is the zero value, as in Go.
fn read_map<T>(
    f: &Fields,
    name: &str,
    go_elem: &str,
    conv: impl Fn(&Value) -> Option<T>,
    zero: impl Fn() -> T,
) -> Result<Option<BTreeMap<String, T>>, String> {
    let mismatch = |v: &Value, ty: &str| {
        format!(
            "Invalid JSON: json: cannot unmarshal {} into Go struct field .{name} of type {ty}",
            kind_name(v)
        )
    };
    match f.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(m)) => {
            let mut out = BTreeMap::new();
            for (k, v) in m {
                let val = if v.is_null() {
                    zero()
                } else {
                    conv(v).ok_or_else(|| mismatch(v, go_elem))?
                };
                out.insert(k.clone(), val);
            }
            Ok(Some(out))
        }
        Some(v) => Err(mismatch(v, &format!("map[string]{go_elem}"))),
    }
}

async fn write_audit(
    s: &AppState,
    p: &Principal,
    headers: &HeaderMap,
    peer: SocketAddr,
    e: AuditEntry,
) {
    audit::write(
        &s.pool,
        None,
        Some(p),
        &remote_addr(headers, Some(peer)),
        &user_agent(headers),
        e,
    )
    .await;
}

#[derive(Serialize)]
struct EnvOut {
    id: String,
    name: String,
    color: String,
    #[serde(rename = "isGlobal")]
    is_global: bool,
    count: i32,
}

async fn list_environments(
    State(s): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let p = match caller(&s, &method, &uri, &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    let rows = sqlx::query(
        "SELECT e.id::text, e.name, e.color, e.is_global, count(v.id)::int
         FROM environments e LEFT JOIN env_vars v ON v.env_id = e.id
         WHERE e.workspace_id=$1::uuid GROUP BY e.id ORDER BY e.is_global, e.sort, e.name",
    )
    .bind(&p.workspace_id)
    .fetch_all(&s.pool)
    .await;
    let rows = match rows {
        Ok(r) => r,
        Err(e) => return server_error(&e),
    };
    let out: Vec<EnvOut> = rows
        .iter()
        .map(|r| EnvOut {
            id: r.get(0),
            name: r.get(1),
            color: r.get(2),
            is_global: r.get(3),
            count: r.get(4),
        })
        .collect();
    let mut active = p
        .prefs
        .get("activeEnvironmentId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !out.iter().any(|e| e.id == active && !e.is_global) {
        active = out
            .iter()
            .find(|e| !e.is_global)
            .map(|e| e.id.clone())
            .unwrap_or_default();
    }
    // Go encodes a map: activeId, then items.
    write_json(StatusCode::OK, &json!({"activeId": active, "items": out}))
}

struct CreateIn {
    name: Option<String>,
    color: Option<String>,
}

async fn create_environment(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let p = match editor(&s, &method, &uri, &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    let obj = match body_object(body, CREATE_TYPE).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    let f = Fields::new(&obj, "", "");
    let input = match (|| -> Result<_, String> {
        Ok(CreateIn {
            name: f.string("Name")?,
            color: f.string("Color")?,
        })
    })() {
        Ok(v) => v,
        Err(m) => return bad_json(m),
    };
    let name = input.name.unwrap_or_default().trim().to_string();
    if name.is_empty() {
        return http_error(StatusCode::BAD_REQUEST, "Give the environment a name");
    }
    let color = match input.color {
        Some(c) if !c.is_empty() => c,
        _ => "#1677FF".to_string(),
    };
    let id: Result<String, _> = sqlx::query_scalar(
        "INSERT INTO environments (workspace_id, name, color, sort) VALUES ($1::uuid,$2,$3, 100) RETURNING id::text",
    )
    .bind(&p.workspace_id)
    .bind(&name)
    .bind(&color)
    .fetch_one(&s.pool)
    .await;
    let Ok(id) = id else {
        return http_error(
            StatusCode::CONFLICT,
            "An environment with that name already exists",
        );
    };
    write_audit(
        &s,
        &p,
        &headers,
        peer,
        env_entry(&p, "environment.created", &id, &name),
    )
    .await;
    write_json(StatusCode::CREATED, &json!({"id": id}))
}

fn env_entry(p: &Principal, action: &str, id: &str, label: &str) -> AuditEntry {
    AuditEntry {
        action: action.into(),
        target_type: "environment".into(),
        target_id: id.into(),
        target_label: label.into(),
        workspace_id: p.workspace_id.clone(),
        ..Default::default()
    }
}

#[derive(Serialize)]
struct VarOut {
    id: String,
    key: String,
    /// Always "" for secrets: they are write-only.
    value: String,
    kind: String,
    enabled: bool,
    #[serde(rename = "hasValue")]
    has_value: bool,
}

async fn env_in_workspace(pool: &PgPool, ws: &str, id: &str) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT true FROM environments WHERE workspace_id=$1::uuid AND id::text=$2",
    )
    .bind(ws)
    .bind(id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .unwrap_or(false)
}

/// The variables as GET returns them (Go's listVariables, after the checks).
async fn variables_json(pool: &PgPool, id: &str) -> Response {
    let rows = sqlx::query(
        "SELECT id::text, key, CASE WHEN kind='secret' THEN '' ELSE value END, kind, enabled,
                CASE WHEN kind='secret' THEN ciphertext <> '' ELSE value <> '' END
         FROM env_vars WHERE env_id::text=$1 ORDER BY sort, key",
    )
    .bind(id)
    .fetch_all(pool)
    .await;
    match rows {
        Ok(rows) => {
            let out: Vec<VarOut> = rows
                .iter()
                .map(|r| VarOut {
                    id: r.get(0),
                    key: r.get(1),
                    value: r.get(2),
                    kind: r.get(3),
                    enabled: r.get(4),
                    has_value: r.get(5),
                })
                .collect();
            write_json(StatusCode::OK, &out)
        }
        Err(e) => server_error(&e),
    }
}

async fn list_variables(
    State(s): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let p = match caller(&s, &method, &uri, &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    if !env_in_workspace(&s.pool, &p.workspace_id, &id).await {
        return http_error(StatusCode::NOT_FOUND, "Environment not found");
    }
    variables_json(&s.pool, &id).await
}

async fn encrypt(s: &AppState, ws: &str, plain: &str) -> Result<String, Response> {
    match &s.store {
        Some(b) => b
            .encrypt(&transit_key(ws), plain)
            .await
            .map_err(|e| server_error(&format!("{e:#}"))),
        None => Err(server_error(&"no secrets provider is connected")),
    }
}

/// Names only: values (secrets above all) never go into the audit log.
#[allow(clippy::too_many_arguments)]
async fn audit_variables(
    s: &AppState,
    p: &Principal,
    headers: &HeaderMap,
    peer: SocketAddr,
    env_id: &str,
    changed: Vec<String>,
    removed: Vec<String>,
    renamed: Vec<(String, String)>,
) {
    let mut d = Map::new();
    if !changed.is_empty() {
        d.insert("changed".into(), json!(changed));
    }
    if !removed.is_empty() {
        d.insert("removed".into(), json!(removed));
    }
    if !renamed.is_empty() {
        let mut m = Map::new();
        for (a, b) in renamed {
            m.insert(a, json!(b));
        }
        d.insert("renamed".into(), Value::Object(m));
    }
    write_audit(
        s,
        p,
        headers,
        peer,
        AuditEntry {
            action: "environment.variables_changed".into(),
            target_type: "environment".into(),
            target_id: env_id.into(),
            workspace_id: p.workspace_id.clone(),
            details: d,
            ..Default::default()
        },
    )
    .await;
}

struct VarIn {
    key: Option<String>,
    value: Option<String>,
    kind: Option<String>,
    enabled: Option<bool>,
    keep: Option<bool>,
}

/// Go's []struct{...} decode: null is no rows, a null element is an empty row, anything else
/// that is not an object is Go's error.
fn read_var_rows(v: Value) -> Result<Vec<VarIn>, String> {
    let rows = match v {
        Value::Null => return Ok(vec![]),
        Value::Array(a) => a,
        other => {
            return Err(format!(
                "Invalid JSON: json: cannot unmarshal {} into Go value of type []{VAR_TYPE}",
                kind_name(&other)
            ));
        }
    };
    let mut out = Vec::new();
    for row in rows {
        match row {
            Value::Null => out.push(VarIn {
                key: None,
                value: None,
                kind: None,
                enabled: None,
                keep: None,
            }),
            Value::Object(m) => {
                let f = Fields::new(&m, "", "");
                out.push(VarIn {
                    key: f.string("key")?,
                    value: f.string("value")?,
                    kind: f.string("kind")?,
                    enabled: f.boolean("enabled")?,
                    keep: f.boolean("keep")?,
                });
            }
            other => {
                return Err(format!(
                    "Invalid JSON: json: cannot unmarshal {} into Go value of type {VAR_TYPE}",
                    kind_name(&other)
                ));
            }
        }
    }
    Ok(out)
}

/// Replaces an environment's variables. Secret values are write-only: send "keep": true to
/// leave a stored secret as it is.
async fn save_variables(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    let p = match editor(&s, &method, &uri, &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    if !env_in_workspace(&s.pool, &p.workspace_id, &id).await {
        return http_error(StatusCode::NOT_FOUND, "Environment not found");
    }
    let input = match body_value(body).await {
        Ok(v) => match read_var_rows(v) {
            Ok(rows) => rows,
            Err(m) => return bad_json(m),
        },
        Err(r) => return r,
    };
    let typed: Vec<String> = input
        .iter()
        .filter(|v| v.kind.as_deref() == Some("secret"))
        .filter_map(|v| v.value.clone())
        .collect();
    let masker = match item_versions::masker(&s, &p.workspace_id, &typed).await {
        Ok(m) => m,
        Err(e) => return server_error(&format!("{e:#}")),
    };
    let mut tx = match s.pool.begin().await {
        Ok(t) => t,
        Err(e) => return server_error(&e),
    };
    let was = match item_versions::environment(&mut tx, &p.workspace_id, &id).await {
        Ok(Some(b)) => b,
        Ok(None) => return http_error(StatusCode::NOT_FOUND, "Environment not found"),
        Err(e) => return server_error(&e),
    };
    // The stored secrets are read inside the transaction, and a failed read is an error:
    // with keep, an empty ciphertext here would erase the secret.
    let secrets =
        sqlx::query("SELECT key, ciphertext FROM env_vars WHERE env_id::text=$1 AND kind='secret'")
            .bind(&id)
            .fetch_all(&mut *tx)
            .await;
    let existing: HashMap<String, String> = match secrets {
        Ok(rows) => {
            let mut m = HashMap::new();
            for r in &rows {
                match (r.try_get::<String, _>(0), r.try_get::<String, _>(1)) {
                    (Ok(k), Ok(c)) => {
                        m.insert(k, c);
                    }
                    (Err(e), _) | (_, Err(e)) => return server_error(&e),
                }
            }
            m
        }
        Err(e) => return server_error(&e),
    };
    let before: Vec<String> =
        match sqlx::query_scalar("SELECT key FROM env_vars WHERE env_id::text=$1 ORDER BY sort")
            .bind(&id)
            .fetch_all(&mut *tx)
            .await
        {
            Ok(b) => b,
            Err(e) => return server_error(&e),
        };
    if let Err(e) = sqlx::query("DELETE FROM env_vars WHERE env_id::text=$1")
        .bind(&id)
        .execute(&mut *tx)
        .await
    {
        return server_error(&e);
    }
    let mut seen: BTreeMap<String, ()> = BTreeMap::new();
    for (i, v) in input.iter().enumerate() {
        let key = v.key.clone().unwrap_or_default().trim().to_string();
        if key.is_empty() {
            continue;
        }
        if seen.contains_key(&key) {
            return http_error(
                StatusCode::BAD_REQUEST,
                &format!("Variable {key} appears twice"),
            );
        }
        seen.insert(key.clone(), ());
        let kind = match v.kind.as_deref() {
            Some(k @ ("secret" | "script")) => k.to_string(),
            _ => "default".to_string(),
        };
        let raw = v.value.clone().unwrap_or_default();
        let (mut value, mut ct) = (raw.clone(), String::new());
        if kind == "secret" {
            value = String::new();
            if v.keep.unwrap_or(false) {
                ct = existing.get(&key).cloned().unwrap_or_default();
            } else if !raw.is_empty() {
                ct = match encrypt(&s, &p.workspace_id, &raw).await {
                    Ok(c) => c,
                    Err(r) => return r,
                };
            }
        }
        if let Err(e) = sqlx::query(
            "INSERT INTO env_vars (env_id, key, value, ciphertext, kind, enabled, sort) VALUES ($1::uuid,$2,$3,$4,$5,$6,$7)",
        )
        .bind(&id)
        .bind(&key)
        .bind(&value)
        .bind(&ct)
        .bind(&kind)
        .bind(v.enabled.unwrap_or(false))
        .bind(i as i32)
        .execute(&mut *tx)
        .await
        {
            return server_error(&e);
        }
    }
    if let Err(e) = item_versions::keep_environment(&mut tx, &p, &masker, &id, &was, "saved").await
    {
        return server_error(&e);
    }
    if let Err(e) = tx.commit().await {
        return server_error(&e);
    }
    let removed: Vec<String> = before
        .into_iter()
        .filter(|k| !seen.contains_key(k))
        .collect();
    audit_variables(
        &s,
        &p,
        &headers,
        peer,
        &id,
        seen.keys().cloned().collect(),
        removed,
        vec![],
    )
    .await;
    variables_json(&s.pool, &id).await
}

#[derive(Default)]
struct PatchIn {
    set: Option<BTreeMap<String, String>>,
    secrets: Option<BTreeMap<String, String>>,
    script: Option<BTreeMap<String, String>>,
    remove: Option<Vec<String>>,
    rename: Option<BTreeMap<String, String>>,
    enabled: Option<BTreeMap<String, bool>>,
    order: Option<Vec<String>>,
}

fn read_patch(obj: &Map<String, Value>) -> Result<PatchIn, String> {
    let f = Fields::new(obj, "", "");
    let strs = |name: &str| {
        read_map(
            &f,
            name,
            "string",
            |v| v.as_str().map(str::to_string),
            String::new,
        )
    };
    Ok(PatchIn {
        set: strs("set")?,
        secrets: strs("secrets")?,
        script: strs("script")?,
        remove: f.strings("remove")?,
        rename: strs("rename")?,
        enabled: read_map(&f, "enabled", "bool", |v| v.as_bool(), || false)?,
        order: f.strings("order")?,
    })
}

struct Change {
    key: String,
    value: String,
    ct: String,
    kind: &'static str,
    /// An empty secrets entry: keep the stored ciphertext.
    keep: bool,
}

/// Changes single variables in one transaction, so variables it does not name (and edits made
/// meanwhile) stay as they are. See the Go patchVariables for the body and the order of steps.
async fn patch_variables(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    let p = match editor(&s, &method, &uri, &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    if !env_in_workspace(&s.pool, &p.workspace_id, &id).await {
        return http_error(StatusCode::NOT_FOUND, "Environment not found");
    }
    let obj = match body_object(body, PATCH_TYPE).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    let input = match read_patch(&obj) {
        Ok(v) => v,
        Err(m) => return bad_json(m),
    };
    let mut changes: Vec<Change> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let groups = [
        (&input.set, "default"),
        (&input.secrets, "secret"),
        (&input.script, "script"),
    ];
    for (m, kind) in groups {
        let Some(m) = m else { continue };
        for (k, v) in m {
            let key = k.trim().to_string();
            if key.is_empty() {
                return http_error(StatusCode::BAD_REQUEST, "A variable needs a key");
            }
            if !seen.insert(key.clone()) {
                return http_error(
                    StatusCode::BAD_REQUEST,
                    &format!("Variable {key} appears twice"),
                );
            }
            let mut c = Change {
                key,
                value: v.clone(),
                ct: String::new(),
                kind,
                keep: false,
            };
            if kind == "secret" {
                if c.value.is_empty() {
                    c.keep = true;
                } else {
                    c.ct = match encrypt(&s, &p.workspace_id, &c.value).await {
                        Ok(x) => x,
                        Err(r) => return r,
                    };
                }
                c.value = String::new();
            }
            changes.push(c);
        }
    }
    // New rows go last in the order "order" lists them; the rest follow.
    let mut rank: HashMap<String, usize> = HashMap::new();
    for k in input.order.iter().flatten() {
        let k = k.trim();
        if !k.is_empty() {
            let n = rank.len();
            rank.entry(k.to_string()).or_insert(n);
        }
    }
    let rank_of = |k: &str| rank.get(k).copied().unwrap_or(rank.len());
    changes.sort_by_key(|c| rank_of(&c.key));
    let mut renames: Vec<(String, String)> = Vec::new();
    let mut renamed_from: HashSet<String> = HashSet::new();
    let mut renamed_to: HashMap<String, String> = HashMap::new();
    for (k, v) in input.rename.iter().flatten() {
        let (from, to) = (k.trim().to_string(), v.trim().to_string());
        if from.is_empty() || to.is_empty() {
            return http_error(StatusCode::BAD_REQUEST, "A variable needs a key");
        }
        if from == to {
            continue;
        }
        if renamed_from.contains(&from) {
            return http_error(
                StatusCode::BAD_REQUEST,
                &format!("Variable {from} appears twice"),
            );
        }
        if let Some(other) = renamed_to.get(&to) {
            return http_error(
                StatusCode::CONFLICT,
                &format!("Variables {other} and {from} can't both be renamed to {to}"),
            );
        }
        renamed_from.insert(from.clone());
        renamed_to.insert(to.clone(), from.clone());
        renames.push((from, to));
    }
    let typed: Vec<String> = input
        .secrets
        .iter()
        .flat_map(|m| m.values().cloned())
        .collect();
    let masker = match item_versions::masker(&s, &p.workspace_id, &typed).await {
        Ok(m) => m,
        Err(e) => return server_error(&format!("{e:#}")),
    };
    let mut tx = match s.pool.begin().await {
        Ok(t) => t,
        Err(e) => return server_error(&e),
    };
    // Reading it locks the environment, so a full PUT or another patch waits its turn.
    let was = match item_versions::environment(&mut tx, &p.workspace_id, &id).await {
        Ok(Some(b)) => b,
        Ok(None) => return http_error(StatusCode::NOT_FOUND, "Environment not found"),
        Err(e) => return server_error(&e),
    };
    let remove: Vec<String> = input.remove.clone().unwrap_or_default();
    if !remove.is_empty()
        && let Err(e) = sqlx::query("DELETE FROM env_vars WHERE env_id::text=$1 AND key = ANY($2)")
            .bind(&id)
            .bind(&remove)
            .execute(&mut *tx)
            .await
    {
        return server_error(&e);
    }
    if !renames.is_empty() {
        match rename_variables(&mut tx, &id, &renames).await {
            Err(e) => return server_error(&e),
            Ok(Some((st, m))) => return http_error(st, &m),
            Ok(None) => {}
        }
    }
    for c in &changes {
        if c.keep {
            let kind: Option<String> = match sqlx::query_scalar(
                "SELECT kind FROM env_vars WHERE env_id::text=$1 AND key=$2",
            )
            .bind(&id)
            .bind(&c.key)
            .fetch_optional(&mut *tx)
            .await
            {
                Ok(k) => k,
                Err(e) => return server_error(&e),
            };
            if kind.as_deref() != Some("secret") {
                return http_error(
                    StatusCode::BAD_REQUEST,
                    &format!("Give the secret {} a value", c.key),
                );
            }
            continue; // an existing secret: its ciphertext stays
        }
        if let Err(e) = sqlx::query(
            "INSERT INTO env_vars (env_id, key, value, ciphertext, kind, enabled, sort)
             VALUES ($1::uuid, $2, $3, $4, $5, true,
                     (SELECT COALESCE(max(sort)+1, 0) FROM env_vars WHERE env_id=$1::uuid))
             ON CONFLICT (env_id, key) DO UPDATE
             SET value=EXCLUDED.value, ciphertext=EXCLUDED.ciphertext, kind=EXCLUDED.kind, updated_at=now()",
        )
        .bind(&id)
        .bind(&c.key)
        .bind(&c.value)
        .bind(&c.ct)
        .bind(c.kind)
        .execute(&mut *tx)
        .await
        {
            return server_error(&e);
        }
    }
    for (k, on) in input.enabled.iter().flatten() {
        if let Err(e) = sqlx::query(
            "UPDATE env_vars SET enabled=$3, updated_at=now() WHERE env_id::text=$1 AND key=$2",
        )
        .bind(&id)
        .bind(k.trim())
        .bind(on)
        .execute(&mut *tx)
        .await
        {
            return server_error(&e);
        }
    }
    if let Err(e) = item_versions::keep_environment(&mut tx, &p, &masker, &id, &was, "saved").await
    {
        return server_error(&e);
    }
    if let Err(e) = tx.commit().await {
        return server_error(&e);
    }
    let mut changed: BTreeMap<String, ()> = BTreeMap::new();
    for c in &changes {
        changed.insert(c.key.clone(), ());
    }
    for k in input.enabled.iter().flat_map(|m| m.keys()) {
        changed.insert(k.trim().to_string(), ());
    }
    audit_variables(
        &s,
        &p,
        &headers,
        peer,
        &id,
        changed.into_keys().collect(),
        remove,
        renames,
    )
    .await;
    variables_json(&s.pool, &id).await
}

/// Applies renames together inside tx, after the patch's removes. A 409 when a new key names a
/// variable that stays. Each renamed row moves to a temporary key made from its id and from there
/// to its new key, so swaps and chains do not trip the unique key one row at a time. Old keys
/// that do not exist are skipped.
async fn rename_variables(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    env_id: &str,
    renames: &[(String, String)],
) -> Result<Option<(StatusCode, String)>, sqlx::Error> {
    let rows = sqlx::query("SELECT id::text, key FROM env_vars WHERE env_id::text=$1")
        .bind(env_id)
        .fetch_all(&mut **tx)
        .await?;
    let row_id: HashMap<String, String> = rows.iter().map(|r| (r.get(1), r.get(0))).collect();
    let apply: Vec<&(String, String)> = renames
        .iter()
        .filter(|(from, _)| row_id.contains_key(from))
        .collect();
    let away: HashSet<&str> = apply.iter().map(|(f, _)| f.as_str()).collect();
    for (_, to) in &apply {
        if row_id.contains_key(to) && !away.contains(to.as_str()) {
            return Ok(Some((
                StatusCode::CONFLICT,
                format!("A variable named {to} already exists"),
            )));
        }
    }
    if apply.is_empty() {
        return Ok(None);
    }
    let ids: Vec<String> = apply.iter().map(|(f, _)| row_id[f].clone()).collect();
    sqlx::query("UPDATE env_vars SET key='requara-rename:'||id::text WHERE id::text = ANY($1)")
        .bind(&ids)
        .execute(&mut **tx)
        .await?;
    for (i, (_, to)) in apply.iter().enumerate() {
        let res = sqlx::query("UPDATE env_vars SET key=$2, updated_at=now() WHERE id::text=$1")
            .bind(&ids[i])
            .bind(to)
            .execute(&mut **tx)
            .await;
        match res {
            Err(e) if unique_violation(&e) => {
                return Ok(Some((
                    StatusCode::CONFLICT,
                    format!("A variable named {to} already exists"),
                )));
            }
            Err(e) => return Err(e),
            Ok(_) => {}
        }
    }
    Ok(None)
}

struct UpdateIn {
    name: Option<String>,
    color: Option<String>,
}

/// Renames an environment or changes its colour.
async fn update_environment(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    let p = match editor(&s, &method, &uri, &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    let obj = match body_object(body, UPDATE_TYPE).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    let f = Fields::new(&obj, "", "");
    let input = match (|| -> Result<_, String> {
        Ok(UpdateIn {
            name: f.string("name")?,
            color: f.string("color")?,
        })
    })() {
        Ok(v) => v,
        Err(m) => return bad_json(m),
    };
    if input.name.as_deref().is_some_and(|n| n.trim().is_empty()) {
        return http_error(StatusCode::BAD_REQUEST, "Give the environment a name");
    }
    let name = input.name.as_deref().map(|n| n.trim().to_string());
    let masker = match item_versions::masker(&s, &p.workspace_id, &[]).await {
        Ok(m) => m,
        Err(e) => return server_error(&format!("{e:#}")),
    };
    let mut tx = match s.pool.begin().await {
        Ok(t) => t,
        Err(e) => return server_error(&e),
    };
    let before = match item_versions::environment(&mut tx, &p.workspace_id, &id).await {
        Ok(Some(b)) => b,
        Ok(None) => return http_error(StatusCode::NOT_FOUND, "Environment not found"),
        Err(e) => return server_error(&e),
    };
    let res = sqlx::query(
        "UPDATE environments SET name=COALESCE($3, name), color=COALESCE($4, color)
         WHERE workspace_id=$1::uuid AND id::text=$2 AND NOT is_global",
    )
    .bind(&p.workspace_id)
    .bind(&id)
    .bind(&name)
    .bind(&input.color)
    .execute(&mut *tx)
    .await;
    match res {
        Err(e) if unique_violation(&e) => {
            return http_error(
                StatusCode::CONFLICT,
                "An environment with that name already exists",
            );
        }
        Err(e) => return server_error(&e),
        Ok(r) if r.rows_affected() == 0 => {
            return http_error(StatusCode::NOT_FOUND, "Environment not found");
        }
        Ok(_) => {}
    }
    if let Err(e) =
        item_versions::keep_environment(&mut tx, &p, &masker, &id, &before, "saved").await
    {
        return server_error(&e);
    }
    if let Err(e) = tx.commit().await {
        return server_error(&e);
    }
    write_audit(
        &s,
        &p,
        &headers,
        peer,
        env_entry(
            &p,
            "environment.updated",
            &id,
            name.as_deref().unwrap_or(""),
        ),
    )
    .await;
    StatusCode::NO_CONTENT.into_response()
}

/// Deletes an environment and its variables. Globals stay.
async fn delete_environment(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let p = match editor(&s, &method, &uri, &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    let name = match item_versions::delete_environment(&s, &p, &id).await {
        Err(e) => return server_error(&format!("{e:#}")),
        Ok(None) => return http_error(StatusCode::NOT_FOUND, "Environment not found"),
        Ok(Some(name)) => name,
    };
    write_audit(
        &s,
        &p,
        &headers,
        peer,
        env_entry(&p, "environment.deleted", &id, &name),
    )
    .await;
    // Forget preferences that point at the deleted environment.
    for pref in ["activeEnvironmentId", "defaultEnvironmentId"] {
        if let Err(e) =
            sqlx::query("UPDATE users SET prefs = prefs - $1::text WHERE prefs->>$1 = $2")
                .bind(pref)
                .bind(&id)
                .execute(&s.pool)
                .await
        {
            return server_error(&e);
        }
    }
    StatusCode::NO_CONTENT.into_response()
}
