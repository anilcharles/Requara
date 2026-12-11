//! The script sandbox, ported from the Go server's internal/sandbox (#801, under #668).
//! Pre-request and tests scripts run in QuickJS compiled to WebAssembly, the
//! same qjs.wasm the Go server embeds. This module has the parts that don't
//! need the engine: the types, the JavaScript each run is built from, the
//! memory cap put on the module, and the Go-compatible JSON they are sent as.
//! Each part is checked against the Go outputs in fixtures/sandbox.

pub mod code;
pub mod gojson;
pub mod types;
pub mod wasmlimit;

/// Strips what follows the first line of an error, as the Go sandbox reports it.
pub fn clean_err(s: &str) -> String {
    match s.find('\n') {
        Some(i) if i > 0 => s[..i].to_string(),
        _ => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::Value;

    use super::{clean_err, code, gojson, types::Input, wasmlimit};

    const FIXTURES: &str = include_str!("../../fixtures/sandbox/helpers.json");

    fn fixtures() -> Value {
        serde_json::from_str(FIXTURES).expect("helpers.json parses")
    }

    fn group<'a>(all: &'a Value, name: &str) -> &'a Vec<Value> {
        all[name]
            .as_array()
            .unwrap_or_else(|| panic!("fixture group {name} is missing"))
    }

    fn text<'a>(case: &'a Value, field: &str) -> &'a str {
        case[field]
            .as_str()
            .unwrap_or_else(|| panic!("case has no string {field}: {case}"))
    }

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
            .collect()
    }

    fn sha256_hex(b: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        Sha256::digest(b)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect()
    }

    #[test]
    fn clean_err_matches_go() {
        let all = fixtures();
        let cases = group(&all, "cleanErr");
        assert!(!cases.is_empty());
        for c in cases {
            assert_eq!(clean_err(text(c, "in")), text(c, "out"), "{c}");
        }
    }

    #[test]
    fn wasm_pages_match_go() {
        let all = fixtures();
        assert_eq!(
            all["wasmPages"].as_u64().unwrap(),
            u64::from(wasmlimit::WASM_PAGES)
        );
    }

    #[test]
    fn set_memory_max_matches_go() {
        let all = fixtures();
        let cases = group(&all, "setMemoryMax");
        assert!(!cases.is_empty());
        for c in cases {
            let module = if text(c, "in").is_empty() {
                include_bytes!("../../../internal/sandbox/qjs.wasm").to_vec()
            } else {
                unhex(text(c, "in"))
            };
            let pages = c["pages"].as_u64().unwrap() as u32;
            let got = wasmlimit::set_memory_max(&module, pages);
            let err = text(c, "err");
            if !err.is_empty() {
                assert_eq!(got.unwrap_err(), err, "{c}");
            } else if !text(c, "sha256").is_empty() {
                assert_eq!(
                    sha256_hex(&got.unwrap()),
                    text(c, "sha256"),
                    "{}",
                    c["name"]
                );
            } else {
                assert_eq!(got.unwrap(), unhex(text(c, "out")), "{}", c["name"]);
            }
        }
    }

    #[test]
    fn compose_matches_go() {
        let all = fixtures();
        let cases = group(&all, "compose");
        assert!(!cases.is_empty());
        for c in cases {
            let input: Input = serde_json::from_value(c["input"].clone()).expect("input");
            assert_eq!(
                gojson::to_go_json(&input),
                text(c, "inputJSON"),
                "input JSON"
            );
            assert_eq!(
                code::build_code(text(c, "script"), &input),
                text(c, "code"),
                "code"
            );
        }
    }

    #[test]
    fn prelude_is_the_go_prelude() {
        assert!(code::PRELUDE.contains("__MAX_SUB__") && code::PRELUDE.contains("__INPUT__"));
        assert!(code::PRELUDE.starts_with('\n'));
    }

    #[test]
    fn map_order_is_sorted_like_go() {
        let mut m = BTreeMap::new();
        m.insert("b".to_string(), "1".to_string());
        m.insert("a".to_string(), "2".to_string());
        assert_eq!(gojson::to_go_json(&m), r#"{"a":"2","b":"1"}"#);
    }
}
