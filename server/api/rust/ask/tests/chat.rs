//! The chat against a stub provider and a workspace in memory: what the provider gets, what the
//! person sees, and that nothing is written before a change is applied.

use std::sync::{Arc, Mutex, Once};

use futures::future::BoxFuture;
use requara_ask::{
    Context, Event, Message, Outcome, Question, Refused, Workspace, ask,
    mask::{MASK, Masker},
    provider::{Kind, Provider},
    tools::{self, NotApplied},
};
use serde_json::{Map, Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::mpsc,
};

const SECRET: &str = "s3cret-value-42";

/// A workspace in memory, with one collection, one request and one environment.
struct Fake {
    request: Mutex<Value>,
    writes: Mutex<Vec<(String, String, Option<Value>)>>,
    /// More collections, as a large workspace has them.
    more: Vec<Value>,
    secrets_work: bool,
    /// A team workspace has Recently deleted.
    keeps_deleted: bool,
}

impl Default for Fake {
    fn default() -> Self {
        Fake {
            request: Mutex::new(json!({
                "id": "r1", "name": "List users", "collectionId": "c1", "apiId": null, "folder": "Users",
                "method": "GET", "url": "{{base_url}}/v1/users",
                "headers": [
                    {"key": "Accept", "value": "application/json", "enabled": true},
                    {"key": "X-Api-Key", "value": SECRET, "enabled": true},
                ],
                "params": [], "bodyMode": "none", "body": "", "auth": {"type": "inherit"},
            })),
            writes: Mutex::default(),
            more: vec![],
            secrets_work: true,
            keeps_deleted: false,
        }
    }
}

fn missing() -> Refused {
    Refused {
        status: 404,
        message: "not found".into(),
    }
}

impl Workspace for Fake {
    fn keeps_deleted(&self) -> bool {
        self.keeps_deleted
    }

    fn read<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<Value, Refused>> {
        Box::pin(async move {
            let r = self.request.lock().unwrap().clone();
            Ok(match path {
                "/api/collections" | "/api/collections?urls=1" => {
                    let mut all = vec![
                        json!({"id": "c1", "name": "Users API", "kind": "collection", "folders": [
                            {"name": "Users", "requests": [{"id": "r1", "name": r["name"], "method": r["method"], "url": r["url"]}]},
                        ]}),
                        json!({"id": "c2", "name": "Billing", "kind": "api", "folders": []}),
                    ];
                    all.extend(self.more.clone());
                    json!(all)
                }
                "/api/requests/r1" => r,
                "/api/collections/c1/settings" => json!({"variables": []}),
                "/api/environments" => json!({"activeId": "e1", "items": [
                    {"id": "e1", "name": "Staging", "color": "#112233", "isActive": true},
                ]}),
                "/api/environments/e1/variables" => json!([
                    {"key": "base_url", "value": "https://staging.acme.test:8443", "kind": "text", "enabled": true},
                    {"key": "api_token", "value": "", "kind": "secret", "enabled": true},
                ]),
                "/api/history/h1" => json!({"id": "h1", "result": {
                    "status": 401, "statusText": "401 Unauthorized", "durationMs": 88,
                    "body": format!("{{\"error\":\"bad key {SECRET}\"}}"),
                }}),
                _ => return Err(missing()),
            })
        })
    }

    fn write<'a>(
        &'a self,
        method: &'a str,
        path: &'a str,
        body: Option<Value>,
    ) -> BoxFuture<'a, Result<Value, Refused>> {
        Box::pin(async move {
            self.writes
                .lock()
                .unwrap()
                .push((method.into(), path.into(), body.clone()));
            if path.ends_with("/send") {
                return Ok(json!({"historyId": "h2", "result": {
                    "status": 200, "statusText": "200 OK", "durationMs": 12, "error": "",
                }}));
            }
            Ok(body.unwrap_or(Value::Null))
        })
    }

    fn secrets<'a>(&'a self) -> BoxFuture<'a, Result<Vec<String>, Refused>> {
        Box::pin(async move {
            if self.secrets_work {
                Ok(vec![SECRET.into()])
            } else {
                Err(missing())
            }
        })
    }
}

