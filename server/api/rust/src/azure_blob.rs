//! Azure Blob Storage for large response bodies (REQUARA_STORAGE_PROVIDER=azure), the other choice
//! beside S3-compatible storage (storage.rs). Azure has no S3 API, so this speaks the Blob REST API.
//!
//! With `account_key` in the `blob` secret, requests are signed with that key (Shared Key). Without
//! it the server signs in as the Key Vault provider does (secrets/azure.rs): workload identity, a
//! client secret, else the managed identity. That identity needs "Storage Blob Data Contributor"
//! on the container.

use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, Mac};
use reqwest::{Method, StatusCode, Url, header};
use sha2::Sha256;

use crate::{
    secrets::{azure, rest::Api},
    storage::{check_key, encode_key},
};

/// The service version of every request.
const VERSION: &str = "2021-08-06";
/// What a token is asked for; the same in every Azure cloud.
const RESOURCE: &str = "https://storage.azure.com/";

enum Auth {
    Key { account: String, key: Vec<u8> },
    Identity(Box<Api>),
}

pub struct AzureBlob {
    http: reqwest::Client,
    /// The account's blob endpoint, no trailing slash.
    base: String,
    container: String,
    auth: Auth,
}

struct Answer {
    status: StatusCode,
    /// x-ms-error-code, Azure's name for what went wrong.
    code: String,
    body: Vec<u8>,
}

impl Answer {
    fn describe(&self) -> String {
        format!("{} {}", self.status, self.code)
            .trim_end()
            .to_string()
    }
}

impl AzureBlob {
    /// Connects to the account at `url` (https://<account>.blob.core.windows.net) and makes the
    /// container when it is not there. An empty `account_key` means the server's Azure identity.
    pub async fn new(
        url: &str,
        container: &str,
        account_key: &str,
        getenv: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self> {
        let base = url.trim().trim_end_matches('/').to_string();
        // The URL itself is not quoted: one pasted with a SAS token holds a credential.
        let parsed = Url::parse(&base)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
            .filter(|u| u.query().is_none() && u.fragment().is_none() && u.username().is_empty())
            .context(
                "the blob secret's url must be the account's blob endpoint, such as \
                 https://<account>.blob.core.windows.net (no SAS token)",
            )?;
        if container.is_empty()
            || !container
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            bail!("blob container {container:?}: use lowercase letters, digits and -");
        }
        let auth = if account_key.is_empty() {
            if parsed.scheme() != "https" {
                bail!("without an account_key the blob url must be https://: a token is sent");
            }
            Auth::Identity(Box::new(azure::api_for(RESOURCE, getenv)?))
        } else {
            Auth::Key {
                account: account_name(&parsed)?,
                key: STANDARD
                    .decode(account_key.trim())
                    .map_err(|_| anyhow!("the blob secret's account_key is not base64"))?,
            }
        };
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .context("http client")?;
        let store = Self {
            http,
            base,
            container: container.to_string(),
            auth,
        };
        let found = store.send(Method::HEAD, None, Vec::new(), None).await?;
        match found.status {
            st if st.is_success() => {}
            StatusCode::NOT_FOUND => {
                let made = store.send(Method::PUT, None, Vec::new(), None).await?;
                // Another replica may have made it in between.
                if !made.status.is_success() && made.code != "ContainerAlreadyExists" {
                    bail!("make blob container {container}: {}", made.describe());
                }
            }
            _ => bail!("blob container {container}: {}", found.describe()),
        }
        Ok(store)
    }

    pub async fn put(&self, key: &str, body: &[u8], content_type: &str) -> Result<()> {
        let ct = if content_type.is_empty() {
            "application/octet-stream"
        } else {
            content_type
        };
        let a = self
            .send(Method::PUT, Some(key), body.to_vec(), Some(ct))
            .await?;
        if !a.status.is_success() {
            bail!("put {key}: {}", a.describe());
        }
        Ok(())
    }

    pub async fn get(&self, key: &str) -> Result<Vec<u8>> {
        let a = self.send(Method::GET, Some(key), Vec::new(), None).await?;
        if !a.status.is_success() {
            bail!("get {key}: {}", a.describe());
        }
        Ok(a.body)
    }

    /// Deleting what is not there is not an error.
    pub async fn delete(&self, key: &str) -> Result<()> {
        let a = self
            .send(Method::DELETE, Some(key), Vec::new(), None)
            .await?;
        if !a.status.is_success() && a.code != "BlobNotFound" {
            bail!("delete {key}: {}", a.describe());
        }
        Ok(())
    }

