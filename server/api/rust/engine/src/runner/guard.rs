//! The network guard, ported from internal/runner/runner.go (#818). A request
//! may not reach a private or other special-purpose address (BLOCKED_V4 and
//! BLOCKED_V6), whether the host is written as an address or resolves to one. The check runs on the
//! addresses DNS returns, so a name that rebinds to an internal address is
//! refused as well. reqwest does not resolve IP literals, so those are checked
//! on the URL before a request (Guarded::check in transport.rs).

use std::error::Error as StdError;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use rustls::CertificateError;
use rustls::pki_types::{ServerName, UnixTime};

use super::wording::{go_duration, url_error};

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

/// The IPv4 blocks the guard refuses: the ones in IANA's special-purpose registry that are not
/// globally reachable, multicast, and a few more with the reason beside them.
///
/// Left out because they are globally reachable: 192.31.196.0/24 and 192.175.48.0/24 (AS112)
/// and 192.52.193.0/24 (AMT).
const BLOCKED_V4: [(Ipv4Addr, u32); 15] = [
    (Ipv4Addr::new(0, 0, 0, 0), 8),      // "this network", with 0.0.0.0
    (Ipv4Addr::new(10, 0, 0, 0), 8),     // private
    (Ipv4Addr::new(100, 64, 0, 0), 10),  // shared address space (RFC 6598)
    (Ipv4Addr::new(127, 0, 0, 0), 8),    // loopback
    (Ipv4Addr::new(169, 254, 0, 0), 16), // link-local, with cloud metadata
    (Ipv4Addr::new(172, 16, 0, 0), 12),  // private
    // Protocol assignments. Two of its addresses are reachable (192.0.0.9 and .10, for PCP
    // and TURN), but neither is an API.
    (Ipv4Addr::new(192, 0, 0, 0), 24),
    (Ipv4Addr::new(192, 0, 2, 0), 24), // documentation
    // The old 6to4 relays: deprecated, and a relay near the server isn't a public API.
    (Ipv4Addr::new(192, 88, 99, 0), 24),
    (Ipv4Addr::new(192, 168, 0, 0), 16),  // private
    (Ipv4Addr::new(198, 18, 0, 0), 15),   // benchmarking
    (Ipv4Addr::new(198, 51, 100, 0), 24), // documentation
    (Ipv4Addr::new(203, 0, 113, 0), 24),  // documentation
    (Ipv4Addr::new(224, 0, 0, 0), 4),     // multicast
    (Ipv4Addr::new(240, 0, 0, 0), 4),     // reserved, with broadcast
];

/// The same for IPv6. An address that carries an IPv4 address is judged by that one, in
/// blocked.
///
/// Left out because it is globally reachable: 2620:4f:8000::/48 (AS112).
const BLOCKED_V6: [(Ipv6Addr, u32); 12] = [
    // Loopback, unspecified, and the deprecated IPv4-compatible addresses.
    (Ipv6Addr::new(0, 0, 0, 0, 0, 0, 0, 0), 96),
    (Ipv6Addr::new(0x64, 0xff9b, 1, 0, 0, 0, 0, 0), 48), // NAT64 inside one network
    (Ipv6Addr::new(0x100, 0, 0, 0, 0, 0, 0, 0), 64),     // discard-only
    (Ipv6Addr::new(0x100, 0, 0, 1, 0, 0, 0, 0), 64),     // dummy prefix
    // Protocol assignments, with Teredo and benchmarking. The parts that are reachable (PCP,
    // TURN, AMT, AS112, ORCHIDv2, drones' remote ID) are not APIs.
    (Ipv6Addr::new(0x2001, 0, 0, 0, 0, 0, 0, 0), 23),
    (Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 0), 32), // documentation
    (Ipv6Addr::new(0x3fff, 0, 0, 0, 0, 0, 0, 0), 20),     // documentation
    (Ipv6Addr::new(0x5f00, 0, 0, 0, 0, 0, 0, 0), 16),     // segment routing
    (Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0), 7),      // unique local
    (Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0), 10),     // link-local
    (Ipv6Addr::new(0xfec0, 0, 0, 0, 0, 0, 0, 0), 10),     // site-local, deprecated
    (Ipv6Addr::new(0xff00, 0, 0, 0, 0, 0, 0, 0), 8),      // multicast
];

/// The IPv4 address that NAT64 (64:ff9b::/96) or 6to4 (2002::/16) reaches through an IPv6 one.
fn carried_v4(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    let v4 = |high: u16, low: u16| Ipv4Addr::from((u32::from(high) << 16) | u32::from(low));
    match v6.segments() {
        [0x64, 0xff9b, 0, 0, 0, 0, high, low] => Some(v4(high, low)),
        [0x2002, high, low, ..] => Some(v4(high, low)),
        _ => None,
    }
}

/// Whether an address is private, internal or otherwise not a public host. An IPv4-mapped IPv6
/// address is checked as its IPv4 address.
pub fn blocked(ip: IpAddr) -> bool {
    match unmapped(ip) {
        IpAddr::V4(v4) => BLOCKED_V4
            .iter()
            .any(|(net, bits)| (u32::from(v4) ^ u32::from(*net)) >> (32 - bits) == 0),
        IpAddr::V6(v6) => {
            carried_v4(v6).is_some_and(|v4| blocked(IpAddr::V4(v4)))
                || BLOCKED_V6
                    .iter()
                    .any(|(net, bits)| (u128::from(v6) ^ u128::from(*net)) >> (128 - bits) == 0)
        }
    }
}

/// Where a cloud machine or pod gets the token of its own identity: the metadata service of AWS,
/// Azure and Google Cloud, and the credential endpoints of ECS and EKS Pod Identity.
const IDENTITY: [IpAddr; 5] = [
    IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
    IpAddr::V4(Ipv4Addr::new(169, 254, 170, 2)),
    IpAddr::V4(Ipv4Addr::new(169, 254, 170, 23)),
    IpAddr::V6(Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254)),
    IpAddr::V6(Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x23)),
];

