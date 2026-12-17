//! The audit writer (internal/api/audit.go audit): one row per event in
//! audit_events. A write error is logged and never fails the request.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use serde_json::{Map, Value};
use sqlx::PgPool;

use super::identify::Principal;

/// One event (Go's auditEntry without the internal sideRecord flag).
#[derive(Debug, Clone, Default)]
pub struct AuditEntry {
    /// area.verb, e.g. auth.signin, user.disabled.
    pub action: String,
    /// "success" (default) or "failure".
    pub outcome: String,
    /// Set for sign-ins, SCIM and the system; otherwise taken from the principal.
    pub actor_kind: String,
    pub actor_id: String,
    pub actor_label: String,
    pub target_type: String,
    pub target_id: String,
    pub target_label: String,
    pub workspace_id: String,
    pub details: Map<String, Value>,
    /// A row written along the way (a script's variable changes during a send
    /// or run) that doesn't stand for the call itself: it does not mark the
    /// call as audited.
    pub side_record: bool,
}

/// Set in a request's extensions when the handler wrote the call's own audit
/// row (Go's auditedKey). auditMCP reads it to decide whether to write one.
pub type AuditedFlag = Arc<AtomicBool>;

/// Marks the call as audited, unless the row is a side record.
pub fn mark(flag: Option<&AuditedFlag>, e: &AuditEntry) {
    if e.side_record {
        return;
    }
    super::mcp::mark_audited();
    if let Some(flag) = flag {
        flag.store(true, Ordering::SeqCst);
    }
}

/// The details as Go writes them: the entry's own, then apiKeyId, client and
/// (for a monitor run) source and monitorId, each only when not already set.
pub fn build_details(mut details: Map<String, Value>, p: Option<&Principal>) -> Map<String, Value> {
    if let Some(p) = p {
        if !p.key_id.is_empty() {
            details
                .entry("apiKeyId")
                .or_insert_with(|| Value::String(p.key_id.clone()));
        }
        if !p.client.is_empty() {
            details
                .entry("client")
                .or_insert_with(|| Value::String(p.client.clone()));
        }
        if !p.monitor_id.is_empty() && !details.contains_key("source") {
            details.insert("source".into(), Value::String("monitor".into()));
            details.insert("monitorId".into(), Value::String(p.monitor_id.clone()));
        }
    }
    details
}

/// The host part of an address, as Go's net.SplitHostPort gives it: "host:port"
/// and "[v6]:port" lose the port, a bare IPv6 address (several colons, no
/// brackets) is kept whole, and a zone ("fe80::1%eth0") stays with its address.
pub fn host_of(addr: &str) -> String {
    if let Some(rest) = addr.strip_prefix('[') {
        return match rest.split_once(']') {
            Some((host, _)) => host.to_string(),
            None => addr.to_string(),
        };
    }
    if addr.matches(':').count() == 1 {
        return addr
            .split_once(':')
            .map(|(h, _)| h.to_string())
            .unwrap_or_default();
    }
    addr.to_string()
}

/// Writes one audit row. The actor comes from the principal unless the entry sets one.
/// The insert runs detached from the request, as Go's context.WithoutCancel does:
/// a client that hangs up after the change committed keeps its audit row.
pub async fn write(
    pool: &PgPool,
    audited: Option<&AuditedFlag>,
    p: Option<&Principal>,
    remote_addr: &str,
    user_agent: &str,
    e: AuditEntry,
) {
    write_many(pool, audited, p, remote_addr, user_agent, vec![e]).await;
}

/// Writes several rows in the order given, as Go's one s.audit after another does: one
/// detached task inserts them, so the rows get their ids in that order.
pub async fn write_many(
    pool: &PgPool,
    audited: Option<&AuditedFlag>,
    p: Option<&Principal>,
    remote_addr: &str,
    user_agent: &str,
    entries: Vec<AuditEntry>,
) {
    let mut rows = Vec::with_capacity(entries.len());
    for mut e in entries {
        mark(audited, &e);
        if e.outcome.is_empty() {
            e.outcome = "success".into();
        }
        if e.actor_kind.is_empty() {
            match p {
                Some(p) if p.kind == "token" => {
                    e.actor_kind = "token".into();
                    e.actor_id = p.token_id.clone();
                    e.actor_label = p.token_name.clone();
                }
                Some(p) => {
                    e.actor_kind = "user".into();
                    e.actor_id = p.user_id.clone();
                    e.actor_label = p.email.clone();
                }
                None => e.actor_kind = "system".into(),
            }
        }
        let details = serde_json::to_string(&build_details(std::mem::take(&mut e.details), p))
            .unwrap_or_else(|_| "{}".into());
        rows.push((e, details));
    }
    let ip = host_of(remote_addr);
    let pool = pool.clone();
    let user_agent = user_agent.to_string();
    tokio::spawn(async move {
        for (e, details) in rows {
            let workspace: Option<String> =
                (!e.workspace_id.is_empty()).then(|| e.workspace_id.clone());
            let res = sqlx::query(
                "INSERT INTO audit_events (actor_kind, actor_id, actor_label, action, outcome, target_type, target_id, target_label, workspace_id, ip, user_agent, details)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9::uuid,$10,$11,$12::jsonb)",
            )
            .bind(&e.actor_kind)
            .bind(&e.actor_id)
            .bind(&e.actor_label)
            .bind(&e.action)
            .bind(&e.outcome)
            .bind(&e.target_type)
            .bind(&e.target_id)
            .bind(&e.target_label)
            .bind(workspace)
            .bind(&ip)
            .bind(&user_agent)
            .bind(details)
            .execute(&pool)
            .await;
            if let Err(err) = res {
                tracing::error!(action = %e.action, error = %err, "audit log write failed");
            }
        }
    });
}

