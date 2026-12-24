//! A WebSocket connection from this computer. It runs on its own thread; what happens on it
//! comes back as [`Event`]s, in order, and the last one is always [`Event::Closed`].

use crate::local::Abort;
use anyhow::{Context as _, Result, anyhow, bail};
use futures::channel::mpsc::{Receiver, Sender, channel};
use futures::{SinkExt as _, StreamExt as _};
use reqwest::header::{HeaderMap, SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_PROTOCOL};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{Error, Message, handshake, protocol::Role};

/// The close codes a browser reports when the other side gave none: a close without a code,
/// and a connection that ended without a close.
const NO_STATUS: u16 = 1005;
const ABNORMAL: u16 = 1006;

/// How long the other side has to answer a close.
const CLOSE_WAIT: Duration = Duration::from_secs(3);

/// Events waiting for the window. A server that sends faster than they are shown waits.
const QUEUE: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Connected, with the subprotocol the server chose, if any.
    Open(String),
    Text(String),
    /// A binary message, as its size.
    Binary(usize),
    Error(String),
    Closed {
        code: u16,
        reason: String,
    },
}

enum Command {
    Send(String),
    Close,
}

/// The window's end of a connection. Dropping it disconnects.
pub struct Socket {
    commands: UnboundedSender<Command>,
    abort: Abort,
}

impl Socket {
    /// Starts connecting. An address or subprotocol that can't be used is an error here, and
    /// nothing is sent.
    pub fn connect(url: &str, protocols: &[String]) -> Result<(Socket, Receiver<Event>)> {
        let url = http_url(url)?;
        for (i, p) in protocols.iter().enumerate() {
            if !is_token(p) {
                bail!("The subprotocol “{p}” has characters that aren't allowed in one");
            }
            if protocols[..i].contains(p) {
                bail!("The subprotocol “{p}” is there twice");
            }
        }
        let protocols = protocols.to_vec();
        let (events, received) = channel(QUEUE);
        let (commands, todo) = unbounded_channel();
        let abort = Abort::default();
        let stop = abort.clone();
        std::thread::Builder::new()
            .name("websocket".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                match runtime {
                    Ok(rt) => rt.block_on(run(url, protocols, todo, stop, events)),
                    Err(e) => futures::executor::block_on(ended(events, e.into())),
                }
            })?;
        Ok((Socket { commands, abort }, received))
    }

    pub fn send(&self, text: String) {
        let _ = self.commands.send(Command::Send(text));
    }

    /// Closes the connection, or gives up on one that isn't there yet.
    pub fn close(&self) {
        let _ = self.commands.send(Command::Close);
        self.abort.cancel();
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.close();
    }
}

/// Whether `url` starts as a WebSocket address does.
pub fn is_ws_url(url: &str) -> bool {
    url.split_once("://")
        .is_some_and(|(s, _)| s.eq_ignore_ascii_case("ws") || s.eq_ignore_ascii_case("wss"))
}

/// The address of the HTTP request that opens the WebSocket.
fn http_url(url: &str) -> Result<reqwest::Url> {
    if !is_ws_url(url) {
        bail!("A WebSocket URL starts with ws:// or wss://");
    }
    // "http" for the two letters "ws": wss becomes https.
    let mut url = reqwest::Url::parse(&format!("http{}", &url[2..]))
        .map_err(|e| anyhow!("This isn't a valid URL: {e}"))?;
    url.set_fragment(None);
    Ok(url)
}

