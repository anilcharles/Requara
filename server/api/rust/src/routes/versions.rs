//! Version history of saved requests (src/versions.rs says what a version holds): the versions of
//! a request and going back to one, the deleted requests, collections and environments and
//! bringing them back, and the daily removal of what is older than the admin keeps.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::{
    Router,
    http::{Method, StatusCode},
    response::Response,
    routing::{MethodFilter, on},
};
use requara_ask::mask::Masker;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, Row};

use super::{
    AppState,
    call::{Call, only},
    go_time, item_versions,
    requests::{self, REQUEST_COLS, RequestDoc, scan_request},
};
use crate::call_handler;
use crate::http::{
    errors::{http_error, server_error, write_json},
    identify::{Principal, key_allows},
    mcpredact::workspace_secrets,
};
use crate::versions;

/// The most versions a request's list shows.
const LISTED: usize = 50;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/requests/{id}/versions",
            only(
                on(MethodFilter::GET, call_handler!(list_versions)),
                &["GET"],
            ),
        )
        .route(
            "/api/requests/{id}/versions/{version}/restore",
            only(
                on(MethodFilter::POST, call_handler!(restore_version)),
                &["POST"],
            ),
        )
        .route(
            "/api/deleted",
            only(on(MethodFilter::GET, call_handler!(list_deleted)), &["GET"]),
        )
        .route(
            "/api/deleted/{id}/restore",
            only(
                on(MethodFilter::POST, call_handler!(restore_deleted)),
                &["POST"],
            ),
        )
}

/// What hides the workspace's secrets. It is made before a transaction takes its locks.
pub(super) async fn masker(s: &AppState, ws: &str) -> anyhow::Result<Masker> {
    Ok(Masker::new(&workspace_secrets(s, ws).await?))
}

/// Who is named on a version.
pub(super) fn author(p: &Principal) -> (Option<String>, String) {
    let name = [&p.name, &p.email, &p.username, &p.token_name]
        .into_iter()
        .find(|s| !s.is_empty())
        .cloned()
        .unwrap_or_default();
    ((!p.user_id.is_empty()).then(|| p.user_id.clone()), name)
}

/// A request as a version takes it: without its id and when it was saved.
fn document(d: &RequestDoc) -> Value {
    let mut v = serde_json::to_value(d).unwrap_or_default();
    if let Some(m) = v.as_object_mut() {
        m.remove("id");
        m.remove("updatedAt");
    }
    v
}

/// Holds the removal of old versions back while rows that share files are written.
pub(super) async fn writing(conn: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock_shared(hashtext('requara.versions'))")
        .execute(conn)
        .await?;
    Ok(())
}

async fn store_files(
    conn: &mut PgConnection,
    ws: &str,
    files: &BTreeMap<String, String>,
) -> Result<(), sqlx::Error> {
    for (hash, data) in files {
        sqlx::query(
            "INSERT INTO version_files (workspace_id, hash, data) VALUES ($1::uuid, $2, $3) ON CONFLICT DO NOTHING",
        )
        .bind(ws)
        .bind(hash)
        .bind(data)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

struct NewVersion<'a> {
    request: &'a str,
    doc: &'a Value,
    files: Vec<String>,
    action: &'a str,
    secrets_changed: bool,
    author: Option<String>,
    name: String,
    /// When it was made, as the API writes it; None is now.
    at: Option<String>,
}

async fn insert(conn: &mut PgConnection, ws: &str, v: NewVersion<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO request_versions (workspace_id, request_id, doc, files, action, secrets_changed, author_id, author_name, created_at)
         VALUES ($1::uuid, $2::uuid, $3::text::jsonb, $4, $5, $6, $7, $8, COALESCE($9::text::timestamptz, now()))",
    )
    .bind(ws)
    .bind(v.request)
    .bind(v.doc.to_string())
    .bind(v.files)
    .bind(v.action)
    .bind(v.secrets_changed)
    .bind(v.author)
    .bind(v.name)
    .bind(v.at)
    .execute(conn)
    .await?;
    Ok(())
}

