//! The network client that sends a request, with its guard and proxies, for the server and
//! requara-agent. The checks against Go's answers are in fixtures/runner/send.json
//! (written by internal/runner/export_send_fixtures_test.go).

use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use chrono::Utc;
use reqwest::header::{self, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, Url, Version};
use tokio::time::timeout_at;

use super::auth::{self, OAuth2};
use super::conn_timing::{ConnTimer, mark_first_byte};
use super::guard::{LookupTimer, friendly_err, read_reason};
use super::helpers::{MAX_BODY, substitute};
use super::pipeline::{Answer, Call, Vars, header_lookup, kv};
use super::send::SendResult;
use super::spec::{KV, Settings};
use super::sse::{is_event_stream, read_events};
use super::timings::phases;
use super::transport::{FetchError, Guarded, NetOpts};
use super::wording::{go_duration, url_error};

/// Go's Runner: what the operator allows and the operator's own proxy.
#[derive(Debug, Clone, Default)]
pub struct Runner {
    /// The operator allows private networks: the guard is off.
    pub allow_private_network: bool,
    /// The operator's outbound proxy (HTTPS_PROXY and HTTP_PROXY). Unlike a
    /// request's own proxy it may be on a private network.
    pub proxy: Option<Url>,
    /// HTTPS_PROXY: the operator's proxy for https targets (Go picks by scheme).
    pub https_proxy: Option<Url>,
    /// The operator's NO_PROXY list: hosts that are reached direct, in Go's
    /// httpproxy rules (names, domains, IPs, CIDRs, optional ports, "*").
    pub no_proxy: String,
}

/// Go's httpproxy NO_PROXY rules: loopback and localhost are never proxied; "*"
/// turns the proxy off; an entry is a host (and its subdomains), a ".domain"
/// (subdomains only), an IP, or a CIDR, each with an optional port.
pub fn no_proxy_matches(list: &str, host: &str, port: Option<u16>) -> bool {
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_lowercase();
    let ip: Option<IpAddr> = host.parse().ok();
    if host == "localhost" || ip.is_some_and(|i| i.is_loopback()) {
        return true;
    }
    for raw in list.split(',') {
        let e = raw.trim().to_lowercase();
        if e.is_empty() {
            continue;
        }
        if e == "*" {
            return true;
        }
        if let Some((net, bits)) = e.split_once('/') {
            if let (Some(ip), Ok(net), Ok(bits)) = (ip, net.parse::<IpAddr>(), bits.parse::<u32>())
                && cidr_contains(net, bits, ip)
            {
                return true;
            }
            continue;
        }
        // An optional :port (not part of a bare IPv6 address).
        let (name, eport) = match e.rsplit_once(']') {
            Some((n, rest)) if e.starts_with('[') => (
                format!("{n}]"),
                rest.strip_prefix(':').and_then(|p| p.parse::<u16>().ok()),
            ),
            _ => (String::new(), None),
        };
        let (name, eport) = if !name.is_empty() {
            (name, eport)
        } else {
            match e.rsplit_once(':') {
                Some((n, p)) if !e.ends_with(']') && !n.contains(':') => {
                    (n.to_string(), p.parse::<u16>().ok())
                }
                _ => (e.clone(), None),
            }
        };
        if let (Some(ep), Some(p)) = (eport, port)
            && ep != p
        {
            continue;
        }
        let name = name
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        if let (Some(ip), Ok(eip)) = (ip, name.parse::<IpAddr>()) {
            if ip == eip {
                return true;
            }
            continue;
        }
        let name = name.strip_prefix('*').unwrap_or(&name).to_string();
        if let Some(dom) = name.strip_prefix('.') {
            // ".example.com": the subdomains only.
            if host.ends_with(&format!(".{dom}")) {
                return true;
            }
        } else if host == name || host.ends_with(&format!(".{name}")) {
            return true;
        }
    }
    false
}

fn cidr_contains(net: IpAddr, bits: u32, ip: IpAddr) -> bool {
    match (net, ip) {
        (IpAddr::V4(n), IpAddr::V4(i)) if bits <= 32 => {
            let mask = if bits == 0 {
                0
            } else {
                u32::MAX << (32 - bits)
            };
            u32::from(n) & mask == u32::from(i) & mask
        }
        (IpAddr::V6(n), IpAddr::V6(i)) if bits <= 128 => {
            let mask = if bits == 0 {
                0
            } else {
                u128::MAX << (128 - bits)
            };
            u128::from(n) & mask == u128::from(i) & mask
        }
        _ => false,
    }
}

/// Reads a response body as a blocking reader, for the event-stream reader. A
/// read past the deadline fails, as Go's context ends the read.
struct ChunkReader {
    resp: reqwest::Response,
    handle: tokio::runtime::Handle,
    buf: Vec<u8>,
    pos: usize,
    deadline: Instant,
}

