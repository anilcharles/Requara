//! Monitors (internal/api/monitors.go): the workspace's list, create, update, delete and run history.
//! Running a monitor (the Run button, the scheduler) waits for the runner's send.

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
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::Row;

use super::account::read_body;
use super::{AppState, authenticate, go_time, remote_addr, user_agent};
use crate::app::get_only;
use crate::http::{
    audit::{self, AuditEntry},
    body::{MAX_JSON_BODY, decode_json},
    errors::{http_error, server_error, write_json},
    guards::require_edit,
    identify::Principal,
};

const TS: &str = "'YYYY-MM-DD\"T\"HH24:MI:SS.US'";

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/monitors",
            on(MethodFilter::GET, list_monitors).on(MethodFilter::POST, create_monitor),
        )
        .route(
            "/api/monitors/{id}",
            on(MethodFilter::PATCH, update_monitor).on(MethodFilter::DELETE, delete_monitor),
        )
        .route(
            "/api/monitors/{id}/runs",
            get_only(on(MethodFilter::GET, monitor_runs)),
        )
}

async fn audit_write(
    s: &AppState,
    p: &Principal,
    headers: &HeaderMap,
    peer: SocketAddr,
    action: &str,
    id: &str,
    label: &str,
) {
    audit::write(
        &s.pool,
        None,
        Some(p),
        &remote_addr(headers, Some(peer)),
        &user_agent(headers),
        AuditEntry {
            action: action.into(),
            target_type: "monitor".into(),
            target_id: id.into(),
            target_label: label.into(),
            workspace_id: p.workspace_id.clone(),
            details: Map::new(),
            ..Default::default()
        },
    )
    .await;
}

#[derive(Serialize)]
struct MonitorOut {
    id: String,
    name: String,
    target: String,
    #[serde(rename = "targetName")]
    target_name: String,
    #[serde(rename = "environmentId")]
    environment_id: Option<String>,
    #[serde(rename = "intervalMin")]
    interval_min: i32,
    enabled: bool,
    notify: String,
    #[serde(rename = "nextRunAt")]
    next_run_at: String,
    #[serde(rename = "lastRunAt")]
    last_run_at: Option<String>,
    #[serde(rename = "lastFailed")]
    last_failed: Option<i32>,
    #[serde(rename = "lastErrors")]
    last_errors: Option<i32>,
    #[serde(rename = "lastPassed")]
    last_passed: Option<i32>,
}

async fn list_monitors(
    State(s): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let p = match authenticate(&s.pool, &method, uri.path(), &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT m.id::text, m.name, m.target,
                COALESCE((SELECT name FROM collections c WHERE c.id::text = m.target AND c.workspace_id = m.workspace_id AND c.api_id IS NULL), (SELECT name FROM apis a WHERE a.id::text = m.target AND a.workspace_id = m.workspace_id), 'Scratch'),
                m.environment_id::text, m.interval_min, m.enabled, m.notify,
                to_char(m.next_run_at AT TIME ZONE 'UTC', {TS}),
                to_char(lr.started_at AT TIME ZONE 'UTC', {TS}), lr.failed, lr.errors, lr.passed
         FROM monitors m
         LEFT JOIN LATERAL (SELECT started_at, failed, errors, passed FROM monitor_runs WHERE monitor_id = m.id ORDER BY started_at DESC LIMIT 1) lr ON true
         WHERE m.workspace_id::text = $1 ORDER BY m.created_at"
    )))
    .bind(&p.workspace_id)
    .fetch_all(&s.pool)
    .await;
    let rows = match rows {
        Ok(r) => r,
        Err(e) => return server_error(&e),
    };
    let out: Vec<MonitorOut> = rows
        .iter()
        .map(|r| MonitorOut {
            id: r.get(0),
            name: r.get(1),
            target: r.get(2),
            target_name: r.get(3),
            environment_id: r.get(4),
            interval_min: r.get(5),
            enabled: r.get(6),
            notify: r.get(7),
            next_run_at: go_time(&r.get::<String, _>(8)),
            last_run_at: r.get::<Option<String>, _>(9).map(|t| go_time(&t)),
            last_failed: r.get(10),
            last_errors: r.get(11),
            last_passed: r.get(12),
        })
        .collect();
    write_json(StatusCode::OK, &out)
}

