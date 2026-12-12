//! The HTTP client for one send, and Fetch, ported from internal/runner/runner.go
//! (#818). The guard (guard.rs) sits in the resolver and on redirects, so
//! every dialled address is checked unless the operator allowed private
//! networks.

use std::net::IpAddr;
use std::time::Duration;

use reqwest::redirect::Policy;

use super::guard::{BlockingResolver, check_literal_host, check_url, fetch_message, friendly_err};

/// Go's Settings timeouts: a connect is given 10 seconds, a Fetch 20 in all.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(20);

/// Go's redirect limit (http.Client's default).
const MAX_REDIRECTS: usize = 10;

/// How one send reaches the network (Go's netOpts).
#[derive(Default)]
pub struct NetOpts {
    /// Off: a self-signed or unknown certificate is accepted (Go's InsecureSkipVerify).
    pub verify: bool,
    /// The proxy for this send; None sends direct (no environment proxy is read).
    pub proxy: Option<reqwest::Proxy>,
    /// Addresses the guard lets through: the operator's proxy.
    pub trusted: Vec<IpAddr>,
    /// Client certificate and key, in PEM (Go's Certificates).
    pub identity: Option<reqwest::Identity>,
    /// Extra root certificates added to the system pool (Go's RootCAs).
    pub roots: Vec<reqwest::Certificate>,
    /// The operator allows private networks: the guard is off.
    pub allow_private: bool,
    /// Records when the DNS lookup ran, for the timeline.
    pub lookup: Option<crate::runner::guard::LookupTimer>,
}

/// Builds the client for one send. Keep-alive is off, as in Go (every send
/// measures a fresh connection).
pub fn build_client(o: NetOpts) -> reqwest::Result<reqwest::Client> {
    let mut b = reqwest::Client::builder()
        .danger_accept_invalid_certs(!o.verify)
        .connect_timeout(CONNECT_TIMEOUT)
        .pool_max_idle_per_host(0)
        .redirect(redirect_policy(o.allow_private));
    b = match o.proxy {
        Some(p) => b.proxy(p),
        None => b.no_proxy(),
    };
    if let Some(id) = o.identity {
        b = b.identity(id);
    }
    for r in o.roots {
        b = b.add_root_certificate(r);
    }
    b = b.dns_resolver(std::sync::Arc::new(BlockingResolver {
        trusted: o.trusted,
        enforce: !o.allow_private,
        lookup: o.lookup,
    }));
    b.build()
}

/// Go's CheckRedirect: at most 10 redirects, and no redirect to a blocked
/// address written as an IP (names are checked by the resolver when dialled).
fn redirect_policy(allow_private: bool) -> Policy {
    Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error("stopped after 10 redirects");
        }
        let literal = attempt.url().host_str().filter(|_| !allow_private);
        if let Some(Err(e)) = literal.map(check_literal_host) {
            return attempt.error(e);
        }
        attempt.follow()
    })
}

/// A failed Fetch (Go's FetchError): msg is safe to show, and it names no address
/// or port; the reqwest error is the full cause, for the server log.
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

impl std::error::Error for FetchError {}

/// Downloads a URL for an import, with the same guard as Send (Go's Fetch).
/// limit is the largest body accepted, in bytes.
pub async fn fetch(
    client: &reqwest::Client,
    raw_url: &str,
    limit: u64,
    allow_private: bool,
) -> Result<Vec<u8>, FetchError> {
    let parsed = reqwest::Url::parse(raw_url).ok();
    let url = match parsed {
        Some(u) if u.scheme() == "http" || u.scheme() == "https" => u,
        _ => {
            return Err(FetchError {
                msg: "enter an http or https URL".into(),
                cause: None,
            });
        }
    };
    if let Err(e) = check_url(&url, allow_private) {
        return Err(FetchError {
            msg: "Blocked: the host is a private or internal address. Requara only calls public hosts.".into(),
            cause: Some(e.to_string()),
        });
    }
    let secs = FETCH_TIMEOUT.as_secs();
    let fail = |e: reqwest::Error| FetchError {
        msg: fetch_message(&e, secs),
        cause: Some(e.to_string()),
    };
    let resp = tokio::time::timeout(FETCH_TIMEOUT, client.get(raw_url).send())
        .await
        .map_err(|_| FetchError {
            msg: format!("Timed out after {}s", secs),
            cause: None,
        })?
        .map_err(fail)?;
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
    let mut resp = resp;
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

/// The message a caller shows for a send error (Go's friendlyErr), for callers
/// that build on this client.
pub fn send_error_text(e: &reqwest::Error) -> String {
    friendly_err(e, CONNECT_TIMEOUT.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::guard::blocked;
    use std::net::SocketAddr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// A local HTTP server: every request gets the reply for its path, closed after.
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

    fn guarded() -> reqwest::Client {
        build_client(NetOpts {
            verify: true,
            ..Default::default()
        })
        .unwrap()
    }

    fn open() -> reqwest::Client {
        build_client(NetOpts {
            verify: true,
            allow_private: true,
            ..Default::default()
        })
        .unwrap()
    }

    /// Go's TestProxyDoesNotBypassGuard: a private target is blocked by default.
    #[tokio::test]
    async fn a_loopback_target_is_blocked_unless_private_networks_are_allowed() {
        let addr = serve(vec![("/", ok("reached"))]).await;
        let url = format!("http://{addr}/");
        let text = check_url(&url.parse().unwrap(), false)
            .unwrap_err()
            .to_string();
        assert!(
            text.starts_with("Blocked: 127.0.0.1 is a private or internal address."),
            "{text}"
        );
        let body = open().get(&url).send().await.unwrap().text().await.unwrap();
        assert_eq!(body, "reached");
    }

    /// Go's checkHost on redirects: a redirect to a blocked address is refused.
    #[tokio::test]
    async fn a_redirect_to_a_blocked_address_is_refused() {
        let target = serve(vec![("/", ok("secret"))]).await;
        let first = serve(vec![(
            "/",
            Box::leak(format!("HTTP/1.1 302 Found\r\nLocation: http://{target}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_boxed_str()),
        )])
        .await;
        let err = guarded()
            .get(format!("http://{first}/"))
            .send()
            .await
            .unwrap_err();
        assert!(
            friendly_err(&err, 10).starts_with("Blocked:"),
            "{}",
            friendly_err(&err, 10)
        );
    }

    #[test]
    fn blocked_covers_the_addresses_go_blocks() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.9",
            "192.168.1.1",
            "169.254.169.254",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "fc00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::",
        ] {
            assert!(blocked(ip.parse().unwrap()), "{ip} should be blocked");
        }
        for ip in ["8.8.8.8", "1.1.1.1", "2606:4700:4700::1111", "172.32.0.1"] {
            assert!(!blocked(ip.parse().unwrap()), "{ip} should be allowed");
        }
    }

    #[tokio::test]
    async fn fetch_refuses_a_file_over_the_limit_and_a_blocked_host() {
        let addr = serve(vec![("/big", ok("0123456789"))]).await;
        let e = fetch(&open(), &format!("http://{addr}/big"), 4, true)
            .await
            .unwrap_err();
        assert_eq!(e.msg, "file is larger than 0 MB");
        let e = fetch(&guarded(), &format!("http://{addr}/big"), 1 << 20, false)
            .await
            .unwrap_err();
        assert!(
            e.msg.starts_with("Blocked: the host is a private"),
            "{}",
            e.msg
        );
        let e = fetch(&guarded(), "ftp://example.com/x", 1 << 20, false)
            .await
            .unwrap_err();
        assert_eq!(e.msg, "enter an http or https URL");
    }
}
