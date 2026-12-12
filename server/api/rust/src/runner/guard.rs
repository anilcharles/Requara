//! The network guard, ported from internal/runner/runner.go (#818). A request
//! may not reach a private, loopback, link-local or multicast address, whether
//! the host is written as an address or resolves to one. The check runs on the
//! addresses DNS returns, so a name that rebinds to an internal address is
//! refused as well (Go checks the dialled address; the resolver is the same point
//! for a name, since reqwest dials what it resolves).

use std::error::Error as StdError;
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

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

/// Go's blocked: loopback, private (RFC 1918 and fc00::/7), link-local, multicast,
/// unspecified, the IPv4 broadcast address and the cloud metadata address. An
/// IPv4-mapped IPv6 address is checked as its IPv4 address, as Go does.
pub fn blocked(ip: IpAddr) -> bool {
    let ip = match ip {
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(IpAddr::V4)
            .unwrap_or(IpAddr::V6(v6)),
        v4 => v4,
    };
    match ip {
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

/// Refuses a URL whose host is written as a blocked IP address. reqwest does not
/// send IP literals through its resolver, so the send path and Fetch call this
/// first; names are checked by the resolver as they are dialled.
pub fn check_url(url: &reqwest::Url, allow_private: bool) -> Result<(), BlockedError> {
    if allow_private {
        return Ok(());
    }
    match url.host_str() {
        Some(host) => check_literal_host(host),
        None => Ok(()),
    }
}

/// Refuses a host written as an IP address that is blocked.
pub fn check_literal_host(host: &str) -> Result<(), BlockedError> {
    let trimmed = host.trim_start_matches('[').trim_end_matches(']');
    match trimmed.parse::<IpAddr>() {
        Ok(ip) if blocked(ip) => Err(BlockedError { ip }),
        _ => Ok(()),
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
                    return Err(Box::new(BlockedError { ip }) as Box<dyn StdError + Send + Sync>);
                }
                return Err(Box::new(DnsFailure { name: host }) as Box<dyn StdError + Send + Sync>);
            }
            Ok(Box::new(allowed.into_iter()) as Addrs)
        })
    }
}

/// Walks an error's source chain for a guard or DNS error, or an io error kind.
fn chain_has<'a, T: StdError + 'static>(err: &'a (dyn StdError + 'static)) -> Option<&'a T> {
    let mut cur: Option<&(dyn StdError + 'static)> = Some(err);
    while let Some(e) = cur {
        if let Some(t) = e.downcast_ref::<T>() {
            return Some(t);
        }
        cur = e.source();
    }
    None
}

fn chain_refused(err: &(dyn StdError + 'static)) -> bool {
    let mut cur: Option<&(dyn StdError + 'static)> = Some(err);
    while let Some(e) = cur {
        if let Some(io) = e.downcast_ref::<std::io::Error>() {
            return io.kind() == std::io::ErrorKind::ConnectionRefused;
        }
        cur = e.source();
    }
    false
}

/// Go's friendlyErr: the message a caller shows for a failed send.
pub fn friendly_err(err: &reqwest::Error, timeout_secs: u64) -> String {
    let src: &(dyn StdError + 'static) = err;
    if let Some(b) = chain_has::<BlockedError>(src) {
        return b.to_string();
    }
    if err.is_timeout() {
        return format!("Timed out after {}s", timeout_secs);
    }
    if let Some(d) = chain_has::<DnsFailure>(src) {
        return format!("Could not resolve host {}", d.name);
    }
    if chain_refused(src) {
        return "Connection refused".into();
    }
    err.to_string()
}

/// Go's fetchMessage: a message for a failed Fetch that names no address or port.
pub fn fetch_message(err: &reqwest::Error, timeout_secs: u64) -> String {
    let src: &(dyn StdError + 'static) = err;
    if chain_has::<BlockedError>(src).is_some() {
        return "Blocked: the host is a private or internal address. Requara only calls public hosts."
            .into();
    }
    if err.is_timeout() {
        return format!("Timed out after {}s", timeout_secs);
    }
    if chain_has::<DnsFailure>(src).is_some() {
        return "Could not resolve the host".into();
    }
    if chain_refused(src) {
        return "Connection refused".into();
    }
    "Could not connect to the host".into()
}
