//! The actions the chat has: the MCP server's, with the same names (server/api/rust/cli
//! mcp). Reads run at once. Everything else becomes a [Plan]: a preview for the person, the calls
//! that do it, and a stamp of what it was made from. [apply] makes the plan again and runs it only
//! when the stamp is still the same, so nothing is applied that the preview didn't show.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};

use crate::{
    Event, Refused, Workspace,
    mask::{MASK, Masker, holds_mask},
};

type Args = Map<String, Value>;

#[derive(Clone)]
pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
}

/// A change as the panel shows it, and what it sends back to apply it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Change {
    pub tool: String,
    /// As the model gave them: hidden values stay hidden.
    pub args: Args,
    pub stamp: String,
    /// "Set a Bearer token on List users"
    pub title: String,
    /// What it touches: a method to colour, and a text.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub method: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub rows: Vec<Row>,
    /// The line beside the buttons.
    pub note: String,
    /// Deletes something: the button is red.
    #[serde(default)]
    pub danger: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Row {
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub method: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub old: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub new: String,
}

struct Step {
    method: &'static str,
    path: String,
    body: Option<Value>,
}

pub struct Plan {
    pub change: Change,
    steps: Vec<Step>,
}

/// What became of a change.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Applied {
    /// "401 Unauthorized, 88 ms" for a send; empty when there is nothing more to say.
    pub summary: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub request_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub collection_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub environment_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub history_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NotApplied {
    /// What it changes is no longer what the preview showed.
    OutOfDate,
    Refused(Refused),
}

impl From<Refused> for NotApplied {
    fn from(r: Refused) -> Self {
        NotApplied::Refused(r)
    }
}

const NOTHING: &str = "Nothing has changed yet.";
const NO_UNDO: &str = "This can't be undone.";
const KEPT: &str = "Recently deleted can bring it back, without the secret values.";
/// A folder's requests are kept one by one.
const KEPT_EACH: &str = "Recently deleted can bring them back, without the secret values.";

/// What a delete preview says about getting it back.
fn deleting(ws: &dyn Workspace) -> String {
    if ws.keeps_deleted() { KEPT } else { NO_UNDO }.into()
}
/// Longer values show only their changed lines in a preview row.
const WHOLE: usize = 600;
/// The longest old value shown. What a change writes is never cut.
const MOST_OLD: usize = 20_000;
const MAX_ITERATIONS: u64 = 100;

/// The longest list a read gives at once, in bytes, so that it isn't cut in the middle.
const LIST: usize = 30_000;
/// The most requests found that are given at once.
const FOUND: usize = 100;

const READS: [&str; 8] = [
    "list_collections",
    "find_requests",
    "list_folders",
    "get_request",
    "list_environments",
    "get_environment",
    "list_history",
    "get_history",
];

pub fn is_read(name: &str) -> bool {
    READS.contains(&name)
}

/// What the panel says while a read runs.
pub fn doing(name: &str) -> &'static str {
    match name {
        "get_request" => "Reading a request",
        "find_requests" => "Looking for requests",
        "list_environments" | "get_environment" => "Reading environments",
        "list_history" => "Reading History",
        "get_history" => "Reading a response",
        _ => "Reading the collections",
    }
}

/// A JSON Schema object; a leading * marks a required property.
fn object(props: &[(&str, Value)]) -> Value {
    let mut p = Map::new();
    let mut required = vec![];
    for (name, schema) in props {
        let n = name.trim_start_matches('*');
        if n != *name {
            required.push(n);
        }
        p.insert(n.into(), schema.clone());
    }
    json!({"type": "object", "properties": p, "required": required})
}

fn text(description: &str) -> Value {
    json!({"type": "string", "description": description})
}

fn offset() -> (&'static str, Value) {
    (
        "offset",
        json!({"type": "integer", "description": "how many entries to skip, to read on in a list that was cut"}),
    )
}

fn pairs(what: &str) -> Value {
    json!({"type": "array", "description": format!("all {what}, in order"), "items": object(&[
        ("*key", text("name")),
        ("*value", text("value; {{variables}} allowed")),
        ("enabled", json!({"type": "boolean", "description": "default true"})),
        ("description", text("a note")),
    ])})
}

fn request_fields() -> Vec<(&'static str, Value)> {
    vec![
        ("method", text("HTTP method")),
        ("url", text("URL; {{variables}} allowed")),
        ("folder", text("folder name")),
        ("headers", pairs("headers")),
        ("params", pairs("query parameters")),
        (
            "bodyMode",
            text("none, json, raw, form-urlencoded, form-data or graphql"),
        ),
        ("body", text("request body")),
        (
            "auth",
            json!({"type": "object", "description": "type is inherit, none, bearer (token), basic (username, password), apikey (key, value, in: header or query), oauth2, jwt, awsv4 or digest. Put credentials in as {{variables}}.", "properties": {
                "type": text("the kind of auth"),
                "token": text("for bearer"),
                "username": text("for basic and digest"),
                "password": text("for basic and digest"),
                "key": text("for apikey: the header or parameter name"),
                "value": text("for apikey: the key"),
                "in": text("for apikey: header or query"),
            }, "required": ["type"]}),
        ),
        (
            "preScript",
            text(
                "JavaScript that runs before the request (team workspaces only). env.set(name, value) saves a variable.",
            ),
        ),
        (
            "postScript",
            text(
                "JavaScript test script that runs after the response (team workspaces only), e.g. test(\"status is 200\", () => expect(res.status).toBe(200)). res.json is the parsed JSON body (res.body is the raw text), with one expect per check, such as expect(Array.isArray(res.json.data)).toBe(true). env.set(name, value) saves a variable.",
            ),
        ),
        (
            "settings",
            json!({"type": "object", "description": "followRedirects, verifySSL, encodeURL, timeoutMs, proxy"}),
        ),
    ]
}

