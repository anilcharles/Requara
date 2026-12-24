//! The network guard, ported from internal/runner/runner.go (#818). A request
//! may not reach a private, loopback, link-local or multicast address, whether
//! the host is written as an address or resolves to one. The check runs on the
//! addresses DNS returns, so a name that rebinds to an internal address is
//! refused as well. reqwest does not resolve IP literals, so those are checked
//! on the URL before a request (Guarded::check in transport.rs).

use std::error::Error as StdError;
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use rustls::CertificateError;
use rustls::pki_types::{ServerName, UnixTime};

/// Go's blockedErr: a request was refused because its address is internal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedError {
    pub ip: IpAddr,
}

impl fmt::Display for BlockedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Blocked: {} is a private or internal address. Requara only calls public hosts.",
            self.ip
        )
    }
}

impl StdError for BlockedError {}

/// A name that DNS could not resolve (Go's *net.DNSError for a lookup).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsFailure {
    pub name: String,
}

impl fmt::Display for DnsFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "could not resolve {}", self.name)
    }
}

impl StdError for DnsFailure {}

/// Go's net.IP.String: an IPv4-mapped IPv6 address prints as its IPv4 form.
pub fn unmapped(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(IpAddr::V4)
            .unwrap_or(IpAddr::V6(v6)),
        v4 => v4,
    }
}

/// Go's blocked: loopback, private (RFC 1918 and fc00::/7), link-local, multicast,
/// unspecified and the IPv4 broadcast address. An IPv4-mapped IPv6 address is
/// checked as its IPv4 address, as Go does.
pub fn blocked(ip: IpAddr) -> bool {
    match unmapped(ip) {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_unspecified()
                || v4.is_broadcast()
        }
        IpAddr::V6(v6) => {
            let seg = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg & 0xfe00) == 0xfc00 // unique local, fc00::/7
                || (seg & 0xffc0) == 0xfe80 // link-local unicast, fe80::/10
        }
    }
}

fn host_ip(host: &str) -> Option<IpAddr> {
    host.trim_matches(['[', ']']).parse::<IpAddr>().ok()
}

/// Refuses a host written as a blocked IP address.
pub fn check_literal_host(host: &str) -> Result<(), BlockedError> {
    match host_ip(host) {
        Some(ip) if blocked(ip) => Err(BlockedError { ip: unmapped(ip) }),
        _ => Ok(()),
    }
}

/// Refuses a proxy whose address is blocked (Go's dial guard on a proxy). The
/// operator's own proxies, in trusted, pass.
pub fn check_proxy_host(
    host: &str,
    allow_private: bool,
    trusted: &[IpAddr],
) -> Result<(), BlockedError> {
    if allow_private {
        return Ok(());
    }
    match host_ip(host) {
        Some(ip) if blocked(ip) && !trusted.contains(&ip) => Err(BlockedError { ip: unmapped(ip) }),
        _ => Ok(()),
    }
}

/// Go's checkHost, used when a request goes through a proxy: the target host is
/// resolved here and refused if any of its addresses is blocked, since the proxy
/// would otherwise resolve it. A lookup that fails passes, as in Go (the proxy
/// answers it if it can).
pub async fn check_proxied_host(host: &str) -> Result<(), BlockedError> {
    if host_ip(host).is_some() {
        return Ok(());
    }
    match tokio::net::lookup_host((host, 0)).await {
        Err(_) => Ok(()),
        Ok(addrs) => {
            for a in addrs {
                if blocked(a.ip()) {
                    return Err(BlockedError {
                        ip: unmapped(a.ip()),
                    });
                }
            }
            Ok(())
        }
    }
}

/// When a DNS lookup started and finished (Go's DNSStart and DNSDone).
pub type LookupTimer = Arc<Mutex<Option<(Instant, Instant)>>>;

