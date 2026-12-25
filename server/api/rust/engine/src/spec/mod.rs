//! OpenAPI logic ported from the Go server (#802): parsing (YAML or JSON,
//! OpenAPI 3.x and Swagger 2.0), operations, request-body fields, examples,
//! responses, parameters and code samples.
//!
//! Not ported here: Lint (vacuum) and change detection (oasdiff). They stay in Go
//! until a follow-up issue decides how to port them.
//!
//! Where Go's result depends on map iteration order, this port uses a fixed order
//! instead: the several examples or media types of a response (sorted by name, Go
//! picks at random), and the route for a mock request when two paths have the same
//! number of parameters (sorted by path). These are not parity bugs: Go's output
//! there is not stable from run to run.
//!
//! A document is kept as a serde_json Value. Local $ref pointers are followed when
//! read, as kin-openapi does, and are never inlined into the document.

pub mod gojson;
pub mod marshal;
mod parse;
mod samples;
#[cfg(feature = "native")]
pub mod sidecar;
mod swagger;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// One change between two documents, as oasdiff reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub kind: String,
    pub text: String,
    pub operation: String,
    pub breaking: bool,
}

pub use parse::validate as validate_spec;
pub use parse::{blank, parse};
pub use samples::samples;

/// Methods of a path item, as kin-openapi lists them (upper case).
const FIXED_METHODS: [&str; 9] = [
    "CONNECT", "DELETE", "GET", "HEAD", "OPTIONS", "PATCH", "POST", "PUT", "TRACE",
];

/// A parsed document. Local $ref pointers resolve against the root.
#[derive(Debug, Clone)]
pub struct Spec {
    root: Value,
}

impl Spec {
    pub fn new(root: Value) -> Spec {
        Spec { root }
    }

    pub fn root(&self) -> &Value {
        &self.root
    }

    pub fn root_mut(&mut self) -> &mut Value {
        &mut self.root
    }

    /// Follows local $ref pointers. None when a reference does not resolve.
    pub fn resolve<'a>(&'a self, v: &'a Value) -> Option<&'a Value> {
        let mut cur = v;
        for _ in 0..32 {
            let Some(r) = cur.get("$ref").and_then(Value::as_str) else {
                return Some(cur);
            };
            cur = self.root.pointer(r.strip_prefix('#')?)?;
        }
        None
    }
}

/// A value under key, treating JSON null as absent (as a nil pointer in Go).
pub(crate) fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|x| !x.is_null())
}

