//! requara-cli mcp: a Model Context Protocol server over stdio that wraps the Requara HTTP
//! API, so Claude Code, Codex and other MCP clients can read and change collections, folders,
//! requests and environments, send requests, run collections and read History.
//!
//! ```text
//! claude mcp add requara -- requara-cli mcp --server https://requara.example.com --key rk_…
//! codex mcp add requara -- requara-cli mcp --server https://requara.example.com --key rk_…
//! ```
//!
//! Every call carries X-Requara-Client: mcp. The server refuses those calls unless the key's
//! user has turned on MCP access in Settings, and records each change in the audit log as that
//! user, marked MCP. What a key may do is set by its scopes. Secret variable values never leave
//! the server: the API returns secrets by name only.

use std::io::{BufRead, Read, Write};

use reqwest::Method;

use crate::client::{Client, Result, array, path_escape, query_escape, wrong_type};
use crate::json::{self, Value, map, object};
use crate::same_name;

const PROTOCOL_VERSION: &str = "2025-06-18";

/// The longest message read.
const MAX_LINE: u64 = 64 << 20;

type Call = fn(&Client, &Value) -> Result<Value>;

struct Tool {
    name: &'static str,
    description: &'static str,
    /// Each is "name:type:description"; a leading "*" marks it required.
    params: &'static [&'static str],
    hint: Option<&'static str>,
    call: Call,
}

const READ_ONLY: Option<&str> = Some("readOnlyHint");
const DESTRUCTIVE: Option<&str> = Some("destructiveHint");

impl Tool {
    fn describe(&self) -> Value {
        let mut properties = map(vec![]);
        let mut required = vec![];
        for param in self.params {
            let mut parts = param.splitn(3, ':');
            let mut part = || parts.next().unwrap_or("");
            let (name, kind, description) = (part(), part(), part());
            let name = match name.strip_prefix('*') {
                Some(name) => {
                    required.push(name.into());
                    name
                }
                None => name,
            };
            let about = object([("description", description.into()), ("type", kind.into())]);
            properties.set(name, about);
        }
        let schema = object([
            ("properties", properties),
            ("required", Value::Arr(required)),
            ("type", "object".into()),
        ]);
        let mut fields = vec![
            ("name".to_string(), self.name.into()),
            ("description".to_string(), self.description.into()),
            ("inputSchema".to_string(), schema),
        ];
        if let Some(hint) = self.hint {
            fields.push(("annotations".into(), object([(hint, Value::Bool(true))])));
        }
        Value::Obj(fields)
    }
}

fn need(args: &Value, keys: &[&str]) -> Result<()> {
    match keys.iter().find(|k| arg(args, k).is_empty()) {
        Some(k) => Err(format!("{k} is required")),
        None => Ok(()),
    }
}

/// An argument that is text, "" otherwise. Unlike a field of an answer, its name must match
/// exactly.
fn arg<'a>(args: &'a Value, key: &str) -> &'a str {
    exact(args, key).and_then(Value::as_str).unwrap_or("")
}

fn exact<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn path(prefix: &str, id: &str, suffix: &str) -> String {
    format!("/api/{prefix}/{}{suffix}", path_escape(id))
}

/// The text a variable is saved as: a string as it is, anything else as the JSON it was given
/// as, so 1000000 stays 1000000.
fn variable_text(v: &Value) -> Result<String> {
    match v {
        Value::Null => Err("null is not a value: give text, or name the variable in remove".into()),
        Value::Str(s) => Ok(s.clone()),
        v => Ok(v.compact_plain()),
    }
}

fn done() -> Value {
    object([("ok", Value::Bool(true))])
}

fn collections(c: &Client) -> Result<Vec<Value>> {
    array(c.get("/api/collections")?, "main.treeCollection")
}

fn find_collection(c: &Client, id: &str) -> Result<Value> {
    collections(c)?
        .into_iter()
        .find(|col| col.text("id") == id || same_name(col.text("name"), id))
        .ok_or_else(|| format!("no collection \"{id}\""))
}

/// The ids of the requests in a collection's folder.
fn folder_requests(c: &Client, args: &Value) -> Result<Vec<String>> {
    let col = find_collection(c, arg(args, "collection"))?;
    let folder = arg(args, "folder");
    let ids: Vec<String> = col
        .items("folders")
        .iter()
        .filter(|f| f.text("name") == folder)
        .flat_map(|f| f.items("requests"))
        .map(|r| r.text("id").to_string())
        .collect();
    if ids.is_empty() {
        return Err(format!("no folder \"{folder}\" in {}", col.text("name")));
    }
    Ok(ids)
}

