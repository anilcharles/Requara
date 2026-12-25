//! Bruno collections, in the two shapes Bruno has: its own JSON (the "Bruno Collection" export,
//! and what a .bru file holds) and OpenCollection (the YAML it saves now, one file for a whole
//! collection or one for each request).

use serde_json::Value;

use super::scripts;
use super::{
    Builder, EnvVariable, Environment, Imported, MAX_DEPTH, Node, Shared, at, auth, fill_path,
    flag, graphql_body, kv, list, split_query, text, urlencoded,
};
use crate::core::model::{Auth, Example, FormField, Kv, Message, Request, RequestFile};

const DOCS: &str = "Documentation written on requests, folders or the collection";
const ASSERTIONS: &str = "Assertions Requara has no test for";
const SCRIPTS: &str = "Scripts to check, which use what Requara's scripts don't have";
const FILES: &str = "Files attached to a body (choose them again)";
const DOTENV: &str = "Values Bruno reads from .env files or the process environment";
const AUTH: &str = "Kinds of auth Requara doesn't have (set to no auth)";
const IMPLICIT: &str = "OAuth 2.0 implicit flow (the token is kept, to renew by hand)";
const GRPC: &str = "gRPC requests";
const PROFILE: &str = "AWS profile names";
const CONFIG: &str = "Client certificates, proxy and other collection settings";
const EXTENDS: &str = "Environments that extend another (only their own variables are imported)";
const SECRETS: &str = "Values of secret variables (the export doesn't hold them)";
const EXAMPLES: &str = "Saved examples in .bru files";

/// Bruno's JSON export: a name and a list of items.
pub(super) fn is_export(v: &Value) -> bool {
    v.get("name").is_some() && v.get("items").is_some_and(Value::is_array)
}

/// The rows of a list of `{name, value, enabled}` (Bruno) or `{name, value, disabled}`
/// (OpenCollection).
fn rows(b: &mut Builder, v: &Value, key: &str) -> Vec<Kv> {
    list(v, key)
        .iter()
        .filter(|r| !text(r.get("name")).is_empty() || !text(r.get("value")).is_empty())
        .map(|r| {
            let on = flag(r, "enabled").unwrap_or(true) && flag(r, "disabled") != Some(true);
            let name = text(r.get("name"));
            let value = variables(b, &value_of(r.get("value")), &name);
            let mut row = kv(name, value, on);
            row.description = text(r.get("description"));
            row
        })
        .collect()
}

/// A value, which OpenCollection may give as titled variants, one of them selected.
fn value_of(v: Option<&Value>) -> String {
    match v {
        Some(Value::Array(variants)) => text(
            variants
                .iter()
                .find(|v| flag(v, "selected") == Some(true))
                .or_else(|| variants.first())
                .and_then(|v| v.get("value")),
        ),
        v => text(v),
    }
}

/// Bruno's variables that are Requara's under another name, and a note for those that aren't.
fn variables(b: &mut Builder, s: &str, place: &str) -> String {
    if !s.contains("{{") {
        return s.to_string();
    }
    if s.contains("{{process.env.") {
        b.notes.add(DOTENV, place);
    }
    s.replace("{{$randomUUID}}", "{{$uuid}}")
}

/// Adds the script of one phase, rewritten, and says when it needs a look.
fn script(b: &mut Builder, into: &mut String, code: &str, place: &str) {
    if code.trim().is_empty() {
        return;
    }
    let code = scripts::from_bruno(code);
    if scripts::needs_a_look(&code) {
        b.notes.add(SCRIPTS, place);
    }
    if !into.is_empty() {
        into.push('\n');
    }
    into.push_str(code.trim_end());
}

