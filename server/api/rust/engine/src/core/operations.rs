//! The design editor's operations, version bumps, docs, mock answers and the resource
//! template (core/core.go). Documents are kept as JSON; the spec module reads them.

use crate::spec::gojson;
use crate::spec::{self, Field, Operation, Param, ResponseInfo, Spec};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;

/// The first sentence of a description, for the catalog.
pub fn first_sentence(s: &str) -> String {
    let s = s.trim();
    let bytes = s.as_bytes();
    if let Some(i) = bytes.iter().position(|&b| b == b'.' || b == b'\n')
        && i > 0
        && i < 120
    {
        return String::from_utf8_lossy(&bytes[..i]).into_owned();
    }
    if bytes.len() > 120 {
        // Go cuts bytes, not characters; the lossy text matches what JSON writes.
        return format!("{}…", String::from_utf8_lossy(&bytes[..117]));
    }
    s.to_string()
}

/// "1.2" becomes "v1.2"; empty is v1.0.0.
pub fn normalize_version(v: &str) -> String {
    let v = v.trim();
    if v.is_empty() {
        return "v1.0.0".into();
    }
    if v.starts_with('v') {
        v.to_string()
    } else {
        format!("v{v}")
    }
}

/// One change between two versions, as far as the bump needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangeFlag {
    pub kind: String,
    pub breaking: bool,
}

/// Suggests the next version: major for breaking changes, minor for additions,
/// patch otherwise.
pub fn bump(version: &str, changes: &[ChangeFlag]) -> String {
    let v = version.strip_prefix('v').unwrap_or(version);
    let mut parts: Vec<&str> = v.splitn(3, '.').collect();
    while parts.len() < 3 {
        parts.push("0");
    }
    let mut n = [0i64; 3];
    for (i, s) in parts.iter().enumerate() {
        let head = s.split('-').next().unwrap_or("");
        n[i] = head.parse::<i64>().unwrap_or(0);
    }
    let breaking = changes.iter().any(|c| c.breaking);
    let added = changes.iter().any(|c| c.kind == "added");
    if breaking {
        n = [n[0] + 1, 0, 0];
    } else if added {
        n = [n[0], n[1] + 1, 0];
    } else {
        n[2] += 1;
    }
    format!("v{}.{}.{}", n[0], n[1], n[2])
}

/// A new document with the resource template (/items) added.
pub fn add_resource_template(doc: &mut Value) {
    let item = json!({
        "type": "object",
        "properties": {
            "id": {"type": "string", "example": "itm_123"},
            "name": {"type": "string", "example": "First item"},
            "created_at": {"type": "string", "format": "date-time"},
        },
    });
    let item_ref = json!({"$ref": "#/components/schemas/Item"});
    let ok = |desc: &str, schema: Value| json!({"200": {"description": desc, "content": {"application/json": {"schema": schema}}}});
    let body = json!({
        "required": true,
        "content": {"application/json": {"schema": {
            "type": "object",
            "properties": {"name": {"type": "string"}},
            "required": ["name"],
        }}},
    });
    let id_param =
        json!([{"name": "id", "in": "path", "required": true, "schema": {"type": "string"}}]);
    doc["components"] = json!({"schemas": {"Item": item}});
    doc["tags"] = json!([{"name": "Items"}]);
    let paths = doc
        .as_object_mut()
        .map(|o| o.entry("paths").or_insert_with(|| json!({})));
    let Some(paths) = paths.and_then(Value::as_object_mut) else {
        return;
    };
    paths.insert(
        "/items".into(),
        json!({
            "get": {"tags": ["Items"], "operationId": "listItems", "summary": "List items",
                "responses": ok("Items", json!({"type": "array", "items": item}))},
            "post": {"tags": ["Items"], "operationId": "createItem", "summary": "Create an item",
                "requestBody": body, "responses": ok("Created", item_ref.clone())},
        }),
    );
    paths.insert(
        "/items/{id}".into(),
        json!({
            "parameters": id_param,
            "get": {"tags": ["Items"], "operationId": "getItem", "summary": "Retrieve an item",
                "responses": ok("The item", item_ref.clone())},
            "delete": {"tags": ["Items"], "operationId": "deleteItem", "summary": "Delete an item",
                "responses": ok("Deleted", item_ref)},
        }),
    );
}

