//! The request history (internal/api/environments.go: listHistory, getHistory, clearHistory).
//! Large bodies are in object storage, the rest in the history table.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    Router,
    extract::{ConnectInfo, Path, RawQuery, State},
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{MethodFilter, on},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, json};
use sqlx::Row;

use super::admin::query_get;
use super::{AppState, authenticate, go_time, remote_addr, user_agent};
use crate::app::get_only;
use crate::http::{
    audit::{self, AuditEntry, caller_client},
    errors::{http_error, server_error, write_json},
};
use crate::runner::{spec::KV, sse::go_lossy, timings::go_float, wording::status_text};
use crate::sandbox::types::TestResult;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/history",
            on(MethodFilter::GET, list_history).on(MethodFilter::DELETE, clear_history),
        )
        .route(
            "/api/history/{id}",
            get_only(on(MethodFilter::GET, get_history)),
        )
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    id: String,
    request_id: Option<String>,
    method: String,
    url: String,
    status: i32,
    duration_ms: i32,
    size_bytes: i32,
    env_name: String,
    error: String,
    created_at: String,
}

async fn list_history(
    State(s): State<Arc<AppState>>,
    RawQuery(query): RawQuery,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let p = match authenticate(&s.pool, &method, uri.path(), &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    let q = |k: &str| query_get(&query, k);
    let rows = sqlx::query(
        "SELECT id::text, request_id::text, method, url, status, duration_ms, size_bytes, env_name, error,
                to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US')
         FROM history WHERE workspace_id=$1::uuid
           AND ($2 = '' OR url ILIKE '%' || $2 || '%' OR status::text = $2)
           AND ($3 = '' OR method = $3)
           AND ($4 = '' OR (status / 100)::text || 'xx' = $4 OR ($4 = 'error' AND status = 0))
           AND ($5 = '' OR env_name = $5)
         ORDER BY history.created_at DESC LIMIT 200",
    )
    .bind(&p.workspace_id)
    .bind(q("q").trim())
    .bind(q("method").to_uppercase())
    .bind(q("status"))
    .bind(q("env"))
    .fetch_all(&s.pool)
    .await;
    let rows = match rows {
        Ok(r) => r,
        Err(e) => return server_error(&e),
    };
    let out: Vec<Item> = rows
        .iter()
        .map(|r| Item {
            id: r.get(0),
            request_id: r.get(1),
            method: r.get(2),
            url: r.get(3),
            status: r.get(4),
            duration_ms: r.get(5),
            size_bytes: r.get(6),
            env_name: r.get(7),
            error: r.get(8),
            created_at: go_time(&r.get::<String, _>(9)),
        })
        .collect();
    write_json(StatusCode::OK, &out)
}

/// One stored timeline phase (Go's Phase).
#[derive(Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct StoredPhase {
    name: String,
    #[serde(serialize_with = "go_float")]
    start_ms: f64,
    #[serde(serialize_with = "go_float")]
    ms: f64,
}

/// Go's runner.Result as getHistory fills it: what is not stored stays at its zero value, so
/// the list of logs is null.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredResult {
    status: i32,
    status_text: &'static str,
    duration_ms: i32,
    size_bytes: i32,
    request_headers: Option<Vec<KV>>,
    request_body: &'static str,
    headers: Option<Vec<KV>>,
    body: String,
    truncated: bool,
    timeline: Option<Vec<StoredPhase>>,
    tests: Option<Vec<TestResult>>,
    logs: Option<Vec<String>>,
    #[serde(skip_serializing_if = "String::is_empty")]
    error: String,
    url: String,
    method: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    request_id: Option<String>,
    result: StoredResult,
}

async fn get_history(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let p = match authenticate(&s.pool, &method, uri.path(), &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    let row = sqlx::query(
        "SELECT request_id::text, method, url, status, duration_ms, size_bytes, error, req_headers::text,
                res_headers::text, res_body, body_object, timeline::text, tests::text
         FROM history WHERE workspace_id=$1::uuid AND id::text=$2",
    )
    .bind(&p.workspace_id)
    .bind(&id)
    .fetch_optional(&s.pool)
    .await;
    let r = match row {
        Ok(Some(r)) => r,
        Ok(None) => return http_error(StatusCode::NOT_FOUND, "Not found"),
        Err(e) => return server_error(&e),
    };
    fn stored<T: serde::de::DeserializeOwned>(r: &sqlx::postgres::PgRow, i: usize) -> Option<T> {
        serde_json::from_str(&r.get::<String, _>(i)).ok().flatten()
    }
    let status: i32 = r.get(3);
    let mut result = StoredResult {
        method: r.get(1),
        url: r.get(2),
        status,
        status_text: status_text(u16::try_from(status).unwrap_or(0)),
        duration_ms: r.get(4),
        size_bytes: r.get(5),
        error: r.get(6),
        request_headers: stored(&r, 7),
        headers: stored(&r, 8),
        body: r.get(9),
        timeline: stored(&r, 11),
        tests: stored(&r, 12),
        logs: None,
        request_body: "",
        truncated: false,
    };
    let object: String = r.get(10);
    // A body that can't be fetched leaves the entry without one, as in Go.
    if let (false, Some(store)) = (object.is_empty(), &s.services.objects)
        && let Ok(b) = store.get(&object).await
    {
        result.body = go_lossy(&b);
    }
    let entry = Entry {
        request_id: r.get(0),
        result,
    };
    write_json(StatusCode::OK, &entry)
}

/// Deletes the caller's own history in this workspace, and its stored bodies.
async fn clear_history(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let p = match authenticate(&s.pool, &method, uri.path(), &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    let objects: Vec<String> = match sqlx::query_scalar(
        "DELETE FROM history WHERE workspace_id=$1::uuid AND user_id=$2 RETURNING body_object",
    )
    .bind(&p.workspace_id)
    .bind(&p.user_id)
    .fetch_all(&s.pool)
    .await
    {
        Ok(o) => o,
        Err(e) => return server_error(&e),
    };
    if let Some(store) = &s.services.objects {
        for o in objects.iter().filter(|o| !o.is_empty()) {
            let _ = store.delete(o).await;
        }
    }
    let mut details = Map::new();
    details.insert("client".into(), json!(caller_client(&headers, Some(&p))));
    details.insert("entries".into(), json!(objects.len()));
    audit::write(
        &s.pool,
        None,
        Some(&p),
        &remote_addr(&headers, Some(peer)),
        &user_agent(&headers),
        AuditEntry {
            action: "history.cleared".into(),
            workspace_id: p.workspace_id.clone(),
            details,
            ..Default::default()
        },
    )
    .await;
    StatusCode::NO_CONTENT.into_response()
}
