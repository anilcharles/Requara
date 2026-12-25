//! Where the server's secrets live, chosen with REQUARA_SECRETS_PROVIDER. The provider does two
//! jobs: it holds the server's own settings (database, storage, email, session and backup keys),
//! and it encrypts the secrets people save in Requara.
//!
//! `openbao` (the default) and `vault` use KV v2 and Transit (crate::bao). The others encrypt in
//! the server with a data key (envelope.rs): `kubernetes` takes the key from a mounted Secret,
//! `aws`, `azure` and `google` keep it wrapped by the cloud's key service.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use futures::future::BoxFuture;
use serde_json::Value;

mod aws;
pub(crate) mod azure;
pub mod envelope;
mod files;
mod google;
pub(crate) mod rest;
pub mod transfer;

pub type Secret = HashMap<String, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Provider {
    #[default]
    OpenBao,
    Vault,
    Kubernetes,
    Aws,
    Azure,
    Google,
}

impl Provider {
    pub fn parse(v: &str) -> Result<Provider> {
        Ok(match v.trim().to_ascii_lowercase().as_str() {
            "" | "openbao" => Provider::OpenBao,
            "vault" => Provider::Vault,
            "kubernetes" => Provider::Kubernetes,
            "aws" => Provider::Aws,
            "azure" => Provider::Azure,
            "google" => Provider::Google,
            other => bail!(
                "REQUARA_SECRETS_PROVIDER {other:?}: use openbao, vault, kubernetes, aws, azure or google"
            ),
        })
    }

    pub fn id(self) -> &'static str {
        match self {
            Provider::OpenBao => "openbao",
            Provider::Vault => "vault",
            Provider::Kubernetes => "kubernetes",
            Provider::Aws => "aws",
            Provider::Azure => "azure",
            Provider::Google => "google",
        }
    }

    /// The name people know it by.
    pub fn name(self) -> &'static str {
        match self {
            Provider::OpenBao => "OpenBao",
            Provider::Vault => "Vault",
            Provider::Kubernetes => "Kubernetes Secrets",
            Provider::Aws => "AWS",
            Provider::Azure => "Azure",
            Provider::Google => "Google Cloud",
        }
    }

    /// Whether the server talks to it through the Vault API (crate::bao).
    pub fn is_bao(self) -> bool {
        matches!(self, Provider::OpenBao | Provider::Vault)
    }
}

/// Where the settings are read from when the provider is not OpenBao or Vault: one secret per
/// name ("postgres", "s3", …), each a set of keys and values.
pub trait Settings: Send + Sync {
    /// None only when there is no such secret. Any other failure is an error.
    fn get<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Result<Option<Secret>>>;
    /// Where the secret of this name is, for messages. Never a value.
    fn location(&self, name: &str) -> String;
}

/// The settings source of a provider: the files of REQUARA_SECRETS_DIR when it is set (a mounted
/// Kubernetes Secret, which Sealed Secrets or External Secrets can fill), else the cloud's secret
/// manager.
pub async fn settings(
    provider: Provider,
    env: &str,
    getenv: &dyn Fn(&str) -> Option<String>,
) -> Result<Box<dyn Settings>> {
    let dir = getenv("REQUARA_SECRETS_DIR").filter(|v| !v.is_empty());
    if let Some(dir) = dir {
        return Ok(Box::new(files::Dir::new(dir.into())?));
    }
    let prefix = getenv("REQUARA_SECRETS_PREFIX").filter(|v| !v.is_empty());
    Ok(match provider {
        Provider::OpenBao | Provider::Vault => {
            bail!("OpenBao and Vault settings are read through their own client")
        }
        Provider::Kubernetes => {
            bail!("set REQUARA_SECRETS_DIR to the folder the Kubernetes Secret is mounted at")
        }
        Provider::Aws => Box::new(
            aws::SecretsManager::new(prefix.unwrap_or_else(|| format!("requara/{env}/"))).await,
        ),
        Provider::Azure => Box::new(azure::Secrets::new(
            prefix.unwrap_or_else(|| format!("requara-{env}-")),
            getenv,
        )?),
        Provider::Google => Box::new(google::Secrets::new(
            prefix.unwrap_or_else(|| format!("requara-{env}-")),
            getenv,
        )?),
    })
}

/// A cloud secret holds a JSON object; its values are read as text, as OpenBao's are.
fn from_json(text: &str, location: &str) -> Result<Secret> {
    // The parser's message can quote the value, so it is not passed on.
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(text) else {
        bail!("{location} is not a JSON object, e.g. {{\"url\": \"…\"}}");
    };
    Ok(map
        .into_iter()
        .map(|(k, v)| {
            let text = match v {
                Value::String(s) => s,
                other => other.to_string(),
            };
            (k, text)
        })
        .collect())
}

/// The store in use: encrypts the secrets people save and keeps the values the server is given.
pub enum Store {
    Bao(Arc<crate::bao::Client>, Provider),
    Sealed(envelope::Envelope),
}

impl Store {
    /// The configured provider's store: what the server runs with.
    pub async fn open(provider: Provider, pool: sqlx::PgPool) -> Result<Store> {
        if !provider.is_bao() {
            return Store::sealed(provider, pool, &|k| std::env::var(k).ok()).await;
        }
        let (role_id, secret_id) = crate::bao::credentials()?;
        let client =
            crate::bao::Client::login(&crate::config::bao_addr(), &role_id, &secret_id).await?;
        Ok(Store::Bao(Arc::new(client), provider))
    }

