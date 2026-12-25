//! Monitors (internal/api/monitors.go): the workspace's list, create, update, delete and run history.
//! Running a monitor (the Run button, the schedule) sends its collection as the monitor's creator.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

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
use sqlx::{PgPool, Row};

use super::account::read_body;
use super::call::only;
use super::runs::{RunResult, Totals, run_collection_into, target_exists};
use super::{AppState, authenticate, go_time, remote_addr, user_agent};
use crate::app::get_only;
use crate::http::{
    audit::{self, AuditEntry},
    body::{MAX_JSON_BODY, decode_json},
    errors::{http_error, server_error, write_json},
    guards::require_edit,
    identify::Principal,
};
use crate::jobs::{
    args::{EmailArgs, KIND_EMAIL},
    queue,
};
use crate::spec::gojson::quote;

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
        .route(
            "/api/monitors/{id}/run",
            only(on(MethodFilter::POST, run_monitor_now), &["POST"]),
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
                COALESCE((SELECT name FROM collections c WHERE c.id::text = m.target AND c.workspace_id = m.workspace_id AND c.api_id IS NULL), (SELECT name FROM apis a WHERE a.id::text = m.target AND a.workspace_id = m.workspace_id), CASE m.target WHEN 'scratch' THEN 'Scratch' ELSE 'Deleted collection' END),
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
            Ok(false) => return http_error(StatusCode::BAD_REQUEST, "Target not found"),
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
    let res: Result<Option<String>, _> = sqlx::query_scalar(
        "DELETE FROM monitors WHERE workspace_id::text=$1 AND id::text=$2 RETURNING name",
    )
    .bind(&p.workspace_id)
    .bind(&id)
    .fetch_optional(&s.pool)
    .await;
    match res {
        Err(e) => return server_error(&e),
        Ok(Some(name)) => {
            audit_write(&s, &p, &headers, peer, "monitor.deleted", &id, &name).await;
        }
        Ok(None) => {}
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

/// The run button: runs a monitor right away.
async fn run_monitor_now(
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
    let run = match run_monitor(&s, &id, &p.workspace_id).await {
        Ok(Some(r)) => r,
        Ok(None) => return http_error(StatusCode::CONFLICT, "The monitor is already running"),
        Err(e) => return http_error(StatusCode::BAD_REQUEST, &e.to_string()),
    };
    // Audited: a manual run writes a run record and sends the collection's requests as the
    // monitor's creator, so the caller who started it is recorded. Scheduled runs are not
    // caller writes.
    let name: Option<String> = sqlx::query_scalar("SELECT name FROM monitors WHERE id::text=$1")
        .bind(&id)
        .fetch_optional(&s.pool)
        .await
        .unwrap_or_default();
    let name = name.unwrap_or_default();
    audit_write(&s, &p, &headers, peer, "monitor.run", &id, &name).await;
    write_json(StatusCode::OK, &run)
}

/// Go's monitorPrincipal: acts as the person who made the monitor.
async fn monitor_principal(pool: &PgPool, ws: &str, user: &str) -> Option<Principal> {
    let r = sqlx::query(
        "SELECT u.id, u.email, u.name, u.username, u.roles, u.groups, u.prefs::text, m.role
         FROM users u JOIN members m ON m.user_id = u.id AND m.workspace_id = $1::uuid
         WHERE u.id = $2 AND u.disabled_at IS NULL",
    )
    .bind(ws)
    .bind(user)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()?;
    Some(Principal {
        kind: "user".into(),
        workspace_id: ws.into(),
        user_id: r.try_get(0).ok()?,
        email: r.try_get(1).ok()?,
        name: r.try_get(2).ok()?,
        username: r.try_get(3).ok()?,
        roles: r.try_get(4).ok()?,
        groups: r.try_get(5).ok()?,
        prefs: serde_json::from_str(&r.try_get::<String, _>(6).ok()?).unwrap_or_default(),
        member_role: r.try_get(7).ok()?,
        ..Default::default()
    })
}

/// Go's runMonitor: runs the monitor's collection as its creator, keeps the run (the last 500)
/// and emails the people it notifies when something failed. None when it is already running.
async fn run_monitor(s: &AppState, id: &str, ws: &str) -> anyhow::Result<Option<RunOut>> {
    let row = sqlx::query(
        "SELECT name, target, COALESCE(environment_id::text, ''), notify, created_by
         FROM monitors WHERE id::text=$1 AND workspace_id=$2::uuid",
    )
    .bind(id)
    .bind(ws)
    .fetch_one(&s.pool)
    .await
    .map_err(|_| anyhow::anyhow!("monitor not found"))?;
    let name: String = row.get(0);
    let target: String = row.get(1);
    let env: String = row.get(2);
    let notify: String = row.get(3);
    let created_by: Option<String> = row.get(4);
    let monitor = Monitor {
        id,
        ws,
        name,
        target,
        env,
        notify,
        created_by,
    };
    let runs = &s.services.monitors;
    let Some(lock) = runs.lock(&s.pool, id).await.map_err(NotStarted)? else {
        return Ok(None);
    };
    let ran = monitor.run(s, runs.longest).await;
    lock.release().await;
    ran.map(Some)
}

/// The run's lock couldn't be taken, so nothing was sent.
#[derive(Debug)]
struct NotStarted(sqlx::Error);

impl std::fmt::Display for NotStarted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "couldn't start the monitor: {}", self.0)
    }
}