/// A saved request generated for one operation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewRequest {
    pub folder: String,
    pub name: String,
    pub method: String,
    pub url: String,
    pub params: Vec<Map<String, Value>>,
    pub headers: Vec<Map<String, Value>>,
    #[serde(rename = "bodyMode")]
    pub body_mode: String,
    pub body: String,
    #[serde(rename = "operationKey")]
    pub operation_key: String,
    pub sort: i64,
}

/// {id} becomes {{id}}, as the Go regexp replace does.
fn double_braces(path: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\{([^}]+)\}").expect("regex"));
    re.replace_all(path, "{{$1}}").into_owned()
}

/// A request for every operation not in existing.
pub fn requests_for(doc: &Spec, existing: &HashSet<String>, url_prefix: &str) -> Vec<NewRequest> {
    let mut out = Vec::new();
    for (i, op) in spec::operations(doc).into_iter().enumerate() {
        if existing.contains(&op.key) {
            continue;
        }
        let Ok((o, _)) = spec::find(doc, &op.key) else {
            continue;
        };
        let body = spec::request_example(doc, o);
        let mut mode = "none";
        let mut headers = vec![kv_map("Accept", "application/json", true)];
        if !body.is_empty() {
            mode = "json";
            headers.insert(0, kv_map("Content-Type", "application/json", true));
        }
        let mut params = Vec::new();
        for p in o
            .get("parameters")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(p) = doc.resolve(p) else {
                continue;
            };
            if p.get("in").and_then(Value::as_str) == Some("query") {
                let mut m = Map::new();
                m.insert(
                    "key".into(),
                    json!(p.get("name").and_then(Value::as_str).unwrap_or("")),
                );
                m.insert("value".into(), json!(""));
                m.insert(
                    "description".into(),
                    json!(p.get("description").and_then(Value::as_str).unwrap_or("")),
                );
                m.insert("enabled".into(), json!(false));
                params.push(m);
            }
        }
        out.push(NewRequest {
            folder: op.tag.clone(),
            name: request_name(&op),
            method: op.method.clone(),
            url: format!("{}{}", url_prefix, double_braces(&op.path)),
            params,
            headers,
            body_mode: mode.into(),
            body,
            operation_key: op.key.clone(),
            sort: i as i64,
        });
    }
    out
}

/// What the saved request of an endpoint is called until someone names it.
fn request_name(op: &Operation) -> String {
    if op.summary.is_empty() {
        op.key.clone()
    } else {
        op.summary.clone()
    }
}

/// An endpoint whose saved request is to be called something else.
#[derive(Debug, PartialEq, Serialize)]
pub struct Renamed {
    /// The endpoint's key now.
    pub key: String,
    pub from: String,
    pub to: String,
}

/// The endpoints whose name differs between two states of a document. `moved` is one that also
/// has another key now: its old and its new one.
pub fn renamed(before: &Spec, after: &Spec, moved: Option<(&str, &str)>) -> Vec<Renamed> {
    let old: HashMap<String, String> = spec::operations(before)
        .iter()
        .map(|op| {
            let key = match moved {
                Some((was, is)) if was == op.key => is,
                _ => &op.key,
            };
            (key.to_string(), request_name(op))
        })
        .collect();
    spec::operations(after)
        .iter()
        .filter_map(|op| {
            let (from, to) = (old.get(&op.key)?.clone(), request_name(op));
            (from != to).then(|| Renamed {
                key: op.key.clone(),
                from,
                to,
            })
        })
        .collect()
}

fn kv_map(key: &str, value: &str, enabled: bool) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("key".into(), json!(key));
    m.insert("value".into(), json!(value));
    m.insert("enabled".into(), json!(enabled));
    m
}

