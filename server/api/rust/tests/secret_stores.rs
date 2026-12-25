//! The secret providers that encrypt in the server: the wrapped data key, and moving between
//! providers. Needs REQUARA_TEST_DATABASE_URL.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use anyhow::{Result, bail};
use futures::future::BoxFuture;
use requara_server::secrets::envelope::{Envelope, Wrapper};
use requara_server::secrets::{Provider, Store, transfer};
use support::setup;

const PATH: &str = "requara/test/ask/anthropic";

/// A cloud key: it flips every bit, and refuses to unwrap while `locked`.
#[derive(Default)]
struct Cloud {
    locked: AtomicBool,
}

impl Wrapper for Cloud {
    fn wrap<'a>(&'a self, key: &'a [u8]) -> BoxFuture<'a, Result<(String, Vec<u8>)>> {
        Box::pin(async move { Ok(("kek".into(), key.iter().map(|b| !b).collect())) })
    }

    fn unwrap_key<'a>(&'a self, kek: &'a str, wrapped: &'a [u8]) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            if self.locked.load(SeqCst) || kek != "kek" {
                bail!("AccessDenied");
            }
            Ok(wrapped.iter().map(|b| !b).collect())
        })
    }
}

fn key_file(pool: &sqlx::PgPool) -> Store {
    // 32 zero bytes.
    let text = format!("1:{}=", "A".repeat(43));
    Store::Sealed(Envelope::from_key_file(pool.clone(), &text).unwrap())
}

async fn cloud(pool: &sqlx::PgPool) -> Store {
    let kms = Arc::new(Cloud::default());
    Store::Sealed(
        Envelope::wrapped(pool.clone(), Provider::Aws, kms)
            .await
            .unwrap(),
    )
}

#[tokio::test]
async fn a_cloud_key_that_can_not_unwrap_leaves_no_data_key() {
    let Some(env) = setup("stores_wrap").await else {
        return;
    };
    let kms = Arc::new(Cloud::default());
    kms.locked.store(true, SeqCst);
    let open = || Envelope::wrapped(env.pool.clone(), Provider::Aws, kms.clone());
    let err = open().await.err().unwrap();
    assert!(format!("{err:#}").contains("AccessDenied"), "{err:#}");
    assert_eq!(env.count("secret_data_keys", &[]).await, 0);
    kms.locked.store(false, SeqCst);
    let sealed = open().await.unwrap().encrypt("ws-a", "hunter2").unwrap();
    // The next start reads the same data key.
    assert!(open().await.unwrap().can_read("ws-a", &sealed));
    assert_eq!(env.count("secret_data_keys", &[]).await, 1);
    env.done().await;
}

#[tokio::test]
async fn moving_there_and_back_keeps_the_newest_ask_key() {
    let Some(env) = setup("stores_move").await else {
        return;
    };
    let bao = env.state.store.clone().unwrap();
    let kubernetes = key_file(&env.pool);
    let paths = [PATH.to_string()];
    let (ws, _) = env.one_workspace().await;
    let name = format!("ws-{ws}");
    let sealed = bao.encrypt(&name, "hunter2").await.unwrap();
    env.exec(
        "WITH e AS (INSERT INTO environments (workspace_id, name) VALUES ($1::uuid, 'Prod') RETURNING id)
         INSERT INTO env_vars (env_id, key, kind, ciphertext) SELECT id, 'token', 'secret', $2 FROM e",
        &[&ws, &sealed],
    )
    .await;
    bao.put_value(PATH, "first").await.unwrap();

    let moved = transfer::run(&env.pool, &bao, &kubernetes, &paths)
        .await
        .unwrap();
    assert_eq!((moved.secrets, moved.keys, moved.already), (1, 1, 0));
    let now = env.text("SELECT ciphertext FROM env_vars", &[]).await;
    assert!(kubernetes.can_read(&name, &now).await);
    // The old store no longer holds it, so a second run changes nothing.
    assert_eq!(bao.value(PATH).await.unwrap(), None);
    let again = transfer::run(&env.pool, &bao, &kubernetes, &paths)
        .await
        .unwrap();
    assert_eq!((again.secrets, again.keys, again.already), (0, 0, 2));

    // Two providers that both keep it in the database: the new one can still read it.
    kubernetes.put_value(PATH, "second").await.unwrap();
    let aws = cloud(&env.pool).await;
    transfer::run(&env.pool, &kubernetes, &aws, &paths)
        .await
        .unwrap();
    assert_eq!(aws.value(PATH).await.unwrap().as_deref(), Some("second"));

    // Back at the start, with the newest key and not the first one.
    transfer::run(&env.pool, &aws, &bao, &paths).await.unwrap();
    assert_eq!(bao.value(PATH).await.unwrap().as_deref(), Some("second"));
    assert_eq!(aws.value(PATH).await.unwrap(), None);
    let now = env.text("SELECT ciphertext FROM env_vars", &[]).await;
    assert!(bao.can_read(&name, &now).await);
    env.done().await;
}

/// Google Cloud's metadata server and KMS: "encrypts" by handing the key back.
async fn fake_google() -> String {
    use axum::{Json, Router, routing};
    use serde_json::{Value, json};
    let token = || async { Json(json!({ "access_token": "t", "expires_in": 3600 })) };
    let kms = |Json(v): Json<Value>| async move {
        Json(json!({ "ciphertext": v["plaintext"], "plaintext": v["ciphertext"] }))
    };
    let app = Router::new()
        .route(
            "/computeMetadata/v1/instance/service-accounts/default/token",
            routing::get(token),
        )
        .route("/v1/{*key}", routing::post(kms));
    support::serve(app).await
}

#[tokio::test]
async fn the_old_cloud_key_has_its_own_setting() {
    let Some(env) = setup("stores_from").await else {
        return;
    };
    let addr = fake_google().await;
    let old = "projects/p/locations/l/keyRings/r/cryptoKeys/old";
    let getenv = |k: &str| match k {
        "REQUARA_KMS_KEY" => Some("alias/new-at-aws".to_string()),
        "REQUARA_FROM_KMS_KEY" => Some(old.to_string()),
        "GCE_METADATA_HOST" => Some(addr.clone()),
        "REQUARA_GCP_KMS_ENDPOINT" => Some(format!("http://{addr}")),
        _ => None,
    };
    let from = transfer::source(Provider::Google, env.pool.clone(), &getenv)
        .await
        .unwrap();
    assert_eq!(from.provider(), Provider::Google);
    let kek = env.text("SELECT kek FROM secret_data_keys", &[]).await;
    assert_eq!(kek, old);
    env.done().await;
}
