//! The HTTP client for one send, and Fetch, ported from internal/runner/runner.go
//! (#818). The guard (guard.rs) covers every address reqwest dials: the resolver
//! checks names, Guarded::check checks IP literals and, through a proxy, the
//! target's name, and redirects are checked too.

use std::error::Error as StdError;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::header;
use reqwest::redirect::Policy;
use reqwest::{Method, Url};

use super::conn_timing::{ConnTimer, TimingLayer, mark_first_byte, tls_config};
use super::guard::{
    BLOCKED_FETCH, BlockedError, BlockingResolver, LookupTimer, check_literal_host,
    check_proxied_host, check_proxy_host, fetch_message, friendly_err,
};
use super::wording::go_duration;

/// Go's Settings timeouts: a connect is given 10 seconds, a Fetch 20 in all.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(20);

/// Go's redirect limit (http.Client's default).
const MAX_REDIRECTS: usize = 10;

pub type BoxErr = Box<dyn StdError + Send + Sync>;

/// How one send reaches the network (Go's netOpts).
#[derive(Default)]
pub struct NetOpts {
    /// Off: a self-signed or unknown certificate is accepted (Go's InsecureSkipVerify).
    pub verify: bool,
    /// The proxy for this send; None sends direct (no environment proxy is read).
    pub proxy: Option<Url>,
    /// Addresses the guard lets through: the operator's proxy.
    pub trusted: Vec<IpAddr>,
    /// Client certificate and key (Go's Certificates).
    pub identity: Option<reqwest::Identity>,
    /// Extra root certificates added to the system pool (Go's RootCAs).
    pub roots: Vec<reqwest::Certificate>,
    /// The operator allows private networks: only the cloud identity addresses are refused.
    pub allow_private: bool,
    /// Redirects are not followed (the request's Follow redirects setting is off).
    pub no_redirect: bool,
    /// Records when the DNS lookup ran, for the timeline.
    pub lookup: Option<LookupTimer>,
    /// Records the connect and TLS marks, for the timeline.
    pub conn: Option<ConnTimer>,
    /// The PEM texts behind roots and identity, so the timing TLS config can be built.
    pub roots_pem: Vec<String>,
    pub identity_pem: Option<String>,
    /// The operator's proxy, chosen per request (and per redirect hop) as Go's
    /// Proxy func is; used when proxy is None.
    pub proxy_fn: Option<ProxyFn>,
    /// Go sends Accept-Encoding: gzip, and decodes, only when the request has no
    /// Accept-Encoding or Range header and is not a HEAD; otherwise this is on.
    pub no_gzip: bool,
    /// The redirects of the send that is running.
    pub redirects: SharedRedirects,
}

/// The redirects of the send that is running, shared with the client's redirect policy.
#[derive(Default)]
pub struct Redirects {
    /// Where the last redirect led; errors name it.
    at: Option<Url>,
    /// Guarded::execute follows the redirects: the policy checks one and stops.
    by_hand: bool,
    /// The policy let a redirect through and stopped at it.
    stopped: bool,
    /// How many redirects execute followed.
    followed: usize,
}

pub type SharedRedirects = Arc<Mutex<Redirects>>;

fn lock(r: &SharedRedirects) -> std::sync::MutexGuard<'_, Redirects> {
    r.lock().unwrap_or_else(|e| e.into_inner())
}

/// Picks the proxy for a URL; None sends direct.
pub type ProxyFn = Arc<dyn Fn(&Url) -> Option<Url> + Send + Sync>;

