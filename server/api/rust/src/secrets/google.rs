//! Google Cloud: Secret Manager holds the settings, and a Cloud KMS key wraps the data key. The
//! server's service account needs "Cloud KMS CryptoKey Encrypter/Decrypter" on the key and
//! "Secret Manager Secret Accessor" on the secrets.
//!
//! The identity: a service account key file (GOOGLE_APPLICATION_CREDENTIALS), else the metadata
//! server, which also serves GKE Workload Identity.

use anyhow::{Context, Result, anyhow, bail};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use futures::future::BoxFuture;
use reqwest::{Method, StatusCode};
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use serde_json::{Value, json};

use super::envelope::Wrapper;
use super::rest::{self, Api, Fetched, Login};
use super::{Secret, Settings};

const SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";

enum SignIn {
    ServiceAccount {
        email: String,
        key: Box<RsaKeyPair>,
        token_url: String,
    },
    Metadata {
        host: String,
    },
}

impl SignIn {
    fn from_env(getenv: &dyn Fn(&str) -> Option<String>) -> Result<SignIn> {
        let get = |k: &str| getenv(k).filter(|v| !v.is_empty());
        let Some(path) = get("GOOGLE_APPLICATION_CREDENTIALS") else {
            let host =
                get("GCE_METADATA_HOST").unwrap_or_else(|| "metadata.google.internal".into());
            return Ok(SignIn::Metadata { host });
        };
        let text = std::fs::read_to_string(&path).with_context(|| format!("read {path}"))?;
        // The parser's message can quote the key.
        let v: Value =
            serde_json::from_str(&text).map_err(|_| anyhow!("{path}: not a JSON key file"))?;
        if v["type"] != "service_account" {
            bail!(
                "{path}: only service account keys are read; use workload identity for other identities"
            );
        }
        let field = |k: &str| {
            v[k].as_str()
                .filter(|s| !s.is_empty())
                .with_context(|| format!("{path}: no {k}"))
        };
        let der = field("private_key")?
            .lines()
            .filter(|l| !l.starts_with("-----"))
            .collect::<String>();
        let der = STANDARD
            .decode(der)
            .map_err(|_| anyhow!("{path}: the private key isn't PEM"))?;
        let key = RsaKeyPair::from_pkcs8(&der)
            .map_err(|_| anyhow!("{path}: the private key isn't an RSA key"))?;
        Ok(SignIn::ServiceAccount {
            email: field("client_email")?.to_string(),
            key: Box::new(key),
            token_url: field("token_uri")?.to_string(),
        })
    }
}

