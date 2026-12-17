//! The Network part of a request's settings for a send from this computer: the proxy, the
//! client certificate with its key, and extra CA certificates. The rules and the messages are
//! the server's (`requestTransport` in server/api/internal/runner/runner.go). They apply to
//! the request itself, not to the OAuth 2.0 token call.

use crate::local::RequestDoc;
use anyhow::{Result, anyhow, bail};
use reqwest::{Certificate, Client, ClientBuilder, Identity, Proxy, Url};

/// The settings fields this module reads, all of which may hold `{{variables}}`.
pub const FIELDS: [&str; 4] = ["proxy", "clientCert", "clientKey", "caCert"];

const CERTIFICATE: &str = "CERTIFICATE";

fn setting<'a>(req: &'a RequestDoc, key: &str) -> &'a str {
    req.extra
        .get("settings")
        .and_then(|s| s.get(key))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
}

/// What a response, an error or History must not show: the key, and the password of the
/// proxy's URL, as typed and decoded. `req` has its variables filled in.
pub fn secrets(req: &RequestDoc) -> Vec<String> {
    let mut out = vec![];
    let key = setting(req, "clientKey");
    if !key.is_empty() {
        out.push(key.to_string());
        for (_, pem) in blocks(key) {
            // An echo can keep the line breaks or lose them.
            let body: Vec<&str> = pem.lines().filter(|l| !l.starts_with("-----")).collect();
            out.push(body.join("\n"));
            out.push(body.concat());
            out.push(pem);
        }
    }
    let proxy = setting(req, "proxy");
    if let Some(password) = Url::parse(proxy).ok().as_ref().and_then(|u| u.password()) {
        out.push(percent_decode(password));
        out.push(password.to_string());
        out.push(proxy.to_string());
    }
    out.retain(|s| !s.is_empty());
    out.sort();
    out.dedup();
    out
}

