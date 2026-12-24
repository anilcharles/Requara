//! How a request of the personal workspace goes out: with the browser's fetch, or through the
//! local agent (server/api/rust/agent), which has no CORS limits. Calls to the personal mock
//! servers are answered right here, never on the network.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use percent_encoding::percent_decode_str;
use requara_engine::clock::Instant;
use requara_engine::core::{MockResponse, injected_error, mock_answer, problem};
use requara_engine::runner::{
    auth::{self, OAuth2, TokenAnswer, TokenNet},
    gourl::parse_go_url,
    helpers::{MAX_BODY, substitute},
    pipeline::{Answer, Call, Cancel, Host, Vars, go_host, kv},
    send::SendResult,
    spec::Settings,
    sse::{EventReader, go_lossy, is_event_stream},
    timings::phases,
    wording::{go_duration, status_text, url_error},
};
use requara_engine::sandbox::{
    run::{self, EvalError, Step},
    types::{Input, Output, SubRequest, SubResponse},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ops::document;
use crate::page::ask;

/// Where the personal mock servers live. Only Requara's own sends reach them.
const MOCK_HOST: &str = "mock.requara.local";

/// The time a token request or a pm.sendRequest call gets.
const OWN_LIMIT: Duration = Duration::from_secs(20);

/// A mock server of the personal workspace.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LocalMock {
    slug: String,
    doc: Option<Value>,
    enabled: bool,
    latency_ms: i64,
    error_rate: i64,
}

impl LocalMock {
    pub async fn answer(&self, method: &str, path: &str, prefer: &str, body: &str) -> MockResponse {
        if !self.enabled {
            return problem(
                503,
                "Mock server is stopped",
                "Turn it on in Requara → Mock servers.",
            );
        }
        let Some(doc) = &self.doc else {
            return problem(500, "Spec unavailable", "");
        };
        if self.latency_ms > 0 {
            let _ = ask::<Value>(json!({"kind": "wait", "ms": self.latency_ms}), &[]).await;
        }
        injected_error(self.error_rate)
            .unwrap_or_else(|| mock_answer(&document(doc), method, path, prefer, Some(body)))
    }
}

/// A call one of the personal mock servers answered.
#[derive(Serialize)]
pub struct MockCall {
    slug: String,
    method: String,
    path: String,
    status: i64,
}

/// The local agent, when paired.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Agent {
    url: String,
    token: String,
}

/// The network of one operation.
pub struct Net {
    mocks: HashMap<String, LocalMock>,
    calls: RefCell<Vec<MockCall>>,
    agent: Option<Agent>,
}

/// One request on its way out.
struct Outgoing<'a> {
    method: &'a str,
    url: &'a str,
    headers: Vec<(String, String)>,
    body: &'a [u8],
    settings: &'a Settings,
}

impl Outgoing<'_> {
    fn header(&self, name: &str) -> &str {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map_or("", |(_, v)| v)
    }

    /// Puts a header in the place of any of that name.
    fn set(&mut self, name: &str, value: String) {
        self.headers.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
        self.headers.push((name.to_string(), value));
    }

    /// Why the request can't go out as it is written.
    fn invalid(&self) -> Option<String> {
        let token = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c))
        };
        if !token(self.method) {
            return Some(format!("net/http: invalid method {:?}", self.method));
        }
        let why = self.headers.iter().find_map(|(k, v)| {
            if !token(k) {
                Some(format!("net/http: invalid header field name {k:?}"))
            } else if v.bytes().any(|c| c != b'\t' && c < b' ' || c == 0x7f) {
                Some(format!("net/http: invalid header field value for {k:?}"))
            } else {
                None
            }
        })?;
        Some(url_error(self.method, self.url, &why))
    }
}

/// Why no answer, or no more of it, came.
enum Broken {
    /// The time was up.
    Late,
    /// The words for the person.
    Why(String),
}

