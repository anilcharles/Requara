//! The Go sandbox tests (sandbox_test.go, scopes_test.go), ported: each test
//! asserts what the Go test asserts, on the same scripts. The Go-only checks
//! (TestWasmMatchesModule, TestColdStartNotChargedToScript) stay in Go: one
//! compares the Go module with its copy, the other runs a separate process.

use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use super::{
    engine::empty_root,
    run::{self, TIME_LIMIT},
    types::{Info, Input, Output, Request, Response, Scopes, SubRequest, SubResponse, Vars},
};

fn vars(pairs: &[(&str, &str)]) -> Vars {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn get_input(method: &str, url: &str) -> Input {
    Input {
        request: Request {
            method: method.into(),
            url: url.into(),
            ..Request::default()
        },
        ..Input::default()
    }
}

fn run_ok(script: &str, input: Input) -> Output {
    run::run(script, input).expect("run")
}

fn canned(status: i64, body: &str) -> SubResponse {
    SubResponse {
        status,
        status_text: "OK".into(),
        headers: vars(&[("content-type", "application/json")]),
        body: body.into(),
        time: 5,
        error: String::new(),
    }
}

#[test]
fn real_limit_is_two_seconds() {
    assert_eq!(TIME_LIMIT, Duration::from_secs(2));
}

#[test]
fn tests_and_env() {
    let input = Input {
        response: Some(Response {
            status: 201,
            body: r#"{"id":"ch_1","captured":false,"amount":4200}"#.into(),
            time: 12,
            ..Response::default()
        }),
        request: Request {
            method: "POST".into(),
            url: "http://x".into(),
            ..Request::default()
        },
        ..Input::default()
    };
    let out = run_ok(
        r#"
test("returns 201", () => expect(res.status).toBe(201));
test("is uncaptured", () => expect(res.json.captured).toBe(false));
test("fails", () => expect(res.json.amount).toBe(1));
env.set("charge_id", res.json.id);
console.log("done", 1);
"#,
        input,
    );
    assert_eq!(out.error, "");
    assert_eq!(out.tests.len(), 3);
    assert!(
        out.tests[0].pass && out.tests[1].pass && !out.tests[2].pass,
        "{:?}",
        out.tests
    );
    assert_eq!(out.env.get("charge_id").map(String::as_str), Some("ch_1"));
    assert_eq!(out.logs, vec!["done 1".to_string()]);
}

#[test]
fn pre_request_mutation() {
    let input = Input {
        env: vars(&[("k", "1")]),
        ..get_input("GET", "http://x")
    };
    let out = run_ok(r#"req.headers["X-Sig"] = "abc" + env.get("k");"#, input);
    assert_eq!(
        out.request.headers.get("X-Sig").map(String::as_str),
        Some("abc1")
    );
}

#[test]
fn infinite_loop_times_out() {
    let start = Instant::now();
    let out = run_ok("while (true) {}", Input::default());
    assert_eq!(out.error, "script timed out after 2s");
    assert!(
        start.elapsed() >= TIME_LIMIT,
        "stopped after {:?}",
        start.elapsed()
    );
}

#[test]
fn memory_limit_stops_scripts() {
    // The one-time module compile is not the script's time (Go warms in the same way).
    super::engine::warm();
    for script in [
        "const a = []; let s = \"x\"; while (true) { s += s; a.push(s); }",
        "const a = []; while (true) a.push(new ArrayBuffer(4 << 20));",
        "new ArrayBuffer(64 << 20);",
    ] {
        let out = run_ok(script, Input::default());
        // "out of memory" is the cap stopping the script. A time-limit stop would
        // hide a missing cap, so it is not accepted here.
        assert_eq!(out.error, "out of memory", "{script}");
    }
}

#[test]
fn memory_below_limit_is_allowed() {
    let out = run_ok(
        "const a = []; for (let i = 0; i < 6; i++) a.push(new ArrayBuffer(4 << 20)); console.log(a.length)",
        Input::default(),
    );
    assert_eq!(out.error, "");
    assert_eq!(out.logs, vec!["6".to_string()]);
}

#[test]
fn scripts_see_no_filesystem() {
    for script in [
        "console.log(typeof std, typeof os)",
        "console.log(String(globalThis.std && std.loadFile('/sandbox.go')))",
    ] {
        let out = run_ok(script, Input::default());
        for l in &out.logs {
            assert!(
                !l.contains("package sandbox") && !l.contains("object"),
                "{script}: {:?}",
                out.logs
            );
        }
    }
    let dir = empty_root().expect("sandbox root");
    assert_eq!(
        std::fs::read_dir(&dir).expect("read root").count(),
        0,
        "{}",
        dir.display()
    );
}

#[test]
fn postman_scripts_run_unchanged() {
    let input = Input {
        request: Request {
            method: "GET".into(),
            url: "https://x.test/a".into(),
            headers: vars(&[("Accept", "application/json")]),
            ..Request::default()
        },
        response: Some(Response {
            status: 200,
            headers: vars(&[("content-type", "application/json")]),
            body: r#"{"id":"o1","items":[1,2],"ok":true}"#.into(),
            time: 42,
        }),
        env: vars(&[("base", "https://x.test")]),
        ..Input::default()
    };
    let out = run_ok(
        r#"
pm.test("status", () => pm.response.to.have.status(200));
pm.test("ok", () => pm.response.to.be.ok);
pm.test("json", () => { const b = pm.response.json(); pm.expect(b.id).to.equal("o1"); pm.expect(b.items).to.have.lengthOf(2); pm.expect(b).to.have.property("ok", true); pm.expect(b.items).to.include(2); });
pm.test("header", () => pm.response.to.have.header("Content-Type"));
pm.test("time", () => pm.expect(pm.response.responseTime).to.be.below(1000));
pm.test("not", () => pm.expect(1).to.not.equal(2));
pm.test("fails", () => pm.expect("a").to.be.a("number"));
pm.environment.set("orderId", pm.response.json().id);
pm.collectionVariables.set("seen", pm.variables.get("base"));
tests["legacy"] = responseCode.code === 200;
"#,
        input.clone(),
    );
    assert_eq!(out.error, "");
    let passed = |name: &str| out.tests.iter().any(|t| t.name == name && t.pass);
    for name in ["status", "ok", "json", "header", "time", "not", "legacy"] {
        assert!(passed(name), "{name} should pass: {:?}", out.tests);
    }
    assert!(!passed("fails"), "a failing assertion passed");
    assert_eq!(out.env.get("orderId").map(String::as_str), Some("o1"));
    assert_eq!(
        out.env.get("seen").map(String::as_str),
        Some("https://x.test"),
        "env {:?}",
        out.env
    );

    let pre = run_ok(
        r#"pm.request.headers.add({key: "X-Trace", value: pm.variables.replaceIn("{{base}}/t")});"#,
        Input {
            request: input.request.clone(),
            env: input.env.clone(),
            ..Input::default()
        },
    );
    assert_eq!(
        pre.request.headers.get("X-Trace").map(String::as_str),
        Some("https://x.test/t")
    );
}

#[test]
fn variable_scopes() {
    let input = Input {
        request: Request {
            method: "GET".into(),
            url: "http://x".into(),
            ..Request::default()
        },
        env: vars(&[("host", "env.example"), ("who", "data")]),
        scopes: Some(Scopes {
            globals: vars(&[("host", "global.example"), ("g", "1")]),
            collection: vars(&[("host", "collection.example"), ("c", "2")]),
            environment: vars(&[("host", "env.example")]),
            data: vars(&[("who", "data")]),
        }),
        info: Info {
            request_name: "List orders".into(),
            request_id: String::new(),
            iteration: 3,
        },
        ..Input::default()
    };
    let out = run_ok(
        r#"
console.log(pm.variables.get("host"), pm.globals.get("host"), pm.collectionVariables.get("host"), pm.environment.get("host"), pm.iterationData.get("who"));
console.log(pm.info.requestName, pm.info.iteration, pm.variables.has("g"), pm.environment.has("g"));
pm.globals.set("g", 10);
pm.collectionVariables.set("c", "20");
pm.environment.set("e", {a: 1});
pm.variables.set("local", "only now");
pm.iterationData.set("who", "ignored");
postman.setGlobalVariable("legacy", "yes");
console.log(pm.variables.get("local"), pm.variables.get("g"), pm.variables.replaceIn("{{host}}/{{c}}"));
"#,
        input,
    );
    assert_eq!(out.error, "");
    assert_eq!(
        out.logs,
        vec![
            "env.example global.example collection.example env.example data",
            "List orders 3 true false",
            "only now 10 env.example/20",
        ]
    );
    assert_eq!(out.globals.get("g").map(String::as_str), Some("10"));
    assert_eq!(out.globals.get("legacy").map(String::as_str), Some("yes"));
    assert_eq!(out.collection.get("c").map(String::as_str), Some("20"));
    assert_eq!(out.env.get("e").map(String::as_str), Some(r#"{"a":1}"#));
    assert_eq!(out.local.get("local").map(String::as_str), Some("only now"));
    assert_eq!(
        out.env.len(),
        1,
        "only the environment's own changes belong in Env: {:?}",
        out.env
    );
}

#[test]
fn send_request_sends_and_answers() {
    let sent: Mutex<Vec<SubRequest>> = Mutex::new(Vec::new());
    let mut send = |r: SubRequest| {
        let answer = if r.url.contains("down") {
            SubResponse {
                error: "Connection refused".into(),
                ..SubResponse::default()
            }
        } else {
            canned(200, &format!(r#"{{"access_token":"t-{}"}}"#, r.method))
        };
        sent.lock().unwrap().push(r);
        answer
    };
    let out = run::run_with(
        r#"
console.log("start");
pm.sendRequest({
  url: "https://id.example/token", method: "POST",
  header: [{ key: "Accept", value: "application/json" }, { key: "X-Off", value: "1", disabled: true }],
  body: { mode: "urlencoded", urlencoded: [{ key: "grant_type", value: "client_credentials" }, { key: "scope", value: "a b" }] },
}, (err, res) => {
  pm.environment.set("token", res.json().access_token);
  pm.test("token ok", () => res.to.have.status(200));
});
pm.sendRequest("https://down.example/").then(() => console.log("no"), (e) => console.log("failed:", e.message));
pm.sendRequest({ url: "https://api.example/x", method: "put", body: { mode: "raw", raw: "{}" } }).then((r) => console.log("then", r.code));
console.log("end");
"#,
        get_input("GET", "http://x"),
        Some(&mut send),
    )
    .expect("run");
    let sent = sent.into_inner().unwrap();
    assert_eq!(out_error(&out), "");
    assert_eq!(sent.len(), 3, "{sent:?}");
    let first = &sent[0];
    assert_eq!(first.method, "POST");
    assert_eq!(first.body, "grant_type=client_credentials&scope=a%20b");
    assert_eq!(
        first.headers.get("Accept").map(String::as_str),
        Some("application/json")
    );
    assert_eq!(
        first.headers.get("Content-Type").map(String::as_str),
        Some("application/x-www-form-urlencoded")
    );
    assert!(!first.headers.contains_key("X-Off"));
    assert_eq!(sent[1].method, "GET");
    assert_eq!(sent[2].method, "PUT");
    assert_eq!(sent[2].body, "{}");
    assert_eq!(out.env.get("token").map(String::as_str), Some("t-POST"));
    assert_eq!(out.tests.len(), 1);
    assert!(out.tests[0].pass);
    assert_eq!(
        out.logs.join("|"),
        "start|failed: Connection refused|then 200|end"
    );
}

/// Each call gets its own answer, also when a test() catches what stops the script for it.
#[test]
fn send_request_inside_tests_gets_its_own_answers() {
    let mut sent = Vec::new();
    let mut send = |r: SubRequest| {
        sent.push(r.url.clone());
        canned(200, &format!("{:?}", r.url))
    };
    let out = run::run_with(
        r#"
pm.test("a", () => { pm.sendRequest("https://x.example/a", (err, res) => { pm.expect(res.json()).to.equal("https://x.example/a"); }); });
pm.test("b", () => { pm.sendRequest("https://x.example/b", (err, res) => { pm.expect(res.json()).to.equal("https://x.example/b"); }); });
"#,
        get_input("GET", "http://x"),
        Some(&mut send),
    )
    .expect("run");
    assert_eq!(results(&out), ["a: ok", "b: ok"]);
    assert_eq!(sent, ["https://x.example/a", "https://x.example/b"]);
}

/// The tests as "name: ok" or "name: why it failed".
fn results(out: &Output) -> Vec<String> {
    let why = |pass: bool, error: &str| if pass { "ok".into() } else { error.to_string() };
    (out.tests.iter())
        .map(|t| format!("{}: {}", t.name, why(t.pass, &t.error)))
        .collect()
}

#[test]
fn an_async_test_is_waited_for() {
    let mut send = |_: SubRequest| canned(201, "{}");
    let out = run::run_with(
        r#"
pm.test("throws", async () => { pm.expect(1).to.equal(2); });
pm.test("later", async () => { await null; throw new Error("no"); });
pm.test("promise", () => Promise.reject(new Error("bad")));
pm.test("fine", async () => { const r = await pm.sendRequest("https://x.example/"); r.to.have.status(201); });
pm.test("sync", () => {});
(async () => {
  const r = await pm.sendRequest("https://x.example/2");
  pm.test("in a function", () => r.to.have.status(201));
  pm.environment.set("code", r.code);
})();
"#,
        get_input("GET", "http://x"),
        Some(&mut send),
    )
    .expect("run");
    assert_eq!(out_error(&out), "");
    assert_eq!(
        results(&out),
        [
            "throws: expected 1 to equal 2",
            "later: no",
            "promise: bad",
            "fine: ok",
            "sync: ok",
            "in a function: ok",
        ]
    );
    assert_eq!(out.env.get("code").map(String::as_str), Some("201"));

    let out = run_ok(
        "pm.test(\"x\", () => new Promise(() => {}))",
        Input::default(),
    );
    assert_eq!(results(&out), ["x: the test's promise never settled"]);
}

fn out_error(out: &Output) -> &str {
    &out.error
}

#[test]
fn send_request_limits() {
    let calls = Arc::new(Mutex::new(0usize));
    let counter = calls.clone();
    let mut send = move |_: SubRequest| {
        *counter.lock().unwrap() += 1;
        canned(204, "")
    };
    let out = run::run_with(
        "for (let i = 0; i < 50; i++) pm.sendRequest(\"https://x.example/\" + i);",
        Input::default(),
        Some(&mut send),
    )
    .expect("run");
    assert_eq!(*calls.lock().unwrap(), super::types::MAX_SUB_REQUESTS);
    assert!(out.error.contains("at most"), "{}", out.error);

    let out = run_ok("pm.sendRequest(\"https://x.example/\")", Input::default());
    assert!(out.error.contains("isn't available"), "{}", out.error);
}

/// Two runs at once: the second must not be stopped by the first one's limit.
/// The slow run times out at its 2 s limit. The busy run starts after 1 s and
/// runs for 1.2 s, so it is still going when the slow run's limit passes. With
/// one shared engine that tick would stop it; with one engine per run it does not.
#[test]
fn parallel_runs_do_not_cut_each_other() {
    let slow = thread::spawn(|| run_ok("while (true) {}", Input::default()));
    thread::sleep(Duration::from_millis(1000));
    let busy = thread::spawn(|| {
        run_ok(
            "const t = Date.now(); while (Date.now() - t < 1200) {} console.log('done');",
            Input::default(),
        )
    });
    let busy = busy.join().expect("busy run");
    let slow = slow.join().expect("slow run");
    assert_eq!(slow.error, "script timed out after 2s");
    assert_eq!(
        busy.error, "",
        "the second run was stopped by the first one's limit"
    );
    assert_eq!(busy.logs, vec!["done".to_string()]);
}

/// The async wrapper: a run on the blocking pool, so a script of up to 2 s never
/// holds an async worker thread.
#[tokio::test]
async fn async_run_gives_the_same_output() {
    let out = super::run::run_async(
        "console.log('a', 1); pm.environment.set('k', 'v');".to_string(),
        Input::default(),
    )
    .await
    .expect("run");
    assert_eq!(out.error, "");
    assert_eq!(out.logs, vec!["a 1".to_string()]);
    assert_eq!(out.env.get("k").map(String::as_str), Some("v"));
}
