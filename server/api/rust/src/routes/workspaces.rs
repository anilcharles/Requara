//! Workspaces and their members (internal/api/workspaces.go, plus listWorkspaces, listMembers
//! and invite from account.go): list and create workspaces, the member list, invites, role
//! changes, leaving and removing people.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, Path, RawQuery, State},
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{MethodFilter, on},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, json};
use sqlx::Row;

use super::account::read_body;
use super::admin::{BAD_ROLE, create_workspace, keep_an_owner, load_settings};
use super::{AppState, authenticate, remote_addr, user_agent};
use crate::http::{
    audit::{self, AuditEntry},
    body::{MAX_JSON_BODY, decode_json},
    errors::{http_error, server_error, write_json},
    identify::Principal,
};
use crate::jobs::{args::KIND_EMAIL, queue};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/workspaces",
            on(MethodFilter::GET, list_workspaces).on(MethodFilter::POST, new_workspace),
        )
        .route("/api/members", on(MethodFilter::GET, list_members))
        .route(
            "/api/members/invite",
            on(MethodFilter::POST, invite).on(MethodFilter::DELETE, revoke_invite),
        )
        .route(
            "/api/members/{userId}",
            on(MethodFilter::PATCH, set_member).on(MethodFilter::DELETE, remove_member),
        )
}

fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

async fn audit_write(
    s: &AppState,
    p: &Principal,
    headers: &HeaderMap,
    peer: SocketAddr,
    mut e: AuditEntry,
) {
    e.workspace_id = p.workspace_id.clone();
    audit::write(
        &s.pool,
        None,
        Some(p),
        &remote_addr(headers, Some(peer)),
        &user_agent(headers),
        e,
    )
    .await;
}

fn entry(
    action: &str,
    ttype: &str,
    id: &str,
    label: &str,
    details: Map<String, serde_json::Value>,
) -> AuditEntry {
    AuditEntry {
        action: action.into(),
        target_type: ttype.into(),
        target_id: id.into(),
        target_label: label.into(),
        details,
        ..Default::default()
    }
}

macro_rules! session {
    ($s:expr, $method:expr, $uri:expr, $headers:expr) => {
        match authenticate(&$s.pool, &$method, $uri.path(), &$headers).await {
            Ok(p) => p,
            Err(r) => return r,
        }
    };
}

#[derive(Serialize)]
struct Ws {
    id: String,
    name: String,
    role: String,
}

async fn list_workspaces(
    State(s): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let p = session!(s, method, uri, headers);
    let rows = sqlx::query(
        "SELECT w.id::text, w.name, m.role FROM members m JOIN workspaces w ON w.id = m.workspace_id
         WHERE m.user_id=$1 ORDER BY w.name",
    )
    .bind(&p.user_id)
    .fetch_all(&s.pool)
    .await;
    match rows {
        Ok(rows) => {
            let out: Vec<Ws> = rows
                .iter()
                .map(|r| Ws {
                    id: r.get(0),
                    name: r.get(1),
                    role: r.get(2),
                })
                .collect();
            write_json(StatusCode::OK, &out)
        }
        Err(e) => server_error(&e),
    }
}

#[derive(Deserialize)]
struct NameIn {
    #[serde(default)]
    name: Option<String>,
}

async fn new_workspace(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let p = session!(s, method, uri, headers);
    if !load_settings(&s).await.allow_workspace_creation && !p.is_admin {
        return http_error(
            StatusCode::FORBIDDEN,
            "Your admin turned off creating workspaces. Ask them to make one for you.",
        );
    }
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let input: NameIn = match decode_json(&bytes, MAX_JSON_BODY) {
        Ok(v) => v,
        Err((st, m)) => return http_error(st, &m),
    };
    let name = input.name.unwrap_or_default().trim().to_string();
    if name.is_empty() || name.len() > 80 {
        return http_error(
            StatusCode::BAD_REQUEST,
            "Give the workspace a name (up to 80 characters)",
        );
    }
    let id = match create_workspace(&s, &name, false, &p.user_id).await {
        Ok(id) => id,
        Err(e) => return server_error(&e),
    };
    let mut e = entry("workspace.created", "workspace", &id, &name, Map::new());
    e.workspace_id = id.clone();
    audit::write(
        &s.pool,
        None,
        Some(&p),
        &remote_addr(&headers, Some(peer)),
        &user_agent(&headers),
        e,
    )
    .await;
    // Go encodes a map, so the keys are sorted.
    write_json(
        StatusCode::CREATED,
        &json!({"id": id, "name": name, "role": "owner"}),
    )
}

