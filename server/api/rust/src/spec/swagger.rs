//! Swagger 2.0 to OpenAPI 3.0.3, for the parts of kin-openapi's openapi2conv that
//! Requara's documents use: servers, body and form parameters, responses, definitions
//! and security definitions. Not converted: response headers, x-examples,
//! collectionFormat and file parts of form bodies.

use super::get;
use serde_json::{Map, Value, json};

const METHODS: [&str; 7] = ["get", "put", "post", "delete", "options", "head", "patch"];
const PRIMITIVE_KEYS: [&str; 16] = [
    "type",
    "format",
    "items",
    "enum",
    "default",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "minLength",
    "maxLength",
    "pattern",
    "minItems",
    "maxItems",
    "uniqueItems",
    "multipleOf",
];
/// Keys whose values are data, not schemas, so they are copied as they are.
const DATA_KEYS: [&str; 4] = ["example", "default", "enum", "x-example"];

pub fn convert(doc: &Value) -> Result<Value, String> {
    let mut out = Map::new();
    out.insert("openapi".into(), json!("3.0.3"));
    if let Some(info) = get(doc, "info") {
        out.insert("info".into(), info.clone());
    }
    let servers = servers(doc)?;
    if !servers.is_empty() {
        out.insert("servers".into(), Value::Array(servers));
    }
    for key in ["tags", "security", "externalDocs"] {
        if let Some(v) = get(doc, key) {
            out.insert(key.into(), v.clone());
        }
    }
    let root_consumes = string_list(doc, "consumes");
    let root_produces = string_list(doc, "produces");
    let mut paths = Map::new();
    if let Some(items) = get(doc, "paths").and_then(Value::as_object) {
        for (path, item) in items {
            let converted = convert_item(doc, item, &root_consumes, &root_produces)?;
            paths.insert(path.clone(), converted);
        }
    }
    out.insert("paths".into(), Value::Object(paths));

    let mut components = Map::new();
    if let Some(defs) = get(doc, "definitions").and_then(Value::as_object) {
        let schemas: Map<String, Value> = defs
            .iter()
            .map(|(k, v)| (k.clone(), convert_schema(v)))
            .collect();
        components.insert("schemas".into(), Value::Object(schemas));
    }
    if let Some(defs) = get(doc, "securityDefinitions").and_then(Value::as_object) {
        let schemes: Map<String, Value> = defs
            .iter()
            .map(|(k, v)| (k.clone(), security_scheme(v)))
            .collect();
        components.insert("securitySchemes".into(), Value::Object(schemes));
    }
    out.insert("components".into(), Value::Object(components));
    Ok(Value::Object(out))
}