/// One operation for the design editor, with the fields new since the published
/// version marked.
pub fn operation_detail(
    draft: &Spec,
    published: Option<&Spec>,
    key: &str,
) -> Result<Value, String> {
    let (op, item) = spec::find(draft, key)?;
    let mut fields = spec::fields(draft, op);
    let mut is_new_op = false;
    if let Some(p) = published {
        match spec::find(p, key) {
            Ok((pub_op, _)) => {
                let published_fields = spec::fields(p, pub_op);
                spec::mark_new(&mut fields, Some(&published_fields));
            }
            Err(_) => is_new_op = true,
        }
    }
    let (method, path) = spec::split_key(key).unwrap_or_default();
    let summary = op.get("summary").and_then(Value::as_str).unwrap_or("");
    let description = op.get("description").and_then(Value::as_str).unwrap_or("");
    let operation_id = op.get("operationId").and_then(Value::as_str).unwrap_or("");
    let mut m = Map::new();
    m.insert("key".into(), json!(key));
    m.insert("method".into(), json!(method));
    m.insert("path".into(), json!(path));
    m.insert("summary".into(), json!(summary));
    m.insert("description".into(), json!(description));
    m.insert("operationId".into(), json!(operation_id));
    m.insert(
        "fields".into(),
        serde_json::to_value(&fields).map_err(|e| e.to_string())?,
    );
    m.insert(
        "params".into(),
        serde_json::to_value(spec::params(draft, op, Some(item))).map_err(|e| e.to_string())?,
    );
    m.insert("contentType".into(), json!("application/json"));
    m.insert("new".into(), json!(is_new_op));
    m.insert(
        "responses".into(),
        serde_json::to_value(spec::responses(draft, op)).map_err(|e| e.to_string())?,
    );
    Ok(Value::Object(m))
}

/// One operation in the docs: its summary fields, parameters, fields, example,
/// responses and code samples.
#[derive(Debug, Clone, Serialize)]
pub struct OpDoc {
    #[serde(flatten)]
    pub operation: Operation,
    pub params: Vec<Param>,
    pub fields: Vec<Field>,
    #[serde(rename = "requestExample")]
    pub request_example: String,
    pub responses: Vec<ResponseInfo>,
    pub samples: BTreeMap<String, String>,
}

/// Documents every operation, with code samples.
pub fn doc_operations(doc: &Spec) -> Vec<OpDoc> {
    let base = spec::base_url(doc);
    let mut out = Vec::new();
    for o in spec::operations(doc) {
        let Ok((op, item)) = spec::find(doc, &o.key) else {
            continue;
        };
        out.push(OpDoc {
            params: spec::params(doc, op, Some(item)),
            fields: spec::fields(doc, op),
            request_example: spec::request_example(doc, op),
            responses: spec::responses(doc, op),
            samples: spec::samples(doc, &base, &o.method, &o.path, op),
            operation: o,
        });
    }
    out
}

/// What a mock server answers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MockResponse {
    pub status: i64,
    #[serde(rename = "contentType")]
    pub content_type: String,
    pub body: String,
}

/// An RFC 9457 problem response.
pub fn problem(status: i64, title: &str, detail: &str) -> MockResponse {
    let b = gojson::marshal(&json!({"title": title, "status": status, "detail": detail}));
    MockResponse {
        status,
        content_type: "application/problem+json".into(),
        body: format!("{b}\n"),
    }
}

/// The error a mock server answers error_rate percent of its calls with, when it is this call's
/// turn.
pub fn injected_error(error_rate: i64) -> Option<MockResponse> {
    (rand::random_range(0..100) < error_rate).then(|| {
        problem(
            500,
            "Injected error",
            &format!("This mock server returns errors for {error_rate}% of calls."),
        )
    })
}

struct Route {
    re: Regex,
    names: Vec<String>,
    path: String,
    params: usize,
}

fn routes_for(doc: &Spec) -> Vec<Route> {
    static PARAM: OnceLock<Regex> = OnceLock::new();
    let param = PARAM.get_or_init(|| Regex::new(r"\{([^}]+)\}").expect("regex"));
    let mut out = Vec::new();
    let Some(paths) = doc.root().get("paths").and_then(Value::as_object) else {
        return out;
    };
    for path in paths.keys() {
        let mut names = Vec::new();
        let mut segs: Vec<String> = Vec::new();
        for seg in path.trim_matches('/').split('/') {
            match param.captures(seg) {
                Some(m) if m.get(0).is_some_and(|x| x.as_str() == seg) => {
                    names.push(m[1].to_string());
                    segs.push("([^/]+)".into());
                }
                _ => segs.push(regex::escape(seg)),
            }
        }
        let pattern = format!("^/{}/?$", segs.join("/"));
        if let Ok(re) = Regex::new(&pattern) {
            let params = names.len();
            out.push(Route {
                re,
                names,
                path: path.clone(),
                params,
            });
        }
    }
    // Literal paths win. Go sorts these without a tie-break; ours is by path.
    out.sort_by(|a, b| a.params.cmp(&b.params).then_with(|| a.path.cmp(&b.path)));
    out
}