#[derive(Deserialize)]
struct MonitorIn {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    target: Option<String>,
    #[serde(rename = "environmentId", default)]
    environment_id: Option<String>,
    #[serde(rename = "intervalMin", default)]
    interval_min: Option<i64>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    notify: Option<String>,
}

impl MonitorIn {
    /// Go's validate: the message to answer 400 with, or None. An empty environmentId counts as none.
    fn validate(&mut self) -> Option<String> {
        if self.interval_min.is_some_and(|i| !(5..=10080).contains(&i)) {
            return Some("Run every 5 minutes to 7 days".into());
        }
        if let Some(n) = &self.notify {
            for e in n.split([',', ' ']).filter(|e| !e.is_empty()) {
                if !e.contains('@') {
                    return Some(format!("{e} is not an email address"));
                }
            }
        }
        if self.environment_id.as_deref() == Some("") {
            self.environment_id = None;
        }
        None
    }
}

/// How pgx words a database error: "ERROR: message (SQLSTATE code)".
fn pg_text(e: &sqlx::Error) -> String {
    match e.as_database_error() {
        Some(d) => format!(
            "ERROR: {} (SQLSTATE {})",
            d.message(),
            d.code().unwrap_or_default()
        ),
        None => e.to_string(),
    }
}

async fn body_of(body: Body) -> Result<MonitorIn, Response> {
    let bytes = read_body(body).await?;
    decode_json(&bytes, MAX_JSON_BODY).map_err(|(st, m)| http_error(st, &m))
}

async fn create_monitor(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let p = match authenticate(&s.pool, &method, uri.path(), &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    if let Err((st, m)) = require_edit(&p) {
        return http_error(st, &m);
    }
    let mut input = match body_of(body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Some(m) = input.validate() {
        return http_error(StatusCode::BAD_REQUEST, &m);
    }
    let target = match input.target.as_deref() {
        Some(t) if !t.is_empty() => t.to_string(),
        _ => return http_error(StatusCode::BAD_REQUEST, "Pick a collection to monitor"),
    };
    // A target is "scratch" or a collection or API of this workspace.
    if target != "scratch" {
        let known: Result<bool, _> = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM collections WHERE id::text=$1 AND workspace_id::text=$2 AND api_id IS NULL)
                 OR EXISTS (SELECT 1 FROM apis WHERE id::text=$1 AND workspace_id::text=$2)",
        )
        .bind(&target)
        .bind(&p.workspace_id)
        .fetch_one(&s.pool)
        .await;
        match known {
            Ok(true) => {}
            Ok(false) => return http_error(StatusCode::BAD_REQUEST, "Collection not found"),
            Err(e) => return server_error(&e),
        }
    }
    let name = match input.name.as_deref().map(str::trim) {
        Some(n) if !n.is_empty() => n.to_string(),
        _ => "Monitor".to_string(),
    };
    let interval = input.interval_min.unwrap_or(60) as i32;
    let notify = input.notify.clone().unwrap_or_default();
    let enabled = input.enabled.unwrap_or(true);
    let user = if p.user_id.is_empty() {
        None
    } else {
        Some(p.user_id.clone())
    };
    let id: Result<String, _> = sqlx::query_scalar(
        "INSERT INTO monitors (workspace_id, name, target, environment_id, interval_min, notify, created_by, enabled, next_run_at)
         VALUES ($1::uuid,$2,$3,$4::uuid,$5,$6,$7,$8, now()) RETURNING id::text",
    )
    .bind(&p.workspace_id)
    .bind(&name)
    .bind(&target)
    .bind(&input.environment_id)
    .bind(interval)
    .bind(&notify)
    .bind(&user)
    .bind(enabled)
    .fetch_one(&s.pool)
    .await;
    let id = match id {
        Ok(id) => id,
        Err(e) => {
            return http_error(
                StatusCode::BAD_REQUEST,
                &format!("Couldn't create the monitor: {}", pg_text(&e)),
            );
        }
    };
    audit_write(&s, &p, &headers, peer, "monitor.created", &id, &name).await;
    write_json(StatusCode::CREATED, &serde_json::json!({ "id": id }))
}

