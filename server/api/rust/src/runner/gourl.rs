//! The parts of Go's url.Parse that the authorize URL depends on (#858): which
//! URLs parse, and how the scheme, authority, path and fragment come back out
//! of url.String. The query is handled by the caller.

/// A URL as Go's url.Parse splits it. The authority, path and fragment are
/// written as url.String writes them.
#[derive(Debug, Clone, PartialEq)]
pub struct GoUrl {
    pub scheme: String,
    /// The authority as url.String writes it (userinfo and host), without the "//".
    pub authority: String,
    /// The path as url.String writes it (EscapedPath).
    pub path: String,
    /// The raw query, without the "?", when there is a "?".
    pub raw_query: Option<String>,
    /// The fragment as url.String writes it (EscapedFragment), without the "#".
    pub fragment: Option<String>,
}

fn is_unreserved(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'~')
}

/// Go's validEncoded: bytes that may stay as written in a path or fragment.
fn valid_as_written(c: u8) -> bool {
    is_unreserved(c) || b"!$&'()*+,;=:@[]%".contains(&c)
}

/// Go's shouldEscape for encodePath: sub-delims (but not !()*), ':', '@', '/' and
/// unreserved bytes stay when escaping; the rest are escaped.
fn path_keeps(c: u8) -> bool {
    is_unreserved(c)
        || matches!(
            c,
            b'$' | b'&' | b'+' | b',' | b'/' | b':' | b';' | b'=' | b'@'
        )
}

/// Go's shouldEscape for encodeFragment: the reserved set and !()* stay; the
/// single quote is escaped.
fn fragment_keeps(c: u8) -> bool {
    is_unreserved(c) || b"!$&()*+,/:;=?@".contains(&c)
}