/// The DNS resolver for a client. With enforce on, addresses the guard blocks are
/// dropped (the operator's own proxy addresses in trusted are let through); if
/// every address is blocked, the lookup fails with BlockedError. With it off the
/// lookup only runs, so the timing still counts.
#[derive(Debug, Clone, Default)]
pub struct BlockingResolver {
    pub trusted: Vec<IpAddr>,
    pub enforce: bool,
    pub lookup: Option<LookupTimer>,
}

impl Resolve for BlockingResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        let trusted = self.trusted.clone();
        let enforce = self.enforce;
        let timer = self.lookup.clone();
        Box::pin(async move {
            let began = Instant::now();
            let looked = tokio::net::lookup_host((host.as_str(), 0)).await;
            if let Some(t) = &timer {
                *t.lock().unwrap_or_else(|e| e.into_inner()) = Some((began, Instant::now()));
            }
            let found: Vec<SocketAddr> = looked
                .map_err(|_| DnsFailure { name: host.clone() })?
                .collect();
            if !enforce {
                return Ok(Box::new(found.into_iter()) as Addrs);
            }
            let mut allowed = Vec::new();
            let mut first_blocked = None;
            for a in found {
                if blocked(a.ip()) && !trusted.contains(&a.ip()) {
                    first_blocked.get_or_insert(a.ip());
                } else {
                    allowed.push(a);
                }
            }
            if allowed.is_empty() {
                if let Some(ip) = first_blocked {
                    return Err(Box::new(BlockedError { ip: unmapped(ip) })
                        as Box<dyn StdError + Send + Sync>);
                }
                return Err(Box::new(DnsFailure { name: host }) as Box<dyn StdError + Send + Sync>);
            }
            Ok(Box::new(allowed.into_iter()) as Addrs)
        })
    }
}

/// An error and its causes, from the outermost to the innermost. An io::Error made from
/// another error names that error's own source as its source, so the walk steps into it.
fn causes<'a>(
    err: &'a (dyn StdError + 'static),
) -> impl Iterator<Item = &'a (dyn StdError + 'static)> {
    std::iter::successors(Some(err), |e| {
        let e: &'a (dyn StdError + 'static) = *e;
        let made_from = e
            .downcast_ref::<std::io::Error>()
            .and_then(|io| io.get_ref());
        match made_from {
            Some(inner) => Some(inner as &(dyn StdError + 'static)),
            None => e.source(),
        }
    })
}

/// Looks through an error's causes for a guard or DNS error.
pub(super) fn chain_has<'a, T: StdError + 'static>(
    err: &'a (dyn StdError + 'static),
) -> Option<&'a T> {
    causes(err).find_map(|e| e.downcast_ref::<T>())
}

