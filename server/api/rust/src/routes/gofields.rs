//! Reads a JSON object the way Go's encoding/json fills a struct: keys match a field by exact
//! name first, then without regard to case; a value of the wrong type is an error whose text is
//! Go's ("json: cannot unmarshal string into Go struct field T.name of type bool"). A null
//! changes nothing. Handlers that need Go's messages for a body that decodes but does not fit
//! use this instead of serde's derive, which is case-sensitive and words its errors its own way.

use axum::http::StatusCode;
use serde_json::{Map, Value};

use crate::http::body::{BodyError, decode_json};

/// What Go calls the kind of a JSON value in an UnmarshalTypeError.
pub fn kind(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(_) => "bool".into(),
        Value::Number(_) => "number".into(),
        Value::String(_) => "string".into(),
        Value::Array(_) => "array".into(),
        Value::Object(_) => "object".into(),
    }
}

/// A body decoded as one JSON object (None for null). A value that is not an object is Go's
/// error for decoding into the struct type named by go_type (reflect's text of the type).
pub fn read_object(
    body: &[u8],
    max: usize,
    go_type: &str,
) -> Result<Option<Map<String, Value>>, BodyError> {
    let v: Value = decode_json(body, max)?;
    match v {
        Value::Null => Ok(None),
        Value::Object(m) => Ok(Some(m)),
        other => {
            let k = kind(&other);
            Err((
                StatusCode::BAD_REQUEST,
                format!("Invalid JSON: json: cannot unmarshal {k} into Go value of type {go_type}"),
            ))
        }
    }
}

/// The fields of one decoded object. strukt is the Go struct's name ("" for an anonymous
/// struct) and prefix the path of the object inside it ("" or "banner.").
pub struct Fields<'a> {
    map: &'a Map<String, Value>,
    strukt: &'a str,
    prefix: &'a str,
}

fn fold_eq(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

impl<'a> Fields<'a> {
    pub fn new(map: &'a Map<String, Value>, strukt: &'a str, prefix: &'a str) -> Self {
        Fields {
            map,
            strukt,
            prefix,
        }
    }

    /// The value Go ends with for a field: the last key, in document order, that names it.
    pub fn get(&self, name: &str) -> Option<&'a Value> {
        self.map
            .iter()
            .filter(|(k, _)| fold_eq(k, name))
            .map(|(_, v)| v)
            .next_back()
    }

    fn mismatch(&self, name: &str, v: &Value, go_type: &str) -> String {
        format!(
            "Invalid JSON: json: cannot unmarshal {} into Go struct field {}.{}{} of type {}",
            kind_for_type_error(v, go_type),
            self.strukt,
            self.prefix,
            name,
            go_type
        )
    }

    /// A string field: None when absent or null.
    pub fn string(&self, name: &str) -> Result<Option<String>, String> {
        match self.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(v) => Err(self.mismatch(name, v, "string")),
        }
    }

    pub fn boolean(&self, name: &str) -> Result<Option<bool>, String> {
        match self.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(v) => Err(self.mismatch(name, v, "bool")),
        }
    }

    /// An int field (64-bit here).
    pub fn int(&self, name: &str) -> Result<Option<i64>, String> {
        match self.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(n)) if n.is_i64() => Ok(n.as_i64()),
            Some(v) => Err(self.mismatch(name, v, "int")),
        }
    }

    /// A []string field.
    pub fn strings(&self, name: &str) -> Result<Option<Vec<String>>, String> {
        match self.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Array(a)) => {
                let mut out = Vec::new();
                for e in a {
                    match e {
                        Value::String(s) => out.push(s.clone()),
                        Value::Null => out.push(String::new()),
                        other => {
                            return Err(self.mismatch(name, other, "string"));
                        }
                    }
                }
                Ok(Some(out))
            }
            Some(v) => Err(self.mismatch(name, v, "[]string")),
        }
    }
}

/// Go names a number with its text only when it does not fit a number field (1.5 for an int);
/// a number meeting a string or a bool field is just "number".
fn kind_for_type_error(v: &Value, go_type: &str) -> String {
    match v {
        Value::Number(n) if go_type == "int" => format!("number {n}"),
        Value::Number(_) => "number".into(),
        o => kind(o),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keys_match_without_regard_to_case() {
        let m = json!({"NAME": "a", "Name": "b"});
        let f = Fields::new(m.as_object().unwrap(), "", "");
        assert_eq!(f.string("name").unwrap().as_deref(), Some("b"));
    }

    #[test]
    fn a_wrong_type_is_worded_as_go_words_it() {
        let m = json!({"name": 5, "autoJoin": "yes", "days": 1.5});
        let f = Fields::new(m.as_object().unwrap(), "", "");
        assert_eq!(
            f.string("name").unwrap_err(),
            "Invalid JSON: json: cannot unmarshal number into Go struct field .name of type string"
        );
        assert_eq!(
            f.boolean("autoJoin").unwrap_err(),
            "Invalid JSON: json: cannot unmarshal string into Go struct field .autoJoin of type bool"
        );
        assert!(f.int("days").unwrap_err().contains("number 1.5"));
    }

    #[test]
    fn null_and_missing_change_nothing() {
        let m = json!({"a": null});
        let f = Fields::new(m.as_object().unwrap(), "", "");
        assert_eq!(f.string("a").unwrap(), None);
        assert_eq!(f.boolean("b").unwrap(), None);
    }
}