/// Writes a request back with some fields changed and the rest as it was read.
fn patch_request(c: &Client, id: &str, changes: &[(String, Value)]) -> Result<Value> {
    let path = path("requests", id, "");
    let mut cur = match c.get(&path)? {
        v @ (Value::Obj(_) | Value::Null) => v,
        v => return Err(wrong_type(&v, "map[string]interface {}")),
    };
    for (k, v) in changes {
        cur.set(k, v.clone());
    }
    c.call(Method::PUT, &path, Some(&cur))
}

/// A field list of an answer in the order the tools have always given it.
fn list_or_null(v: &Value, key: &str, item: impl Fn(&Value) -> Value) -> Value {
    match v.get(key) {
        Some(Value::Arr(items)) => Value::Arr(items.iter().map(item).collect()),
        _ => Value::Null,
    }
}

fn list_collections(c: &Client, _: &Value) -> Result<Value> {
    let answer = c.get("/api/collections")?;
    if answer == Value::Null {
        return Ok(Value::Null);
    }
    let request = |r: &Value| {
        object([
            ("id", r.text("id").into()),
            ("name", r.text("name").into()),
            ("method", r.text("method").into()),
        ])
    };
    let folder = |f: &Value| {
        object([
            ("name", f.text("name").into()),
            ("requests", list_or_null(f, "requests", request)),
        ])
    };
    let cols = array(answer, "main.treeCollection")?;
    let col = |col: &Value| {
        object([
            ("id", col.text("id").into()),
            ("kind", col.text("kind").into()),
            ("name", col.text("name").into()),
            ("folders", list_or_null(col, "folders", folder)),
        ])
    };
    Ok(Value::Arr(cols.iter().map(col).collect()))
}

fn create_collection(c: &Client, a: &Value) -> Result<Value> {
    need(a, &["name"])?;
    let body = object([("name", arg(a, "name").into())]);
    c.call(Method::POST, "/api/collections", Some(&body))
}

fn rename_collection(c: &Client, a: &Value) -> Result<Value> {
    need(a, &["id", "name"])?;
    let body = object([("name", arg(a, "name").into())]);
    let path = path("collections", arg(a, "id"), "");
    c.call(Method::PATCH, &path, Some(&body))?;
    Ok(done())
}

fn delete(c: &Client, prefix: &str, a: &Value) -> Result<Value> {
    need(a, &["id"])?;
    c.call(Method::DELETE, &path(prefix, arg(a, "id"), ""), None)?;
    Ok(done())
}

fn read(c: &Client, prefix: &str, a: &Value) -> Result<Value> {
    need(a, &["id"])?;
    c.get(&path(prefix, arg(a, "id"), ""))
}

fn list_folders(c: &Client, a: &Value) -> Result<Value> {
    need(a, &["collection"])?;
    let col = find_collection(c, arg(a, "collection"))?;
    let folder = |f: &Value| {
        object([
            ("name", f.text("name").into()),
            ("requests", (f.items("requests").len() as i64).into()),
        ])
    };
    Ok(Value::Arr(
        col.items("folders").iter().map(folder).collect(),
    ))
}

fn rename_folder(c: &Client, a: &Value) -> Result<Value> {
    need(a, &["collection", "folder", "name"])?;
    let ids = folder_requests(c, a)?;
    let change = [("folder".to_string(), arg(a, "name").into())];
    for id in &ids {
        patch_request(c, id, &change)?;
    }
    Ok(object([("moved", (ids.len() as i64).into())]))
}

fn delete_folder(c: &Client, a: &Value) -> Result<Value> {
    need(a, &["collection", "folder"])?;
    let ids = folder_requests(c, a)?;
    for id in &ids {
        c.call(Method::DELETE, &path("requests", id, ""), None)?;
    }
    Ok(object([("deleted", (ids.len() as i64).into())]))
}

fn create_request(c: &Client, a: &Value) -> Result<Value> {
    need(a, &["name"])?;
    c.call(Method::POST, "/api/requests", Some(a))
}

fn update_request(c: &Client, a: &Value) -> Result<Value> {
    match exact(a, "changes") {
        Some(Value::Obj(changes)) if !arg(a, "id").is_empty() => {
            patch_request(c, arg(a, "id"), changes)
        }
        _ => Err("id and changes are required".into()),
    }
}

fn send_request(c: &Client, a: &Value) -> Result<Value> {
    need(a, &["id"])?;
    let body = object([("environmentId", arg(a, "environmentId").into())]);
    let path = path("requests", arg(a, "id"), "/send");
    c.call(Method::POST, &path, Some(&body))
}

