//! A document as kin-openapi writes it back (spec.FromJSON, then spec.ToJSON): known fields that
//! hold nothing are left out, required ones are always there, and every other key is kept as an
//! extension. The stored drafts and versions must have this form, because the server compares them
//! as jsonb ("has draft changes"), and the downloads are this text. The rules are the MarshalYAML
//! methods of kin-openapi's openapi3 package, one table entry per field.
//!
//! Keys come out sorted at every level and numbers as a Go float64, as encoding/json gives them.

use serde_json::{Map, Number, Value};

/// The object types of an OpenAPI document.
#[derive(Clone, Copy, PartialEq)]
enum T {
    /// Any value, kept as it is.
    Any,
    Root,
    Info,
    Contact,
    License,
    Server,
    ServerVariable,
    Tag,
    ExternalDocs,
    Components,
    Paths,
    PathItem,
    Operation,
    /// A parameter or a header.
    Parameter,
    RequestBody,
    MediaType,
    Responses,
    Response,
    Encoding,
    Example,
    Link,
    Callback,
    Schema,
    Xml,
    Discriminator,
    SecurityScheme,
    Flows,
    Flow,
}

/// When a field is written, and what it holds.
#[derive(Clone, Copy)]
enum K {
    /// A string, left out when empty.
    Text,
    /// A string that is always written.
    TextAlways,
    /// A boolean, left out when false.
    Flag,
    /// A count, left out when zero.
    Count,
    /// Anything, left out when null.
    Set(T),
    /// Always written, null when missing.
    Always(T),
    /// An object by name, left out when empty.
    Map(T),
    /// Always written: an object by name, null when missing.
    MapAlways(T),
    /// A list, left out when empty.
    List(T),
    /// A list, left out when null but not when empty.
    ListSet(T),
    /// A schema's type: a name or a list of names, one of them written as a name.
    Types,
}

use K::*;

