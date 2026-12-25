//! Request bodies and cookies, ported from internal/runner/body.go (#817):
//! multipart/form-data, the Cookie header for a URL, and the cookies a response
//! sets. Each function is checked against fixtures/runner/body.json.

use std::collections::HashMap;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use super::gourl::{GoUrl, parse_go_url};
use super::helpers::substitute;

/// Go's url.URL.Hostname for the authority of a URL as written: no userinfo, no
/// port, and no brackets around an IPv6 address. The host is not normalised, so
/// IDN, dot segments and 127.1 stay as the user wrote them, as in Go.
pub fn go_hostname(authority: &str) -> String {
    let hostport = match authority.rfind('@') {
        Some(i) => &authority[i + 1..],
        None => authority,
    };
    let host = if let Some(rest) = hostport.strip_prefix('[') {
        match rest.find(']') {
            Some(i) => &rest[..i],
            None => rest,
        }
    } else {
        match hostport.rfind(':') {
            Some(i) if hostport[i + 1..].bytes().all(|c| c.is_ascii_digit()) => &hostport[..i],
            _ => hostport,
        }
    };
    // url.Parse unescapes the host (the authority is written escaped here).
    String::from_utf8_lossy(&super::gourl::decode(host)).into_owned()
}

/// The parts of a URL that cookie matching reads, as Go's url.Parse leaves them.
fn cookie_url(raw_url: &str) -> Option<(GoUrl, String)> {
    let u = parse_go_url(raw_url)?;
    let host = go_hostname(&u.authority);
    Some((u, host))
}

/// Go's FormField: one row of a multipart form.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct FormField {
    pub key: String,
    pub value: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "fileName")]
    pub file_name: String,
    #[serde(rename = "contentType")]
    pub content_type: String,
    pub enabled: bool,
}

/// Go's Cookie: one stored cookie, with Go's JSON names and omitted fields.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cookie {
    pub domain: String,
    pub path: String,
    pub name: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "ser_time")]
    pub expires: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "is_false")]
    pub secure: bool,
    #[serde(rename = "httpOnly", skip_serializing_if = "is_false")]
    pub http_only: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// RFC 3339 with the fraction trimmed of trailing zeros, as Go writes a time.
fn ser_time<S: serde::Serializer>(t: &Option<DateTime<Utc>>, s: S) -> Result<S::Ok, S::Error> {
    let t = t.expect("skipped when None");
    let mut out = t.format("%Y-%m-%dT%H:%M:%S").to_string();
    let nanos = t.timestamp_subsec_nanos();
    if nanos != 0 {
        out.push_str(format!(".{nanos:09}").trim_end_matches('0'));
    }
    out.push('Z');
    s.serialize_str(&out)
}

