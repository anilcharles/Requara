//! The request runner, ported from the Go server's internal/runner (#800, under #668).
//! This module holds the pure helpers the runner is built from: variables,
//! query strings and URLs, scheme defaults, and secret masking; the send
//! pipeline (pipeline.rs), auth, bodies and event streams; and, with the net
//! feature, the server's network client and guard.
//! Each helper is checked against the outputs the Go code gives, in
//! fixtures/runner/helpers.json (written by server/api/internal/runner/export_fixtures_test.go).

pub mod auth;
#[cfg(feature = "net")]
pub mod auth_net;
pub mod body;
#[cfg(feature = "net")]
pub mod conn_timing;
pub mod gourl;
#[cfg(feature = "net")]
pub mod guard;
pub mod helpers;
#[cfg(feature = "native")]
pub mod host;
pub mod json_tree;
#[cfg(feature = "net")]
pub mod native;
pub mod pipeline;
pub mod query;
pub mod redact;
pub mod scheme;
pub mod send;
pub mod spec;
pub mod sse;
pub mod timings;
#[cfg(feature = "net")]
pub mod transport;
pub mod wording;

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::Value;

    use super::{helpers, query, redact, scheme};

    const FIXTURES: &str = include_str!("../../../fixtures/runner/helpers.json");

    fn fixtures() -> Value {
        serde_json::from_str(FIXTURES).expect("helpers.json parses")
    }

    /// The cases of one group; an empty group would make a test pass for nothing.
    fn cases(all: &Value, group: &str) -> Vec<Value> {
        let list = all[group]
            .as_array()
            .unwrap_or_else(|| panic!("fixture group {group} is missing"))
            .clone();
        assert!(!list.is_empty(), "fixture group {group} is empty");
        list
    }

    fn text<'a>(case: &'a Value, field: &str) -> &'a str {
        case[field]
            .as_str()
            .unwrap_or_else(|| panic!("case has no string {field}: {case}"))
    }

    fn strings(case: &Value, field: &str) -> Vec<String> {
        case[field]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn with_scheme_matches_go() {
        let all = fixtures();
        for c in cases(&all, "withScheme") {
            assert_eq!(scheme::with_scheme(text(&c, "in")), text(&c, "out"), "{c}");
        }
    }

    #[test]
    fn substitute_matches_go() {
        let all = fixtures();
        for c in cases(&all, "substitute") {
            let vars: HashMap<String, String> = c["vars"]
                .as_object()
                .map(|m| {
                    m.iter()
                        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                helpers::substitute(text(&c, "in"), &vars),
                text(&c, "out"),
                "{c}"
            );
        }
    }

    #[test]
    fn wire_query_matches_go() {
        let all = fixtures();
        for c in cases(&all, "wireQuery") {
            assert_eq!(query::wire_query(text(&c, "in")), text(&c, "out"), "{c}");
        }
    }

    #[test]
    fn controls_encoded_matches_go() {
        let all = fixtures();
        for c in cases(&all, "controlsEncoded") {
            assert_eq!(
                query::controls_encoded(text(&c, "in")),
                text(&c, "out"),
                "{c}"
            );
        }
    }

    #[test]
    fn encode_path_controls_matches_go() {
        let all = fixtures();
        for c in cases(&all, "encodePathControls") {
            assert_eq!(
                query::encode_path_controls(text(&c, "in")),
                text(&c, "out"),
                "{c}"
            );
        }
    }

    #[test]
    fn split_url_matches_go() {
        let all = fixtures();
        for c in cases(&all, "splitURL") {
            let got = query::split_url(text(&c, "in"));
            assert_eq!(got.0, text(&c, "base"), "{c}");
            assert_eq!(got.1, text(&c, "query"), "{c}");
            assert_eq!(got.2, text(&c, "fragment"), "{c}");
        }
    }

    #[test]
    fn unsendable_as_written_matches_go() {
        let all = fixtures();
        for c in cases(&all, "unsendableAsWritten") {
            assert_eq!(
                query::unsendable_as_written(text(&c, "base"), text(&c, "query")),
                text(&c, "out"),
                "{c}"
            );
        }
    }

    #[test]
    fn query_decode_matches_go() {
        let all = fixtures();
        for c in cases(&all, "queryDecode") {
            assert_eq!(
                query::query_decode(text(&c, "in")),
                text(&c, "out").as_bytes(),
                "{c}"
            );
        }
    }

    #[test]
    fn query_has_matches_go() {
        let all = fixtures();
        for c in cases(&all, "queryHas") {
            let got = query::query_has(text(&c, "raw"), text(&c, "key"), text(&c, "value"));
            assert_eq!(got, c["out"].as_bool().unwrap(), "{c}");
        }
    }

    #[test]
    fn query_has_written_matches_go() {
        let all = fixtures();
        for c in cases(&all, "queryHasWritten") {
            let got = query::query_has_written(text(&c, "raw"), text(&c, "key"), text(&c, "value"));
            assert_eq!(got, c["out"].as_bool().unwrap(), "{c}");
        }
    }

    #[test]
    fn append_query_matches_go() {
        let all = fixtures();
        for c in cases(&all, "appendQuery") {
            assert_eq!(
                query::append_query(text(&c, "raw"), text(&c, "pair")),
                text(&c, "out"),
                "{c}"
            );
        }
    }

    #[test]
    fn set_query_matches_go() {
        let all = fixtures();
        for c in cases(&all, "setQuery") {
            let key = text(&c, "key").to_string();
            let decoded = text(&c, "mode") == "decoded";
            let has_key = |k: &str| {
                if decoded {
                    query::query_decode(k) == key.as_bytes()
                } else {
                    k == key
                }
            };
            assert_eq!(
                query::set_query(text(&c, "raw"), text(&c, "pair"), has_key),
                text(&c, "out"),
                "{c}"
            );
        }
    }

    #[test]
    fn redactor_matches_go() {
        let all = fixtures();
        for c in cases(&all, "redactor") {
            let got = redact::redactor(&strings(&c, "secrets")).apply(text(&c, "in"));
            assert_eq!(got, text(&c, "out"), "{c}");
        }
    }

    #[test]
    fn response_masker_matches_go() {
        let all = fixtures();
        for c in cases(&all, "responseMasker") {
            let got = redact::response_masker(&strings(&c, "secrets")).apply(text(&c, "in"));
            assert_eq!(got, text(&c, "out"), "{c}");
        }
    }

    #[test]
    fn replace_token_matches_go() {
        let all = fixtures();
        for c in cases(&all, "replaceToken") {
            let got = redact::replace_token(text(&c, "s"), text(&c, "tok"), text(&c, "with"));
            assert_eq!(got, text(&c, "out"), "{c}");
        }
    }
}
