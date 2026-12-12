//! The parts of Go's url.Parse that the authorize URL depends on (#858): which
//! URLs parse, and how the scheme, authority, path and fragment come back out
//! of url.String. The query is handled by the caller.

/// A URL as Go's url.Parse splits it. The path and fragment are written as
/// url.String writes them: kept as written when valid, otherwise escaped.
#[derive(Debug, Clone, PartialEq)]
pub struct GoUrl {
    pub scheme: String,
    /// The authority as written (userinfo and host), without the "//".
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

/// Go's shouldEscape for encodeFragment: the reserved set and !()* stay.
fn fragment_keeps(c: u8) -> bool {
    is_unreserved(c) || b"!$&'()*+,/:;=?@".contains(&c)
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

/// Go's validUserinfo, plus its escape check.
fn userinfo_ok(s: &str) -> bool {
    escapes_ok(s)
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-._:~!$&'()*+,;=%@".contains(&c))
}

/// Go's parseHost: a bracketed IPv6 literal must close, every ASCII byte must be a
/// host byte (Go's encodeHost set, or a valid escape), and the port must be digits.
fn host_ok(host_part: &str) -> bool {
    let (host, port) = if let Some(rest) = host_part.strip_prefix('[') {
        let Some(end) = rest.find(']') else {
            return false;
        };
        let after = &rest[end + 1..];
        let port = match after.strip_prefix(':') {
            Some(p) => p,
            None if after.is_empty() => "",
            None => return false,
        };
        (&rest[..end], port)
    } else {
        match host_part.rsplit_once(':') {
            Some((h, p)) => (h, p),
            None => (host_part, ""),
        }
    };
    if !port.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if !escapes_ok(host) {
        return false;
    }
    // Brackets belong only to an IPv6 literal.
    if !host_part.starts_with('[') && host.contains(['[', ']']) {
        return false;
    }
    host.bytes()
        .all(|c| c >= 0x80 || is_unreserved(c) || b"!$&'()*+,;=:[]<>\"%".contains(&c))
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
    let decoded = percent_encoding::percent_decode_str(raw).collect::<Vec<u8>>();
    let mut out = String::new();
    for c in decoded {
        if path_keeps(c) {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    Some(out)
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
    let decoded = percent_encoding::percent_decode_str(raw).collect::<Vec<u8>>();
    let mut out = String::new();
    for c in decoded {
        if fragment_keeps(c) {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    Some(out)
}

/// Parses like Go's url.Parse for the shapes an authorize URL can take. None is
/// a URL Go refuses (or one with no scheme).
pub fn parse_go_url(raw: &str) -> Option<GoUrl> {
    // Go refuses any control byte (below 0x20, or 0x7f) anywhere in the URL.
    if raw.bytes().any(|c| c < 0x20 || c == 0x7f) {
        return None;
    }
    let (before_fragment, fragment) = match raw.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (raw, None),
    };
    let fragment = match fragment {
        Some(f) => Some(escaped_fragment(f)?),
        None => None,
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
    let host_part = match authority.rsplit_once('@') {
        Some((userinfo, h)) => {
            if !userinfo_ok(userinfo) {
                return None;
            }
            h
        }
        None => authority,
    };
    if !host_ok(host_part) {
        return None;
    }
    // Go's check is on u.Host, which includes the port: ":80" alone is accepted.
    if host_part.is_empty() {
        return None;
    }
    let path = escaped_path(path)?;
    Some(GoUrl {
        scheme: scheme.to_lowercase(),
        authority: authority.to_string(),
        path,
        raw_query,
        fragment,
    })
}
