//! History of the requests sent from this computer while signed out, kept in
//! `history-v1.json` next to `workspace-v1.json`. Newest first, at most
//! [`LIMIT`] entries. The URL is kept as written (`{{variables}}` not filled
//! in). Before an entry is stored, every value of the environment's variables
//! and every credential of the request's auth is replaced by `••••••••`
//! wherever the response echoes it (headers, body, error), and the values of
//! `Set-Cookie` headers are masked, so no secret is written to the file.

use std::fs;
use std::io::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use crate::api::HistoryItem;
use crate::local::LocalResponse;

const FILE: &str = "history-v1.json";
/// The oldest entries go once there are more than this.
pub const LIMIT: usize = 200;
/// A longer response body is cut to this many bytes when it is stored.
const BODY_LIMIT: usize = 256 * 1024;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    #[serde(default)]
    pub request_id: Option<String>,
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub env_name: String,
    /// RFC 3339.
    pub created_at: String,
    #[serde(default)]
    pub status: u16,
    #[serde(default)]
    pub status_text: String,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub error: String,
}

impl Entry {
    /// A finished send: the response, or the error when it didn't complete,
    /// with every one of `secrets` masked (see the module notes).
    pub fn new(
        request_id: Option<String>,
        method: &str,
        url: &str,
        env_name: &str,
        result: &Result<LocalResponse, String>,
        secrets: &[String],
    ) -> Self {
        let mask = crate::mask::response_masker(secrets);
        let mut e = Entry {
            id: crate::workspace::new_id("lh"),
            request_id,
            method: method.to_string(),
            url: url.to_string(),
            env_name: env_name.to_string(),
            created_at: jiff::Timestamp::now().to_string(),
            ..Default::default()
        };
        match result {
            Ok(r) => {
                e.status = r.status;
                e.status_text = r.status_text.clone();
                e.duration_ms = r.duration_ms.min(u64::MAX as u128) as u64;
                e.size_bytes = r.size_bytes as u64;
                e.headers = r
                    .headers
                    .iter()
                    .map(|(k, v)| {
                        let v = if k.eq_ignore_ascii_case("set-cookie") {
                            mask_cookie(v)
                        } else {
                            mask(v)
                        };
                        (k.clone(), v)
                    })
                    .collect();
                e.body = cut(&mask(&r.body), BODY_LIMIT);
            }
            Err(err) => e.error = mask(err),
        }
        e
    }

    /// The row on the History page, in the server's shape.
    pub fn item(&self) -> HistoryItem {
        HistoryItem {
            id: self.id.clone(),
            method: self.method.clone(),
            url: self.url.clone(),
            status: i64::from(self.status),
            duration_ms: self.duration_ms as i64,
            env_name: self.env_name.clone(),
            error: self.error.clone(),
            created_at: self.created_at.clone(),
        }
    }

    /// The stored response, as the request screen shows one.
    pub fn response(&self) -> Result<LocalResponse, String> {
        if self.status == 0 && !self.error.is_empty() {
            return Err(self.error.clone());
        }
        Ok(LocalResponse {
            status: self.status,
            status_text: self.status_text.clone(),
            duration_ms: u128::from(self.duration_ms),
            size_bytes: self.size_bytes as usize,
            headers: self.headers.clone(),
            body: self.body.clone(),
        })
    }
}

/// A `Set-Cookie` value with the cookie's own value masked: "sid=••••••••; Path=/".
fn mask_cookie(v: &str) -> String {
    let (first, rest) = match v.split_once(';') {
        Some((a, b)) => (a, Some(b)),
        None => (v, None),
    };
    let name = first.split_once('=').map_or(first, |(n, _)| n);
    let mut out = format!("{}={}", name.trim(), crate::mask::MASK);
    if let Some(r) = rest {
        out.push(';');
        out.push_str(r);
    }
    out
}

/// What a stored entry must not hold: the values of the variables the send
/// used, and the credentials of its auth (after variables were filled in).
pub fn secrets_of(
    vars: &std::collections::HashMap<String, String>,
    auth: &crate::local::Auth,
) -> Vec<String> {
    let mut out: Vec<String> = vars.values().filter(|v| !v.is_empty()).cloned().collect();
    if let Ok(serde_json::Value::Object(m)) = serde_json::to_value(auth) {
        for key in [
            "token",
            "password",
            "value",
            "clientSecret",
            "secret",
            "secretKey",
            "sessionToken",
            "refreshToken",
        ] {
            if let Some(v) = m.get(key).and_then(|v| v.as_str())
                && !v.is_empty()
            {
                out.push(v.to_string());
            }
        }
    }
    out
}

