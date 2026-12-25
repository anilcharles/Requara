//! The variables a send uses (internal/api/requests.go: resolveVars), and where the changes its
//! scripts make to them are stored (applyScriptVars, applyCollectionVars).

use std::collections::{BTreeMap, HashMap};

use anyhow::{Result, anyhow};
use sqlx::{PgPool, Row};

use super::{AppState, collections::load_settings};
use crate::http::identify::Principal;
use crate::runner::spec::KV;
use crate::sandbox::types::Scopes;

/// The workspace's encryption key.
pub fn transit_key(ws: &str) -> String {
    format!("ws-{ws}")
}

/// What a send's variables are, each scope apart for scripts.
#[derive(Debug, Default)]
pub struct Resolved {
    pub env_id: String,
    pub env_name: String,
    pub global_id: String,
    /// What they resolve to: globals, then the collection's, then the environment's.
    pub vars: HashMap<String, String>,
    pub scopes: Scopes,
    /// The secret values, to mask.
    pub secrets: Vec<String>,
    /// Secrets that can't be decrypted: left out of vars, named here.
    pub unreadable: Vec<String>,
}

struct Stored {
    key: String,
    value: String,
    sealed: String,
    kind: String,
    global: bool,
}

/// Go's resolveVars: the chosen environment (else the caller's active one, else the first) and
/// every variable value, secrets decrypted.
pub async fn resolve_vars(
    s: &AppState,
    p: &Principal,
    env_id: &str,
    collection_vars: &[KV],
) -> Result<Resolved> {
    let mut out = Resolved::default();
    for v in collection_vars
        .iter()
        .filter(|v| v.enabled && !v.key.is_empty())
    {
        out.scopes.collection.insert(v.key.clone(), v.value.clone());
    }
    out.global_id = sqlx::query_scalar(
        "SELECT id::text FROM environments WHERE workspace_id=$1::uuid AND is_global ORDER BY sort LIMIT 1",
    )
    .bind(&p.workspace_id)
    .fetch_optional(&s.pool)
    .await
    .ok()
    .flatten()
    .unwrap_or_default();
    let wanted = if env_id.is_empty() {
        p.prefs
            .get("activeEnvironmentId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
    } else {
        env_id
    };
    if let Some(r) = sqlx::query(
        "SELECT id::text, name FROM environments WHERE workspace_id=$1::uuid AND NOT is_global
         ORDER BY (id::text = $2) DESC, sort LIMIT 1",
    )
    .bind(&p.workspace_id)
    .bind(wanted)
    .fetch_optional(&s.pool)
    .await?
    {
        out.env_id = r.get(0);
        out.env_name = r.get(1);
    }
    let mut all: Vec<Stored> = sqlx::query(
        "SELECT v.key, v.value, v.ciphertext, v.kind, e.is_global
         FROM env_vars v JOIN environments e ON e.id = v.env_id
         WHERE e.workspace_id=$1::uuid AND v.enabled AND (e.is_global OR e.id::text = $2)
         ORDER BY e.is_global DESC, v.sort",
    )
    .bind(&p.workspace_id)
    .bind(&out.env_id)
    .fetch_all(&s.pool)
    .await?
    .iter()
    .map(|r| Stored {
        key: r.get(0),
        value: r.get(1),
        sealed: r.get(2),
        kind: r.get(3),
        global: r.get(4),
    })
    .collect();

    let secret: Vec<usize> = (0..all.len())
        .filter(|&i| all[i].kind == "secret" && !all[i].sealed.is_empty())
        .collect();
    let mut skip = vec![false; all.len()];
    if !secret.is_empty() {
        let store = s
            .store
            .as_ref()
            .ok_or_else(|| anyhow!("no secrets provider to decrypt the secrets with"))?;
        let sealed: Vec<String> = secret.iter().map(|&i| all[i].sealed.clone()).collect();
        let (plain, ok) = store
            .decrypt_batch(&transit_key(&p.workspace_id), &sealed)
            .await?;
        for ((&i, plain), ok) in secret.iter().zip(plain).zip(ok) {
            if ok {
                all[i].value = plain.clone();
                out.secrets.push(plain);
            } else {
                skip[i] = true;
                out.unreadable.push(all[i].key.clone());
            }
        }
    }
    // Postman's order: the narrower scope wins. A secret that can't be read sets nothing, so a
    // wider scope's value stays.
    for (x, _) in all.into_iter().zip(skip).filter(|(_, skip)| !skip) {
        let scope = if x.global {
            &mut out.scopes.globals
        } else {
            &mut out.scopes.environment
        };
        scope.insert(x.key, x.value);
    }
    out.vars = crate::runner::pipeline::resolve_scopes(&out.scopes)
        .into_iter()
        .collect();
    Ok(out)
}

/// Go's undecryptableNote: tells the user which secrets a send went without. Why they can't be
/// read isn't known here, so it doesn't say.
pub fn undecryptable_note(names: &[String]) -> String {
    let (was, them) = if names.len() == 1 {
        ("it was", "it")
    } else {
        ("they were", "them")
    };
    format!(
        "Couldn't decrypt {}, so {was} left out. The secret store doesn't have this workspace's key, or the key it has can't read what is stored. Re-enter {them} in Environments.",
        names.join(", ")
    )
}

/// Go's globalsEnv: the workspace's Globals environment, made the first time a script sets a
/// global.
pub async fn globals_env(pool: &PgPool, ws: &str, known: &str) -> Result<String, sqlx::Error> {
    if !known.is_empty() {
        return Ok(known.to_string());
    }
    let made: Option<String> = sqlx::query_scalar(
        "INSERT INTO environments (workspace_id, name, color, is_global, sort)
         SELECT $1::uuid, 'Globals', '#BFBFBF', true, 1000
         WHERE NOT EXISTS (SELECT 1 FROM environments WHERE workspace_id=$1::uuid AND is_global)
         RETURNING id::text",
    )
    .bind(ws)
    .fetch_optional(pool)
    .await?;
    if let Some(id) = made {
        return Ok(id);
    }
    sqlx::query_scalar(
        "SELECT id::text FROM environments WHERE workspace_id=$1::uuid AND is_global ORDER BY sort LIMIT 1",
    )
    .bind(ws)
    .fetch_one(pool)
    .await
}

fn is_foreign_key_violation(e: &sqlx::Error) -> bool {
    e.as_database_error()
        .is_some_and(|d| d.code().as_deref() == Some("23503"))
}

/// Go's storeCollectionVars, without its audit row: stores pm.collectionVariables changes in the
/// collection's (or API's) variables. They are one JSON list, so the read, the change and the
/// write happen in one transaction that holds the row: two sends at the same time change it one
/// after the other, and neither loses the other's keys (#386). False when the collection was
/// deleted while the send ran: nothing is stored, and it is not an error.
pub async fn store_collection_vars(
    pool: &PgPool,
    ws: &str,
    id: &str,
    changes: &BTreeMap<String, String>,
) -> Result<bool> {
    let Some(c) = load_settings(pool, ws, id).await? else {
        return Ok(false);
    };
    let mut tx = pool.begin().await?;
    let is_api = c.kind == "api";
    if is_api {
        // An API's settings row may not exist yet. Make it first, so there is a row to lock; a
        // send making it at the same time waits here.
        let made = sqlx::query(
            "INSERT INTO collections (workspace_id, api_id, name, description, variables, auth, pre_script, post_script)
             VALUES ($1::uuid, $2::uuid, $3, $4, '[]', $5::text::jsonb, $6, $7)
             ON CONFLICT (api_id) DO NOTHING",
        )
        .bind(ws)
        .bind(&c.id)
        .bind(&c.name)
        .bind(&c.description)
        .bind(serde_json::to_string(&c.auth)?)
        .bind(&c.pre_script)
        .bind(&c.post_script)
        .execute(&mut *tx)
        .await;
        match made {
            Err(e) if is_foreign_key_violation(&e) => return Ok(false), // the API is gone
            r => r?,
        };
    }
    let row = sqlx::query(if is_api {
        "SELECT id::text, variables::text FROM collections WHERE workspace_id=$1::uuid AND api_id::text=$2 FOR UPDATE"
    } else {
        "SELECT id::text, variables::text FROM collections WHERE workspace_id=$1::uuid AND id::text=$2 FOR UPDATE"
    })
    .bind(ws)
    .bind(&c.id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Ok(false); // deleted after its settings were read
    };
    let mut vars: Vec<KV> = serde_json::from_str(&row.get::<String, _>(1)).unwrap_or_default();
    for (k, v) in changes {
        let mut found = false;
        for x in vars.iter_mut().filter(|x| x.key == *k) {
            x.value = v.clone();
            found = true;
        }
        if !found {
            vars.push(KV {
                key: k.clone(),
                value: v.clone(),
                enabled: true,
                ..Default::default()
            });
        }
    }
    sqlx::query(
        "UPDATE collections SET variables=$2::text::jsonb, updated_at=now() WHERE id=$1::uuid",
    )
    .bind(row.get::<String, _>(0))
    .bind(serde_json::to_string(&vars)?)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// Go's applyScriptVars: stores variables set by scripts in an environment, secrets encrypted
/// again. It stops at the first error; the names stored before it come back either way.
pub async fn apply_script_vars(
    s: &AppState,
    ws: &str,
    env_id: &str,
    changes: &BTreeMap<String, String>,
) -> (Vec<String>, Result<()>) {
    let mut applied = Vec::new();
    for (k, v) in changes {
        if let Err(e) = apply_one(s, ws, env_id, k, v).await {
            return (applied, Err(e));
        }
        applied.push(k.clone());
    }
    (applied, Ok(()))
}

async fn apply_one(s: &AppState, ws: &str, env_id: &str, k: &str, v: &str) -> Result<()> {
    let kind: Option<String> =
        sqlx::query_scalar("SELECT kind FROM env_vars WHERE env_id=$1::uuid AND key=$2")
            .bind(env_id)
            .bind(k)
            .fetch_optional(&s.pool)
            .await?;
    let sealed;
    let (sql, value) = match kind.as_deref() {
        None => (
            "INSERT INTO env_vars (env_id, key, value, kind, sort) VALUES ($1::uuid,$2,$3,'script', 1000)",
            v,
        ),
        Some("secret") => {
            let store = s
                .store
                .as_ref()
                .ok_or_else(|| anyhow!("no secrets provider to encrypt the secret with"))?;
            sealed = store.encrypt(&transit_key(ws), v).await?;
            (
                "UPDATE env_vars SET ciphertext=$3, updated_at=now() WHERE env_id=$1::uuid AND key=$2",
                sealed.as_str(),
            )
        }
        Some(_) => (
            "UPDATE env_vars SET value=$3, updated_at=now() WHERE env_id=$1::uuid AND key=$2",
            v,
        ),
    };
    sqlx::query(sql)
        .bind(env_id)
        .bind(k)
        .bind(value)
        .execute(&s.pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_names_the_secrets_and_agrees_in_number() {
        let one = undecryptable_note(&["a".into()]);
        assert!(one.starts_with("Couldn't decrypt a, so it was left out."));
        assert!(one.ends_with("Re-enter it in Environments."));
        let two = undecryptable_note(&["a".into(), "b".into()]);
        assert!(two.starts_with("Couldn't decrypt a, b, so they were left out."));
        assert!(two.ends_with("Re-enter them in Environments."));
    }
}
