//! AWS: Secrets Manager holds the settings, and a KMS key wraps the data key. The server's role
//! needs kms:Encrypt and kms:Decrypt on the key and secretsmanager:GetSecretValue on the
//! secrets. Credentials, region and endpoints come from the AWS SDK's usual chain (environment,
//! IRSA, EKS Pod Identity, ECS and EC2 roles).

use anyhow::{Context, Result, anyhow};
use aws_sdk_kms::error::ProvideErrorMetadata;
use aws_sdk_kms::primitives::Blob;
use aws_smithy_http_client::{Builder, tls};
use futures::future::BoxFuture;

use super::envelope::Wrapper;
use super::{Secret, Settings};

async fn config() -> aws_config::SdkConfig {
    // ring, as the rest of the server.
    let http = Builder::new()
        .tls_provider(tls::Provider::Rustls(
            tls::rustls_provider::CryptoMode::Ring,
        ))
        .build_https();
    aws_config::defaults(aws_config::BehaviorVersion::latest())
        .http_client(http)
        .load()
        .await
}

/// What AWS answered (its error code and message), or else the SDK's error with its causes. Neither
/// holds the request's values.
fn explain<E>(e: E) -> anyhow::Error
where
    E: std::error::Error + ProvideErrorMetadata + 'static,
{
    match (e.code(), e.message()) {
        (Some(code), Some(message)) => anyhow!("{code}: {message}"),
        _ => anyhow!("{}", aws_sdk_kms::error::DisplayErrorContext(e)),
    }
}

pub struct SecretsManager {
    client: aws_sdk_secretsmanager::Client,
    prefix: String,
}

impl SecretsManager {
    pub async fn new(prefix: String) -> SecretsManager {
        SecretsManager {
            client: aws_sdk_secretsmanager::Client::new(&config().await),
            prefix,
        }
    }
}

impl Settings for SecretsManager {
    fn get<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(async move {
            let id = format!("{}{name}", self.prefix);
            match self.client.get_secret_value().secret_id(&id).send().await {
                Ok(out) => {
                    let value = out
                        .secret_string()
                        .with_context(|| format!("secret {id} holds no text"))?;
                    super::from_json(value, &self.location(name)).map(Some)
                }
                Err(e)
                    if e.as_service_error()
                        .is_some_and(|s| s.is_resource_not_found_exception()) =>
                {
                    Ok(None)
                }
                Err(e) => Err(explain(e).context(format!("read secret {id}"))),
            }
        })
    }

    fn location(&self, name: &str) -> String {
        format!("Secrets Manager secret {}{name}", self.prefix)
    }
}

pub struct Kms {
    client: aws_sdk_kms::Client,
    key: String,
}

impl Kms {
    pub async fn new(key: String) -> Kms {
        Kms {
            client: aws_sdk_kms::Client::new(&config().await),
            key,
        }
    }
}

impl Wrapper for Kms {
    fn wrap<'a>(&'a self, key: &'a [u8]) -> BoxFuture<'a, Result<(String, Vec<u8>)>> {
        Box::pin(async move {
            let out = self
                .client
                .encrypt()
                .key_id(&self.key)
                .plaintext(Blob::new(key))
                .send()
                .await
                .map_err(explain)?;
            let blob = out
                .ciphertext_blob()
                .context("no ciphertext in the answer")?;
            // The key's ARN, so that an alias moved to another key still unwraps.
            let kek = out.key_id().unwrap_or(&self.key).to_string();
            Ok((kek, blob.as_ref().to_vec()))
        })
    }

    fn unwrap_key<'a>(&'a self, kek: &'a str, wrapped: &'a [u8]) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            let out = self
                .client
                .decrypt()
                .key_id(kek)
                .ciphertext_blob(Blob::new(wrapped))
                .send()
                .await
                .map_err(explain)?;
            let plain = out.plaintext().context("no plaintext in the answer")?;
            Ok(plain.as_ref().to_vec())
        })
    }
}
