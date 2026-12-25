//! Encryption in the server, for the providers without a Transit engine. A data key (32 random
//! bytes) encrypts with AES-256-GCM, under a key derived per workspace (HKDF-SHA256). Ciphertext
//! is "rq:v1:<data key id>:<base64 of nonce and sealed text>".
//!
//! Where the data key comes from:
//!   - a mounted key file (kubernetes): lines "<id>:<base64 of 32 bytes>". The first encrypts,
//!     all of them decrypt, so a key is replaced by adding a new line above the old one.
//!   - a cloud key service (aws, azure, google): the key is made here, wrapped by the service
//!     and stored wrapped in secret_data_keys. Only the service can unwrap it.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures::future::BoxFuture;
use hmac::{Hmac, Mac};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use sha2::Sha256;
use sqlx::PgPool;

use super::Provider;

const PREFIX: &str = "rq:v1:";

/// A cloud key that wraps data keys. `kek` names the key (and its version) that did it.
pub trait Wrapper: Send + Sync {
    fn wrap<'a>(&'a self, key: &'a [u8]) -> BoxFuture<'a, Result<(String, Vec<u8>)>>;
    fn unwrap_key<'a>(&'a self, kek: &'a str, wrapped: &'a [u8]) -> BoxFuture<'a, Result<Vec<u8>>>;
}

pub struct Envelope {
    pool: PgPool,
    provider: Provider,
    /// The data key that encrypts.
    active: String,
    keys: HashMap<String, Vec<u8>>,
}

