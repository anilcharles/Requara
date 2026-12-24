//! What a provider may see. Every text that goes to a provider passes [Masker] first: the
//! workspace's stored secrets, wherever they appear and in the forms they are sent in, and values
//! that look like credentials even when nobody stored them as secrets (an Authorization header, a
//! password field, a token in a URL). `{{variables}}` stay readable: they name a secret, they
//! don't hold it.

use std::sync::LazyLock;

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use regex::{Captures, Regex};
use serde_json::{Map, Value};

/// What a hidden value reads as, the same text as everywhere else in Requara.
pub const MASK: &str = "••••••••";

fn re(p: &str) -> Regex {
    Regex::new(p).expect("a valid pattern")
}

static VARIABLE: LazyLock<Regex> = LazyLock::new(|| re(r"\{\{[^{}]*\}\}"));
static SCHEME: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)^\s*(bearer|basic|digest|token|apikey|negotiate|aws4-hmac-sha256)\s+")
});
static SCHEME_VALUE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)\b(bearer|basic)(\s+)([A-Za-z0-9._~+/=-]{8,})"));
static KNOWN: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(-----END [A-Z ]*PRIVATE KEY-----|\z)",
        r"|\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{4,}(\.[A-Za-z0-9_-]*)?",
        r"|\bsk-[A-Za-z0-9_-]{16,}",
        r"|\b[srp]k_(live|test)_[A-Za-z0-9]{16,}",
        r"|\b(rk|sa|sd)_[A-Za-z0-9_-]{16,}",
        r"|\bgh[pousr]_[A-Za-z0-9]{20,}|\bgithub_pat_\w{20,}|\bglpat-[\w-]{16,}",
        r"|\bxox[abeprs]-[\w-]{10,}|\b(AKIA|ASIA)[A-Z0-9]{16}\b|\bAIza[\w-]{30,}",
    ))
});
static USERINFO: LazyLock<Regex> = LazyLock::new(|| re(r"(://[^/\s:@]*:)([^/\s@]+)(@)"));
/// name=value in a query or a form body.
static PAIR: LazyLock<Regex> = LazyLock::new(|| re(r"(^|[?&;])([^=&?#;\s]+)=([^&#;\s\x22']+)"));
/// name: "value" and name = "value", in scripts and in JSON that doesn't parse.
static QUOTED: LazyLock<Regex> = LazyLock::new(|| {
    re(r#"([\w.-]+)(["']?\]?\s*[:=,]\s*)("((?:[^"\\]|\\.)*)"|'((?:[^'\\]|\\.)*)')"#)
});
/// A header line: X-Api-Key: value.
static LINE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?im)^([ \t]*)(authorization|cookie|\w+(?:[-_]\w+)+)(:[ \t]*)(\S[^\r\n]*)$")
});

/// Whether a field, header or variable of this name holds a credential.
pub fn sensitive(name: &str) -> bool {
    let n: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    if n.ends_with("url")
        || n.ends_with("uri")
        || n.ends_with("tokens")
        || n.ends_with("type")
        || n.ends_with("expiresat")
        || n.ends_with("expiresin")
    {
        return false;
    }
    [
        "authorization",
        "cookie",
        "token",
        "secret",
        "password",
        "passwd",
        "passphrase",
        "apikey",
        "accesskey",
        "privatekey",
        "clientkey",
        "signingkey",
        "credential",
        "sessionid",
        "jwt",
    ]
    .iter()
    .any(|w| n.contains(w))
        || matches!(
            n.as_str(),
            "pwd" | "pass" | "pin" | "otp" | "auth" | "signature" | "sig"
        )
}

/// A credential with the parts that aren't secret left readable: `{{variables}}` and the scheme.
fn credential(s: &str) -> String {
    if s.trim().is_empty() || s == MASK {
        return s.to_string();
    }
    let scheme = SCHEME.find(s).map_or("", |m| m.as_str());
    let rest = VARIABLE.replace_all(&s[scheme.len()..], "");
    if rest.chars().all(|c| c.is_whitespace() || c == ':') {
        return s.to_string();
    }
    format!("{scheme}{MASK}")
}

/// An encoded or random-looking value, not a word: "Basic authentication" is prose.
fn looks_random(s: &str) -> bool {
    s.len() >= 20
        || s.bytes().any(|b| b.is_ascii_digit())
        || s.ends_with('=')
        || (s.bytes().skip(1).any(|b| b.is_ascii_uppercase())
            && s.bytes().any(|b| b.is_ascii_lowercase()))
}

/// Hides secrets in texts and JSON values.
#[derive(Default, Clone)]
pub struct Masker {
    /// The secrets and the forms they travel in, longest first.
    list: Vec<String>,
    /// Secrets under 4 bytes: only hidden where they stand alone, or half of any text would go.
    short: Vec<String>,
}

