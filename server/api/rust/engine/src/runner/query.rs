//! Query strings and URLs as the Go runner reads and writes them (runner.go).
//! Everything works on the text as typed: a query is sent as typed, and only
//! what cannot go on the request line is percent-encoded.

use std::fmt::Write;

/// url.QueryEscape (query = true) and url.PathEscape, as Go writes them.
pub fn query_escape(s: &str) -> String {
    escape(s, true)
}

pub fn path_escape(s: &str) -> String {
    escape(s, false)
}

fn escape(s: &str, query: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for &c in s.as_bytes() {
        if c == b' ' && query {
            out.push('+');
        } else if escapes(c, query) {
            let _ = write!(out, "%{c:02X}");
        } else {
            out.push(c as char);
        }
    }
    out
}

/// Go's shouldEscape. Bytes of 0x80 and up are always escaped, so the output is ASCII where it is escaped.
fn escapes(c: u8, query: bool) -> bool {
    if c.is_ascii_alphanumeric() {
        return false;
    }
    match c {
        b'-' | b'_' | b'.' | b'~' => false,
        b'$' | b'&' | b'+' | b',' | b'/' | b':' | b';' | b'=' | b'?' | b'@' => {
            if query {
                true
            } else {
                matches!(c, b'/' | b';' | b',' | b'?')
            }
        }
        _ => true,
    }
}

/// url.QueryUnescape. None where Go reports an error: a % without two hex digits after it.
pub fn query_unescape(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let hi = hex(*b.get(i + 1)?)?;
                let lo = hex(*b.get(i + 2)?)?;
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    Some(out)
}

fn hex(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

/// One key or value of a query, decoded. Text that isn't valid percent-encoding is taken as written.
pub fn query_decode(s: &str) -> Vec<u8> {
    query_unescape(s).unwrap_or_else(|| s.as_bytes().to_vec())
}

/// Whether a byte of a query can't go on the request line as it is: spaces,
/// control characters, anything outside ASCII, and " < > ' (the desktop app
/// encodes these too, so both apps do).
fn needs_encoding(c: u8) -> bool {
    c <= b' ' || c >= 0x7f || c == b'"' || c == b'<' || c == b'>' || c == b'\''
}

/// Percent-encodes only the bytes that need it; everything else stays as typed.
pub fn wire_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for &c in raw.as_bytes() {
        if needs_encoding(c) {
            let _ = write!(out, "%{c:02X}");
        } else {
            out.push(c as char);
        }
    }
    out
}

/// Percent-encodes the control characters (below 0x20 and 0x7f) and nothing else.
pub fn controls_encoded(s: &str) -> String {
    let mut out: Vec<u8> = Vec::with_capacity(s.len());
    for &c in s.as_bytes() {
        if c < 0x20 || c == 0x7f {
            out.extend_from_slice(format!("%{c:02X}").as_bytes());
        } else {
            out.push(c);
        }
    }
    String::from_utf8(out).expect("encoding ASCII controls keeps UTF-8")
}

/// Encodes control characters in the path of a URL (what follows the host).
/// The scheme and host are left alone, so a control character there stays an error.
pub fn encode_path_controls(base: &str) -> String {
    let start = base.find("://").map_or(0, |i| i + 3);
    match base[start..].find('/') {
        None => base.to_string(),
        Some(slash) => {
            let at = start + slash;
            format!("{}{}", &base[..at], controls_encoded(&base[at..]))
        }
    }
}

/// Cuts a URL as written into (before the query, the query, the fragment).
pub fn split_url(raw: &str) -> (String, String, String) {
    let (raw, fragment) = raw.split_once('#').unwrap_or((raw, ""));
    let (base, query) = raw.split_once('?').unwrap_or((raw, ""));
    (base.to_string(), query.to_string(), fragment.to_string())
}

/// The error for a URL that can't be sent as written (Encode URL is off), or
/// "" when it can. A space, a control character or non-ASCII anywhere, or
/// " < > ' # in the query, is not sendable.
pub fn unsendable_as_written(base: &str, query: &str) -> String {
    let bad_base = |c: char| c <= ' ' || (c as u32) >= 0x7f;
    let bad_query = |c: char| (c as u32) >= 0x7f || needs_encoding(c as u8) || c == '#';
    let (text, at) = match base.char_indices().find(|&(_, c)| bad_base(c)) {
        Some((i, _)) => (base, i),
        None => match query.char_indices().find(|&(_, c)| bad_query(c)) {
            Some((i, _)) => (query, i),
            None => return String::new(),
        },
    };
    let c = text[at..].chars().next().expect("a character at the index");
    let mut encoded = String::new();
    for b in text[at..at + c.len_utf8()].bytes() {
        let _ = write!(encoded, "%{b:02X}");
    }
    let what = if c == ' ' {
        "a space".to_string()
    } else if c.is_control() {
        format!("a control character ({})", quote_ascii(c))
    } else {
        format!("the character {c}")
    };
    format!(
        "\"Encode URL automatically\" is off, so the URL is sent as written, and it has {what} in it, which can't be sent. Write it encoded ({encoded}), or turn the setting on in the request's Settings tab."
    )
}

/// strconv.QuoteToASCII for one control character, without the quotes.
fn quote_ascii(c: char) -> String {
    let n = c as u32;
    match c {
        '\x07' => "\\a".to_string(),
        '\x08' => "\\b".to_string(),
        '\x0c' => "\\f".to_string(),
        '\n' => "\\n".to_string(),
        '\r' => "\\r".to_string(),
        '\t' => "\\t".to_string(),
        '\x0b' => "\\v".to_string(),
        _ if n < 0x20 || n == 0x7f => format!("\\x{n:02x}"),
        _ if n < 0x10000 => format!("{}{}{n:04x}", '\\', 'u'),
        _ => format!("{}{}{n:08x}", '\\', 'U'),
    }
}

/// Whether the raw query carries key=value, comparing decoded keys and values.
pub fn query_has(raw: &str, key: &str, value: &str) -> bool {
    !raw.is_empty()
        && raw.split('&').any(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            query_decode(k) == key.as_bytes() && query_decode(v) == value.as_bytes()
        })
}

/// Whether the raw query carries key=value exactly as written (or the bare key, for an empty value).
pub fn query_has_written(raw: &str, key: &str, value: &str) -> bool {
    let kv = format!("{key}={value}");
    raw.split('&')
        .any(|pair| pair == kv || (value.is_empty() && pair == key))
}

/// Adds pair after the raw query, with the & it needs.
pub fn append_query(raw: &str, pair: &str) -> String {
    if raw.is_empty() || raw.ends_with('&') {
        format!("{raw}{pair}")
    } else {
        format!("{raw}&{pair}")
    }
}

/// Puts pair where the raw query first has a key has_key picks (later ones are
/// dropped), or at the end. Every other pair stays as it is.
pub fn set_query(raw: &str, pair: &str, has_key: impl Fn(&str) -> bool) -> String {
    if raw.is_empty() {
        return pair.to_string();
    }
    let mut out: Vec<String> = Vec::new();
    let mut done = false;
    for seg in raw.split('&') {
        let k = seg.split_once('=').map_or(seg, |(k, _)| k);
        if seg.is_empty() || !has_key(k) {
            out.push(seg.to_string());
        } else if !done {
            out.push(pair.to_string());
            done = true;
        }
    }
    let joined = out.join("&");
    if done {
        joined
    } else {
        append_query(&joined, pair)
    }
}
