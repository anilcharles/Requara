//! Collections from other tools: Bruno (its JSON export, an OpenCollection file, or a .zip of a
//! collection's folder, in .bru or YAML) and Insomnia (its v5 YAML and the older v4 JSON).
//! [`parse`] also reads what Requara itself and Postman write, telling them apart by their
//! content, so every app has one Import.
//!
//! Each reader makes a tree of folders and requests, which [`Builder::finish`] turns into a
//! collection: a Requara folder has no auth, headers or scripts of its own, so what a folder
//! gives its requests is copied onto each of them. What can't be carried over is said in
//! [`Imported::left_out`].

mod bru;
mod bruno;
mod insomnia;
mod scripts;
mod zipped;

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;
use serde_json::Value;

use super::model::{Auth, Collection, Kv, Request};
use super::yaml_size::{self, Refused, Size};
use super::{files, postman};

/// The most requests one import makes.
const MAX_REQUESTS: usize = 20_000;
/// The most environments one import makes.
const MAX_ENVIRONMENTS: usize = 100;
/// The most values (texts, numbers, lists and mappings) read from a file.
const MAX_VALUES: u64 = 1_000_000;
/// The most text an imported collection may hold, what folders copy onto requests included.
const MAX_TEXT: usize = 50 << 20;
/// How deep folders may be nested.
const MAX_DEPTH: usize = 30;

/// An environment that came with a collection.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Environment {
    pub name: String,
    pub variables: Vec<EnvVariable>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct EnvVariable {
    pub key: String,
    pub value: String,
    /// A secret, whose value the export doesn't hold.
    pub secret: bool,
    pub enabled: bool,
}

/// What an import makes. It reads as a [`Collection`] with two more fields.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Imported {
    #[serde(flatten)]
    pub collection: Collection,
    pub environments: Vec<Environment>,
    /// What the file had that the collection doesn't, a sentence each.
    #[serde(rename = "leftOut")]
    pub left_out: Vec<String>,
}

/// Said of a file that is none of the formats [`parse`] reads.
const UNKNOWN: &str = "this isn't a Postman, Bruno or Insomnia collection";

/// Reads a collection file of any supported format.
pub fn parse(data: &str) -> Result<Imported, String> {
    let data = data.strip_prefix('\u{feff}').unwrap_or(data);
    let postman = || {
        postman::parse_postman(data.as_bytes()).map(|collection| Imported {
            collection,
            ..Imported::default()
        })
    };
    let unknown = || Err(UNKNOWN.to_string());
    let value = if data.trim_start().starts_with(['{', '[']) {
        check_json(data)?;
        match serde_json::from_str::<Value>(data) {
            Ok(v) => v,
            Err(e) => return Err(format!("{UNKNOWN}. The file isn't valid JSON: {e}")),
        }
    } else {
        match yaml(data)? {
            Some(v) if is_opencollection(&v) || insomnia::is_v5(&v) => v,
            _ => return unknown(),
        }
    };
    if value.get("info").is_some() && value.get("item").is_some() {
        return postman();
    }
    if insomnia::is_v5(&value) {
        insomnia::parse_v5(&value)
    } else if insomnia::is_v4(&value) {
        insomnia::parse_v4(&value)
    } else if is_opencollection(&value) {
        bruno::parse_opencollection(&value)
    } else if bruno::is_export(&value) {
        bruno::parse_export(&value)
    } else if value.get("info").is_some() || value.get("item").is_some() {
        postman() // which words what is missing
    } else {
        unknown()
    }
}

/// Reads the .zip of a Bruno collection's folder; None when the zip isn't one.
pub fn parse_bruno_zip(data: &[u8]) -> Result<Option<Imported>, String> {
    zipped::bruno(data)
}

/// Reads a .zip: a Requara Export as files, or a Bruno collection's folder.
pub fn parse_zip(data: &[u8]) -> Result<Imported, String> {
    match zipped::bruno(data)? {
        Some(imported) => Ok(imported),
        None => files::parse_files(data).map(|collection| Imported {
            collection,
            ..Imported::default()
        }),
    }
}

