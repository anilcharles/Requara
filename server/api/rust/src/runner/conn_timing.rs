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
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{
    ClientSessionMemoryCache, ClientSessionStore, WebPkiServerVerifier, verify_server_name,
};
use rustls::crypto::{WebPkiSupportedAlgorithms, ring};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use tower::{Layer, Service};

use super::guard::{DnsFailure, LookupTimer, chain_has, is_ca_as_server};
use super::transport::BoxErr;

/// The connection marks of one send (Go's tracer fields).
#[derive(Debug, Default, Clone, Copy)]
pub struct ConnMarks {
    pub conn_start: Option<Instant>,
    pub conn_done: Option<Instant>,
    pub tls_start: Option<Instant>,
    pub tls_done: Option<Instant>,
    /// When a request was last sent: a connection was made. The done marks above are set for one
    /// that failed too, as Go's ConnectDone and TLSHandshakeDone are.
    pub wrote: Option<Instant>,
    /// When response headers last arrived, a redirect's included.
    pub first_byte: Option<Instant>,
    /// When the first connection was asked for (its lookup included).
    pub began: Option<Instant>,
    /// The TLS start of the connection being made.
    pub handshake: Option<Instant>,
}

pub type ConnTimer = Arc<Mutex<ConnMarks>>;

fn lock(t: &ConnTimer) -> std::sync::MutexGuard<'_, ConnMarks> {
    t.lock().unwrap_or_else(|e| e.into_inner())
}

/// Response headers arrived.
pub fn mark_first_byte(t: &ConnTimer) {
    lock(t).first_byte = Some(Instant::now());
}

/// The layer that times every connection the client makes. As in Go, the connect
/// start is the first one and the other marks are the last connection's.
#[derive(Clone)]
pub struct TimingLayer {
    pub marks: ConnTimer,
    pub lookup: Option<LookupTimer>,
    /// How long the TCP connection may take, and then the TLS handshake.
    pub limit: Duration,
}

/// Go's error for a server that takes the connection and doesn't finish the handshake
/// (its Transport's TLSHandshakeTimeout). It isn't the send's own timeout.
#[derive(Debug)]
struct HandshakeTimeout;

impl std::fmt::Display for HandshakeTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("net/http: TLS handshake timeout")
    }
}

impl std::error::Error for HandshakeTimeout {}

/// Waits for a connection within Go's two limits: one until TLS starts, one for the handshake.
async fn within<T>(
    fut: impl Future<Output = Result<T, BoxErr>>,
    began: Instant,
    marks: &ConnTimer,
    limit: Duration,
) -> Result<T, BoxErr> {
    tokio::pin!(fut);
    loop {
        let handshake = lock(marks).handshake;
        let at = handshake.unwrap_or(began) + limit;
        if let Ok(out) = tokio::time::timeout_at(at.into(), &mut fut).await {
            return out;
        }
        // TLS may have started while this waited: then the handshake has its own limit.
        if lock(marks).handshake == handshake {
            return Err(match handshake {
                Some(_) => HandshakeTimeout.into(),
                None => std::io::Error::from(std::io::ErrorKind::TimedOut).into(),
            });
        }
    }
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
    S: Service<R, Error = BoxErr>,
    S::Future: Send + 'static,
    S::Response: Send + 'static,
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
        let limit = self.layer.limit;
        {
            let mut m = lock(&marks);
            m.handshake = None;
            m.began.get_or_insert(began);
        }
        let fut = self.inner.call(req);
        Box::pin(async move {
            let out = within(fut, began, &marks, limit).await;
            let end = Instant::now();
            let dns_end = lookup
                .and_then(|l| *l.lock().unwrap_or_else(|e| e.into_inner()))
                .map(|d| d.1);
            // Without an address there was nothing to connect to.
            if let Err(e) = &out
                && chain_has::<DnsFailure>(e.as_ref()).is_some()
            {
                return out;
            }
            let mut m = lock(&marks);
            if out.is_ok() {
                m.wrote = Some(end);
            }
            if m.conn_start.is_none() {
                m.conn_start = Some(dns_end.map_or(began, |d| d.max(began)));
            }
            match m.handshake {
                Some(t) => {
                    m.conn_done = Some(t);
                    m.tls_start = Some(t);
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
        if m.handshake.is_none() {
            let now = Instant::now();
            m.handshake = Some(now);
            m.conn_done = Some(now); // also when the handshake never ends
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

/// The usual checks, with the reason Go gives when more than one is wrong: Go compares the name
/// before it looks for the issuer, rustls after.
///
/// One certificate the checks refuse is accepted, as Go does: a self-signed one marked as a CA
/// (what `openssl req -x509` makes) which is itself among the trusted certificates, so the person
/// or the system named exactly this one. Its dates are checked before its CA mark, its name here.
#[derive(Debug)]
struct GoChecks {
    checks: Arc<WebPkiServerVerifier>,
    trusted: Vec<CertificateDer<'static>>,
}

impl ServerCertVerifier for GoChecks {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let refused = match self
            .checks
            .verify_server_cert(cert, intermediates, name, ocsp, now)
        {
            Err(rustls::Error::InvalidCertificate(e)) => e,
            other => return other,
        };
        if !matches!(
            refused,
            CertificateError::ExpiredContext { .. } | CertificateError::NotValidYetContext { .. }
        ) {
            verify_server_name(&ParsedCertificate::try_from(cert)?, name)?;
        }
        if is_ca_as_server(&refused) && self.trusted.iter().any(|t| t == cert) {
            return Ok(ServerCertVerified::assertion());
        }
        Err(refused.into())
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.checks.verify_tls12_signature(m, c, d)
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.checks.verify_tls13_signature(m, c, d)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.checks.supported_verify_schemes()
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
        let mut trusted = native.clone();
        for pem in roots_pem {
            for c in CertificateDer::pem_slice_iter(pem.as_bytes()) {
                let c = c.ok()?;
                trusted.push(c.clone());
                store.add(c).ok()?;
            }
        }
        let checks = WebPkiServerVerifier::builder_with_provider(Arc::new(store), provider.clone())
            .build()
            .ok()?;
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(GoChecks { checks, trusted }))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Go gives the TCP connection 10 seconds and then the TLS handshake 10 of its own; only
    /// the first is reported as the send's timeout.
    #[tokio::test]
    async fn the_connect_and_the_handshake_each_have_a_limit() {
        let ms = Duration::from_millis;
        for (tls_after, want, phase) in [
            (None, "timed out", false),
            (Some(ms(150)), "net/http: TLS handshake timeout", true),
        ] {
            let marks = ConnTimer::default();
            let seen = marks.clone();
            let layer = TimingLayer {
                marks: marks.clone(),
                lookup: None,
                limit: ms(250),
            };
            let mut connect = layer.layer(tower::service_fn(move |_: ()| {
                let seen = seen.clone();
                async move {
                    if let Some(d) = tls_after {
                        tokio::time::sleep(d).await;
                        lock(&seen).handshake = Some(Instant::now());
                    }
                    std::future::pending::<Result<(), BoxErr>>().await
                }
            }));
            let start = Instant::now();
            let err = connect.call(()).await.unwrap_err();
            assert_eq!(err.to_string(), want);
            assert!(start.elapsed() >= ms(250) + tls_after.unwrap_or_default());
            let m = *lock(&marks);
            assert!(m.conn_done.is_some() && m.wrote.is_none());
            assert_eq!(m.tls_done.is_some(), phase);
        }
    }
}
