//! The Rust seed against the fixtures the Go seed wrote (rust/fixtures/seed, made by
//! internal/seed/export_fixtures_test.go with -update). The catalog is compared
//! without a database; the seeded rows need REQUARA_TEST_DATABASE_URL (a role that
//! may CREATE DATABASE) and print a skip without it.

use std::sync::Mutex;

use anyhow::{Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures::future::BoxFuture;
use requara_server::{migrate, routes::sync_requests::SavedRequests, seed};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, PgPool};

const DEMO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/seed/demo.json");
const INPUT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/seed/input.json");

fn fixture(path: &str) -> Value {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).expect("fixture is JSON")
}

fn go_rows<'a>(demo: &'a Value, section: &str) -> &'a Vec<Value> {
    demo[section]
        .as_array()
        .unwrap_or_else(|| panic!("no section {section}"))
}

#[test]
fn catalog_matches_the_go_drafts() {
    let demo = fixture(DEMO);
    let catalog = seed::catalog().expect("catalog");
    assert_eq!(catalog.len(), go_rows(&demo, "apis").len());
    for api in catalog {
        let go = go_rows(&demo, "apis")
            .iter()
            .find(|a| a["slug"] == api.slug)
            .unwrap_or_else(|| panic!("no Go API {}", api.slug));
        assert_eq!(api.name, go["name"], "name of {}", api.slug);
        assert_eq!(api.status, go["status"], "status of {}", api.slug);
        assert_eq!(api.draft.root(), &go["draft_spec"], "draft of {}", api.slug);
        let go_published = go_rows(&demo, "api_versions")
            .iter()
            .find(|v| v["api"] == api.slug);
        match (&api.published, go_published) {
            (Some(p), Some(v)) => {
                assert_eq!(p.root(), &v["spec"], "published spec of {}", api.slug);
                assert_eq!(api.version, v["version"], "version of {}", api.slug);
            }
            (None, None) => {}
            _ => panic!("published versions differ for {}", api.slug),
        }
    }
}

/// Encrypts like the OpenBao stand-in of the Go tests: "vault:v1:" and base64.
struct Sealer;

impl seed::Encrypter for Sealer {
    fn encrypt<'a>(&'a self, _key: &'a str, plaintext: &'a str) -> BoxFuture<'a, Result<String>> {
        Box::pin(async move { Ok(format!("vault:v1:{}", STANDARD.encode(plaintext))) })
    }
}

/// Stands in for the real syncer (SavedRequests) where the saved requests don't matter: one saved request for the shipment creation,
/// which the seed then fills in. It records the calls it got.
#[derive(Default)]
struct OneRequest {
    calls: Mutex<Vec<String>>,
}

impl seed::Syncer for OneRequest {
    fn sync<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        ws: &'a str,
        api_id: &'a str,
        _doc: &'a Value,
        url_prefix: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.calls.lock().unwrap().push(url_prefix.to_string());
            if url_prefix != "{{base_url}}" {
                return Ok(());
            }
            sqlx::query("INSERT INTO requests (workspace_id, api_id, operation_key, method, name, url) VALUES ($1::uuid, $2::uuid, 'POST /v2/shipments', 'POST', 'Create a shipment', '{{base_url}}/v2/shipments')")
                .bind(ws)
                .bind(api_id)
                .execute(conn)
                .await?;
            Ok(())
        })
    }
}

struct Failing;

impl seed::Syncer for Failing {
    fn sync<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a str,
        _: &'a str,
        _: &'a Value,
        _: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { bail!("sync failed") })
    }
}

/// A fresh, migrated database on the test server, or None without one.
async fn fresh_db(name: &str) -> Option<PgPool> {
    let base = requara_server::testdb::url()?;
    let db_name = format!("requara_rs_seed_{name}_{}", std::process::id());
    let mut admin_url = url::Url::parse(&base).expect("REQUARA_TEST_DATABASE_URL");
    admin_url.set_path("/postgres");
    let mut admin = PgConnection::connect(admin_url.as_str())
        .await
        .expect("connect");
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"
    )))
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE DATABASE \"{db_name}\""
    )))
    .execute(&mut admin)
    .await
    .unwrap();
    let _ = admin.close().await;
    let mut url = url::Url::parse(&base).unwrap();
    url.set_path(&format!("/{db_name}"));
    let pool = PgPool::connect(url.as_str()).await.unwrap();
    migrate::up(&pool, &migrate::embedded().unwrap())
        .await
        .unwrap();
    Some(pool)
}

