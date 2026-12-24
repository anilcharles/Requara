//! The send pipeline, ported from Runner.Send in internal/runner/runner.go (#800):
//! the pre-request script, variables, the URL and its query, auth, bodies, the
//! request itself with its timeline, and the tests script. Every error text a
//! client sees is Go's. How the request and the scripts run is the Host's part:
//! the server's is native.rs, the browser's is in the browser crate.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::Utc;

use super::auth::{self, AwsCredentials, AwsRequest, OAuth2};
use super::body::{self, Cookie};
use super::gourl::{GoUrl, parse_go_url};
use super::helpers::substitute;
use super::query::{
    append_query, controls_encoded, encode_path_controls, query_decode, query_escape, query_has,
    query_has_written, set_query, split_url, unsendable_as_written, wire_query,
};
use super::redact::{Redactor, ResponseMasker, redactor, response_masker};
use super::send::SendResult;
use super::spec::{KV, Spec};
use super::sse::go_lossy;
use super::timings::Phase;
use super::wording::status_text;
use crate::clock;
use crate::sandbox::types::{Input, Output, Request, Response, Scopes};

/// Set when the caller went away: a script stops before its next pm.sendRequest.
pub type Cancel = Option<Arc<AtomicBool>>;

/// What a send needs from where it runs.
#[allow(async_fn_in_trait)]
pub trait Host {
    /// Runs a script with its pm.sendRequest calls.
    async fn script(&self, script: &str, input: Input, cancel: Cancel) -> Result<Output, String>;

    /// The access token for a request's OAuth 2.0 settings.
    async fn oauth2_token(&self, a: &OAuth2, vars: &Vars, now: i64) -> Result<String, String>;

    /// Sends the request and reads its answer. When there is none, it puts the reason (and
    /// the timeline) in res.
    async fn exchange(&self, call: &Call<'_>, res: &mut SendResult) -> Option<Answer>;
}

/// The request as it goes on the wire, and how it is sent.
pub struct Call<'a> {
    pub spec: &'a Spec,
    pub vars: &'a Vars,
    pub method: &'a str,
    pub url: &'a str,
    /// The path and query, which a Digest answer signs.
    pub uri: String,
    pub headers: &'a BTreeMap<String, String>,
    pub body: &'a [u8],
    pub timeout: Duration,
}

impl Call<'_> {
    /// The headers of the request's AWS signature; None when the URL can't be read. headers are
    /// the ones that go out.
    pub fn aws_headers(&self, headers: &[(String, String)]) -> Option<Vec<(String, String)>> {
        let u = parse_go_url(self.url)?;
        let fill = |s: &str| substitute(s, self.vars);
        let a = &self.spec.auth;
        Some(auth::aws_sign(
            &AwsRequest {
                method: self.method,
                host: go_host(&u.authority),
                path: &u.path,
                raw_query: u.raw_query.as_deref().unwrap_or(""),
                headers,
                body: self.body,
            },
            &AwsCredentials {
                access_key: &fill(&a.access_key),
                secret_key: &fill(&a.secret_key),
                session_token: &fill(&a.session_token),
                region: &fill(&a.region),
                service: &fill(&a.service),
            },
            clock::now(),
        ))
    }
}

/// What came back.
pub struct Answer {
    pub status: u16,
    /// Where the answer came from, after the redirects.
    pub url: String,
    pub headers: Vec<KV>,
    pub set_cookies: Vec<String>,
    /// At most MAX_BODY bytes.
    pub body: Vec<u8>,
    /// Why the body ended early.
    pub read_err: Option<String>,
    pub duration: Duration,
    pub timeline: Vec<Phase>,
}

pub type Vars = HashMap<String, String>;

/// What a script run keeps: the changes each scope reports, and the scopes.
struct Changes {
    env: BTreeMap<String, String>,
    globals: BTreeMap<String, String>,
    collection: BTreeMap<String, String>,
    scopes: Option<Scopes>,
}