pub fn definitions() -> Vec<ToolDef> {
    let def = |name, description, schema| ToolDef {
        name,
        description,
        schema,
    };
    let id = |what: &str| ("*id", text(&format!("{what} id")));
    let mut create = vec![
        ("*name", text("request name")),
        (
            "collection",
            text(
                "collection id or name (not an API). Give the one the person named: without it the request goes to Scratch",
            ),
        ),
    ];
    create.extend(request_fields());
    let mut changes = vec![("name", text("request name"))];
    changes.extend(request_fields());
    vec![
        def(
            "list_collections",
            "List collections, APIs and Scratch with their folders and requests. In a large workspace it gives only how many requests there are: use find_requests to list them.",
            object(&[offset()]),
        ),
        def(
            "find_requests",
            "Find requests by any of these, or list all requests of a collection or folder. Gives id, name, method, URL, collection and folder.",
            object(&[
                (
                    "q",
                    text("words that are all in the name, URL, folder or collection name"),
                ),
                ("method", text("HTTP method, or WS for WebSocket")),
                ("collection", text("collection id or name")),
                ("folder", text("folder name")),
                offset(),
            ]),
        ),
        def(
            "list_folders",
            "List a collection's folders and how many requests each holds.",
            object(&[("*collection", text("collection id or name")), offset()]),
        ),
        def(
            "get_request",
            "Read a saved request: method, URL, params, headers, body, auth, scripts.",
            object(&[id("request")]),
        ),
        def(
            "list_environments",
            "List environments. activeId is the one the person uses.",
            object(&[]),
        ),
        def(
            "get_environment",
            "Read an environment's variables. Secrets show by name only.",
            object(&[id("environment")]),
        ),
        def(
            "list_history",
            "Read History: the latest sent requests, with status and time.",
            object(&[
                ("q", text("filter by URL text or status")),
                ("method", text("HTTP method")),
            ]),
        ),
        def(
            "get_history",
            "Read one History entry: the request sent and its response.",
            object(&[id("history")]),
        ),
        def(
            "create_collection",
            "Propose a new collection.",
            object(&[("*name", text("collection name"))]),
        ),
        def(
            "rename_collection",
            "Propose a new name for a collection.",
            object(&[id("collection"), ("*name", text("new name"))]),
        ),
        def(
            "delete_collection",
            "Propose to delete a collection and its requests.",
            object(&[id("collection")]),
        ),
        def(
            "rename_folder",
            "Propose a new name for a folder.",
            object(&[
                ("*collection", text("collection id or name")),
                ("*folder", text("folder name")),
                ("*name", text("new folder name")),
            ]),
        ),
        def(
            "delete_folder",
            "Propose to delete a folder and every request in it.",
            object(&[
                ("*collection", text("collection id or name")),
                ("*folder", text("folder name")),
            ]),
        ),
        def(
            "create_request",
            "Propose a new request. A folder that doesn't exist is made with it.",
            object(&create),
        ),
        def(
            "update_request",
            "Propose a change to a request. Only the fields given in changes are replaced; a list replaces the whole list.",
            object(&[id("request"), ("*changes", object(&changes))]),
        ),
        def(
            "delete_request",
            "Propose to delete a request.",
            object(&[id("request")]),
        ),
        def(
            "send_request",
            "Propose to send a saved request. After the person applies it, its response is in History.",
            object(&[
                id("request"),
                (
                    "environmentId",
                    text("environment id (default: the active one)"),
                ),
            ]),
        ),
        def(
            "run_collection",
            "Propose to send every request in a collection and run its tests.",
            object(&[
                id("collection"),
                (
                    "environmentId",
                    text("environment id (default: the active one)"),
                ),
                (
                    "iterations",
                    json!({"type": "integer", "description": "how many times, 1 to 100 (default 1)"}),
                ),
            ]),
        ),
        def(
            "create_environment",
            "Propose a new environment.",
            object(&[
                ("*name", text("environment name")),
                ("color", text("#RRGGBB")),
            ]),
        ),
        def(
            "update_environment",
            "Propose a new name or colour for an environment.",
            object(&[
                id("environment"),
                ("name", text("new name")),
                ("color", text("#RRGGBB")),
            ]),
        ),
        def(
            "delete_environment",
            "Propose to delete an environment and its variables.",
            object(&[id("environment")]),
        ),
        def(
            "set_environment_variables",
            "Propose to set or remove plain variables in an environment; the others stay as they are. It can't set a secret's value.",
            object(&[
                id("environment"),
                (
                    "set",
                    json!({"type": "object", "description": "{key: value} to add or change", "additionalProperties": {"type": "string"}}),
                ),
                (
                    "remove",
                    json!({"type": "array", "items": {"type": "string"}, "description": "keys to remove"}),
                ),
            ]),
        ),
    ]
}

// ----- helpers -----

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn arg<'a>(a: &'a Args, k: &str) -> &'a str {
    a.get(k).and_then(Value::as_str).unwrap_or("").trim()
}

fn need<'a>(a: &'a Args, k: &str) -> Result<&'a str, Refused> {
    match arg(a, k) {
        "" => Err(bad(format!("{k} is required"))),
        v => Ok(v),
    }
}

fn bad(message: impl Into<String>) -> Refused {
    Refused {
        status: 400,
        message: message.into(),
    }
}

/// A path segment, escaped.
fn esc(s: &str) -> String {
    const KEEP: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    // "." and ".." would leave the path they stand in.
    match s {
        "." | ".." => "%2E".repeat(s.len()),
        _ => utf8_percent_encode(s, KEEP).to_string(),
    }
}

fn count(n: usize, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

/// A value as a text.
fn plain(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

fn row(label: &str, old: impl Into<String>, new: impl Into<String>) -> Row {
    Row {
        label: label.into(),
        old: old.into(),
        new: new.into(),
        ..Default::default()
    }
}

fn stamp(parts: &[&Value]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.to_string());
        h.update([0]);
    }
    hex::encode(h.finalize())
}

async fn collections(ws: &dyn Workspace) -> Result<Vec<Value>, Refused> {
    match ws.read("/api/collections").await? {
        Value::Array(a) => Ok(a),
        _ => Ok(vec![]),
    }
}

/// A collection by its id or its name.
async fn collection(ws: &dyn Workspace, id: &str) -> Result<Value, Refused> {
    one_of(&collections(ws).await?, id)
}

fn one_of(all: &[Value], id: &str) -> Result<Value, Refused> {
    let named = |n: &str| all.iter().find(|c| str_of(c, "name").to_lowercase() == n);
    let low = id.to_lowercase();
    all.iter()
        .find(|c| str_of(c, "id") == id)
        .or_else(|| named(&low))
        // "the Billing collection" is at times passed on as "Billing collection".
        .or_else(|| named(low.strip_suffix(" collection")?))
        .cloned()
        .ok_or_else(|| Refused {
            status: 404,
            message: format!("There is no collection {id:?}"),
        })
}

fn requests_in<'a>(c: &'a Value, folder: Option<&str>) -> Vec<&'a Value> {
    c["folders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| folder.is_none_or(|n| str_of(f, "name") == n))
        .flat_map(|f| f["requests"].as_array().into_iter().flatten())
        .collect()
}

fn size(v: &Value) -> usize {
    v.to_string().len()
}