/// Answers method path from the spec's examples. Prefer "code=402" picks a
/// documented response; path ids and request fields are echoed back.
pub fn mock_answer(
    doc: &Spec,
    method: &str,
    path: &str,
    prefer: &str,
    req_body: Option<&str>,
) -> MockResponse {
    let mut matched: Option<(String, &Value)> = None;
    let mut path_vals: BTreeMap<String, String> = BTreeMap::new();
    for rt in routes_for(doc) {
        let Some(m) = rt.re.captures(path) else {
            continue;
        };
        let item = doc
            .root()
            .get("paths")
            .and_then(|p| p.get(rt.path.as_str()))
            .and_then(|i| doc.resolve(i));
        let Some(item) = item else {
            continue;
        };
        let Some(op) = spec::path_item_operation(item, method) else {
            return problem(
                405,
                "Method not allowed",
                &format!("{method} isn't defined for {}", rt.path),
            );
        };
        for (i, n) in rt.names.iter().enumerate() {
            path_vals.insert(n.clone(), m[i + 1].to_string());
        }
        matched = Some((rt.path.clone(), op));
        break;
    }
    let Some((_, op)) = matched else {
        return problem(
            404,
            "No such endpoint",
            &format!("{path} isn't in the spec"),
        );
    };
    let want = prefer.strip_prefix("code=").unwrap_or("");
    let mut codes: Vec<String> = op
        .get("responses")
        .and_then(Value::as_object)
        .map(|r| r.keys().cloned().collect())
        .unwrap_or_default();
    codes.sort();
    let mut chosen = String::new();
    for c in &codes {
        if (!want.is_empty() && c == want) || (want.is_empty() && c.starts_with('2')) {
            chosen = c.clone();
            break;
        }
    }
    if chosen.is_empty()
        && let Some(first) = codes.first()
    {
        chosen = first.clone();
    }
    let mut status: i64 = chosen.parse().unwrap_or(0);
    if status == 0 {
        status = 200;
    }
    let resp = op
        .get("responses")
        .and_then(|r| r.get(chosen.as_str()))
        .and_then(|r| doc.resolve(r));
    let mut body = resp
        .map(|r| spec::response_example(doc, r))
        .unwrap_or_default();
    if body.starts_with('{')
        && let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(&body)
    {
        if let Some(id) = path_vals.get("id")
            && obj.contains_key("id")
        {
            obj.insert("id".into(), json!(id));
        }
        let mutating = matches!(method, "POST" | "PUT" | "PATCH");
        if status < 300
            && mutating
            && let Some(raw) = req_body
            && let Ok(Value::Object(input)) = serde_json::from_str::<Value>(raw)
        {
            for (k, v) in &input {
                if obj.contains_key(k) {
                    obj.insert(k.clone(), v.clone());
                }
            }
            if input.get("capture").and_then(Value::as_bool) == Some(false)
                && obj.contains_key("captured")
            {
                obj.insert("captured".into(), json!(false));
                obj.insert("status".into(), json!("requires_capture"));
                obj.insert("amount_captured".into(), json!(0));
            }
        }
        let schema = resp
            .and_then(|r| r.get("content"))
            .and_then(|c| c.get("application/json"))
            .and_then(|mt| mt.get("schema"))
            .and_then(|s| doc.resolve(s));
        body = spec::ordered_json(doc, &Value::Object(obj), schema);
    }
    let mut content_type = "application/json".to_string();
    if let Some(content) = resp
        .and_then(|r| r.get("content"))
        .and_then(Value::as_object)
        && let Some(first) = content.keys().min()
    {
        content_type = first.clone();
    }
    MockResponse {
        status,
        content_type,
        body,
    }
}

/// A design-editor save: the new summary, description, fields and method and path.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct OperationEdit {
    pub key: String,
    pub method: String,
    pub path: String,
    pub summary: String,
    pub description: String,
    /// None when the field list is absent; Some(empty) clears the request body.
    pub fields: Option<Vec<Field>>,
}