    /// One request to the container, or to one of its blobs.
    async fn send(
        &self,
        method: Method,
        key: Option<&str>,
        body: Vec<u8>,
        content_type: Option<&str>,
    ) -> Result<Answer> {
        let mut raw = format!("{}/{}", self.base, self.container);
        match key {
            Some(k) => {
                check_key(k)?;
                raw.push('/');
                raw.push_str(&encode_key(k));
            }
            None => raw.push_str("?restype=container"),
        }
        let url = Url::parse(&raw).context("blob url")?;
        let mut again = false;
        loop {
            let date = chrono::Utc::now()
                .format("%a, %d %b %Y %H:%M:%S GMT")
                .to_string();
            // In the order Shared Key signs them.
            let mut ms = vec![("x-ms-date", date.as_str()), ("x-ms-version", VERSION)];
            if key.is_some() && method == Method::PUT {
                ms.insert(0, ("x-ms-blob-type", "BlockBlob"));
            }
            let authorization = match &self.auth {
                Auth::Key { account, key } => shared_key(
                    account,
                    key,
                    method.as_str(),
                    &url,
                    body.len(),
                    content_type.unwrap_or(""),
                    &ms,
                )?,
                Auth::Identity(api) => format!("Bearer {}", api.token(again).await?),
            };
            let mut req = self
                .http
                .request(method.clone(), url.clone())
                .header(header::AUTHORIZATION, authorization);
            for (name, value) in &ms {
                req = req.header(*name, *value);
            }
            if let Some(ct) = content_type {
                req = req.header(header::CONTENT_TYPE, ct);
            }
            // Azure wants a length on every PUT, an empty one too.
            if method == Method::PUT {
                req = req.header(header::CONTENT_LENGTH, body.len());
            }
            let resp = req
                .body(body.clone())
                .send()
                .await
                .context("storage request")?;
            let status = resp.status();
            // A token can be revoked before it runs out: sign in once more.
            if status == StatusCode::UNAUTHORIZED
                && !again
                && matches!(self.auth, Auth::Identity(_))
            {
                again = true;
                continue;
            }
            let code = resp
                .headers()
                .get("x-ms-error-code")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string();
            let body = resp.bytes().await.context("storage response")?.to_vec();
            return Ok(Answer { status, code, body });
        }
    }
}

/// The account a Shared Key signs for: the first label of <account>.blob.core.windows.net, or the
/// first part of the path where the endpoint names it there (Azurite, Azure Stack).
fn account_name(url: &Url) -> Result<String> {
    let in_path = url.path_segments().and_then(|mut s| s.next()).unwrap_or("");
    let name = if in_path.is_empty() {
        url.host_str()
            .and_then(|h| h.split('.').next())
            .unwrap_or("")
    } else {
        in_path
    };
    if name.is_empty() {
        bail!("can't tell the storage account from the blob url");
    }
    Ok(name.to_string())
}

/// The Authorization header of Shared Key: an HMAC over the method, the headers and the resource.
/// `ms` are the x-ms- headers, sorted by name.
fn shared_key(
    account: &str,
    key: &[u8],
    method: &str,
    url: &Url,
    length: usize,
    content_type: &str,
    ms: &[(&str, &str)],
) -> Result<String> {
    let length = if length == 0 {
        String::new()
    } else {
        length.to_string()
    };
    // VERB, Content-Encoding, -Language, -Length, -MD5, -Type, Date, the If- headers and Range.
    let mut text = format!("{method}\n\n\n{length}\n\n{content_type}\n\n\n\n\n\n\n");
    for (name, value) in ms {
        text.push_str(&format!("{name}:{value}\n"));
    }
    text.push_str(&format!("/{account}{}", url.path()));
    let mut query: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    query.sort();
    for (name, value) in query {
        text.push_str(&format!("\n{name}:{value}"));
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(|_| anyhow!("account_key"))?;
    mac.update(text.as_bytes());
    Ok(format!(
        "SharedKey {account}:{}",
        STANDARD.encode(mac.finalize().into_bytes())
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_account_comes_from_the_host_or_the_path() {
        let name = |u: &str| account_name(&Url::parse(u).unwrap()).unwrap();
        assert_eq!(name("https://acme.blob.core.windows.net"), "acme");
        assert_eq!(
            name("https://acme.privatelink.blob.core.windows.net/"),
            "acme"
        );
        assert_eq!(
            name("http://127.0.0.1:10000/devstoreaccount1"),
            "devstoreaccount1"
        );
    }

    #[tokio::test]
    async fn unusable_settings_are_refused_before_a_request() {
        let none = |_: &str| None;
        let err = |url: &'static str, container: &'static str, key: &'static str| async move {
            let e = AzureBlob::new(url, container, key, &none).await.err();
            format!("{:#}", e.expect("refused"))
        };
        assert!(
            err("acme", "bodies", "a2V5")
                .await
                .contains("blob endpoint")
        );
        let sas = err(
            "https://acme.blob.core.windows.net?sig=hunter2",
            "bodies",
            "",
        )
        .await;
        assert!(sas.contains("SAS") && !sas.contains("hunter2"), "{sas}");
        assert!(
            err("https://acme.blob.core.windows.net", "Bodies", "a2V5")
                .await
                .contains("lowercase")
        );
        assert!(
            err("http://acme.blob.core.windows.net", "bodies", "")
                .await
                .contains("https")
        );
        assert!(
            err(
                "https://acme.blob.core.windows.net",
                "bodies",
                "not base64!"
            )
            .await
            .contains("base64")
        );
    }
}
