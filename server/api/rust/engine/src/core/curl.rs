//! Reading a curl command into a request (ParseCurl and shellWords in core/curl.go).

use super::model::{Auth, FormField, Kv, Request};
use base64::Engine;

/// Splits a command line like a POSIX shell: quotes, escapes and backslash-newline
/// continuations (also Windows ^ continuations).
pub fn shell_words(input: &str) -> Result<Vec<String>, String> {
    let s = replace_continuations(input.as_bytes());
    let n = s.len();
    let mut out: Vec<String> = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    let mut in_word = false;
    let mut i = 0usize;
    while i < n {
        let c = s[i];
        match c {
            b'\'' => {
                in_word = true;
                let Some(j) = s[i + 1..].iter().position(|&b| b == b'\'') else {
                    return Err("unterminated ' quote".into());
                };
                cur.extend_from_slice(&s[i + 1..i + 1 + j]);
                i += j + 1;
            }
            b'"' => {
                in_word = true;
                i += 1;
                while i < n && s[i] != b'"' {
                    if s[i] == b'\\' && i + 1 < n && b"\"\\$\x60".contains(&s[i + 1]) {
                        i += 1;
                    }
                    cur.push(s[i]);
                    i += 1;
                }
                if i >= n {
                    return Err("unterminated \" quote".into());
                }
            }
            b'$' if i + 1 < n && s[i + 1] == b'\'' => {
                // $'…' with \n and \t escapes
                in_word = true;
                i += 2;
                while i < n && s[i] != b'\'' {
                    if s[i] == b'\\' && i + 1 < n {
                        i += 1;
                        match s[i] {
                            b'n' => cur.push(b'\n'),
                            b't' => cur.push(b'\t'),
                            other => cur.push(other),
                        }
                        i += 1;
                        continue;
                    }
                    cur.push(s[i]);
                    i += 1;
                }
            }
            b'\\' if i + 1 < n => {
                in_word = true;
                i += 1;
                cur.push(s[i]);
            }
            b' ' | b'\t' | b'\n' | b'\r' => {
                if in_word {
                    out.push(String::from_utf8_lossy(&cur).into_owned());
                    cur.clear();
                    in_word = false;
                }
            }
            _ => {
                in_word = true;
                cur.push(c);
            }
        }
        i += 1;
    }
    if in_word {
        out.push(String::from_utf8_lossy(&cur).into_owned());
    }
    Ok(out)
}

/// The four continuation patterns, replaced in one pass as strings.NewReplacer does.
fn replace_continuations(s: &[u8]) -> Vec<u8> {
    const PATTERNS: [&[u8]; 4] = [b"\\\r\n", b"\\\n", b"^\r\n", b"^\n"];
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    'outer: while i < s.len() {
        for p in PATTERNS {
            if s[i..].starts_with(p) {
                out.push(b' ');
                i += p.len();
                continue 'outer;
            }
        }
        out.push(s[i]);
        i += 1;
    }
    out
}

const TAKES_VALUE: [&str; 38] = [
    "-X",
    "--request",
    "-H",
    "--header",
    "-d",
    "--data",
    "--data-raw",
    "--data-binary",
    "--data-ascii",
    "--data-urlencode",
    "--json",
    "-u",
    "--user",
    "-F",
    "--form",
    "--form-string",
    "-b",
    "--cookie",
    "-A",
    "--user-agent",
    "-e",
    "--referer",
    "--url",
    "-o",
    "--output",
    "-m",
    "--max-time",
    "--connect-timeout",
    "-x",
    "--proxy",
    "--retry",
    "-w",
    "--write-out",
    "--cacert",
    "--cert",
    "--key",
    "-c",
    "--cookie-jar",
];

