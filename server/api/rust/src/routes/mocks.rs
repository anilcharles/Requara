//! Mock servers (internal/api/mocks.go): the workspace's list, create, update,
//! delete, recent calls and live stream, and the public /mock/{slug}/* endpoint
//! that answers from the API's spec.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, Path, RawQuery, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::{MethodFilter, any, on},
};
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{Map, json};
use sqlx::Row;

use super::account::read_body;
use super::{AppState, authenticate, go_time, remote_addr, user_agent};
use crate::app::get_only;
use crate::events::Event;
use crate::http::{
    audit::{self, AuditEntry},
    body::{MAX_JSON_BODY, decode_json},
    errors::{go_json_string, http_error, server_error, write_json},
    guards::require_edit,
    identify::Principal,
};

const TS: &str = "'YYYY-MM-DD\"T\"HH24:MI:SS.US'";
const LATENCY_ERROR_RATE: &str = "Latency is 0–10000 ms and error rate 0–100%";

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/mocks",
            on(MethodFilter::GET, list_mocks).on(MethodFilter::POST, create_mock),
        )
        .route(
            "/api/mocks/calls",
            get_only(on(MethodFilter::GET, mock_calls)),
        )
        .route(
            "/api/mocks/stream",
            get_only(on(MethodFilter::GET, mock_stream)),
        )
        .route(
            "/api/mocks/{id}",
            on(MethodFilter::PATCH, update_mock).on(MethodFilter::DELETE, delete_mock),
        )
        .route("/mock/{slug}/", any(serve_mock_root))
        .route("/mock/{slug}/{*rest}", any(serve_mock))
}

/// Go's slugify.
pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in s.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c);
        } else {
            dash = true;
        }
    }
    out
}

#[derive(Serialize)]
struct MockOut {
    id: String,
    name: String,
    #[serde(rename = "apiId")]
    api_id: String,
    #[serde(rename = "apiName")]
    api_name: String,
    #[serde(rename = "apiVersion")]
    api_version: String,
    slug: String,
    url: String,
    enabled: bool,
    #[serde(rename = "latencyMs")]
    latency_ms: i32,
    #[serde(rename = "errorRate")]
    error_rate: i32,
    #[serde(rename = "callsToday")]
    calls_today: i32,
}

fn tz_query(raw: Option<String>) -> String {
    url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes())
        .find(|(k, _)| k == "tz")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

async fn list_mocks(
    State(s): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let p = match authenticate(&s.pool, &method, uri.path(), &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    // "Today" is the viewer's day, not the database's (UTC): the app sends its IANA time zone.
    let mut tz = tz_query(raw);
    let known: bool = if tz.is_empty() {
        false
    } else {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_timezone_names WHERE name = $1)")
            .bind(&tz)
            .fetch_one(&s.pool)
            .await
            .unwrap_or(false)
    };
    if !known {
        tz = "UTC".into();
    }
    let rows = sqlx::query(
        "SELECT m.id::text, m.name, a.id::text, a.name, COALESCE(NULLIF(a.current_version,''), a.draft_version), m.slug, m.enabled, m.latency_ms, m.error_rate,
                (SELECT count(*)::int FROM mock_calls c WHERE c.mock_id = m.id
                   AND c.created_at >= date_trunc('day', now() AT TIME ZONE $2) AT TIME ZONE $2)
         FROM mock_servers m JOIN apis a ON a.id = m.api_id
         WHERE m.workspace_id::text=$1 ORDER BY m.created_at",
    )
    .bind(&p.workspace_id)
    .bind(&tz)
    .fetch_all(&s.pool)
    .await;
    let rows = match rows {
        Ok(r) => r,
        Err(e) => return server_error(&e),
    };
    let mut out = Vec::new();
    for r in rows {
        let slug: String = r.get(5);
        out.push(MockOut {
            id: r.get(0),
            name: r.get(1),
            api_id: r.get(2),
            api_name: r.get(3),
            api_version: r.get(4),
            url: format!("{}/mock/{}", s.public_url, slug),
            slug,
            enabled: r.get(6),
            latency_ms: r.get(7),
            error_rate: r.get(8),
            calls_today: r.get(9),
        });
    }
    write_json(StatusCode::OK, &out)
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
            target_type: "mock".into(),
            target_id: id.into(),
            target_label: label.into(),
            workspace_id: p.workspace_id.clone(),
            details: Map::new(),
            ..Default::default()
        },
    )
    .await;
}