/// Go's callerClient: how the caller authenticated, for audit rows: mcp (requara-cli mcp),
/// desktop (an sd_ session token), web (the session cookie) or api (an API key used
/// directly). p is None on routes outside authenticate (sign-out); then the session cookie
/// stands for web.
pub fn caller_client(headers: &axum::http::HeaderMap, p: Option<&Principal>) -> String {
    let auth = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let bearer = auth.strip_prefix("Bearer ").unwrap_or(auth);
    if let Some(p) = p
        && !p.client.is_empty()
    {
        return p.client.clone();
    }
    if bearer.starts_with(super::identify::DESKTOP_TOKEN_PREFIX) {
        return "desktop".into();
    }
    if p.is_some_and(|p| p.session_hash.is_some()) {
        return "web".into();
    }
    if p.is_none()
        && super::identify::cookie_value(headers, super::identify::SESSION_COOKIE).is_some()
    {
        return "web".into();
    }
    "api".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_strips_the_port_as_split_host_port_does() {
        assert_eq!(host_of("10.0.0.1:443"), "10.0.0.1");
        assert_eq!(host_of("localhost:8080"), "localhost");
        assert_eq!(host_of("[::1]:8080"), "::1");
        assert_eq!(host_of("[fe80::1%eth0]:80"), "fe80::1%eth0");
        assert_eq!(host_of("2001:db8::1"), "2001:db8::1");
        assert_eq!(host_of("pipe"), "pipe");
    }

    /// Go's TestCallerClient (internal/api/caller_client_test.go).
    #[test]
    fn caller_client_names_how_the_caller_authenticated() {
        use axum::http::HeaderMap;
        let with = |name: &'static str, value: &str| {
            let mut h = HeaderMap::new();
            h.insert(name, value.parse().unwrap());
            h
        };
        let desktop = with("authorization", "Bearer sd_abc");
        let api_key = with("authorization", "Bearer rk_abc");
        let cookie = with("cookie", "requara_session=x");
        let session = Principal {
            session_hash: Some(vec![1]),
            ..Default::default()
        };
        let mcp = Principal {
            client: "mcp".into(),
            ..Default::default()
        };
        assert_eq!(caller_client(&api_key, Some(&mcp)), "mcp");
        assert_eq!(caller_client(&desktop, Some(&session)), "desktop");
        assert_eq!(caller_client(&cookie, Some(&session)), "web");
        assert_eq!(caller_client(&api_key, Some(&Principal::default())), "api");
        assert_eq!(caller_client(&desktop, None), "desktop");
        assert_eq!(caller_client(&cookie, None), "web");
    }

    #[test]
    fn a_side_record_does_not_mark_the_call_audited() {
        let flag: AuditedFlag = Arc::new(AtomicBool::new(false));
        mark(
            Some(&flag),
            &AuditEntry {
                side_record: true,
                ..Default::default()
            },
        );
        assert!(!flag.load(Ordering::SeqCst));
        mark(Some(&flag), &AuditEntry::default());
        assert!(flag.load(Ordering::SeqCst));
    }

    #[test]
    fn details_gain_api_key_client_and_monitor_marks_unless_set() {
        let p = Principal {
            key_id: "k1".into(),
            client: "mcp".into(),
            monitor_id: "m1".into(),
            ..Default::default()
        };
        let mut own = Map::new();
        own.insert("client".into(), Value::String("own".into()));
        let d = build_details(own, Some(&p));
        assert_eq!(d["apiKeyId"], "k1");
        assert_eq!(d["client"], "own");
        assert_eq!(d["source"], "monitor");
        assert_eq!(d["monitorId"], "m1");
    }
}