impl Changes {
    /// Go's keep closure.
    fn keep(&mut self, out: &Output, vars: &mut Vars) {
        self.env.extend(out.env.clone());
        self.globals.extend(out.globals.clone());
        self.collection.extend(out.collection.clone());
        match &mut self.scopes {
            None => {
                // One set of variables: whatever scope a script set, it's that.
                for m in [&out.globals, &out.collection, &out.env, &out.local] {
                    for (k, v) in m {
                        vars.insert(k.clone(), v.clone());
                    }
                }
            }
            Some(sc) => {
                sc.globals.extend(out.globals.clone());
                sc.collection.extend(out.collection.clone());
                sc.environment.extend(out.env.clone());
                // local outranks data for the rest of this send
                sc.data.extend(out.local.clone());
                for (k, v) in resolve_scopes(sc) {
                    vars.insert(k, v);
                }
            }
        }
    }
}

/// Go's ResolveScopes: globals, then the collection's, then the environment's,
/// then the iteration data.
pub fn resolve_scopes(sc: &Scopes) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for m in [&sc.globals, &sc.collection, &sc.environment, &sc.data] {
        out.extend(m.clone());
    }
    out
}

pub fn header_lookup<'a>(h: &'a BTreeMap<String, String>, name: &str) -> Option<&'a String> {
    h.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
}

/// url.URL.String for a parsed URL (Go's u.String after RawQuery is set).
fn go_url_string(u: &GoUrl) -> String {
    let mut s = format!("{}://{}", u.scheme, u.authority);
    if !u.path.is_empty() && !u.path.starts_with('/') {
        s.push('/');
    }
    s.push_str(&u.path);
    if let Some(q) = &u.raw_query {
        s.push('?');
        s.push_str(q);
    }
    if let Some(f) = &u.fragment {
        s.push('#');
        s.push_str(f);
    }
    s
}

/// Go's URL.RequestURI.
fn request_uri(u: &GoUrl) -> String {
    let mut s = if u.path.is_empty() {
        "/".to_string()
    } else {
        u.path.clone()
    };
    if let Some(q) = &u.raw_query
        && !q.is_empty()
    {
        s.push('?');
        s.push_str(q);
    }
    s
}

/// Go's URL.Host: the authority without its userinfo.
pub fn go_host(authority: &str) -> &str {
    authority.rsplit_once('@').map_or(authority, |(_, h)| h)
}

/// Go's maskResponse: the real cookies move to jar_cookies, then every field the
/// endpoint wrote (and the scripts' output) is masked.
fn mask_response(res: &mut SendResult, mask: &ResponseMasker) {
    res.jar_cookies = res.cookies.clone();
    for c in &mut res.cookies {
        c.value = mask.apply(&c.value);
    }
    for h in &mut res.headers {
        h.value = mask.apply(&h.value);
    }
    res.body = mask.apply(&res.body);
    for e in &mut res.events {
        e.data = mask.apply(&e.data);
    }
    for l in &mut res.logs {
        *l = mask.apply(l);
    }
    for t in &mut res.tests {
        t.name = mask.apply(&t.name);
        t.error = mask.apply(&t.error);
    }
    res.error = mask.apply(&res.error);
    res.script_error = mask.apply(&res.script_error);
}

/// Go's storableResult: what History keeps of a send is text that Postgres can store, also
/// when the response is binary (#1076). size_bytes stays the size the endpoint sent.
fn storable_result(res: &mut SendResult) {
    for text in [&mut res.url, &mut res.error, &mut res.body] {
        storable(text);
    }
    for h in res.request_headers.iter_mut().chain(&mut res.headers) {
        storable(&mut h.key);
        storable(&mut h.value);
    }
    for t in &mut res.tests {
        storable(&mut t.name);
        storable(&mut t.error);
    }
}

/// Replaces every NUL with U+FFFD: a Postgres text or jsonb column refuses it. Bytes that
/// aren't UTF-8 were replaced when they were read (go_lossy).
fn storable(s: &mut String) {
    if s.contains('\0') {
        *s = s.replace('\0', "\u{FFFD}");
    }
}

