//! Collections, their settings and their requests' saved examples: routes of
//! internal/api/collections.go. Import and export are in import_export.rs; running a collection
//! and the cookies come with the runner (#784).

use std::sync::Arc;

use axum::{
    Router,
    http::StatusCode,
    response::Response,
    routing::{MethodFilter, on},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, Row};

use super::{
    AppState,
    call::{Call, no_content, only},
    go_time, item_versions, requests, versions,
};
use crate::call_handler;
use crate::core::model::{Auth, Kv};
use crate::http::errors::{http_error, server_error, write_json};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/collections",
            only(
                on(MethodFilter::GET, call_handler!(requests::collections))
                    .on(MethodFilter::POST, call_handler!(create_collection)),
                &["GET", "POST"],
            ),
        )
        .route(
            "/api/collections/{id}",
            only(
                on(MethodFilter::PATCH, call_handler!(rename_collection))
                    .on(MethodFilter::DELETE, call_handler!(delete_collection)),
                &["DELETE", "PATCH"],
            ),
        )
        .route(
            "/api/collections/{id}/settings",
            only(
                on(MethodFilter::GET, call_handler!(get_settings))
                    .on(MethodFilter::PUT, call_handler!(put_settings)),
                &["GET", "PUT"],
            ),
        )
        .route(
            "/api/requests/{id}/examples",
            only(
                on(MethodFilter::GET, call_handler!(list_examples))
                    .on(MethodFilter::POST, call_handler!(create_example)),
                &["GET", "POST"],
            ),
        )
        .route(
            "/api/examples/{id}",
            only(
                on(MethodFilter::DELETE, call_handler!(delete_example)),
                &["DELETE"],
            ),
        )
}

pub(super) fn inherit() -> Auth {
    Auth {
        kind: "inherit".into(),
        ..Default::default()
    }
}

/// Go's collectionSettings.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CollSettings {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub description: String,
    pub variables: Vec<Kv>,
    pub auth: Auth,
    #[serde(rename = "preScript")]
    pub pre_script: String,
    #[serde(rename = "postScript")]
    pub post_script: String,
}

/// A stored auth as Go reads it onto an Auth whose type is "inherit": without a type of its own
/// it keeps that one.
fn stored_auth(json: &str) -> Option<Auth> {
    let v: Value = serde_json::from_str(json).ok()?;
    // Go's Unmarshal into a struct refuses anything but an object (serde would take a list).
    if !v.is_object() {
        return None;
    }
    let typed = v.get("type").is_some_and(|t| !t.is_null());
    let mut a: Auth = serde_json::from_value(v).ok()?;
    if !typed {
        a.kind = inherit().kind;
    }
    Some(a)
}

/// Go's loadSettings: a collection's settings. id is a collection id or an API id (whose
/// settings row may not exist yet). Ok(None) is "not found".
pub async fn load_settings(
    pool: &PgPool,
    ws: &str,
    id: &str,
) -> Result<Option<CollSettings>, sqlx::Error> {
    load_settings_conn(&mut *pool.acquire().await?, ws, id).await
}

/// [load_settings] on a connection that may be in a transaction.
pub async fn load_settings_conn(
    conn: &mut PgConnection,
    ws: &str,
    id: &str,
) -> Result<Option<CollSettings>, sqlx::Error> {
    let mut c = CollSettings {
        id: id.to_string(),
        kind: "collection".into(),
        auth: inherit(),
        ..Default::default()
    };
    let row = sqlx::query(
        "SELECT c.name, c.description, c.variables::text AS variables, c.auth::text AS auth, c.pre_script, c.post_script, c.api_id::text AS api_id
         FROM collections c WHERE c.workspace_id=$1::uuid AND (c.id::text=$2 OR c.api_id::text=$2)",
    )
    .bind(ws)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(r) = row {
        c.name = r.try_get("name")?;
        c.description = r.try_get("description")?;
        c.pre_script = r.try_get("pre_script")?;
        c.post_script = r.try_get("post_script")?;
        if let Ok(v) = serde_json::from_str(&r.try_get::<String, _>("variables")?) {
            c.variables = v;
        }
        if let Some(a) = stored_auth(&r.try_get::<String, _>("auth")?) {
            c.auth = a;
        }
        if let Some(api) = r.try_get::<Option<String>, _>("api_id")? {
            c.kind = "api".into();
            c.id = api;
        }
        return Ok(Some(c));
    }
    // An API whose collection settings were never saved.
    let name: Option<String> =
        sqlx::query_scalar("SELECT name FROM apis WHERE workspace_id=$1::uuid AND id::text=$2")
            .bind(ws)
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(name.map(|n| {
        c.name = n;
        c.kind = "api".into();
        c
    }))
}

async fn get_settings(c: Call) -> Response {
    settings_answer(&c, &c.param("id")).await
}

