//! OAuth 2.0 and JWT bearer auth for requests sent from this computer, as
//! the server's runner does them for team requests
//! (server/api/rust/engine/src/runner/auth.rs): a pasted access token, one fetched
//! with the client-credentials or password grant (kept until it expires), or
//! one got by signing in in the browser (authorization code with PKCE); and
//! an HS256/384/512 JWT signed here.
//!
//! Signing in follows RFC 8252: the browser is sent back to the loopback
//! address on a port the OS picks for each sign-in ([`listen`]). For a team request the server builds the sign-in
//! address and trades the code (it fills in the {{variables}}, secrets
//! included); for a request on this computer the app does both itself.

use std::collections::HashMap;
use std::net::TcpListener;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use rand::Rng as _;
use serde::Deserialize;
use sha2::{Digest, Sha256, Sha384, Sha512};

use crate::api::Client;
use crate::local::Auth;

/// The redirect URI's shape, shown before a sign-in has picked its port.
/// Identity providers that follow RFC 8252 (section 7.3) accept any port on
/// the loopback address.
pub const REDIRECT_PATTERN: &str = "http://127.0.0.1:<port>/callback";

/// A loopback port picked by the OS for one sign-in, and its redirect URI.
pub fn listen() -> Result<(TcpListener, String)> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .context("couldn't open a local port for the sign-in to come back to")?;
    let port = listener.local_addr()?.port();
    Ok((listener, format!("http://127.0.0.1:{port}/callback")))
}

/// What a token endpoint answered.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenSet {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    /// Unix seconds; 0 when the provider didn't say.
    #[serde(default)]
    pub expires_at: i64,
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

// ----- JWT -----

/// HMAC (RFC 2104) over a hash with the given block size in bytes.
pub(crate) fn hmac<D: Digest>(block: usize, key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut k = if key.len() > block {
        D::digest(key).to_vec()
    } else {
        key.to_vec()
    };
    k.resize(block, 0);
    let pad = |b: u8| k.iter().map(|x| x ^ b).collect::<Vec<u8>>();
    let mut inner = D::new();
    inner.update(pad(0x36));
    inner.update(data);
    let inner = inner.finalize();
    let mut outer = D::new();
    outer.update(pad(0x5c));
    outer.update(inner);
    outer.finalize().to_vec()
}

/// An HS256/384/512 token for the payload (JSON claims) and secret; iat is
/// added when the payload has none. As the server's signJWT.
pub fn sign_jwt(alg: &str, secret: &str, payload: &str) -> Result<String> {
    sign_jwt_at(alg, secret, payload, now())
}

fn sign_jwt_at(alg: &str, secret: &str, payload: &str, iat: i64) -> Result<String> {
    let alg = match alg.to_uppercase().as_str() {
        "" | "HS256" => "HS256",
        "HS384" => "HS384",
        "HS512" => "HS512",
        other => bail!("JWT: algorithm {other} isn't supported (HS256, HS384, HS512)"),
    };
    let mut claims = serde_json::Map::new();
    if !payload.trim().is_empty() {
        claims = serde_json::from_str(payload)
            .map_err(|e| anyhow!("JWT payload isn't valid JSON: {e}"))?;
    }
    claims.entry("iat").or_insert(iat.into());
    let head = serde_json::json!({ "alg": alg, "typ": "JWT" });
    let unsigned = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(head.to_string()),
        URL_SAFE_NO_PAD.encode(serde_json::Value::Object(claims).to_string())
    );
    let (key, data) = (secret.as_bytes(), unsigned.as_bytes());
    let sig = match alg {
        "HS256" => hmac::<Sha256>(64, key, data),
        "HS384" => hmac::<Sha384>(128, key, data),
        _ => hmac::<Sha512>(128, key, data),
    };
    Ok(format!("{unsigned}.{}", URL_SAFE_NO_PAD.encode(sig)))
}

// ----- OAuth 2.0 -----

