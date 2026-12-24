//! The Rust caller of the Go sidecar (server/spec-tools, #819) must give the same JSON as
//! the sidecar's own golden files, byte for byte.

use requara_server::spec::sidecar;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

fn spec_tools_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../spec-tools")
}

fn testdata() -> PathBuf {
    spec_tools_dir().join("testdata")
}

/// Builds the sidecar from its source into a temporary directory.
fn build_sidecar(dir: &Path) -> PathBuf {
    let bin = dir.join("spec-tools");
    let status = Command::new("go")
        .args(["build", "-o"])
        .arg(&bin)
        .arg(".")
        .current_dir(spec_tools_dir())
        .status()
        .expect("go build");
    assert!(status.success(), "building spec-tools failed");
    bin
}

#[tokio::test]
async fn lint_matches_the_sidecar_golden_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bin = build_sidecar(dir.path());
    let doc = std::fs::read(testdata().join("payments.yaml")).expect("payments.yaml");
    let got = sidecar::lint_with(bin.to_str().unwrap(), &doc)
        .await
        .expect("lint");
    let want = std::fs::read(testdata().join("lint.golden.json")).expect("lint.golden.json");
    assert_eq!(
        String::from_utf8_lossy(&got),
        String::from_utf8_lossy(&want)
    );
}

#[tokio::test]
async fn diff_matches_the_sidecar_golden_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bin = build_sidecar(dir.path());
    let published: Value = serde_json::from_slice(
        &std::fs::read(testdata().join("diff-published.json")).expect("published"),
    )
    .expect("json");
    let draft: Value =
        serde_json::from_slice(&std::fs::read(testdata().join("diff-draft.json")).expect("draft"))
            .expect("json");
    let got = sidecar::diff_raw_with(bin.to_str().unwrap(), Some(&published), &draft)
        .await
        .expect("diff");
    let want = std::fs::read(testdata().join("diff.golden.json")).expect("diff.golden.json");
    assert_eq!(
        String::from_utf8_lossy(&got),
        String::from_utf8_lossy(&want)
    );
}

#[tokio::test]
async fn diff_without_a_published_version_is_empty() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bin = build_sidecar(dir.path());
    let draft: Value =
        serde_json::from_slice(&std::fs::read(testdata().join("diff-draft.json")).expect("draft"))
            .expect("json");
    let got = sidecar::diff_raw_with(bin.to_str().unwrap(), None, &draft)
        .await
        .expect("diff");
    assert_eq!(got, b"[]");
}