impl std::error::Error for NotStarted {}

/// What a run needs of a monitor.
struct Monitor<'a> {
    id: &'a str,
    ws: &'a str,
    name: String,
    target: String,
    env: String,
    notify: String,
    created_by: Option<String>,
}

impl Monitor<'_> {
    async fn run(self, s: &AppState, longest: Duration) -> anyhow::Result<RunOut> {
        let Monitor {
            id,
            ws,
            name,
            target,
            env,
            notify,
            created_by,
        } = self;
        let started = chrono::Utc::now();
        let clock = std::time::Instant::now();
        let ran = match created_by {
            None => Err("the monitor's creator was deleted; recreate the monitor".to_string()),
            Some(user) => match monitor_principal(&s.pool, ws, &user).await {
                None => Err("the monitor's creator can no longer use this workspace".to_string()),
                Some(_) if !target_exists(&s.pool, ws, &target).await? => {
                    Err("the collection was deleted; restore it or delete the monitor".to_string())
                }
                Some(mut p) => {
                    p.monitor_id = id.into();
                    let mut sent = Vec::new();
                    let none = BTreeMap::new();
                    let all = run_collection_into(s, &p, &target, &env, &none, &mut sent);
                    match tokio::time::timeout(longest, all).await {
                        Ok(Ok(())) => Ok((sent.len(), sent)),
                        Ok(Err(e)) => Err(e.to_string()),
                        Err(_) => Ok(cut_off(sent, &name, longest)),
                    }
                }
            },
        };
        let duration_ms = clock.elapsed().as_millis() as i32;
        let mut totals = Totals::default();
        let (requests, results) = match ran {
            Ok((n, r)) => (n as i32, r),
            Err(error) => {
                // Go counts the run's own error and then the result that names it.
                totals.errors = 1;
                let failed = RunResult {
                    name: name.clone(),
                    error,
                    ..Default::default()
                };
                (0, vec![failed])
            }
        };
        totals.add(&results);
        let run_id: String = sqlx::query_scalar(
        "INSERT INTO monitor_runs (monitor_id, started_at, duration_ms, requests, passed, failed, errors, results)
         VALUES ($1::uuid,$2::text::timestamptz,$3,$4,$5,$6,$7,$8::text::jsonb) RETURNING id::text",
    )
    .bind(id)
    .bind(started.to_rfc3339_opts(chrono::SecondsFormat::Micros, true))
    .bind(duration_ms)
    .bind(requests)
    .bind(totals.passed)
    .bind(totals.failed)
    .bind(totals.errors)
    .bind(serde_json::to_string(&results)?)
    .fetch_one(&s.pool)
    .await?;
        let _ = sqlx::query(
        "DELETE FROM monitor_runs WHERE monitor_id=$1::uuid AND id NOT IN (SELECT id FROM monitor_runs WHERE monitor_id=$1::uuid ORDER BY started_at DESC LIMIT 500)",
    )
    .bind(id)
    .execute(&s.pool)
    .await;
        if totals.failed > 0 || totals.errors > 0 {
            let (subject, body) = failure_mail(&name, &started, &totals, &results, &s.frontend_url);
            for to in notify.split([',', ' ']).filter(|t| !t.is_empty()) {
                let mail = EmailArgs {
                    to: to.into(),
                    subject: subject.clone(),
                    body: body.clone(),
                };
                let _ = queue::insert(&s.pool, KIND_EMAIL, &mail).await;
            }
        }
        Ok(RunOut {
            id: run_id,
            started_at: go_time(&started.format("%Y-%m-%dT%H:%M:%S%.9f").to_string()),
            duration_ms,
            requests,
            passed: totals.passed,
            failed: totals.failed,
            errors: totals.errors,
            results: serde_json::to_value(&results)?,
        })
    }
}

