//! Go's slow-client limits on the real router (internal/api/httpserver_test.go and the timeout
//! cases of bodyread_test.go): a body that does not arrive in time is answered 408 in each
//! route's own shape, one cut short 400, and the limit ends once the body has arrived.
//!
//! Needs REQUARA_TEST_DATABASE_URL (a role that may CREATE DATABASE); without it the tests
//! print a skip and pass.

mod support;

use std::net::SocketAddr;
use std::time::Duration;

use requara_server::events::Event;
use requara_server::serve::{Limits, serve};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const TOO_SLOW: &str = "The request took too long to arrive";
const CUT_SHORT: &str = "The request was cut short before all of it arrived";

fn read_limit(ms: u64) -> Limits {
    Limits {
        read: Duration::from_millis(ms),
        ..Limits::default()
    }
}

async fn start(env: &support::Env, limits: Limits) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(serve(
        listener,
        env.router.clone(),
        limits,
        std::future::pending(),
    ));
    addr
}

/// Sends head (request line and headers, without the blank line) promising 1000 bytes of
/// body, then sent; cut closes the client's side. Returns everything the server answered
/// until it closed the connection; fails when it keeps it open.
async fn stalled(addr: SocketAddr, head: &str, sent: &str, cut: bool) -> String {
    let mut c = TcpStream::connect(addr).await.unwrap();
    c.write_all(format!("{head}\r\nHost: test\r\nContent-Length: 1000\r\n\r\n{sent}").as_bytes())
        .await
        .unwrap();
    if cut {
        c.shutdown().await.unwrap();
    }
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), c.read_to_end(&mut out))
        .await
        .expect("the server kept the connection open")
        .unwrap();
    String::from_utf8_lossy(&out).into_owned()
}

fn status(answer: &str) -> u16 {
    answer
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

fn body(answer: &str) -> &str {
    answer.split("\r\n\r\n").nth(1).unwrap_or("").trim()
}

fn header<'a>(answer: &'a str, name: &str) -> &'a str {
    answer
        .split("\r\n\r\n")
        .next()
        .unwrap_or("")
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim())
        })
        .unwrap_or("")
}

fn json_error(msg: &str) -> String {
    json!({ "error": msg }).to_string()
}