impl Broken {
    fn text(self, limit: Duration) -> String {
        match self {
            Broken::Late => format!("Timed out after {}", go_duration(limit)),
            Broken::Why(why) => why,
        }
    }
}

/// An answer whose body may still be arriving.
struct Incoming {
    status: u16,
    url: String,
    /// Lower-case names, sorted.
    headers: Vec<(String, String)>,
    body: Body,
}

enum Body {
    Whole(Option<Vec<u8>>),
    /// The worker's number for a fetch it has open. The worker ends it after the body's last
    /// piece, or when it is told to.
    Open(u32),
}

impl Body {
    /// The next piece; None at the end.
    async fn next(&mut self) -> Result<Option<Vec<u8>>, Broken> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Piece {
            done: bool,
            error: String,
            late: bool,
        }
        let fetch = match self {
            Body::Whole(bytes) => return Ok(bytes.take()),
            Body::Open(fetch) => *fetch,
        };
        let (piece, bytes) = ask::<Piece>(json!({"kind": "read", "fetch": fetch}), &[])
            .await
            .map_err(Broken::Why)?;
        if piece.late {
            Err(Broken::Late)
        } else if !piece.error.is_empty() {
            Err(Broken::Why(piece.error))
        } else {
            Ok((!piece.done).then_some(bytes))
        }
    }

    /// Lets go of a body that isn't read to its end.
    async fn close(self) {
        if let Body::Open(fetch) = self {
            let _ = ask::<Value>(json!({"kind": "close", "fetch": fetch}), &[]).await;
        }
    }

    /// The body, and why it ended early. Reading stops soon after max bytes: a body with more
    /// than that comes back longer than max, so the caller can tell.
    async fn read(mut self, max: usize) -> (Vec<u8>, Option<Broken>) {
        let mut out = Vec::new();
        loop {
            match self.next().await {
                Ok(Some(piece)) => out.extend(piece),
                Ok(None) => return (out, None),
                Err(e) => return (out, Some(e)),
            }
            if out.len() > max {
                self.close().await;
                return (out, None);
            }
        }
    }
}

impl Net {
    pub fn new(mocks: Vec<LocalMock>, agent: Option<Agent>) -> Self {
        Self {
            mocks: mocks.into_iter().map(|m| (m.slug.clone(), m)).collect(),
            calls: RefCell::default(),
            agent: agent.filter(|a| !a.url.is_empty()),
        }
    }

    pub fn into_calls(self) -> Vec<MockCall> {
        self.calls.into_inner()
    }

    async fn round_trip(&self, req: &Outgoing<'_>, limit: Duration) -> Result<Incoming, Broken> {
        let host = parse_go_url(req.url).filter(|u| go_host(&u.authority) == MOCK_HOST);
        match (host, &self.agent) {
            (Some(u), _) => Ok(self.mock_answer(req, &u.path).await),
            (None, Some(agent)) => via_agent(agent, req, limit).await,
            (None, None) => fetch(req, limit).await.map_err(|e| match e {
                Broken::Why(why) => Broken::Why(url_error(req.method, req.url, &why)),
                late => late,
            }),
        }
    }

    async fn mock_answer(&self, req: &Outgoing<'_>, path: &str) -> Incoming {
        let path = percent_decode_str(path).decode_utf8_lossy();
        let path = path.strip_prefix('/').unwrap_or(&path);
        let (slug, rest) = path.split_once('/').unwrap_or((path, ""));
        let rest = format!("/{rest}");
        let res = match self.mocks.get(slug) {
            None => problem(404, "Mock server not found", ""),
            Some(m) => {
                let body = String::from_utf8_lossy(req.body);
                let res = m
                    .answer(req.method, &rest, req.header("Prefer"), &body)
                    .await;
                self.calls.borrow_mut().push(MockCall {
                    slug: slug.to_string(),
                    method: req.method.to_string(),
                    path: rest,
                    status: res.status,
                });
                res
            }
        };
        Incoming {
            status: res.status as u16,
            url: req.url.to_string(),
            headers: vec![
                ("content-type".into(), res.content_type),
                ("x-requara-mock".into(), "true".into()),
            ],
            body: Body::Whole(Some(res.body.into_bytes())),
        }
    }

