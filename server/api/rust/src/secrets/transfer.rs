//! `requara-server migrate-secrets`: moves what is saved from one secrets provider to another.
//! The server's settings name the new provider, and REQUARA_SECRETS_FROM the old one. It can be
//! run again: what the new provider already reads is left as it is, and a value is only replaced
//! if nobody changed it in the meantime.

use std::sync::Arc;

use anyhow::{Context, Result};
use sqlx::{PgPool, Row};

use super::{Provider, Store};

/// The old provider's store. OpenBao and Vault read REQUARA_FROM_BAO_ADDR, _ROLE_ID and
/// _SECRET_ID, else the BAO_ settings; the others read the same settings as when they were in
/// use.
pub async fn source(
    from: Provider,
    pool: PgPool,
    getenv: &dyn Fn(&str) -> Option<String>,
) -> Result<Store> {
    if !from.is_bao() {
        return Store::sealed(from, pool, getenv).await;
    }
    let get = |k: &str| getenv(k).filter(|v| !v.is_empty());
    let addr = get("REQUARA_FROM_BAO_ADDR").unwrap_or_else(crate::config::bao_addr);
    let (role_id, secret_id) = match (
        get("REQUARA_FROM_BAO_ROLE_ID"),
        get("REQUARA_FROM_BAO_SECRET_ID"),
    ) {
        (Some(r), Some(s)) => (r, s),
        _ => crate::bao::credentials()?,
    };
    let client = crate::bao::Client::login(&addr, &role_id, &secret_id).await?;
    Ok(Store::Bao(Arc::new(client), from))
}

/// What a run did.
#[derive(Debug, Default, PartialEq)]
pub struct Moved {
    pub secrets: usize,
    pub keys: usize,
    /// Already in the new provider.
    pub already: usize,
    /// Secrets neither provider can read, by workspace and name. They are left as they are.
    pub unreadable: Vec<String>,
}

/// Environment secrets, then the Ask Requara keys at `key_paths`.
pub async fn run(pool: &PgPool, from: &Store, to: &Store, key_paths: &[String]) -> Result<Moved> {
    let mut moved = Moved::default();
    let rows = sqlx::query(
        "SELECT v.id::text, v.key, v.ciphertext, e.workspace_id::text
         FROM env_vars v JOIN environments e ON e.id = v.env_id
         WHERE v.kind = 'secret' AND v.ciphertext <> '' ORDER BY e.workspace_id, v.id",
    )
    .fetch_all(pool)
    .await?;
    for row in rows {
        let (id, name, sealed, ws): (String, String, String, String) =
            (row.get(0), row.get(1), row.get(2), row.get(3));
        let key = format!("ws-{ws}");
        let one = std::slice::from_ref(&sealed);
        // The new provider first: the old one refuses ciphertext that isn't its own. An error
        // here means the same, and a provider that is down fails at encrypt below.
        if to.decrypt_batch(&key, one).await.is_ok_and(|(_, ok)| ok[0]) {
            moved.already += 1;
            continue;
        }
        let (plain, ok) = from
            .decrypt_batch(&key, one)
            .await
            .with_context(|| format!("decrypt {name} with {}", from.name()))?;
        if !ok[0] {
            moved.unreadable.push(format!("{name} in workspace {ws}"));
            continue;
        }
        let new = to
            .encrypt(&key, &plain[0])
            .await
            .with_context(|| format!("encrypt with {}", to.name()))?;
        let done = sqlx::query(
            "UPDATE env_vars SET ciphertext = $1 WHERE id::text = $2 AND ciphertext = $3",
        )
        .bind(&new)
        .bind(&id)
        .bind(&sealed)
        .execute(pool)
        .await?;
        moved.secrets += done.rows_affected() as usize;
    }
    for path in key_paths {
        // The old provider may no longer hold what an earlier run already moved.
        if let Ok(Some(_)) = to.value(path).await {
            moved.already += 1;
            continue;
        }
        let value = from
            .value(path)
            .await
            .with_context(|| format!("read {path} from {}", from.name()))?;
        if let Some(v) = value {
            to.put_value(path, &v)
                .await
                .with_context(|| format!("write {path} to {}", to.name()))?;
            moved.keys += 1;
        }
    }
    Ok(moved)
}
