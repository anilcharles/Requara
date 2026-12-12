//! The Rust Swagger 2.0 to OpenAPI 3 conversion must give the same document as
//! kin-openapi's openapi2conv in Go, byte for byte (#831). The fixtures are written by
//! server/api/internal/spec/swagger_convert_export_test.go (-update).

use requara_server::spec::{self, gojson};
use std::path::PathBuf;

#[test]
fn swagger_conversion_matches_go_byte_for_byte() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/spec");
    let mut inputs: Vec<PathBuf> = std::fs::read_dir(dir.join("swagger"))
        .expect("fixtures/spec/swagger")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "yaml"))
        .collect();
    inputs.sort();
    assert!(!inputs.is_empty(), "no swagger conversion inputs");
    for input in inputs {
        let name = input.file_name().unwrap().to_string_lossy().to_string();
        let raw = std::fs::read(&input).expect("read input");
        let doc = spec::parse(&raw).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut got = gojson::marshal(doc.root());
        got.push('\n');
        let stem = name.trim_end_matches(".yaml");
        let want = std::fs::read_to_string(dir.join("converted").join(format!("{stem}.json")))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        if got != want {
            let at = got
                .bytes()
                .zip(want.bytes())
                .position(|(a, b)| a != b)
                .unwrap_or(got.len().min(want.len()));
            let start = at.saturating_sub(160);
            panic!(
                "{name}: differs from Go at byte {at}\nrust: {}\n go : {}",
                &got[start..(at + 160).min(got.len())],
                &want[start..(at + 160).min(want.len())]
            );
        }
    }
}
