//! Signing in to a Requara server from the desktop app.
//!
//! The app never sees a password. It follows RFC 8252 (OAuth for native apps):
//!
//! 1. Listen on a random loopback port and make a PKCE verifier/challenge pair.
//! 2. Open the system browser at `<server>/auth/login?provider=…&desktop_port=…&desktop_challenge=…`.
//!    The person signs in with the provider they picked (Google, GitHub, company SSO, …).
//! 3. The server redirects the browser to `http://127.0.0.1:<port>/callback?code=…`.
//! 4. The app trades the one-time code plus the verifier for a session token
//!    (`POST /auth/desktop/token`) and keeps it in the OS keychain.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore as _;
use sha2::{Digest, Sha256};

use crate::api::Client;

const KEYCHAIN_SERVICE: &str = "Requara";
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Runs the whole browser sign-in and returns a session token. Blocks until
/// the person finishes in the browser or the five minutes run out.
pub fn sign_in(server: &str, provider: &str) -> Result<String> {
    let listener =
        TcpListener::bind("127.0.0.1:0").context("couldn't open a local port for sign-in")?;
    let port = listener.local_addr()?.port();

    let verifier = new_verifier();
    let url = login_url(server, provider, port, &challenge_for(&verifier));
    // The end-to-end test plays the browser: it reads the address from a file.
    #[cfg(feature = "screenshot")]
    if let Ok(file) = std::env::var("REQUARA_SHOT_BROWSER_FILE") {
        std::fs::write(&file, &url)?;
        let code = wait_for_code(&listener)?;
        return Ok(Client::new(server, None)?.exchange(&code, &verifier)?.token);
    }
    open::that_detached(&url).with_context(|| format!("couldn't open the browser at {url}"))?;

    let code = wait_for_code(&listener)?;
    let token = Client::new(server, None)?.exchange(&code, &verifier)?.token;
    Ok(token)
}

/// A fresh PKCE verifier: 32 random bytes, base64url without padding (43 characters).
fn new_verifier() -> String {
    let mut raw = [0u8; 32];
    rand::rng().fill_bytes(&mut raw);
    URL_SAFE_NO_PAD.encode(raw)
}

