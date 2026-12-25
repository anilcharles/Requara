//! Parsing: YAML or JSON, OpenAPI 3.x or Swagger 2.0 (Parse, Blank and the checks
//! kin-openapi's loader makes). The checks are a subset; see the PR for the gap.

use super::{Spec, get};
use crate::core::yaml_size::{self, Refused, Size};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The most a document may hold once read. A short text can hold far more than its length: by
/// aliases that repeat a large part, or by many tiny values, each a few hundred bytes in memory.
/// A 10 MB document, the largest upload, reaches these only that way.
const MAX_READ: Size = Size {
    nodes: 2_000_000,
    text: 50 << 20,
};

/// Parses a document the way the Go server's spec.Parse does.
pub fn parse(data: &[u8]) -> Result<Spec, String> {
    let text = std::str::from_utf8(data).map_err(|e| format!("not valid YAML or JSON: {e}"))?;
    yaml_size::measure(text, MAX_READ).map_err(|e| match e {
        Refused::Values | Refused::Text => {
            "the document is too large: it holds too many values, or aliases repeat too much of it"
        }
        Refused::Endless => "not valid YAML or JSON: an alias refers to itself",
    })?;
    // Accepted difference (#878): Go's yaml.v3 wording and positions for a document
    // that is not YAML (for example "yaml: line 1: did not find expected ',' or ']'")
    // are not reproduced; serde_yaml_ng words and places its errors differently. The
    // prefix is kept, so clients still see a refusal of the same kind.
    let probe: Value = match serde_yaml_ng::from_str(text) {
        Ok(v) => v,
        // yaml.v3 reads a whole number past 64 bits as a float; serde_yaml_ng refuses it. A JSON
        // document (the usual case for such numbers) is read again by serde_json, which does
        // the same as Go.
        Err(e) => serde_json::from_str(text).map_err(|_| format!("not valid YAML or JSON: {e}"))?,
    };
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
        return Err("not an OpenAPI file: it has no \"openapi\" or \"swagger\" version".into());
    }
    if let Some(err) = probe
        .get("openapi")
        .filter(|v| v.is_number())
        .and_then(|_| openapi_number_error(text))
    {
        return Err(err);
    }
    let spec = Spec::new(Value::Object(probe));
    // The loader's own refusals (external and unresolvable references) are reported as they are, without the prefix.
    check_external_refs(spec.root())?;
    check_refs(spec.root(), spec.root())?;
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

pub fn validate(spec: &Spec) -> Result<(), String> {
    let root = spec.root();
    let minor = match get(root, "openapi").and_then(Value::as_str) {
        Some(v) if v.starts_with("3.") => minor_version(v),
        Some(v) => return Err(format!("unsupported openapi version {v:?}")),
        None => return Err("openapi must be a string".into()),
    };
    let info = get(root, "info")
        .filter(|i| i.is_object())
        .ok_or("invalid info: must be an object")?;
    // kin-openapi checks version before title.
    for key in ["version", "title"] {
        if get(info, key)
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        {
            return Err(format!(
                "invalid info: value of {key} must be a non-empty string"
            ));
        }
    }
    // paths is required before 3.1 only (kin-openapi's openapi3.go).
    match root.get("paths") {
        // A stored document writes a missing paths object as null.
        None | Some(Value::Null) if minor >= 1 => {}
        paths => {
            let paths = paths
                .filter(|p| p.is_object())
                .ok_or("invalid paths: must be an object")?;
            if let Some(map) = paths.as_object() {
                let mut items: Vec<_> = map.iter().filter(|(p, _)| !p.starts_with("x-")).collect();
                items.sort_by_key(|(path, _)| *path);
                let mut seen: HashMap<String, &str> = HashMap::new();
                for (path, item) in items {
                    let (template, names) = path_template(path);
                    if !path.starts_with('/') {
                        return Err(format!(
                            "invalid paths: path {path:?} does not start with a forward slash (/)"
                        ));
                    }
                    if let Some(old) = seen.insert(template, path) {
                        return Err(format!(
                            "invalid paths: conflicting paths {path:?} and {old:?}"
                        ));
                    }
                    check_path_params(spec, path, item, &names)?;
                    check_operations(path, item, minor)?;
                }
            }
        }
    }
    check_refs(root, root)
}