/// Keeps the version a save made, in the save's transaction. The first time, what the request
/// held before is kept too. A save that changed nothing keeps nothing.
pub(super) async fn keep(
    conn: &mut PgConnection,
    c: &Call,
    masker: &Masker,
    old: &RequestDoc,
    new: &RequestDoc,
    action: &str,
) -> Result<(), sqlx::Error> {
    let (before, after) = (document(old), document(new));
    if before == after {
        return Ok(());
    }
    writing(conn).await?;
    let ws = c.ws();
    let (kept_before, files_before) = versions::snapshot(&before, masker);
    let (kept_after, files_after) = versions::snapshot(&after, masker);
    let known: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM request_versions WHERE workspace_id=$1::uuid AND request_id=$2::uuid)",
    )
    .bind(ws)
    .bind(&new.id)
    .fetch_one(&mut *conn)
    .await?;
    if !known {
        store_files(conn, ws, &files_before).await?;
        insert(
            conn,
            ws,
            NewVersion {
                request: &new.id,
                doc: &kept_before,
                files: versions::file_refs(&kept_before),
                action: "original",
                secrets_changed: false,
                author: None,
                name: String::new(),
                at: (!old.updated_at.is_empty()).then(|| old.updated_at.clone()),
            },
        )
        .await?;
    }
    store_files(conn, ws, &files_after).await?;
    let (author, name) = author(&c.p);
    insert(
        conn,
        ws,
        NewVersion {
            request: &new.id,
            doc: &kept_after,
            files: versions::file_refs(&kept_after),
            action,
            secrets_changed: versions::secrets_differ(&before, &kept_before, &after, &kept_after),
            author,
            name,
            at: None,
        },
    )
    .await
}

/// A request's row, locked, with its saved responses as a deleted item keeps them.
async fn kept_request(
    conn: &mut PgConnection,
    masker: &Masker,
    d: &RequestDoc,
    files: &mut BTreeMap<String, String>,
) -> Result<Value, sqlx::Error> {
    let (doc, held) = versions::snapshot(&document(d), masker);
    files.extend(held);
    let sort: i32 = sqlx::query_scalar("SELECT sort FROM requests WHERE id=$1::uuid")
        .bind(&d.id)
        .fetch_one(&mut *conn)
        .await?;
    let rows = sqlx::query(
        "SELECT id::text AS id, name, status, headers::text AS headers, body FROM request_examples
         WHERE request_id=$1::uuid ORDER BY created_at",
    )
    .bind(&d.id)
    .fetch_all(&mut *conn)
    .await?;
    let mut examples = vec![];
    for r in &rows {
        let headers: Value =
            serde_json::from_str(&r.try_get::<String, _>("headers")?).unwrap_or_default();
        examples.push(json!({
            "id": r.try_get::<String, _>("id")?,
            "name": r.try_get::<String, _>("name")?,
            "status": r.try_get::<i32, _>("status")?,
            "headers": masker.value(&headers),
            "body": masker.value(&Value::String(r.try_get("body")?)),
        }));
    }
    Ok(json!({"id": d.id, "sort": sort, "doc": doc, "examples": examples}))
}

pub(super) struct Deleted<'a> {
    pub kind: &'a str,
    pub id: &'a str,
    pub name: &'a str,
    pub place: String,
    pub requests: Vec<String>,
    pub doc: Value,
    pub files: BTreeMap<String, String>,
}

pub(super) async fn put_deleted(
    conn: &mut PgConnection,
    ws: &str,
    p: &Principal,
    d: Deleted<'_>,
) -> Result<(), sqlx::Error> {
    let refs: Vec<String> = d.files.keys().cloned().collect();
    store_files(conn, ws, &d.files).await?;
    let (by, name) = author(p);
    sqlx::query(
        "INSERT INTO deleted_items (workspace_id, kind, item_id, name, place, request_ids, doc, files, deleted_by, deleted_name)
         VALUES ($1::uuid, $2, $3::uuid, $4, $5, $6::text[]::uuid[], $7::text::jsonb, $8, $9, $10)",
    )
    .bind(ws)
    .bind(d.kind)
    .bind(d.id)
    .bind(d.name)
    .bind(d.place)
    .bind(d.requests)
    .bind(d.doc.to_string())
    .bind(refs)
    .bind(by)
    .bind(name)
    .execute(conn)
    .await?;
    Ok(())
}

async fn locked_request(
    conn: &mut PgConnection,
    ws: &str,
    id: &str,
) -> Result<Option<RequestDoc>, sqlx::Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {REQUEST_COLS} FROM requests WHERE workspace_id=$1::uuid AND id::text=$2 FOR UPDATE"
    )))
    .bind(ws)
    .bind(id)
    .fetch_optional(conn)
    .await?;
    row.as_ref().map(scan_request).transpose()
}