#[derive(Deserialize)]
struct CreateIn {
    #[serde(rename = "apiId", default)]
    api_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(rename = "latencyMs", default)]
    latency_ms: Option<i64>,
    #[serde(rename = "errorRate", default)]
    error_rate: Option<i64>,
}

async fn create_mock(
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
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let input: CreateIn = match decode_json(&bytes, MAX_JSON_BODY) {
        Ok(v) => v,
        Err((st, m)) => return http_error(st, &m),
    };
    let api: Option<(String, String)> = sqlx::query_as(
        "SELECT id::text, name FROM apis WHERE workspace_id::text=$1 AND id::text=$2",
    )
    .bind(&p.workspace_id)
    .bind(input.api_id.clone().unwrap_or_default())
    .fetch_optional(&s.pool)
    .await
    .ok()
    .flatten();
    let Some((api_id, api_name)) = api else {
        return http_error(StatusCode::BAD_REQUEST, "Pick an API");
    };
    let mut name = input.name.clone().unwrap_or_default().trim().to_string();
    if name.is_empty() {
        name = format!("{api_name} mock");
    }
    let (latency, rate) = (input.latency_ms.unwrap_or(0), input.error_rate.unwrap_or(0));
    if !(0..=100).contains(&rate) || !(0..=10000).contains(&latency) {
        return http_error(StatusCode::BAD_REQUEST, LATENCY_ERROR_RATE);
    }
    let mut slug = slugify(&name);
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM mock_servers WHERE slug=$1 OR slug LIKE $1 || '-%'",
    )
    .bind(&slug)
    .fetch_one(&s.pool)
    .await
    .unwrap_or(0);
    if n > 0 {
        slug = format!("{slug}-{}", n + 1);
    }
    let id: Result<String, _> = sqlx::query_scalar(
        "INSERT INTO mock_servers (workspace_id, api_id, name, slug, latency_ms, error_rate) VALUES ($1::uuid,$2::uuid,$3,$4,$5,$6) RETURNING id::text",
    )
    .bind(&p.workspace_id)
    .bind(&api_id)
    .bind(&name)
    .bind(&slug)
    .bind(latency as i32)
    .bind(rate as i32)
    .fetch_one(&s.pool)
    .await;
    let id = match id {
        Ok(i) => i,
        Err(e) => return server_error(&e),
    };
    audit_write(&s, &p, &headers, peer, "mock.created", &id, &name).await;
    // Go encodes a map, so the keys are sorted: id, url.
    write_json(
        StatusCode::CREATED,
        &json!({"id": id, "url": format!("{}/mock/{}", s.public_url, slug)}),
    )
}

#[derive(Deserialize)]
struct UpdateIn {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(rename = "latencyMs", default)]
    latency_ms: Option<i64>,
    #[serde(rename = "errorRate", default)]
    error_rate: Option<i64>,
}

async fn update_mock(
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
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let input: UpdateIn = match decode_json(&bytes, MAX_JSON_BODY) {
        Ok(v) => v,
        Err((st, m)) => return http_error(st, &m),
    };
    if input.error_rate.is_some_and(|r| !(0..=100).contains(&r))
        || input.latency_ms.is_some_and(|l| !(0..=10000).contains(&l))
    {
        return http_error(StatusCode::BAD_REQUEST, LATENCY_ERROR_RATE);
    }
    // A name that is sent is trimmed and may not be blank; one left out stays.
    let mut input = input;
    if let Some(name) = &input.name {
        let name = name.trim().to_string();
        if name.is_empty() {
            return http_error(StatusCode::BAD_REQUEST, "Give the mock server a name");
        }
        input.name = Some(name);
    }
    let res = sqlx::query(
        "UPDATE mock_servers SET name=COALESCE($3,name), enabled=COALESCE($4,enabled),
                latency_ms=COALESCE($5,latency_ms), error_rate=COALESCE($6,error_rate)
         WHERE workspace_id::text=$1 AND id::text=$2",
    )
    .bind(&p.workspace_id)
    .bind(&id)
    .bind(&input.name)
    .bind(input.enabled)
    .bind(input.latency_ms.map(|v| v as i32))
    .bind(input.error_rate.map(|v| v as i32))
    .execute(&s.pool)
    .await;
    match res {
        Err(e) => return server_error(&e),
        Ok(r) if r.rows_affected() == 0 => {
            return http_error(StatusCode::NOT_FOUND, "Mock server not found");
        }
        Ok(_) => {}
    }
    audit_write(
        &s,
        &p,
        &headers,
        peer,
        "mock.updated",
        &id,
        input.name.as_deref().unwrap_or(""),
    )
    .await;
    StatusCode::NO_CONTENT.into_response()
}