/// The results of a run that took too long, and how many requests it sent. The request it was
/// stopped in says so, or a result of its own between two requests.
fn cut_off(mut sent: Vec<RunResult>, name: &str, longest: Duration) -> (usize, Vec<RunResult>) {
    let n = sent.len();
    let error = format!(
        "stopped after {}, the longest a monitor may run",
        crate::runner::wording::go_duration(longest)
    );
    match sent.last_mut() {
        Some(r) if r.status == 0 && r.error.is_empty() => r.error = error,
        _ => sent.push(RunResult {
            name: name.into(),
            error,
            ..Default::default()
        }),
    }
    (n, sent)
}

/// The subject and text of the email about a failed run.
fn failure_mail(
    name: &str,
    started: &chrono::DateTime<chrono::Utc>,
    totals: &Totals,
    results: &[RunResult],
    frontend_url: &str,
) -> (String, String) {
    let mut lines = Vec::new();
    for r in results {
        if !r.error.is_empty() {
            lines.push(format!("✗ {}: {}", r.name, r.error));
        }
        for t in r.tests.iter().flatten().filter(|t| !t.pass) {
            lines.push(format!("✗ {} › {}: {}", r.name, t.name, t.error));
        }
    }
    let name = quote(name);
    (
        format!("Requara monitor {name} failed"),
        format!(
            "The monitor {name} ran at {}: {} tests passed, {} failed, {} errors.\n\n{}\n\n{frontend_url}/monitors\n",
            started.format("%a, %d %b %Y %H:%M:%S UTC"),
            totals.passed,
            totals.failed,
            totals.errors,
            lines.join("\n"),
        ),
    )
}

/// Go's RunDueMonitors: starts the monitors whose time has come, several at once, and returns when
/// the last one has started, so a slow one doesn't hold up the next round. main calls it every
/// minute; with several servers each monitor runs once (SKIP LOCKED).
pub async fn run_due_monitors(s: Arc<AppState>) {
    let runs = s.services.monitors.clone();
    loop {
        // The slot comes first: a monitor that waits for one stays due for the other servers.
        let slot = runs.slot().await;
        let due = sqlx::query(
            "UPDATE monitors SET next_run_at = now() + make_interval(mins => interval_min)
             WHERE id = (SELECT id FROM monitors WHERE enabled AND next_run_at <= now() ORDER BY next_run_at LIMIT 1 FOR UPDATE SKIP LOCKED)
             RETURNING id::text, workspace_id::text",
        )
        .fetch_optional(&s.pool)
        .await;
        let (id, ws): (String, String) = match due {
            Ok(Some(r)) => (r.get(0), r.get(1)),
            Ok(None) => return,
            Err(e) => {
                tracing::error!(error = %e, "monitors");
                return;
            }
        };
        let s = s.clone();
        runs.start(slot, async move {
            match run_monitor(&s, &id, &ws).await {
                Ok(Some(run)) => tracing::info!(
                    monitor = %id,
                    passed = run.passed,
                    failed = run.failed,
                    errors = run.errors,
                    "monitor ran"
                ),
                Ok(None) => tracing::info!(monitor = %id, "monitor is still running, skipped"),
                Err(e) => {
                    tracing::error!(monitor = %id, error = %e, "monitor run failed");
                    if e.is::<NotStarted>() {
                        // Due again in a minute, not at once: this round would go on trying.
                        let _ = sqlx::query(
                            "UPDATE monitors SET next_run_at = now() + interval '1 minute' WHERE id = $1::uuid",
                        )
                        .bind(&id)
                        .execute(&s.pool)
                        .await;
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::runs::RunTest;

    #[test]
    fn the_failure_mail_is_gos() {
        let results = [
            RunResult {
                name: "Create".into(),
                status: 200,
                tests: Some(vec![
                    RunTest {
                        name: "ok".into(),
                        pass: true,
                        error: String::new(),
                    },
                    RunTest {
                        name: "is 201".into(),
                        pass: false,
                        error: "expected 200 to equal 201".into(),
                    },
                ]),
                ..Default::default()
            },
            RunResult {
                name: "List".into(),
                error: "refused".into(),
                ..Default::default()
            },
        ];
        let mut totals = Totals::default();
        totals.add(&results);
        let at = "2026-03-05T04:05:06Z".parse().unwrap();
        let (subject, body) = failure_mail("My \"API\"", &at, &totals, &results, "http://app");
        assert_eq!(subject, r#"Requara monitor "My \"API\"" failed"#);
        assert_eq!(
            body,
            "The monitor \"My \\\"API\\\"\" ran at Thu, 05 Mar 2026 04:05:06 UTC: 1 tests passed, 1 failed, 1 errors.\n\n✗ Create › is 201: expected 200 to equal 201\n✗ List: refused\n\nhttp://app/monitors\n"
        );
    }
}
