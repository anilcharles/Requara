//! Go's auditMCP and mcpAction: the audit row for a change made through MCP
//! (client "mcp") when the handler wrote none of its own.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, atomic::Ordering};

use axum::{
    extract::{ConnectInfo, Request, State},
    http::{Method, StatusCode},
    middleware::Next,
    response::Response,
};
use serde_json::{Map, json};

use super::audit::{self, AuditEntry, AuditedFlag};
use super::identify::{Principal, is_mcp};
use super::mcpredact;
use crate::routes::{AppState, remote_addr, user_agent};

/// What [audit_layer] learns about the call it wraps: who authenticate let in, and whether
/// the handler wrote the call's own audit row.
#[derive(Default)]
struct Call {
    caller: Mutex<Option<Principal>>,
    audited: AuditedFlag,
}

tokio::task_local! {
    static CALL: Arc<Call>;
}

tokio::task_local! {
    static CHAT: ();
}

/// Runs a change that Ask Requara makes for the person who applied it: its audit rows say
/// client "chat". Only the server can say so; no header does.
pub async fn as_chat<F: Future>(f: F) -> F::Output {
    CHAT.scope((), f).await
}

pub fn in_chat() -> bool {
    CHAT.try_with(|_| ()).is_ok()
}

/// Called by authenticate once it has let p in. The first caller stays: the MCP layer's own
/// read of what a change replaces (mcpredact::stored_for) authenticates again, not as MCP.
pub fn let_in(p: &Principal) {
    let _ = CALL.try_with(|c| {
        if let Ok(mut caller) = c.caller.lock()
            && caller.is_none()
        {
            *caller = Some(p.clone());
        }
    });
}

/// Called by the audit writer for a row that stands for the call itself.
pub fn mark_audited() {
    let _ = CALL.try_with(|c| c.audited.store(true, Ordering::SeqCst));
}

/// Go's auditMCP and serveMCP, around every route, for a call that comes through MCP. A change
/// whose handler wrote no audit row of its own gets one when it failed, and always when it is a
/// send or a run. A call that authenticate refused, and one to a route that does not use it (the
/// admin API), gets none. Every JSON answer to a caller authenticate let in has the workspace's
/// secret values masked, and a change written back from a masked answer keeps what it did not
/// change (mcpredact, issue #980). A change the chat makes is audited the same way; it masks and
/// restores by itself (requara_ask::mask).
pub async fn audit_layer(
    State((s, routes)): State<(Arc<AppState>, mcpredact::Routes)>,
    req: Request,
    next: Next,
) -> Response {
    let chat = in_chat();
    if !chat && !is_mcp(req.headers()) {
        return next.run(req).await;
    }
    let method = req.method().clone();
    let write = method != Method::GET && method != Method::HEAD;
    let path = percent_encoding::percent_decode_str(req.uri().path())
        .decode_utf8_lossy()
        .into_owned();
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0);
    let (remote, ua) = (remote_addr(req.headers(), peer), user_agent(req.headers()));
    let call = Arc::new(Call::default());
    let res = CALL
        .scope(call.clone(), async {
            if chat {
                return next.run(req).await;
            }
            match mcpredact::unmask_write(&s, &routes, req).await {
                Ok(req) => next.run(req).await,
                Err(refused) => refused,
            }
        })
        .await;
    let caller = call.caller.lock().ok().and_then(|mut c| c.take());
    let Some(p) = caller else {
        return res;
    };
    if write
        && let Some(row) = mcp_audit_row(
            call.audited.load(Ordering::SeqCst),
            method.as_str(),
            &path,
            res.status(),
            &p,
        )
    {
        audit::write(&s.pool, None, Some(&p), &remote, &ua, row).await;
    }
    if chat {
        return res;
    }
    mcpredact::mask_answer(&s, &p, res).await
}

/// The audit names for a path: action, target type, target id, and whether
/// the call is audited even when it succeeds without a handler row.
#[derive(Debug, Clone, PartialEq)]
pub struct McpAction {
    pub action: String,
    pub target_type: String,
    pub id: String,
    pub call: bool,
}

fn act(action: String, target_type: &str, id: &str, call: bool) -> McpAction {
    McpAction {
        action,
        target_type: target_type.into(),
        id: id.into(),
        call,
    }
}

