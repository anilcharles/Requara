//! The audit writer (internal/api/audit.go audit): one row per event in
//! audit_events. A write error is logged and never fails the request.

use std::net::IpAddr;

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

/// The host part of a peer address ("10.0.0.1:443" -> "10.0.0.1"), as Go's net.SplitHostPort.
pub fn host_of(remote_addr: &str) -> String {
    if let Ok(sa) = remote_addr.parse::<std::net::SocketAddr>() {
        return sa.ip().to_string();
    }
    if let Ok(ip) = remote_addr.trim_matches(['[', ']']).parse::<IpAddr>() {
        return ip.to_string();
    }
    remote_addr.to_string()
}

/// Writes one audit row. The actor comes from the principal unless the entry sets one.
pub async fn write(
    pool: &PgPool,
    p: Option<&Principal>,
    remote_addr: &str,
    user_agent: &str,
    mut e: AuditEntry,
) {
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
    let details =
        serde_json::to_string(&build_details(e.details, p)).unwrap_or_else(|_| "{}".into());
    let workspace: Option<String> = (!e.workspace_id.is_empty()).then_some(e.workspace_id);
    let ip = host_of(remote_addr);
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
    .bind(ip)
    .bind(user_agent)
    .bind(details)
    .execute(pool)
    .await;
    if let Err(err) = res {
        tracing::error!(action = %e.action, error = %err, "audit log write failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_strips_the_port_as_split_host_port_does() {
        assert_eq!(host_of("10.0.0.1:443"), "10.0.0.1");
        assert_eq!(host_of("[::1]:8080"), "::1");
        assert_eq!(host_of("pipe"), "pipe");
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