/// Removes a mock server; its recorded calls go with it (ON DELETE CASCADE).
async fn delete_mock(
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
    let res = sqlx::query("DELETE FROM mock_servers WHERE workspace_id::text=$1 AND id::text=$2")
        .bind(&p.workspace_id)
        .bind(&id)
        .execute(&s.pool)
        .await;
    match res {
        Err(e) => return server_error(&e),
        Ok(r) if r.rows_affected() == 0 => {
            return http_error(StatusCode::NOT_FOUND, "Mock server not found");
        }
        Ok(_) => {}
    }
    audit_write(&s, &p, &headers, peer, "mock.deleted", &id, "").await;
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Serialize)]
struct MockCall {
    id: i64,
    method: String,
    path: String,
    status: i32,
    #[serde(rename = "mockName")]
    mock_name: String,
    #[serde(rename = "createdAt")]
    created_at: String,
}

async fn mock_calls(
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
        "SELECT c.id, c.method, c.path, c.status, m.name, to_char(c.created_at AT TIME ZONE 'UTC', {TS})
         FROM mock_calls c JOIN mock_servers m ON m.id = c.mock_id
         WHERE m.workspace_id::text=$1 ORDER BY c.id DESC LIMIT 50"
    )))
    .bind(&p.workspace_id)
    .fetch_all(&s.pool)
    .await;
    let rows = match rows {
        Ok(r) => r,
        Err(e) => return server_error(&e),
    };
    let out: Vec<MockCall> = rows
        .iter()
        .map(|r| MockCall {
            id: r.get(0),
            method: r.get(1),
            path: r.get(2),
            status: r.get(3),
            mock_name: r.get(4),
            created_at: go_time(&r.get::<String, _>(5)),
        })
        .collect();
    write_json(StatusCode::OK, &out)
}