fn run_collection(c: &Client, a: &Value) -> Result<Value> {
    need(a, &["id"])?;
    let mut body = object([("environmentId", arg(a, "environmentId").into())]);
    if let Some(Value::Num(n)) = exact(a, "iterations") {
        let n = n.parse::<f64>().unwrap_or(0.0) as i64;
        body.set("iterations", n.into());
    }
    let path = path("collections", arg(a, "id"), "/run");
    c.call(Method::POST, &path, Some(&body))
}

fn get_environment(c: &Client, a: &Value) -> Result<Value> {
    need(a, &["id"])?;
    let vars = c.get(&path("environments", arg(a, "id"), "/variables"))?;
    if vars == Value::Null {
        return Ok(Value::Null);
    }
    let shown = |v: &Value| {
        // The server doesn't return a secret's value either.
        let secret = v.text("kind") == "secret";
        let value = if secret { "" } else { v.text("value") };
        let mut fields = vec![
            ("key".to_string(), v.text("key").into()),
            ("value".to_string(), value.into()),
            ("kind".to_string(), v.text("kind").into()),
            ("enabled".to_string(), Value::Bool(v.flag("enabled"))),
            ("hasValue".to_string(), Value::Bool(v.flag("hasValue"))),
        ];
        if v.flag("keep") {
            fields.push(("keep".into(), Value::Bool(true)));
        }
        Value::Obj(fields)
    };
    let vars = array(vars, "main.variable")?;
    Ok(Value::Arr(vars.iter().map(shown).collect()))
}

fn create_environment(c: &Client, a: &Value) -> Result<Value> {
    need(a, &["name"])?;
    let body = object([
        ("color", arg(a, "color").into()),
        ("name", arg(a, "name").into()),
    ]);
    c.call(Method::POST, "/api/environments", Some(&body))
}

fn update_environment(c: &Client, a: &Value) -> Result<Value> {
    need(a, &["id"])?;
    let mut body = map(vec![]);
    for k in ["name", "color"] {
        if !arg(a, k).is_empty() {
            body.set(k, arg(a, k).into());
        }
    }
    let path = path("environments", arg(a, "id"), "");
    c.call(Method::PATCH, &path, Some(&body))?;
    Ok(done())
}

/// One PATCH: the server merges under a lock, so a concurrent edit to other variables is never
/// overwritten.
fn set_environment_variables(c: &Client, a: &Value) -> Result<Value> {
    need(a, &["id"])?;
    let mut body = map(vec![]);
    for k in ["set", "secrets"] {
        let mut texts = map(vec![]);
        if let Some(Value::Obj(values)) = exact(a, k) {
            for (name, v) in values {
                let text = variable_text(v).map_err(|e| format!("{k}.{name}: {e}"))?;
                texts.set(name, text.into());
            }
        }
        body.set(k, texts);
    }
    let remove = exact(a, "remove").map_or(&[][..], Value::list);
    let remove = remove
        .iter()
        .map(|v| variable_text(v).map(Value::Str))
        .collect::<Result<_>>()
        .map_err(|e| format!("remove: {e}"))?;
    body.set("remove", Value::Arr(remove));
    let path = path("environments", arg(a, "id"), "/variables");
    let saved = c.call(Method::PATCH, &path, Some(&body))?;
    let names = array(saved, "main.variable")?
        .iter()
        .map(|v| v.text("key").into())
        .collect();
    Ok(object([("variables", Value::Arr(names))]))
}

fn list_history(c: &Client, a: &Value) -> Result<Value> {
    let query: Vec<String> = ["method", "q"]
        .iter()
        .filter(|k| !arg(a, k).is_empty())
        .map(|k| format!("{k}={}", query_escape(arg(a, k))))
        .collect();
    c.get(&format!("/api/history?{}", query.join("&")))
}

