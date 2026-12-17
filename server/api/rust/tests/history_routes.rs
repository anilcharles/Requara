//! The history and cookie routes (src/routes/history.rs, cookies.rs) against a real Postgres. The
//! answers are the bytes the Go server gives. Needs REQUARA_TEST_DATABASE_URL.

mod support;

use axum::http::StatusCode;
use support::setup;

const MCP: (&str, &str) = ("x-requara-client", "mcp");

/// Go's TestClearHistoryIsAudited.
#[tokio::test]
async fn clearing_history_is_audited_once_with_the_client_and_the_count() {
    let Some(e) = setup("histclear").await else {
        return;
    };
    let (ws, owner) = e.one_workspace().await;
    e.user("noah").await;
    e.join(&ws, "noah", "editor").await;
    let add = async |user: &str, n: usize| {
        for _ in 0..n {
            e.exec("INSERT INTO history (workspace_id, user_id, method, url) VALUES ($1::uuid, $2, 'GET', 'https://example.test/')", &[&ws, user]).await;
        }
    };
    let cleared = async |client: &str, entries: &str, want: i64| {
        e.audits(
            "action = 'history.cleared' AND actor_kind = 'user' AND actor_id = 'olivia' AND workspace_id::text = $1
             AND details->>'client' = $2 AND details->>'entries' = $3",
            &[&ws, client, entries],
            want,
        )
        .await;
    };
    let key = e.key("olivia").await;
    e.session("olivia", "browser-cookie").await;
    // Someone else's entry stays and is not counted.
    add("noah", 1).await;

    add("olivia", 2).await;
    let del = async |token: &str, headers: &[(&str, &str)]| {
        let (st, body) = e.raw(token, "DELETE", "/api/history", None, headers).await;
        assert_eq!((st, body.as_str()), (StatusCode::NO_CONTENT, ""));
    };
    del(&owner, &[]).await;
    cleared("desktop", "2", 1).await;
    assert_eq!(e.count("history", &[]).await, 1, "noah's entry stays");
    // Nothing left to clear still writes a row.
    del(&owner, &[]).await;
    cleared("desktop", "0", 1).await;

    add("olivia", 1).await;
    del(
        "",
        &[
            ("cookie", "requara_session=browser-cookie"),
            ("x-requested-with", "requara"),
        ],
    )
    .await;
    cleared("web", "1", 1).await;

    // Through MCP: one row in all, no second one for the call.
    add("olivia", 3).await;
    del(&key, &[MCP]).await;
    cleared("mcp", "3", 1).await;
    add("olivia", 1).await;
    del(&key, &[]).await;
    cleared("api", "1", 1).await;
    e.audits("true", &[], 5).await;
    e.done().await;
}