async fn settings_answer(c: &Call, id: &str) -> Response {
    match load_settings(&c.s.pool, c.ws(), id).await {
        Ok(Some(s)) => write_json(StatusCode::OK, &s),
        Ok(None) => http_error(StatusCode::NOT_FOUND, "Collection not found"),
        Err(e) => server_error(&e),
    }
}

async fn put_settings(mut c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    let id = c.param("id");
    let cur = match load_settings(&c.s.pool, c.ws(), &id).await {
        Ok(Some(v)) => v,
        Ok(None) => return http_error(StatusCode::NOT_FOUND, "Collection not found"),
        Err(e) => return server_error(&e),
    };
    let mut input: CollSettings = match c.json().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if input.auth.kind.is_empty() {
        input.auth.kind = "inherit".into();
    }
    input.name = match input.name.trim() {
        "" => cur.name.clone(),
        n => n.to_string(),
    };
    let name = input.name.clone();
    let saved = async {
        let masker = item_versions::masker(&c.s, c.ws(), &[]).await?;
        let mut tx = c.s.pool.begin().await?;
        let Some(before) = item_versions::collection(&mut tx, c.ws(), &id).await? else {
            return Ok(false);
        };
        write_settings(&mut tx, c.ws(), &before.0, &input).await?;
        item_versions::keep_collection(&mut tx, &c.p, &masker, &before, "saved").await?;
        tx.commit().await?;
        anyhow::Ok(true)
    };
    match saved.await {
        Ok(true) => {}
        Ok(false) => return http_error(StatusCode::NOT_FOUND, "Collection not found"),
        Err(e) => return server_error(&e),
    }
    c.audit_write("collection.updated", "collection", &cur.id, &name)
        .await;
    settings_answer(&c, &id).await
}

