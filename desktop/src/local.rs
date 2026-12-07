//! Requests, in the same shape the Requara server uses (`RequestDoc`), plus
//! working with them locally: a file on this machine and sending straight
//! from it. Nothing in the local half talks to a Requara server.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Deserializer, Serialize};

pub const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
/// Body types, named and ordered as in the web app.
pub const BODY_MODES: [(&str, &str); 5] = [
    ("none", "None"),
    ("json", "JSON"),
    ("form-urlencoded", "URL-encoded"),
    ("raw", "Raw"),
    ("graphql", "GraphQL"),
];
/// The "inherit" label for a request in a collection, as the web has it.
pub const INHERIT_FROM_COLLECTION: &str = "Inherit from collection";
pub const AUTH_TYPES: [(&str, &str); 9] = [
    (
        "inherit",
        "Inherit (Bearer {{secret_key}} when the environment has it)",
    ),
    ("none", "No auth"),
    ("bearer", "Bearer token"),
    ("basic", "Basic auth"),
    ("apikey", "API key"),
    ("oauth2", "OAuth 2.0"),
    ("jwt", "JWT bearer"),
    ("awsv4", "AWS Signature"),
    ("digest", "Digest auth"),
];

/// The OAuth 2.0 grant types, as the web's Auth tab names them.
pub const GRANT_TYPES: [(&str, &str); 4] = [
    ("manual", "Paste a token"),
    ("client_credentials", "Client credentials"),
    ("password", "Password"),
    ("authorization_code", "Authorization code"),
];

fn is_zero(n: &i64) -> bool {
    *n == 0
}

fn yes() -> bool {
    true
}

/// `null` (Go's empty slice or string) reads as the default value.
pub(crate) fn null_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(
    d: D,
) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Kv {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub value: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

/// A request's auth, with the server's field names (runner.Auth in
/// server/api/internal/runner/runner.go). Fields the desktop doesn't know
/// stay in `extra` and are saved back unchanged.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Auth {
    /// inherit | none | bearer | basic | apikey | oauth2 | jwt | awsv4 | digest
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
    /// header | query (for API keys)
    #[serde(rename = "in", default, skip_serializing_if = "String::is_empty")]
    pub location: String,

    /// OAuth 2.0: manual | client_credentials | password | authorization_code
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub grant_type: String,
    #[serde(rename = "authUrl", default, skip_serializing_if = "String::is_empty")]
    pub auth_url: String,
    #[serde(rename = "tokenUrl", default, skip_serializing_if = "String::is_empty")]
    pub token_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_secret: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
    /// header (Basic, the default) | body
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_auth: String,
    /// S256 (the default) | plain | off
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pkce: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub audience: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub refresh_token: String,
    /// Unix seconds; 0 when unknown.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub expires_at: i64,

    /// JWT bearer: HS256 (the default) | HS384 | HS512
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub algorithm: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub secret: String,
    /// The claims, as JSON.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub payload: String,
    /// Bearer when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub header_prefix: String,

    /// AWS Signature v4.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub access_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub secret_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session_token: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub region: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub service: String,

    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// A saved request. Fields the desktop app doesn't edit (settings, apiId,
/// folder, …) are kept in `extra` so saving sends them back unchanged.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RequestDoc {
    pub id: String,
    #[serde(default, deserialize_with = "null_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_default")]
    pub method: String,
    #[serde(default, deserialize_with = "null_default")]
    pub url: String,
    #[serde(default, deserialize_with = "null_default")]
    pub params: Vec<Kv>,
    #[serde(default, deserialize_with = "null_default")]
    pub headers: Vec<Kv>,
    #[serde(default, deserialize_with = "null_default")]
    pub body_mode: String,
    #[serde(default, deserialize_with = "null_default")]
    pub body: String,
    #[serde(default, deserialize_with = "null_default")]
    pub auth: Auth,
    #[serde(default, deserialize_with = "null_default")]
    pub pre_script: String,
    #[serde(default, deserialize_with = "null_default")]
    pub post_script: String,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl RequestDoc {
    /// Whether the request belongs to a collection or an API, so "Inherit"
    /// means the collection's auth, as on the web.
    pub fn in_collection(&self) -> bool {
        ["collectionId", "apiId"].iter().any(|k| {
            self.extra
                .get(*k)
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.is_empty())
        })
    }

    /// The label of the "inherit" auth type for this request (the web's `inheritLabel`).
    pub fn inherit_label(&self) -> &'static str {
        if self.in_collection() {
            INHERIT_FROM_COLLECTION
        } else {
            AUTH_TYPES[0].1
        }
    }

    pub fn new_local(name: &str) -> Self {
        Self {
            id: new_id(),
            name: name.to_string(),
            method: "GET".into(),
            body_mode: "none".into(),
            auth: Auth {
                kind: "none".into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

fn new_id() -> String {
    use rand::RngCore as _;
    let mut b = [0u8; 8];
    rand::rng().fill_bytes(&mut b);
    format!(
        "local-{}",
        b.iter().map(|x| format!("{x:02x}")).collect::<String>()
    )
}

/// The requests saved on this machine.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LocalStore {
    pub requests: Vec<RequestDoc>,
}

fn dir() -> Option<PathBuf> {
    crate::settings::config_dir()
}

/// The first desktop builds kept headers as one text block.
#[derive(Deserialize)]
struct LegacyStore {
    requests: Vec<LegacyRequest>,
}

#[derive(Deserialize)]
struct LegacyRequest {
    name: String,
    method: String,
    url: String,
    #[serde(default)]
    headers: String,
    #[serde(default)]
    body: String,
}

impl LocalStore {
    /// Loads the saved requests, or starts with one example.
    pub fn load() -> Self {
        let Some(dir) = dir() else {
            return Self::example();
        };
        if let Some(s) = fs::read(dir.join("requests-v2.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<LocalStore>(&b).ok())
        {
            return s;
        }
        // Carry over requests from the earlier file format.
        if let Some(old) = fs::read(dir.join("requests.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<LegacyStore>(&b).ok())
        {
            let requests = old
                .requests
                .into_iter()
                .map(|r| RequestDoc {
                    method: r.method,
                    url: r.url,
                    headers: parse_header_lines(&r.headers),
                    body_mode: if r.body.is_empty() {
                        "none".into()
                    } else {
                        "raw".into()
                    },
                    body: r.body,
                    ..RequestDoc::new_local(&r.name)
                })
                .collect::<Vec<_>>();
            if !requests.is_empty() {
                let s = LocalStore { requests };
                let _ = s.save();
                return s;
            }
        }
        Self::example()
    }

    fn example() -> Self {
        LocalStore {
            requests: vec![RequestDoc {
                url: "https://api.github.com/zen".into(),
                ..RequestDoc::new_local("Example request")
            }],
        }
    }

    /// Writes nothing while Return to stable runs or the data folder is
    /// closed ([`crate::writes`]).
    pub fn save(&self) -> Result<()> {
        crate::writes::check()?;
        let dir = dir().context("no config directory on this system")?;
        fs::create_dir_all(&dir)?;
        fs::write(
            dir.join("requests-v2.json"),
            serde_json::to_vec_pretty(self)?,
        )?;
        Ok(())
    }

    /// Adds the request, or replaces the one with the same id.
    pub fn put(&mut self, doc: RequestDoc) {
        match self.requests.iter_mut().find(|r| r.id == doc.id) {
            Some(r) => *r = doc,
            None => self.requests.push(doc),
        }
        let _ = self.save();
    }

    pub fn remove(&mut self, id: &str) {
        self.requests.retain(|r| r.id != id);
        let _ = self.save();
    }
}

fn parse_header_lines(text: &str) -> Vec<Kv> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            let (k, v) = l.split_once(':')?;
            (!l.starts_with('#')).then(|| Kv {
                key: k.trim().into(),
                value: v.trim().into(),
                enabled: true,
                ..Default::default()
            })
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct LocalResponse {
    pub status: u16,
    pub status_text: String,
    pub duration_ms: u128,
    pub size_bytes: usize,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// The Params rows to add to `url`: enabled, with a key, and not already in the
/// URL's own query with the same key and value (compared decoded, like the
/// server's `queryDecode`, so `a%20b` in the URL is the row value `a b`, and a
/// key or value that isn't valid percent-encoding is compared as written). A key repeated with another value, or
/// repeated only within the rows, is kept as written. Sending and the code
/// snippets both use this, so a snippet shows what is really sent.
pub fn params_to_add<'a>(url: &str, params: &'a [Kv]) -> Vec<&'a Kv> {
    let before_fragment = url.split('#').next().unwrap_or_default();
    let query = before_fragment.split_once('?').map_or("", |(_, q)| q);
    let carried: Vec<(Vec<u8>, Vec<u8>)> = query
        .split('&')
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (query_decode(k), query_decode(v))
        })
        .collect();
    params
        .iter()
        .filter(|p| p.enabled && !p.key.is_empty())
        .filter(|p| {
            !carried
                .iter()
                .any(|(k, v)| k == p.key.as_bytes() && v == p.value.as_bytes())
        })
        .collect()
}

/// One key or value of a query, decoded like the server's `queryDecode` (Go's
/// `url.QueryUnescape`): `+` is a space and `%XX` is that byte. Text that
/// isn't valid percent-encoding is kept whole, as written.
fn query_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = bytes
                    .get(i + 1..i + 3)
                    .and_then(|h| std::str::from_utf8(h).ok())
                    .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
                    .and_then(|h| u8::from_str_radix(h, 16).ok());
                let Some(b) = hex else {
                    return bytes.to_vec();
                };
                out.push(b);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

/// Whether the request's "Encode URL automatically" setting is on. It is on
/// unless the request's Settings tab turned it off.
fn encodes_url(req: &RequestDoc) -> bool {
    req.extra
        .get("settings")
        .and_then(|s| s.get("encodeURL"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

/// One key or value of an added pair, percent-encoded the way the server does
/// it (Go's `url.QueryEscape`): letters, digits and `-_.~` stay, a space is
/// `+`, every other byte is `%XX`.
fn query_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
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

/// The length of the `{{name}}` that `text` starts with, if it starts with one.
/// A variable is what the server fills in (`varRe` in
/// server/api/internal/runner/runner.go): `{{`, a name of letters, digits and
/// `$_.-`, `}}`, with optional spaces or tabs around the name.
fn variable_len(text: &str) -> Option<usize> {
    let inner = text.strip_prefix("{{")?;
    let name = inner.trim_start_matches([' ', '\t']);
    let name_len = name
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'$' | b'_' | b'.' | b'-'))
        .count();
    if name_len == 0 {
        return None;
    }
    let rest = name[name_len..].trim_start_matches([' ', '\t']);
    rest.starts_with("}}").then(|| text.len() - rest.len() + 2)
}

/// `query_escape` for text that is shown, not sent (Copy as cURL): each
/// `{{name}}` stays as written, so it can still be read and filled in; the
/// rest is percent-encoded the same way.
fn query_escape_keeping_variables(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let (before, from) = rest.split_at(start);
        out.push_str(&query_escape(before));
        // Not a variable: the `{` is encoded and the search goes on after it.
        let len = variable_len(from);
        let (kept, after) = from.split_at(len.unwrap_or(1));
        if len.is_some() {
            out.push_str(kept);
        } else {
            out.push_str(&query_escape(kept));
        }
        rest = after;
    }
    out.push_str(&query_escape(rest));
    out
}

/// The characters of a query that can't go on the request line as they are:
/// spaces, control characters, anything outside ASCII, and `"`, `<`, `>`, `'`,
/// which the HTTP client would percent-encode on its own.
fn needs_encoding(c: char) -> bool {
    c <= ' ' || c >= '\u{7f}' || matches!(c, '"' | '<' | '>' | '\'')
}

/// A typed query made safe to send without changing what it says: only the
/// characters that can't be sent as they are get percent-encoded. Everything
/// else, valid percent-encoding or not, stays byte for byte.
fn wire_query(typed: &str, shown: bool) -> String {
    let mut out = String::with_capacity(typed.len());
    let mut i = 0;
    while i < typed.len() {
        let rest = &typed[i..];
        // A `{{ name }}` is kept so it still names the variable: as typed
        // when shown, and without the spaces around the name when sent (a
        // space can't go on the request line, and `%20` would hide the name).
        if let Some(len) = variable_len(rest) {
            let span = &rest[..len];
            if shown {
                out.push_str(span);
            } else {
                out.push_str("{{");
                out.push_str(span[2..len - 2].trim_matches([' ', '\t']));
                out.push_str("}}");
            }
            i += len;
            continue;
        }
        let c = rest.chars().next().unwrap_or_default();
        if needs_encoding(c) {
            for b in c.encode_utf8(&mut [0; 4]).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        } else {
            out.push(c);
        }
        i += c.len_utf8();
    }
    out
}

/// Adds `pair` after what `query` already has.
fn append_query(query: &mut String, pair: &str) {
    if !query.is_empty() && !query.ends_with('&') {
        query.push('&');
    }
    query.push_str(pair);
}

/// `query` with `pair` put where the first segment `has_key` picks is (later
/// ones are dropped), or at the end, like the server's `setQuery`. Every other
/// segment stays as written, in the same order and encoding.
fn set_query(query: &str, pair: &str, has_key: impl Fn(&str) -> bool) -> String {
    if query.is_empty() {
        return pair.to_string();
    }
    let mut out: Vec<&str> = Vec::new();
    let mut placed = false;
    for segment in query.split('&') {
        if segment.is_empty() || !has_key(segment) {
            out.push(segment);
        } else if !placed {
            out.push(pair);
            placed = true;
        }
    }
    let mut out = out.join("&");
    if !placed {
        append_query(&mut out, pair);
    }
    out
}

/// The key of one `key=value` segment of a query, as written.
fn written_key(segment: &str) -> &str {
    segment.split_once('=').map_or(segment, |(k, _)| k)
}

/// `url` split into what comes before the query, the query, and the fragment.
fn split_url(url: &str) -> (&str, Option<&str>, Option<&str>) {
    let (before_fragment, fragment) = match url.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (url, None),
    };
    match before_fragment.split_once('?') {
        Some((base, query)) => (base, Some(query), fragment),
        None => (before_fragment, None, fragment),
    }
}

/// The query that is sent for `typed` (the request's URL as text).
///
/// With "Encode URL automatically" on, like the server: the typed query as
/// typed, then the Params rows it doesn't already carry, percent-encoded, in
/// row order, then the query API key, which takes the place of a pair with the
/// same key.
///
/// With it off nothing is encoded or decoded: the typed query, the rows and the
/// API key go out as written, and keys and values are compared as written.
fn send_query(req: &RequestDoc, typed: &str) -> String {
    query_with(req, typed, query_escape, false)
}

/// `send_query`, with `escape` as the percent-encoding of an added key or
/// value.
fn query_with(req: &RequestDoc, typed: &str, escape: fn(&str) -> String, shown: bool) -> String {
    let typed_query = split_url(typed).1.unwrap_or_default();
    let encode = encodes_url(req);
    let mut query;
    if encode {
        query = wire_query(typed_query, shown);
        for p in params_to_add(typed, &req.params) {
            let pair = format!("{}={}", escape(&p.key), escape(&p.value));
            append_query(&mut query, &pair);
        }
    } else {
        query = typed_query.to_string();
        for p in req.params.iter().filter(|p| p.enabled && !p.key.is_empty()) {
            let pair = format!("{}={}", p.key, p.value);
            let carried = typed_query
                .split('&')
                .any(|segment| segment == pair || (p.value.is_empty() && segment == p.key));
            if !carried {
                append_query(&mut query, &pair);
            }
        }
    }
    if let Some((key, value)) = query_api_key(req) {
        query = if encode {
            let pair = format!("{}={}", escape(key), escape(value));
            set_query(&query, &pair, |segment| {
                query_decode(written_key(segment)) == key.as_bytes()
            })
        } else {
            set_query(&query, &format!("{key}={value}"), |segment| {
                written_key(segment) == key
            })
        };
    }
    query
}

/// `typed` with the query that is sent in place of its own. The rest of the
/// text, `{{variables}}` included, is untouched.
fn with_send_query(req: &RequestDoc, typed: &str) -> String {
    with_query(typed, send_query(req, typed))
}

/// `typed` with `query` in place of its own query.
fn with_query(typed: &str, query: String) -> String {
    let (base, typed_query, fragment) = split_url(typed);
    let mut out = base.to_string();
    if typed_query.is_some() || !query.is_empty() {
        out.push('?');
        out.push_str(&query);
    }
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    out
}

/// The path of `base` (a URL with a scheme, up to its query) as typed: what
/// follows the scheme and the address. The URL parser reads `\` as `/` for
/// the web schemes, so there it ends the address as well.
fn typed_path(base: &str) -> &str {
    let Some((scheme, rest)) = base.split_once("://") else {
        return "";
    };
    let backslash_ends = ["http", "https", "ws", "wss", "ftp", "file"]
        .iter()
        .any(|s| scheme.eq_ignore_ascii_case(s));
    let end = rest
        .find(|c: char| c == '/' || (backslash_ends && c == '\\'))
        .unwrap_or(rest.len());
    &rest[end..]
}

/// With "Encode URL automatically" off the path and the query go out as
/// written, so one that can't be sent that way is an error instead of a
/// malformed request. The address isn't checked: a non-ASCII host is sent as
/// punycode either way.
fn check_sendable_as_written(path: &str, query: &str) -> Result<()> {
    let in_path = path.chars().find(|c| needs_encoding(*c));
    let in_query = query.chars().find(|c| needs_encoding(*c) || *c == '#');
    let Some(c) = in_path.or(in_query) else {
        return Ok(());
    };
    let what = match c {
        ' ' => "a space".to_string(),
        c if c.is_control() => format!("a control character ({})", c.escape_default()),
        c => format!("the character {c}"),
    };
    let encoded: String = c
        .encode_utf8(&mut [0; 4])
        .bytes()
        .map(|b| format!("%{b:02X}"))
        .collect();
    bail!(
        "\"Encode URL automatically\" is off, so the URL's path and query are sent as \
         written, and it has {what} in it, which can't be sent. Write it encoded ({encoded}), or turn the setting on in \
         the request's Settings tab."
    );
}

/// The first `{{variable}}` in the scheme or the host (and port) of a typed
/// URL. A local send doesn't fill variables in, so one there can only end in a
/// lookup of a host that doesn't exist. Elsewhere (the sign-in before `@`, the
/// path, the query) a variable is sent as written.
fn variable_in_address(raw: &str) -> Option<&str> {
    let (scheme, rest) = match raw.split_once("://") {
        Some((scheme, rest)) if !scheme.contains(['/', '?', '#']) => (scheme, rest),
        _ => ("", raw),
    };
    // The URL parser reads `\` as `/` for these schemes (no scheme is sent as
    // https), so there it ends the address as well.
    let backslash_ends = scheme.is_empty()
        || ["http", "https", "ws", "wss", "ftp", "file"]
            .iter()
            .any(|s| scheme.eq_ignore_ascii_case(s));
    let is_end = |c: char| matches!(c, '/' | '?' | '#') || (backslash_ends && c == '\\');
    let authority = rest.split(is_end).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    [scheme, host].into_iter().find_map(|part| {
        let start = part.find("{{")?;
        let end = start + part[start..].find("}}")? + 2;
        Some(&part[start..end])
    })
}

/// The error for a variable left in the scheme or the host of a URL.
fn variable_in_address_error(variable: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "The URL's address still holds the variable {variable}. A request sent from this \
         computer doesn't fill in variables: environments live on the organization's server. \
         Write the address out in its place."
    )
}

/// Parses the URL to send to, and refuses one whose host, as the parser reads
/// it, holds `{{`. That is the last word on what would be looked up: it
/// catches what the text check can't see (extra slashes, a tab the parser
/// drops) and a half-written variable, named up to its `}}` or to the end of
/// the host.
fn parse_send_url(text: &str, raw: &str) -> Result<url::Url> {
    let url = url::Url::parse(text).with_context(|| format!("{raw} isn't a valid URL"))?;
    if let Some(host) = url.host_str()
        && let Some(start) = host.find("{{")
    {
        let found = &host[start..];
        let found = found.find("}}").map_or(found, |end| &found[..end + 2]);
        return Err(variable_in_address_error(found));
    }
    Ok(url)
}

/// The URL a request is sent to: its own URL with the query from `send_query`.
/// Whether a typed URL starts with a scheme: `://` counts only before any
/// `/`, `?` or `#`, so `api.fieldline.example/x?next=http://y` has none.
fn has_scheme(raw: &str) -> bool {
    raw.split_once("://")
        .is_some_and(|(scheme, _)| !scheme.is_empty() && !scheme.contains(['/', '?', '#']))
}

/// Scheme for an address typed without one, matching the server's `withScheme`:
/// local hosts get `http`, every other host gets `https`.
fn default_scheme(raw: &str) -> &'static str {
    let mut host = raw.split(['/', '?', '#']).next().unwrap_or("");
    if let Some(i) = host.rfind('@') {
        host = &host[i + 1..];
    }
    let host = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or(rest)
    } else {
        host.rsplit_once(':').map_or(host, |(h, _)| h)
    };
    let host = host.to_ascii_lowercase();
    if host == "localhost" || host == "127.0.0.1" || host == "::1" || host.ends_with(".local") {
        "http"
    } else {
        "https"
    }
}