/// Builds the client for one send. Keep-alive is off, as in Go (every send
/// measures a fresh connection).
pub fn build_client(o: NetOpts) -> Result<reqwest::Client, BoxErr> {
    // Go's transport has DisableKeepAlives, so an HTTP/1.1 request says Connection: close
    // unless it has a Connection header of its own (hyper leaves it out of HTTP/2).
    let mut close = reqwest::header::HeaderMap::new();
    close.insert(
        reqwest::header::CONNECTION,
        reqwest::header::HeaderValue::from_static("close"),
    );
    let mut b = reqwest::Client::builder()
        .default_headers(close)
        .danger_accept_invalid_certs(!o.verify)
        // With the timeline, its layer limits the connect and then the handshake, as Go does.
        .connect_timeout(if o.conn.is_some() {
            CONNECT_TIMEOUT * 3
        } else {
            CONNECT_TIMEOUT
        })
        .pool_max_idle_per_host(0)
        .gzip(!o.no_gzip)
        .redirect(if o.no_redirect {
            Policy::none()
        } else {
            redirect_policy(o.allow_private, o.conn.clone(), o.redirects.clone())
        });
    b = match &o.proxy {
        Some(u) => {
            if let Some(host) = u.host_str() {
                check_proxy_host(host, o.allow_private, &o.trusted)?;
            }
            b.proxy(reqwest::Proxy::all(u.as_str())?)
        }
        None => match o.proxy_fn.clone() {
            Some(f) => b.proxy(reqwest::Proxy::custom(move |u| f(u))),
            None => b.no_proxy(),
        },
    };
    // Built once: it reads the system certificates.
    let timed_cfg = o.conn.as_ref().and_then(|marks| {
        tls_config(
            o.verify,
            &o.roots_pem,
            o.identity_pem.as_deref(),
            marks.clone(),
        )
    });
    if timed_cfg.is_none() {
        if let Some(id) = o.identity {
            b = b.identity(id);
        }
        for r in o.roots {
            b = b.add_root_certificate(r);
        }
    }
    if let Some(marks) = o.conn.clone() {
        if let Some(cfg) = timed_cfg {
            b = b.use_preconfigured_tls(cfg);
        }
        b = b.connector_layer(TimingLayer {
            marks,
            lookup: o.lookup.clone(),
            limit: CONNECT_TIMEOUT,
        });
    }
    b = b.dns_resolver(Arc::new(BlockingResolver {
        trusted: o.trusted,
        allow_private: o.allow_private,
        lookup: o.lookup,
    }));
    Ok(b.build()?)
}

/// Go's CheckRedirect: at most 10 redirects, and no redirect to a blocked
/// address written as an IP (names are checked by the resolver when dialled). The answer that
/// redirects is a first byte on the timeline, as in Go: it stays when the next connection fails.
fn redirect_policy(
    allow_private: bool,
    marks: Option<ConnTimer>,
    redirects: SharedRedirects,
) -> Policy {
    Policy::custom(move |attempt| {
        if let Some(m) = &marks {
            mark_first_byte(m);
        }
        let mut r = lock(&redirects);
        r.at = Some(attempt.url().clone());
        if r.followed + attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error("stopped after 10 redirects");
        }
        let host = attempt.url().host_str();
        if let Some(Err(e)) = host.map(|h| check_literal_host(h, allow_private)) {
            return attempt.error(e);
        }
        if !matches!(attempt.url().scheme(), "http" | "https") {
            let why = format!("unsupported protocol scheme {:?}", attempt.url().scheme());
            return attempt.error(why);
        }
        if r.by_hand {
            r.stopped = true;
            return attempt.stop();
        }
        attempt.follow()
    })
}

/// Go's isDomainOrSubdomain on two URLs' hosts; ports don't count.
fn same_or_subdomain(to: &Url, from: &Url) -> bool {
    match (to.host(), from.host()) {
        (Some(url::Host::Domain(t)), Some(url::Host::Domain(f))) => {
            t == f || t.strip_suffix(f).is_some_and(|sub| sub.ends_with('.'))
        }
        (t, f) => t == f,
    }
}

/// A URL as the Referer of the request it redirects to: without its user info.
fn referer_of(url: &Url) -> Option<header::HeaderValue> {
    let mut from = url.clone();
    let _ = from.set_username("");
    let _ = from.set_password(None);
    from.set_fragment(None);
    from.as_str().parse().ok()
}

/// Why Guarded::execute has no answer.
#[derive(Debug)]
pub enum SendError {
    Http(reqwest::Error),
    /// A redirect led to a host the guard refuses.
    Blocked(BlockedError),
}

impl From<reqwest::Error> for SendError {
    fn from(e: reqwest::Error) -> Self {
        Self::Http(e)
    }
}

impl SendError {
    /// The message a caller shows (see guard::friendly_err).
    pub fn friendly(&self, timeout: Duration, method: &str, url: &str) -> String {
        match self {
            Self::Http(e) => friendly_err(e, timeout, method, url),
            Self::Blocked(b) => b.to_string(),
        }
    }
}

/// A client with its guard settings, for sends and for Fetch.
pub struct Guarded {
    client: reqwest::Client,
    allow_private: bool,
    proxied: bool,
    proxy_fn: Option<ProxyFn>,
    redirects: SharedRedirects,
}