/// Deletes a request, keeping what brings it back. Its name; None when there is none.
pub(super) async fn delete_request(c: &Call, id: &str) -> anyhow::Result<Option<String>> {
    let masker = masker(&c.s, c.ws()).await?;
    let mut tx = c.s.pool.begin().await?;
    writing(&mut tx).await?;
    let Some(d) = locked_request(&mut tx, c.ws(), id).await? else {
        return Ok(None);
    };
    let mut files = BTreeMap::new();
    let doc = kept_request(&mut tx, &masker, &d, &mut files).await?;
    let place: Option<String> = sqlx::query_scalar(
        "SELECT name FROM collections WHERE id::text=$1 AND api_id IS NULL
         UNION ALL SELECT name FROM apis WHERE id::text=$2",
    )
    .bind(&d.collection_id)
    .bind(&d.api_id)
    .fetch_optional(&mut *tx)
    .await?;
    put_deleted(
        &mut tx,
        c.ws(),
        &c.p,
        Deleted {
            kind: "request",
            id: &d.id,
            name: &d.name,
            place: place.unwrap_or_else(|| "Scratch".into()),
            requests: vec![d.id.clone()],
            doc,
            files,
        },
    )
    .await?;
    sqlx::query("DELETE FROM requests WHERE id=$1::uuid")
        .bind(&d.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(d.name))
}

/// Deletes a collection, keeping it and its requests. Its name; None when there is none.
pub(super) async fn delete_collection(c: &Call, id: &str) -> anyhow::Result<Option<String>> {
    let masker = masker(&c.s, c.ws()).await?;
    let mut tx = c.s.pool.begin().await?;
    writing(&mut tx).await?;
    let Some(row) = sqlx::query(
        "SELECT id::text AS id, name, description, variables::text AS variables, auth::text AS auth, pre_script, post_script, sort
         FROM collections WHERE workspace_id=$1::uuid AND id::text=$2 AND api_id IS NULL FOR UPDATE",
    )
    .bind(c.ws())
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };
    let id: String = row.try_get("id")?;
    let name: String = row.try_get("name")?;
    let parse = |col: &str| -> Result<Value, sqlx::Error> {
        Ok(serde_json::from_str(&row.try_get::<String, _>(col)?).unwrap_or_default())
    };
    let collection = masker.value(&json!({
        "description": row.try_get::<String, _>("description")?,
        "variables": parse("variables")?,
        "auth": parse("auth")?,
        "preScript": row.try_get::<String, _>("pre_script")?,
        "postScript": row.try_get::<String, _>("post_script")?,
    }));
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {REQUEST_COLS} FROM requests WHERE collection_id=$1::uuid ORDER BY sort, created_at FOR UPDATE"
    )))
    .bind(&id)
    .fetch_all(&mut *tx)
    .await?;
    let mut files = BTreeMap::new();
    let (mut kept, mut ids) = (vec![], vec![]);
    for r in &rows {
        let d = scan_request(r)?;
        kept.push(kept_request(&mut tx, &masker, &d, &mut files).await?);
        ids.push(d.id);
    }
    let doc = json!({
        "name": name,
        "sort": row.try_get::<i32, _>("sort")?,
        "settings": collection,
        "requests": kept,
    });
    put_deleted(
        &mut tx,
        c.ws(),
        &c.p,
        Deleted {
            kind: "collection",
            id: &id,
            name: &name,
            place: String::new(),
            requests: ids,
            doc,
            files,
        },
    )
    .await?;
    sqlx::query("DELETE FROM collections WHERE id=$1::uuid")
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(name))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VersionOut {
    pub id: String,
    pub author: String,
    pub created_at: String,
    pub action: String,
    pub secrets_changed: bool,
    pub changes: Vec<versions::Change>,
}

async fn list_versions(c: Call) -> Response {
    match versions_of(&c).await {
        Ok(Some(out)) => write_json(
            StatusCode::OK,
            &json!({"versions": out, "retentionDays": retention_days(&c.s.pool).await}),
        ),
        Ok(None) => http_error(StatusCode::NOT_FOUND, "Request not found"),
        Err(e) => server_error(&e),
    }
}