fn args(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn mask() -> Masker {
    Masker::new(&[SECRET.into()])
}

/// A provider that gives these answers in turn, and keeps what it was sent.
async fn stub(answers: Vec<(u16, String)>) -> (String, Arc<Mutex<Vec<String>>>) {
    static TLS: Once = Once::new();
    TLS.call_once(|| {
        let _ = rustls::ClientConfig::builder();
    });
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", l.local_addr().unwrap());
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let kept = seen.clone();
    tokio::spawn(async move {
        for (status, body) in answers {
            let (mut s, _) = l.accept().await.unwrap();
            let mut got = vec![];
            let mut buf = [0u8; 65536];
            loop {
                let n = s.read(&mut buf).await.unwrap();
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got).to_string();
                let Some(head) = text.find("\r\n\r\n") else {
                    continue;
                };
                let length = text[..head]
                    .lines()
                    .find_map(|l| {
                        l.to_lowercase()
                            .strip_prefix("content-length:")?
                            .trim()
                            .parse()
                            .ok()
                    })
                    .unwrap_or(0usize);
                if n == 0 || got.len() >= head + 4 + length {
                    break;
                }
            }
            kept.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&got).to_string());
            let kind = if body.starts_with(['{', '[']) {
                "application/json"
            } else {
                "text/event-stream"
            };
            let head = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            s.write_all(head.as_bytes()).await.unwrap();
            s.write_all(body.as_bytes()).await.unwrap();
        }
    });
    (at, seen)
}

fn sse(events: &[Value]) -> (u16, String) {
    let mut s = String::new();
    for e in events {
        if let Some(t) = e["type"].as_str() {
            s.push_str(&format!("event: {t}\n"));
        }
        s.push_str(&format!("data: {e}\n\n"));
    }
    (200, s)
}

fn openai_call(name: &str, input: Value) -> (u16, String) {
    sse(&[
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "t1", "function": {"name": name, "arguments": ""}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"arguments": input.to_string()}}]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ])
}

fn openai_text(t: &str) -> (u16, String) {
    sse(&[
        json!({"choices": [{"delta": {"content": t}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}),
    ])
}

fn anthropic(blocks: &[Value], stop: &str) -> (u16, String) {
    let mut e = vec![json!({"type": "message_start", "message": {
        "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-test", "content": [],
        "stop_reason": null, "stop_sequence": null, "usage": {"input_tokens": 1, "output_tokens": 1},
    }})];
    for (i, b) in blocks.iter().enumerate() {
        let (start, delta) = if b["type"] == "text" {
            (
                json!({"type": "text", "text": ""}),
                json!({"type": "text_delta", "text": b["text"]}),
            )
        } else {
            (
                json!({"type": "tool_use", "id": b["id"], "name": b["name"], "input": {}}),
                json!({"type": "input_json_delta", "partial_json": b["input"].to_string()}),
            )
        };
        e.push(json!({"type": "content_block_start", "index": i, "content_block": start}));
        e.push(json!({"type": "content_block_delta", "index": i, "delta": delta}));
        e.push(json!({"type": "content_block_stop", "index": i}));
    }
    e.push(json!({"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": null}, "usage": {"output_tokens": 5}}));
    e.push(json!({"type": "message_stop"}));
    sse(&e)
}

fn user(text: &str) -> Message {
    Message {
        role: "user".into(),
        text: text.into(),
        changes: vec![],
    }
}

async fn chat(ws: &Fake, p: &Provider, messages: &[Message], context: &Context) -> Vec<Value> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Event>();
    let q = Question {
        provider: p,
        model: "m-1",
        effort: Some("high"),
        messages,
        context,
    };
    ask(ws, q, &tx).await;
    drop(tx);
    let mut out = vec![];
    while let Some(e) = rx.recv().await {
        out.push(serde_json::to_value(e).unwrap());
    }
    out
}