#[derive(Serialize)]
struct Member {
    #[serde(rename = "userId")]
    user_id: String,
    name: String,
    email: String,
    role: String,
    pending: bool,
}

async fn list_members(
    State(s): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let p = session!(s, method, uri, headers);
    let rows = sqlx::query(
        "SELECT u.id::text, u.name, u.email, m.role, false FROM members m JOIN users u ON u.id = m.user_id WHERE m.workspace_id::text=$1
         UNION ALL
         SELECT '', '', email, role, true FROM invites WHERE workspace_id::text=$1
         ORDER BY 5, 2",
    )
    .bind(&p.workspace_id)
    .fetch_all(&s.pool)
    .await;
    match rows {
        Ok(rows) => {
            let out: Vec<Member> = rows
                .iter()
                .map(|r| Member {
                    user_id: r.get(0),
                    name: r.get(1),
                    email: r.get(2),
                    role: r.get(3),
                    pending: r.get(4),
                })
                .collect();
            write_json(StatusCode::OK, &out)
        }
        Err(e) => server_error(&e),
    }
}

#[derive(Deserialize)]
struct InviteIn {
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    role: Option<String>,
}

async fn invite(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let p = session!(s, method, uri, headers);
    if p.member_role != "owner" {
        return http_error(
            StatusCode::FORBIDDEN,
            "Only workspace owners can invite people",
        );
    }
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let input: InviteIn = match decode_json(&bytes, MAX_JSON_BODY) {
        Ok(v) => v,
        Err((st, m)) => return http_error(st, &m),
    };
    let email = input.email.unwrap_or_default().trim().to_lowercase();
    let role = input.role.unwrap_or_default();
    if !email.contains('@') || !["owner", "editor", "viewer"].contains(&role.as_str()) {
        return http_error(
            StatusCode::BAD_REQUEST,
            "Enter an email and pick Owner, Can edit or Can view",
        );
    }
    let ws_name: String = sqlx::query_scalar("SELECT name FROM workspaces WHERE id::text=$1")
        .bind(&p.workspace_id)
        .fetch_optional(&s.pool)
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    let result: Result<(), Response> = async {
        let mut tx = s.pool.begin().await.map_err(|e| server_error(&e))?;
        sqlx::query(
            "INSERT INTO invites (workspace_id, email, role, invited_by) VALUES ($1::uuid,$2,$3,$4)
             ON CONFLICT (workspace_id, email) DO UPDATE SET role=$3",
        )
        .bind(&p.workspace_id)
        .bind(&email)
        .bind(&role)
        .bind(&p.user_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| server_error(&e))?;
        let mail = crate::jobs::EmailArgs {
            to: email.clone(),
            subject: format!("{} invited you to {} on Requara", p.name, ws_name),
            body: format!(
                "{} invited you to the {} workspace on Requara.\n\nSign in with your work account: {}/signin\n",
                p.name, ws_name, s.frontend_url
            ),
        };
        queue::insert(&mut *tx, KIND_EMAIL, &mail)
            .await
            .map_err(|e| server_error(&format!("{e:#}")))?;
        tx.commit().await.map_err(|e| server_error(&e))
    }
    .await;
    if let Err(r) = result {
        return r;
    }
    let mut d = Map::new();
    d.insert("role".into(), json!(role));
    d.insert("workspace".into(), json!(ws_name));
    audit_write(
        &s,
        &p,
        &headers,
        peer,
        entry("invite.created", "invite", "", &email, d),
    )
    .await;
    no_content()
}

