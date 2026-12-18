//! Connection timing for the timeline (#904). Go reads httptrace's connect, TLS and
//! request-sent marks; reqwest 0.12 exposes none of them, so they are taken here:
//!
//! - a tower layer round the connector times the whole connection (connect, a
//!   proxy's CONNECT or SOCKS handshake, and TLS), and
//! - for https, the client's own rustls config carries a session store whose
//!   first lookup runs when the ClientHello is built. That is the moment the TCP
//!   connection ended and the TLS handshake began.
//!
//! The config is built here only for the timings; if its inputs cannot be parsed the
//! send falls back to reqwest's own TLS (same checks, no TLS phase).
//! "Request sent" starts when the connection is ready; the moment hyper finishes
//! writing is not observable, so it ends there too (a zero-length phase).

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Instant;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{ClientSessionMemoryCache, ClientSessionStore};
use rustls::crypto::{WebPkiSupportedAlgorithms, ring};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use tower::{Layer, Service};

use super::guard::LookupTimer;

/// The connection marks of one send (Go's tracer fields).
#[derive(Debug, Default, Clone, Copy)]
pub struct ConnMarks {
    pub conn_start: Option<Instant>,
    pub conn_done: Option<Instant>,
    pub tls_start: Option<Instant>,
    pub tls_done: Option<Instant>,
    /// The last connection was made: only then is a request sent on it. The done marks above
    /// are set for one that failed too, as Go's ConnectDone and TLSHandshakeDone are.
    pub connected: bool,
}

pub type ConnTimer = Arc<Mutex<ConnMarks>>;

fn lock(t: &ConnTimer) -> std::sync::MutexGuard<'_, ConnMarks> {
    t.lock().unwrap_or_else(|e| e.into_inner())
}

/// The layer that times every connection the client makes. As in Go, the connect
/// start is the first one and the other marks are the last connection's.
#[derive(Clone)]
pub struct TimingLayer {
    pub marks: ConnTimer,
    pub lookup: Option<LookupTimer>,
}

impl<S> Layer<S> for TimingLayer {
    type Service = Timed<S>;
    fn layer(&self, inner: S) -> Timed<S> {
        Timed {
            inner,
            layer: self.clone(),
        }
    }
}

#[derive(Clone)]
pub struct Timed<S> {
    inner: S,
    layer: TimingLayer,
}

impl<S, R> Service<R> for Timed<S>
where
    S: Service<R>,
    S::Future: Send + 'static,
    S::Response: Send + 'static,
    S::Error: Send + 'static,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<S::Response, S::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: R) -> Self::Future {
        let began = Instant::now();
        let marks = self.layer.marks.clone();
        let lookup = self.layer.lookup.clone();
        {
            // A connection that starts afresh forgets the last one's TLS marks.
            let mut m = lock(&marks);
            m.tls_start = None;
            m.tls_done = None;
        }
        let fut = self.inner.call(req);
        Box::pin(async move {
            let out = fut.await;
            let end = Instant::now();
            let dns_end = lookup
                .and_then(|l| *l.lock().unwrap_or_else(|e| e.into_inner()))
                .map(|d| d.1);
            let mut m = lock(&marks);
            m.connected = out.is_ok();
            if m.conn_start.is_none() {
                m.conn_start = Some(dns_end.map_or(began, |d| d.max(began)));
            }
            match m.tls_start {
                Some(t) => {
                    m.conn_done = Some(t);
                    m.tls_done = Some(end);
                }
                None => m.conn_done = Some(end),
            }
            out
        })
    }
}

/// Wraps the memory cache; the first lookup of a handshake marks the TLS start.
#[derive(Debug)]
struct MarkingStore {
    inner: ClientSessionMemoryCache,
    marks: ConnTimer,
}

impl MarkingStore {
    fn mark(&self) {
        let mut m = lock(&self.marks);
        if m.tls_start.is_none() {
            m.tls_start = Some(Instant::now());
        }
    }
}

impl ClientSessionStore for MarkingStore {
    fn set_kx_hint(&self, s: ServerName<'static>, g: rustls::NamedGroup) {
        self.inner.set_kx_hint(s, g)
    }
    fn kx_hint(&self, s: &ServerName<'_>) -> Option<rustls::NamedGroup> {
        self.mark();
        self.inner.kx_hint(s)
    }
    fn set_tls12_session(
        &self,
        s: ServerName<'static>,
        v: rustls::client::Tls12ClientSessionValue,
    ) {
        self.inner.set_tls12_session(s, v)
    }
    fn tls12_session(&self, s: &ServerName<'_>) -> Option<rustls::client::Tls12ClientSessionValue> {
        self.mark();
        self.inner.tls12_session(s)
    }
    fn remove_tls12_session(&self, s: &ServerName<'static>) {
        self.inner.remove_tls12_session(s)
    }
    fn insert_tls13_ticket(
        &self,
        s: ServerName<'static>,
        v: rustls::client::Tls13ClientSessionValue,
    ) {
        self.inner.insert_tls13_ticket(s, v)
    }
    fn take_tls13_ticket(
        &self,
        s: &ServerName<'static>,
    ) -> Option<rustls::client::Tls13ClientSessionValue> {
        self.mark();
        self.inner.take_tls13_ticket(s)
    }
}

/// Go's InsecureSkipVerify: any certificate is accepted.
#[derive(Debug)]
struct AcceptAny(WebPkiSupportedAlgorithms);

impl ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.0)
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.0)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_schemes()
    }
}

// ring's provider is deprecated for its post-quantum note only (as in jobs/smtp.rs).
#[allow(deprecated)]
/// The TLS config for a send: the system roots plus the request's CA certificates,
/// the client certificate, and the marking store. None when a PEM cannot be read.
pub fn tls_config(
    verify: bool,
    roots_pem: &[String],
    identity_pem: Option<&str>,
    marks: ConnTimer,
) -> Option<ClientConfig> {
    let provider = Arc::new(ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .ok()?;
    let builder = if verify {
        let mut store = RootCertStore::empty();
        static NATIVE: std::sync::OnceLock<Vec<CertificateDer<'static>>> =
            std::sync::OnceLock::new();
        let native = NATIVE.get_or_init(|| rustls_native_certs::load_native_certs().certs);
        store.add_parsable_certificates(native.iter().cloned());
        for pem in roots_pem {
            for c in CertificateDer::pem_slice_iter(pem.as_bytes()) {
                store.add(c.ok()?).ok()?;
            }
        }
        builder.with_root_certificates(store)
    } else {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAny(
                provider.signature_verification_algorithms,
            )))
    };
    let mut cfg = match identity_pem {
        Some(pem) => {
            let chain: Vec<CertificateDer<'static>> =
                CertificateDer::pem_slice_iter(pem.as_bytes())
                    .collect::<Result<_, _>>()
                    .ok()?;
            let key = PrivateKeyDer::from_pem_slice(pem.as_bytes()).ok()?;
            builder.with_client_auth_cert(chain, key).ok()?
        }
        None => builder.with_no_client_auth(),
    };
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    cfg.resumption = rustls::client::Resumption::store(Arc::new(MarkingStore {
        inner: ClientSessionMemoryCache::new(8),
        marks,
    }));
    Some(cfg)
}