impl Envelope {
    /// The keys of a mounted key file.
    pub fn from_key_file(pool: PgPool, text: &str) -> Result<Envelope> {
        let (mut active, mut keys) = (None, HashMap::new());
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            // A file with one bare key is key "1".
            let (id, b64) = line.split_once(':').unwrap_or(("1", line));
            let n = n + 1;
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                bail!("line {n}: the key id must be letters, digits and -");
            }
            let key = STANDARD
                .decode(b64.trim())
                .ok()
                .filter(|k| k.len() == 32)
                .ok_or_else(|| {
                    anyhow!(
                        "line {n}: the key must be 32 bytes in base64 (openssl rand -base64 32)"
                    )
                })?;
            if keys.insert(id.to_string(), key).is_some() {
                bail!("line {n}: key id {id} is used twice");
            }
            active.get_or_insert_with(|| id.to_string());
        }
        Ok(Envelope {
            pool,
            provider: Provider::Kubernetes,
            active: active.context("no key in it (openssl rand -base64 32)")?,
            keys,
        })
    }

    /// The data keys wrapped by a cloud key: unwraps the stored ones, and makes one when this
    /// provider has none yet. The newest encrypts.
    pub async fn wrapped(
        pool: PgPool,
        provider: Provider,
        wrapper: Arc<dyn Wrapper>,
    ) -> Result<Envelope> {
        // One server at a time, so replicas starting together make one key.
        let mut tx = pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('requara.secret_data_keys'))")
            .execute(&mut *tx)
            .await?;
        let mut rows: Vec<(i64, String, Vec<u8>)> = sqlx::query_as(
            "SELECT id, kek, wrapped FROM secret_data_keys WHERE provider=$1 ORDER BY id",
        )
        .bind(provider.id())
        .fetch_all(&mut *tx)
        .await?;
        if rows.is_empty() {
            let key: [u8; 32] = rand::random();
            let (kek, wrapped) = wrapper
                .wrap(&key)
                .await
                .with_context(|| format!("wrap a new data key with {}", provider.name()))?;
            // Read back before it is stored: a cloud key that wraps and can't unwrap would leave
            // a data key that stops every later start, with another cloud key too.
            let back = wrapper
                .unwrap_key(&kek, &wrapped)
                .await
                .with_context(|| format!("unwrap with {} key {kek}", provider.name()))?;
            if back != key {
                bail!("{} key {kek} unwraps to another key", provider.name());
            }
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO secret_data_keys (provider, kek, wrapped) VALUES ($1,$2,$3) RETURNING id",
            )
            .bind(provider.id())
            .bind(&kek)
            .bind(&wrapped)
            .fetch_one(&mut *tx)
            .await?;
            rows.push((id, kek, wrapped));
        }
        tx.commit().await?;
        let mut keys = HashMap::new();
        let mut active = String::new();
        for (id, kek, wrapped) in rows {
            let key = wrapper.unwrap_key(&kek, &wrapped).await.with_context(|| {
                format!("unwrap data key {id} with {} key {kek}", provider.name())
            })?;
            if key.len() != 32 {
                bail!("data key {id} is not 32 bytes");
            }
            active = id.to_string();
            keys.insert(active.clone(), key);
        }
        Ok(Envelope {
            pool,
            provider,
            active,
            keys,
        })
    }

    pub fn provider(&self) -> Provider {
        self.provider
    }

    pub fn encrypt(&self, name: &str, plaintext: &str) -> Result<String> {
        let id = &self.active;
        let key = derive(&self.keys[id], name)?;
        let nonce: [u8; NONCE_LEN] = rand::random();
        let mut data = plaintext.as_bytes().to_vec();
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(name.as_bytes()),
            &mut data,
        )
        .map_err(|_| anyhow!("encrypt"))?;
        let mut out = nonce.to_vec();
        out.extend(data);
        Ok(format!("{PREFIX}{id}:{}", STANDARD.encode(out)))
    }

    fn open(&self, name: &str, sealed: &str) -> Result<String> {
        let (id, b64) = sealed
            .strip_prefix(PREFIX)
            .and_then(|s| s.split_once(':'))
            .context("not encrypted by this secrets provider")?;
        let data = self
            .keys
            .get(id)
            .with_context(|| format!("data key {id} is not available"))?;
        let mut raw = STANDARD.decode(b64).context("not base64")?;
        if raw.len() < NONCE_LEN {
            bail!("too short");
        }
        let nonce: [u8; NONCE_LEN] = raw[..NONCE_LEN].try_into()?;
        let plain = derive(data, name)?
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(name.as_bytes()),
                &mut raw[NONCE_LEN..],
            )
            .map_err(|_| anyhow!("the key can't read it"))?;
        Ok(String::from_utf8_lossy(plain).into_owned())
    }

    /// Whether this provider encrypted it, without a log line when it didn't.
    pub fn can_read(&self, name: &str, sealed: &str) -> bool {
        self.open(name, sealed).is_ok()
    }

    pub async fn decrypt_batch(
        &self,
        name: &str,
        ciphertexts: &[String],
    ) -> Result<(Vec<String>, Vec<bool>)> {
        Ok(ciphertexts
            .iter()
            .map(|c| match self.open(name, c) {
                Ok(p) => (p, true),
                Err(e) => {
                    tracing::warn!(key = name, error = %e, "a secret can't be decrypted");
                    (String::new(), false)
                }
            })
            .unzip())
    }

    pub async fn put_value(&self, path: &str, value: &str) -> Result<()> {
        sqlx::query(
            "INSERT INTO secret_values (path, sealed) VALUES ($1,$2)
             ON CONFLICT (path) DO UPDATE SET sealed=$2, updated_at=now()",
        )
        .bind(path)
        .bind(self.encrypt(path, value)?)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn value(&self, path: &str) -> Result<Option<String>> {
        let sealed: Option<String> =
            sqlx::query_scalar("SELECT sealed FROM secret_values WHERE path=$1")
                .bind(path)
                .fetch_optional(&self.pool)
                .await?;
        sealed.map(|s| self.open(path, &s)).transpose()
    }

    pub async fn delete_value(&self, path: &str) -> Result<()> {
        sqlx::query("DELETE FROM secret_values WHERE path=$1")
            .bind(path)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

/// HKDF-SHA256 (RFC 5869) of the data key, one output block, for `name`.
fn derive(data_key: &[u8], name: &str) -> Result<LessSafeKey> {
    let hmac = |key: &[u8], data: &[&[u8]]| -> Result<Vec<u8>> {
        let mut m = <Hmac<Sha256>>::new_from_slice(key)?;
        data.iter().for_each(|d| m.update(d));
        Ok(m.finalize().into_bytes().to_vec())
    };
    let prk = hmac(b"requara/v1", &[data_key])?;
    let okm = hmac(&prk, &[name.as_bytes(), &[1]])?;
    let key = UnboundKey::new(&AES_256_GCM, &okm).map_err(|_| anyhow!("derive a key"))?;
    Ok(LessSafeKey::new(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope(text: &str) -> Result<Envelope> {
        // Never connected: these tests only encrypt.
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")?;
        Envelope::from_key_file(pool, text)
    }

    fn key(b: u8) -> String {
        STANDARD.encode([b; 32])
    }

    #[tokio::test]
    async fn round_trip_per_name_and_rotation() {
        let old = envelope(&key(1)).unwrap();
        let sealed = old.encrypt("ws-a", "hunter2 ü").unwrap();
        assert!(sealed.starts_with("rq:v1:1:"), "{sealed}");
        assert_ne!(sealed, old.encrypt("ws-a", "hunter2 ü").unwrap());
        let (p, ok) = old
            .decrypt_batch("ws-a", std::slice::from_ref(&sealed))
            .await
            .unwrap();
        assert_eq!((p[0].as_str(), ok[0]), ("hunter2 ü", true));
        // Another workspace's key can't read it, nor can OpenBao ciphertext be read.
        let (_, ok) = old
            .decrypt_batch("ws-b", &[sealed.clone(), "vault:v1:abc".into()])
            .await
            .unwrap();
        assert_eq!(ok, [false, false]);
        // A new first line encrypts; the old key still decrypts.
        let new = envelope(&format!("# newest first\n2:{}\n1:{}\n", key(2), key(1))).unwrap();
        assert!(new.encrypt("ws-a", "x").unwrap().starts_with("rq:v1:2:"));
        let (p, ok) = new.decrypt_batch("ws-a", &[sealed]).await.unwrap();
        assert_eq!((p[0].as_str(), ok[0]), ("hunter2 ü", true));
    }

    #[tokio::test]
    async fn bad_key_files() {
        for bad in [
            "",
            "# only a comment",
            "abc",
            "1:",
            &format!("a b:{}", key(1)),
        ] {
            assert!(envelope(bad).is_err(), "{bad:?}");
        }
        let twice = format!("1:{}\n1:{}", key(1), key(2));
        assert!(envelope(&twice).is_err());
        // The error never quotes the key.
        let err = envelope("aHVudGVyMg==").err().unwrap();
        assert!(!format!("{err:#}").contains("aHVudGVyMg"));
    }
}