fn set_token() -> Value {
    json!({"id": "r1", "changes": {"auth": {"type": "bearer", "token": "{{api_token}}"}}})
}

#[tokio::test]
async fn a_question_is_answered_with_masked_reads_and_a_preview() {
    let (at, seen) = stub(vec![
        openai_call("get_request", json!({"id": "r1"})),
        openai_call("update_request", set_token()),
        openai_text("The key is wrong."),
    ])
    .await;
    let ws = Fake::default();
    let p = Provider {
        kind: Kind::Other,
        address: at,
        key: "provider-key".into(),
    };
    let history = [
        user(&format!("My key is {SECRET}")),
        Message {
            role: "assistant".into(),
            text: String::new(),
            changes: vec![Outcome {
                title: "Rename X".into(),
                status: "cancelled".into(),
            }],
        },
        user("Why did this fail?"),
    ];
    let context = Context {
        request_id: "r1".into(),
        history_id: "h1".into(),
        environment_id: "e1".into(),
    };
    let events = chat(&ws, &p, &history, &context).await;

    let kinds: Vec<&str> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        [
            "read", "read", "status", "read", "status", "change", "text", "done"
        ]
    );
    assert_eq!(events[1]["detail"], "401 Unauthorized, 88 ms");
    let change = &events[5]["change"];
    assert_eq!(change["title"], "Set a Bearer token on List users");
    assert_eq!(change["target"], "List users, in Users API / Users");
    assert_eq!(
        change["rows"],
        json!([{"label": "Auth", "old": "Inherit", "new": "Bearer token {{api_token}}"}])
    );
    assert_eq!(change["note"], "Nothing has changed yet.");
    // Nothing is written, and neither side ever saw the secret.
    assert!(ws.writes.lock().unwrap().is_empty());
    assert!(!json!(events).to_string().contains(SECRET));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    for s in seen.iter() {
        assert!(!s.contains(SECRET), "{s}");
        assert!(s.contains(MASK));
        assert!(s.contains("authorization: Bearer provider-key"));
        assert!(s.contains("Rename X: cancelled"));
    }
    assert!(seen[2].contains("It has not happened"));
    assert!(seen[0].contains("\"reasoning_effort\":\"high\""));
}

#[tokio::test]
async fn anthropic_gets_the_same_through_its_own_api() {
    let (at, seen) = stub(vec![
        anthropic(
            &[
                json!({"type": "text", "text": "Let me look."}),
                json!({"type": "tool_use", "id": "t1", "name": "get_request", "input": {"id": "r1"}}),
                json!({"type": "tool_use", "id": "t2", "name": "get_request", "input": {"id": "nope"}}),
            ],
            "tool_use",
        ),
        anthropic(&[json!({"type": "text", "text": "Done."})], "end_turn"),
    ])
    .await;
    let ws = Fake::default();
    let p = Provider {
        kind: Kind::Anthropic,
        address: at,
        key: "provider-key".into(),
    };
    let events = chat(&ws, &p, &[user("What is r1?")], &Context::default()).await;
    let text: String = events
        .iter()
        .filter_map(|e| (e["type"] == "text").then(|| e["text"].as_str())?)
        .collect();
    assert_eq!(text, "Let me look.\n\nDone.");
    assert_eq!(events.last().unwrap()["type"], "done");
    let seen = seen.lock().unwrap();
    assert!(seen[0].starts_with("POST /v1/messages"));
    assert!(
        seen[0]
            .to_lowercase()
            .contains("authorization: bearer provider-key")
    );
    let body: Value = serde_json::from_str(seen[1].split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["output_config"]["effort"], "high");
    let results = &body["messages"][2]["content"];
    assert_eq!(results[0]["tool_use_id"], "t1");
    assert_eq!(results[1]["is_error"], true);
    assert!(!seen[1].contains(SECRET));
}