/// The operations, in the order kin-openapi checks them (sorted, upper case).
const METHODS: [&str; 10] = [
    "connect", "delete", "get", "head", "options", "patch", "post", "put", "query", "trace",
];

/// A path with its variable names taken out ("/a/{id}" is "/a/{}"), and those names.
/// A name ends at a ":" (a router's pattern) and loses a trailing "*".
fn path_template(path: &str) -> (String, BTreeSet<String>) {
    let mut template = String::new();
    let mut names = BTreeSet::new();
    let mut rest = path;
    while let Some((before, after)) = rest.split_once('{') {
        template.push_str(before);
        template.push('{');
        let Some((name, after)) = after.split_once('}') else {
            return (template, names);
        };
        template.push('}');
        let name = name.split(':').next().unwrap_or_default();
        names.insert(name.strip_suffix('*').unwrap_or(name).to_string());
        rest = after;
    }
    template.push_str(rest);
    (template, names)
}

/// Each operation declares the variables of its path, and no others.
fn check_path_params(
    spec: &Spec,
    path: &str,
    item: &Value,
    in_path: &BTreeSet<String>,
) -> Result<(), String> {
    let Some(item) = spec.resolve(item) else {
        return Ok(());
    };
    let declared = |v: &Value| -> BTreeSet<String> {
        get(v, "parameters")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|p| spec.resolve(p))
            .filter(|p| get(p, "in").and_then(Value::as_str) == Some("path"))
            .map(|p| {
                let name = get(p, "name").and_then(Value::as_str);
                name.unwrap_or_default().to_string()
            })
            .collect()
    };
    let common = declared(item);
    let more = get(item, "additionalOperations").and_then(Value::as_object);
    let mut operations: BTreeMap<String, &Value> = BTreeMap::new();
    for (method, op) in more.into_iter().flatten() {
        operations.insert(method.clone(), op);
    }
    for method in METHODS {
        if let Some(op) = item.get(method) {
            operations.insert(method.to_uppercase(), op);
        }
    }
    for (method, op) in operations.into_iter().filter(|(_, op)| op.is_object()) {
        let mut names = declared(op);
        names.extend(common.iter().cloned());
        let missing: Vec<&str> = names
            .symmetric_difference(in_path)
            .map(String::as_str)
            .collect();
        if !missing.is_empty() {
            return Err(format!(
                "invalid paths: operation {method} {path} must define exactly all path parameters (missing: [{}])",
                missing.join(" ")
            ));
        }
    }
    Ok(())
}

/// The minor version of "3.x.y".
fn minor_version(v: &str) -> u32 {
    v.split('.')
        .nth(1)
        .and_then(|m| m.parse().ok())
        .unwrap_or(0)
}

/// kin-openapi's path checks: each operation is an object with a responses object
/// that has at least one response code. A null operation is no operation; the
/// responses object is required before 3.1, and from 3.1 only an explicit null is refused.
fn check_operations(path: &str, item: &Value, minor: u32) -> Result<(), String> {
    let Some(item) = item.as_object() else {
        return Ok(());
    };
    for method in METHODS {
        let Some(op) = item.get(method).filter(|op| !op.is_null()) else {
            continue;
        };
        let prefix = format!(
            "invalid paths: invalid path {path}: invalid operation {}",
            method.to_uppercase()
        );
        let Some(op) = op.as_object() else {
            return Err(format!("{prefix}: value of responses must be an object"));
        };
        match op.get("responses") {
            None if minor >= 1 => {}
            Some(Value::Object(r)) if r.keys().any(|k| !k.starts_with("x-")) => {}
            Some(Value::Object(_)) => {
                return Err(format!(
                    "{prefix}: the responses object MUST contain at least one response code"
                ));
            }
            _ => return Err(format!("{prefix}: value of responses must be an object")),
        }
    }
    Ok(())
}