/// The tables the Go export writes, as the export query does: to_jsonb minus the ids.
async fn dump(pool: &PgPool, select: &str) -> Vec<Value> {
    let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT j::text FROM ({select}) AS t(j)"
    )))
    .fetch_all(pool)
    .await
    .unwrap();
    rows.into_iter()
        .map(|t| {
            let mut v: Value = serde_json::from_str(&t).unwrap();
            if let Some(m) = v.as_object_mut() {
                m.retain(|k, _| {
                    !matches!(k.as_str(), "id" | "workspace_id" | "api_id" | "env_id")
                        && !k.ends_with("_at")
                });
            }
            v
        })
        .collect()
}

async fn seeded_sections(pool: &PgPool) -> Value {
    json!({
        "workspaces": dump(pool, "SELECT to_jsonb(w) FROM workspaces w ORDER BY w.slug").await,
        "invites": dump(pool, "SELECT to_jsonb(i) || jsonb_build_object('workspace', w.slug) FROM invites i JOIN workspaces w ON w.id = i.workspace_id ORDER BY i.email").await,
        "apis": dump(pool, "SELECT to_jsonb(a) - 'source_url' - 'source_spec' FROM apis a ORDER BY a.slug").await,
        "api_versions": dump(pool, "SELECT (to_jsonb(v) - 'source_spec') || jsonb_build_object('api', a.slug) FROM api_versions v JOIN apis a ON a.id = v.api_id ORDER BY a.slug, v.version").await,
        "mock_servers": dump(pool, "SELECT to_jsonb(m) || jsonb_build_object('api', a.slug) FROM mock_servers m LEFT JOIN apis a ON a.id = m.api_id ORDER BY m.slug").await,
        "environments": dump(pool, "SELECT to_jsonb(e) FROM environments e ORDER BY e.sort").await,
        "env_vars": dump(pool, "SELECT to_jsonb(v) || jsonb_build_object('env', e.name) FROM env_vars v JOIN environments e ON e.id = v.env_id ORDER BY e.sort, v.sort").await,
    })
}