/// Go's quoteEscaper: \\ and \" inside a quoted form name or file name.
pub fn escape_quotes(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Builds a multipart/form-data body as Go's multipart.Writer does, with the
/// boundary given (a random one is chosen by the caller in production).
/// Returns the body and its Content-Type, or the error text for a file that
/// is not base64.
pub fn multipart_body(
    fields: &[FormField],
    vars: &HashMap<String, String>,
    boundary: &str,
) -> Result<(Vec<u8>, String), String> {
    let mut out: Vec<u8> = Vec::new();
    let mut first = true;
    let mut part = |out: &mut Vec<u8>, headers: &[(&str, String)], data: &[u8]| {
        if first {
            out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
            first = false;
        } else {
            out.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
        }
        let mut sorted: Vec<&(&str, String)> = headers.iter().collect();
        sorted.sort_by(|a, b| a.0.cmp(b.0));
        for (k, v) in sorted {
            out.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
        }
        out.extend_from_slice(b"\r\n");
        out.extend_from_slice(data);
    };
    for f in fields {
        if !f.enabled || f.key.is_empty() {
            continue;
        }
        let key = substitute(&f.key, vars);
        if f.kind != "file" {
            let value = substitute(&f.value, vars);
            part(
                &mut out,
                &[(
                    "Content-Disposition",
                    format!("form-data; name=\"{}\"", escape_quotes(&key)),
                )],
                value.as_bytes(),
            );
            continue;
        }
        let data = base64_decode(&f.value)
            .ok_or_else(|| format!("the file for {:?} couldn't be read", f.key))?;
        let name = if f.file_name.is_empty() {
            "file"
        } else {
            &f.file_name
        };
        let ct = if f.content_type.is_empty() {
            "application/octet-stream"
        } else {
            &f.content_type
        };
        part(
            &mut out,
            &[
                (
                    "Content-Disposition",
                    format!(
                        "form-data; name=\"{}\"; filename=\"{}\"",
                        escape_quotes(&key),
                        escape_quotes(name)
                    ),
                ),
                ("Content-Type", ct.to_string()),
            ],
            &data,
        );
    }
    out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    Ok((out, format!("multipart/form-data; boundary={boundary}")))
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(s).ok()
}

/// Go's strings.ToLower: each rune gets its simple case mapping, so a single
/// rune never grows (U+0130 becomes "i") and a final sigma is not special-cased.
pub fn go_lower(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c == '\u{130}' {
                return 'i';
            }
            let mut lower = c.to_lowercase();
            match (lower.next(), lower.next()) {
                (Some(l), None) => l,
                _ => c,
            }
        })
        .collect()
}

/// The Cookie header for raw_url from the stored cookies (Go's cookieHeader).
pub fn cookie_header(cookies: &[Cookie], raw_url: &str, now: DateTime<Utc>) -> String {
    let Some((u, host)) = cookie_url(raw_url) else {
        return String::new();
    };
    let host = go_lower(&host);
    let mut path = u.path.clone();
    if path.is_empty() {
        path = "/".into();
    }
    let mut parts = Vec::new();
    for c in cookies {
        let d = go_lower(&c.domain);
        let d = d.strip_prefix('.').unwrap_or(&d);
        if host != d && !host.ends_with(&format!(".{d}")) {
            continue;
        }
        let cp = if c.path.is_empty() { "/" } else { &c.path };
        if !path_matches(&path, cp) {
            continue;
        }
        if c.secure && !u.scheme.eq_ignore_ascii_case("https") {
            continue;
        }
        if c.expires.is_some_and(|e| e < now) {
            continue;
        }
        parts.push(format!("{}={}", c.name, c.value));
    }
    parts.join("; ")
}

/// RFC 6265 5.1.4: /foo covers /foo and /foo/bar, and not /foobar.
fn path_matches(path: &str, cookie_path: &str) -> bool {
    path.strip_prefix(cookie_path)
        .is_some_and(|rest| rest.is_empty() || cookie_path.ends_with('/') || rest.starts_with('/'))
}

/// RFC 6265 5.3: whether a response of host may set a cookie for domain, which is host itself or
/// a domain it is under. An address and a name without a dot (com, localhost) have no hosts under
/// them that share cookies.
fn may_set_for(host: &str, domain: &str) -> bool {
    let (host, domain) = (go_lower(host), go_lower(domain));
    host == domain
        || (domain.contains('.')
            && host.ends_with(&format!(".{domain}"))
            && host.parse::<std::net::IpAddr>().is_err())
}

/// One parsed Set-Cookie line, before the response's defaults are applied.
#[derive(Debug, Default)]
struct SetCookie {
    name: String,
    value: String,
    domain: String,
    path: String,
    secure: bool,
    http_only: bool,
    max_age: Option<i64>,
    expires: Option<DateTime<Utc>>,
}

/// Go's isToken: a cookie name is one or more RFC 7230 token bytes.
fn is_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// Go's validCookieValueByte: printable ASCII, without " ; and \\.
fn valid_value_bytes(s: &str, allow_quotes: bool) -> bool {
    s.bytes().all(|b| {
        (0x20..0x7f).contains(&b) && b != b';' && b != b'\\' && (allow_quotes || b != b'"')
    })
}