/// At most `max` bytes of `s`, cut at a character boundary.
fn cut(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct History {
    pub version: u32,
    /// Newest first.
    pub entries: Vec<Entry>,
}

impl History {
    /// What is saved, or an empty history when there is none or it can't be read.
    pub fn load() -> Self {
        crate::settings::config_dir()
            .map(|d| Self::load_from(&d))
            .unwrap_or_default()
    }

    pub fn load_from(dir: &Path) -> Self {
        let Ok(bytes) = fs::read(dir.join(FILE)) else {
            return Self::default();
        };
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            eprintln!("requara: couldn't read {FILE}, starting an empty history: {e}");
            Self::default()
        })
    }

    /// Adds `e` at the top and drops what is over the limit.
    pub fn push(&mut self, e: Entry) {
        self.entries.insert(0, e);
        self.entries.truncate(LIMIT);
    }

    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Writes nothing while Return to stable runs or the data folder is closed.
    pub fn save(&self) -> Result<()> {
        crate::writes::check()?;
        let dir = crate::settings::config_dir().context("no config directory on this system")?;
        self.save_to(&dir)
    }

    /// Atomic: a temporary file in the same folder, renamed over the real one.
    pub fn save_to(&self, dir: &Path) -> Result<()> {
        fs::create_dir_all(dir)?;
        let mut copy = self.clone();
        copy.version = 1;
        let bytes = serde_json::to_vec(&copy)?;
        let tmp = dir.join(format!(".{FILE}.{}", crate::workspace::new_id("tmp")));
        let written = (|| -> Result<()> {
            let mut f = fs::File::create_new(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            fs::rename(&tmp, dir.join(FILE))?;
            Ok(())
        })();
        if written.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(body: &str) -> Result<LocalResponse, String> {
        Ok(LocalResponse {
            status: 200,
            status_text: "OK".into(),
            duration_ms: 12,
            size_bytes: body.len(),
            headers: vec![("content-type".into(), "text/plain".into())],
            body: body.into(),
        })
    }

    #[test]
    fn keeps_the_url_as_written_and_the_response() {
        let e = Entry::new(
            Some("r1".into()),
            "GET",
            "{{base_url}}/get",
            "Local",
            &ok("hi"),
            &[],
        );
        assert_eq!(e.url, "{{base_url}}/get");
        let item = e.item();
        assert_eq!((item.status, item.env_name.as_str()), (200, "Local"));
        assert_eq!(e.response().unwrap().body, "hi");
    }

    #[test]
    fn a_failed_send_keeps_the_error() {
        let e = Entry::new(None, "GET", "http://x", "", &Err("no route".into()), &[]);
        assert_eq!(e.item().status, 0);
        assert_eq!(e.response().unwrap_err(), "no route");
    }

    #[test]
    fn newest_first_and_capped() {
        let mut h = History::default();
        for i in 0..LIMIT + 5 {
            h.push(Entry::new(
                None,
                "GET",
                &format!("http://x/{i}"),
                "",
                &ok(""),
                &[],
            ));
        }
        assert_eq!(h.entries.len(), LIMIT);
        assert_eq!(h.entries[0].url, format!("http://x/{}", LIMIT + 4));
    }

    #[test]
    fn long_bodies_are_cut_on_a_character() {
        let body = "é".repeat(BODY_LIMIT);
        let e = Entry::new(None, "GET", "http://x", "", &ok(&body), &[]);
        assert!(e.body.len() <= BODY_LIMIT);
        assert!(e.body.chars().all(|c| c == 'é'));
    }

    #[test]
    fn round_trips_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = History::default();
        h.push(Entry::new(None, "POST", "http://x", "", &ok("b"), &[]));
        h.save_to(dir.path()).unwrap();
        let back = History::load_from(dir.path());
        assert_eq!(back.entries, h.entries);
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from(FILE)]);
    }

    #[test]
    fn echoed_variable_values_cookies_and_auth_are_never_stored() {
        let vars = std::collections::HashMap::from([
            ("token".to_string(), "s3cr3t-token-value".to_string()),
            ("base_url".to_string(), "https://httpbin.org".to_string()),
        ]);
        let auth = crate::local::Auth {
            kind: "basic".into(),
            username: "ada".into(),
            password: "pa55word".into(),
            ..Default::default()
        };
        let secrets = secrets_of(&vars, &auth);
        // httpbin's /anything echoes the request back.
        let echoed = r#"{"headers": {"Authorization": "Bearer s3cr3t-token-value"}, "url": "https://httpbin.org/anything", "pw": "pa55word"}"#;
        let res = Ok(LocalResponse {
            status: 200,
            status_text: "OK".into(),
            duration_ms: 1,
            size_bytes: echoed.len(),
            headers: vec![
                (
                    "Set-Cookie".into(),
                    "sid=abc123def; Path=/; HttpOnly".into(),
                ),
                ("X-Echo".into(), "s3cr3t-token-value".into()),
            ],
            body: echoed.into(),
        });
        let e = Entry::new(
            None,
            "GET",
            "{{base_url}}/anything",
            "Local",
            &res,
            &secrets,
        );
        let stored = serde_json::to_string(&e).unwrap();
        for secret in ["s3cr3t-token-value", "pa55word", "abc123def"] {
            assert!(!stored.contains(secret), "{secret} was stored: {stored}");
        }
        assert_eq!(
            e.headers[0].1,
            format!("sid={}; Path=/; HttpOnly", crate::mask::MASK)
        );
        assert!(e.body.contains(crate::mask::MASK));
        // The URL is kept as written.
        assert_eq!(e.url, "{{base_url}}/anything");
        let failed = Entry::new(
            None,
            "GET",
            "x",
            "",
            &Err("bad s3cr3t-token-value".into()),
            &secrets,
        );
        assert!(!failed.error.contains("s3cr3t-token-value"));
    }

    #[test]
    fn a_broken_file_is_an_empty_history() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE), b"{not json").unwrap();
        assert!(History::load_from(dir.path()).entries.is_empty());
    }
}