/// Why an edit failed, with the HTTP status it should fail with.
#[derive(Debug, Clone, PartialEq)]
pub struct EditError {
    pub status: u16,
    pub msg: String,
}

/// Applies an edit to doc and returns the operation's key (which changes when the
/// method or path does).
pub fn update_operation(doc: &mut Spec, input: &OperationEdit) -> Result<String, EditError> {
    let (oldm, oldp) = spec::split_key(&input.key).unwrap_or_default();
    {
        let (op, _) = spec::find(doc, &input.key).map_err(|msg| EditError { status: 404, msg })?;
        let _ = op;
    }
    let op_mut = spec::operation_mut(doc, &input.key).ok_or_else(|| EditError {
        status: 404,
        msg: format!("unknown operation {:?}", input.key),
    })?;
    if let Some(obj) = op_mut.as_object_mut() {
        obj.insert("summary".into(), json!(input.summary.trim()));
        obj.insert("description".into(), json!(input.description.trim()));
    }
    if let Some(fields) = &input.fields {
        if fields.is_empty() {
            // The desktop app sends the list with every edit. An upload, or a body that is an
            // array, has none and stays.
            let shown =
                spec::find(doc, &input.key).is_ok_and(|(op, _)| !spec::fields(doc, op).is_empty());
            if shown {
                spec::clear_fields(doc, &input.key);
            }
        } else {
            spec::set_fields(doc, &input.key, fields)
                .map_err(|msg| EditError { status: 400, msg })?;
        }
    }
    let new_method = input.method.trim().to_uppercase();
    let new_path = input.path.trim().to_string();
    let mut new_key = input.key.clone();
    if !new_method.is_empty() && !new_path.is_empty() && (new_method != oldm || new_path != oldp) {
        if !new_path.starts_with('/') {
            return Err(EditError {
                status: 400,
                msg: "Paths start with /".into(),
            });
        }
        let target_key = spec::op_key(&new_method, &new_path);
        if spec::find(doc, &target_key).is_ok() {
            return Err(EditError {
                status: 409,
                msg: format!("{new_method} {new_path} already exists"),
            });
        }
        // Take the operation out of its old place, then put it under the new method and path.
        let moved = take_operation(doc, &input.key).ok_or_else(|| EditError {
            status: 404,
            msg: "unknown operation".into(),
        })?;
        let paths = doc
            .root_mut()
            .get_mut("paths")
            .and_then(Value::as_object_mut);
        if let Some(paths) = paths {
            let entry = paths.entry(new_path.clone()).or_insert_with(|| json!({}));
            if let Some(item) = entry.as_object_mut() {
                if FIXED.contains(&new_method.as_str()) {
                    item.insert(new_method.to_lowercase(), moved);
                } else {
                    let extra = item
                        .entry("additionalOperations")
                        .or_insert_with(|| json!({}));
                    if let Some(extra) = extra.as_object_mut() {
                        extra.insert(new_method.clone(), moved);
                    }
                }
            }
        }
        new_key = target_key;
    }
    if let Err(msg) = spec::validate_spec(doc) {
        return Err(EditError {
            status: 400,
            msg: format!("That change makes the spec invalid: {msg}"),
        });
    }
    Ok(new_key)
}

const FIXED: [&str; 9] = [
    "CONNECT", "DELETE", "GET", "HEAD", "OPTIONS", "PATCH", "POST", "PUT", "TRACE",
];

/// Removes an operation from its path item and returns it. An item with no
/// operations left is removed with its path.
fn take_operation(doc: &mut Spec, key: &str) -> Option<Value> {
    let (method, path) = spec::split_key(key)?;
    let paths = doc.root_mut().get_mut("paths")?.as_object_mut()?;
    let item = paths.get_mut(&path)?.as_object_mut()?;
    let moved = if FIXED.contains(&method.as_str()) {
        item.remove(&method.to_lowercase())
    } else {
        let extra = item.get_mut("additionalOperations")?.as_object_mut()?;
        extra.remove(&method)
    }?;
    let has_ops = item.iter().any(|(k, v)| {
        FIXED.contains(&k.to_uppercase().as_str()) && !v.is_null()
            || (k == "additionalOperations" && v.as_object().is_some_and(|m| !m.is_empty()))
    });
    if !has_ops {
        paths.remove(&path);
    }
    Some(moved)
}