/// A list from `offset` on, as many entries as fit. When some are left out it says how many and
/// how to get them.
fn page(all: Vec<Value>, a: &Args, most: usize) -> Value {
    let offset = match a.get("offset") {
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        v => v.and_then(Value::as_u64).unwrap_or(0) as usize,
    };
    let total = all.len();
    let mut room = LIST;
    let items: Vec<Value> = all
        .into_iter()
        .skip(offset)
        .take(most)
        .enumerate()
        .take_while(|(i, v)| {
            let n = size(v) + 1;
            let fits = n <= room;
            room = room.saturating_sub(n);
            // The first always goes, or one long entry would end the list.
            fits || *i == 0
        })
        .map(|(_, v)| v)
        .collect();
    if items.len() == total {
        return json!(items);
    }
    let next = offset.saturating_add(items.len());
    let more = if next < total {
        format!(
            "{} left out. Call this again with offset {next} to read on, or narrow it down.",
            total - next
        )
    } else {
        "This is the end of the list.".into()
    };
    json!({"total": total, "more": more, "items": items})
}

/// Every collection with its requests, or with how many there are when that is too long.
fn all_collections(all: Vec<Value>, a: &Args) -> Value {
    if size(&json!(all)) <= LIST {
        return json!(all);
    }
    let short = |folders: bool| -> Vec<Value> {
        all.iter()
            .map(|c| {
                let mut out = json!({
                    "id": c["id"], "name": c["name"], "kind": c["kind"],
                    "requests": requests_in(c, None).len(),
                });
                if folders {
                    out["folders"] = json!(counted_folders(c));
                }
                out
            })
            .collect()
    };
    let with_folders = short(true);
    let fits = size(&json!(with_folders)) <= LIST;
    let left_out = if fits { "The" } else { "The folders and" };
    json!({
        "note": format!(
            "{left_out} requests are left out, {} in all; \"requests\" is how many there are. Use find_requests to find or list them.",
            all.iter().map(|c| requests_in(c, None).len()).sum::<usize>()
        ),
        "collections": page(if fits { with_folders } else { short(false) }, a, usize::MAX),
    })
}

fn counted_folders(c: &Value) -> Vec<Value> {
    c["folders"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| json!({"name": f["name"], "requests": f["requests"].as_array().map_or(0, Vec::len)}))
        .collect()
}

/// The requests that hold every word of q and are where the other arguments say.
async fn found(ws: &dyn Workspace, a: &Args, mask: &Masker) -> Result<Vec<Value>, Refused> {
    let mut all = match ws.read("/api/collections?urls=1").await? {
        Value::Array(all) => all,
        _ => vec![],
    };
    if !arg(a, "collection").is_empty() {
        all = vec![one_of(&all, arg(a, "collection"))?];
    }
    let words: Vec<String> = arg(a, "q")
        .to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let is =
        |k: &str, v: &str| arg(a, k).is_empty() || arg(a, k).to_lowercase() == v.to_lowercase();
    let mut out = vec![];
    for c in &all {
        for f in c["folders"].as_array().into_iter().flatten() {
            if !is("folder", str_of(f, "name")) {
                continue;
            }
            for r in f["requests"].as_array().into_iter().flatten() {
                if !is("method", str_of(r, "method")) {
                    continue;
                }
                // Hidden before it is compared, or a search could guess a secret bit by bit.
                let r = mask.value(&json!({
                    "id": r["id"], "name": r["name"], "method": r["method"], "url": r["url"],
                    "collection": c["name"], "folder": f["name"],
                }));
                let text = ["name", "url", "collection", "folder"]
                    .map(|k| str_of(&r, k).to_lowercase())
                    .join("\n");
                if words.iter().all(|w| text.contains(w)) {
                    out.push(r);
                }
            }
        }
    }
    Ok(out)
}

async fn request(ws: &dyn Workspace, id: &str) -> Result<Value, Refused> {
    ws.read(&format!("/api/requests/{}", esc(id))).await
}

async fn environments(ws: &dyn Workspace) -> Result<(String, Vec<Value>), Refused> {
    let v = ws.read("/api/environments").await?;
    let items = v["items"].as_array().cloned().unwrap_or_default();
    Ok((str_of(&v, "activeId").to_string(), items))
}

async fn variables(ws: &dyn Workspace, id: &str) -> Result<Value, Refused> {
    let mut v = ws
        .read(&format!("/api/environments/{}/variables", esc(id)))
        .await?;
    // The API never returns a secret; this holds for any other workspace too.
    for x in v.as_array_mut().into_iter().flatten() {
        if str_of(x, "kind") == "secret" {
            x["value"] = json!("");
        }
    }
    Ok(v)
}

async fn environment(ws: &dyn Workspace, id: &str) -> Result<Value, Refused> {
    let (_, items) = environments(ws).await?;
    items
        .into_iter()
        .find(|e| str_of(e, "id") == id)
        .ok_or_else(|| Refused {
            status: 404,
            message: format!("There is no environment {id:?}"),
        })
}

/// "List users, in Users API"
async fn place(ws: &dyn Workspace, doc: &Value) -> Result<String, Refused> {
    let owner = [str_of(doc, "collectionId"), str_of(doc, "apiId")]
        .into_iter()
        .find(|s| !s.is_empty());
    let mut at = ws.home();
    if let Some(id) = owner
        && let Some(c) = collections(ws)
            .await?
            .iter()
            .find(|c| str_of(c, "id") == id)
    {
        at = str_of(c, "name").to_string();
    }
    if !str_of(doc, "folder").is_empty() {
        at = format!("{at} / {}", str_of(doc, "folder"));
    }
    Ok(at)
}

// ----- reads -----

/// A read: its masked result for the model, and what the panel lists.
pub async fn read(
    ws: &dyn Workspace,
    name: &str,
    a: &Args,
    mask: &Masker,
) -> Result<(Value, Event), String> {
    let (v, label, detail, method) = read_raw(ws, name, a, mask).await.map_err(|r| r.message)?;
    let event = Event::Read {
        label: mask.text(&label),
        detail: mask.text(&detail),
        method,
    };
    Ok((mask.value(&v), event))
}

