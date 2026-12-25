//! Sending a saved request (internal/api/requests.go: sendRequest, sendDoc, saveHistory): what its
//! collection and environment give it, the send, and what the send leaves behind (cookies, the
//! variables its scripts set, the History entry).

use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use anyhow::Result;
use axum::{
    Router,
    http::{HeaderMap, StatusCode, header},
    response::Response,
    routing::{MethodFilter, on},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::call::{Call, only};
use super::collections::load_settings;
use super::cookies::{load_cookies, save_cookies};
use super::requests::{FILES_TOO_BIG, MAX_REQUEST_BODY, RequestDoc, load_request, request_too_big};
use super::variables::{
    apply_script_vars, globals_env, resolve_vars, store_collection_vars, undecryptable_note,
};
use super::{AppState, admin};
use crate::call_handler;
use crate::http::{
    audit::{self, AuditEntry},
    errors::{http_error, server_error, write_json},
    identify::Principal,
};
use crate::jobs::monitor_runs::LONGEST;
use crate::runner::{
    send::SendResult,
    spec::{Auth, KV},
};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new().route(
        "/api/requests/{id}/send",
        only(
            on(MethodFilter::POST, call_handler!(send_request)),
            &["POST"],
        ),
    )
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct SendIn {
    /// Unsaved edits from the editor.
    draft: Option<RequestDoc>,
    environment_id: String,
    /// The Collection Runner's iteration data.
    data: BTreeMap<String, String>,
}

/// Keys in the order Go writes its map.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SendOut {
    environment: String,
    history_id: String,
    result: SendResult,
}

/// Whether the call came without a body (Go's r.ContentLength == 0).
pub fn no_body(h: &HeaderMap) -> bool {
    match h.get(header::CONTENT_LENGTH) {
        Some(n) => n.as_bytes() == b"0",
        None => !h.contains_key(header::TRANSFER_ENCODING),
    }
}

