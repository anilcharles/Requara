//! Lint and change detection, run by the Go sidecar cmd/spec-tools (#819), which uses
//! vacuum and oasdiff. The sidecar is found by REQUARA_SPEC_TOOLS, or "spec-tools" on
//! PATH. Its stdout is JSON; a non-zero exit is an error with the message on stderr.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

/// The environment variable that names the sidecar binary.
pub const ENV: &str = "REQUARA_SPEC_TOOLS";

/// One change between two documents, as oasdiff reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub kind: String,
    pub text: String,
    pub operation: String,
    pub breaking: bool,
}

fn binary() -> String {
    std::env::var(ENV)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "spec-tools".to_string())
}

/// Runs the sidecar with args and stdin, and returns its stdout as written.
fn run(bin: &str, args: &[&str], stdin: Vec<u8>) -> Result<Vec<u8>, String> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spec-tools: {e}"))?;
    // Write stdin on its own thread so a large document cannot block the output.
    let mut pipe = child.stdin.take().ok_or("spec-tools: no stdin")?;
    let writer = std::thread::spawn(move || pipe.write_all(&stdin));
    let out = child
        .wait_with_output()
        .map_err(|e| format!("spec-tools: {e}"))?;
    let _ = writer.join();
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(out.stdout)
}

/// Lints a raw OpenAPI document (YAML or JSON). The bytes are the sidecar's JSON
/// report, exactly as Go's spec.Lint output encodes.
pub fn lint(doc: &[u8]) -> Result<Vec<u8>, String> {
    lint_with(&binary(), doc)
}

/// lint, with the sidecar at bin.
pub fn lint_with(bin: &str, doc: &[u8]) -> Result<Vec<u8>, String> {
    run(bin, &["lint"], doc.to_vec())
}

/// Compares the published document with the draft. Returns the sidecar's JSON as
/// written. published None gives an empty list, as Go does.
pub fn diff_raw(published: Option<&Value>, draft: &Value) -> Result<Vec<u8>, String> {
    diff_raw_with(&binary(), published, draft)
}

/// diff_raw, with the sidecar at bin.
pub fn diff_raw_with(
    bin: &str,
    published: Option<&Value>,
    draft: &Value,
) -> Result<Vec<u8>, String> {
    let input = json!({"published": published.cloned().unwrap_or(Value::Null), "draft": draft});
    let bytes = serde_json::to_vec(&input).map_err(|e| e.to_string())?;
    let out = run(bin, &["diff"], bytes)?;
    if out.trim_ascii() == b"null" {
        return Ok(b"[]".to_vec());
    }
    Ok(out)
}

/// The changes between the published document and the draft.
pub fn diff(published: Option<&Value>, draft: &Value) -> Result<Vec<Change>, String> {
    let raw = diff_raw(published, draft)?;
    serde_json::from_slice(&raw).map_err(|e| format!("spec-tools diff: {e}"))
}
