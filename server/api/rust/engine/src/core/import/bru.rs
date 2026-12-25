//! Bruno's .bru files: blocks of `key: value` lines, lists and indented text. They are read into
//! the shape of Bruno's JSON export, which bruno.rs turns into requests.

use serde_json::{Map, Value, json};

/// A top-level block.
enum Block<'a> {
    /// `name {` with the lines inside.
    Braces(&'a str, Vec<&'a str>),
    /// `name [` with the lines inside.
    List(&'a str, Vec<&'a str>),
}

fn blocks(text: &str) -> Vec<Block<'_>> {
    let mut out = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let line = line.trim_end();
        if line.starts_with([' ', '\t']) {
            continue;
        }
        let (name, close) = match (line.strip_suffix('{'), line.strip_suffix('[')) {
            (Some(name), _) => (name.trim(), "}"),
            (_, Some(name)) => (name.trim(), "]"),
            _ => continue,
        };
        let inside: Vec<&str> = lines
            .by_ref()
            .take_while(|l| l.trim_end() != close)
            .collect();
        out.push(if close == "}" {
            Block::Braces(name, inside)
        } else {
            Block::List(name, inside)
        });
    }
    out
}

/// The text of a block, without its indentation.
fn outdent(lines: &[&str]) -> String {
    lines
        .iter()
        .map(|l| l.strip_prefix("  ").unwrap_or(l))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A key as written: `~` turns a row off, and quotes allow a colon in it.
fn key(raw: &str) -> (String, bool) {
    let raw = raw.trim();
    let (raw, enabled) = match raw.strip_prefix('~') {
        Some(rest) => (rest, false),
        None => (raw, true),
    };
    let unquoted = raw
        .strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .map(|r| r.replace("\\\"", "\""));
    (unquoted.unwrap_or_else(|| raw.to_string()), enabled)
}

/// The rows of a dictionary block: name, value and whether it is on. A value in ''' spans lines.
/// Annotations (`@description(...)`) are passed over.
fn rows(lines: &[&str]) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    let mut lines = lines.iter();
    while let Some(line) = lines.next() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('@') && !line.contains(": ") {
            // An annotation, which may have a ''' text of several lines.
            if line.matches("'''").count() == 1 {
                lines.by_ref().find(|l| l.contains("'''"));
            }
            continue;
        }
        let split = match line.trim_start_matches('~').strip_prefix('"') {
            // The colon after a quoted key.
            Some(_) => line.find("\":").map(|i| i + 1),
            None => line.find(':'),
        };
        let Some(split) = split else { continue };
        let (name, enabled) = key(&line[..split]);
        let mut value = line[split + 1..].trim().to_string();
        if let Some(first) = value.strip_prefix("'''") {
            match first.split_once("'''") {
                Some((inside, rest)) => value = format!("{inside}{rest}"),
                None => {
                    let mut text = Vec::new();
                    let mut after = "";
                    for l in lines.by_ref() {
                        if let Some((last, rest)) = l.split_once("'''") {
                            if !last.trim().is_empty() {
                                text.push(last.get(4..).unwrap_or(last));
                            }
                            after = rest;
                            break;
                        }
                        text.push(l.get(4..).unwrap_or(""));
                    }
                    value = format!("{}{after}", text.join("\n"));
                }
            }
        }
        out.push((name, value, enabled));
    }
    out
}

fn named(rows: &[(String, String, bool)]) -> Vec<Value> {
    rows.iter()
        .map(|(n, v, on)| json!({"name": n, "value": v, "enabled": on}))
        .collect()
}

fn object(rows: Vec<(String, String, bool)>) -> Map<String, Value> {
    rows.into_iter()
        .map(|(n, v, _)| (n, Value::String(v)))
        .collect()
}

/// An auth block writes `access_token_url` where Bruno's JSON has `accessTokenUrl`.
fn camel(key: &str) -> String {
    let mut upper = false;
    key.chars()
        .filter_map(|c| match c {
            '_' => {
                upper = true;
                None
            }
            c if upper => {
                upper = false;
                Some(c.to_ascii_uppercase())
            }
            c => Some(c),
        })
        .collect()
}

/// "value @contentType(x)" as its two parts.
fn content_type(value: &str) -> (&str, &str) {
    match value.rsplit_once("@contentType(") {
        Some((v, t)) => (v.trim_end(), t.trim_end().trim_end_matches(')')),
        None => (value, ""),
    }
}

fn file_of(value: &str) -> Option<&str> {
    value
        .strip_prefix("@file(")
        .and_then(|v| v.strip_suffix(')'))
}

