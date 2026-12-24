//! OpenBao (Vault API) access for the settings the server reads at start-up:
//! AppRole login, then KV v2 reads. Credentials are found the same way as in
//! the Go server (internal/config/baocreds.go): the BAO_ROLE_ID and
//! BAO_SECRET_ID values, then their _FILE variables, then the dev files
//! .dev/approle-role-id and .dev/approle-secret-id (two folders up from the
//! working directory, which is server/api), then the main checkout's .dev/
//! for a git worktree (the role id only). Errors name files, never secrets.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    process::Command,
    sync::{Mutex, RwLock},
};

use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};

mod tls;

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

/// A logged-in OpenBao client. Start-up reads its secrets once. Transit calls
/// sign in again once when OpenBao refuses the token (403), as the Go client does.
pub struct Client {
    http: reqwest::Client,
    addr: String,
    role_id: String,
    secret_id: String,
    token: RwLock<String>,
    /// Transit keys known to exist (creating one that exists is a no-op).
    keys: Mutex<HashSet<String>>,
}

#[derive(Deserialize)]
struct LoginResponse {
    auth: Option<LoginAuth>,
}

#[derive(Deserialize)]
struct LoginAuth {
    client_token: String,
}

/// The Go client's environment lookup (openbao api ReadBaoVariable): BAO_<x>
/// when it is set, even to "", else VAULT_<x>. "" counts as unset.
fn bao_var(env: &dyn Fn(&str) -> Option<String>, name: &str) -> Option<String> {
    let v = match env(name) {
        Some(v) => v,
        None => env(&name.replacen("BAO_", "VAULT_", 1))?,
    };
    (!v.is_empty()).then_some(v)
}

/// Go's strconv.ParseBool.
fn parse_bool(v: &str) -> Option<bool> {
    match v {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Some(true),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Some(false),
        _ => None,
    }
}

/// BAO_CLIENT_TIMEOUT as parseutil.ParseDurationSecond reads it, in seconds: a
/// whole number, a whole number of days ("2d"), or Go's duration syntax
/// ("500ms", "1m30s", "1.5s"), with an optional sign. The caller treats zero
/// and below as no timeout, as Go's http.Client does.
fn parse_timeout(v: &str) -> Option<f64> {
    let v = v.trim();
    if v.is_empty() {
        return None;
    }
    let (sign, body) = match v.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, v.strip_prefix('+').unwrap_or(v)),
    };
    let is_whole = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if is_whole(body) {
        return Some(sign * body.parse::<f64>().ok()?);
    }
    if let Some(days) = body.strip_suffix('d') {
        if !is_whole(days) {
            return None;
        }
        return Some(sign * days.parse::<f64>().ok()? * 86400.0);
    }
    let mut rest = body;
    let mut total = 0f64;
    while !rest.is_empty() {
        let num_len = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        if num_len == 0 {
            return None;
        }
        let num: f64 = rest[..num_len].parse().ok()?;
        rest = &rest[num_len..];
        let unit_len = rest
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(rest.len());
        let secs = match &rest[..unit_len] {
            "ns" => 1e-9,
            "us" | "\u{b5}s" | "\u{3bc}s" => 1e-6,
            "ms" => 1e-3,
            "s" => 1.0,
            "m" => 60.0,
            "h" => 3600.0,
            _ => return None,
        };
        total += num * secs;
        rest = &rest[unit_len..];
    }
    Some(sign * total)
}

/// Settings the Go client (openbao api DefaultConfig) reads that change where it connects
/// (service lookup, an agent or proxy in between), and that the Rust server does not implement:
/// refused at start-up rather than ignored.
const UNSUPPORTED: &[&str] = &[
    "BAO_SRV_LOOKUP",
    "BAO_AGENT_ADDR",
    "BAO_PROXY_ADDR",
    "BAO_HTTP_PROXY",
];

/// The settings that make the client build its own TLS configuration (tls_config).
const TLS_SETTINGS: &[&str] = &[
    "BAO_CACERT",
    "BAO_CACERT_BYTES",
    "BAO_CAPATH",
    "BAO_CLIENT_CERT",
    "BAO_CLIENT_CERT_BYTES",
    "BAO_CLIENT_KEY",
    "BAO_CLIENT_KEY_BYTES",
    "BAO_TLS_SERVER_NAME",
];

