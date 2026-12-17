//! A document as it is stored (spec.ToJSON) and downloaded as YAML must be Go's bytes (#783). The
//! fixtures are written by server/api/internal/spec/marshal_export_test.go (-update-marshal).

use requara_server::{
    core::yaml,
    spec::{self, gojson, marshal},
};
use std::path::{Path, PathBuf};

fn same(name: &str, got: &str, want: &Path) {
    let want = std::fs::read_to_string(want).unwrap_or_else(|e| panic!("{name}: {e}"));
    for (i, (g, w)) in got.lines().zip(want.lines()).enumerate() {
        if g != w {
            let at = g.bytes().zip(w.bytes()).position(|(a, b)| a != b);
            let at = at.unwrap_or(g.len().min(w.len())).saturating_sub(80);
            let cut = |s: &str| {
                String::from_utf8_lossy(&s.as_bytes()[at..])
                    .chars()
                    .take(240)
                    .collect::<String>()
            };
            panic!("{name}: line {}\nrust: {}\n  go: {}", i + 1, cut(g), cut(w));
        }
    }
    assert_eq!(got, want, "{name}");
}

#[test]
fn documents_are_stored_and_downloaded_as_go_writes_them() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/spec");
    let mut seen = 0;
    for sub in ["inputs", "swagger", "marshal"] {
        for entry in std::fs::read_dir(dir.join(sub)).expect(sub) {
            let input = entry.expect("entry").path();
            let name = input.file_stem().unwrap().to_string_lossy().to_string();
            let raw = std::fs::read(&input).expect("read input");
            let doc = spec::parse(&raw).unwrap_or_else(|e| panic!("{name}: {e}"));
            let doc = marshal::canonical(doc.root());
            let json = gojson::marshal(&doc) + "\n";
            let want = dir.join("marshalled").join(&name);
            same(&name, &json, &want.with_extension("json"));
            same(
                &name,
                &yaml::marshal_json(&doc),
                &want.with_extension("yaml"),
            );
            assert_eq!(
                marshal::canonical(&doc),
                doc,
                "{name}: loaded and saved again"
            );
            seen += 1;
        }
    }
    assert!(seen >= 8, "only {seen} inputs");
}