fn send_url(req: &RequestDoc) -> Result<url::Url> {
    let raw = req.url.trim();
    if raw.is_empty() {
        bail!("Enter a URL to send the request to.");
    }
    if let Some(variable) = variable_in_address(raw) {
        return Err(variable_in_address_error(variable));
    }
    let raw = if has_scheme(raw) {
        raw.to_string()
    } else {
        format!("{}://{raw}", default_scheme(raw))
    };
    let text = with_send_query(req, &raw);
    if encodes_url(req) {
        return parse_send_url(&text, &raw);
    }
    // Checked on the query itself: a `#` in a row would otherwise cut it short.
    let query = send_query(req, &raw);
    let path = typed_path(split_url(&raw).0);
    check_sendable_as_written(path, &query)?;
    let url = parse_send_url(&text, &raw)?;
    let typed = if path.is_empty() { "/" } else { path };
    if url.path() != typed {
        bail!(
            "\"Encode URL automatically\" is off, so the URL's path is sent as written, but \
             {typed} would go out as {}. Write the path the way it is to be sent, or turn the \
             setting on in the request's Settings tab.",
            url.path()
        );
    }
    if url.query().unwrap_or_default() != query {
        bail!(
            "\"Encode URL automatically\" is off, so the URL's query is sent as written, and it \
             can't be sent that way. Write it percent-encoded, or turn the setting on in the \
             request's Settings tab."
        );
    }
    Ok(url)
}

/// The API key that goes in the query, if the request's auth is set that way.
fn query_api_key(req: &RequestDoc) -> Option<(&str, &str)> {
    let a = &req.auth;
    (a.kind == "apikey" && a.location == "query" && !a.key.is_empty())
        .then_some((a.key.as_str(), a.value.as_str()))
}

/// Sends the request from this machine. `{{variables}}` are sent as written:
/// environments live on the organization's server.
///
/// As on the server, a secret the auth makes or holds (the OAuth 2.0 token,
/// the signed JWT, the AWS secret key, the Digest password) is masked where
/// the endpoint echoes it back: the response headers, the body and the error.
/// The request that goes out carries the real values.
pub fn send(req: &RequestDoc) -> Result<LocalResponse> {
    let mut secrets = Vec::new();
    let result = send_unmasked(req, &mut secrets);
    let mask = crate::mask::response_masker(&secrets);
    match result {
        Ok(mut res) => {
            for (_, value) in &mut res.headers {
                *value = mask(value);
            }
            res.body = mask(&res.body);
            Ok(res)
        }
        // Each cause is masked and the chain rebuilt, so `{err}` stays the
        // short message and `{err:#}` the full one.
        Err(err) => {
            let mut causes = err.chain().map(|e| mask(&e.to_string())).rev();
            let root = anyhow::anyhow!(causes.next().unwrap_or_default());
            Err(causes.fold(root, |err, cause| err.context(cause)))
        }
    }
}