pub fn str_of(v: &Value, key: &str) -> String {
    get(v, key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn bool_of(v: &Value, key: &str) -> bool {
    get(v, key).and_then(Value::as_bool).unwrap_or(false)
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// "POST /v2/charges"
pub fn op_key(method: &str, path: &str) -> String {
    format!("{} {}", method.to_uppercase(), path)
}

/// Splits "POST /v2/charges" into the upper-case method and the path.
pub fn split_key(key: &str) -> Option<(String, String)> {
    let (m, p) = key.split_once(' ')?;
    Some((m.to_uppercase(), p.to_string()))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Operation {
    pub key: String,
    pub method: String,
    pub path: String,
    pub summary: String,
    pub description: String,
    #[serde(rename = "operationId")]
    pub operation_id: String,
    pub tag: String,
    pub deprecated: bool,
}

/// The operations of a path item: fixed methods, then additionalOperations.
fn path_item_operations(item: &Value) -> Vec<(String, &Value)> {
    let mut out = Vec::new();
    for m in [
        "connect", "delete", "get", "head", "options", "patch", "post", "put", "trace",
    ] {
        if let Some(op) = get(item, m).filter(|o| o.is_object()) {
            out.push((m.to_uppercase(), op));
        }
    }
    if let Some(extra) = get(item, "additionalOperations").and_then(Value::as_object) {
        let mut names: Vec<&String> = extra.keys().collect();
        names.sort();
        for m in names {
            if FIXED_METHODS.contains(&m.as_str()) {
                continue;
            }
            if let Some(op) = extra.get(m).filter(|o| o.is_object()) {
                out.push((m.to_uppercase(), op));
            }
        }
    }
    out
}

fn method_rank(method: &str) -> u8 {
    match method {
        "POST" => 0,
        "GET" => 1,
        "PUT" => 2,
        "PATCH" => 3,
        "DELETE" => 4,
        "HEAD" => 5,
        "OPTIONS" => 6,
        _ => 0,
    }
}

/// Lists operations grouped by first tag, in a stable order.
pub fn operations(spec: &Spec) -> Vec<Operation> {
    let root = spec.root();
    let mut out = Vec::new();
    let Some(paths) = get(root, "paths").and_then(Value::as_object) else {
        return out;
    };
    let mut rank: HashMap<String, usize> = HashMap::new();
    if let Some(tags) = get(root, "tags").and_then(Value::as_array) {
        for (i, t) in tags.iter().enumerate() {
            if let Some(name) = get(t, "name").and_then(Value::as_str) {
                rank.insert(name.to_string(), i);
            }
        }
    }
    for (path, item) in paths {
        let Some(item) = spec.resolve(item) else {
            continue;
        };
        for (method, op) in path_item_operations(item) {
            let tag = get(op, "tags")
                .and_then(Value::as_array)
                .and_then(|t| t.first())
                .and_then(Value::as_str)
                .unwrap_or("General")
                .to_string();
            out.push(Operation {
                key: op_key(&method, path),
                method,
                path: path.clone(),
                summary: str_of(op, "summary"),
                description: str_of(op, "description"),
                operation_id: str_of(op, "operationId"),
                tag,
                deprecated: bool_of(op, "deprecated"),
            });
        }
    }
    out.sort_by(|a, b| compare_ops(a, b, &rank));
    out
}

fn compare_ops(a: &Operation, b: &Operation, rank: &HashMap<String, usize>) -> Ordering {
    let ra = rank.get(&a.tag).copied();
    let rb = rank.get(&b.tag).copied();
    match (ra.is_some(), rb.is_some()) {
        (true, false) => return Ordering::Less,
        (false, true) => return Ordering::Greater,
        _ => {}
    }
    ra.unwrap_or(0)
        .cmp(&rb.unwrap_or(0))
        .then_with(|| a.tag.cmp(&b.tag))
        .then_with(|| a.path.cmp(&b.path))
        .then_with(|| method_rank(&a.method).cmp(&method_rank(&b.method)))
}

pub fn path_item_operation<'a>(item: &'a Value, method: &str) -> Option<&'a Value> {
    if FIXED_METHODS.contains(&method) {
        return get(item, &method.to_lowercase()).filter(|o| o.is_object());
    }
    get(item, "additionalOperations")?
        .get(method)
        .filter(|o| o.is_object())
}

/// The operation and its path item for a key such as "POST /v2/charges".
pub fn find<'a>(spec: &'a Spec, key: &str) -> Result<(&'a Value, &'a Value), String> {
    let unknown = || format!("unknown operation {}", gojson::quote(key));
    let (method, path) = split_key(key).ok_or_else(unknown)?;
    let paths = get(spec.root(), "paths")
        .and_then(Value::as_object)
        .ok_or_else(unknown)?;
    let item = paths
        .get(&path)
        .and_then(|i| spec.resolve(i))
        .ok_or_else(|| format!("unknown path {}", gojson::quote(&path)))?;
    let op = path_item_operation(item, &method).ok_or_else(unknown)?;
    Ok((op, item))
}

/// The operation for a key, for editing. None when there is no such operation.
pub fn operation_mut<'a>(spec: &'a mut Spec, key: &str) -> Option<&'a mut Value> {
    let pointer = operation_pointer(key)?;
    spec.root_mut().pointer_mut(&pointer)
}

// ----- request-body fields -----

/// One row of the request-body field list, flattened depth-first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Field {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub format: String,
    #[serde(rename = "enum", default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub depth: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<Value>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub new: bool,
}

/// The JSON request-body schema of an operation (resolved), if it has one.
pub(crate) fn body_schema<'a>(spec: &'a Spec, op: &'a Value) -> Option<&'a Value> {
    let mt = request_media(spec, op)?;
    spec.resolve(get(mt, "schema")?)
}

/// The application/json media type of an operation's request body.
fn request_media<'a>(spec: &'a Spec, op: &'a Value) -> Option<&'a Value> {
    let rb = spec.resolve(get(op, "requestBody")?)?;
    get(get(rb, "content")?, "application/json")
}

/// The type name of a schema: its first type, else object when it has properties.
pub fn type_of(schema: &Value) -> String {
    match get(schema, "type") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) if !a.is_empty() => a[0].as_str().unwrap_or("string").to_string(),
        _ => {
            let has_props = get(schema, "properties")
                .and_then(Value::as_object)
                .is_some_and(|p| !p.is_empty());
            if has_props {
                "object".to_string()
            } else {
                "string".to_string()
            }
        }
    }
}

