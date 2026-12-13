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
        Err(e) => Err((StatusCode::BAD_REQUEST, format!("Invalid JSON: {e}"))),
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
    fn valid_json_decodes() {
        let v: serde_json::Value = decode_json(br#"{"a":1}"#, MAX_JSON_BODY).unwrap();
        assert_eq!(v["a"], 1);
    }
}
