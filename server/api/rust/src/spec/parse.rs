//! Parsing: YAML or JSON, OpenAPI 3.x or Swagger 2.0 (Parse, Blank and the checks
//! kin-openapi's loader makes). The checks are a subset; see the PR for the gap.

use super::{Spec, get};
use serde_json::{Map, Value, json};

/// Parses a document the way the Go server's spec.Parse does.
pub fn parse(data: &[u8]) -> Result<Spec, String> {
    let text = std::str::from_utf8(data).map_err(|e| format!("not valid YAML or JSON: {e}"))?;
    // Accepted difference (#878): Go's yaml.v3 wording and positions for a document
    // that is not YAML (for example "yaml: line 1: did not find expected ',' or ']'")
    // are not reproduced; serde_yaml_ng words and places its errors differently. The
    // prefix is kept, so clients still see a refusal of the same kind.
    let probe: Value =
        serde_yaml_ng::from_str(text).map_err(|e| format!("not valid YAML or JSON: {e}"))?;
    let probe = match normalize(probe) {
        Value::Object(m) => m,
        Value::Null => Map::new(),
        _ => return Err("not valid YAML or JSON: cannot unmarshal into a map".into()),
    };
    if probe.contains_key("swagger") {
        let root = super::swagger::convert(&Value::Object(probe))
            .map_err(|e| format!("convert swagger 2.0: {e}"))?;
        return Ok(Spec::new(root));
    }
    if !probe.contains_key("openapi") {
        return Err("missing \"openapi\" or \"swagger\" version field".into());
    }
    let spec = Spec::new(Value::Object(probe));
    validate(&spec).map_err(|e| format!("invalid OpenAPI: {e}"))?;
    Ok(spec)
}

/// Whole numbers become integers, as they do when Go marshals a float64 that
/// holds a whole number.
pub(crate) fn normalize(v: Value) -> Value {
    match v {
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() < 1e15 => json!(f as i64),
            _ => Value::Number(n),
        },
        Value::Array(a) => Value::Array(a.into_iter().map(normalize).collect()),
        Value::Object(m) => Value::Object(m.into_iter().map(|(k, v)| (k, normalize(v))).collect()),
        other => other,
    }
}

pub(crate) fn validate(spec: &Spec) -> Result<(), String> {
    let root = spec.root();
    match get(root, "openapi").and_then(Value::as_str) {
        Some(v) if v.starts_with("3.") => {}
        Some(v) => return Err(format!("unsupported openapi version {v:?}")),
        None => return Err("openapi must be a string".into()),
    }
    let info = get(root, "info")
        .filter(|i| i.is_object())
        .ok_or("info is required")?;
    for key in ["title", "version"] {
        if get(info, key)
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        {
            return Err(format!("info.{key} is required"));
        }
    }
    if root.get("paths").is_some_and(|p| !p.is_object()) {
        return Err("paths must be an object".into());
    }
    check_refs(spec, root)
}

fn check_refs(spec: &Spec, v: &Value) -> Result<(), String> {
    match v {
        Value::Object(m) => {
            if let Some(r) = m.get("$ref").and_then(Value::as_str) {
                let Some(ptr) = r.strip_prefix("#/") else {
                    return Err(format!("external reference {r:?} is not allowed"));
                };
                if spec.root().pointer(&format!("/{ptr}")).is_none() {
                    return Err(format!("reference {r:?} does not resolve"));
                }
            }
            m.values().try_for_each(|x| check_refs(spec, x))
        }
        Value::Array(a) => a.iter().try_for_each(|x| check_refs(spec, x)),
        _ => Ok(()),
    }
}

/// A new document with no operations (Blank in the Go code).
pub fn blank(title: &str, version: &str, base_url: &str) -> Value {
    let mut doc = json!({
        "openapi": "3.0.3",
        "info": {"title": title, "version": version.strip_prefix('v').unwrap_or(version)},
        "paths": {},
    });
    if !base_url.is_empty() {
        doc["servers"] = json!([{"url": base_url}]);
    }
    doc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swagger_base_url_uses_https_when_no_scheme_is_given() {
        let spec = parse(b"swagger: \"2.0\"\ninfo: {title: Old, version: \"1.0\"}\nhost: api.example.com\nbasePath: /v1\npaths: {}\n").unwrap();
        assert_eq!(super::super::base_url(&spec), "https://api.example.com/v1");
    }

    #[test]
    fn missing_version_field_is_reported_like_go() {
        let err = parse(b"info: {title: t, version: '1'}\n").unwrap_err();
        assert_eq!(err, "missing \"openapi\" or \"swagger\" version field");
    }

    #[test]
    fn not_yaml_keeps_the_go_prefix() {
        // The text after the prefix differs from Go's yaml.v3 wording (see parse).
        let err = parse(b"openapi: 3.0.3\ninfo: [unclosed\n").unwrap_err();
        assert!(err.starts_with("not valid YAML or JSON: "), "{err}");
    }

    #[test]
    fn external_refs_are_refused() {
        let err = parse(b"openapi: 3.0.3\ninfo: {title: t, version: '1'}\npaths:\n  /x:\n    get:\n      responses:\n        '200': {$ref: 'other.yaml#/x'}\n").unwrap_err();
        assert!(
            err.starts_with("invalid OpenAPI: external reference"),
            "{err}"
        );
    }

    #[test]
    fn blank_has_no_operations() {
        let doc = blank("Shop", "v2", "https://shop.test");
        assert_eq!(doc["info"]["version"], "2");
        assert_eq!(doc["servers"][0]["url"], "https://shop.test");
        assert!(doc["paths"].as_object().unwrap().is_empty());
    }
}