impl std::io::Read for ChunkReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.pos >= self.buf.len() {
            let next = self.handle.block_on(timeout_at(
                tokio::time::Instant::from_std(self.deadline),
                self.resp.chunk(),
            ));
            match next {
                Err(_) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "context deadline exceeded",
                    ));
                }
                Ok(Err(e)) => return Err(std::io::Error::other(read_reason(&e))),
                Ok(Ok(None)) => return Ok(0),
                Ok(Ok(Some(c))) => {
                    self.buf = c.to_vec();
                    self.pos = 0;
                }
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// The response headers Go's http.Response has: its transport keeps the framing headers to
/// itself (Transfer-Encoding, Trailer, and Connection when it says close), and takes
/// "Pragma: no-cache" as Cache-Control when there is none.
pub(super) fn go_headers(resp: &reqwest::Response) -> HeaderMap {
    let mut h = resp.headers().clone();
    if resp.version() >= Version::HTTP_2 {
        h.remove(header::TRAILER);
        return h;
    }
    if h.get(header::PRAGMA).is_some_and(|v| v == "no-cache")
        && !h.contains_key(header::CACHE_CONTROL)
    {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    let http11 = resp.version() == Version::HTTP_11;
    let closes = h.get_all(header::CONNECTION).iter().any(|v| {
        v.as_bytes()
            .split(|b| *b == b',')
            .any(|t| t.trim_ascii().eq_ignore_ascii_case(b"close"))
    });
    if http11 && closes {
        h.remove(header::CONNECTION);
    }
    if h.remove(header::TRANSFER_ENCODING).is_some() && http11 {
        h.remove(header::CONTENT_LENGTH);
        h.remove(header::TRAILER);
    }
    h
}

/// A request without a body: as Go's transport does, a method that usually has one says
/// "Content-Length: 0", which some servers ask for (411).
pub(super) fn empty_body(b: reqwest::RequestBuilder, method: &Method) -> reqwest::RequestBuilder {
    if matches!(*method, Method::POST | Method::PUT | Method::PATCH) {
        b.header(header::CONTENT_LENGTH, 0)
    } else {
        b
    }
}

/// Go's repairPEM (runner/pem.go): puts back the line breaks of a PEM block that lost them, as
/// when a key is pasted into a single-line field. Each "-----BEGIN X-----" … "-----END X-----"
/// block with no line break between its markers gets its body without white space, on lines of
/// 64 characters, and the markers on lines of their own. Blocks that have line breaks, and the
/// text around blocks, are kept as they are, so a normal PEM passes unchanged (issue #982).
pub fn repair_pem(s: &str) -> String {
    const BEGIN: &str = "-----BEGIN ";
    const DASHES: &str = "-----";
    let mut out = String::with_capacity(s.len() + 64);
    let mut s = s;
    while let Some(i) = s.find(BEGIN) {
        let after = &s[i + BEGIN.len()..];
        let Some(j) = after.find(DASHES) else { break };
        let label = &after[..j];
        let end = format!("{DASHES}END {label}{DASHES}");
        let from_body = &after[j + DASHES.len()..];
        let found = from_body.find(&end);
        let (Some(k), false) = (found, label.contains('\n')) else {
            out.push_str(&s[..i + BEGIN.len()]);
            s = after;
            continue;
        };
        let body = &from_body[..k];
        let stop = i + BEGIN.len() + j + DASHES.len() + k + end.len();
        // A body with line breaks is fine as it is; one with other than ASCII isn't a PEM body,
        // and keeps today's error.
        if body.contains('\n') || !body.is_ascii() {
            out.push_str(&s[..stop]);
            s = &s[stop..];
            continue;
        }
        out.push_str(&s[..i]);
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&format!("{BEGIN}{label}{DASHES}\n"));
        let data: String = body.split_whitespace().collect();
        let mut rest = data.as_str();
        while !rest.is_empty() {
            let (line, more) = rest.split_at(rest.len().min(64));
            out.push_str(line);
            out.push('\n');
            rest = more;
        }
        out.push_str(&end);
        out.push('\n');
        s = s[stop..].trim_start_matches([' ', '\t']);
    }
    out.push_str(s);
    out
}

/// Go's httpproxy parseProxy: a proxy setting as a URL, "http://" added when it has no scheme.
fn proxy_setting(v: &str) -> Option<Url> {
    if v.is_empty() {
        return None;
    }
    match Url::parse(v) {
        Ok(u) if u.has_host() => Some(u),
        _ => Url::parse(&format!("http://{v}")).ok(),
    }
}

impl Runner {
    /// The runner the server uses: the operator's proxy from HTTPS_PROXY, HTTP_PROXY and
    /// NO_PROXY, or their lower-case names (Go: http.ProxyFromEnvironment).
    pub fn from_env(allow_private_network: bool, getenv: impl Fn(&str) -> String) -> Self {
        let any = |upper: &str| {
            let v = getenv(upper);
            if v.is_empty() {
                getenv(&upper.to_lowercase())
            } else {
                v
            }
        };
        Runner {
            allow_private_network,
            proxy: proxy_setting(&any("HTTP_PROXY")),
            https_proxy: proxy_setting(&any("HTTPS_PROXY")),
            no_proxy: any("NO_PROXY"),
        }
    }

    /// Go's Runner.Fetch: downloads a URL for an import, with the guard and proxy of Requara's
    /// own calls.
    pub async fn fetch(&self, raw_url: &str, limit: u64) -> Result<Vec<u8>, FetchError> {
        let client = self
            .own_client(true)
            .await
            .map_err(|msg| FetchError { msg, cause: None })?;
        client.fetch(raw_url, limit).await
    }

    /// The operator proxy's addresses, which the guard lets through.
    async fn operator_ips(&self) -> Vec<IpAddr> {
        let mut out = Vec::new();
        for p in [&self.proxy, &self.https_proxy].into_iter().flatten() {
            let Some(host) = p.host_str() else { continue };
            let host = host.trim_start_matches('[').trim_end_matches(']');
            if let Ok(found) = tokio::net::lookup_host((host, 0)).await {
                out.extend(found.map(|s| s.ip()));
            }
        }
        out
    }

    /// Go's Runner.ExchangeCode: trades the code from a request's Auth tab sign-in for tokens,
    /// through the guard and proxy of Requara's own calls.
    pub async fn exchange_code(
        &self,
        a: &super::spec::Auth,
        vars: &auth::Vars,
        code: &str,
        code_verifier: &str,
        redirect_uri: &str,
    ) -> Result<auth::TokenSet, String> {
        let client = self.own_client(true).await?;
        auth::exchange_code_guarded(
            &client,
            &OAuth2::from_auth(a),
            vars,
            code,
            code_verifier,
            redirect_uri,
            Utc::now().timestamp(),
        )
        .await
    }

    /// For Requara's own calls (OAuth token, scripts' sub-requests): the operator's
    /// proxy, no client certificate.
    pub(super) async fn own_client(&self, verify: bool) -> Result<Guarded, String> {
        let mut o = NetOpts {
            verify,
            allow_private: self.allow_private_network,
            ..Default::default()
        };
        self.operator_proxy(&mut o).await;
        Guarded::new(o).map_err(|e| e.to_string())
    }

    /// Sets the operator's proxy on o: chosen for every request and redirect hop, and
    /// its addresses trusted by the guard (Go: r.Proxy and operatorProxyIPs).
    async fn operator_proxy(&self, o: &mut NetOpts) {
        if self.proxy.is_none() && self.https_proxy.is_none() {
            return;
        }
        let runner = self.clone();
        o.proxy_fn = Some(Arc::new(move |u: &Url| runner.operator_proxy_for(Some(u))));
        o.trusted = self.operator_ips().await;
    }