fn chain_refused(err: &(dyn StdError + 'static)) -> bool {
    chain_has::<std::io::Error>(err)
        .is_some_and(|io| io.kind() == std::io::ErrorKind::ConnectionRefused)
}

/// A certificate marked as a CA was used by a server. rustls has no variant for it.
pub(super) fn is_ca_as_server(e: &CertificateError) -> bool {
    matches!(e, CertificateError::Other(o) if o.to_string() == "CaUsedAsEndEntity")
}

/// Why a certificate was refused, in the words of Go's crypto/x509.
fn certificate_reason(e: &CertificateError) -> String {
    let date = |t: &UnixTime| {
        chrono::DateTime::from_timestamp(t.as_secs() as i64, 0)
            .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
            .unwrap_or_default()
    };
    match e {
        CertificateError::UnknownIssuer => "certificate signed by unknown authority".into(),
        // A self-signed certificate that is marked as a CA, as `openssl req -x509` makes it.
        e if is_ca_as_server(e) => "certificate signed by unknown authority".into(),
        CertificateError::ExpiredContext { time, not_after } => format!(
            "certificate has expired or is not yet valid: current time {} is after {}",
            date(time),
            date(not_after)
        ),
        CertificateError::NotValidYetContext { time, not_before } => format!(
            "certificate has expired or is not yet valid: current time {} is before {}",
            date(time),
            date(not_before)
        ),
        CertificateError::NotValidForNameContext {
            expected,
            presented,
        } => {
            let host = expected.to_str();
            // rustls lists the names as DnsName("a.test") and IpAddress(10.0.0.1).
            let is_ip = matches!(expected, ServerName::IpAddress(_));
            let kind = if is_ip { "IpAddress(" } else { "DnsName(" };
            let names: Vec<&str> = presented
                .iter()
                .filter_map(|n| n.strip_prefix(kind)?.strip_suffix(')'))
                .map(|n| n.trim_matches('"'))
                .collect();
            match (names.is_empty(), is_ip) {
                (true, true) => format!(
                    "cannot validate certificate for {host} because it doesn't contain any IP SANs"
                ),
                (true, false) => {
                    format!("certificate is not valid for any names, but wanted to match {host}")
                }
                _ => format!("certificate is valid for {}, not {host}", names.join(", ")),
            }
        }
        other => other.to_string(),
    }
}

/// What went wrong in a failed send: Go's own words for a refused certificate, an HTTP answer
/// to an HTTPS request and a connection that ended (eof), else the innermost cause. reqwest's
/// outer message only says that sending failed.
fn reason(err: &(dyn StdError + 'static), eof: &str) -> String {
    match chain_has::<rustls::Error>(err) {
        Some(rustls::Error::InvalidCertificate(c)) => {
            return format!(
                "tls: failed to verify certificate: x509: {}",
                certificate_reason(c)
            );
        }
        // The first bytes were no TLS record. rustls doesn't keep them, so an answer in a third
        // protocol is called HTTP too.
        Some(rustls::Error::InvalidMessage(rustls::InvalidMessage::InvalidContentType)) => {
            return "http: server gave HTTP response to HTTPS client".into();
        }
        _ => {}
    }
    let ended = causes(err).any(|e| {
        e.downcast_ref::<hyper::Error>()
            .is_some_and(hyper::Error::is_incomplete_message)
            || e.downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == std::io::ErrorKind::UnexpectedEof)
    });
    if ended {
        return eof.into();
    }
    causes(err)
        .last()
        .map(|e| e.to_string())
        .unwrap_or_default()
}

/// Why reading a response's body failed (the text after "Reading the response failed: ").
pub fn read_reason(err: &reqwest::Error) -> String {
    reason(err, "unexpected EOF")
}

/// The Op of Go's url.Error for a method.
fn url_error_op(method: &str) -> String {
    match method {
        "" | "GET" => "Get".into(),
        "HEAD" => "Head".into(),
        "POST" => "Post".into(),
        "PUT" => "Put".into(),
        "PATCH" => "Patch".into(),
        "DELETE" => "Delete".into(),
        "CONNECT" => "Connect".into(),
        "OPTIONS" => "Options".into(),
        "TRACE" => "Trace".into(),
        m => m.to_string(),
    }
}

/// Go's stripPassword: the password in a URL's user info shows as ***.
fn strip_password(url: &str) -> String {
    let start = url.find("://").map_or(0, |i| i + 3);
    let end = url[start..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |i| start + i);
    let Some(at) = url[start..end].rfind('@').map(|i| start + i) else {
        return url.to_string();
    };
    match url[start..at].find(':') {
        Some(colon) => format!("{}:***{}", &url[..start + colon], &url[at..]),
        None => url.to_string(),
    }
}

/// A transport error as Go's client words it: Op "url": message.
pub(super) fn url_error(method: &str, url: &str, msg: &str) -> String {
    format!(
        "{} \"{}\": {}",
        url_error_op(method),
        strip_password(url),
        msg
    )
}

/// Go's friendlyErr: the message a caller shows for a failed send. method is the
/// first request's, url the address that failed (after a redirect, where it led). timeout is
/// the send's timeout, printed as Go prints a time.Duration.
pub fn friendly_err(err: &reqwest::Error, timeout: Duration, method: &str, url: &str) -> String {
    let src: &(dyn StdError + 'static) = err;
    if let Some(b) = chain_has::<BlockedError>(src) {
        return b.to_string();
    }
    if err.is_timeout() {
        return format!("Timed out after {}", go_duration(timeout));
    }
    if let Some(d) = chain_has::<DnsFailure>(src) {
        return format!("Could not resolve host {}", d.name);
    }
    if chain_refused(src) {
        return "Connection refused".into();
    }
    url_error(method, url, &reason(src, "EOF"))
}

/// Go's fetchMessage: a message for a failed Fetch that names no address or port.
pub fn fetch_message(err: &reqwest::Error, timeout: Duration) -> String {
    let src: &(dyn StdError + 'static) = err;
    if chain_has::<BlockedError>(src).is_some() {
        return "Blocked: the host is a private or internal address. Requara only calls public hosts."
            .into();
    }
    if err.is_timeout() {
        return format!("Timed out after {}", go_duration(timeout));
    }
    if chain_has::<DnsFailure>(src).is_some() {
        return "Could not resolve the host".into();
    }
    if chain_refused(src) {
        return "Connection refused".into();
    }
    "Could not connect to the host".into()
}

/// Go's time.Duration.String: "0s", "1.5s", "30s", "1m0s", "1h0m0s", "1.5ms".
pub fn go_duration(d: Duration) -> String {
    let nanos = d.as_nanos();
    if nanos == 0 {
        return "0s".into();
    }
    if nanos < 1_000_000_000 {
        let (unit, div) = if nanos < 1_000 {
            ("ns", 1)
        } else if nanos < 1_000_000 {
            ("µs", 1_000)
        } else {
            ("ms", 1_000_000)
        };
        return format!("{}{}", fraction(nanos, div), unit);
    }
    let hours = nanos / 3_600_000_000_000;
    let rest = nanos % 3_600_000_000_000;
    let minutes = rest / 60_000_000_000;
    let secs = rest % 60_000_000_000;
    let mut out = String::new();
    if hours > 0 {
        out.push_str(&format!("{hours}h"));
    }
    if hours > 0 || minutes > 0 {
        out.push_str(&format!("{minutes}m"));
    }
    out.push_str(&format!("{}s", fraction(secs, 1_000_000_000)));
    out
}

/// value/unit as a decimal with no trailing zeros in the fraction.
fn fraction(value: u128, unit: u128) -> String {
    let whole = value / unit;
    let rem = value % unit;
    if rem == 0 {
        return whole.to_string();
    }
    let width = unit.ilog10() as usize;
    let digits = format!("{:0width$}", rem, width = width);
    format!("{}.{}", whole, digits.trim_end_matches('0'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_duration_prints_like_go() {
        assert_eq!(go_duration(Duration::from_millis(1500)), "1.5s");
        assert_eq!(go_duration(Duration::from_secs(30)), "30s");
        assert_eq!(go_duration(Duration::from_secs(60)), "1m0s");
        assert_eq!(go_duration(Duration::from_secs(90)), "1m30s");
        assert_eq!(go_duration(Duration::from_secs(3600)), "1h0m0s");
        assert_eq!(go_duration(Duration::from_micros(1500)), "1.5ms");
        assert_eq!(go_duration(Duration::from_nanos(1)), "1ns");
        assert_eq!(go_duration(Duration::ZERO), "0s");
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

    #[test]
    fn an_error_url_hides_its_password() {
        for (url, want) in [
            ("https://a.test/x?q=1", "https://a.test/x?q=1"),
            ("https://ann:pa:ss@a.test/x", "https://ann:***@a.test/x"),
            ("https://ann@a.test", "https://ann@a.test"),
            (
                "https://a.test/x?to=u:p@b.test",
                "https://a.test/x?to=u:p@b.test",
            ),
        ] {
            assert_eq!(
                url_error("POST", url, "EOF"),
                format!("Post \"{want}\": EOF")
            );
        }
    }

    #[test]
    fn a_mapped_address_prints_as_ipv4() {
        let e = check_literal_host("[::ffff:127.0.0.1]").unwrap_err();
        assert!(e.to_string().starts_with("Blocked: 127.0.0.1 is"), "{e}");
    }
}
