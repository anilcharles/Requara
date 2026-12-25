//! Version history of environments and collection settings (src/versions.rs says how secrets are
//! left out): what each save changed, going back to a version, and a deleted environment brought
//! back. Listed and restored like a request's versions.
//!
//! What a script sets (a variable of the "set by script" kind, or any value a send changes) is not
//! a version of its own; the next save keeps it apart from what that person changed.

use std::sync::Arc;

use anyhow::Result;
use axum::{
    Router,
    http::StatusCode,
    response::Response,
    routing::{MethodFilter, on},
};
use requara_ask::mask::{MASK, Masker};
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};

use super::{
    AppState,
    call::{Call, only},
    collections::{CollSettings, load_settings_conn},
    go_time,
    versions::{Deleted, VersionOut, author, put_deleted, retention_days, writing},
};
use crate::call_handler;
use crate::http::{
    errors::{http_error, server_error, write_json},
    identify::Principal,
    mcpredact::workspace_secrets,
};
use crate::versions;

const LISTED: i64 = 50;
const ENVIRONMENT: &str = "environment";
const COLLECTION: &str = "collection";

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/environments/{id}/versions",
            only(
                on(MethodFilter::GET, call_handler!(list_environment)),
                &["GET"],
            ),
        )
        .route(
            "/api/environments/{id}/versions/{version}/restore",
            only(
                on(MethodFilter::POST, call_handler!(restore_environment)),
                &["POST"],
            ),
        )
        .route(
            "/api/collections/{id}/versions",
            only(
                on(MethodFilter::GET, call_handler!(list_collection)),
                &["GET"],
            ),
        )
        .route(
            "/api/collections/{id}/versions/{version}/restore",
            only(
                on(MethodFilter::POST, call_handler!(restore_collection)),
                &["POST"],
            ),
        )
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Var {
    key: String,
    value: String,
    kind: String,
    enabled: bool,
    ciphertext: String,
}

/// An environment as it is stored.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Environment {
    name: String,
    color: String,
    is_global: bool,
    sort: i32,
    vars: Vec<Var>,
    /// When it last changed, as far as the rows say.
    at: String,
}

impl Environment {
    /// What a version holds, before masking: no secret value and nothing a script sets.
    fn doc(&self) -> Value {
        let vars: Vec<Value> = self
            .vars
            .iter()
            .map(|v| {
                let value = if v.kind == "default" { &v.value } else { "" };
                json!({"key": v.key, "value": value, "kind": v.kind, "enabled": v.enabled})
            })
            .collect();
        json!({"name": self.name, "color": self.color, "variables": vars})
    }

    fn sealed(&self, key: &str) -> Option<&str> {
        self.vars
            .iter()
            .find(|v| v.key == key && v.kind == "secret")
            .map(|v| v.ciphertext.as_str())
    }
}

/// Reads an environment and holds its row until the transaction ends.
pub(super) async fn environment(
    conn: &mut PgConnection,
    ws: &str,
    id: &str,
) -> Result<Option<Environment>, sqlx::Error> {
    let Some(e) = sqlx::query(
        "SELECT name, color, is_global, sort FROM environments
         WHERE workspace_id=$1::uuid AND id::text=$2 FOR UPDATE",
    )
    .bind(ws)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    else {
        return Ok(None);
    };
    let rows = sqlx::query(
        "SELECT key, value, kind, enabled, ciphertext,
                to_char(max(updated_at) OVER () AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS at
         FROM env_vars WHERE env_id::text=$1 ORDER BY sort, key",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let mut vars = vec![];
    let mut at = String::new();
    for r in &rows {
        at = r.try_get("at")?;
        vars.push(Var {
            key: r.try_get("key")?,
            value: r.try_get("value")?,
            kind: r.try_get("kind")?,
            enabled: r.try_get("enabled")?,
            ciphertext: r.try_get("ciphertext")?,
        });
    }
    Ok(Some(Environment {
        name: e.try_get("name")?,
        color: e.try_get("color")?,
        is_global: e.try_get("is_global")?,
        sort: e.try_get("sort")?,
        vars,
        at,
    }))
}

struct NewVersion<'a> {
    kind: &'a str,
    item: &'a str,
    doc: &'a Value,
    action: &'a str,
    secrets_changed: bool,
    author: Option<String>,
    name: String,
    at: Option<&'a str>,
}

async fn insert(conn: &mut PgConnection, ws: &str, v: NewVersion<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO item_versions (workspace_id, kind, item_id, doc, action, secrets_changed, author_id, author_name, created_at)
         VALUES ($1::uuid, $2, $3::uuid, $4::text::jsonb, $5, $6, $7, $8, COALESCE($9::text::timestamptz, now()))",
    )
    .bind(ws)
    .bind(v.kind)
    .bind(v.item)
    .bind(v.doc.to_string())
    .bind(v.action)
    .bind(v.secrets_changed)
    .bind(v.author)
    .bind(v.name)
    .bind(v.at)
    .execute(conn)
    .await?;
    Ok(())
}