fn owners() -> Vec<String> {
    let input = fixture(INPUT);
    input["owners"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o.as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn seeds_the_rows_the_go_seed_writes() {
    let Some(pool) = fresh_db("rows").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let input = fixture(INPUT);
    let public_url = input["public_url"].as_str().unwrap();
    seed::run(
        &pool,
        &Sealer,
        public_url,
        &owners(),
        &OneRequest::default(),
    )
    .await
    .unwrap();
    seed::invite(&pool, &["Dana@Fieldline.example".to_string()])
        .await
        .unwrap();

    let got = seeded_sections(&pool).await;
    let demo = fixture(DEMO);
    for section in [
        "workspaces",
        "invites",
        "apis",
        "api_versions",
        "mock_servers",
        "environments",
        "env_vars",
    ] {
        assert_eq!(got[section], demo[section], "section {section}");
    }
    // Only the Go syncer's saved requests are out of scope here; the shipment
    // creation request the seed fills in must match.
    let want: Vec<&Value> = go_rows(&demo, "requests")
        .iter()
        .filter(|r| r["operation_key"] == "POST /v2/shipments" && r["api"] == "shipments-api")
        .collect();
    let have: Vec<Value> = dump(&pool, "SELECT to_jsonb(r) || jsonb_build_object('api', a.slug) FROM requests r JOIN apis a ON a.id = r.api_id WHERE r.operation_key = 'POST /v2/shipments'").await;
    assert_eq!(have.len(), 1);
    for key in [
        "headers",
        "params",
        "body",
        "body_mode",
        "post_script",
        "sort",
        "api",
        "operation_key",
    ] {
        assert_eq!(have[0][key], want[0][key], "request field {key}");
    }
}

/// Every saved request of the demo, with the syncer the server uses.
#[tokio::test]
async fn the_saved_requests_are_the_ones_the_go_seed_writes() {
    let Some(pool) = fresh_db("saved").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let input = fixture(INPUT);
    let public_url = input["public_url"].as_str().unwrap();
    seed::run(&pool, &Sealer, public_url, &owners(), &SavedRequests)
        .await
        .unwrap();
    let have = dump(&pool, "SELECT to_jsonb(r) || jsonb_build_object('api', a.slug) FROM requests r JOIN apis a ON a.id = r.api_id ORDER BY a.slug, r.operation_key").await;
    let demo = fixture(DEMO);
    let want = go_rows(&demo, "requests");
    assert_eq!(have.len(), want.len());
    for (h, w) in have.iter().zip(want) {
        assert_eq!(h, w, "{} {}", w["api"], w["operation_key"]);
    }
}

#[tokio::test]
async fn running_twice_does_not_duplicate() {
    let Some(pool) = fresh_db("twice").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    seed::run(
        &pool,
        &Sealer,
        "http://requara.test",
        &[],
        &OneRequest::default(),
    )
    .await
    .unwrap();
    let first = seeded_sections(&pool).await;
    sqlx::query("UPDATE workspaces SET name = 'Renamed' WHERE slug = $1")
        .bind(seed::SLUG)
        .execute(&pool)
        .await
        .unwrap();
    seed::run(
        &pool,
        &Sealer,
        "http://requara.test",
        &[],
        &OneRequest::default(),
    )
    .await
    .unwrap();
    let second = seeded_sections(&pool).await;
    assert_eq!(first["apis"], second["apis"]);
    assert_eq!(first["env_vars"], second["env_vars"]);
    assert_eq!(second["workspaces"][0]["name"], "Renamed");
}

#[tokio::test]
async fn a_failing_sync_leaves_nothing_behind() {
    let Some(pool) = fresh_db("rollback").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    assert!(
        seed::run(&pool, &Sealer, "http://requara.test", &[], &Failing)
            .await
            .is_err()
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM workspaces")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn an_encryption_failure_leaves_nothing_behind() {
    let Some(pool) = fresh_db("sealfail").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    struct Refusing;
    impl seed::Encrypter for Refusing {
        fn encrypt<'a>(&'a self, _: &'a str, _: &'a str) -> BoxFuture<'a, Result<String>> {
            Box::pin(async { bail!("transit refused") })
        }
    }
    assert!(
        seed::run(
            &pool,
            &Refusing,
            "http://requara.test",
            &[],
            &OneRequest::default()
        )
        .await
        .is_err()
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM apis")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
    // Once encryption works again, the next start seeds everything.
    seed::run(
        &pool,
        &Sealer,
        "http://requara.test",
        &[],
        &OneRequest::default(),
    )
    .await
    .unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM apis")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 6);
}

// An old demo ("acme-payments") is left alone and no second demo is made.
#[tokio::test]
async fn the_old_demo_is_left_alone() {
    let Some(pool) = fresh_db("legacy").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    sqlx::query("INSERT INTO workspaces (name, slug, auto_join) VALUES ('Acme Payments', 'acme-payments', true)")
        .execute(&pool)
        .await
        .unwrap();
    seed::run(
        &pool,
        &Sealer,
        "http://requara.test",
        &[],
        &OneRequest::default(),
    )
    .await
    .unwrap();
    let apis: i64 = sqlx::query_scalar("SELECT count(*) FROM apis")
        .fetch_one(&pool)
        .await
        .unwrap();
    let ws: i64 = sqlx::query_scalar("SELECT count(*) FROM workspaces")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!((ws, apis), (1, 0));
}

// Invite adds people once, leaves out members, and does nothing before the demo exists.
#[tokio::test]
async fn invite_adds_people_to_the_demo_once() {
    let Some(pool) = fresh_db("invite").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let invites = |pool: PgPool| async move {
        let rows: Vec<String> = sqlx::query_scalar("SELECT i.email || ':' || i.role FROM invites i JOIN workspaces w ON w.id = i.workspace_id WHERE w.slug = $1 ORDER BY 1")
            .bind(seed::SLUG)
            .fetch_all(&pool)
            .await
            .unwrap();
        rows.join(",")
    };
    seed::invite(&pool, &["dana@fieldline.example".to_string()])
        .await
        .unwrap();
    seed::run(
        &pool,
        &Sealer,
        "http://requara.test",
        &[],
        &OneRequest::default(),
    )
    .await
    .unwrap();
    assert_eq!(invites(pool.clone()).await, "");

    sqlx::query("INSERT INTO users (id, username, email, name) VALUES ('sam', 'sam', 'sam@fieldline.example', 'Sam')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO members (workspace_id, user_id, role) SELECT id, 'sam', 'editor' FROM workspaces WHERE slug = $1")
        .bind(seed::SLUG)
        .execute(&pool)
        .await
        .unwrap();
    let emails = [
        "Dana@Fieldline.example".to_string(),
        "SAM@fieldline.example".to_string(),
    ];
    for _ in 0..2 {
        seed::invite(&pool, &emails).await.unwrap();
    }
    assert_eq!(invites(pool.clone()).await, "dana@fieldline.example:owner");
    seed::invite(&pool, &[]).await.unwrap();
}
