//! JSON request bodies with the size limit and answers of Go's decodeBody.

use axum::http::StatusCode;
use serde::de::DeserializeOwned;

use super::gojson::{self, ScanError};

/// Go's maxJSONBody.
pub const MAX_JSON_BODY: usize = 5 << 20;

/// A body that could not be decoded: the status and message to answer with.
pub type BodyError = (StatusCode, String);

/// Go's bodyCutShort: the connection closed or failed before the body arrived.
pub const BODY_CUT_SHORT: &str = "The request was cut short before all of it arrived";
/// Go's bodyTooSlow: the body did not arrive within the server's read limit (src/serve.rs).
pub const BODY_TOO_SLOW: &str = "The request took too long to arrive";

/// The error a request body gives when the server's read limit ends it (src/serve.rs).
#[derive(Debug)]
pub struct TooSlow;

impl std::fmt::Display for TooSlow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the request body did not arrive within the read limit")
    }
}

impl std::error::Error for TooSlow {}

/// Whether e, or an error it wraps, is the read limit's TooSlow.
pub fn is_too_slow(e: &(dyn std::error::Error + 'static)) -> bool {
    let mut cur = Some(e);
    while let Some(err) = cur {
        if err.is::<TooSlow>() {
            return true;
        }
        cur = err.source();
    }
    false
}

/// Go's bodyReadFailure for a body that is not too large: 408 with BODY_TOO_SLOW when the
/// read limit ended it, else 400 with BODY_CUT_SHORT. The error itself goes to the log only.
pub fn read_failure(e: &(dyn std::error::Error + 'static)) -> (StatusCode, &'static str) {
    let (status, msg) = if is_too_slow(e) {
        (StatusCode::REQUEST_TIMEOUT, BODY_TOO_SLOW)
    } else {
        (StatusCode::BAD_REQUEST, BODY_CUT_SHORT)
    };
    tracing::warn!(status = status.as_u16(), err = %e, "request body not read");
    (status, msg)
}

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
    let bad = |msg: &str| (StatusCode::BAD_REQUEST, format!("Invalid JSON: {msg}"));
    if body
        .iter()
        .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
    {
        return Err(bad("the body is empty"));
    }
    // Like Go's json.Decoder: one value is read and anything after it is ignored.
    let end = gojson::scan(body).map_err(|e| match e {
        ScanError::Eof => bad("the body ends before the JSON does"),
        ScanError::Syntax(msg) => bad(&msg),
    })?;
    // Go reads a byte that is not UTF-8 as U+FFFD.
    let text = String::from_utf8_lossy(&body[..end]);
    let value = serde_json::from_str(&text).map_err(|e| bad(&e.to_string()))?;
    gojson::from_value(value).map_err(|e| bad(&e.to_string()))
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
        let r: Result<serde_json::Value, _> = decode_json(br#"{"name": xyz}"#, MAX_JSON_BODY);
        assert_eq!(
            r.unwrap_err().1,
            "Invalid JSON: invalid character 'x' looking for beginning of value"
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
            "Invalid JSON: json: cannot unmarshal string into Go struct field .n of type int"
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
            "Invalid JSON: json: cannot unmarshal string into Go struct field .key of type int"
        );
        assert!(!m.contains("[0]"));
    }

    #[test]
    fn valid_json_decodes() {
        let v: serde_json::Value = decode_json(br#"{"a":1}"#, MAX_JSON_BODY).unwrap();
        assert_eq!(v["a"], 1);
    }
}
