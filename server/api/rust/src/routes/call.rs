//! What the data route groups (collections, requests, APIs and the runner's routes) share: one
//! call's caller, workspace, path, query and body, and its audit writer. The audit row Go's
//! auditMCP adds is not written here: a layer around the routes does that.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    body::{Body, Bytes},
    extract::{ConnectInfo, MatchedPath, Request},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{MethodFilter, MethodRouter},
};
use serde::de::DeserializeOwned;

use super::{AppState, authenticate, remote_addr, user_agent};
use crate::http::{
    audit::{self, AuditEntry},
    body::{MAX_JSON_BODY, decode_json},
    errors::http_error,
    guards,
    identify::Principal,
};

pub struct Call {
    pub s: Arc<AppState>,
    pub p: Principal,
    pub method: Method,
    pub path: String,
    pub query: String,
    pub headers: HeaderMap,
    pub remote: String,
    pub ua: String,
    /// The route's pattern, e.g. /api/requests/{id}.
    pattern: String,
    // A Body is not Sync, and a handler holds &Call across an await.
    body: std::sync::Mutex<Option<Body>>,
}

impl Call {
    /// Go's chi.URLParam: the path segment as it was sent, not unescaped. (Go's own urlParam,
    /// which unescapes, is http::params::url_param; only the user id routes use it.)
    pub fn param(&self, name: &str) -> String {
        param_of(&self.pattern, &self.path, name)
    }

    /// Go's r.URL.Query().Get(name).
    pub fn q(&self, name: &str) -> String {
        query_get(&self.query, name)
    }

    /// The body, to be read as it comes. It can be taken once.
    pub fn take_body(&mut self) -> Body {
        self.body
            .get_mut()
            .ok()
            .and_then(|b| b.take())
            .unwrap_or_else(Body::empty)
    }

    /// Go's readJSON: the body decoded, or the answer to send.
    pub async fn json<T: DeserializeOwned>(&mut self) -> Result<T, Response> {
        self.json_limit(MAX_JSON_BODY).await
    }

    /// Go's readJSONLimit.
    pub async fn json_limit<T: DeserializeOwned>(&mut self, max: usize) -> Result<T, Response> {
        let bytes = self.bytes_limit(max).await?;
        decode_json(&bytes, max).map_err(|(s, m)| http_error(s, &m))
    }

    /// The body as it arrived, of at most max bytes. A body over max, or cut short, is Go's
    /// refusal.
    pub async fn bytes_limit(&mut self, max: usize) -> Result<Bytes, Response> {
        let body = self
            .body
            .get_mut()
            .ok()
            .and_then(|b| b.take())
            .unwrap_or_else(Body::empty);
        axum::body::to_bytes(body, max).await.map_err(|e| {
            let mut text = e.to_string();
            let mut src = std::error::Error::source(&e);
            while let Some(s) = src {
                text.push_str(&s.to_string());
                src = s.source();
            }
            if text.contains("length limit") {
                http_error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    &format!("The request is too large: it can be up to {} MB", max >> 20),
                )
            } else {
                http_error(
                    StatusCode::BAD_REQUEST,
                    "The request was cut short before all of it arrived",
                )
            }
        })
    }

    pub fn ws(&self) -> &str {
        &self.p.workspace_id
    }

    /// Go's audit, for this call.
    pub async fn audit(&self, e: AuditEntry) {
        audit::write(&self.s.pool, None, Some(&self.p), &self.remote, &self.ua, e).await;
    }

    /// Go's auditWrite: a successful change in the caller's workspace.
    pub async fn audit_write(&self, action: &str, target_type: &str, id: &str, label: &str) {
        self.audit(entry(self, action, target_type, id, label))
            .await;
    }

    /// Go's requireEdit.
    pub fn require_edit(&self) -> Result<(), Response> {
        guards::require_edit(&self.p).map_err(|(s, m)| http_error(s, &m))
    }
}

/// The segment of path at the place of {name} in pattern.
fn param_of(pattern: &str, path: &str, name: &str) -> String {
    pattern
        .split('/')
        .zip(path.split('/'))
        .find(|(p, _)| p.strip_prefix('{').and_then(|p| p.strip_suffix('}')) == Some(name))
        .map(|(_, v)| v.to_string())
        .unwrap_or_default()
}