/// Go's mcpAction: the names the handlers use for an MCP call to path.
pub fn mcp_action(method: &str, path: &str, p: &Principal) -> McpAction {
    let trimmed = path.strip_prefix("/api/").unwrap_or(path).trim_matches('/');
    let parts: Vec<&str> = trimmed.split('/').collect();
    let n = parts.len();
    if parts[0] == "me" {
        let what = if n > 1 { parts[1] } else { "preferences" };
        return act(format!("account.{what}_changed"), "user", &p.user_id, false);
    }
    match (parts[0], n, method) {
        ("collections", 2, "PATCH") => {
            return act("collection.renamed".into(), "collection", parts[1], false);
        }
        ("members", 2, _) if parts[1] == "invite" => {
            return if method == "DELETE" {
                act("invite.revoked".into(), "invite", "", false)
            } else {
                act("invite.created".into(), "invite", "", false)
            };
        }
        ("members", 2, "PATCH") => return act("member.role_set".into(), "user", parts[1], false),
        ("members", 2, "DELETE") => {
            return if parts[1] == p.user_id {
                act("member.left".into(), "user", parts[1], false)
            } else {
                act("member.removed".into(), "user", parts[1], false)
            };
        }
        ("cookies", _, "DELETE") => return act("cookies.deleted".into(), "cookie", "", false),
        ("oauth2", 2, _) => {
            return act(
                format!("oauth2.{}_requested", parts[1]),
                "oauth2",
                "",
                false,
            );
        }
        _ => {}
    }
    let target_type = parts[0].strip_suffix('s').unwrap_or(parts[0]);
    let verb = match method {
        "POST" => "created",
        "PUT" | "PATCH" => "updated",
        "DELETE" => "deleted",
        _ => "",
    };
    if n == 2 && parts[1] == "import" {
        return act(format!("{target_type}.imported"), target_type, "", false);
    }
    let id = if n > 1 { parts[1] } else { "" };
    if n > 2 {
        match parts[2] {
            "send" => return act(format!("{target_type}.sent"), target_type, id, true),
            "run" => return act(format!("{target_type}.run"), target_type, id, true),
            "variables" => {
                return act(
                    format!("{target_type}.variables_changed"),
                    target_type,
                    id,
                    false,
                );
            }
            "examples" => return act("example.created".into(), "example", "", false),
            "publish" => return act(format!("{target_type}.published"), target_type, id, false),
            "discard" => return act(format!("{target_type}.discarded"), target_type, id, false),
            "operation" => {
                return act(
                    format!("{target_type}.operation_updated"),
                    target_type,
                    id,
                    false,
                );
            }
            _ => {}
        }
    }
    act(format!("{target_type}.{verb}"), target_type, id, false)
}

/// Go's auditMCP, after the handler has run: the row to write for an MCP
/// change, or None. audited is true when the handler wrote the call's own row.
/// A write that succeeded without a row of its own (deleting a missing id,
/// changing preferences) adds none, as for any other client.
pub fn mcp_audit_row(
    audited: bool,
    method: &str,
    path: &str,
    status: StatusCode,
    p: &Principal,
) -> Option<AuditEntry> {
    if audited || p.client.is_empty() || method == "GET" || method == "HEAD" {
        return None;
    }
    let a = mcp_action(method, path, p);
    let failed = status.as_u16() >= 400;
    if !failed && !a.call {
        return None;
    }
    let mut details = Map::new();
    details.insert("client".into(), json!(p.client));
    details.insert("method".into(), json!(method));
    details.insert("path".into(), json!(path));
    details.insert("status".into(), json!(status.as_u16()));
    Some(AuditEntry {
        action: a.action,
        outcome: if failed { "failure" } else { "success" }.into(),
        target_type: a.target_type,
        target_id: a.id,
        workspace_id: p.workspace_id.clone(),
        details,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user() -> Principal {
        Principal {
            kind: "user".into(),
            user_id: "u1".into(),
            workspace_id: "w1".into(),
            client: "mcp".into(),
            ..Default::default()
        }
    }

    #[test]
    fn send_and_run_are_audited_on_success() {
        let a = mcp_action("POST", "/api/requests/r9/send", &user());
        assert_eq!(
            a,
            McpAction {
                action: "request.sent".into(),
                target_type: "request".into(),
                id: "r9".into(),
                call: true
            }
        );
        assert!(mcp_action("POST", "/api/collections/c1/run", &user()).call);
    }

    #[test]
    fn named_paths_keep_their_handler_names() {
        assert_eq!(
            mcp_action("PATCH", "/api/collections/c1", &user()).action,
            "collection.renamed"
        );
        assert_eq!(
            mcp_action("POST", "/api/members/invite", &user()).action,
            "invite.created"
        );
        assert_eq!(
            mcp_action("DELETE", "/api/members/u1", &user()).action,
            "member.left"
        );
        assert_eq!(
            mcp_action("DELETE", "/api/members/u2", &user()).action,
            "member.removed"
        );
        assert_eq!(
            mcp_action("POST", "/api/oauth2/token", &user()).action,
            "oauth2.token_requested"
        );
    }

    #[test]
    fn me_paths_name_the_account() {
        let a = mcp_action("PATCH", "/api/me/preferences", &user());
        assert_eq!(a.action, "account.preferences_changed");
        assert_eq!(a.target_type, "user");
        assert_eq!(a.id, "u1");
    }

    #[test]
    fn a_plain_write_gets_a_verb_name() {
        assert_eq!(
            mcp_action("DELETE", "/api/environments/e1", &user()).action,
            "environment.deleted"
        );
    }

    #[test]
    fn a_handler_row_or_a_plain_success_adds_no_row() {
        let p = user();
        assert!(mcp_audit_row(true, "POST", "/api/requests/r1/send", StatusCode::OK, &p).is_none());
        assert!(mcp_audit_row(false, "PATCH", "/api/me/preferences", StatusCode::OK, &p).is_none());
        assert!(mcp_audit_row(false, "GET", "/api/requests/r1/send", StatusCode::OK, &p).is_none());
    }

    #[test]
    fn a_failed_write_gets_a_failure_row() {
        let row = mcp_audit_row(
            false,
            "PATCH",
            "/api/collections/c1",
            StatusCode::BAD_REQUEST,
            &user(),
        )
        .unwrap();
        assert_eq!(row.action, "collection.renamed");
        assert_eq!(row.outcome, "failure");
        assert_eq!(row.details["status"], json!(400));
        assert_eq!(row.details["client"], json!("mcp"));
    }
}
