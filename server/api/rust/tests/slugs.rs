//! The slugs of new mock servers, APIs and workspaces (src/routes/slug.rs) against a real Postgres:
//! issue #1107. Needs REQUARA_TEST_DATABASE_URL.

mod support;

use axum::http::StatusCode;
use serde_json::{Value, json};
use support::{Env, setup};

/// What is made: its table, where it is made and what the body needs beside the name.
struct Kind {
    table: &'static str,
    path: &'static str,
    more: Value,
    fallback: &'static str,
}

impl Kind {
    /// Creates one and returns its slug.
    async fn make(&self, e: &Env, owner: &str, name: &str) -> String {
        let mut body = self.more.clone();
        body["name"] = json!(name);
        let (st, v) = e.call(owner, "POST", self.path, Some(body)).await;
        assert_eq!(st, StatusCode::CREATED, "{} {name}: {v}", self.table);
        let sql = format!("SELECT slug FROM {} WHERE id::text=$1", self.table);
        e.text(&sql, &[v["id"].as_str().unwrap()]).await
    }
}

#[tokio::test]
async fn creating_works_after_a_delete_at_the_same_moment_and_without_latin_letters() {
    let Some(e) = setup("slugs").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let new_api = json!({"name": "Base"});
    let (_, api) = e.call(&owner, "POST", "/api/apis", Some(new_api)).await;
    let kind = |table, path, more, fallback| Kind {
        table,
        path,
        more,
        fallback,
    };
    for k in [
        kind(
            "mock_servers",
            "/api/mocks",
            json!({"apiId": api["id"]}),
            "mock",
        ),
        kind("apis", "/api/apis", json!({}), "api"),
        kind("workspaces", "/api/workspaces", json!({}), "workspace"),
    ] {
        for want in ["users", "users-2", "users-3"] {
            assert_eq!(k.make(&e, &owner, "Users").await, want, "{}", k.table);
        }
        // One in the middle goes; the others keep their addresses.
        let gone = format!("DELETE FROM {} WHERE slug='users-2'", k.table);
        e.exec(&gone, &[]).await;
        for want in ["users-2", "users-4"] {
            assert_eq!(k.make(&e, &owner, "Users").await, want, "{}", k.table);
        }
        // Another name that begins the same doesn't count.
        assert_eq!(k.make(&e, &owner, "Users 2").await, "users-2-2");
        assert_eq!(k.make(&e, &owner, "User").await, "user");

        assert_eq!(k.make(&e, &owner, "支付接口").await, k.fallback);
        let second = format!("{}-2", k.fallback);
        assert_eq!(k.make(&e, &owner, "!!!").await, second);

        let many = (0..12).map(|_| k.make(&e, &owner, "Same"));
        let mut slugs = futures::future::join_all(many).await;
        slugs.sort();
        slugs.dedup();
        assert_eq!(slugs.len(), 12, "{}: {slugs:?}", k.table);
    }
    e.done().await;
}