/// Go's unescape check: every % must be followed by two hex digits.
fn escapes_ok(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if i + 2 >= b.len() || !b[i + 1].is_ascii_hexdigit() || !b[i + 2].is_ascii_hexdigit() {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    true
}

/// Go's unescape in host mode: escapes must be hex, and a %XX that decodes below
/// 0x80 is refused, except %25 (the IPv6 zone separator).
fn host_escapes_ok(s: &str) -> bool {
    if !escapes_ok(s) {
        return false;
    }
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if &b[i..i + 3] != b"%25" && b[i + 1] < b'8' {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    true
}

/// Go's validUserinfo, plus its escape check.
fn userinfo_ok(s: &str) -> bool {
    escapes_ok(s)
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-._:~!$&'()*+,;=%@".contains(&c))
}

/// Go's parseHost checks: a bracketed host must be an IPv6 address with an
/// optional %25 zone; otherwise the host, port and escapes must be valid.
fn host_ok(host_part: &str) -> bool {
    let (host, port) = if let Some(rest) = host_part.strip_prefix('[') {
        let Some(end) = rest.rfind(']') else {
            return false;
        };
        let after = &rest[end + 1..];
        let port = match after.strip_prefix(':') {
            Some(p) => p,
            None if after.is_empty() => "",
            None => return false,
        };
        if !ipv6_literal_ok(&rest[..end]) {
            return false;
        }
        (&rest[..end], port)
    } else {
        // Go refuses more than one ':' outside brackets (a host with a port has one).
        if host_part.matches(':').count() > 1 {
            return false;
        }
        match host_part.rsplit_once(':') {
            Some((h, p)) => (h, p),
            None => (host_part, ""),
        }
    };
    if !port.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if !host_escapes_ok(host_part) {
        return false;
    }
    // Brackets belong only to an IPv6 literal.
    if !host_part.starts_with('[') && host.contains(['[', ']']) {
        return false;
    }
    host.bytes()
        .all(|c| c >= 0x80 || is_unreserved(c) || b"!$&'()*+,;=:[]<>\"%".contains(&c))
}

/// An IPv6 address, with an optional %25 zone that is not empty.
fn ipv6_literal_ok(inner: &str) -> bool {
    let (addr, zone) = match inner.split_once("%25") {
        Some((a, z)) => (a, Some(z)),
        None => (inner, None),
    };
    if zone.is_some_and(|z| z.is_empty()) {
        return false;
    }
    addr.parse::<std::net::Ipv6Addr>().is_ok()
}

/// Go's unescape with no mode checks: %XX becomes its byte.
pub(super) fn decode(s: &str) -> Vec<u8> {
    percent_encoding::percent_decode_str(s).collect()
}

/// Writes the bytes, escaping every byte that `keep` refuses as %XX (upper-case hex).
fn escape_bytes(bytes: &[u8], keep: impl Fn(u8) -> bool) -> String {
    let mut out = String::new();
    for &c in bytes {
        if keep(c) {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

/// Go's Userinfo.String: the user and password are unescaped and escaped again,
/// split at the first ':'.
fn userinfo_written(ui: &str) -> String {
    let keep = |c: u8| is_unreserved(c) || b"$&+,;=".contains(&c);
    match ui.split_once(':') {
        Some((user, pw)) => format!(
            "{}:{}",
            escape_bytes(&decode(user), keep),
            escape_bytes(&decode(pw), keep)
        ),
        None => escape_bytes(&decode(ui), keep),
    }
}

/// Go's EscapedPath: the path as written when every byte is valid there, otherwise
/// the decoded path escaped.
fn escaped_path(raw: &str) -> Option<String> {
    if !escapes_ok(raw) {
        return None;
    }
    if raw.bytes().all(|c| valid_as_written(c) || c == b'/') {
        return Some(raw.to_string());
    }
    Some(escape_bytes(&decode(raw), path_keeps))
}

/// Go's EscapedFragment: the same rule as the path, with the fragment's set.
fn escaped_fragment(raw: &str) -> Option<String> {
    if !escapes_ok(raw) {
        return None;
    }
    if raw
        .bytes()
        .all(|c| valid_as_written(c) || fragment_keeps(c))
    {
        return Some(raw.to_string());
    }
    Some(escape_bytes(&decode(raw), fragment_keeps))
}

/// Parses like Go's url.Parse for the shapes an authorize URL can take. None is
/// a URL Go refuses (or one with no scheme).
pub fn parse_go_url(raw: &str) -> Option<GoUrl> {
    let (before_fragment, fragment) = match raw.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (raw, None),
    };
    // Go refuses a control byte (below 0x20, or 0x7f) before the fragment; in the
    // fragment it escapes the byte instead.
    if before_fragment.bytes().any(|c| c < 0x20 || c == 0x7f) {
        return None;
    }
    // An empty fragment is no fragment: url.String writes no '#'.
    let fragment = match fragment {
        Some("") | None => None,
        Some(f) => Some(escaped_fragment(f)?),
    };
    let (before_query, raw_query) = match before_fragment.split_once('?') {
        Some((b, q)) => (b, Some(q.to_string())),
        None => (before_fragment, None),
    };
    // getScheme: a letter, then letters, digits, '+', '-' or '.', then ':'.
    let (scheme, rest) = before_query.split_once(':')?;
    let mut sc = scheme.bytes();
    let first_ok = sc.next().is_some_and(|c| c.is_ascii_alphabetic());
    if !first_ok || !sc.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.')) {
        return None;
    }
    let rest = rest.strip_prefix("//")?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let (userinfo, host_part) = match authority.rsplit_once('@') {
        Some((ui, h)) => {
            if !userinfo_ok(ui) {
                return None;
            }
            (Some(ui), h)
        }
        None => (None, authority),
    };
    if !host_ok(host_part) {
        return None;
    }
    // Go's check is on u.Host, which includes the port: ":80" alone is accepted.
    if host_part.is_empty() {
        return None;
    }
    let host = escape_bytes(&decode(host_part), |c| {
        is_unreserved(c) || b"!$&'()*+,;=:[]<>\"".contains(&c)
    });
    let written_authority = match userinfo {
        Some(ui) => format!("{}@{}", userinfo_written(ui), host),
        None => host,
    };
    let path = escaped_path(path)?;
    Some(GoUrl {
        scheme: scheme.to_lowercase(),
        authority: written_authority,
        path,
        raw_query,
        fragment,
    })
}