fn fields(t: T) -> &'static [(&'static str, K)] {
    match t {
        T::Any | T::Paths | T::Responses | T::Callback => &[],
        T::Root => &[
            ("openapi", TextAlways),
            ("components", Set(T::Components)),
            ("info", Always(T::Info)),
            ("paths", Always(T::Paths)),
            ("security", List(T::Any)),
            ("servers", List(T::Server)),
            ("tags", List(T::Tag)),
            ("externalDocs", Set(T::ExternalDocs)),
            ("webhooks", Map(T::PathItem)),
            ("jsonSchemaDialect", Text),
        ],
        T::Info => &[
            ("title", TextAlways),
            ("summary", Text),
            ("description", Text),
            ("termsOfService", Text),
            ("contact", Set(T::Contact)),
            ("license", Set(T::License)),
            ("version", TextAlways),
        ],
        T::Contact => &[("name", Text), ("url", Text), ("email", Text)],
        T::License => &[("name", TextAlways), ("url", Text), ("identifier", Text)],
        T::Server => &[
            ("url", TextAlways),
            ("description", Text),
            ("variables", Map(T::ServerVariable)),
        ],
        T::ServerVariable => &[
            ("enum", List(T::Any)),
            ("default", Text),
            ("description", Text),
        ],
        T::Tag => &[
            ("name", Text),
            ("description", Text),
            ("externalDocs", Set(T::ExternalDocs)),
        ],
        T::ExternalDocs => &[("description", Text), ("url", Text)],
        T::Components => &[
            ("schemas", Map(T::Schema)),
            ("parameters", Map(T::Parameter)),
            ("headers", Map(T::Parameter)),
            ("requestBodies", Map(T::RequestBody)),
            ("responses", Map(T::Response)),
            ("securitySchemes", Map(T::SecurityScheme)),
            ("examples", Map(T::Example)),
            ("links", Map(T::Link)),
            ("callbacks", Map(T::Callback)),
        ],
        T::PathItem => &[
            ("summary", Text),
            ("description", Text),
            ("connect", Set(T::Operation)),
            ("delete", Set(T::Operation)),
            ("get", Set(T::Operation)),
            ("head", Set(T::Operation)),
            ("options", Set(T::Operation)),
            ("patch", Set(T::Operation)),
            ("post", Set(T::Operation)),
            ("put", Set(T::Operation)),
            ("trace", Set(T::Operation)),
            ("query", Set(T::Operation)),
            ("additionalOperations", Map(T::Operation)),
            ("servers", List(T::Server)),
            ("parameters", List(T::Parameter)),
        ],
        T::Operation => &[
            ("tags", List(T::Any)),
            ("summary", Text),
            ("description", Text),
            ("operationId", Text),
            ("parameters", List(T::Parameter)),
            ("requestBody", Set(T::RequestBody)),
            ("responses", Set(T::Responses)),
            ("callbacks", Map(T::Callback)),
            ("deprecated", Flag),
            ("security", ListSet(T::Any)),
            ("servers", ListSet(T::Server)),
            ("externalDocs", Set(T::ExternalDocs)),
        ],
        T::Parameter => &[
            ("name", Text),
            ("in", Text),
            ("description", Text),
            ("style", Text),
            ("explode", Set(T::Any)),
            ("allowEmptyValue", Flag),
            ("allowReserved", Flag),
            ("deprecated", Flag),
            ("required", Flag),
            ("schema", Set(T::Schema)),
            ("example", Set(T::Any)),
            ("examples", Map(T::Example)),
            ("content", Map(T::MediaType)),
        ],
        T::RequestBody => &[
            ("description", Text),
            ("required", Flag),
            ("content", MapAlways(T::MediaType)),
        ],
        T::MediaType => &[
            ("schema", Set(T::Schema)),
            ("itemSchema", Set(T::Schema)),
            ("example", Set(T::Any)),
            ("examples", Map(T::Example)),
            ("encoding", Map(T::Encoding)),
        ],
        T::Response => &[
            ("description", Set(T::Any)),
            ("headers", Map(T::Parameter)),
            ("content", Map(T::MediaType)),
            ("links", Map(T::Link)),
        ],
        T::Encoding => &[
            ("contentType", Text),
            ("headers", Map(T::Parameter)),
            ("style", Text),
            ("explode", Set(T::Any)),
            ("allowReserved", Flag),
        ],
        T::Example => &[
            ("summary", Text),
            ("description", Text),
            ("value", Set(T::Any)),
            ("externalValue", Text),
        ],
        T::Link => &[
            ("operationRef", Text),
            ("operationId", Text),
            ("description", Text),
            ("parameters", Map(T::Any)),
            ("server", Set(T::Server)),
            ("requestBody", Set(T::Any)),
        ],
        T::Xml => &[
            ("name", Text),
            ("namespace", Text),
            ("prefix", Text),
            ("attribute", Flag),
            ("wrapped", Flag),
        ],
        T::Discriminator => &[("propertyName", TextAlways), ("mapping", Map(T::Any))],
        T::SecurityScheme => &[
            ("type", Text),
            ("description", Text),
            ("name", Text),
            ("in", Text),
            ("scheme", Text),
            ("bearerFormat", Text),
            ("flows", Set(T::Flows)),
            ("openIdConnectUrl", Text),
        ],
        T::Flows => &[
            ("implicit", Set(T::Flow)),
            ("password", Set(T::Flow)),
            ("clientCredentials", Set(T::Flow)),
            ("authorizationCode", Set(T::Flow)),
        ],
        T::Flow => &[
            ("authorizationUrl", Text),
            ("tokenUrl", Text),
            ("refreshUrl", Text),
            ("scopes", MapAlways(T::Any)),
        ],
        T::Schema => &[
            ("oneOf", List(T::Schema)),
            ("anyOf", List(T::Schema)),
            ("allOf", List(T::Schema)),
            ("not", Set(T::Schema)),
            ("type", Types),
            ("title", Text),
            ("format", Text),
            ("description", Text),
            ("enum", List(T::Any)),
            ("default", Set(T::Any)),
            ("example", Set(T::Any)),
            ("externalDocs", Set(T::ExternalDocs)),
            ("uniqueItems", Flag),
            ("exclusiveMinimum", Set(T::Any)),
            ("exclusiveMaximum", Set(T::Any)),
            ("nullable", Flag),
            ("readOnly", Flag),
            ("writeOnly", Flag),
            ("allowEmptyValue", Flag),
            ("deprecated", Flag),
            ("xml", Set(T::Xml)),
            ("minimum", Set(T::Any)),
            ("maximum", Set(T::Any)),
            ("multipleOf", Set(T::Any)),
            ("minLength", Count),
            ("maxLength", Set(T::Any)),
            ("pattern", Text),
            ("minItems", Count),
            ("maxItems", Set(T::Any)),
            ("items", Set(T::Schema)),
            ("required", List(T::Any)),
            ("properties", Map(T::Schema)),
            ("minProperties", Count),
            ("maxProperties", Set(T::Any)),
            ("additionalProperties", Set(T::Schema)),
            ("discriminator", Set(T::Discriminator)),
            ("const", Set(T::Any)),
            ("examples", List(T::Any)),
            ("prefixItems", List(T::Schema)),
            ("contains", Set(T::Schema)),
            ("minContains", Set(T::Any)),
            ("maxContains", Set(T::Any)),
            ("patternProperties", Map(T::Schema)),
            ("dependentSchemas", Map(T::Schema)),
            ("propertyNames", Set(T::Schema)),
            ("unevaluatedItems", Set(T::Schema)),
            ("unevaluatedProperties", Set(T::Schema)),
            ("if", Set(T::Schema)),
            ("then", Set(T::Schema)),
            ("else", Set(T::Schema)),
            ("dependentRequired", Map(T::Any)),
            ("$defs", Map(T::Schema)),
            ("$schema", Text),
            ("$comment", Text),
            ("$id", Text),
            ("$anchor", Text),
            ("$dynamicRef", Text),
            ("$dynamicAnchor", Text),
            ("contentMediaType", Text),
            ("contentEncoding", Text),
            ("contentSchema", Set(T::Schema)),
        ],
    }
}

