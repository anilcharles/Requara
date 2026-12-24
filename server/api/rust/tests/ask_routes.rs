//! Ask Requara over HTTP: the admin's settings and where the key goes, who may ask, what the
//! provider gets, and what an applied change leaves behind. The provider is a stub.

mod support;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{any, get, post},
};
use serde_json::{Value, json};
use support::{Env, serve, setup};

const KEY: &str = "good-provider-key";
const SECRET: &str = "s3cret-token-value";

/// An OpenAI-compatible provider that gives the answers it was told, and keeps the questions.
#[derive(Clone, Default)]
struct Stub {
    answers: Arc<Mutex<VecDeque<Vec<Value>>>>,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Stub {
    async fn start() -> (Stub, String) {
        let stub = Stub::default();
        let app = Router::new()
            .route("/v1/models", get(models))
            .route("/v1/chat/completions", post(chat))
            .with_state(stub.clone());
        let at = format!("http://{}/v1", serve(app).await);
        (stub, at)
    }

    fn will_call(&self, tool: &str, args: Value) {
        self.answers.lock().unwrap().push_back(vec![
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "t1", "function": {"name": tool, "arguments": args.to_string()}}]}}]}),
            json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
        ]);
    }

    fn will_say(&self, text: &str) {
        self.answers.lock().unwrap().push_back(vec![
            json!({"choices": [{"delta": {"content": text}}]}),
            json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}),
        ]);
    }
}

fn refused(h: &HeaderMap) -> Option<Response> {
    let auth = h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok());
    (auth != Some(&format!("Bearer {KEY}"))).then(|| {
        let said = format!("bad key {auth:?}");
        (StatusCode::UNAUTHORIZED, Json(json!({"error": said}))).into_response()
    })
}

async fn models(h: HeaderMap) -> Response {
    refused(&h).unwrap_or_else(|| {
        Json(json!({"data": [{"id": "team/model-1"}, {"id": "model-2"}]})).into_response()
    })
}

async fn chat(State(s): State<Stub>, h: HeaderMap, body: String) -> Response {
    if let Some(r) = refused(&h) {
        return r;
    }
    s.asked.lock().unwrap().push(body);
    let events = s.answers.lock().unwrap().pop_front().unwrap_or_default();
    let text: String = events.iter().map(|e| format!("data: {e}\n\n")).collect();
    ([(header::CONTENT_TYPE, "text/event-stream")], text).into_response()
}