async fn versions_of(c: &Call) -> Result<Option<Vec<VersionOut>>, sqlx::Error> {
    let id = c.param("id");
    if requests::load_request(&c.s.pool, c.ws(), &id)
        .await?
        .is_none()
    {
        return Ok(None);
    }
    let rows = sqlx::query(
        "SELECT id::text AS id, doc::text AS doc, action, secrets_changed, author_name,
                to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') AS created
         FROM request_versions WHERE workspace_id=$1::uuid AND request_id::text=$2
         ORDER BY seq DESC LIMIT $3",
    )
    .bind(c.ws())
    .bind(&id)
    .bind(LISTED as i64 + 1)
    .fetch_all(&c.s.pool)
    .await?;
    let docs: Vec<Value> = rows
        .iter()
        .map(|r| Ok(serde_json::from_str(&r.try_get::<String, _>("doc")?).unwrap_or_default()))
        .collect::<Result<_, sqlx::Error>>()?;
    let mut out = vec![];
    for (i, r) in rows.iter().take(LISTED).enumerate() {
        out.push(VersionOut {
            id: r.try_get("id")?,
            author: r.try_get("author_name")?,
            created_at: go_time(&r.try_get::<String, _>("created")?),
            action: r.try_get("action")?,
            secrets_changed: r.try_get("secrets_changed")?,
            changes: docs
                .get(i + 1)
                .map(|older| versions::changes(older, &docs[i]))
                .unwrap_or_default(),
        });
    }
    Ok(Some(out))
}

async fn files_of(
    conn: &mut PgConnection,
    ws: &str,
    hashes: &[String],
) -> Result<BTreeMap<String, String>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT hash, data FROM version_files WHERE workspace_id=$1::uuid AND hash = ANY($2)",
    )
    .bind(ws)
    .bind(hashes)
    .fetch_all(conn)
    .await?;
    rows.iter()
        .map(|r| Ok((r.try_get("hash")?, r.try_get("data")?)))
        .collect()
}

/// A kept document made whole, as a request.
fn whole(
    kept: &Value,
    current: &Value,
    files: &BTreeMap<String, String>,
    masker: &Masker,
) -> anyhow::Result<(RequestDoc, Vec<String>)> {
    let (mut v, missing) = versions::reveal(kept, current, masker);
    versions::put_files(&mut v, files);
    let d = requests::decode_doc(v.to_string().as_bytes())
        .map_err(|_| anyhow::anyhow!("a kept request can't be read"))?;
    Ok((d, missing))
}

async fn restore_version(c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    match restored(&c).await {
        Ok(Some((out, missing))) => {
            c.audit_write("request.version_restored", "request", &out.id, &out.name)
                .await;
            write_json(StatusCode::OK, &json!({"request": out, "missing": missing}))
        }
        Ok(None) => http_error(StatusCode::NOT_FOUND, "Version not found"),
        Err(e) => server_error(&e),
    }
}

