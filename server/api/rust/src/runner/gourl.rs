//! The parts of Go's url.Parse that the authorize URL depends on (#858): which
//! URLs parse, and how the scheme, authority, path and fragment come back out
//! of url.String. The query is handled by the caller.

/// A URL as Go's url.Parse splits it. The authority and path are kept as they
/// were written when Go would keep them; a path or fragment with characters
/// that must be escaped is escaped as url.String does.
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

/// Go's shouldEscape for encodePath: sub-delims, ':', '@', '/' and unreserved bytes
/// stay, the rest are escaped.
fn path_keeps(c: u8) -> bool {
    is_unreserved(c)
        || matches!(
            c,
            b'$' | b'&' | b'+' | b',' | b'/' | b':' | b';' | b'=' | b'@'
        )
}

fn is_hex(c: u8) -> bool {
    c.is_ascii_hexdigit()
}

/// Go's unescape with an escape check: every % must be followed by two hex digits.
fn escapes_ok(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if i + 2 >= b.len() || !is_hex(b[i + 1]) || !is_hex(b[i + 2]) {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    true
}

/// Go's parseHost: a bracketed IPv6 literal must close, every ASCII byte must be a
/// host byte (Go's encodeHost set, or a valid escape), and the port must be digits.
fn host_ok(authority_host: &str) -> bool {
    let (host, port) = if let Some(rest) = authority_host.strip_prefix('[') {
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
        match authority_host.rsplit_once(':') {
            Some((h, p)) => (h, p),
            None => (authority_host, ""),
        }
    };
    if !port.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if !escapes_ok(host) {
        return false;
    }
    host.bytes().all(|c| {
        c >= 0x80
            || is_unreserved(c)
            || matches!(
                c,
                b'!' | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'['
                    | b']'
                    | b'<'
                    | b'>'
                    | b'"'
                    | b'%'
            )
    })
}

/// Go's EscapedPath, for a path as written: kept when every byte is already
/// valid in a path, otherwise re-escaped from its decoded form.
fn escaped_path(raw: &str) -> Option<String> {
    if !escapes_ok(raw) {
        return None;
    }
    let valid = raw.bytes().all(|c| path_keeps(c) || c == b'%');
    if valid {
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

/// Parses like Go's url.Parse for the shapes an authorize URL can take. None is
/// a URL Go refuses (or one with no scheme).
pub fn parse_go_url(raw: &str) -> Option<GoUrl> {
    let (before_fragment, fragment) = match raw.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (raw, None),
    };
    if let Some(f) = fragment
        && !escapes_ok(f)
    {
        return None;
    }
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
    let host_part = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if !host_ok(host_part) {
        return None;
    }
    // Go's check is on u.Host, which includes the port: ":80" alone is accepted.
    if host_part.is_empty() {
        return None;
    }
    let path = escaped_path(path)?;
    if !escapes_ok(authority) {
        return None;
    }
    Some(GoUrl {
        scheme: scheme.to_lowercase(),
        authority: authority.to_string(),
        path,
        raw_query,
        fragment: fragment.map(|f| f.to_string()),
    })
}
