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

/// Settings the Go client (openbao api DefaultConfig) reads that change how it
/// connects, and that the Rust server does not implement yet: refused at start-up
/// rather than ignored.
const UNSUPPORTED: &[&str] = &[
    "BAO_CAPATH",
    "BAO_CLIENT_CERT",
    "BAO_CLIENT_CERT_BYTES",
    "BAO_CLIENT_KEY",
    "BAO_CLIENT_KEY_BYTES",
    "BAO_TLS_SERVER_NAME",
    "BAO_SRV_LOOKUP",
    "BAO_AGENT_ADDR",
    "BAO_PROXY_ADDR",
    "BAO_HTTP_PROXY",
];

/// The HTTP client for OpenBao, set up as the Go client sets itself up from the
/// environment: a 60 s timeout (BAO_CLIENT_TIMEOUT), the system's trusted
/// certificates or only those of BAO_CACERT / BAO_CACERT_BYTES, BAO_SKIP_VERIFY,
/// and BAO_NAMESPACE. The VAULT_ names are read too, as in Go.
fn http_client(env: &dyn Fn(&str) -> Option<String>) -> Result<reqwest::Client> {
    if let Some(name) = UNSUPPORTED.iter().find(|n| bao_var(env, n).is_some()) {
        bail!("{name} is not supported by the Rust server yet; unset it or use the Go server");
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
    let pem = match (bao_var(env, "BAO_CACERT"), bao_var(env, "BAO_CACERT_BYTES")) {
        (Some(path), _) => Some((
            "BAO_CACERT",
            std::fs::read(&path).with_context(|| format!("BAO_CACERT {path}"))?,
        )),
        (None, Some(bytes)) => Some(("BAO_CACERT_BYTES", bytes.into_bytes())),
        (None, None) => None,
    };
    if let Some((name, pem)) = pem {
        // As in Go, a CA file replaces the system's certificates.
        let certs = reqwest::Certificate::from_pem_bundle(&pem)
            .with_context(|| format!("{name}: not PEM"))?;
        if certs.is_empty() {
            bail!("{name}: no certificates found");
        }
        b = b.tls_built_in_root_certs(false);
        for c in certs {
            b = b.add_root_certificate(c);
        }
    }
    let skip_verify = bao_var(env, "BAO_SKIP_VERIFY")
        .map(|v| parse_bool(&v).context("could not parse BAO_SKIP_VERIFY"))
        .transpose()?;
    if skip_verify == Some(true) {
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
    b.build().context("openbao http client")
}

impl Client {
    /// Signs in with AppRole (auth/approle/login).
    pub async fn login(addr: &str, role_id: &str, secret_id: &str) -> Result<Client> {
        let http = http_client(&|n| std::env::var(n).ok())?;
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
            ("VAULT_CAPATH", "/etc/ssl"),
        ] {
            let err = http_client(&env(&[bad])).unwrap_err();
            assert!(
                format!("{err:#}").contains(&bad.0.replace("VAULT_", "BAO_")),
                "{bad:?}: {err:#}"
            );
        }
    }
}