/// The HTTP client for OpenBao, set up as the Go client sets itself up from the
/// environment: a 60 s timeout (BAO_CLIENT_TIMEOUT), the TLS settings (tls_config),
/// BAO_SKIP_VERIFY, and BAO_NAMESPACE. The VAULT_ names are read too, as in Go.
#[cfg(test)]
fn http_client(env: &dyn Fn(&str) -> Option<String>) -> Result<reqwest::Client> {
    builder(env)?.build().context("openbao http client")
}

/// The client for OpenBao at addr, and the address to send to. With BAO_TLS_SERVER_NAME and an
/// https address, the address's host is replaced by that name, which is pinned to the
/// address's own IPs: the name is then both the TLS server name sent (SNI) and the name the
/// certificate is checked against, as Go's tls.Config.ServerName makes it.
async fn client_for(
    env: &dyn Fn(&str) -> Option<String>,
    addr: &str,
) -> Result<(reqwest::Client, String)> {
    let mut b = builder(env)?;
    let addr = addr.trim_end_matches('/').to_string();
    let Some(name) = bao_var(env, "BAO_TLS_SERVER_NAME") else {
        return Ok((b.build().context("openbao http client")?, addr));
    };
    let mut url = url::Url::parse(&addr).with_context(|| format!("BAO_ADDR {addr:?}"))?;
    if url.scheme() != "https" {
        // Go sets ServerName on the TLS configuration only: no effect over http.
        return Ok((b.build().context("openbao http client")?, addr));
    }
    let host = url
        .host_str()
        .ok_or_else(|| anyhow!("BAO_ADDR {addr:?} has no host"))?
        .trim_matches(|c| c == '[' || c == ']')
        .to_string();
    let port = url.port_or_known_default().unwrap_or(443);
    let ips: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .with_context(|| format!("BAO_ADDR {addr:?}: look up {host}"))?
        .collect();
    url.set_host(Some(&name))
        .map_err(|_| anyhow!("BAO_TLS_SERVER_NAME {name:?} is not a host name"))?;
    b = b.resolve_to_addrs(&name, &ips);
    let addr = url.as_str().trim_end_matches('/').to_string();
    Ok((b.build().context("openbao http client")?, addr))
}

/// The builder for http_client and client_for.
fn builder(env: &dyn Fn(&str) -> Option<String>) -> Result<reqwest::ClientBuilder> {
    if let Some(name) = UNSUPPORTED.iter().find(|n| bao_var(env, n).is_some()) {
        bail!(
            "{name} is not supported by the Rust server; unset it and set BAO_ADDR to the OpenBao address"
        );
    }
    // Go's http.Client: a timeout of zero or less means none. The default is 60 s.
    let timeout = match bao_var(env, "BAO_CLIENT_TIMEOUT") {
        Some(v) => parse_timeout(&v).context("could not parse \"BAO_CLIENT_TIMEOUT\"")?,
        None => 60.0,
    };
    let mut b = reqwest::Client::builder();
    if timeout > 0.0 {
        b = b.timeout(
            std::time::Duration::try_from_secs_f64(timeout)
                .context("could not parse \"BAO_CLIENT_TIMEOUT\"")?,
        );
    }
    let skip_verify = bao_var(env, "BAO_SKIP_VERIFY")
        .map(|v| parse_bool(&v).context("could not parse BAO_SKIP_VERIFY"))
        .transpose()?
        == Some(true);
    if TLS_SETTINGS.iter().any(|n| bao_var(env, n).is_some()) {
        b = b.use_preconfigured_tls(tls::config(env, skip_verify)?);
    } else if skip_verify {
        b = b.danger_accept_invalid_certs(true);
    }
    if let Some(ns) = bao_var(env, "BAO_NAMESPACE") {
        let mut h = reqwest::header::HeaderMap::new();
        h.insert(
            "X-Vault-Namespace",
            ns.parse()
                .context("BAO_NAMESPACE: not a valid header value")?,
        );
        b = b.default_headers(h);
    }
    Ok(b)
}

impl Client {
    /// Signs in with AppRole (auth/approle/login).
    pub async fn login(addr: &str, role_id: &str, secret_id: &str) -> Result<Client> {
        let (http, addr) = client_for(&|n| std::env::var(n).ok(), addr).await?;
        let client = Client {
            http,
            addr,
            role_id: role_id.to_string(),
            secret_id: secret_id.to_string(),
            token: RwLock::new(String::new()),
            keys: Mutex::new(HashSet::new()),
        };
        client.sign_in().await?;
        Ok(client)
    }