/// The tools. Their names, arguments and answers are what MCP clients are set up with, so they
/// stay as they are (tests/recorded.rs compares them with a recording).
const TOOLS: &[Tool] = &[
    Tool {
        name: "list_collections",
        description: "List collections (and APIs and Scratch) with their folders and requests.",
        params: &[],
        hint: READ_ONLY,
        call: list_collections,
    },
    Tool {
        name: "create_collection",
        description: "Create a collection.",
        params: &["*name:string:collection name"],
        hint: None,
        call: create_collection,
    },
    Tool {
        name: "rename_collection",
        description: "Rename a collection.",
        params: &["*id:string:collection id", "*name:string:new name"],
        hint: None,
        call: rename_collection,
    },
    Tool {
        name: "delete_collection",
        description: "Delete a collection and its requests. Recently deleted in Requara can bring it back, without secret values.",
        params: &["*id:string:collection id"],
        hint: DESTRUCTIVE,
        call: |c, a| delete(c, "collections", a),
    },
    Tool {
        name: "list_folders",
        description: "List a collection's folders and how many requests each holds. A folder exists while it holds a request: create one with create_request and a folder name.",
        params: &["*collection:string:collection id or name"],
        hint: READ_ONLY,
        call: list_folders,
    },
    Tool {
        name: "rename_folder",
        description: "Rename a folder (moves its requests to the new folder name).",
        params: &[
            "*collection:string:collection id or name",
            "*folder:string:folder name",
            "*name:string:new folder name",
        ],
        hint: None,
        call: rename_folder,
    },
    Tool {
        name: "delete_folder",
        description: "Delete a folder and every request in it. Recently deleted in Requara can bring them back, without secret values.",
        params: &[
            "*collection:string:collection id or name",
            "*folder:string:folder name",
        ],
        hint: DESTRUCTIVE,
        call: delete_folder,
    },
    Tool {
        name: "get_request",
        description: "Read a saved request: method, URL, params, headers, body, auth, scripts.",
        params: &["*id:string:request id"],
        hint: READ_ONLY,
        call: |c, a| read(c, "requests", a),
    },
    Tool {
        name: "create_request",
        description: "Create a request. Without collectionId it goes to Scratch.",
        params: &[
            "*name:string:request name",
            "method:string:HTTP method (default GET)",
            "url:string:URL; {{variables}} allowed",
            "collectionId:string:collection id",
            "folder:string:folder name",
            "headers:array:[{key, value, enabled}]",
            "params:array:[{key, value, enabled}]",
            "bodyMode:string:none, raw, json, form, urlencoded…",
            "body:string:request body",
            "preScript:string:JavaScript that runs before the request; env.set(name, value) saves a variable",
            "postScript:string:JavaScript test script, e.g. test(\"status is 200\", () => expect(res.status).toBe(200)); res.json is the parsed body, res.body the raw text",
        ],
        hint: None,
        call: create_request,
    },
    Tool {
        name: "update_request",
        description: "Change a request: only the fields given in changes are replaced (name, method, url, folder, headers, params, bodyMode, body, auth, preScript, postScript, settings). Scripts are JavaScript; a test reads res.status, res.json (the parsed body) and res.body (the raw text).",
        params: &["*id:string:request id", "*changes:object:fields to change"],
        hint: None,
        call: update_request,
    },
    Tool {
        name: "delete_request",
        description: "Delete a request. Recently deleted in Requara can bring it back, without secret values.",
        params: &["*id:string:request id"],
        hint: DESTRUCTIVE,
        call: |c, a| delete(c, "requests", a),
    },
    Tool {
        name: "send_request",
        description: "Send a saved request and return its response. The value of every secret stored in the workspace is shown as •••••••• wherever it appears, in the request and in the response (headers, body, logs); a secret shorter than 4 characters is not masked.",
        params: &[
            "*id:string:request id",
            "environmentId:string:environment id (default: your active one)",
        ],
        hint: None,
        call: send_request,
    },
    Tool {
        name: "run_collection",
        description: "Run every request in a collection and return the test results.",
        params: &[
            "*id:string:collection id",
            "environmentId:string:environment id",
            "iterations:integer:how many times (default 1)",
        ],
        hint: None,
        call: run_collection,
    },
    Tool {
        name: "list_environments",
        description: "List environments.",
        params: &[],
        hint: READ_ONLY,
        call: |c, _| c.get("/api/environments"),
    },
    Tool {
        name: "get_environment",
        description: "Read an environment's variables. Secrets show by name only, never their value.",
        params: &["*id:string:environment id"],
        hint: READ_ONLY,
        call: get_environment,
    },
    Tool {
        name: "create_environment",
        description: "Create an environment.",
        params: &["*name:string:environment name", "color:string:#RRGGBB"],
        hint: None,
        call: create_environment,
    },
    Tool {
        name: "update_environment",
        description: "Rename an environment or change its colour.",
        params: &[
            "*id:string:environment id",
            "name:string:new name",
            "color:string:#RRGGBB",
        ],
        hint: None,
        call: update_environment,
    },
    Tool {
        name: "delete_environment",
        description: "Delete an environment and its variables. Recently deleted in Requara can bring it back, without its secret values.",
        params: &["*id:string:environment id"],
        hint: DESTRUCTIVE,
        call: |c, a| delete(c, "environments", a),
    },
    Tool {
        name: "set_environment_variables",
        description: "Set or remove variables in an environment; other variables, and stored secrets, stay as they are.",
        params: &[
            "*id:string:environment id",
            "set:object:{key: value} to add or change (plain variables)",
            "secrets:object:{key: value} to add or change as secrets",
            "remove:array:keys to remove",
        ],
        hint: None,
        call: set_environment_variables,
    },
    Tool {
        name: "list_history",
        description: "Read History: the latest sent requests (up to 200).",
        params: &[
            "q:string:filter by URL text or status",
            "method:string:HTTP method",
        ],
        hint: READ_ONLY,
        call: list_history,
    },
    Tool {
        name: "get_history",
        description: "Read one History entry: the request sent and the response, with secret values shown as ••••••••.",
        params: &["*id:string:history id"],
        hint: READ_ONLY,
        call: |c, a| read(c, "history", a),
    },
];