fn is_opencollection(v: &Value) -> bool {
    v.get("opencollection").is_some()
}

/// A YAML document, once it is known to be of a size that can be read. None when it isn't YAML.
fn yaml(data: &str) -> Result<Option<Value>, String> {
    let max = Size {
        nodes: MAX_VALUES,
        text: MAX_TEXT as u64,
    };
    yaml_size::measure(data, max).map_err(|e| match e {
        Refused::Values => too_many_values(),
        Refused::Text => too_large(),
        Refused::Endless => "an alias refers to itself".to_string(),
    })?;
    Ok(serde_yaml_ng::from_str(data).ok())
}

/// Refuses JSON with more values than an import may hold, before it is built in memory.
fn check_json(data: &str) -> Result<(), String> {
    let (mut values, mut in_text, mut escaped) = (0u64, false, false);
    for b in data.bytes() {
        if in_text {
            match b {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => in_text = false,
                _ => {}
            }
        } else {
            match b {
                b'"' => in_text = true,
                b',' | b'[' | b'{' => values += 1,
                _ => {}
            }
        }
    }
    if values > MAX_VALUES {
        return Err(too_many_values());
    }
    Ok(())
}

fn too_many_environments() -> String {
    format!("the file has too many environments: at most {MAX_ENVIRONMENTS} can be imported")
}

fn too_many_values() -> String {
    format!("the file holds too much: at most {MAX_VALUES} values can be imported")
}

fn too_large() -> String {
    format!(
        "the collection is too large: at most {} MB of text can be imported",
        MAX_TEXT >> 20
    )
}

/// The text of a scalar; empty for anything else.
fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        // OpenCollection's typed values and descriptions: {type, data} and {content, type}.
        Some(Value::Object(m)) => text(m.get("data").or_else(|| m.get("content"))),
        _ => String::new(),
    }
}