/// Turns a curl command into a request.
pub fn parse_curl(cmd: &str) -> Result<Request, String> {
    let words = shell_words(cmd.trim())?;
    let first = words.first().map(String::as_str).unwrap_or("");
    if words.is_empty() || (first != "curl" && !first.ends_with("/curl") && first != "curl.exe") {
        return Err("paste a command that starts with curl".into());
    }
    let mut r = Request {
        params: Vec::new(),
        headers: Vec::new(),
        form_data: Vec::new(),
        examples: Vec::new(),
        body_mode: "none".into(),
        auth: Auth {
            kind: "none".into(),
            ..Auth::default()
        },
        ..Request::default()
    };
    let mut data: Vec<String> = Vec::new();
    let mut get = false;
    let mut is_json = false;
    let mut i = 1;
    while i < words.len() {
        let w = words[i].as_str();
        let mut flag = w.to_string();
        let mut val = String::new();
        let mut inline = false;
        if w.starts_with("--") && w.contains('=') {
            let (f, v) = w.split_once('=').unwrap_or((w, ""));
            flag = f.to_string();
            val = v.to_string();
            inline = true;
        } else if w.len() > 2
            && w.starts_with('-')
            && !w.starts_with("--")
            && w.get(..2).is_some_and(|f| TAKES_VALUE.contains(&f))
        {
            flag = w[..2].to_string();
            val = w[2..].to_string();
            inline = true;
        }
        if TAKES_VALUE.contains(&flag.as_str()) && !inline {
            if i + 1 >= words.len() {
                return Err(format!("{flag} needs a value"));
            }
            i += 1;
            val = words[i].clone();
        }
        match flag.as_str() {
            "-X" | "--request" => r.method = val.to_uppercase(),
            "-H" | "--header" => {
                let (k, v) = val.split_once(':').unwrap_or((val.as_str(), ""));
                r.headers.push(Kv {
                    key: k.trim().into(),
                    value: v.trim().into(),
                    description: String::new(),
                    enabled: true,
                });
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" => {
                data.push(val.strip_prefix('$').unwrap_or(&val).to_string());
            }
            "--data-urlencode" => match val.split_once('=') {
                Some((k, v)) => data.push(format!("{}={}", k, query_escape(v))),
                None => data.push(query_escape(&val)),
            },
            "--json" => {
                data.push(val.clone());
                is_json = true;
            }
            "-u" | "--user" => {
                let (u, p) = val.split_once(':').unwrap_or((val.as_str(), ""));
                r.auth = Auth {
                    kind: "basic".into(),
                    username: u.into(),
                    password: p.into(),
                    ..Auth::default()
                };
            }
            "-F" | "--form" | "--form-string" => {
                let (k, v) = val.split_once('=').unwrap_or((val.as_str(), ""));
                if v.starts_with('@') && flag != "--form-string" {
                    r.form_data.push(FormField {
                        key: k.into(),
                        kind: "file".into(),
                        file_name: v[1..].into(),
                        enabled: true,
                        ..FormField::default()
                    });
                } else {
                    r.form_data.push(FormField {
                        key: k.into(),
                        value: v.into(),
                        kind: "text".into(),
                        enabled: true,
                        ..FormField::default()
                    });
                }
            }
            "-b" | "--cookie" => r.headers.push(kv("Cookie", &val)),
            "-A" | "--user-agent" => r.headers.push(kv("User-Agent", &val)),
            "-e" | "--referer" => r.headers.push(kv("Referer", &val)),
            "--url" => r.url = val.clone(),
            "-G" | "--get" => get = true,
            "-I" | "--head" => r.method = "HEAD".into(),
            _ => {
                if !w.starts_with('-') && r.url.is_empty() {
                    r.url = w.to_string();
                }
            }
        }
        i += 1;
    }
    if r.url.is_empty() {
        return Err("the curl command has no URL".into());
    }
    // A URL that starts with a {{variable}} gets its scheme from the variable.
    if !r.url.starts_with("{{") && !r.url.contains("://") {
        r.url = format!("http://{}", r.url);
    }
    // Split the query into params by hand: rebuilding the URL would escape {{variables}}.
    let (rest, frag) = match r.url.split_once('#') {
        Some((a, b)) => (a.to_string(), Some(b.to_string())),
        None => (r.url.clone(), None),
    };
    if let Some((base, query)) = rest.split_once('?') {
        r.url = base.to_string();
        if let Some(f) = &frag {
            r.url.push('#');
            r.url.push_str(f);
        }
        for pair in query.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            r.params.push(Kv {
                key: unescape_or_raw(k),
                value: unescape_or_raw(v),
                description: String::new(),
                enabled: true,
            });
        }
    }
    let body = data.join("&");
    if get && !body.is_empty() {
        for pair in body.split('&') {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            r.params.push(Kv {
                key: k.into(),
                value: v.into(),
                description: String::new(),
                enabled: true,
            });
        }
    } else if !r.form_data.is_empty() {
        r.body_mode = "form-data".into();
    } else if !body.is_empty() {
        r.body = body.clone();
        let mut ct = String::new();
        for h in &r.headers {
            if h.key.eq_ignore_ascii_case("Content-Type") {
                ct = h.value.to_lowercase();
            }
        }
        let trimmed = body.trim();
        r.body_mode = if is_json
            || ct.contains("json")
            || ((trimmed.starts_with('{') || trimmed.starts_with('[')) && ct.is_empty())
        {
            "json".into()
        } else if ct.is_empty() || ct.contains("x-www-form-urlencoded") {
            "form-urlencoded".into()
        } else {
            "raw".into()
        };
    }
    if is_json {
        r.headers.push(kv("Content-Type", "application/json"));
        r.headers.push(kv("Accept", "application/json"));
    }
    if r.method.is_empty() {
        r.method = "GET".into();
        if (!body.is_empty() && !get) || !r.form_data.is_empty() {
            r.method = "POST".into();
        }
    }
    // An Authorization: Bearer or Basic header becomes the request's auth.
    if let Some(idx) = r
        .headers
        .iter()
        .position(|h| h.key.eq_ignore_ascii_case("Authorization"))
    {
        let value = r.headers[idx].value.clone();
        let mut consumed = false;
        if let Some(tok) = value.strip_prefix("Bearer ") {
            r.auth = Auth {
                kind: "bearer".into(),
                token: tok.into(),
                ..Auth::default()
            };
            consumed = true;
        } else if let Some(b) = value.strip_prefix("Basic ")
            && let Ok(dec) = base64::engine::general_purpose::STANDARD.decode(b)
        {
            let text = String::from_utf8_lossy(&dec).into_owned();
            let (u, p) = text.split_once(':').unwrap_or((text.as_str(), ""));
            r.auth = Auth {
                kind: "basic".into(),
                username: u.into(),
                password: p.into(),
                ..Auth::default()
            };
            consumed = true;
        }
        if consumed {
            r.headers.remove(idx);
        }
    }
    // A {{variable}} URL may not parse: name the request after the whole URL then.
    r.name = match url_path(&r.url) {
        Some(p) => format!("{} {}", r.method, p),
        None => format!("{} {}", r.method, r.url),
    };
    Ok(r)
}