/// A change to be kept: the documents before and after it, both unmasked.
struct Saved<'a> {
    kind: &'a str,
    item: &'a str,
    before: Value,
    after: Value,
    /// When what was there before was saved.
    before_at: &'a str,
    /// A stored secret was given another value.
    new_secret: bool,
    action: &'a str,
}

async fn keep(
    conn: &mut PgConnection,
    p: &Principal,
    masker: &Masker,
    s: Saved<'_>,
) -> Result<(), sqlx::Error> {
    if s.before == s.after && !s.new_secret {
        return Ok(());
    }
    writing(conn).await?;
    let ws = &p.workspace_id;
    let (before, after) = (masker.value(&s.before), masker.value(&s.after));
    let latest: Option<String> = sqlx::query_scalar(
        "SELECT doc::text FROM item_versions WHERE workspace_id=$1::uuid AND kind=$2 AND item_id::text=$3
         ORDER BY seq DESC LIMIT 1",
    )
    .bind(ws)
    .bind(s.kind)
    .bind(s.item)
    .fetch_optional(&mut *conn)
    .await?;
    let unsaved = match &latest {
        None => Some(("original", (!s.before_at.is_empty()).then_some(s.before_at))),
        // Something other than a save changed it since: a script, during a send.
        Some(l) => {
            let l: Value = serde_json::from_str(l).unwrap_or_default();
            (masker.value(&l) != before).then_some(("script", None))
        }
    };
    if let Some((action, at)) = unsaved {
        insert(
            conn,
            ws,
            NewVersion {
                kind: s.kind,
                item: s.item,
                doc: &before,
                action,
                secrets_changed: false,
                author: None,
                name: String::new(),
                at,
            },
        )
        .await?;
    }
    let (by, name) = author(p);
    insert(
        conn,
        ws,
        NewVersion {
            kind: s.kind,
            item: s.item,
            doc: &after,
            action: s.action,
            secrets_changed: s.new_secret
                || versions::secrets_differ(&s.before, &before, &s.after, &after),
            author: by,
            name,
            at: None,
        },
    )
    .await
}

/// What hides the workspace's secrets, and the values `more` that are about to become some.
pub(super) async fn masker(s: &AppState, ws: &str, more: &[String]) -> Result<Masker> {
    let mut secrets = workspace_secrets(s, ws).await?;
    secrets.extend_from_slice(more);
    Ok(Masker::new(&secrets))
}

/// Keeps the version a save of an environment made, in the save's transaction.
pub(super) async fn keep_environment(
    conn: &mut PgConnection,
    p: &Principal,
    masker: &Masker,
    id: &str,
    before: &Environment,
    action: &str,
) -> Result<(), sqlx::Error> {
    let Some(after) = environment(conn, &p.workspace_id, id).await? else {
        return Ok(());
    };
    let new_secret = after
        .vars
        .iter()
        .filter(|v| v.kind == "secret" && !v.ciphertext.is_empty())
        .any(|v| before.sealed(&v.key) != Some(v.ciphertext.as_str()));
    keep(
        conn,
        p,
        masker,
        Saved {
            kind: ENVIRONMENT,
            item: id,
            before: before.doc(),
            after: after.doc(),
            before_at: &before.at,
            new_secret,
            action,
        },
    )
    .await?;
    if new_secret {
        scrub(conn, masker, id, &after).await?;
    }
    Ok(())
}

