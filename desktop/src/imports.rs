//! Import and export without a server: a cURL command, a Postman Collection
//! (v2.0 or v2.1), Bruno and Insomnia collections, Requara files (.zip) and the Postman v2.1 export.
//! Bruno and Insomnia are read by the engine; the rest is here. A port of the server's
//! `internal/core/curl.go` and `postman.go`, so a signed-out import gives the
//! same requests as a signed-in one. Requests are built in the server's JSON
//! shape and read into [`RequestDoc`], so fields the desktop doesn't edit
//! (form data, examples) are kept.

use anyhow::{Context as _, Result, anyhow, bail};
use base64::Engine as _;
use serde_json::{Map, Value, json};

use crate::local::RequestDoc;

/// An imported collection: its name and its requests, each with the folder
/// it was in ("" for the top, "A / B" for a folder inside a folder).
#[derive(Debug, Default)]
pub struct Imported {
    pub name: String,
    pub requests: Vec<(String, RequestDoc)>,
    /// Folders nested two or more levels deep, joined as "A / B / C" into one
    /// local folder level (local collections have one level of folders).
    pub flattened: Vec<String>,
    /// How many requests sit in those flattened folders.
    pub flattened_requests: usize,
    /// The file has variables, auth or scripts of the collection itself, which a local
    /// collection has no place for.
    pub left_out: bool,
    /// Environments that came with a Bruno or Insomnia collection.
    pub environments: Vec<requara_engine::core::import::Environment>,
    /// What a Bruno or Insomnia file had that wasn't carried over, a sentence each.
    pub notes: Vec<String>,
}

fn kv(key: &str, value: &str) -> Value {
    json!({"key": key, "value": value, "enabled": true})
}

fn escape(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn unescape(s: &str) -> String {
    let plus = s.replace('+', " ");
    percent_decode(&plus)
}

/// `%xx` decoded; anything that isn't valid is kept as written.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && s.is_char_boundary(i + 3)
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A request in the server's JSON shape, read into a [`RequestDoc`] with a new id.
fn to_doc(mut v: Value) -> Result<RequestDoc> {
    v["id"] = Value::String(crate::workspace::new_id("local"));
    serde_json::from_value(v).context("an imported request couldn't be read")
}

// ----- cURL -----

/// Splits a command line like a POSIX shell: quotes, escapes and
/// backslash-newline continuations (also Windows ^ continuations).
fn shell_words(s: &str) -> Result<Vec<String>> {
    let s = s
        .replace("\\\r\n", " ")
        .replace("\\\n", " ")
        .replace("^\r\n", " ")
        .replace("^\n", " ");
    let c: Vec<char> = s.chars().collect();
    let mut out = vec![];
    let mut cur = String::new();
    let mut in_word = false;
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        match ch {
            '\'' => {
                in_word = true;
                let Some(j) = c[i + 1..].iter().position(|&x| x == '\'') else {
                    bail!("unterminated ' quote");
                };
                cur.extend(&c[i + 1..i + 1 + j]);
                i += j + 1;
            }
            '"' => {
                in_word = true;
                i += 1;
                while i < c.len() && c[i] != '"' {
                    if c[i] == '\\' && i + 1 < c.len() && "\"\\$`".contains(c[i + 1]) {
                        i += 1;
                    }
                    cur.push(c[i]);
                    i += 1;
                }
                if i >= c.len() {
                    bail!("unterminated \" quote");
                }
            }
            '$' if i + 1 < c.len() && c[i + 1] == '\'' => {
                in_word = true;
                i += 2;
                while i < c.len() && c[i] != '\'' {
                    if c[i] == '\\' && i + 1 < c.len() {
                        i += 1;
                        cur.push(match c[i] {
                            'n' => '\n',
                            't' => '\t',
                            x => x,
                        });
                    } else {
                        cur.push(c[i]);
                    }
                    i += 1;
                }
            }
            '\\' if i + 1 < c.len() => {
                in_word = true;
                i += 1;
                cur.push(c[i]);
            }
            ' ' | '\t' | '\n' | '\r' => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            x => {
                in_word = true;
                cur.push(x);
            }
        }
        i += 1;
    }
    if in_word {
        out.push(cur);
    }
    Ok(out)
}