/// Whether a request may not go to an address. The operator can allow private networks, but the
/// identity addresses stay refused: with a cloud secrets provider that identity decrypts every
/// secret on the server.
pub fn refused(ip: IpAddr, allow_private: bool) -> bool {
    if !allow_private {
        return blocked(ip);
    }
    match unmapped(ip) {
        IpAddr::V6(v6) if carried_v4(v6).is_some() => {
            carried_v4(v6).is_some_and(|v4| IDENTITY.contains(&IpAddr::V4(v4)))
        }
        ip => IDENTITY.contains(&ip),
    }
}

fn host_ip(host: &str) -> Option<IpAddr> {
    host.trim_matches(['[', ']']).parse::<IpAddr>().ok()
}

/// Refuses a host written as a refused IP address.
pub fn check_literal_host(host: &str, allow_private: bool) -> Result<(), BlockedError> {
    match host_ip(host) {
        Some(ip) if refused(ip, allow_private) => Err(BlockedError { ip: unmapped(ip) }),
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
    match host_ip(host) {
        Some(ip) if refused(ip, allow_private) && !trusted.contains(&ip) => {
            Err(BlockedError { ip: unmapped(ip) })
        }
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

/// The DNS resolver for a client. Addresses the guard refuses are dropped (the
/// operator's own proxy addresses in trusted are let through); if every address
/// is refused, the lookup fails with BlockedError.
#[derive(Debug, Clone, Default)]
pub struct BlockingResolver {
    pub trusted: Vec<IpAddr>,
    pub allow_private: bool,
    pub lookup: Option<LookupTimer>,
}

impl Resolve for BlockingResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        let trusted = self.trusted.clone();
        let allow_private = self.allow_private;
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
            let mut allowed = Vec::new();
            let mut first_blocked = None;
            for a in found {
                if refused(a.ip(), allow_private) && !trusted.contains(&a.ip()) {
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

/// A blocked Fetch, without naming the address.
pub const BLOCKED_FETCH: &str =
    "Blocked: the host is a private or internal address. Requara only calls public hosts.";

/// Go's fetchMessage: a message for a failed Fetch that names no address or port.
pub fn fetch_message(err: &reqwest::Error, timeout: Duration) -> String {
    let src: &(dyn StdError + 'static) = err;
    if chain_has::<BlockedError>(src).is_some() {
        return BLOCKED_FETCH.into();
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn blocked_covers_the_shared_range_and_nothing_beside_it() {
        for ip in [
            "100.64.0.0",
            "100.127.255.255",
            "::ffff:100.64.0.0",
            "::ffff:100.127.255.255",
        ] {
            assert!(blocked(ip.parse().unwrap()), "{ip} should be blocked");
            let host = if ip.contains(':') {
                format!("[{ip}]")
            } else {
                ip.to_string()
            };
            assert!(
                check_literal_host(&host, false).is_err(),
                "{host} as a host"
            );
        }
        for ip in ["100.63.255.255", "100.128.0.0", "::ffff:100.128.0.0"] {
            assert!(!blocked(ip.parse().unwrap()), "{ip} should be allowed");
        }
    }

    #[test]
    fn blocked_covers_the_special_purpose_registries() {
        for ip in [
            "0.255.255.255",
            "192.0.0.1",
            "192.0.2.1",
            "192.88.99.1",
            "198.18.0.0",
            "198.19.255.255",
            "198.51.100.1",
            "203.0.113.1",
            "240.0.0.1",
            "::127.0.0.1",
            "64:ff9b::10.0.0.1",
            "64:ff9b::100.64.0.1",
            "64:ff9b:1::1",
            "100::1",
            "100:0:0:1::1",
            "2001::1",
            "2001:2::1",
            "2001:db8::1",
            "2002:7f00:1::1",
            "3fff::1",
            "5f00::1",
            "fdff::1",
            "febf::1",
            "fec0::1",
            "ff02::1",
        ] {
            assert!(blocked(ip.parse().unwrap()), "{ip} should be blocked");
        }
        for ip in [
            "1.0.0.0",
            "192.0.1.1",
            "192.31.196.1",
            "192.52.193.1",
            "192.175.48.1",
            "198.17.255.255",
            "198.20.0.0",
            "223.255.255.255",
            "64:ff9b::8.8.8.8",
            "2001:200::1",
            "2001:4860:4860::8888",
            "2002:808:808::1",
            "2620:4f:8000::1",
        ] {
            assert!(!blocked(ip.parse().unwrap()), "{ip} should be allowed");
        }
    }

    #[test]
    fn the_identity_addresses_stay_refused_when_private_networks_are_allowed() {
        for ip in [
            "169.254.169.254",
            "::ffff:169.254.169.254",
            "64:ff9b::a9fe:a9fe",
            "169.254.170.2",
            "169.254.170.23",
            "fd00:ec2::254",
            "fd00:ec2::23",
        ] {
            assert!(refused(ip.parse().unwrap(), true), "{ip}");
        }
        for ip in ["127.0.0.1", "10.0.0.1", "169.254.1.1", "::1", "fd00::1"] {
            assert!(!refused(ip.parse().unwrap(), true), "{ip}");
            assert!(refused(ip.parse().unwrap(), false), "{ip}");
        }
    }

    #[test]
    fn a_mapped_address_prints_as_ipv4() {
        let e = check_literal_host("[::ffff:127.0.0.1]", false).unwrap_err();
        assert!(e.to_string().starts_with("Blocked: 127.0.0.1 is"), "{e}");
    }
}