/// `send` before masking; `secrets` gets each secret value the send used, as
/// `secretValues` grows in the server's runner.
fn send_unmasked(req: &RequestDoc, secrets: &mut Vec<String>) -> Result<LocalResponse> {
    let mut url = send_url(req)?;
    // OAuth 2.0 and JWT: the token is got (or signed) before the request goes.
    let a = &req.auth;
    let mut authorization = None;
    match a.kind.as_str() {
        "oauth2" => {
            let token = crate::oauth::access_token(a)?;
            secrets.push(token.clone());
            if !token.is_empty() {
                authorization = Some(format!("Bearer {token}"));
            }
        }
        "jwt" => {
            let token = crate::oauth::sign_jwt(&a.algorithm, &a.secret, &a.payload)?;
            secrets.push(token.clone());
            if a.location == "query" {
                if !a.key.is_empty() {
                    let pair = format!("{}={}", query_escape(&a.key), query_escape(&token));
                    let query = set_query(url.query().unwrap_or(""), &pair, |segment| {
                        query_decode(written_key(segment)) == a.key.as_bytes()
                    });
                    url.set_query(Some(&query));
                }
            } else {
                let prefix = if a.header_prefix.is_empty() {
                    "Bearer"
                } else {
                    a.header_prefix.as_str()
                };
                authorization = Some(format!("{prefix} {token}").trim().to_string());
            }
        }
        "awsv4" | "digest" => secrets.extend([a.secret_key.clone(), a.password.clone()]),
        _ => {}
    }

    let method = reqwest::Method::from_bytes(req.method.as_bytes()).context("unknown method")?;
    // The request's own Settings tab.
    let setting = |key: &str| req.extra.get("settings").and_then(|s| s.get(key)).cloned();
    let flag = |key: &str| setting(key).and_then(|v| v.as_bool()).unwrap_or(true);
    let timeout_ms = setting("timeoutMs")
        .and_then(|v| v.as_u64())
        .filter(|ms| *ms > 0)
        .unwrap_or(30_000);
    let mut builder = reqwest::blocking::Client::builder()
        .user_agent(concat!("Requara-Desktop/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_millis(timeout_ms));
    if !flag("followRedirects") {
        builder = builder.redirect(reqwest::redirect::Policy::none());
    }
    if !flag("verifySSL") {
        builder = builder.danger_accept_invalid_certs(true);
    }
    let client = builder.build()?;
    let has_body = req.body_mode != "none"
        && !req.body.is_empty()
        && method != reqwest::Method::GET
        && method != reqwest::Method::HEAD;
    // The headers in the order they go: the enabled rows, the auth, then a
    // Content-Type when the body needs one and has none.
    let mut headers: Vec<(String, String)> = req
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.is_empty())
        .map(|h| (h.key.clone(), h.value.clone()))
        .collect();
    let has_content_type = headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
    let a = &req.auth;
    match a.kind.as_str() {
        "bearer" if !a.token.is_empty() => {
            headers.push(("Authorization".into(), format!("Bearer {}", a.token)))
        }
        "basic" => {
            use base64::Engine;
            let pair = format!("{}:{}", a.username, a.password);
            headers.push((
                "Authorization".into(),
                format!(
                    "Basic {}",
                    base64::engine::general_purpose::STANDARD.encode(pair)
                ),
            ))
        }
        "apikey" if a.location != "query" && !a.key.is_empty() => {
            headers.push((a.key.clone(), a.value.clone()))
        }
        _ => {}
    }
    if let Some(value) = authorization {
        headers.push(("Authorization".into(), value));
    }
    let mut body = Vec::new();
    if has_body {
        let (content_type, text) = match req.body_mode.as_str() {
            "json" => ("application/json", req.body.clone()),
            "graphql" => (
                "application/json",
                serde_json::json!({ "query": req.body }).to_string(),
            ),
            "form-urlencoded" => ("application/x-www-form-urlencoded", req.body.clone()),
            _ => ("text/plain", req.body.clone()),
        };
        if !has_content_type {
            headers.push(("Content-Type".into(), content_type.into()));
        }
        body = text.into_bytes();
    }
    // AWS Signature: signed over the exact headers and body that go.
    if a.kind == "awsv4" {
        let added = crate::sigauth::aws_sign(
            &crate::sigauth::AwsRequest {
                method: method.as_str(),
                url: &url,
                headers: &headers,
                body: &body,
            },
            &crate::sigauth::AwsKeys {
                access_key: &a.access_key,
                secret_key: &a.secret_key,
                session_token: &a.session_token,
                region: &a.region,
                service: &a.service,
            },
            &crate::sigauth::amz_now(),
        );
        headers.retain(|(k, _)| !added.iter().any(|(n, _)| n.eq_ignore_ascii_case(k)));
        headers.extend(added);
    }
    let build = |extra: Option<&str>| {
        let mut rb = client.request(method.clone(), url.clone());
        for (k, v) in &headers {
            if extra.is_some() && k.eq_ignore_ascii_case("authorization") {
                continue;
            }
            rb = rb.header(k, v);
        }
        if let Some(value) = extra {
            rb = rb.header("Authorization", value);
        }
        if has_body {
            rb = rb.body(body.clone());
        }
        rb
    };

    let started = Instant::now();
    let mut res = build(None)
        .send()
        .with_context(|| format!("Couldn't reach {url}"))?;
    // HTTP Digest: answer the server's challenge and send again.
    if a.kind == "digest" && res.status() == reqwest::StatusCode::UNAUTHORIZED {
        let challenge = res
            .headers()
            .get("www-authenticate")
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
            .unwrap_or_default();
        let uri = &url[url::Position::BeforePath..url::Position::AfterQuery];
        let authz = crate::sigauth::digest_authorization(
            &challenge,
            method.as_str(),
            uri,
            &a.username,
            &a.password,
            &crate::sigauth::cnonce(),
        )?;
        drop(res);
        res = build(Some(&authz))
            .send()
            .with_context(|| format!("Couldn't reach {url}"))?;
    }
    let status = res.status();
    let headers: Vec<(String, String)> = res
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    let bytes = res.bytes()?;
    let duration_ms = started.elapsed().as_millis();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    // Pretty-print JSON so it's readable.
    let body = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or(text);
    Ok(LocalResponse {
        status: status.as_u16(),
        status_text: status.canonical_reason().unwrap_or("").to_string(),
        duration_ms,
        size_bytes: bytes.len(),
        headers,
        body,
    })
}

/// The request's URL as it is shown in code (Copy as cURL, the code
/// snippets): as typed, with the query that is sent, before the fragment. The
/// one difference from what is sent is that a `{{name}}` in a Params row or in
/// the query API key stays as written where the send would percent-encode it.
pub(crate) fn url_as_shown(req: &RequestDoc) -> String {
    let mut query = query_with(req, &req.url, query_escape_keeping_variables, true);
    // A JWT in the query is shown as {{jwt}}, as the web's snippets show it.
    let a = &req.auth;
    if a.kind == "jwt" && a.location == "query" && !a.key.is_empty() {
        let pair = format!("{}={{{{jwt}}}}", query_escape_keeping_variables(&a.key));
        query = set_query(&query, &pair, |segment| written_key(segment) == a.key);
    }
    with_query(&req.url, query)
}

/// The URL, the headers (the enabled rows, then the auth from
/// [`auth_headers`], then a Content-Type when the body needs one and has none)
/// and the body text, as every code view shows them: Copy as cURL and each
/// code snippet language (`parts()` in server/web/src/components/CodeSnippet.tsx).
pub(crate) fn code_parts(req: &RequestDoc) -> (String, Vec<(String, String)>, String) {
    let url = url_as_shown(req);
    let mut headers: Vec<(String, String)> = req
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.is_empty())
        .map(|h| (h.key.clone(), h.value.clone()))
        .collect();
    headers.extend(auth_headers(&req.auth));
    let has_ct = headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
    let mut body = String::new();
    if ["json", "raw", "graphql", "form-urlencoded"].contains(&req.body_mode.as_str()) {
        body = req.body.clone();
        if !has_ct {
            match req.body_mode.as_str() {
                "json" | "graphql" => {
                    headers.push(("Content-Type".into(), "application/json".into()))
                }
                "form-urlencoded" => headers.push((
                    "Content-Type".into(),
                    "application/x-www-form-urlencoded".into(),
                )),
                _ => {}
            }
        }
    }
    (url, headers, body)
}

/// The request as a cURL command: Copy as cURL and the cURL code snippet.
/// The URL keeps a `{{name}}` in a Params row or in the query API key as
/// written where the send would percent-encode it: the command is read and
/// filled in by a person. The body goes in `--data-raw` as typed.
pub fn curl(req: &RequestDoc) -> String {
    let (url, headers, body) = code_parts(req);
    let mut lines = vec![format!(
        "curl -X {} {}",
        shell_method(&req.method.to_uppercase()),
        sq(&url)
    )];
    lines.extend(
        headers
            .iter()
            .map(|(k, v)| format!("  -H {}", sq(&format!("{k}: {v}")))),
    );
    if !body.is_empty() {
        lines.push(format!("  --data-raw {}", sq(&body)));
    }
    lines.join(" \\\n")
}

/// The method as a shell word: left bare when it is only letters, digits,
/// `-`, `_` or `.` (every real method), and single-quoted otherwise.
pub fn shell_method(m: &str) -> String {
    if !m.is_empty()
        && m.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        m.to_string()
    } else {
        sq(m)
    }
}

/// The headers the auth adds to a request shown as code, written the way the
/// web's snippets write them (`parts()` in
/// server/web/src/components/CodeSnippet.tsx). `{{variables}}` stay as
/// written. Basic auth names the user and never the password: a copied
/// command gets pasted into chats and tickets. `none`, `inherit` and an API
/// key that goes in the query add nothing here.
pub fn auth_headers(auth: &Auth) -> Vec<(String, String)> {
    match auth.kind.as_str() {
        "bearer" if auth.token.is_empty() => vec![],
        "bearer" => vec![("Authorization".into(), format!("Bearer {}", auth.token))],
        "basic" => vec![(
            "Authorization".into(),
            format!(
                "Basic <base64 of {}:{}>",
                auth.username,
                if auth.password.is_empty() { "" } else { "…" }
            ),
        )],
        "apikey" if auth.location != "query" && !auth.key.is_empty() => {
            vec![(auth.key.clone(), auth.value.clone())]
        }
        // The token is fetched or signed when sending: the code names it.
        "oauth2" => vec![("Authorization".into(), "Bearer {{access_token}}".into())],
        "jwt" if auth.location != "query" => {
            let prefix = if auth.header_prefix.is_empty() {
                "Bearer"
            } else {
                auth.header_prefix.as_str()
            };
            vec![("Authorization".into(), format!("{prefix} {{{{jwt}}}}"))]
        }
        _ => Vec::new(),
    }
}