/// The text at a path of keys.
fn at(v: &Value, path: &[&str]) -> String {
    text(path.iter().try_fold(v, |v, k| v.get(k)))
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn flag(v: &Value, key: &str) -> Option<bool> {
    match v.get(key) {
        Some(Value::Bool(b)) => Some(*b),
        Some(Value::String(s)) if s == "true" || s == "false" => Some(s == "true"),
        _ => None,
    }
}

fn kv(key: String, value: String, enabled: bool) -> Kv {
    Kv {
        key,
        value,
        description: String::new(),
        enabled,
    }
}

fn auth(kind: &str) -> Auth {
    Auth {
        kind: kind.into(),
        ..Auth::default()
    }
}

/// What a folder or a collection gives the requests in it.
#[derive(Debug, Clone, Default)]
struct Shared {
    /// None, or "inherit": what the folder above gives.
    auth: Option<Auth>,
    headers: Vec<Kv>,
    pre: String,
    post: String,
}

#[derive(Debug)]
// A tree is a handful of folders among many boxed requests.
#[allow(clippy::large_enum_variant)]
enum Node {
    Folder {
        name: String,
        shared: Shared,
        children: Vec<Node>,
    },
    Request(Box<Request>),
}

/// Gathers what is left out: each thing once, with how often or where.
#[derive(Debug, Default)]
struct Notes(BTreeMap<&'static str, (usize, Vec<String>)>);

impl Notes {
    /// The most names a sentence lists.
    const SHOWN: usize = 3;

    fn add(&mut self, what: &'static str, name: &str) {
        let (count, names) = self.0.entry(what).or_default();
        *count += 1;
        if names.len() < Self::SHOWN && !name.is_empty() && !names.iter().any(|n| n == name) {
            names.push(name.chars().take(60).collect());
        }
    }

    fn sentences(self) -> Vec<String> {
        self.0
            .into_iter()
            .map(|(what, (count, names))| {
                if names.is_empty() {
                    return what.to_string();
                }
                let more = count.saturating_sub(names.len());
                let more = if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                };
                format!("{what}: {}{more}", names.join(", "))
            })
            .collect()
    }
}

/// A collection as it is read.
#[derive(Debug, Default)]
struct Builder {
    name: String,
    description: String,
    variables: Vec<Kv>,
    shared: Shared,
    nodes: Vec<Node>,
    environments: Vec<Environment>,
    notes: Notes,
}

/// The text a request holds, to count what an import makes.
fn weight(r: &Request) -> usize {
    let kvs = |l: &[Kv]| -> usize {
        l.iter()
            .map(|k| k.key.len() + k.value.len() + k.description.len() + 16)
            .sum()
    };
    let a = &r.auth;
    r.folder.len()
        + r.name.len()
        + r.url.len()
        + r.body.len()
        + r.pre_script.len()
        + r.post_script.len()
        + kvs(&r.headers)
        + kvs(&r.params)
        + a.token.len()
        + a.password.len()
        + a.value.len()
        + a.client_secret.len()
        + a.secret.len()
        + a.payload.len()
        + r.form_data
            .iter()
            .map(|f| f.key.len() + f.value.len() + 16)
            .sum::<usize>()
        + r.messages.iter().map(|m| m.body.len() + 16).sum::<usize>()
}

/// Two scripts, the outer one first. Each is in a block of its own, so that both may declare
/// the same name.
fn join_scripts(outer: &str, inner: &str) -> String {
    match (outer.trim().is_empty(), inner.trim().is_empty()) {
        (true, _) => inner.to_string(),
        (_, true) => outer.to_string(),
        _ => format!("{{\n{outer}\n}}\n{{\n{inner}\n}}"),
    }
}

/// The folder's headers, then the request's own, which win.
fn join_headers(outer: &[Kv], inner: Vec<Kv>) -> Vec<Kv> {
    if outer.is_empty() {
        return inner;
    }
    let own: HashSet<String> = inner
        .iter()
        .filter(|i| i.enabled)
        .map(|i| i.key.to_ascii_lowercase())
        .collect();
    let mut out: Vec<Kv> = outer
        .iter()
        .filter(|h| h.enabled && !own.contains(&h.key.to_ascii_lowercase()))
        .cloned()
        .collect();
    out.extend(inner);
    out
}

impl Builder {
    fn finish(mut self) -> Result<Imported, String> {
        if self.environments.len() > MAX_ENVIRONMENTS {
            return Err(too_many_environments());
        }
        if self.name.trim().is_empty() {
            self.name = "Imported collection".into();
        }
        let mut collection_auth = self.shared.auth.take().unwrap_or_else(|| auth("inherit"));
        if collection_auth.kind.is_empty() {
            collection_auth = auth("inherit");
        }
        let mut collection = Collection {
            name: self.name,
            description: self.description,
            variables: self.variables,
            auth: collection_auth,
            pre_script: self.shared.pre,
            post_script: self.shared.post,
            requests: Vec::new(),
        };
        let mut used = collection.pre_script.len() + collection.post_script.len();
        // The collection's headers have no place of their own: its requests get them.
        let top = Shared {
            headers: self.shared.headers,
            ..Shared::default()
        };
        flatten(self.nodes, "", &top, 0, &mut used, &mut collection.requests)?;
        Ok(Imported {
            collection,
            environments: self.environments,
            left_out: self.notes.sentences(),
        })
    }
}

fn flatten(
    nodes: Vec<Node>,
    folder: &str,
    shared: &Shared,
    depth: usize,
    used: &mut usize,
    out: &mut Vec<Request>,
) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(format!("folders are nested more than {MAX_DEPTH} deep"));
    }
    for node in nodes {
        match node {
            Node::Folder {
                name,
                shared: own,
                children,
            } => {
                // An empty folder has nothing to give its settings to.
                if !has_requests(&children) {
                    continue;
                }
                let path = if folder.is_empty() {
                    name
                } else {
                    format!("{folder} / {name}")
                };
                let inner = Shared {
                    auth: own
                        .auth
                        .filter(|a| !matches!(a.kind.as_str(), "" | "inherit"))
                        .or_else(|| shared.auth.clone()),
                    headers: join_headers(&shared.headers, own.headers),
                    pre: join_scripts(&shared.pre, &own.pre),
                    post: join_scripts(&shared.post, &own.post),
                };
                if path.len() + inner.pre.len() + inner.post.len() > MAX_TEXT {
                    return Err(too_large());
                }
                flatten(children, &path, &inner, depth + 1, used, out)?;
            }
            Node::Request(mut r) => {
                if out.len() >= MAX_REQUESTS {
                    return Err(format!(
                        "the file has too many requests: at most {MAX_REQUESTS} can be imported"
                    ));
                }
                r.folder = folder.to_string();
                if matches!(r.auth.kind.as_str(), "" | "inherit") {
                    r.auth = shared.auth.clone().unwrap_or_else(|| auth("inherit"));
                }
                r.headers = join_headers(&shared.headers, std::mem::take(&mut r.headers));
                r.pre_script = join_scripts(&shared.pre, &r.pre_script);
                r.post_script = join_scripts(&shared.post, &r.post_script);
                if r.method.is_empty() {
                    r.method = "GET".into();
                }
                if r.body_mode.is_empty() {
                    r.body_mode = "none".into();
                }
                if r.name.is_empty() {
                    r.name = format!("{} {}", r.method, r.url);
                }
                *used += weight(&r);
                if *used > MAX_TEXT {
                    return Err(too_large());
                }
                out.push(*r);
            }
        }
    }
    Ok(())
}

