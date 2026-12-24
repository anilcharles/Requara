//! The Rust core must match the Go server's outputs in fixtures/core/expected (#803). Each
//! file is a list of cases: {name, input, expected}. The Go server
//! (removed in #790) wrote them, so change one by hand only when the behaviour should change.

use requara_server::core;
use requara_server::core::{curl, postman};
use requara_server::spec;
use serde_json::{Value, json};
use std::path::PathBuf;

fn fixture(group: &str) -> Vec<Value> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/core/expected")
        .join(format!("{group}.json"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let cases: Vec<Value> = serde_json::from_str(&text).expect("fixture json");
    assert!(!cases.is_empty(), "{group}: no cases");
    cases
}

fn case_name(c: &Value) -> String {
    c["name"].as_str().unwrap_or("?").to_string()
}

#[test]
fn curl_commands_read_as_go_reads_them() {
    for c in fixture("curl") {
        let input = c["input"].as_str().expect("curl input");
        let got = match curl::parse_curl(input) {
            Ok(r) => serde_json::to_value(r).expect("encode"),
            Err(e) => json!({"error": e}),
        };
        assert_eq!(got, c["expected"], "curl case {:?}", case_name(&c));
    }
}

#[test]
fn postman_collections_read_and_export_as_go_does() {
    for c in fixture("postman") {
        let raw = match &c["input"] {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let name = case_name(&c);
        let expected = &c["expected"];
        match postman::parse_postman(raw.as_bytes()) {
            Err(got) => {
                let want = expected["error"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{name}: Go parsed it, Rust refused: {got}"));
                // The JSON syntax error text is the decoder's own; the rest is ours to match.
                if want.starts_with("not a Postman collection: ") {
                    assert!(
                        got.starts_with("not a Postman collection: "),
                        "{name}: {got}"
                    );
                } else {
                    assert_eq!(got, want, "{name}");
                }
            }
            Ok(collection) => {
                assert!(
                    expected.get("error").is_none(),
                    "{name}: Rust parsed it, Go refused: {}",
                    expected["error"]
                );
                let got = serde_json::to_value(&collection).expect("encode");
                assert_eq!(got, expected["collection"], "{name}: collection");
                let export = postman::export_postman(&collection);
                assert_eq!(
                    export,
                    expected["export"].as_str().unwrap(),
                    "{name}: export bytes"
                );
            }
        }
    }
}

fn payments() -> spec::Spec {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/spec/inputs/payments.yaml");
    let raw = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    spec::parse(&raw).expect("payments parses")
}

#[test]
fn version_and_sentence_helpers_match_go() {
    for c in fixture("small") {
        let name = case_name(&c);
        let input = c["input"].as_str().expect("string input");
        if name.strip_prefix("slug ").is_some() {
            assert_eq!(core::files::slug(input), c["expected"], "{name}");
        } else if name.strip_prefix("version ").is_some() {
            assert_eq!(core::normalize_version(input), c["expected"], "{name}");
        } else if name.strip_prefix("sentence ").is_some() {
            assert_eq!(core::first_sentence(input), c["expected"], "{name}");
        }
    }
}

#[test]
fn bump_matches_go() {
    for c in fixture("bump") {
        let changes: Vec<core::ChangeFlag> = c["input"]["changes"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|x| core::ChangeFlag {
                        kind: x["kind"].as_str().unwrap().into(),
                        breaking: x["breaking"].as_bool().unwrap(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let version = c["input"]["version"].as_str().unwrap();
        assert_eq!(
            core::bump(version, &changes),
            c["expected"],
            "bump {version:?}"
        );
    }
}

#[test]
fn mock_answers_match_go() {
    let doc = payments();
    for c in fixture("mock") {
        let input = &c["input"];
        let body = input["body"].as_str().unwrap_or("");
        let got = core::mock_answer(
            &doc,
            input["method"].as_str().unwrap(),
            input["path"].as_str().unwrap(),
            input["prefer"].as_str().unwrap_or(""),
            if body.is_empty() { None } else { Some(body) },
        );
        assert_eq!(
            serde_json::to_value(got).unwrap(),
            c["expected"],
            "mock {:?}",
            case_name(&c)
        );
    }
}

#[test]
fn docs_and_requests_match_go() {
    let doc = payments();
    for c in fixture("docs") {
        let name = case_name(&c);
        let got = match name.as_str() {
            "requests-for" => {
                let existing: std::collections::HashSet<String> =
                    ["GET /v2/charges".to_string()].into_iter().collect();
                serde_json::to_value(core::requests_for(&doc, &existing, "https://api.acme.dev"))
                    .unwrap()
            }
            "operation-detail" => match core::operation_detail(&doc, None, "POST /v2/charges") {
                Ok(v) => v,
                Err(e) => json!({"error": e}),
            },
            "doc-operations" => serde_json::to_value(core::doc_operations(&doc)).unwrap(),
            other => panic!("unknown docs case {other}"),
        };
        assert_eq!(got, c["expected"], "docs case {name}");
    }
}

#[test]
fn resource_template_matches_go() {
    let cases = fixture("resource");
    for c in cases {
        let mut doc = json!({"openapi": "3.0.3", "info": {"title": "Items", "version": "1.0.0"}, "paths": {}});
        core::add_resource_template(&mut doc);
        assert_eq!(doc, c["expected"], "resource template");
    }
}

#[test]
fn design_editor_edits_match_go() {
    for c in fixture("update") {
        let name = case_name(&c);
        let edit: core::OperationEdit =
            serde_json::from_value(c["input"].clone()).expect("edit input");
        let mut doc = payments();
        let (key, error, status) = match core::update_operation(&mut doc, &edit) {
            Ok(key) => (key, String::new(), 0),
            Err(e) => (String::new(), e.msg, i64::from(e.status)),
        };
        let operations: Vec<String> = spec::operations(&doc).into_iter().map(|o| o.key).collect();
        let want = &c["expected"];
        assert_eq!(key, want["key"].as_str().unwrap(), "{name}: key");
        assert_eq!(error, want["error"].as_str().unwrap(), "{name}: error");
        assert_eq!(status, want["status"].as_i64().unwrap(), "{name}: status");
        let want_ops: Vec<String> = want["operations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        assert_eq!(operations, want_ops, "{name}: operations");
    }
}

#[test]
fn collection_files_match_go() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/core/files");
    for c in fixture("files") {
        let name = case_name(&c);
        let collection: core::model::Collection =
            serde_json::from_value(c["input"].clone()).expect("collection input");
        let zip_bytes = core::files::export_files(&collection).expect("export");
        let got_entries = zip_entries(&zip_bytes);
        assert_eq!(
            got_entries, c["expected"]["entries"],
            "{name}: entries of the zip"
        );
        let saved = std::fs::read(dir.join(format!("files-{name}.zip"))).expect("saved zip");
        let back = core::files::parse_files(&saved);
        let want = &c["expected"]["roundtrip"];
        match back {
            Ok(col) => assert_eq!(
                serde_json::to_value(col).unwrap(),
                *want,
                "{name}: roundtrip"
            ),
            Err(e) => assert_eq!(json!({"error": e}), *want, "{name}: roundtrip error"),
        }
    }
}

/// The name and text of each file in a zip, in order (as the Go test lists them).
fn zip_entries(data: &[u8]) -> Value {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(data)).expect("zip");
    let mut out = Vec::new();
    for i in 0..archive.len() {
        let mut f = archive.by_index(i).expect("entry");
        let name = f.name().expect("name").to_string();
        let mut content = String::new();
        std::io::Read::read_to_string(&mut f, &mut content).expect("text");
        out.push(json!({"name": name, "content": content}));
    }
    Value::Array(out)
}