    /// The operator's proxy for a target, as Go's ProxyFromEnvironment picks it: by
    /// scheme, and none when NO_PROXY names the target.
    fn operator_proxy_for(&self, target: Option<&Url>) -> Option<Url> {
        let Some(t) = target else {
            return self.proxy.clone().or_else(|| self.https_proxy.clone());
        };
        let chosen = if t.scheme() == "https" {
            &self.https_proxy
        } else {
            &self.proxy
        };
        let proxy = chosen.clone()?;
        let host = t.host_str()?;
        (!no_proxy_matches(&self.no_proxy, host, t.port_or_known_default())).then_some(proxy)
    }

    /// Go's requestTransport: the client for one send from its settings.
    async fn request_client(
        &self,
        s: &Settings,
        vars: &Vars,
        lookup: LookupTimer,
        conn: ConnTimer,
        plain_encoding: bool,
    ) -> Result<Guarded, String> {
        let mut o = NetOpts {
            verify: s.verify(),
            allow_private: self.allow_private_network,
            no_redirect: !s.follow(),
            lookup: Some(lookup),
            conn: Some(conn),
            no_gzip: plain_encoding,
            ..Default::default()
        };
        let p = substitute(&s.proxy, vars);
        let p = p.trim();
        if !p.is_empty() {
            let bad =
                "Proxy: use a URL such as http://proxy.example.com:3128 or socks5://127.0.0.1:1080";
            let pu = Url::parse(p).map_err(|_| bad.to_string())?;
            if pu.host_str().is_none_or(str::is_empty)
                || !matches!(pu.scheme(), "http" | "https" | "socks5" | "socks5h")
            {
                return Err(bad.into());
            }
            o.proxy = Some(pu);
        } else {
            self.operator_proxy(&mut o).await;
        }
        // PEMs kept in single-line variables lose their line breaks: repair_pem puts them back.
        let cert = repair_pem(substitute(&s.client_cert, vars).trim());
        let key = repair_pem(substitute(&s.client_key, vars).trim());
        let (cert, key) = (cert.as_str(), key.as_str());
        if !cert.is_empty() || !key.is_empty() {
            let wrap = |m: &str| {
                format!(
                    "Client certificate: {m}. Paste the PEM certificate and its unencrypted PEM key"
                )
            };
            if !cert.contains("-----BEGIN") {
                return Err(wrap("failed to find any PEM data in certificate input"));
            }
            if !key.contains("-----BEGIN") {
                return Err(wrap("failed to find any PEM data in key input"));
            }
            let id = reqwest::Identity::from_pem(format!("{cert}\n{key}\n").as_bytes())
                .map_err(|e| wrap(&e.to_string()))?;
            o.identity = Some(id);
            o.identity_pem = Some(format!("{cert}\n{key}\n"));
        }
        let ca = repair_pem(substitute(&s.ca_cert, vars).trim());
        let ca = ca.as_str();
        if !ca.is_empty() {
            let mut roots = Vec::new();
            for block in ca.split("-----BEGIN CERTIFICATE-----").skip(1) {
                let Some((body, _)) = block.split_once("-----END CERTIFICATE-----") else {
                    continue;
                };
                let pem = format!("-----BEGIN CERTIFICATE-----{body}-----END CERTIFICATE-----\n");
                if let Ok(c) = reqwest::Certificate::from_pem(pem.as_bytes()) {
                    o.roots_pem.push(pem.clone());
                    roots.push(c);
                }
            }
            if roots.is_empty() {
                return Err("CA certificate: no PEM certificate found in it".into());
            }
            o.roots = roots;
        }
        Guarded::new(o).map_err(|e| e.to_string())
    }
}

