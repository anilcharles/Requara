//! The OpenBao client's TLS settings, as the Go client (openbao api v2, configureTLS and
//! loadCACerts) reads them:
//!
//! - BAO_CACERT (a file), BAO_CACERT_BYTES (PEM) and BAO_CAPATH (a directory, read recursively)
//!   are all added to the system's trusted certificates. A file or PEM value without a
//!   certificate is an error; a file in BAO_CAPATH without one is skipped.
//! - BAO_CLIENT_CERT and BAO_CLIENT_KEY (files), or BAO_CLIENT_CERT_BYTES and
//!   BAO_CLIENT_KEY_BYTES (PEM): the certificate sent when OpenBao asks for one. The files win
//!   over the values; a certificate without its key, or a key without its certificate, is an
//!   error.
//! - BAO_TLS_SERVER_NAME: the name OpenBao's certificate is checked against instead of the host
//!   of BAO_ADDR. Go also sends it as the TLS server name (SNI); here the host of BAO_ADDR is
//!   sent, which only matters to a server that picks its certificate by that name.
//! - BAO_SKIP_VERIFY: no check of OpenBao's certificate at all.

use std::{path::Path, sync::Arc};

use anyhow::{Context, Result, anyhow, bail};
use rustls::{
    DigitallySignedStruct, RootCertStore, SignatureScheme,
    client::{
        WebPkiServerVerifier,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject},
};

use super::bao_var;

/// The TLS configuration for the OpenBao client.
pub(super) fn config(
    env: &dyn Fn(&str) -> Option<String>,
    skip_verify: bool,
) -> Result<rustls::ClientConfig> {
    // ring, as the rest of the server's TLS (runner, SMTP).
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .context("openbao tls")?;
    let verifier: Arc<dyn ServerCertVerifier> = if skip_verify {
        Arc::new(NoCheck(provider.clone()))
    } else {
        let roots = Arc::new(roots(env)?);
        let webpki = WebPkiServerVerifier::builder_with_provider(roots, provider.clone())
            .build()
            .context("openbao tls")?;
        match bao_var(env, "BAO_TLS_SERVER_NAME") {
            Some(name) => Arc::new(Named {
                name: ServerName::try_from(name.clone())
                    .map_err(|_| anyhow!("BAO_TLS_SERVER_NAME {name:?} is not a host name"))?,
                inner: webpki,
            }),
            None => webpki,
        }
    };
    let builder = builder
        .dangerous()
        .with_custom_certificate_verifier(verifier);
    let mut cfg = match client_identity(env)? {
        Some((certs, key)) => builder
            .with_client_auth_cert(certs, key)
            .context("openbao client certificate")?,
        None => builder.with_no_client_auth(),
    };
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(cfg)
}

/// The system's certificates plus BAO_CACERT, BAO_CACERT_BYTES and BAO_CAPATH.
fn roots(env: &dyn Fn(&str) -> Option<String>) -> Result<RootCertStore> {
    let mut roots = RootCertStore::empty();
    // As Go, a system store that can't be read leaves only the configured certificates.
    for c in rustls_native_certs::load_native_certs().certs {
        let _ = roots.add(c);
    }
    if let Some(path) = bao_var(env, "BAO_CACERT") {
        let pem = std::fs::read(&path).with_context(|| format!("BAO_CACERT {path}"))?;
        let added = add_pem(&mut roots, &pem);
        if added == 0 {
            bail!("BAO_CACERT {path}: no certificate in it");
        }
    }
    if let Some(pem) = bao_var(env, "BAO_CACERT_BYTES")
        && add_pem(&mut roots, pem.as_bytes()) == 0
    {
        bail!("BAO_CACERT_BYTES: no certificate in it");
    }
    if let Some(dir) = bao_var(env, "BAO_CAPATH") {
        add_dir(&mut roots, Path::new(&dir)).with_context(|| format!("BAO_CAPATH {dir}"))?;
    }
    Ok(roots)
}

/// Adds the certificates in pem; returns how many.
fn add_pem(roots: &mut RootCertStore, pem: &[u8]) -> usize {
    CertificateDer::pem_slice_iter(pem)
        .filter_map(Result::ok)
        .filter(|c| roots.add(c.clone()).is_ok())
        .count()
}

/// Every file under dir, as Go's filepath.Walk reads them (directories behind a symbolic link
/// are not entered). A file that is not PEM, or has no certificate, is skipped.
fn add_dir(roots: &mut RootCertStore, dir: &Path) -> Result<()> {
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        let pem = std::fs::read(dir)
            .with_context(|| format!("loading file from CAPath {}", dir.display()))?;
        add_pem(roots, &pem);
        return Ok(());
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        add_dir(roots, &e.path())?;
    }
    Ok(())
}

