//! Azure Key Vault: its secrets hold the settings, and one of its keys wraps the data key
//! (wrapKey/unwrapKey, RSA-OAEP-256). With Azure RBAC the server's identity needs "Key Vault
//! Crypto Service Encryption User" on the key and "Key Vault Secrets User" on the secrets.
//!
//! The identity, picked as the Azure SDKs pick it: workload identity (AZURE_FEDERATED_TOKEN_FILE),
//! a client secret (AZURE_CLIENT_SECRET), else the managed identity of the machine or pod
//! (AZURE_CLIENT_ID names a user-assigned one).

use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures::future::BoxFuture;
use reqwest::{Method, StatusCode};
use serde_json::json;

use super::envelope::Wrapper;
use super::rest::{self, Api, Fetched, Login};
use super::{Secret, Settings};

const API: &str = "api-version=7.4";
const SCOPE: &str = "https://vault.azure.net";
const METADATA: &str = "http://169.254.169.254/metadata/identity/oauth2/token";

enum Identity {
    Workload {
        url: String,
        client_id: String,
        token_file: String,
    },
    ClientSecret {
        url: String,
        client_id: String,
        secret: String,
    },
    Managed {
        endpoint: String,
        /// IDENTITY_HEADER, where the platform (App Service, Container Apps) sets one.
        header: Option<String>,
        client_id: Option<String>,
        scope: String,
    },
}

impl Identity {
    /// `scope` is the resource the token is for.
    fn from_env(scope: &str, getenv: &dyn Fn(&str) -> Option<String>) -> Result<Identity> {
        let get = |k: &str| getenv(k).filter(|v| !v.is_empty());
        let token_url = || -> Result<String> {
            let tenant = get("AZURE_TENANT_ID").context("AZURE_TENANT_ID is required")?;
            let host = get("AZURE_AUTHORITY_HOST")
                .unwrap_or_else(|| "https://login.microsoftonline.com".into());
            Ok(format!(
                "{}/{tenant}/oauth2/v2.0/token",
                host.trim_end_matches('/')
            ))
        };
        let client_id = get("AZURE_CLIENT_ID");
        let need = || client_id.clone().context("AZURE_CLIENT_ID is required");
        let identity = if let Some(token_file) = get("AZURE_FEDERATED_TOKEN_FILE") {
            Identity::Workload {
                url: token_url()?,
                client_id: need()?,
                token_file,
            }
        } else if let Some(secret) = get("AZURE_CLIENT_SECRET") {
            Identity::ClientSecret {
                url: token_url()?,
                client_id: need()?,
                secret,
            }
        } else {
            Identity::Managed {
                endpoint: get("IDENTITY_ENDPOINT").unwrap_or_else(|| METADATA.into()),
                header: get("IDENTITY_HEADER"),
                client_id: client_id.clone(),
                scope: scope.to_string(),
            }
        };
        Ok(identity)
    }
}

struct SignIn {
    identity: Identity,
    scope: String,
}

impl Login for SignIn {
    fn login<'a>(&'a self, http: &'a reqwest::Client) -> BoxFuture<'a, Result<Fetched>> {
        Box::pin(async move {
            let scope = format!("{}/.default", self.scope.trim_end_matches('/'));
            let (url, req) = match &self.identity {
                Identity::Workload {
                    url,
                    client_id,
                    token_file,
                } => {
                    // Read each time: the platform replaces it.
                    let assertion = std::fs::read_to_string(token_file)
                        .with_context(|| format!("read {token_file}"))?;
                    let form = [
                        ("grant_type", "client_credentials"),
                        ("client_id", client_id),
                        ("scope", &scope),
                        (
                            "client_assertion_type",
                            "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
                        ),
                        ("client_assertion", assertion.trim()),
                    ];
                    (url, http.post(url).form(&form))
                }
                Identity::ClientSecret {
                    url,
                    client_id,
                    secret,
                } => {
                    let form = [
                        ("grant_type", "client_credentials"),
                        ("client_id", client_id),
                        ("client_secret", secret),
                        ("scope", &scope),
                    ];
                    (url, http.post(url).form(&form))
                }
                Identity::Managed {
                    endpoint,
                    header,
                    client_id,
                    scope,
                } => {
                    let version = if header.is_some() {
                        "2019-08-01"
                    } else {
                        "2018-02-01"
                    };
                    let mut query = vec![("api-version", version), ("resource", scope.as_str())];
                    if let Some(id) = client_id {
                        query.push(("client_id", id));
                    }
                    let req = rest::direct()?.get(endpoint).query(&query);
                    let req = match header {
                        Some(h) => req.header("X-IDENTITY-HEADER", h),
                        None => req.header("Metadata", "true"),
                    };
                    (endpoint, req)
                }
            };
            let resp = req
                .send()
                .await
                .with_context(|| format!("sign in to Azure at {url}"))?;
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            rest::fetched(&rest::answer(url, status, &text)?)
        })
    }
}