/// `%xx` decoded; a text that isn't valid that way stays as it is.
fn percent_decode(text: &str) -> String {
    let mut out = vec![];
    let mut rest = text.as_bytes();
    while let Some((&b, after)) = rest.split_first() {
        let hex = (b == b'%')
            .then(|| after.get(..2))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(b));
        rest = if hex.is_some() { &after[2..] } else { after };
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

/// The PEM blocks in `text`, each with its label ("CERTIFICATE", "PRIVATE KEY", …) and
/// written again with its line breaks. A single-line field, as the variable editor is, drops
/// the breaks of a pasted PEM or turns them into spaces; some tools write them as "\n".
fn blocks(text: &str) -> Vec<(String, String)> {
    const BEGIN: &str = "-----BEGIN ";
    const DASHES: &str = "-----";
    let text = text.replace("\\r", "").replace("\\n", "\n");
    let mut out = vec![];
    let mut rest = text.as_str();
    while let Some(at) = rest.find(BEGIN) {
        let after = &rest[at + BEGIN.len()..];
        let Some((label, body)) = after.split_once(DASHES) else {
            break;
        };
        let end = format!("-----END {label}-----");
        let Some((body, left)) = body.split_once(&end) else {
            rest = after;
            continue;
        };
        rest = left;
        // An old encrypted key has headers here ("Proc-Type: 4,ENCRYPTED"): not base64, so it
        // is passed on as it is and refused as a key.
        let packed: String = body.chars().filter(|c| !c.is_whitespace()).collect();
        let lines: Vec<&str> = packed
            .as_bytes()
            .chunks(64)
            .map(|l| std::str::from_utf8(l).unwrap_or(""))
            .collect();
        out.push((
            label.to_string(),
            format!("{BEGIN}{label}-----\n{}\n{end}\n", lines.join("\n")),
        ));
    }
    out
}

/// The innermost cause, which says what is wrong; reqwest's own text is "builder error".
fn cause(e: &reqwest::Error) -> String {
    let mut at: &dyn std::error::Error = e;
    while let Some(next) = at.source() {
        at = next;
    }
    at.to_string()
}

fn proxy(url: &str) -> Result<Proxy> {
    let wrong = || {
        anyhow!("Proxy: use a URL such as http://proxy.example.com:3128 or socks5://127.0.0.1:1080")
    };
    let parsed = Url::parse(url).map_err(|_| wrong())?;
    let known = matches!(parsed.scheme(), "http" | "https" | "socks5" | "socks5h");
    if !known || parsed.host_str().is_none_or(str::is_empty) {
        return Err(wrong());
    }
    Proxy::all(parsed).map_err(|_| wrong())
}

fn identity(cert: &str, key: &str) -> Result<Identity> {
    let wrong = |why: &str| {
        anyhow!("Client certificate: {why}. Paste the PEM certificate and its unencrypted PEM key")
    };
    let chain: String = blocks(cert)
        .into_iter()
        .filter(|(label, _)| label == CERTIFICATE)
        .map(|(_, pem)| pem)
        .collect();
    if chain.is_empty() {
        return Err(wrong("failed to find any PEM data in certificate input"));
    }
    let Some((label, key)) = blocks(key)
        .into_iter()
        .find(|(label, _)| label.ends_with("PRIVATE KEY"))
    else {
        return Err(wrong("failed to find any PEM data in key input"));
    };
    if label == "ENCRYPTED PRIVATE KEY" {
        return Err(wrong("failed to parse private key"));
    }
    let id = Identity::from_pem(format!("{chain}{key}").as_bytes())
        .map_err(|_| wrong("failed to parse private key"))?;
    // Only a client built with it tells whether the key is readable and the certificate's own.
    if let Err(e) = Client::builder().identity(id.clone()).build() {
        let why = cause(&e);
        return Err(wrong(if why.contains("KeyMismatch") {
            "private key does not match public key"
        } else {
            "failed to parse private key"
        }));
    }
    Ok(id)
}

fn authorities(pem: &str) -> Result<Vec<Certificate>> {
    // As on the server, a block that isn't a certificate is passed over.
    let certs: Vec<Certificate> = blocks(pem)
        .iter()
        .filter(|(label, _)| label == CERTIFICATE)
        .filter_map(|(_, pem)| Certificate::from_pem(pem.as_bytes()).ok())
        .filter(|c| {
            Client::builder()
                .tls_certs_merge([c.clone()])
                .build()
                .is_ok()
        })
        .collect();
    if certs.is_empty() {
        bail!("CA certificate: no PEM certificate found in it");
    }
    Ok(certs)
}

/// `builder` with the request's Network settings, or what is wrong with them. Without a
/// proxy of its own, the request uses the one in the environment (HTTPS_PROXY).
pub fn apply(mut builder: ClientBuilder, req: &RequestDoc) -> Result<ClientBuilder> {
    let url = setting(req, "proxy");
    if !url.is_empty() {
        builder = builder.proxy(proxy(url)?);
    }
    let (cert, key) = (setting(req, "clientCert"), setting(req, "clientKey"));
    if !cert.is_empty() || !key.is_empty() {
        builder = builder.identity(identity(cert, key)?);
    }
    let ca = setting(req, "caCert");
    if !ca.is_empty() {
        builder = builder.tls_certs_merge(authorities(ca)?);
    }
    Ok(builder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::send;
    use crate::testutil::{Reply, TestServer};
    use std::collections::HashMap;
    use std::io::{Read as _, Write as _};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;

    fn req(url: &str, settings: serde_json::Value) -> RequestDoc {
        let mut d = RequestDoc {
            method: "GET".into(),
            url: url.into(),
            ..Default::default()
        };
        d.extra.insert("settings".into(), settings);
        d
    }

    /// The error of a send that must not reach a server at `url`.
    fn refused(url: &str, settings: serde_json::Value) -> String {
        format!("{:#}", send(&req(url, settings)).unwrap_err())
    }

    /// A CA and what it signs: a server certificate for 127.0.0.1 and a client one.
    struct Pki {
        ca: String,
        server: (String, String),
        client: (String, String),
    }

    fn pki() -> Pki {
        use rcgen::{
            BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
            KeyUsagePurpose,
        };
        // macOS refuses a server certificate that is valid for years.
        let dated = |mut p: CertificateParams| {
            let day = |days: i64| {
                let d = jiff::ZonedDateTime::now()
                    .date()
                    .checked_add(jiff::Span::new().days(days))
                    .unwrap();
                rcgen::date_time_ymd(d.year().into(), d.month() as u8, d.day() as u8)
            };
            p.not_before = day(-2);
            p.not_after = day(30);
            p
        };
        let ca_key = KeyPair::generate().unwrap();
        let mut ca = dated(CertificateParams::new(vec![]).unwrap());
        ca.distinguished_name
            .push(rcgen::DnType::CommonName, "Requara test CA");
        ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let ca_pem = ca.self_signed(&ca_key).unwrap().pem();
        let issuer = Issuer::new(ca, ca_key);
        let signed = |name: &str, usage| {
            let key = KeyPair::generate().unwrap();
            let mut p = dated(CertificateParams::new(vec![name.to_string()]).unwrap());
            p.extended_key_usages = vec![usage];
            p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
            let cert = p.signed_by(&key, &issuer).unwrap();
            (cert.pem(), key.serialize_pem())
        };
        Pki {
            ca: ca_pem,
            server: signed("127.0.0.1", ExtendedKeyUsagePurpose::ServerAuth),
            client: signed("client.test", ExtendedKeyUsagePurpose::ClientAuth),
        }
    }

    /// An HTTPS server for one connection at a time. With `client_ca` it takes only
    /// clients with a certificate from that CA. It answers "hello".
    fn https(pki: &Pki, client_ca: bool) -> String {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject as _};
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let der = |pem: &str| CertificateDer::from_pem_slice(pem.as_bytes()).unwrap();
        let builder = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap();
        let builder = if client_ca {
            let mut roots = rustls::RootCertStore::empty();
            roots.add(der(&pki.ca)).unwrap();
            builder.with_client_cert_verifier(
                rustls::server::WebPkiClientVerifier::builder_with_provider(
                    Arc::new(roots),
                    provider,
                )
                .build()
                .unwrap(),
            )
        } else {
            builder.with_no_client_auth()
        };
        let config = Arc::new(
            builder
                .with_single_cert(
                    vec![der(&pki.server.0)],
                    PrivateKeyDer::from_pem_slice(pki.server.1.as_bytes()).unwrap(),
                )
                .unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let conn = rustls::ServerConnection::new(config.clone()).unwrap();
                let mut tls = rustls::StreamOwned::new(conn, stream);
                let mut buf = [0; 4096];
                if tls.read(&mut buf).is_ok_and(|n| n > 0) {
                    let _ = tls.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
                    );
                    tls.conn.send_close_notify();
                    let _ = tls.flush();
                }
            }
        });
        url
    }

    #[test]
    fn a_send_goes_through_the_proxy_with_its_password() {
        let proxy = TestServer::start(|_| Reply::text(200, "by proxy, pass w0rd-of-proxy"));
        let url = proxy
            .url
            .replace("http://", "http://ana:w0rd%2Dof%2Dproxy@");
        let res = send(&req(
            "http://api.example.test/v1/users",
            serde_json::json!({ "proxy": url }),
        ))
        .unwrap();
        let seen = proxy.seen();
        assert_eq!(seen.target, "http://api.example.test/v1/users");
        // base64 of "ana:w0rd-of-proxy"
        assert_eq!(
            seen.header("proxy-authorization"),
            Some("Basic YW5hOncwcmQtb2YtcHJveHk=")
        );
        assert_eq!(res.body, format!("by proxy, pass {}", crate::mask::MASK));
    }

    #[test]
    fn a_send_goes_through_a_socks5_proxy() {
        let target = TestServer::start(|_| Reply::text(200, "over socks"));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = format!("socks5://{}", listener.local_addr().unwrap());
        let used = std::thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            let mut hello = [0; 2];
            client.read_exact(&mut hello).unwrap();
            let mut methods = vec![0; hello[1].into()];
            client.read_exact(&mut methods).unwrap();
            client.write_all(&[5, 0]).unwrap();
            // version, connect, reserved, IPv4, address, port
            let mut ask = [0; 10];
            client.read_exact(&mut ask).unwrap();
            assert_eq!(&ask[..4], &[5, 1, 0, 1]);
            let to = format!(
                "{}.{}.{}.{}:{}",
                ask[4],
                ask[5],
                ask[6],
                ask[7],
                u16::from_be_bytes([ask[8], ask[9]])
            );
            let mut server = TcpStream::connect(&to).unwrap();
            client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
            let (mut up, mut down) = (client.try_clone().unwrap(), server.try_clone().unwrap());
            std::thread::spawn(move || std::io::copy(&mut up, &mut down));
            let _ = std::io::copy(&mut server, &mut client);
            to
        });
        let res = send(&req(&target.url, serde_json::json!({ "proxy": proxy }))).unwrap();
        assert_eq!(res.body, "over socks");
        drop(target);
        assert!(used.join().unwrap().starts_with("127.0.0.1:"));
    }

    #[test]
    fn a_wrong_proxy_ends_the_send_before_anything_goes_out() {
        let server = TestServer::start(|_| Reply::text(200, "no"));
        for wrong in [
            "proxy.example.com:3128",
            "ftp://proxy.example.com",
            "http://",
        ] {
            assert_eq!(
                refused(&server.url, serde_json::json!({ "proxy": wrong })),
                "Proxy: use a URL such as http://proxy.example.com:3128 or socks5://127.0.0.1:1080",
                "{wrong}"
            );
        }
        assert_eq!(server.pending(), 0);
    }

    #[test]
    fn a_client_certificate_and_a_ca_of_its_own_open_a_mutual_tls_server() {
        let pki = pki();
        let url = https(&pki, true);
        let settings = |cert: &str, key: &str, ca: &str| serde_json::json!({ "clientCert": cert, "clientKey": key, "caCert": ca });
        let (cert, key) = &pki.client;
        let res = send(&req(&url, settings(cert, key, &pki.ca))).unwrap();
        assert_eq!(res.body, "hello");

        // On one line, with spaces, nothing or "\n" in place of the line breaks.
        for gap in [" ", "", "\\n"] {
            let one = |pem: &str| pem.trim().replace("\r", "").replace('\n', gap);
            let res = send(&req(&url, settings(&one(cert), &one(key), &one(&pki.ca)))).unwrap();
            assert_eq!(res.body, "hello", "{gap:?}");
        }

        // Without the certificate, and without the CA, the server isn't reached.
        assert!(send(&req(&url, settings("", "", &pki.ca))).is_err());
        assert!(send(&req(&url, settings(cert, key, ""))).is_err());
    }

    #[test]
    fn a_wrong_certificate_key_or_ca_gets_the_servers_message() {
        let server = TestServer::start(|_| Reply::text(200, "no"));
        let pki = pki();
        let (cert, key) = &pki.client;
        let other_key = &pki.server.1;
        let message = |cert: &str, key: &str| {
            refused(
                &server.url,
                serde_json::json!({ "clientCert": cert, "clientKey": key }),
            )
        };
        let client = |why: &str| {
            format!(
                "Client certificate: {why}. Paste the PEM certificate and its unencrypted PEM key"
            )
        };
        assert_eq!(
            message(cert, other_key),
            client("private key does not match public key")
        );
        assert_eq!(
            message("", key),
            client("failed to find any PEM data in certificate input")
        );
        assert_eq!(
            message(cert, "hunter2"),
            client("failed to find any PEM data in key input")
        );
        let broken = "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----";
        assert_eq!(message(cert, broken), client("failed to parse private key"));
        assert_eq!(
            refused(&server.url, serde_json::json!({ "caCert": "not a PEM" })),
            "CA certificate: no PEM certificate found in it"
        );
        assert_eq!(server.pending(), 0);
    }

    #[test]
    fn the_key_is_masked_where_the_endpoint_echoes_it() {
        let pki = pki();
        let (cert, key) = pki.client.clone();
        let echo = key.clone();
        let server = TestServer::start(move |_| Reply::text(200, &format!("got: {echo}")));
        let doc = req(
            &server.url,
            serde_json::json!({ "clientCert": cert, "clientKey": "{{client_key}}" }),
        );
        let vars = HashMap::from([("client_key".to_string(), key.clone())]);
        let filled = crate::workspace::fill_request(&doc, &vars);
        let res = send(&filled).unwrap();
        let body: String = key.lines().filter(|l| !l.starts_with('-')).collect();
        assert!(!res.body.contains(&body[..40]), "{}", res.body);
        assert!(res.body.contains(crate::mask::MASK));
    }

    #[test]
    fn variables_fill_the_network_settings_only() {
        let doc = req(
            "http://x.test",
            serde_json::json!({ "proxy": "http://{{host}}:1", "caCert": "{{ca}}", "note": "{{ca}}" }),
        );
        let vars = HashMap::from([
            ("host".to_string(), "p.test".to_string()),
            ("ca".to_string(), "PEM".to_string()),
        ]);
        let filled = crate::workspace::fill_request(&doc, &vars);
        assert_eq!(
            filled.extra["settings"],
            serde_json::json!({ "proxy": "http://p.test:1", "caCert": "PEM", "note": "{{ca}}" })
        );
    }
}