/// The first value of a query parameter as Go's url.ParseQuery reads it: a part with a ';' or a
/// bad escape is left out.
fn query_get(query: &str, name: &str) -> String {
    query
        .split('&')
        .filter(|part| !part.is_empty() && !part.contains(';'))
        .filter_map(|part| {
            let (k, v) = part.split_once('=').unwrap_or((part, ""));
            Some((unescape(k)?, unescape(v)?))
        })
        .find(|(k, _)| k == name)
        .map(|(_, v)| v)
        .unwrap_or_default()
}

/// Go's url.QueryUnescape; None for a bad escape.
fn unescape(s: &str) -> Option<String> {
    let b = s.as_bytes();
    for (i, _) in s.match_indices('%') {
        if !b.get(i + 1..i + 3)?.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
    }
    let spaced = s.replace('+', " ");
    Some(
        percent_encoding::percent_decode_str(&spaced)
            .decode_utf8_lossy()
            .into_owned(),
    )
}

/// An audit entry for this workspace.
pub fn entry(
    c: &Call,
    action: &str,
    target_type: &str,
    target_id: &str,
    target_label: &str,
) -> AuditEntry {
    AuditEntry {
        action: action.into(),
        target_type: target_type.into(),
        target_id: target_id.into(),
        target_label: target_label.into(),
        workspace_id: c.p.workspace_id.clone(),
        ..Default::default()
    }
}

/// Runs one handler the way Go's authenticate wraps it: sign-in and workspace first.
pub async fn run<F, Fut>(s: Arc<AppState>, req: Request, f: F) -> Response
where
    F: FnOnce(Call) -> Fut + Send,
    Fut: Future<Output = Response> + Send,
{
    let (parts, body) = req.into_parts();
    let path = parts.uri.path().to_string();
    let p = match authenticate(&s.pool, &parts.method, &path, &parts.headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0);
    let pattern = parts
        .extensions
        .get::<MatchedPath>()
        .map(|m| m.as_str().to_string())
        .unwrap_or_default();
    f(Call {
        remote: remote_addr(&parts.headers, peer),
        ua: user_agent(&parts.headers),
        s,
        p,
        method: parts.method,
        path,
        query: parts.uri.query().unwrap_or("").to_string(),
        headers: parts.headers,
        pattern,
        body: std::sync::Mutex::new(Some(body)),
    })
    .await
}

/// A handler for `on(...)`: the state and the request, run through [run].
#[macro_export]
macro_rules! call_handler {
    ($f:path) => {
        |::axum::extract::State(s): ::axum::extract::State<
            ::std::sync::Arc<$crate::routes::AppState>,
        >,
         req: ::axum::extract::Request| async move { $crate::routes::call::run(s, req, $f).await }
    };
}

/// All the methods of one path, as chi has them: any other method, and HEAD on a GET route,
/// is a 405 with one Allow header per method and no body.
pub fn only<S: Clone + Send + Sync + 'static>(
    route: MethodRouter<S>,
    methods: &'static [&'static str],
) -> MethodRouter<S> {
    let refuse = move || async move {
        let mut h = HeaderMap::new();
        for m in methods {
            h.append(header::ALLOW, HeaderValue::from_static(m));
        }
        (StatusCode::METHOD_NOT_ALLOWED, h).into_response()
    };
    let route = if methods.contains(&"GET") {
        route.on(MethodFilter::HEAD, refuse)
    } else {
        route
    };
    route.fallback(refuse)
}

pub fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_parameter_is_the_segment_as_sent() {
        let p = "/api/requests/{id}/examples";
        assert_eq!(param_of(p, "/api/requests/a%20b/examples", "id"), "a%20b");
        assert_eq!(param_of(p, "/api/requests/x/examples", "other"), "");
    }

    #[test]
    fn a_query_value_is_read_as_go_reads_it() {
        assert_eq!(query_get("a=1&q=x+y%21&q=2", "q"), "x y!");
        assert_eq!(query_get("q=%zz&q=ok", "q"), "ok");
        assert_eq!(query_get("q=a;b", "q"), "");
        assert_eq!(query_get("q", "q"), "");
        assert_eq!(query_get("q=100%", "q"), "");
    }
}