/// Go's loader refuses an external reference before validation, with its own text.
fn check_external_refs(v: &Value) -> Result<(), String> {
    match v {
        Value::Object(m) => {
            if let Some(r) = m
                .get("$ref")
                .and_then(Value::as_str)
                .filter(|r| !r.starts_with("#/"))
            {
                return Err(format!("encountered disallowed external reference: {r:?}"));
            }
            m.values().try_for_each(check_external_refs)
        }
        Value::Array(a) => a.iter().try_for_each(check_external_refs),
        _ => Ok(()),
    }
}

/// Go's YAML decode refuses a numeric openapi field, naming its tag and line. The
/// line is found from the text; None (the gap stays) when the line can't be read.
fn openapi_number_error(text: &str) -> Option<String> {
    let (idx, value) = text.lines().enumerate().find_map(|(i, l)| {
        let rest = l.strip_prefix("openapi")?.trim_start();
        Some((i, rest.strip_prefix(':')?.trim()))
    })?;
    let tag = if value.parse::<i64>().is_ok() {
        "int"
    } else if value.parse::<f64>().is_ok() {
        "float"
    } else {
        return None;
    };
    Some(format!(
        "failed to unmarshal data: yaml error: yaml: construct errors: line {}: cannot unmarshal !!{tag} into string field \"openapi\"",
        idx + 1
    ))
}

/// The error kin-openapi gives for a $ref that does not resolve: the first missing
/// segment of the fragment. A missing components object is named alone; a missing
/// section under components is an empty map, so the key after it is named.
fn ref_error(r: &str, root: &Value) -> Option<String> {
    let ptr = r.strip_prefix("#/")?;
    let segs: Vec<String> = ptr
        .split('/')
        .map(|s| s.replace("~1", "/").replace("~0", "~"))
        .collect();
    let empty = Value::Object(Map::new());
    let mut cur = root;
    for (i, seg) in segs.iter().enumerate() {
        if i == 1 && segs[0] == "components" && cur.get(seg).is_none() {
            cur = &empty;
            continue;
        }
        let next = match cur {
            Value::Array(a) => seg.parse::<usize>().ok().and_then(|n| a.get(n)),
            _ => cur.get(seg),
        };
        match next {
            Some(n) => cur = n,
            None if i == 0 => {
                return Some(format!(
                    "failed to resolve {seg:?} in fragment in URI: {r:?}"
                ));
            }
            None => {
                return Some(format!(
                    "failed to resolve {seg:?} in fragment in URI: {r:?}: map key {seg:?} not found"
                ));
            }
        }
    }
    None
}

