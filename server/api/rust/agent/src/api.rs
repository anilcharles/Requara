//! The agent's HTTP API: /health for anyone, /send for pages that hold the pairing token.

use std::sync::Arc;
use std::time::Duration;

use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::any,
};
use requara_engine::runner::native::Runner;
use requara_serve::{Limits, read_failure};
use serde_json::json;

use crate::send::{SendIn, SendOut, send};

/// The most a /send body can have: 10 MB as base64 inside JSON.
const MAX_REQUEST: usize = 20 << 20;

const UNPAIRED: &str =
    "This page isn't paired with the agent. Paste the agent's token in Requara → Preferences.";

/// The server's limits, except the read limit: the agent's clients are on this computer, so
/// link speed doesn't count, and a minute leaves room for a busy one. It covers the request
/// arriving only, so a send to a slow target runs for its own timeout.
pub const LIMITS: Limits = Limits {
    header: Duration::from_secs(10),
    read: Duration::from_secs(60),
    idle: Duration::from_secs(2 * 60),
};

struct Agent {
    token: String,
    runner: Runner,
}

pub fn router(token: String, runner: Runner) -> Router {
    Router::new()
        .route("/health", any(health))
        .route("/send", any(send_route))
        .layer(middleware::from_fn(cors))
        .with_state(Arc::new(Agent { token, runner }))
}

async fn health() -> String {
    json!({"name": "requara-agent", "version": "1"}).to_string()
}