/// A header as a result lists it.
pub fn kv(key: &str, value: String) -> KV {
    KV {
        key: key.to_string(),
        value,
        description: String::new(),
        enabled: true,
    }
}

/// Send runs the full pipeline. vars holds every variable value, including
/// decrypted secrets; secrets lists the ones to redact from what's stored.
pub async fn send(
    host: &impl Host,
    spec: Spec,
    mut vars: Vars,
    mut secrets: Vec<String>,
    cancel: Cancel,
) -> SendResult {
    let mut res = SendResult::new(&spec.method);
    run(host, &spec, &mut vars, &mut secrets, &mut res, cancel).await;
    // A secret the endpoint echoes back is masked too, before anything is stored;
    // scripts still saw the real response. Tokens the auth step added count.
    mask_response(&mut res, &response_masker(&secrets));
    storable_result(&mut res);
    res
}

async fn run(
    host: &impl Host,
    s: &Spec,
    vars: &mut Vars,
    secrets: &mut Vec<String>,
    res: &mut SendResult,
    cancel: Cancel,
) {
    let mut redact: Redactor = redactor(secrets);

    // 1. The request as written: like Postman, the pre-request script sees
    // {{variables}} unfilled, and what it sets is used to fill them.
    let mut req = Request {
        method: s.method.to_uppercase(),
        url: s.url.clone(),
        headers: BTreeMap::new(),
        body: String::new(),
    };
    for h in &s.headers {
        if h.enabled && !h.key.is_empty() {
            req.headers.insert(h.key.clone(), h.value.clone());
        }
    }
    if s.body_mode != "none" && !s.body_mode.is_empty() {
        req.body = s.body.clone();
    }
    let mut ch = Changes {
        env: BTreeMap::new(),
        globals: BTreeMap::new(),
        collection: BTreeMap::new(),
        scopes: s.scopes.clone(),
    };
    let sandbox_input =
        |req: &Request, response: Option<Response>, vars: &Vars, ch: &Changes| Input {
            request: req.clone(),
            response,
            env: vars.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            scopes: ch.scopes.clone(),
            info: s.info.clone(),
            responses: Vec::new(),
        };

    // 2. Pre-request script may change the request and set variables.
    if !s.pre_script.trim().is_empty() {
        let input = sandbox_input(&req, None, vars, &ch);
        match host.script(&s.pre_script, input, cancel.clone()).await {
            Err(e) => {
                res.error = format!("Pre-request script failed: {e}");
                return;
            }
            Ok(out) => {
                if !out.error.is_empty() {
                    res.script_error = format!("Pre-request: {}", out.error);
                }
                req = out.request.clone();
                ch.keep(&out, vars);
                res.logs.extend(out.logs);
            }
        }
    }

    // 3. Fill in variables.
    req.method = req.method.to_uppercase();
    // The typed URL loses its surrounding whitespace before variables are filled
    // in, as the desktop does, so a stray newline or space is never sent.
    req.url = substitute(req.url.trim(), vars);
    let mut filled = BTreeMap::new();
    for (k, v) in &req.headers {
        filled.insert(substitute(k, vars), substitute(v, vars));
    }
    req.headers = filled;
    req.body = substitute(&req.body, vars);
    let encode = s.settings.encode();
    // With Encode URL off the URL goes out as written, so one that can't be
    // sent that way stops here instead of going out malformed.
    let unsendable = |base: &str, query: &str| -> Option<String> {
        if encode {
            return None;
        }
        let msg = unsendable_as_written(base, query);
        (!msg.is_empty()).then_some(msg)
    };
    let (base, typed_q, fragment) = split_url(&req.url);
    if let Some(msg) = unsendable(&base, &typed_q) {
        res.url = redact.apply(&req.url);
        res.error = msg;
        return;
    }
    // With Encode URL on, the typed query is made sendable before the URL is
    // parsed. The rest of the URL is parsed as written.
    let mut parse = req.url.clone();
    if encode {
        parse = encode_path_controls(&base);
        let q = req.url.find('?');
        let h = req.url.find('#');
        if let Some(qi) = q
            && h.is_none_or(|hi| qi < hi)
        {
            parse.push('?');
            parse.push_str(&wire_query(&typed_q));
        }
        if h.is_some() {
            parse.push('#');
            parse.push_str(&controls_encoded(&fragment));
        }
    }
    let Some(mut u) = parse_go_url(&parse) else {
        res.url = redact.apply(&req.url);
        res.error = "Invalid URL. Enter a host and path, for example api.example.com/users".into();
        return;
    };
    // The same parameter can be written in the URL and in the Params table: a row
    // the URL's own query already carries (same key and value) is sent once;
    // everything else goes out as written, repeats included.
    let force_query = u.raw_query.as_deref() == Some("");
    let typed = u.raw_query.clone().unwrap_or_default();
    let mut query = typed.clone();
    for p in &s.params {
        if !p.enabled || p.key.is_empty() {
            continue;
        }
        let (k, v) = (substitute(&p.key, vars), substitute(&p.value, vars));
        if encode {
            if !query_has(&typed, &k, &v) {
                query = append_query(
                    &query,
                    &format!("{}={}", query_escape(&k), query_escape(&v)),
                );
            }
        } else if !query_has_written(&typed, &k, &v) {
            query = append_query(&query, &format!("{k}={v}"));
        }
    }
    let set_raw = |u: &mut GoUrl, q: String| {
        u.raw_query = if q.is_empty() && !force_query {
            None
        } else {
            Some(q)
        };
    };
    set_raw(&mut u, query);
    if let Some(msg) = unsendable("", u.raw_query.as_deref().unwrap_or("")) {
        res.error = msg;
        return;
    }
    // A query API key or JWT replaces a parameter with the same key and leaves
    // the rest of the query as it is. It reports whether the URL can be sent.
    let auth_in_query =
        |u: &mut GoUrl, req: &mut Request, key: &str, value: &str| -> Option<String> {
            let cur = u.raw_query.clone().unwrap_or_default();
            let next = if encode {
                let pair = format!("{}={}", query_escape(key), query_escape(value));
                set_query(&cur, &pair, |k| query_decode(k) == key.as_bytes())
            } else {
                set_query(&cur, &format!("{key}={value}"), |k| k == key)
            };
            set_raw(u, next);
            req.url = go_url_string(u);
            unsendable("", u.raw_query.as_deref().unwrap_or(""))
        };
    req.url = go_url_string(&u);
    if s.body_mode != "none"
        && !s.body_mode.is_empty()
        && header_lookup(&req.headers, "Content-Type").is_none()
    {
        match s.body_mode.as_str() {
            "json" | "graphql" => {
                req.headers
                    .insert("Content-Type".into(), "application/json".into());
            }
            "form-urlencoded" => {
                req.headers.insert(
                    "Content-Type".into(),
                    "application/x-www-form-urlencoded".into(),
                );
            }
            _ => {}
        }
    }

    // Auth goes on after the pre-request script, like Postman, so scripts can
    // set the variables it uses (a token, a signature).
    let a = &s.auth;
    match a.kind.as_str() {
        "bearer" => {
            // An empty token sends no Authorization header (issue #162).
            let tok = substitute(&a.token, vars);
            if !tok.is_empty() {
                req.headers
                    .insert("Authorization".into(), format!("Bearer {tok}"));
            }
        }
        "basic" => {
            let (user, pass) = (substitute(&a.username, vars), substitute(&a.password, vars));
            let b64 = STANDARD.encode(format!("{user}:{pass}"));
            req.headers
                .insert("Authorization".into(), format!("Basic {b64}"));
            // The base64 hides the secret from plain-value masking, so when the
            // username or password holds one, the encoded credential is a secret
            // too (issue #405). It is masked whole, never the username alone.
            if redact.apply(&user) != user || redact.apply(&pass) != pass {
                secrets.push(b64.clone());
                secrets.push(format!("Basic {b64}"));
            }
        }
        "apikey" => {
            if a.location == "query" {
                let (k, v) = (substitute(&a.key, vars), substitute(&a.value, vars));
                if let Some(msg) = auth_in_query(&mut u, &mut req, &k, &v) {
                    res.error = msg;
                    return;
                }
            } else {
                let k = substitute(&a.key, vars);
                if !k.is_empty() {
                    // A name still holding {{var}} means the variable isn't set;
                    // say so rather than let the header name be rejected.
                    if let Some(name) = unset_variable(&k) {
                        res.error = format!("variable {name:?} is not set");
                        return;
                    }
                    // No name, no header.
                    req.headers.insert(k, substitute(&a.value, vars));
                }
            }
        }
        "oauth2" => {
            let o = OAuth2::from_auth(a);
            match host.oauth2_token(&o, vars, clock::now().timestamp()).await {
                Err(e) => {
                    res.error = e;
                    return;
                }
                Ok(tok) => {
                    req.headers
                        .insert("Authorization".into(), format!("Bearer {tok}"));
                    secrets.push(tok);
                }
            }
        }
        "jwt" => {
            let signed = auth::jwt_sign(
                &a.algorithm,
                &substitute(&a.secret, vars),
                &substitute(&a.payload, vars),
                clock::now().timestamp(),
            );
            let tok = match signed {
                Ok(t) => t,
                Err(e) => {
                    res.error = e;
                    return;
                }
            };
            if a.location == "query" {
                let k = substitute(&a.key, vars);
                if let Some(msg) = auth_in_query(&mut u, &mut req, &k, &tok) {
                    res.error = msg;
                    let mut with_tok = secrets.clone();
                    with_tok.push(tok.clone());
                    res.url = redactor(&with_tok).apply(&req.url);
                    return;
                }
            } else {
                let prefix = if a.header_prefix.is_empty() {
                    "Bearer"
                } else {
                    &a.header_prefix
                };
                req.headers.insert(
                    "Authorization".into(),
                    format!("{prefix} {tok}").trim().to_string(),
                );
            }
            secrets.push(tok);
        }
        "awsv4" | "digest" => {
            secrets.push(substitute(&a.secret_key, vars));
            secrets.push(substitute(&a.password, vars));
        }
        _ => {}
    }
    redact = redactor(secrets);
    if header_lookup(&req.headers, "Cookie").is_none() {
        let stored: Vec<Cookie> = s.cookies.iter().map(spec_cookie).collect();
        let c = body::cookie_header(&stored, &req.url, clock::now());
        if !c.is_empty() {
            req.headers.insert("Cookie".into(), c);
        }
    }

    // Multipart and binary bodies are built from their parts.
    let mut raw_body = req.body.clone().into_bytes();
    match s.body_mode.as_str() {
        "form-data" => {
            let boundary: [u8; 30] = rand::random();
            match body::multipart_body(&s.form_data, vars, &hex::encode(boundary)) {
                Err(e) => {
                    res.error = e;
                    return;
                }
                Ok((b, ct)) => {
                    req.body = format!("(multipart form, {} bytes)", b.len());
                    raw_body = b;
                    req.headers.insert("Content-Type".into(), ct);
                }
            }
        }
        "binary" => match s.body_file.as_ref().filter(|f| !f.data.is_empty()) {
            None => {
                raw_body = Vec::new();
                req.body = String::new();
            }
            Some(f) => {
                let clean: String = f
                    .data
                    .chars()
                    .filter(|c| *c != '\r' && *c != '\n')
                    .collect();
                let Ok(b) = STANDARD.decode(clean) else {
                    res.error = "The body file couldn't be read".into();
                    return;
                };
                if header_lookup(&req.headers, "Content-Type").is_none() {
                    let ct = if f.content_type.is_empty() {
                        "application/octet-stream"
                    } else {
                        &f.content_type
                    };
                    req.headers.insert("Content-Type".into(), ct.to_string());
                }
                req.body = format!("(file {}, {} bytes)", f.name, b.len());
                raw_body = b;
            }
        },
        _ => {}
    }

    res.url = redact.apply(&req.url);
    for (k, v) in &req.headers {
        res.request_headers.push(kv(k, redact.apply(v)));
    }
    if !req.body.is_empty() {
        const MAX_LOGGED: usize = 64 << 10;
        let mut b = req.body.clone();
        if b.len() > MAX_LOGGED {
            let mut cut = MAX_LOGGED;
            while !b.is_char_boundary(cut) {
                cut -= 1;
            }
            b.truncate(cut);
            b.push_str("\n… (truncated)");
        }
        res.request_body = redact.apply(&b);
    }

    // 3. Send it, timing each phase.
    let timeout = if s.settings.timeout_ms <= 0 {
        Duration::from_secs(30)
    } else {
        Duration::from_millis(s.settings.timeout_ms as u64)
    };
    let call = Call {
        spec: s,
        vars,
        method: if req.method.is_empty() {
            "GET"
        } else {
            &req.method
        },
        url: &req.url,
        uri: request_uri(&u),
        headers: &req.headers,
        body: &raw_body,
        timeout,
    };
    let Some(answer) = host.exchange(&call, res).await else {
        return;
    };
    if let Some(e) = answer.read_err {
        res.error = format!("Reading the response failed: {e}");
    }
    res.status = answer.status as i64;
    res.status_text = status_text(answer.status).to_string();
    let refs: Vec<&str> = answer.set_cookies.iter().map(String::as_str).collect();
    res.cookies = body::response_cookies(&refs, &answer.url, clock::now());
    res.duration_ms = answer.duration.as_millis() as i64;
    res.size_bytes = answer.body.len() as i64;
    res.body = go_lossy(&answer.body);
    res.timeline = answer.timeline;
    res.headers = answer.headers;

    // 4. Tests script.
    if !s.post_script.trim().is_empty() {
        let hdrs: BTreeMap<String, String> = res
            .headers
            .iter()
            .map(|h| (h.key.clone(), h.value.clone()))
            .collect();
        let response = Response {
            status: res.status,
            headers: hdrs,
            body: res.body.clone(),
            time: res.duration_ms,
        };
        let input = sandbox_input(&req, Some(response), vars, &ch);
        match host.script(&s.post_script, input, cancel.clone()).await {
            Err(e) => res.script_error = format!("Tests: {e}"),
            Ok(out) => {
                if !out.tests.is_empty() {
                    res.tests = out.tests.clone();
                }
                res.logs.extend(out.logs.clone());
                if !out.error.is_empty() {
                    res.script_error = format!("Tests: {}", out.error);
                }
                ch.keep(&out, vars);
            }
        }
    }
    if ch.scopes.is_none() {
        // One set of variables: every change goes to the environment.
        let globals = std::mem::take(&mut ch.globals);
        let collection = std::mem::take(&mut ch.collection);
        ch.env.extend(globals);
        ch.env.extend(collection);
    }
    res.global_changes = ch.globals;
    res.collection_changes = ch.collection;
    res.env_changes = ch.env;
}

/// The name in a leftover {{name}} (Go's varRe), if the text holds one.
fn unset_variable(s: &str) -> Option<String> {
    let mut rest = s;
    while let Some(i) = rest.find("{{") {
        let after = &rest[i + 2..];
        if let Some(j) = after.find("}}") {
            let name = after[..j].trim_matches(|c: char| {
                c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\x0c' || c == '\x0b'
            });
            if !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '$' | '_' | '.' | '-'))
            {
                return Some(name.to_string());
            }
        }
        rest = &rest[i + 2..];
    }
    None
}

fn spec_cookie(c: &super::spec::SpecCookie) -> Cookie {
    Cookie {
        domain: c.domain.clone(),
        path: c.path.clone(),
        name: c.name.clone(),
        value: c.value.clone(),
        expires: c
            .expires
            .as_deref()
            .and_then(|e| chrono::DateTime::parse_from_rfc3339(e).ok())
            .map(|d| d.with_timezone(&Utc)),
        secure: c.secure,
        http_only: c.http_only,
    }
}