/// A request, folder.bru or collection.bru as Bruno's JSON has it: {meta, request}.
pub(super) fn parse(text: &str) -> (Value, Value) {
    let mut meta = Map::new();
    let mut request = Map::new();
    let mut params: Vec<Value> = Vec::new();
    let mut body = Map::new();
    let mut auth = Map::new();
    let mut script = Map::new();
    let mut vars = Map::new();
    let mut settings = Map::new();
    let mut messages: Vec<Value> = Vec::new();
    let mut graphql = Map::new();
    for block in blocks(text) {
        let (name, lines) = match block {
            Block::Braces(name, lines) => (name, lines),
            Block::List(..) => continue,
        };
        match name {
            "meta" => meta = object(rows(&lines)),
            "settings" => settings = object(rows(&lines)),
            "get" | "post" | "put" | "delete" | "patch" | "options" | "head" | "connect"
            | "trace" | "http" | "ws" | "grpc" => {
                let fields = object(rows(&lines));
                let method = match (name, fields.get("method")) {
                    ("http", Some(m)) => m.clone(),
                    _ => name.to_uppercase().into(),
                };
                request.insert("method".into(), method);
                request.insert("url".into(), fields.get("url").cloned().unwrap_or_default());
                if let Some(mode) = fields.get("body") {
                    body.insert("mode".into(), mode.clone());
                }
                if let Some(mode) = fields.get("auth") {
                    auth.insert("mode".into(), mode.clone());
                }
            }
            "auth" => {
                let fields = object(rows(&lines));
                if let Some(mode) = fields.get("mode") {
                    auth.insert("mode".into(), mode.clone());
                }
            }
            "headers" | "metadata" => {
                request.insert("headers".into(), named(&rows(&lines)).into());
            }
            "params:query" | "query" | "params:path" => {
                let kind = if name == "params:path" {
                    "path"
                } else {
                    "query"
                };
                params.extend(named(&rows(&lines)).into_iter().map(|mut p| {
                    p["type"] = kind.into();
                    p
                }));
            }
            "body" | "body:json" => {
                body.insert("json".into(), outdent(&lines).into());
            }
            "body:text" | "body:xml" | "body:sparql" => {
                body.insert(name[5..].into(), outdent(&lines).into());
            }
            "body:graphql" => {
                graphql.insert("query".into(), outdent(&lines).into());
            }
            "body:graphql:vars" => {
                graphql.insert("variables".into(), outdent(&lines).into());
            }
            "body:form-urlencoded" => {
                body.insert("formUrlEncoded".into(), named(&rows(&lines)).into());
            }
            "body:multipart-form" => {
                let form: Vec<Value> = rows(&lines)
                    .into_iter()
                    .map(|(n, v, on)| {
                        let (v, ct) = content_type(&v);
                        let (kind, v) = match file_of(v) {
                            Some(path) => ("file", path),
                            None => ("text", v),
                        };
                        json!({"name": n, "value": v, "type": kind, "contentType": ct, "enabled": on})
                    })
                    .collect();
                body.insert("multipartForm".into(), form.into());
            }
            "body:file" => {
                let files: Vec<Value> = rows(&lines)
                    .into_iter()
                    .map(|(_, v, on)| {
                        let (v, ct) = content_type(&v);
                        json!({"filePath": file_of(v).unwrap_or(v), "contentType": ct, "selected": on})
                    })
                    .collect();
                body.insert("file".into(), files.into());
            }
            "body:ws" => {
                let fields = object(rows(&lines));
                messages
                    .push(json!({"name": fields.get("name"), "content": fields.get("content")}));
            }
            "script:pre-request" => {
                script.insert("req".into(), outdent(&lines).into());
            }
            "script:post-response" => {
                script.insert("res".into(), outdent(&lines).into());
            }
            "tests" => {
                request.insert("tests".into(), outdent(&lines).into());
            }
            "docs" => {
                request.insert("docs".into(), outdent(&lines).into());
            }
            "vars:pre-request" => {
                vars.insert("req".into(), named(&rows(&lines)).into());
            }
            "vars:post-response" => {
                vars.insert("res".into(), named(&rows(&lines)).into());
            }
            "assert" => {
                request.insert("assertions".into(), named(&rows(&lines)).into());
            }
            "example" => {
                request.insert("hasExamples".into(), true.into());
            }
            _ => {
                if let Some(mode) = name.strip_prefix("auth:")
                    && !mode.contains(':')
                {
                    let fields: Map<String, Value> = object(rows(&lines))
                        .into_iter()
                        .map(|(k, v)| (camel(&k), v))
                        .collect();
                    auth.insert(mode.into(), fields.into());
                }
            }
        }
    }
    if !graphql.is_empty() {
        body.insert("graphql".into(), graphql.into());
    }
    if !messages.is_empty() {
        body.insert("ws".into(), messages.into());
    }
    request.insert("params".into(), params.into());
    request.insert("body".into(), body.into());
    request.insert("auth".into(), auth.into());
    request.insert("script".into(), script.into());
    request.insert("vars".into(), vars.into());
    let mut request = Value::Object(request);
    if !settings.is_empty() {
        request["settings"] = settings.into();
    }
    (meta.into(), request)
}

/// An environment file: its variables, and the names of its secrets.
pub(super) fn parse_environment(text: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for block in blocks(text) {
        match block {
            Block::Braces("vars", lines) => out.extend(named(&rows(&lines))),
            Block::List("vars:secret", lines) => {
                for name in lines.iter().flat_map(|l| l.split(',')) {
                    let name = name.trim();
                    if !name.is_empty() && !name.starts_with('@') {
                        let (name, enabled) = key(name);
                        out.push(
                            json!({"name": name, "value": "", "secret": true, "enabled": enabled}),
                        );
                    }
                }
            }
            _ => {}
        }
    }
    out
}