fn required_set(schema: &Value) -> HashSet<String> {
    get(schema, "required")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// Property names in x-order, then the rest: required first, then A to Z.
pub(crate) fn ordered_props(schema: &Value) -> Vec<String> {
    let Some(props) = get(schema, "properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    if let Some(order) = get(schema, "x-order").and_then(Value::as_array) {
        for n in order {
            let name = gojson::sprint(n);
            if props.contains_key(&name) && seen.insert(name.clone()) {
                names.push(name);
            }
        }
    }
    let req = required_set(schema);
    let mut rest: Vec<String> = props
        .keys()
        .filter(|k| !seen.contains(*k))
        .cloned()
        .collect();
    rest.sort_by(|a, b| {
        (!req.contains(a))
            .cmp(&!req.contains(b))
            .then_with(|| a.cmp(b))
    });
    names.extend(rest);
    names
}

fn enum_strings(schema: &Value) -> Vec<String> {
    get(schema, "enum")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(gojson::sprint).collect())
        .unwrap_or_default()
}

/// The deepest level of the field list.
const MAX_DEPTH: i64 = 3;

fn flatten(spec: &Spec, schema: &Value, depth: i64, out: &mut Vec<Field>) {
    if depth > MAX_DEPTH {
        return;
    }
    let req = required_set(schema);
    let Some(props) = get(schema, "properties").and_then(Value::as_object) else {
        return;
    };
    for name in ordered_props(schema) {
        let Some(p) = props.get(&name).and_then(|r| spec.resolve(r)) else {
            continue;
        };
        let field = Field {
            required: req.contains(&name),
            kind: type_of(p),
            format: str_of(p, "format"),
            values: enum_strings(p),
            description: str_of(p, "description"),
            depth,
            example: get(p, "example").cloned(),
            name,
            new: false,
        };
        let is_object = field.kind == "object";
        out.push(field);
        if is_object {
            flatten(spec, p, depth + 1, out);
        }
    }
}

/// The request-body fields of an operation, flattened to depth 3.
pub fn fields(spec: &Spec, op: &Value) -> Vec<Field> {
    let mut out = Vec::new();
    if let Some(schema) = body_schema(spec, op) {
        flatten(spec, schema, 0, &mut out);
    }
    out
}

/// Marks the fields that are not in the published operation's field list.
pub fn mark_new(fields: &mut [Field], published: Option<&[Field]>) {
    let Some(published) = published else {
        return;
    };
    let mut old = HashSet::new();
    let mut path: Vec<String> = Vec::new();
    for f in published {
        path.truncate(f.depth.max(0) as usize);
        path.push(f.name.clone());
        old.insert(path.join("."));
    }
    let mut path: Vec<String> = Vec::new();
    for f in fields.iter_mut() {
        path.truncate(f.depth.max(0) as usize);
        path.push(f.name.clone());
        f.new = !old.contains(&path.join("."));
    }
}

/// One schema node while the request body is rebuilt from a field list.
#[derive(Default)]
struct Node {
    schema: Map<String, Value>,
    object: bool,
    children: Vec<(String, usize)>,
    required: Vec<String>,
    order: Vec<String>,
}

fn materialize(nodes: &[Node], idx: usize) -> Value {
    let node = &nodes[idx];
    let mut m = node.schema.clone();
    if node.object {
        let mut props = Map::new();
        for (name, child) in &node.children {
            props.insert(name.clone(), materialize(nodes, *child));
        }
        m.insert("properties".into(), Value::Object(props));
    }
    if !node.required.is_empty() {
        m.insert("required".into(), json!(node.required));
    }
    if !node.order.is_empty() {
        m.insert("x-order".into(), json!(node.order));
    }
    Value::Object(m)
}

/// The schema for a field list, as the request body schema is written.
fn build_schema(fields: &[Field]) -> Result<Value, String> {
    let mut nodes = vec![Node {
        object: true,
        schema: Map::from_iter([("type".to_string(), json!("object"))]),
        ..Node::default()
    }];
    let mut stack: Vec<usize> = vec![0];
    for (i, f) in fields.iter().enumerate() {
        let name = f.name.trim().to_string();
        if name.is_empty() {
            return Err(format!("field {} has no name", i + 1));
        }
        if f.depth < 0 || f.depth as usize > stack.len() - 1 {
            return Err(format!(
                "field {} is nested under nothing",
                gojson::quote(&name)
            ));
        }
        let depth = f.depth as usize;
        stack.truncate(depth + 1);
        let parent = stack[depth];
        if nodes[parent].children.iter().any(|(n, _)| *n == name) {
            return Err(format!("field {} appears twice", gojson::quote(&name)));
        }
        let mut schema = Map::new();
        schema.insert("type".into(), json!(f.kind));
        if !f.format.is_empty() {
            schema.insert("format".into(), json!(f.format));
        }
        if !f.description.is_empty() {
            schema.insert("description".into(), json!(f.description));
        }
        if let Some(ex) = f.example.clone().filter(|e| !e.is_null()) {
            schema.insert("example".into(), ex);
        }
        if !f.values.is_empty() {
            schema.insert("enum".into(), json!(f.values));
        }
        if f.kind == "array" {
            schema.insert("items".into(), json!({"type": "string"}));
        }
        let is_object = f.kind == "object";
        nodes.push(Node {
            schema,
            object: is_object,
            ..Node::default()
        });
        let idx = nodes.len() - 1;
        let p = &mut nodes[parent];
        p.children.push((name.clone(), idx));
        if f.required {
            p.required.push(name.clone());
        }
        p.order.push(name);
        if is_object {
            stack.push(idx);
        }
    }
    Ok(materialize(&nodes, 0))
}

