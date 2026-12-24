//! Runs every case of fixtures/cases.json and compares what requara-cli printed, wrote and
//! sent with fixtures/expected.json, byte for byte. The recording was made with the Go
//! requara-cli that this one replaced (#789), so a change in it is a change for the people and
//! MCP clients that use it.
//!
//! After an intended change: `REQUARA_CLI_RECORD=1 cargo test -p requara-cli --test recorded`,
//! and read the diff. REQUARA_CLI_BIN names another binary to run.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};

/// The headers a recording keeps.
const HEADERS: [&str; 4] = [
    "authorization",
    "content-type",
    "x-workspace",
    "x-requara-client",
];

#[test]
fn every_case_does_what_was_recorded() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    let cases: BTreeMap<String, Value> = serde_json::from_str(&read("cases.json")).unwrap();
    let got: Map<String, Value> = cases.iter().map(|(n, c)| (n.clone(), run(c))).collect();
    if std::env::var_os("REQUARA_CLI_RECORD").is_some() {
        let text = serde_json::to_string_pretty(&got).unwrap() + "\n";
        std::fs::write(dir.join("expected.json"), text).unwrap();
        return;
    }
    let want: Map<String, Value> = serde_json::from_str(&read("expected.json")).unwrap();
    let mut wrong = vec![];
    for (name, got) in &got {
        let want = want.get(name).unwrap_or(&Value::Null);
        for part in ["exit", "stdout", "stderr", "files", "requests"] {
            if got[part] != want[part] {
                let show = |v: &Value| match v {
                    Value::String(s) => s.clone(),
                    v => format!("{v:#}"),
                };
                let (want, got) = (show(&want[part]), show(&got[part]));
                wrong.push(format!("{name}: {part}\n--- want\n{want}\n--- got\n{got}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
    assert_eq!(
        got.len(),
        want.len(),
        "cases and recordings differ in number"
    );
}

fn run(case: &Value) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let dir_text = dir.path().to_str().unwrap().to_string();
    for (name, content) in case["files"].as_object().into_iter().flatten() {
        std::fs::write(dir.path().join(name), content.as_str().unwrap()).unwrap();
    }
    let requests = Arc::new(Mutex::new(vec![]));
    let server = serve(case["answers"].clone(), requests.clone());
    let fill = |s: &str| s.replace("{server}", &server).replace("{dir}", &dir_text);

    let bin = std::env::var("REQUARA_CLI_BIN")
        .unwrap_or_else(|_| env!("CARGO_BIN_EXE_requara-cli").to_string());
    let mut command = Command::new(bin);
    command
        .args(
            case["args"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| fill(a.as_str().unwrap())),
        )
        .env_clear()
        .envs(
            case["env"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, v)| (k, fill(v.as_str().unwrap()))),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for message in case["stdin"].as_array().into_iter().flatten() {
        // A string is a line as it is; anything else is a message.
        let line = match message {
            Value::String(s) => s.clone(),
            v => v.to_string(),
        };
        let _ = writeln!(stdin, "{line}");
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let text = |b: &[u8]| {
        String::from_utf8(b.to_vec())
            .unwrap()
            .replace(&server, "{server}")
            .replace(&dir_text, "{dir}")
    };
    let files: Map<String, Value> = case["reads"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|name| {
            let name = name.as_str().unwrap();
            let content = std::fs::read(dir.path().join(name)).map(|b| text(&b));
            (name.to_string(), json!(content.ok()))
        })
        .collect();
    let requests = requests.lock().unwrap().clone();
    json!({
        "exit": out.status.code(),
        "stdout": text(&out.stdout),
        "stderr": text(&out.stderr),
        "files": files,
        "requests": requests,
    })
}

/// Plays the Requara server: answers is by "METHOD path", each {status, body} or just the body.
/// Returns its address.
fn serve(answers: Value, requests: Arc<Mutex<Vec<Value>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let _ = exchange(stream.unwrap(), &answers, &requests);
        }
    });
    address
}

fn exchange(
    stream: TcpStream,
    answers: &Value,
    requests: &Mutex<Vec<Value>>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let Some((request, _)) = line.trim_end().rsplit_once(' ') else {
        return Ok(());
    };
    let request = request.to_string();
    let mut headers = Map::new();
    let mut length = 0;
    loop {
        line.clear();
        reader.read_line(&mut line)?;
        let Some((name, value)) = line.trim_end().split_once(": ") else {
            break;
        };
        let name = name.to_ascii_lowercase();
        if name == "content-length" {
            length = value.parse().unwrap();
        }
        if HEADERS.contains(&name.as_str()) {
            headers.insert(name, value.into());
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let body = String::from_utf8(body).unwrap();
    requests
        .lock()
        .unwrap()
        .push(json!({"request": request, "headers": headers, "body": body}));

    let answer = answers.get(&request).cloned();
    let answer = answer.unwrap_or(json!({"status": "404 Not Found", "body": ""}));
    let status = answer.get("status").and_then(Value::as_str);
    let body = match answer.as_str().or(answer["body"].as_str()) {
        Some(s) => s.to_string(),
        None => answer.to_string(),
    };
    let mut stream = reader.into_inner();
    write!(
        stream,
        "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        status.unwrap_or("200 OK"),
        body.len()
    )
}