/// An admin with a session, and the chat on with the stub's models.
async fn turned_on(e: &Env, at: &str) -> String {
    let admin = e.user("ada").await;
    e.exec("UPDATE users SET is_admin = true WHERE id = 'ada'", &[])
        .await;
    let check = json!({"key": KEY, "address": at});
    let (status, _) = e
        .call(
            &admin,
            "POST",
            "/api/admin/ask/providers/other/check",
            Some(check),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let picked = json!({"models": [{"id": "team/model-1", "name": "Model 1", "efforts": ["low", "high", "odd"]}]});
    let (status, _) = e
        .call(
            &admin,
            "PUT",
            "/api/admin/ask/providers/other",
            Some(picked),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, v) = e
        .call(
            &admin,
            "PUT",
            "/api/admin/ask",
            Some(json!({"enabled": true})),
        )
        .await;
    assert_eq!((status, &v["enabled"]), (StatusCode::OK, &json!(true)));
    admin
}

fn question(text: &str) -> Value {
    json!({
        "model": "other/team/model-1", "effort": "high",
        "messages": [{"role": "user", "text": text}],
    })
}

/// The events of an answer.
async fn ask(e: &Env, token: &str, body: Value) -> Vec<Value> {
    let (status, text) = e.raw(token, "POST", "/api/ask", Some(body), &[]).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    text.split("\n\n")
        .filter_map(|l| serde_json::from_str(l.strip_prefix("data: ")?).ok())
        .collect()
}

fn change_in(events: &[Value]) -> Value {
    events
        .iter()
        .find(|e| e["type"] == "change")
        .unwrap_or_else(|| panic!("no change in {events:?}"))["change"]
        .clone()
}

#[tokio::test]
async fn an_admin_sets_it_up_and_the_key_stays_in_openbao() {
    let Some(e) = setup("ask_admin").await else {
        return;
    };
    let (_, olivia) = e.one_workspace().await;
    let (_, at) = Stub::start().await;
    let admin = e.user("ada").await;
    e.exec("UPDATE users SET is_admin = true WHERE id = 'ada'", &[])
        .await;

    // Off by default, for admins to change only.
    let (_, v) = e.call(&olivia, "GET", "/api/ask", None).await;
    assert_eq!(v, json!({"enabled": false}));
    let (status, _) = e.call(&olivia, "GET", "/api/admin/ask", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = e.call("", "GET", "/api/ask", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let on = json!({"enabled": true});
    let (status, _) = e
        .call(&admin, "PUT", "/api/admin/ask", Some(on.clone()))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A key the provider refuses isn't kept, and the provider's words aren't passed on.
    let path = "/api/admin/ask/providers/other/check";
    let bad = json!({"key": "wrong-key", "address": at});
    let (status, v) = e.call(&admin, "POST", path, Some(bad)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["code"], "key_refused");
    assert!(!v.to_string().contains("wrong-key"));
    assert!(e.bao.kv.lock().unwrap().is_empty());

    // A policy that doesn't allow it is told as such.
    let good = json!({"key": KEY, "address": at});
    let set = std::sync::atomic::Ordering::SeqCst;
    e.bao.refuse_kv.store(true, set);
    let (status, v) = e.call(&admin, "POST", path, Some(good.clone())).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(v["error"].as_str().unwrap().contains("OpenBao policy"));
    e.bao.refuse_kv.store(false, set);

    let (status, v) = e.call(&admin, "POST", path, Some(good)).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["models"][0]["id"], "team/model-1");
    assert_eq!(v["settings"]["providers"][0]["hasKey"], true);
    assert_eq!(
        v["settings"]["providers"][0]["keyAddedBy"],
        "ada@example.com"
    );
    assert!(!v.to_string().contains(KEY));
    let at_path = "requara/test/ask/other";
    assert_eq!(e.bao.kv.lock().unwrap()[at_path]["value"], KEY);
    assert_eq!(e.bao.kv_meta.lock().unwrap()[at_path]["max_versions"], 1);

    // Later checks use the stored key, also after OpenBao forgot the server's token.
    e.bao.revoke_tokens();
    let (status, _) = e.call(&admin, "POST", path, Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK);
    // It never goes to another address.
    let (stub, elsewhere) = Stub::start().await;
    let (status, _) = e
        .call(&admin, "POST", path, Some(json!({"address": elsewhere})))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(stub.asked.lock().unwrap().is_empty());

    // Turned on, members see the models chosen for them.
    let models = json!({"models": [{"id": "team/model-1", "efforts": ["low", "odd"]}]});
    let provider = "/api/admin/ask/providers/other";
    let (status, _) = e.call(&admin, "PUT", provider, Some(models)).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = e.call(&admin, "PUT", "/api/admin/ask", Some(on)).await;
    assert_eq!(status, StatusCode::OK);
    let (_, v) = e.call(&olivia, "GET", "/api/ask", None).await;
    assert_eq!(
        v,
        json!({
            "enabled": true, "defaultModel": "other/team/model-1",
            "models": [{"id": "other/team/model-1", "name": "team/model-1", "efforts": ["low"]}],
        })
    );

    // Without its last provider it is off, and the key is gone.
    let (status, v) = e.call(&admin, "DELETE", provider, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["enabled"], false);
    assert!(e.bao.kv.lock().unwrap().is_empty());
    e.audits("action = 'ask.provider_removed'", &[], 1).await;
    e.audits("action = 'ask.provider_saved'", &[], 1).await;

    // Neither the settings nor the audit log ever held the key.
    let everything = e
        .text(
            "SELECT coalesce(string_agg(t, ' '), '') FROM (
               SELECT value::text AS t FROM instance_settings
               UNION ALL SELECT row_to_json(a)::text FROM audit_events a) x",
            &[],
        )
        .await;
    assert!(everything.contains("ask.provider_saved"));
    assert!(!everything.contains(KEY) && !everything.contains("wrong-key"));
    e.done().await;
}

/// A collection with one request that holds a stored secret, and the environment it is in.
async fn users_api(e: &Env, token: &str) -> (String, String) {
    let (_, c) = e
        .call(
            token,
            "POST",
            "/api/collections",
            Some(json!({"name": "Users API"})),
        )
        .await;
    let (_, env) = e
        .call(
            token,
            "POST",
            "/api/environments",
            Some(json!({"name": "Staging"})),
        )
        .await;
    let env = env["id"].as_str().unwrap().to_string();
    let vars = json!({"set": {"region": "eu"}, "secrets": {"api_token": SECRET}});
    let path = format!("/api/environments/{env}/variables");
    let (status, v) = e.call(token, "PATCH", &path, Some(vars)).await;
    assert!(status.is_success(), "{v}");
    let doc = json!({
        "name": "List users", "collectionId": c["id"], "folder": "Users", "method": "GET",
        "url": "http://127.0.0.1:9/v1/users",
        "headers": [{"key": "X-Trace", "value": SECRET, "enabled": true}],
    });
    let (status, r) = e.call(token, "POST", "/api/requests", Some(doc)).await;
    assert!(status.is_success(), "{r}");
    (r["id"].as_str().unwrap().to_string(), env)
}

#[tokio::test]
async fn a_change_waits_for_apply_and_is_audited_as_the_chat() {
    let Some(e) = setup("ask_chat").await else {
        return;
    };
    let (ws, olivia) = e.one_workspace().await;
    let (stub, at) = Stub::start().await;
    turned_on(&e, &at).await;
    let (id, env) = users_api(&e, &olivia).await;
    let request = format!("/api/requests/{id}");
    let (_, before) = e.call(&olivia, "GET", &request, None).await;

    let headers = json!([
        {"key": "X-Trace", "value": "••••••••", "enabled": true},
        {"key": "X-Team", "value": "qa"},
    ]);
    stub.will_call("get_environment", json!({"id": env}));
    stub.will_call(
        "update_request",
        json!({"id": id, "changes": {"headers": headers}}),
    );
    stub.will_say("I added the header.");
    let mut q = question(&format!("Add X-Team. My token is {SECRET}"));
    q["context"] = json!({"requestId": id});
    let events = ask(&e, &olivia, q).await;
    assert_eq!(events.last().unwrap()["type"], "done", "{events:?}");
    let change = change_in(&events);
    assert_eq!(change["title"], "Add X-Team to List users");
    assert_eq!(change["target"], "List users, in Users API / Users");

    // The provider got the effort and the workspace, without the secret.
    {
        let asked = stub.asked.lock().unwrap();
        assert_eq!(asked.len(), 3);
        for a in asked.iter() {
            assert!(!a.contains(SECRET), "{a}");
            assert!(a.contains("List users") && a.contains("\"reasoning_effort\":\"high\""));
        }
        assert!(asked[1].contains("api_token"));
    }
    assert!(!json!(events).to_string().contains(SECRET));

    // Nothing has changed until it is applied.
    let (_, now) = e.call(&olivia, "GET", &request, None).await;
    assert_eq!(now, before);
    e.audits("details->>'client' = 'chat'", &[], 0).await;

    let send = json!({"tool": change["tool"], "args": change["args"], "stamp": change["stamp"]});
    // A viewer can't apply it.
    let vera = e.user("vera").await;
    e.join(&ws, "vera", "viewer").await;
    let (status, _) = e
        .call(&vera, "POST", "/api/ask/apply", Some(send.clone()))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    e.audits(
        "outcome = 'failure' AND details->>'client' = 'chat' AND actor_id = 'vera'",
        &[],
        1,
    )
    .await;
    e.exec("DELETE FROM audit_events", &[]).await;

    let (status, v) = e
        .call(&olivia, "POST", "/api/ask/apply", Some(send.clone()))
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["requestId"], json!(id));
    let (_, now) = e.call(&olivia, "GET", &request, None).await;
    assert_eq!(now["headers"][0]["value"], SECRET);
    assert_eq!(now["headers"][1]["key"], "X-Team");
    assert_eq!(now["headers"][1]["enabled"], true);
    assert_eq!(now["url"], before["url"]);
    e.audits("true", &[], 1).await;
    e.audits(
        "action = 'request.updated' AND details->>'client' = 'chat' AND actor_id = 'olivia'",
        &[],
        1,
    )
    .await;

    // The same preview again was made from what is no longer there.
    let (status, _) = e.call(&olivia, "POST", "/api/ask/apply", Some(send)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    e.done().await;
}

#[tokio::test]
async fn an_applied_send_is_made_once_and_audited_once() {
    let Some(e) = setup("ask_send").await else {
        return;
    };
    let (_, olivia) = e.one_workspace().await;
    let (stub, at) = Stub::start().await;
    turned_on(&e, &at).await;
    let (id, _) = users_api(&e, &olivia).await;
    let hits: Arc<Mutex<usize>> = Arc::default();
    let counted = hits.clone();
    let target = serve(Router::new().route(
        "/v1/users",
        any(move || async move {
            *counted.lock().unwrap() += 1;
            (StatusCode::UNAUTHORIZED, "no")
        }),
    ))
    .await;
    e.exec(
        "UPDATE requests SET url = $1 WHERE id::text = $2",
        &[&format!("http://{target}/v1/users"), &id],
    )
    .await;

    stub.will_call("send_request", json!({"id": id}));
    stub.will_say("Apply to send it.");
    let change = change_in(&ask(&e, &olivia, question("Send it")).await);
    assert_eq!(change["note"], "Makes a real API call.");
    assert_eq!(change["rows"][0]["new"], json!(target));
    assert_eq!(*hits.lock().unwrap(), 0);
    e.exec("DELETE FROM audit_events", &[]).await;
    let (status, v) = e
        .call(&olivia, "POST", "/api/ask/apply", Some(change))
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert!(
        v["summary"]
            .as_str()
            .unwrap()
            .starts_with("401 Unauthorized, ")
    );
    assert_eq!(*hits.lock().unwrap(), 1);
    let entry = format!("/api/history/{}", v["historyId"].as_str().unwrap());
    let (status, _) = e.call(&olivia, "GET", &entry, None).await;
    assert_eq!(status, StatusCode::OK);
    e.audits("true", &[], 1).await;
    e.audits(
        "action = 'request.sent' AND details->>'client' = 'chat'",
        &[],
        1,
    )
    .await;
    e.done().await;
}

#[tokio::test]
async fn only_sessions_may_ask_and_only_when_it_is_on() {
    let Some(e) = setup("ask_who").await else {
        return;
    };
    let (_, olivia) = e.one_workspace().await;
    let (stub, at) = Stub::start().await;
    let admin = turned_on(&e, &at).await;
    let key = e.key("olivia").await;
    let post = |token: String, path: &'static str| {
        let e = &e;
        async move { e.call(&token, "POST", path, Some(question("Hi"))).await.0 }
    };
    let apply = json!({"tool": "create_collection", "args": {"name": "X"}, "stamp": ""});
    assert_eq!(post(key.clone(), "/api/ask").await, StatusCode::FORBIDDEN);
    assert_eq!(
        post(String::new(), "/api/ask").await,
        StatusCode::UNAUTHORIZED
    );
    let (status, _) = e
        .call(&key, "POST", "/api/ask/apply", Some(apply.clone()))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // A model the admin didn't choose.
    let mut q = question("Hi");
    q["model"] = json!("other/model-2");
    let (status, v) = e.call(&olivia, "POST", "/api/ask", Some(q)).await;
    assert_eq!(
        (status, &v["code"]),
        (StatusCode::BAD_REQUEST, &json!("no_model"))
    );
    // A key that stopped working is told in the answer.
    e.bao.kv.lock().unwrap().clear();
    let events = ask(&e, &olivia, question("Hi")).await;
    assert_eq!(events[0]["code"], "key_refused", "{events:?}");
    // Off for everyone at once.
    let off = json!({"enabled": false});
    e.call(&admin, "PUT", "/api/admin/ask", Some(off)).await;
    assert_eq!(
        post(olivia.clone(), "/api/ask").await,
        StatusCode::FORBIDDEN
    );
    let (status, _) = e.call(&olivia, "POST", "/api/ask/apply", Some(apply)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(stub.asked.lock().unwrap().is_empty());
    e.done().await;
}

#[tokio::test]
async fn any_of_2000_requests_is_found_in_the_own_workspace_only() {
    let Some(e) = setup("ask_find").await else {
        return;
    };
    let (_, olivia) = e.one_workspace().await;
    let (stub, at) = Stub::start().await;
    turned_on(&e, &at).await;
    let (id, _) = users_api(&e, &olivia).await;
    e.exec(
        "INSERT INTO requests (workspace_id, collection_id, name, method, url, folder)
         SELECT r.workspace_id, r.collection_id, 'Item ' || i, 'GET', 'https://x.test/item-' || i || '/end', 'Items'
         FROM requests r, generate_series(1, 2000) i WHERE r.id::text = $1",
        &[&id],
    )
    .await;
    // The same request in a workspace of someone else.
    e.exec(
        "WITH w AS (INSERT INTO workspaces (name, slug) VALUES ('Other', 'other') RETURNING id)
         INSERT INTO requests (workspace_id, name, method, url)
         SELECT id, 'Not yours', 'GET', 'https://x.test/item-1999/end' FROM w",
        &[],
    )
    .await;
    stub.will_call("list_collections", json!({}));
    stub.will_call("find_requests", json!({"q": "item-1999/"}));
    stub.will_say("Found it.");
    let events = ask(&e, &olivia, question("Where is item 1999?")).await;
    let reads: Vec<&Value> = events.iter().filter(|e| e["type"] == "read").collect();
    let last = reads.last().unwrap();
    assert_eq!(
        (&last["label"], &last["detail"]),
        (&json!("Requests"), &json!("1 request"))
    );
    let asked = stub.asked.lock().unwrap();
    let last = asked.last().unwrap();
    assert!(last.contains("2001 in all"), "{last}");
    assert!(last.contains("https://x.test/item-1999/end") && last.contains("Item 1999"));
    assert!(!last.contains("Not yours"));
    // The sidebar's own list stays as it was.
    let (_, tree) = e.call(&olivia, "GET", "/api/collections", None).await;
    assert!(!tree.to_string().contains("\"url\""));
    drop(asked);
    e.done().await;
}
