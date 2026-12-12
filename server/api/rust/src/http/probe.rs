//! Test-only routes (#921): a sign-in route and two audited writes that use the
//! shared plumbing the way a ported route group will, so a session cookie or an
//! API key made by the Go server can be checked against the Rust server. They
//! answer on three paths the Go router already has (GET /api/me, POST
//! /api/environments, PATCH /api/collections/{id}), with the same refusals and
//! texts, and write the audit rows Go writes. They change nothing else: no
//! environment or collection is created, renamed or looked up.
//!
//! They are not part of the server: `app::router` does not mount them, and only
//! `examples/probe_server.rs` and the tests do.

use std::net::SocketAddr;

use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, Method, StatusCode},
    response::Response,
    routing::any,
};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;

use super::audit::{self, AuditEntry, AuditedFlag};
use super::body::{MAX_JSON_BODY, decode_json};
use super::errors::{http_error, write_json};
use super::guards::require_edit;
use super::identify::{Principal, identify, no_workspace_ok};
use super::mcp::mcp_audit_row;
use super::workspace::resolve_workspace;

/// The test routes, to merge into a router that has the pool.
pub fn router(pool: PgPool) -> Router {
    Router::new()
        .route("/api/me", any(handle))
        .route("/api/environments", any(handle))
        .route("/api/collections/{id}", any(handle))
        .with_state(pool)
}

/// Go's authenticate: who is calling and in which workspace, or the refusal.
async fn authenticate(
    pool: &PgPool,
    headers: &HeaderMap,
    method: &Method,
    path: &str,
) -> Result<Principal, Response> {
    let mut p = identify(pool, headers, method, path)
        .await
        .map_err(|(s, m)| http_error(s, &m))?;
    if p.kind == "token" {
        return Err(http_error(
            StatusCode::FORBIDDEN,
            "Admin tokens work only with /api/admin and /scim/v2",
        ));
    }
    resolve_workspace(pool, &mut p, headers, no_workspace_ok(path))
        .await
        .map_err(|(s, m)| http_error(s, &m))?;
    Ok(p)
}

async fn handle(State(pool): State<PgPool>, req: Request) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let headers = req.headers().clone();
    let p = match authenticate(&pool, &headers, &method, &path).await {
        Ok(p) => p,
        Err(res) => return res,
    };
    let remote = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.to_string())
        .unwrap_or_default();
    let user_agent = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let audited: AuditedFlag = Default::default();
    let ctx = Ctx {
        pool: &pool,
        p: &p,
        audited: &audited,
        remote: &remote,
        user_agent: &user_agent,
    };
    let res = dispatch(&ctx, &method, &path, req.into_body()).await;
    // Go's auditMCP: a change through MCP that the handler did not audit.
    if let Some(row) = mcp_audit_row(
        audited.load(std::sync::atomic::Ordering::SeqCst),
        method.as_str(),
        &path,
        res.status(),
        &p,
    ) {
        audit::write(&pool, None, Some(&p), &remote, &user_agent, row).await;
    }
    res
}

struct Ctx<'a> {
    pool: &'a PgPool,
    p: &'a Principal,
    audited: &'a AuditedFlag,
    remote: &'a str,
    user_agent: &'a str,
}

async fn dispatch(c: &Ctx<'_>, method: &Method, path: &str, body: Body) -> Response {
    match (method, path) {
        (&Method::GET, "/api/me") => me(c.p),
        (&Method::POST, "/api/environments") => create_environment(c, body).await,
        (&Method::PATCH, p) if p.starts_with("/api/collections/") => {
            rename_collection(c, body).await
        }
        _ => http_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
    }
}

fn me(p: &Principal) -> Response {
    write_json(
        StatusCode::OK,
        &json!({
            "id": p.user_id, "email": p.email, "name": p.name, "username": p.username,
            "roles": p.roles, "groups": p.groups, "prefs": p.prefs,
            "workspaceId": p.workspace_id, "memberRole": p.member_role,
            "canEdit": p.can_edit(), "isAdmin": p.is_admin,
        }),
    )
}

async fn read(body: Body) -> Result<Vec<u8>, Response> {
    // Over the limit is Go's 413; decode_json words it.
    axum::body::to_bytes(body, MAX_JSON_BODY + 1)
        .await
        .map(|b| b.to_vec())
        .map_err(|_| {
            http_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                &format!(
                    "The request is too large: it can be up to {} MB",
                    MAX_JSON_BODY >> 20
                ),
            )
        })
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Named {
    name: String,
}

/// Go's createEnvironment up to the insert: edit rights, a name, then the audit row.
async fn create_environment(c: &Ctx<'_>, body: Body) -> Response {
    if let Err((s, m)) = require_edit(c.p) {
        return http_error(s, &m);
    }
    let bytes = match read(body).await {
        Ok(b) => b,
        Err(res) => return res,
    };
    let input: Named = match decode_json(&bytes, MAX_JSON_BODY) {
        Ok(v) => v,
        Err((s, m)) => return http_error(s, &m),
    };
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return http_error(StatusCode::BAD_REQUEST, "Give the environment a name");
    }
    let id = uuid::Uuid::new_v4().to_string();
    audit::write(
        c.pool,
        Some(c.audited),
        Some(c.p),
        c.remote,
        c.user_agent,
        AuditEntry {
            action: "environment.created".into(),
            target_type: "environment".into(),
            target_id: id.clone(),
            target_label: name,
            workspace_id: c.p.workspace_id.clone(),
            ..Default::default()
        },
    )
    .await;
    write_json(StatusCode::CREATED, &json!({ "id": id }))
}

/// Go's renameCollection for a collection that is not there: edit rights, a
/// name, then 404 (no audit row from the handler).
async fn rename_collection(c: &Ctx<'_>, body: Body) -> Response {
    if let Err((s, m)) = require_edit(c.p) {
        return http_error(s, &m);
    }
    let bytes = match read(body).await {
        Ok(b) => b,
        Err(res) => return res,
    };
    let input: Named = match decode_json(&bytes, MAX_JSON_BODY) {
        Ok(v) => v,
        Err((s, m)) => return http_error(s, &m),
    };
    if input.name.trim().is_empty() {
        return http_error(StatusCode::BAD_REQUEST, "Give the collection a name");
    }
    http_error(StatusCode::NOT_FOUND, "Collection not found")
}