/// How the options box shows a list of values, and what it is read back as.
fn as_typed(values: &[String]) -> Vec<String> {
    let text = values.join(",");
    let parts = text.split(',').map(|v| v.trim().to_string());
    parts.filter(|v| !v.is_empty()).collect()
}

/// One value of the options box, as the type of its field.
fn typed_value(kind: &str, text: &str) -> Value {
    let read = serde_json::from_str::<Value>(text).ok();
    let fits = |v: &Value| match kind {
        "integer" => v.is_i64() || v.is_u64(),
        "number" => v.is_number(),
        "boolean" => v.is_boolean(),
        _ => false,
    };
    read.filter(fits).unwrap_or_else(|| json!(text))
}

/// A schema built from the field list, with everything the list doesn't show taken over from the
/// schema it replaces: limits, patterns, what an array holds, the fields of deeper objects. One
/// that says the same as before is given back as it was, so a $ref stays. `level` is how many
/// objects it is inside of.
fn keep_rest(spec: &Spec, before: &Value, new: Value, level: i64) -> Value {
    let Some(old) = spec.resolve(before) else {
        return new;
    };
    let (Some(old_map), Some(new_map)) = (old.as_object(), new.as_object()) else {
        return new;
    };
    let kind = type_of(old);
    if str_of(&new, "type") != kind {
        return new;
    }
    let mut out = old_map.clone();
    if level > 0 {
        for key in ["format", "description", "example"] {
            match new_map.get(key) {
                Some(v) => out.insert(key.into(), v.clone()),
                None if get(old, key).is_some() => out.remove(key),
                None => None,
            };
        }
        let values = enum_strings(&new);
        if as_typed(&values) != as_typed(&enum_strings(old)) {
            out.remove("enum");
            if !values.is_empty() {
                let values: Vec<Value> = values.iter().map(|v| typed_value(&kind, v)).collect();
                out.insert("enum".into(), json!(values));
            }
        }
    }
    if kind == "object" {
        keep_properties(spec, old, new_map, level, &mut out);
    }
    if kind == "array" && !out.contains_key("items") {
        out.extend(new_map.get("items").map(|i| ("items".into(), i.clone())));
    }
    let out = Value::Object(out);
    if out == *old { before.clone() } else { out }
}

/// keep_rest for the properties of an object, and which of them are required and in what order.
fn keep_properties(
    spec: &Spec,
    old: &Value,
    new: &Map<String, Value>,
    level: i64,
    out: &mut Map<String, Value>,
) {
    let none = Map::new();
    let props = |v: Option<&Value>| v.and_then(Value::as_object).cloned().unwrap_or_default();
    let old_props = get(old, "properties")
        .and_then(Value::as_object)
        .unwrap_or(&none);
    let new_props = props(new.get("properties"));
    let names = |v: Option<&Value>| -> Vec<String> {
        let list = v.and_then(Value::as_array);
        let list = list.map(|a| a.iter().filter_map(Value::as_str).map(String::from));
        list.map(Iterator::collect).unwrap_or_default()
    };
    // The list shows neither what is deeper than flatten goes nor a $ref that leads nowhere.
    let shown = |name: &String| {
        level <= MAX_DEPTH
            && old_props
                .get(name)
                .is_some_and(|p| spec.resolve(p).is_some())
    };
    let old_order: Vec<String> = ordered_props(old).into_iter().filter(shown).collect();
    let order = names(new.get("x-order"));
    let (was_required, required) = (names(old.get("required")), names(new.get("required")));

    let mut merged: Map<String, Value> = old_props
        .iter()
        .filter(|(name, _)| !shown(name))
        .map(|(name, p)| (name.clone(), p.clone()))
        .collect();
    for (i, name) in order.iter().enumerate() {
        let Some(p) = new_props.get(name) else {
            continue;
        };
        // A new name in the place of one that is gone, and nothing else changed: it was renamed.
        let renamed = || {
            let was = old_order.get(i).filter(|n| !order.contains(n))?;
            let before = old_props.get(was)?;
            let r = spec.resolve(before)?;
            let same = type_of(r) == str_of(p, "type")
                && ["format", "description"].map(|k| str_of(r, k) == str_of(p, k)) == [true; 2]
                && get(r, "example") == get(p, "example")
                && as_typed(&enum_strings(r)) == as_typed(&enum_strings(p))
                && was_required.contains(was) == required.contains(name);
            same.then_some(before)
        };
        let before = old_props.get(name).or_else(renamed);
        let p = match before {
            Some(b) => keep_rest(spec, b, p.clone(), level + 1),
            None => p.clone(),
        };
        merged.insert(name.clone(), p);
    }
    if !merged.is_empty() || out.contains_key("properties") {
        out.insert("properties".into(), Value::Object(merged));
    }

    let mut want: Vec<String> = was_required
        .iter()
        .filter(|n| !shown(n) && !order.contains(n))
        .cloned()
        .collect();
    want.extend(required);
    let set = |l: &[String]| l.iter().cloned().collect::<HashSet<_>>();
    if set(&want) != set(&was_required) {
        out.remove("required");
        if !want.is_empty() {
            out.insert("required".into(), json!(want));
        }
    }
    if order != old_order {
        out.remove("x-order");
        if !order.is_empty() {
            out.insert("x-order".into(), json!(order));
        }
    }
}