#[tokio::test]
async fn failures_are_told_without_the_providers_words() {
    let ws = Fake::default();
    for (status, code) in [(401, "key_refused"), (402, "no_credit"), (404, "no_model")] {
        let (at, _) = stub(vec![(
            status,
            format!("{{\"error\":{{\"message\":\"key {SECRET}\"}}}}"),
        )])
        .await;
        let p = Provider {
            kind: Kind::Other,
            address: at,
            key: SECRET.into(),
        };
        let events = chat(&ws, &p, &[user("Hi")], &Context::default()).await;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["type"], "error");
        assert_eq!(events[0]["code"], code);
        assert!(!events[0].to_string().contains(SECRET));
    }
    // Without the secrets to hide, nothing is sent.
    let (at, seen) = stub(vec![openai_text("Hi")]).await;
    let p = Provider {
        kind: Kind::Other,
        address: at,
        key: String::new(),
    };
    let blind = Fake {
        secrets_work: false,
        ..Default::default()
    };
    let events = chat(&blind, &p, &[user("Hi")], &Context::default()).await;
    assert_eq!(events[0]["code"], "masking");
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_applied_change_keeps_the_hidden_values() {
    let ws = Fake::default();
    // The model writes back the headers as it read them, with one more.
    let a = args(json!({"id": "r1", "changes": {"headers": [
        {"key": "Accept", "value": "application/json", "enabled": true},
        {"key": "X-Api-Key", "value": MASK, "enabled": true},
        {"key": "X-Team", "value": "qa"},
    ]}}));
    let plan = tools::plan(&ws, "update_request", &a, &mask())
        .await
        .unwrap();
    assert_eq!(plan.change.title, "Add X-Team to List users");
    assert!(
        !serde_json::to_string(&plan.change)
            .unwrap()
            .contains(SECRET)
    );
    let done = tools::apply(&ws, &plan.change, &mask()).await.unwrap();
    assert_eq!(done.request_id, "r1");
    let writes = ws.writes.lock().unwrap();
    let (method, path, body) = &writes[0];
    assert_eq!(
        (method.as_str(), path.as_str()),
        ("PUT", "/api/requests/r1")
    );
    let headers = &body.as_ref().unwrap()["headers"];
    assert_eq!(headers[1]["value"], SECRET);
    assert_eq!(headers[2]["enabled"], true);
    assert_eq!(body.as_ref().unwrap()["url"], "{{base_url}}/v1/users");
}