/// Go's parseCookieValue: a quoted cookie value is unquoted first.
fn cookie_value(raw: &str, allow_quotes: bool) -> Option<&str> {
    let mut v = raw;
    if allow_quotes && v.len() > 1 && v.starts_with('"') && v.ends_with('"') {
        v = &v[1..v.len() - 1];
    }
    valid_value_bytes(v, allow_quotes).then_some(v)
}

/// Go's Expires layouts: RFC 1123 with GMT, and the dashed form some servers send.
/// The day is two digits, as Go's "02" requires. Any zone name reads as UTC, as Go does
/// for a zone it does not know.
fn parse_expires(v: &str) -> Option<DateTime<Utc>> {
    let (rest, _zone) = v.rsplit_once(' ')?;
    let rest = rest.trim_end();
    let (_, after) = rest.split_once(", ")?;
    let day = after.get(..2)?;
    if !day.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let tail = &after[2..];
    let spaced = tail.strip_prefix(' ');
    let dashed = tail.strip_prefix('-');
    let body = match (spaced, dashed) {
        (Some(b), _) => format!("{day} {b}"),
        (None, Some(b)) => format!("{day}-{b}"),
        _ => return None,
    };
    let fmt = if body.contains('-') {
        "%d-%b-%Y %H:%M:%S"
    } else {
        "%d %b %Y %H:%M:%S"
    };
    chrono::NaiveDateTime::parse_from_str(&body, fmt)
        .ok()
        .map(|t| t.and_utc())
}

fn parse_set_cookie(line: &str) -> Option<SetCookie> {
    let mut parts = line.split(';');
    let first = parts.next()?.trim();
    let (name, value) = first.split_once('=')?;
    let name = name.trim();
    if !is_token(name) {
        return None;
    }
    let value = cookie_value(value.trim(), true)?;
    let mut c = SetCookie {
        name: name.to_string(),
        value: value.to_string(),
        ..Default::default()
    };
    for part in parts {
        let (k, v) = part.split_once('=').unwrap_or((part, ""));
        let (k, v) = (k.trim(), v.trim());
        if !k.is_ascii() {
            continue;
        }
        let k = k.to_lowercase();
        let Some(v) = cookie_value(v, false) else {
            continue;
        };
        match k.as_str() {
            "secure" => c.secure = true,
            "httponly" => c.http_only = true,
            "max-age" => {
                // Go's Atoi, then: a leading zero on a non-zero value is invalid,
                // and zero or less means "delete now".
                if let Ok(secs) = v.parse::<i64>()
                    && !(secs != 0 && v.starts_with('0'))
                {
                    c.max_age = Some(if secs <= 0 { -1 } else { secs });
                }
            }
            // Go resets the expiry to zero when a later Expires does not parse.
            "expires" => c.expires = parse_expires(v),
            "domain" => c.domain = v.to_string(),
            "path" => c.path = v.to_string(),
            _ => {}
        }
    }
    Some(c)
}