/// The JSON pointer of an operation: /paths/{path}/{method}.
fn operation_pointer(key: &str) -> Option<String> {
    let (method, path) = split_key(key)?;
    let escaped = path.replace('~', "~0").replace('/', "~1");
    Some(if FIXED_METHODS.contains(&method.as_str()) {
        format!("/paths/{}/{}", escaped, method.to_lowercase())
    } else {
        format!("/paths/{}/additionalOperations/{}", escaped, method)
    })
}

/// Takes the JSON request body away from an operation; one in another format stays.
pub fn clear_fields(spec: &mut Spec, key: &str) {
    let Some(body) = operation_mut(spec, key).and_then(Value::as_object_mut) else {
        return;
    };
    let content = body
        .get_mut("requestBody")
        .and_then(|rb| rb.get_mut("content"))
        .and_then(Value::as_object_mut);
    if let Some(content) = content {
        content.remove("application/json");
        if !content.is_empty() {
            return;
        }
    }
    body.remove("requestBody");
}

/// Writes fields into the JSON request-body schema of an operation. What the list doesn't show
/// of a field stays as it is (keep_rest). As in Go, a
/// request body given as $ref is edited where it is defined, so every operation
/// that shares it changes too.
pub fn set_fields(spec: &mut Spec, key: &str, fields: &[Field]) -> Result<(), String> {
    let mut root = build_schema(fields)?;
    let unknown = || format!("unknown operation {}", gojson::quote(key));
    let op_ptr = operation_pointer(key).ok_or_else(unknown)?;
    let before = spec.root().pointer(&op_ptr);
    if let Some(s) = before.and_then(|op| get(request_media(spec, op)?, "schema")) {
        root = keep_rest(spec, s, root, 0);
    }
    if !spec.root().pointer(&op_ptr).is_some_and(Value::is_object) {
        return Err(unknown());
    }
    let ref_target = spec
        .root()
        .pointer(&format!("{op_ptr}/requestBody"))
        .and_then(|rb| rb.get("$ref"))
        .and_then(Value::as_str)
        .and_then(|r| r.strip_prefix('#'))
        .filter(|p| spec.root().pointer(p).is_some_and(Value::is_object))
        .map(String::from);
    let target = match ref_target {
        Some(p) => p,
        None => {
            let op = spec
                .root_mut()
                .pointer_mut(&op_ptr)
                .and_then(Value::as_object_mut)
                .ok_or_else(unknown)?;
            let inline = op
                .get("requestBody")
                .is_some_and(|rb| rb.is_object() && rb.get("$ref").is_none());
            if !inline {
                op.insert("requestBody".into(), json!({"required": true}));
            }
            format!("{op_ptr}/requestBody")
        }
    };
    let body = spec
        .root_mut()
        .pointer_mut(&target)
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "requestBody is not an object".to_string())?;
    let content = body.entry("content").or_insert_with(|| json!({}));
    let Some(content) = content.as_object_mut() else {
        return Err("requestBody.content is not an object".into());
    };
    match content
        .get_mut("application/json")
        .and_then(Value::as_object_mut)
    {
        Some(json) => {
            json.insert("schema".into(), root);
        }
        None => {
            content.insert("application/json".into(), json!({"schema": root}));
        }
    }
    Ok(())
}

// ----- examples -----

