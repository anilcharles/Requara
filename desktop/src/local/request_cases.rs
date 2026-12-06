//! The shared request-building cases (`testdata/request-cases.json` at the
//! repo root, issue #180), also run by the Go and web tests. Here the URL the
//! local send uses is checked against each case's `send`, and Copy as cURL's
//! URL and headers against its `curl`.

use super::*;

#[derive(Deserialize)]
struct Out {
    url: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    #[serde(default)]
    absent: Vec<String>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    note: String,
    request: serde_json::Value,
    send: Option<Out>,
    curl: Option<Out>,
    #[serde(default)]
    xfail: Vec<String>,
}

fn cases() -> Vec<Case> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../testdata/request-cases.json"
    );
    let text = std::fs::read_to_string(path).expect("read testdata/request-cases.json");
    let file: serde_json::Value = serde_json::from_str(&text).unwrap();
    let cases: Vec<Case> = serde_json::from_value(file["cases"].clone()).unwrap();
    assert!(!cases.is_empty(), "no cases in testdata/request-cases.json");
    cases
}

fn request(c: &Case) -> RequestDoc {
    let mut v = c.request.clone();
    v.as_object_mut()
        .unwrap()
        .entry("id")
        .or_insert_with(|| "case".into());
    serde_json::from_value(v).unwrap_or_else(|e| panic!("{}: {e}", c.name))
}

fn unquote(s: &str) -> String {
    s[1..s.len() - 1].replace("'\\''", "'")
}

/// The URL and headers of a cURL command, read back from its lines.
fn curl_parts(code: &str) -> (String, Vec<(String, String)>) {
    let lines: Vec<&str> = code.split(" \\\n").collect();
    let first = lines[0].strip_prefix("curl -X ").unwrap();
    let url = unquote(&first[first.find(' ').unwrap() + 1..]);
    let headers = lines[1..]
        .iter()
        .filter_map(|l| l.strip_prefix("  -H "))
        .map(|h| {
            let h = unquote(h);
            let (k, v) = h.split_once(": ").unwrap_or((&h, ""));
            (k.to_string(), v.to_string())
        })
        .collect();
    (url, headers)
}

fn diffs(want: &Out, url: &str, headers: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    if url != want.url {
        out.push(format!("url {url}, want {}", want.url));
    }
    let mut from = 0;
    for (k, v) in &want.headers {
        match headers
            .iter()
            .enumerate()
            .skip(from)
            .find(|(_, (gk, gv))| gk.eq_ignore_ascii_case(k) && gv == v)
        {
            Some((i, _)) => from = i + 1,
            None => out.push(format!("header {k}: {v} missing or out of order")),
        }
    }
    for name in &want.absent {
        if headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name)) {
            out.push(format!("header {name} shown, want none"));
        }
    }
    out
}

#[test]
fn shared_request_cases() {
    let mut failures = Vec::new();
    for c in cases() {
        let req = request(&c);
        let mut found = Vec::new();
        if let Some(want) = &c.send {
            match send_url(&req) {
                Ok(url) => found.extend(diffs(
                    &Out {
                        url: want.url.clone(),
                        headers: Vec::new(),
                        absent: Vec::new(),
                    },
                    url.as_str(),
                    &[],
                )),
                Err(e) => found.push(format!("send url failed: {e}")),
            }
        }
        if let Some(want) = &c.curl {
            let (url, headers) = curl_parts(&curl(&req));
            found.extend(diffs(want, &url, &headers));
        }
        let xfail = c.xfail.iter().any(|s| s == "desktop");
        if xfail && found.is_empty() {
            failures.push(format!(
                "{} ({}): marked xfail for desktop but passes now; remove \"desktop\" from its xfail",
                c.name, c.note
            ));
        } else if !xfail {
            failures.extend(
                found
                    .iter()
                    .map(|d| format!("{} ({}): {d}", c.name, c.note)),
            );
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}
