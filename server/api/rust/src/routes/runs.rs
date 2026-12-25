//! Running a whole collection (internal/api/monitors.go: collectionRequests, runCollection,
//! runCollectionAPI): the command line and CI through POST /api/collections/{id}/run, and the
//! monitors.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::{
    Router,
    http::StatusCode,
    response::Response,
    routing::{MethodFilter, on},
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use super::AppState;
use super::call::{Call, only};
use super::requests::{REQUEST_COLS, RequestDoc, scan_request};
use super::send::{no_body, send_doc};
use crate::call_handler;
use crate::http::{
    errors::{http_error, server_error, write_json},
    identify::Principal,
};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new().route(
        "/api/collections/{id}/run",
        only(
            on(MethodFilter::POST, call_handler!(run_collection_api)),
            &["POST"],
        ),
    )
}

/// One request in a collection run (Go's RunResult). The tests are null when it ran none.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunResult {
    pub request_id: String,
    pub name: String,
    pub method: String,
    pub url: String,
    pub status: i64,
    pub duration_ms: i64,
    pub tests: Option<Vec<RunTest>>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunTest {
    pub name: String,
    pub pass: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// The tests that passed and failed, and the requests that went wrong.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Totals {
    pub passed: i32,
    pub failed: i32,
    pub errors: i32,
}

impl Totals {
    pub fn add(&mut self, results: &[RunResult]) {
        for r in results {
            if !r.error.is_empty() || r.status == 0 {
                self.errors += 1;
            }
            for t in r.tests.iter().flatten() {
                if t.pass {
                    self.passed += 1;
                } else {
                    self.failed += 1;
                }
            }
        }
    }
}

/// Whether there is something to run: "scratch", or a collection or API of the workspace. Without
/// this a run of a deleted one has no requests, so nothing in it fails.
pub async fn target_exists(pool: &PgPool, ws: &str, target: &str) -> Result<bool, sqlx::Error> {
    if target == "scratch" {
        return Ok(true);
    }
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM collections WHERE workspace_id=$1::uuid AND id::text=$2)
             OR EXISTS (SELECT 1 FROM apis WHERE workspace_id=$1::uuid AND id::text=$2)",
    )
    .bind(ws)
    .bind(target)
    .fetch_one(pool)
    .await
}

/// Go's collectionRequests: a collection's requests in sidebar order, folders in the order they
/// first appear. target is a collection id, an API id or "scratch".
async fn collection_requests(
    pool: &PgPool,
    ws: &str,
    target: &str,
) -> Result<Vec<RequestDoc>, sqlx::Error> {
    let is_api = target != "scratch"
        && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM apis WHERE workspace_id=$1::uuid AND id::text=$2)",
        )
        .bind(ws)
        .bind(target)
        .fetch_one(pool)
        .await
        .unwrap_or(false);
    let of = if target == "scratch" {
        "api_id IS NULL AND collection_id IS NULL AND $2 = 'scratch'"
    } else if is_api {
        "api_id::text = $2"
    } else {
        "collection_id::text = $2"
    };
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {REQUEST_COLS} FROM requests WHERE workspace_id=$1::uuid AND kind='http' AND {of} ORDER BY sort, created_at, requests.name"
    )))
    .bind(ws)
    .bind(target)
    .fetch_all(pool)
    .await?;
    let mut docs = rows
        .iter()
        .map(scan_request)
        .collect::<Result<Vec<_>, _>>()?;
    let mut folders: Vec<String> = Vec::new();
    for d in &docs {
        if !folders.contains(&d.folder) {
            folders.push(d.folder.clone());
        }
    }
    // A stable sort: inside a folder the order stays.
    docs.sort_by_key(|d| folders.iter().position(|f| *f == d.folder));
    Ok(docs)
}

/// Go's runCollection: sends the requests one after the other. A request that can't be sent is
/// an error of its own and the run goes on.
pub async fn run_collection(
    s: &AppState,
    p: &Principal,
    target: &str,
    env_id: &str,
    data: &BTreeMap<String, String>,
) -> Result<Vec<RunResult>, sqlx::Error> {
    let mut out = Vec::new();
    run_collection_into(s, p, target, env_id, data, &mut out).await?;
    Ok(out)
}