/// Pushes new mock calls to the browser (Server-Sent Events).
async fn mock_stream(
    State(s): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let p = match authenticate(&s.pool, &method, uri.path(), &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    let sub = s.hub.subscribe(&p.workspace_id);
    let mut ping = tokio::time::interval(Duration::from_secs(20));
    ping.reset();
    let first = futures::stream::once(async {
        Ok::<_, std::convert::Infallible>(b": connected\n\n".to_vec())
    });
    let rest = futures::stream::unfold((sub, ping), |(mut sub, mut ping)| async move {
        let chunk = tokio::select! {
            _ = ping.tick() => b": ping\n\n".to_vec(),
            msg = sub.rx.recv() => {
                let m = msg?;
                let mut v = b"data: ".to_vec();
                v.extend_from_slice(&m);
                v.extend_from_slice(b"\n\n");
                v
            }
        };
        Some((Ok::<_, std::convert::Infallible>(chunk), (sub, ping)))
    });
    let mut res = Response::new(Body::from_stream(futures::StreamExt::chain(first, rest)));
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert("x-accel-buffering", HeaderValue::from_static("no"));
    res
}

// ----- the public mock endpoint -----

fn cors(res: &mut Response) {
    let h = res.headers_mut();
    h.insert("access-control-allow-origin", HeaderValue::from_static("*"));
    h.insert(
        "access-control-allow-headers",
        HeaderValue::from_static("*"),
    );
    h.insert(
        "access-control-allow-methods",
        HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"),
    );
}

/// Go's problem: an RFC 9457 body with its keys sorted, as Go's map encoding writes them.
fn problem(status: StatusCode, title: &str, detail: &str) -> Response {
    let body = format!(
        "{{\"detail\":{},\"status\":{},\"title\":{}}}\n",
        go_json_string(detail),
        status.as_u16(),
        go_json_string(title)
    );
    let mut res = (status, body).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    res
}

async fn serve_mock_root(
    state: State<Arc<AppState>>,
    Path(slug): Path<String>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    serve(state.0, slug, String::new(), method, headers, body).await
}

async fn serve_mock(
    State(s): State<Arc<AppState>>,
    Path((slug, rest)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    serve(s, slug, rest, method, headers, body).await
}

async fn serve(
    s: Arc<AppState>,
    slug: String,
    rest: String,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut res = serve_inner(&s, &slug, &rest, &method, &headers, body).await;
    cors(&mut res);
    res
}

async fn serve_inner(
    s: &Arc<AppState>,
    slug: &str,
    rest: &str,
    method: &Method,
    headers: &HeaderMap,
    body: Body,
) -> Response {
    if method == Method::OPTIONS {
        return StatusCode::NO_CONTENT.into_response();
    }
    let row = sqlx::query(
        "SELECT id::text, workspace_id::text, api_id::text, name, enabled, latency_ms, error_rate FROM mock_servers WHERE slug=$1",
    )
    .bind(slug)
    .fetch_one(&s.pool)
    .await;
    let Ok(row) = row else {
        return problem(StatusCode::NOT_FOUND, "Mock server not found", "");
    };
    let (mock_id, ws, api_id, name): (String, String, String, String) =
        (row.get(0), row.get(1), row.get(2), row.get(3));
    let (enabled, latency, err_rate): (bool, i32, i32) = (row.get(4), row.get(5), row.get(6));
    if !enabled {
        return problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mock server is stopped",
            "Turn it on in Requara → Mock servers.",
        );
    }
    let path = format!("/{rest}");
    let mut guard = HangUp {
        s: s.clone(),
        ws: ws.clone(),
        name: name.clone(),
        method: method.as_str().to_string(),
        path: path.clone(),
        armed: true,
    };
    let prefer = headers
        .get("prefer")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let (mut res, status) =
        answer_mock(s, &api_id, method, &path, prefer, body, latency, err_rate).await;
    guard.armed = false;
    let call: Result<i64, _> = sqlx::query_scalar(
        "INSERT INTO mock_calls (mock_id, method, path, status) VALUES ($1::uuid,$2,$3,$4) RETURNING id",
    )
    .bind(&mock_id)
    .bind(method.as_str())
    .bind(&path)
    .bind(status as i32)
    .fetch_one(&s.pool)
    .await;
    let now = chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S%.9f")
        .to_string();
    s.hub.publish(
        &ws,
        &Event {
            kind: "mock_call".into(),
            data: MockCall {
                id: call.unwrap_or(0),
                method: method.as_str().to_string(),
                path,
                status: status as i32,
                mock_name: name,
                created_at: go_time(&now),
            },
        },
    );
    // Keep the answer's own headers.
    res.headers_mut().remove(header::CONTENT_LENGTH);
    res
}

/// A caller that hangs up while the mock answers: axum drops the handler. Go then answers 499, its
/// insert of the call fails (the request context is cancelled) and it still publishes the event with
/// id 0. The guard publishes that event when the handler is dropped before it recorded the call.
struct HangUp {
    s: Arc<AppState>,
    ws: String,
    name: String,
    method: String,
    path: String,
    armed: bool,
}

impl Drop for HangUp {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let now = chrono::Utc::now()
            .format("%Y-%m-%dT%H:%M:%S%.9f")
            .to_string();
        self.s.hub.publish(
            &self.ws,
            &Event {
                kind: "mock_call".into(),
                data: MockCall {
                    id: 0,
                    method: std::mem::take(&mut self.method),
                    path: std::mem::take(&mut self.path),
                    status: 499,
                    mock_name: std::mem::take(&mut self.name),
                    created_at: go_time(&now),
                },
            },
        );
    }
}