#[tokio::test]
async fn a_body_that_stalls_is_ended_by_the_server() {
    let Some(env) = support::setup("srv_stall").await else {
        return;
    };
    let (_, owner) = env.one_workspace().await;
    let addr = start(&env, read_limit(300)).await;
    let head = format!(
        "POST /api/requests HTTP/1.1\r\nAuthorization: Bearer {owner}\r\nContent-Type: application/json"
    );

    let a = stalled(addr, &head, r#"{"name":""#, false).await;
    assert_eq!(status(&a), 408, "{a}");
    assert_eq!(body(&a), json_error(TOO_SLOW), "{a}");

    // A byte at a time, never the whole body.
    let mut c = TcpStream::connect(addr).await.unwrap();
    c.write_all(
        format!("{head}\r\nHost: test\r\nContent-Length: 1000\r\n\r\n{{\"name\":\"").as_bytes(),
    )
    .await
    .unwrap();
    let (mut r, mut w) = c.into_split();
    let trickle = tokio::spawn(async move {
        while w.write_all(b"a").await.is_ok() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), r.read_to_end(&mut out))
        .await
        .expect("the server kept the connection open");
    trickle.abort();
    let a = String::from_utf8_lossy(&out);
    assert_eq!(status(&a), 408, "{a}");

    // Refused before the body is read: the server does not wait for the rest.
    let a = stalled(
        addr,
        "POST /api/requests HTTP/1.1\r\nAuthorization: Bearer nobody\r\nContent-Type: application/json",
        "",
        false,
    )
    .await;
    assert_eq!(status(&a), 401, "{a}");

    assert_eq!(env.count("requests", &[]).await, 0, "a request was stored");
    env.done().await;
}

/// With the real limits: a JSON body just under the 5 MB readJSON takes is saved, and the same
/// connection then serves the next request.
#[tokio::test]
async fn the_largest_body_passes() {
    let Some(env) = support::setup("srv_large").await else {
        return;
    };
    let (_, owner) = env.one_workspace().await;
    let addr = start(&env, Limits::default()).await;
    let text = (5 << 20) - (1 << 10);
    let big = json!({"name": "big", "method": "POST", "url": "https://example.test", "bodyMode": "raw", "body": "a".repeat(text)}).to_string();
    let next = json!({"name": "next"}).to_string();
    let mut c = TcpStream::connect(addr).await.unwrap();
    for (b, close) in [(&big, ""), (&next, "Connection: close\r\n")] {
        c.write_all(
            format!(
                "POST /api/requests HTTP/1.1\r\nHost: test\r\nAuthorization: Bearer {owner}\r\n{close}Content-Length: {}\r\n\r\n{b}",
                b.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    }
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(30), c.read_to_end(&mut out))
        .await
        .unwrap()
        .unwrap();
    let out = String::from_utf8_lossy(&out);
    assert_eq!(out.matches("HTTP/1.1 201").count(), 2, "{:.300}", out);
    assert_eq!(
        env.count(
            "requests WHERE name = 'big' AND length(body) = $1::int",
            &[&text.to_string()]
        )
        .await,
        1,
        "the request was not stored whole"
    );
    env.done().await;
}

/// The read limit is on the request only: the mock-call stream outlives it.
#[tokio::test]
async fn the_stream_outlives_the_read_limit() {
    let Some(env) = support::setup("srv_stream").await else {
        return;
    };
    let (ws, owner) = env.one_workspace().await;
    let addr = start(&env, read_limit(200)).await;
    let mut c = TcpStream::connect(addr).await.unwrap();
    c.write_all(
        format!(
            "GET /api/mocks/stream HTTP/1.1\r\nHost: test\r\nAuthorization: Bearer {owner}\r\n\r\n"
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    env.state.hub.publish(
        &ws,
        &Event {
            kind: "mock_call".into(),
            data: "late",
        },
    );
    let mut seen = String::new();
    let mut buf = [0u8; 4096];
    let found = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let n = c.read(&mut buf).await.unwrap();
            assert!(n > 0, "the stream was closed: {seen}");
            seen.push_str(&String::from_utf8_lossy(&buf[..n]));
            if seen.contains("data: ") && seen.contains("late") {
                return;
            }
        }
    })
    .await;
    assert!(found.is_ok(), "no event on the stream: {seen}");
    assert!(seen.starts_with("HTTP/1.1 200"), "{seen}");
    env.done().await;
}

#[tokio::test]
async fn a_stalled_upload_is_answered_408_and_one_cut_short_400() {
    let Some(env) = support::setup("srv_upload").await else {
        return;
    };
    let (_, owner) = env.one_workspace().await;
    let addr = start(&env, read_limit(300)).await;
    let head = format!(
        "POST /api/apis/import HTTP/1.1\r\nAuthorization: Bearer {owner}\r\nContent-Type: multipart/form-data; boundary=xyz"
    );
    let part =
        "--xyz\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.json\"\r\n\r\n{";
    let a = stalled(addr, &head, part, false).await;
    assert_eq!(status(&a), 408, "{a}");
    assert_eq!(body(&a), json_error(TOO_SLOW), "{a}");
    let a = stalled(addr, &head, part, true).await;
    assert_eq!(status(&a), 400, "{a}");
    assert_eq!(body(&a), json_error(CUT_SHORT), "{a}");
    env.done().await;
}

/// The "Continue" form of an email sign-in link.
#[tokio::test]
async fn an_email_verify_form_that_does_not_arrive() {
    let Some(env) = support::setup("srv_email").await else {
        return;
    };
    let addr = start(&env, read_limit(300)).await;
    let head =
        "POST /auth/email/verify HTTP/1.1\r\nContent-Type: application/x-www-form-urlencoded";
    let a = stalled(addr, head, "token=a", false).await;
    assert_eq!(status(&a), 408, "{a}");
    assert_eq!(body(&a), json_error(TOO_SLOW), "{a}");
    let a = stalled(addr, head, "token=a", true).await;
    assert_eq!(status(&a), 400, "{a}");
    assert_eq!(body(&a), json_error(CUT_SHORT), "{a}");
    env.done().await;
}

/// The identity provider's POST: every failure goes to the sign-in page.
#[tokio::test]
async fn a_saml_form_that_does_not_arrive() {
    let Some(env) = support::setup("srv_saml").await else {
        return;
    };
    let addr = start(&env, read_limit(300)).await;
    let a = stalled(
        addr,
        "POST /auth/saml/corp/acs HTTP/1.1\r\nContent-Type: application/x-www-form-urlencoded",
        "SAMLResponse=a",
        false,
    )
    .await;
    assert_eq!(status(&a), 302, "{a}");
    let to = url::Url::parse(header(&a, "location")).expect("a Location");
    let error = to
        .query_pairs()
        .find(|(k, _)| k == "error")
        .map(|(_, v)| v.into_owned());
    assert_eq!(error.as_deref(), Some(TOO_SLOW), "{a}");
    env.done().await;
}