async fn restored(c: &Call) -> anyhow::Result<Option<(RequestDoc, Vec<String>)>> {
    let masker = masker(&c.s, c.ws()).await?;
    let id = c.param("id");
    let mut tx = c.s.pool.begin().await?;
    writing(&mut tx).await?;
    let Some(current) = locked_request(&mut tx, c.ws(), &id).await? else {
        return Ok(None);
    };
    let kept: Option<String> = sqlx::query_scalar(
        "SELECT doc::text FROM request_versions WHERE workspace_id=$1::uuid AND request_id=$2::uuid AND id::text=$3",
    )
    .bind(c.ws())
    .bind(&current.id)
    .bind(c.param("version"))
    .fetch_optional(&mut *tx)
    .await?;
    let Some(kept) = kept else {
        return Ok(None);
    };
    let kept: Value = serde_json::from_str(&kept)?;
    let files = files_of(&mut tx, c.ws(), &versions::file_refs(&kept)).await?;
    let (mut d, missing) = whole(&kept, &document(&current), &files, &masker)?;
    // Where the request is, and what it is for, stay as they are.
    d.folder = current.folder.clone();
    let Some(out) = requests::write_request(&mut tx, c.ws(), &current.id, &d).await? else {
        return Ok(None);
    };
    keep(&mut tx, c, &masker, &current, &out, "restored").await?;
    tx.commit().await?;
    Ok(Some((out, missing)))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeletedOut {
    id: String,
    kind: String,
    name: String,
    place: String,
    requests: i32,
    deleted_by: String,
    deleted_at: String,
}

/// Whether the caller may see (or bring back) deleted environments: an API key needs the
/// environment scope for it, as for /api/environments.
fn reaches_environments(c: &Call) -> bool {
    let method = if c.method == Method::GET {
        Method::GET
    } else {
        Method::POST
    };
    c.p.key_scopes
        .as_ref()
        .is_none_or(|s| key_allows(s, &method, "/api/environments"))
}

async fn list_deleted(c: Call) -> Response {
    let rows = sqlx::query(
        "SELECT id::text AS id, kind, name, place, cardinality(request_ids) AS requests, deleted_name,
                to_char(deleted_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') AS deleted
         FROM deleted_items WHERE workspace_id=$1::uuid AND (kind<>'environment' OR $2)
         ORDER BY deleted_at DESC LIMIT 200",
    )
    .bind(c.ws())
    .bind(reaches_environments(&c))
    .fetch_all(&c.s.pool)
    .await;
    let out = rows.and_then(|rows| {
        rows.iter()
            .map(|r| {
                Ok(DeletedOut {
                    id: r.try_get("id")?,
                    kind: r.try_get("kind")?,
                    name: r.try_get("name")?,
                    place: r.try_get("place")?,
                    requests: r.try_get("requests")?,
                    deleted_by: r.try_get("deleted_name")?,
                    deleted_at: go_time(&r.try_get::<String, _>("deleted")?),
                })
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()
    });
    match out {
        Ok(items) => write_json(
            StatusCode::OK,
            &json!({"items": items, "retentionDays": retention_days(&c.s.pool).await}),
        ),
        Err(e) => server_error(&e),
    }
}

struct Restored {
    kind: String,
    id: String,
    name: String,
    missing: Vec<String>,
}

async fn restore_deleted(c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    match undeleted(&c).await {
        Ok(Some(r)) => {
            c.audit_write(&format!("{}.restored", r.kind), &r.kind, &r.id, &r.name)
                .await;
            write_json(
                StatusCode::OK,
                &json!({"kind": r.kind, "id": r.id, "name": r.name, "missing": r.missing}),
            )
        }
        Ok(None) => http_error(StatusCode::NOT_FOUND, "Deleted item not found"),
        Err(e) => server_error(&e),
    }
}

async fn undeleted(c: &Call) -> anyhow::Result<Option<Restored>> {
    let masker = masker(&c.s, c.ws()).await?;
    let ws = c.ws();
    let mut tx = c.s.pool.begin().await?;
    writing(&mut tx).await?;
    let Some(row) = sqlx::query(
        "DELETE FROM deleted_items WHERE workspace_id=$1::uuid AND id::text=$2 AND (kind<>'environment' OR $3)
         RETURNING kind, item_id::text AS item, name, doc::text AS doc, files",
    )
    .bind(ws)
    .bind(c.param("id"))
    .bind(reaches_environments(c))
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };
    let mut out = Restored {
        kind: row.try_get("kind")?,
        id: row.try_get("item")?,
        name: row.try_get("name")?,
        missing: vec![],
    };
    let doc: Value = serde_json::from_str(&row.try_get::<String, _>("doc")?)?;
    let files = files_of(&mut tx, ws, &row.try_get::<Vec<String>, _>("files")?).await?;
    if out.kind == "environment" {
        out.missing =
            item_versions::undelete_environment(&mut tx, ws, &out.id, &doc, &masker).await?;
    } else if out.kind == "collection" {
        let (mut settings, missing) = versions::reveal(&doc["settings"], &Value::Null, &masker);
        for m in missing {
            out.missing.push(format!("collection {m}"));
        }
        let s = settings
            .as_object_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        let get = |k: &str| s.get(k).cloned().unwrap_or_default();
        let text = |k: &str| get(k).as_str().unwrap_or_default().to_string();
        sqlx::query(
            "INSERT INTO collections (id, workspace_id, name, description, variables, auth, pre_script, post_script, sort)
             VALUES ($1::uuid, $2::uuid, $3, $4, $5::text::jsonb, $6::text::jsonb, $7, $8, $9)",
        )
        .bind(&out.id)
        .bind(ws)
        .bind(&out.name)
        .bind(text("description"))
        .bind(get("variables").to_string())
        .bind(get("auth").to_string())
        .bind(text("preScript"))
        .bind(text("postScript"))
        .bind(doc["sort"].as_i64().unwrap_or_default() as i32)
        .execute(&mut *tx)
        .await?;
        for r in doc["requests"].as_array().into_iter().flatten() {
            let mut lost = vec![];
            put_back(&mut tx, ws, r, &files, &masker, &mut lost).await?;
            lost.sort();
            lost.dedup();
            if !lost.is_empty() {
                let name = r["doc"]["name"].as_str().unwrap_or("Request");
                out.missing.push(format!("{name} ({})", lost.join(", ")));
            }
        }
    } else {
        put_back(&mut tx, ws, &doc, &files, &masker, &mut out.missing).await?;
    }
    tx.commit().await?;
    out.missing.sort();
    out.missing.dedup();
    Ok(Some(out))
}

/// Puts a deleted request back under its old id, so its versions are its own again. A collection
/// or API that is gone leaves it in Scratch.
async fn put_back(
    conn: &mut PgConnection,
    ws: &str,
    kept: &Value,
    files: &BTreeMap<String, String>,
    masker: &Masker,
    missing: &mut Vec<String>,
) -> anyhow::Result<()> {
    let id = kept["id"].as_str().unwrap_or_default();
    let (mut d, lost) = whole(&kept["doc"], &Value::Null, files, masker)?;
    missing.extend(lost);
    if let Some(c) = &d.collection_id {
        let there: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM collections WHERE workspace_id=$1::uuid AND id::text=$2)",
        )
        .bind(ws)
        .bind(c)
        .fetch_one(&mut *conn)
        .await?;
        if !there {
            d.collection_id = None;
        }
    }
    if let Some(a) = &d.api_id {
        let there: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM apis WHERE workspace_id=$1::uuid AND id::text=$2)",
        )
        .bind(ws)
        .bind(a)
        .fetch_one(&mut *conn)
        .await?;
        if !there {
            d.api_id = None;
        }
    }
    if d.api_id.is_none() && d.collection_id.is_none() && d.folder.is_empty() {
        d.folder = "Scratch".into();
    }
    let sort = kept["sort"].as_i64().unwrap_or_default() as i32;
    requests::insert_request(conn, ws, Some(id), &d, Some(sort)).await?;
    for e in kept["examples"].as_array().into_iter().flatten() {
        let (body, lost_body) = versions::reveal(&json!({"body": e["body"]}), &Value::Null, masker);
        let (headers, lost_headers) =
            versions::reveal(&json!({"headers": e["headers"]}), &Value::Null, masker);
        if !lost_body.is_empty() || !lost_headers.is_empty() {
            missing.push("saved examples".into());
        }
        sqlx::query(
            "INSERT INTO request_examples (id, request_id, name, status, headers, body)
             VALUES ($1::uuid, $2::uuid, $3, $4, $5::text::jsonb, $6)",
        )
        .bind(e["id"].as_str())
        .bind(id)
        .bind(e["name"].as_str().unwrap_or_default())
        .bind(e["status"].as_i64().unwrap_or(200) as i32)
        .bind(headers["headers"].to_string())
        .bind(body["body"].as_str().unwrap_or_default())
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// How long the admin keeps versions and deleted items, in days; 0 keeps them for good.
pub async fn retention_days(pool: &PgPool) -> i64 {
    super::admin::settings_of(pool).await.version_retention_days
}

/// Removes what is older than the admin keeps. A version's time counts from when the next one
/// replaced it: what a request held for a year can still be brought back after today's save. So
/// the newest version stays, which the next save is compared with.
pub async fn prune(pool: &PgPool) {
    let days = retention_days(pool).await;
    if let Err(e) = prune_older(pool, days).await {
        tracing::error!(error = %e, "version prune");
    }
}

async fn prune_older(pool: &PgPool, days: i64) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('requara.versions'))")
        .execute(&mut *tx)
        .await?;
    if days > 0 {
        sqlx::query(
            "DELETE FROM request_versions v WHERE v.created_at < now() - make_interval(days => $1::int)
             AND EXISTS (SELECT 1 FROM request_versions w WHERE w.request_id = v.request_id
                         AND w.seq > v.seq AND w.created_at < now() - make_interval(days => $1::int))",
        )
        .bind(days)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "DELETE FROM deleted_items WHERE deleted_at < now() - make_interval(days => $1::int)",
        )
        .bind(days)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "DELETE FROM request_versions v WHERE NOT EXISTS (SELECT 1 FROM requests r WHERE r.id = v.request_id)
         AND NOT EXISTS (SELECT 1 FROM deleted_items d WHERE v.request_id = ANY(d.request_ids))",
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM version_files f
         WHERE NOT EXISTS (SELECT 1 FROM request_versions v WHERE v.workspace_id = f.workspace_id AND f.hash = ANY(v.files))
           AND NOT EXISTS (SELECT 1 FROM deleted_items d WHERE d.workspace_id = f.workspace_id AND f.hash = ANY(d.files))",
    )
    .execute(&mut *tx)
    .await?;
    item_versions::prune(&mut tx, days).await?;
    tx.commit().await
}