async fn read_raw(
    ws: &dyn Workspace,
    name: &str,
    a: &Args,
    mask: &Masker,
) -> Result<(Value, String, String, String), Refused> {
    let none = String::new;
    Ok(match name {
        "list_collections" => {
            let all = collections(ws).await?;
            let n = count(all.len(), "collection");
            (all_collections(all, a), "Collections".into(), n, none())
        }
        "find_requests" => {
            let all = found(ws, a, mask).await?;
            let n = count(all.len(), "request");
            (page(all, a, FOUND), "Requests".into(), n, none())
        }
        "list_folders" => {
            let c = collection(ws, need(a, "collection")?).await?;
            let folders = counted_folders(&c);
            let n = count(folders.len(), "folder");
            (
                page(folders, a, usize::MAX),
                str_of(&c, "name").into(),
                n,
                none(),
            )
        }
        "get_request" => {
            let mut d = request(ws, need(a, "id")?).await?;
            // The bytes of attached files say nothing to a model.
            if let Some(f) = d["bodyFile"].as_object_mut() {
                f.remove("data");
            }
            for f in d["formData"].as_array_mut().into_iter().flatten() {
                if str_of(f, "type") == "file"
                    && let Some(f) = f.as_object_mut()
                {
                    f.remove("value");
                }
            }
            let (n, m) = (str_of(&d, "name").to_string(), str_of(&d, "method").into());
            (d, n, "request".into(), m)
        }
        "list_environments" => {
            let (active, items) = environments(ws).await?;
            let n = count(items.len(), "environment");
            (
                json!({"activeId": active, "items": items}),
                "Environments".into(),
                n,
                none(),
            )
        }
        "get_environment" => {
            let id = need(a, "id")?;
            let e = environment(ws, id).await?;
            let vars = variables(ws, id).await?;
            let all = vars.as_array().map_or(0, Vec::len);
            let hidden = vars
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| str_of(v, "kind") == "secret")
                .count();
            let mut detail = count(all, "variable");
            if hidden > 0 {
                detail = format!("{detail}, {} hidden", count(hidden, "secret"));
            }
            (vars, str_of(&e, "name").into(), detail, none())
        }
        "list_history" => {
            // The serializer can't be held while the workspace answers.
            let q = {
                let mut q = url::form_urlencoded::Serializer::new(String::new());
                for k in ["q", "method"] {
                    if !arg(a, k).is_empty() {
                        q.append_pair(k, arg(a, k));
                    }
                }
                q.finish()
            };
            let v = ws.read(&format!("/api/history?{q}")).await?;
            // The latest 50 are enough to find one, and 200 cost a lot to read.
            let items: Vec<Value> = v
                .as_array()
                .into_iter()
                .flatten()
                .take(50)
                .cloned()
                .collect();
            let n = count(items.len(), "entry").replace("entrys", "entries");
            (json!(items), "History".into(), n, none())
        }
        "get_history" => {
            let v = ws
                .read(&format!("/api/history/{}", esc(need(a, "id")?)))
                .await?;
            let r = &v["result"];
            let detail = format!("{}, {} ms", status_line(r), r["durationMs"]);
            (v, "Response".into(), detail, none())
        }
        _ => return Err(bad(format!("There is no tool {name}"))),
    })
}

/// "401 Unauthorized", or what went wrong.
fn status_line(r: &Value) -> String {
    let status = r["status"].as_i64().unwrap_or(0);
    if status == 0 {
        return "No response".into();
    }
    let word = str_of(r, "statusText");
    let word = word.trim_start_matches(&status.to_string()).trim();
    format!("{status} {word}").trim().to_string()
}

// ----- plans -----

/// A preview of a change. Nothing is written here.
pub async fn plan(ws: &dyn Workspace, name: &str, a: &Args, mask: &Masker) -> Result<Plan, String> {
    plan_raw(ws, name, a, mask).await.map_err(|r| r.message)
}

fn step(method: &'static str, path: String, body: Option<Value>) -> Step {
    Step { method, path, body }
}

/// The names of what goes away, a few of them and how many more.
fn listed(requests: &[&Value], label: &str) -> Vec<Row> {
    const MOST: usize = 8;
    let mut rows: Vec<Row> = requests
        .iter()
        .take(MOST)
        .enumerate()
        .map(|(i, r)| Row {
            label: if i == 0 { label.into() } else { String::new() },
            method: str_of(r, "method").into(),
            new: str_of(r, "name").into(),
            ..Default::default()
        })
        .collect();
    if requests.len() > MOST {
        rows.push(row("", "", format!("and {} more", requests.len() - MOST)));
    }
    rows
}

const MASKED_FIELD: &str = "holds ••••••••, which stands for a value you can't see. Leave the field as it was read, leave it out, or use a {{variable}}";