    /// Answers one pm.sendRequest call.
    async fn sub_request(&self, sr: SubRequest) -> SubResponse {
        let fail = |error: String| SubResponse {
            error,
            ..Default::default()
        };
        let known = url::Url::parse(&sr.url)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https"));
        let Some(url) = known else {
            return fail(format!("pm.sendRequest: invalid URL {}", sr.url));
        };
        let mut req = Outgoing {
            method: if sr.method.is_empty() {
                "GET"
            } else {
                &sr.method
            },
            url: url.as_str(),
            headers: sr.headers.into_iter().collect(),
            body: sr.body.as_bytes(),
            settings: &Settings::default(),
        };
        named(&mut req);
        if let Some(why) = req.invalid() {
            return fail(why);
        }
        let started = Instant::now();
        let res = match self.round_trip(&req, OWN_LIMIT).await {
            Err(e) => return fail(e.text(OWN_LIMIT)),
            Ok(r) => r,
        };
        let (mut body, _) = res.body.read(MAX_BODY).await;
        body.truncate(MAX_BODY);
        let mut headers = BTreeMap::<String, String>::new();
        for (k, v) in res.headers {
            headers
                .entry(k)
                .and_modify(|all| *all = format!("{all}, {v}"))
                .or_insert(v);
        }
        SubResponse {
            status: res.status.into(),
            status_text: status_text(res.status).to_string(),
            headers,
            body: go_lossy(&body),
            time: started.elapsed().as_millis() as i64,
            error: String::new(),
        }
    }
}

/// Names the app when the request doesn't name a sender itself. (A browser that keeps its own
/// User-Agent ignores it.)
fn named(req: &mut Outgoing<'_>) {
    if req.header("User-Agent").is_empty() {
        req.set("User-Agent", "Requara/1.0".into());
    }
}

/// Sends with the browser's fetch. It follows redirects itself, whatever the settings say.
async fn fetch(req: &Outgoing<'_>, limit: Duration) -> Result<Incoming, Broken> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Head {
        fetch: u32,
        status: u16,
        /// Where the answer came from; empty when that is where the request went.
        url: String,
        headers: Vec<(String, String)>,
        error: String,
        late: bool,
    }
    let what = json!({
        "kind": "fetch", "method": req.method, "url": req.url, "headers": req.headers,
        "limitMs": limit.as_millis() as u64,
    });
    let (head, _) = ask::<Head>(what, req.body).await.map_err(Broken::Why)?;
    if head.late {
        return Err(Broken::Late);
    }
    if !head.error.is_empty() {
        return Err(Broken::Why(head.error));
    }
    let mut headers = head.headers;
    // The browser has decoded the body, but still says how it came.
    let gzip =
        |(k, v): &(String, String)| k == "content-encoding" && v.eq_ignore_ascii_case("gzip");
    if headers.iter().any(gzip) {
        headers.retain(|(k, _)| k != "content-encoding" && k != "content-length");
    }
    Ok(Incoming {
        status: head.status,
        url: if head.url.is_empty() {
            req.url.to_string()
        } else {
            head.url
        },
        headers,
        body: Body::Open(head.fetch),
    })
}