fn check_refs(v: &Value, root: &Value) -> Result<(), String> {
    match v {
        Value::Object(m) => {
            if let Some(r) = m.get("$ref").and_then(Value::as_str)
                && let Some(err) = ref_error(r, root)
            {
                return Err(err);
            }
            m.values().try_for_each(|x| check_refs(x, root))
        }
        Value::Array(a) => a.iter().try_for_each(|x| check_refs(x, root)),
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
    fn a_document_that_grows_when_read_is_refused() {
        let repeated = format!(
            "openapi: 3.0.0\nx-a: &x {}\nx-b: [{}]\n",
            "x".repeat(1 << 20),
            "*x,".repeat(100)
        );
        let tiny = format!("openapi: 3.0.0\nx-b: [{}]\n", "a,".repeat(2_000_000));
        for text in [repeated, tiny] {
            let e = parse(text.as_bytes()).err().unwrap();
            assert!(e.starts_with("the document is too large"), "{e}");
        }
        let shared = "openapi: 3.0.0\ninfo: &i {title: T, version: '1'}\npaths: {}\nx-i: *i\n";
        assert!(parse(shared.as_bytes()).is_ok());
    }

    #[test]
    fn swagger_base_url_uses_https_when_no_scheme_is_given() {
        let spec = parse(b"swagger: \"2.0\"\ninfo: {title: Old, version: \"1.0\"}\nhost: api.example.com\nbasePath: /v1\npaths: {}\n").unwrap();
        assert_eq!(super::super::base_url(&spec), "https://api.example.com/v1");
    }

    #[test]
    fn a_document_that_is_not_openapi_is_refused() {
        let err = parse(b"info: {title: t, version: '1'}\n").unwrap_err();
        assert_eq!(
            err,
            "not an OpenAPI file: it has no \"openapi\" or \"swagger\" version"
        );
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
            err.starts_with("encountered disallowed external reference"),
            "{err}"
        );
    }

    #[test]
    fn validation_follows_kin_openapi() {
        // 3.1 needs no paths, and a null operation is no operation.
        assert!(parse(b"openapi: 3.1.0\ninfo: {title: t, version: '1'}\nwebhooks: {}\n").is_ok());
        assert!(parse(b"openapi: 3.0.3\ninfo: {title: t, version: '1'}\n").is_err());
        assert!(
            parse(b"openapi: 3.0.3\ninfo: {title: t, version: '1'}\npaths:\n  /x:\n    get:\n")
                .is_ok()
        );
        // 3.1 accepts a missing responses object, but not an explicit null.
        let ok = "openapi: 3.1.0\ninfo: {title: t, version: '1'}\npaths:\n  /x:\n    get: {}\n";
        assert!(parse(ok.as_bytes()).is_ok());
        let null = "openapi: 3.1.0\ninfo: {title: t, version: '1'}\npaths:\n  /x:\n    get: {responses: ~}\n";
        assert!(parse(null.as_bytes()).is_err());
        // Extension keys are not paths, operations or responses.
        let ext = "openapi: 3.0.3\ninfo: {title: t, version: '1'}\npaths:\n  x-internal: {get: bad}\n  /x:\n    get:\n      responses: {x-a: 1}\n";
        assert!(parse(ext.as_bytes()).is_err());
        // The first error is the one kin-openapi reports: version before title, delete before get.
        assert_eq!(
            parse(b"openapi: 3.0.3\ninfo: {}\n").unwrap_err(),
            "invalid OpenAPI: invalid info: value of version must be a non-empty string"
        );
    }

    #[test]
    fn path_parameters_match_their_path() {
        let doc = |version: &str, paths: &str| {
            let text = format!("openapi: {version}\ninfo: {{title: t, version: '1'}}\n{paths}");
            parse(text.as_bytes()).map(|_| ())
        };
        let op = |params: &str| {
            format!("{{parameters: [{params}], responses: {{'200': {{description: ok}}}}}}")
        };
        let id = "{name: id, in: path, required: true, schema: {type: string}}";
        assert_eq!(
            doc(
                "3.0.3",
                &format!("paths: {{'/a/{{id}}': {{get: {}}}}}", op(id))
            ),
            Ok(())
        );
        assert_eq!(
            doc(
                "3.0.3",
                &format!(
                    "paths: {{'/a/{{id}}': {{parameters: [{id}], get: {}}}}}",
                    op("")
                )
            ),
            Ok(())
        );
        assert_eq!(
            doc("3.0.3", &format!("paths: {{'/a/{{id}}/{{no}}': {{get: {}}}}}", op(""))),
            Err("invalid OpenAPI: invalid paths: operation GET /a/{id}/{no} must define exactly all path parameters (missing: [id no])".into())
        );
        assert_eq!(
            doc("3.0.3", &format!("paths: {{/a: {{get: {}}}}}", op(id))),
            Err("invalid OpenAPI: invalid paths: operation GET /a must define exactly all path parameters (missing: [id])".into())
        );
        assert_eq!(
            doc("3.0.3", "paths: {'/a/{id}': {}, '/a/{no}': {}}"),
            Err(
                "invalid OpenAPI: invalid paths: conflicting paths \"/a/{no}\" and \"/a/{id}\""
                    .into()
            )
        );
        assert!(doc("3.0.3", "paths: {a: {}}").is_err());
        assert_eq!(doc("3.1.0", "paths: ~"), Ok(()));
        assert!(doc("3.0.3", "paths: ~").is_err());
    }

    #[test]
    fn blank_has_no_operations() {
        let doc = blank("Shop", "v2", "https://shop.test");
        assert_eq!(doc["info"]["version"], "2");
        assert_eq!(doc["servers"][0]["url"], "https://shop.test");
        assert!(doc["paths"].as_object().unwrap().is_empty());
    }
}
