//! The audit log for admins (internal/api/audit.go): GET /api/admin/audit (a page of events)
//! and GET /api/admin/audit.csv (the filtered log as CSV). The writer is http/audit.rs.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    Router,
    extract::{ConnectInfo, RawQuery, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    response::Response,
    routing::{MethodFilter, on},
};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::{Row, postgres::PgRow};

use super::AppState;
use super::admin::{admin_call, deep_sorted, query_get, smap, ts, tsv};
use crate::http::{
    audit::AuditEntry,
    errors::{server_error, write_json},
};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/admin/audit", on(MethodFilter::GET, list))
        .route("/api/admin/audit.csv", on(MethodFilter::GET, export))
}

/// One bound value of the filter.
enum Arg {
    Text(String),
    Int(i64),
}

/// Go's auditQuery: ?action=&actor=&outcome=&q=&from=&to=&before= as SQL and its arguments.
fn audit_query(raw: &Option<String>) -> (String, Vec<Arg>) {
    let mut wh: Vec<String> = vec!["true".into()];
    let mut args: Vec<Arg> = Vec::new();
    let mut arg = |a: Arg, cast: &str| -> String {
        args.push(a);
        format!("${}{cast}", args.len())
    };
    let v = query_get(raw, "action");
    if !v.is_empty() {
        if v.ends_with('.') {
            // A whole area: "auth."
            let n = arg(Arg::Text(format!("{v}%")), "");
            wh.push(format!("action LIKE {n}"));
        } else {
            let n = arg(Arg::Text(v), "");
            wh.push(format!("action = {n}"));
        }
    }
    let v = query_get(raw, "outcome");
    if v == "success" || v == "failure" {
        let n = arg(Arg::Text(v), "");
        wh.push(format!("outcome = {n}"));
    }
    let v = query_get(raw, "actor");
    if !v.is_empty() {
        let a = arg(Arg::Text(v.clone()), "");
        let b = arg(Arg::Text(format!("%{v}%")), "");
        wh.push(format!("(actor_id = {a} OR actor_label ILIKE {b})"));
    }
    let v = query_get(raw, "q");
    if !v.is_empty() {
        let n = arg(Arg::Text(format!("%{v}%")), "");
        wh.push(format!(
            "(actor_label ILIKE {n} OR target_label ILIKE {n} OR action ILIKE {n} OR details::text ILIKE {n})"
        ));
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(&query_get(raw, "from")) {
        let n = arg(
            Arg::Text(t.to_rfc3339_opts(SecondsFormat::Nanos, true)),
            "::timestamptz",
        );
        wh.push(format!("at >= {n}"));
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(&query_get(raw, "to")) {
        let n = arg(
            Arg::Text(t.to_rfc3339_opts(SecondsFormat::Nanos, true)),
            "::timestamptz",
        );
        wh.push(format!("at < {n}"));
    }
    if let Ok(v) = query_get(raw, "before").parse::<i64>() {
        let n = arg(Arg::Int(v), "");
        wh.push(format!("id < {n}"));
    }
    (wh.join(" AND "), args)
}

fn bind_all<'q>(
    mut q: sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>,
    args: &'q [Arg],
) -> sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments> {
    for a in args {
        q = match a {
            Arg::Text(t) => q.bind(t.as_str()),
            Arg::Int(i) => q.bind(*i),
        };
    }
    q
}

#[derive(Serialize)]
struct Event {
    id: i64,
    at: String,
    #[serde(rename = "actorKind")]
    actor_kind: String,
    #[serde(rename = "actorId")]
    actor_id: String,
    #[serde(rename = "actorLabel")]
    actor_label: String,
    action: String,
    outcome: String,
    #[serde(rename = "targetType")]
    target_type: String,
    #[serde(rename = "targetId")]
    target_id: String,
    #[serde(rename = "targetLabel")]
    target_label: String,
    #[serde(rename = "workspaceId")]
    workspace_id: Option<String>,
    ip: String,
    #[serde(rename = "userAgent")]
    user_agent: String,
    details: Value,
}

fn event_from(r: &PgRow) -> Result<Event, sqlx::Error> {
    let details: String = r.try_get("details")?;
    // Go decodes into map[string]any: a JSON null is a nil map, which it writes as null.
    let details = serde_json::from_str::<Value>(&details).unwrap_or(Value::Null);
    Ok(Event {
        id: r.try_get("id")?,
        at: tsv(r, "at")?,
        actor_kind: r.try_get("actor_kind")?,
        actor_id: r.try_get("actor_id")?,
        actor_label: r.try_get("actor_label")?,
        action: r.try_get("action")?,
        outcome: r.try_get("outcome")?,
        target_type: r.try_get("target_type")?,
        target_id: r.try_get("target_id")?,
        target_label: r.try_get("target_label")?,
        workspace_id: r.try_get("workspace_id")?,
        ip: r.try_get("ip")?,
        user_agent: r.try_get("user_agent")?,
        details: deep_sorted(details),
    })
}

async fn list(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    if let Err(r) = admin_call(&s, &method, &uri, &headers, peer).await {
        return r;
    }
    let (wh, args) = audit_query(&raw);
    let limit = match query_get(&raw, "limit").parse::<i64>() {
        Ok(n) if (1..=500).contains(&n) => n,
        _ => 100,
    };
    let sql = format!(
        "SELECT id, {} AS at, actor_kind, actor_id, actor_label, action, outcome, target_type, target_id, target_label,
                workspace_id::text AS workspace_id, ip, user_agent, details::text AS details
         FROM audit_events WHERE {wh} ORDER BY id DESC LIMIT {}",
        ts("at"),
        limit + 1
    );
    let rows = bind_all(sqlx::query(sqlx::AssertSqlSafe(sql)), &args)
        .fetch_all(&s.pool)
        .await;
    let mut out =
        match rows.and_then(|rows| rows.iter().map(event_from).collect::<Result<Vec<_>, _>>()) {
            Ok(o) => o,
            Err(e) => return server_error(&e),
        };
    let more = out.len() as i64 > limit;
    out.truncate(limit as usize);
    write_json(
        StatusCode::OK,
        &smap(vec![
            ("items", serde_json::to_value(&out).unwrap_or_default()),
            ("more", serde_json::json!(more)),
            (
                "retentionDays",
                serde_json::json!(s.admin.audit_retention_days),
            ),
        ]),
    )
}

/// Go's csvSafe: stops spreadsheet apps from running a cell as a formula.
fn csv_safe(v: &str) -> String {
    match v.bytes().next() {
        Some(b) if b"=+-@\t\r".contains(&b) => format!("'{v}"),
        _ => v.to_string(),
    }
}

/// encoding/csv's fieldNeedsQuotes, with a comma as the separator.
fn needs_quotes(f: &str) -> bool {
    if f.is_empty() {
        return false;
    }
    if f == "\\." {
        return true;
    }
    if f.contains(['\n', '\r', '"', ',']) {
        return true;
    }
    f.chars().next().is_some_and(char::is_whitespace)
}

fn csv_line(fields: &[String], out: &mut String) {
    for (i, f) in fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if needs_quotes(f) {
            out.push('"');
            out.push_str(&f.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(f);
        }
    }
    out.push('\n');
}

/// Streams the filtered log as CSV.
async fn export(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let call = match admin_call(&s, &method, &uri, &headers, peer).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let (wh, args) = audit_query(&raw);
    let sql = format!(
        "SELECT id, to_char(at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS at, actor_kind, actor_id, actor_label, action, outcome,
                target_type, target_id, target_label, COALESCE(workspace_id::text, '') AS workspace_id, ip, user_agent, details::text AS details
         FROM audit_events WHERE {wh} ORDER BY id DESC LIMIT 100000"
    );
    let rows = match bind_all(sqlx::query(sqlx::AssertSqlSafe(sql)), &args)
        .fetch_all(&s.pool)
        .await
    {
        Ok(r) => r,
        Err(e) => return server_error(&e),
    };
    let mut body = String::new();
    csv_line(
        &[
            "id",
            "time",
            "actor_kind",
            "actor_id",
            "actor",
            "action",
            "outcome",
            "target_type",
            "target_id",
            "target",
            "workspace_id",
            "ip",
            "user_agent",
            "details",
        ]
        .map(String::from),
        &mut body,
    );
    let cols = [
        "actor_kind",
        "actor_id",
        "actor_label",
        "action",
        "outcome",
        "target_type",
        "target_id",
        "target_label",
        "workspace_id",
        "ip",
        "user_agent",
        "details",
    ];
    for r in &rows {
        let mut rec: Vec<String> = Vec::with_capacity(14);
        let parsed = (|| -> Result<(), sqlx::Error> {
            rec.push(r.try_get::<i64, _>("id")?.to_string());
            rec.push(r.try_get::<String, _>("at")?);
            for c in cols {
                rec.push(r.try_get::<String, _>(c)?);
            }
            Ok(())
        })();
        if let Err(e) = parsed {
            tracing::error!(error = %e, "audit export");
            break;
        }
        let rec: Vec<String> = rec.iter().map(|v| csv_safe(v)).collect();
        csv_line(&rec, &mut body);
    }
    let stamp = Utc::now().format("%Y%m%d-%H%M%S");
    let mut e = AuditEntry {
        action: "audit.exported".into(),
        ..Default::default()
    };
    e.details.insert(
        "filter".into(),
        Value::String(raw.clone().unwrap_or_default()),
    );
    call.audit(&s, e).await;
    let mut resp = Response::new(axum::body::Body::from(body));
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!(
        "attachment; filename=\"requara-audit-{stamp}.csv\""
    )) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(s: &str) -> Option<String> {
        Some(s.to_string())
    }

    #[test]
    fn no_filter_is_true() {
        let (wh, args) = audit_query(&None);
        assert_eq!(wh, "true");
        assert!(args.is_empty());
    }

    #[test]
    fn an_action_ending_in_a_dot_is_a_whole_area() {
        let (wh, _) = audit_query(&q("action=auth."));
        assert_eq!(wh, "true AND action LIKE $1");
        let (wh, _) = audit_query(&q("action=auth.signin"));
        assert_eq!(wh, "true AND action = $1");
    }

    #[test]
    fn outcome_takes_only_success_or_failure() {
        assert_eq!(audit_query(&q("outcome=maybe")).0, "true");
        assert_eq!(
            audit_query(&q("outcome=failure")).0,
            "true AND outcome = $1"
        );
    }

    #[test]
    fn actor_and_search_filters_number_their_arguments_in_order() {
        let (wh, args) = audit_query(&q("actor=ana&q=x&before=7"));
        assert_eq!(
            wh,
            "true AND (actor_id = $1 OR actor_label ILIKE $2) AND (actor_label ILIKE $3 OR target_label ILIKE $3 OR action ILIKE $3 OR details::text ILIKE $3) AND id < $4"
        );
        assert_eq!(args.len(), 4);
    }

    #[test]
    fn times_need_rfc3339() {
        assert_eq!(audit_query(&q("from=yesterday")).0, "true");
        assert_eq!(
            audit_query(&q("from=2026-12-01T00:00:00Z&to=2026-12-02T00:00:00Z")).0,
            "true AND at >= $1::timestamptz AND at < $2::timestamptz"
        );
    }

    #[test]
    fn formula_cells_get_a_quote() {
        assert_eq!(csv_safe("=1+1"), "'=1+1");
        assert_eq!(csv_safe("-5"), "'-5");
        assert_eq!(csv_safe("plain"), "plain");
        assert_eq!(csv_safe(""), "");
    }

    #[test]
    fn csv_quotes_as_go_does() {
        let mut out = String::new();
        csv_line(
            &[
                "a".into(),
                "b,c".into(),
                "say \"hi\"".into(),
                " lead".into(),
                "".into(),
            ],
            &mut out,
        );
        assert_eq!(out, "a,\"b,c\",\"say \"\"hi\"\"\",\" lead\",\n");
    }
}