impl Runner {
    /// Sends one request and reads its answer (Host::exchange).
    pub async fn exchange(&self, call: &Call<'_>, res: &mut SendResult) -> Option<Answer> {
        let (s, vars, timeout) = (call.spec, call.vars, call.timeout);
        let deadline = Instant::now() + timeout;
        let tokio_deadline = tokio::time::Instant::from_std(deadline);
        let timed_out = || format!("Timed out after {}", go_duration(timeout));
        let Ok(method) = Method::from_bytes(call.method.as_bytes()) else {
            res.error = format!("net/http: invalid method {:?}", call.method);
            return None;
        };
        // Go decodes gzip only when it asked for it itself.
        let plain_encoding = call.method == "HEAD"
            || header_lookup(call.headers, "Accept-Encoding").is_some_and(|v| !v.is_empty())
            || header_lookup(call.headers, "Range").is_some_and(|v| !v.is_empty());
        let lookup: LookupTimer = Arc::new(Mutex::new(None));
        let conn: ConnTimer = Default::default();
        let guarded = match self
            .request_client(
                &s.settings,
                vars,
                lookup.clone(),
                conn.clone(),
                plain_encoding,
            )
            .await
        {
            Ok(g) => g,
            Err(e) => {
                res.error = e;
                return None;
            }
        };
        let build = |digest: Option<&str>| -> Result<reqwest::Request, String> {
            build_request(guarded.client(), &method, call, digest)
        };
        // Go refuses these when it sends, so they have a timeline: the total.
        let refused = || {
            let now = Instant::now();
            phases(now, None, Default::default(), now)
        };
        let http_req = match build(None) {
            Ok(r) => r,
            Err(e) => {
                res.error = e;
                res.timeline = refused();
                return None;
            }
        };
        if !matches!(http_req.url().scheme(), "http" | "https") {
            res.timeline = refused();
            res.error = url_error(
                call.method,
                call.url,
                &format!("unsupported protocol scheme {:?}", http_req.url().scheme()),
            );
            return None;
        }
        if let Err(e) = guarded.check(http_req.url()).await {
            res.error = e.to_string();
            return None;
        }
        let start = Instant::now();
        let answered = |r: Result<reqwest::Result<reqwest::Response>, _>| match r {
            Err::<_, tokio::time::error::Elapsed>(_) => Err(timed_out()),
            Ok(Err(e)) => Err(friendly_err(
                &e,
                timeout,
                call.method,
                &guarded.failed_at(call.url),
            )),
            Ok(Ok(r)) => {
                mark_first_byte(&conn);
                Ok(r)
            }
        };
        let mut resp = answered(timeout_at(tokio_deadline, guarded.execute(http_req)).await);
        // HTTP Digest: answer the server's challenge and send again.
        if let Ok(r) = &mut resp
            && s.auth.kind == "digest"
            && r.status().as_u16() == 401
        {
            let challenge = r
                .headers()
                .get("www-authenticate")
                .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
                .unwrap_or_default();
            while let Ok(Ok(Some(_))) = timeout_at(tokio_deadline, r.chunk()).await {}
            let authz = auth::digest_authorization(
                &challenge,
                call.method,
                &call.uri,
                &substitute(&s.auth.username, vars),
                &substitute(&s.auth.password, vars),
            );
            let authz = match authz {
                Ok(a) => a,
                Err(e) => {
                    res.error = e;
                    return None;
                }
            };
            let retry = match build(Some(&authz)) {
                Ok(r) => r,
                Err(e) => {
                    res.error = e;
                    return None;
                }
            };
            resp = answered(timeout_at(tokio_deadline, guarded.execute(retry)).await);
        }
        let dns = *lookup.lock().unwrap_or_else(|e| e.into_inner());
        let conn_marks = *conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut resp = match resp {
            Err(text) => {
                res.duration_ms = start.elapsed().as_millis() as i64;
                res.error = text;
                res.timeline = phases(start, dns, conn_marks, Instant::now());
                return None;
            }
            Ok(r) => r,
        };
        let status = resp.status().as_u16();
        let content_type = resp
            .headers()
            .get("content-type")
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
            .unwrap_or_default();
        let resp_url = resp.url().to_string();
        let set_cookies: Vec<String> = resp
            .headers()
            .get_all("set-cookie")
            .iter()
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
            .collect();
        let mut headers: Vec<KV> = go_headers(&resp)
            .iter()
            .map(|(k, v)| {
                kv(
                    k.as_str(),
                    String::from_utf8_lossy(v.as_bytes()).into_owned(),
                )
            })
            .collect();
        headers.sort_by(|a, b| a.key.cmp(&b.key));

        let mut body_bytes: Vec<u8>;
        let mut read_err: Option<String> = None;
        if is_event_stream(&content_type) {
            // A stream: keep its events; the timeout ends it, as a stop, not a failure.
            let handle = tokio::runtime::Handle::current();
            let reader = ChunkReader {
                resp,
                handle,
                buf: Vec::new(),
                pos: 0,
                deadline,
            };
            let stream = tokio::task::spawn_blocking(move || {
                read_events(reader, start, &|| Instant::now() >= deadline)
            })
            .await
            .expect("the event reader does not panic");
            body_bytes = stream.raw;
            res.events = stream.events;
            res.stream_ended = stream.ended.to_string();
            res.truncated = stream.ended == "limit";
            read_err = stream.err.map(|e| e.to_string());
        } else {
            body_bytes = Vec::new();
            loop {
                match timeout_at(tokio_deadline, resp.chunk()).await {
                    Err(_) => {
                        read_err = Some("context deadline exceeded".into());
                        break;
                    }
                    Ok(Err(e)) => {
                        read_err = Some(read_reason(&e));
                        break;
                    }
                    Ok(Ok(None)) => break,
                    Ok(Ok(Some(c))) => {
                        body_bytes.extend_from_slice(&c);
                        if body_bytes.len() > MAX_BODY {
                            break;
                        }
                    }
                }
            }
            if body_bytes.len() > MAX_BODY {
                body_bytes.truncate(MAX_BODY);
                res.truncated = true;
            }
        }
        let end = Instant::now();
        Some(Answer {
            status,
            url: resp_url,
            headers,
            set_cookies,
            body: body_bytes,
            read_err,
            duration: end.duration_since(start),
            timeline: phases(start, dns, conn_marks, end),
        })
    }
}

/// Go's transport has DisableKeepAlives: an HTTP/1.1 request asks the server to close the
/// connection. A request without a Connection header gets it from the client's default
/// headers (transport.rs); one with its own gets "close" added, as Go's transport adds it,
/// unless it already says close or switches protocol (Connection: upgrade with Upgrade).
/// hyper leaves Connection out of HTTP/2, as Go does.
pub(super) fn close_connection(headers: &mut HeaderMap) {
    let tokens: Vec<String> = headers
        .get_all("connection")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|t| t.trim().to_ascii_lowercase())
        .collect();
    if tokens.is_empty() || tokens.iter().any(|t| t == "close") {
        return;
    }
    if tokens.iter().any(|t| t == "upgrade") && headers.contains_key("upgrade") {
        return;
    }
    headers.append("connection", HeaderValue::from_static("close"));
}

/// Go's build closure: the request with its headers, a default User-Agent, the AWS
/// signature when asked for, and the Digest answer on the retry.
fn build_request(
    client: &reqwest::Client,
    method: &Method,
    w: &Call<'_>,
    digest: Option<&str>,
) -> Result<reqwest::Request, String> {
    let url = Url::parse(w.url).map_err(|e| url_error(w.method, w.url, &e.to_string()))?;
    let mut headers = HeaderMap::new();
    let mut named: Vec<(String, String)> = Vec::new();
    for (k, v) in w.headers {
        // Go's transport writes its own Host and framing headers and ignores these.
        let lk = k.to_ascii_lowercase();
        let name = HeaderName::from_bytes(k.as_bytes()).map_err(|_| {
            url_error(
                w.method,
                w.url,
                &format!("net/http: invalid header field name {k:?}"),
            )
        })?;
        let value = HeaderValue::from_bytes(v.as_bytes()).map_err(|_| {
            url_error(
                w.method,
                w.url,
                &format!("net/http: invalid header field value for {k:?}"),
            )
        })?;
        named.push((k.clone(), v.clone()));
        if matches!(
            lk.as_str(),
            "host" | "content-length" | "transfer-encoding" | "trailer"
        ) {
            continue;
        }
        headers.insert(name, value);
    }
    if headers.get("user-agent").is_none_or(|v| v.is_empty()) {
        headers.insert("user-agent", HeaderValue::from_static("Requara/1.0"));
    }
    close_connection(&mut headers);
    if w.spec.auth.kind == "awsv4" {
        let signed = w.aws_headers(&named).ok_or("Invalid URL")?;
        for (k, v) in signed {
            if let (Ok(n), Ok(v)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(&v),
            ) {
                headers.insert(n, v);
            }
        }
    }
    if let Some(d) = digest {
        let v = HeaderValue::from_str(d).map_err(|e| e.to_string())?;
        headers.insert("authorization", v);
    }
    let mut b = client.request(method.clone(), url).headers(headers);
    if w.body.is_empty() {
        b = empty_body(b, method);
    } else {
        b = b.body(w.body.to_vec());
    }
    b.build()
        .map_err(|e| url_error(w.method, w.url, &e.to_string()))
}