fn example_value(spec: &Spec, s: Option<&Value>, depth: usize) -> Value {
    let Some(s) = s else {
        return Value::Null;
    };
    if depth > 6 {
        return Value::Null;
    }
    if let Some(e) = get(s, "example") {
        return e.clone();
    }
    if let Some(d) = get(s, "default") {
        return d.clone();
    }
    if let Some(first) = get(s, "enum")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    {
        return first.clone();
    }
    match type_of(s).as_str() {
        "object" => {
            let mut m = Map::new();
            if let Some(props) = get(s, "properties").and_then(Value::as_object) {
                for name in ordered_props(s) {
                    let v = props
                        .get(&name)
                        .map(|p| example_value(spec, spec.resolve(p), depth + 1))
                        .unwrap_or(Value::Null);
                    m.insert(name, v);
                }
            }
            Value::Object(m)
        }
        "array" => match get(s, "items") {
            Some(items) => json!([example_value(spec, spec.resolve(items), depth + 1)]),
            None => json!([]),
        },
        "integer" | "number" => json!(0),
        "boolean" => json!(false),
        _ => match get(s, "format").and_then(Value::as_str) {
            Some("date-time") => json!("2026-11-13T09:12:00Z"),
            Some("email") => json!("user@example.com"),
            Some("uuid") => json!("3fa85f64-5717-4562-b3fc-2c963f66afa6"),
            _ => json!("string"),
        },
    }
}

/// An example value built from a schema (explicit examples first).
pub fn example(spec: &Spec, s: Option<&Value>) -> Value {
    example_value(spec, s, 0)
}

/// Renders v as indented JSON, with keys in the order the schema's x-order gives.
pub fn ordered_json(spec: &Spec, v: &Value, s: Option<&Value>) -> String {
    let mut b = String::new();
    write_ordered(spec, &mut b, v, s, 0);
    b
}

fn write_ordered(spec: &Spec, b: &mut String, v: &Value, s: Option<&Value>, indent: usize) {
    let pad = "  ".repeat(indent);
    match v {
        Value::Object(m) => {
            if m.is_empty() {
                b.push_str("{}");
                return;
            }
            let mut keys: Vec<String> = Vec::new();
            let has_props = s
                .and_then(|s| get(s, "properties"))
                .and_then(Value::as_object)
                .is_some_and(|p| !p.is_empty());
            if let (Some(sch), true) = (s, has_props) {
                for k in ordered_props(sch) {
                    if m.contains_key(&k) {
                        keys.push(k);
                    }
                }
            }
            let have: HashSet<String> = keys.iter().cloned().collect();
            let mut rest: Vec<String> = m.keys().filter(|k| !have.contains(*k)).cloned().collect();
            rest.sort();
            keys.extend(rest);
            b.push_str("{\n");
            for (i, k) in keys.iter().enumerate() {
                b.push_str(&pad);
                b.push_str("  ");
                b.push_str(&gojson::json_string(k));
                b.push_str(": ");
                let child = s
                    .and_then(|s| get(s, "properties"))
                    .and_then(|p| p.get(k.as_str()))
                    .and_then(|p| spec.resolve(p));
                write_ordered(spec, b, &m[k.as_str()], child, indent + 1);
                if i + 1 < keys.len() {
                    b.push(',');
                }
                b.push('\n');
            }
            b.push_str(&pad);
            b.push('}');
        }
        Value::Array(a) => {
            if a.is_empty() {
                b.push_str("[]");
                return;
            }
            b.push_str("[\n");
            let item = s
                .and_then(|s| get(s, "items"))
                .and_then(|i| spec.resolve(i));
            for (i, x) in a.iter().enumerate() {
                b.push_str(&pad);
                b.push_str("  ");
                write_ordered(spec, b, x, item, indent + 1);
                if i + 1 < a.len() {
                    b.push(',');
                }
                b.push('\n');
            }
            b.push_str(&pad);
            b.push(']');
        }
        other => b.push_str(&gojson::marshal(other)),
    }
}