/// Answers MCP JSON-RPC messages, one per line, until input ends.
pub fn serve(
    c: &Client,
    mut input: impl BufRead,
    mut out: impl Write,
    version: &str,
) -> Result<()> {
    let mut line = vec![];
    loop {
        line.clear();
        let n = (&mut input)
            .take(MAX_LINE)
            .read_until(b'\n', &mut line)
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        if n as u64 == MAX_LINE {
            return Err("bufio.Scanner: token too long".into());
        }
        let text = String::from_utf8_lossy(&line);
        if let Some(reply) = answer(c, text.trim(), version) {
            writeln!(out, "{}", reply.compact())
                .and_then(|()| out.flush())
                .map_err(|e| format!("write /dev/stdout: {}", crate::data::os_error(&e)))?;
        }
    }
}

/// The reply to one message; none for a blank line or a notification.
fn answer(c: &Client, line: &str, version: &str) -> Option<Value> {
    if line.is_empty() {
        return None;
    }
    let text_or_missing =
        |v: &Value, key: &str| matches!(v.get(key), None | Some(Value::Null | Value::Str(_)));
    let message = json::parse(line.as_bytes()).ok().filter(|m| {
        matches!(m, Value::Obj(_) | Value::Null)
            && text_or_missing(m, "jsonrpc")
            && text_or_missing(m, "method")
    });
    let Some(message) = message else {
        return Some(failure(Value::Null, -32700, "parse error".into()));
    };
    let id = message.get("id")?.clone();
    let nothing = Value::Null;
    let params = message.get("params").unwrap_or(&nothing);
    Some(match message.text("method") {
        "initialize" => {
            let asked = params.text("protocolVersion");
            let version_used = if asked.is_empty() {
                PROTOCOL_VERSION
            } else {
                asked
            };
            let instructions = "Requara API client data: collections, folders, requests, \
                environments and History. Secret variable values are never returned.";
            success(
                id,
                object([
                    ("capabilities", object([("tools", map(vec![]))])),
                    ("instructions", instructions.into()),
                    ("protocolVersion", version_used.into()),
                    (
                        "serverInfo",
                        object([("name", "requara".into()), ("version", version.into())]),
                    ),
                ]),
            )
        }
        "ping" => success(id, map(vec![])),
        "tools/list" => {
            let tools = TOOLS.iter().map(Tool::describe).collect();
            success(id, object([("tools", Value::Arr(tools))]))
        }
        "tools/call" => {
            let name = params.text("name");
            let Some(tool) = TOOLS.iter().find(|t| t.name == name) else {
                return Some(failure(id, -32602, format!("unknown tool {name}")));
            };
            let args = match params.get("arguments") {
                Some(v @ Value::Obj(_)) => v.clone(),
                _ => map(vec![]),
            };
            let content = |text: String| {
                let text = object([("text", text.into()), ("type", "text".into())]);
                ("content", Value::Arr(vec![text]))
            };
            success(
                id,
                match (tool.call)(c, &args) {
                    Ok(v) => object([content(v.indented())]),
                    Err(e) => object([content(e), ("isError", Value::Bool(true))]),
                },
            )
        }
        method => failure(id, -32601, format!("method not found: {method}")),
    })
}

fn success(id: Value, result: Value) -> Value {
    object([("id", id), ("jsonrpc", "2.0".into()), ("result", result)])
}

fn failure(id: Value, code: i64, message: String) -> Value {
    let error = object([("code", code.into()), ("message", message.into())]);
    object([("error", error), ("id", id), ("jsonrpc", "2.0".into())])
}
