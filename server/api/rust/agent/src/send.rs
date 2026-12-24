//! Sends one request for a paired page, with the server's own network client.

use std::collections::BTreeMap;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use requara_engine::runner::{
    native::Runner,
    pipeline::{Call, Vars},
    send::SendResult,
    spec::{Settings, Spec},
    wording::status_text,
};
use serde::{Deserialize, Serialize};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// What a page asks for.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SendIn {
    pub method: String,
    pub url: String,
    pub headers: Option<BTreeMap<String, String>>,
    /// Base64.
    pub body: String,
    pub timeout_ms: i64,
    pub follow_redirects: Option<bool>,
    #[serde(rename = "verifyTLS")]
    pub verify_tls: Option<bool>,
}

/// What it gets back.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendOut {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    /// Base64, at most 10 MB of bytes.
    pub body: String,
    pub duration_ms: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

impl SendOut {
    pub fn failed(error: impl Into<String>) -> Self {
        Self {
            error: error.into(),
            ..Self::default()
        }
    }
}

pub async fn send(runner: &Runner, asked: SendIn) -> SendOut {
    let Ok(body) = STANDARD.decode(&asked.body) else {
        return SendOut::failed("body isn't base64");
    };
    let timeout = match Duration::from_millis(asked.timeout_ms.max(0) as u64) {
        t if t.is_zero() || t > MAX_TIMEOUT => DEFAULT_TIMEOUT,
        t => t,
    };
    let spec = Spec {
        settings: Settings {
            follow_redirects: asked.follow_redirects,
            verify_ssl: asked.verify_tls,
            ..Settings::default()
        },
        ..Spec::default()
    };
    let call = Call {
        spec: &spec,
        vars: &Vars::new(),
        method: if asked.method.is_empty() {
            "GET"
        } else {
            &asked.method
        },
        url: &asked.url,
        // Only a Digest answer reads it, and the page makes those itself.
        uri: String::new(),
        headers: &asked.headers.unwrap_or_default(),
        body: &body,
        timeout,
    };
    let mut res = SendResult::new(&asked.method);
    match runner.exchange(&call, &mut res).await {
        // A body that broke off is passed on as far as it came.
        Some(a) => SendOut {
            status: a.status,
            status_text: status_text(a.status).to_string(),
            headers: a.headers.into_iter().map(|h| (h.key, h.value)).collect(),
            body: STANDARD.encode(&a.body),
            duration_ms: a.duration.as_millis() as i64,
            error: String::new(),
        },
        None => SendOut {
            duration_ms: res.duration_ms,
            ..SendOut::failed(res.error)
        },
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::{
        Router,
        http::{HeaderMap, Method, StatusCode, Uri},
        response::Redirect,
        routing::{any, get},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    fn runner() -> Runner {
        Runner::from_env(true, |_| String::new())
    }

    async fn target() -> String {
        let router = Router::new()
            .route(
                "/v1/things",
                any(
                    |method: Method, uri: Uri, h: HeaderMap, body: String| async move {
                        let one = h.get("x-one").map_or("", |v| v.to_str().unwrap());
                        (
                            StatusCode::CREATED,
                            [("X-Reply", "yes")],
                            format!("{method} {uri} {one} {body}"),
                        )
                    },
                ),
            )
            .route("/redirect", get(|| async { Redirect::to("/landed") }))
            .route("/landed", get(|| async { "landed" }))
            .route(
                "/slow",
                get(|| async { tokio::time::sleep(Duration::from_millis(400)).await }),
            );
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async { axum::serve(l, router).await });
        url
    }

    /// A TLS server with a certificate nobody trusts.
    async fn secure_target() -> String {
        let made = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
        let key = rustls::pki_types::PrivateKeyDer::try_from(made.signing_key.serialize_der());
        #[allow(deprecated)]
        let ring = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = rustls::ServerConfig::builder_with_provider(ring)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![made.cert.der().clone()], key.unwrap())
            .unwrap();
        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("https://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                let Ok(mut s) = tls.accept(s).await else {
                    continue;
                };
                let _ = s.read(&mut [0; 4096]).await;
                let answer = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\ntls";
                let _ = s.write_all(answer).await;
                let _ = s.shutdown().await;
            }
        });
        url
    }

    fn get_url(url: impl Into<String>) -> SendIn {
        SendIn {
            method: "GET".into(),
            url: url.into(),
            ..SendIn::default()
        }
    }

    #[tokio::test]
    async fn the_request_goes_out_as_asked() {
        let out = send(
            &runner(),
            SendIn {
                method: "POST".into(),
                url: target().await + "/v1/things?a=1",
                headers: Some([("X-One".to_string(), "1".to_string())].into()),
                body: STANDARD.encode(r#"{"name":"x"}"#),
                ..SendIn::default()
            },
        )
        .await;
        assert_eq!(
            (out.status, &*out.status_text, &*out.error),
            (201, "Created", "")
        );
        let body = String::from_utf8(STANDARD.decode(&out.body).unwrap()).unwrap();
        assert_eq!(body, r#"POST /v1/things?a=1 1 {"name":"x"}"#);
        let reply = out
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("x-reply"));
        assert_eq!(reply.map(|(_, v)| v.as_str()), Some("yes"));
    }

    #[tokio::test]
    async fn options_and_errors() {
        let (url, r) = (target().await, runner());
        let landed = send(&r, get_url(format!("{url}/redirect"))).await;
        assert_eq!(landed.status, 200, "redirects are followed by default");
        let mut stay = get_url(format!("{url}/redirect"));
        stay.follow_redirects = Some(false);
        assert_eq!(send(&r, stay).await.status, 303);

        let mut slow = get_url(format!("{url}/slow"));
        slow.timeout_ms = 50;
        assert_eq!(send(&r, slow).await.error, "Timed out after 50ms");

        let secure = secure_target().await;
        let refused = send(&r, get_url(&secure)).await;
        assert!(refused.error.contains("x509"), "{refused:?}");
        let mut trusting = get_url(&secure);
        trusting.verify_tls = Some(false);
        assert_eq!(send(&r, trusting).await.status, 200);

        let mut bad = get_url(&url);
        bad.body = "%%% not base64".into();
        assert_eq!(send(&r, bad).await.error, "body isn't base64");
        let mut bad = get_url(&url);
        bad.method = "BAD METHOD".into();
        assert!(!send(&r, bad).await.error.is_empty());
        let nobody = send(&r, get_url("http://127.0.0.1:1/")).await;
        assert_eq!(
            (nobody.status, nobody.error.as_str()),
            (0, "Connection refused")
        );
    }
}