type Cache = HashMap<String, (String, Instant)>;
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// The access token to send: the one given, one fetched with the
/// client-credentials or password grant (reused until it expires), or for
/// the authorization-code grant the one got by signing in, refreshed when it
/// has expired and a refresh token is there.
pub fn access_token(a: &Auth) -> Result<String> {
    match a.grant_type.as_str() {
        "" | "manual" => Ok(a.token.clone()),
        "authorization_code" => {
            let fresh = a.expires_at == 0 || now() < a.expires_at - 30;
            if !a.token.is_empty() && fresh {
                return Ok(a.token.clone());
            }
            if !a.refresh_token.is_empty() {
                let form = vec![
                    ("grant_type", "refresh_token".to_string()),
                    ("refresh_token", a.refresh_token.clone()),
                ];
                return cached_token(a, form)
                    .map_err(|e| anyhow!("{e:#}. Sign in again with Get new access token"));
            }
            if !a.token.is_empty() {
                bail!("OAuth 2.0: the access token has expired. Get a new one in the Auth tab");
            }
            bail!(
                "OAuth 2.0: there's no access token yet. Click Get new access token in the Auth tab to sign in"
            )
        }
        "client_credentials" | "password" => {
            let mut form = vec![("grant_type", a.grant_type.clone())];
            if a.grant_type == "password" {
                form.push(("username", a.username.clone()));
                form.push(("password", a.password.clone()));
            }
            if !a.scope.is_empty() {
                form.push(("scope", a.scope.clone()));
            }
            cached_token(a, form)
        }
        other => bail!("OAuth 2.0: grant type {other:?} isn't supported"),
    }
}

fn cached_token(a: &Auth, form: Vec<(&str, String)>) -> Result<String> {
    let key = format!(
        "{}\0{form:?}\0{}\0{}",
        a.token_url, a.client_id, a.client_secret
    );
    {
        let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((tok, until)) = cache.as_ref().and_then(|c| c.get(&key))
            && Instant::now() < *until
        {
            return Ok(tok.clone());
        }
    }
    let ts = request_token(a, form)?;
    let left = if ts.expires_at > 0 {
        (ts.expires_at - now()).max(0) as u64
    } else {
        300
    };
    let until = Instant::now() + Duration::from_secs(left.saturating_sub(30));
    CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_default()
        .insert(key, (ts.access_token.clone(), until));
    Ok(ts.access_token)
}

/// POSTs `form` to the token URL with the client's credentials: in a Basic
/// header by default, in the body when asked or when there is no secret
/// (a public client).
fn request_token(a: &Auth, mut form: Vec<(&str, String)>) -> Result<TokenSet> {
    if a.token_url.trim().is_empty() {
        bail!("OAuth 2.0: set the access token URL");
    }
    let secret = &a.client_secret;
    let in_body = a.client_auth == "body" || secret.is_empty();
    if in_body {
        if !a.client_id.is_empty() {
            form.push(("client_id", a.client_id.clone()));
        }
        if !secret.is_empty() {
            form.push(("client_secret", secret.clone()));
        }
    }
    let body: String = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(form.iter().map(|(k, v)| (*k, v.as_str())))
        .finish();
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("Requara-Desktop/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(20))
        .build()?;
    let mut rb = client
        .post(a.token_url.trim())
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .body(body);
    if !in_body {
        let esc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
        let pair = format!("{}:{}", esc(&a.client_id), esc(secret));
        rb = rb.header("Authorization", format!("Basic {}", STANDARD.encode(pair)));
    }
    let res = rb
        .send()
        .map_err(|e| anyhow!("OAuth 2.0 token request failed: {e}"))?;
    let status = res.status();
    let text = res.text().unwrap_or_default();
    read_token(status.as_u16(), status.to_string(), &text)
}

/// Reads a token endpoint's answer: JSON, or the form encoding some older
/// servers use.
fn read_token(status: u16, status_line: String, text: &str) -> Result<TokenSet> {
    #[derive(Default, Deserialize)]
    struct Answer {
        #[serde(default)]
        access_token: String,
        #[serde(default)]
        refresh_token: String,
        #[serde(default)]
        expires_in: i64,
        #[serde(default)]
        error: String,
        #[serde(default)]
        error_description: String,
    }
    let mut parsed = serde_json::from_str::<Answer>(text).ok();
    if parsed.is_none() && status < 400 {
        let get = |k: &str| {
            url::form_urlencoded::parse(text.as_bytes())
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default()
        };
        if !get("access_token").is_empty() {
            parsed = Some(Answer {
                access_token: get("access_token"),
                refresh_token: get("refresh_token"),
                ..Default::default()
            });
        }
    }
    let tok = parsed.unwrap_or_default();
    if status >= 400 || tok.access_token.is_empty() {
        let mut msg = format!("{} {}", tok.error, tok.error_description)
            .trim()
            .to_string();
        if msg.is_empty() {
            msg = status_line;
        }
        bail!("OAuth 2.0 token request: {msg}");
    }
    Ok(TokenSet {
        access_token: tok.access_token,
        refresh_token: tok.refresh_token,
        expires_at: if tok.expires_in > 0 {
            now() + tok.expires_in
        } else {
            0
        },
    })
}

/// The PKCE code_challenge for `method` (S256 by default, plain; off gives none).
pub fn pkce_challenge(method: &str, verifier: &str) -> Option<String> {
    match method.to_lowercase().as_str() {
        "" | "s256" => Some(URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))),
        "plain" => Some(verifier.to_string()),
        _ => None,
    }
}

