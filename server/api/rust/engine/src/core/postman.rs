//! Postman Collection v2.0 and v2.1 import and export (core/postman.go). The export
//! is built as an ordered tree so its layout matches encoding/json's struct order.

use super::model::{Auth, Collection, Example, FormField, Kv, Request};
use crate::spec::gojson::{self, J};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::HashMap;

// ----- the Postman file as it is read -----

/// A key/value row; the value may be a string, a number, a list or an object.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PmKv {
    key: String,
    value: Value,
    description: Value,
    disabled: bool,
    #[serde(rename = "type")]
    kind: String,
    src: Value,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PmAuth {
    #[serde(rename = "type")]
    kind: String,
    bearer: Vec<PmKv>,
    basic: Vec<PmKv>,
    apikey: Vec<PmKv>,
    oauth2: Vec<PmKv>,
    awsv4: Vec<PmKv>,
    digest: Vec<PmKv>,
    jwt: Vec<PmKv>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PmScript {
    exec: Value,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PmEvent {
    listen: String,
    script: PmScript,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PmUrl {
    raw: String,
    query: Vec<PmKv>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PmBody {
    mode: String,
    raw: String,
    urlencoded: Vec<PmKv>,
    formdata: Vec<PmKv>,
    graphql: Map<String, Value>,
    options: Map<String, Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PmRequest {
    method: String,
    header: Vec<PmKv>,
    url: Value,
    body: Option<PmBody>,
    auth: Option<PmAuth>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PmResponse {
    name: String,
    code: i64,
    header: Vec<PmKv>,
    body: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PmItem {
    name: String,
    item: Vec<PmItem>,
    /// Absent is a folder; present (even null) is a request.
    #[serde(deserialize_with = "present_value")]
    request: Option<Value>,
    response: Vec<PmResponse>,
    event: Vec<PmEvent>,
    auth: Option<PmAuth>,
}

/// Keeps a present JSON value, null included, as Some.
fn present_value<'de, D>(d: D) -> Result<Option<Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Value::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PmInfo {
    name: String,
    description: Value,
    schema: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PmCollection {
    info: PmInfo,
    item: Vec<PmItem>,
    variable: Vec<PmKv>,
    auth: Option<PmAuth>,
    event: Vec<PmEvent>,
}

/// The text of a value the way the Go code's str() reads it.
fn text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Object(m) => text(m.get("content").unwrap_or(&Value::Null)),
        Value::Array(a) => a.iter().map(text).collect::<Vec<_>>().join("\n"),
        other => gojson::marshal(other),
    }
}

fn kvs(input: &[PmKv]) -> Vec<Kv> {
    input
        .iter()
        .map(|k| Kv {
            key: k.key.clone(),
            value: text(&k.value),
            description: text(&k.description),
            enabled: !k.disabled,
        })
        .collect()
}

fn auth_field(kv: &[PmKv], key: &str) -> String {
    kv.iter()
        .find(|k| k.key == key)
        .map(|k| text(&k.value))
        .unwrap_or_default()
}

fn auth_from_pm(a: Option<&PmAuth>) -> Auth {
    let Some(a) = a else {
        return Auth {
            kind: "inherit".into(),
            ..Auth::default()
        };
    };
    let f = |list: &[PmKv], key: &str| auth_field(list, key);
    match a.kind.as_str() {
        "noauth" => Auth {
            kind: "none".into(),
            ..Auth::default()
        },
        "bearer" => Auth {
            kind: "bearer".into(),
            token: f(&a.bearer, "token"),
            ..Auth::default()
        },
        "basic" => Auth {
            kind: "basic".into(),
            username: f(&a.basic, "username"),
            password: f(&a.basic, "password"),
            ..Auth::default()
        },
        "apikey" => {
            let mut location = f(&a.apikey, "in");
            if location != "query" {
                location = "header".into();
            }
            Auth {
                kind: "apikey".into(),
                key: f(&a.apikey, "key"),
                value: f(&a.apikey, "value"),
                location,
                ..Auth::default()
            }
        }
        "oauth2" => {
            let mut grant = f(&a.oauth2, "grant_type");
            grant = match grant.as_str() {
                "client_credentials" | "password" => grant,
                "password_credentials" => "password".into(),
                _ => "manual".into(),
            };
            let mut auth = Auth {
                kind: "oauth2".into(),
                grant_type: grant,
                token: f(&a.oauth2, "accessToken"),
                token_url: f(&a.oauth2, "accessTokenUrl"),
                client_id: f(&a.oauth2, "clientId"),
                client_secret: f(&a.oauth2, "clientSecret"),
                scope: f(&a.oauth2, "scope"),
                username: f(&a.oauth2, "username"),
                password: f(&a.oauth2, "password"),
                ..Auth::default()
            };
            if f(&a.oauth2, "client_authentication") == "body" {
                auth.client_auth = "body".into();
            }
            auth
        }
        "awsv4" => Auth {
            kind: "awsv4".into(),
            access_key: f(&a.awsv4, "accessKey"),
            secret_key: f(&a.awsv4, "secretKey"),
            session_token: f(&a.awsv4, "sessionToken"),
            region: f(&a.awsv4, "region"),
            service: f(&a.awsv4, "service"),
            ..Auth::default()
        },
        "digest" => Auth {
            kind: "digest".into(),
            username: f(&a.digest, "username"),
            password: f(&a.digest, "password"),
            ..Auth::default()
        },
        "jwt" => Auth {
            kind: "jwt".into(),
            algorithm: f(&a.jwt, "algorithm"),
            secret: f(&a.jwt, "secret"),
            payload: f(&a.jwt, "payload"),
            header_prefix: f(&a.jwt, "headerPrefix"),
            ..Auth::default()
        },
        _ => Auth {
            kind: "inherit".into(),
            ..Auth::default()
        },
    }
}

/// The pre-request and test scripts: the last event for each listen name wins.
fn scripts(events: &[PmEvent]) -> (String, String) {
    let (mut pre, mut post) = (String::new(), String::new());
    for e in events {
        let code = text(&e.script.exec);
        match e.listen.as_str() {
            "prerequest" => pre = code,
            "test" => post = code,
            _ => {}
        }
    }
    (pre, post)
}

/// Reads a Postman Collection (v2.0 or v2.1) export.
pub fn parse_postman(data: &[u8]) -> Result<Collection, String> {
    let pc: PmCollection =
        serde_json::from_slice(data).map_err(|e| format!("not a Postman collection: {e}"))?;
    if pc.info.name.is_empty() && pc.item.is_empty() {
        return Err("not a Postman collection (no info.name or item)".into());
    }
    if !pc.info.schema.is_empty() && !pc.info.schema.contains("v2.") {
        return Err(
            "only Postman Collection v2.0 and v2.1 are supported; export again as v2.1".into(),
        );
    }
    let (pre, post) = scripts(&pc.event);
    let mut c = Collection {
        name: pc.info.name.clone(),
        description: text(&pc.info.description),
        variables: kvs(&pc.variable),
        auth: auth_from_pm(pc.auth.as_ref()),
        pre_script: pre,
        post_script: post,
        requests: Vec::new(),
    };
    if c.name.is_empty() {
        c.name = "Imported collection".into();
    }
    walk(&pc.item, "", pc.auth.as_ref(), true, &mut c.requests);
    Ok(c)
}

/// Walks the items. inherited is the auth of the enclosing folder (or the root);
/// root_auth is true when it is the collection's own auth, which requests use
/// through "inherit" rather than as a folder's auth.
fn walk(
    items: &[PmItem],
    folder: &str,
    inherited: Option<&PmAuth>,
    root_auth: bool,
    out: &mut Vec<Request>,
) {
    for it in items {
        let Some(request) = &it.request else {
            let sub = if folder.is_empty() {
                it.name.clone()
            } else {
                format!("{folder} / {}", it.name)
            };
            let (a, is_root) = match &it.auth {
                Some(own) => (Some(own), false),
                None => (inherited, root_auth),
            };
            walk(&it.item, &sub, a, is_root, out);
            continue;
        };
        let mut r = Request {
            folder: folder.to_string(),
            name: it.name.clone(),
            params: Vec::new(),
            headers: Vec::new(),
            form_data: Vec::new(),
            examples: Vec::new(),
            ..Request::default()
        };
        let pr: PmRequest = match request {
            Value::String(_) => PmRequest {
                method: "GET".into(),
                url: request.clone(),
                ..PmRequest::default()
            },
            Value::Null => PmRequest::default(),
            other => match serde_json::from_value(other.clone()) {
                Ok(pr) => pr,
                Err(_) => continue,
            },
        };
        r.method = pr.method.to_uppercase();
        if r.method.is_empty() {
            r.method = "GET".into();
        }
        let u: PmUrl = match &pr.url {
            Value::String(s) => PmUrl {
                raw: s.clone(),
                ..PmUrl::default()
            },
            v @ Value::Object(_) => serde_json::from_value(v.clone()).unwrap_or_default(),
            _ => PmUrl::default(),
        };
        // Query parameters live in the params table, not the URL.
        r.url = match u.raw.find('?') {
            Some(i) => u.raw[..i].to_string(),
            None => u.raw.clone(),
        };
        if !u.query.is_empty() {
            r.params = kvs(&u.query);
        } else if let Some(i) = u.raw.find('?') {
            for pair in u.raw[i + 1..].split('&') {
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                r.params.push(Kv {
                    key: k.into(),
                    value: v.into(),
                    description: String::new(),
                    enabled: true,
                });
            }
        }
        r.headers = kvs(&pr.header);
        r.body_mode = "none".into();
        if let Some(b) = &pr.body {
            match b.mode.as_str() {
                "raw" => {
                    r.body = b.raw.clone();
                    r.body_mode = "raw".into();
                    let language_json = b
                        .options
                        .get("raw")
                        .and_then(Value::as_object)
                        .is_some_and(|l| l.get("language").and_then(Value::as_str) == Some("json"));
                    let t = b.raw.trim();
                    if language_json || t.starts_with('{') || t.starts_with('[') {
                        r.body_mode = "json".into();
                    }
                }
                "urlencoded" => {
                    let parts: Vec<String> = b
                        .urlencoded
                        .iter()
                        .filter(|k| !k.disabled)
                        .map(|k| {
                            format!(
                                "{}={}",
                                super::curl::query_escape(&k.key),
                                super::curl::query_escape(&text(&k.value))
                            )
                        })
                        .collect();
                    r.body_mode = "form-urlencoded".into();
                    r.body = parts.join("&");
                }
                "formdata" => {
                    r.body_mode = "form-data".into();
                    for k in &b.formdata {
                        let mut f = FormField {
                            key: k.key.clone(),
                            value: text(&k.value),
                            enabled: !k.disabled,
                            kind: "text".into(),
                            ..FormField::default()
                        };
                        if k.kind == "file" {
                            // File contents aren't in the export; pick the file again after import.
                            f.kind = "file".into();
                            f.value = String::new();
                            f.file_name = text(&k.src);
                        }
                        r.form_data.push(f);
                    }
                }
                "graphql" => {
                    let query = b.graphql.get("query").cloned().unwrap_or(Value::Null);
                    let variables =
                        parse_maybe_json(b.graphql.get("variables").unwrap_or(&Value::Null));
                    r.body_mode = "graphql".into();
                    r.body = gojson::indent(&J::Obj(vec![
                        ("query".into(), gojson::from_value(&query)),
                        ("variables".into(), gojson::from_value(&variables)),
                    ]));
                }
                _ => {}
            }
        }
        // The request's own auth, then the folder's, then the collection's (when it is not the root).
        let mut a = pr.auth.as_ref().or(it.auth.as_ref());
        if a.is_none() && !root_auth {
            a = inherited;
        }
        r.auth = auth_from_pm(a);
        let (pre, post) = scripts(&it.event);
        r.pre_script = pre;
        r.post_script = post;
        for ex in &it.response {
            r.examples.push(Example {
                name: ex.name.clone(),
                status: ex.code,
                headers: kvs(&ex.header),
                body: ex.body.clone(),
            });
        }
        if r.name.is_empty() {
            r.name = format!("{} {}", r.method, r.url);
        }
        out.push(r);
    }
}

/// A JSON string holding JSON is read as that JSON; anything else stays a string.
fn parse_maybe_json(v: &Value) -> Value {
    match v {
        Value::String(s) => serde_json::from_str::<Value>(s).unwrap_or_else(|_| v.clone()),
        other => other.clone(),
    }
}

// ----- export -----

/// One key/value row as Postman writes it. The description is always written
/// once set (even empty); the file description is absent when unset.
fn pm_kv(
    key: &str,
    value: J,
    description: Option<J>,
    disabled: bool,
    kind: Option<&str>,
    src: Option<J>,
) -> J {
    let mut m = vec![
        ("key".to_string(), J::str(key)),
        ("value".to_string(), value),
    ];
    if let Some(d) = description {
        m.push(("description".into(), d));
    }
    if disabled {
        m.push(("disabled".into(), J::Bool(true)));
    }
    if let Some(t) = kind {
        m.push(("type".into(), J::str(t)));
    }
    if let Some(s) = src {
        m.push(("src".into(), s));
    }
    J::Obj(m)
}

fn kv_j(list: &[Kv]) -> J {
    J::Arr(
        list.iter()
            .map(|k| {
                pm_kv(
                    &k.key,
                    J::str(&k.value),
                    Some(J::str(&k.description)),
                    !k.enabled,
                    None,
                    None,
                )
            })
            .collect(),
    )
}

fn string_pairs(pairs: &[(&str, &str)]) -> J {
    J::Arr(
        pairs
            .iter()
            .map(|(k, v)| pm_kv(k, J::str(*v), None, false, Some("string"), None))
            .collect(),
    )
}

/// The Postman auth block, or None for auth that has no Postman form.
fn auth_to_pm(a: &Auth) -> Option<J> {
    let mut m = Vec::new();
    let kind = match a.kind.as_str() {
        "none" => "noauth",
        "bearer" => {
            m.push(("bearer".to_string(), string_pairs(&[("token", &a.token)])));
            "bearer"
        }
        "basic" => {
            m.push((
                "basic".to_string(),
                string_pairs(&[("username", &a.username), ("password", &a.password)]),
            ));
            "basic"
        }
        "apikey" => {
            m.push((
                "apikey".to_string(),
                string_pairs(&[("key", &a.key), ("value", &a.value), ("in", &a.location)]),
            ));
            "apikey"
        }
        "oauth2" => {
            let grant = if a.grant_type == "password" {
                "password_credentials"
            } else {
                a.grant_type.as_str()
            };
            m.push((
                "oauth2".to_string(),
                string_pairs(&[
                    ("grant_type", grant),
                    ("accessToken", &a.token),
                    ("accessTokenUrl", &a.token_url),
                    ("clientId", &a.client_id),
                    ("clientSecret", &a.client_secret),
                    ("scope", &a.scope),
                    ("username", &a.username),
                    ("password", &a.password),
                ]),
            ));
            "oauth2"
        }
        "awsv4" => {
            m.push((
                "awsv4".to_string(),
                string_pairs(&[
                    ("accessKey", &a.access_key),
                    ("secretKey", &a.secret_key),
                    ("sessionToken", &a.session_token),
                    ("region", &a.region),
                    ("service", &a.service),
                ]),
            ));
            "awsv4"
        }
        "digest" => {
            m.push((
                "digest".to_string(),
                string_pairs(&[("username", &a.username), ("password", &a.password)]),
            ));
            "digest"
        }
        "jwt" => {
            m.push((
                "jwt".to_string(),
                string_pairs(&[
                    ("algorithm", &a.algorithm),
                    ("secret", &a.secret),
                    ("payload", &a.payload),
                    ("headerPrefix", &a.header_prefix),
                ]),
            ));
            "jwt"
        }
        _ => return None,
    };
    let mut out = vec![("type".to_string(), J::str(kind))];
    out.extend(m);
    Some(J::Obj(out))
}

fn events_to_pm(pre: &str, post: &str) -> Vec<J> {
    let mut out = Vec::new();
    for (listen, code) in [("prerequest", pre), ("test", post)] {
        if code.trim().is_empty() {
            continue;
        }
        let lines = J::Arr(code.split('\n').map(J::str).collect());
        out.push(J::Obj(vec![
            ("listen".into(), J::str(listen)),
            (
                "script".into(),
                J::Obj(vec![
                    ("exec".into(), lines),
                    ("type".into(), J::str("text/javascript")),
                ]),
            ),
        ]));
    }
    out
}

/// One node of the folder tree built from the requests.
struct Node {
    name: String,
    leaf: Option<J>,
    children: HashMap<String, usize>,
    order: Vec<String>,
}

/// Writes c as a Postman Collection v2.1, which has no WebSocket requests, indented as encoding/json.MarshalIndent does.
pub fn export_postman(c: &Collection) -> String {
    let mut root_items = Vec::new();
    let mut fields = vec![(
        "info".to_string(),
        J::Obj(vec![
            ("name".into(), J::str(&c.name)),
            ("description".into(), J::str(&c.description)),
            (
                "schema".into(),
                J::str("https://schema.getpostman.com/json/collection/v2.1.0/collection.json"),
            ),
        ]),
    )];
    let mut arena = vec![Node {
        name: String::new(),
        leaf: None,
        children: HashMap::new(),
        order: Vec::new(),
    }];
    // Folders "A / B" become nested folders.
    fn folder_node(arena: &mut Vec<Node>, path: &str) -> usize {
        let mut n = 0;
        if path.is_empty() {
            return n;
        }
        for part in path.split(" / ") {
            let existing = arena[n].children.get(part).copied();
            n = match existing {
                Some(child) => child,
                None => {
                    arena.push(Node {
                        name: part.to_string(),
                        leaf: None,
                        children: HashMap::new(),
                        order: Vec::new(),
                    });
                    let child = arena.len() - 1;
                    arena[n].children.insert(part.to_string(), child);
                    arena[n].order.push(format!("f:{part}"));
                    child
                }
            };
        }
        n
    }
    let http = c.requests.iter().filter(|r| !r.is_websocket());
    for (i, r) in http.enumerate() {
        let item = request_item(r);
        let parent = folder_node(&mut arena, &r.folder);
        let key = format!("r:{i}");
        arena.push(Node {
            name: String::new(),
            leaf: Some(item),
            children: HashMap::new(),
            order: Vec::new(),
        });
        let leaf = arena.len() - 1;
        arena[parent].children.insert(key.clone(), leaf);
        arena[parent].order.push(key);
    }
    fn build(arena: &[Node], n: usize) -> Vec<J> {
        let mut out = Vec::new();
        for k in &arena[n].order {
            if let Some(name) = k.strip_prefix("f:") {
                let child = arena[n].children[name];
                let items = build(arena, child);
                let mut folder = vec![("name".to_string(), J::str(&arena[child].name))];
                if !items.is_empty() {
                    folder.push(("item".into(), J::Arr(items)));
                }
                out.push(J::Obj(folder));
            } else {
                out.push(arena[arena[n].children[k]].leaf.clone().unwrap_or(J::Null));
            }
        }
        out
    }
    root_items.extend(build(&arena, 0));
    fields.push(("item".into(), J::Arr(root_items)));
    if !c.variables.is_empty() {
        fields.push((
            "variable".into(),
            J::Arr(
                c.variables
                    .iter()
                    .map(|k| {
                        pm_kv(
                            &k.key,
                            J::str(&k.value),
                            Some(J::str(&k.description)),
                            !k.enabled,
                            None,
                            None,
                        )
                    })
                    .collect(),
            ),
        ));
    }
    if let Some(a) = auth_to_pm(&c.auth) {
        fields.push(("auth".into(), a));
    }
    let events = events_to_pm(&c.pre_script, &c.post_script);
    if !events.is_empty() {
        fields.push(("event".into(), J::Arr(events)));
    }
    gojson::indent(&J::Obj(fields))
}

/// The Postman item for one request, as the marshalled JSON tree.
fn request_item(r: &Request) -> J {
    let mut raw = r.url.clone();
    let query: Vec<String> = r
        .params
        .iter()
        .filter(|p| p.enabled)
        .map(|p| format!("{}={}", p.key, p.value))
        .collect();
    if !query.is_empty() {
        raw.push('?');
        raw.push_str(&query.join("&"));
    }
    let mut req = vec![
        ("method".to_string(), J::str(&r.method)),
        ("header".to_string(), kv_j(&r.headers)),
    ];
    let mut url = vec![("raw".to_string(), J::str(&raw))];
    if !r.params.is_empty() {
        url.push(("query".into(), kv_j(&r.params)));
    }
    req.push(("url".into(), J::Obj(url)));
    if let Some(body) = body_to_pm(r) {
        req.push(("body".into(), body));
    }
    if let Some(a) = auth_to_pm(&r.auth) {
        req.push(("auth".into(), a));
    }
    let mut item = vec![
        ("name".to_string(), J::str(&r.name)),
        ("request".to_string(), J::Obj(req)),
    ];
    let events = events_to_pm(&r.pre_script, &r.post_script);
    if !r.examples.is_empty() {
        let responses = r
            .examples
            .iter()
            .map(|ex| {
                J::Obj(vec![
                    ("name".into(), J::str(&ex.name)),
                    ("code".into(), J::int(ex.status)),
                    ("header".into(), kv_j(&ex.headers)),
                    ("body".into(), J::str(&ex.body)),
                ])
            })
            .collect();
        item.push(("response".into(), J::Arr(responses)));
    }
    if !events.is_empty() {
        item.push(("event".into(), J::Arr(events)));
    }
    J::Obj(item)
}

fn body_to_pm(r: &Request) -> Option<J> {
    match r.body_mode.as_str() {
        "json" | "raw" => {
            let mut m = vec![("mode".to_string(), J::str("raw"))];
            if !r.body.is_empty() {
                m.push(("raw".into(), J::str(&r.body)));
            }
            if r.body_mode == "json" {
                m.push((
                    "options".into(),
                    J::Obj(vec![(
                        "raw".into(),
                        J::Obj(vec![("language".into(), J::str("json"))]),
                    )]),
                ));
            }
            Some(J::Obj(m))
        }
        "form-urlencoded" => {
            let mut pairs: Vec<(String, String)> = parse_query(&r.body);
            pairs.sort_by(|a, b| a.0.cmp(&b.0));
            let mut m = vec![("mode".to_string(), J::str("urlencoded"))];
            if !pairs.is_empty() {
                m.push((
                    "urlencoded".into(),
                    J::Arr(
                        pairs
                            .iter()
                            .map(|(k, v)| pm_kv(k, J::str(v), None, false, None, None))
                            .collect(),
                    ),
                ));
            }
            Some(J::Obj(m))
        }
        "form-data" => {
            let mut m = vec![("mode".to_string(), J::str("formdata"))];
            if !r.form_data.is_empty() {
                let fd = r
                    .form_data
                    .iter()
                    .map(|f| {
                        if f.kind == "file" {
                            pm_kv(
                                &f.key,
                                J::Null,
                                None,
                                !f.enabled,
                                Some("file"),
                                Some(J::str(&f.file_name)),
                            )
                        } else {
                            pm_kv(
                                &f.key,
                                J::str(&f.value),
                                None,
                                !f.enabled,
                                Some("text"),
                                None,
                            )
                        }
                    })
                    .collect();
                m.push(("formdata".into(), J::Arr(fd)));
            }
            Some(J::Obj(m))
        }
        "graphql" => {
            let g: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
            let query = g.get("query").cloned().unwrap_or(Value::Null);
            let vars = g.get("variables").cloned().unwrap_or(Value::Null);
            Some(J::Obj(vec![
                ("mode".into(), J::str("graphql")),
                (
                    "graphql".into(),
                    J::Obj(vec![
                        ("query".into(), gojson::from_value(&query)),
                        ("variables".into(), J::str(gojson::marshal(&vars))),
                    ]),
                ),
            ]))
        }
        _ => None,
    }
}

/// url.ParseQuery: pairs with a bad escape are skipped.
fn parse_query(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for pair in s.split('&') {
        if pair.is_empty() || pair.contains(';') {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let (Some(k), Some(v)) = (unescape(k), unescape(v)) else {
            continue;
        };
        out.push((k, v));
    }
    out
}

/// url.QueryUnescape; None for a bad escape.
fn unescape(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = s.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}
