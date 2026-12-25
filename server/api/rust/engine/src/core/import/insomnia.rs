//! Insomnia exports: the v5 YAML it writes now (`type: collection.insomnia.rest/5.0`) and the
//! v4 JSON of earlier versions (a flat list of resources with parent ids).

use std::collections::HashMap;

use serde_json::Value;

use super::scripts;
use super::{
    Builder, EnvVariable, Environment, Imported, MAX_DEPTH, MAX_ENVIRONMENTS, Node, Shared, auth,
    fill_path, flag, graphql_body, kv, list, split_query, text, too_large, too_many_environments,
    urlencoded,
};
use crate::core::model::{Auth, FormField, Kv, Message, Request, RequestFile};

const DOCS: &str = "Descriptions of requests, folders or the collection";
const SCRIPTS: &str = "Scripts to check, which use what Requara's scripts don't have";
const FILES: &str = "Files attached to a body (choose them again)";
const TAGS: &str = "Template tags Requara has no variable for (kept as written)";
const AUTH: &str = "Kinds of auth Requara doesn't have (set to no auth)";
const IMPLICIT: &str = "OAuth 2.0 implicit flow (the token is kept, to renew by hand)";
const GRPC: &str = "gRPC requests";
const FOLDER_ENV: &str = "Variables of folders";
const SECRETS: &str = "Values of secret variables (the export holds them encrypted)";
const PAYLOADS: &str = "Saved WebSocket messages";
const OTHER: &str = "Mock servers, test suites, the API design and the cookie jar";
/// The most flattened variables of one environment.
const MAX_ENV_VARIABLES: usize = 5_000;
/// The longest name of a flattened variable.
const MAX_ENV_NAME: usize = 500;

pub(super) fn is_v5(v: &Value) -> bool {
    let kind = text(v.get("type"));
    kind.starts_with("collection.insomnia.rest/5") || kind.starts_with("spec.insomnia.rest/5")
}

pub(super) fn is_v4(v: &Value) -> bool {
    v.get("__export_format").is_some() && v.get("resources").is_some_and(Value::is_array)
}

/// Insomnia's templates in Requara's terms: `{{ _.name }}` is `{{name}}`, and the tags for a
/// new id or the time are built-in variables.
fn template(b: &mut Builder, s: &str, place: &str) -> String {
    if !s.contains("{{") && !s.contains("{%") {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    loop {
        // One scan for either opening: two would read the rest once for each template.
        let next = rest
            .as_bytes()
            .windows(2)
            .position(|w| w == b"{{" || w == b"{%");
        let Some(start) = next else { break };
        let close = if rest[start..].starts_with("{{") {
            "}}"
        } else {
            "%}"
        };
        let Some(len) = rest[start + 2..].find(close) else {
            break;
        };
        let inside = rest[start + 2..start + 2 + len].trim();
        let whole = &rest[start..start + len + 4];
        out.push_str(&rest[..start]);
        if close == "}}" {
            let name = inside
                .strip_prefix("_.")
                .or_else(|| inside.strip_prefix("_[").and_then(|n| n.strip_suffix(']')))
                .unwrap_or(inside)
                .trim_matches(['\'', '"']);
            if !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "$_.-".contains(c))
            {
                out.push_str("{{");
                out.push_str(name);
                out.push_str("}}");
            } else {
                b.notes.add(TAGS, place);
                out.push_str(whole);
            }
        } else {
            let mut words = inside.split_whitespace();
            let tag = words.next().unwrap_or_default();
            let kind = words
                .next()
                .unwrap_or_default()
                .trim_matches(['\'', '"', ',']);
            match (tag, kind) {
                ("uuid", _) => out.push_str("{{$uuid}}"),
                ("now", "iso-8601" | "") => out.push_str("{{$isoTimestamp}}"),
                ("now", "unix" | "s") => out.push_str("{{$timestamp}}"),
                _ => {
                    b.notes.add(TAGS, place);
                    out.push_str(whole);
                }
            }
        }
        rest = &rest[start + len + 4..];
    }
    out.push_str(rest);
    out
}

fn field(b: &mut Builder, v: &Value, key: &str, place: &str) -> String {
    template(b, &text(v.get(key)), place)
}

