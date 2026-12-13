//! JSON request bodies with the size limit and answers of Go's decodeBody.

use axum::http::StatusCode;
use serde::de::DeserializeOwned;

/// Go's maxJSONBody.
pub const MAX_JSON_BODY: usize = 5 << 20;

/// A body that could not be decoded: the status and message to answer with.
pub type BodyError = (StatusCode, String);

/// Decodes an already-read JSON body of at most `max` bytes, as decodeBody does:
/// 413 for a body over the limit, 400 "Invalid JSON: ..." otherwise. A body
/// that did not arrive (the read failed) is the caller's `bodyReadFailure`.
pub fn decode_json<T: DeserializeOwned>(body: &[u8], max: usize) -> Result<T, BodyError> {
    if body.len() > max {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("The request is too large: it can be up to {} MB", max >> 20),
        ));
    }
    if body.iter().all(|b| b.is_ascii_whitespace()) {
        return Err((
            StatusCode::BAD_REQUEST,
            "Invalid JSON: the body is empty".into(),
        ));
    }
    // Like Go's json.Decoder: one value is read and anything after it is ignored.
    let mut de = serde_json::Deserializer::from_slice(body);
    match T::deserialize(&mut de) {
        Ok(v) => Ok(v),
        Err(e) if e.is_eof() => Err((
            StatusCode::BAD_REQUEST,
            "Invalid JSON: the body ends before the JSON does".into(),
        )),
        Err(e) => Err((
            StatusCode::BAD_REQUEST,
            format!("Invalid JSON: {}", go_message(&e, body)),
        )),
    }
}

/// Go's wording of a decode error: "invalid character 'x' looking for beginning
/// of value" for a syntax error, "json: cannot unmarshal string into Go value of
/// type int" for a value of the wrong type.
fn go_message(e: &serde_json::Error, body: &[u8]) -> String {
    use serde_json::error::Category;
    match e.classify() {
        Category::Syntax => {
            // serde reports the line and column; the byte there is the one Go names.
            let (mut line, mut col) = (1, 0);
            for &b in body {
                if b == b'\n' {
                    line += 1;
                    col = 0;
                } else {
                    col += 1;
                }
                if line == e.line() && col == e.column() {
                    return format!(
                        "invalid character {} looking for beginning of value",
                        quote_byte(b)
                    );
                }
            }
            e.to_string()
        }
        Category::Data => {
            let text = e.to_string();
            let text = text.split(" at line ").next().unwrap_or(&text);
            if let Some(rest) = text.strip_prefix("invalid type: ") {
                let (got, want) = rest.split_once(", expected ").unwrap_or((rest, "value"));
                let got = match got.split([' ', '(']).next().unwrap_or(got) {
                    "integer" | "floating" | "float" => "number",
                    "boolean" => "bool",
                    "map" => "object",
                    "sequence" => "array",
                    "unit" => "null",
                    g => g,
                };
                let want = match want {
                    w if w.starts_with(['i', 'u'])
                        && w[1..].chars().all(|c| c.is_ascii_digit()) =>
                    {
                        "int"
                    }
                    w if w.starts_with('f') => "float64",
                    "a boolean" => "bool",
                    "a string" => "string",
                    "a sequence" => "slice",
                    "a map" => "map",
                    w => w,
                };
                return format!("json: cannot unmarshal {got} into Go value of type {want}");
            }
            text.to_string()
        }
        _ => e.to_string(),
    }
}

fn quote_byte(b: u8) -> String {
    if b == b'\'' {
        "'\\''".into()
    } else {
        format!("'{}'", b as char)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_body_is_400() {
        let r: Result<serde_json::Value, _> = decode_json(b"  \n", MAX_JSON_BODY);
        assert_eq!(r.unwrap_err().1, "Invalid JSON: the body is empty");
    }

    #[test]
    fn too_large_is_413_with_the_limit_in_mb() {
        let r: Result<serde_json::Value, _> = decode_json(b"{}", 1);
        // 1 byte limit: "{}" is over it.
        let (s, m) = r.unwrap_err();
        assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(m, "The request is too large: it can be up to 0 MB");
    }

    #[test]
    fn a_truncated_body_is_named_as_go_names_it() {
        let r: Result<serde_json::Value, _> = decode_json(br#"{"a":"#, MAX_JSON_BODY);
        assert_eq!(
            r.unwrap_err().1,
            "Invalid JSON: the body ends before the JSON does"
        );
    }

    #[test]
    fn trailing_data_after_the_value_is_ignored() {
        let v: serde_json::Value = decode_json(br#"{"a":1} garbage"#, MAX_JSON_BODY).unwrap();
        assert_eq!(v["a"], 1);
    }

    #[test]
    fn a_syntax_error_names_the_character_as_go_does() {
        let r: Result<serde_json::Value, _> = decode_json(br#"{"name": nope}"#, MAX_JSON_BODY);
        assert_eq!(
            r.unwrap_err().1,
            "Invalid JSON: invalid character 'o' looking for beginning of value"
        );
    }

    #[test]
    fn a_wrong_type_is_named_as_go_names_it() {
        #[derive(serde::Deserialize, Debug)]
        struct T {
            #[allow(dead_code)]
            n: i64,
        }
        let r: Result<T, _> = decode_json(br#"{"n":"three"}"#, MAX_JSON_BODY);
        assert_eq!(
            r.unwrap_err().1,
            "Invalid JSON: json: cannot unmarshal string into Go value of type int"
        );
    }

    #[test]
    fn a_wrong_type_in_a_list_has_no_item_position() {
        #[derive(serde::Deserialize, Debug)]
        struct T {
            #[allow(dead_code)]
            key: i64,
        }
        let r: Result<Vec<T>, _> = decode_json(br#"[{"key":"x"}]"#, MAX_JSON_BODY);
        let m = r.unwrap_err().1;
        assert_eq!(
            m,
            "Invalid JSON: json: cannot unmarshal string into Go value of type int"
        );
        assert!(!m.contains("[0]"));
    }

    #[test]
    fn valid_json_decodes() {
        let v: serde_json::Value = decode_json(br#"{"a":1}"#, MAX_JSON_BODY).unwrap();
        assert_eq!(v["a"], 1);
    }
}
