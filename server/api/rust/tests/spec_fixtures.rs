//! The Rust port must match the Go outputs in fixtures/spec/expected byte for byte
//! (#802). The Go server (removed in #790) wrote them. The edit in nested.json is newer: an
//! edited body keeps what its arrays hold (#1186).

use requara_server::spec::{self, Field, Operation, Param, ResponseInfo};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Serialize)]
struct FixtureOp {
    key: String,
    fields: Vec<Field>,
    #[serde(rename = "requestExample")]
    request_example: String,
    responses: Vec<ResponseInfo>,
    params: Vec<Param>,
    samples: BTreeMap<String, String>,
}

#[derive(Serialize)]
struct FixtureEdit {
    operation: String,
    fields: Vec<Field>,
    #[serde(rename = "requestExample")]
    request_example: String,
    samples: BTreeMap<String, String>,
}

#[derive(Serialize)]
struct Fixture {
    #[serde(rename = "baseURL")]
    base_url: String,
    operations: Vec<Operation>,
    ops: Vec<FixtureOp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    edit: Option<FixtureEdit>,
}

/// The same edit the Go fixture exporter makes: insert a field, SetFields, MarkNew.
fn edit_for(name: &str) -> Option<(&'static str, usize, Field)> {
    match name {
        "payments.yaml" => Some((
            "POST /v2/charges",
            3,
            Field {
                name: "capture".into(),
                kind: "boolean".into(),
                description: "Capture immediately. Defaults to true".into(),
                ..Field::default()
            },
        )),
        "refbody.yaml" => Some((
            "POST /items",
            0,
            Field {
                name: "sku".into(),
                kind: "string".into(),
                ..Field::default()
            },
        )),
        "nested.yaml" => Some((
            "POST /orders",
            1,
            Field {
                name: "gift_wrap".into(),
                kind: "boolean".into(),
                ..Field::default()
            },
        )),
        _ => None,
    }
}

fn build(name: &str, raw: &[u8]) -> Result<Fixture, String> {
    let doc = spec::parse(raw)?;
    let base = spec::base_url(&doc);
    let operations = spec::operations(&doc);
    let mut ops = Vec::new();
    for o in &operations {
        let (op, item) = spec::find(&doc, &o.key)?;
        ops.push(FixtureOp {
            key: o.key.clone(),
            fields: spec::fields(&doc, op),
            request_example: spec::request_example(&doc, op),
            responses: spec::responses(&doc, op),
            params: spec::params(&doc, op, Some(item)),
            samples: spec::samples(&doc, &base, &o.method, &o.path, op),
        });
    }
    let mut edit = None;
    if let Some((key, at, new_field)) = edit_for(name) {
        let mut doc = spec::parse(raw)?;
        let before = {
            let (op, _) = spec::find(&doc, key)?;
            spec::fields(&doc, op)
        };
        let mut edited = before[..at].to_vec();
        edited.push(new_field);
        edited.extend_from_slice(&before[at..]);
        {
            spec::set_fields(&mut doc, key, &edited)?;
        }
        let published = spec::parse(raw)?;
        let published_fields = {
            let (op, _) = spec::find(&published, key)?;
            spec::fields(&published, op)
        };
        let (op, _) = spec::find(&doc, key)?;
        let mut again = spec::fields(&doc, op);
        spec::mark_new(&mut again, Some(&published_fields));
        let (method, path) = spec::split_key(key).ok_or("bad key")?;
        edit = Some(FixtureEdit {
            operation: key.to_string(),
            fields: again,
            request_example: spec::request_example(&doc, op),
            samples: spec::samples(&doc, &base, &method, &path, op),
        });
    }
    Ok(Fixture {
        base_url: base,
        operations,
        ops,
        edit,
    })
}

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/spec")
}

#[test]
fn spec_fixtures_match_go_byte_for_byte() {
    let dir = fixture_dir();
    let mut inputs: Vec<PathBuf> = std::fs::read_dir(dir.join("inputs"))
        .expect("fixtures/spec/inputs")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "yaml"))
        .collect();
    inputs.sort();
    assert!(!inputs.is_empty(), "no spec fixture inputs");
    for input in inputs {
        let name = input.file_name().unwrap().to_string_lossy().to_string();
        let raw = std::fs::read(&input).expect("read input");
        let fixture = build(&name, &raw).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut got = serde_json::to_string_pretty(&fixture).expect("encode");
        got.push('\n');
        let stem = name.trim_end_matches(".yaml");
        let want = std::fs::read_to_string(dir.join("expected").join(format!("{stem}.json")))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        if got != want {
            let at = got
                .bytes()
                .zip(want.bytes())
                .position(|(a, b)| a != b)
                .unwrap_or(got.len().min(want.len()));
            let start = at.saturating_sub(120);
            panic!(
                "{name}: differs from Go at byte {at}\nrust: {}\n go : {}",
                &got[start..(at + 120).min(got.len())],
                &want[start..(at + 120).min(want.len())]
            );
        }
    }
}