async fn plan_raw(
    ws: &dyn Workspace,
    name: &str,
    a: &Args,
    mask: &Masker,
) -> Result<Plan, Refused> {
    // Only update_request can write a hidden value back.
    if name != "update_request" && holds_mask(&Value::Object(a.clone())) {
        return Err(bad(format!("The input {MASKED_FIELD}")));
    }
    let mut c = Change {
        tool: name.into(),
        args: a.clone(),
        note: NOTHING.into(),
        ..Default::default()
    };
    let steps = match name {
        "create_collection" => {
            let n = need(a, "name")?;
            c.title = format!("Create the {n} collection");
            c.target = "New collection".into();
            c.stamp = stamp(&[&json!(n)]);
            vec![step(
                "POST",
                "/api/collections".into(),
                Some(json!({"name": n})),
            )]
        }
        "rename_collection" => {
            let (id, n) = (need(a, "id")?, need(a, "name")?);
            let col = collection(ws, id).await?;
            only_collection(&col)?;
            c.title = format!("Rename the {} collection", str_of(&col, "name"));
            c.target = count(requests_in(&col, None).len(), "request") + " inside";
            c.rows = vec![row("Name", str_of(&col, "name"), n)];
            c.stamp = stamp(&[&col["id"], &col["name"]]);
            vec![step(
                "PATCH",
                format!("/api/collections/{}", esc(str_of(&col, "id"))),
                Some(json!({"name": n})),
            )]
        }
        "delete_collection" => {
            let col = collection(ws, need(a, "id")?).await?;
            only_collection(&col)?;
            let inside = requests_in(&col, None);
            c.title = format!("Delete the {} collection", str_of(&col, "name"));
            c.target = count(inside.len(), "request") + " inside";
            c.rows = listed(&inside, "Deletes");
            (c.note, c.danger) = (deleting(ws), true);
            c.stamp = stamp(&[&col]);
            vec![step(
                "DELETE",
                format!("/api/collections/{}", esc(str_of(&col, "id"))),
                None,
            )]
        }
        "rename_folder" | "delete_folder" => {
            let col = collection(ws, need(a, "collection")?).await?;
            let folder = need(a, "folder")?;
            let inside = requests_in(&col, Some(folder));
            if inside.is_empty() {
                return Err(Refused {
                    status: 404,
                    message: format!("There is no folder {folder:?} in {}", str_of(&col, "name")),
                });
            }
            c.target = format!(
                "{}, in {}",
                count(inside.len(), "request"),
                str_of(&col, "name")
            );
            if name == "delete_folder" {
                c.title = format!("Delete the {folder} folder");
                c.rows = listed(&inside, "Deletes");
                let note = if ws.keeps_deleted() {
                    KEPT_EACH
                } else {
                    NO_UNDO
                };
                (c.note, c.danger) = (note.into(), true);
                c.stamp = stamp(&[&col]);
                inside
                    .iter()
                    .map(|r| {
                        step(
                            "DELETE",
                            format!("/api/requests/{}", esc(str_of(r, "id"))),
                            None,
                        )
                    })
                    .collect()
            } else {
                let n = need(a, "name")?;
                c.title = format!("Rename the {folder} folder");
                c.rows = vec![row("Name", folder, n)];
                let mut docs = vec![];
                for r in &inside {
                    docs.push(request(ws, str_of(r, "id")).await?);
                }
                c.stamp = stamp(&docs.iter().collect::<Vec<_>>());
                docs.into_iter()
                    .map(|mut d| {
                        d["folder"] = json!(n);
                        let path = format!("/api/requests/{}", esc(str_of(&d, "id")));
                        step("PUT", path, Some(d))
                    })
                    .collect()
            }
        }
        "create_request" => {
            let n = need(a, "name")?;
            let mut doc = fields(a, true)?;
            if arg(a, "method").is_empty() {
                doc.insert("method".into(), json!("GET"));
            }
            // `collectionId` is what the MCP server calls it.
            let id = Some(arg(a, "collection"))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| arg(a, "collectionId"));
            doc.remove("collectionId");
            let mut stamped = Value::Null;
            if !id.is_empty() {
                let col = collection(ws, id).await?;
                if str_of(&col, "kind") == "api" {
                    return Err(bad(
                        "A request can't be added to an API, only to a collection. Tell the person that, and don't put it somewhere else unless they ask",
                    ));
                }
                if str_of(&col, "kind") != "scratch" && str_of(&col, "id") != "scratch" {
                    doc.insert("collectionId".into(), col["id"].clone());
                }
                stamped = col["id"].clone();
            }
            let doc = Value::Object(doc);
            let empty = json!({});
            c.title = format!("Create the request {n}");
            c.method = str_of(&doc, "method").into();
            c.target = format!("{n}, in {}", place(ws, &doc).await?);
            c.rows = difference(&empty, &doc)
                .into_iter()
                .filter(|r| !matches!(r.label.as_str(), "Name" | "Method" | "Folder"))
                .collect();
            c.stamp = stamp(&[&stamped]);
            vec![step("POST", "/api/requests".into(), Some(doc))]
        }
        "update_request" => {
            let id = need(a, "id")?;
            let Some(changes) = a.get("changes").and_then(Value::as_object) else {
                return Err(bad("changes is required"));
            };
            let raw = request(ws, id).await?;
            let changes = Value::Object(fields(changes, false)?);
            let changes = mask
                .restore(&changes, &raw)
                .map_err(|at| bad(format!("{at} {MASKED_FIELD}")))?;
            let mut new = raw.clone();
            for (k, v) in changes.as_object().into_iter().flatten() {
                new[k] = v.clone();
            }
            let rows = difference(&raw, &new);
            if rows.is_empty() {
                return Err(bad(
                    "The request already is this way; there is nothing to change",
                ));
            }
            let n = str_of(&raw, "name");
            c.title = update_title(n, &new, &rows);
            c.method = str_of(&raw, "method").into();
            c.target = format!("{n}, in {}", place(ws, &raw).await?);
            c.rows = rows;
            c.stamp = stamp(&[&raw]);
            vec![step("PUT", format!("/api/requests/{}", esc(id)), Some(new))]
        }
        "delete_request" => {
            let id = need(a, "id")?;
            let raw = request(ws, id).await?;
            let n = str_of(&raw, "name");
            c.title = format!("Delete the request {n}");
            c.method = str_of(&raw, "method").into();
            c.target = format!("{n}, in {}", place(ws, &raw).await?);
            (c.note, c.danger) = (deleting(ws), true);
            c.stamp = stamp(&[&raw]);
            vec![step("DELETE", format!("/api/requests/{}", esc(id)), None)]
        }
        "send_request" => {
            let id = need(a, "id")?;
            let raw = request(ws, id).await?;
            let (env, env_name, vars) = chosen_environment(ws, arg(a, "environmentId")).await?;
            let n = str_of(&raw, "name");
            c.title = format!("Send {n}");
            c.method = str_of(&raw, "method").into();
            c.target = format!("{n}, in {}", place(ws, &raw).await?);
            c.rows = vec![row("Calls", "", host(ws, &raw, &vars).await)];
            if !env_name.is_empty() {
                c.rows.push(row("Uses", "", env_name));
            }
            c.note = "Makes a real API call.".into();
            c.stamp = stamp(&[&raw, &json!(env), &vars]);
            vec![step(
                "POST",
                format!("/api/requests/{}/send", esc(id)),
                Some(json!({"environmentId": env})),
            )]
        }
        "run_collection" => {
            let col = collection(ws, need(a, "id")?).await?;
            let times = match a.get("iterations") {
                None | Some(Value::Null) => 1,
                Some(v) => v
                    .as_u64()
                    .filter(|n| (1..=MAX_ITERATIONS).contains(n))
                    .ok_or_else(|| bad("iterations is a number from 1 to 100"))?,
            };
            let inside = requests_in(&col, None);
            if inside.is_empty() {
                return Err(bad("This collection has no requests to run"));
            }
            let (env, env_name, vars) = chosen_environment(ws, arg(a, "environmentId")).await?;
            let mut docs = vec![];
            for r in &inside {
                docs.push(request(ws, str_of(r, "id")).await?);
            }
            let mut hosts = BTreeSet::new();
            for d in &docs {
                hosts.insert(host(ws, d, &vars).await);
            }
            c.title = match times {
                1 => format!("Run {} once", str_of(&col, "name")),
                n => format!("Run {} {n} times", str_of(&col, "name")),
            };
            c.target = format!("{}, in order", count(inside.len(), "request"));
            c.rows = vec![row(
                "Calls",
                "",
                hosts.into_iter().collect::<Vec<_>>().join(", "),
            )];
            if !env_name.is_empty() {
                c.rows.push(row("Uses", "", env_name));
            }
            // What may change data on the other side is named.
            let changing: Vec<&Value> = inside
                .iter()
                .copied()
                .filter(|r| !matches!(str_of(r, "method"), "GET" | "HEAD" | "OPTIONS"))
                .collect();
            c.rows.extend(listed(&changing, "Includes"));
            let calls = inside.len() * times as usize;
            c.note = format!("Makes {}.", count(calls, "real API call"));
            let mut parts = vec![&col, &vars];
            parts.extend(docs.iter());
            let env_id = json!(env);
            parts.push(&env_id);
            c.stamp = stamp(&parts);
            vec![step(
                "POST",
                format!("/api/collections/{}/run", esc(str_of(&col, "id"))),
                Some(json!({"environmentId": env, "iterations": times})),
            )]
        }
        "create_environment" => {
            let n = need(a, "name")?;
            c.title = format!("Create the {n} environment");
            c.target = "New environment".into();
            c.stamp = stamp(&[&json!(n)]);
            vec![step(
                "POST",
                "/api/environments".into(),
                Some(json!({"name": n, "color": color(a)?})),
            )]
        }
        "update_environment" => {
            let id = need(a, "id")?;
            let e = environment(ws, id).await?;
            let mut body = Map::new();
            for (k, label) in [("name", "Name"), ("color", "Colour")] {
                let v = if k == "color" { color(a)? } else { arg(a, k) };
                if !v.is_empty() && v != str_of(&e, k) {
                    c.rows.push(row(label, str_of(&e, k), v));
                    body.insert(k.into(), json!(v));
                }
            }
            if body.is_empty() {
                return Err(bad("There is nothing to change"));
            }
            c.title = format!("Change the {} environment", str_of(&e, "name"));
            c.target = format!("{} environment", str_of(&e, "name"));
            c.stamp = stamp(&[&e["name"], &e["color"]]);
            vec![step(
                "PATCH",
                format!("/api/environments/{}", esc(id)),
                Some(Value::Object(body)),
            )]
        }
        "delete_environment" => {
            let id = need(a, "id")?;
            let e = environment(ws, id).await?;
            let vars = variables(ws, id).await?;
            let names: Vec<&str> = vars
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| str_of(v, "key"))
                .collect();
            c.title = format!("Delete the {} environment", str_of(&e, "name"));
            c.target = count(names.len(), "variable") + " inside";
            if !names.is_empty() {
                c.rows = vec![row("Deletes", "", names.join(", "))];
            }
            (c.note, c.danger) = (deleting(ws), true);
            c.stamp = stamp(&[&e["name"], &vars]);
            vec![step(
                "DELETE",
                format!("/api/environments/{}", esc(id)),
                None,
            )]
        }
        "set_environment_variables" => {
            let id = need(a, "id")?;
            if a.get("secrets").is_some_and(|s| !s.is_null()) {
                return Err(bad(
                    "The chat can't set a secret. Tell the person to add it under Environments",
                ));
            }
            let e = environment(ws, id).await?;
            let vars = variables(ws, id).await?;
            let now: BTreeMap<&str, &Value> = vars
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| (str_of(v, "key"), v))
                .collect();
            let mut set = Map::new();
            for (k, v) in a
                .get("set")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                let v = match v {
                    Value::Null => return Err(bad(format!("{k} has no value"))),
                    Value::String(s) => s.clone(),
                    v => v.to_string(),
                };
                match now.get(k.as_str()) {
                    Some(old) if str_of(old, "kind") == "secret" => {
                        return Err(bad(format!(
                            "{k} is a secret, and the chat can't set a secret. Tell the person to change it under Environments"
                        )));
                    }
                    Some(old) if str_of(old, "value") == v => continue,
                    Some(old) => c.rows.push(row(k, str_of(old, "value"), v.clone())),
                    None => c.rows.push(row(k, "", format!("{v} (new)"))),
                }
                set.insert(k.clone(), json!(v));
            }
            let mut remove = vec![];
            for k in a
                .get("remove")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let k = k.as_str().unwrap_or("");
                let Some(old) = now.get(k) else {
                    return Err(bad(format!("There is no variable {k:?} to remove")));
                };
                let old = if str_of(old, "kind") == "secret" {
                    MASK.to_string()
                } else {
                    str_of(old, "value").to_string()
                };
                c.rows.push(row(k, old, "removed"));
                remove.push(k);
            }
            if c.rows.is_empty() {
                return Err(bad("There is nothing to change"));
            }
            c.title = format!(
                "Change {} in {}",
                count(c.rows.len(), "variable"),
                str_of(&e, "name")
            );
            c.target = format!("{} environment", str_of(&e, "name"));
            c.stamp = stamp(&[&vars]);
            vec![step(
                "PATCH",
                format!("/api/environments/{}/variables", esc(id)),
                Some(json!({"set": set, "remove": remove})),
            )]
        }
        _ => return Err(bad(format!("There is no tool {name}"))),
    };
    // The panel shows what the model may see, no more.
    c.title = mask.text(&c.title);
    c.target = mask.text(&c.target);
    for r in &mut c.rows {
        let old = hide(mask, &r.label, &r.old);
        let new = hide(mask, &r.label, &r.new);
        (r.old, r.new) = sides((&r.old, &old), (&r.new, &new), r.label == "Auth");
    }
    Ok(Plan { change: c, steps })
}