async fn send_route(State(agent): State<Arc<Agent>>, req: Request) -> Response {
    if req.method() == Method::OPTIONS {
        return StatusCode::NO_CONTENT.into_response();
    }
    if req.method() != Method::POST {
        return (StatusCode::METHOD_NOT_ALLOWED, "POST only").into_response();
    }
    if !paired(req.headers(), &agent.token) {
        return (StatusCode::UNAUTHORIZED, answer(&SendOut::failed(UNPAIRED))).into_response();
    }
    let body = match axum::body::to_bytes(req.into_body(), MAX_REQUEST).await {
        Ok(b) => b,
        Err(e) => return read_failure(&e).into_response(),
    };
    match serde_json::from_slice::<SendIn>(&body) {
        Ok(asked) => answer(&send(&agent.runner, asked).await).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

fn answer(out: &SendOut) -> String {
    serde_json::to_string(out).unwrap_or_default()
}

/// Whether the page has the token. The comparison takes as long for a nearly right one.
fn paired(headers: &HeaderMap, token: &str) -> bool {
    let got = headers
        .get("x-requara-agent-token")
        .map_or(&b""[..], HeaderValue::as_bytes);
    got.len() == token.len()
        && got
            .iter()
            .zip(token.as_bytes())
            .fold(0, |differ, (a, b)| differ | (a ^ b))
            == 0
}

/// Lets any page talk to the agent; only paired pages (with the token) can send.
async fn cors(req: Request, next: Next) -> Response<Body> {
    let origin = req.headers().get(header::ORIGIN).cloned();
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    if let Some(o) = origin {
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, o);
        h.append(header::VARY, HeaderValue::from_static("Origin"));
    }
    for (name, value) in [
        ("access-control-allow-methods", "GET, POST, OPTIONS"),
        (
            "access-control-allow-headers",
            "Content-Type, X-Requara-Agent-Token",
        ),
        // Chrome's Private Network Access.
        ("access-control-allow-private-network", "true"),
        ("access-control-max-age", "600"),
        ("content-type", "application/json"),
    ] {
        h.insert(name, HeaderValue::from_static(value));
    }
    res
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::time::{Instant, sleep, timeout};

    use super::*;

    const PAIRING: &str = "ska_0123456789abcdef0123456789abcdef0123456789abcdef";

    async fn listen(router: Router, limits: Limits) -> String {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap().to_string();
        tokio::spawn(requara_serve::serve(
            l,
            router,
            limits,
            std::future::pending(),
        ));
        addr
    }

    async fn agent(limits: Limits) -> String {
        let runner = Runner::from_env(true, |_| String::new());
        listen(router(PAIRING.into(), runner), limits).await
    }

    /// Writes raw to a new connection (and with end, nothing more), and reads the answer until
    /// the agent closes it.
    async fn exchange(addr: &str, raw: &str, end: bool) -> String {
        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(raw.as_bytes()).await.unwrap();
        if end {
            c.shutdown().await.unwrap();
        }
        let mut got = Vec::new();
        timeout(Duration::from_secs(10), c.read_to_end(&mut got))
            .await
            .expect("the agent closes the connection")
            .unwrap();
        String::from_utf8(got).unwrap().to_lowercase()
    }

    async fn call(addr: &str, method: &str, path: &str, token: &str, body: &str) -> String {
        let raw = format!(
            "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nOrigin: https://requara.test\r\n\
             X-Requara-Agent-Token: {token}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        exchange(addr, &raw, false).await
    }

    #[tokio::test]
    async fn the_routes_and_their_cors_headers() {
        let a = agent(LIMITS).await;
        let health = call(&a, "GET", "/health", "", "").await;
        assert!(health.starts_with("http/1.1 200"), "{health}");
        assert!(health.contains(r#""name":"requara-agent""#), "{health}");
        assert!(health.contains("access-control-allow-origin: https://requara.test\r\n"));

        let preflight = call(&a, "OPTIONS", "/send", "", "").await;
        assert!(preflight.starts_with("http/1.1 204"), "{preflight}");
        assert!(
            preflight
                .contains("access-control-allow-headers: content-type, x-requara-agent-token\r\n")
        );
        assert!(preflight.contains("access-control-allow-private-network: true\r\n"));

        let wrong = call(&a, "GET", "/send", PAIRING, "").await;
        assert!(wrong.starts_with("http/1.1 405"), "{wrong}");
        let bad = call(&a, "POST", "/send", PAIRING, "{not json").await;
        assert!(bad.starts_with("http/1.1 400"), "{bad}");
    }

    #[tokio::test]
    async fn a_send_needs_the_pairing_token() {
        let a = agent(LIMITS).await;
        let body = format!(r#"{{"method":"GET","url":"http://{a}/health"}}"#);
        for token in ["", "ska_wrong", &PAIRING[..20], &PAIRING.replace('9', "8")] {
            let got = call(&a, "POST", "/send", token, &body).await;
            assert!(got.starts_with("http/1.1 401"), "{token}: {got}");
            assert!(got.contains("isn't paired"), "{got}");
        }
        let got = call(&a, "POST", "/send", PAIRING, &body).await;
        assert!(got.starts_with("http/1.1 200"), "{got}");
        assert!(got.contains(r#""status":200,"statustext":"ok""#), "{got}");
    }

    #[tokio::test]
    async fn a_body_that_stalls_or_is_cut_short_is_ended() {
        let a = agent(Limits {
            read: Duration::from_millis(300),
            ..LIMITS
        })
        .await;
        let part = format!(
            "POST /send HTTP/1.1\r\nHost: {a}\r\nX-Requara-Agent-Token: {PAIRING}\r\nContent-Length: 1000000\r\n\r\n{{\"method\":"
        );
        let got = exchange(&a, &part, false).await;
        assert!(got.starts_with("http/1.1 408"), "{got}");
        assert!(
            got.ends_with("the request took too long to arrive"),
            "{got}"
        );
        let got = exchange(&a, &part, true).await;
        assert!(got.starts_with("http/1.1 400"), "{got}");
        assert!(
            got.ends_with("the request was cut short before all of it arrived"),
            "{got}"
        );
    }

    #[tokio::test]
    async fn a_slow_target_outlives_the_read_limit() {
        let slow = Router::new().route(
            "/",
            any(|| async {
                sleep(Duration::from_millis(800)).await;
                "late but whole"
            }),
        );
        let target = listen(slow, LIMITS).await;
        let a = agent(Limits {
            read: Duration::from_millis(200),
            ..LIMITS
        })
        .await;
        let started = Instant::now();
        let body = format!(r#"{{"method":"GET","url":"http://{target}/","timeoutMs":10000}}"#);
        let got = call(&a, "POST", "/send", PAIRING, &body).await;
        assert!(got.contains(r#""status":200"#), "{got}");
        assert!(started.elapsed() >= Duration::from_millis(800));
    }
}
