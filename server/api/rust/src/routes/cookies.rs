//! The caller's cookie jar (internal/api/collections.go: loadCookies, saveCookies, listCookies,
//! deleteCookies): sends put cookies in it and later sends get them back.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    Router,
    extract::{ConnectInfo, RawQuery, State},
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{MethodFilter, on},
};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Map, json};
use sqlx::{PgPool, Row};

use super::admin::query_get;
use super::{AppState, authenticate, go_time, remote_addr, user_agent};
use crate::http::{
    audit::{self, AuditEntry},
    errors::{server_error, write_json},
    identify::Principal,
};
use crate::runner::{body::Cookie, spec::SpecCookie};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new().route(
        "/api/cookies",
        on(MethodFilter::GET, list_cookies).on(MethodFilter::DELETE, delete_cookies),
    )
}

/// The cookies a send of this person in this workspace may carry: the ones that have not
/// expired. None when they can't be read, and the send then goes without them, as in Go.
pub async fn load_cookies(pool: &PgPool, p: &Principal) -> Vec<SpecCookie> {
    let rows = sqlx::query(
        "SELECT domain, path, name, value,
                to_char(expires AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US'), secure, http_only
         FROM cookies WHERE workspace_id=$1::uuid AND user_id=$2 AND (expires IS NULL OR expires > now())",
    )
    .bind(&p.workspace_id)
    .bind(&p.user_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    rows.iter()
        .map(|r| SpecCookie {
            domain: r.get(0),
            path: r.get(1),
            name: r.get(2),
            value: r.get(3),
            expires: r.get::<Option<String>, _>(4).map(|t| go_time(&t)),
            secure: r.get(5),
            http_only: r.get(6),
        })
        .collect()
}

/// Keeps the cookies an answer set, with their real values; one that has expired leaves the jar.
pub async fn save_cookies(pool: &PgPool, p: &Principal, cookies: &[Cookie]) {
    for c in cookies {
        if c.expires.is_some_and(|t: DateTime<Utc>| t < Utc::now()) {
            let _ = sqlx::query(
                "DELETE FROM cookies WHERE workspace_id=$1::uuid AND user_id=$2 AND domain=$3 AND path=$4 AND name=$5",
            )
            .bind(&p.workspace_id)
            .bind(&p.user_id)
            .bind(&c.domain)
            .bind(&c.path)
            .bind(&c.name)
            .execute(pool)
            .await;
            continue;
        }
        let _ = sqlx::query(
            "INSERT INTO cookies (workspace_id, user_id, domain, path, name, value, expires, secure, http_only)
             VALUES ($1::uuid,$2,$3,$4,$5,$6,$7::text::timestamptz,$8,$9)
             ON CONFLICT (workspace_id, user_id, domain, path, name) DO UPDATE SET value=$6, expires=$7::text::timestamptz, secure=$8, http_only=$9",
        )
        .bind(&p.workspace_id)
        .bind(&p.user_id)
        .bind(&c.domain)
        .bind(&c.path)
        .bind(&c.name)
        .bind(&c.value)
        .bind(
            c.expires
                .map(|t| t.to_rfc3339_opts(SecondsFormat::Micros, true)),
        )
        .bind(c.secure)
        .bind(c.http_only)
        .execute(pool)
        .await;
    }
}

async fn list_cookies(
    State(s): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let p = match authenticate(&s.pool, &method, uri.path(), &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    write_json(StatusCode::OK, &load_cookies(&s.pool, &p).await)
}

/// Removes one cookie (?domain=&path=&name=), a domain's, or all.
async fn delete_cookies(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    RawQuery(query): RawQuery,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let p = match authenticate(&s.pool, &method, uri.path(), &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    let [domain, path, name] = ["domain", "path", "name"].map(|k| query_get(&query, k));
    let res = sqlx::query(
        "DELETE FROM cookies WHERE workspace_id=$1::uuid AND user_id=$2
           AND ($3 = '' OR domain = $3) AND ($4 = '' OR path = $4) AND ($5 = '' OR name = $5)",
    )
    .bind(&p.workspace_id)
    .bind(&p.user_id)
    .bind(&domain)
    .bind(&path)
    .bind(&name)
    .execute(&s.pool)
    .await;
    let n = match res {
        Err(e) => return server_error(&e),
        Ok(r) => r.rows_affected(),
    };
    if n > 0 {
        // Which cookies, never their values.
        let mut details = Map::new();
        if domain.is_empty() && path.is_empty() && name.is_empty() {
            details.insert("all".into(), json!(true));
        }
        details.insert("count".into(), json!(n));
        details.insert("domain".into(), json!(domain));
        details.insert("name".into(), json!(name));
        details.insert("path".into(), json!(path));
        let entry = AuditEntry {
            action: "cookies.deleted".into(),
            target_type: "cookie".into(),
            target_label: name,
            workspace_id: p.workspace_id.clone(),
            details,
            ..Default::default()
        };
        audit::write(
            &s.pool,
            None,
            Some(&p),
            &remote_addr(&headers, Some(peer)),
            &user_agent(&headers),
            entry,
        )
        .await;
    }
    StatusCode::NO_CONTENT.into_response()
}