fn has_requests(nodes: &[Node]) -> bool {
    nodes.iter().any(|n| match n {
        Node::Request(_) => true,
        Node::Folder { children, .. } => has_requests(children),
    })
}

/// A URL without its query, when the query is listed in params; else the params of the query.
fn split_query(url: &str, listed: Vec<Kv>) -> (String, Vec<Kv>) {
    let Some((base, query)) = url.split_once('?') else {
        return (url.to_string(), listed);
    };
    if !listed.is_empty() {
        return (base.to_string(), listed);
    }
    let params = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            kv(k.into(), v.into(), true)
        })
        .collect();
    (base.to_string(), params)
}

/// Puts path parameters where the URL names them (":id"); one without a value becomes {{id}}.
fn fill_path(url: &str, values: &[(String, String)]) -> String {
    if values.is_empty() {
        return url.to_string();
    }
    let mut named: HashMap<&str, &str> = HashMap::new();
    for (k, v) in values {
        named.entry(k).or_insert(v);
    }
    // The host and port have colons of their own.
    let start = url.find("://").map_or(0, |i| i + 3);
    let Some(slash) = url[start..].find('/').map(|i| i + start) else {
        return url.to_string();
    };
    let path = url[slash..]
        .split('/')
        .map(|part| {
            let Some(name) = part.strip_prefix(':') else {
                return part.to_string();
            };
            match named.get(name) {
                Some(v) if !v.is_empty() => v.to_string(),
                Some(_) => format!("{{{{{name}}}}}"),
                None => part.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("/");
    format!("{}{path}", &url[..slash])
}

/// A GraphQL body as Requara keeps it.
fn graphql_body(query: &str, variables: &str) -> String {
    let variables = variables.trim();
    let variables: Value = if variables.is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(variables).unwrap_or_else(|_| Value::String(variables.into()))
    };
    serde_json::to_string_pretty(&serde_json::json!({"query": query, "variables": variables}))
        .unwrap_or_default()
}

/// A form-urlencoded body from its enabled rows.
fn urlencoded<'a>(rows: impl Iterator<Item = &'a Kv>) -> String {
    rows.filter(|r| r.enabled)
        .map(|r| {
            format!(
                "{}={}",
                super::curl::query_escape(&r.key),
                super::curl::query_escape(&r.value)
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}

#[cfg(test)]
mod tests;