/// The JSON body example for an operation ("" when it has none).
pub fn request_example(spec: &Spec, op: &Value) -> String {
    let Some(mt) = request_media(spec, op) else {
        return String::new();
    };
    let Some(raw_schema) = get(mt, "schema") else {
        return String::new();
    };
    let schema = spec.resolve(raw_schema);
    match get(mt, "example") {
        Some(ex) => ordered_json(spec, ex, schema),
        None => ordered_json(spec, &example_value(spec, schema, 0), schema),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResponseInfo {
    pub status: String,
    pub description: String,
    pub example: String,
}

/// The responses of an operation with JSON examples, in status order.
pub fn responses(spec: &Spec, op: &Value) -> Vec<ResponseInfo> {
    let mut out = Vec::new();
    let Some(resps) = get(op, "responses").and_then(Value::as_object) else {
        return out;
    };
    for (code, r) in resps.iter().filter(|(c, _)| !c.starts_with("x-")) {
        let Some(r) = spec.resolve(r) else {
            continue;
        };
        out.push(ResponseInfo {
            status: code.clone(),
            description: str_of(r, "description"),
            example: response_example(spec, r),
        });
    }
    out.sort_by(|a, b| a.status.cmp(&b.status));
    out
}

pub fn response_example(spec: &Spec, r: &Value) -> String {
    let Some(content) = get(r, "content").and_then(Value::as_object) else {
        return String::new();
    };
    let Some(mt) = content
        .get("application/json")
        .or_else(|| content.values().next())
    else {
        return String::new();
    };
    let schema = get(mt, "schema").and_then(|s| spec.resolve(s));
    if let Some(ex) = get(mt, "example") {
        return ordered_json(spec, ex, schema);
    }
    if let Some(examples) = get(mt, "examples").and_then(Value::as_object) {
        let mut names: Vec<&String> = examples.keys().collect();
        names.sort();
        for name in names {
            let Some(ex) = spec.resolve(&examples[name]) else {
                continue;
            };
            if let Some(v) = get(ex, "value") {
                return ordered_json(spec, v, schema);
            }
        }
    }
    match schema {
        Some(s) => ordered_json(spec, &example_value(spec, Some(s), 0), Some(s)),
        None => String::new(),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Param {
    pub name: String,
    #[serde(rename = "in")]
    pub location: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub required: bool,
    pub description: String,
}

/// The parameters of an operation: path-item parameters, then its own.
pub fn params(spec: &Spec, op: &Value, item: Option<&Value>) -> Vec<Param> {
    let mut out = Vec::new();
    let lists = [
        item.and_then(|i| get(i, "parameters")),
        get(op, "parameters"),
    ];
    for list in lists.into_iter().flatten() {
        for p in list.as_array().into_iter().flatten() {
            let Some(p) = spec.resolve(p) else {
                continue;
            };
            let kind = get(p, "schema")
                .and_then(|s| spec.resolve(s))
                .map(type_of)
                .unwrap_or_else(|| "string".to_string());
            out.push(Param {
                name: str_of(p, "name"),
                location: str_of(p, "in"),
                kind,
                required: bool_of(p, "required"),
                description: str_of(p, "description"),
            });
        }
    }
    out
}

/// The first server URL without a trailing slash ("" when there is none).
pub fn base_url(spec: &Spec) -> String {
    get(spec.root(), "servers")
        .and_then(Value::as_array)
        .and_then(|s| s.first())
        .and_then(|s| get(s, "url"))
        .and_then(Value::as_str)
        .map(|u| u.trim_end_matches('/').to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(yaml: &str) -> Spec {
        parse::parse(yaml.as_bytes()).expect("parse")
    }

    #[test]
    fn required_fields_come_first_then_alphabetical() {
        let spec = doc(
            "openapi: 3.0.3\ninfo: {title: t, version: '1'}\npaths:\n  /x:\n    post:\n      requestBody:\n        content:\n          application/json:\n            schema:\n              type: object\n              properties:\n                b: {type: string}\n                a: {type: string}\n                c: {type: string}\n              required: [c]\n      responses: {'200': {description: ok}}\n",
        );
        let (op, _) = find(&spec, "POST /x").unwrap();
        let names: Vec<String> = fields(&spec, op).into_iter().map(|f| f.name).collect();
        assert_eq!(names, vec!["c", "a", "b"]);
    }

    #[test]
    fn find_reports_unknown_operation_like_go() {
        let spec = doc("openapi: 3.0.3\ninfo: {title: t, version: '1'}\npaths: {}\n");
        assert_eq!(
            find(&spec, "GET /nope").unwrap_err(),
            "unknown path \"/nope\""
        );
        assert_eq!(find(&spec, "bad").unwrap_err(), "unknown operation \"bad\"");
    }

    #[test]
    fn set_fields_rejects_duplicates_and_orphans() {
        let dup = vec![
            Field {
                name: "a".into(),
                kind: "string".into(),
                ..Field::default()
            },
            Field {
                name: "a".into(),
                kind: "string".into(),
                ..Field::default()
            },
        ];
        assert_eq!(build_schema(&dup).unwrap_err(), "field \"a\" appears twice");
        let orphan = vec![Field {
            name: "x".into(),
            kind: "string".into(),
            depth: 2,
            ..Field::default()
        }];
        assert_eq!(
            build_schema(&orphan).unwrap_err(),
            "field \"x\" is nested under nothing"
        );
        let blank = vec![Field {
            name: "  ".into(),
            kind: "string".into(),
            ..Field::default()
        }];
        assert_eq!(build_schema(&blank).unwrap_err(), "field 1 has no name");
    }

    const PAYMENT: &str = r##"
openapi: 3.0.3
info: {title: t, version: '1'}
paths:
  /pay:
    post:
      requestBody:
        content:
          multipart/form-data: {schema: {type: object}}
          application/json:
            examples: {one: {value: {amount: 5}}}
            schema: {$ref: '#/components/schemas/Payment'}
      responses: {'200': {description: ok}}
components:
  schemas:
    Money: {type: object, properties: {cents: {type: integer, maximum: 99}}}
    Payment:
      type: object
      additionalProperties: false
      required: [amount]
      properties:
        amount: {type: integer, minimum: 1, description: How much}
        code: {type: string, pattern: '^[A-Z]+$', enum: ['A, B', C]}
        level: {type: integer, enum: [1, 2]}
        items: {type: array, items: {$ref: '#/components/schemas/Money'}}
        price: {$ref: '#/components/schemas/Money'}
        a: {type: object, properties: {b: {type: object, properties: {c: {type: object, properties: {d: {type: object, properties: {e: {type: string}}}}}}}}}
"##;

    fn schema(spec: &Spec) -> Value {
        let (op, _) = find(spec, "POST /pay").unwrap();
        get(request_media(spec, op).unwrap(), "schema")
            .unwrap()
            .clone()
    }

    #[test]
    fn writing_the_same_fields_changes_nothing() {
        let mut spec = doc(PAYMENT);
        let before = spec.root().clone();
        let (op, _) = find(&spec, "POST /pay").unwrap();
        let mut same = fields(&spec, op);
        // As the options box gives it back: the comma in "A, B" splits it.
        for f in &mut same {
            f.values = as_typed(&f.values);
        }
        set_fields(&mut spec, "POST /pay", &same).unwrap();
        assert_eq!(*spec.root(), before);
    }

    #[test]
    fn an_edited_field_keeps_what_the_list_does_not_show() {
        let mut spec = doc(PAYMENT);
        let before = spec.resolve(&schema(&spec)).unwrap().clone();
        let (op, _) = find(&spec, "POST /pay").unwrap();
        let mut edited = fields(&spec, op);
        let at = |l: &[Field], name: &str| l.iter().position(|f| f.name == name).unwrap();
        let i = at(&edited, "amount");
        edited[i].description = "In cents".into();
        let i = at(&edited, "code");
        edited[i].name = "coupon".into();
        let i = at(&edited, "level");
        edited[i].values.push("3".into());
        edited[i].required = true;
        set_fields(&mut spec, "POST /pay", &edited).unwrap();

        let got = schema(&spec);
        let (props, old) = (&got["properties"], &before["properties"]);
        assert_eq!(
            props["amount"],
            json!({"type": "integer", "minimum": 1, "description": "In cents"})
        );
        assert_eq!(props["coupon"], old["code"]);
        assert_eq!(props["level"]["enum"], json!([1, 2, 3]));
        for same in ["items", "price", "a"] {
            assert_eq!(props[same], old[same], "{same}");
        }
        assert_eq!(got["additionalProperties"], json!(false));
        assert_eq!(got["required"], json!(["amount", "level"]));
        let (op, _) = find(&spec, "POST /pay").unwrap();
        assert!(request_media(&spec, op).unwrap().get("examples").is_some());

        // Another type starts afresh, and a removed field is gone.
        let i = at(&edited, "amount");
        edited[i].kind = "string".into();
        edited.retain(|f| f.name != "level");
        set_fields(&mut spec, "POST /pay", &edited).unwrap();
        let got = schema(&spec);
        assert_eq!(
            got["properties"]["amount"],
            json!({"type": "string", "description": "In cents"})
        );
        assert!(got["properties"].get("level").is_none());
        assert_eq!(got["required"], json!(["amount"]));

        clear_fields(&mut spec, "POST /pay");
        let (op, _) = find(&spec, "POST /pay").unwrap();
        assert!(fields(&spec, op).is_empty());
        assert!(op["requestBody"]["content"]["multipart/form-data"].is_object());
    }

    #[test]
    fn mark_new_flags_added_fields() {
        let published = vec![Field {
            name: "a".into(),
            ..Field::default()
        }];
        let mut fields = vec![
            Field {
                name: "b".into(),
                ..Field::default()
            },
            Field {
                name: "a".into(),
                ..Field::default()
            },
        ];
        mark_new(&mut fields, Some(&published));
        assert!(fields[0].new);
        assert!(!fields[1].new);
    }
}