async fn revoke_invite(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let p = session!(s, method, uri, headers);
    if p.member_role != "owner" {
        return http_error(
            StatusCode::FORBIDDEN,
            "Only workspace owners can cancel invites",
        );
    }
    let email = url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes())
        .find(|(k, _)| k == "email")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
        .to_lowercase();
    let res =
        sqlx::query("DELETE FROM invites WHERE workspace_id::text = $1 AND lower(email) = $2")
            .bind(&p.workspace_id)
            .bind(&email)
            .execute(&s.pool)
            .await;
    match res {
        Err(e) => return server_error(&e),
        Ok(r) if r.rows_affected() == 0 => {
            return http_error(
                StatusCode::NOT_FOUND,
                &format!("No pending invite for {email}"),
            );
        }
        Ok(_) => {}
    }
    audit_write(
        &s,
        &p,
        &headers,
        peer,
        entry("invite.revoked", "invite", "", &email, Map::new()),
    )
    .await;
    no_content()
}

#[derive(Deserialize)]
struct RoleIn {
    #[serde(default)]
    role: Option<String>,
}

async fn set_member(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(uid): Path<String>,
    body: Body,
) -> Response {
    let p = session!(s, method, uri, headers);
    if p.member_role != "owner" {
        return http_error(
            StatusCode::FORBIDDEN,
            "Only workspace owners can change roles",
        );
    }
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let input: RoleIn = match decode_json(&bytes, MAX_JSON_BODY) {
        Ok(v) => v,
        Err((st, m)) => return http_error(st, &m),
    };
    let role = input.role.unwrap_or_default();
    let email: Option<String> = sqlx::query_scalar(
        "SELECT u.email FROM members m JOIN users u ON u.id = m.user_id WHERE m.workspace_id::text = $1 AND m.user_id::text = $2",
    )
    .bind(&p.workspace_id)
    .bind(&uid)
    .fetch_optional(&s.pool)
    .await
    .ok()
    .flatten();
    let Some(email) = email else {
        return http_error(StatusCode::NOT_FOUND, "Not a member of this workspace");
    };
    if !["owner", "editor", "viewer"].contains(&role.as_str()) {
        return http_error(StatusCode::BAD_REQUEST, BAD_ROLE);
    }
    if role != "owner"
        && let Err(m) = keep_an_owner(&s, &p.workspace_id, &uid).await
    {
        return http_error(StatusCode::BAD_REQUEST, m);
    }
    if let Err(e) = sqlx::query(
        "INSERT INTO members (workspace_id, user_id, role) VALUES ($1::uuid, $2, $3)
         ON CONFLICT (workspace_id, user_id) DO UPDATE SET role = $3",
    )
    .bind(&p.workspace_id)
    .bind(&uid)
    .bind(&role)
    .execute(&s.pool)
    .await
    {
        return server_error(&e);
    }
    let mut d = Map::new();
    d.insert("role".into(), json!(role));
    audit_write(
        &s,
        &p,
        &headers,
        peer,
        entry("member.role_set", "user", &uid, &email, d),
    )
    .await;
    no_content()
}

async fn remove_member(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(uid): Path<String>,
) -> Response {
    let p = session!(s, method, uri, headers);
    if uid != p.user_id && p.member_role != "owner" {
        return http_error(
            StatusCode::FORBIDDEN,
            "Only workspace owners can remove people",
        );
    }
    if let Err(m) = keep_an_owner(&s, &p.workspace_id, &uid).await {
        return http_error(StatusCode::BAD_REQUEST, m);
    }
    let email: Option<String> = sqlx::query_scalar(
        "DELETE FROM members m USING users u WHERE m.workspace_id::text = $1 AND m.user_id::text = $2 AND u.id = m.user_id
         RETURNING u.email",
    )
    .bind(&p.workspace_id)
    .bind(&uid)
    .fetch_optional(&s.pool)
    .await
    .ok()
    .flatten();
    let Some(email) = email else {
        return http_error(StatusCode::NOT_FOUND, "Not a member of this workspace");
    };
    let action = if uid == p.user_id {
        "member.left"
    } else {
        "member.removed"
    };
    audit_write(
        &s,
        &p,
        &headers,
        peer,
        entry(action, "user", &uid, &email, Map::new()),
    )
    .await;
    no_content()
}