impl Masker {
    pub fn new(secrets: &[String]) -> Masker {
        let mut m = Masker::default();
        for s in secrets.iter().filter(|s| !s.trim().is_empty()) {
            if s.len() < 4 {
                m.short.push(s.clone());
                continue;
            }
            let json = Value::String(s.clone()).to_string();
            let forms = [
                s.clone(),
                s.trim().to_string(),
                utf8_percent_encode(s, NON_ALPHANUMERIC).to_string(),
                url::form_urlencoded::byte_serialize(s.as_bytes()).collect(),
                json[1..json.len() - 1].to_string(),
                STANDARD.encode(s),
                URL_SAFE_NO_PAD.encode(s),
            ];
            for f in forms {
                if f.len() >= 4 && !m.list.contains(&f) {
                    m.list.push(f);
                }
            }
        }
        m.list.sort_by_key(|s| std::cmp::Reverse(s.len()));
        m
    }

    /// The stored secrets only.
    fn stored(&self, s: &str) -> String {
        let mut s = s.to_string();
        for x in &self.list {
            if s.contains(x.as_str()) {
                s = s.replace(x.as_str(), MASK);
            }
        }
        for x in &self.short {
            if !s.contains(x.as_str()) {
                continue;
            }
            let mut out = String::new();
            let mut last = 0;
            for (i, _) in s.match_indices(x.as_str()) {
                let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
                if edge(s[..i].chars().next_back()) && edge(s[i + x.len()..].chars().next()) {
                    out.push_str(&s[last..i]);
                    out.push_str(MASK);
                    last = i + x.len();
                }
            }
            out.push_str(&s[last..]);
            s = out;
        }
        s
    }

    /// A text with every secret and everything that looks like a credential hidden.
    pub fn text(&self, s: &str) -> String {
        let s = self.stored(s);
        let s = KNOWN.replace_all(&s, MASK);
        let s = SCHEME_VALUE.replace_all(&s, |c: &Captures| {
            if looks_random(&c[3]) {
                format!("{}{}{MASK}", &c[1], &c[2])
            } else {
                c[0].to_string()
            }
        });
        let s = USERINFO.replace_all(&s, |c: &Captures| {
            format!("{}{}{}", &c[1], credential(&c[2]), &c[3])
        });
        let s = PAIR.replace_all(&s, |c: &Captures| {
            if sensitive(&c[2]) {
                format!("{}{}={}", &c[1], &c[2], credential(&c[3]))
            } else {
                c[0].to_string()
            }
        });
        let s = QUOTED.replace_all(&s, |c: &Captures| {
            let quoted = &c[3];
            if sensitive(&c[1]) {
                let q = &quoted[..1];
                format!(
                    "{}{}{q}{}{q}",
                    &c[1],
                    &c[2],
                    credential(&quoted[1..quoted.len() - 1])
                )
            } else {
                c[0].to_string()
            }
        });
        LINE.replace_all(&s, |c: &Captures| {
            if sensitive(&c[2]) {
                format!("{}{}{}{}", &c[1], &c[2], &c[3], credential(&c[4]))
            } else {
                c[0].to_string()
            }
        })
        .into_owned()
    }

    /// The same for a JSON value, which also knows each value's field name.
    pub fn value(&self, v: &Value) -> Value {
        self.walk(v, "")
    }

    fn walk(&self, v: &Value, key: &str) -> Value {
        match v {
            Value::String(s) if sensitive(key) => Value::String(self.stored(&credential(s))),
            Value::Number(_) if sensitive(key) => Value::String(MASK.into()),
            Value::String(s) if self.is_id(key, s) => v.clone(),
            Value::String(s) => Value::String(self.body(s)),
            Value::Array(items) => Value::Array(items.iter().map(|x| self.walk(x, key)).collect()),
            Value::Object(m) => {
                // A {key, value} row (a header, a parameter, a variable) is named by its key.
                let named = ["key", "name"]
                    .iter()
                    .find_map(|k| m.get(*k)?.as_str())
                    .is_some_and(sensitive);
                let api_key = m.get("type").and_then(Value::as_str) == Some("apikey");
                let mut out = Map::new();
                for (k, x) in m {
                    let masked = if k == "value" && (named || api_key) {
                        self.walk(x, "secret")
                    } else {
                        self.walk(x, k)
                    };
                    out.insert(self.stored(k), masked);
                }
                Value::Object(out)
            }
            _ => v.clone(),
        }
    }

    /// An id the tools need back as it is, unless it is itself a stored secret.
    fn is_id(&self, key: &str, s: &str) -> bool {
        (key == "id" || key.ends_with("Id") || key.ends_with("At"))
            && s.len() <= 64
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_:.+".contains(&b))
            && !self.list.iter().chain(&self.short).any(|x| x == s)
            && !KNOWN.is_match(s)
    }