fn rows(b: &mut Builder, v: &Value, key: &str, place: &str) -> Vec<Kv> {
    list(v, key)
        .iter()
        .filter(|r| !text(r.get("name")).is_empty() || !text(r.get("value")).is_empty())
        .map(|r| {
            let mut row = kv(
                field(b, r, "name", place),
                field(b, r, "value", place),
                flag(r, "disabled") != Some(true),
            );
            row.description = text(r.get("description"));
            row
        })
        .collect()
}

/// An authentication block. None when it is empty, which inherits.
fn authentication(b: &mut Builder, a: Option<&Value>, place: &str) -> Option<Auth> {
    let a = a.filter(|a| a.as_object().is_some_and(|m| !m.is_empty()))?;
    if flag(a, "disabled") == Some(true) {
        return Some(auth("none"));
    }
    let kind = text(a.get("type"));
    let mut t = |k: &str| field(b, a, k, place);
    Some(match kind.as_str() {
        "" => return None,
        "none" => auth("none"),
        "bearer" => {
            let token = t("token");
            let prefix = t("prefix");
            // Another prefix than Bearer is a header Requara sends as written.
            if prefix.is_empty() || prefix == "Bearer" {
                Auth {
                    token,
                    ..auth("bearer")
                }
            } else {
                Auth {
                    key: "Authorization".into(),
                    value: format!("{prefix} {token}"),
                    location: "header".into(),
                    ..auth("apikey")
                }
            }
        }
        "basic" | "digest" => Auth {
            username: t("username"),
            password: t("password"),
            ..auth(&kind)
        },
        "apikey" => Auth {
            key: t("key"),
            value: t("value"),
            location: match t("addTo").as_str() {
                "queryParams" => "query".into(),
                _ => "header".into(),
            },
            ..auth("apikey")
        },
        "iam" => Auth {
            access_key: t("accessKeyId"),
            secret_key: t("secretAccessKey"),
            session_token: t("sessionToken"),
            region: t("region"),
            service: t("service"),
            ..auth("awsv4")
        },
        "oauth2" => {
            let out = Auth {
                token: String::new(),
                token_url: t("accessTokenUrl"),
                auth_url: t("authorizationUrl"),
                client_id: t("clientId"),
                client_secret: t("clientSecret"),
                scope: t("scope"),
                audience: t("audience"),
                username: t("username"),
                password: t("password"),
                ..auth("oauth2")
            };
            let grant = match text(a.get("grantType")).as_str() {
                g @ ("client_credentials" | "password" | "authorization_code") => g.to_string(),
                other => {
                    if other == "implicit" {
                        b.notes.add(IMPLICIT, place);
                    }
                    "manual".into()
                }
            };
            Auth {
                grant_type: grant,
                pkce: if flag(a, "usePkce") == Some(true) {
                    if text(a.get("pkceMethod")) == "plain" {
                        "plain".into()
                    } else {
                        "S256".into()
                    }
                } else {
                    String::new()
                },
                client_auth: if flag(a, "credentialsInBody") == Some(true) {
                    "body".into()
                } else {
                    String::new()
                },
                ..out
            }
        }
        _ => {
            b.notes.add(AUTH, place);
            auth("none")
        }
    })
}

/// The scripts before and after, from the v5 names or the v4 ones.
fn scripts_of(b: &mut Builder, v: &Value, place: &str) -> (String, String) {
    let pick = |v5: &str, v4: &str| {
        let code = text(v.get("scripts").and_then(|s| s.get(v5)));
        if code.is_empty() {
            text(v.get(v4))
        } else {
            code
        }
    };
    let pre = scripts::from_insomnia(&pick("preRequest", "preRequestScript"));
    let post = scripts::from_insomnia(&pick("afterResponse", "afterResponseScript"));
    if scripts::needs_a_look(&pre) || scripts::needs_a_look(&post) {
        b.notes.add(SCRIPTS, place);
    }
    (pre, post)
}

fn described(b: &mut Builder, v: &Value, place: &str) {
    let description =
        text(v.get("description")) + &text(v.get("meta").and_then(|m| m.get("description")));
    if !description.trim().is_empty() {
        b.notes.add(DOCS, place);
    }
}

/// A folder's headers, auth and scripts; `env` is the name of its variables' field.
fn folder(b: &mut Builder, v: &Value, env: &str, name: &str) -> Shared {
    described(b, v, name);
    if v.get(env)
        .and_then(Value::as_object)
        .is_some_and(|m| !m.is_empty())
    {
        b.notes.add(FOLDER_ENV, name);
    }
    let (pre, post) = scripts_of(b, v, name);
    Shared {
        auth: authentication(b, v.get("authentication"), name),
        headers: rows(b, v, "headers", name),
        pre,
        post,
    }
}

