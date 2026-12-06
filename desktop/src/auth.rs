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

use std::io::{Read as _, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore as _;
use sha2::{Digest, Sha256};

use crate::api::Client;

const KEYCHAIN_SERVICE: &str = "Requara";
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How long one connection to the local port has, from the moment it is
/// accepted, to send its whole request line.
const REQUEST_LINE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long one write of the answer page may take.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long, after answering, the listener reads and drops what the client
/// still sends (the headers, say) before it closes. Closing with unread bytes
/// makes the OS reset the connection, which can throw away the answer before
/// the browser has read it.
const LINGER: Duration = Duration::from_millis(500);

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

/// The address the browser is opened at to sign in. The provider id comes
/// from the server's settings, where nothing limits its characters, so it is
/// percent-encoded; the port and the base64url challenge need no escaping.
fn login_url(server: &str, provider: &str, port: u16, challenge: &str) -> String {
    let provider: String = url::form_urlencoded::byte_serialize(provider.as_bytes()).collect();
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

/// The longest request line read from a connection. The real callback is
/// far shorter (a 43-character code, or a one-sentence error).
const MAX_REQUEST_LINE: usize = 8 * 1024;
/// The longest error text taken from the callback and shown in the app.
const MAX_ERROR_CHARS: usize = 300;

/// Reads the request line the browser sent, e.g. `GET /callback?code=abc HTTP/1.1`.
/// Only a `GET` of exactly `/callback` over HTTP/1.x is the callback; every
/// other line (another method, another path, a target that isn't a path,
/// missing or extra words) is `Other`.
fn parse_callback(request_line: &str) -> Callback {
    let Some(query) = callback_query(request_line) else {
        return Callback::Other;
    };
    let param = |k: &str| query_param(query, k);
    match param("code") {
        Some(code) => Callback::Code(code),
        None => Callback::Failed(match param("error") {
            Some(error) if !error.trim().is_empty() => shown_error(&error),
            _ => "The server didn't send a sign-in code.".into(),
        }),
    }
}

/// The query of a `GET /callback` over HTTP/1.x; `None` for any other line.
fn callback_query(request_line: &str) -> Option<&str> {
    let mut words = request_line.split_ascii_whitespace();
    let (Some("GET"), Some(target), Some("HTTP/1.1" | "HTTP/1.0"), None) =
        (words.next(), words.next(), words.next(), words.next())
    else {
        return None;
    };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    (path == "/callback").then_some(query)
}

fn query_param(query: &str, k: &str) -> Option<String> {
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(name, _)| name == k)
        .map(|(_, v)| v.into_owned())
}

/// An identity provider's redirect after an OAuth 2.0 sign-in (RFC 6749,
/// section 4.1.2). Only a callback that carries `state` counts: anything on
/// this computer can call the port, so a request without it is ignored.
fn parse_provider_callback(request_line: &str, state: &str) -> Callback {
    let Some(query) = callback_query(request_line) else {
        return Callback::Other;
    };
    let param = |k: &str| query_param(query, k);
    if param("state").as_deref() != Some(state) {
        return Callback::Other;
    }
    match (param("code"), param("error")) {
        (Some(code), _) if !code.is_empty() => Callback::Code(code),
        (_, Some(error)) if !error.trim().is_empty() => {
            let text = match param("error_description") {
                Some(d) if !d.trim().is_empty() => format!("{error}: {d}"),
                _ => error,
            };
            Callback::Failed(format!("Sign-in failed: {}", shown_error(&text)))
        }
        _ => Callback::Failed("The sign-in page didn't send a code.".into()),
    }
}

/// Waits for the identity provider to send the browser back to the local
/// port with the code for `state`, for at most five minutes.
pub(crate) fn wait_for_provider_code(
    listener: &TcpListener,
    state: &str,
    cancel: &AtomicBool,
) -> Result<String> {
    wait_within(
        listener,
        SIGN_IN_TIMEOUT,
        REQUEST_LINE_TIMEOUT,
        &|line| parse_provider_callback(line, state),
        Some(cancel),
    )
}

/// The callback's error text as the app shows it: one line, of limited
/// length. Anything on this Mac can call the callback, so the text isn't
/// trusted to be the server's.
fn shown_error(error: &str) -> String {
    let one_line: String = error
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let one_line = one_line.trim();
    if one_line.chars().count() <= MAX_ERROR_CHARS {
        return one_line.to_string();
    }
    let mut cut: String = one_line.chars().take(MAX_ERROR_CHARS).collect();
    cut.push('…');
    cut
}

fn wait_for_code(listener: &TcpListener) -> Result<String> {
    wait_for_code_within(listener, SIGN_IN_TIMEOUT, REQUEST_LINE_TIMEOUT)
}

/// Waits for the callback for at most `sign_in`, one connection at a time.
/// Each connection has `request_line` to send its line, so none can hold up
/// the next one, or the check of the sign-in limit, for longer than that
/// (plus the write timeout of its answer).
fn wait_for_code_within(
    listener: &TcpListener,
    sign_in: Duration,
    request_line: Duration,
) -> Result<String> {
    wait_within(listener, sign_in, request_line, &parse_callback, None)
}

fn wait_within(
    listener: &TcpListener,
    sign_in: Duration,
    request_line: Duration,
    parse: &dyn Fn(&str) -> Callback,
    cancel: Option<&AtomicBool>,
) -> Result<String> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + sign_in;
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            bail!("Sign-in cancelled");
        }
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(result) = handle(stream, Instant::now() + request_line, parse) {
                    return result;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(e) => return Err(e.into()),
        }
        if Instant::now() > deadline {
            bail!("Sign-in timed out. Try again.");
        }
    }
}