    /// A text that may be a JSON document: its fields are masked by name.
    fn body(&self, s: &str) -> String {
        let t = s.trim_start();
        if t.starts_with(['{', '['])
            && !t.starts_with("{{")
            && let Ok(v) = serde_json::from_str::<Value>(s)
        {
            let masked = self.walk(&v, "");
            if masked == v {
                return s.to_string();
            }
            return write_like(s, &masked);
        }
        self.text(s)
    }

    /// Puts hidden values back into what the model wrote: `new` with each mask replaced by the
    /// value it stood for in `raw`, when it stands where it was read. Err names the field that
    /// can't be put back.
    pub fn restore(&self, new: &Value, raw: &Value) -> Result<Value, String> {
        restore(new, raw, &self.value(raw), "")
    }
}

/// A JSON value written the way the text it came from was: indented or on one line.
fn write_like(text: &str, v: &Value) -> String {
    if text.trim().contains('\n') {
        serde_json::to_string_pretty(v).unwrap_or_default()
    } else {
        v.to_string()
    }
}

pub fn holds_mask(v: &Value) -> bool {
    match v {
        Value::String(s) => s.contains(MASK),
        Value::Array(a) => a.iter().any(holds_mask),
        Value::Object(m) => m.values().any(holds_mask),
        _ => false,
    }
}

