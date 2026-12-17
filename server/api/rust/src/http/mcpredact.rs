//! What an MCP caller gets back (internal/api/mcpredact.go): every secret value of the
//! workspace is masked, wherever it appears in the answer, also the ones a send did not use.
//! What is stored, and what other clients get, is not touched here.

use axum::{
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;

use super::errors::{go_json, go_json_string, server_error, write_json};
use super::identify::Principal;
use crate::routes::AppState;
use crate::runner::helpers::MASK;

/// Go's writeJSONFor: write_json, masked when the call comes through MCP. When the secrets
/// can't be read the MCP caller gets an error, never an unmasked answer.
pub async fn write_json_for<T: Serialize>(
    s: &AppState,
    p: &Principal,
    status: StatusCode,
    v: &T,
) -> Response {
    if p.client != "mcp" {
        return write_json(status, v);
    }
    let secrets = match workspace_secrets(s, &p.workspace_id).await {
        Ok(v) => v,
        Err(e) => return server_error(&format!("{e:#}")),
    };
    let raw = match go_json(v) {
        Ok(r) => r,
        Err(e) => return server_error(&e),
    };
    (
        status,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        redact_json(raw, &secrets) + "\n",
    )
        .into_response()
}

/// Go's redactJSON: each secret, as it appears inside a JSON string, becomes the mask. Longer
/// ones go first, so one that contains another is masked whole; ones under 4 bytes are left.
fn redact_json(mut raw: String, secrets: &[String]) -> String {
    let mut list: Vec<String> = secrets
        .iter()
        .filter(|s| s.len() >= 4)
        .map(|s| {
            let quoted = go_json_string(s);
            quoted[1..quoted.len() - 1].to_string()
        })
        .collect();
    list.sort_by_key(|s| std::cmp::Reverse(s.len()));
    for s in &list {
        raw = raw.replace(s.as_str(), MASK);
    }
    raw
}

/// Go's workspaceSecrets: every stored secret value that can be decrypted, in every
/// environment, enabled or not.
async fn workspace_secrets(s: &AppState, ws: &str) -> anyhow::Result<Vec<String>> {
    let sealed: Vec<String> = sqlx::query_scalar(
        "SELECT v.ciphertext FROM env_vars v JOIN environments e ON e.id = v.env_id
         WHERE e.workspace_id=$1::uuid AND v.kind='secret' AND v.ciphertext <> ''",
    )
    .bind(ws)
    .fetch_all(&s.pool)
    .await?;
    if sealed.is_empty() {
        return Ok(vec![]);
    }
    let bao = s
        .bao
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("no OpenBao to decrypt the secrets with"))?;
    let (plain, ok) = bao.decrypt_batch(&format!("ws-{ws}"), &sealed).await?;
    Ok(plain
        .into_iter()
        .zip(ok)
        .filter_map(|(p, ok)| ok.then_some(p))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_masked_as_they_appear_inside_json() {
        let raw = go_json(&serde_json::json!({"a": "x tok-12 y", "b": "q\"<uo>te", "c": "abc"}));
        let secrets = ["tok-", "tok-12", "q\"<uo>te", "abc"].map(String::from);
        assert_eq!(
            redact_json(raw.unwrap(), &secrets),
            format!(r#"{{"a":"x {MASK} y","b":"{MASK}","c":"abc"}}"#)
        );
    }
}