fn kv(key: &str, value: &str) -> Kv {
    Kv {
        key: key.into(),
        value: value.into(),
        description: String::new(),
        enabled: true,
    }
}

/// The path of a URL the way Go's url.Parse reads it (decoded). None when Go
/// would reject the URL.
fn url_path(raw: &str) -> Option<String> {
    if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let without_frag = raw.split('#').next().unwrap_or("");
    let without_query = without_frag.split('?').next().unwrap_or("");
    let rest = match scheme_split(without_query) {
        Some(after) => {
            if let Some(authority_and_path) = after.strip_prefix("//") {
                match authority_and_path.find('/') {
                    Some(i) => authority_and_path[i..].to_string(),
                    None => String::new(),
                }
            } else {
                after.to_string()
            }
        }
        None => {
            let first = without_query.split('/').next().unwrap_or("");
            if first.contains(':') {
                return None;
            }
            without_query.to_string()
        }
    };
    percent_decode(&rest)
}

/// The part after "scheme:" when the text starts with a valid scheme.
fn scheme_split(s: &str) -> Option<&str> {
    let (scheme, after) = s.split_once(':')?;
    let mut chars = scheme.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    if first_ok && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        Some(after)
    } else {
        None
    }
}

/// url.PathUnescape-like decoding; None for a bad escape.
fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// url.QueryEscape.
pub fn query_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// url.QueryUnescape, or the input unchanged when it is not valid escaping.
fn unescape_or_raw(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                let Some(hex) = s.get(i + 1..i + 3) else {
                    return s.to_string();
                };
                let Ok(v) = u8::from_str_radix(hex, 16) else {
                    return s.to_string();
                };
                out.push(v);
                i += 3;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