/// Where the browser signs in for the authorization-code grant.
pub fn authorize_url(a: &Auth, redirect: &str, state: &str, verifier: &str) -> Result<String> {
    let mut u = url::Url::parse(a.auth_url.trim())
        .ok()
        .filter(|u| u.has_host())
        .context(
            "OAuth 2.0: set the authorization URL, for example https://auth.example.com/authorize",
        )?;
    if a.client_id.is_empty() {
        bail!("OAuth 2.0: set the client ID");
    }
    {
        let mut q = u.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", &a.client_id)
            .append_pair("redirect_uri", redirect)
            .append_pair("state", state);
        if !a.scope.is_empty() {
            q.append_pair("scope", &a.scope);
        }
        if !a.audience.is_empty() {
            q.append_pair("audience", &a.audience);
        }
        if let Some(ch) = pkce_challenge(&a.pkce, verifier) {
            q.append_pair("code_challenge", &ch);
            let plain = a.pkce.eq_ignore_ascii_case("plain");
            q.append_pair(
                "code_challenge_method",
                if plain { "plain" } else { "S256" },
            );
        }
    }
    Ok(u.into())
}

fn exchange_code(a: &Auth, code: &str, verifier: &str, redirect: &str) -> Result<TokenSet> {
    let mut form = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code.to_string()),
        ("redirect_uri", redirect.to_string()),
    ];
    if pkce_challenge(&a.pkce, verifier).is_some() {
        form.push(("code_verifier", verifier.to_string()));
    }
    request_token(a, form)
}

/// RFC 7636 unreserved characters, `n` of them.
fn random(n: usize) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
    let mut rng = rand::rng();
    (0..n)
        .map(|_| CHARS[rng.random_range(0..CHARS.len())] as char)
        .collect()
}

/// Whose variables apply when the server builds the sign-in address.
pub struct Team {
    pub client: Client,
    pub collection_id: String,
    pub environment_id: String,
}