#[cfg(all(test, feature = "native"))]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use crate::runner::spec::Spec;
    use crate::runner::wording::status_text;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const FIXTURES: &str = include_str!("../../../fixtures/runner/send.json");

    /// The Go test server (fxServer in export_send_fixtures_test.go), answer for answer.
    async fn serve() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let (head_end, len) = loop {
                        let n = sock.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..i]).to_lowercase();
                            let len = head
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length:"))
                                .and_then(|v| v.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            break (i + 4, len);
                        }
                    };
                    while buf.len() < head_end + len {
                        let n = sock.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                    let body = String::from_utf8_lossy(&buf[head_end..]).to_string();
                    let mut lines = head.lines();
                    let mut first = lines.next().unwrap_or("").split_whitespace();
                    let method = first.next().unwrap_or("").to_string();
                    let uri = first.next().unwrap_or("/").to_string();
                    let hdr = |name: &str| -> String {
                        head.lines()
                            .skip(1)
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case(name).then(|| v.trim().to_string())
                            })
                            .unwrap_or_default()
                    };
                    let path = uri.split('?').next().unwrap_or("/").to_string();
                    let query = uri.split_once('?').map(|x| x.1).unwrap_or("").to_string();
                    let (code, ct, text, extra): (u16, &str, String, Vec<(&str, &str)>) = match path
                        .as_str()
                    {
                        "/head" => (200, "text/plain", head.clone(), vec![]),
                        "/redir" => (
                            302,
                            "text/plain",
                            String::new(),
                            vec![("Location", "/final")],
                        ),
                        "/final" => (200, "text/plain", "arrived".into(), vec![]),
                        "/cookie" => (
                            200,
                            "text/plain",
                            "ok".into(),
                            vec![
                                ("Set-Cookie", "sid=abc123; Path=/; HttpOnly"),
                                ("Set-Cookie", "theme=dark; Path=/"),
                            ],
                        ),
                        "/missing" => (404, "text/plain", "nope".into(), vec![]),
                        "/teapot" => (418, "text/plain", "short and stout".into(), vec![]),
                        "/sse" => (
                            200,
                            "text/event-stream",
                            "data: one\n\nevent: two\ndata: second\n\n".into(),
                            vec![],
                        ),
                        "/digest" => {
                            if hdr("authorization").starts_with("Digest ") {
                                (200, "text/plain", "digest-ok".into(), vec![])
                            } else {
                                (
                                    401,
                                    "text/plain",
                                    "challenge".into(),
                                    vec![(
                                        "WWW-Authenticate",
                                        "Digest realm=\"r\", nonce=\"abc\", qop=\"auth\", algorithm=MD5",
                                    )],
                                )
                            }
                        }
                        "/gzip" if hdr("accept-encoding").contains("gzip") => (
                            200,
                            "text/plain",
                            String::new(),
                            vec![("Content-Encoding", "gzip")],
                        ),
                        "/gzip" => (200, "text/plain", "zipped body".into(), vec![]),
                        "/secret" => {
                            let t = query
                                .split('&')
                                .find_map(|p| p.strip_prefix("t="))
                                .unwrap_or("");
                            (
                                200,
                                "application/json",
                                format!("{{\"token\":\"{t}\"}}"),
                                vec![],
                            )
                        }
                        _ => {
                            let mut m = std::collections::BTreeMap::new();
                            m.insert("method", method.clone());
                            m.insert("uri", uri.clone());
                            m.insert("contentType", hdr("content-type"));
                            m.insert("authorization", hdr("authorization"));
                            m.insert("cookie", hdr("cookie"));
                            m.insert("xTest", hdr("x-test"));
                            m.insert("acceptEncoding", hdr("accept-encoding"));
                            m.insert("userAgent", hdr("user-agent"));
                            m.insert("body", body.clone());
                            (
                                200,
                                "application/json",
                                format!("{}\n", serde_json::to_string(&m).unwrap()),
                                vec![],
                            )
                        }
                    };
                    // Go gzips "zipped body" for /gzip when the client accepts it.
                    let payload: Vec<u8> = if path == "/gzip" && !text.contains("zipped") {
                        vec![
                            31, 139, 8, 0, 0, 0, 0, 0, 2, 255, 171, 202, 44, 40, 72, 77, 81, 72,
                            202, 79, 169, 4, 0, 192, 19, 205, 119, 11, 0, 0, 0,
                        ]
                    } else {
                        text.into_bytes()
                    };
                    let mut out = format!(
                        "HTTP/1.1 {code} {}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\n",
                        status_text(code),
                        payload.len()
                    );
                    for (k, v) in extra {
                        out.push_str(&format!("{k}: {v}\r\n"));
                    }
                    out.push_str("\r\n");
                    let mut bytes = out.into_bytes();
                    bytes.extend_from_slice(&payload);
                    let _ = sock.write_all(&bytes).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        addr
    }

    /// What varies between runs is dropped, as the Go exporter drops it.
    fn normalize(mut v: Value, addr: &str) -> Value {
        let text = v.to_string().replace(addr, "HOSTPORT");
        v = serde_json::from_str(&text).unwrap();
        let m = v.as_object_mut().unwrap();
        m.remove("timeline");
        m.insert("durationMs".into(), json!(0));
        if let Some(hs) = m.get_mut("headers").and_then(Value::as_array_mut) {
            hs.retain(|h| h["key"] != "date");
        }
        for (field, key) in [("tests", "ms"), ("events", "atMs")] {
            if let Some(list) = m.get_mut(field).and_then(Value::as_array_mut) {
                for x in list {
                    x[key] = json!(0);
                }
            }
        }
        v
    }

    fn map(v: &Value) -> BTreeMap<String, String> {
        v.as_object()
            .map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Replaces Go's TestSendFixtures: every case answers what Go answered, byte for
    /// byte where a client sees it. The Go tests behind the cases are named in
    /// internal/runner/runner_test.go (TestSendWithVariablesScriptsAndRedaction and
    /// the TestSend* tests) and network_test.go (the guard).
    #[tokio::test(flavor = "multi_thread")]
    async fn send_matches_go() {
        let addr = serve().await;
        let cases: Vec<Value> = serde_json::from_str(FIXTURES).unwrap();
        assert!(!cases.is_empty());
        for c in cases {
            let name = c["name"].as_str().unwrap();
            let spec: Spec =
                serde_json::from_str(&c["spec"].to_string().replace("HOSTPORT", &addr)).unwrap();
            let vars: Vars = map(&c["vars"])
                .into_iter()
                .map(|(k, v)| (k, v.replace("HOSTPORT", &addr)))
                .collect();
            let secrets: Vec<String> = c["secrets"]
                .as_array()
                .map(|a| a.iter().map(|s| s.as_str().unwrap().to_string()).collect())
                .unwrap_or_default();
            let runner = Runner {
                allow_private_network: !c["private"].as_bool().unwrap_or(false),
                ..Default::default()
            };
            let res = runner.send(spec, vars, secrets).await;
            let got = normalize(serde_json::to_value(&res).unwrap(), &addr);
            if let Some(why) = c["knownDifference"].as_str() {
                // Go's answer is kept as the target; this fails when the port starts
                // matching, so the mark is removed then.
                assert_ne!(
                    got, c["result"],
                    "{name}: now matches Go, drop knownDifference ({why})"
                );
                continue;
            }
            assert_eq!(got, c["result"], "{name}");
            if c["result"]["error"].is_null() || !c["envChanges"].is_null() {
                assert_eq!(res.env_changes, map(&c["envChanges"]), "{name}: env");
                assert_eq!(
                    res.global_changes,
                    map(&c["globalChanges"]),
                    "{name}: globals"
                );
                assert_eq!(
                    res.collection_changes,
                    map(&c["collectionChanges"]),
                    "{name}: collection"
                );
            }
        }
    }

    /// Go sends no Accept of its own and, with keep-alive off, Connection: close. reqwest
    /// adds Accept: */* when a request has none (a known difference, #1055); a request's own
    /// Accept and Connection are sent as set, with close added as Go adds it.
    #[tokio::test(flavor = "multi_thread")]
    async fn accept_and_connection_headers_are_as_go_sends_them() {
        let addr = serve().await;
        let runner = Runner {
            allow_private_network: true,
            ..Default::default()
        };
        let head = |headers: Vec<(&str, &str)>| {
            let spec = Spec {
                method: "GET".into(),
                url: format!("http://{addr}/head"),
                headers: headers
                    .into_iter()
                    .map(|(k, v)| KV {
                        key: k.into(),
                        value: v.into(),
                        enabled: true,
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            };
            let runner = runner.clone();
            async move {
                let res = runner.send(spec, Vars::new(), vec![]).await;
                assert_eq!(res.error, "");
                let mut lines: Vec<String> = res
                    .body
                    .lines()
                    .skip(1)
                    .map(str::to_ascii_lowercase)
                    .filter(|l| l.starts_with("accept:") || l.starts_with("connection:"))
                    .collect();
                lines.sort();
                lines
            }
        };
        assert_eq!(head(vec![]).await, ["accept: */*", "connection: close"]);
        assert_eq!(
            head(vec![("Accept", "application/json")]).await,
            ["accept: application/json", "connection: close"]
        );
        assert_eq!(
            head(vec![("Connection", "keep-alive")]).await,
            ["accept: */*", "connection: close", "connection: keep-alive"]
        );
        assert_eq!(
            head(vec![("Connection", "Close")]).await,
            ["accept: */*", "connection: close"]
        );
        assert_eq!(
            head(vec![("Connection", "Upgrade"), ("Upgrade", "websocket")]).await,
            ["accept: */*", "connection: upgrade"]
        );
    }

    #[test]
    fn the_server_runner_reads_the_operators_proxy() {
        let r = Runner::from_env(true, |k| {
            match k {
                "HTTP_PROXY" => "proxy.test:3128",
                "https_proxy" => "http://secure.test:8443",
                "NO_PROXY" => "internal.test",
                _ => "",
            }
            .to_string()
        });
        assert!(r.allow_private_network);
        assert_eq!(r.proxy.unwrap().as_str(), "http://proxy.test:3128/");
        assert_eq!(r.https_proxy.unwrap().as_str(), "http://secure.test:8443/");
        assert_eq!(r.no_proxy, "internal.test");
        let r = Runner::from_env(false, |_| String::new());
        assert!(r.proxy.is_none() && r.https_proxy.is_none());
    }

    /// Go's httpproxy NO_PROXY rules (golang.org/x/net/http/httpproxy TestUseProxy).
    #[test]
    fn no_proxy_follows_go_rules() {
        let list = "foo.com, .bar.com, 10.0.0.0/8, 192.168.1.5, baz.org:8080, [::1]";
        assert!(no_proxy_matches(list, "foo.com", Some(80)));
        assert!(no_proxy_matches(list, "a.foo.com", Some(80)));
        assert!(!no_proxy_matches(list, "xfoo.com", Some(80)));
        assert!(no_proxy_matches(list, "a.bar.com", None));
        assert!(!no_proxy_matches(list, "bar.com", None));
        assert!(no_proxy_matches(list, "10.2.3.4", None));
        assert!(!no_proxy_matches(list, "11.2.3.4", None));
        assert!(no_proxy_matches(list, "192.168.1.5", None));
        assert!(no_proxy_matches(list, "baz.org", Some(8080)));
        assert!(no_proxy_matches(
            "[2001:db8::1]:8080",
            "2001:db8::1",
            Some(8080)
        ));
        assert!(!no_proxy_matches(
            "[2001:db8::1]:8080",
            "2001:db8::1",
            Some(80)
        ));
        assert!(!no_proxy_matches(list, "baz.org", Some(80)));
        assert!(no_proxy_matches("*", "anything.test", None));
        assert!(no_proxy_matches("", "localhost", None));
        assert!(no_proxy_matches("", "127.0.0.1", None));
        assert!(!no_proxy_matches("", "example.com", None));
    }

    #[test]
    fn operator_proxy_is_chosen_by_scheme_and_no_proxy() {
        let r = Runner {
            proxy: Some("http://p1:3128".parse().unwrap()),
            https_proxy: Some("http://p2:3128".parse().unwrap()),
            no_proxy: "internal.test".into(),
            ..Default::default()
        };
        let pick = |u: &str| {
            r.operator_proxy_for(Some(&u.parse().unwrap()))
                .map(|p| p.host_str().unwrap().to_string())
        };
        assert_eq!(pick("http://a.test/").as_deref(), Some("p1"));
        assert_eq!(pick("https://a.test/").as_deref(), Some("p2"));
        assert_eq!(pick("https://x.internal.test/"), None);
    }

    #[test]
    fn status_text_is_go_text() {
        assert_eq!(status_text(413), "Request Entity Too Large");
        assert_eq!(status_text(418), "I'm a teapot");
        assert_eq!(status_text(299), "");
    }
    /// A CA, a client certificate it signed and the client's key, in PEM.
    fn client_pki() -> (String, String, String) {
        use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
        let mut ca = CertificateParams::new(vec![]).unwrap();
        ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca = CertifiedIssuer::self_signed(ca, KeyPair::generate().unwrap()).unwrap();
        let key = KeyPair::generate().unwrap();
        let mut leaf = CertificateParams::new(vec![]).unwrap();
        leaf.distinguished_name
            .push(rcgen::DnType::CommonName, "requara-client");
        let cert = leaf.signed_by(&key, &ca).unwrap();
        (ca.pem(), cert.pem(), key.serialize_pem())
    }

    /// A PEM as a single-line field saves it: each line break becomes sep.
    fn one_line(pem: &str, sep: &str) -> String {
        pem.trim().replace('\n', sep)
    }

    #[test]
    fn repair_pem_puts_back_line_breaks() {
        let (ca, cert, key) = client_pki();
        let chain = format!("{cert}{ca}");
        for normal in [
            &ca,
            &cert,
            &key,
            &chain,
            "not a pem",
            "-----BEGIN X----- no end",
            "",
            "-----BEGIN A-----\nAAAA BBBB\n-----END A-----",
            &format!(
                "-----BEGIN PRIVATE KEY----- {} -----END PRIVATE KEY-----",
                "•".repeat(40)
            ),
        ] {
            assert_eq!(repair_pem(normal), normal);
        }
        for sep in [" ", ""] {
            for want in [&cert, &key, &chain] {
                assert_eq!(repair_pem(&one_line(want, sep)), *want, "sep {sep:?}");
            }
        }
    }

    /// A server that gives each path its reply, byte for byte, and keeps the requests it got.
    async fn record(replies: Vec<(&'static str, String)>) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let got: Arc<Mutex<Vec<String>>> = Default::default();
        let seen = got.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut buf = vec![0u8; 8192];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                seen.lock().unwrap().push(head);
                if let Some((_, r)) = replies.iter().find(|(p, _)| *p == path) {
                    let _ = s.write_all(r.as_bytes()).await;
                }
                let _ = s.shutdown().await;
            }
        });
        (base, got)
    }

    async fn send_to(method: &str, url: String) -> SendResult {
        let runner = Runner {
            allow_private_network: true,
            ..Default::default()
        };
        let spec = Spec {
            method: method.into(),
            url,
            ..Default::default()
        };
        runner.send(spec, Vars::new(), vec![]).await
    }

    /// Issue #1073: a failed send says why, in Go's words, and hides the URL's password.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_send_says_why() {
        let bad = "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n".to_string();
        let (base, _) = record(vec![
            ("", bad.clone()),
            (
                "/cut",
                "HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nshort".into(),
            ),
            (
                "/away",
                "HTTP/1.1 302 Found\r\nLocation: /hangup\r\nContent-Length: 0\r\n\r\n".into(),
            ),
        ])
        .await;
        let at = base.trim_start_matches("http://");
        for (method, url, want) in [
            (
                "GET",
                format!("{base}/hangup"),
                format!("Get \"{base}/hangup\": EOF"),
            ),
            (
                "POST",
                format!("http://ann:pw@{at}/hangup"),
                format!("Post \"http://ann:***@{at}/hangup\": EOF"),
            ),
            (
                "GET",
                format!("{base}/away"),
                format!("Get \"{base}/hangup\": EOF"),
            ),
            (
                "GET",
                format!("{base}/cut"),
                "Reading the response failed: unexpected EOF".into(),
            ),
        ] {
            assert_eq!(send_to(method, url).await.error, want);
        }

        // A server that answers an HTTPS client in plain HTTP.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("https://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let _ = s.read(&mut [0u8; 4096]).await;
                let _ = s.write_all(bad.as_bytes()).await;
            }
        });
        assert_eq!(
            send_to("GET", url.clone()).await.error,
            format!("Get \"{url}\": http: server gave HTTP response to HTTPS client")
        );
    }

    /// Issue #1073: the headers listed are the ones Go's transport gives.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_framing_headers_are_not_listed() {
        let ok = "HTTP/1.1 200 OK\r\n";
        let (base, _) = record(vec![
            (
                "/chunked",
                format!(
                    "{ok}Connection: close\r\nTrailer: X-Sum\r\nTransfer-Encoding: chunked\r\nX-A: 1\r\n\r\n2\r\nhi\r\n0\r\nX-Sum: 1\r\n\r\n"
                ),
            ),
            (
                "/keep",
                format!("{ok}Connection: keep-alive\r\nContent-Length: 2\r\n\r\nhi"),
            ),
            (
                "/pragma",
                format!("{ok}Pragma: no-cache\r\nContent-Length: 2\r\n\r\nhi"),
            ),
        ])
        .await;
        for (path, want) in [
            ("/chunked", vec!["x-a"]),
            ("/keep", vec!["connection", "content-length"]),
            ("/pragma", vec!["cache-control", "content-length", "pragma"]),
        ] {
            let res = send_to("GET", format!("{base}{path}")).await;
            assert_eq!(res.body, "hi", "{path}: {}", res.error);
            let names: Vec<&str> = res.headers.iter().map(|h| h.key.as_str()).collect();
            assert_eq!(names, want, "{path}");
        }
    }

    /// Issue #1073: a method that usually has a body says when it has none.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_empty_post_put_or_patch_says_content_length_0() {
        let (base, got) = record(vec![]).await;
        for (method, says) in [
            ("POST", true),
            ("PUT", true),
            ("PATCH", true),
            ("DELETE", false),
            ("GET", false),
        ] {
            send_to(method, format!("{base}/")).await;
            let head = got.lock().unwrap().pop().unwrap().to_lowercase();
            assert_eq!(head.contains("\r\ncontent-length: 0\r\n"), says, "{head}");
            assert!(!head.contains("transfer-encoding"), "{head}");
        }
    }

    /// Go's client goes on as a GET after a 301, 302 or 303, and repeats the request only after
    /// a 307 or 308. A PUT or DELETE sent twice would reach a place it was never meant for.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_redirect_turns_other_methods_into_get() {
        let (other, there) = record(vec![]).await;
        let to = |code: u16| {
            format!("HTTP/1.1 {code} X\r\nLocation: {other}/b\r\nContent-Length: 0\r\n\r\n")
        };
        let codes = [
            ("/301", 301, "GET"),
            ("/302", 302, "GET"),
            ("/303", 303, "GET"),
            ("/307", 307, "PUT"),
        ];
        let (base, _) = record(codes.map(|(p, c, _)| (p, to(c))).to_vec()).await;
        let runner = Runner {
            allow_private_network: true,
            ..Default::default()
        };
        for (path, _, method) in codes {
            let spec: Spec = serde_json::from_value(json!({
                "method": "PUT", "url": format!("{base}{path}"), "bodyMode": "json", "body": "{}",
                "headers": [{"key": "Authorization", "value": "Bearer t", "enabled": true},
                            {"key": "X-Id", "value": "1", "enabled": true}],
            }))
            .unwrap();
            runner.send(spec, Vars::new(), vec![]).await;
            let sent = there.lock().unwrap().pop().unwrap().to_lowercase();
            assert!(
                sent.starts_with(&format!("{} /b ", method.to_lowercase())),
                "{sent}"
            );
            assert_eq!(sent.contains("content-type"), method == "PUT", "{sent}");
            assert!(
                sent.contains("x-id: 1") && sent.contains("authorization: bearer t"),
                "{sent}"
            );
        }
    }

    /// Issue #1070: a connection that fails sends nothing, so the timeline ends with it. Go has
    /// the same test (TestTimelineOfAFailedConnection).
    #[tokio::test(flavor = "multi_thread")]
    async fn the_timeline_of_a_failed_connection() {
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let refused = format!("http://{}", closed.local_addr().unwrap());
        drop(closed);

        let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
        #[allow(deprecated)]
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.cert.der().clone()],
                rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der())
                    .into(),
            )
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(cfg));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let untrusted = format!("https://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                let _ = acceptor.accept(sock).await;
            }
        });

        // Issue #1072: what the first answer took stays when the redirect leads nowhere.
        let (first, _) = record(vec![(
            "/",
            format!("HTTP/1.1 302 Found\r\nLocation: {refused}/\r\nContent-Length: 0\r\n\r\n"),
        )])
        .await;
        let runner = Runner {
            allow_private_network: true,
            ..Default::default()
        };
        for (url, want) in [
            (refused, vec!["Socket wait", "TCP connect"]),
            (
                untrusted,
                vec!["Socket wait", "TCP connect", "TLS handshake"],
            ),
            (
                first,
                vec![
                    "Socket wait",
                    "TCP connect",
                    "Waiting (TTFB)",
                    "Content download",
                ],
            ),
            (
                "http://nope.invalid/".into(),
                vec!["Socket wait", "DNS lookup"],
            ),
        ] {
            let spec = Spec {
                method: "GET".into(),
                url: url.clone(),
                ..Default::default()
            };
            let res = runner.send(spec, Vars::new(), vec![]).await;
            let names: Vec<&str> = res.timeline.iter().map(|p| p.name).collect();
            assert!(!res.error.is_empty(), "{url}");
            assert_eq!(names, want, "{url}: {}", res.error);
        }
    }

    /// Issue #982: a key, chain and CA certificate kept in variables saved without their line
    /// breaks send like the normal ones; what isn't a PEM gives the same errors as before.
    #[tokio::test(flavor = "multi_thread")]
    async fn client_certificate_from_one_line_variables() {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
        let (client_ca, client_cert, client_key) = client_pki();
        let server = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let server_pem = server.cert.pem();
        #[allow(deprecated)]
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_slice(client_ca.as_bytes()).unwrap())
            .unwrap();
        let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
            roots.into(),
            provider.clone(),
        )
        .build()
        .unwrap();
        let cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                vec![server.cert.der().clone()],
                PrivateKeyDer::from_pem_slice(server.signing_key.serialize_pem().as_bytes())
                    .unwrap(),
            )
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(cfg));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(mut s) = acceptor.accept(sock).await else {
                        return;
                    };
                    let mut buf = vec![0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let _ = s
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello")
                        .await;
                    let _ = s.shutdown().await;
                });
            }
        });
        let unrelated = rcgen::generate_simple_self_signed(vec!["other".into()])
            .unwrap()
            .cert
            .pem();
        let runner = Runner {
            allow_private_network: true,
            ..Default::default()
        };
        let send = |vars: Vec<(&str, String)>, settings: Settings| {
            let spec = Spec {
                method: "GET".into(),
                url: format!("https://localhost:{port}/"),
                settings,
                ..Default::default()
            };
            let vars: Vars = vars.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
            runner.send(spec, vars, vec![])
        };
        let settings = Settings {
            client_cert: "{{cert}}".into(),
            client_key: "{{key}}".into(),
            ca_cert: "{{ca}}".into(),
            ..Default::default()
        };
        for sep in ["\n", " ", ""] {
            let res = send(
                vec![
                    ("cert", one_line(&format!("{client_cert}{client_ca}"), sep)),
                    ("key", one_line(&client_key, sep)),
                    ("ca", one_line(&format!("{unrelated}{server_pem}"), sep)),
                ],
                settings.clone(),
            )
            .await;
            assert_eq!(
                (res.error.as_str(), res.body.as_str()),
                ("", "hello"),
                "sep {sep:?}"
            );
        }
        let res = send(
            vec![
                ("cert", client_cert.clone()),
                ("key", "not a key".into()),
                ("ca", server_pem.clone()),
            ],
            settings.clone(),
        )
        .await;
        assert_eq!(
            res.error,
            "Client certificate: failed to find any PEM data in key input. Paste the PEM certificate and its unencrypted PEM key"
        );
        let res = send(
            vec![],
            Settings {
                ca_cert: "not a certificate".into(),
                ..Default::default()
            },
        )
        .await;
        assert_eq!(res.error, "CA certificate: no PEM certificate found in it");
    }
}