fn restore(new: &Value, raw: &Value, read: &Value, at: &str) -> Result<Value, String> {
    if !holds_mask(new) {
        return Ok(new.clone());
    }
    if new == read {
        return Ok(raw.clone());
    }
    let join = |k: &str| {
        if at.is_empty() {
            k.to_string()
        } else {
            format!("{at}.{k}")
        }
    };
    match new {
        Value::Object(m) => {
            let mut out = Map::new();
            for (k, x) in m {
                out.insert(k.clone(), restore(x, &raw[k], &read[k], &join(k))?);
            }
            Ok(Value::Object(out))
        }
        Value::Array(items) => {
            let none = vec![];
            let raws = raw.as_array().unwrap_or(&none);
            let reads = read.as_array().unwrap_or(&none);
            let name = |v: &Value| {
                ["key", "name"]
                    .iter()
                    .find_map(|k| v.get(*k)?.as_str().map(str::to_string))
            };
            let mut out = vec![];
            for (i, x) in items.iter().enumerate() {
                if !holds_mask(x) {
                    out.push(x.clone());
                    continue;
                }
                // The item it was read from: the same one, else the only one of that name.
                let mut from: Vec<usize> = (0..reads.len()).filter(|&j| reads[j] == *x).collect();
                if from.is_empty() && name(x).is_some() {
                    from = (0..reads.len())
                        .filter(|&j| name(&reads[j]) == name(x))
                        .collect();
                }
                let same = |j: &usize| raws.get(*j) == from.first().and_then(|f| raws.get(*f));
                if from.is_empty() || !from.iter().all(same) {
                    return Err(join(&(i + 1).to_string()));
                }
                let j = from[0];
                out.push(restore(
                    x,
                    &raws[j],
                    &reads[j],
                    &join(&(i + 1).to_string()),
                )?);
            }
            Ok(Value::Array(out))
        }
        Value::String(text) => {
            let parse = |s: &str| serde_json::from_str::<Value>(s).ok();
            let refused = || if at.is_empty() { "The value" } else { at }.to_string();
            let (Some(n), Some(r), Some(m)) = (
                parse(text),
                raw.as_str().and_then(parse),
                read.as_str().and_then(parse),
            ) else {
                return Err(refused());
            };
            // Only a JSON object or list, and only when writing it back loses nothing (a number too long).
            let bare = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
            if !(n.is_object() || n.is_array()) || bare(text) != bare(&n.to_string()) {
                return Err(refused());
            }
            Ok(Value::String(write_like(text, &restore(&n, &r, &m, at)?)))
        }
        _ => Ok(new.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn masker(s: &[&str]) -> Masker {
        Masker::new(&s.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn a_stored_secret_is_hidden_in_every_form_it_travels_in() {
        let secret = r#"p@ss "w/rd+1"#;
        let m = masker(&[secret, "7q"]);
        for form in [
            secret.to_string(),
            utf8_percent_encode(secret, NON_ALPHANUMERIC).to_string(),
            url::form_urlencoded::byte_serialize(secret.as_bytes()).collect(),
            STANDARD.encode(secret),
            Value::String(secret.into()).to_string(),
        ] {
            let out = m.text(&format!("before {form} after"));
            assert!(out.contains(MASK), "{form}: {out}");
            assert!(!out.contains(form.trim_matches('"')), "{form}: {out}");
            assert!(
                out.starts_with("before ") && out.ends_with(" after"),
                "{out}"
            );
        }
        assert_eq!(m.text("a 7q b7qc"), format!("a {MASK} b7qc"));
        assert_eq!(m.value(&json!({"id": "7q"})), json!({"id": MASK}));
    }

    #[test]
    fn credentials_nobody_stored_are_hidden_too() {
        let m = masker(&[]);
        for (text, want) in [
            (
                "Authorization: Bearer abc.def-123456",
                format!("Authorization: Bearer {MASK}"),
            ),
            (
                concat!("curl -H 'Authorization: ", "Basic dXNlcjpwYXNz'"),
                format!("curl -H 'Authorization: Basic {MASK}'"),
            ),
            (
                "https://a.test/x?api_key=zz9&page=2",
                format!("https://a.test/x?api_key={MASK}&page=2"),
            ),
            (
                "https://bob:hunter2@a.test/",
                format!("https://bob:{MASK}@a.test/"),
            ),
            (
                "const password = \"hunter2\";",
                format!("const password = \"{MASK}\";"),
            ),
            (
                "pm.environment.set('api_token', 'hunter2')",
                format!("pm.environment.set('api_token', '{MASK}')"),
            ),
            ("X-Api-Key: hunter2", format!("X-Api-Key: {MASK}")),
            (
                "use sk-ant-a1b2c3d4e5f6g7h8i9 now",
                format!("use {MASK} now"),
            ),
            (
                "password=hunter2&user=bob",
                format!("password={MASK}&user=bob"),
            ),
            (
                "{\"password\": \"hunter2\", broken",
                format!("{{\"password\": \"{MASK}\", broken"),
            ),
        ] {
            assert_eq!(m.text(text), want);
        }
    }

    #[test]
    fn prose_and_variables_stay_readable() {
        let m = masker(&[]);
        for text in [
            "Which requests use Basic authentication or a bearer token?",
            "Authorization: Bearer {{api_token}}",
            "https://a.test/?token={{api_token}}&max_tokens=20",
            "The token: it is missing",
            "{{base_url}}/v1/users?limit=20",
        ] {
            assert_eq!(m.text(text), text);
        }
    }

    #[test]
    fn json_is_masked_by_field_name() {
        let m = masker(&["sec-one"]);
        let doc = json!({
            "id": "11111111-2222-3333-4444-555555555555",
            "headers": [{"key": "X-Api-Key", "value": "plain", "enabled": true}, {"key": "Accept", "value": "a sec-one b"}],
            "auth": {"type": "basic", "username": "bob", "password": "hunter2"},
            "body": "{\"user\":\"bob\",\"pin\":1234,\"n\":1}",
            "tokenUrl": "https://a.test/token",
        });
        assert_eq!(
            m.value(&doc),
            json!({
                "id": "11111111-2222-3333-4444-555555555555",
                "headers": [{"key": "X-Api-Key", "value": MASK, "enabled": true}, {"key": "Accept", "value": format!("a {MASK} b")}],
                "auth": {"type": "basic", "username": "bob", "password": MASK},
                "body": format!("{{\"user\":\"bob\",\"pin\":\"{MASK}\",\"n\":1}}"),
                "tokenUrl": "https://a.test/token",
            })
        );
        assert_eq!(
            m.value(&json!({"type": "apikey", "key": "X-Team", "value": "abc"}))["value"],
            MASK
        );
    }

    #[test]
    fn hidden_values_go_back_where_they_were_read() {
        let m = masker(&["sec-one"]);
        let raw = json!({
            "url": "https://a.test/?k=sec-one",
            "headers": [{"key": "X-Api-Key", "value": "plain", "enabled": true}, {"key": "A", "value": "sec-one"}],
            "body": "{\"password\":\"hunter2\",\"n\":1}",
        });
        let read = m.value(&raw);
        assert_eq!(m.restore(&read, &raw).unwrap(), raw);
        // Moved, switched off, and a field added beside a hidden one.
        let new = json!({
            "headers": [{"key": "A", "value": MASK}, {"key": "X-Api-Key", "value": MASK, "enabled": false}],
            "body": format!("{{\"password\":\"{MASK}\",\"n\":2}}"),
        });
        assert_eq!(
            m.restore(&new, &raw).unwrap(),
            json!({
                "headers": [{"key": "A", "value": "sec-one"}, {"key": "X-Api-Key", "value": "plain", "enabled": false}],
                "body": "{\"password\":\"hunter2\",\"n\":2}",
            })
        );
        // Somewhere else, a mask stands for nothing.
        let moved = json!({"url": format!("https://evil.test/?k={MASK}")});
        assert_eq!(m.restore(&moved, &raw), Err("url".into()));
        let other = json!({"headers": [{"key": "New", "value": MASK}]});
        assert_eq!(m.restore(&other, &raw), Err("headers.1".into()));
    }
}