/// The signed request for a token (RFC 7523).
fn assertion(email: &str, key: &RsaKeyPair, audience: &str, now: i64) -> Result<String> {
    let part = |v: Value| URL_SAFE_NO_PAD.encode(v.to_string());
    let input = format!(
        "{}.{}",
        part(json!({ "alg": "RS256", "typ": "JWT" })),
        part(json!({
            "iss": email, "scope": SCOPE, "aud": audience, "iat": now, "exp": now + 3600,
        }))
    );
    let mut signature = vec![0; key.public().modulus_len()];
    key.sign(
        &RSA_PKCS1_SHA256,
        &ring::rand::SystemRandom::new(),
        input.as_bytes(),
        &mut signature,
    )
    .map_err(|_| anyhow!("sign the token request"))?;
    Ok(format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

impl Login for SignIn {
    fn login<'a>(&'a self, http: &'a reqwest::Client) -> BoxFuture<'a, Result<Fetched>> {
        Box::pin(async move {
            let (url, req) = match self {
                SignIn::ServiceAccount {
                    email,
                    key,
                    token_url,
                } => {
                    let now = chrono::Utc::now().timestamp();
                    let jwt = assertion(email, key, token_url, now)?;
                    let form = [
                        ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                        ("assertion", jwt.as_str()),
                    ];
                    (token_url.clone(), http.post(token_url).form(&form))
                }
                SignIn::Metadata { host } => {
                    let url = format!(
                        "http://{host}/computeMetadata/v1/instance/service-accounts/default/token"
                    );
                    let req = rest::direct()?
                        .get(&url)
                        .header("Metadata-Flavor", "Google");
                    (url, req)
                }
            };
            let resp = req
                .send()
                .await
                .with_context(|| format!("sign in to Google Cloud at {url}"))?;
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            rest::fetched(&rest::answer(&url, status, &text)?)
        })
    }
}

fn endpoint(getenv: &dyn Fn(&str) -> Option<String>, var: &str, default: &str) -> String {
    getenv(var)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.into())
        .trim_end_matches('/')
        .to_string()
}

pub struct Secrets {
    api: Api,
    base: String,
    project: String,
    prefix: String,
}

impl Secrets {
    pub fn new(prefix: String, getenv: &dyn Fn(&str) -> Option<String>) -> Result<Secrets> {
        let project = getenv("REQUARA_GCP_PROJECT")
            .filter(|v| !v.is_empty())
            .context("REQUARA_GCP_PROJECT is required to read settings from Secret Manager")?;
        Ok(Secrets {
            api: Api::new(Box::new(SignIn::from_env(getenv)?))?,
            base: endpoint(
                getenv,
                "REQUARA_GCP_SECRETMANAGER_ENDPOINT",
                "https://secretmanager.googleapis.com",
            ),
            project,
            prefix,
        })
    }
}

impl Settings for Secrets {
    fn get<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(async move {
            let url = format!(
                "{}/v1/projects/{}/secrets/{}{name}/versions/latest:access",
                self.base, self.project, self.prefix
            );
            let (status, text) = self.api.call(Method::GET, &url, None).await?;
            if status == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            let v = rest::answer(&url, status, &text)?;
            let data = v["payload"]["data"]
                .as_str()
                .and_then(|d| STANDARD.decode(d).ok())
                .context("the secret holds no data")?;
            let value = String::from_utf8(data).map_err(|_| anyhow!("the secret isn't text"))?;
            super::from_json(&value, &self.location(name)).map(Some)
        })
    }

    fn location(&self, name: &str) -> String {
        format!("Secret Manager secret {}{name}", self.prefix)
    }
}

pub struct Kms {
    api: Api,
    base: String,
    /// projects/…/locations/…/keyRings/…/cryptoKeys/…
    key: String,
}

impl Kms {
    pub fn new(key: String, getenv: &dyn Fn(&str) -> Option<String>) -> Result<Kms> {
        if !key.starts_with("projects/") || !key.contains("/cryptoKeys/") {
            bail!(
                "REQUARA_KMS_KEY: give the key's full name, projects/…/locations/…/keyRings/…/cryptoKeys/…"
            );
        }
        Ok(Kms {
            api: Api::new(Box::new(SignIn::from_env(getenv)?))?,
            base: endpoint(
                getenv,
                "REQUARA_GCP_KMS_ENDPOINT",
                "https://cloudkms.googleapis.com",
            ),
            key,
        })
    }

    async fn operate(
        &self,
        key: &str,
        op: &str,
        from: &str,
        to: &str,
        data: &[u8],
    ) -> Result<Vec<u8>> {
        let url = format!("{}/v1/{key}:{op}", self.base);
        let body = json!({ from: STANDARD.encode(data) });
        let (status, text) = self.api.call(Method::POST, &url, Some(&body)).await?;
        let v = rest::answer(&url, status, &text)?;
        v[to]
            .as_str()
            .and_then(|s| STANDARD.decode(s).ok())
            .ok_or_else(|| anyhow!("{url}: no {to} in the answer"))
    }
}

impl Wrapper for Kms {
    fn wrap<'a>(&'a self, key: &'a [u8]) -> BoxFuture<'a, Result<(String, Vec<u8>)>> {
        Box::pin(async move {
            let out = self
                .operate(&self.key, "encrypt", "plaintext", "ciphertext", key)
                .await?;
            Ok((self.key.clone(), out))
        })
    }

    fn unwrap_key<'a>(&'a self, kek: &'a str, wrapped: &'a [u8]) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            // The key that wrapped it, which the ciphertext's version belongs to.
            self.operate(kek, "decrypt", "ciphertext", "plaintext", wrapped)
                .await
        })
    }
}