    /// Opens the store of a provider other than OpenBao and Vault. The database holds the wrapped
    /// data keys, so it must be migrated already.
    pub async fn sealed(
        provider: Provider,
        pool: sqlx::PgPool,
        getenv: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Store> {
        let need = |k: &str| {
            getenv(k).filter(|v| !v.is_empty()).ok_or_else(|| {
                anyhow!(
                    "{k} is required with the {} secrets provider",
                    provider.id()
                )
            })
        };
        let envelope = match provider {
            Provider::OpenBao | Provider::Vault => bail!("not a sealed store"),
            Provider::Kubernetes => {
                let path = getenv("REQUARA_ENCRYPTION_KEY_FILE")
                    .filter(|v| !v.is_empty())
                    .or_else(|| {
                        getenv("REQUARA_SECRETS_DIR")
                            .filter(|v| !v.is_empty())
                            .map(|d| format!("{d}/encryption.keys"))
                    })
                    .ok_or_else(|| {
                        anyhow!("set REQUARA_ENCRYPTION_KEY_FILE or REQUARA_SECRETS_DIR")
                    })?;
                let text = std::fs::read_to_string(&path)
                    .with_context(|| format!("read the encryption key file {path}"))?;
                envelope::Envelope::from_key_file(pool, &text)
                    .with_context(|| format!("encryption key file {path}"))?
            }
            Provider::Aws => {
                let kms = aws::Kms::new(need("REQUARA_KMS_KEY")?).await;
                envelope::Envelope::wrapped(pool, provider, Arc::new(kms)).await?
            }
            Provider::Azure => {
                let key = azure::Key::new(
                    &need("REQUARA_AZURE_VAULT_URL")?,
                    need("REQUARA_AZURE_KEY")?,
                    getenv,
                )?;
                envelope::Envelope::wrapped(pool, provider, Arc::new(key)).await?
            }
            Provider::Google => {
                let kms = google::Kms::new(need("REQUARA_KMS_KEY")?, getenv)?;
                envelope::Envelope::wrapped(pool, provider, Arc::new(kms)).await?
            }
        };
        Ok(Store::Sealed(envelope))
    }

    pub fn provider(&self) -> Provider {
        match self {
            Store::Bao(_, p) => *p,
            Store::Sealed(e) => e.provider(),
        }
    }

    /// The provider's name, for messages.
    pub fn name(&self) -> &'static str {
        self.provider().name()
    }

    pub async fn encrypt(&self, key: &str, plaintext: &str) -> Result<String> {
        match self {
            Store::Bao(c, _) => c.encrypt(key, plaintext).await,
            Store::Sealed(e) => e.encrypt(key, plaintext),
        }
    }

    /// ok[i] is false when value i can't be decrypted; the error is for the whole call.
    pub async fn decrypt_batch(
        &self,
        key: &str,
        ciphertexts: &[String],
    ) -> Result<(Vec<String>, Vec<bool>)> {
        match self {
            Store::Bao(c, _) => c.decrypt_batch(key, ciphertexts).await,
            Store::Sealed(e) => e.decrypt_batch(key, ciphertexts).await,
        }
    }

    /// Whether this store encrypted the ciphertext. An error reads as no: OpenBao and Vault
    /// refuse ciphertext that isn't theirs.
    pub async fn can_read(&self, key: &str, ciphertext: &str) -> bool {
        match self {
            Store::Bao(c, _) => c
                .decrypt_batch(key, &[ciphertext.to_string()])
                .await
                .is_ok_and(|(_, ok)| ok[0]),
            Store::Sealed(e) => e.can_read(key, ciphertext),
        }
    }

    pub async fn put_value(&self, path: &str, value: &str) -> Result<()> {
        match self {
            Store::Bao(c, _) => c.put_value(path, value).await,
            Store::Sealed(e) => e.put_value(path, value).await,
        }
    }

    pub async fn value(&self, path: &str) -> Result<Option<String>> {
        match self {
            Store::Bao(c, _) => c.value(path).await,
            Store::Sealed(e) => e.value(path).await,
        }
    }

    pub async fn delete_value(&self, path: &str) -> Result<()> {
        match self {
            Store::Bao(c, _) => c.delete_value(path).await,
            Store::Sealed(e) => e.delete_value(path).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn providers() {
        assert_eq!(Provider::parse("").unwrap(), Provider::OpenBao);
        assert_eq!(Provider::parse(" Vault ").unwrap(), Provider::Vault);
        for p in ["openbao", "vault", "kubernetes", "aws", "azure", "google"] {
            assert_eq!(Provider::parse(p).unwrap().id(), p);
        }
        assert!(Provider::parse("gcp").is_err());
    }

    #[test]
    fn json_secrets() {
        let s = from_json(r#"{"url":"postgres://x","port":5432}"#, "here").unwrap();
        assert_eq!(s["url"], "postgres://x");
        assert_eq!(s["port"], "5432");
        let err = from_json("hunter2", "secret requara/prod/s3").unwrap_err();
        assert!(!err.to_string().contains("hunter2"));
    }
}