impl Guarded {
    pub fn new(o: NetOpts) -> Result<Self, BoxErr> {
        let allow_private = o.allow_private;
        let proxied = o.proxy.is_some();
        let proxy_fn = o.proxy_fn.clone();
        let redirects = o.redirects.clone();
        Ok(Self {
            client: build_client(o)?,
            allow_private,
            proxied,
            proxy_fn,
            redirects,
        })
    }

    /// Sends a request and follows its redirects as Go's client does, which differs from reqwest:
    /// after a 301, 302 or 303 every method but GET and HEAD goes on as a GET (reqwest sends a
    /// PUT or DELETE again after a 301 or 302), and credentials go along to another port or
    /// scheme of the same host, so to https too, and to its subdomains. Each address a redirect
    /// leads to is checked as the first one is (check), which the caller does.
    pub async fn execute(&self, req: reqwest::Request) -> Result<reqwest::Response, SendError> {
        *lock(&self.redirects) = Redirects {
            by_hand: true,
            ..Default::default()
        };
        let (first, mut headers) = (req.url().clone(), req.headers().clone());
        let referer = headers.get(header::REFERER).cloned();
        let (mut method, mut req) = (req.method().clone(), req);
        loop {
            let again = req.try_clone();
            let resp = self.client.execute(req).await?;
            let next = {
                let mut r = lock(&self.redirects);
                r.followed += 1;
                std::mem::take(&mut r.stopped).then(|| r.at.clone())
            };
            let Some(next) = next.flatten() else {
                return Ok(resp);
            };
            self.check(&next).await.map_err(SendError::Blocked)?;
            let mut body = again.and_then(|mut r| r.body_mut().take());
            if matches!(resp.status().as_u16(), 301..=303) {
                body = None;
                if !matches!(method, Method::GET | Method::HEAD) {
                    method = Method::GET;
                }
                for h in [
                    header::CONTENT_TYPE,
                    header::CONTENT_LENGTH,
                    header::CONTENT_ENCODING,
                    header::CONTENT_LANGUAGE,
                    header::CONTENT_LOCATION,
                ] {
                    headers.remove(h);
                }
            }
            if !same_or_subdomain(&next, &first) {
                for h in [
                    header::AUTHORIZATION,
                    header::COOKIE,
                    header::HeaderName::from_static("cookie2"),
                    header::PROXY_AUTHORIZATION,
                    header::PROXY_AUTHENTICATE,
                    header::WWW_AUTHENTICATE,
                ] {
                    headers.remove(h);
                }
            }
            headers.remove(header::REFERER);
            if !(resp.url().scheme() == "https" && next.scheme() == "http")
                && let Some(v) = referer.clone().or_else(|| referer_of(resp.url()))
            {
                headers.insert(header::REFERER, v);
            }
            let mut b = self
                .client
                .request(method.clone(), next)
                .headers(headers.clone());
            if let Some(body) = body {
                b = b.body(body);
            }
            req = b.build()?;
        }
    }