/// The type of the entries of an object whose keys are names; its "x-" keys are extensions.
fn entries(t: T) -> Option<T> {
    match t {
        T::Paths | T::Callback => Some(T::PathItem),
        T::Responses => Some(T::Response),
        _ => None,
    }
}

/// The types that may be given as a $ref.
fn may_be_ref(t: T) -> bool {
    matches!(
        t,
        T::PathItem
            | T::Parameter
            | T::RequestBody
            | T::Response
            | T::Example
            | T::Link
            | T::Callback
            | T::Schema
            | T::SecurityScheme
    )
}

/// The document in the form it is stored and downloaded in.
pub fn canonical(doc: &Value) -> Value {
    typed(doc, T::Root)
}

/// A value whose keys are sorted and whose numbers are float64s.
fn plain(v: &Value) -> Value {
    match v {
        Value::Number(n) => Value::Number(go_number(n)),
        Value::Array(a) => a.iter().map(plain).collect(),
        Value::Object(m) => sorted(m.iter().map(|(k, v)| (k.clone(), plain(v))).collect()),
        other => other.clone(),
    }
}

/// A number as Go holds it in an any: a float64, written without a fraction when it is whole.
fn go_number(n: &Number) -> Number {
    const EXACT: f64 = 9_007_199_254_740_992.0;
    match n.as_f64() {
        Some(f) if f.fract() == 0.0 && f.abs() <= EXACT => Number::from(f as i64),
        Some(f) => Number::from_f64(f).unwrap_or_else(|| n.clone()),
        None => n.clone(),
    }
}

fn sorted(mut m: Map<String, Value>) -> Value {
    m.sort_keys();
    Value::Object(m)
}

fn typed(v: &Value, t: T) -> Value {
    let Value::Object(m) = v else {
        return plain(v);
    };
    if t == T::Any {
        return plain(v);
    }
    let is_ref = m
        .get("$ref")
        .and_then(Value::as_str)
        .is_some_and(|r| !r.is_empty());
    if is_ref && may_be_ref(t) {
        return reference(m, t);
    }
    object(m, t)
}