    /// AppRole login; the new token replaces the old one.
    async fn sign_in(&self) -> Result<()> {
        let resp = self
            .http
            .post(format!("{}/v1/auth/approle/login", self.addr))
            .json(&json!({ "role_id": self.role_id, "secret_id": self.secret_id }))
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
        *self.token.write().unwrap_or_else(|e| e.into_inner()) = token;
        Ok(())
    }

    fn current_token(&self) -> String {
        self.token.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// One write.
    async fn write(&self, path: &str, body: &Value) -> Result<Value> {
        let (status, text) = self
            .request(reqwest::Method::POST, path, Some(body))
            .await?;
        if !status.is_success() {
            // The body can hold the plaintext of items that did decrypt, so only
            // the parsed errors are reported, never the raw text.
            let errors = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.get("errors").cloned())
                .unwrap_or(Value::Null);
            bail!("HTTP {status}: {errors}");
        }
        // A 2xx answer with no body (204) is Null, as Go reads it.
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).context("openbao response")
    }

    /// One call. A 403 signs in again and sends the call once more, as the Go
    /// client does: a token can stop working before the renewal replaces it.
    async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(reqwest::StatusCode, String)> {
        let (status, text) = self.send(method.clone(), path, body).await?;
        if status != reqwest::StatusCode::FORBIDDEN {
            return Ok((status, text));
        }
        match self.sign_in().await {
            Ok(()) => {
                tracing::info!(path, "openbao token was refused; signed in again");
                self.send(method, path, body).await
            }
            Err(e) => {
                tracing::warn!(path, error = %format!("{e:#}"), "openbao sign-in again failed");
                Ok((status, text))
            }
        }
    }

    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(reqwest::StatusCode, String)> {
        let mut req = self
            .http
            .request(method, format!("{}/v1/{path}", self.addr))
            .header("X-Vault-Token", self.current_token());
        if let Some(b) = body {
            req = req.json(b);
        }
        let resp = req
            .send()
            .await
            .with_context(|| format!("openbao {path}"))?;
        let status = resp.status();
        Ok((status, resp.text().await.unwrap_or_default()))
    }

    /// Stores one value the server itself was given, at secret/<path> (KV v2). Only the newest
    /// version is kept, so a value that is replaced is gone.
    pub async fn put_value(&self, path: &str, value: &str) -> Result<()> {
        self.write(
            &format!("secret/metadata/{path}"),
            &json!({ "max_versions": 1 }),
        )
        .await
        .with_context(|| format!("write secret/{path}"))?;
        self.write(
            &format!("secret/data/{path}"),
            &json!({ "data": { "value": value } }),
        )
        .await
        .with_context(|| format!("write secret/{path}"))?;
        Ok(())
    }

    /// What [put_value](Self::put_value) stored; None when there is nothing.
    pub async fn value(&self, path: &str) -> Result<Option<String>> {
        let (status, text) = self
            .request(reqwest::Method::GET, &format!("secret/data/{path}"), None)
            .await?;
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            bail!("read secret/{path}: HTTP {status}");
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| anyhow!("read secret/{path}: the answer isn't JSON"))?;
        Ok(v["data"]["data"]["value"].as_str().map(str::to_string))
    }

    /// Removes it, with every version.
    pub async fn delete_value(&self, path: &str) -> Result<()> {
        let (status, _) = self
            .request(
                reqwest::Method::DELETE,
                &format!("secret/metadata/{path}"),
                None,
            )
            .await?;
        if !status.is_success() && status != reqwest::StatusCode::NOT_FOUND {
            bail!("delete secret/{path}: HTTP {status}");
        }
        Ok(())
    }

    /// Reads a KV v2 secret at mount "secret" (secret/data/<path>). Values are
    /// returned as text, as the Go server does with fmt.Sprint.
    pub async fn kv(&self, path: &str) -> Result<HashMap<String, String>> {
        self.kv_if_present(path)
            .await?
            .with_context(|| format!("read secret/{path}: HTTP 404 Not Found"))
    }

    /// The same for a secret that may not exist: None only when OpenBao says there is no
    /// such secret (404). Any other failure is an error.
    pub async fn kv_if_present(&self, path: &str) -> Result<Option<HashMap<String, String>>> {
        let resp = self
            .http
            .get(format!("{}/v1/secret/data/{path}", self.addr))
            .header("X-Vault-Token", self.current_token())
            .send()
            .await
            .with_context(|| format!("read secret/{path}"))?;
        let status = resp.status();
        let missing = status == reqwest::StatusCode::NOT_FOUND;
        if !status.is_success() && !missing {
            bail!("read secret/{path}: HTTP {status}");
        }
        let unread = || format!("read secret/{path}: HTTP {status}: response");
        let text = resp.text().await.with_context(unread)?;
        if missing && text.trim().is_empty() {
            return Ok(None);
        }
        let body: Value = serde_json::from_str(&text).with_context(unread)?;
        let warned = body["warnings"].as_array().is_some_and(|w| !w.is_empty());
        let outer = body["data"].as_object().filter(|d| !d.is_empty());
        if missing && outer.is_none() && !warned {
            return Ok(None);
        }
        // A deleted version has metadata and no data (a 404 too): a secret without values. An
        // answer with neither is not a secret at all, e.g. from a proxy in between.
        let values = match outer.and_then(|d| d.get("data")) {
            Some(Value::Object(values)) => values.clone(),
            Some(Value::Null) => Default::default(),
            _ => bail!("read secret/{path}: HTTP {status}: the answer holds no secret"),
        };
        Ok(Some(
            values
                .into_iter()
                .map(|(k, v)| {
                    let text = match v {
                        Value::String(s) => s,
                        other => other.to_string(),
                    };
                    (k, text)
                })
                .collect(),
        ))
    }

    /// Creates the Transit key (AES-256-GCM) if this client has not yet.
    async fn ensure_key(&self, key: &str) -> Result<()> {
        if self
            .keys
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(key)
        {
            return Ok(());
        }
        self.write(
            &format!("transit/keys/{key}"),
            &json!({ "type": "aes256-gcm96" }),
        )
        .await
        .with_context(|| format!("ensure transit key {key}"))?;
        self.keys
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.to_string());
        Ok(())
    }

    /// Transit ciphertext ("vault:v1:...") for plaintext under key.
    pub async fn encrypt(&self, key: &str, plaintext: &str) -> Result<String> {
        self.ensure_key(key).await?;
        let out = self
            .write(
                &format!("transit/encrypt/{key}"),
                &json!({ "plaintext": STANDARD.encode(plaintext) }),
            )
            .await
            .context("transit encrypt")?;
        Ok(match &out["data"]["ciphertext"] {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
    }

    /// Decrypts many values under one key in a single call. ok[i] is false when
    /// value i can't be decrypted, e.g. after a dev-mode OpenBao restart lost the
    /// key; the error is only for failures that affect the whole call.
    pub async fn decrypt_batch(
        &self,
        key: &str,
        ciphertexts: &[String],
    ) -> Result<(Vec<String>, Vec<bool>)> {
        let n = ciphertexts.len();
        let mut out = vec![String::new(); n];
        let mut ok = vec![false; n];
        if n == 0 {
            return Ok((out, ok));
        }
        let items: Vec<Value> = ciphertexts
            .iter()
            .map(|c| json!({ "ciphertext": c }))
            .collect();
        let res = match self
            .write(
                &format!("transit/decrypt/{key}"),
                // A bad item makes OpenBao answer 200 with ok=false for it, not 400 for the batch.
                &json!({ "batch_input": items, "partial_failure_response_code": 200 }),
            )
            .await
        {
            Ok(v) => v,
            Err(e) => {
                if format!("{e:#}").contains("encryption key not found") {
                    tracing::warn!(
                        key,
                        "transit key missing; secrets under it can't be decrypted"
                    );
                    return Ok((out, ok));
                }
                return Err(e.context("transit decrypt"));
            }
        };
        let results = res["data"]["batch_results"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for (i, r) in results.iter().enumerate().take(n) {
            let failed = match r.get("error") {
                None | Some(Value::Null) => false,
                Some(Value::String(e)) => !e.is_empty(),
                Some(_) => true,
            };
            if failed {
                tracing::warn!(key, item = i, "transit decrypt item failed");
                continue;
            }
            let plain = r.get("plaintext").and_then(Value::as_str).unwrap_or("");
            let raw = STANDARD.decode(plain.trim()).unwrap_or_default();
            out[i] = String::from_utf8_lossy(&raw).into_owned();
            ok[i] = true;
        }
        Ok((out, ok))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |n| map.get(n).cloned()
    }

    #[test]
    fn bao_names_win_over_vault_names_as_in_go() {
        let e = env(&[("VAULT_NAMESPACE", "v"), ("BAO_SKIP_VERIFY", "")]);
        assert_eq!(bao_var(&e, "BAO_NAMESPACE").as_deref(), Some("v"));
        let e = env(&[("VAULT_NAMESPACE", "v"), ("BAO_NAMESPACE", "b")]);
        assert_eq!(bao_var(&e, "BAO_NAMESPACE").as_deref(), Some("b"));
        // An empty BAO_ value hides the VAULT_ one and counts as unset.
        let e = env(&[("VAULT_NAMESPACE", "v"), ("BAO_NAMESPACE", "")]);
        assert_eq!(bao_var(&e, "BAO_NAMESPACE"), None);
    }

    #[test]
    fn values_parse_as_in_go() {
        let secs = |v: &str| parse_timeout(v).map(|s| (s * 1e6).round() / 1e6);
        assert_eq!(secs("30"), Some(30.0));
        assert_eq!(secs("0"), Some(0.0));
        assert_eq!(secs("2m"), Some(120.0));
        assert_eq!(secs("500ms"), Some(0.5));
        assert_eq!(secs("1m30s"), Some(90.0));
        assert_eq!(secs("1.5s"), Some(1.5));
        assert_eq!(secs("2d"), Some(172800.0));
        assert_eq!(secs("-1s"), Some(-1.0));
        assert_eq!(secs("+5"), Some(5.0));
        // Go refuses a day count that is not a whole number on its own, and days mixed with other units.
        assert_eq!(secs("1d2h"), None);
        assert_eq!(secs("1.5d"), None);
        assert_eq!(secs("1.5"), None);
        assert_eq!(secs("1x"), None);
        assert_eq!(secs("soon"), None);
        assert_eq!(secs(""), None);
        assert_eq!(parse_bool("True"), Some(true));
        assert_eq!(parse_bool("0"), Some(false));
        assert_eq!(parse_bool("yes"), None);
    }

    #[test]
    fn the_client_is_built_from_the_environment() {
        assert!(http_client(&env(&[])).is_ok());
        // Zero means no timeout, as in Go: not a timeout of zero, which would fail every request.
        assert!(http_client(&env(&[("BAO_CLIENT_TIMEOUT", "0")])).is_ok());
        assert!(
            http_client(&env(&[
                ("BAO_SKIP_VERIFY", "true"),
                ("BAO_NAMESPACE", "team"),
                ("BAO_CLIENT_TIMEOUT", "5"),
            ]))
            .is_ok()
        );
        for bad in [
            ("BAO_SKIP_VERIFY", "maybe"),
            ("BAO_CLIENT_TIMEOUT", "soon"),
            ("BAO_CACERT", "/nonexistent/ca.pem"),
            ("BAO_CACERT_BYTES", "not a certificate"),
            ("BAO_CLIENT_CERT", "/x.pem"),
            ("VAULT_AGENT_ADDR", "http://127.0.0.1:8100"),
        ] {
            let err = http_client(&env(&[bad])).unwrap_err();
            assert!(
                format!("{err:#}").contains(&bad.0.replace("VAULT_", "BAO_")),
                "{bad:?}: {err:#}"
            );
        }
    }
}

#[cfg(test)]
mod transit_tests {
    use super::*;
    use axum::{
        Json, Router,
        extract::{Path, State},
        http::{HeaderMap, StatusCode},
        routing::post,
    };
    use std::sync::Arc;

    #[derive(Default)]
    struct Fake {
        logins: usize,
        valid_token: String,
        /// The next Transit write is refused with 403 once.
        refuse_next_write: bool,
        /// Every encrypt is refused with 403.
        forbid_encrypt: bool,
        /// What a decrypt answers.
        decrypt_reply: Option<(StatusCode, Value)>,
        writes: usize,
    }
    type Shared = Arc<Mutex<Fake>>;

    async fn login(State(st): State<Shared>) -> Json<Value> {
        let mut f = st.lock().unwrap();
        f.logins += 1;
        f.valid_token = format!("tok-{}", f.logins);
        Json(json!({ "auth": { "client_token": f.valid_token } }))
    }

    async fn transit(
        State(st): State<Shared>,
        Path((op, _key)): Path<(String, String)>,
        headers: HeaderMap,
        Json(_body): Json<Value>,
    ) -> (StatusCode, Json<Value>) {
        let (refuse, forbid_encrypt, reply, valid) = {
            let mut f = st.lock().unwrap();
            f.writes += 1;
            (
                std::mem::take(&mut f.refuse_next_write),
                f.forbid_encrypt,
                f.decrypt_reply.clone(),
                f.valid_token.clone(),
            )
        };
        let token = headers
            .get("X-Vault-Token")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if refuse || token != valid || (op == "encrypt" && forbid_encrypt) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "errors": ["permission denied"] })),
            );
        }
        match op.as_str() {
            "encrypt" => (
                StatusCode::OK,
                Json(json!({ "data": { "ciphertext": "vault:v1:ZmFrZQ==" } })),
            ),
            "decrypt" => {
                let (status, body) =
                    reply.unwrap_or((StatusCode::OK, json!({ "data": { "batch_results": [] } })));
                (status, Json(body))
            }
            _ => (StatusCode::OK, Json(json!({}))),
        }
    }

    async fn serve(state: Shared) -> String {
        let app = Router::new()
            .route("/v1/auth/approle/login", post(login))
            .route("/v1/transit/{op}/{key}", post(transit))
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    async fn client(state: Shared) -> Client {
        let addr = serve(state).await;
        Client::login(&addr, "role", "secret").await.unwrap()
    }

    #[tokio::test]
    async fn encrypt_signs_in_again_when_a_write_is_refused() {
        let state: Shared = Arc::new(Mutex::new(Fake {
            refuse_next_write: true,
            ..Default::default()
        }));
        let c = client(state.clone()).await;
        let ct = c.encrypt("ws-1", "secret text").await.unwrap();
        assert_eq!(ct, "vault:v1:ZmFrZQ==");
        // One login at start-up and one after the refusal; the key is created once.
        assert_eq!(state.lock().unwrap().logins, 2);
    }

    #[tokio::test]
    async fn encrypt_error_names_the_step_when_still_refused() {
        let state: Shared = Arc::new(Mutex::new(Fake {
            forbid_encrypt: true,
            ..Default::default()
        }));
        let c = client(state).await;
        let err = c.encrypt("ws-2", "x").await.unwrap_err();
        assert!(
            format!("{err:#}").starts_with("transit encrypt:"),
            "{err:#}"
        );
    }

    #[tokio::test]
    async fn decrypt_batch_marks_failed_items() {
        let reply = json!({ "data": { "batch_results": [
            { "plaintext": STANDARD.encode("hello") },
            { "error": "bad ciphertext" },
            { "plaintext": "" },
        ] } });
        let state: Shared = Arc::new(Mutex::new(Fake {
            decrypt_reply: Some((StatusCode::OK, reply)),
            ..Default::default()
        }));
        let c = client(state).await;
        let input = vec![
            "vault:v1:a".to_string(),
            "vault:v1:b".into(),
            "vault:v1:c".into(),
        ];
        let (out, ok) = c.decrypt_batch("ws-3", &input).await.unwrap();
        assert_eq!(out, vec!["hello", "", ""]);
        assert_eq!(ok, vec![true, false, true]);
    }

    #[tokio::test]
    async fn decrypt_with_a_missing_key_gives_all_false_not_an_error() {
        let state: Shared = Arc::new(Mutex::new(Fake {
            decrypt_reply: Some((
                StatusCode::BAD_REQUEST,
                json!({ "errors": ["encryption key not found"] }),
            )),
            ..Default::default()
        }));
        let c = client(state).await;
        let input = vec!["vault:v1:a".to_string(), "vault:v1:b".into()];
        let (out, ok) = c.decrypt_batch("ws-4", &input).await.unwrap();
        assert_eq!(out, vec!["", ""]);
        assert_eq!(ok, vec![false, false]);
    }

    #[tokio::test]
    async fn an_empty_batch_makes_no_call() {
        let state: Shared = Arc::new(Mutex::new(Fake::default()));
        let c = client(state.clone()).await;
        let (out, ok) = c.decrypt_batch("ws-5", &[]).await.unwrap();
        assert!(out.is_empty() && ok.is_empty());
        assert_eq!(state.lock().unwrap().writes, 0);
    }
}