/// Has the local agent send it.
async fn via_agent(agent: &Agent, req: &Outgoing<'_>, limit: Duration) -> Result<Incoming, Broken> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Sent {
        status: u16,
        headers: Option<Vec<(String, String)>>,
        body: String,
        error: String,
    }
    let headers: BTreeMap<&str, &str> = req.headers.iter().map(|(k, v)| (&**k, &**v)).collect();
    let asked = json!({
        "method": req.method, "url": req.url, "headers": headers,
        "body": STANDARD.encode(req.body), "timeoutMs": limit.as_millis() as u64,
        "followRedirects": req.settings.follow(), "verifyTLS": req.settings.verify(),
    })
    .to_string();
    let to_agent = Outgoing {
        method: "POST",
        url: &format!("{}/send", agent.url.trim_end_matches('/')),
        headers: vec![
            ("Content-Type".into(), "application/json".into()),
            ("X-Requara-Agent-Token".into(), agent.token.clone()),
        ],
        body: asked.as_bytes(),
        settings: req.settings,
    };
    // The agent keeps the time; this is for one that doesn't answer at all.
    let answer = fetch(&to_agent, limit + Duration::from_secs(5)).await;
    let answer = answer.map_err(|e| match e {
        Broken::Why(why) => Broken::Why(format!(
            "the Requara agent at {} isn't answering (is it running?): {why}",
            agent.url
        )),
        late => late,
    })?;
    let (body, broken) = answer.body.read(usize::MAX).await;
    if let Some(e) = broken {
        return Err(e);
    }
    let sent: Sent = serde_json::from_slice(&body)
        .map_err(|e| Broken::Why(format!("the Requara agent sent a bad answer: {e}")))?;
    if !sent.error.is_empty() {
        return Err(Broken::Why(sent.error));
    }
    let mut headers = sent.headers.unwrap_or_default();
    for (k, _) in &mut headers {
        k.make_ascii_lowercase();
    }
    headers.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Incoming {
        status: sent.status,
        url: req.url.to_string(),
        headers,
        body: Body::Whole(STANDARD.decode(&sent.body).ok()),
    })
}

impl TokenNet for Net {
    async fn post(
        &self,
        url: &str,
        headers: &[(&str, String)],
        body: String,
    ) -> Result<TokenAnswer, String> {
        const MAX: usize = 1 << 20;
        let req = Outgoing {
            method: "POST",
            url,
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
            body: body.as_bytes(),
            settings: &Settings::default(),
        };
        let res = self
            .round_trip(&req, OWN_LIMIT)
            .await
            .map_err(|e| e.text(OWN_LIMIT))?;
        let (mut body, _) = res.body.read(MAX).await;
        body.truncate(MAX);
        Ok(TokenAnswer {
            status: res.status,
            status_line: format!("{} {}", res.status, status_text(res.status)),
            body,
        })
    }
}