/// One side of a row without its secrets. What the preview itself adds stays readable.
fn hide(mask: &Masker, label: &str, side: &str) -> String {
    if matches!(side, "" | "removed" | "(empty)") {
        return side.into();
    }
    // auth_text has already hidden the credentials.
    if label == "Auth" {
        return mask.text(side);
    }
    let added = [" (new)", " (off)"].into_iter().find(|a| side.ends_with(a));
    let value = side.strip_suffix(added.unwrap_or("")).unwrap_or(side);
    let v = mask.value(&json!({"key": label, "value": value}));
    plain(&v["value"]) + added.unwrap_or("")
}

/// Both sides of a row as the preview shows them, each given as it is and with its secrets
/// hidden. Of a long value only what changes is shown, with how much was left out in between.
/// `whole` is for a text whose raw side already hides values, so that a change of one can't be
/// told from it.
fn sides(old: (&str, &str), new: (&str, &str), whole: bool) -> (String, String) {
    let long = |s: &str| s.chars().count() > WHOLE;
    if !whole
        && !old.0.is_empty()
        && !matches!(new.0, "" | "removed" | "(empty)")
        && (long(old.1) || long(new.1))
        && let (Some(o), Some(n)) = (lines(old), lines(new))
    {
        let (o, n) = changed_lines(&o, &n);
        return (cut_old(&o), n);
    }
    (cut_old(old.1), new.1.into())
}

/// The lines of a text, each as it is and as it is shown. None when hiding a value moved the
/// lines, so that one can't be told from the other.
fn lines<'a>((raw, seen): (&'a str, &'a str)) -> Option<Vec<(&'a str, &'a str)>> {
    let (raw, seen): (Vec<_>, Vec<_>) = (raw.split('\n').collect(), seen.split('\n').collect());
    let same = raw.len() == seen.len()
        && raw
            .iter()
            .zip(&seen)
            .all(|(r, s)| r == s || s.contains(MASK));
    same.then(|| raw.into_iter().zip(seen).collect())
}

/// Lines are compared as they are, so a changed line shows even when only its hidden value
/// changes.
fn changed_lines(old: &[(&str, &str)], new: &[(&str, &str)]) -> (String, String) {
    let until = Instant::now() + Duration::from_millis(500);
    let (mut o, mut n): (Vec<String>, Vec<String>) = (vec![], vec![]);
    let mut gap = false;
    for op in capture_diff_slices_deadline(Algorithm::Myers, old, new, Some(until)) {
        if let DiffOp::Equal { len, .. } = op {
            n.push(format!("… {} …", count(len, "unchanged line")));
            gap = true;
            continue;
        }
        let (gone, come) = (&old[op.old_range()], &new[op.new_range()]);
        if gap && !o.is_empty() && !gone.is_empty() {
            o.push("…".into());
        }
        gap = false;
        if come.is_empty() {
            n.push(format!("… {} removed …", count(gone.len(), "line")));
        }
        if gone.len() == come.len() {
            for (a, b) in gone.iter().zip(come) {
                let (a, b) = changed_part(a.1, b.1);
                o.push(a);
                n.push(b);
            }
        } else {
            o.extend(gone.iter().map(|l| l.1.to_string()));
            n.extend(come.iter().map(|l| l.1.to_string()));
        }
    }
    (o.join("\n"), n.join("\n"))
}