const TAKES: &[&str] = &[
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

fn cut(s: &str, sep: char) -> (&str, &str, bool) {
    match s.split_once(sep) {
        Some((a, b)) => (a, b, true),
        None => (s, "", false),
    }
}

/// The path of `url` ("/" when it has none), as Go's `url.Parse(..).Path`.
fn url_path(u: &str) -> String {
    url::Url::parse(u)
        .map(|p| {
            if u.split_once("://")
                .map(|(_, rest)| rest.contains('/'))
                .unwrap_or(false)
            {
                p.path().to_string()
            } else {
                String::new()
            }
        })
        .unwrap_or_default()
}

/// Turns a curl command into a request, as the server's `ParseCurl`.
pub fn parse_curl(cmd: &str) -> Result<RequestDoc> {
    let words = shell_words(cmd.trim())?;
    let first = words.first().map(String::as_str).unwrap_or("");
    if first != "curl" && !first.ends_with("/curl") && first != "curl.exe" {
        bail!("paste a command that starts with curl");
    }
    let (mut method, mut url) = (String::new(), String::new());
    let mut params: Vec<Value> = vec![];
    let mut headers: Vec<(String, String)> = vec![];
    let mut form: Vec<Value> = vec![];
    let mut auth = json!({"type": "none"});
    let mut data: Vec<String> = vec![];
    let (mut get, mut is_json) = (false, false);
    let mut i = 1;
    while i < words.len() {
        let w = &words[i];
        let (mut flag, mut val, mut inline) = (w.clone(), String::new(), false);
        if w.starts_with("--") && w.contains('=') {
            let (f, v, _) = cut(w, '=');
            (flag, val, inline) = (f.to_string(), v.to_string(), true);
        } else if w.len() > 2
            && w.starts_with('-')
            && !w.starts_with("--")
            && w.is_char_boundary(2)
            && TAKES.contains(&&w[..2])
        {
            (flag, val, inline) = (w[..2].to_string(), w[2..].to_string(), true);
        }
        if TAKES.contains(&flag.as_str()) && !inline {
            if i + 1 >= words.len() {
                bail!("{flag} needs a value");
            }
            i += 1;
            val = words[i].clone();
        }
        match flag.as_str() {
            "-X" | "--request" => method = val.to_uppercase(),
            "-H" | "--header" => {
                let (k, v, _) = cut(&val, ':');
                headers.push((k.trim().to_string(), v.trim().to_string()));
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" => {
                data.push(val.strip_prefix('$').unwrap_or(&val).to_string())
            }
            "--data-urlencode" => match val.split_once('=') {
                Some((k, v)) => data.push(format!("{k}={}", escape(v))),
                None => data.push(escape(&val)),
            },
            "--json" => {
                data.push(val);
                is_json = true;
            }
            "-u" | "--user" => {
                let (u, p, _) = cut(&val, ':');
                auth = json!({"type": "basic", "username": u, "password": p});
            }
            "-F" | "--form" | "--form-string" => {
                let (k, v, _) = cut(&val, '=');
                if v.starts_with('@') && flag != "--form-string" {
                    form.push(json!({"key": k, "value": "", "type": "file", "fileName": &v[1..], "enabled": true}));
                } else {
                    form.push(json!({"key": k, "value": v, "type": "text", "enabled": true}));
                }
            }
            "-b" | "--cookie" => headers.push(("Cookie".into(), val)),
            "-A" | "--user-agent" => headers.push(("User-Agent".into(), val)),
            "-e" | "--referer" => headers.push(("Referer".into(), val)),
            "--url" => url = val,
            "-G" | "--get" => get = true,
            "-I" | "--head" => method = "HEAD".into(),
            _ => {
                if !w.starts_with('-') && url.is_empty() {
                    url = w.clone();
                }
            }
        }
        i += 1;
    }
    if url.is_empty() {
        bail!("the curl command has no URL");
    }
    // A URL that starts with a {{variable}} gets its scheme from the variable
    // (as the server does), so it is left alone.
    if !url.starts_with("{{") && !url.contains("://") {
        url = format!("http://{url}");
    }
    if let Some((base, query)) = url.split_once('?') {
        let (query, frag) = match query.split_once('#') {
            Some((q, f)) => (q.to_string(), format!("#{f}")),
            None => (query.to_string(), String::new()),
        };
        if !query.is_empty() {
            for pair in query.split('&').filter(|p| !p.is_empty()) {
                let (k, v, _) = cut(pair, '=');
                params.push(kv(&unescape(k), &unescape(v)));
            }
            url = format!("{base}{frag}");
        }
    }
    let body = data.join("&");
    let mut body_mode = "none";
    let mut body_text = String::new();
    if get && !body.is_empty() {
        for pair in body.split('&') {
            let (k, v, _) = cut(pair, '=');
            params.push(kv(k, v));
        }
    } else if !form.is_empty() {
        body_mode = "form-data";
    } else if !body.is_empty() {
        body_text = body.clone();
        let ct = headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("Content-Type"))
            .map(|(_, v)| v.to_lowercase())
            .next_back()
            .unwrap_or_default();
        let t = body.trim();
        body_mode = if is_json
            || ct.contains("json")
            || ((t.starts_with('{') || t.starts_with('[')) && ct.is_empty())
        {
            "json"
        } else if ct.is_empty() || ct.contains("x-www-form-urlencoded") {
            "form-urlencoded"
        } else {
            "raw"
        };
    }
    if is_json {
        headers.push(("Content-Type".into(), "application/json".into()));
        headers.push(("Accept".into(), "application/json".into()));
    }
    if method.is_empty() {
        method = if (!body.is_empty() && !get) || !form.is_empty() {
            "POST".into()
        } else {
            "GET".into()
        };
    }
    // An Authorization: Bearer or Basic header becomes the request's auth.
    if let Some(i) = headers
        .iter()
        .position(|(k, _)| k.eq_ignore_ascii_case("Authorization"))
    {
        let v = headers[i].1.clone();
        if let Some(tok) = v.strip_prefix("Bearer ") {
            auth = json!({"type": "bearer", "token": tok});
            headers.remove(i);
        } else if let Some(b) = v.strip_prefix("Basic ")
            && let Ok(dec) = base64::engine::general_purpose::STANDARD.decode(b)
        {
            let dec = String::from_utf8_lossy(&dec).into_owned();
            let (u, p, _) = cut(&dec, ':');
            auth = json!({"type": "basic", "username": u, "password": p});
            headers.remove(i);
        }
    }
    let name = format!("{method} {}", url_path(&url));
    to_doc(json!({
        "name": name,
        "method": method,
        "url": url,
        "params": params,
        "headers": headers.iter().map(|(k, v)| kv(k, v)).collect::<Vec<_>>(),
        "bodyMode": body_mode,
        "body": body_text,
        "formData": form,
        "auth": auth,
        "preScript": "",
        "postScript": "",
    }))
}

// ----- Postman -----

/// Postman's loose values as text: a string, `{content}`, lines, or JSON.
fn text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Object(m) => m.get("content").map(text).unwrap_or_default(),
        Value::Array(a) => a.iter().map(text).collect::<Vec<_>>().join("\n"),
        other => other.to_string(),
    }
}

