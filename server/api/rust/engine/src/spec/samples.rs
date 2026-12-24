//! Code samples for calling an operation: cURL, Node (fetch) and Python (requests).
//! The text is built the way samples.go builds it, byte for byte.

use super::{Spec, body_schema, get, gojson, ordered_props, request_example};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Code samples keyed by language ("cURL", "Node", "Python").
pub fn samples(
    spec: &Spec,
    base_url: &str,
    method: &str,
    path: &str,
    op: &Value,
) -> BTreeMap<String, String> {
    let url = format!("{}{}", base_url.trim_end_matches('/'), path);
    let body = request_example(spec, op);
    let fields: Map<String, Value> = if body.is_empty() {
        Map::new()
    } else {
        match serde_json::from_str::<Value>(&body) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        }
    };
    let keys: Vec<String> = match body_schema(spec, op) {
        Some(schema) => ordered_props(schema),
        None => {
            let mut keys: Vec<String> = fields.keys().cloned().collect();
            keys.sort();
            keys
        }
    };
    let mut out = BTreeMap::new();
    out.insert("cURL".to_string(), curl(method, &url, &body));
    out.insert("Node".to_string(), node(method, &url, &body, op));
    out.insert(
        "Python".to_string(),
        python(method, &url, &keys, &fields, op),
    );
    out
}

fn curl(method: &str, url: &str, body: &str) -> String {
    let mut s = format!("curl -X {method} {url} \\\n  -H \"Authorization: Bearer $ACME_KEY\"");
    if !body.is_empty() {
        s.push_str(" \\\n  -H \"Content-Type: application/json\" \\\n  -d '");
        s.push_str(&compact(body));
        s.push('\'');
    }
    s
}

/// The body as encoding/json writes it on one line (or as it was, if it is not JSON).
fn compact(body: &str) -> String {
    match serde_json::from_str::<Value>(body) {
        Ok(v) => gojson::marshal(&v),
        Err(_) => body.to_string(),
    }
}

fn func_name(op: &Value, method: &str) -> String {
    match get(op, "operationId").and_then(Value::as_str) {
        Some(id) if !id.is_empty() => id.to_string(),
        _ => method.to_lowercase(),
    }
}

fn node(method: &str, url: &str, body: &str, op: &Value) -> String {
    let mut b = String::new();
    b.push_str("const res = await fetch(\"");
    b.push_str(url);
    b.push_str("\", {\n");
    b.push_str("  method: \"");
    b.push_str(method);
    b.push_str("\",\n");
    // The header line is a JS template literal: a backtick and a dollar-brace.
    b.push_str("  headers: {\n    Authorization: \x60Bearer $\x7bprocess.env.ACME_KEY}\x60,\n");
    if !body.is_empty() {
        b.push_str("    \"Content-Type\": \"application/json\",\n  },\n");
        b.push_str("  body: JSON.stringify(");
        b.push_str(&body.replace('\n', "\n  "));
        b.push_str("),\n");
    } else {
        b.push_str("  },\n");
    }
    b.push_str("});\nconst ");
    b.push_str(&safe_var(&func_name(op, method)));
    b.push_str(" = await res.json();");
    b
}

/// A Python identifier from a name: runs of other characters become one underscore.
fn safe_var(s: &str) -> String {
    let mut out = String::new();
    let mut in_run = false;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            in_run = false;
        } else if !in_run {
            out.push('_');
            in_run = true;
        }
    }
    match out.chars().next() {
        None => "data".to_string(),
        Some(c) if c.is_ascii_digit() => "data".to_string(),
        _ => out,
    }
}

fn python(
    method: &str,
    url: &str,
    keys: &[String],
    fields: &Map<String, Value>,
    op: &Value,
) -> String {
    let mut b = String::from("import os, requests\n\n");
    b.push_str("res = requests.");
    b.push_str(&method.to_lowercase());
    b.push_str("(\n    \"");
    b.push_str(url);
    b.push_str("\",\n");
    b.push_str("    headers={\"Authorization\": f\"Bearer {os.environ['ACME_KEY']}\"},\n");
    if !fields.is_empty() {
        b.push_str("    json={\n");
        for k in keys {
            let Some(v) = fields.get(k.as_str()) else {
                continue;
            };
            b.push_str("        ");
            b.push_str(&gojson::quote(k));
            b.push_str(": ");
            b.push_str(&py_value(v));
            b.push_str(",\n");
        }
        b.push_str("    },\n");
    }
    b.push_str(")\n");
    b.push_str(&safe_var(&func_name(op, method)));
    b.push_str(" = res.json()");
    b
}

fn py_value(v: &Value) -> String {
    match v {
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Null => "None".to_string(),
        Value::String(s) => gojson::quote(s),
        other => gojson::marshal(other)
            .replace("true", "True")
            .replace("false", "False")
            .replace("null", "None"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_var_collapses_runs_and_guards_digits() {
        assert_eq!(safe_var("GET /a-b c"), "GET_a_b_c");
        assert_eq!(safe_var("9lives"), "data");
        assert_eq!(safe_var(""), "data");
    }

    #[test]
    fn py_values_use_python_literals() {
        assert_eq!(py_value(&Value::Bool(false)), "False");
        assert_eq!(py_value(&serde_json::json!([true, null])), "[True,None]");
    }
}