/// A JavaScript string literal.
fn js(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// Bruno's variables of a folder or request, set before it is sent.
fn pre_variables(rows: &[Kv]) -> String {
    rows.iter()
        .filter(|v| v.enabled && !v.key.is_empty())
        .map(|v| {
            let value = if v.value.contains("{{") {
                format!("pm.variables.replaceIn({})", js(&v.value))
            } else {
                js(&v.value)
            };
            format!("pm.variables.set({}, {value});", js(&v.key))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Variables read from the response, as (name, expression).
fn post_variables(b: &mut Builder, vars: &[(String, String)], place: &str) -> String {
    let code = vars
        .iter()
        .filter(|(name, expr)| !name.is_empty() && !expr.trim().is_empty())
        .map(|(name, expr)| format!("pm.environment.set({}, {expr});", js(name)))
        .collect::<Vec<_>>()
        .join("\n");
    let mut out = String::new();
    script(b, &mut out, &code, place);
    out
}

/// A number as JavaScript's own: strict mode refuses 007.
fn number(v: &str) -> Option<String> {
    let n: f64 = v.parse().ok().filter(|n: &f64| n.is_finite())?;
    let digits = v.trim_start_matches(['+', '-']);
    let padded =
        digits.len() > 1 && digits.starts_with('0') && digits.as_bytes()[1].is_ascii_digit();
    Some(if padded { n.to_string() } else { v.to_string() })
}

/// Assertions, as tests: (expression, operator, value).
fn assertions(b: &mut Builder, list: &[(String, String, String)], place: &str) -> String {
    let mut out = Vec::new();
    for (expr, op, value) in list {
        let literal = |v: &str| {
            let v = v.trim();
            let v = v
                .strip_prefix(['"', '\''])
                .and_then(|v| v.strip_suffix(['"', '\'']))
                .map(|v| (v, true))
                .unwrap_or((v, false));
            match v {
                (v, false) if v == "true" || v == "false" || v == "null" => v.to_string(),
                (v, false) if let Some(n) = number(v) => n,
                (v, _) if v.contains("{{") => format!("pm.variables.replaceIn({})", js(v)),
                (v, _) => js(v),
            }
        };
        let subject = scripts::from_bruno(expr);
        let many = || value.split(',').map(literal).collect::<Vec<_>>().join(", ");
        let v = literal(value);
        let check = match op.as_str() {
            "eq" => format!("to.eql({v})"),
            "neq" => format!("not.eql({v})"),
            "gt" => format!("to.be.above({v})"),
            "gte" => format!("to.be.at.least({v})"),
            "lt" => format!("to.be.below({v})"),
            "lte" => format!("to.be.at.most({v})"),
            "contains" => format!("to.include({v})"),
            "notContains" => format!("not.include({v})"),
            "length" => format!("to.have.lengthOf({v})"),
            "in" => format!("to.be.oneOf([{}])", many()),
            "isDefined" => "not.be.undefined".into(),
            "isUndefined" => "to.be.undefined".into(),
            "isNull" => "to.be.null".into(),
            "isTruthy" => "to.be.ok".into(),
            "isFalsy" => "not.be.ok".into(),
            "isEmpty" => "to.be.empty".into(),
            "isNotEmpty" => "not.be.empty".into(),
            "isString" => "to.be.a(\"string\")".into(),
            "isNumber" => "to.be.a(\"number\")".into(),
            "isBoolean" => "to.be.a(\"boolean\")".into(),
            "isArray" => "to.be.a(\"array\")".into(),
            _ => {
                b.notes.add(ASSERTIONS, place);
                continue;
            }
        };
        let title = format!("{expr} {op} {value}");
        out.push(format!(
            "test({}, () => expect({subject}).{check});",
            js(title.trim_end())
        ));
    }
    let mut code = String::new();
    script(b, &mut code, &out.join("\n"), place);
    code
}

fn oauth2(b: &mut Builder, grant: &str, place: &str) -> Auth {
    let grant = match grant {
        "client_credentials" => "client_credentials",
        "password" | "resource_owner_password_credentials" => "password",
        "authorization_code" => "authorization_code",
        other => {
            if other == "implicit" {
                b.notes.add(IMPLICIT, place);
            }
            "manual"
        }
    };
    Auth {
        grant_type: grant.into(),
        ..auth("oauth2")
    }
}

/// Bruno's auth: `{mode, <mode>: {...}}`.
fn export_auth(b: &mut Builder, a: Option<&Value>, place: &str) -> Option<Auth> {
    let a = a?;
    let mode = text(a.get("mode"));
    let empty = Value::Null;
    let c = a.get(mode.as_str()).unwrap_or(&empty);
    let mut t = |k: &str| variables(b, &text(c.get(k)), place);
    Some(match mode.as_str() {
        "" => return None,
        "inherit" => auth("inherit"),
        "none" => auth("none"),
        "bearer" => Auth {
            token: t("token"),
            ..auth("bearer")
        },
        "basic" | "digest" => Auth {
            username: t("username"),
            password: t("password"),
            ..auth(&mode)
        },
        "apikey" => Auth {
            key: t("key"),
            value: t("value"),
            location: match t("placement").as_str() {
                "header" | "" => "header".into(),
                _ => "query".into(),
            },
            ..auth("apikey")
        },
        "awsv4" => {
            let out = Auth {
                access_key: t("accessKeyId"),
                secret_key: t("secretAccessKey"),
                session_token: t("sessionToken"),
                region: t("region"),
                service: t("service"),
                ..auth("awsv4")
            };
            if !t("profileName").is_empty() {
                b.notes.add(PROFILE, place);
            }
            out
        }
        "oauth2" => {
            let placement = t("credentialsPlacement");
            let pkce = flag(c, "pkce") == Some(true);
            let out = Auth {
                token_url: t("accessTokenUrl"),
                auth_url: t("authorizationUrl"),
                client_id: t("clientId"),
                client_secret: t("clientSecret"),
                scope: t("scope"),
                username: t("username"),
                password: t("password"),
                pkce: if pkce { "S256".into() } else { String::new() },
                client_auth: if placement == "body" {
                    "body".into()
                } else {
                    String::new()
                },
                ..Auth::default()
            };
            let grant = oauth2(b, &text(c.get("grantType")), place);
            Auth {
                kind: grant.kind,
                grant_type: grant.grant_type,
                ..out
            }
        }
        _ => {
            b.notes.add(AUTH, place);
            auth("none")
        }
    })
}

/// OpenCollection's auth: "inherit" or `{type, ...}`.
fn oc_auth(b: &mut Builder, a: Option<&Value>, place: &str) -> Option<Auth> {
    let a = a?;
    if a.as_str() == Some("inherit") {
        return Some(auth("inherit"));
    }
    let kind = text(a.get("type"));
    if kind != "oauth2" {
        // The same fields as Bruno's JSON has under the mode's name.
        let mut wrapped = serde_json::Map::new();
        wrapped.insert("mode".into(), kind.clone().into());
        wrapped.insert(kind, a.clone());
        return export_auth(b, Some(&Value::Object(wrapped)), place);
    }
    let mut t = |path: &[&str]| variables(b, &at(a, path), place);
    let out = Auth {
        token_url: t(&["accessTokenUrl"]),
        auth_url: t(&["authorizationUrl"]),
        client_id: t(&["credentials", "clientId"]),
        client_secret: t(&["credentials", "clientSecret"]),
        scope: t(&["scope"]),
        username: t(&["resourceOwner", "username"]),
        password: t(&["resourceOwner", "password"]),
        client_auth: if at(a, &["credentials", "placement"]) == "body" {
            "body".into()
        } else {
            String::new()
        },
        ..Auth::default()
    };
    let pkce = a.get("pkce").map(|p| {
        if flag(p, "disabled") == Some(true) {
            String::new()
        } else if text(p.get("method")) == "plain" {
            "plain".into()
        } else {
            "S256".into()
        }
    });
    let grant = oauth2(b, &text(a.get("flow")), place);
    Some(Auth {
        kind: grant.kind,
        grant_type: grant.grant_type,
        pkce: pkce.unwrap_or_default(),
        ..out
    })
}

fn content_type(headers: &mut Vec<Kv>, value: &str) {
    if !headers
        .iter()
        .any(|h| h.key.eq_ignore_ascii_case("Content-Type"))
    {
        headers.push(kv("Content-Type".into(), value.into(), true));
    }
}

/// A raw body of one of Bruno's text kinds.
fn raw_body(r: &mut Request, kind: &str, body: String) {
    r.body = body;
    r.body_mode = if kind == "json" { "json" } else { "raw" }.into();
    match kind {
        "xml" => content_type(&mut r.headers, "application/xml"),
        "sparql" => content_type(&mut r.headers, "application/sparql-query"),
        _ => {}
    }
}

fn file_body(b: &mut Builder, r: &mut Request, files: &[Value]) {
    let file = files
        .iter()
        .find(|f| flag(f, "selected") == Some(true))
        .or_else(|| files.first());
    let Some(file) = file else { return };
    let path = text(file.get("filePath"));
    r.body_mode = "binary".into();
    r.body_file = Some(RequestFile {
        name: path.rsplit(['/', '\\']).next().unwrap_or_default().into(),
        content_type: text(file.get("contentType")),
        data: String::new(),
    });
    b.notes.add(FILES, &r.name);
}

fn form_body(b: &mut Builder, r: &mut Request, rows: &[Value]) {
    r.body_mode = "form-data".into();
    for f in rows {
        let file = text(f.get("type")) == "file";
        let mut field = FormField {
            key: text(f.get("name")),
            kind: if file { "file" } else { "text" }.into(),
            content_type: text(f.get("contentType")),
            enabled: flag(f, "enabled").unwrap_or(true) && flag(f, "disabled") != Some(true),
            ..FormField::default()
        };
        if file {
            let path = match f.get("value") {
                Some(Value::Array(paths)) => text(paths.first()),
                v => text(v),
            };
            field.file_name = path.rsplit(['/', '\\']).next().unwrap_or_default().into();
            b.notes.add(FILES, &r.name);
        } else {
            field.value = variables(b, &text(f.get("value")), &r.name);
        }
        r.form_data.push(field);
    }
}

fn settings(r: &mut Request, v: Option<&Value>) {
    let Some(v) = v else { return };
    let off = |key: &str| (flag(v, key) == Some(false)).then_some(false);
    r.settings.follow_redirects = off("followRedirects");
    r.settings.encode_url = off("encodeUrl");
    r.settings.timeout_ms = text(v.get("timeout")).parse().unwrap_or(0).max(0);
}

/// The URL and the query and path parameters of a request.
fn address(b: &mut Builder, r: &mut Request, request: &Value) {
    let url = variables(b, &text(request.get("url")), &r.name);
    let (mut query, mut path) = (Vec::new(), Vec::new());
    for p in list(request, "params") {
        let on = flag(p, "enabled").unwrap_or(true) && flag(p, "disabled") != Some(true);
        let name = text(p.get("name"));
        let value = variables(b, &text(p.get("value")), &r.name);
        if text(p.get("type")) == "path" {
            path.push((name, value));
        } else {
            let mut row = kv(name, value, on);
            row.description = text(p.get("description"));
            query.push(row);
        }
    }
    let (url, params) = split_query(&url, query);
    r.url = fill_path(&url, &path);
    r.params = params;
}

fn example(name: String, response: &Value) -> Example {
    let mut headers = Vec::new();
    for h in list(response, "headers") {
        headers.push(kv(text(h.get("name")), text(h.get("value")), true));
    }
    let body = response.get("body");
    Example {
        name,
        status: text(response.get("status")).parse().unwrap_or(0),
        headers,
        body: match body {
            Some(Value::Object(m)) => text(m.get("content").or_else(|| m.get("data"))),
            v => text(v),
        },
    }
}

fn examples(r: &mut Request, v: &Value) {
    for e in list(v, "examples") {
        if let Some(response) = e.get("response") {
            r.examples.push(example(text(e.get("name")), response));
        }
    }
}

/// A request of Bruno's JSON, or of a .bru file: `name`, `type` and `request` as in the export.
pub(super) fn export_request(b: &mut Builder, item: &Value, name: String) -> Option<Request> {
    let kind = text(item.get("type"));
    if kind.starts_with("grpc") {
        b.notes.add(GRPC, &name);
        return None;
    }
    let empty = Value::Null;
    let request = item.get("request").unwrap_or(&empty);
    let mut r = Request {
        name: name.clone(),
        method: text(request.get("method")).to_uppercase(),
        ..Request::default()
    };
    address(b, &mut r, request);
    r.headers = rows(b, request, "headers");
    r.auth = export_auth(b, request.get("auth"), &name).unwrap_or_else(|| auth("none"));
    let body = request.get("body").unwrap_or(&empty);
    let mode = text(body.get("mode"));
    if kind.starts_with("ws") {
        r.kind = "websocket".into();
        r.method = "GET".into();
        for (i, m) in list(body, "ws").iter().enumerate() {
            let title = text(m.get("name"));
            r.messages.push(Message {
                id: format!("m{}", i + 1),
                name: if title.is_empty() {
                    format!("Message {}", i + 1)
                } else {
                    title
                },
                body: variables(b, &text(m.get("content")), &name),
            });
        }
    } else {
        match mode.as_str() {
            "json" | "text" | "xml" | "sparql" => {
                let content = variables(b, &text(body.get(&mode)), &name);
                raw_body(&mut r, &mode, content);
            }
            "formUrlEncoded" | "form-urlencoded" => {
                let fields = rows(b, body, "formUrlEncoded");
                r.body_mode = "form-urlencoded".into();
                r.body = urlencoded(fields.iter());
            }
            "multipartForm" | "multipart-form" => {
                form_body(b, &mut r, list(body, "multipartForm"));
            }
            "file" => file_body(b, &mut r, list(body, "file")),
            "graphql" => {
                let query = variables(b, &at(body, &["graphql", "query"]), &name);
                r.body_mode = "graphql".into();
                r.body = graphql_body(&query, &at(body, &["graphql", "variables"]));
            }
            _ => {}
        }
    }
    settings(
        &mut r,
        item.get("settings").or_else(|| request.get("settings")),
    );
    let shared = export_shared(b, request, &name);
    r.pre_script = shared.pre;
    r.post_script = shared.post;
    if !text(request.get("docs")).trim().is_empty() {
        b.notes.add(DOCS, &name);
    }
    if flag(request, "hasExamples") == Some(true) {
        b.notes.add(EXAMPLES, &name);
    }
    examples(&mut r, item);
    Some(r)
}

/// The auth, headers, variables, scripts, tests and assertions of a `request` of Bruno's JSON:
/// a collection's, a folder's, or a request's own.
pub(super) fn export_shared(b: &mut Builder, request: &Value, place: &str) -> Shared {
    let empty = Value::Null;
    let vars = request.get("vars").unwrap_or(&empty);
    let code = request.get("script").unwrap_or(&empty);
    let mut pre = pre_variables(&rows(b, vars, "req"));
    script(b, &mut pre, &text(code.get("req")), place);
    let read: Vec<(String, String)> = rows(b, vars, "res")
        .into_iter()
        .filter(|v| v.enabled)
        .map(|v| (v.key, v.value))
        .collect();
    let mut post = post_variables(b, &read, place);
    script(b, &mut post, &text(code.get("res")), place);
    let checks: Vec<(String, String, String)> = list(request, "assertions")
        .iter()
        .filter(|a| flag(a, "enabled") != Some(false))
        .map(|a| {
            // "eq 200": the operator, then what it compares with.
            let value = text(a.get("value"));
            let (op, operand) = value.trim().split_once(' ').unwrap_or((value.trim(), ""));
            let (op, operand) = if op.is_empty() || !OPERATORS.contains(&op) {
                ("eq".to_string(), value.clone())
            } else {
                (op.to_string(), operand.to_string())
            };
            (text(a.get("name")), op, operand)
        })
        .collect();
    let tests = assertions(b, &checks, place);
    if !tests.is_empty() {
        post = if post.is_empty() {
            tests
        } else {
            format!("{post}\n{tests}")
        };
    }
    script(b, &mut post, &text(request.get("tests")), place);
    Shared {
        auth: None,
        headers: Vec::new(),
        pre,
        post,
    }
}

/// The names of Bruno's assertion operators, to tell "eq 200" from a bare value.
const OPERATORS: [&str; 28] = [
    "eq",
    "neq",
    "gt",
    "gte",
    "lt",
    "lte",
    "in",
    "notIn",
    "contains",
    "notContains",
    "length",
    "matches",
    "notMatches",
    "startsWith",
    "endsWith",
    "between",
    "isEmpty",
    "isNotEmpty",
    "isNull",
    "isUndefined",
    "isDefined",
    "isTruthy",
    "isFalsy",
    "isJson",
    "isNumber",
    "isString",
    "isBoolean",
    "isArray",
];

/// What a folder or the collection gives its requests, from Bruno's JSON.
pub(super) fn export_folder(b: &mut Builder, request: &Value, place: &str) -> Shared {
    let mut shared = export_shared(b, request, place);
    shared.auth = export_auth(b, request.get("auth"), place);
    shared.headers = rows(b, request, "headers");
    if !text(request.get("docs")).trim().is_empty() {
        b.notes.add(DOCS, place);
    }
    shared
}

fn export_items(b: &mut Builder, items: &[Value], depth: usize) -> Result<Vec<Node>, String> {
    if depth > MAX_DEPTH {
        return Err(format!("folders are nested more than {MAX_DEPTH} deep"));
    }
    let mut out = Vec::new();
    for item in items {
        let name = text(item.get("name"));
        if text(item.get("type")) == "folder" {
            let empty = Value::Null;
            let request = item
                .get("root")
                .and_then(|r| r.get("request"))
                .unwrap_or(&empty);
            let shared = export_folder(b, request, &name);
            let children = export_items(b, list(item, "items"), depth + 1)?;
            out.push(Node::Folder {
                name,
                shared,
                children,
            });
        } else if item.get("request").is_some() {
            out.extend(export_request(b, item, name).map(|r| Node::Request(Box::new(r))));
        }
    }
    Ok(out)
}

/// The variables of an environment, in either shape.
pub(super) fn environment(b: &mut Builder, name: &str, variables_of: &[Value]) {
    let mut env = Environment {
        name: name.to_string(),
        variables: Vec::new(),
    };
    for v in variables_of {
        let key = text(v.get("name"));
        if key.is_empty() {
            continue;
        }
        let secret = flag(v, "secret") == Some(true);
        if secret {
            b.notes.add(SECRETS, &key);
        }
        let value = if secret {
            String::new()
        } else {
            variables(b, &value_of(v.get("value")), &key)
        };
        env.variables.push(EnvVariable {
            key,
            value,
            secret,
            enabled: flag(v, "enabled").unwrap_or(true) && flag(v, "disabled") != Some(true),
        });
    }
    b.environments.push(env);
}

/// What the collection's own config has that stays behind.
pub(super) fn config(b: &mut Builder, config: &Value) {
    let has = |key: &str| {
        config.get(key).is_some_and(|v| match v {
            Value::Array(a) => !a.is_empty(),
            Value::Object(m) => {
                m.get("certs")
                    .and_then(Value::as_array)
                    .is_some_and(|a| !a.is_empty())
                    || m.get("enabled") == Some(&Value::Bool(true))
                    || m.get("config")
                        .and_then(|c| c.get("hostname"))
                        .is_some_and(|h| !text(Some(h)).is_empty())
            }
            _ => false,
        })
    };
    if has("clientCertificates") || has("proxy") || has("protobuf") {
        b.notes.add(CONFIG, "");
    }
}

pub(super) fn parse_export(v: &Value) -> Result<Imported, String> {
    let mut b = Builder {
        name: text(v.get("name")),
        ..Builder::default()
    };
    let empty = Value::Null;
    let request = v
        .get("root")
        .and_then(|r| r.get("request"))
        .unwrap_or(&empty);
    collection_root(&mut b, request);
    b.nodes = export_items(&mut b, list(v, "items"), 0)?;
    for env in list(v, "environments") {
        environment(&mut b, &text(env.get("name")), list(env, "variables"));
    }
    config(&mut b, v.get("brunoConfig").unwrap_or(&empty));
    b.finish()
}

/// The collection's own auth, headers, variables and scripts, from Bruno's JSON.
pub(super) fn collection_root(b: &mut Builder, request: &Value) {
    let empty = Value::Null;
    // Its variables are the collection's, not set by a script.
    let mut without = request.clone();
    let vars = without
        .get_mut("vars")
        .and_then(Value::as_object_mut)
        .and_then(|v| v.remove("req"));
    if let Some(vars) = vars {
        let holder = serde_json::json!({ "req": vars });
        b.variables = rows(b, &holder, "req");
    }
    let request = if request.is_object() {
        &without
    } else {
        &empty
    };
    b.shared = export_folder(b, request, "the collection");
}

// ----- OpenCollection -----

/// What `runtime` and `request` hold: variables, scripts, assertions and actions.
fn oc_shared(b: &mut Builder, v: &Value, variables_too: bool, place: &str) -> Shared {
    let mut pre = if variables_too {
        pre_variables(&rows(b, v, "variables"))
    } else {
        String::new()
    };
    let read: Vec<(String, String)> = list(v, "actions")
        .iter()
        .filter(|a| {
            text(a.get("type")) == "set-variable"
                && text(a.get("phase")) != "before-request"
                && flag(a, "disabled") != Some(true)
        })
        .map(|a| {
            (
                at(a, &["variable", "name"]),
                at(a, &["selector", "expression"]),
            )
        })
        .collect();
    let mut post = post_variables(b, &read, place);
    let of = |kind: &str| {
        list(v, "scripts")
            .iter()
            .filter(|s| text(s.get("type")) == kind)
            .map(|s| text(s.get("code")))
            .collect::<Vec<_>>()
    };
    for code in of("before-request") {
        script(b, &mut pre, &code, place);
    }
    for code in of("after-response") {
        script(b, &mut post, &code, place);
    }
    let checks: Vec<(String, String, String)> = list(v, "assertions")
        .iter()
        .filter(|a| flag(a, "disabled") != Some(true))
        .map(|a| {
            (
                text(a.get("expression")),
                text(a.get("operator")),
                text(a.get("value")),
            )
        })
        .collect();
    let tests = assertions(b, &checks, place);
    if !tests.is_empty() {
        post = if post.is_empty() {
            tests
        } else {
            format!("{post}\n{tests}")
        };
    }
    for code in of("tests") {
        script(b, &mut post, &code, place);
    }
    Shared {
        auth: None,
        headers: Vec::new(),
        pre,
        post,
    }
}

/// The `request` defaults of a collection or folder.
pub(super) fn oc_folder(b: &mut Builder, v: &Value, place: &str) -> Shared {
    let empty = Value::Null;
    let request = v.get("request").unwrap_or(&empty);
    let mut shared = oc_shared(b, request, true, place);
    shared.auth = oc_auth(b, request.get("auth"), place);
    shared.headers = rows(b, request, "headers");
    if v.get("docs")
        .is_some_and(|d| !text(Some(d)).trim().is_empty())
    {
        b.notes.add(DOCS, place);
    }
    shared
}

/// The collection's own auth, headers, variables and scripts, from OpenCollection.
pub(super) fn oc_root(b: &mut Builder, v: &Value) {
    let empty = Value::Null;
    let mut without = v.clone();
    let vars = without
        .get_mut("request")
        .and_then(Value::as_object_mut)
        .and_then(|r| r.remove("variables"));
    if let Some(vars) = vars {
        let holder = serde_json::json!({ "variables": vars });
        b.variables = rows(b, &holder, "variables");
    }
    b.shared = oc_folder(b, &without, "the collection");
    config(b, v.get("config").unwrap_or(&empty));
}

/// The item type of an OpenCollection item: its `info.type`, or the block it has.
fn oc_kind(item: &Value) -> String {
    let kind = at(item, &["info", "type"]);
    if !kind.is_empty() {
        return kind;
    }
    ["http", "graphql", "websocket", "grpc"]
        .into_iter()
        .find(|k| item.get(k).is_some())
        .map(str::to_string)
        .unwrap_or_else(|| "folder".into())
}

pub(super) fn oc_request(b: &mut Builder, item: &Value, name: String) -> Option<Request> {
    let kind = oc_kind(item);
    let empty = Value::Null;
    let request = match kind.as_str() {
        "http" | "graphql" | "websocket" => item.get(&kind).unwrap_or(&empty),
        "grpc" => {
            b.notes.add(GRPC, &name);
            return None;
        }
        // Scripts and apps kept beside the requests are not requests.
        _ => return None,
    };
    let mut r = Request {
        name: name.clone(),
        method: text(request.get("method")).to_uppercase(),
        ..Request::default()
    };
    address(b, &mut r, request);
    r.headers = rows(b, request, "headers");
    r.auth = oc_auth(b, request.get("auth"), &name).unwrap_or_else(|| auth("none"));
    let body = match request.get("body") {
        Some(Value::Array(variants)) => variants
            .iter()
            .find(|v| flag(v, "selected") == Some(true))
            .or_else(|| variants.first())
            .and_then(|v| v.get("body")),
        body => body,
    };
    if kind == "websocket" {
        r.kind = "websocket".into();
        r.method = "GET".into();
        let messages: Vec<(String, String)> = match request.get("message") {
            Some(Value::Array(variants)) => variants
                .iter()
                .map(|v| (text(v.get("title")), at(v, &["message", "data"])))
                .collect(),
            Some(m) => vec![(String::new(), text(m.get("data")))],
            None => Vec::new(),
        };
        for (i, (title, content)) in messages.into_iter().enumerate() {
            r.messages.push(Message {
                id: format!("m{}", i + 1),
                name: if title.is_empty() {
                    format!("Message {}", i + 1)
                } else {
                    title
                },
                body: variables(b, &content, &name),
            });
        }
    } else if let Some(body) = body {
        if kind == "graphql" {
            let query = variables(b, &text(body.get("query")), &name);
            r.body_mode = "graphql".into();
            r.body = graphql_body(&query, &text(body.get("variables")));
        } else {
            let of = text(body.get("type"));
            match of.as_str() {
                "json" | "text" | "xml" | "sparql" => {
                    let content = body.get("data").and_then(Value::as_str).unwrap_or("");
                    let content = variables(b, content, &name);
                    raw_body(&mut r, &of, content);
                }
                "form-urlencoded" => {
                    let fields = rows(b, body, "data");
                    r.body_mode = "form-urlencoded".into();
                    r.body = urlencoded(fields.iter());
                }
                "multipart-form" => form_body(b, &mut r, list(body, "data")),
                "file" => file_body(b, &mut r, list(body, "data")),
                _ => {}
            }
        }
    }
    settings(&mut r, item.get("settings"));
    let shared = oc_shared(b, item.get("runtime").unwrap_or(&empty), true, &name);
    r.pre_script = shared.pre;
    r.post_script = shared.post;
    if item
        .get("docs")
        .is_some_and(|d| !text(Some(d)).trim().is_empty())
    {
        b.notes.add(DOCS, &name);
    }
    examples(&mut r, item);
    Some(r)
}

fn oc_items(b: &mut Builder, items: &[Value], depth: usize) -> Result<Vec<Node>, String> {
    if depth > MAX_DEPTH {
        return Err(format!("folders are nested more than {MAX_DEPTH} deep"));
    }
    let mut out = Vec::new();
    for item in items {
        let name = at(item, &["info", "name"]);
        if oc_kind(item) == "folder" {
            let shared = oc_folder(b, item, &name);
            let children = oc_items(b, list(item, "items"), depth + 1)?;
            out.push(Node::Folder {
                name,
                shared,
                children,
            });
        } else {
            out.extend(oc_request(b, item, name).map(|r| Node::Request(Box::new(r))));
        }
    }
    Ok(out)
}

pub(super) fn oc_environment(b: &mut Builder, env: &Value, fallback: &str) {
    let mut name = text(env.get("name"));
    if name.is_empty() {
        name = fallback.to_string();
    }
    if env.get("extends").is_some_and(|e| !e.is_null()) {
        b.notes.add(EXTENDS, &name);
    }
    environment(b, &name, list(env, "variables"));
}

pub(super) fn parse_opencollection(v: &Value) -> Result<Imported, String> {
    let mut b = Builder {
        name: at(v, &["info", "name"]),
        ..Builder::default()
    };
    oc_root(&mut b, v);
    b.nodes = oc_items(&mut b, list(v, "items"), 0)?;
    let empty = Value::Null;
    let config = v.get("config").unwrap_or(&empty);
    for env in list(config, "environments") {
        oc_environment(&mut b, env, "Environment");
    }
    b.finish()
}