/// A request, the same fields in both formats. `websocket` tells the kind.
fn request(b: &mut Builder, v: &Value, name: String, websocket: bool) -> Request {
    described(b, v, &name);
    let mut r = Request {
        name: name.clone(),
        method: text(v.get("method")).to_uppercase(),
        ..Request::default()
    };
    let url = field(b, v, "url", &name);
    // Insomnia sends the URL's query and the listed parameters after it.
    let (url, mut params) = split_query(&url, Vec::new());
    params.extend(rows(b, v, "parameters", &name));
    let path: Vec<(String, String)> = rows(b, v, "pathParameters", &name)
        .into_iter()
        .map(|p| (p.key, p.value))
        .collect();
    r.url = fill_path(&url, &path);
    r.params = params;
    r.headers = rows(b, v, "headers", &name);
    r.auth = authentication(b, v.get("authentication"), &name).unwrap_or_else(|| auth("inherit"));
    let empty = Value::Null;
    let body = v.get("body").unwrap_or(&empty);
    if websocket {
        r.kind = "websocket".into();
        r.method = "GET".into();
    } else {
        let mime = text(body.get("mimeType"));
        let mime = mime.split(';').next().unwrap_or_default().trim();
        let content = text(body.get("text"));
        match mime {
            "application/x-www-form-urlencoded" => {
                let fields = rows(b, body, "params", &name);
                r.body_mode = "form-urlencoded".into();
                r.body = urlencoded(fields.iter());
            }
            "multipart/form-data" => {
                r.body_mode = "form-data".into();
                for p in list(body, "params") {
                    let file = text(p.get("type")) == "file";
                    let mut f = FormField {
                        key: field(b, p, "name", &name),
                        kind: if file { "file" } else { "text" }.into(),
                        enabled: flag(p, "disabled") != Some(true),
                        ..FormField::default()
                    };
                    if file {
                        let path = text(p.get("fileName"));
                        f.file_name = path.rsplit(['/', '\\']).next().unwrap_or_default().into();
                        b.notes.add(FILES, &name);
                    } else {
                        f.value = field(b, p, "value", &name);
                    }
                    r.form_data.push(f);
                }
            }
            "application/graphql" => {
                let g: Value = serde_json::from_str(&content).unwrap_or(Value::Null);
                let variables = match g.get("variables") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => other.to_string(),
                };
                let query = template(b, &text(g.get("query")), &name);
                let variables = template(b, &variables, &name);
                r.body_mode = "graphql".into();
                r.body = graphql_body(&query, &variables);
            }
            _ if body.get("fileName").is_some() => {
                let path = text(body.get("fileName"));
                r.body_mode = "binary".into();
                r.body_file = Some(RequestFile {
                    name: path.rsplit(['/', '\\']).next().unwrap_or_default().into(),
                    content_type: mime.into(),
                    data: String::new(),
                });
                b.notes.add(FILES, &name);
            }
            _ if !content.is_empty() => {
                r.body = template(b, &content, &name);
                r.body_mode = if mime == "application/json" {
                    "json".into()
                } else {
                    "raw".into()
                };
            }
            _ => {}
        }
    }
    let encode = v
        .get("settings")
        .and_then(|s| flag(s, "encodeUrl"))
        .or_else(|| flag(v, "settingEncodeUrl"));
    r.settings.encode_url = (encode == Some(false)).then_some(false);
    if v.get("settings")
        .map(|s| text(s.get("followRedirects")))
        .unwrap_or_else(|| text(v.get("settingFollowRedirects")))
        == "off"
    {
        r.settings.follow_redirects = Some(false);
    }
    let (pre, post) = scripts_of(b, v, &name);
    r.pre_script = pre;
    r.post_script = post;
    r
}

/// Nested variables under the names a template reads them by: {a: {b: 1}} is a.b.
fn flatten_variables(prefix: &str, v: &Value, depth: usize, out: &mut Vec<(String, String)>) {
    if out.len() > MAX_ENV_VARIABLES {
        return;
    }
    match v {
        Value::Object(m) if depth < MAX_DEPTH => {
            for (k, v) in m {
                let name = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                // No template names one this long, and every variable under it repeats it.
                if name.len() > MAX_ENV_NAME {
                    continue;
                }
                flatten_variables(&name, v, depth + 1, out);
            }
        }
        Value::Null => out.push((prefix.to_string(), String::new())),
        Value::String(s) => out.push((prefix.to_string(), s.clone())),
        other => out.push((prefix.to_string(), other.to_string())),
    }
}

