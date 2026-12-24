//! The shared request-building cases (testdata/request-cases.json at the repo root, issue #180):
//! the web and desktop tests read the same file. Here each request is sent to a local server and
//! what arrives is checked.

use requara_engine::runner::{native::Runner, spec::Spec};
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const HOST: &str = "http://api.example.test";

#[derive(Deserialize)]
struct Cases {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    note: String,
    request: serde_json::Value,
    send: Option<Sent>,
}

#[derive(Deserialize)]
struct Sent {
    url: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    #[serde(default)]
    absent: Vec<String>,
}

/// Answers one request and gives its head: the target, and the headers.
async fn receive(listener: &TcpListener) -> (String, Vec<(String, String)>) {
    let (mut sock, _) = listener.accept().await.unwrap();
    let mut buf = Vec::new();
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let mut chunk = [0u8; 4096];
        let n = sock.read(&mut chunk).await.unwrap();
        assert!(n > 0, "the request ended early");
        buf.extend_from_slice(&chunk[..n]);
    }
    sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.lines();
    let target = lines.next().unwrap().split(' ').nth(1).unwrap().to_string();
    let headers = lines
        .take_while(|l| !l.is_empty())
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.to_lowercase(), v.trim().to_string()))
        .collect();
    (target, headers)
}

#[tokio::test]
async fn requests_are_built_as_the_shared_cases_say() {
    let file: Cases =
        serde_json::from_str(include_str!("../../../../../testdata/request-cases.json")).unwrap();
    assert!(!file.cases.is_empty());
    for case in file.cases {
        let Some(want) = case.send else { continue };
        let what = format!("{} ({})", case.name, case.note);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let here = format!("http://{}", listener.local_addr().unwrap());
        let mut spec: Spec = serde_json::from_value(case.request).unwrap();
        spec.url = spec.url.replacen(HOST, &here, 1);
        let runner = Runner {
            allow_private_network: true,
            ..Default::default()
        };
        let ((target, headers), res) = tokio::join!(
            receive(&listener),
            runner.send(spec, Default::default(), vec![])
        );
        assert_eq!(res.error, "", "{what}");
        assert_eq!(format!("{HOST}{target}"), want.url, "{what}: sent");
        assert_eq!(res.url.replacen(&here, HOST, 1), want.url, "{what}: shown");
        for (name, value) in want.headers {
            assert!(
                headers.contains(&(name.to_lowercase(), value.clone())),
                "{what}: want {name}: {value} in {headers:?}"
            );
        }
        for name in want.absent {
            assert!(
                headers.iter().all(|(k, _)| *k != name.to_lowercase()),
                "{what}: {name} is sent: {headers:?}"
            );
        }
    }
}