/// Takes a value that is a secret now out of the versions kept while it was not.
async fn scrub(
    conn: &mut PgConnection,
    masker: &Masker,
    id: &str,
    now: &Environment,
) -> Result<(), sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id::text AS id, doc::text AS doc FROM item_versions WHERE kind='environment' AND item_id::text=$1",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    for r in &rows {
        let doc: Value = serde_json::from_str(&r.try_get::<String, _>("doc")?).unwrap_or_default();
        let mut clean = masker.value(&doc);
        for v in clean["variables"].as_array_mut().into_iter().flatten() {
            let secret = v["key"].as_str().is_some_and(|k| now.sealed(k).is_some());
            if secret && v["value"].as_str().is_some_and(|x| !x.is_empty()) {
                v["value"] = json!(MASK);
            }
        }
        if clean != doc {
            sqlx::query("UPDATE item_versions SET doc=$2::text::jsonb WHERE id::text=$1")
                .bind(r.try_get::<String, _>("id")?)
                .bind(clean.to_string())
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

/// A collection's settings, their row held until the transaction ends.
pub(super) async fn collection(
    conn: &mut PgConnection,
    ws: &str,
    id: &str,
) -> Result<Option<(CollSettings, String)>, sqlx::Error> {
    // An API's settings have no row until they are first saved.
    let at: Option<String> = sqlx::query_scalar(
        "SELECT to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')
         FROM collections WHERE workspace_id=$1::uuid AND (id::text=$2 OR api_id::text=$2) FOR UPDATE",
    )
    .bind(ws)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(load_settings_conn(conn, ws, id)
        .await?
        .map(|s| (s, at.unwrap_or_default())))
}

fn settings_doc(s: &CollSettings) -> Value {
    json!({
        "name": s.name,
        "description": s.description,
        "variables": s.variables,
        "auth": s.auth,
        "preScript": s.pre_script,
        "postScript": s.post_script,
    })
}

/// Keeps the version a save of a collection's settings made, in the save's transaction.
pub(super) async fn keep_collection(
    conn: &mut PgConnection,
    p: &Principal,
    masker: &Masker,
    before: &(CollSettings, String),
    action: &str,
) -> Result<(), sqlx::Error> {
    let (old, at) = before;
    let Some(new) = load_settings_conn(conn, &p.workspace_id, &old.id).await? else {
        return Ok(());
    };
    keep(
        conn,
        p,
        masker,
        Saved {
            kind: COLLECTION,
            item: &old.id,
            before: settings_doc(old),
            after: settings_doc(&new),
            before_at: at,
            new_secret: false,
            action,
        },
    )
    .await
}

// ----- listing -----

async fn list(c: &Call, kind: &str, masker: &Masker, id: &str) -> Result<Vec<VersionOut>> {
    let rows = sqlx::query(
        "SELECT id::text AS id, doc::text AS doc, action, secrets_changed, author_name,
                to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') AS created
         FROM item_versions WHERE workspace_id=$1::uuid AND kind=$2 AND item_id::text=$3
         ORDER BY seq DESC LIMIT $4",
    )
    .bind(c.ws())
    .bind(kind)
    .bind(id)
    .bind(LISTED + 1)
    .fetch_all(&c.s.pool)
    .await?;
    // Masked again: what was stored as a secret since is hidden in older versions too.
    let docs = rows
        .iter()
        .map(|r| {
            let doc = serde_json::from_str(&r.try_get::<String, _>("doc")?).unwrap_or_default();
            Ok(masker.value(&doc))
        })
        .collect::<Result<Vec<Value>, sqlx::Error>>()?;
    let fields: &[(&str, &'static str)] = if kind == ENVIRONMENT {
        &versions::ENVIRONMENT_FIELDS
    } else {
        &versions::COLLECTION_FIELDS
    };
    let mut out = vec![];
    for (i, r) in rows.iter().take(LISTED as usize).enumerate() {
        out.push(VersionOut {
            id: r.try_get("id")?,
            author: r.try_get("author_name")?,
            created_at: go_time(&r.try_get::<String, _>("created")?),
            action: r.try_get("action")?,
            secrets_changed: r.try_get("secrets_changed")?,
            changes: docs
                .get(i + 1)
                .map(|older| versions::changes_in(fields, older, &docs[i]))
                .unwrap_or_default(),
        });
    }
    Ok(out)
}

async fn listed(c: &Call, kind: &str, id: Option<String>, missing: &str) -> Response {
    let Some(id) = id else {
        return http_error(StatusCode::NOT_FOUND, missing);
    };
    let out = match masker(&c.s, c.ws(), &[]).await {
        Ok(m) => list(c, kind, &m, &id).await,
        Err(e) => Err(e),
    };
    match out {
        Ok(out) => write_json(
            StatusCode::OK,
            &json!({"versions": out, "retentionDays": retention_days(&c.s.pool).await}),
        ),
        Err(e) => server_error(&e),
    }
}

async fn list_environment(c: Call) -> Response {
    let id = sqlx::query_scalar::<_, String>(
        "SELECT id::text FROM environments WHERE workspace_id=$1::uuid AND id::text=$2",
    )
    .bind(c.ws())
    .bind(c.param("id"))
    .fetch_optional(&c.s.pool)
    .await;
    match id {
        Ok(id) => listed(&c, ENVIRONMENT, id, "Environment not found").await,
        Err(e) => server_error(&e),
    }
}

async fn list_collection(c: Call) -> Response {
    match super::collections::load_settings(&c.s.pool, c.ws(), &c.param("id")).await {
        Ok(s) => listed(&c, COLLECTION, s.map(|s| s.id), "Collection not found").await,
        Err(e) => server_error(&e),
    }
}

// ----- restoring -----

async fn kept_doc(
    conn: &mut PgConnection,
    ws: &str,
    kind: &str,
    item: &str,
    version: &str,
) -> Result<Option<Value>> {
    let doc: Option<String> = sqlx::query_scalar(
        "SELECT doc::text FROM item_versions WHERE workspace_id=$1::uuid AND kind=$2 AND item_id::text=$3 AND id::text=$4",
    )
    .bind(ws)
    .bind(kind)
    .bind(item)
    .bind(version)
    .fetch_optional(conn)
    .await?;
    Ok(doc.map(|d| serde_json::from_str(&d)).transpose()?)
}

fn answer(missing: Result<Option<Vec<String>>>) -> Response {
    match missing {
        Ok(Some(missing)) => write_json(StatusCode::OK, &json!({"missing": missing})),
        Ok(None) => http_error(StatusCode::NOT_FOUND, "Version not found"),
        Err(e) => server_error(&e),
    }
}

/// A kept variable's value, its hidden part taken from the variable as it is now. The second
/// result is false when that left something out.
fn plain_value(kept: &Value, current: Option<&Var>, masker: &Masker) -> (String, bool) {
    let current = current.map_or(Value::Null, |v| {
        json!({"variables": [{"key": v.key, "value": v.value, "kind": v.kind, "enabled": kept["enabled"]}]})
    });
    let (v, lost) = versions::reveal(&json!({"variables": [kept]}), &current, masker);
    let value = v["variables"][0]["value"].as_str().unwrap_or_default();
    (value.to_string(), lost.is_empty())
}

/// The variables a restore leaves, and the names of those whose value has to be typed again.
/// A stored secret stays as it is now, also one added since the version: history can't give a
/// secret back, so a restore never takes one away.
fn restored_vars(kept: &Value, current: &[Var], masker: &Masker) -> (Vec<Var>, Vec<String>) {
    let mut out: Vec<Var> = vec![];
    let mut missing = vec![];
    for k in kept["variables"].as_array().into_iter().flatten() {
        let key = k["key"].as_str().unwrap_or_default().to_string();
        let kind = k["kind"].as_str().unwrap_or("default").to_string();
        let now = current.iter().find(|v| v.key == key);
        let mut var = Var {
            enabled: k["enabled"] == Value::Bool(true),
            value: String::new(),
            ciphertext: String::new(),
            key,
            kind,
        };
        if let Some(secret) = now.filter(|v| v.kind == "secret") {
            var.kind = "secret".into();
            var.ciphertext = secret.ciphertext.clone();
        } else if var.kind == "secret" {
            missing.push(var.key.clone());
        } else if var.kind == "script" {
            var.value = now
                .filter(|v| v.kind == "script")
                .map(|v| v.value.clone())
                .unwrap_or_default();
        } else {
            let (value, whole) = plain_value(k, now, masker);
            var.value = value;
            if !whole {
                missing.push(var.key.clone());
            }
        }
        out.push(var);
    }
    for v in current.iter().filter(|v| v.kind == "secret") {
        if !out.iter().any(|x| x.key == v.key) {
            out.push(v.clone());
        }
    }
    (out, missing)
}

async fn put_vars(conn: &mut PgConnection, env: &str, vars: &[Var]) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM env_vars WHERE env_id::text=$1")
        .bind(env)
        .execute(&mut *conn)
        .await?;
    for (i, v) in vars.iter().enumerate() {
        sqlx::query(
            "INSERT INTO env_vars (env_id, key, value, ciphertext, kind, enabled, sort) VALUES ($1::uuid,$2,$3,$4,$5,$6,$7)",
        )
        .bind(env)
        .bind(&v.key)
        .bind(&v.value)
        .bind(&v.ciphertext)
        .bind(&v.kind)
        .bind(v.enabled)
        .bind(i as i32)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

async fn environment_restored(c: &Call) -> Result<Option<Vec<String>>> {
    let masker = masker(&c.s, c.ws(), &[]).await?;
    let id = c.param("id");
    let mut tx = c.s.pool.begin().await?;
    writing(&mut tx).await?;
    let Some(current) = environment(&mut tx, c.ws(), &id).await? else {
        return Ok(None);
    };
    let Some(kept) = kept_doc(&mut tx, c.ws(), ENVIRONMENT, &id, &c.param("version")).await? else {
        return Ok(None);
    };
    let (vars, missing) = restored_vars(&kept, &current.vars, &masker);
    // A name another environment has taken since stays with it; Globals keeps its own.
    if !current.is_global {
        sqlx::query(
            "UPDATE environments SET color=$2, name = CASE WHEN EXISTS
               (SELECT 1 FROM environments o WHERE o.workspace_id=$3::uuid AND o.name=$4 AND o.id::text<>$1)
               THEN name ELSE $4 END
             WHERE id::text=$1",
        )
        .bind(&id)
        .bind(kept["color"].as_str().unwrap_or(&current.color))
        .bind(c.ws())
        .bind(kept["name"].as_str().unwrap_or(&current.name))
        .execute(&mut *tx)
        .await?;
    }
    put_vars(&mut tx, &id, &vars).await?;
    keep_environment(&mut tx, &c.p, &masker, &id, &current, "restored").await?;
    tx.commit().await?;
    c.audit_write(
        "environment.version_restored",
        ENVIRONMENT,
        &id,
        &current.name,
    )
    .await;
    Ok(Some(missing))
}

async fn restore_environment(c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    answer(environment_restored(&c).await)
}

async fn collection_restored(c: &Call) -> Result<Option<Vec<String>>> {
    let masker = masker(&c.s, c.ws(), &[]).await?;
    let mut tx = c.s.pool.begin().await?;
    writing(&mut tx).await?;
    let Some(current) = collection(&mut tx, c.ws(), &c.param("id")).await? else {
        return Ok(None);
    };
    let s = &current.0;
    let Some(kept) = kept_doc(&mut tx, c.ws(), COLLECTION, &s.id, &c.param("version")).await?
    else {
        return Ok(None);
    };
    let (whole, missing) = versions::reveal(&kept, &settings_doc(s), &masker);
    let text = |k: &str| whole[k].as_str().unwrap_or_default().to_string();
    // An API's collection is named after the API.
    let name = if s.kind == "api" {
        s.name.clone()
    } else {
        text("name")
    };
    super::collections::write_settings(
        &mut tx,
        c.ws(),
        s,
        &CollSettings {
            name: name.clone(),
            description: text("description"),
            variables: serde_json::from_value(whole["variables"].clone())?,
            auth: serde_json::from_value(whole["auth"].clone())?,
            pre_script: text("preScript"),
            post_script: text("postScript"),
            ..s.clone()
        },
    )
    .await?;
    keep_collection(&mut tx, &c.p, &masker, &current, "restored").await?;
    tx.commit().await?;
    c.audit_write("collection.version_restored", COLLECTION, &s.id, &name)
        .await;
    Ok(Some(missing))
}

async fn restore_collection(c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    answer(collection_restored(&c).await)
}

// ----- deleted environments -----

/// Deletes an environment, keeping what brings it back. Its name; None when there is none or it
/// is Globals.
pub(super) async fn delete_environment(
    s: &AppState,
    p: &Principal,
    id: &str,
) -> Result<Option<String>> {
    let ws = &p.workspace_id;
    let masker = masker(s, ws, &[]).await?;
    let mut tx = s.pool.begin().await?;
    writing(&mut tx).await?;
    let Some(env) = environment(&mut tx, ws, id).await? else {
        return Ok(None);
    };
    if env.is_global {
        return Ok(None);
    }
    let mut doc = masker.value(&env.doc());
    doc["sort"] = json!(env.sort);
    let count = env.vars.len();
    let id: String = sqlx::query_scalar(
        "DELETE FROM environments WHERE workspace_id=$1::uuid AND id::text=$2 RETURNING id::text",
    )
    .bind(ws)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    put_deleted(
        &mut tx,
        ws,
        p,
        Deleted {
            kind: ENVIRONMENT,
            id: &id,
            name: &env.name,
            place: format!("{count} variable{}", if count == 1 { "" } else { "s" }),
            requests: vec![],
            doc,
            files: Default::default(),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Some(env.name))
}

/// Puts a deleted environment back under its old id, so its versions are its own again. Returns
/// the variables to type again.
pub(super) async fn undelete_environment(
    conn: &mut PgConnection,
    ws: &str,
    id: &str,
    doc: &Value,
    masker: &Masker,
) -> Result<Vec<String>> {
    let base = doc["name"].as_str().unwrap_or("Environment");
    let mut number = 1;
    loop {
        let name = match number {
            1 => base.to_string(),
            n => format!("{base} ({n})"),
        };
        let made = sqlx::query(
            "INSERT INTO environments (id, workspace_id, name, color, sort) VALUES ($1::uuid,$2::uuid,$3,$4,$5)
             ON CONFLICT (workspace_id, name) DO NOTHING",
        )
        .bind(id)
        .bind(ws)
        .bind(&name)
        .bind(doc["color"].as_str().unwrap_or("#1677FF"))
        .bind(doc["sort"].as_i64().unwrap_or(100) as i32)
        .execute(&mut *conn)
        .await?;
        if made.rows_affected() == 1 {
            break;
        }
        number += 1;
    }
    let (vars, missing) = restored_vars(doc, &[], masker);
    put_vars(conn, id, &vars).await?;
    Ok(missing)
}

/// The part of the daily removal that is about these versions (see `versions::prune`).
pub(super) async fn prune(conn: &mut PgConnection, days: i64) -> Result<(), sqlx::Error> {
    if days > 0 {
        sqlx::query(
            "DELETE FROM item_versions v WHERE v.created_at < now() - make_interval(days => $1::int)
             AND EXISTS (SELECT 1 FROM item_versions w WHERE w.item_id = v.item_id
                         AND w.seq > v.seq AND w.created_at < now() - make_interval(days => $1::int))",
        )
        .bind(days)
        .execute(&mut *conn)
        .await?;
    }
    sqlx::query(
        "DELETE FROM item_versions v WHERE
           NOT EXISTS (SELECT 1 FROM environments e WHERE e.id = v.item_id)
           AND NOT EXISTS (SELECT 1 FROM collections c WHERE c.id = v.item_id OR c.api_id = v.item_id)
           AND NOT EXISTS (SELECT 1 FROM deleted_items d WHERE d.item_id = v.item_id)",
    )
    .execute(conn)
    .await?;
    Ok(())
}