/// Answers one browser request. `Some` once the callback arrived (with the
/// code or the error the server sent), `None` for anything else: a favicon,
/// a connection that sends nothing, closes early or is too slow, a line that
/// isn't an HTTP request. Those never end the sign-in; it keeps waiting.
fn handle(
    mut stream: TcpStream,
    line_deadline: Instant,
    parse: &dyn Fn(&str) -> Callback,
) -> Option<Result<String>> {
    let Some(line) = read_request_line(&stream, line_deadline) else {
        let _ = respond(&mut stream, "404 Not Found", "Not found");
        return None;
    };
    // The answer page is a courtesy: if the browser already went away, the
    // callback still counts.
    match parse(&line) {
        Callback::Other => {
            let _ = respond(&mut stream, "404 Not Found", "Not found");
            None
        }
        Callback::Code(code) => {
            let _ = respond(
                &mut stream,
                "200 OK",
                "You're signed in to Requara. You can close this tab and go back to the app.",
            );
            Some(Ok(code))
        }
        Callback::Failed(err) => {
            let _ = respond(
                &mut stream,
                "400 Bad Request",
                "Sign-in didn't finish. Go back to the app and try again.",
            );
            Some(Err(anyhow!(err)))
        }
    }
}

/// The first line of the request, or `None` when it hasn't arrived whole
/// by `deadline`, is longer than `MAX_REQUEST_LINE`, or isn't text. The
/// deadline is for the whole line, however the bytes arrive: each read waits
/// only for the time that is left, so a client that keeps sending a byte now
/// and then is cut off at the deadline like one that sends nothing.
fn read_request_line(mut stream: &TcpStream, deadline: Instant) -> Option<String> {
    stream.set_nonblocking(false).ok()?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT)).ok()?;
    let mut line = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())?;
        stream.set_read_timeout(Some(left)).ok()?;
        let n = match stream.read(&mut chunk) {
            // Closed before the end of the line.
            Ok(0) => return None,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            // Timed out (the deadline passed) or broke.
            Err(_) => return None,
        };
        let seen = line.len();
        line.extend_from_slice(&chunk[..n]);
        if let Some(end) = chunk[..n].iter().position(|b| *b == b'\n') {
            // What follows the line (the headers) isn't needed.
            line.truncate(seen + end + 1);
            break;
        }
        if line.len() >= MAX_REQUEST_LINE {
            return None;
        }
    }
    if line.len() > MAX_REQUEST_LINE {
        return None;
    }
    String::from_utf8(line).ok()
}