fn arr(v: Option<&Value>) -> &[Value] {
    v.and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn disabled(v: &Value) -> bool {
    v.get("disabled").and_then(Value::as_bool).unwrap_or(false)
}

fn pm_kvs(list: Option<&Value>) -> Vec<Value> {
    arr(list)
        .iter()
        .map(|k| {
            let mut m = Map::new();
            m.insert("key".into(), s(k, "key").into());
            m.insert(
                "value".into(),
                text(k.get("value").unwrap_or(&Value::Null)).into(),
            );
            let d = text(k.get("description").unwrap_or(&Value::Null));
            if !d.is_empty() {
                m.insert("description".into(), d.into());
            }
            m.insert("enabled".into(), (!disabled(k)).into());
            Value::Object(m)
        })
        .collect()
}

fn auth_field(a: &Value, kind: &str, key: &str) -> String {
    arr(a.get(kind))
        .iter()
        .find(|k| s(k, "key") == key)
        .map(|k| text(k.get("value").unwrap_or(&Value::Null)))
        .unwrap_or_default()
}

fn from_pm_auth(a: Option<&Value>) -> Value {
    let Some(a) = a.filter(|a| a.is_object()) else {
        return json!({"type": "inherit"});
    };
    let f = |kind: &str, key: &str| auth_field(a, kind, key);
    match s(a, "type") {
        "noauth" => json!({"type": "none"}),
        "bearer" => json!({"type": "bearer", "token": f("bearer", "token")}),
        "basic" => {
            json!({"type": "basic", "username": f("basic", "username"), "password": f("basic", "password")})
        }
        "apikey" => {
            let mut loc = f("apikey", "in");
            if loc != "query" {
                loc = "header".into();
            }
            json!({"type": "apikey", "key": f("apikey", "key"), "value": f("apikey", "value"), "in": loc})
        }
        "oauth2" => {
            let grant = match f("oauth2", "grant_type").as_str() {
                g @ ("client_credentials" | "password") => g.to_string(),
                "password_credentials" => "password".into(),
                _ => "manual".into(),
            };
            let mut v = json!({
                "type": "oauth2", "grantType": grant, "token": f("oauth2", "accessToken"),
                "tokenUrl": f("oauth2", "accessTokenUrl"), "clientId": f("oauth2", "clientId"),
                "clientSecret": f("oauth2", "clientSecret"), "scope": f("oauth2", "scope"),
                "username": f("oauth2", "username"), "password": f("oauth2", "password"),
            });
            if f("oauth2", "client_authentication") == "body" {
                v["clientAuth"] = "body".into();
            }
            v
        }
        "awsv4" => json!({
            "type": "awsv4", "accessKey": f("awsv4", "accessKey"), "secretKey": f("awsv4", "secretKey"),
            "sessionToken": f("awsv4", "sessionToken"), "region": f("awsv4", "region"), "service": f("awsv4", "service"),
        }),
        "digest" => {
            json!({"type": "digest", "username": f("digest", "username"), "password": f("digest", "password")})
        }
        "jwt" => json!({
            "type": "jwt", "algorithm": f("jwt", "algorithm"), "secret": f("jwt", "secret"),
            "payload": f("jwt", "payload"), "headerPrefix": f("jwt", "headerPrefix"),
        }),
        _ => json!({"type": "inherit"}),
    }
}

fn scripts(events: Option<&Value>) -> (String, String) {
    let (mut pre, mut post) = (String::new(), String::new());
    for e in arr(events) {
        let code = text(
            e.get("script")
                .and_then(|s| s.get("exec"))
                .unwrap_or(&Value::Null),
        );
        match s(e, "listen") {
            "prerequest" => pre = code,
            "test" => post = code,
            _ => {}
        }
    }
    (pre, post)
}

fn parse_maybe_json(v: &Value) -> Value {
    match v {
        Value::String(s) => serde_json::from_str(s).unwrap_or_else(|_| v.clone()),
        other => other.clone(),
    }
}

/// Reads a Postman Collection (v2.0 or v2.1) export, as the server's `ParsePostman`.
pub fn parse_postman(data: &str) -> Result<Imported> {
    let pc: Value =
        serde_json::from_str(data).map_err(|e| anyhow!("not a Postman collection: {e}"))?;
    let info = pc.get("info").cloned().unwrap_or(Value::Null);
    let items = arr(pc.get("item"));
    if s(&info, "name").is_empty() && items.is_empty() {
        bail!("not a Postman collection (no info.name or item)");
    }
    let schema = s(&info, "schema");
    if !schema.is_empty() && !schema.contains("v2.") {
        bail!("only Postman Collection v2.0 and v2.1 are supported; export again as v2.1");
    }
    let mut out = Imported {
        name: match s(&info, "name") {
            "" => "Imported collection".into(),
            n => n.into(),
        },
        requests: vec![],
        flattened: vec![],
        flattened_requests: 0,
        left_out: false,
        environments: vec![],
        notes: vec![],
    };
    let top_auth = pc.get("auth").filter(|a| a.is_object());
    // An export without auth can still name its type.
    let own_auth = top_auth.is_some_and(|a| !matches!(s(a, "type"), "" | "noauth"));
    let (pre, post) = scripts(pc.get("event"));
    out.left_out = own_auth
        || !arr(pc.get("variable")).is_empty()
        || !pre.trim().is_empty()
        || !post.trim().is_empty();
    walk(items, "", 0, top_auth, top_auth, &mut out)?;
    Ok(out)
}

fn walk(
    items: &[Value],
    folder: &str,
    depth: usize,
    inherited: Option<&Value>,
    top: Option<&Value>,
    out: &mut Imported,
) -> Result<()> {
    for it in items {
        let name = s(it, "name");
        let Some(req) = it.get("request").filter(|r| !r.is_null()) else {
            let sub = if folder.is_empty() {
                name.to_string()
            } else {
                format!("{folder} / {name}")
            };
            let a = it.get("auth").filter(|a| a.is_object()).or(inherited);
            walk(arr(it.get("item")), &sub, depth + 1, a, top, out)?;
            continue;
        };
        let (pr, method) = match req {
            Value::String(u) => (json!({"url": u}), "GET".to_string()),
            Value::Object(_) => (req.clone(), s(req, "method").to_uppercase()),
            _ => continue,
        };
        let method = if method.is_empty() {
            "GET".to_string()
        } else {
            method
        };
        let (raw, query) = match pr.get("url") {
            Some(Value::String(u)) => (u.clone(), None),
            Some(u @ Value::Object(_)) => (s(u, "raw").to_string(), u.get("query")),
            _ => (String::new(), None),
        };
        // Query parameters live in the params table, not the URL.
        let url = raw.split('?').next().unwrap_or_default().to_string();
        let params = if !arr(query).is_empty() {
            pm_kvs(query)
        } else if let Some((_, q)) = raw.split_once('?') {
            q.split('&')
                .map(|pair| {
                    let (k, v, _) = cut(pair, '=');
                    kv(k, v)
                })
                .collect()
        } else {
            vec![]
        };
        let headers = pm_kvs(pr.get("header"));
        let (mut body_mode, mut body, mut form) = ("none", String::new(), vec![]);
        if let Some(b) = pr.get("body").filter(|b| b.is_object()) {
            match s(b, "mode") {
                "raw" => {
                    body = s(b, "raw").to_string();
                    let t = body.trim();
                    let lang = b
                        .get("options")
                        .and_then(|o| o.get("raw"))
                        .and_then(|r| r.get("language"))
                        .and_then(Value::as_str);
                    body_mode = if lang == Some("json") || t.starts_with('{') || t.starts_with('[')
                    {
                        "json"
                    } else {
                        "raw"
                    };
                }
                "urlencoded" => {
                    body_mode = "form-urlencoded";
                    body = arr(b.get("urlencoded"))
                        .iter()
                        .filter(|k| !disabled(k))
                        .map(|k| {
                            format!(
                                "{}={}",
                                escape(s(k, "key")),
                                escape(&text(k.get("value").unwrap_or(&Value::Null)))
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("&");
                }
                "formdata" => {
                    body_mode = "form-data";
                    for k in arr(b.get("formdata")) {
                        if s(k, "type") == "file" {
                            // File contents aren't in the export; pick the file again after import.
                            form.push(json!({"key": s(k, "key"), "value": "", "type": "file",
                                "fileName": text(k.get("src").unwrap_or(&Value::Null)), "enabled": !disabled(k)}));
                        } else {
                            form.push(json!({"key": s(k, "key"), "value": text(k.get("value").unwrap_or(&Value::Null)),
                                "type": "text", "enabled": !disabled(k)}));
                        }
                    }
                }
                "graphql" => {
                    let g = b.get("graphql").cloned().unwrap_or(Value::Null);
                    let v = json!({
                        "query": g.get("query").cloned().unwrap_or(Value::Null),
                        "variables": parse_maybe_json(g.get("variables").unwrap_or(&Value::Null)),
                    });
                    body_mode = "graphql";
                    body = serde_json::to_string_pretty(&v)?;
                }
                _ => {}
            }
        }
        let mut a = pr
            .get("auth")
            .filter(|a| a.is_object())
            .or_else(|| it.get("auth").filter(|a| a.is_object()));
        // A folder's auth applies to its requests.
        let same_as_top = match (inherited, top) {
            (Some(x), Some(y)) => std::ptr::eq(x, y),
            (None, None) => true,
            _ => false,
        };
        if a.is_none() && !same_as_top {
            a = inherited;
        }
        let (pre, post) = scripts(it.get("event"));
        let examples: Vec<Value> = arr(it.get("response"))
            .iter()
            .map(|ex| {
                json!({"name": s(ex, "name"), "status": ex.get("code").and_then(Value::as_i64).unwrap_or(0),
                    "headers": pm_kvs(ex.get("header")), "body": s(ex, "body")})
            })
            .collect();
        let name = if name.is_empty() {
            format!("{method} {url}")
        } else {
            name.to_string()
        };
        let mut v = json!({
            "name": name, "method": method, "url": url, "params": params, "headers": headers,
            "bodyMode": body_mode, "body": body, "auth": from_pm_auth(a),
            "preScript": pre, "postScript": post,
        });
        if !form.is_empty() {
            v["formData"] = Value::Array(form);
        }
        if !examples.is_empty() {
            v["examples"] = Value::Array(examples);
        }
        // Nested two levels or more: the folder path is kept, but flattened.
        if depth >= 2 {
            out.flattened_requests += 1;
            if !out.flattened.iter().any(|f| f == folder) {
                out.flattened.push(folder.to_string());
            }
        }
        out.requests.push((folder.to_string(), to_doc(v)?));
    }
    Ok(())
}

// ----- Postman export -----

fn to_pm_kv(list: &[crate::local::Kv]) -> Vec<Value> {
    list.iter()
        .map(|k| {
            let mut m = Map::new();
            m.insert("key".into(), k.key.clone().into());
            m.insert("value".into(), k.value.clone().into());
            if !k.description.is_empty() {
                m.insert("description".into(), k.description.clone().into());
            }
            if !k.enabled {
                m.insert("disabled".into(), true.into());
            }
            Value::Object(m)
        })
        .collect()
}

fn to_pm_auth(a: &crate::local::Auth) -> Option<Value> {
    let kv = |pairs: &[(&str, &str)]| -> Value {
        pairs
            .iter()
            .map(|(k, v)| json!({"key": k, "value": v, "type": "string"}))
            .collect()
    };
    Some(match a.kind.as_str() {
        "none" => json!({"type": "noauth"}),
        "bearer" => json!({"type": "bearer", "bearer": kv(&[("token", &a.token)])}),
        "basic" => {
            json!({"type": "basic", "basic": kv(&[("username", &a.username), ("password", &a.password)])})
        }
        "apikey" => {
            json!({"type": "apikey", "apikey": kv(&[("key", &a.key), ("value", &a.value), ("in", &a.location)])})
        }
        "oauth2" => {
            let grant = if a.grant_type == "password" {
                "password_credentials"
            } else {
                a.grant_type.as_str()
            };
            json!({"type": "oauth2", "oauth2": kv(&[
                ("grant_type", grant), ("accessToken", &a.token), ("accessTokenUrl", &a.token_url),
                ("clientId", &a.client_id), ("clientSecret", &a.client_secret), ("scope", &a.scope),
                ("username", &a.username), ("password", &a.password),
            ])})
        }
        "digest" => {
            json!({"type": "digest", "digest": kv(&[("username", &a.username), ("password", &a.password)])})
        }
        _ => {
            // awsv4 and jwt keep their fields under their own names.
            let v = serde_json::to_value(a).ok()?;
            let f = |k: &str| s(&v, k).to_string();
            match a.kind.as_str() {
                "awsv4" => json!({"type": "awsv4", "awsv4": kv(&[
                    ("accessKey", &f("accessKey")), ("secretKey", &f("secretKey")),
                    ("sessionToken", &f("sessionToken")), ("region", &f("region")), ("service", &f("service")),
                ])}),
                "jwt" => json!({"type": "jwt", "jwt": kv(&[
                    ("algorithm", &f("algorithm")), ("secret", &f("secret")),
                    ("payload", &f("payload")), ("headerPrefix", &f("headerPrefix")),
                ])}),
                _ => return None,
            }
        }
    })
}

fn to_pm_events(pre: &str, post: &str) -> Option<Value> {
    let mut out = vec![];
    for (listen, code) in [("prerequest", pre), ("test", post)] {
        if !code.trim().is_empty() {
            out.push(json!({"listen": listen, "script": {
                "exec": code.split('\n').collect::<Vec<_>>(), "type": "text/javascript"}}));
        }
    }
    (!out.is_empty()).then_some(Value::Array(out))
}

fn pm_item(r: &RequestDoc) -> Value {
    let mut raw = r.url.clone();
    let q: Vec<String> = r
        .params
        .iter()
        .filter(|p| p.enabled)
        .map(|p| format!("{}={}", p.key, p.value))
        .collect();
    if !q.is_empty() {
        raw = format!("{raw}?{}", q.join("&"));
    }
    let mut url = json!({"raw": raw});
    if !r.params.is_empty() {
        url["query"] = Value::Array(to_pm_kv(&r.params));
    }
    let mut req = json!({"method": r.method, "header": to_pm_kv(&r.headers), "url": url});
    if let Some(a) = to_pm_auth(&r.auth) {
        req["auth"] = a;
    }
    let body = match r.body_mode.as_str() {
        "json" => {
            Some(json!({"mode": "raw", "raw": r.body, "options": {"raw": {"language": "json"}}}))
        }
        "raw" => Some(json!({"mode": "raw", "raw": r.body})),
        "form-urlencoded" => {
            let mut pairs: Vec<(String, String)> = url::form_urlencoded::parse(r.body.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            pairs.sort_by(|a, b| a.0.cmp(&b.0));
            Some(json!({"mode": "urlencoded", "urlencoded":
                pairs.iter().map(|(k, v)| json!({"key": k, "value": v})).collect::<Vec<_>>()}))
        }
        "form-data" => {
            let fd: Vec<Value> = arr(r.extra.get("formData"))
                .iter()
                .map(|f| {
                    let mut m = if s(f, "type") == "file" {
                        json!({"key": s(f, "key"), "type": "file", "src": s(f, "fileName")})
                    } else {
                        json!({"key": s(f, "key"), "value": s(f, "value"), "type": "text"})
                    };
                    if !f.get("enabled").and_then(Value::as_bool).unwrap_or(true) {
                        m["disabled"] = true.into();
                    }
                    m
                })
                .collect();
            Some(json!({"mode": "formdata", "formdata": fd}))
        }
        "graphql" => {
            let g: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
            let vars = serde_json::to_string(g.get("variables").unwrap_or(&Value::Null))
                .unwrap_or_default();
            Some(
                json!({"mode": "graphql", "graphql": {"query": g.get("query").cloned().unwrap_or(Value::Null), "variables": vars}}),
            )
        }
        _ => None,
    };
    if let Some(b) = body {
        req["body"] = b;
    }
    let mut item = json!({"name": r.name, "request": req});
    if let Some(e) = to_pm_events(&r.pre_script, &r.post_script) {
        item["event"] = e;
    }
    let examples = arr(r.extra.get("examples"));
    if !examples.is_empty() {
        item["response"] = examples
            .iter()
            .map(|ex| {
                let headers: Vec<Value> = arr(ex.get("headers"))
                    .iter()
                    .map(|h| json!({"key": s(h, "key"), "value": s(h, "value")}))
                    .collect();
                json!({"name": s(ex, "name"), "code": ex.get("status").cloned().unwrap_or(0.into()),
                    "header": headers, "body": s(ex, "body")})
            })
            .collect();
    }
    item
}

/// A collection as Postman Collection v2.1 JSON, as the server's
/// `ExportPostman`. `folders` are (name, requests); a name "A / B" becomes a
/// folder inside a folder.
/// `examples` holds each request's saved responses by request id; they go in as the
/// items' Postman `response` entries, which the server's import keeps as examples.
pub fn export_postman(
    name: &str,
    top: &[RequestDoc],
    folders: &[(String, Vec<RequestDoc>)],
    examples: &std::collections::HashMap<String, Vec<Value>>,
) -> Result<String> {
    let pm_item = |r: &RequestDoc| {
        let mut v = pm_item(r);
        if let (Some(list), Some(o)) = (examples.get(&r.id), v.as_object_mut()) {
            o.insert("response".into(), Value::Array(list.clone()));
        }
        v
    };
    #[derive(Default)]
    struct Node {
        name: String,
        /// A request, or a folder (index into `folders`).
        items: Vec<Result<Value, usize>>,
        folders: Vec<Node>,
    }
    fn folder<'a>(n: &'a mut Node, path: &str) -> &'a mut Node {
        if path.is_empty() {
            return n;
        }
        let mut cur = n;
        for part in path.split(" / ") {
            let i = match cur.folders.iter().position(|f| f.name == part) {
                Some(i) => i,
                None => {
                    cur.folders.push(Node {
                        name: part.into(),
                        ..Default::default()
                    });
                    cur.items.push(Err(cur.folders.len() - 1));
                    cur.folders.len() - 1
                }
            };
            cur = &mut cur.folders[i];
        }
        cur
    }
    fn build(n: &Node) -> Vec<Value> {
        n.items
            .iter()
            .map(|it| match it {
                Ok(v) => v.clone(),
                Err(i) => json!({"name": n.folders[*i].name, "item": build(&n.folders[*i])}),
            })
            .collect()
    }
    let mut root = Node::default();
    for r in top {
        root.items.push(Ok(pm_item(r)));
    }
    for (path, reqs) in folders {
        let f = folder(&mut root, path);
        for r in reqs {
            f.items.push(Ok(pm_item(r)));
        }
    }
    let pc = json!({
        "info": {
            "name": name,
            "description": "",
            "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json",
        },
        "item": build(&root),
        "variable": [],
    });
    Ok(serde_json::to_string_pretty(&pc)?)
}

// ----- Bruno and Insomnia -----

/// The most text a local import may hold once the collection's auth and scripts are copied onto
/// its requests, as the engine limits the rest.
const MAX_COPIED: usize = 50 << 20;

/// Reads a pasted or chosen collection file: Postman here (which keeps the folder counts), Bruno
/// and Insomnia with the engine, as the server does.
pub fn parse_collection(data: &str) -> Result<Imported> {
    let postman = serde_json::from_str::<Value>(data)
        .is_ok_and(|v| v.get("info").is_some() && v.get("item").is_some());
    if postman {
        return parse_postman(data);
    }
    match requara_engine::core::import::parse(data) {
        Ok(read) => local(read),
        Err(e) => Err(anyhow!(e)),
    }
}

/// A Bruno or Insomnia collection as this computer keeps one. Local collections have no auth,
/// scripts or variables of their own: the auth and scripts go onto the requests, and the
/// variables into the environments.
fn local(read: requara_engine::core::import::Imported) -> Result<Imported> {
    use requara_engine::core::import::{EnvVariable, Environment};
    let c = read.collection;
    let mut environments = read.environments;
    if !c.variables.is_empty() {
        let shared: Vec<EnvVariable> = c
            .variables
            .iter()
            .map(|v| EnvVariable {
                key: v.key.clone(),
                value: v.value.clone(),
                secret: false,
                enabled: v.enabled,
            })
            .collect();
        if environments.is_empty() {
            environments.push(Environment {
                name: c.name.clone(),
                variables: shared,
            });
        } else {
            for env in &mut environments {
                let own: std::collections::HashSet<String> =
                    env.variables.iter().map(|v| v.key.clone()).collect();
                let missing: Vec<_> = shared
                    .iter()
                    .filter(|v| !own.contains(&v.key))
                    .cloned()
                    .collect();
                env.variables.extend(missing);
            }
        }
    }
    let mut out = Imported {
        name: c.name,
        environments,
        notes: read.left_out,
        ..Default::default()
    };
    let around = |outer: &str, inner: String| match (outer.trim(), inner.trim()) {
        ("", _) => inner,
        (_, "") => outer.to_string(),
        _ => format!("{{\n{outer}\n}}\n{{\n{inner}\n}}"),
    };
    let mut copied = 0usize;
    for mut r in c.requests {
        if r.auth.kind == "inherit" && !matches!(c.auth.kind.as_str(), "" | "inherit") {
            r.auth = c.auth.clone();
        }
        copied += c.pre_script.len() + c.post_script.len() + c.auth.token.len();
        if copied > MAX_COPIED {
            bail!(
                "the collection's own scripts are too large to copy onto each of its requests, \
                 as a collection on this computer needs"
            );
        }
        r.pre_script = around(&c.pre_script, std::mem::take(&mut r.pre_script));
        r.post_script = around(&c.post_script, std::mem::take(&mut r.post_script));
        let folder = std::mem::take(&mut r.folder);
        if folder.contains(" / ") {
            out.flattened_requests += 1;
            if !out.flattened.contains(&folder) {
                out.flattened.push(folder.clone());
            }
        }
        out.requests.push((folder, engine_doc(r)?));
    }
    Ok(out)
}

/// The engine's request as a local one.
fn engine_doc(r: requara_engine::core::model::Request) -> Result<RequestDoc> {
    let mut v = serde_json::to_value(r)?;
    if let Some(o) = v.as_object_mut() {
        // The folder is the place it goes to, not a field of a local request.
        o.remove("folder");
        o.retain(|k, v| !matches!(k.as_str(), "formData" | "examples") || !arr(Some(v)).is_empty());
    }
    to_doc(v)
}

// ----- Requara files (a .zip of YAML files, for Git) -----

/// Reads the .zip that Export as files writes, here, in the web app or on a server, or the
/// .zip of a Bruno collection's folder.
pub fn parse_files(zip: &[u8]) -> Result<Imported> {
    if let Some(read) =
        requara_engine::core::import::parse_bruno_zip(zip).map_err(|e| anyhow!(e))?
    {
        return local(read);
    }
    let c = requara_engine::core::files::parse_files(zip).map_err(|e| anyhow!(e))?;
    let own_auth = !matches!(c.auth.kind.as_str(), "" | "none" | "inherit");
    let left_out = own_auth
        || !c.variables.is_empty()
        || !c.pre_script.trim().is_empty()
        || !c.post_script.trim().is_empty();
    let requests = c
        .requests
        .into_iter()
        .map(|mut r| {
            let folder = std::mem::take(&mut r.folder);
            Ok((folder, engine_doc(r)?))
        })
        .collect::<Result<_>>()?;
    Ok(Imported {
        name: c.name,
        requests,
        left_out,
        ..Default::default()
    })
}

/// A collection as the engine has it, with everything its requests have: their settings and
/// the contents of attached files too. `folders` are (name, requests); `examples` holds each request's saved responses by its id.
pub fn collection(
    name: &str,
    top: &[RequestDoc],
    folders: &[(String, Vec<RequestDoc>)],
    examples: &std::collections::HashMap<String, Vec<requara_engine::core::model::Example>>,
) -> Result<requara_engine::core::model::Collection> {
    let mut c = requara_engine::core::model::Collection {
        name: name.into(),
        ..Default::default()
    };
    let in_folders = folders
        .iter()
        .flat_map(|(f, list)| list.iter().map(move |r| (f.as_str(), r)));
    for (folder, doc) in top.iter().map(|r| ("", r)).chain(in_folders) {
        let mut v = serde_json::to_value(doc)?;
        if let Some(fields) = v.get_mut("formData").and_then(Value::as_array_mut) {
            for f in fields.iter_mut().filter_map(Value::as_object_mut) {
                f.retain(|_, v| !v.is_null());
                f.entry("enabled").or_insert(true.into());
            }
        }
        let mut r: requara_engine::core::model::Request = serde_json::from_value(v)
            .with_context(|| format!("the request {} couldn't be read", doc.name))?;
        r.folder = folder.into();
        r.examples = examples.get(&doc.id).cloned().unwrap_or_default();
        c.requests.push(r);
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same cases as the server's cURL import (#565, #572).
    #[test]
    fn a_variable_url_keeps_its_scheme_from_the_variable() {
        assert_eq!(
            parse_curl("curl '{{base_url}}/post'").unwrap().url,
            "{{base_url}}/post"
        );
        assert_eq!(
            parse_curl("curl 'localhost:8080/x'").unwrap().url,
            "http://localhost:8080/x"
        );
        assert_eq!(
            parse_curl("curl 'https://x.test/y'").unwrap().url,
            "https://x.test/y"
        );
        let r = parse_curl("curl '{{base_url}}/get?a=1&&b=2'").unwrap();
        assert_eq!(r.url, "{{base_url}}/get");
        assert_eq!(r.params.len(), 2, "an empty pair is skipped");
    }

    #[test]
    fn folders_nested_deeper_than_one_level_are_reported_as_flattened() {
        let nested = r#"{"info":{"name":"n","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
            "item":[{"name":"A","item":[{"name":"B","item":[{"name":"r1","request":{"method":"GET","url":"https://x.test/1"}}]},
            {"name":"r2","request":{"method":"GET","url":"https://x.test/2"}}]}]}"#;
        let c = parse_postman(nested).unwrap();
        assert_eq!(c.flattened, vec!["A / B".to_string()]);
        assert_eq!(c.flattened_requests, 1);
        assert_eq!(c.requests[0].0, "A / B");
        let flat = r#"{"info":{"name":"f","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
            "item":[{"name":"A","item":[{"name":"r1","request":{"method":"GET","url":"https://x.test/1"}}]}]}"#;
        let c = parse_postman(flat).unwrap();
        assert!(c.flattened.is_empty());
        assert_eq!(c.flattened_requests, 0);
    }

    #[test]
    fn what_a_postman_collection_has_of_its_own_is_said_to_be_left_out() {
        let file = |own: &str| {
            format!(
                r#"{{"info":{{"name":"n","schema":"v2.1.0"}},{own}"item":[{{"name":"r","request":"https://x.test"}}]}}"#
            )
        };
        let left_out = |own: &str| parse_postman(&file(own)).unwrap().left_out;
        assert!(!left_out(""));
        assert!(!left_out(r#""auth":{"type":"noauth"},"variable":[],"#));
        assert!(left_out(r#""variable":[{"key":"host","value":"x"}],"#));
        assert!(left_out(r#""auth":{"type":"bearer","bearer":[]},"#));
        assert!(left_out(
            r#""event":[{"listen":"test","script":{"exec":["pm.test('a')"]}}],"#
        ));
    }

    #[test]
    fn curl_with_headers_bearer_and_json_body() {
        let r = parse_curl(
            "curl -X POST 'https://api.example.com/v1/users?page=2' \\\n  -H 'Content-Type: application/json' \\\n  -H 'Authorization: Bearer abc' \\\n  -d '{\"name\": \"Ada\"}'",
        )
        .unwrap();
        assert_eq!(r.method, "POST");
        assert_eq!(r.url, "https://api.example.com/v1/users");
        assert_eq!(r.name, "POST /v1/users");
        assert_eq!(
            (r.params[0].key.as_str(), r.params[0].value.as_str()),
            ("page", "2")
        );
        assert_eq!(r.headers.len(), 1);
        assert_eq!(
            (r.auth.kind.as_str(), r.auth.token.as_str()),
            ("bearer", "abc")
        );
        assert_eq!(
            (r.body_mode.as_str(), r.body.as_str()),
            ("json", "{\"name\": \"Ada\"}")
        );
    }

    #[test]
    fn curl_defaults_and_errors() {
        let r = parse_curl("curl example.com/x").unwrap();
        assert_eq!(
            (r.method.as_str(), r.url.as_str()),
            ("GET", "http://example.com/x")
        );
        let r = parse_curl("curl -u ada:pw -d a=1 https://x.test").unwrap();
        assert_eq!(r.method, "POST");
        assert_eq!(r.body_mode, "form-urlencoded");
        assert_eq!(
            (
                r.auth.kind.as_str(),
                r.auth.username.as_str(),
                r.auth.password.as_str()
            ),
            ("basic", "ada", "pw")
        );
        let r = parse_curl("curl -G -d q=1 https://x.test").unwrap();
        assert_eq!((r.method.as_str(), r.params[0].key.as_str()), ("GET", "q"));
        assert!(parse_curl("wget x").is_err());
        assert!(parse_curl("curl -H 'a: b'").is_err());
        assert!(parse_curl("curl 'https://x").is_err());
    }

    #[test]
    fn curl_form_and_json_flag() {
        let r = parse_curl("curl -F name=ada -F file=@a.png https://x.test").unwrap();
        assert_eq!(
            (r.method.as_str(), r.body_mode.as_str()),
            ("POST", "form-data")
        );
        assert_eq!(arr(r.extra.get("formData")).len(), 2);
        let r = parse_curl("curl --json '{\"a\":1}' https://x.test").unwrap();
        assert_eq!(r.body_mode, "json");
        assert!(r.headers.iter().any(|h| h.key == "Accept"));
    }

    const PM: &str = r#"{
      "info": {"name": "Users API", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
      "auth": {"type": "bearer", "bearer": [{"key": "token", "value": "{{token}}"}]},
      "item": [
        {"name": "List", "request": {"method": "get", "url": {"raw": "{{base}}/users?page=1", "query": [{"key": "page", "value": "1"}]}}},
        {"name": "Admin", "auth": {"type": "basic", "basic": [{"key": "username", "value": "root"}]}, "item": [
          {"name": "Nested", "item": [
            {"name": "Create", "event": [{"listen": "test", "script": {"exec": ["a", "b"]}}],
             "request": {"method": "POST", "header": [{"key": "X", "value": "1", "disabled": true}],
               "url": "{{base}}/users", "body": {"mode": "raw", "raw": "{\"a\":1}"}}}
          ]}
        ]},
        {"name": "Plain", "request": "https://x.test/p"}
      ]
    }"#;

    #[test]
    fn postman_import_keeps_folders_auth_and_scripts() {
        let c = parse_postman(PM).unwrap();
        assert_eq!(c.name, "Users API");
        let (f0, list) = &c.requests[0];
        assert_eq!(
            (f0.as_str(), list.method.as_str(), list.url.as_str()),
            ("", "GET", "{{base}}/users")
        );
        assert_eq!(list.params[0].key, "page");
        assert_eq!(list.auth.kind, "inherit");
        let (f1, create) = &c.requests[1];
        assert_eq!(f1, "Admin / Nested");
        assert_eq!(create.auth.kind, "basic");
        assert_eq!(create.post_script, "a\nb");
        assert_eq!(create.body_mode, "json");
        assert!(!create.headers[0].enabled);
        assert_eq!(c.requests[2].1.url, "https://x.test/p");
    }

    #[test]
    fn postman_rejects_other_files() {
        assert!(parse_postman("not json").is_err());
        assert!(parse_postman("{}").is_err());
        assert!(parse_postman(r#"{"info":{"name":"x","schema":"v1.0"},"item":[]}"#).is_err());
    }

    #[test]
    fn postman_export_round_trips() {
        let c = parse_postman(PM).unwrap();
        let top: Vec<RequestDoc> = c
            .requests
            .iter()
            .filter(|(f, _)| f.is_empty())
            .map(|(_, r)| r.clone())
            .collect();
        let nested: Vec<RequestDoc> = c
            .requests
            .iter()
            .filter(|(f, _)| !f.is_empty())
            .map(|(_, r)| r.clone())
            .collect();
        let out = export_postman(
            "Users API",
            &top,
            &[("Admin / Nested".into(), nested)],
            &std::collections::HashMap::new(),
        )
        .unwrap();
        let back = parse_postman(&out).unwrap();
        assert_eq!(back.requests.len(), 3);
        assert_eq!(back.requests[2].0, "Admin / Nested");
        assert_eq!(back.requests[2].1.post_script, "a\nb");
        assert_eq!(back.requests[0].1.params[0].value, "1");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert!(s(&v["info"], "schema").contains("v2.1.0"));
    }

    /// A Bruno collection, which the engine reads: a local collection has no auth or
    /// variables of its own, so they go onto the requests and into environments.
    #[test]
    fn a_bruno_collection_keeps_its_auth_and_variables_on_this_computer() {
        let c = parse_collection(include_str!(
            "../../server/api/rust/engine/tests/fixtures/import/bruno-export.json"
        ))
        .unwrap();
        assert_eq!((c.name.as_str(), c.requests.len()), ("Shop API", 6));
        let (folder, search) = &c.requests[5];
        assert_eq!(folder, "Account");
        assert_eq!(search.auth.token, "{{token}}");
        let names: Vec<&str> = c.environments.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Development", "Production"]);
        assert!(
            c.environments[0]
                .variables
                .iter()
                .any(|v| v.key == "region")
        );
        assert!(!c.notes.is_empty());

        let mut ws = crate::workspace::Workspace::default();
        ws.create_environment("Development");
        ws.import(c).unwrap();
        assert_eq!(ws.environments[1].name, "Development (2)");
        assert_eq!(ws.environments[1].variables[1].kind, "secret");
    }
}