/// The client certificate chain and its key, from the files or the values.
fn client_identity(
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)>> {
    let files = (
        bao_var(env, "BAO_CLIENT_CERT"),
        bao_var(env, "BAO_CLIENT_KEY"),
    );
    let values = (
        bao_var(env, "BAO_CLIENT_CERT_BYTES"),
        bao_var(env, "BAO_CLIENT_KEY_BYTES"),
    );
    let (cert, key, from) = match (files, values) {
        ((Some(c), Some(k)), _) => (
            std::fs::read(&c).with_context(|| format!("BAO_CLIENT_CERT {c}"))?,
            std::fs::read(&k).with_context(|| format!("BAO_CLIENT_KEY {k}"))?,
            "BAO_CLIENT_CERT and BAO_CLIENT_KEY",
        ),
        (_, (Some(c), Some(k))) => (
            c.into_bytes(),
            k.into_bytes(),
            "BAO_CLIENT_CERT_BYTES and BAO_CLIENT_KEY_BYTES",
        ),
        ((None, None), (None, None)) => return Ok(None),
        _ => bail!(
            "both client cert and client key must be provided (BAO_CLIENT_CERT and BAO_CLIENT_KEY, \
             or BAO_CLIENT_CERT_BYTES and BAO_CLIENT_KEY_BYTES)"
        ),
    };
    let certs: Vec<_> = CertificateDer::pem_slice_iter(&cert)
        .collect::<Result<_, _>>()
        .map_err(|e| anyhow!("{from}: the certificate is not PEM: {e}"))?;
    if certs.is_empty() {
        bail!("{from}: no certificate in it");
    }
    let key = PrivateKeyDer::from_pem_slice(&key)
        .map_err(|e| anyhow!("{from}: the key is not a PEM private key: {e}"))?;
    Ok(Some((certs, key)))
}

/// Checks the server's certificate against BAO_TLS_SERVER_NAME instead of the address's host.
#[derive(Debug)]
struct Named {
    name: ServerName<'static>,
    inner: Arc<WebPkiServerVerifier>,
}