/// A name as HTTP headers allow it (RFC 9110, `token`).
fn is_token(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// The error with its causes. reqwest names the address in its own; the log has it already.
fn text_of(e: reqwest::Error) -> String {
    format!("{:#}", anyhow::Error::from(e.without_url()))
}

async fn ended(mut events: Sender<Event>, e: anyhow::Error) {
    let _ = events.send(Event::Error(format!("{e:#}"))).await;
    let _ = events.send(closed(ABNORMAL, "")).await;
}

fn closed(code: u16, reason: &str) -> Event {
    Event::Closed {
        code,
        reason: reason.into(),
    }
}

async fn run(
    url: reqwest::Url,
    protocols: Vec<String>,
    commands: UnboundedReceiver<Command>,
    abort: Abort,
    mut events: Sender<Event>,
) {
    let opened = tokio::select! {
        opened = open(url, &protocols) => opened,
        _ = abort.cancelled() => {
            let _ = events.send(closed(ABNORMAL, "")).await;
            return;
        }
    };
    match opened {
        Ok((stream, protocol)) => {
            let _ = events.send(Event::Open(protocol)).await;
            let last = talk(stream, commands, &abort, &mut events).await;
            let _ = events.send(last).await;
        }
        Err(e) => ended(events, e).await,
    }
}

/// The opening handshake (RFC 6455, section 4), as an HTTP request that is upgraded.
async fn open(
    url: reqwest::Url,
    protocols: &[String],
) -> Result<(WebSocketStream<reqwest::Upgraded>, String)> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("Requara-Desktop/", env!("CARGO_PKG_VERSION")))
        .http1_only()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let key = handshake::client::generate_key();
    let mut request = client
        .get(url)
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", &key);
    if !protocols.is_empty() {
        request = request.header(SEC_WEBSOCKET_PROTOCOL, protocols.join(", "));
    }
    let answer = request.send().await.map_err(|e| anyhow!(text_of(e)))?;
    let status = answer.status();
    if status != reqwest::StatusCode::SWITCHING_PROTOCOLS {
        bail!("The server didn't open a WebSocket: it answered {status}");
    }
    let header = |h: &HeaderMap, name| {
        h.get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let headers = answer.headers();
    if header(headers, SEC_WEBSOCKET_ACCEPT) != handshake::derive_accept_key(key.as_bytes()) {
        bail!("The server's answer isn't a WebSocket's: its Sec-WebSocket-Accept is wrong");
    }
    let protocol = header(headers, SEC_WEBSOCKET_PROTOCOL);
    if !protocol.is_empty() && !protocols.contains(&protocol) {
        bail!("The server chose the subprotocol “{protocol}”, which wasn't asked for");
    }
    let stream = answer
        .upgrade()
        .await
        .map_err(|e| anyhow!(text_of(e)))
        .context("The connection ended while opening")?;
    let stream = WebSocketStream::from_raw_socket(stream, Role::Client, None).await;
    Ok((stream, protocol))
}