/// A long line that changes in one place, such as JSON on one line, without its unchanged start
/// and end. One with a hidden value stays whole: that value may have changed too.
fn changed_part(old: &str, new: &str) -> (String, String) {
    const AROUND: usize = 60;
    let (a, b): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    if a.len().max(b.len()) <= WHOLE || old.contains(MASK) || new.contains(MASK) {
        return (old.into(), new.into());
    }
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[start..]
        .iter()
        .rev()
        .zip(b[start..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (start, end) = (start.saturating_sub(AROUND), end.saturating_sub(AROUND));
    let left_out = |n: usize| match n {
        0 => String::new(),
        n => format!("… {} …", count(n, "unchanged character")),
    };
    let part = |s: &[char]| {
        let middle: String = s[start..s.len() - end].iter().collect();
        format!("{}{middle}{}", left_out(start), left_out(end))
    };
    (part(&a), part(&b))
}

fn cut_old(s: &str) -> String {
    match s.char_indices().nth(MOST_OLD) {
        Some((i, _)) => format!(
            "{}\n… {} not shown …",
            &s[..i],
            count(s[i..].chars().count(), "more character")
        ),
        None => s.into(),
    }
}

fn only_collection(c: &Value) -> Result<(), Refused> {
    if str_of(c, "kind") == "collection" {
        Ok(())
    } else {
        Err(bad(format!(
            "{} is not a collection, so it can't be renamed or deleted here",
            str_of(c, "name")
        )))
    }
}

fn color(a: &Args) -> Result<&str, Refused> {
    let c = arg(a, "color");
    let hex = c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit());
    if c.is_empty() || hex {
        Ok(c)
    } else {
        Err(bad("color is written as #RRGGBB"))
    }
}

/// The fields of a request the chat may set, each of its type.
fn fields(a: &Args, new: bool) -> Result<Args, Refused> {
    let mut out = Map::new();
    for (k, v) in a {
        let ok = match k.as_str() {
            "name" => v.as_str().is_some_and(|s| !s.trim().is_empty()),
            "method" | "url" | "folder" | "bodyMode" | "body" | "preScript" | "postScript" => {
                v.is_string()
            }
            "headers" | "params" => v
                .as_array()
                .is_some_and(|l| l.iter().all(|x| x["key"].is_string())),
            "auth" => v["type"].is_string(),
            "settings" => v.is_object(),
            "collectionId" | "collection" if new => v.is_string() || v.is_null(),
            _ => return Err(bad(format!("{k} can't be set here"))),
        };
        if !ok {
            return Err(bad(format!("{k} is not of the right kind")));
        }
        // Where a new request goes is looked up, not stored as it was given.
        if k == "collection" {
            continue;
        }
        let mut v = v.clone();
        if k == "method" {
            v = json!(v.as_str().unwrap_or("").to_uppercase());
        }
        // A row without "enabled" would be stored as switched off.
        if matches!(k.as_str(), "headers" | "params") {
            for x in v.as_array_mut().into_iter().flatten() {
                if x.get("enabled").is_none() {
                    x["enabled"] = json!(true);
                }
            }
        }
        out.insert(k.clone(), v);
    }
    Ok(out)
}

/// "Bearer token {{api_token}}"
fn auth_text(a: &Value) -> String {
    let kind = match str_of(a, "type") {
        "" | "inherit" => return "Inherit".into(),
        "none" => return "No auth".into(),
        "bearer" => "Bearer token",
        "basic" => "Basic",
        "apikey" => "API key",
        "oauth2" => "OAuth 2.0",
        "jwt" => "JWT",
        "awsv4" => "AWS Signature",
        "digest" => "Digest",
        k => k,
    };
    let mut parts = vec![kind.to_string()];
    for (k, v) in a.as_object().into_iter().flatten() {
        if k != "type" && !plain(v).is_empty() {
            let v = plain(v);
            parts.push(
                if crate::mask::sensitive(k) || (k == "value" && kind == "API key") {
                    // A variable is shown, a value written out is not.
                    match v.starts_with("{{") && v.ends_with("}}") && v.matches("{{").count() == 1 {
                        true => v,
                        false => MASK.into(),
                    }
                } else {
                    v
                },
            );
        }
    }
    parts.join(" ")
}

/// What changes between two requests, field by field, headers and parameters row by row.
fn difference(old: &Value, new: &Value) -> Vec<Row> {
    let mut rows = vec![];
    for (k, label) in [
        ("name", "Name"),
        ("method", "Method"),
        ("url", "URL"),
        ("folder", "Folder"),
        ("auth", "Auth"),
        ("params", "Param"),
        ("headers", "Header"),
        ("bodyMode", "Body type"),
        ("body", "Body"),
        ("preScript", "Pre-request script"),
        ("postScript", "Tests"),
        ("settings", "Settings"),
    ] {
        let (o, n) = (&old[k], &new[k]);
        if o == n || (o.is_null() && matches!(n, Value::String(s) if s.is_empty())) {
            continue;
        }
        match k {
            "auth" => {
                let (o, n) = (auth_text(o), auth_text(n));
                rows.push(row(
                    label,
                    if old.get("auth").is_some() {
                        o
                    } else {
                        String::new()
                    },
                    n,
                ));
            }
            "headers" | "params" => rows.extend(pair_rows(o, n)),
            "settings" => {
                let keys: BTreeSet<&String> = [o, n]
                    .iter()
                    .flat_map(|v| v.as_object().into_iter().flatten().map(|(k, _)| k))
                    .collect();
                for key in keys {
                    if o[key] != n[key] {
                        rows.push(row(key, plain(&o[key]), plain(&n[key])));
                    }
                }
            }
            _ => {
                let gone = str_of(new, k).is_empty();
                let n = if gone {
                    "(empty)".into()
                } else {
                    n.as_str().unwrap_or("").to_string()
                };
                rows.push(row(label, o.as_str().unwrap_or(""), n));
            }
        }
    }
    rows
}

/// Rows of headers or parameters that come, go or change. A name can stand more than once.
fn pair_rows(old: &Value, new: &Value) -> Vec<Row> {
    let items = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let line = |v: &Value| {
        let off = if v["enabled"] == json!(false) {
            " (off)"
        } else {
            ""
        };
        format!("{}{off}", str_of(v, "value"))
    };
    let mut left = items(old);
    let mut rows = vec![];
    let mut fresh = vec![];
    for n in items(new) {
        match left.iter().position(|o| *o == n) {
            Some(i) => {
                left.remove(i);
            }
            None => fresh.push(n),
        }
    }
    for n in fresh {
        let i = left.iter().position(|o| o["key"] == n["key"]);
        let o = i.map(|i| line(&left.remove(i))).unwrap_or_default();
        rows.push(row(str_of(&n, "key"), o, line(&n)));
    }
    rows.extend(
        left.iter()
            .map(|o| row(str_of(o, "key"), line(o), "removed")),
    );
    if rows.is_empty() && old != new {
        rows.push(row("Order", "", "changed"));
    }
    rows
}

fn update_title(name: &str, new: &Value, rows: &[Row]) -> String {
    let [r] = rows else {
        return format!("Change {} in {name}", count(rows.len(), "field"));
    };
    match r.label.as_str() {
        "Name" => format!("Rename {name}"),
        "Auth" => match str_of(&new["auth"], "type") {
            "bearer" => format!("Set a Bearer token on {name}"),
            _ => format!("Change the auth of {name}"),
        },
        "Folder" => format!("Move {name}"),
        l @ ("Method" | "URL" | "Body" | "Body type" | "Tests" | "Pre-request script") => {
            let l = if matches!(l, "URL") {
                l.to_string()
            } else {
                l.to_lowercase()
            };
            format!("Change the {l} of {name}")
        }
        l if r.old.is_empty() => format!("Add {l} to {name}"),
        l if r.new == "removed" => format!("Remove {l} from {name}"),
        l => format!("Change {l} in {name}"),
    }
}

/// The environment a send uses: its id, name and variables.
async fn chosen_environment(
    ws: &dyn Workspace,
    id: &str,
) -> Result<(String, String, Value), Refused> {
    let (active, items) = environments(ws).await?;
    let want = if id.is_empty() { active.as_str() } else { id };
    let Some(e) = items.iter().find(|e| str_of(e, "id") == want) else {
        if id.is_empty() {
            return Ok((String::new(), String::new(), json!([])));
        }
        return Err(Refused {
            status: 404,
            message: format!("There is no environment {id:?}"),
        });
    };
    Ok((
        want.to_string(),
        str_of(e, "name").to_string(),
        variables(ws, want).await?,
    ))
}

/// The host a request calls, with its variables filled in; the URL itself when it can't be told.
async fn host(ws: &dyn Workspace, doc: &Value, vars: &Value) -> String {
    let mut known: BTreeMap<String, String> = BTreeMap::new();
    let owner = [str_of(doc, "collectionId"), str_of(doc, "apiId")]
        .into_iter()
        .find(|s| !s.is_empty());
    let mut add = |list: &Value| {
        for v in list.as_array().into_iter().flatten() {
            if v["enabled"] != json!(false) && str_of(v, "kind") != "secret" {
                known.insert(str_of(v, "key").into(), str_of(v, "value").into());
            }
        }
    };
    if let Some(id) = owner
        && let Ok(s) = ws
            .read(&format!("/api/collections/{}/settings", esc(id)))
            .await
    {
        add(&s["variables"]);
    }
    add(vars);
    let mut u = str_of(doc, "url").trim().to_string();
    // A variable may hold another one.
    for _ in 0..5 {
        for (k, v) in &known {
            u = u.replace(&format!("{{{{{k}}}}}"), v);
        }
    }
    let with_scheme = if u.contains("://") || u.starts_with("{{") {
        u.clone()
    } else {
        format!("http://{u}")
    };
    let start = with_scheme
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .to_string();
    match url::Url::parse(&start) {
        Ok(p)
            if p.host_str()
                .is_some_and(|h| !h.contains('{') && !h.contains('%')) =>
        {
            let h = p.host_str().unwrap_or("");
            p.port().map_or(h.to_string(), |port| format!("{h}:{port}"))
        }
        _ if u.is_empty() => "No URL yet".into(),
        _ => str_of(doc, "url").to_string(),
    }
}

// ----- apply -----

/// Does what a preview showed, when what it was made from is still the same.
pub async fn apply(
    ws: &dyn Workspace,
    change: &Change,
    mask: &Masker,
) -> Result<Applied, NotApplied> {
    if is_read(&change.tool) {
        return Err(bad("This is not a change").into());
    }
    let plan = match plan_raw(ws, &change.tool, &change.args, mask).await {
        Ok(p) => p,
        // What it was about is gone, or already is this way.
        Err(r) if matches!(r.status, 400 | 404) => return Err(NotApplied::OutOfDate),
        Err(r) => return Err(r.into()),
    };
    if plan.change.stamp != change.stamp {
        return Err(NotApplied::OutOfDate);
    }
    let all = plan.steps.len();
    let mut last = Value::Null;
    for (i, s) in plan.steps.into_iter().enumerate() {
        last = ws.write(s.method, &s.path, s.body).await.map_err(|mut r| {
            if i > 0 {
                r.message = format!("Stopped after {i} of {all} requests: {}", r.message);
            }
            NotApplied::Refused(r)
        })?;
    }
    Ok(outcome(&plan.change, &last, mask))
}

fn outcome(c: &Change, answer: &Value, mask: &Masker) -> Applied {
    let id = || {
        let given = arg(&c.args, "id");
        let made = str_of(answer, "id");
        if made.is_empty() { given } else { made }.to_string()
    };
    let mut out = Applied::default();
    match c.tool.as_str() {
        "create_request" | "update_request" => out.request_id = id(),
        "create_collection" | "rename_collection" => out.collection_id = id(),
        "create_environment" | "update_environment" | "set_environment_variables" => {
            out.environment_id = arg(&c.args, "id").to_string();
            if out.environment_id.is_empty() {
                out.environment_id = id();
            }
        }
        "send_request" => {
            let r = &answer["result"];
            let mut s = status_line(r);
            if !str_of(r, "error").is_empty() {
                s = format!("{s}: {}", str_of(r, "error"));
            }
            out.summary = mask.text(&format!("{s}, {} ms", r["durationMs"]));
            out.request_id = arg(&c.args, "id").to_string();
            out.history_id = str_of(answer, "historyId").to_string();
        }
        // A workspace that runs no tests says itself what came of the run.
        "run_collection" if !str_of(answer, "summary").is_empty() => {
            out.summary = mask.text(str_of(answer, "summary"));
        }
        "run_collection" => {
            let n = |k: &str| answer[k].as_i64().unwrap_or(0);
            out.summary = format!("{} passed, {} failed", n("passed"), n("failed"));
            if n("errors") > 0 {
                out.summary = format!("{}, {} with errors", out.summary, n("errors"));
            }
        }
        _ => {}
    }
    out
}