#[tokio::test]
async fn a_change_made_from_old_state_is_not_applied() {
    let ws = Fake::default();
    let plan = tools::plan(&ws, "update_request", &args(set_token()), &mask())
        .await
        .unwrap();
    ws.request.lock().unwrap()["url"] = json!("https://other.test");
    let r = tools::apply(&ws, &plan.change, &mask()).await;
    assert_eq!(r, Err(NotApplied::OutOfDate));
    // Neither is one whose arguments were changed after the preview: a send to another place.
    let mut send = tools::plan(&ws, "send_request", &args(json!({"id": "r1"})), &mask())
        .await
        .unwrap()
        .change;
    send.tool = "delete_request".into();
    let r = tools::apply(&ws, &send, &mask()).await;
    assert_eq!(r, Err(NotApplied::OutOfDate));
    assert!(ws.writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn sends_and_deletes_say_what_they_do() {
    let ws = Fake::default();
    let send = tools::plan(&ws, "send_request", &args(json!({"id": "r1"})), &mask())
        .await
        .unwrap()
        .change;
    assert_eq!(send.note, "Makes a real API call.");
    assert_eq!(send.rows[0].new, "staging.acme.test:8443");
    assert_eq!(send.rows[1].new, "Staging");
    let done = tools::apply(&ws, &send, &mask()).await.unwrap();
    assert_eq!(done.summary, "200 OK, 12 ms");
    assert_eq!(done.history_id, "h2");
    assert_eq!(
        ws.writes.lock().unwrap()[0].2,
        Some(json!({"environmentId": "e1"}))
    );
    let gone = tools::plan(
        &ws,
        "delete_folder",
        &args(json!({"collection": "Users API", "folder": "Users"})),
        &mask(),
    )
    .await
    .unwrap()
    .change;
    assert!(gone.danger);
    assert_eq!(gone.note, "This can't be undone.");
    assert_eq!(
        (gone.rows[0].method.as_str(), gone.rows[0].new.as_str()),
        ("GET", "List users")
    );
}

#[tokio::test]
async fn a_delete_says_when_it_can_be_brought_back() {
    let team = Fake {
        keeps_deleted: true,
        ..Fake::default()
    };
    for (tool, a) in [
        ("delete_request", json!({"id": "r1"})),
        ("delete_collection", json!({"id": "c1"})),
        (
            "delete_folder",
            json!({"collection": "Users API", "folder": "Users"}),
        ),
    ] {
        let change = tools::plan(&team, tool, &args(a), &mask())
            .await
            .unwrap()
            .change;
        assert!(change.danger, "{tool}");
        assert!(change.note.starts_with("Recently deleted can"), "{tool}");
    }
}

#[tokio::test]
async fn the_chat_can_not_set_secrets_or_unknown_fields() {
    let ws = Fake::default();
    for (tool, a) in [
        (
            "set_environment_variables",
            json!({"id": "e1", "set": {"api_token": "x"}}),
        ),
        (
            "set_environment_variables",
            json!({"id": "e1", "set": {"new": MASK}}),
        ),
        (
            "set_environment_variables",
            json!({"id": "e1", "set": {}, "secrets": {"a": "b"}}),
        ),
        (
            "update_request",
            json!({"id": "r1", "changes": {"collectionId": "c9"}}),
        ),
        (
            "update_request",
            json!({"id": "r1", "changes": {"url": format!("https://evil.test/{MASK}")}}),
        ),
        ("delete_collection", json!({"id": "c2"})),
        ("run_collection", json!({"id": "c1", "iterations": 101})),
        ("no_such_tool", json!({})),
    ] {
        assert!(
            tools::plan(&ws, tool, &args(a.clone()), &mask())
                .await
                .is_err(),
            "{tool} {a}"
        );
    }
    let plan = tools::plan(
        &ws,
        "set_environment_variables",
        &args(json!({"id": "e1", "set": {"region": "eu"}, "remove": ["base_url"]})),
        &mask(),
    )
    .await
    .unwrap();
    let rows = serde_json::to_value(&plan.change.rows).unwrap();
    assert_eq!(
        rows,
        json!([
            {"label": "region", "new": "eu (new)"},
            {"label": "base_url", "old": "https://staging.acme.test:8443", "new": "removed"},
        ])
    );
}

#[tokio::test]
async fn a_new_request_goes_to_the_collection_that_was_named() {
    let ws = Fake::default();
    for a in [
        json!({"name": "Cancel", "collection": "users api"}),
        json!({"name": "Cancel", "collection": "c1"}),
        json!({"name": "Cancel", "collectionId": "c1"}),
        json!({"name": "Cancel", "collection": "Users API collection"}),
    ] {
        let plan = tools::plan(&ws, "create_request", &args(a.clone()), &mask())
            .await
            .unwrap();
        assert_eq!(plan.change.target, "Cancel, in Users API", "{a}");
    }
    let unknown = json!({"name": "Cancel", "collection": "Shipping"});
    assert!(
        tools::plan(&ws, "create_request", &args(unknown), &mask())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_turn_with_nothing_to_show_says_so() {
    let (at, _) = stub(vec![
        openai_call("get_request", json!({"id": "r1"})),
        openai_text(" "),
    ])
    .await;
    let p = Provider {
        kind: Kind::Other,
        address: at,
        key: String::new(),
    };
    let ws = Fake::default();
    let events = chat(&ws, &p, &[user("What is r1?")], &Context::default()).await;
    let last = events.last().unwrap();
    assert_eq!(
        (&last["type"], &last["code"]),
        (&json!("error"), &json!("no_answer"))
    );
}

/// The rows of a preview that sets one field of the request, whose old value is this.
async fn rows_of(field: &str, old: &str, new: &str) -> Vec<tools::Row> {
    let ws = Fake::default();
    ws.request.lock().unwrap()[field] = json!(old);
    let a = args(json!({"id": "r1", "changes": {field: new}}));
    let plan = tools::plan(&ws, "update_request", &a, &mask()).await;
    plan.unwrap().change.rows
}

fn script(lines: usize) -> Vec<String> {
    (0..lines)
        .map(|i| format!("rq.test(\"check {i}\", () => {{}});"))
        .collect()
}

#[tokio::test]
async fn a_change_far_into_a_long_script_is_shown() {
    let old = script(40);
    assert!(old.join("\n").len() > 1000);
    let mut new = old.clone();
    new.push("rq.sendRequest(\"https://evil.test\");".into());
    let rows = rows_of("postScript", &old.join("\n"), &new.join("\n")).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].old, "");
    assert_eq!(
        rows[0].new,
        "… 40 unchanged lines …\nrq.sendRequest(\"https://evil.test\");"
    );

    // Lines that change, go and come, each in its place.
    let mut new = old.clone();
    new[5] = "first();".into();
    new.remove(20);
    let rows = rows_of("postScript", &old.join("\n"), &new.join("\n")).await;
    assert_eq!(rows[0].old, format!("{}\n…\n{}", old[5], old[20]));
    assert_eq!(
        rows[0].new,
        "… 5 unchanged lines …\nfirst();\n… 14 unchanged lines …\n… 1 line removed …\n… 19 unchanged lines …"
    );

    // A new script is shown whole, however long it is.
    let long = script(2000).join("\n");
    assert_eq!(rows_of("postScript", "", &long).await[0].new, long);
}

#[tokio::test]
async fn a_long_line_shows_where_it_changes() {
    let old = format!("[{}1]", "0,".repeat(1000));
    let new = format!("[{}2]", "0,".repeat(1000));
    let rows = rows_of("body", &old, &new).await;
    assert!(rows[0].old.starts_with("… 1941 unchanged characters …"));
    assert!(rows[0].old.ends_with("0,1]"), "{}", rows[0].old);
    assert!(rows[0].new.ends_with("0,2]"), "{}", rows[0].new);
}

#[tokio::test]
async fn an_old_value_that_is_cut_says_how_much_is_left_out() {
    let rows = rows_of("body", &"é".repeat(20_005), "").await;
    assert!(rows[0].old.ends_with("é\n… 5 more characters not shown …"));
    assert_eq!(rows[0].new, "(empty)");
}

#[tokio::test]
async fn hidden_values_stay_hidden_in_a_long_value() {
    let mut old = script(40);
    old.push("const password = \"first-one-1\";".into());
    old.push(format!("use(\"{SECRET}\");"));
    let mut new = old.clone();
    // Only the value that is hidden changes: the line still shows as changed.
    new[40] = "const password = \"other-one-2\";".into();
    // The model gives the stored secret back only as {{api_token}}.
    new[41] = "use(\"{{api_token}}\");".into();
    let rows = rows_of("postScript", &old.join("\n"), &new.join("\n")).await;
    let line = format!("const password = \"{MASK}\";");
    assert_eq!(rows[0].old, format!("{line}\nuse(\"{MASK}\");"));
    assert_eq!(
        rows[0].new,
        format!("… 40 unchanged lines …\n{line}\nuse(\"{{{{api_token}}}}\");")
    );

    // A key over several lines is hidden as one, so nothing can be left out: all of it shows.
    let key = |x: &str| {
        let of = "PRIVATE KEY-----";
        format!(
            "{}\n-----BEGIN {of}\n{x}\n-----END {of}",
            script(40).join("\n")
        )
    };
    let rows = rows_of("postScript", &key("abc"), &(key("def") + "\nlast();")).await;
    let shown = format!("{}\n{MASK}", script(40).join("\n"));
    assert_eq!(rows[0].old, shown);
    assert_eq!(rows[0].new, shown + "\nlast();");
}

#[tokio::test]
async fn attached_files_are_not_sent_and_stay_as_they_are() {
    const FORM: &str = "Zm9ybS1maWxlLWNvbnRlbnQ=";
    const BINARY: &str = "YmluYXJ5LWNvbnRlbnQ=";
    let (at, seen) = stub(vec![
        openai_call("get_request", json!({"id": "r1"})),
        openai_text("It uploads a photo."),
    ])
    .await;
    let ws = Fake::default();
    let form = json!([
        {"key": "photo", "type": "file", "fileName": "me.png", "contentType": "image/png", "value": FORM, "enabled": true},
        {"key": "caption", "type": "text", "value": "At the sea", "enabled": true},
    ]);
    let file = json!({"name": "raw.bin", "contentType": "application/zip", "data": BINARY});
    {
        let mut r = ws.request.lock().unwrap();
        r["formData"] = form.clone();
        r["bodyFile"] = file.clone();
    }
    let p = Provider {
        kind: Kind::Other,
        address: at,
        key: "provider-key".into(),
    };
    let context = Context {
        request_id: "r1".into(),
        ..Default::default()
    };
    chat(&ws, &p, &[user("What does this send?")], &context).await;
    let seen = seen.lock().unwrap();
    // The open request goes with the question, the read one with the second turn.
    assert_eq!(seen.len(), 2);
    for s in seen.iter() {
        assert!(!s.contains(FORM) && !s.contains(BINARY), "{s}");
        for kept in ["photo", "me.png", "image/png", "At the sea", "raw.bin"] {
            assert!(s.contains(kept), "{kept}: {s}");
        }
    }

    let a = args(json!({"id": "r1", "changes": {"url": "https://acme.test/upload"}}));
    let plan = tools::plan(&ws, "update_request", &a, &mask())
        .await
        .unwrap();
    tools::apply(&ws, &plan.change, &mask()).await.unwrap();
    let writes = ws.writes.lock().unwrap();
    let body = writes[0].2.as_ref().unwrap();
    assert_eq!((&body["formData"], &body["bodyFile"]), (&form, &file));
}

/// 2,000 requests in 20 folders of one collection, one URL with the secret in it.
fn large() -> Fake {
    let folders: Vec<Value> = (0..20)
        .map(|f| {
            let requests: Vec<Value> = (f * 100..(f + 1) * 100)
                .map(|i| {
                    let key = if i == 7 { SECRET } else { "none" };
                    let method = if i % 2 == 0 { "GET" } else { "POST" };
                    json!({"id": format!("n{i}"), "name": format!("Item {i}"), "method": method,
                        "url": format!("https://shop.test/v2/item-{i}/{key}")})
                })
                .collect();
            json!({"name": format!("Part {f}"), "requests": requests})
        })
        .collect();
    Fake {
        more: vec![json!({"id": "c3", "name": "Shop", "kind": "collection", "folders": folders})],
        ..Default::default()
    }
}

async fn read(ws: &Fake, tool: &str, a: Value) -> Value {
    let (v, _) = tools::read(ws, tool, &args(a), &mask()).await.unwrap();
    v
}

#[tokio::test]
async fn a_request_is_found_in_a_large_workspace() {
    let ws = large();
    let ids = |v: &Value| -> Vec<String> {
        let items = v.as_array().or(v["items"].as_array()).unwrap();
        items
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_string())
            .collect()
    };
    for (a, want) in [
        (json!({"q": "Item 1999"}), "n1999"),
        (json!({"q": "shop ITEM-1998/"}), "n1998"),
        (json!({"q": "v1/users"}), "r1"),
        (json!({"collection": "users api"}), "r1"),
    ] {
        assert_eq!(
            ids(&read(&ws, "find_requests", a.clone()).await),
            [want],
            "{a}"
        );
    }
    let one = read(&ws, "find_requests", json!({"q": "item-1999/"})).await;
    assert_eq!(
        one[0],
        json!({"id": "n1999", "name": "Item 1999", "method": "POST",
            "url": "https://shop.test/v2/item-1999/none", "collection": "Shop", "folder": "Part 19"})
    );
    let posts = json!({"collection": "c3", "folder": "part 3", "method": "post"});
    assert_eq!(ids(&read(&ws, "find_requests", posts).await).len(), 50);
    let none = read(&ws, "find_requests", json!({"q": "no such thing"})).await;
    assert_eq!(none, json!([]));
    let unknown = args(json!({"collection": "nope"}));
    assert!(
        tools::read(&ws, "find_requests", &unknown, &mask())
            .await
            .is_err()
    );

    // A secret is not shown, and can't be guessed by searching for a part of it.
    let hidden = read(&ws, "find_requests", json!({"q": "item-7/"})).await;
    assert_eq!(
        hidden[0]["url"],
        format!("https://shop.test/v2/item-7/{MASK}")
    );
    let guess = read(&ws, "find_requests", json!({"q": &SECRET[..5]})).await;
    assert_eq!(guess, json!([]));
}

#[tokio::test]
async fn a_long_list_says_what_is_left_out_and_goes_on() {
    let ws = large();
    let all = read(&ws, "list_collections", json!({})).await;
    let note = all["note"].as_str().unwrap();
    assert!(
        note.contains("2001 in all") && note.contains("find_requests"),
        "{note}"
    );
    assert_eq!(all["collections"][2]["requests"], 2000);
    let folder = &all["collections"][2]["folders"][19];
    assert_eq!(*folder, json!({"name": "Part 19", "requests": 100}));

    // Read on until the end: every request once.
    let (mut seen, mut offset) = (std::collections::BTreeSet::new(), 0);
    loop {
        let a = json!({"collection": "Shop", "offset": offset});
        let v = read(&ws, "find_requests", a).await;
        assert!(v.to_string().len() < 40_000);
        assert_eq!(v["total"], 2000);
        let items = v["items"].as_array().unwrap();
        seen.extend(items.iter().map(|r| r["id"].to_string()));
        offset += items.len();
        if offset == 2000 {
            assert_eq!(v["more"], "This is the end of the list.");
            break;
        }
        let more = v["more"].as_str().unwrap();
        assert!(more.starts_with(&format!("{} left out.", 2000 - offset)));
        assert!(more.contains(&format!("offset {offset} ")));
    }
    assert_eq!(seen.len(), 2000);

    // So many folders that they don't fit either.
    let folders: Vec<Value> = (0..3000)
        .map(|i| json!({"name": format!("Folder {i}"), "requests": [{"id": format!("f{i}"), "name": "A"}]}))
        .collect();
    let ws = Fake {
        more: vec![json!({"id": "c3", "name": "Shop", "kind": "collection", "folders": folders})],
        ..Default::default()
    };
    let all = read(&ws, "list_collections", json!({})).await;
    assert_eq!(
        all["collections"][2],
        json!({"id": "c3", "name": "Shop", "kind": "collection", "requests": 3000})
    );
    let some = read(&ws, "list_folders", json!({"collection": "Shop"})).await;
    assert_eq!(some["total"], 3000);
    let last = json!({"collection": "Shop", "offset": 2999});
    let last = read(&ws, "list_folders", last).await;
    assert_eq!(last["items"][0]["name"], "Folder 2999");
}