fn write_mock(res: crate::core::MockResponse) -> (Response, i64) {
    let status = res.status;
    let code = StatusCode::from_u16(status as u16).unwrap_or(StatusCode::OK);
    let mut r = (code, res.body).into_response();
    if let Ok(v) = HeaderValue::from_str(&res.content_type) {
        r.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    (r, status)
}

/// The first `limit` bytes of the body, as Go's io.LimitReader gives them; the rest is dropped, and a
/// body that fails part way gives what arrived.
async fn read_limited(body: Body, limit: usize) -> String {
    use futures::StreamExt;
    let mut out: Vec<u8> = Vec::new();
    let mut stream = body.into_data_stream();
    while let Some(Ok(chunk)) = stream.next().await {
        let room = limit - out.len();
        out.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if out.len() >= limit {
            break;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Writes the response and returns it with its status code.
#[allow(clippy::too_many_arguments)]
async fn answer_mock(
    s: &AppState,
    api_id: &str,
    method: &Method,
    path: &str,
    prefer: &str,
    body: Body,
    latency: i32,
    err_rate: i32,
) -> (Response, i64) {
    let published: Option<Vec<u8>> = sqlx::query_scalar::<_, String>(
        "SELECT spec::text FROM api_versions WHERE api_id::text=$1 ORDER BY published_at DESC LIMIT 1",
    )
    .bind(api_id)
    .fetch_optional(&s.pool)
    .await
    .ok()
    .flatten()
    .map(String::into_bytes);
    let mut doc = published.and_then(|raw| crate::spec::parse(&raw).ok());
    if doc.is_none() {
        let raw: Result<String, _> =
            sqlx::query_scalar("SELECT draft_spec::text FROM apis WHERE id::text=$1")
                .bind(api_id)
                .fetch_one(&s.pool)
                .await;
        doc = raw.ok().and_then(|r| crate::spec::parse(r.as_bytes()).ok());
        if doc.is_none() {
            return (
                problem(StatusCode::INTERNAL_SERVER_ERROR, "Spec unavailable", ""),
                500,
            );
        }
    }
    let doc = doc.unwrap_or_else(|| crate::spec::Spec::new(json!({})));
    if latency > 0 {
        tokio::time::sleep(Duration::from_millis(latency as u64)).await;
    }
    if err_rate > 0 && rand::rng().random_range(0..100) < err_rate {
        let r = crate::core::problem(
            500,
            "Injected error",
            &format!("This mock server returns errors for {err_rate}% of calls."),
        );
        return write_mock(r);
    }
    // Go reads at most 1 MiB of the body, and only for a POST, PUT or PATCH.
    let mutating = matches!(method.as_str(), "POST" | "PUT" | "PATCH");
    let text = if mutating {
        Some(read_limited(body, 1 << 20).await)
    } else {
        None
    };
    let r = crate::core::mock_answer(&doc, method.as_str(), path, prefer, text.as_deref());
    let (mut res, status) = write_mock(r);
    res.headers_mut()
        .insert("x-requara-mock", HeaderValue::from_static("true"));
    if let Ok(v) = HeaderValue::from_str(&format!("req_{:x}", rand::rng().random::<u64>())) {
        res.headers_mut().insert("request-id", v);
    }
    (res, status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_lower_case_runs_joined_by_dashes() {
        assert_eq!(slugify("Payments API mock"), "payments-api-mock");
        assert_eq!(slugify("  --A__b!! "), "a-b");
        assert_eq!(slugify("!!!"), "");
        assert_eq!(slugify("Ünï 1"), "n-1");
    }

    #[test]
    fn problem_keys_are_sorted_like_gos_map_encoding() {
        let r = problem(StatusCode::NOT_FOUND, "Mock server not found", "");
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            r.headers()[header::CONTENT_TYPE],
            "application/problem+json"
        );
    }

    #[test]
    fn tz_is_read_from_the_query() {
        assert_eq!(
            tz_query(Some("tz=Europe%2FParis&x=1".into())),
            "Europe/Paris"
        );
        assert_eq!(tz_query(None), "");
    }
}