impl ServerCertVerifier for Named {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        self.inner
            .verify_server_cert(end_entity, intermediates, &self.name, ocsp_response, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// BAO_SKIP_VERIFY: any certificate is taken; the handshake signatures are still checked.
#[derive(Debug)]
struct NoCheck(Arc<CryptoProvider>);

impl ServerCertVerifier for NoCheck {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::super::http_client;
    use rcgen::{
        BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair, KeyUsagePurpose,
    };
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
    use std::collections::HashMap;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct Pki {
        ca: String,
        server_cert: String,
        server_key: String,
        client_cert: String,
        client_key: String,
    }

    /// A CA, a server certificate for bao.internal and a client certificate, all signed by it.
    fn pki() -> Pki {
        let mut ca = CertificateParams::new(vec![]).unwrap();
        ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let ca = CertifiedIssuer::self_signed(ca, KeyPair::generate().unwrap()).unwrap();
        let server_key = KeyPair::generate().unwrap();
        let server = CertificateParams::new(vec!["bao.internal".into()])
            .unwrap()
            .signed_by(&server_key, &ca)
            .unwrap();
        let client_key = KeyPair::generate().unwrap();
        let mut client = CertificateParams::new(vec![]).unwrap();
        client
            .distinguished_name
            .push(rcgen::DnType::CommonName, "requara");
        let client = client.signed_by(&client_key, &ca).unwrap();
        Pki {
            ca: ca.pem(),
            server_cert: server.pem(),
            server_key: server_key.serialize_pem(),
            client_cert: client.pem(),
            client_key: client_key.serialize_pem(),
        }
    }

    /// An HTTPS server for bao.internal on 127.0.0.1 that wants a client certificate signed by
    /// the CA; returns its port.
    async fn server(p: &Pki) -> u16 {
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_slice(p.ca.as_bytes()).unwrap())
            .unwrap();
        let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
            roots.into(),
            provider.clone(),
        )
        .build()
        .unwrap();
        let cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                vec![CertificateDer::from_pem_slice(p.server_cert.as_bytes()).unwrap()],
                PrivateKeyDer::from_pem_slice(p.server_key.as_bytes()).unwrap(),
            )
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(mut s) = acceptor.accept(sock).await else {
                        return;
                    };
                    let mut buf = vec![0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let _ = s
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                        )
                        .await;
                    let _ = s.shutdown().await;
                });
            }
        });
        port
    }

    fn env(pairs: Vec<(&'static str, String)>) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<&str, String> = pairs.into_iter().collect();
        move |k| m.get(k).cloned()
    }

    async fn get(port: u16, vars: Vec<(&'static str, String)>) -> Result<String, String> {
        let c = http_client(&env(vars)).map_err(|e| format!("{e:#}"))?;
        let r = c
            .get(format!("https://127.0.0.1:{port}/v1/sys/health"))
            .send()
            .await
            .map_err(|e| format!("{e:?}"))?;
        r.text().await.map_err(|e| e.to_string())
    }

    #[tokio::test]
    async fn the_tls_settings_reach_openbao() {
        let p = pki();
        let port = server(&p).await;
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            path.display().to_string()
        };
        // BAO_CAPATH reads every file, also below the directory; others are skipped.
        std::fs::create_dir(dir.path().join("cas")).unwrap();
        std::fs::create_dir(dir.path().join("cas/sub")).unwrap();
        write("cas/sub/ca.pem", &p.ca);
        write("cas/README", "not a certificate");
        let capath = dir.path().join("cas").display().to_string();
        let cert = write("client.pem", &p.client_cert);
        let key = write("client.key", &p.client_key);
        let name = ("BAO_TLS_SERVER_NAME", "bao.internal".to_string());

        // Everything as files.
        let all = vec![
            ("BAO_CAPATH", capath.clone()),
            ("BAO_CLIENT_CERT", cert.clone()),
            ("BAO_CLIENT_KEY", key.clone()),
            name.clone(),
        ];
        assert_eq!(get(port, all).await.unwrap(), "ok");
        // The certificate and key as values, the CA as a value; VAULT_ names as in Go.
        let values = vec![
            ("BAO_CACERT_BYTES", p.ca.clone()),
            ("VAULT_CLIENT_CERT_BYTES", p.client_cert.clone()),
            ("BAO_CLIENT_KEY_BYTES", p.client_key.clone()),
            name.clone(),
        ];
        assert_eq!(get(port, values).await.unwrap(), "ok");

        // Without the server name the certificate (for bao.internal) does not fit 127.0.0.1.
        let unnamed = vec![
            ("BAO_CAPATH", capath.clone()),
            ("BAO_CLIENT_CERT", cert.clone()),
            ("BAO_CLIENT_KEY", key.clone()),
        ];
        let e = get(port, unnamed).await.unwrap_err();
        assert!(e.contains("NotValidForName"), "{e}");
        // Without the client certificate OpenBao refuses the connection.
        let no_client = vec![("BAO_CAPATH", capath.clone()), name.clone()];
        assert!(get(port, no_client).await.is_err());
        // Without the CA the certificate is not trusted, unless BAO_SKIP_VERIFY.
        let no_ca = vec![
            ("BAO_CLIENT_CERT", cert.clone()),
            ("BAO_CLIENT_KEY", key.clone()),
            name.clone(),
        ];
        assert!(get(port, no_ca.clone()).await.is_err());
        let mut skip = no_ca;
        skip.push(("BAO_SKIP_VERIFY", "true".into()));
        assert_eq!(get(port, skip).await.unwrap(), "ok");
    }

    #[test]
    fn settings_that_cannot_work_are_refused_at_start() {
        let p = pki();
        for (vars, want) in [
            (
                vec![("BAO_CLIENT_CERT", "/x.pem".to_string())],
                "both client cert and client key must be provided",
            ),
            (
                vec![("BAO_CLIENT_KEY_BYTES", p.client_key.clone())],
                "both client cert and client key must be provided",
            ),
            (
                vec![
                    ("BAO_CLIENT_CERT_BYTES", p.client_cert.clone()),
                    ("BAO_CLIENT_KEY_BYTES", "not a key".into()),
                ],
                "the key is not a PEM private key",
            ),
            (
                vec![
                    ("BAO_CLIENT_CERT", "/nonexistent/c.pem".into()),
                    ("BAO_CLIENT_KEY", "/nonexistent/k.pem".into()),
                ],
                "BAO_CLIENT_CERT /nonexistent/c.pem",
            ),
            (
                vec![("BAO_CAPATH", "/nonexistent/cas".into())],
                "BAO_CAPATH /nonexistent/cas",
            ),
            (
                vec![("BAO_TLS_SERVER_NAME", "not a name!".into())],
                "BAO_TLS_SERVER_NAME",
            ),
        ] {
            let e = format!("{:#}", http_client(&env(vars.clone())).unwrap_err());
            assert!(e.contains(want), "{vars:?}: {e}");
        }
    }
}