fn string_list(v: &Value, key: &str) -> Vec<String> {
    get(v, key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

fn servers(doc: &Value) -> Result<Vec<Value>, String> {
    let base = get(doc, "basePath").and_then(Value::as_str).unwrap_or("");
    match get(doc, "host").and_then(Value::as_str) {
        Some(host) if !host.is_empty() => {
            if host.contains('/') {
                return Err(format!(
                    "invalid host {:?}. This MUST be the host only and does not include the scheme nor sub-paths",
                    host
                ));
            }
            let mut schemes = string_list(doc, "schemes");
            if schemes.is_empty() {
                schemes.push("https".into());
            }
            let path = if base.is_empty() { "/" } else { base };
            Ok(schemes
                .iter()
                .map(|s| json!({"url": format!("{s}://{host}{path}")}))
                .collect())
        }
        _ if !base.is_empty() => Ok(vec![json!({"url": base})]),
        _ => Ok(vec![]),
    }
}

fn convert_item(
    doc: &Value,
    item: &Value,
    consumes: &[String],
    produces: &[String],
) -> Result<Value, String> {
    let mut out = Map::new();
    let path_params = get(item, "parameters")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for m in METHODS {
        if let Some(op) = get(item, m).filter(|o| o.is_object()) {
            out.insert(
                m.into(),
                convert_op(doc, op, &path_params, consumes, produces)?,
            );
        }
    }
    let (params, _, _) = convert_params(doc, &path_params, consumes)?;
    if !params.is_empty() {
        out.insert("parameters".into(), Value::Array(params));
    }
    Ok(Value::Object(out))
}

fn convert_op(
    doc: &Value,
    op: &Value,
    path_params: &[Value],
    consumes: &[String],
    produces: &[String],
) -> Result<Value, String> {
    let mut out = Map::new();
    for key in [
        "tags",
        "summary",
        "description",
        "operationId",
        "deprecated",
        "security",
        "externalDocs",
    ] {
        if let Some(v) = get(op, key) {
            out.insert(key.into(), v.clone());
        }
    }
    if let Some(obj) = op.as_object() {
        for (k, v) in obj.iter().filter(|(k, _)| k.starts_with("x-")) {
            out.insert(k.clone(), v.clone());
        }
    }
    let consumes = op_mimes(op, "consumes", consumes);
    let produces = op_mimes(op, "produces", produces);

    let own: Vec<Value> = get(op, "parameters")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let (params, own_body, own_form) = convert_params(doc, &own, &consumes)?;
    let (_, path_body, path_form) = convert_params(doc, path_params, &consumes)?;
    if let Some(body) = own_body.or(path_body) {
        out.insert("requestBody".into(), body);
    } else if let Some(form) = own_form.or(path_form) {
        out.insert("requestBody".into(), form);
    }
    if !params.is_empty() {
        out.insert("parameters".into(), Value::Array(params));
    }

    let mut responses = Map::new();
    if let Some(list) = get(op, "responses").and_then(Value::as_object) {
        for (code, r) in list {
            let r = resolve_ref(doc, r, "/responses/")?;
            responses.insert(code.clone(), convert_response(&r, &produces));
        }
    }
    out.insert("responses".into(), Value::Object(responses));
    Ok(Value::Object(out))
}

fn op_mimes(op: &Value, key: &str, inherited: &[String]) -> Vec<String> {
    let own = string_list(op, key);
    if !own.is_empty() {
        own
    } else if !inherited.is_empty() {
        inherited.to_vec()
    } else {
        vec!["application/json".to_string()]
    }
}

fn convert_response(r: &Value, produces: &[String]) -> Value {
    let mut out = Map::new();
    out.insert(
        "description".into(),
        json!(get(r, "description").and_then(Value::as_str).unwrap_or("")),
    );
    let mut content = Map::new();
    if let Some(schema) = get(r, "schema") {
        for mime in produces {
            content.insert(mime.clone(), json!({"schema": convert_schema(schema)}));
        }
    }
    if let Some(examples) = get(r, "examples").and_then(Value::as_object) {
        for (mime, example) in examples {
            let entry = content.entry(mime.clone()).or_insert_with(|| json!({}));
            entry["example"] = example.clone();
        }
    }
    if !content.is_empty() {
        out.insert("content".into(), Value::Object(content));
    }
    if let Some(headers) = get(r, "headers").and_then(Value::as_object) {
        let converted: Map<String, Value> = headers
            .iter()
            .map(|(name, h)| (name.clone(), header(h)))
            .collect();
        if !converted.is_empty() {
            out.insert("headers".into(), Value::Object(converted));
        }
    }
    if let Some(obj) = r.as_object() {
        for (k, v) in obj.iter().filter(|(k, _)| k.starts_with("x-")) {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

/// A response header: its description and the schema of its primitive type. In
/// kin-openapi a header is a parameter, so its in and name are dropped.
fn header(h: &Value) -> Value {
    let mut out = Map::new();
    if let Some(d) = get(h, "description") {
        out.insert("description".into(), d.clone());
    }
    out.insert("schema".into(), primitive_schema(h));
    if let Some(obj) = h.as_object() {
        for (k, v) in obj.iter().filter(|(k, _)| k.starts_with("x-")) {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

/// The OpenAPI 3 style and explode for a query array's collectionFormat. tsv has
/// no equivalent and gives none (kin-openapi's toV3QueryStyle).
fn collection_style(format: &str) -> Option<(&'static str, bool)> {
    match format {
        "csv" => Some(("form", false)),
        "ssv" => Some(("spaceDelimited", false)),
        "pipes" => Some(("pipeDelimited", false)),
        "multi" => Some(("form", true)),
        _ => None,
    }
}

/// Converts a parameter list. Returns the non-body parameters, the request body
/// built from a body parameter, and the request body built from form parameters.
#[allow(clippy::type_complexity)]
fn convert_params(
    doc: &Value,
    list: &[Value],
    consumes: &[String],
) -> Result<(Vec<Value>, Option<Value>, Option<Value>), String> {
    let mut params = Vec::new();
    let mut body = None;
    let mut form_props = Map::new();
    let mut form_required: Vec<String> = Vec::new();
    let mut form_seen = false;
    for raw in list {
        let p = resolve_ref(doc, raw, "/parameters/")?;
        let required = get(&p, "required")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let description = get(&p, "description").and_then(Value::as_str);
        match get(&p, "in").and_then(Value::as_str).unwrap_or("") {
            "body" => {
                let schema = get(&p, "schema")
                    .map(convert_schema)
                    .unwrap_or_else(|| json!({}));
                let mut req = Map::new();
                req.insert("required".into(), json!(required));
                if let Some(d) = description {
                    req.insert("description".into(), json!(d));
                }
                if let Some(name) = get(&p, "name")
                    .and_then(Value::as_str)
                    .filter(|n| !n.is_empty())
                {
                    req.insert("x-originalParamName".into(), json!(name));
                }
                let mut content = Map::new();
                for mime in consumes {
                    content.insert(mime.clone(), json!({"schema": schema}));
                }
                req.insert("content".into(), Value::Object(content));
                body = Some(Value::Object(req));
            }
            "formData" => {
                form_seen = true;
                let name = get(&p, "name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let mut prop = primitive_schema(&p);
                if let Value::Object(m) = &mut prop {
                    if let Some(d) = description {
                        m.insert("description".into(), json!(d));
                    }
                    m.insert("x-formData-name".into(), json!(name));
                }
                form_props.insert(name.clone(), prop);
                if required {
                    form_required.push(name);
                }
            }
            location => {
                let mut param = Map::new();
                param.insert(
                    "name".into(),
                    json!(get(&p, "name").and_then(Value::as_str).unwrap_or("")),
                );
                param.insert("in".into(), json!(location));
                if let Some(d) = description {
                    param.insert("description".into(), json!(d));
                }
                if required || location == "path" {
                    param.insert("required".into(), json!(true));
                }
                if location == "query" && get(&p, "type").and_then(Value::as_str) == Some("array") {
                    let format = get(&p, "collectionFormat")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if let Some((style, explode)) = collection_style(format) {
                        param.insert("style".into(), json!(style));
                        param.insert("explode".into(), json!(explode));
                    }
                }
                param.insert("schema".into(), primitive_schema(&p));
                params.push(Value::Object(param));
            }
        }
    }
    let form = form_seen.then(|| {
        let mut schema = Map::new();
        schema.insert("type".into(), json!("object"));
        schema.insert("properties".into(), Value::Object(form_props));
        if !form_required.is_empty() {
            schema.insert("required".into(), json!(form_required));
        }
        let content: Map<String, Value> = consumes
            .iter()
            .map(|mime| {
                (
                    mime.clone(),
                    json!({"schema": Value::Object(schema.clone())}),
                )
            })
            .collect();
        json!({"content": content})
    });
    Ok((params, body, form))
}

fn resolve_ref(doc: &Value, v: &Value, section: &str) -> Result<Value, String> {
    let Some(r) = get(v, "$ref").and_then(Value::as_str) else {
        return Ok(v.clone());
    };
    let suffix = r.strip_prefix("#").and_then(|p| p.strip_prefix(section));
    let Some(name) = suffix else {
        return Err(format!("reference {r:?} is not supported here"));
    };
    let target = doc.pointer(&format!("{section}{name}"));
    target
        .cloned()
        .ok_or_else(|| format!("reference {r:?} does not resolve"))
}

/// A Swagger 2.0 schema (definitions, body schemas, responses) in OpenAPI 3 form.
fn convert_schema(s: &Value) -> Value {
    match s {
        Value::Object(m) => {
            let mut out = Map::new();
            for (k, v) in m {
                let converted = if DATA_KEYS.contains(&k.as_str()) {
                    v.clone()
                } else if k == "$ref" {
                    match v.as_str() {
                        Some(r) => json!(r.replacen("#/definitions/", "#/components/schemas/", 1)),
                        None => v.clone(),
                    }
                } else if k == "type" && v.as_str() == Some("file") {
                    json!("string")
                } else {
                    convert_schema(v)
                };
                out.insert(k.clone(), converted);
            }
            if m.get("type").and_then(Value::as_str) == Some("file") {
                out.insert("format".into(), json!("binary"));
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(convert_schema).collect()),
        other => other.clone(),
    }
}

/// The schema of a non-body parameter or form field.
fn primitive_schema(p: &Value) -> Value {
    let mut out = Map::new();
    for key in PRIMITIVE_KEYS {
        if let Some(v) = get(p, key) {
            let value = if key == "items" {
                primitive_schema(v)
            } else {
                v.clone()
            };
            out.insert(key.into(), value);
        }
    }
    if out.get("type").and_then(Value::as_str) == Some("file") {
        out.insert("type".into(), json!("string"));
        out.insert("format".into(), json!("binary"));
    }
    Value::Object(out)
}

fn security_scheme(s: &Value) -> Value {
    let mut out = Map::new();
    if let Some(d) = get(s, "description") {
        out.insert("description".into(), d.clone());
    }
    let text = |k: &str| get(s, k).and_then(Value::as_str).unwrap_or("").to_string();
    match text("type").as_str() {
        "basic" => {
            out.insert("type".into(), json!("http"));
            out.insert("scheme".into(), json!("basic"));
        }
        "apiKey" => {
            out.insert("type".into(), json!("apiKey"));
            out.insert("name".into(), json!(text("name")));
            out.insert("in".into(), json!(text("in")));
        }
        "oauth2" => {
            let flow = match text("flow").as_str() {
                "implicit" => "implicit",
                "password" => "password",
                "application" => "clientCredentials",
                "accessCode" => "authorizationCode",
                _ => "",
            };
            let mut f = Map::new();
            if let Some(u) = get(s, "authorizationUrl") {
                f.insert("authorizationUrl".into(), u.clone());
            }
            if let Some(u) = get(s, "tokenUrl") {
                f.insert("tokenUrl".into(), u.clone());
            }
            f.insert(
                "scopes".into(),
                get(s, "scopes").cloned().unwrap_or_else(|| json!({})),
            );
            out.insert("type".into(), json!("oauth2"));
            out.insert("flows".into(), json!({ flow: Value::Object(f) }));
        }
        _ => return s.clone(),
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_body_becomes_request_body() {
        let doc = json!({
            "swagger": "2.0",
            "consumes": ["multipart/form-data"],
            "paths": {"/up": {"post": {"parameters": [
                {"name": "file", "in": "formData", "type": "file", "required": true}
            ], "responses": {"200": {"description": "ok"}}}}}
        });
        let out = convert(&doc).unwrap();
        let body = &out["paths"]["/up"]["post"]["requestBody"];
        assert!(
            body["content"]["multipart/form-data"]["schema"]["properties"]["file"]["format"]
                == "binary"
        );
    }
}