/// The cookies a response sets, with the request URL's host and path as the
/// defaults (Go's responseCookies). now is the clock for Max-Age. Go kept a cookie for any
/// domain; one that isn't the host's is left out, as browsers do.
pub fn response_cookies(
    set_cookies: &[&str],
    request_url: &str,
    now: DateTime<Utc>,
) -> Vec<Cookie> {
    // Go takes the default domain from the request URL's Hostname.
    let host = cookie_url(request_url).map(|(_, h)| h).unwrap_or_default();
    let mut out = Vec::new();
    for line in set_cookies {
        let Some(c) = parse_set_cookie(line) else {
            continue;
        };
        let d = if c.domain.is_empty() {
            host.clone()
        } else {
            c.domain.strip_prefix('.').unwrap_or(&c.domain).to_string()
        };
        if !c.domain.is_empty() && !may_set_for(&host, &d) {
            continue;
        }
        let path = if c.path.is_empty() {
            "/".to_string()
        } else {
            c.path.clone()
        };
        let expires = match c.max_age {
            // Deleted cookies are written in UTC, the same moment on every machine.
            Some(m) if m < 0 => DateTime::<Utc>::from_timestamp(0, 0),
            Some(m) => {
                // Clamp so the seconds never overflow into a past date.
                let secs = m.min(i64::MAX / 1_000_000_000);
                Some(now + Duration::seconds(secs))
            }
            None => c.expires,
        };
        out.push(Cookie {
            domain: d,
            path,
            name: c.name,
            value: c.value,
            expires,
            secure: c.secure,
            http_only: c.http_only,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const FIXTURES: &str = include_str!("../../../fixtures/runner/body.json");

    fn fixtures() -> Value {
        serde_json::from_str(FIXTURES).expect("body.json parses")
    }

    fn text<'a>(v: &'a Value, f: &str) -> &'a str {
        v[f].as_str()
            .unwrap_or_else(|| panic!("no string {f}: {v}"))
    }

    fn fixed_now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-12T09:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn multipart_matches_go_byte_for_byte() {
        let all = fixtures();
        for c in all["multipart"].as_array().expect("multipart cases") {
            let fields: Vec<FormField> = serde_json::from_value(c["fields"].clone()).unwrap();
            let vars: HashMap<String, String> = serde_json::from_value(c["vars"].clone()).unwrap();
            let (body, ct) = multipart_body(&fields, &vars, text(c, "boundary")).unwrap();
            assert_eq!(String::from_utf8(body).unwrap(), text(c, "body"));
            assert_eq!(ct, text(c, "contentType"));
        }
    }

    #[test]
    fn cookie_header_matches_go() {
        let all = fixtures();
        for c in all["cookieHeader"].as_array().expect("cookie cases") {
            let stored: Vec<Cookie> = c["stored"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| Cookie {
                    domain: text(s, "domain").into(),
                    path: text(s, "path").into(),
                    name: text(s, "name").into(),
                    value: text(s, "value").into(),
                    expires: s
                        .get("expires")
                        .and_then(|e| e.as_str())
                        .map(|e| DateTime::parse_from_rfc3339(e).unwrap().with_timezone(&Utc)),
                    secure: s["secure"].as_bool().unwrap_or(false),
                    http_only: s["httpOnly"].as_bool().unwrap_or(false),
                })
                .collect();
            assert_eq!(
                cookie_header(&stored, text(c, "url"), fixed_now()),
                text(c, "out")
            );
        }
    }

    #[test]
    fn a_response_sets_cookies_for_its_own_domain_only() {
        let kept = |host: &str, domain: &str| {
            let line = format!("a=1; Domain={domain}");
            let got = response_cookies(&[&line], &format!("https://{host}/"), fixed_now());
            got.first().map(|c| c.domain.clone())
        };
        for (host, domain, want) in [
            ("api.example.com", "example.com", Some("example.com")),
            ("api.example.com", ".example.com", Some("example.com")),
            ("API.example.com", "Example.com", Some("Example.com")),
            (
                "api.example.com",
                "api.example.com",
                Some("api.example.com"),
            ),
            ("localhost", "localhost", Some("localhost")),
            ("10.0.0.1", "10.0.0.1", Some("10.0.0.1")),
            ("example.com", "api.example.com", None),
            ("example.com", "bank.test", None),
            ("notexample.com", "example.com", None),
            ("example.com", "com", None),
            ("10.0.0.1", "0.0.1", None),
        ] {
            assert_eq!(kept(host, domain).as_deref(), want, "{domain} from {host}");
        }
    }

    #[test]
    fn a_cookie_path_ends_at_a_slash() {
        let sent = |cookie_path: &str, path: &str| {
            let c = Cookie {
                domain: "a.test".into(),
                path: cookie_path.into(),
                name: "a".into(),
                value: "1".into(),
                expires: None,
                secure: false,
                http_only: false,
            };
            !cookie_header(&[c], &format!("https://a.test{path}"), fixed_now()).is_empty()
        };
        for (cookie_path, path, want) in [
            ("/", "/x", true),
            ("/foo", "/foo", true),
            ("/foo", "/foo/bar", true),
            ("/foo/", "/foo/bar", true),
            ("/foo", "/foobar", false),
            ("/foo/", "/foo", false),
        ] {
            assert_eq!(sent(cookie_path, path), want, "{cookie_path} at {path}");
        }
    }

    #[test]
    fn response_cookies_match_go() {
        let all = fixtures();
        for c in all["responseCookies"]
            .as_array()
            .expect("response cookie cases")
        {
            let lines: Vec<&str> = c["setCookies"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            let got = response_cookies(&lines, text(c, "url"), fixed_now());
            let want = c["cookies"].as_array().unwrap();
            assert_eq!(got.len(), want.len(), "{c}");
            for (g, w) in got.iter().zip(want) {
                assert_eq!(g.name, text(w, "name"));
                assert_eq!(g.value, text(w, "value"));
                assert_eq!(g.domain, text(w, "domain"));
                assert_eq!(g.path, text(w, "path"));
                assert_eq!(g.secure, w["secure"].as_bool().unwrap_or(false));
                assert_eq!(g.http_only, w["httpOnly"].as_bool().unwrap_or(false));
                match w.get("expires").and_then(|e| e.as_str()) {
                    Some(e) => {
                        let got_e = g
                            .expires
                            .expect("expiry set")
                            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                        assert_eq!(got_e, e);
                    }
                    // Go has no expiry here: none set, or a later Expires that did not parse reset it.
                    None => assert_eq!(g.expires, None, "{}", g.name),
                }
            }
        }
    }

    /// Go's TestResponseCookiesDeleteTimeIsUTC: a deleted cookie is the epoch in UTC.
    #[test]
    fn a_deleted_cookie_is_the_epoch_in_utc() {
        let got = response_cookies(&["gone=1; Max-Age=0"], "https://example.com/", fixed_now());
        assert_eq!(
            got[0].expires.unwrap().to_rfc3339(),
            "1970-01-01T00:00:00+00:00"
        );
    }

    /// Go's TestResponseCookiesHugeMaxAgeIsNotInThePast: a Max-Age that wraps must not
    /// give a past expiry (9300000000 seconds wraps when multiplied out).
    #[test]
    fn a_huge_max_age_is_not_in_the_past() {
        let now = Utc::now();
        let got = response_cookies(&["big=1; Max-Age=9300000000"], "https://example.com/", now);
        assert!(got[0].expires.unwrap() >= now);
    }

    #[test]
    fn an_invalid_max_age_with_leading_zero_is_ignored() {
        let got = response_cookies(&["a=1; Max-Age=010"], "https://example.com/", fixed_now());
        assert_eq!(got[0].expires, None);
    }

    /// TestBodyFixtures (cookieHeader cases): cookieHeader matches the raw host, so an IPv6 host has no brackets, and
    /// a dot segment, IDN or 127.1 is compared as written (fixtures/runner/body.json).
    #[test]
    fn an_ipv6_cookie_host_is_sent_back_without_brackets() {
        let c = Cookie {
            domain: "::1".into(),
            path: "/".into(),
            name: "v6".into(),
            value: "6".into(),
            expires: None,
            secure: false,
            http_only: false,
        };
        assert_eq!(
            cookie_header(std::slice::from_ref(&c), "http://[::1]:8080/", fixed_now()),
            "v6=6"
        );
        let got = response_cookies(&["v6=6; Path=/"], "http://[::1]:8080/", fixed_now());
        assert_eq!(got[0].domain, "::1");
    }
}