/// Passes messages both ways until the connection ends; returns how it ended.
async fn talk(
    stream: WebSocketStream<reqwest::Upgraded>,
    mut commands: UnboundedReceiver<Command>,
    abort: &Abort,
    events: &mut Sender<Event>,
) -> Event {
    let (mut out, mut incoming) = stream.split();
    // Reading goes on while a message is being written: a server that answers before it has
    // read everything would otherwise wait for us as we wait for it.
    let write = async {
        while let Some(command) = commands.recv().await {
            let done = match command {
                // A failed write also ends the reading side, which says what went wrong.
                Command::Send(text) => out.send(Message::text(text)).await.is_err(),
                Command::Close => {
                    let _ = out.send(Message::Close(None)).await;
                    true
                }
            };
            if done {
                break;
            }
        }
        futures::future::pending::<()>().await
    };
    let read = async {
        // The window may be gone (its tab was closed): the close is still answered.
        while let Some(message) = incoming.next().await {
            let event = match message {
                Ok(Message::Text(text)) => Event::Text(text.to_string()),
                Ok(Message::Binary(data)) => Event::Binary(data.len()),
                Ok(Message::Close(frame)) => {
                    // The next reads send our answer and wait for the server to hang up.
                    let rest = async { while let Some(Ok(_)) = incoming.next().await {} };
                    let _ = tokio::time::timeout(CLOSE_WAIT, rest).await;
                    return match frame {
                        Some(f) => closed(f.code.into(), &f.reason),
                        None => closed(NO_STATUS, ""),
                    };
                }
                Ok(_) => continue, // pings are answered by the library
                Err(Error::ConnectionClosed | Error::AlreadyClosed) => break,
                Err(e) => {
                    let _ = events.send(Event::Error(e.to_string())).await;
                    break;
                }
            };
            let _ = events.send(event).await;
        }
        closed(ABNORMAL, "")
    };
    let give_up = async {
        abort.cancelled().await;
        tokio::time::sleep(CLOSE_WAIT).await;
    };
    tokio::select! {
        last = read => last,
        _ = write => closed(ABNORMAL, ""),
        _ = give_up => closed(ABNORMAL, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Reply, TestServer, ws_server};

    fn next(events: &mut Receiver<Event>) -> Event {
        futures::executor::block_on(events.next()).expect("one more event")
    }

    fn connect(url: &str, protocols: &[&str]) -> (Socket, Receiver<Event>) {
        let protocols: Vec<String> = protocols.iter().map(|p| p.to_string()).collect();
        Socket::connect(url, &protocols).unwrap()
    }

    fn refused(url: &str, protocols: &[&str]) -> String {
        let protocols: Vec<String> = protocols.iter().map(|p| p.to_string()).collect();
        Socket::connect(url, &protocols)
            .err()
            .expect("refused")
            .to_string()
    }

    #[test]
    fn messages_go_both_ways_and_disconnect_closes() {
        let (url, seen) = ws_server();
        let (socket, mut events) = connect(&format!("{url}/live?a=1#part"), &[]);
        assert_eq!(next(&mut events), Event::Open(String::new()));
        assert_eq!(seen.recv().unwrap(), "/live?a=1");
        socket.send("hello".into());
        assert_eq!(next(&mut events), Event::Text("hello".into()));
        socket.send("binary".into());
        assert_eq!(next(&mut events), Event::Binary(3));
        socket.close();
        assert_eq!(next(&mut events), closed(NO_STATUS, ""));
        assert_eq!(futures::executor::block_on(events.next()), None);
    }

    #[test]
    fn a_message_larger_than_the_buffers_comes_back_whole() {
        let (url, _seen) = ws_server();
        let (socket, mut events) = connect(&url, &[]);
        next(&mut events);
        let big = "é".repeat(4_000_000);
        socket.send(big.clone());
        socket.send(big.clone());
        assert!(next(&mut events) == Event::Text(big.clone()));
        assert!(next(&mut events) == Event::Text(big));
    }

    #[test]
    fn the_servers_choice_of_subprotocol_is_said() {
        let (url, _seen) = ws_server();
        let (_socket, mut events) = connect(&url, &["graphql-ws", "v1.chat"]);
        assert_eq!(next(&mut events), Event::Open("v1.chat".into()));
    }

    #[test]
    fn a_close_from_the_server_has_its_code_and_reason() {
        let (url, _seen) = ws_server();
        let (socket, mut events) = connect(&url, &[]);
        next(&mut events);
        socket.send("bye".into());
        assert_eq!(next(&mut events), closed(4001, "see you"));
    }

    #[test]
    fn a_connection_that_drops_ends_as_abnormal() {
        let (url, _seen) = ws_server();
        let (socket, mut events) = connect(&url, &[]);
        next(&mut events);
        socket.send("drop".into());
        assert!(matches!(next(&mut events), Event::Error(_)));
        assert_eq!(next(&mut events), closed(ABNORMAL, ""));
    }

    #[test]
    fn a_server_that_refuses_is_named_with_its_status() {
        let server = TestServer::start(|_| Reply::text(403, "no"));
        let (_socket, mut events) = connect(&server.url.replace("http", "ws"), &[]);
        assert_eq!(
            next(&mut events),
            Event::Error("The server didn't open a WebSocket: it answered 403 Forbidden".into())
        );
        assert_eq!(next(&mut events), closed(ABNORMAL, ""));
        let seen = server.seen();
        assert_eq!(seen.header("upgrade"), Some("websocket"));
        assert_eq!(seen.header("sec-websocket-protocol"), None);
    }

    #[test]
    fn a_server_that_never_answers_can_be_given_up_on() {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (socket, mut events) = connect(&format!("ws://{}", silent.local_addr().unwrap()), &[]);
        socket.close();
        assert_eq!(next(&mut events), closed(ABNORMAL, ""));
    }

    #[test]
    fn what_cannot_be_used_is_refused_before_anything_is_sent() {
        assert_eq!(
            refused("https://x.test", &[]),
            "A WebSocket URL starts with ws:// or wss://"
        );
        assert!(refused("wss://", &[]).starts_with("This isn't a valid URL"));
        assert!(refused("ws://x.test", &["a b"]).contains("“a b”"));
        assert!(refused("ws://x.test", &["a", "a"]).contains("twice"));
        let https = |u| http_url(u).unwrap().to_string();
        assert_eq!(https("wss://x.test/a"), "https://x.test/a");
        assert_eq!(https("WSS://x.test/S"), "https://x.test/S");
        assert_eq!(https("WS://x.test/S"), "http://x.test/S");
    }
}