/// The PKCE S256 challenge for `verifier` (RFC 7636, section 4.2).
fn challenge_for(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// The address the browser is opened at to sign in.
fn login_url(server: &str, provider: &str, port: u16, challenge: &str) -> String {
    format!(
        "{server}/auth/login?provider={provider}&desktop_port={port}&desktop_challenge={challenge}"
    )
}

/// What one browser request to the local port means.
#[derive(Debug, PartialEq)]
enum Callback {
    /// The sign-in code from the server.
    Code(String),
    /// The server's error, or that it sent no code.
    Failed(String),
    /// Not the callback (a favicon, say).
    Other,
}

/// Reads the request line the browser sent, e.g. `GET /callback?code=abc HTTP/1.1`.
fn parse_callback(request_line: &str) -> Result<Callback> {
    let target = request_line.split_whitespace().nth(1).unwrap_or("/");
    let parsed = url::Url::parse(&format!("http://127.0.0.1{target}"))?;
    if parsed.path() != "/callback" {
        return Ok(Callback::Other);
    }
    let param = |k: &str| {
        parsed
            .query_pairs()
            .find(|(name, _)| name == k)
            .map(|(_, v)| v.into_owned())
    };
    Ok(match param("code") {
        Some(code) => Callback::Code(code),
        None => Callback::Failed(
            param("error").unwrap_or_else(|| "The server didn't send a sign-in code.".into()),
        ),
    })
}

fn wait_for_code(listener: &TcpListener) -> Result<String> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + SIGN_IN_TIMEOUT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(result) = handle(stream)? {
                    return result;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() > deadline {
                    bail!("Sign-in timed out. Try again.");
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// Answers one browser request. `Some` once the callback arrived (with the
/// code or the error the server sent), `None` for anything else (a favicon).
fn handle(mut stream: TcpStream) -> Result<Option<Result<String>>> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    match parse_callback(&line)? {
        Callback::Other => {
            respond(&mut stream, "404 Not Found", "Not found")?;
            Ok(None)
        }
        Callback::Code(code) => {
            respond(
                &mut stream,
                "200 OK",
                "You're signed in to Requara. You can close this tab and go back to the app.",
            )?;
            Ok(Some(Ok(code)))
        }
        Callback::Failed(err) => {
            respond(
                &mut stream,
                "400 Bad Request",
                "Sign-in didn't finish. Go back to the app and try again.",
            )?;
            Ok(Some(Err(anyhow!(err))))
        }
    }
}

fn respond(stream: &mut TcpStream, status: &str, message: &str) -> Result<()> {
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>Requara</title>\
         <body style=\"font-family:system-ui;background:#14161F;color:#fff;display:grid;place-items:center;height:100vh;margin:0\">\
         <p style=\"font-size:18px\">{message}</p>"
    );
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    Ok(())
}

// ----- the session token in the OS keychain, one per server -----

fn entry(server: &str) -> Result<keyring::Entry> {
    // Screenshot runs and tests never touch the keychain, so they can't prompt for a password.
    if cfg!(test) || std::env::var_os("REQUARA_SHOT").is_some() {
        bail!("keychain is off in screenshot mode");
    }
    Ok(keyring::Entry::new(KEYCHAIN_SERVICE, server)?)
}

/// A screenshot run (`REQUARA_SHOT` on a build with the `screenshot` feature)
/// keeps the session in memory only: nothing goes to the keychain, which is
/// off there, or to the saved settings.
pub fn session_only() -> bool {
    cfg!(feature = "screenshot") && std::env::var_os("REQUARA_SHOT").is_some()
}

pub fn load_token(server: &str) -> Option<String> {
    entry(server).ok()?.get_password().ok()
}

pub fn save_token(server: &str, token: &str) -> Result<()> {
    entry(server)?.set_password(token)?;
    Ok(())
}

pub fn delete_token(server: &str) {
    if let Ok(e) = entry(server) {
        let _ = e.delete_credential();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;

    #[test]
    fn the_sign_in_url_names_the_provider_port_and_challenge() {
        assert_eq!(
            login_url("https://requara.acme.com", "google", 51234, "abc-_123"),
            "https://requara.acme.com/auth/login?provider=google&desktop_port=51234&desktop_challenge=abc-_123"
        );
        // A local test server, as `normalize_server_url` gives it (no trailing slash).
        let url = login_url("http://localhost:8080", "keycloak", 1, "c");
        let parsed = url::Url::parse(&url).unwrap();
        assert_eq!(parsed.path(), "/auth/login");
        let q: Vec<(String, String)> = parsed.query_pairs().into_owned().collect();
        assert_eq!(
            q,
            [
                ("provider".to_string(), "keycloak".to_string()),
                ("desktop_port".to_string(), "1".to_string()),
                ("desktop_challenge".to_string(), "c".to_string()),
            ]
        );
    }

    #[test]
    fn a_challenge_needs_no_escaping_in_the_url() {
        for _ in 0..50 {
            let challenge = challenge_for(&new_verifier());
            let url = login_url("https://a.test", "github", 4000, &challenge);
            let parsed = url::Url::parse(&url).unwrap();
            let got = parsed
                .query_pairs()
                .find(|(k, _)| k == "desktop_challenge")
                .map(|(_, v)| v.into_owned());
            assert_eq!(got.as_deref(), Some(challenge.as_str()));
        }
    }

    #[test]
    fn the_verifier_is_43_unreserved_characters_and_new_each_time() {
        let mut all = std::collections::HashSet::new();
        for _ in 0..200 {
            let v = new_verifier();
            // RFC 7636 4.1: 43 to 128 characters of [A-Za-z0-9-._~]; 32 bytes give 43.
            assert_eq!(v.len(), 43, "{v}");
            assert!(
                v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
                "{v}"
            );
            assert_eq!(URL_SAFE_NO_PAD.decode(&v).unwrap().len(), 32);
            all.insert(v);
        }
        assert_eq!(all.len(), 200);
    }

    #[test]
    fn the_challenge_is_s256_of_the_verifier() {
        // The example in RFC 7636, appendix B.
        assert_eq!(
            challenge_for("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let c = challenge_for(&new_verifier());
        assert_eq!(c.len(), 43);
        assert!(!c.contains('=') && !c.contains('+') && !c.contains('/'));
    }

    fn cb(line: &str) -> Callback {
        parse_callback(line).unwrap()
    }

    #[test]
    fn the_callback_gives_the_code() {
        assert_eq!(
            cb("GET /callback?code=abc123 HTTP/1.1\r\n"),
            Callback::Code("abc123".into())
        );
        // Percent-encoded in the address, decoded for the exchange.
        assert_eq!(
            cb("GET /callback?code=a%2Fb%2Bc%3D HTTP/1.1"),
            Callback::Code("a/b+c=".into())
        );
    }

    #[test]
    fn extra_parameters_are_ignored() {
        assert_eq!(
            cb("GET /callback?session_state=x&code=abc&iss=https%3A%2F%2Fidp.test&foo HTTP/1.1"),
            Callback::Code("abc".into())
        );
        // The first `code` counts.
        assert_eq!(
            cb("GET /callback?code=one&code=two HTTP/1.1"),
            Callback::Code("one".into())
        );
    }

    /// The desktop callback carries no `state`: the code is bound to this
    /// app by the PKCE verifier instead, and the server checks its own `state`
    /// with the provider. So a missing or unexpected `state` changes nothing here.
    #[test]
    fn state_is_not_part_of_the_desktop_callback() {
        assert_eq!(
            cb("GET /callback?code=abc HTTP/1.1"),
            Callback::Code("abc".into())
        );
        assert_eq!(
            cb("GET /callback?code=abc&state=anything HTTP/1.1"),
            Callback::Code("abc".into())
        );
        assert!(!login_url("https://a.test", "google", 1, "c").contains("state="));
    }

    #[test]
    fn an_error_parameter_fails_the_sign_in_with_its_text() {
        assert_eq!(
            cb("GET /callback?error=access_denied HTTP/1.1"),
            Callback::Failed("access_denied".into())
        );
        assert_eq!(
            cb("GET /callback?error=Your+account+isn%27t+allowed&state=x HTTP/1.1"),
            Callback::Failed("Your account isn't allowed".into())
        );
    }

    #[test]
    fn a_callback_with_no_code_fails_the_sign_in() {
        for line in ["GET /callback HTTP/1.1", "GET /callback?state=x HTTP/1.1"] {
            assert_eq!(
                cb(line),
                Callback::Failed("The server didn't send a sign-in code.".into()),
                "{line}"
            );
        }
        // An empty code is passed on; the server refuses it at the exchange.
        assert_eq!(
            cb("GET /callback?code= HTTP/1.1"),
            Callback::Code("".into())
        );
    }

    #[test]
    fn other_paths_are_not_the_callback() {
        for line in [
            "GET /favicon.ico HTTP/1.1",
            "GET / HTTP/1.1",
            "GET /callback/extra?code=abc HTTP/1.1",
            "GET /other?code=abc HTTP/1.1",
        ] {
            assert_eq!(cb(line), Callback::Other, "{line}");
        }
    }

    #[test]
    fn a_malformed_request_line_does_not_panic_or_give_a_code() {
        // Nothing, or no target: read as "/".
        for line in ["", "\r\n", "GET", "   "] {
            assert_eq!(cb(line), Callback::Other, "{line:?}");
        }
        // A target that isn't a path is an error or "not the callback", never a code.
        for line in [
            "GET callback?code=abc HTTP/1.1",
            "GET http://evil.test/callback?code=abc HTTP/1.1",
            "\u{0}\u{1}\u{2} \u{3}",
            "GET /call back?code=abc HTTP/1.1",
        ] {
            assert!(
                !matches!(parse_callback(line), Ok(Callback::Code(_))),
                "{line:?}"
            );
        }
    }

    /// Plays the browser against the real listener.
    fn browser(port: u16, target: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn the_listener_skips_a_favicon_then_returns_the_code() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let waiting = std::thread::spawn(move || wait_for_code(&listener));
        let icon = browser(port, "/favicon.ico");
        assert!(icon.starts_with("HTTP/1.1 404 Not Found"), "{icon}");
        let page = browser(port, "/callback?code=one-time-code");
        assert!(page.starts_with("HTTP/1.1 200 OK"), "{page}");
        assert!(page.contains("You're signed in to Requara."));
        assert_eq!(waiting.join().unwrap().unwrap(), "one-time-code");
    }

    #[test]
    fn the_listener_reports_the_servers_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let waiting = std::thread::spawn(move || wait_for_code(&listener));
        let page = browser(port, "/callback?error=access_denied");
        assert!(page.starts_with("HTTP/1.1 400 Bad Request"), "{page}");
        assert!(page.contains("Sign-in didn't finish."));
        let err = waiting.join().unwrap().unwrap_err();
        assert_eq!(err.to_string(), "access_denied");
    }

    #[test]
    fn the_keychain_is_off_under_test() {
        assert!(entry("https://a.test").is_err());
        assert_eq!(load_token("https://a.test"), None);
        assert!(save_token("https://a.test", "t").is_err());
        delete_token("https://a.test");
    }
}