/// Signs in in the system browser and returns the tokens. Blocks until the
/// browser comes back to `redirect` (from [`listen`]) or five minutes pass.
pub fn sign_in(
    listener: TcpListener,
    redirect: &str,
    a: &Auth,
    team: Option<Team>,
    cancel: &AtomicBool,
) -> Result<TokenSet> {
    let state = random(32);
    let verifier = random(64);
    let url = match &team {
        Some(t) => t.client.oauth2_authorize(
            a,
            &t.collection_id,
            &t.environment_id,
            redirect,
            &state,
            &verifier,
        )?,
        None => authorize_url(a, redirect, &state, &verifier)?,
    };
    open::that_detached(&url).with_context(|| format!("couldn't open the browser at {url}"))?;
    let code = crate::auth::wait_for_provider_code(&listener, &state, cancel)?;
    match &team {
        Some(t) => t.client.oauth2_token(
            a,
            &t.collection_id,
            &t.environment_id,
            redirect,
            &verifier,
            &code,
        ),
        None => exchange_code(a, &code, &verifier, redirect),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: &str = "http://127.0.0.1:50000/callback";
    use crate::testutil::{Reply, TestServer};

    #[test]
    fn hmac_matches_rfc_4231() {
        // Test case 2.
        let hex = |b: Vec<u8>| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let (key, data) = (
            b"Jefe".as_slice(),
            b"what do ya want for nothing?".as_slice(),
        );
        assert_eq!(
            hex(hmac::<Sha256>(64, key, data)),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert_eq!(
            hex(hmac::<Sha512>(128, key, data)),
            "164b7a7bfcf819e2e395fbe73b56e0a387bd64222e831fd610270cd7ea2505549758bf75c05a994a6d034f65f8f0e6fdcaeab1a34d4a6b4b636e070a38bce737"
        );
        // A key longer than the block is hashed first (test case 6).
        assert_eq!(
            hex(hmac::<Sha256>(
                64,
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn a_jwt_is_signed_as_the_server_signs_it() {
        // jwt.io's example token: HS256, secret "your-256-bit-secret", no iat added.
        let t = sign_jwt_at(
            "HS256",
            "your-256-bit-secret",
            r#"{"sub":"1234567890","name":"John Doe","iat":1516239022}"#,
            0,
        )
        .unwrap();
        // Header and claims as written (key order kept), then the signature jwt.io gives.
        let (unsigned, sig) = t.rsplit_once('.').unwrap();
        assert_eq!(
            unsigned,
            format!(
                "{}.{}",
                URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#),
                URL_SAFE_NO_PAD
                    .encode(r#"{"sub":"1234567890","name":"John Doe","iat":1516239022}"#)
            )
        );
        assert_eq!(sig, "SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c");
        // iat is added when missing; an empty payload is fine.
        let t = sign_jwt_at("hs512", "k", "", 42).unwrap();
        let claims = t.split('.').nth(1).unwrap();
        assert_eq!(URL_SAFE_NO_PAD.decode(claims).unwrap(), br#"{"iat":42}"#);
        assert!(t.starts_with(&URL_SAFE_NO_PAD.encode(r#"{"alg":"HS512","typ":"JWT"}"#)));
        assert!(
            sign_jwt("RS256", "k", "")
                .unwrap_err()
                .to_string()
                .contains("HS256, HS384, HS512")
        );
        assert!(
            sign_jwt("", "k", "{nope")
                .unwrap_err()
                .to_string()
                .contains("isn't valid JSON")
        );
    }

    fn oauth(grant: &str, token_url: &str) -> Auth {
        Auth {
            kind: "oauth2".into(),
            grant_type: grant.into(),
            token_url: token_url.into(),
            client_id: "app".into(),
            client_secret: "s3cret".into(),
            scope: "read write".into(),
            ..Default::default()
        }
    }

    #[test]
    fn client_credentials_fetch_a_token_once_and_reuse_it() {
        let server = TestServer::start(|_| {
            Reply::json(
                200,
                r#"{"access_token":"at-1","token_type":"bearer","expires_in":3600}"#,
            )
        });
        let a = oauth("client_credentials", &format!("{}/token", server.url));
        assert_eq!(access_token(&a).unwrap(), "at-1");
        assert_eq!(access_token(&a).unwrap(), "at-1");
        let seen = server.drain();
        assert_eq!(seen.len(), 1, "the second send reuses the token");
        assert_eq!(seen[0].method, "POST");
        assert_eq!(
            seen[0].header("authorization"),
            Some(format!("Basic {}", STANDARD.encode("app:s3cret")).as_str())
        );
        assert_eq!(
            seen[0].body,
            "grant_type=client_credentials&scope=read+write"
        );
    }

    #[test]
    fn the_password_grant_can_send_the_client_in_the_body() {
        let server = TestServer::start(|_| Reply::json(200, r#"{"access_token":"pw"}"#));
        let a = Auth {
            client_auth: "body".into(),
            username: "ada".into(),
            password: "p w".into(),
            scope: String::new(),
            ..oauth("password", &format!("{}/token", server.url))
        };
        assert_eq!(access_token(&a).unwrap(), "pw");
        let seen = server.drain();
        assert!(seen[0].headers("authorization").is_empty());
        assert_eq!(
            seen[0].body,
            "grant_type=password&username=ada&password=p+w&client_id=app&client_secret=s3cret"
        );
    }

    #[test]
    fn a_token_endpoint_error_is_shown() {
        let server = TestServer::start(|_| {
            Reply::json(
                401,
                r#"{"error":"invalid_client","error_description":"bad secret"}"#,
            )
        });
        let a = oauth("client_credentials", &format!("{}/t", server.url));
        assert_eq!(
            access_token(&a).unwrap_err().to_string(),
            "OAuth 2.0 token request: invalid_client bad secret"
        );
        assert_eq!(
            access_token(&oauth("client_credentials", ""))
                .unwrap_err()
                .to_string(),
            "OAuth 2.0: set the access token URL"
        );
    }

    #[test]
    fn each_sign_in_listens_on_a_port_the_os_picks() {
        let (a, ra) = listen().unwrap();
        let (b, rb) = listen().unwrap();
        let port = |l: &TcpListener| l.local_addr().unwrap().port();
        assert_ne!(port(&a), port(&b));
        assert_eq!(ra, format!("http://127.0.0.1:{}/callback", port(&a)));
        assert_eq!(rb, format!("http://127.0.0.1:{}/callback", port(&b)));
    }

    #[test]
    fn a_form_encoded_answer_is_read() {
        let t = read_token(200, "200 OK".into(), "access_token=abc&scope=x").unwrap();
        assert_eq!(t.access_token, "abc");
    }

    #[test]
    fn the_authorization_code_token_is_used_until_it_expires_then_refreshed() {
        let mut a = oauth("authorization_code", "");
        a.token = "signed-in".into();
        assert_eq!(access_token(&a).unwrap(), "signed-in");
        a.expires_at = now() + 3600;
        assert_eq!(access_token(&a).unwrap(), "signed-in");
        a.expires_at = now() - 10;
        assert!(
            access_token(&a)
                .unwrap_err()
                .to_string()
                .contains("has expired")
        );
        a.token.clear();
        assert!(
            access_token(&a)
                .unwrap_err()
                .to_string()
                .contains("no access token yet")
        );

        let server = TestServer::start(|_| Reply::json(200, r#"{"access_token":"fresh"}"#));
        a.token_url = format!("{}/token", server.url);
        a.refresh_token = "rt".into();
        assert_eq!(access_token(&a).unwrap(), "fresh");
        assert_eq!(
            server.drain()[0].body,
            "grant_type=refresh_token&refresh_token=rt"
        );
    }

    #[test]
    fn the_sign_in_address_carries_the_client_and_the_pkce_challenge() {
        let a = Auth {
            auth_url: "https://id.example.com/authorize?tenant=t".into(),
            audience: "https://api.example.com".into(),
            ..oauth("authorization_code", "")
        };
        let u = url::Url::parse(&authorize_url(&a, R, "st", "verifier").unwrap()).unwrap();
        let q: HashMap<_, _> = u.query_pairs().into_owned().collect();
        assert_eq!(q["tenant"], "t");
        assert_eq!(q["response_type"], "code");
        assert_eq!(q["client_id"], "app");
        assert_eq!(q["redirect_uri"], R);
        assert_eq!(q["state"], "st");
        assert_eq!(q["scope"], "read write");
        assert_eq!(q["audience"], "https://api.example.com");
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(
            q["code_challenge"],
            pkce_challenge("S256", "verifier").unwrap()
        );
        // PKCE off: no challenge.
        let off = Auth {
            pkce: "off".into(),
            ..a.clone()
        };
        assert!(
            !authorize_url(&off, R, "s", "v")
                .unwrap()
                .contains("code_challenge")
        );
        assert!(
            authorize_url(
                &Auth {
                    auth_url: String::new(),
                    ..a.clone()
                },
                "r",
                "s",
                "v"
            )
            .is_err()
        );
        assert!(
            authorize_url(
                &Auth {
                    client_id: String::new(),
                    ..a
                },
                "r",
                "s",
                "v"
            )
            .is_err()
        );
        // RFC 7636 appendix B.
        assert_eq!(
            pkce_challenge("S256", "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk").unwrap(),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn the_code_is_traded_with_the_verifier() {
        let server = TestServer::start(|_| {
            Reply::json(
                200,
                r#"{"access_token":"a","refresh_token":"r","expires_in":60}"#,
            )
        });
        let a = Auth {
            client_secret: String::new(),
            ..oauth("authorization_code", &format!("{}/token", server.url))
        };
        let t = exchange_code(&a, "c0de", "ver", R).unwrap();
        assert_eq!(
            (t.access_token.as_str(), t.refresh_token.as_str()),
            ("a", "r")
        );
        assert!(t.expires_at > now());
        let body = server.drain()[0].body.clone();
        assert_eq!(
            body,
            "grant_type=authorization_code&code=c0de&redirect_uri=http%3A%2F%2F127.0.0.1%3A50000%2Fcallback&code_verifier=ver&client_id=app"
        );
    }
}