fn respond(stream: &mut TcpStream, status: &str, message: &str) -> Result<()> {
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>Requara</title>\
         <body style=\"font-family:system-ui;background:#14161F;color:#fff;display:grid;place-items:center;height:100vh;margin:0\">\
         <p style=\"font-size:18px\">{message}</p>"
    );
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(answer.as_bytes())?;
    stream.flush()?;
    close_gently(stream);
    Ok(())
}

/// Ends the answer, then reads and drops what the client still sends, until
/// it closes or `LINGER` runs out, so the close doesn't become a reset that
/// discards the answer.
fn close_gently(stream: &mut TcpStream) {
    if stream.shutdown(std::net::Shutdown::Write).is_err() {
        return;
    }
    let deadline = Instant::now() + LINGER;
    let mut sink = [0u8; 1024];
    while let Some(left) = deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
    {
        if stream.set_read_timeout(Some(left)).is_err() {
            return;
        }
        match stream.read(&mut sink) {
            Ok(0) => return,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

// ----- the session token in the OS keychain, one per server -----

fn entry(server: &str) -> Result<keyring::Entry> {
    // Screenshot runs and tests never touch the keychain, so they can't prompt for a password.
    if cfg!(test) || session_only() {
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
    #[cfg(not(feature = "screenshot"))]
    #[test]
    fn shot_variable_does_nothing_without_the_feature() {
        // SAFETY: tests that read REQUARA_SHOT only check it, never rely on it unset.
        unsafe { std::env::set_var("REQUARA_SHOT", "x.png") };
        assert!(!super::session_only());
    }

    use super::*;

    #[test]
    fn a_provider_callback_counts_only_with_its_state() {
        let line = |q: &str| format!("GET /callback?{q} HTTP/1.1\r\n");
        assert_eq!(
            parse_provider_callback(&line("code=abc&state=s1"), "s1"),
            Callback::Code("abc".into())
        );
        assert_eq!(
            parse_provider_callback(&line("code=abc&state=other"), "s1"),
            Callback::Other
        );
        assert_eq!(
            parse_provider_callback(&line("code=abc"), "s1"),
            Callback::Other
        );
        assert_eq!(
            parse_provider_callback(
                &line("error=access_denied&error_description=No+thanks&state=s1"),
                "s1"
            ),
            Callback::Failed("Sign-in failed: access_denied: No thanks".into())
        );
        assert_eq!(
            parse_provider_callback("GET /favicon.ico HTTP/1.1", "s1"),
            Callback::Other
        );
    }

    #[test]
    fn a_cancelled_provider_sign_in_stops_waiting() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let cancel = AtomicBool::new(true);
        let err = wait_for_provider_code(&listener, "s", &cancel).unwrap_err();
        assert_eq!(err.to_string(), "Sign-in cancelled");
    }

    #[test]
    fn the_sign_in_url_names_the_provider_port_and_challenge() {
        assert_eq!(
            login_url(
                "https://requara.fieldline.example",
                "google",
                51234,
                "abc-_123"
            ),
            "https://requara.fieldline.example/auth/login?provider=google&desktop_port=51234&desktop_challenge=abc-_123"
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
        parse_callback(line)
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
        // Nothing, or no target: not a request line.
        for line in ["", "\r\n", "GET", "   "] {
            assert_eq!(cb(line), Callback::Other, "{line:?}");
        }
        // A target that isn't the path `/callback` is not the callback.
        for line in [
            "GET callback?code=abc HTTP/1.1",
            // Used to be read as a port (`http://127.0.0.1:0/callback`) and accepted.
            "GET :0/callback?code=abc HTTP/1.1",
            "GET @evil.test/callback?code=abc HTTP/1.1",
            "GET .evil.test/callback?code=abc HTTP/1.1",
            "GET http://evil.test/callback?code=abc HTTP/1.1",
            "GET http://127.0.0.1/callback?code=abc HTTP/1.1",
            "GET //callback?code=abc HTTP/1.1",
            "GET /callback/../callback?code=abc HTTP/1.1",
            "GET /callback%3Fcode=abc HTTP/1.1",
            "GET /callback#?code=abc HTTP/1.1",
            "GET /callbacks?code=abc HTTP/1.1",
            "GET /Callback?code=abc HTTP/1.1",
            "\u{0}\u{1}\u{2} \u{3}",
            "GET /call back?code=abc HTTP/1.1",
        ] {
            assert_eq!(cb(line), Callback::Other, "{line:?}");
        }
    }

    #[test]
    fn only_a_get_over_http_1_is_the_callback() {
        for line in [
            "POST /callback?code=abc HTTP/1.1",
            "HEAD /callback?code=abc HTTP/1.1",
            "OPTIONS /callback?code=abc HTTP/1.1",
            "PUT /callback?error=nope HTTP/1.1",
            "get /callback?code=abc HTTP/1.1",
            "GETX /callback?code=abc HTTP/1.1",
            // No version, an unknown one, or words after it.
            "GET /callback?code=abc",
            "GET /callback?code=abc HTTP/2.0",
            "GET /callback?code=abc FTP/1.1",
            "GET /callback?error=nope http/1.1",
            "GET /callback?code=abc HTTP/1.1 extra",
        ] {
            assert_eq!(cb(line), Callback::Other, "{line:?}");
        }
        assert_eq!(
            cb("GET /callback?code=abc HTTP/1.0\r\n"),
            Callback::Code("abc".into())
        );
    }

    #[test]
    fn the_error_text_is_one_line_of_limited_length() {
        assert_eq!(
            cb("GET /callback?error=line+one%0D%0Aline%09two%00 HTTP/1.1"),
            Callback::Failed("line one  line two".into())
        );
        let long = "x".repeat(5000);
        let Callback::Failed(shown) = cb(&format!("GET /callback?error={long} HTTP/1.1")) else {
            panic!("not a failure");
        };
        assert_eq!(shown.chars().count(), MAX_ERROR_CHARS + 1);
        assert!(shown.ends_with('…'));
        // Cut on a character, not in the middle of one.
        let Callback::Failed(shown) = cb(&format!(
            "GET /callback?error={} HTTP/1.1",
            "%C3%A9".repeat(400)
        )) else {
            panic!("not a failure");
        };
        assert_eq!(shown, format!("{}…", "é".repeat(MAX_ERROR_CHARS)));
        // An empty error says as much as none.
        for line in [
            "GET /callback?error= HTTP/1.1",
            "GET /callback?error=%20%0A HTTP/1.1",
        ] {
            assert_eq!(
                cb(line),
                Callback::Failed("The server didn't send a sign-in code.".into()),
                "{line}"
            );
        }
    }

    #[test]
    fn a_provider_id_is_percent_encoded_in_the_sign_in_url() {
        for id in [
            "fieldline&desktop_port=1",
            "a b",
            "a+b",
            "a#frag",
            "a?b=c",
            "a%26b",
            "a/b",
            "sso=x&redirect=//evil.test",
            "società",
            "",
        ] {
            let url = login_url("https://requara.fieldline.example", id, 51234, "abc-_123");
            let parsed = url::Url::parse(&url).unwrap();
            assert_eq!(parsed.host_str(), Some("requara.fieldline.example"), "{id}");
            assert_eq!(parsed.path(), "/auth/login", "{id}");
            assert_eq!(parsed.fragment(), None, "{id}");
            let q: Vec<(String, String)> = parsed.query_pairs().into_owned().collect();
            assert_eq!(
                q,
                [
                    ("provider".to_string(), id.to_string()),
                    ("desktop_port".to_string(), "51234".to_string()),
                    ("desktop_challenge".to_string(), "abc-_123".to_string()),
                ],
                "{id}"
            );
        }
        // The ids servers use today are sent as they are.
        for id in [
            "google",
            "github",
            "microsoft",
            "sso",
            "fieldline-sso",
            "okta_2",
        ] {
            let url = login_url("https://a.test", id, 1, "c");
            assert!(url.contains(&format!("?provider={id}&")), "{url}");
        }
    }

    /// Sends raw bytes to the listener and returns its whole answer.
    fn raw(port: u16, bytes: &[u8]) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        // The listener may close before it has read everything (a line that
        // is too long), which resets the connection: that is an answer too.
        let _ = s.write_all(bytes);
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    #[test]
    fn the_listener_keeps_waiting_after_requests_that_are_not_the_callback() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let waiting = std::thread::spawn(move || wait_for_code(&listener));
        let long = format!("GET /callback?code={} HTTP/1.1\r\n\r\n", "a".repeat(20_000));
        for bytes in [
            &b"POST /callback?code=posted HTTP/1.1\r\n\r\n"[..],
            b"GET :0/callback?code=port HTTP/1.1\r\n\r\n",
            b"GET http://evil.test/callback?code=absolute HTTP/1.1\r\n\r\n",
            b"POST /callback?error=posted HTTP/1.1\r\n\r\n",
            b"GET /callback?code=no-version\r\n\r\n",
            b"GET /callback?code=\xff\xfe HTTP/1.1\r\n\r\n",
            b"\x16\x03\x01\x02\x00\x01\x00\x01\xfc\x03\x03\n",
            b"\r\n",
        ] {
            let answer = raw(port, bytes);
            assert!(
                answer.starts_with("HTTP/1.1 404 Not Found"),
                "{:?} gave {answer}",
                String::from_utf8_lossy(&bytes[..bytes.len().min(60)])
            );
        }
        // A line longer than the limit: refused, whatever the browser sees.
        let answer = raw(port, long.as_bytes());
        assert!(!answer.contains("200 OK"), "{answer}");
        // A connection that closes without sending anything, and one that
        // closes in the middle of the line.
        drop(TcpStream::connect(("127.0.0.1", port)).unwrap());
        let mut half = TcpStream::connect(("127.0.0.1", port)).unwrap();
        half.write_all(b"GET /callback?code=half").unwrap();
        drop(half);
        assert!(!waiting.is_finished());
        let page = browser(port, "/callback?code=the-real-one");
        assert!(page.starts_with("HTTP/1.1 200 OK"), "{page}");
        assert_eq!(waiting.join().unwrap().unwrap(), "the-real-one");
    }

    #[test]
    fn the_listener_counts_a_callback_whose_browser_left_before_the_answer() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(b"GET /callback?code=gone HTTP/1.1\r\n\r\n")
            .unwrap();
        drop(s);
        assert_eq!(wait_for_code(&listener).unwrap(), "gone");
    }

    /// Plays the browser against the real listener.
    fn browser(port: u16, target: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").unwrap();
        let mut out = String::new();
        if let Err(e) = s.read_to_string(&mut out) {
            panic!(
                "reading the answer to {target} failed ({:?}): {e}; got so far: {out:?}",
                e.kind()
            );
        }
        out
    }

    #[test]
    fn unread_headers_dont_reset_the_answer() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let waiting = std::thread::spawn(move || wait_for_code(&listener));
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        // The listener answers on the line alone, with the headers still
        // unread (more than one read's worth, like a browser's cookies).
        let request = format!(
            "GET /favicon.ico HTTP/1.1\r\nCookie: {}\r\n\r\n",
            "x".repeat(8 * 1024)
        );
        s.write_all(request.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out)
            .expect("the answer arrives whole");
        assert!(out.starts_with("HTTP/1.1 404 Not Found"), "{out}");
        let page = browser(port, "/callback?code=after");
        assert!(page.starts_with("HTTP/1.1 200 OK"), "{page}");
        assert_eq!(waiting.join().unwrap().unwrap(), "after");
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

    /// A client that sends its request line one byte at a time, `gap` apart,
    /// and never ends it. Returns how many bytes it got out before the
    /// listener let go of it.
    fn drip(port: u16, gap: Duration) -> usize {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut sent = 0;
        for byte in b"GET /callback?code=slow HTTP/1.1"
            .iter()
            .cycle()
            .take(2000)
        {
            if s.write_all(&[*byte]).is_err() {
                break;
            }
            sent += 1;
            std::thread::sleep(gap);
        }
        sent
    }

    #[test]
    fn a_slow_client_is_cut_off_at_the_deadline_and_the_callback_after_it_counts() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let line = Duration::from_millis(200);
        let waiting = std::thread::spawn(move || {
            wait_for_code_within(&listener, Duration::from_secs(60), line)
        });
        // Each byte arrives well inside the deadline, so a timeout for each
        // read alone would never end this connection.
        let slow = std::thread::spawn(move || drip(port, Duration::from_millis(20)));
        std::thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        // Queued behind the slow connection; answered once that is dropped.
        let page = browser(port, "/callback?code=after-the-slow-one");
        let waited = started.elapsed();
        assert!(page.starts_with("HTTP/1.1 200 OK"), "{page}");
        assert!(waited < Duration::from_millis(900), "waited {waited:?}");
        assert_eq!(waiting.join().unwrap().unwrap(), "after-the-slow-one");
        let sent = slow.join().unwrap();
        assert!(sent < 2000, "the slow client was never cut off");
    }

    #[test]
    fn a_slow_client_gets_the_404_at_the_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let waiting = std::thread::spawn(move || {
            wait_for_code_within(
                &listener,
                Duration::from_secs(60),
                Duration::from_millis(150),
            )
        });
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let started = Instant::now();
        let mut reader = s.try_clone().unwrap();
        let answer = std::thread::spawn(move || {
            let mut out = String::new();
            let _ = reader.read_to_string(&mut out);
            (out, started.elapsed())
        });
        for byte in b"GET /callback?code=slow" {
            if s.write_all(&[*byte]).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let (out, took) = answer.join().unwrap();
        assert!(out.starts_with("HTTP/1.1 404 Not Found"), "{out}");
        assert!(
            took >= Duration::from_millis(100),
            "cut off early: {took:?}"
        );
        assert!(took < Duration::from_millis(800), "cut off late: {took:?}");
        assert!(!waiting.is_finished());
        let page = browser(port, "/callback?code=next");
        assert!(page.starts_with("HTTP/1.1 200 OK"), "{page}");
        assert_eq!(waiting.join().unwrap().unwrap(), "next");
    }

    #[test]
    fn sign_in_times_out_while_slow_clients_keep_arriving() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        for _ in 0..4 {
            std::thread::spawn(move || drip(port, Duration::from_millis(20)));
        }
        let started = Instant::now();
        let err = wait_for_code_within(
            &listener,
            Duration::from_millis(300),
            Duration::from_millis(100),
        )
        .unwrap_err();
        let took = started.elapsed();
        assert_eq!(err.to_string(), "Sign-in timed out. Try again.");
        assert!(took >= Duration::from_millis(300), "{took:?}");
        assert!(took < Duration::from_millis(900), "{took:?}");
    }

    #[test]
    fn a_line_of_exactly_the_limit_is_read_and_one_byte_more_is_not() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let waiting = std::thread::spawn(move || wait_for_code(&listener));
        let fixed = "GET /callback?code= HTTP/1.1\n".len();
        let over = "a".repeat(MAX_REQUEST_LINE - fixed + 1);
        let answer = raw(
            port,
            format!("GET /callback?code={over} HTTP/1.1\n").as_bytes(),
        );
        assert!(!answer.contains("200 OK"), "{answer}");
        assert!(!waiting.is_finished());
        let exact = "b".repeat(MAX_REQUEST_LINE - fixed);
        let answer = raw(
            port,
            format!("GET /callback?code={exact} HTTP/1.1\n").as_bytes(),
        );
        assert!(answer.starts_with("HTTP/1.1 200 OK"), "{answer}");
        assert_eq!(waiting.join().unwrap().unwrap(), exact);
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
