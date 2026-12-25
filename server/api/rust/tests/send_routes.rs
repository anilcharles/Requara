//! Sending requests, running collections and running monitors (src/routes/send.rs, runs.rs,
//! variables.rs, monitors.rs) against a real Postgres, a fake OpenBao and a target on localhost:
//! Go's requests_test.go, audit_send_test.go, echomask_test.go, mcp_test.go,
//! collection_vars_race_test.go and monitors_test.go. Needs REQUARA_TEST_DATABASE_URL.

mod support;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, atomic::Ordering};

use axum::{
    Router,
    body::Bytes,
    http::{HeaderMap, StatusCode, Uri},
    response::IntoResponse,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use requara_server::jobs::monitor_runs::{LONGEST, MonitorRuns};
use requara_server::routes::{monitors::run_due_monitors, variables::store_collection_vars};
use serde_json::{Value, json};
use support::{Env, setup};

const MCP: (&str, &str) = ("x-requara-client", "mcp");
const MASK: &str = "••••••••";

/// One call a target got: path and query, Authorization, Cookie and the body's length.
type Call = (String, String, String, usize);

/// What a target got.
#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Vec<Call>>>);

impl Seen {
    fn last(&self) -> Call {
        self.0.lock().unwrap().last().unwrap().clone()
    }
}

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

/// A target that answers {"ok":true}; with ?set=v it sets the cookie "session", and under /echo
/// it answers with what it got.
async fn target() -> (String, Seen) {
    let seen = Seen::default();
    let log = seen.clone();
    let app = Router::new()
        .fallback(move |uri: Uri, h: HeaderMap, body: Bytes| async move {
            let get = |k: &str| {
                h.get(k)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string()
            };
            let uri = uri.to_string();
            let auth = get("authorization");
            log.0
                .lock()
                .unwrap()
                .push((uri.clone(), auth.clone(), get("cookie"), body.len()));
            if uri.starts_with("/echo") {
                let text = format!("{uri} {} {}", get("x-key"), String::from_utf8_lossy(&body));
                return ([("x-echo", auth)], text).into_response();
            }
            if let Some((_, hexed)) = uri.split_once("/bytes?") {
                let latin = axum::http::HeaderValue::from_bytes(b"caf\xe9").unwrap();
                return ([("x-latin", latin)], hex::decode(hexed).unwrap()).into_response();
            }
            if let Some((_, v)) = uri.split_once("?set=") {
                return ([("set-cookie", format!("session={v}; Path=/"))], "").into_response();
            }
            ([("content-type", "application/json")], r#"{"ok":true}"#).into_response()
        })
        .layer(axum::extract::DefaultBodyLimit::disable());
    (serve(app).await, seen)
}

/// A call that must give status; its answer as JSON.
async fn ok(e: &Env, token: &str, method: &str, path: &str, body: Value, status: u16) -> Value {
    let body = (!body.is_null()).then_some(body);
    let (st, v) = e.call(token, method, path, body).await;
    assert_eq!(st.as_u16(), status, "{method} {path}: {v}");
    v
}

async fn made(e: &Env, token: &str, path: &str, body: Value) -> String {
    let v = ok(e, token, "POST", path, body, 201).await;
    v["id"].as_str().unwrap().to_string()
}

async fn collection(e: &Env, token: &str) -> String {
    made(e, token, "/api/collections", json!({"name": "C"})).await
}

async fn request(e: &Env, token: &str, body: Value) -> String {
    made(e, token, "/api/requests", body).await
}

/// The environment Staging with these variables.
async fn environment(e: &Env, token: &str, vars: Value) -> String {
    let id = made(e, token, "/api/environments", json!({"name": "Staging"})).await;
    let path = format!("/api/environments/{id}/variables");
    ok(e, token, "PUT", &path, vars, 200).await;
    id
}

async fn send(e: &Env, token: &str, id: &str, body: Value) -> Value {
    let path = format!("/api/requests/{id}/send");
    ok(e, token, "POST", &path, body, 200).await
}

fn secret(key: &str, value: &str) -> Value {
    json!({"key": key, "value": value, "kind": "secret", "enabled": true})
}

/// Go's TestSendRequest.
#[tokio::test]
async fn a_send_uses_its_environment_and_leaves_history_without_the_secret() {
    let Some(e) = setup("send").await else { return };
    let (ws, owner) = e.one_workspace().await;
    let (url, seen) = target().await;
    let vars = json!([{"key": "base_url", "value": url, "enabled": true}, secret("secret_key", "tok-aaaaaaaa")]);
    environment(&e, &owner, vars).await;
    let doc = json!({"name": "List users", "url": "{{base_url}}/v1/users",
        "params": [{"key": "limit", "value": "20", "enabled": true}, {"key": "off", "value": "1", "enabled": false}],
        "auth": {"type": "bearer", "token": "{{secret_key}}"}});
    let id = request(&e, &owner, doc).await;
    let path = format!("/api/requests/{id}/send");
    let (st, raw) = e.raw(&owner, "POST", &path, None, &[]).await;
    assert_eq!(st, StatusCode::OK, "{raw}");
    assert!(
        raw.starts_with("{\"environment\":\"Staging\",\"historyId\":\"")
            && raw.contains("\",\"result\":{\"status\":200,\"statusText\":\"OK\",")
            && raw.ends_with("}\n"),
        "{raw}"
    );
    assert!(!raw.contains("tok-aaaaaaaa"), "{raw}");
    let out: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(out["result"]["body"], r#"{"ok":true}"#);
    assert_eq!(seen.last().0, "/v1/users?limit=20");
    assert_eq!(seen.last().1, "Bearer tok-aaaaaaaa");
    let hid = out["historyId"].as_str().unwrap();
    let stored = e
        .text(
            "SELECT to_jsonb(h)::text FROM history h WHERE id::text=$1 AND workspace_id::text=$2",
            &[hid, &ws],
        )
        .await;
    assert!(
        stored.contains(MASK) && !stored.contains("tok-aaaaaaaa"),
        "{stored}"
    );

    // An unsaved draft is what gets sent, and it changes nothing stored.
    let draft = json!({"draft": {"name": "List users", "method": "get", "url": format!("{url}/draft"), "auth": {"type": "none"}}});
    send(&e, &owner, &id, draft).await;
    assert_eq!(
        (seen.last().0.as_str(), seen.last().1.as_str()),
        ("/draft", "")
    );
    let saved = format!("/api/requests/{id}");
    let again = ok(&e, &owner, "GET", &saved, Value::Null, 200).await;
    assert_eq!(again["url"], "{{base_url}}/v1/users");
    assert_eq!(e.count("history", &[]).await, 2);

    let missing = "/api/requests/00000000-0000-0000-0000-000000000000/send";
    let v = ok(&e, &owner, "POST", missing, Value::Null, 404).await;
    assert_eq!(v, json!({"error": "Request not found"}));
    ok(&e, &owner, "POST", &path, json!({"data": 3}), 400).await;

    // With History off nothing is kept, and the answer has no id.
    e.exec("INSERT INTO instance_settings (key, value) VALUES ('settings', '{\"historyEnabled\": false}') ON CONFLICT (key) DO UPDATE SET value = excluded.value", &[]).await;
    assert_eq!(
        send(&e, &owner, &id, Value::Null).await["historyId"],
        json!("")
    );
    assert_eq!(e.count("history", &[]).await, 2);
    e.done().await;
}

/// Go's TestSendLeavesOutASecretItCannotDecrypt, and "don't save responses".
#[tokio::test]
async fn a_secret_that_cannot_be_read_is_left_out_and_named() {
    let Some(e) = setup("unreadable").await else {
        return;
    };
    let (ws, owner) = e.one_workspace().await;
    let (url, seen) = target().await;
    environment(&e, &owner, json!([secret("tok", "tok-aaaaaaaa")])).await;
    let doc = json!({"url": format!("{url}/x"), "auth": {"type": "bearer", "token": "{{tok}}"}});
    let id = request(&e, &owner, doc).await;
    e.lost_keys.lock().unwrap().insert(format!("ws-{ws}"));
    e.exec(
        "UPDATE users SET prefs = prefs || '{\"saveResponses\": false}'",
        &[],
    )
    .await;
    let out = send(&e, &owner, &id, Value::Null).await;
    let note = out["result"]["scriptError"].as_str().unwrap();
    assert!(
        note.starts_with("Couldn't decrypt tok, so it was left out."),
        "{note}"
    );
    assert!(!seen.last().1.contains("tok-aaaaaaaa"));
    // The answer has the body; History does not keep it.
    assert_eq!(out["result"]["body"], r#"{"ok":true}"#);
    assert_eq!(e.text("SELECT res_body FROM history", &[]).await, "");
    e.done().await;
}

/// Go's TestSendDecryptsASecretInANewWorkspaceAfterTheTokenIsRefused (issue #307): in a
/// workspace made after the server signed in to OpenBao, a secret saved and then sent after
/// OpenBao stopped honouring the token is decrypted and used, not a 500.
#[tokio::test]
async fn a_secret_is_decrypted_after_openbao_refuses_the_token() {
    let Some(e) = setup("bao_token").await else {
        return;
    };
    let owner = e.user("olivia").await;
    e.bao.revoke_tokens();
    let ws = e.workspace("Created later").await;
    e.join(&ws, "olivia", "owner").await;
    let (url, seen) = target().await;
    environment(&e, &owner, json!([secret("api_token", "tok-aaaaaaaa")])).await;
    let doc =
        json!({"url": format!("{url}/x"), "auth": {"type": "bearer", "token": "{{api_token}}"}});
    let id = request(&e, &owner, doc).await;

    e.bao.revoke_tokens();
    let out = send(&e, &owner, &id, Value::Null).await;
    assert_eq!(out["result"]["status"], 200, "{out}");
    assert_eq!(
        out["result"]["scriptError"].as_str().unwrap_or(""),
        "",
        "{out}"
    );
    assert_eq!(seen.0.lock().unwrap().len(), 1);
    assert_eq!(seen.last().1, "Bearer tok-aaaaaaaa");
    assert!(
        e.bao.has_key(&format!("ws-{ws}")),
        "no Transit key for {ws}"
    );
    e.done().await;
}

/// What a collection gives its requests: variables, auth and scripts.
#[tokio::test]
async fn a_request_inherits_from_its_collection_and_large_bodies_go_to_storage() {
    let Some(e) = setup("inherit").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let (url, seen) = target().await;
    environment(&e, &owner, json!([])).await;
    let c = collection(&e, &owner).await;
    let settings = json!({
        "variables": [{"key": "who", "value": "col", "enabled": true}, {"key": "off", "value": "never", "enabled": false}],
        "auth": {"type": "bearer", "token": "from-{{who}}"},
        "preScript": "pm.collectionVariables.set('step', 'one')",
        "postScript": "const a = 1; pm.test('collection', () => {})"});
    let path = format!("/api/collections/{c}/settings");
    ok(&e, &owner, "PUT", &path, settings, 200).await;
    let doc = json!({"collectionId": c, "method": "POST", "url": format!("{url}/echo/{{{{who}}}}/{{{{step}}}}/{{{{off}}}}"),
        "bodyMode": "raw", "body": "b".repeat(70_000), "postScript": "const a = 2; pm.test('request', () => {})"});
    let id = request(&e, &owner, doc).await;
    let out = send(&e, &owner, &id, json!({"data": {"who": "row"}})).await;
    let tests: Vec<_> = out["result"]["tests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(tests, ["collection", "request"]);
    // Iteration data wins over the collection's value; a disabled variable is no variable.
    let (uri, auth, ..) = seen.last();
    assert!(
        uri.starts_with("/echo/row/one/") && !uri.contains("never"),
        "{uri}"
    );
    assert_eq!(auth, "Bearer from-row");
    let hid = out["historyId"].as_str().unwrap();
    let object = format!("history/{hid}");
    let stored = e
        .text("SELECT res_body || body_object FROM history", &[])
        .await;
    assert_eq!(stored, object);
    let kept = e.objects.lock().unwrap().get(&object).cloned().unwrap();
    assert_eq!(out["result"]["body"], String::from_utf8(kept).unwrap());
    let path = format!("/api/history/{hid}");
    let shown = ok(&e, &owner, "GET", &path, Value::Null, 200).await;
    assert_eq!(shown["result"]["body"], out["result"]["body"]);
    assert_eq!(shown["requestId"], json!(id));
    e.done().await;
}

/// Go's TestRequestTakesAFileOfExactlyTenMB, for the draft of a send.
#[tokio::test]
async fn a_draft_takes_ten_megabytes_of_files_and_no_more() {
    let Some(e) = setup("tenmb").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let (url, seen) = target().await;
    let id = request(&e, &owner, json!({"name": "x"})).await;
    let path = format!("/api/requests/{id}/send");
    let draft = |n: usize| {
        let file = json!({"name": "f", "data": STANDARD.encode(vec![0; n])});
        json!({"draft": {"method": "POST", "url": format!("{url}/upload"), "bodyMode": "binary", "bodyFile": file}})
    };
    let out = send(&e, &owner, &id, draft(10 << 20)).await;
    assert_eq!(out["result"]["status"], 200, "{}", out["result"]["error"]);
    assert_eq!(seen.last().3, 10 << 20);
    for (body, error) in [
        (
            draft((10 << 20) + 1),
            "Files in a request can be up to 10 MB in total",
        ),
        (
            json!({"draft": {"body": "A".repeat(16 << 20)}}),
            "The request is too large: it can be up to 16 MB",
        ),
    ] {
        let v = ok(&e, &owner, "POST", &path, body, 413).await;
        assert_eq!(v["error"], error);
    }
    assert_eq!(
        e.count("history", &[]).await,
        1,
        "refused sends are not run"
    );
    e.done().await;
}

/// Go's TestSendWhoseRequestIsDeletedMidSend.
#[tokio::test]
async fn a_request_deleted_while_it_is_sent_still_gets_its_answer_and_history() {
    let Some(e) = setup("midsend").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let pool = e.pool.clone();
    let url = serve(Router::new().fallback(move || async move {
        sqlx::query("DELETE FROM requests")
            .execute(&pool)
            .await
            .unwrap();
        "gone"
    }))
    .await;
    let id = request(&e, &owner, json!({"url": url})).await;
    let out = send(&e, &owner, &id, Value::Null).await;
    assert_eq!(out["result"]["body"], "gone");
    let hid = out["historyId"].as_str().unwrap();
    let kept = e
        .count("history WHERE id::text=$1 AND request_id IS NULL", &[hid])
        .await;
    assert_eq!(kept, 1);
    e.done().await;
}

/// Go's TestEchoedSecretIsMaskedForEveryClient and TestMCPNeverSeesASecretValue: a secret the
/// send used is masked for everyone, and an MCP caller does not see the workspace's other ones
/// either, in a send, a collection run or History.
#[tokio::test]
async fn a_secret_the_target_echoes_is_shown_to_nobody() {
    let Some(e) = setup("echo").await else { return };
    let (_, owner) = e.one_workspace().await;
    let key = e.key("olivia").await;
    let (url, seen) = target().await;
    let (used, unused) = ("tok-echo-9f8e7d6c", "unused-secret-1");
    let env = environment(&e, &owner, json!([secret("tok", used)])).await;
    let other = json!({"name": "Other"});
    let other = made(&e, &owner, "/api/environments", other).await;
    let path = format!("/api/environments/{other}/variables");
    let vars = json!([secret("other", unused)]);
    ok(&e, &owner, "PUT", &path, vars, 200).await;
    let c = collection(&e, &owner).await;
    let doc = json!({"collectionId": c, "method": "POST", "url": format!("{url}/echo?k={{{{tok}}}}&u={unused}"),
        "headers": [{"key": "X-Key", "value": "{{tok}}", "enabled": true}], "bodyMode": "raw", "body": "t={{tok}}",
        "auth": {"type": "bearer", "token": "{{tok}}"},
        "postScript": format!("pm.test('sees it', () => pm.expect(pm.response.text()).to.include('{used}'))")});
    let id = request(&e, &owner, doc).await;
    let body = Some(json!({"environmentId": env}));
    let one = format!("/api/requests/{id}/send");
    let all = format!("/api/collections/{c}/run");
    for (token, headers) in [(&owner, &[][..]), (&key, &[MCP][..])] {
        let mcp = !headers.is_empty();
        let mut answers = Vec::new();
        for path in [&one, &all] {
            let (st, text) = e.raw(token, "POST", path, body.clone(), headers).await;
            assert_eq!(st, StatusCode::OK, "{text}");
            assert!(text.contains("\"pass\":true"), "{text}");
            assert!(seen.last().0.contains(used), "the target gets the value");
            answers.push(text);
        }
        let sent: Value = serde_json::from_str(&answers[0]).unwrap();
        let entry = format!("/api/history/{}", sent["historyId"].as_str().unwrap());
        for path in ["/api/history", &entry] {
            let (st, text) = e.raw(token, "GET", path, None, headers).await;
            assert_eq!(st, StatusCode::OK, "{text}");
            answers.push(text);
        }
        for text in answers {
            assert!(text.contains(MASK) && !text.contains(used), "{text}");
            assert_eq!(text.contains(unused), !mcp, "{text}");
        }
    }
    let rows = "history h WHERE to_jsonb(h)::text LIKE '%'||$1||'%'";
    assert_eq!(e.count(rows, &[used]).await, 0);
    e.done().await;
}

/// Go's TestSendKeepsABinaryResponse. Issue #1076: a response that isn't text is shown and kept in History, with U+FFFD for each
/// byte that Postgres can't store. The size stays the real one.
#[tokio::test]
async fn a_binary_response_is_shown_and_kept() {
    let Some(e) = setup("send_binary").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let (base, _) = target().await;
    for (bytes, shown) in [
        (
            &b"\x1f\x8b\xe2\x82 end"[..],
            "\u{1f}\u{fffd}\u{fffd}\u{fffd} end",
        ),
        (b"a\0b", "a\u{fffd}b"),
    ] {
        let id = request(
            &e,
            &owner,
            json!({
                "url": format!("{base}/bytes?{}", hex::encode(bytes)),
                "postScript": r#"pm.test("nul \u0000 name", () => { throw new Error("nul \u0000 error") })"#,
            }),
        )
        .await;
        let sent = send(&e, &owner, &id, json!({})).await;
        assert_eq!(sent["result"]["status"], 200, "{sent}");
        assert_eq!(sent["result"]["sizeBytes"], bytes.len());
        assert_eq!(sent["result"]["body"], shown);
        let kept: (String, i32, String, String) = sqlx::query_as(
            "SELECT res_body, size_bytes, res_headers::text, tests::text FROM history WHERE request_id=$1::uuid",
        )
        .bind(&id)
        .fetch_one(&e.pool)
        .await
        .unwrap();
        assert_eq!((kept.0.as_str(), kept.1), (shown, bytes.len() as i32));
        assert!(kept.2.contains("caf\u{fffd}"), "{}", kept.2);
        assert!(kept.3.contains("nul \u{fffd} name"), "{}", kept.3);
    }
    e.done().await;
}

/// Go's TestEchoedSecretCookieIsMaskedButTheJarKeepsIt.
#[tokio::test]
async fn the_cookie_jar_keeps_the_real_value_and_sends_it_again() {
    let Some(e) = setup("jar").await else { return };
    let (_, owner) = e.one_workspace().await;
    let (url, seen) = target().await;
    let value = "cookie-echo-value-123";
    environment(&e, &owner, json!([secret("tok", value)])).await;
    let set = json!({"url": format!("{url}/?set={{{{tok}}}}")});
    let set = request(&e, &owner, set).await;
    let next = request(&e, &owner, json!({"url": format!("{url}/next")})).await;
    let out = send(&e, &owner, &set, Value::Null).await;
    assert_eq!(out["result"]["cookies"][0]["value"], MASK, "{out}");
    assert!(!out.to_string().contains(value));
    assert_eq!(e.text("SELECT value FROM cookies", &[]).await, value);
    send(&e, &owner, &next, Value::Null).await;
    assert_eq!(seen.last().2, format!("session={value}"));
    e.audits("action LIKE 'cookie%'", &[], 0).await;
    e.done().await;
}

/// Go's TestSendVariableWritesAreAudited and TestPartialScriptVariableWriteIsAudited.
#[tokio::test]
async fn variables_set_by_scripts_are_stored_where_they_live_and_audited_by_name() {
    let Some(e) = setup("sendaudit").await else {
        return;
    };
    let (ws, owner) = e.one_workspace().await;
    let key = e.key("olivia").await;
    let viewer = e.user("victor").await;
    e.join(&ws, "victor", "viewer").await;
    let (url, _) = target().await;
    let env = environment(&e, &owner, json!([secret("b_token", "old-value")])).await;
    let c = collection(&e, &owner).await;
    let script = "pm.environment.set('order_id', 'value-env'); pm.collectionVariables.set('cursor', 'value-col'); pm.globals.set('all', 'value-glob');";
    let doc = json!({"url": format!("{url}/x"), "collectionId": c, "postScript": script});
    let id = request(&e, &owner, doc).await;
    let body = json!({"environmentId": env});
    // A viewer's send stores nothing.
    send(&e, &viewer, &id, body.clone()).await;
    e.audits("action LIKE '%by_script'", &[], 0).await;
    assert_eq!(e.count("env_vars WHERE key='order_id'", &[]).await, 0);

    send(&e, &owner, &id, body.clone()).await;
    e.audits("action='environment.variables_set_by_script' AND target_id=$1 AND details->'variables' = '[\"order_id\"]'", &[&env], 1).await;
    e.audits("action='collection.variables_set_by_script' AND target_id=$1 AND details->'variables' = '[\"cursor\"]'", &[&c], 1).await;
    e.audits(
        "action LIKE '%by_script' AND outcome='success' AND ip='' AND user_agent=''",
        &[],
        3,
    )
    .await;
    let stored = e
        .text(
            "SELECT (variables->0->>'key') || '=' || (variables->0->>'value') FROM collections WHERE id::text=$1",
            &[&c],
        )
        .await;
    assert_eq!(stored, "cursor=value-col");
    let global = e
        .text(
            "SELECT e.name || ':' || v.key || '=' || v.value FROM env_vars v JOIN environments e ON e.id=v.env_id WHERE e.is_global",
            &[],
        )
        .await;
    assert_eq!(global, "Globals:all=value-glob");

    // Through MCP the send itself has one row, next to the three for the variables.
    let path = format!("/api/requests/{id}/send");
    let (st, _) = e.raw(&key, "POST", &path, Some(body.clone()), &[MCP]).await;
    assert_eq!(st, StatusCode::OK);
    e.audits(
        "action='request.sent' AND target_id=$1 AND details->>'client'='mcp'",
        &[&id],
        1,
    )
    .await;
    e.audits("action LIKE '%by_script'", &[], 6).await;
    e.audits("action LIKE 'mcp.%'", &[], 0).await;

    // OpenBao refuses to encrypt: a_plain was stored before that, and the row says failure.
    let script =
        "pm.environment.set('a_plain', 'value-a'); pm.environment.set('b_token', 'value-b');";
    let doc = json!({"url": format!("{url}/x"), "postScript": script});
    let partial = request(&e, &owner, doc).await;
    e.refuse_encrypt.store(true, Ordering::SeqCst);
    let out = send(&e, &owner, &partial, body).await;
    let note = out["result"]["scriptError"].as_str().unwrap();
    assert!(note.starts_with("(couldn't save variables: "), "{note}");
    e.audits("action='environment.variables_set_by_script' AND target_id=$1 AND outcome='failure' AND details->'variables' = '[\"a_plain\"]'", &[&env], 1).await;
    e.audits("details::text LIKE '%value-%'", &[], 0).await;
    e.done().await;
}

async fn api(e: &Env, ws: &str, slug: &str) -> String {
    e.text(
        "INSERT INTO apis (workspace_id, name, slug, draft_spec) VALUES ($1::uuid, 'Payments', $2, '{}') RETURNING id::text",
        &[ws, slug],
    )
    .await
}

/// Go's TestConcurrentCollectionVarsKeepEveryKey and TestCollectionVarsOfADeletedCollection.
#[tokio::test]
async fn collection_variables_survive_sends_at_the_same_time_and_a_deleted_collection() {
    let Some(e) = setup("varsrace").await else {
        return;
    };
    let (ws, owner) = e.one_workspace().await;
    let store = |id: &str, key: String| {
        let (pool, ws, id) = (e.pool.clone(), ws.clone(), id.to_string());
        let changes = BTreeMap::from([(key, "v".to_string())]);
        tokio::spawn(async move {
            store_collection_vars(&pool, &ws, &id, &changes)
                .await
                .unwrap()
        })
    };
    let c = collection(&e, &owner).await;
    for id in [c.clone(), api(&e, &ws, "p1").await] {
        let sends: Vec<_> = (0..8).map(|i| store(&id, format!("k{i}"))).collect();
        for s in sends {
            assert!(s.await.unwrap());
        }
        let n = e
            .text(
                "SELECT count(DISTINCT v->>'key')::text || '/' || count(*)::text FROM collections, jsonb_array_elements(variables) v WHERE id::text=$1 OR api_id::text=$1",
                &[&id],
            )
            .await;
        assert_eq!(n, "8/8");
    }
    e.exec("DELETE FROM collections WHERE id::text=$1", &[&c])
        .await;
    assert!(!store(&c, "late".into()).await.unwrap());

    // Deleted between reading the settings and locking the row, and before an API's row is made.
    for (table, id) in [
        ("collections", collection(&e, &owner).await),
        ("apis", api(&e, &ws, "p2").await),
    ] {
        let mut tx = e.pool.begin().await.unwrap();
        let sql = |s: String| sqlx::query(sqlx::AssertSqlSafe(s)).bind(id.clone());
        let lock = format!("SELECT 1 FROM {table} WHERE id::text=$1 FOR UPDATE");
        sql(lock).execute(&mut *tx).await.unwrap();
        let storing = store(&id, "late".into());
        let waiting =
            "pg_stat_activity WHERE wait_event_type='Lock' AND datname=current_database()";
        let mut tries = 0;
        while e.count(waiting, &[]).await == 0 {
            tries += 1;
            assert!(tries < 2000, "the store never waited on the lock");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let delete = format!("DELETE FROM {table} WHERE id::text=$1");
        sql(delete).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        assert!(!storing.await.unwrap(), "{table}");
    }
    e.done().await;
}

/// A whole collection: order, data rows, totals, and (Go's TestMCPCollectionRunIsAuditedOnce)
/// its audit row.
#[tokio::test]
async fn a_collection_runs_in_sidebar_order_for_every_row() {
    let Some(e) = setup("run").await else { return };
    let (_, owner) = e.one_workspace().await;
    let key = e.key("olivia").await;
    let (url, seen) = target().await;
    let c = collection(&e, &owner).await;
    let run = format!("/api/collections/{c}/run");
    let (st, body) = e.raw(&owner, "POST", &run, None, &[]).await;
    assert_eq!(st, StatusCode::OK);
    let rest = ",\"errors\":0,\"failed\":0,\"iterations\":[{\"iteration\":1,\"data\":null,\"results\":[]}],\"passed\":0}\n";
    assert!(
        body.starts_with("{\"durationMs\":") && body.ends_with(rest),
        "{body}"
    );
    let tests = "pm.test('yes', () => {}); pm.test('no', () => { throw new Error('bad') }); pm.collectionVariables.set('x', '1')";
    for (name, folder, script) in [("a", "One", tests), ("b", "Two", ""), ("c", "One", "")] {
        let doc = json!({"name": name, "folder": folder, "collectionId": c, "url": format!("{url}/{name}?n={{{{n}}}}"), "postScript": script});
        request(&e, &owner, doc).await;
    }
    let rows = json!({"data": [{"n": "1"}, {"n": "2"}]});
    let out = ok(&e, &owner, "POST", &run, rows, 200).await;
    let urls: Vec<String> = seen.0.lock().unwrap().iter().map(|s| s.0.clone()).collect();
    assert_eq!(
        urls,
        ["/a?n=1", "/c?n=1", "/b?n=1", "/a?n=2", "/c?n=2", "/b?n=2"]
    );
    for (total, want) in [("passed", 2), ("failed", 2), ("errors", 0)] {
        assert_eq!(out[total], json!(want), "{total}");
    }
    assert_eq!(out["iterations"][1]["data"], json!({"n": "2"}));
    let results = &out["iterations"][0]["results"];
    let failed = &results[0]["tests"][1];
    assert_eq!(
        (&failed["name"], &failed["pass"]),
        (&json!("no"), &json!(false))
    );
    assert_eq!(results[1]["tests"], Value::Null);

    for bad in [
        json!({"iterations": 1001}),
        json!({"delayMs": -1}),
        json!({"delayMs": 60001}),
    ] {
        let v = ok(&e, &owner, "POST", &run, bad, 400).await;
        assert_eq!(
            v["error"],
            "Up to 1000 iterations and a delay of up to 60 s"
        );
    }
    let gone = "/api/collections/00000000-0000-4000-8000-000000000000/run";
    let v = ok(&e, &owner, "POST", gone, Value::Null, 404).await;
    assert_eq!(v["error"], "Collection not found");
    // Only a run through MCP is audited as one, once, also when its scripts set variables.
    e.audits("action='collection.run'", &[], 0).await;
    let (st, _) = e.raw(&key, "POST", &run, None, &[MCP]).await;
    assert_eq!(st, StatusCode::OK);
    e.audits(
        "action='collection.run' AND target_id=$1 AND details->>'client'='mcp'",
        &[&c],
        1,
    )
    .await;
    e.audits("action='collection.variables_set_by_script'", &[], 3)
        .await;
    e.done().await;
}

/// Go's TestMonitorCreateEnabled and TestMonitorScriptVariableWritesAreMarked, and the failure
/// email.
#[tokio::test]
async fn monitors_run_as_their_creator_and_mail_failures() {
    let Some(e) = setup("monrun").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let key = e.key("olivia").await;
    let (url, _) = target().await;
    let c = collection(&e, &owner).await;
    let script = "pm.collectionVariables.set('cursor', 'v'); pm.test('ok', () => {})";
    let doc = json!({"name": "R", "collectionId": c, "url": url, "postScript": script});
    request(&e, &owner, doc).await;
    let off = json!({"target": c, "name": "Off", "enabled": false, "notify": "ops@example.com"});
    let off = made(&e, &owner, "/api/monitors", off).await;
    let on = json!({"target": c, "name": "On", "notify": "ops@example.com"});
    let on = made(&e, &owner, "/api/monitors", on).await;

    // Due monitors run once; the disabled one does not.
    run_due_monitors(e.state.clone()).await;
    run_due_monitors(e.state.clone()).await;
    e.state.services.monitors.idle().await;
    let runs = "monitor_runs WHERE monitor_id::text=$1";
    assert_eq!(e.count(runs, &[&on]).await, 1);
    assert_eq!(e.count(runs, &[&off]).await, 0);
    e.audits(
        "action='collection.variables_set_by_script' AND target_id=$1 AND actor_id='olivia' AND details->>'source'='monitor' AND details->>'monitorId'=$2",
        &[&c, &on],
        1,
    )
    .await;
    e.audits("action='monitor.run'", &[], 0).await;

    let path = format!("/api/monitors/{off}/run");
    let run = ok(&e, &owner, "POST", &path, Value::Null, 200).await;
    for (total, want) in [("requests", 1), ("passed", 1), ("failed", 0), ("errors", 0)] {
        assert_eq!(run[total], json!(want), "{total}");
    }
    e.audits("action='monitor.run' AND target_id=$1", &[&off], 1)
        .await;
    let listed = format!("/api/monitors/{off}/runs");
    let listed = ok(&e, &owner, "GET", &listed, Value::Null, 200).await;
    assert_eq!(listed[0]["id"], run["id"]);
    assert_eq!(listed[0]["results"], run["results"]);
    assert_eq!(e.count("river_job", &[]).await, 0, "nothing failed yet");
    // Through MCP: still one row for the run.
    let (st, _) = e.raw(&key, "POST", &path, None, &[MCP]).await;
    assert_eq!(st, StatusCode::OK);
    let by_mcp = "details->>'client'='mcp' AND action NOT LIKE '%by_script'";
    e.audits(by_mcp, &[], 1).await;
    e.audits("action='monitor.run' AND details->>'client'='mcp'", &[], 1)
        .await;

    // The collection was deleted: nothing ran, which isn't a pass.
    e.exec(
        "UPDATE monitors SET target = gen_random_uuid()::text, notify = '' WHERE id::text=$1",
        &[&off],
    )
    .await;
    let run = ok(&e, &owner, "POST", &path, Value::Null, 200).await;
    assert_eq!((&run["requests"], &run["errors"]), (&json!(0), &json!(2)));
    assert_eq!(
        run["results"][0]["error"],
        "the collection was deleted; restore it or delete the monitor"
    );

    // The creator left: the run is kept as failed, and mailed. Go counts that error twice.
    e.exec("UPDATE monitors SET created_by = NULL, notify = 'a@example.com, b@example.com' WHERE id::text=$1", &[&off]).await;
    let run = ok(&e, &owner, "POST", &path, Value::Null, 200).await;
    assert_eq!((&run["requests"], &run["errors"]), (&json!(0), &json!(2)));
    let error = "the monitor's creator was deleted; recreate the monitor";
    assert_eq!(
        run["results"],
        json!([{"requestId": "", "name": "Off", "method": "", "url": "", "status": 0, "durationMs": 0, "tests": null, "error": error}])
    );
    let mails = e
        .text(
            "SELECT string_agg((args->>'to') || '|' || (args->>'subject'), ' ' ORDER BY id) FROM river_job WHERE kind='email' AND args->>'body' LIKE '%✗ Off: the monitor''s creator was deleted%'",
            &[],
        )
        .await;
    assert_eq!(
        mails,
        "a@example.com|Requara monitor \"Off\" failed b@example.com|Requara monitor \"Off\" failed"
    );
    let nope = "/api/monitors/nope/run";
    let v = ok(&e, &owner, "POST", nope, Value::Null, 400).await;
    assert_eq!(v["error"], "monitor not found");
    e.done().await;
}

/// A target whose /slow answers only after the gate opens; every other path answers at once.
async fn gated() -> (String, Arc<tokio::sync::Semaphore>, Seen) {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let (g, seen) = (gate.clone(), Seen::default());
    let log = seen.clone();
    let app = Router::new().fallback(move |uri: Uri| async move {
        let path = uri.path().to_string();
        let call = (path.clone(), String::new(), String::new(), 0);
        log.0.lock().unwrap().push(call);
        if path == "/slow" {
            let _ = g.acquire().await.unwrap();
        }
        "ok"
    });
    (serve(app).await, gate, seen)
}

/// A monitor of a collection with these requests, one after the other.
async fn monitor_of(e: &Env, owner: &str, url: &str, paths: &[&str]) -> String {
    let c = collection(e, owner).await;
    for path in paths {
        // Its own timeout is far longer than a run may take.
        let doc = json!({"name": path, "collectionId": c, "url": format!("{url}/{path}"), "settings": {"timeoutMs": 86_400_000}});
        request(e, owner, doc).await;
    }
    let doc = json!({"target": c, "name": paths.join(" ")});
    made(e, owner, "/api/monitors", doc).await
}

const RUNS: &str = "monitor_runs WHERE monitor_id::text=$1";

async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    for _ in 0..300 {
        if done().await {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("waited in vain: {what}");
}

/// A second server on the same database.
fn another_server(e: &Env, runs: MonitorRuns) -> Arc<requara_server::routes::AppState> {
    let s = &e.state;
    let mut services = s.services.clone();
    services.monitors = Arc::new(runs);
    Arc::new(requara_server::routes::AppState {
        pool: s.pool.clone(),
        frontend_url: s.frontend_url.clone(),
        org_name: s.org_name.clone(),
        publisher_groups: vec![],
        admin_groups: vec![],
        admins: vec![],
        allowed_domains: vec![],
        admin: Default::default(),
        services,
        public_url: String::new(),
        store: s.store.clone(),
        hub: s.hub.clone(),
        signin: requara_server::auth::manager::Manager::new(
            vec![],
            "http://localhost",
            vec![0; 32],
            reqwest::Client::new(),
        ),
    })
}

/// Issue #1106: a slow monitor holds up neither the others nor the next round, and doesn't run
/// a second time while it runs, by the schedule, by hand or on another server.
#[tokio::test]
async fn a_slow_monitor_does_not_hold_up_the_others() {
    let Some(e) = setup("monslow").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let (url, gate, seen) = gated().await;
    let slow = monitor_of(&e, &owner, &url, &["slow"]).await;
    let fast = monitor_of(&e, &owner, &url, &["fast"]).await;
    let due = "UPDATE monitors SET next_run_at = now()";
    let slow_calls = || {
        let calls = seen.0.lock().unwrap();
        calls.iter().filter(|c| c.0 == "/slow").count()
    };

    // A run is saved just before its lock is freed: wait until only the slow one's is held.
    let locks = "pg_locks WHERE locktype='advisory' AND database=(SELECT oid FROM pg_database WHERE datname=current_database())";
    let only_slow_runs = async || e.count(locks, &[]).await == 1;

    run_due_monitors(e.state.clone()).await;
    until("the fast one", async || {
        e.count(RUNS, &[&fast]).await == 1 && only_slow_runs().await
    })
    .await;
    until("the slow one sends", async || slow_calls() == 1).await;
    // The next round, here and on another server: the fast one runs, the slow one still does.
    e.exec(due, &[]).await;
    run_due_monitors(e.state.clone()).await;
    until("the next round", async || {
        e.count(RUNS, &[&fast]).await == 2 && only_slow_runs().await
    })
    .await;
    let second = another_server(&e, MonitorRuns::default());
    e.exec(due, &[]).await;
    run_due_monitors(second.clone()).await;
    second.services.monitors.idle().await;
    assert_eq!(e.count(RUNS, &[&fast]).await, 3);
    let path = format!("/api/monitors/{slow}/run");
    let v = ok(&e, &owner, "POST", &path, Value::Null, 409).await;
    assert_eq!(v["error"], "The monitor is already running");
    assert_eq!((e.count(RUNS, &[&slow]).await, slow_calls()), (0, 1));

    // Once it is done it can run again, here and there.
    gate.add_permits(10);
    e.state.services.monitors.idle().await;
    assert_eq!(e.count(RUNS, &[&slow]).await, 1);
    ok(&e, &owner, "POST", &path, Value::Null, 200).await;
    e.exec(due, &[]).await;
    run_due_monitors(second.clone()).await;
    second.services.monitors.idle().await;
    assert_eq!(e.count(RUNS, &[&slow]).await, 3);
    drop(second);
    e.done().await;
}

/// Only so many run at once: the next one waits for a slot.
#[tokio::test]
async fn scheduled_monitors_wait_for_a_free_slot() {
    let Some(e) = setup("monslots").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let (url, gate, seen) = gated().await;
    for _ in 0..3 {
        monitor_of(&e, &owner, &url, &["slow"]).await;
    }
    let server = another_server(&e, MonitorRuns::new(2, LONGEST));
    let round = tokio::spawn(run_due_monitors(server.clone()));
    let calls = || seen.0.lock().unwrap().len();
    until("two run", async || calls() == 2).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(calls(), 2);
    gate.add_permits(10);
    round.await.unwrap();
    server.services.monitors.idle().await;
    assert_eq!(calls(), 3);
    assert_eq!(e.count("monitor_runs", &[]).await, 3);
    drop(server);
    e.done().await;
}

/// A run that takes too long is kept as failed, with what it did until then and the reason.
#[tokio::test]
async fn a_monitor_that_runs_too_long_is_stopped_as_failed() {
    let Some(e) = setup("monlong").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let (url, _gate, _) = gated().await;
    let id = monitor_of(&e, &owner, &url, &["fast", "slow", "never"]).await;
    let longest = std::time::Duration::from_secs(3);
    let server = another_server(&e, MonitorRuns::new(2, longest));
    run_due_monitors(server.clone()).await;
    server.services.monitors.idle().await;
    let runs = format!("/api/monitors/{id}/runs");
    let run = &ok(&e, &owner, "GET", &runs, Value::Null, 200).await[0];
    assert_eq!((&run["requests"], &run["errors"]), (&json!(2), &json!(1)));
    let results = run["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(
        (&results[0]["name"], &results[0]["status"]),
        (&json!("fast"), &json!(200))
    );
    assert_eq!(results[1]["name"], "slow");
    assert_eq!(
        results[1]["error"],
        "stopped after 3s, the longest a monitor may run"
    );
    drop(server);
    e.done().await;
}

/// The lock connection breaks (Postgres restarts): the next run takes the locks again.
#[tokio::test]
async fn a_lost_lock_connection_is_replaced() {
    let Some(e) = setup("monlock").await else {
        return;
    };
    let (one, two) = (MonitorRuns::default(), MonitorRuns::default());
    let a = one.lock(&e.pool, "a").await.unwrap().unwrap();
    assert!(two.lock(&e.pool, "a").await.unwrap().is_none());
    e.exec(
        "SELECT pg_terminate_backend(pid) FROM pg_locks WHERE locktype='advisory' AND database=(SELECT oid FROM pg_database WHERE datname=current_database())",
        &[],
    )
    .await;
    let b = one.lock(&e.pool, "b").await.unwrap().unwrap();
    assert!(
        two.lock(&e.pool, "a").await.unwrap().is_none(),
        "taken again"
    );
    a.release().await;
    // Dropped, not released: freed beside the drop.
    drop(b);
    for id in ["a", "b"] {
        until("free again", async || {
            let lock = two.lock(&e.pool, id).await.unwrap();
            let free = lock.is_some();
            if let Some(l) = lock {
                l.release().await;
            }
            free
        })
        .await;
    }
    e.done().await;
}

/// Runs that start together share the lock connection: each lock is taken once, so freeing it
/// once frees it, also while the others still run.
#[tokio::test]
async fn monitors_started_together_free_their_own_lock() {
    let Some(e) = setup("montogether").await else {
        return;
    };
    let (one, two) = (MonitorRuns::default(), MonitorRuns::default());
    let ids = ["a", "b", "c", "d"];
    let locks = futures::future::join_all(ids.map(|id| one.lock(&e.pool, id))).await;
    let mut locks: Vec<_> = locks.into_iter().map(|l| l.unwrap().unwrap()).collect();
    for id in ["d", "c", "b"] {
        locks.pop().unwrap().release().await;
        let free = two.lock(&e.pool, id).await.unwrap();
        free.expect(id).release().await;
    }
    assert!(two.lock(&e.pool, "a").await.unwrap().is_none());
    locks.pop().unwrap().release().await;
    e.done().await;
}

/// A scheduled monitor whose lock can't be taken (no connection left) is due again a minute later.
#[tokio::test]
async fn a_scheduled_monitor_that_could_not_start_stays_due() {
    let Some(e) = setup("mondue").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let (url, _) = target().await;
    let id = monitor_of(&e, &owner, &url, &["a"]).await;
    // The pool's connections stay; new ones are refused.
    let name = e.text("SELECT current_database()::text", &[]).await;
    let base = requara_server::testdb::url().unwrap();
    let mut admin = <sqlx::PgConnection as sqlx::Connection>::connect(&base)
        .await
        .unwrap();
    for allow in [false, true] {
        let sql = format!("ALTER DATABASE \"{name}\" ALLOW_CONNECTIONS {allow}");
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut admin)
            .await
            .unwrap();
        run_due_monitors(e.state.clone()).await;
        e.state.services.monitors.idle().await;
        assert_eq!(e.count(RUNS, &[&id]).await, i64::from(allow));
        // The minute passes.
        let soon = "UPDATE monitors SET next_run_at = next_run_at - interval '1 minute'";
        e.exec(soon, &[]).await;
    }
    e.done().await;
}