impl Host for Net {
    async fn script(&self, script: &str, mut input: Input, _: Cancel) -> Result<Output, String> {
        #[derive(Default, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        struct Ran {
            error: Option<String>,
            timed_out: bool,
        }
        input.responses.clear();
        loop {
            let code = match run::code_of(script, &input) {
                Ok(code) => code,
                Err(out) => return Ok(*out),
            };
            let what = json!({"kind": "script", "limitMs": run::TIME_LIMIT.as_millis() as u64});
            let (ran, value) = ask::<Ran>(what, code.as_bytes()).await?;
            let evaluated = match ran {
                Ran {
                    timed_out: true, ..
                } => Err(EvalError::TimedOut),
                Ran { error: Some(e), .. } => Err(EvalError::Failed(e)),
                _ => Ok(String::from_utf8_lossy(&value).into_owned()),
            };
            match run::next_step(run::output_of(&input, evaluated)?, &input, true) {
                Step::Done(out) => return Ok(*out),
                Step::Send(call) => input.responses.push(self.sub_request(call).await),
            }
        }
    }

    async fn oauth2_token(&self, a: &OAuth2, vars: &Vars, now: i64) -> Result<String, String> {
        auth::oauth2_token_with(self, a, vars, now).await
    }

    async fn exchange(&self, call: &Call<'_>, res: &mut SendResult) -> Option<Answer> {
        let spec = call.spec;
        let mut req = Outgoing {
            method: call.method,
            url: call.url,
            headers: call
                .headers
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            body: call.body,
            settings: &spec.settings,
        };
        named(&mut req);
        if spec.auth.kind == "awsv4" {
            for (k, v) in call.aws_headers(&req.headers).unwrap_or_default() {
                req.set(&k, v);
            }
        }
        if let Some(why) = req.invalid() {
            res.error = why;
            return None;
        }
        let start = Instant::now();
        let left = || call.timeout.saturating_sub(start.elapsed());
        let mut got = self.round_trip(&req, call.timeout).await;
        // HTTP Digest: answer the server's challenge and send again.
        if spec.auth.kind == "digest"
            && let Ok(first) = &got
            && first.status == 401
        {
            let challenge = first
                .headers
                .iter()
                .find(|(k, _)| k == "www-authenticate")
                .map_or("", |(_, v)| v);
            let authorization = auth::digest_authorization(
                challenge,
                call.method,
                &call.uri,
                &substitute(&spec.auth.username, call.vars),
                &substitute(&spec.auth.password, call.vars),
            );
            if let Ok(Incoming { body, .. }) = got {
                body.close().await;
            }
            match authorization {
                Ok(a) => req.set("Authorization", a),
                Err(e) => {
                    res.error = e;
                    return None;
                }
            }
            got = self.round_trip(&req, left()).await;
        }
        let total = |end| phases(start, None, Default::default(), end);
        let mut got = match got {
            Ok(g) => g,
            Err(e) => {
                res.duration_ms = start.elapsed().as_millis() as i64;
                res.error = e.text(call.timeout);
                res.timeline = total(Instant::now());
                return None;
            }
        };
        let content_type = got
            .headers
            .iter()
            .find(|(k, _)| k == "content-type")
            .map_or("", |(_, v)| v);
        let (body, broken) = if is_event_stream(content_type) {
            read_stream(got.body, start, res).await
        } else {
            let (mut body, broken) = got.body.read(MAX_BODY).await;
            res.truncated = body.len() > MAX_BODY;
            body.truncate(MAX_BODY);
            (body, broken)
        };
        let end = Instant::now();
        Some(Answer {
            status: got.status,
            url: std::mem::take(&mut got.url),
            set_cookies: got
                .headers
                .iter()
                .filter(|(k, _)| k == "set-cookie")
                .map(|(_, v)| v.clone())
                .collect(),
            headers: got.headers.into_iter().map(|(k, v)| kv(&k, v)).collect(),
            body,
            read_err: broken.map(|e| match e {
                Broken::Late => "context deadline exceeded".into(),
                Broken::Why(why) => why,
            }),
            duration: end.duration_since(start),
            timeline: total(end),
        })
    }
}

/// Reads an event stream into res until the server closes it, the time is up or it has too much
/// (the engine's read_events, for a body that comes in pieces).
async fn read_stream(
    mut body: Body,
    start: Instant,
    res: &mut SendResult,
) -> (Vec<u8>, Option<Broken>) {
    let mut events = EventReader::new(start);
    let mut line = Vec::new();
    let mut full = false;
    let (ended, broken) = 'read: loop {
        match body.next().await {
            Ok(Some(piece)) => {
                for part in piece.split_inclusive(|c| *c == b'\n') {
                    line.extend_from_slice(part);
                    if part.ends_with(b"\n") {
                        full = events.line(&std::mem::take(&mut line));
                    }
                    if full || line.len() > MAX_BODY {
                        body.close().await;
                        break 'read ("limit", None);
                    }
                }
            }
            Ok(None) => break ("closed", None),
            Err(Broken::Late) => break ("timeout", None),
            Err(e) => break ("closed", Some(e)),
        }
    };
    // The last line can lack its newline.
    if !full && !line.is_empty() {
        events.line(&line);
    }
    let stream = events.end(ended, None);
    res.events = stream.events;
    res.stream_ended = ended.to_string();
    res.truncated = ended == "limit";
    (stream.raw, broken)
}
