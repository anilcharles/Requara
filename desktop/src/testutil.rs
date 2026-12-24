//! Test helpers: an HTTP server inside the test process, on 127.0.0.1, that
//! records what it was sent. No test needs the internet.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// One request as the server received it.
#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    /// Path and query exactly as on the request line.
    pub target: String,
    /// In the order received; names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Seen {
    /// The value of the header, when it was sent exactly once.
    pub fn header(&self, name: &str) -> Option<&str> {
        let all = self.headers(name);
        (all.len() == 1).then(|| all[0])
    }

    pub fn headers(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
            .collect()
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).expect("a JSON request body")
    }
}

pub struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
    /// A `Location` header, for redirects.
    pub location: Option<String>,
    /// A `WWW-Authenticate` header, for auth challenges.
    pub challenge: Option<String>,
}

impl Reply {
    pub fn redirect(to: &str) -> Self {
        Reply {
            location: Some(to.into()),
            ..Reply::text(302, "")
        }
    }

    pub fn json(status: u16, body: &str) -> Self {
        Reply {
            status,
            content_type: "application/json",
            body: body.into(),
            location: None,
            challenge: None,
        }
    }

    pub fn text(status: u16, body: &str) -> Self {
        Reply {
            status,
            content_type: "text/plain",
            body: body.into(),
            location: None,
            challenge: None,
        }
    }
}

pub struct TestServer {
    /// `http://127.0.0.1:<port>`
    pub url: String,
    seen: Receiver<Seen>,
    stop: Arc<AtomicBool>,
}

impl TestServer {
    /// Answers every request with what `reply` returns for it.
    pub fn start(reply: impl Fn(&Seen) -> Reply + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free local port");
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, seen) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(stream) = stream {
                    let _ = serve(stream, &reply, &tx);
                }
            }
        });
        TestServer { url, seen, stop }
    }

    /// Answers every request with `200 {"ok":true}`.
    pub fn echo() -> Self {
        Self::start(|_| Reply::json(200, r#"{"ok":true}"#))
    }

    /// The next request the server received.
    pub fn seen(&self) -> Seen {
        self.seen
            .recv_timeout(Duration::from_secs(10))
            .expect("the server received a request")
    }

    /// Every request that arrived and `seen` hasn't returned yet.
    pub fn drain(&self) -> Vec<Seen> {
        self.seen.try_iter().collect()
    }

    /// How many requests arrived that `seen` hasn't returned yet.
    pub fn pending(&self) -> usize {
        self.drain().len()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accept loop so the thread ends.
        let _ = TcpStream::connect(self.url.trim_start_matches("http://"));
    }
}

fn serve(
    mut stream: TcpStream,
    reply: &impl Fn(&Seen) -> Reply,
    tx: &Sender<Seen>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Ok(()); // the wake-up connection from Drop
    };
    let mut headers = vec![];
    loop {
        let mut h = String::new();
        reader.read_line(&mut h)?;
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    let length = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    let seen = Seen {
        method: method.to_string(),
        target: target.to_string(),
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    };
    let r = reply(&seen);
    let _ = tx.send(seen);
    let no_body = r.status == 204 || method == "HEAD";
    write!(
        stream,
        "HTTP/1.1 {} Test\r\nContent-Type: {}\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n",
        r.status,
        r.content_type,
        if r.status == 204 { 0 } else { r.body.len() },
        r.location
            .map(|l| format!("Location: {l}\r\n"))
            .unwrap_or_default()
            + &r.challenge
                .map(|c| format!("WWW-Authenticate: {c}\r\n"))
                .unwrap_or_default(),
    )?;
    if !no_body {
        stream.write_all(r.body.as_bytes())?;
    }
    stream.flush()
}

/// A WebSocket server: its `ws://127.0.0.1:<port>` address and the path of each connection.
/// It picks the last subprotocol offered and sends each message back, except "binary" (three
/// bytes come back), "bye" (it closes with code 4001) and "drop" (it hangs up).
pub fn ws_server() -> (String, Receiver<String>) {
    use futures::{SinkExt as _, StreamExt as _};
    use tokio_tungstenite::tungstenite::{
        Message,
        handshake::server::{Request, Response},
        protocol::CloseFrame,
    };
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free local port");
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (tx, seen) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            let talk = async move {
                stream.set_nonblocking(true).unwrap();
                let stream = tokio::net::TcpStream::from_std(stream).unwrap();
                #[allow(clippy::result_large_err)] // the library's own signature
                let greet = |request: &Request, mut response: Response| {
                    let _ = tx.send(request.uri().to_string());
                    let offered = request.headers().get("sec-websocket-protocol");
                    if let Some(last) = offered
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.split(", ").last())
                    {
                        (response.headers_mut())
                            .insert("sec-websocket-protocol", last.parse().unwrap());
                    }
                    Ok(response)
                };
                let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(stream, greet).await else {
                    return;
                };
                while let Some(Ok(message)) = ws.next().await {
                    let Message::Text(text) = message else {
                        continue;
                    };
                    let _ = match text.as_str() {
                        "drop" => return,
                        "binary" => ws.send(Message::binary(vec![1, 2, 3])).await,
                        "bye" => {
                            let code = 4001.into();
                            let reason = "see you".into();
                            ws.close(Some(CloseFrame { code, reason })).await
                        }
                        _ => ws.send(Message::Text(text)).await,
                    };
                }
            };
            std::thread::spawn(move || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(talk)
            });
        }
    });
    (url, seen)
}