    /// The address a failed send was at: where the last redirect led, else url as written.
    pub fn failed_at(&self, url: &str) -> String {
        lock(&self.redirects)
            .at
            .as_ref()
            .map_or_else(|| url.to_string(), Url::to_string)
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    /// Checks a URL before it is sent: an IP-literal host, and through a proxy the
    /// target's name (Go's checkHost). The resolver covers names sent direct.
    pub async fn check(&self, url: &Url) -> Result<(), BlockedError> {
        let Some(host) = url.host_str() else {
            return Ok(());
        };
        check_literal_host(host, self.allow_private)?;
        if self.allow_private {
            return Ok(());
        }
        let via_fn = self.proxy_fn.as_ref().is_some_and(|f| f(url).is_some());
        if self.proxied || via_fn {
            check_proxied_host(host).await?;
        }
        Ok(())
    }

    /// Downloads a URL for an import (Go's Fetch): the same guard, a 20 second
    /// limit, and limit bytes at most.
    pub async fn fetch(&self, raw_url: &str, limit: u64) -> Result<Vec<u8>, FetchError> {
        self.fetch_within(FETCH_TIMEOUT, raw_url, limit).await
    }

    async fn fetch_within(
        &self,
        time: Duration,
        raw_url: &str,
        limit: u64,
    ) -> Result<Vec<u8>, FetchError> {
        let url = match Url::parse(raw_url) {
            Ok(u) if u.scheme() == "http" || u.scheme() == "https" => u,
            _ => {
                return Err(FetchError {
                    msg: "enter an http or https URL".into(),
                    cause: None,
                });
            }
        };
        tokio::time::timeout(time, self.download(url, limit))
            .await
            .unwrap_or_else(|_| {
                Err(FetchError {
                    msg: format!("Timed out after {}", go_duration(time)),
                    cause: None,
                })
            })
    }

    /// fetch without its time limit.
    async fn download(&self, url: Url, limit: u64) -> Result<Vec<u8>, FetchError> {
        let fail = |e: SendError| match e {
            SendError::Http(e) => FetchError {
                msg: fetch_message(&e, FETCH_TIMEOUT),
                cause: Some(e.to_string()),
            },
            SendError::Blocked(b) => FetchError {
                msg: BLOCKED_FETCH.into(),
                cause: Some(b.to_string()),
            },
        };
        self.check(&url)
            .await
            .map_err(|b| fail(SendError::Blocked(b)))?;
        let req = self.client.get(url).build().map_err(|e| fail(e.into()))?;
        let mut resp = self.execute(req).await.map_err(fail)?;
        if resp.status().as_u16() >= 400 {
            return Err(FetchError {
                msg: format!(
                    "the server answered {} {}",
                    resp.status().as_u16(),
                    resp.status().canonical_reason().unwrap_or("")
                ),
                cause: None,
            });
        }
        let mut body = Vec::new();
        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    body.extend_from_slice(&chunk);
                    if body.len() as u64 > limit {
                        break;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    return Err(FetchError {
                        msg: "the connection broke while reading the file".into(),
                        cause: Some(e.to_string()),
                    });
                }
            }
        }
        if body.len() as u64 > limit {
            return Err(FetchError {
                msg: format!("file is larger than {} MB", limit >> 20),
                cause: None,
            });
        }
        Ok(body)
    }
}