/// The same, adding each request to out as it is sent, for a run that may be cut off: the
/// request it was cut off in is there without a status or an error.
pub async fn run_collection_into(
    s: &AppState,
    p: &Principal,
    target: &str,
    env_id: &str,
    data: &BTreeMap<String, String>,
    out: &mut Vec<RunResult>,
) -> Result<(), sqlx::Error> {
    for d in collection_requests(&s.pool, &p.workspace_id, target).await? {
        let mut r = RunResult {
            request_id: d.id.clone(),
            name: d.name.clone(),
            method: d.method.clone(),
            ..Default::default()
        };
        out.push(r.clone());
        match send_doc(s, p, d, env_id, data).await {
            Err(e) => r.error = format!("{e:#}"),
            Ok(sent) => {
                let res = sent.result;
                r.url = res.url;
                r.status = res.status;
                r.duration_ms = res.duration_ms;
                r.error = if res.error.is_empty() {
                    res.script_error
                } else {
                    res.error
                };
                let tests: Vec<RunTest> = res
                    .tests
                    .into_iter()
                    .map(|t| RunTest {
                        name: t.name,
                        pass: t.pass,
                        error: t.error,
                    })
                    .collect();
                r.tests = (!tests.is_empty()).then_some(tests);
            }
        }
        out.pop();
        out.push(r);
    }
    Ok(())
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RunIn {
    environment_id: String,
    iterations: i64,
    data: Vec<BTreeMap<String, String>>,
    delay_ms: i64,
}

#[derive(Serialize)]
struct Iteration {
    iteration: i64,
    /// null without iteration data.
    data: Option<BTreeMap<String, String>>,
    results: Vec<RunResult>,
}

/// Keys in the order Go writes its map.
#[derive(Serialize)]
struct RunOut {
    #[serde(rename = "durationMs")]
    duration_ms: i64,
    errors: i32,
    failed: i32,
    iterations: Vec<Iteration>,
    passed: i32,
}

/// Runs a whole collection, for the command line (requara-cli run) and CI.
async fn run_collection_api(mut c: Call) -> Response {
    let input = if no_body(&c.headers) {
        RunIn::default()
    } else {
        match c.json::<RunIn>().await {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
    let mut n = input.iterations;
    if n == 0 {
        n = input.data.len() as i64;
    }
    n = n.max(1);
    if n > 1000 || !(0..=60000).contains(&input.delay_ms) {
        return http_error(
            StatusCode::BAD_REQUEST,
            "Up to 1000 iterations and a delay of up to 60 s",
        );
    }
    let target = c.param("id");
    match target_exists(&c.s.pool, c.ws(), &target).await {
        Ok(true) => {}
        Ok(false) => return http_error(StatusCode::NOT_FOUND, "Collection not found"),
        Err(e) => return server_error(&e),
    }
    let started = Instant::now();
    let mut iterations = Vec::new();
    let mut totals = Totals::default();
    for i in 0..n {
        let row =
            (!input.data.is_empty()).then(|| input.data[i as usize % input.data.len()].clone());
        let none = BTreeMap::new();
        let data = row.as_ref().unwrap_or(&none);
        let results = match run_collection(&c.s, &c.p, &target, &input.environment_id, data).await {
            Ok(r) => r,
            Err(e) => return server_error(&e),
        };
        totals.add(&results);
        iterations.push(Iteration {
            iteration: i + 1,
            data: row,
            results,
        });
        if input.delay_ms > 0 && i + 1 < n {
            tokio::time::sleep(Duration::from_millis(input.delay_ms as u64)).await;
        }
    }
    let out = RunOut {
        duration_ms: started.elapsed().as_millis() as i64,
        errors: totals.errors,
        failed: totals.failed,
        iterations,
        passed: totals.passed,
    };
    write_json(StatusCode::OK, &out)
}