async fn send_request(mut c: Call) -> Response {
    let saved = match load_request(&c.s.pool, c.ws(), &c.param("id")).await {
        Ok(Some(d)) => d,
        Ok(None) => return http_error(StatusCode::NOT_FOUND, "Request not found"),
        Err(e) => return server_error(&e),
    };
    // The draft carries the editor's files, like a saved request.
    let input = if no_body(&c.headers) {
        SendIn::default()
    } else {
        match c.json_limit::<SendIn>(MAX_REQUEST_BODY).await {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
    let doc = match input.draft {
        None => saved,
        Some(d) if request_too_big(&d) => {
            return http_error(StatusCode::PAYLOAD_TOO_LARGE, FILES_TOO_BIG);
        }
        Some(d) => RequestDoc {
            id: saved.id,
            api_id: saved.api_id,
            collection_id: saved.collection_id,
            ..d
        },
    };
    match send_doc(&c.s, &c.p, doc, &input.environment_id, &input.data).await {
        Ok(sent) => {
            let out = SendOut {
                environment: sent.environment,
                history_id: sent.history_id,
                result: sent.result,
            };
            write_json(StatusCode::OK, &out)
        }
        Err(e) => server_error(&format!("{e:#}")),
    }
}

/// What a request gets from its collection or API.
struct Inherited {
    vars: Vec<KV>,
    auth: Auth,
    pre: String,
    post: String,
}

/// Go's inheritFor. A request of no collection, or of one that can't be read, gets nothing.
async fn inherit_for(s: &AppState, ws: &str, d: &RequestDoc) -> Inherited {
    let settings = match d.collection_id.as_ref().or(d.api_id.as_ref()) {
        Some(id) => load_settings(&s.pool, ws, id).await.ok().flatten(),
        None => None,
    };
    let Some(c) = settings else {
        return Inherited {
            vars: vec![],
            auth: Auth {
                kind: "inherit".into(),
                ..Default::default()
            },
            pre: String::new(),
            post: String::new(),
        };
    };
    // The runner's spec of a request with the collection's settings has them in its own types.
    let spec = RequestDoc {
        params: c.variables,
        auth: c.auth,
        ..Default::default()
    }
    .spec();
    Inherited {
        vars: spec.params,
        auth: spec.auth,
        pre: c.pre_script,
        post: c.post_script,
    }
}

/// Go's joinScripts: the collection's script, then the request's, each in its own block.
fn join_scripts(collection: &str, request: &str) -> String {
    if collection.trim().is_empty() {
        request.to_string()
    } else if request.trim().is_empty() {
        collection.to_string()
    } else {
        format!("{{\n{collection}\n}}\n{{\n{request}\n}}")
    }
}

/// A send that is done.
pub struct Sent {
    pub result: SendResult,
    /// The environment's name.
    pub environment: String,
    /// Empty when an admin turned History off.
    pub history_id: String,
}

/// Stops the scripts of a send whose caller went away: the future is dropped then, but a
/// script runs on a thread of its own.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn is_unset(a: &Auth) -> bool {
    a.kind.is_empty() || a.kind == "inherit"
}

/// Go's sendDoc: sends a request the way its collection and environment say, keeps what scripts
/// and cookies changed, and records it in History.
pub async fn send_doc(
    s: &AppState,
    p: &Principal,
    d: RequestDoc,
    env_id: &str,
    data: &BTreeMap<String, String>,
) -> Result<Sent> {
    let inherited = inherit_for(s, &p.workspace_id, &d).await;
    let mut rv = resolve_vars(s, p, env_id, &inherited.vars).await?;
    for (k, v) in data {
        rv.vars.insert(k.clone(), v.clone());
        rv.scopes.data.insert(k.clone(), v.clone());
    }
    let mut spec = d.spec();
    if is_unset(&spec.auth) {
        spec.auth = inherited.auth;
    }
    if is_unset(&spec.auth) {
        spec.auth = if rv.vars.contains_key("secret_key") {
            Auth {
                kind: "bearer".into(),
                token: "{{secret_key}}".into(),
                ..Default::default()
            }
        } else {
            Auth {
                kind: "none".into(),
                ..Default::default()
            }
        };
    }
    if spec.settings.timeout_ms == 0
        && let Some(t) = p.prefs.get("defaultTimeoutMs").and_then(Value::as_f64)
    {
        spec.settings.timeout_ms = t as i64;
    }
    if !p.monitor_id.is_empty() {
        // The run ends after this long, and an event stream is read until its request's timeout.
        spec.settings.timeout_ms = spec.settings.timeout_ms.min(LONGEST.as_millis() as i64);
    }
    spec.cookies = load_cookies(&s.pool, p).await;
    spec.pre_script = join_scripts(&inherited.pre, &spec.pre_script);
    spec.post_script = join_scripts(&inherited.post, &spec.post_script);
    spec.scopes = Some(rv.scopes);

    let cancel = StopOnDrop(Arc::default());
    let mut res = s
        .services
        .runner
        .send_cancellable(spec, rv.vars, rv.secrets, Some(cancel.0.clone()))
        .await;

    // The cookie jar is per-user state, like History: cookies a send saves are not audited.
    // Deleting cookies through the API is. The jar keeps the real values; the answer's are masked.
    if !res.jar_cookies.is_empty() && !p.user_id.is_empty() {
        save_cookies(&s.pool, p, &res.jar_cookies).await;
    }
    if p.can_edit() {
        let errs = keep_variables(s, p, &d, &rv.env_id, &rv.global_id, &res).await;
        if !errs.is_empty() {
            res.script_error = format!(
                "{} (couldn't save variables: {})",
                res.script_error,
                errs.join("; ")
            )
            .trim()
            .to_string();
        }
    }
    if !rv.unreadable.is_empty() {
        res.script_error = format!(
            "{} {}",
            undecryptable_note(&rv.unreadable),
            res.script_error
        )
        .trim()
        .to_string();
    }
    let history_id = save_history(s, p, &d, &rv.env_name, &res).await?;
    Ok(Sent {
        result: res,
        environment: rv.env_name,
        history_id,
    })
}

/// Stores what the scripts set, each scope where it lives. Without a collection, or a globals
/// environment, the changes go to the environment. Returns what went wrong.
async fn keep_variables(
    s: &AppState,
    p: &Principal,
    d: &RequestDoc,
    env_id: &str,
    global_id: &str,
    res: &SendResult,
) -> Vec<String> {
    let ws = &p.workspace_id;
    let mut errs = Vec::new();
    let mut env_changes = res.env_changes.clone();
    if !res.collection_changes.is_empty() {
        match d.collection_id.as_ref().or(d.api_id.as_ref()) {
            None => env_changes.extend(res.collection_changes.clone()),
            Some(id) => match store_collection_vars(&s.pool, ws, id, &res.collection_changes).await
            {
                Ok(true) => {
                    let names = res.collection_changes.keys().cloned().collect();
                    audit_script_vars(s, p, "collection", id, names, false).await;
                }
                Ok(false) => {} // deleted meanwhile: nothing stored, nothing to tell
                Err(e) => errs.push(format!("{e:#}")),
            },
        }
    }
    if !res.global_changes.is_empty() {
        match globals_env(&s.pool, ws, global_id).await {
            Ok(id) => errs.extend(store_env(s, p, &id, &res.global_changes).await),
            Err(e) => errs.push(e.to_string()),
        }
    }
    if !env_changes.is_empty() && !env_id.is_empty() {
        errs.extend(store_env(s, p, env_id, &env_changes).await);
    }
    errs
}

async fn store_env(
    s: &AppState,
    p: &Principal,
    env_id: &str,
    changes: &BTreeMap<String, String>,
) -> Option<String> {
    let (applied, done) = apply_script_vars(s, &p.workspace_id, env_id, changes).await;
    audit_script_vars(s, p, "environment", env_id, applied, done.is_err()).await;
    done.err().map(|e| format!("{e:#}"))
}

/// Go's auditScriptVars: the names a send's scripts stored in a collection or an environment,
/// never their values. When saving stopped part-way the outcome is failure, and the row names
/// what was stored before that.
async fn audit_script_vars(
    s: &AppState,
    p: &Principal,
    target: &str,
    id: &str,
    names: Vec<String>,
    failed: bool,
) {
    if names.is_empty() {
        return;
    }
    let mut e = AuditEntry {
        action: format!("{target}.variables_set_by_script"),
        target_type: target.into(),
        target_id: id.into(),
        workspace_id: p.workspace_id.clone(),
        side_record: true,
        ..Default::default()
    };
    e.details.insert("variables".into(), names.into());
    if failed {
        e.outcome = "failure".into();
    }
    audit::write(&s.pool, None, Some(p), "", "", e).await;
}

/// Bodies up to this size stay in the history table.
const INLINE_BODY_LIMIT: usize = 64 << 10;

/// Go's isRequestGone: the request of a History entry was deleted while its send ran.
fn is_request_gone(e: &sqlx::Error) -> bool {
    e.as_database_error().is_some_and(|d| {
        d.code().as_deref() == Some("23503") && d.constraint() == Some("history_request_id_fkey")
    })
}

/// Go's saveHistory: the entry's id, or "" when an admin turned History off.
async fn save_history(
    s: &AppState,
    p: &Principal,
    d: &RequestDoc,
    env_name: &str,
    res: &SendResult,
) -> Result<String> {
    if !admin::load_settings(s).await.history_enabled {
        return Ok(String::new());
    }
    let keep = p.prefs.get("saveResponses").and_then(Value::as_bool) != Some(false);
    let body = if keep { res.body.as_str() } else { "" };
    let large = body.len() > INLINE_BODY_LIMIT;
    let [req_headers, res_headers, timeline, tests] = [
        serde_json::to_string(&res.request_headers)?,
        serde_json::to_string(&res.headers)?,
        serde_json::to_string(&res.timeline)?,
        serde_json::to_string(&res.tests)?,
    ];
    let insert = async |request_id: Option<&str>| {
        sqlx::query_scalar::<_, String>(
            "INSERT INTO history (workspace_id, user_id, request_id, api_id, method, url, status, duration_ms, size_bytes, env_name, error,
                                  req_headers, res_headers, res_body, timeline, tests)
             VALUES ($1::uuid,$2,$3::uuid,$4::uuid,$5,$6,$7,$8,$9,$10,$11,$12::text::jsonb,$13::text::jsonb,$14,$15::text::jsonb,$16::text::jsonb) RETURNING id::text",
        )
        .bind(&p.workspace_id)
        .bind(&p.user_id)
        .bind(request_id)
        .bind(&d.api_id)
        .bind(&res.method)
        .bind(&res.url)
        .bind(res.status as i32)
        .bind(res.duration_ms as i32)
        .bind(res.size_bytes as i32)
        .bind(env_name)
        .bind(&res.error)
        .bind(&req_headers)
        .bind(&res_headers)
        .bind(if large { "" } else { body })
        .bind(&timeline)
        .bind(&tests)
        .fetch_one(&s.pool)
        .await
    };
    let id = match insert(Some(&d.id)).await {
        // The request (or its collection) was deleted while the send ran. Keep the entry as if
        // it had been deleted afterwards: ON DELETE SET NULL would have cleared it then, too.
        Err(e) if is_request_gone(&e) => insert(None).await?,
        r => r?,
    };
    if large && let Some(store) = &s.services.objects {
        let object = format!("history/{id}");
        if store
            .put(&object, body.as_bytes(), "application/octet-stream")
            .await
            .is_ok()
        {
            let _ = sqlx::query("UPDATE history SET body_object=$2 WHERE id=$1::uuid")
                .bind(&id)
                .bind(&object)
                .execute(&s.pool)
                .await;
        }
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_are_joined_in_blocks_of_their_own() {
        assert_eq!(join_scripts(" ", "a"), "a");
        assert_eq!(join_scripts("a", "\n"), "a");
        assert_eq!(join_scripts("a", "b"), "{\na\n}\n{\nb\n}");
    }

    #[test]
    fn a_call_without_a_body_is_told_by_its_headers() {
        let mut h = HeaderMap::new();
        assert!(no_body(&h));
        h.insert(header::TRANSFER_ENCODING, "chunked".parse().unwrap());
        assert!(!no_body(&h));
        h.insert(header::CONTENT_LENGTH, "0".parse().unwrap());
        assert!(no_body(&h));
        h.insert(header::CONTENT_LENGTH, "2".parse().unwrap());
        assert!(!no_body(&h));
    }

    /// A Postgres error with a code and a constraint, as the driver reports one.
    #[derive(Debug)]
    struct PgErr(&'static str, &'static str);

    impl std::fmt::Display for PgErr {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{} on {}", self.0, self.1)
        }
    }

    impl std::error::Error for PgErr {}

    impl sqlx::error::DatabaseError for PgErr {
        fn message(&self) -> &str {
            "violation"
        }
        fn code(&self) -> Option<std::borrow::Cow<'_, str>> {
            Some(self.0.into())
        }
        fn constraint(&self) -> Option<&str> {
            Some(self.1)
        }
        fn as_error(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
            self
        }
        fn as_error_mut(&mut self) -> &mut (dyn std::error::Error + Send + Sync + 'static) {
            self
        }
        fn into_error(self: Box<Self>) -> Box<dyn std::error::Error + Send + Sync + 'static> {
            self
        }
        fn kind(&self) -> sqlx::error::ErrorKind {
            sqlx::error::ErrorKind::Other
        }
    }

    /// Go's TestIsRequestGoneIsOnlyTheRequestForeignKey.
    #[test]
    fn only_the_request_foreign_key_means_the_request_is_gone() {
        let db = |code, constraint| sqlx::Error::Database(Box::new(PgErr(code, constraint)));
        for (err, want) in [
            (db("23503", "history_request_id_fkey"), true),
            (db("23503", "history_api_id_fkey"), false),
            (db("23503", "history_user_id_fkey"), false),
            (db("23505", "history_request_id_fkey"), false),
            (sqlx::Error::PoolTimedOut, false),
        ] {
            assert_eq!(is_request_gone(&err), want, "{err}");
        }
    }
}