async fn update_monitor(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    let p = match authenticate(&s.pool, &method, uri.path(), &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    if let Err((st, m)) = require_edit(&p) {
        return http_error(st, &m);
    }
    let mut input = match body_of(body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Some(m) = input.validate() {
        return http_error(StatusCode::BAD_REQUEST, &m);
    }
    let res = sqlx::query(
        "UPDATE monitors SET name=COALESCE($3,name), environment_id=CASE WHEN $4::boolean THEN $5::uuid ELSE environment_id END,
                interval_min=COALESCE($6,interval_min), enabled=COALESCE($7,enabled), notify=COALESCE($8,notify)
         WHERE workspace_id::text=$1 AND id::text=$2",
    )
    .bind(&p.workspace_id)
    .bind(&id)
    .bind(&input.name)
    .bind(input.environment_id.is_some())
    .bind(&input.environment_id)
    .bind(input.interval_min.map(|v| v as i32))
    .bind(input.enabled)
    .bind(&input.notify)
    .execute(&s.pool)
    .await;
    match res {
        Err(e) => return server_error(&e),
        Ok(r) if r.rows_affected() == 0 => {
            return http_error(StatusCode::NOT_FOUND, "Monitor not found");
        }
        Ok(_) => {}
    }
    let label = input.name.as_deref().unwrap_or("");
    audit_write(&s, &p, &headers, peer, "monitor.updated", &id, label).await;
    StatusCode::NO_CONTENT.into_response()
}

async fn delete_monitor(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let p = match authenticate(&s.pool, &method, uri.path(), &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    if let Err((st, m)) = require_edit(&p) {
        return http_error(st, &m);
    }
    let res = sqlx::query("DELETE FROM monitors WHERE workspace_id::text=$1 AND id::text=$2")
        .bind(&p.workspace_id)
        .bind(&id)
        .execute(&s.pool)
        .await;
    match res {
        Err(e) => return server_error(&e),
        Ok(r) if r.rows_affected() > 0 => {
            audit_write(&s, &p, &headers, peer, "monitor.deleted", &id, "").await;
        }
        Ok(_) => {}
    }
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Serialize)]
struct RunOut {
    id: String,
    #[serde(rename = "startedAt")]
    started_at: String,
    #[serde(rename = "durationMs")]
    duration_ms: i32,
    requests: i32,
    passed: i32,
    failed: i32,
    errors: i32,
    results: Value,
}

async fn monitor_runs(
    State(s): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let p = match authenticate(&s.pool, &method, uri.path(), &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT x.id::text, to_char(x.started_at AT TIME ZONE 'UTC', {TS}), x.duration_ms, x.requests, x.passed, x.failed, x.errors, x.results
         FROM monitor_runs x JOIN monitors m ON m.id = x.monitor_id
         WHERE m.workspace_id::text=$1 AND m.id::text=$2 ORDER BY x.started_at DESC LIMIT 50"
    )))
    .bind(&p.workspace_id)
    .bind(&id)
    .fetch_all(&s.pool)
    .await;
    let rows = match rows {
        Ok(r) => r,
        Err(e) => return server_error(&e),
    };
    let out: Vec<RunOut> = rows
        .iter()
        .map(|r| RunOut {
            id: r.get(0),
            started_at: go_time(&r.get::<String, _>(1)),
            duration_ms: r.get(2),
            requests: r.get(3),
            passed: r.get(4),
            failed: r.get(5),
            errors: r.get(6),
            results: r.get(7),
        })
        .collect();
    write_json(StatusCode::OK, &out)
}
