//! Lint and change detection, run by the Go sidecar cmd/spec-tools (#819), which uses
//! vacuum and oasdiff. The sidecar is found by REQUARA_SPEC_TOOLS, or "spec-tools" on
//! PATH. Its stdout is JSON; a non-zero exit is an error with the message on stderr.
//! Each run is bounded by TIMEOUT, and the child is killed if it passes that.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// The environment variable that names the sidecar binary.
pub const ENV: &str = "REQUARA_SPEC_TOOLS";

/// The longest a sidecar run may take before it is killed.
pub const TIMEOUT: Duration = Duration::from_secs(30);

/// One change between two documents, as oasdiff reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub kind: String,
    pub text: String,
    pub operation: String,
    pub breaking: bool,
}

pub(crate) fn binary() -> String {
    std::env::var(ENV)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "spec-tools".to_string())
}

/// Runs the sidecar with args and stdin, without blocking the async runtime, and
/// returns its stdout as written.
pub(crate) async fn run(bin: &str, args: &[&str], stdin: Vec<u8>) -> Result<Vec<u8>, String> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("spec-tools: {e}"))?;
    // Write stdin on its own task so a large document cannot stall the output.
    let mut pipe = child.stdin.take().ok_or("spec-tools: no stdin")?;
    let writer = tokio::spawn(async move { pipe.write_all(&stdin).await });
    // On timeout the future drops the child, and kill_on_drop ends it.
    let out = match tokio::time::timeout(TIMEOUT, child.wait_with_output()).await {
        Ok(out) => out.map_err(|e| format!("spec-tools: {e}"))?,
        Err(_) => {
            return Err(format!(
                "spec-tools: timed out after {}s",
                TIMEOUT.as_secs()
            ));
        }
    };
    let _ = writer.await;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(out.stdout)
}

/// Lints a raw OpenAPI document (YAML or JSON). The bytes are the sidecar's JSON
/// report, as Go's spec.Lint output encodes.
pub async fn lint(doc: &[u8]) -> Result<Vec<u8>, String> {
    lint_with(&binary(), doc).await
}

/// lint, with the sidecar at bin.
pub async fn lint_with(bin: &str, doc: &[u8]) -> Result<Vec<u8>, String> {
    run(bin, &["lint"], doc.to_vec()).await
}

/// Compares the published document with the draft and returns the changes as JSON.
/// With no published version the result is an empty list: the sidecar prints null
/// there, and the server's Changes (core.Changes) returns [] to the client.
pub async fn diff_raw(published: Option<&Value>, draft: &Value) -> Result<Vec<u8>, String> {
    diff_raw_with(&binary(), published, draft).await
}

/// diff_raw, with the sidecar at bin.
pub async fn diff_raw_with(
    bin: &str,
    published: Option<&Value>,
    draft: &Value,
) -> Result<Vec<u8>, String> {
    let input = json!({"published": published.cloned().unwrap_or(Value::Null), "draft": draft});
    let bytes = serde_json::to_vec(&input).map_err(|e| e.to_string())?;
    let out = run(bin, &["diff"], bytes).await?;
    if out.trim_ascii() == b"null" {
        return Ok(b"[]".to_vec());
    }
    Ok(out)
}

/// The changes between the published document and the draft.
pub async fn diff(published: Option<&Value>, draft: &Value) -> Result<Vec<Change>, String> {
    let raw = diff_raw(published, draft).await?;
    serde_json::from_slice(&raw).map_err(|e| format!("spec-tools diff: {e}"))
}