/// A failed Fetch (Go's FetchError): msg is safe to show and names no address or
/// port; cause is the full error, for the server log.
#[derive(Debug)]
pub struct FetchError {
    pub msg: String,
    pub cause: Option<String>,
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl StdError for FetchError {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// A local HTTP server: each path gets its reply, and the connection closes after.
    async fn serve(replies: Vec<(&'static str, &'static str)>) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    return;
                };
                let replies = replies.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]).to_string();
                    let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let reply = replies
                        .iter()
                        .find(|(p, _)| *p == path)
                        .map(|(_, r)| *r)
                        .unwrap_or("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    let _ = s.write_all(reply.as_bytes()).await;
                    let _ = s.shutdown().await;
                });
            }
        });
        addr
    }

    fn ok(body: &'static str) -> &'static str {
        Box::leak(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
            .into_boxed_str(),
        )
    }

    fn guarded(allow_private: bool) -> Guarded {
        Guarded::new(NetOpts {
            verify: true,
            allow_private,
            ..Default::default()
        })
        .unwrap()
    }

    /// Go's TestProxyDoesNotBypassGuard, first half: a private target is blocked by default.
    #[tokio::test]
    async fn a_loopback_target_is_blocked_unless_private_networks_are_allowed() {
        let addr = serve(vec![("/", ok("reached"))]).await;
        let url: Url = format!("http://{addr}/").parse().unwrap();
        let text = guarded(false).check(&url).await.unwrap_err().to_string();
        assert!(
            text.starts_with("Blocked: 127.0.0.1 is a private or internal address."),
            "{text}"
        );
        let body = guarded(true).fetch(url.as_str(), 1 << 20).await.unwrap();
        assert_eq!(body, b"reached");
    }

    /// Go's TestProxyDoesNotBypassGuard, the operator's proxy on a private address
    /// may be used, but the private target still may not be.
    #[tokio::test]
    async fn a_private_target_through_the_operator_proxy_is_blocked() {
        let proxy: Url = "http://127.0.0.1:3128".parse().unwrap();
        let g = Guarded::new(NetOpts {
            verify: true,
            proxy: Some(proxy),
            trusted: vec!["127.0.0.1".parse().unwrap()],
            ..Default::default()
        })
        .expect("the operator's own proxy is allowed");
        let target: Url = "http://169.254.169.254/latest/meta-data".parse().unwrap();
        assert!(g.check(&target).await.is_err());
    }

    /// Go's TestProxyDoesNotBypassGuard, second half: a person's own proxy on a
    /// private address is blocked.
    #[test]
    fn a_personal_proxy_on_a_private_address_is_blocked() {
        let proxy: Url = "http://127.0.0.1:3128".parse().unwrap();
        let err = build_client(NetOpts {
            verify: true,
            proxy: Some(proxy),
            ..Default::default()
        })
        .err()
        .unwrap_or_else(|| panic!("a private personal proxy is refused"));
        assert!(err.to_string().starts_with("Blocked: 127.0.0.1"), "{err}");
    }

    /// Go's checkHost: through a proxy, a name that resolves to an internal address
    /// is refused before the proxy sees it.
    #[tokio::test]
    async fn a_name_that_resolves_to_a_private_address_is_refused_through_a_proxy() {
        let g = Guarded::new(NetOpts {
            verify: true,
            proxy: Some("http://127.0.0.1:3128".parse().unwrap()),
            trusted: vec!["127.0.0.1".parse().unwrap()],
            ..Default::default()
        })
        .unwrap();
        let target: Url = "http://localhost:1/".parse().unwrap();
        let text = g.check(&target).await.unwrap_err().to_string();
        assert!(text.starts_with("Blocked:"), "{text}");
    }

    /// Go's CheckRedirect: a redirect to a blocked address is refused. The first hop
    /// is a loopback literal this client does not check, so the redirect target is
    /// what the policy must refuse.
    #[tokio::test]
    async fn a_redirect_to_a_blocked_address_is_refused() {
        let target = serve(vec![("/", ok("secret"))]).await;
        let first = serve(vec![(
            "/",
            Box::leak(
                format!("HTTP/1.1 302 Found\r\nLocation: http://{target}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .into_boxed_str(),
            ),
        )])
        .await;
        let client = build_client(NetOpts {
            verify: true,
            ..Default::default()
        })
        .unwrap();
        let err = client
            .get(format!("http://{first}/"))
            .send()
            .await
            .unwrap_err();
        let text = crate::runner::guard::friendly_err(&err, Duration::from_secs(30), "GET", "");
        assert!(text.starts_with("Blocked: 127.0.0.1"), "{text}");
    }

    /// Every hop of a send through a proxy has its target's name looked up here, not only the
    /// first: the proxy would connect to it.
    #[tokio::test]
    async fn a_redirect_to_a_private_name_is_refused_through_a_proxy() {
        let proxy = serve(vec![
            (
                "http://203.0.113.1/",
                "HTTP/1.1 302 Found\r\nLocation: http://localhost/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            ),
            ("http://localhost/", ok("secret")),
        ])
        .await;
        let g = Guarded::new(NetOpts {
            verify: true,
            proxy: Some(format!("http://{proxy}").parse().unwrap()),
            trusted: vec![proxy.ip()],
            ..Default::default()
        })
        .unwrap();
        let first = "http://203.0.113.1/";
        let e = g.execute(g.client().get(first).build().unwrap()).await;
        let e = e.unwrap_err().friendly(FETCH_TIMEOUT, "GET", first);
        assert!(e.starts_with("Blocked:"), "{e}");
        let e = g.fetch(first, 1 << 20).await.unwrap_err();
        assert!(e.msg.starts_with("Blocked:"), "{}", e.msg);
    }

    /// The limit covers the file too, not only the wait for the answer to begin.
    #[tokio::test]
    async fn a_file_that_stops_halfway_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let _ = s.read(&mut [0u8; 4096]).await;
            let _ = (s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nhalf")).await;
            std::future::pending::<()>().await;
        });
        let g = guarded(true);
        let read = g.fetch_within(Duration::from_secs(1), &url, 1 << 20);
        let e = tokio::time::timeout(FETCH_TIMEOUT, read).await;
        assert_eq!(e.unwrap().unwrap_err().msg, "Timed out after 1s");
    }

    #[tokio::test]
    async fn fetch_refuses_a_file_over_the_limit_and_a_blocked_host() {
        let addr = serve(vec![("/big", ok("0123456789"))]).await;
        let url = format!("http://{addr}/big");
        let e = guarded(true).fetch(&url, 4).await.unwrap_err();
        assert_eq!(e.msg, "file is larger than 0 MB");
        let e = guarded(false).fetch(&url, 1 << 20).await.unwrap_err();
        assert!(
            e.msg.starts_with("Blocked: the host is a private"),
            "{}",
            e.msg
        );
        let e = guarded(false)
            .fetch("ftp://example.com/x", 1 << 20)
            .await
            .unwrap_err();
        assert_eq!(e.msg, "enter an http or https URL");
    }

    /// Go's proxy handling accepts a SOCKS5 proxy (Proxy: socks5://); the socks
    /// feature in Cargo.toml lets the Rust client build with one. This checks the
    /// build only; that sends go through the proxy is not tested here.
    #[tokio::test]
    async fn a_socks5_proxy_builds_a_client() {
        let proxy: Url = "socks5://127.0.0.1:9".parse().unwrap();
        let g = Guarded::new(NetOpts {
            verify: true,
            proxy: Some(proxy),
            trusted: vec!["127.0.0.1".parse().unwrap()],
            allow_private: true,
            ..Default::default()
        })
        .expect("socks5 proxy must build");
        let err = g
            .fetch("http://example.invalid/", 1 << 20)
            .await
            .unwrap_err();
        assert!(!err.to_string().contains("builder error"), "{err}");
    }

    // --- timeline phases (#904): each test replaces the Go tracer's httptrace
    // checks; Go has no test of its own for them, so these are new.

    use crate::runner::conn_timing::ConnTimer;
    use crate::runner::guard::LookupTimer;
    use crate::runner::timings::{Phase, phases};
    use std::time::Instant;

    struct Timed {
        phases: Vec<Phase>,
    }

    impl Timed {
        fn names(&self) -> Vec<&'static str> {
            self.phases.iter().map(|p| p.name).collect()
        }
    }

    /// Sends one GET through a client built with the timing hooks and returns the
    /// timeline the pipeline would build.
    async fn timed_get(url: &str, proxy: Option<Url>, verify: bool) -> Timed {
        let lookup: LookupTimer = Default::default();
        let conn: ConnTimer = Default::default();
        let g = Guarded::new(NetOpts {
            verify,
            allow_private: true,
            lookup: Some(lookup.clone()),
            conn: Some(conn.clone()),
            proxy,
            ..Default::default()
        })
        .unwrap();
        let start = Instant::now();
        let resp = g.client().get(url).send().await.unwrap();
        mark_first_byte(&conn);
        let _ = resp.bytes().await.unwrap();
        let end = Instant::now();
        let dns = *lookup.lock().unwrap();
        let marks = *conn.lock().unwrap();
        Timed {
            phases: phases(start, dns, marks, end),
        }
    }

    fn assert_ordered(t: &Timed) {
        let mut at = 0.0;
        for p in &t.phases {
            assert!(
                p.start_ms + 1e-6 >= at - 1e-6 || p.name == "Request sent",
                "{:?}",
                t.phases
            );
            assert!(p.ms >= 0.0);
            at = at.max(p.start_ms);
        }
    }

    #[tokio::test]
    async fn an_http_send_has_the_connect_and_sent_phases() {
        let addr = serve(vec![("/", ok("hi"))]).await;
        // A name, so the lookup runs.
        let t = timed_get(&format!("http://localhost:{}/", addr.port()), None, true).await;
        assert_eq!(
            t.names(),
            [
                "Socket wait",
                "DNS lookup",
                "TCP connect",
                "Request sent",
                "Waiting (TTFB)",
                "Content download"
            ],
            "{:?}",
            t.phases
        );
        assert_ordered(&t);
        // An IP literal has no lookup.
        let t = timed_get(&format!("http://{addr}/"), None, true).await;
        assert!(!t.names().contains(&"DNS lookup"), "{:?}", t.phases);
        assert!(t.names().contains(&"TCP connect"));
    }

    /// A throwaway self-signed certificate for localhost, made once per test run.
    fn test_cert() -> &'static (String, String) {
        static CERT: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
        CERT.get_or_init(|| {
            let k =
                rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()])
                    .unwrap();
            (k.cert.pem(), k.signing_key.serialize_pem())
        })
    }

    fn tls_server_config() -> Arc<rustls::ServerConfig> {
        use rustls::pki_types::pem::PemObject;
        let (cert, key) = test_cert();
        let chain: Vec<_> = rustls::pki_types::CertificateDer::pem_slice_iter(cert.as_bytes())
            .collect::<Result<_, _>>()
            .unwrap();
        let key = rustls::pki_types::PrivateKeyDer::from_pem_slice(key.as_bytes()).unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        Arc::new(
            rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(chain, key)
                .unwrap(),
        )
    }

    /// A local https server with the fixture certificate.
    async fn serve_tls() -> SocketAddr {
        let acceptor = tokio_rustls::TlsAcceptor::from(tls_server_config());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((s, _)) = listener.accept().await else {
                    return;
                };
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(mut s) = acceptor.accept(s).await else {
                        return;
                    };
                    let mut buf = vec![0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let _ = s.write_all(ok("secure").as_bytes()).await;
                    let _ = s.shutdown().await;
                });
            }
        });
        addr
    }

    #[tokio::test]
    async fn an_https_send_has_a_tls_phase_after_the_connect() {
        let addr = serve_tls().await;
        let t = timed_get(&format!("https://localhost:{}/", addr.port()), None, false).await;
        assert_eq!(
            t.names(),
            [
                "Socket wait",
                "DNS lookup",
                "TCP connect",
                "TLS handshake",
                "Request sent",
                "Waiting (TTFB)",
                "Content download"
            ],
            "{:?}",
            t.phases
        );
        assert_ordered(&t);
        let tls = t.phases.iter().find(|p| p.name == "TLS handshake").unwrap();
        let tcp = t.phases.iter().find(|p| p.name == "TCP connect").unwrap();
        assert!(
            tls.start_ms + 1e-6 >= tcp.start_ms + tcp.ms,
            "{:?}",
            t.phases
        );
        assert!(tls.ms > 0.0);
    }

    #[tokio::test]
    async fn a_trusted_ca_certificate_is_checked_for_verified_https() {
        let addr = serve_tls().await;
        let pem = test_cert().0.clone();
        let conn: ConnTimer = Default::default();
        let mk = |roots_pem: Vec<String>| {
            Guarded::new(NetOpts {
                verify: true,
                allow_private: true,
                conn: Some(conn.clone()),
                roots_pem,
                ..Default::default()
            })
            .unwrap()
        };
        let url = format!("https://localhost:{}/", addr.port());
        // Unknown to the system: refused.
        assert!(mk(vec![]).client().get(&url).send().await.is_err());
        // Given as the request's CA certificate: accepted, and timed.
        let resp = mk(vec![pem]).client().get(&url).send().await.unwrap();
        assert_eq!(resp.bytes().await.unwrap(), "secure");
        assert!(conn.lock().unwrap().tls_done.is_some());
    }

    #[test]
    fn credentials_follow_a_redirect_to_the_same_host_and_its_subdomains() {
        let u = |s: &str| s.parse::<Url>().unwrap();
        for (from, to, want) in [
            ("http://a.test/", "https://a.test/", true),
            ("http://a.test/", "http://a.test:8080/", true),
            ("http://a.test/", "http://api.a.test/", true),
            ("http://api.a.test/", "http://a.test/", false),
            ("http://a.test/", "http://nota.test/", false),
            ("http://a.test/", "http://b.test/", false),
            ("http://10.0.0.1/", "http://10.0.0.1:81/", true),
            ("http://0.0.0.1/", "http://10.0.0.1/", false),
        ] {
            assert_eq!(same_or_subdomain(&u(to), &u(from)), want, "{from} {to}");
        }
    }

    /// What Go's crypto/x509 says of each certificate, and that naming a CA certificate the
    /// server uses itself is enough to trust it, for its own names only.
    #[tokio::test]
    async fn a_refused_certificate_says_why() {
        async fn serve(p: rcgen::CertificateParams) -> (u16, String) {
            let key = rcgen::KeyPair::generate().unwrap();
            let cert = p.self_signed(&key).unwrap();
            #[allow(deprecated)]
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let cfg = rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![cert.der().clone()],
                    rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
                )
                .unwrap();
            let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move {
                while let Ok((s, _)) = listener.accept().await {
                    if let Ok(mut s) = acceptor.accept(s).await {
                        let _ = s.read(&mut [0u8; 4096]).await;
                        let _ = s.write_all(ok("secure").as_bytes()).await;
                        let _ = s.shutdown().await;
                    }
                }
            });
            (port, cert.pem())
        }
        let named = |n: &str| rcgen::CertificateParams::new(vec![n.to_string()]).unwrap();
        let mut ca = named("127.0.0.1");
        ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let mut other_ca = named("a.test");
        other_ca.is_ca = ca.is_ca;
        let mut old = named("127.0.0.1");
        old.not_after = rcgen::date_time_ymd(2020, 1, 2);
        old.not_before = rcgen::date_time_ymd(2020, 1, 1);

        let unknown = "certificate signed by unknown authority";
        let no_ip =
            "cannot validate certificate for 127.0.0.1 because it doesn't contain any IP SANs";
        // (certificate, the send trusts it, what the send says)
        for (params, trust, want) in [
            (named("127.0.0.1"), false, Some(unknown)),
            (named("127.0.0.1"), true, None),
            (ca.clone(), false, Some(unknown)),
            (ca, true, None),
            (other_ca, true, Some(no_ip)),
            (named("a.test"), false, Some(no_ip)),
            (
                named("10.0.0.1"),
                false,
                Some("certificate is valid for 10.0.0.1, not 127.0.0.1"),
            ),
            (old, true, Some("is after 2020-01-02T00:00:00Z")),
        ] {
            let (port, pem) = serve(params).await;
            let url = format!("https://127.0.0.1:{port}/");
            let g = Guarded::new(NetOpts {
                verify: true,
                allow_private: true,
                conn: Some(Default::default()),
                roots_pem: if trust { vec![pem] } else { vec![] },
                ..Default::default()
            })
            .unwrap();
            let sent = g.client().get(&url).send().await;
            match want {
                None => assert!(sent.is_ok(), "{sent:?}"),
                Some(why) => {
                    let e = crate::runner::guard::friendly_err(
                        &sent.unwrap_err(),
                        FETCH_TIMEOUT,
                        "GET",
                        &url,
                    );
                    let start = format!("Get \"{url}\": tls: failed to verify certificate: x509: ");
                    assert!(e.starts_with(&start) && e.ends_with(why), "{e}");
                }
            }
        }
    }

    /// A minimal CONNECT proxy: it tunnels to the host in the request line.
    async fn serve_proxy() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut c, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = c.read(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]).to_string();
                    let target = head.split_whitespace().nth(1).unwrap_or("").to_string();
                    let Ok(mut up) = tokio::net::TcpStream::connect(&target).await else {
                        return;
                    };
                    let _ = c
                        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                        .await;
                    let _ = tokio::io::copy_bidirectional(&mut c, &mut up).await;
                });
            }
        });
        addr
    }

    #[tokio::test]
    async fn an_https_send_through_a_proxy_keeps_the_tls_phase() {
        let addr = serve_tls().await;
        let proxy = serve_proxy().await;
        let t = timed_get(
            &format!("https://127.0.0.1:{}/", addr.port()),
            Some(format!("http://{proxy}").parse().unwrap()),
            false,
        )
        .await;
        for n in [
            "TCP connect",
            "TLS handshake",
            "Request sent",
            "Content download",
        ] {
            assert!(t.names().contains(&n), "{n} in {:?}", t.phases);
        }
        assert_ordered(&t);
    }

    /// A minimal SOCKS5 proxy: no authentication, CONNECT to an IPv4 address.
    async fn serve_socks() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut c, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut b = [0u8; 262];
                    let _ = c.read(&mut b).await; // greeting
                    let _ = c.write_all(&[5, 0]).await;
                    let n = c.read(&mut b).await.unwrap_or(0);
                    if n < 10 || b[3] != 1 {
                        return;
                    }
                    let target = SocketAddr::from((
                        [b[4], b[5], b[6], b[7]],
                        u16::from_be_bytes([b[8], b[9]]),
                    ));
                    let Ok(mut up) = tokio::net::TcpStream::connect(target).await else {
                        return;
                    };
                    let _ = c.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                    let _ = tokio::io::copy_bidirectional(&mut c, &mut up).await;
                });
            }
        });
        addr
    }

    #[tokio::test]
    async fn a_socks5_send_has_the_connect_and_tls_phases() {
        let addr = serve_tls().await;
        let socks = serve_socks().await;
        let t = timed_get(
            &format!("https://127.0.0.1:{}/", addr.port()),
            Some(format!("socks5://{socks}").parse().unwrap()),
            false,
        )
        .await;
        for n in [
            "TCP connect",
            "TLS handshake",
            "Request sent",
            "Content download",
        ] {
            assert!(t.names().contains(&n), "{n} in {:?}", t.phases);
        }
        assert_ordered(&t);
    }
}
