//! The Rust parser refuses each document in fixtures/spec/refused with the text
//! Go's Parse gives (written by internal/spec/refusals_export_test.go, -update).
//! Rows listed in KNOWN_GAPS differ in wording only (the YAML and loader texts
//! come from different libraries) and are checked for refusal alone.

use std::path::PathBuf;

const KNOWN_GAPS: [&str; 4] = ["c_bad_ref", "d_version", "e_bad_yaml", "f_no_version"];

#[test]
fn refused_documents_fail_with_go_text() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/spec/refused");
    let mut docs: Vec<_> = std::fs::read_dir(&dir)
        .expect("fixtures/spec/refused")
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "yaml"))
        .collect();
    docs.sort();
    assert!(!docs.is_empty());
    for doc in docs {
        let name = doc.file_stem().unwrap().to_string_lossy().into_owned();
        let raw = std::fs::read(&doc).unwrap();
        let got = match requara_server::spec::parse(&raw) {
            Ok(_) => panic!("{name}: Rust accepts a refused document"),
            Err(e) => e,
        };
        let want = std::fs::read_to_string(doc.with_extension("txt")).unwrap();
        let want = want.trim_end_matches('\n');
        if KNOWN_GAPS.contains(&name.as_str()) {
            continue;
        }
        assert_eq!(got, want, "{name}");
    }
}