/// Stores a collection's (or API's) settings over `cur`, what they are now.
pub(super) async fn write_settings(
    conn: &mut PgConnection,
    ws: &str,
    cur: &CollSettings,
    new: &CollSettings,
) -> Result<(), sqlx::Error> {
    let vars = serde_json::to_string(&new.variables).unwrap_or_default();
    let auth = serde_json::to_string(&new.auth).unwrap_or_default();
    let query = if cur.kind == "api" {
        sqlx::query(
            "INSERT INTO collections (workspace_id, api_id, name, description, variables, auth, pre_script, post_script)
             VALUES ($1::uuid, $2::uuid, $3, $4, $5::jsonb, $6::jsonb, $7, $8)
             ON CONFLICT (api_id) DO UPDATE SET description=$4, variables=$5::jsonb, auth=$6::jsonb, pre_script=$7, post_script=$8, updated_at=now()",
        )
        .bind(ws)
        .bind(&cur.id)
        .bind(&cur.name)
    } else {
        sqlx::query(
            "UPDATE collections SET name=$3, description=$4, variables=$5::jsonb, auth=$6::jsonb, pre_script=$7, post_script=$8, updated_at=now()
             WHERE workspace_id=$1::uuid AND id::text=$2",
        )
        .bind(ws)
        .bind(&cur.id)
        .bind(&new.name)
    };
    query
        .bind(&new.description)
        .bind(&vars)
        .bind(&auth)
        .bind(&new.pre_script)
        .bind(&new.post_script)
        .execute(conn)
        .await?;
    Ok(())
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct NewCollection {
    name: String,
    description: String,
}

async fn create_collection(mut c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    let input: NewCollection = match c.json().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return http_error(StatusCode::BAD_REQUEST, "Give the collection a name");
    }
    let id: Result<String, _> = sqlx::query_scalar(
        "INSERT INTO collections (workspace_id, name, description, sort)
         VALUES ($1::uuid, $2, $3, COALESCE((SELECT max(sort) + 1 FROM collections WHERE workspace_id=$1::uuid), 0)) RETURNING id::text",
    )
    .bind(c.ws())
    .bind(&name)
    .bind(&input.description)
    .fetch_one(&c.s.pool)
    .await;
    match id {
        Ok(id) => {
            c.audit_write("collection.created", "collection", &id, &name)
                .await;
            write_json(StatusCode::CREATED, &json!({"id": id, "name": name}))
        }
        Err(e) => server_error(&e),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct NameIn {
    name: String,
}

pub(super) async fn rename_collection(mut c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    let input: NameIn = match c.json().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return http_error(StatusCode::BAD_REQUEST, "Give the collection a name");
    }
    let id = c.param("id");
    let renamed = async {
        let masker = item_versions::masker(&c.s, c.ws(), &[]).await?;
        let mut tx = c.s.pool.begin().await?;
        let Some(before) = item_versions::collection(&mut tx, c.ws(), &id).await? else {
            return Ok(false);
        };
        let done = sqlx::query(
            "UPDATE collections SET name=$3, updated_at=now() WHERE workspace_id=$1::uuid AND id::text=$2 AND api_id IS NULL",
        )
        .bind(c.ws())
        .bind(&id)
        .bind(&name)
        .execute(&mut *tx)
        .await?;
        if done.rows_affected() == 0 {
            return Ok(false);
        }
        item_versions::keep_collection(&mut tx, &c.p, &masker, &before, "saved").await?;
        tx.commit().await?;
        anyhow::Ok(true)
    };
    match renamed.await {
        Err(e) => server_error(&e),
        Ok(false) => http_error(StatusCode::NOT_FOUND, "Collection not found"),
        Ok(true) => {
            c.audit_write("collection.renamed", "collection", &id, &name)
                .await;
            no_content()
        }
    }
}

pub(super) async fn delete_collection(c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    let id = c.param("id");
    match versions::delete_collection(&c, &id).await {
        Ok(deleted) => {
            if let Some(name) = deleted {
                c.audit_write("collection.deleted", "collection", &id, &name)
                    .await;
            }
            no_content()
        }
        Err(e) => server_error(&e),
    }
}

// ----- examples (saved responses) -----

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct ExampleOut {
    id: String,
    name: String,
    status: i64,
    headers: Vec<Kv>,
    body: String,
    #[serde(rename = "createdAt", deserialize_with = "requests::body_time")]
    created_at: String,
}

async fn list_examples(c: Call) -> Response {
    let rows = sqlx::query(
        "SELECT e.id::text AS id, e.name, e.status, e.headers::text AS headers, e.body,
                to_char(e.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') AS created
         FROM request_examples e JOIN requests q ON q.id = e.request_id
         WHERE q.workspace_id=$1::uuid AND q.id::text=$2 ORDER BY e.created_at",
    )
    .bind(c.ws())
    .bind(c.param("id"))
    .fetch_all(&c.s.pool)
    .await;
    let out = rows.and_then(|rows| {
        rows.iter()
            .map(|r| {
                Ok(ExampleOut {
                    id: r.try_get("id")?,
                    name: r.try_get("name")?,
                    status: r.try_get::<i32, _>("status")?.into(),
                    headers: serde_json::from_str(&r.try_get::<String, _>("headers")?)
                        .unwrap_or_default(),
                    body: r.try_get("body")?,
                    created_at: go_time(&r.try_get::<String, _>("created")?),
                })
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()
    });
    match out {
        Ok(v) => write_json(StatusCode::OK, &v),
        Err(e) => server_error(&e),
    }
}

async fn create_example(mut c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    let mut input: ExampleOut = match c.json().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if input.name.trim().is_empty() {
        input.name = "Example".into();
    }
    // Go answers every failure here, a status too big for the column included, as not found.
    let Ok(status) = i32::try_from(input.status) else {
        return http_error(StatusCode::NOT_FOUND, "Request not found");
    };
    let id: Result<String, _> = sqlx::query_scalar(
        "INSERT INTO request_examples (request_id, name, status, headers, body)
         SELECT id, $3, $4, $5::jsonb, $6 FROM requests WHERE workspace_id=$1::uuid AND id::text=$2 RETURNING id::text",
    )
    .bind(c.ws())
    .bind(c.param("id"))
    .bind(&input.name)
    .bind(status)
    .bind(serde_json::to_string(&input.headers).unwrap_or_default())
    .bind(&input.body)
    .fetch_one(&c.s.pool)
    .await;
    match id {
        Ok(id) => {
            c.audit_write("example.created", "example", &id, &input.name)
                .await;
            write_json(StatusCode::CREATED, &json!({"id": id}))
        }
        Err(_) => http_error(StatusCode::NOT_FOUND, "Request not found"),
    }
}

async fn delete_example(c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    let id = c.param("id");
    match sqlx::query_scalar::<_, String>(
        "DELETE FROM request_examples e USING requests q WHERE q.id = e.request_id AND q.workspace_id=$1::uuid AND e.id::text=$2 RETURNING e.name",
    )
    .bind(c.ws())
    .bind(&id)
    .fetch_optional(&c.s.pool)
    .await
    {
        Err(e) => server_error(&e),
        Ok(deleted) => {
            if let Some(name) = deleted {
                c.audit_write("example.deleted", "example", &id, &name)
                    .await;
            }
            no_content()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_auth_without_a_type_inherits() {
        assert_eq!(stored_auth("{}"), Some(inherit()));
        assert_eq!(stored_auth(r#"{"type":""}"#).unwrap().kind, "");
        let a = stored_auth(r#"{"type":"basic","username":"u"}"#).unwrap();
        assert_eq!((a.kind.as_str(), a.username.as_str()), ("basic", "u"));
        assert_eq!(stored_auth("[]"), None);
    }
}