/// `s` as one single-quoted shell word: each `'` becomes `'\''`, so no value
/// can end the quoted string early.
pub fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod request_cases;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn kv(k: &str, v: &str, enabled: bool) -> Kv {
        Kv {
            key: k.into(),
            value: v.into(),
            enabled,
            ..Default::default()
        }
    }

    #[test]
    fn reads_server_json_and_keeps_unknown_fields() {
        let json = r#"{"id":"r1","apiId":"a1","folder":"Charges","name":"Create","method":"POST","url":"{{base_url}}/v2",
            "params":null,"headers":[{"key":"X","value":"1","enabled":true}],"bodyMode":"json","body":"{}",
            "auth":{"type":"bearer","token":"{{secret_key}}"},"preScript":"","postScript":"test()",
            "settings":{"timeoutMs":500},"operationKey":"POST /v2","updatedAt":"2026-01-01T00:00:00Z"}"#;
        let doc: RequestDoc = serde_json::from_str(json).unwrap();
        assert_eq!(doc.auth.kind, "bearer");
        assert!(doc.params.is_empty());
        assert_eq!(doc.post_script, "test()");
        let back = serde_json::to_value(&doc).unwrap();
        assert_eq!(back["settings"]["timeoutMs"], 500);
        assert_eq!(back["apiId"], "a1");
        assert_eq!(back["bodyMode"], "json");
        assert_eq!(back["auth"]["type"], "bearer");
    }

    #[test]
    fn sends_locally_with_params_headers_auth_and_body() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = r#"{"ok":true}"#;
            write!(
                s,
                "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nX-Test: yes\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            req
        });
        let res = send(&RequestDoc {
            method: "POST".into(),
            url: format!("http://{addr}/things"),
            params: vec![kv("expand", "a b", true), kv("off", "x", false)],
            headers: vec![kv("X-Api-Key", "secret", true), kv("X-Off", "1", false)],
            auth: Auth {
                kind: "bearer".into(),
                token: "tok".into(),
                ..Default::default()
            },
            body_mode: "json".into(),
            body: r#"{"a":1}"#.into(),
            ..RequestDoc::new_local("t")
        })
        .unwrap();
        let seen = server.join().unwrap().to_ascii_lowercase();
        assert!(
            seen.starts_with("post /things?expand=a+b http/1.1"),
            "{seen}"
        );
        assert!(seen.contains("x-api-key: secret") && !seen.contains("x-off"));
        assert!(seen.contains("authorization: bearer tok"));
        assert!(seen.contains("content-type: application/json"));
        assert!(seen.ends_with(r#"{"a":1}"#));
        assert_eq!(res.status, 201);
        assert!(res.headers.iter().any(|(k, v)| k == "x-test" && v == "yes"));
        assert_eq!(res.body, "{\n  \"ok\": true\n}");
    }

    fn sent(url: &str, params: Vec<Kv>) -> String {
        send_url(&RequestDoc {
            url: url.into(),
            params,
            ..RequestDoc::new_local("t")
        })
        .unwrap()
        .to_string()
    }

    fn shown(url: &str) -> String {
        url_as_shown(&RequestDoc {
            url: url.into(),
            ..RequestDoc::new_local("t")
        })
    }

    #[test]
    fn a_variable_with_spaces_in_the_typed_query_stays_readable() {
        assert_eq!(
            shown("https://x.test/a?q={{ token }}"),
            "https://x.test/a?q={{ token }}"
        );
        assert_eq!(
            send_url(&RequestDoc {
                url: "https://x.test/a?q={{ token }}".into(),
                ..RequestDoc::new_local("t")
            })
            .unwrap()
            .query(),
            Some("q={{token}}")
        );
    }

    #[test]
    fn a_variable_with_spaces_goes_on_the_request_line_still_naming_the_variable() {
        // The bytes the server receives: the variable without the spaces
        // around its name, which the server's `{{\s*name\s*}}` still matches.
        let seen = sent_as(RequestDoc {
            url: "/a?q={{ token }}&r=x y".into(),
            ..RequestDoc::new_local("t")
        });
        assert_eq!(seen.target, "/a?q={{token}}&r=x%20y");
    }

    #[test]
    fn a_variable_without_spaces_in_the_typed_query_is_unchanged() {
        assert_eq!(
            shown("https://x.test/a?q={{token}}"),
            "https://x.test/a?q={{token}}"
        );
        assert_eq!(
            sent("https://x.test/a?q={{token}}", vec![]),
            "https://x.test/a?q={{token}}"
        );
    }

    #[test]
    fn a_space_next_to_a_variable_is_still_encoded() {
        assert_eq!(
            shown("https://x.test/a?q=a {{ token }} b\""),
            "https://x.test/a?q=a%20{{ token }}%20b%22"
        );
        assert_eq!(
            sent("https://x.test/a?q=a {{ token }} b\"", vec![]),
            "https://x.test/a?q=a%20{{token}}%20b%22"
        );
        // Not a variable: its spaces are encoded.
        assert_eq!(
            sent("https://x.test/a?q={{ a b }}", vec![]),
            "https://x.test/a?q={{%20a%20b%20}}"
        );
    }

    #[test]
    fn https_is_added_only_when_the_url_has_no_scheme() {
        assert_eq!(
            sent("api.fieldline.example/users?next=http://x", vec![]),
            "https://api.fieldline.example/users?next=http://x"
        );
        assert_eq!(
            sent("api.fieldline.example/a#b://c", vec![]),
            "https://api.fieldline.example/a#b://c"
        );
        assert_eq!(
            sent("api.example.com/x", vec![]),
            "https://api.example.com/x"
        );
        assert_eq!(sent("http://a.test/x", vec![]), "http://a.test/x");
        assert_eq!(sent("localhost:8080/x", vec![]), "http://localhost:8080/x");
        assert_eq!(sent("LocalHost/x", vec![]), "http://localhost/x");
        assert_eq!(sent("127.0.0.1:3000/x", vec![]), "http://127.0.0.1:3000/x");
        assert_eq!(sent("[::1]:8080/x", vec![]), "http://[::1]:8080/x");
        assert_eq!(sent("printer.local/x", vec![]), "http://printer.local/x");
        assert_eq!(sent("user@localhost/x", vec![]), "http://user@localhost/x");
        assert_eq!(
            sent("localhost.evil.com/x", vec![]),
            "https://localhost.evil.com/x"
        );
        assert_eq!(
            sent("https://a.test/x?u=http://b", vec![]),
            "https://a.test/x?u=http://b"
        );
    }

    #[test]
    fn a_param_the_url_already_carries_is_sent_once() {
        assert_eq!(
            sent(
                "https://api.fieldline.example/v1/users?limit=20&role=admin",
                vec![kv("limit", "20", true), kv("role", "admin", true)]
            ),
            "https://api.fieldline.example/v1/users?limit=20&role=admin"
        );
        // Compared decoded: `a%20b` in the URL is the row value `a b`.
        assert_eq!(
            sent("https://x.test/?q=a%20b", vec![kv("q", "a b", true)]),
            "https://x.test/?q=a%20b"
        );
    }

    #[test]
    fn a_param_repeated_with_another_value_is_sent_as_written() {
        assert_eq!(
            sent("https://x.test/?tag=a", vec![kv("tag", "b", true)]),
            "https://x.test/?tag=a&tag=b"
        );
        // Repeated only within the rows, or only within the URL.
        assert_eq!(
            sent(
                "https://x.test/",
                vec![kv("tag", "a", true), kv("tag", "a", true)]
            ),
            "https://x.test/?tag=a&tag=a"
        );
        assert_eq!(
            sent("https://x.test/?tag=a&tag=a", vec![]),
            "https://x.test/?tag=a&tag=a"
        );
    }

    #[test]
    fn a_row_the_url_lacks_is_added() {
        assert_eq!(
            sent("https://x.test/users", vec![kv("limit", "20", true)]),
            "https://x.test/users?limit=20"
        );
        assert_eq!(
            sent("https://x.test/users?a=1", vec![kv("limit", "20", true)]),
            "https://x.test/users?a=1&limit=20"
        );
    }

    #[test]
    fn a_query_only_in_the_url_is_sent_unchanged() {
        assert_eq!(
            sent("https://x.test/users?limit=20&role=admin", vec![]),
            "https://x.test/users?limit=20&role=admin"
        );
    }

    #[test]
    fn disabled_and_keyless_rows_are_ignored() {
        assert_eq!(
            sent(
                "https://x.test/users?limit=20",
                vec![kv("off", "x", false), kv("", "y", true)]
            ),
            "https://x.test/users?limit=20"
        );
    }

    #[test]
    fn the_query_api_key_is_still_added() {
        let url = send_url(&RequestDoc {
            url: "https://x.test/?limit=20".into(),
            params: vec![kv("limit", "20", true)],
            auth: Auth {
                kind: "apikey".into(),
                location: "query".into(),
                key: "api_key".into(),
                value: "abc".into(),
                ..Default::default()
            },
            ..RequestDoc::new_local("t")
        })
        .unwrap();
        assert_eq!(url.as_str(), "https://x.test/?limit=20&api_key=abc");
    }

    #[test]
    fn needs_a_url_and_builds_curl() {
        assert!(send(&RequestDoc::new_local("t")).is_err());
        let c = curl(&RequestDoc {
            url: "https://x.test".into(),
            headers: vec![kv("A", "b", true)],
            ..RequestDoc::new_local("t")
        });
        assert_eq!(c, "curl -X GET 'https://x.test' \\\n  -H 'A: b'");
    }

    // ----- sending, against a server inside the test process -----

    use crate::testutil::{Reply, Seen, TestServer};

    fn auth(kind: &str) -> Auth {
        Auth {
            kind: kind.into(),
            ..Default::default()
        }
    }

    /// Sends `doc` (its URL is a path on the test server) and returns what arrived.
    fn sent_as(mut doc: RequestDoc) -> Seen {
        let server = TestServer::echo();
        doc.url = format!("{}{}", server.url, doc.url);
        send(&doc).unwrap();
        server.seen()
    }

    fn post() -> RequestDoc {
        RequestDoc {
            method: "POST".into(),
            url: "/things".into(),
            ..RequestDoc::new_local("t")
        }
    }

    #[test]
    fn disabled_and_keyless_headers_are_left_out() {
        let seen = sent_as(RequestDoc {
            headers: vec![
                kv("X-On", "1", true),
                kv("X-Off", "2", false),
                kv("", "no key", true),
            ],
            ..post()
        });
        assert_eq!(seen.header("x-on"), Some("1"));
        assert!(seen.headers("x-off").is_empty());
        assert!(!seen.headers.iter().any(|(_, v)| v == "no key"));
        assert_eq!(
            seen.header("user-agent"),
            Some(concat!("Requara-Desktop/", env!("CARGO_PKG_VERSION")))
        );
    }

    #[test]
    fn a_header_given_twice_is_sent_twice_in_order() {
        let seen = sent_as(RequestDoc {
            headers: vec![
                kv("X-Tag", "a", true),
                kv("x-tag", "b", true),
                kv("X-Tag", "off", false),
            ],
            ..post()
        });
        assert_eq!(seen.headers("x-tag"), ["a", "b"]);
    }

    #[test]
    fn no_auth_and_inherit_send_no_authorization() {
        for kind in ["none", "inherit", ""] {
            let seen = sent_as(RequestDoc {
                auth: Auth {
                    // Left over from another auth type: not sent.
                    token: "stale".into(),
                    username: "u".into(),
                    key: "X-Key".into(),
                    value: "v".into(),
                    ..auth(kind)
                },
                ..post()
            });
            assert!(seen.headers("authorization").is_empty(), "{kind}");
            assert!(seen.headers("x-key").is_empty(), "{kind}");
            assert_eq!(seen.target, "/things", "{kind}");
        }
    }

    #[test]
    fn aws_signature_signs_what_is_sent() {
        let seen = sent_as(RequestDoc {
            body_mode: "json".into(),
            body: "{}".into(),
            auth: Auth {
                access_key: "AK".into(),
                secret_key: "SK".into(),
                session_token: "ST".into(),
                region: "us-east-1".into(),
                service: "execute-api".into(),
                ..auth("awsv4")
            },
            ..post()
        });
        let authz = seen.header("authorization").expect("one Authorization");
        assert!(
            authz.starts_with("AWS4-HMAC-SHA256 Credential=AK/"),
            "{authz}"
        );
        assert!(authz.contains("/us-east-1/execute-api/aws4_request, SignedHeaders=content-type;host;x-amz-content-sha256;x-amz-date;x-amz-security-token, Signature="), "{authz}");
        assert_eq!(seen.header("x-amz-security-token"), Some("ST"));
        assert_eq!(
            seen.header("x-amz-content-sha256"),
            Some("44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a")
        );
        assert_eq!(seen.body, "{}");
        // Recomputed from what arrived, the signature is the same.
        let url =
            url::Url::parse(&format!("http://{}/things", seen.header("host").unwrap())).unwrap();
        let again = crate::sigauth::aws_sign(
            &crate::sigauth::AwsRequest {
                method: "POST",
                url: &url,
                headers: &[("Content-Type".into(), "application/json".into())],
                body: b"{}",
            },
            &crate::sigauth::AwsKeys {
                access_key: "AK",
                secret_key: "SK",
                session_token: "ST",
                region: "us-east-1",
                service: "execute-api",
            },
            seen.header("x-amz-date").unwrap(),
        );
        assert_eq!(again.last().unwrap().1, authz);
    }

    /// As TestDigest in server/api/internal/runner/auth_test.go: a 401 with a
    /// challenge, then the same request with the answer, checked here.
    #[test]
    fn digest_answers_the_challenge_and_sends_again() {
        const CHALLENGE: &str = r#"Digest realm="test", qop="auth", nonce="abc123", opaque="op""#;
        let server = TestServer::start(|seen| {
            let Some(a) = seen.header("authorization") else {
                return Reply {
                    challenge: Some(CHALLENGE.into()),
                    ..Reply::text(401, "")
                };
            };
            let cnonce = a
                .split("cnonce=\"")
                .nth(1)
                .unwrap_or("")
                .trim_end_matches('"');
            let want = crate::sigauth::digest_authorization(
                CHALLENGE,
                &seen.method,
                &seen.target,
                "ana",
                "pw",
                cnonce,
            )
            .unwrap();
            if a == want {
                Reply::text(200, "ok")
            } else {
                Reply::text(403, "bad")
            }
        });
        let doc = RequestDoc {
            url: format!("{}/secret?x=1", server.url),
            body_mode: "raw".into(),
            body: "hi".into(),
            auth: Auth {
                username: "ana".into(),
                password: "pw".into(),
                ..auth("digest")
            },
            ..post()
        };
        let res = send(&doc).unwrap();
        assert_eq!((res.status, res.body.as_str()), (200, "ok"));
        let (first, second) = (server.seen(), server.seen());
        assert!(first.headers("authorization").is_empty());
        assert_eq!(second.target, "/secret?x=1");
        assert_eq!(second.body, "hi");
        assert!(
            second
                .header("authorization")
                .unwrap()
                .contains(r#"uri="/secret?x=1""#)
        );

        // No Digest challenge: the send says so.
        let plain = TestServer::start(|_| Reply::text(401, ""));
        let err = send(&RequestDoc {
            url: format!("{}/x", plain.url),
            ..doc
        })
        .unwrap_err()
        .to_string();
        assert!(err.contains("didn't offer Digest"), "{err}");
    }

    #[test]
    fn empty_bearer_token_adds_no_code_header() {
        assert!(auth_headers(&auth("bearer")).is_empty());
        let a = Auth {
            token: "t".into(),
            ..auth("bearer")
        };
        assert_eq!(
            auth_headers(&a),
            vec![("Authorization".into(), "Bearer t".into())]
        );
    }

    #[test]
    fn bearer_auth_sends_the_token() {
        let seen = sent_as(RequestDoc {
            auth: Auth {
                token: "abc.def".into(),
                ..auth("bearer")
            },
            ..post()
        });
        assert_eq!(seen.header("authorization"), Some("Bearer abc.def"));
        // No token typed yet: no header rather than an empty one.
        let seen = sent_as(RequestDoc {
            auth: auth("bearer"),
            ..post()
        });
        assert!(seen.headers("authorization").is_empty());
    }

    #[test]
    fn oauth2_sends_the_pasted_or_fetched_token() {
        let seen = sent_as(RequestDoc {
            auth: Auth {
                grant_type: "manual".into(),
                token: "pasted".into(),
                ..auth("oauth2")
            },
            ..post()
        });
        assert_eq!(seen.header("authorization"), Some("Bearer pasted"));

        let idp = TestServer::start(|_| {
            Reply::json(200, r#"{"access_token":"fetched","expires_in":600}"#)
        });
        let seen = sent_as(RequestDoc {
            auth: Auth {
                grant_type: "client_credentials".into(),
                token_url: format!("{}/token", idp.url),
                client_id: "local-send".into(),
                ..auth("oauth2")
            },
            ..post()
        });
        assert_eq!(seen.header("authorization"), Some("Bearer fetched"));
        assert_eq!(
            idp.drain()[0].body,
            "grant_type=client_credentials&client_id=local-send"
        );

        // No token yet for the authorization-code grant: the send stops and says why.
        let err = send(&RequestDoc {
            url: "http://127.0.0.1:9/x".into(),
            auth: Auth {
                grant_type: "authorization_code".into(),
                ..auth("oauth2")
            },
            ..post()
        })
        .unwrap_err();
        assert!(err.to_string().contains("Get new access token"), "{err}");
    }

    #[test]
    fn jwt_bearer_signs_a_token_for_the_header_or_the_query() {
        let jwt = |location: &str, prefix: &str| Auth {
            secret: "k".into(),
            payload: r#"{"sub":"u1"}"#.into(),
            header_prefix: prefix.into(),
            key: "token".into(),
            location: location.into(),
            ..auth("jwt")
        };
        let seen = sent_as(RequestDoc {
            auth: jwt("", ""),
            ..post()
        });
        let value = seen.header("authorization").unwrap().to_string();
        let token = value.strip_prefix("Bearer ").expect("Bearer prefix");
        assert_eq!(token.split('.').count(), 3);
        let seen = sent_as(RequestDoc {
            auth: jwt("", "JWT"),
            ..post()
        });
        assert!(seen.header("authorization").unwrap().starts_with("JWT ey"));
        let seen = sent_as(RequestDoc {
            auth: jwt("query", ""),
            params: vec![kv("a", "1", true)],
            ..post()
        });
        assert!(seen.headers("authorization").is_empty());
        assert!(
            seen.target.starts_with("/things?a=1&token=ey"),
            "{}",
            seen.target
        );
        // Code views name the token rather than sign one.
        let shown = RequestDoc {
            url: "https://x.test/things?a=1".into(),
            auth: jwt("query", ""),
            ..post()
        };
        assert_eq!(
            url_as_shown(&shown),
            "https://x.test/things?a=1&token={{jwt}}"
        );
        assert_eq!(
            auth_headers(&jwt("", "")),
            vec![("Authorization".into(), "Bearer {{jwt}}".into())]
        );
        assert_eq!(
            auth_headers(&auth("oauth2")),
            vec![("Authorization".into(), "Bearer {{access_token}}".into())]
        );
        // A payload that isn't JSON stops the send.
        let err = send(&RequestDoc {
            url: "http://127.0.0.1:9/x".into(),
            auth: Auth {
                payload: "{nope".into(),
                ..auth("jwt")
            },
            ..post()
        })
        .unwrap_err();
        assert!(err.to_string().contains("isn't valid JSON"));
    }

    /// As TestSendMasksSecretsEchoedInTheResponse in
    /// server/api/internal/runner/runner_test.go: a token the auth made (signed
    /// JWT, fetched OAuth 2.0 token) and the endpoint echoes back is masked in
    /// the response headers and body, while the request carries the real one.
    #[test]
    fn a_token_echoed_back_is_masked_in_the_response() {
        let echo = || {
            TestServer::start(|seen| {
                let a = seen.header("authorization").unwrap_or("").to_string();
                let token = a.rsplit(' ').next().unwrap_or("").to_string();
                Reply {
                    challenge: Some(a),
                    ..Reply::json(200, &format!(r#"{{"auth":"{token}","q":"?t={token}"}}"#))
                }
            })
        };
        let server = echo();
        let res = send(&RequestDoc {
            url: format!("{}/things", server.url),
            auth: Auth {
                secret: "k".into(),
                payload: r#"{"sub":"u1"}"#.into(),
                ..auth("jwt")
            },
            ..post()
        })
        .unwrap();
        let sent = server.seen().header("authorization").unwrap().to_string();
        let token = sent.strip_prefix("Bearer ").unwrap();
        assert_eq!(token.split('.').count(), 3, "the real token goes out");
        let shown = format!("{:?} {}", res.headers, res.body);
        assert!(!shown.contains(token), "token echoed: {shown}");
        assert!(res.body.contains(r#""auth": "••••••••""#), "{}", res.body);
        let header = res.headers.iter().find(|(k, _)| k == "www-authenticate");
        assert_eq!(header.unwrap().1, "Bearer ••••••••");

        let idp = TestServer::start(|_| {
            Reply::json(
                200,
                r#"{"access_token":"fetched-token-1","expires_in":600}"#,
            )
        });
        let server = echo();
        let res = send(&RequestDoc {
            url: format!("{}/things", server.url),
            auth: Auth {
                grant_type: "client_credentials".into(),
                token_url: format!("{}/token", idp.url),
                client_id: "mask".into(),
                ..auth("oauth2")
            },
            ..post()
        })
        .unwrap();
        assert_eq!(
            server.seen().header("authorization"),
            Some("Bearer fetched-token-1")
        );
        assert!(!res.body.contains("fetched-token-1"), "{}", res.body);
        assert!(res.body.contains(r#""auth": "••••••••""#), "{}", res.body);
    }

    /// A send that fails names the URL, which can carry a JWT in the query:
    /// the error masks it, as the server masks its error.
    #[test]
    fn a_token_in_an_error_is_masked() {
        let err = send(&RequestDoc {
            url: "http://127.0.0.1:9/x".into(),
            auth: Auth {
                secret: "k".into(),
                payload: r#"{"sub":"u1"}"#.into(),
                key: "token".into(),
                location: "query".into(),
                ..auth("jwt")
            },
            ..post()
        })
        .unwrap_err();
        let text = format!("{err:#}");
        assert!(text.contains("token=••••••••"), "{text}");
        assert!(!text.contains("token=ey"), "{text}");
    }

    #[test]
    fn auth_fields_the_desktop_does_not_edit_are_kept() {
        let json = r#"{"type":"awsv4","accessKey":"AK","region":"eu-west-1","grantType":"password","expiresAt":17}"#;
        let a: Auth = serde_json::from_str(json).unwrap();
        assert_eq!((a.grant_type.as_str(), a.expires_at), ("password", 17));
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            serde_json::from_str::<serde_json::Value>(json).unwrap()
        );
    }

    #[test]
    fn basic_auth_sends_user_and_password_in_base64() {
        let seen = sent_as(RequestDoc {
            auth: Auth {
                username: "Aladdin".into(),
                password: "open sesame".into(),
                ..auth("basic")
            },
            ..post()
        });
        // The example in RFC 7617.
        assert_eq!(
            seen.header("authorization"),
            Some("Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==")
        );
    }

    #[test]
    fn an_api_key_goes_in_a_header_or_in_the_query() {
        let key = |location: &str| Auth {
            key: "X-API-Key".into(),
            value: "k 1".into(),
            location: location.into(),
            ..auth("apikey")
        };
        for location in ["header", ""] {
            let seen = sent_as(RequestDoc {
                auth: key(location),
                ..post()
            });
            assert_eq!(seen.header("x-api-key"), Some("k 1"), "{location:?}");
            assert_eq!(seen.target, "/things");
        }
        let seen = sent_as(RequestDoc {
            auth: key("query"),
            params: vec![kv("a", "1", true)],
            ..post()
        });
        assert!(seen.headers("x-api-key").is_empty());
        assert_eq!(seen.target, "/things?a=1&X-API-Key=k+1");
        // No key name: nothing is added.
        let seen = sent_as(RequestDoc {
            auth: Auth {
                value: "v".into(),
                location: "query".into(),
                ..auth("apikey")
            },
            ..post()
        });
        assert_eq!(seen.target, "/things");
    }

    fn with_body(mode: &str, body: &str) -> RequestDoc {
        RequestDoc {
            body_mode: mode.into(),
            body: body.into(),
            ..post()
        }
    }

    #[test]
    fn body_mode_none_sends_no_body() {
        // Text left in the editor from another mode is not sent.
        let seen = sent_as(with_body("none", "left over"));
        assert_eq!(seen.body, "");
        assert!(seen.headers("content-type").is_empty());
    }

    #[test]
    fn a_json_body_is_sent_as_written() {
        let text = "{\n  \"amount\": 4200,\n  \"note\": \"café\"\n}";
        let seen = sent_as(with_body("json", text));
        assert_eq!(seen.body, text);
        assert_eq!(seen.header("content-type"), Some("application/json"));
        assert_eq!(
            seen.header("content-length"),
            Some(text.len().to_string().as_str())
        );
    }

    #[test]
    fn a_url_encoded_body_is_sent_as_written() {
        let seen = sent_as(with_body("form-urlencoded", "a=1&b=two+words"));
        assert_eq!(seen.body, "a=1&b=two+words");
        assert_eq!(
            seen.header("content-type"),
            Some("application/x-www-form-urlencoded")
        );
    }

    #[test]
    fn a_raw_body_is_plain_text() {
        let seen = sent_as(with_body("raw", "hello <world>"));
        assert_eq!(seen.body, "hello <world>");
        assert_eq!(seen.header("content-type"), Some("text/plain"));
    }

    #[test]
    fn a_graphql_body_is_wrapped_as_a_query() {
        let seen = sent_as(with_body("graphql", "{ users { id \"x\" } }"));
        assert_eq!(seen.header("content-type"), Some("application/json"));
        assert_eq!(
            seen.json(),
            serde_json::json!({ "query": "{ users { id \"x\" } }" })
        );
    }

    #[test]
    fn a_content_type_header_of_your_own_replaces_the_default() {
        let seen = sent_as(RequestDoc {
            headers: vec![kv("content-type", "application/vnd.fieldline+json", true)],
            ..with_body("json", "{}")
        });
        assert_eq!(
            seen.header("content-type"),
            Some("application/vnd.fieldline+json")
        );
        // A disabled one doesn't count.
        let seen = sent_as(RequestDoc {
            headers: vec![kv("Content-Type", "text/csv", false)],
            ..with_body("json", "{}")
        });
        assert_eq!(seen.header("content-type"), Some("application/json"));
    }

    #[test]
    fn get_and_head_send_no_body() {
        for method in ["GET", "HEAD"] {
            let seen = sent_as(RequestDoc {
                method: method.into(),
                ..with_body("json", "{\"a\":1}")
            });
            assert_eq!(seen.method, method);
            assert_eq!(seen.body, "", "{method}");
            assert!(seen.headers("content-type").is_empty(), "{method}");
        }
    }

    #[test]
    fn every_method_is_sent_as_named() {
        for method in METHODS {
            let seen = sent_as(RequestDoc {
                method: method.into(),
                ..post()
            });
            assert_eq!(seen.method, method);
        }
    }

    /// Environments live on the organization's server, so a local send does
    /// not fill in `{{variables}}`: they go out as typed.
    #[test]
    fn variables_are_sent_as_written() {
        let seen = sent_as(RequestDoc {
            url: "/users/{{user_id}}".into(),
            params: vec![kv("q", "{{term}}", true)],
            headers: vec![kv("X-Trace", "{{trace_id}}", true)],
            auth: Auth {
                token: "{{secret_key}}".into(),
                ..auth("bearer")
            },
            ..with_body("json", "{\"name\":\"{{name}}\"}")
        });
        assert_eq!(seen.target, "/users/%7B%7Buser_id%7D%7D?q=%7B%7Bterm%7D%7D");
        assert_eq!(seen.header("x-trace"), Some("{{trace_id}}"));
        assert_eq!(seen.header("authorization"), Some("Bearer {{secret_key}}"));
        assert_eq!(seen.body, "{\"name\":\"{{name}}\"}");
    }

    /// A variable where the address is can't be sent as written: it would be
    /// looked up as a host. The send stops before the network, and says which.
    #[test]
    fn a_variable_in_the_address_is_an_error_that_names_it() {
        let error = |u: &str| {
            send(&RequestDoc {
                url: u.into(),
                params: vec![kv("limit", "20", true)],
                ..RequestDoc::new_local("t")
            })
            .unwrap_err()
            .to_string()
        };
        for (typed, variable) in [
            ("{{base_url}}/v1/users", "{{base_url}}"),
            ("  {{base_url}}  ", "{{base_url}}"),
            ("https://{{host}}/v1/users", "{{host}}"),
            ("{{scheme}}://api.fieldline.example/v1/users", "{{scheme}}"),
            ("https://api.{{region}}.fieldline.example/v1", "{{region}}"),
            ("https://api.fieldline.example:{{port}}/v1", "{{port}}"),
            ("https://me@{{host}}?a={{b}}", "{{host}}"),
            // Only the URL parser finds these in the host.
            ("//{{host}}/x", "{{host}}"),
            ("https:///{{host}}/x", "{{host}}"),
            ("https://{\t{host}}/x", "{{host}}"),
            // Half-written: named as far as it goes.
            ("https://{{host/v1", "{{host"),
            ("https://a{{b/c}}", "{{b"),
            // The parser decodes the host, so this is the same lookup.
            ("https://%7B%7Bhost%7D%7D/x", "{{host}}"),
        ] {
            assert_eq!(
                error(typed),
                format!(
                    "The URL's address still holds the variable {variable}. A request sent \
                     from this computer doesn't fill in variables: environments live on the \
                     organization's server. Write the address out in its place."
                ),
                "{typed}"
            );
        }
    }

    /// Only the scheme and the host are checked: a variable anywhere after
    /// them still goes out as typed.
    #[test]
    fn a_variable_after_the_address_stays_in_the_url() {
        let url = |u: &str| {
            send_url(&RequestDoc {
                url: u.into(),
                ..RequestDoc::new_local("t")
            })
            .unwrap()
            .to_string()
        };
        assert_eq!(
            url("api.fieldline.example/{{version}}/users?next={{host}}#{{top}}"),
            "https://api.fieldline.example/%7B%7Bversion%7D%7D/users?next={{host}}#{{top}}"
        );
        assert_eq!(
            url("http://{{user}}@localhost:3000/x"),
            "http://%7B%7Buser%7D%7D@localhost:3000/x"
        );
        // A backslash ends the address like a slash does (http and https).
        assert_eq!(
            url("https://api.fieldline.example\\{{x}}"),
            "https://api.fieldline.example/%7B%7Bx%7D%7D"
        );
        assert_eq!(
            variable_in_address("https://api.fieldline.example\\{{x}}"),
            None
        );
        // The text check names whole variables only; a half-written one in
        // the host is refused after parsing.
        assert_eq!(variable_in_address("https://a{{b/c}}"), None);
    }

    #[test]
    fn a_url_without_a_scheme_gets_https() {
        let url = |u: &str| {
            send_url(&RequestDoc {
                url: u.into(),
                ..RequestDoc::new_local("t")
            })
            .unwrap()
            .to_string()
        };
        assert_eq!(
            url("api.fieldline.example/v1"),
            "https://api.fieldline.example/v1"
        );
        assert_eq!(
            url("  http://localhost:3000/x  "),
            "http://localhost:3000/x"
        );
        for blank in ["", "   "] {
            let e = send(&RequestDoc {
                url: blank.into(),
                ..RequestDoc::new_local("t")
            })
            .unwrap_err();
            assert_eq!(e.to_string(), "Enter a URL to send the request to.");
        }
    }

    #[test]
    fn the_typed_query_is_kept_as_typed_with_rows_added_after_it() {
        // The cases #61 lists for "Encode URL" on: order kept, `%20` kept, a bare flag kept.
        assert_eq!(
            sent(
                "https://x.test/s?b=2&flag&q=a%20b&a=1",
                vec![kv("z", "a b&c", true)]
            ),
            "https://x.test/s?b=2&flag&q=a%20b&a=1&z=a+b%26c"
        );
    }

    #[test]
    fn the_response_is_read_with_its_status_headers_and_size() {
        let server = TestServer::start(|_| Reply::text(404, "nothing here"));
        let res = send(&RequestDoc {
            url: format!("{}/missing", server.url),
            ..RequestDoc::new_local("t")
        })
        .unwrap();
        assert_eq!((res.status, res.status_text.as_str()), (404, "Not Found"));
        assert_eq!(res.body, "nothing here");
        assert_eq!(res.size_bytes, 12);
        assert!(
            res.headers
                .iter()
                .any(|(k, v)| k == "content-type" && v == "text/plain")
        );
    }

    #[test]
    fn redirects_are_followed_unless_the_request_says_not_to() {
        let server = TestServer::start(|seen| match seen.target.as_str() {
            "/old" => Reply::redirect("/new"),
            _ => Reply::text(200, "arrived"),
        });
        let mut doc = RequestDoc {
            url: format!("{}/old", server.url),
            ..RequestDoc::new_local("t")
        };
        let res = send(&doc).unwrap();
        assert_eq!((res.status, res.body.as_str()), (200, "arrived"));
        assert_eq!(server.seen().target, "/old");
        assert_eq!(server.seen().target, "/new");

        doc.extra.insert(
            "settings".into(),
            serde_json::json!({ "followRedirects": false }),
        );
        let res = send(&doc).unwrap();
        assert_eq!(res.status, 302);
        assert!(
            res.headers
                .iter()
                .any(|(k, v)| k == "location" && v == "/new")
        );
        assert_eq!(server.seen().target, "/old");
        assert_eq!(server.pending(), 0);
    }

    #[test]
    fn a_target_that_is_not_listening_is_an_error_naming_the_url() {
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let e = send(&RequestDoc {
            url: format!("http://127.0.0.1:{port}/x"),
            ..RequestDoc::new_local("t")
        })
        .unwrap_err();
        assert_eq!(
            e.to_string(),
            format!("Couldn't reach http://127.0.0.1:{port}/x")
        );
    }

    // ----- behaviour that open issues define and main doesn't have yet -----

    fn query_key(url: &str, params: Vec<Kv>) -> String {
        send_url(&RequestDoc {
            url: url.into(),
            params,
            auth: Auth {
                key: "api_key".into(),
                value: "new".into(),
                location: "query".into(),
                ..auth("apikey")
            },
            ..RequestDoc::new_local("t")
        })
        .unwrap()
        .to_string()
    }

    #[test]
    fn a_query_api_key_is_added_when_the_key_is_not_there() {
        assert_eq!(
            query_key("https://x.test/items?a=1", vec![kv("b", "2", true)]),
            "https://x.test/items?a=1&b=2&api_key=new"
        );
    }

    #[test]
    fn a_query_api_key_replaces_the_same_key_in_the_url() {
        assert_eq!(
            query_key("https://x.test/items?api_key=old", vec![]),
            "https://x.test/items?api_key=new"
        );
        // Every other pair stays as typed, in the same order and encoding.
        assert_eq!(
            query_key("https://x.test/items?a=1&api_key=old&q=a%20b", vec![]),
            "https://x.test/items?a=1&api_key=new&q=a%20b"
        );
    }

    #[test]
    fn a_query_api_key_replaces_the_same_key_in_a_params_row() {
        assert_eq!(
            query_key(
                "https://x.test/items",
                vec![kv("a", "1", true), kv("api_key", "old", true)]
            ),
            "https://x.test/items?a=1&api_key=new"
        );
    }

    #[test]
    fn a_query_api_key_goes_out_once_however_often_the_key_was_typed() {
        // Like the server's `Set`: one pair, where the first one was.
        assert_eq!(
            query_key(
                "https://x.test/items?api_key=a&z=1&api%5Fkey=b",
                vec![kv("api_key", "c", true), kv("y", "2", true)]
            ),
            "https://x.test/items?api_key=new&z=1&y=2"
        );
        // A key that only starts the same is another parameter.
        assert_eq!(
            query_key("https://x.test/items?api_key_2=x&api_key", vec![]),
            "https://x.test/items?api_key_2=x&api_key=new"
        );
        // The key and value are encoded like any added pair.
        let url = send_url(&RequestDoc {
            url: "https://x.test/items?a=1#top".into(),
            auth: Auth {
                key: "k y".into(),
                value: "a&b".into(),
                location: "query".into(),
                ..auth("apikey")
            },
            ..RequestDoc::new_local("t")
        })
        .unwrap();
        assert_eq!(url.as_str(), "https://x.test/items?a=1&k+y=a%26b#top");
    }

    #[test]
    fn a_query_api_key_is_replaced_in_what_the_target_receives() {
        let seen = sent_as(RequestDoc {
            url: "/items?a=1&api_key=old".into(),
            params: vec![kv("api_key", "older", true), kv("b", "2", true)],
            auth: Auth {
                key: "api_key".into(),
                value: "new".into(),
                location: "query".into(),
                ..auth("apikey")
            },
            ..RequestDoc::new_local("t")
        });
        assert_eq!(seen.target, "/items?a=1&api_key=new&b=2");
    }

    #[test]
    fn copy_as_curl_has_the_query_api_key_once() {
        let with_key = |url: &str, location: &str| {
            curl(&RequestDoc {
                url: url.into(),
                auth: Auth {
                    key: "api_key".into(),
                    value: "new".into(),
                    location: location.into(),
                    ..auth("apikey")
                },
                ..RequestDoc::new_local("t")
            })
        };
        assert_eq!(
            with_key("{{base_url}}/items?a=1&api_key=old&q=a%20b#top", "query"),
            "curl -X GET '{{base_url}}/items?a=1&api_key=new&q=a%20b#top'"
        );
        assert_eq!(
            with_key("https://x.test/items", "query"),
            "curl -X GET 'https://x.test/items?api_key=new'"
        );
        // In a header, the URL is shown as typed and the key is a header.
        assert_eq!(
            with_key("https://x.test/items?api_key=old", "header"),
            "curl -X GET 'https://x.test/items?api_key=old' \\\n  -H 'api_key: new'"
        );
    }

    /// Issue #115: the copied command is for reading, so a `{{name}}` in the
    /// query API key or in a Params row is not percent-encoded. The rest is.
    #[test]
    fn copy_as_curl_keeps_variables_readable_in_the_query() {
        let copied = |url: &str, params: Vec<Kv>, auth: Auth| {
            let c = curl(&RequestDoc {
                url: url.into(),
                params,
                auth,
                ..RequestDoc::new_local("t")
            });
            c.strip_prefix("curl -X GET '")
                .and_then(|c| c.strip_suffix('\''))
                .unwrap_or_else(|| panic!("{c}"))
                .to_string()
        };
        let key = |k: &str, v: &str| Auth {
            key: k.into(),
            value: v.into(),
            location: "query".into(),
            ..auth("apikey")
        };
        let none = || auth("none");
        let on = |k: &str, v: &str| kv(k, v, true);
        const U: &str = "https://api.example.com/items";

        // The query API key: the whole value, inside a longer value with
        // characters that need encoding, and in the key.
        assert_eq!(
            copied(U, vec![], key("api_key", "{{token}}")),
            format!("{U}?api_key={{{{token}}}}")
        );
        assert_eq!(
            copied(U, vec![], key("api_key", "a b&{{token}}=c#d")),
            format!("{U}?api_key=a+b%26{{{{token}}}}%3Dc%23d")
        );
        assert_eq!(
            copied(U, vec![], key("{{key name}}&{{key_name}}", "v")),
            format!("{U}?%7B%7Bkey+name%7D%7D%26{{{{key_name}}}}=v")
        );
        // It still takes the place of a parameter with the same key, once.
        assert_eq!(
            copied(
                &format!("{U}?a=1&api_key=old&api_key=older&q=a%20b#top"),
                vec![],
                key("api_key", "{{token}}")
            ),
            format!("{U}?a=1&api_key={{{{token}}}}&q=a%20b#top")
        );
        assert_eq!(
            copied(
                &format!("{U}?{{{{k}}}}=old&b=2"),
                vec![],
                key("{{k}}", "{{v}}")
            ),
            format!("{U}?{{{{k}}}}={{{{v}}}}&b=2")
        );

        // A Params row: the whole value, inside a longer value, in the key.
        assert_eq!(
            copied(U, vec![on("token", "{{token}}")], none()),
            format!("{U}?token={{{{token}}}}")
        );
        assert_eq!(
            copied(
                U,
                vec![on("q", "a b/{{ term }}&c"), on("{{name}} x", "1")],
                none()
            ),
            format!("{U}?q=a+b%2F{{{{ term }}}}%26c&{{{{name}}}}+x=1")
        );

        // Only what the server would fill in counts as a variable.
        for (written, shown) in [
            ("{{}}", "%7B%7B%7D%7D"),
            ("{{a b}}", "%7B%7Ba+b%7D%7D"),
            ("{{a", "%7B%7Ba"),
            ("{a}", "%7Ba%7D"),
            ("{{{a}}}", "%7B{{a}}%7D"),
            ("{{a}}{{$b.c-d}}", "{{a}}{{$b.c-d}}"),
            ("{{é}}", "%7B%7B%C3%A9%7D%7D"),
        ] {
            assert_eq!(query_escape_keeping_variables(written), shown, "{written}");
        }
    }

    /// Issue #115 changes the copied text only: what is sent still has the
    /// variable percent-encoded, like every other added key and value.
    #[test]
    fn a_variable_in_an_added_pair_is_still_sent_percent_encoded() {
        let seen = sent_as(RequestDoc {
            url: "/items".into(),
            params: vec![kv("q", "{{term}}", true)],
            auth: Auth {
                key: "api_key".into(),
                value: "{{token}}".into(),
                location: "query".into(),
                ..auth("apikey")
            },
            ..RequestDoc::new_local("t")
        });
        assert_eq!(
            seen.target,
            "/items?q=%7B%7Bterm%7D%7D&api_key=%7B%7Btoken%7D%7D"
        );
    }

    fn encode_off(url: &str, params: Vec<Kv>) -> RequestDoc {
        let mut doc = RequestDoc {
            url: url.into(),
            params,
            ..RequestDoc::new_local("t")
        };
        doc.extra
            .insert("settings".into(), serde_json::json!({ "encodeURL": false }));
        doc
    }

    #[test]
    fn with_encode_url_off_a_params_row_is_sent_as_written() {
        let server = TestServer::echo();
        send(&encode_off(
            &format!("{}/search", server.url),
            vec![kv("q", "a%20b", true)],
        ))
        .unwrap();
        assert_eq!(server.seen().target, "/search?q=a%20b");
    }

    #[test]
    fn with_encode_url_off_a_url_with_a_raw_space_is_an_error() {
        let server = TestServer::echo();
        let result = send(&encode_off(&format!("{}/a b?q=c d", server.url), vec![]));
        assert!(result.is_err());
        assert_eq!(server.pending(), 0, "nothing malformed is sent");
    }

    #[test]
    fn copy_as_curl_shows_the_url_that_is_sent() {
        let doc = RequestDoc {
            url: "https://x.test/users?a=1".into(),
            params: vec![kv("limit", "20", true), kv("off", "x", false)],
            ..RequestDoc::new_local("t")
        };
        assert_eq!(
            curl(&doc),
            format!("curl -X GET '{}'", send_url(&doc).unwrap())
        );
    }

    /// Issue #112: the URL the code snippets show is the URL that is sent,
    /// with the setting on and off, fragment aside (a fragment is never sent).
    #[test]
    fn the_url_shown_in_code_is_the_url_that_is_sent() {
        for encode in [true, false] {
            for (url, params, auth) in [
                // A row with a space and one with `%20`.
                (
                    "https://x.test/items",
                    vec![kv("q", "a b", true), kv("r", "c%20d", true)],
                    auth("none"),
                ),
                // The key typed, in a row, absent, and with a fragment.
                (
                    "https://x.test/items?api_key=old&a=1",
                    vec![],
                    query_auth("api_key", "new"),
                ),
                (
                    "https://x.test/items",
                    vec![kv("api_key", "old", true), kv("r", "c%20d", true)],
                    query_auth("api_key", "new"),
                ),
                (
                    "https://x.test/items?a=1",
                    vec![kv("r", "c%20d", true)],
                    query_auth("api_key", "n%20w"),
                ),
                (
                    "https://x.test/items?api_key=old#top",
                    vec![kv("r", "c%20d", true)],
                    query_auth("api_key", "new"),
                ),
            ] {
                let mut doc = RequestDoc {
                    url: url.into(),
                    params,
                    auth,
                    ..RequestDoc::new_local("t")
                };
                doc.extra.insert(
                    "settings".into(),
                    serde_json::json!({ "encodeURL": encode }),
                );
                let Ok(mut sent) = send_url(&doc) else {
                    // Off, and a raw space: nothing is sent; shown as written.
                    assert!(!encode && url_as_shown(&doc).contains(' '), "{url}");
                    continue;
                };
                let fragment = sent.fragment().map(|f| format!("#{f}")).unwrap_or_default();
                sent.set_fragment(None);
                assert_eq!(
                    url_as_shown(&doc),
                    format!("{sent}{fragment}"),
                    "{url} {encode}"
                );
            }
        }
    }

    fn query_auth(key: &str, value: &str) -> Auth {
        Auth {
            key: key.into(),
            value: value.into(),
            location: "query".into(),
            ..auth("apikey")
        }
    }

    /// The server's cases for "Encode URL" on (`TestQueryIsSentAsTyped` in
    /// `server/api/internal/runner/runner_test.go`, issue #61), sent from here:
    /// the target must receive the same query. The server's cases with
    /// `{{variables}}` and a JWT are left out: a local send has neither.
    #[test]
    fn with_encode_url_on_the_target_receives_the_same_query_as_from_the_server() {
        let on = |k: &str, v: &str| kv(k, v, true);
        let none = || auth("none");
        let cases: Vec<(&str, &str, Vec<Kv>, Auth, &str)> = vec![
            (
                "invalid percent-encoding",
                "?a=%zz&b=1",
                vec![],
                none(),
                "a=%zz&b=1",
            ),
            ("semicolon", "?a=1;b=2&c=3", vec![], none(), "a=1;b=2&c=3"),
            ("order", "?b=2&a=1", vec![], none(), "b=2&a=1"),
            ("encoding", "?q=a%20b", vec![], none(), "q=a%20b"),
            ("no value", "?flag", vec![], none(), "flag"),
            (
                "plus, slash and colon",
                "?q=a+b&next=/x:y&e=%2f",
                vec![],
                none(),
                "q=a+b&next=/x:y&e=%2f",
            ),
            ("empty pairs", "?a=1&&b=2&", vec![], none(), "a=1&&b=2&"),
            (
                "a space and non-ASCII can't be sent as they are",
                "?q=a b&c=é",
                vec![],
                none(),
                "q=a%20b&c=%C3%A9",
            ),
            (
                // The server sends these four as typed; from here they are encoded.
                "a quote, angle brackets and an apostrophe are encoded",
                "?q=\"<>'",
                vec![],
                none(),
                "q=%22%3C%3E%27",
            ),
            (
                "rows follow, encoded, in row order",
                "?b=2&a=%zz",
                vec![on("z", "x y"), on("c", "1&2")],
                none(),
                "b=2&a=%zz&z=x+y&c=1%262",
            ),
            (
                "row the URL carries is sent once",
                "?b=2&flag&a=1",
                vec![on("a", "1"), on("flag", ""), on("b", "3")],
                none(),
                "b=2&flag&a=1&b=3",
            ),
            (
                "row after a trailing &",
                "?a=1&",
                vec![on("b", "2")],
                none(),
                "a=1&b=2",
            ),
            (
                "API key is added last",
                "?b=2&a=%zz&flag",
                vec![],
                query_auth("api_key", "s 1"),
                "b=2&a=%zz&flag&api_key=s+1",
            ),
            (
                "API key replaces its key in place",
                "?b=2&api_key=old&a=%zz&api_key=older",
                vec![],
                query_auth("api_key", "new"),
                "b=2&api_key=new&a=%zz",
            ),
            (
                "API key after rows",
                "?b=2;c&a=1",
                vec![on("z", "9")],
                query_auth("limit", "20"),
                "b=2;c&a=1&z=9&limit=20",
            ),
            (
                "API key replaces a row",
                "?b=2",
                vec![on("api_key", "old")],
                query_auth("api_key", "new"),
                "b=2&api_key=new",
            ),
        ];
        for with_setting in [false, true] {
            for (name, query, params, auth, want) in cases.clone() {
                let mut doc = RequestDoc {
                    url: format!("/v1/users{query}"),
                    params,
                    auth,
                    ..RequestDoc::new_local("t")
                };
                if with_setting {
                    doc.extra
                        .insert("settings".into(), serde_json::json!({ "encodeURL": true }));
                }
                // Copy as cURL shows the same query.
                assert_eq!(
                    curl(&doc),
                    format!("curl -X GET '/v1/users?{want}'"),
                    "{name}"
                );
                assert_eq!(sent_as(doc).target, format!("/v1/users?{want}"), "{name}");
            }
        }
    }

    /// Added pairs are encoded like the server does it (Go's `url.QueryEscape`).
    #[test]
    fn added_pairs_are_encoded_like_the_server_does() {
        assert_eq!(query_escape("Az09-_.~"), "Az09-_.~");
        assert_eq!(query_escape("a b+c*d"), "a+b%2Bc%2Ad");
        assert_eq!(query_escape("é/?&={}"), "%C3%A9%2F%3F%26%3D%7B%7D");
        let seen = sent_as(RequestDoc {
            url: "/s".into(),
            params: vec![kv("a~b", "c*d", true)],
            ..RequestDoc::new_local("t")
        });
        assert_eq!(seen.target, "/s?a~b=c%2Ad");
    }

    /// Issue #62's cases for "Encode URL" off: nothing is encoded, decoded,
    /// sorted or dropped.
    #[test]
    fn with_encode_url_off_the_query_is_sent_as_written() {
        let on = |k: &str, v: &str| kv(k, v, true);
        let none = || auth("none");
        let cases: Vec<(&str, &str, Vec<Kv>, Auth, &str)> = vec![
            (
                "encoded values kept",
                "?q=a%20b&x=1%262",
                vec![],
                none(),
                "q=a%20b&x=1%262",
            ),
            (
                "order, invalid encoding, semicolon, flag, empty pairs",
                "?b=2&a=%zz&c=1;d&flag&&e=+",
                vec![],
                none(),
                "b=2&a=%zz&c=1;d&flag&&e=+",
            ),
            (
                "rows follow as written, in row order",
                "?b=2",
                vec![on("q", "a%20b"), on("c", "1+2"), on("d", "x&y=z")],
                none(),
                "b=2&q=a%20b&c=1+2&d=x&y=z",
            ),
            (
                "a row the URL carries, as written, is sent once",
                "?q=a%20b&flag&a=1",
                vec![on("q", "a%20b"), on("flag", ""), on("a", "2")],
                none(),
                "q=a%20b&flag&a=1&a=2",
            ),
            (
                "rows are compared as written, not decoded",
                "?q=a%20b",
                vec![on("q", "a+b")],
                none(),
                "q=a%20b&q=a+b",
            ),
            (
                "disabled and keyless rows are left out",
                "",
                vec![kv("off", "x", false), on("", "y"), on("a", "1")],
                none(),
                "a=1",
            ),
            (
                "API key is added last, as written",
                "?q=a%20b",
                vec![on("z", "%2F")],
                query_auth("api_key", "s%201"),
                "q=a%20b&z=%2F&api_key=s%201",
            ),
            (
                "API key replaces its key in place, the rest untouched",
                "?q=a%20b&api_key=old&x=1%262&api_key=older",
                vec![on("api_key", "row")],
                query_auth("api_key", "new"),
                "q=a%20b&api_key=new&x=1%262",
            ),
        ];
        for (name, query, params, auth, want) in cases {
            let mut doc = encode_off(&format!("/v1/users{query}"), params);
            doc.auth = auth;
            assert_eq!(
                curl(&doc),
                format!("curl -X GET '/v1/users?{want}'"),
                "{name}"
            );
            assert_eq!(sent_as(doc).target, format!("/v1/users?{want}"), "{name}");
        }
    }

    #[test]
    fn with_encode_url_off_what_cannot_be_sent_as_written_is_an_error() {
        let server = TestServer::echo();
        let url = |rest: &str| format!("{}{rest}", server.url);
        let on = |k: &str, v: &str| kv(k, v, true);
        let cases: Vec<(RequestDoc, &str)> = vec![
            (encode_off(&url("/s?q=a b"), vec![]), "a space"),
            (encode_off(&url("/a b"), vec![]), "a space"),
            (encode_off(&url("/s"), vec![on("q", "a b")]), "a space"),
            (encode_off(&url("/s"), vec![on("q", "caf\u{e9}")]), "é"),
            (encode_off(&url("/s?q=a\tb"), vec![]), "control character"),
            (encode_off(&url("/s"), vec![on("q", "a#b")]), "#"),
            (
                encode_off(&url("/s?q=\"a\""), vec![]),
                "the character \" in it",
            ),
            (encode_off(&url("/s?q=\"a\""), vec![]), "(%22)"),
            (
                RequestDoc {
                    auth: query_auth("api key", "x"),
                    ..encode_off(&url("/s"), vec![])
                },
                "a space",
            ),
        ];
        for (doc, what) in cases {
            let e = send(&doc).unwrap_err().to_string();
            assert!(e.contains("\"Encode URL automatically\" is off"), "{e}");
            assert!(e.contains(what), "{what}: {e}");
            assert!(e.contains("turn the setting on"), "{e}");
        }
        assert_eq!(server.pending(), 0, "nothing malformed is sent");
        // The same request goes out once the setting is back on.
        let mut doc = encode_off(&url("/s?q=a b"), vec![on("r", "c d")]);
        doc.extra
            .insert("settings".into(), serde_json::json!({ "encodeURL": true }));
        send(&doc).unwrap();
        assert_eq!(server.seen().target, "/s?q=a%20b&r=c+d");
    }

    #[test]
    fn with_encode_url_off_a_path_the_parser_would_change_is_an_error() {
        let server = TestServer::echo();
        for path in ["/a{b}", "/a\\b", "/a/../b", "/a/./b", "/a^b"] {
            let e = send(&encode_off(&format!("{}{path}", server.url), vec![]))
                .unwrap_err()
                .to_string();
            assert!(e.contains("path is sent as written"), "{path}: {e}");
            assert!(e.contains(path), "{path}: {e}");
        }
        assert_eq!(server.pending(), 0, "nothing changed is sent");
        send(&encode_off(&format!("{}/a%7Bb%7D|", server.url), vec![])).unwrap();
        assert_eq!(server.seen().target, "/a%7Bb%7D|");
    }

    #[test]
    fn with_encode_url_off_a_non_ascii_host_is_sent_as_punycode() {
        let url = send_url(&encode_off("https://b\u{fc}cher.example/s?q=1", vec![])).unwrap();
        assert_eq!(url.host_str(), Some("xn--bcher-kva.example"));
        assert_eq!(url.path(), "/s");
    }

    #[test]
    fn a_row_is_carried_by_the_url_when_the_server_reads_it_the_same() {
        let url = "https://x.test/?a=%zz%20b&c=d%20e&f=g+h";
        let rows = [
            kv("a", "%zz b", true),
            kv("a", "%zz%20b", true),
            kv("c", "d e", true),
            kv("f", "g h", true),
        ];
        let added: Vec<&str> = params_to_add(url, &rows)
            .iter()
            .map(|p| p.value.as_str())
            .collect();
        assert_eq!(added, ["%zz b"]);
    }

    #[test]
    fn the_query_api_key_replaces_a_key_with_invalid_encoding_only_as_written() {
        let doc = |url: &str| RequestDoc {
            url: url.into(),
            auth: query_auth("k%zz", "v"),
            ..RequestDoc::new_local("t")
        };
        // `k%zz` isn't valid percent-encoding, so it is compared as written.
        assert_eq!(
            send_query(&doc("https://x.test/?k%zz=1"), "https://x.test/?k%zz=1"),
            "k%25zz=v"
        );
        assert_eq!(
            send_query(&doc("https://x.test/?k%25zz=1"), "https://x.test/?k%25zz=1"),
            "k%25zz=v"
        );
    }

    // ----- Copy as cURL -----

    #[test]
    fn copy_as_curl_escapes_single_quotes() {
        let c = curl(&RequestDoc {
            url: "https://x.test/it's".into(),
            headers: vec![
                kv("X-Note", "don't", true),
                kv("X-Evil", "'; echo hi; '", true),
            ],
            ..with_body("json", r#"{"name": "it's"}"#)
        });
        assert_eq!(
            c,
            r#"curl -X POST 'https://x.test/it'\''s' \
  -H 'X-Note: don'\''t' \
  -H 'X-Evil: '\''; echo hi; '\''' \
  -H 'Content-Type: application/json' \
  --data-raw '{"name": "it'\''s"}'"#
        );
        let m = curl(&RequestDoc {
            method: "GET; rm x".into(),
            url: "https://x.test".into(),
            ..Default::default()
        });
        assert_eq!(m, "curl -X 'GET; RM X' 'https://x.test'");
    }

    #[test]
    fn copy_as_curl_keeps_whitespace_in_the_body() {
        let body = "{\"name\": \"Ada  Love\tlace\nX\"}";
        let c = curl(&RequestDoc {
            url: "https://x.test".into(),
            ..with_body("json", body)
        });
        assert!(c.ends_with(&format!("  --data-raw '{body}'")), "{c}");
    }

    #[test]
    fn copy_as_curl_has_enabled_headers_and_the_body_as_typed() {
        let c = curl(&RequestDoc {
            url: "{{base_url}}/v2/charges".into(),
            headers: vec![
                kv("Accept", "application/json", true),
                kv("X-Off", "1", false),
                kv("", "keyless", true),
            ],
            ..with_body("json", "{\n  \"amount\": 4200\n}")
        });
        assert_eq!(
            c,
            "curl -X POST '{{base_url}}/v2/charges' \\\n  -H 'Accept: application/json' \\\n  -H 'Content-Type: application/json' \\\n  --data-raw '{\n  \"amount\": 4200\n}'"
        );
        // Body mode "none": no -d, whatever is left in the editor.
        assert_eq!(
            curl(&RequestDoc {
                url: "https://x.test".into(),
                ..with_body("none", "left over")
            }),
            "curl -X POST 'https://x.test'"
        );
    }

    fn curl_with(auth: Auth) -> String {
        curl(&RequestDoc {
            url: "https://api.example.com/items".into(),
            headers: vec![kv("Accept", "application/json", true)],
            auth,
            ..RequestDoc::new_local("t")
        })
    }

    const CURL_NO_AUTH: &str =
        "curl -X GET 'https://api.example.com/items' \\\n  -H 'Accept: application/json'";

    #[test]
    fn copy_as_curl_has_the_bearer_token_as_written() {
        assert_eq!(
            curl_with(Auth {
                token: "{{token}}".into(),
                ..auth("bearer")
            }),
            format!("{CURL_NO_AUTH} \\\n  -H 'Authorization: Bearer {{{{token}}}}'")
        );
    }

    #[test]
    fn copy_as_curl_names_the_basic_user_and_never_the_password() {
        let c = curl_with(Auth {
            username: "ada".into(),
            password: "s3cret".into(),
            ..auth("basic")
        });
        assert_eq!(
            c,
            format!("{CURL_NO_AUTH} \\\n  -H 'Authorization: Basic <base64 of ada:…>'")
        );
        assert!(!c.contains("s3cret"));
        // Without a password nothing stands in for one.
        assert_eq!(
            curl_with(Auth {
                username: "ada".into(),
                ..auth("basic")
            }),
            format!("{CURL_NO_AUTH} \\\n  -H 'Authorization: Basic <base64 of ada:>'")
        );
    }

    #[test]
    fn copy_as_curl_has_the_header_api_key() {
        let key = |location: &str| Auth {
            key: "X-Api-Key".into(),
            value: "abc".into(),
            location: location.into(),
            ..auth("apikey")
        };
        let want = format!("{CURL_NO_AUTH} \\\n  -H 'X-Api-Key: abc'");
        assert_eq!(curl_with(key("header")), want);
        // "header" is the default place.
        assert_eq!(curl_with(key("")), want);
        // A query API key is in the URL, not in a header.
        assert!(!curl_with(key("query")).contains("-H 'X-Api-Key"));
        // No key name: nothing to send.
        assert_eq!(
            curl_with(Auth {
                value: "abc".into(),
                ..auth("apikey")
            }),
            CURL_NO_AUTH
        );
    }

    #[test]
    fn copy_as_curl_adds_nothing_for_no_auth_or_inherited_auth() {
        for kind in ["none", "inherit", ""] {
            // Whatever is left in the fields of another auth type.
            let left_over = Auth {
                token: "t".into(),
                username: "u".into(),
                password: "p".into(),
                key: "K".into(),
                value: "v".into(),
                ..auth(kind)
            };
            assert_eq!(curl_with(left_over), CURL_NO_AUTH, "auth type {kind:?}");
        }
    }

    #[test]
    fn copy_as_curl_quotes_a_single_quote_in_the_auth() {
        assert_eq!(
            curl_with(Auth {
                token: "it's".into(),
                ..auth("bearer")
            }),
            format!("{CURL_NO_AUTH} \\\n  -H 'Authorization: Bearer it'\\''s'")
        );
        assert_eq!(
            curl_with(Auth {
                key: "X-Key".into(),
                value: "a' b".into(),
                ..auth("apikey")
            }),
            format!("{CURL_NO_AUTH} \\\n  -H 'X-Key: a'\\'' b'")
        );
    }

    // ----- the requests kept on this computer -----

    #[test]
    fn a_new_request_is_a_get_with_no_body_no_auth_and_its_own_id() {
        let a = RequestDoc::new_local("Untitled request");
        let b = RequestDoc::new_local("Untitled request");
        assert_eq!(
            (
                a.method.as_str(),
                a.body_mode.as_str(),
                a.auth.kind.as_str()
            ),
            ("GET", "none", "none")
        );
        assert!(a.id.starts_with("local-") && a.id.len() == 22, "{}", a.id);
        assert_ne!(a.id, b.id);
    }

    #[test]
    fn with_nothing_saved_the_store_starts_with_the_example() {
        let store = LocalStore::load();
        assert_eq!(store.requests.len(), 1);
        assert_eq!(store.requests[0].name, "Example request");
        // Loading doesn't write.
        assert!(!dir().unwrap().join("requests-v2.json").exists());
    }

    #[test]
    fn saved_requests_load_back_the_same() {
        let mut store = LocalStore { requests: vec![] };
        let mut doc = RequestDoc {
            params: vec![kv("limit", "20", true), kv("off", "x", false)],
            headers: vec![kv("X-A", "1", true)],
            auth: Auth {
                key: "api_key".into(),
                value: "abc".into(),
                location: "query".into(),
                ..auth("apikey")
            },
            ..with_body("json", "{\"a\":1}")
        };
        doc.extra
            .insert("settings".into(), serde_json::json!({ "timeoutMs": 500 }));
        store.put(doc.clone());
        store.put(RequestDoc::new_local("Second"));
        assert_eq!(LocalStore::load().requests[0], doc);
        assert_eq!(LocalStore::load().requests.len(), 2);

        // Same id: replaced in place, not added.
        doc.name = "Renamed".into();
        store.put(doc.clone());
        let back = LocalStore::load();
        assert_eq!(back.requests.len(), 2);
        assert_eq!(back.requests[0].name, "Renamed");

        store.remove(&doc.id);
        let back = LocalStore::load();
        assert_eq!(back.requests.len(), 1);
        assert_eq!(back.requests[0].name, "Second");
    }

    #[test]
    fn requests_from_the_first_file_format_are_carried_over() {
        let dir = dir().unwrap();
        fs::write(
            dir.join("requests.json"),
            r##"{"requests":[
                {"name":"Old one","method":"POST","url":"https://x.test",
                 "headers":"Accept: application/json\n# a comment: skipped\nnot a header\nX-Url: http://a.test:80\n",
                 "body":"hi"},
                {"name":"No body","method":"GET","url":"https://y.test"}]}"##,
        )
        .unwrap();
        let store = LocalStore::load();
        assert_eq!(store.requests.len(), 2);
        let old = &store.requests[0];
        assert_eq!(
            (old.name.as_str(), old.method.as_str()),
            ("Old one", "POST")
        );
        assert_eq!(
            old.headers,
            [
                kv("Accept", "application/json", true),
                kv("X-Url", "http://a.test:80", true)
            ]
        );
        assert_eq!((old.body_mode.as_str(), old.body.as_str()), ("raw", "hi"));
        assert_eq!(store.requests[1].body_mode, "none");
        // Written in the new format, so the next start reads that.
        assert!(dir.join("requests-v2.json").is_file());
        assert_eq!(LocalStore::load().requests[0].id, old.id);
    }

    #[test]
    fn a_corrupt_requests_file_gives_the_example_without_panicking() {
        let dir = dir().unwrap();
        for bad in [
            &b"{\"requests\": [{\"id\""[..],
            b"",
            b"null",
            &[0xff, 0x00][..],
        ] {
            fs::write(dir.join("requests-v2.json"), bad).unwrap();
            fs::write(dir.join("requests.json"), bad).unwrap();
            let store = LocalStore::load();
            assert_eq!(store.requests.len(), 1, "{bad:?}");
            assert_eq!(store.requests[0].name, "Example request");
        }
    }

    #[test]
    fn inherit_says_collection_for_a_request_in_one_as_on_the_web() {
        let mut d = RequestDoc::new_local("r");
        assert_eq!(d.inherit_label(), AUTH_TYPES[0].1);
        d.extra.insert("collectionId".into(), "".into());
        assert_eq!(
            d.inherit_label(),
            AUTH_TYPES[0].1,
            "an empty id is no collection"
        );
        d.extra.insert("apiId".into(), "a1".into());
        assert_eq!(d.inherit_label(), "Inherit from collection");
    }
}