/// The variables of an environment: `data`, and the secrets its `kvPairData` names.
fn variables(b: &mut Builder, env: &Value) -> Result<Vec<EnvVariable>, String> {
    let secrets: Vec<String> = list(env, "kvPairData")
        .iter()
        .filter(|p| text(p.get("type")) == "secret")
        .map(|p| text(p.get("name")))
        .collect();
    let mut flat = Vec::new();
    if let Some(data) = env.get("data") {
        flatten_variables("", data, 0, &mut flat);
    }
    if flat.len() > MAX_ENV_VARIABLES {
        return Err(too_large());
    }
    Ok(flat
        .into_iter()
        .filter(|(k, _)| !k.is_empty())
        .map(|(key, value)| {
            // Secrets are kept under "vault".
            let secret = key
                .strip_prefix("vault.")
                .is_some_and(|k| secrets.iter().any(|s| s == k))
                || secrets.contains(&key);
            if secret {
                b.notes.add(SECRETS, &key);
            }
            let value = if secret {
                String::new()
            } else {
                template(b, &value, &key)
            };
            EnvVariable {
                key,
                value,
                secret,
                enabled: true,
            }
        })
        .collect())
}

/// The base environment's variables are the collection's; each sub-environment is one.
fn environments(b: &mut Builder, base: Option<&Value>, subs: &[&Value]) -> Result<(), String> {
    if let Some(base) = base {
        for v in variables(b, base)? {
            if v.secret {
                // A collection has no secrets: an environment keeps the name.
                match b.environments.first_mut() {
                    Some(e) => e.variables.push(v),
                    None => b.environments.push(Environment {
                        name: "Secrets".into(),
                        variables: vec![v],
                    }),
                }
            } else {
                b.variables.push(kv(v.key, v.value, true));
            }
        }
    }
    for (i, sub) in subs.iter().enumerate() {
        let mut name = text(sub.get("name"));
        if name.is_empty() {
            name = format!("Environment {}", i + 1);
        }
        let variables = variables(b, sub)?;
        if b.environments.len() >= MAX_ENVIRONMENTS {
            return Err(too_many_environments());
        }
        b.environments.push(Environment { name, variables });
    }
    Ok(())
}

fn v5_items(b: &mut Builder, items: &[Value], depth: usize) -> Result<Vec<Node>, String> {
    if depth > MAX_DEPTH {
        return Err(format!("folders are nested more than {MAX_DEPTH} deep"));
    }
    let mut out = Vec::new();
    for item in items {
        let name = text(item.get("name"));
        if let Some(children) = item.get("children").and_then(Value::as_array) {
            let shared = folder(b, item, "environment", &name);
            let children = v5_items(b, children, depth + 1)?;
            out.push(Node::Folder {
                name,
                shared,
                children,
            });
        } else if item.get("protoFileId").is_some() || item.get("protoMethodName").is_some() {
            b.notes.add(GRPC, &name);
        } else if item.get("url").is_some() {
            // A WebSocket request has no method.
            let id = text(item.get("meta").and_then(|m| m.get("id")));
            let websocket = id.starts_with("ws-req") || item.get("method").is_none();
            if websocket {
                b.notes.add(PAYLOADS, &name);
            }
            let r = request(b, item, name, websocket);
            out.push(Node::Request(Box::new(r)));
        }
    }
    Ok(out)
}

pub(super) fn parse_v5(v: &Value) -> Result<Imported, String> {
    let mut b = Builder {
        name: text(v.get("name")),
        ..Builder::default()
    };
    described(&mut b, v, "the collection");
    b.nodes = v5_items(&mut b, list(v, "collection"), 0)?;
    if let Some(env) = v.get("environments") {
        let subs: Vec<&Value> = list(env, "subEnvironments").iter().collect();
        environments(&mut b, Some(env), &subs)?;
    }
    if ["spec", "testSuites", "mockServer"]
        .iter()
        .any(|k| v.get(k).is_some_and(|x| !x.is_null()))
    {
        b.notes.add(OTHER, "");
    }
    b.finish()
}

struct Tree<'a> {
    children: HashMap<&'a str, Vec<&'a Value>>,
    /// Each resource is read once, whatever the parent ids say.
    seen: std::collections::HashSet<&'a str>,
}