/// A $ref with what stands next to it. A schema's siblings apply too, so they are written as a
/// schema writes them, except that a field the schema would leave out stays.
fn reference(m: &Map<String, Value>, t: T) -> Value {
    let mut out: Map<String, Value> = m.iter().map(|(k, v)| (k.clone(), plain(v))).collect();
    if t == T::Schema || t == T::PathItem {
        let Value::Object(written) = object(m, t) else {
            return sorted(out);
        };
        if t == T::PathItem {
            return sorted(written);
        }
        for (k, v) in written {
            out.insert(k, v);
        }
    }
    sorted(out)
}

fn object(m: &Map<String, Value>, t: T) -> Value {
    let mut out = Map::new();
    if let Some(of) = entries(t) {
        for (k, v) in m {
            let t = if k.starts_with("x-") { T::Any } else { of };
            out.insert(k.clone(), typed(v, t));
        }
        return sorted(out);
    }
    let known = fields(t);
    for (k, v) in m {
        if !known.iter().any(|(name, _)| name == k) {
            out.insert(k.clone(), plain(v));
        }
    }
    for (name, kind) in known {
        if let Some(v) = field(m.get(*name).filter(|v| !v.is_null()), *kind) {
            out.insert((*name).into(), v);
        }
    }
    sorted(out)
}

/// What is written for a field, or None when it is left out.
fn field(v: Option<&Value>, kind: K) -> Option<Value> {
    let by_name = |m: &Map<String, Value>, t: T| {
        sorted(m.iter().map(|(k, v)| (k.clone(), typed(v, t))).collect())
    };
    match (kind, v) {
        (TextAlways, None) => Some(Value::String(String::new())),
        (Always(_) | MapAlways(_), None) => Some(Value::Null),
        (_, None) => None,
        (Text, Some(v)) => (v.as_str() != Some("")).then(|| plain(v)),
        (Flag, Some(v)) => (v.as_bool() != Some(false)).then(|| plain(v)),
        (Count, Some(v)) => (v.as_f64() != Some(0.0)).then(|| plain(v)),
        (TextAlways, Some(v)) => Some(plain(v)),
        (Set(t) | Always(t), Some(v)) => Some(typed(v, t)),
        (Map(_), Some(Value::Object(m))) if m.is_empty() => None,
        (Map(t) | MapAlways(t), Some(Value::Object(m))) => Some(by_name(m, t)),
        (List(_) | Types, Some(Value::Array(a))) if a.is_empty() => None,
        (Types, Some(Value::Array(a))) if a.len() == 1 => Some(a[0].clone()),
        (List(t) | ListSet(t), Some(Value::Array(a))) => {
            Some(a.iter().map(|v| typed(v, t)).collect())
        }
        // A value of another kind than the field's: Go refuses the document when it loads it.
        (_, Some(v)) => Some(plain(v)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn empty_fields_are_left_out_and_required_ones_are_not() {
        let got = canonical(&json!({
            "x-b": null, "x-a": {"z": 1.0, "a": 2.50},
            "info": {"title": "T", "description": ""},
            "openapi": "3.0.3", "tags": [], "components": {},
            "paths": {"/a": {"get": {"summary": "", "deprecated": false, "security": [], "tags": [],
                "requestBody": {}, "responses": {"200": {"description": ""}}}}},
        }));
        assert_eq!(
            got.to_string(),
            r#"{"components":{},"info":{"title":"T","version":""},"openapi":"3.0.3","paths":{"/a":{"get":{"requestBody":{"content":null},"responses":{"200":{"description":""}},"security":[]}}},"x-a":{"a":2.5,"z":1},"x-b":null}"#
        );
    }

    #[test]
    fn the_canonical_form_is_its_own_canonical_form() {
        let once = canonical(&json!({
            "openapi": "3.1.0", "info": {"title": "T", "version": "1"},
            "components": {"schemas": {"A": {"$ref": "#/components/schemas/B", "type": ["string"], "pattern": ""},
                "B": {"type": ["string", "null"], "minLength": 0, "additionalProperties": false}}},
        }));
        assert_eq!(once["paths"], Value::Null);
        assert_eq!(once["components"]["schemas"]["A"]["type"], "string");
        assert_eq!(once["components"]["schemas"]["A"]["pattern"], "");
        assert_eq!(canonical(&once), once);
    }
}
