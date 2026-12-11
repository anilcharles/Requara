//! OpenBao (Vault API) access for the settings the server reads at start-up:
//! AppRole login, then KV v2 reads. Credentials are found the same way as in
//! the Go server (internal/config/baocreds.go): the BAO_ROLE_ID and
//! BAO_SECRET_ID values, then their _FILE variables, then the dev files
//! .dev/approle-role-id and .dev/approle-secret-id (two folders up from the
//! working directory, which is server/api), then the main checkout's .dev/
//! for a git worktree (the role id only). Errors name files, never secrets.

use std::{collections::HashMap, path::PathBuf, process::Command};

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;

const DEV_ROLE_ID_FILE: &str = "approle-role-id";
const DEV_SECRET_ID_FILE: &str = "approle-secret-id";

const CREDS_HINT: &str = "set BAO_ROLE_ID_FILE and BAO_SECRET_ID_FILE to the two credential files \
(dev: .dev/approle-role-id and .dev/approle-secret-id in the checkout where ./dev/scripts/dev-up.sh was run), \
or BAO_ROLE_ID and BAO_SECRET_ID to their values; a git worktree gets its own secret id by running \
./dev/scripts/bao-bootstrap.sh in its own checkout";

pub fn credentials() -> Result<(String, String)> {
    let role = credential(
        "role id",
        "BAO_ROLE_ID",
        "BAO_ROLE_ID_FILE",
        DEV_ROLE_ID_FILE,
        true,
    )?;
    let secret = credential(
        "secret id",
        "BAO_SECRET_ID",
        "BAO_SECRET_ID_FILE",
        DEV_SECRET_ID_FILE,
        false,
    )?;
    Ok((role, secret))
}

fn credential(
    what: &str,
    value_var: &str,
    file_var: &str,
    name: &str,
    may_use_main_checkout: bool,
) -> Result<String> {
    if let Some(v) = non_empty(value_var) {
        return Ok(v);
    }
    if let Some(path) = non_empty(file_var) {
        return read_trimmed(&path)
            .with_context(|| format!("openbao {what}: {file_var}: {CREDS_HINT}"));
    }
    let local = PathBuf::from("../../.dev").join(name);
    if let Ok(v) = read_trimmed(&local.to_string_lossy()) {
        return Ok(v);
    }
    let mut tried = vec![local.display().to_string()];
    if may_use_main_checkout && let Some(root) = main_checkout() {
        let shared = root.join(".dev").join(name);
        if let Ok(v) = read_trimmed(&shared.to_string_lossy()) {
            return Ok(v);
        }
        tried.push(shared.display().to_string());
    }
    bail!(
        "openbao {what}: not found (looked for {}); {CREDS_HINT}",
        tried.join(" and ")
    )
}

/// The main checkout of the repository the working directory is in, from git's
/// shared git dir (the same as the Go server's gitMainCheckout).
fn main_checkout() -> Option<PathBuf> {
    let out = Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let common = PathBuf::from(String::from_utf8(out.stdout).ok()?.trim());
    if !common.is_absolute() || common.file_name()? != ".git" {
        return None;
    }
    common.parent().map(PathBuf::from)
}

fn non_empty(var: &str) -> Option<String> {
    std::env::var(var).ok().filter(|v| !v.is_empty())
}

fn read_trimmed(path: &str) -> Result<String> {
    Ok(std::fs::read_to_string(path)?.trim().to_string())
}

/// A logged-in OpenBao client. Start-up reads its secrets once, so the token is
/// not renewed here.
pub struct Client {
    http: reqwest::Client,
    addr: String,
    token: String,
}

#[derive(Deserialize)]
struct LoginResponse {
    auth: Option<LoginAuth>,
}

#[derive(Deserialize)]
struct LoginAuth {
    client_token: String,
}

#[derive(Deserialize)]
struct KvResponse {
    data: KvOuter,
}

#[derive(Deserialize)]
struct KvOuter {
    data: HashMap<String, serde_json::Value>,
}

impl Client {
    /// Signs in with AppRole (auth/approle/login).
    pub async fn login(addr: &str, role_id: &str, secret_id: &str) -> Result<Client> {
        let http = reqwest::Client::new();
        let addr = addr.trim_end_matches('/').to_string();
        let resp = http
            .post(format!("{addr}/v1/auth/approle/login"))
            .json(&serde_json::json!({ "role_id": role_id, "secret_id": secret_id }))
            .send()
            .await
            .context("openbao approle login")?;
        if !resp.status().is_success() {
            bail!("openbao approle login: HTTP {}", resp.status());
        }
        let body: LoginResponse = resp
            .json()
            .await
            .context("openbao approle login: response")?;
        let token = body
            .auth
            .ok_or_else(|| anyhow!("openbao approle login: no auth in response"))?
            .client_token;
        Ok(Client { http, addr, token })
    }

    /// Reads a KV v2 secret at mount "secret" (secret/data/<path>). Values are
    /// returned as text, as the Go server does with fmt.Sprint.
    pub async fn kv(&self, path: &str) -> Result<HashMap<String, String>> {
        let resp = self
            .http
            .get(format!("{}/v1/secret/data/{path}", self.addr))
            .header("X-Vault-Token", &self.token)
            .send()
            .await
            .with_context(|| format!("read secret/{path}"))?;
        if !resp.status().is_success() {
            bail!("read secret/{path}: HTTP {}", resp.status());
        }
        let body: KvResponse = resp
            .json()
            .await
            .with_context(|| format!("read secret/{path}: response"))?;
        Ok(body
            .data
            .data
            .into_iter()
            .map(|(k, v)| {
                let text = match v {
                    serde_json::Value::String(s) => s,
                    other => other.to_string(),
                };
                (k, text)
            })
            .collect())
    }
}