fn id_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn v4_items<'a>(
    b: &mut Builder,
    tree: &mut Tree<'a>,
    parent: &'a str,
    depth: usize,
) -> Result<Vec<Node>, String> {
    if depth > MAX_DEPTH {
        return Err(format!("folders are nested more than {MAX_DEPTH} deep"));
    }
    let mut here = tree.children.get(parent).cloned().unwrap_or_default();
    let order = |v: &Value| v.get("metaSortKey").and_then(Value::as_f64).unwrap_or(0.0);
    here.sort_by(|a, b| order(a).total_cmp(&order(b)));
    let mut out = Vec::new();
    for item in here {
        let id = id_of(item, "_id");
        if id.is_empty() || !tree.seen.insert(id) {
            continue;
        }
        let name = text(item.get("name"));
        match id_of(item, "_type") {
            "request_group" => {
                let shared = folder(b, item, "environment", &name);
                let children = v4_items(b, tree, id, depth + 1)?;
                out.push(Node::Folder {
                    name,
                    shared,
                    children,
                });
            }
            "request" => {
                let r = request(b, item, name, false);
                out.push(Node::Request(Box::new(r)));
            }
            "websocket_request" => {
                let mut r = request(b, item, name, true);
                let payloads = tree.children.get(id).cloned().unwrap_or_default();
                for (i, p) in payloads
                    .iter()
                    .filter(|p| id_of(p, "_type") == "websocket_payload")
                    .enumerate()
                {
                    let title = text(p.get("name"));
                    let body = template(b, &text(p.get("value")), &r.name);
                    r.messages.push(Message {
                        id: format!("m{}", i + 1),
                        name: if title.is_empty() {
                            format!("Message {}", i + 1)
                        } else {
                            title
                        },
                        body,
                    });
                }
                out.push(Node::Request(Box::new(r)));
            }
            "grpc_request" => b.notes.add(GRPC, &name),
            _ => {}
        }
    }
    Ok(out)
}

pub(super) fn parse_v4(v: &Value) -> Result<Imported, String> {
    let resources = list(v, "resources");
    let mut tree = Tree {
        children: HashMap::new(),
        seen: Default::default(),
    };
    for r in resources {
        tree.children
            .entry(id_of(r, "parentId"))
            .or_default()
            .push(r);
    }
    let workspaces: Vec<&Value> = resources
        .iter()
        .filter(|r| id_of(r, "_type") == "workspace")
        .collect();
    if workspaces.is_empty() {
        return Err("no collection in the Insomnia export".into());
    }
    let mut b = Builder::default();
    let several = workspaces.len() > 1;
    b.name = if several {
        "Insomnia import".into()
    } else {
        text(workspaces[0].get("name"))
    };
    for workspace in &workspaces {
        let id = id_of(workspace, "_id");
        if !tree.seen.insert(id) {
            continue;
        }
        let name = text(workspace.get("name"));
        described(&mut b, workspace, &name);
        let nodes = v4_items(&mut b, &mut tree, id, 0)?;
        // The base environment is the workspace's; the others are under it.
        let base = tree
            .children
            .get(id)
            .into_iter()
            .flatten()
            .find(|r| id_of(r, "_type") == "environment")
            .copied();
        let subs: Vec<&Value> = base
            .and_then(|e| tree.children.get(id_of(e, "_id")))
            .into_iter()
            .flatten()
            .filter(|r| id_of(r, "_type") == "environment")
            .copied()
            .collect();
        if several {
            // Each workspace is a folder, with its base environment's variables as its own.
            let pre = base
                .and_then(|e| e.get("data"))
                .filter(|d| d.as_object().is_some_and(|m| !m.is_empty()));
            if pre.is_some() {
                b.notes.add(FOLDER_ENV, &name);
            }
            environments(&mut b, None, &subs)?;
            b.nodes.push(Node::Folder {
                name,
                shared: Shared::default(),
                children: nodes,
            });
        } else {
            environments(&mut b, base, &subs)?;
            b.nodes = nodes;
        }
    }
    if resources.iter().any(|r| {
        matches!(
            id_of(r, "_type"),
            "unit_test_suite" | "mock" | "mock_route" | "api_spec" | "proto_file"
        ) && (id_of(r, "_type") != "api_spec" || !text(r.get("contents")).is_empty())
    }) {
        b.notes.add(OTHER, "");
    }
    b.finish()
}
