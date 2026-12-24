//! The server's side of a whole send (pipeline.rs): its network client (native.rs) and the
//! script sandbox.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, Url};
use tokio::time::timeout_at;

use super::auth::{self, OAuth2};
use super::guard::friendly_err;
use super::helpers::MAX_BODY;
use super::native::{Runner, close_connection, empty_body, go_headers};
use super::pipeline::{self, Answer, Call, Cancel, Host, Vars};
use super::send::SendResult;
use super::spec::Spec;
use super::sse::go_lossy;
use super::transport::Guarded;
use super::wording::{go_duration, status_text, url_error};
use crate::sandbox::run::run_with_async_cancel;
use crate::sandbox::types::{Input, Output, SubRequest, SubResponse};

impl Runner {
    /// Go's subRequestSender: scripts' pm.sendRequest calls, with the same network
    /// guard and proxy as Requara's own calls. It runs on the blocking pool.
    async fn sub_sender(&self) -> Box<dyn FnMut(SubRequest) -> SubResponse + Send> {
        let handle = tokio::runtime::Handle::current();
        let runner = self.clone();
        Box::new(move |sr: SubRequest| {
            handle.block_on(async {
                match runner.own_client(true).await {
                    Err(e) => SubResponse {
                        error: e,
                        ..Default::default()
                    },
                    Ok(g) => sub_request(&g, sr).await,
                }
            })
        })
    }

    /// Sends one request (pipeline::send) as the server does.
    pub async fn send(&self, spec: Spec, vars: Vars, secrets: Vec<String>) -> SendResult {
        self.send_cancellable(spec, vars, secrets, None).await
    }

    /// As send, but a script run whose cancel flag is set (the caller went away)
    /// stops before its next pm.sendRequest, as Go's ctx stops it.
    pub async fn send_cancellable(
        &self,
        spec: Spec,
        vars: Vars,
        secrets: Vec<String>,
        cancel: Option<Arc<AtomicBool>>,
    ) -> SendResult {
        pipeline::send(self, spec, vars, secrets, cancel).await
    }
}

impl Host for Runner {
    async fn script(&self, script: &str, input: Input, cancel: Cancel) -> Result<Output, String> {
        let sender = self.sub_sender().await;
        run_with_async_cancel(script.to_string(), input, Some(sender), cancel).await
    }

    async fn oauth2_token(&self, a: &OAuth2, vars: &Vars, now: i64) -> Result<String, String> {
        let client = self.own_client(true).await?;
        auth::oauth2_token_guarded(&client, a, vars, now).await
    }

    async fn exchange(&self, call: &Call<'_>, res: &mut SendResult) -> Option<Answer> {
        self.exchange(call, res).await
    }
}

/// One pm.sendRequest call (Go's subRequestSender body).
async fn sub_request(g: &Guarded, sr: SubRequest) -> SubResponse {
    let fail = |m: String| SubResponse {
        error: m,
        ..Default::default()
    };
    let limit = Duration::from_secs(20);
    let Some(u) = Url::parse(&sr.url).ok().filter(|u| {
        matches!(u.scheme(), "http" | "https") && u.host_str().is_some_and(|h| !h.is_empty())
    }) else {
        return fail(format!("pm.sendRequest: invalid URL {}", sr.url));
    };
    let deadline = tokio::time::Instant::now() + limit;
    let name = if sr.method.is_empty() {
        "GET"
    } else {
        sr.method.as_str()
    };
    let Ok(method) = Method::from_bytes(name.as_bytes()) else {
        return fail(format!("net/http: invalid method {:?}", sr.method));
    };
    let mut headers = HeaderMap::new();
    for (k, v) in &sr.headers {
        let lk = k.to_ascii_lowercase();
        if matches!(
            lk.as_str(),
            "host" | "content-length" | "transfer-encoding" | "trailer"
        ) {
            continue;
        }
        match (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_bytes(v.as_bytes()),
        ) {
            (Ok(n), Ok(v)) => {
                headers.insert(n, v);
            }
            (Err(_), _) => {
                return fail(url_error(
                    name,
                    u.as_str(),
                    &format!("net/http: invalid header field name {k:?}"),
                ));
            }
            _ => {
                return fail(url_error(
                    name,
                    u.as_str(),
                    &format!("net/http: invalid header field value for {k:?}"),
                ));
            }
        }
    }
    if headers.get("user-agent").is_none_or(|v| v.is_empty()) {
        headers.insert("user-agent", HeaderValue::from_static("Requara/1.0"));
    }
    close_connection(&mut headers);
    let mut b = g
        .client()
        .request(method.clone(), u.clone())
        .headers(headers);
    if sr.body.is_empty() {
        b = empty_body(b, &method);
    } else {
        b = b.body(sr.body.clone());
    }
    let sent = async { g.execute(b.build()?).await };
    let started = Instant::now();
    if let Err(e) = g.check(&u).await {
        return fail(e.to_string());
    }
    let mut resp = match timeout_at(deadline, sent).await {
        Err(_) => return fail(format!("Timed out after {}", go_duration(limit))),
        Ok(Err(e)) => return fail(friendly_err(&e, limit, name, &g.failed_at(u.as_str()))),
        Ok(Ok(r)) => r,
    };
    let mut body = Vec::new();
    while body.len() < MAX_BODY {
        match timeout_at(deadline, resp.chunk()).await {
            Ok(Ok(Some(c))) => body.extend_from_slice(&c),
            _ => break,
        }
    }
    body.truncate(MAX_BODY);
    let mut h: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in &go_headers(&resp) {
        let v = String::from_utf8_lossy(v.as_bytes()).into_owned();
        h.entry(k.as_str().to_string())
            .and_modify(|e| {
                e.push_str(", ");
                e.push_str(&v);
            })
            .or_insert(v);
    }
    SubResponse {
        status: resp.status().as_u16() as i64,
        status_text: status_text(resp.status().as_u16()).to_string(),
        headers: h,
        body: go_lossy(&body),
        time: started.elapsed().as_millis() as i64,
        error: String::new(),
    }
}