#[tokio::test]
async fn history_is_listed_filtered_and_read_as_go_writes_it() {
    let Some(e) = setup("histread").await else {
        return;
    };
    let (ws, owner) = e.one_workspace().await;
    let id = e
        .text(
            "INSERT INTO history (workspace_id, user_id, method, url, status, duration_ms, size_bytes, env_name, req_headers, res_headers, res_body, timeline, tests, created_at)
             VALUES ($1::uuid, 'olivia', 'GET', 'https://example.test/a?b=1&c=<2>', 200, 12, 5, 'Staging',
                     '[{\"key\":\"Accept\",\"value\":\"*/*\",\"enabled\":true}]', 'null', 'hello',
                     '[{\"name\":\"DNS\",\"startMs\":0,\"ms\":1.25},{\"name\":\"Wait\",\"startMs\":2,\"ms\":3}]',
                     '[{\"name\":\"ok\",\"pass\":true,\"ms\":0},{\"name\":\"no\",\"pass\":false,\"error\":\"x\",\"ms\":1}]', now() - interval '1 minute') RETURNING id::text",
            &[&ws],
        )
        .await;
    e.exec("INSERT INTO history (workspace_id, user_id, method, url, status, error) VALUES ($1::uuid, 'olivia', 'POST', 'https://other.test/', 0, 'refused')", &[&ws]).await;

    let methods = async |query: &str| {
        let (st, v) = e
            .call(&owner, "GET", &format!("/api/history{query}"), None)
            .await;
        assert_eq!(st, StatusCode::OK);
        v.as_array()
            .unwrap()
            .iter()
            .map(|i| i["method"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
            .join(",")
    };
    for (query, want) in [
        ("", "POST,GET"),
        ("?q=OTHER.test", "POST"),
        ("?q=%20200%20", "GET"),
        ("?method=get", "GET"),
        ("?status=2xx", "GET"),
        ("?status=error", "POST"),
        ("?env=Staging", "GET"),
        ("?env=Nowhere", ""),
    ] {
        assert_eq!(methods(query).await, want, "{query}");
    }

    let (st, body) = e
        .raw(&owner, "GET", &format!("/api/history/{id}"), None, &[])
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        body,
        concat!(
            r#"{"requestId":null,"result":{"status":200,"statusText":"OK","durationMs":12,"sizeBytes":5,"#,
            r#""requestHeaders":[{"key":"Accept","value":"*/*","enabled":true}],"requestBody":"","headers":null,"body":"hello","#,
            r#""truncated":false,"timeline":[{"name":"DNS","startMs":0,"ms":1.25},{"name":"Wait","startMs":2,"ms":3}],"#,
            r#""tests":[{"name":"ok","pass":true,"ms":0},{"name":"no","pass":false,"error":"x","ms":1}],"logs":null,"#,
            r#""url":"https://example.test/a?b=1\u0026c=\u003c2\u003e","method":"GET"}}"#,
            "\n"
        )
    );
    let (st, body) = e
        .raw(&owner, "GET", "/api/history/parity-sample", None, &[])
        .await;
    assert_eq!(
        (st, body.as_str()),
        (StatusCode::NOT_FOUND, "{\"error\":\"Not found\"}\n")
    );
    e.done().await;
}

/// Large bodies are in object storage: reading gets them, clearing deletes them.
#[tokio::test]
async fn a_large_body_comes_from_storage_and_leaves_it_with_the_entry() {
    let Some(e) = setup("histbody").await else {
        return;
    };
    let (ws, owner) = e.one_workspace().await;
    e.objects
        .lock()
        .unwrap()
        .insert("history/one".into(), b"big \xff body".to_vec());
    let insert = "INSERT INTO history (workspace_id, user_id, method, url, body_object) VALUES ($1::uuid, 'olivia', 'GET', 'https://example.test/', $2) RETURNING id::text";
    let id = e.text(insert, &[&ws, "history/one"]).await;
    let lost = e.text(insert, &[&ws, "history/lost"]).await;
    let (_, v) = e
        .call(&owner, "GET", &format!("/api/history/{id}"), None)
        .await;
    assert_eq!(
        v["result"]["body"],
        format!("big {} body", char::REPLACEMENT_CHARACTER)
    );
    // An object that is gone leaves the entry readable, without its body.
    let (st, v) = e
        .call(&owner, "GET", &format!("/api/history/{lost}"), None)
        .await;
    assert_eq!(
        (st, v["result"]["body"].as_str()),
        (StatusCode::OK, Some(""))
    );
    e.call(&owner, "DELETE", "/api/history", None).await;
    assert!(e.objects.lock().unwrap().is_empty());
    e.done().await;
}

/// MCP callers never see a secret of the workspace; nobody sees another workspace's entries.
#[tokio::test]
async fn history_stays_in_its_workspace_and_masks_secrets_for_mcp() {
    let Some(e) = setup("histmcp").await else {
        return;
    };
    let (ws, owner) = e.one_workspace().await;
    let env = e.text("INSERT INTO environments (workspace_id, name) VALUES ($1::uuid, 'Prod') RETURNING id::text", &[&ws]).await;
    e.exec(
        "INSERT INTO env_vars (env_id, key, kind, ciphertext) VALUES ($1::uuid, 'token', 'secret', $2)",
        &[&env, &support::seal("hunter2-secret")],
    )
    .await;
    let id = e.text("INSERT INTO history (workspace_id, user_id, method, url) VALUES ($1::uuid, 'olivia', 'GET', 'https://example.test/hunter2-secret') RETURNING id::text", &[&ws]).await;
    let key = e.key("olivia").await;
    let one = format!("/api/history/{id}");
    for path in ["/api/history", &one] {
        let (st, body) = e.raw(&key, "GET", path, None, &[MCP]).await;
        assert_eq!(st, StatusCode::OK, "{body}");
        assert!(
            body.contains("https://example.test/\u{2022}") && !body.contains("hunter2"),
            "{body}"
        );
        let (_, body) = e.raw(&owner, "GET", path, None, &[]).await;
        assert!(body.contains("hunter2-secret"), "{body}");
    }
    let other = e.workspace("Other").await;
    let mallory = e.user("mallory").await;
    e.join(&other, "mallory", "owner").await;
    let (st, _) = e.call(&mallory, "GET", &one, None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (_, v) = e.call(&mallory, "GET", "/api/history", None).await;
    assert_eq!(v, serde_json::json!([]));
    e.done().await;
}

#[tokio::test]
async fn cookies_are_listed_and_deleted_as_go_does() {
    let Some(e) = setup("cookies").await else {
        return;
    };
    let (ws, owner) = e.one_workspace().await;
    let (_, body) = e.raw(&owner, "GET", "/api/cookies", None, &[]).await;
    assert_eq!(body, "[]\n");
    let add = async |user: &str, domain: &str, name: &str, expires: &str| {
        e.exec("INSERT INTO cookies (workspace_id, user_id, domain, path, name, value, expires, secure) VALUES ($1::uuid, $2, $3, '/', $4, 'value-cookie', $5::text::timestamptz, true)", &[&ws, user, domain, name, expires]).await;
    };
    e.user("noah").await;
    e.join(&ws, "noah", "editor").await;
    add("noah", "a.test", "theirs", "2099-01-01T00:00:00Z").await;
    add("olivia", "a.test", "old", "2001-01-01T00:00:00Z").await;
    add("olivia", "a.test", "one", "2099-01-02T03:04:05.5Z").await;
    let (_, v) = e.call(&owner, "GET", "/api/cookies", None).await;
    let list = v.as_array().unwrap();
    assert_eq!(
        list.len(),
        1,
        "expired and other people's are left out: {v}"
    );
    assert_eq!(
        list[0].as_object().unwrap().keys().collect::<Vec<_>>(),
        ["domain", "path", "name", "value", "expires", "secure"],
        "httpOnly is left out when false"
    );
    let at = chrono::DateTime::parse_from_rfc3339(list[0]["expires"].as_str().unwrap()).unwrap();
    assert_eq!(at.to_utc().to_string(), "2099-01-02 03:04:05.500 UTC");

    add("olivia", "b.test", "two", "2099-01-02T03:04:05Z").await;
    add("olivia", "b.test", "three", "2099-01-02T03:04:05Z").await;
    let del = async |query: &str| {
        let (st, body) = e
            .raw(&owner, "DELETE", &format!("/api/cookies{query}"), None, &[])
            .await;
        assert_eq!((st, body.as_str()), (StatusCode::NO_CONTENT, ""));
    };
    del("?domain=b.test&path=/&name=two").await;
    e.audits(
        "action='cookies.deleted' AND target_type='cookie' AND target_label='two' AND workspace_id::text=$1
         AND details @> '{\"domain\":\"b.test\",\"path\":\"/\",\"name\":\"two\",\"count\":1}' AND NOT details ? 'all'",
        &[&ws],
        1,
    )
    .await;
    // Nothing matched: nothing is audited.
    del("?domain=nowhere.test").await;
    del("").await;
    e.audits(
        "action='cookies.deleted' AND details @> '{\"all\":true,\"count\":3}'",
        &[],
        1,
    )
    .await;
    e.audits("action='cookies.deleted'", &[], 2).await;
    e.audits("details::text LIKE '%value-cookie%'", &[], 0)
        .await;
    assert_eq!(e.count("cookies", &[]).await, 1, "noah's stays");
    e.done().await;
}