/// Calls signed in for one Azure resource, as the server's identity.
pub(crate) fn api_for(scope: &str, getenv: &dyn Fn(&str) -> Option<String>) -> Result<Api> {
    let identity = Identity::from_env(scope, getenv)?;
    Api::new(Box::new(SignIn {
        identity,
        scope: scope.to_string(),
    }))
}

/// For Key Vault.
fn api(getenv: &dyn Fn(&str) -> Option<String>) -> Result<Api> {
    let scope = getenv("REQUARA_AZURE_SCOPE").filter(|v| !v.is_empty());
    api_for(scope.as_deref().unwrap_or(SCOPE), getenv)
}

pub struct Secrets {
    api: Api,
    vault: String,
    prefix: String,
}

impl Secrets {
    pub fn new(prefix: String, getenv: &dyn Fn(&str) -> Option<String>) -> Result<Secrets> {
        let vault = getenv("REQUARA_AZURE_VAULT_URL")
            .filter(|v| !v.is_empty())
            .context("REQUARA_AZURE_VAULT_URL is required with the azure secrets provider")?;
        Ok(Secrets {
            api: api(getenv)?,
            vault: vault.trim_end_matches('/').to_string(),
            prefix,
        })
    }
}

impl Settings for Secrets {
    fn get<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(async move {
            let url = format!("{}/secrets/{}{name}?{API}", self.vault, self.prefix);
            let (status, text) = self.api.call(Method::GET, &url, None).await?;
            if status == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            let v = rest::answer(&url, status, &text)?;
            let value = v["value"].as_str().context("the secret holds no value")?;
            super::from_json(value, &self.location(name)).map(Some)
        })
    }

    fn location(&self, name: &str) -> String {
        format!("Key Vault secret {}{name}", self.prefix)
    }
}

pub struct Key {
    api: Api,
    vault: String,
    name: String,
}

impl Key {
    pub fn new(vault: &str, name: String, getenv: &dyn Fn(&str) -> Option<String>) -> Result<Key> {
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            bail!("REQUARA_AZURE_KEY {name:?}: give the key's name");
        }
        Ok(Key {
            api: api(getenv)?,
            vault: vault.trim_end_matches('/').to_string(),
            name,
        })
    }

    /// wrapkey or unwrapkey on a key path ("name/version").
    async fn operate(&self, key: &str, op: &str, value: &[u8]) -> Result<Vec<u8>> {
        let url = format!("{}/keys/{key}/{op}?{API}", self.vault);
        let body = json!({ "alg": "RSA-OAEP-256", "value": URL_SAFE_NO_PAD.encode(value) });
        let (status, text) = self.api.call(Method::POST, &url, Some(&body)).await?;
        let v = rest::answer(&url, status, &text)?;
        v["value"]
            .as_str()
            .and_then(|s| URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).ok())
            .ok_or_else(|| anyhow!("{url}: no value in the answer"))
    }
}

/// "name/version" of a key id (https://vault/keys/name/version).
fn key_path(kid: &str) -> Option<&str> {
    kid.split_once("/keys/").map(|(_, path)| path)
}

impl Wrapper for Key {
    fn wrap<'a>(&'a self, key: &'a [u8]) -> BoxFuture<'a, Result<(String, Vec<u8>)>> {
        Box::pin(async move {
            // The newest version, by name: unwrapping needs that one after the key is rotated.
            let url = format!("{}/keys/{}?{API}", self.vault, self.name);
            let (status, text) = self.api.call(Method::GET, &url, None).await?;
            let v = rest::answer(&url, status, &text)?;
            let path = v["key"]["kid"]
                .as_str()
                .and_then(key_path)
                .context("no key id in the answer")?;
            let wrapped = self.operate(path, "wrapkey", key).await?;
            Ok((path.to_string(), wrapped))
        })
    }

    fn unwrap_key<'a>(&'a self, kek: &'a str, wrapped: &'a [u8]) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move { self.operate(kek, "unwrapkey", wrapped).await })
    }
}
