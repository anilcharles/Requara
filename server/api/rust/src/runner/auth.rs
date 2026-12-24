//! Request signing and token fetching for the runner: a port of
//! server/api/internal/runner/auth.go (OAuth 2.0, JWT, AWS Signature Version 4
//! and HTTP Digest). The functions take plain values, and the clock is passed
//! in (unix seconds, or a DateTime for SigV4), so the same inputs give the same
//! answer. rust/fixtures/runner holds Go's answers; auth_tests.rs checks them
//! byte for byte.

use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use md5::Md5;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256, Sha384, Sha512};

use super::helpers::substitute;
use super::transport::Guarded;

/// A keyed hash over (key, data), as HMAC is used here.
type MacFn = fn(&[u8], &[u8]) -> Vec<u8>;

/// Go's map[string]string of variables.
pub type Vars = HashMap<String, String>;

// ----- OAuth 2.0 -----

/// The OAuth 2.0 settings of a request (the oauth2 part of Go's Auth).
#[derive(Debug, Clone, Default)]
pub struct OAuth2 {
    /// "", "manual", "client_credentials", "password" or "authorization_code".
    pub grant_type: String,
    /// The access token (manual, or one got by signing in).
    pub token: String,
    pub refresh_token: String,
    /// Unix seconds when the token expires; 0 = not known.
    pub expires_at: i64,
    pub token_url: String,
    pub client_id: String,
    pub client_secret: String,
    /// "body" sends the client credentials in the form, otherwise Basic auth.
    pub client_auth: String,
    pub scope: String,
    pub username: String,
    pub password: String,
    pub auth_url: String,
    pub audience: String,
    /// "S256", "plain", or "off" / "" for none.
    pub pkce: String,
}

impl OAuth2 {
    /// The OAuth 2.0 part of a request's auth.
    pub fn from_auth(a: &super::spec::Auth) -> Self {
        OAuth2 {
            grant_type: a.grant_type.clone(),
            token: a.token.clone(),
            refresh_token: a.refresh_token.clone(),
            expires_at: a.expires_at,
            token_url: a.token_url.clone(),
            client_id: a.client_id.clone(),
            client_secret: a.client_secret.clone(),
            client_auth: a.client_auth.clone(),
            scope: a.scope.clone(),
            username: a.username.clone(),
            password: a.password.clone(),
            auth_url: a.auth_url.clone(),
            audience: a.audience.clone(),
            pkce: a.pkce.clone(),
        }
    }
}

/// What an OAuth 2.0 token endpoint answered (Go's TokenSet).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenSet {
    pub access_token: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub refresh_token: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub token_type: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub scope: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id_token: String,
    /// Unix seconds; 0 = the server didn't say.
    #[serde(skip_serializing_if = "is_zero")]
    pub expires_at: i64,
}

fn is_zero(v: &i64) -> bool {
    *v == 0
}

/// Form fields, sorted by name like Go's url.Values.
pub type Form = BTreeMap<String, String>;

fn form(pairs: &[(&str, &str)]) -> Form {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn encode_form(f: &Form) -> String {
    f.iter()
        .map(|(k, v)| format!("{}={}", query_escape(k), query_escape(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Tokens fetched for the client-credentials and password grants, by the
/// token URL, the form and the client. Each is kept until it expires.
static TOKEN_CACHE: LazyLock<Mutex<HashMap<String, (String, i64)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Returns the access token to send, fetching or refreshing it when the grant
/// needs it. now is unix seconds.
pub async fn oauth2_token(
    client: &reqwest::Client,
    a: &OAuth2,
    vars: &Vars,
    now: i64,
) -> Result<String, String> {
    oauth2_token_with(
        Net {
            client,
            guard: None,
        },
        a,
        vars,
        now,
    )
    .await
}

/// oauth2_token through the runner's guard: a token URL whose host is an internal address is
/// refused, as Go's dialer refuses it (reqwest never asks the guard's resolver for an address
/// written as the host).
pub async fn oauth2_token_guarded(
    g: &Guarded,
    a: &OAuth2,
    vars: &Vars,
    now: i64,
) -> Result<String, String> {
    let net = Net {
        client: g.client(),
        guard: Some(g),
    };
    oauth2_token_with(net, a, vars, now).await
}

/// The client a token request goes out on, and the guard that checks its URL first.
#[derive(Clone, Copy)]
struct Net<'a> {
    client: &'a reqwest::Client,
    guard: Option<&'a Guarded>,
}

async fn oauth2_token_with(
    net: Net<'_>,
    a: &OAuth2,
    vars: &Vars,
    now: i64,
) -> Result<String, String> {
    match a.grant_type.as_str() {
        "" | "manual" => Ok(substitute(&a.token, vars)),
        "authorization_code" => {
            let tok = substitute(&a.token, vars);
            let fresh = a.expires_at == 0 || now < a.expires_at.saturating_sub(30);
            if !tok.is_empty() && fresh {
                return Ok(tok);
            }
            let refresh = substitute(&a.refresh_token, vars);
            if !refresh.is_empty() {
                let f = form(&[
                    ("grant_type", "refresh_token"),
                    ("refresh_token", refresh.as_str()),
                ]);
                let ts = cached_token(net, a, vars, f, now)
                    .await
                    .map_err(|e| format!("{e}. Sign in again with Get new access token"))?;
                return Ok(ts.access_token);
            }
            if !tok.is_empty() {
                return Err(
                    "OAuth 2.0: the access token has expired. Get a new one in the Auth tab".into(),
                );
            }
            Err("OAuth 2.0: there's no access token yet. Click Get new access token in the Auth tab to sign in".into())
        }
        "client_credentials" => {
            let f = form(&[("grant_type", "client_credentials")]);
            grant_token(net, a, vars, f, now).await
        }
        "password" => {
            let username = substitute(&a.username, vars);
            let password = substitute(&a.password, vars);
            let f = form(&[
                ("grant_type", "password"),
                ("username", username.as_str()),
                ("password", password.as_str()),
            ]);
            grant_token(net, a, vars, f, now).await
        }
        other => Err(format!("OAuth 2.0: grant type {other:?} isn't supported")),
    }
}

async fn grant_token(
    net: Net<'_>,
    a: &OAuth2,
    vars: &Vars,
    mut f: Form,
    now: i64,
) -> Result<String, String> {
    let scope = substitute(&a.scope, vars);
    if !scope.is_empty() {
        f.insert("scope".into(), scope);
    }
    Ok(cached_token(net, a, vars, f, now).await?.access_token)
}

/// Asks the token URL, reusing an earlier answer to the same question until it expires.
async fn cached_token(
    net: Net<'_>,
    a: &OAuth2,
    vars: &Vars,
    f: Form,
    now: i64,
) -> Result<TokenSet, String> {
    let token_url = substitute(&a.token_url, vars);
    let client_id = substitute(&a.client_id, vars);
    let secret = substitute(&a.client_secret, vars);
    let key = format!(
        "{token_url}\x00{}\x00{client_id}\x00{secret}",
        encode_form(&f)
    );
    let hit = TOKEN_CACHE
        .lock()
        .expect("token cache lock")
        .get(&key)
        .cloned();
    if let Some((token, expires)) = hit
        && now < expires
    {
        return Ok(TokenSet {
            access_token: token,
            ..Default::default()
        });
    }
    let ts = request_token_with(net, a, vars, f, now).await?;
    let expires = if ts.expires_at > 0 {
        ts.expires_at.saturating_sub(30)
    } else {
        now.saturating_add(300 - 30)
    };
    TOKEN_CACHE
        .lock()
        .expect("token cache lock")
        .insert(key, (ts.access_token.clone(), expires));
    Ok(ts)
}

/// Raw token endpoint answer, as Go decodes it.
#[derive(Default)]
struct RawToken {
    access_token: String,
    refresh_token: String,
    token_type: String,
    scope: String,
    id_token: String,
    expires_in: i64,
    error: String,
    error_description: String,
}

/// Reads a token answer the way Go's json.Unmarshal into RawToken does: a key
/// matches a field name exactly or else ignoring case, null leaves a field
/// empty, and a field of the wrong type is reported (the second value) while
/// the others are still read. Text that isn't JSON reports too.
fn read_token_fields(body: &[u8]) -> (RawToken, bool) {
    // Go's scanner runs first: text it refuses is not a token answer.
    if json_syntax(body).is_err() {
        return (RawToken::default(), true);
    }
    // A deep tree is dropped recursively, so a large answer is read on a big stack.
    if body.len() > 4096 {
        let owned = body.to_vec();
        return super::json_tree::on_big_stack(move || read_token_fields_checked(&owned));
    }
    read_token_fields_checked(body)
}

fn read_token_fields_checked(body: &[u8]) -> (RawToken, bool) {
    let m = match super::json_tree::parse(body) {
        Ok(Value::Object(m)) => m,
        Ok(Value::Null) => return (RawToken::default(), false),
        _ => return (RawToken::default(), true),
    };
    // Go's decoder assigns every key that matches a field name, in document order,
    // so the last one (of any letter case) is the value. preserve_order keeps the order.
    let field = |name: &str| -> Option<&Value> {
        m.iter()
            .rev()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
    };
    let mut bad = false;
    let mut text = |name: &str| -> String {
        match field(name) {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(_) => {
                bad = true;
                String::new()
            }
        }
    };
    let tok = RawToken {
        access_token: text("access_token"),
        refresh_token: text("refresh_token"),
        token_type: text("token_type"),
        scope: text("scope"),
        id_token: text("id_token"),
        error: text("error"),
        error_description: text("error_description"),
        expires_in: 0,
    };
    let expires_in = match field("expires_in") {
        None | Some(Value::Null) => 0,
        Some(v) => v.as_i64().unwrap_or_else(|| {
            bad = true;
            0
        }),
    };
    (RawToken { expires_in, ..tok }, bad)
}

/// POSTs form to the token URL with the client's credentials.
pub async fn request_token(
    client: &reqwest::Client,
    a: &OAuth2,
    vars: &Vars,
    f: Form,
    now: i64,
) -> Result<TokenSet, String> {
    request_token_with(
        Net {
            client,
            guard: None,
        },
        a,
        vars,
        f,
        now,
    )
    .await
}

async fn request_token_with(
    net: Net<'_>,
    a: &OAuth2,
    vars: &Vars,
    mut f: Form,
    now: i64,
) -> Result<TokenSet, String> {
    let client = net.client;
    let token_url = substitute(&a.token_url, vars);
    if token_url.is_empty() {
        return Err("OAuth 2.0: set the access token URL".into());
    }
    // reqwest never asks the guard's resolver for an address written as the host; Go's
    // dialer refuses it before the request goes out.
    if let Some(g) = net.guard
        && let Ok(u) = reqwest::Url::parse(&token_url)
        && let Err(b) = g.check(&u).await
    {
        return Err(format!("OAuth 2.0 token request failed: {b}"));
    }
    let client_id = substitute(&a.client_id, vars);
    let secret = substitute(&a.client_secret, vars);
    // Public clients (PKCE, no secret) send their ID in the body.
    if a.client_auth == "body" || secret.is_empty() {
        if !client_id.is_empty() {
            f.insert("client_id".into(), client_id.clone());
        }
        if !secret.is_empty() {
            f.insert("client_secret".into(), secret.clone());
        }
    }
    let mut req = client
        .post(&token_url)
        .timeout(Duration::from_secs(20))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .header("User-Agent", "Requara/1.0")
        .body(encode_form(&f));
    if a.client_auth != "body" && !secret.is_empty() {
        req = req.basic_auth(query_escape(&client_id), Some(query_escape(&secret)));
    }
    let resp = req.send().await.map_err(|e| {
        format!(
            "OAuth 2.0 token request failed: {}",
            super::guard::friendly_err(&e, Duration::from_secs(20), "POST", &token_url)
        )
    })?;
    let status = resp.status();
    // Go's resp.Status is the code and the server's own reason phrase.
    let reason = resp
        .extensions()
        .get::<hyper::ext::ReasonPhrase>()
        .map(|r| String::from_utf8_lossy(r.as_bytes()).into_owned())
        .unwrap_or_else(|| status.canonical_reason().unwrap_or("").to_string());
    let status_line = format!("{} {reason}", status.as_u16());
    // Read in chunks and stop at the 1 MB Go reads; a body that fails partway
    // keeps the bytes that arrived, as Go parses what it got.
    let mut resp = resp;
    let mut body: Vec<u8> = Vec::new();
    while body.len() < (1 << 20) {
        match resp.chunk().await {
            Ok(Some(chunk)) => body.extend_from_slice(&chunk),
            Ok(None) | Err(_) => break,
        }
    }
    body.truncate(1 << 20);
    let body = &body[..];

    let (mut tok, mut jerr) = read_token_fields(body);
    if jerr && status.as_u16() < 400 {
        // Some older servers (GitHub without Accept) answer form-encoded.
        if let Some(v) = parse_query_strict(body) {
            let get = |k: &str| {
                v.get(k.as_bytes())
                    .and_then(|x| x.first())
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_default()
            };
            if !get("access_token").is_empty() {
                tok = RawToken {
                    access_token: get("access_token"),
                    refresh_token: get("refresh_token"),
                    token_type: get("token_type"),
                    scope: get("scope"),
                    ..Default::default()
                };
                jerr = false;
            }
        }
    }
    if jerr || status.as_u16() >= 400 || tok.access_token.is_empty() {
        let msg = format!("{} {}", tok.error, tok.error_description)
            .trim()
            .to_string();
        let msg = if msg.is_empty() { status_line } else { msg };
        return Err(format!("OAuth 2.0 token request: {msg}"));
    }
    let mut ts = TokenSet {
        access_token: tok.access_token,
        refresh_token: tok.refresh_token,
        token_type: tok.token_type,
        scope: tok.scope,
        id_token: tok.id_token,
        expires_at: 0,
    };
    if tok.expires_in > 0 {
        ts.expires_at = now.saturating_add(tok.expires_in);
    }
    Ok(ts)
}

/// The code_challenge for a code verifier ("S256", "plain"; "off" or any
/// other method means no challenge, and returns "").
pub fn pkce_challenge(method: &str, verifier: &str) -> String {
    match method.to_lowercase().as_str() {
        "" | "s256" => URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
        "plain" => verifier.to_string(),
        _ => String::new(),
    }
}

/// Where the browser goes to sign in for the authorization-code grant.
/// code_verifier is kept by the caller and given back to exchange_code.
pub fn authorize_url(
    a: &OAuth2,
    vars: &Vars,
    redirect_uri: &str,
    state: &str,
    code_verifier: &str,
) -> Result<String, String> {
    // Go's url.Parse decides what is accepted; url.String writes it back.
    let auth_url = substitute(&a.auth_url, vars);
    let parsed = super::gourl::parse_go_url(&auth_url).ok_or(
        "OAuth 2.0: set the authorization URL, for example https://auth.example.com/authorize",
    )?;
    let client_id = substitute(&a.client_id, vars);
    if client_id.is_empty() {
        return Err("OAuth 2.0: set the client ID".into());
    }
    let (mut q, _) = parse_query(parsed.raw_query.as_deref().unwrap_or(""));
    let mut set = |k: &str, v: String| {
        q.insert(k.as_bytes().to_vec(), vec![v.into_bytes()]);
    };
    set("response_type", "code".into());
    set("client_id", client_id);
    set("redirect_uri", redirect_uri.into());
    set("state", state.into());
    let scope = substitute(&a.scope, vars);
    if !scope.is_empty() {
        set("scope", scope);
    }
    let audience = substitute(&a.audience, vars);
    if !audience.is_empty() {
        set("audience", audience);
    }
    let challenge = pkce_challenge(&a.pkce, code_verifier);
    if !challenge.is_empty() {
        set("code_challenge", challenge);
        let method = if a.pkce.eq_ignore_ascii_case("plain") {
            "plain"
        } else {
            "S256"
        };
        set("code_challenge_method", method.into());
    }
    let pairs: Vec<String> = q
        .iter()
        .flat_map(|(k, vs)| {
            vs.iter()
                .map(move |v| format!("{}={}", escape_bytes(k, true), escape_bytes(v, true)))
        })
        .collect();
    let mut out = format!("{}://{}{}", parsed.scheme, parsed.authority, parsed.path);
    out.push('?');
    out.push_str(&pairs.join("&"));
    if let Some(f) = &parsed.fragment {
        out.push('#');
        out.push_str(f);
    }
    Ok(out)
}

/// Trades the code the sign-in page sent back for tokens.
pub async fn exchange_code(
    client: &reqwest::Client,
    a: &OAuth2,
    vars: &Vars,
    code: &str,
    code_verifier: &str,
    redirect_uri: &str,
    now: i64,
) -> Result<TokenSet, String> {
    exchange_code_with(
        client,
        None,
        a,
        vars,
        code,
        code_verifier,
        redirect_uri,
        now,
    )
    .await
}

/// exchange_code through the runner's guard (see oauth2_token_guarded).
pub async fn exchange_code_guarded(
    g: &Guarded,
    a: &OAuth2,
    vars: &Vars,
    code: &str,
    code_verifier: &str,
    redirect_uri: &str,
    now: i64,
) -> Result<TokenSet, String> {
    let client = g.client();
    exchange_code_with(
        client,
        Some(g),
        a,
        vars,
        code,
        code_verifier,
        redirect_uri,
        now,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn exchange_code_with(
    client: &reqwest::Client,
    guard: Option<&Guarded>,
    a: &OAuth2,
    vars: &Vars,
    code: &str,
    code_verifier: &str,
    redirect_uri: &str,
    now: i64,
) -> Result<TokenSet, String> {
    if code.is_empty() {
        return Err("OAuth 2.0: the sign-in page didn't send a code".into());
    }
    let mut f = form(&[
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri),
    ]);
    if !pkce_challenge(&a.pkce, code_verifier).is_empty() {
        f.insert("code_verifier".into(), code_verifier.into());
    }
    request_token_with(Net { client, guard }, a, vars, f, now).await
}

// ----- query strings (Go's url.ParseQuery and QueryEscape) -----

/// Go's url.QueryEscape: unreserved characters kept, a space as +.
fn query_escape(s: &str) -> String {
    escape_bytes(s.as_bytes(), true)
}

/// Percent-encodes like Go's QueryEscape; with space_plus false a space is %20 (AWS).
fn escape_bytes(b: &[u8], space_plus: bool) -> String {
    let mut out = String::new();
    for &c in b {
        if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'~') {
            out.push(c as char);
        } else if c == b' ' && space_plus {
            out.push('+');
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

fn hex_val(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

/// Go's url.QueryUnescape: + is a space, %XX a byte; None for a bad escape.
/// The result is bytes, as Go's string is: %FF stays 0xFF, not U+FFFD.
fn query_unescape(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let h = b.get(i + 1).and_then(|c| hex_val(*c))?;
                let l = b.get(i + 2).and_then(|c| hex_val(*c))?;
                out.push((h << 4) | l);
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    Some(out)
}

/// Go's url.ParseQuery: the pairs that read, and whether every pair did.
type RawQuery = BTreeMap<Vec<u8>, Vec<Vec<u8>>>;

fn parse_query(raw: &str) -> (RawQuery, bool) {
    let mut out: RawQuery = BTreeMap::new();
    let mut ok = true;
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        if pair.contains(';') {
            ok = false;
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match (query_unescape(k), query_unescape(v)) {
            (Some(k), Some(v)) => out.entry(k).or_default().push(v),
            _ => ok = false,
        }
    }
    (out, ok)
}

/// The parsed body, when all of it parses (Go ignores the answer otherwise).
fn parse_query_strict(body: &[u8]) -> Option<RawQuery> {
    let text = std::str::from_utf8(body).ok()?;
    match parse_query(text) {
        (m, true) => Some(m),
        _ => None,
    }
}

// ----- JWT -----

/// Makes an HS256, HS384 or HS512 token from the payload (a JSON object) and
/// the secret. iat is added when the payload has none; now is unix seconds.
pub fn jwt_sign(alg: &str, secret: &str, payload: &str, now: i64) -> Result<String, String> {
    // The payload can nest up to 10000 levels, as Go allows, and the marshal and
    // drop of such a tree recurse; a worker thread's stack is too small for that.
    if payload.len() <= 4096 {
        return jwt_sign_on_this_thread(alg, secret, payload, now);
    }
    let (alg, secret, payload) = (alg.to_string(), secret.to_string(), payload.to_string());
    super::json_tree::on_big_stack(move || jwt_sign_on_this_thread(&alg, &secret, &payload, now))
}

fn jwt_sign_on_this_thread(
    alg: &str,
    secret: &str,
    payload: &str,
    now: i64,
) -> Result<String, String> {
    let (name, mac): (&str, MacFn) = match alg.to_uppercase().as_str() {
        "" | "HS256" => ("HS256", hmac_sha256),
        "HS384" => ("HS384", hmac_sha384),
        "HS512" => ("HS512", hmac_sha512),
        _ => {
            return Err(format!(
                "JWT: algorithm {alg} isn't supported (HS256, HS384, HS512)"
            ));
        }
    };
    let mut claims: serde_json::Map<String, Value> = if payload.trim().is_empty() {
        serde_json::Map::new()
    } else {
        json_syntax(payload.as_bytes())
            .map_err(|e| format!("JWT payload isn't valid JSON: {e}"))?;
        match super::json_tree::parse(payload.as_bytes())
            .map_err(|e| format!("JWT payload isn't valid JSON: {e}"))?
        {
            Value::Object(m) => m,
            _ => return Err("JWT payload must be a JSON object".into()),
        }
    };
    if !claims.contains_key("iat") {
        claims.insert("iat".into(), Value::from(now));
    }
    let mut body = String::new();
    go_marshal(&Value::Object(claims), &mut body);
    let head = format!(r#"{{"alg":"{name}","typ":"JWT"}}"#);
    let unsigned = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(head),
        URL_SAFE_NO_PAD.encode(body)
    );
    let sig = mac(secret.as_bytes(), unsigned.as_bytes());
    Ok(format!("{unsigned}.{}", URL_SAFE_NO_PAD.encode(sig)))
}

/// Checks that the text is valid JSON the way Go's json.Unmarshal does before
/// it reads any value, and returns Go's error text for the first fault. The
/// JWT payload error carries this text, so it must match Go's.
fn json_syntax(data: &[u8]) -> Result<(), String> {
    let mut sc = JsonScanner {
        step: Step::BeginValue,
        stack: Vec::new(),
        end_top: false,
    };
    for &c in data {
        sc.feed(c)?;
    }
    sc.eof()
}

/// The open containers: an object awaiting a key, an object awaiting a value, an array.
#[derive(Clone, Copy, PartialEq)]
enum Frame {
    Key,
    ObjectValue,
    Array,
}

/// The scanner's states, named as in encoding/json's scanner.go.
#[derive(Clone, Copy)]
enum Step {
    BeginValueOrEmpty,
    BeginValue,
    BeginStringOrEmpty,
    BeginString,
    EndValue,
    EndTop,
    InString,
    InStringEsc,
    /// Hex digits still to come in a \u escape.
    InEscU(u8),
    Neg,
    Zero,
    One,
    Dot,
    Dot0,
    E,
    ESign,
    E0,
    /// A true, false or null literal, and the index of the next byte to match.
    Lit(&'static str, usize),
}

struct JsonScanner {
    step: Step,
    stack: Vec<Frame>,
    end_top: bool,
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n')
}

fn bad(c: u8, context: &str) -> String {
    format!("invalid character {} {context}", quote_char(c))
}

impl JsonScanner {
    fn feed(&mut self, c: u8) -> Result<(), String> {
        match self.step {
            Step::BeginValueOrEmpty => {
                if is_space(c) {
                    Ok(())
                } else if c == b']' {
                    self.end_value(c)
                } else {
                    self.begin_value(c)
                }
            }
            Step::BeginValue => {
                if is_space(c) {
                    Ok(())
                } else {
                    self.begin_value(c)
                }
            }
            Step::BeginStringOrEmpty => {
                if is_space(c) {
                    Ok(())
                } else if c == b'}' {
                    if let Some(top) = self.stack.last_mut() {
                        *top = Frame::ObjectValue;
                    }
                    self.end_value(c)
                } else {
                    self.begin_string(c)
                }
            }
            Step::BeginString => self.begin_string(c),
            Step::EndValue => self.end_value(c),
            Step::EndTop => {
                if is_space(c) {
                    Ok(())
                } else {
                    Err(bad(c, "after top-level value"))
                }
            }
            Step::InString => match c {
                b'"' => {
                    self.step = Step::EndValue;
                    Ok(())
                }
                0..=0x1f => Err(bad(c, "in string literal")),
                b'\\' => {
                    self.step = Step::InStringEsc;
                    Ok(())
                }
                _ => Ok(()),
            },
            Step::InStringEsc => match c {
                b'b' | b'f' | b'n' | b'r' | b't' | b'\\' | b'/' | b'"' => {
                    self.step = Step::InString;
                    Ok(())
                }
                b'u' => {
                    self.step = Step::InEscU(4);
                    Ok(())
                }
                _ => Err(bad(c, "in string escape code")),
            },
            Step::InEscU(n) => {
                if c.is_ascii_hexdigit() {
                    self.step = if n == 1 {
                        Step::InString
                    } else {
                        Step::InEscU(n - 1)
                    };
                    Ok(())
                } else {
                    Err(bad(
                        c,
                        concat!("in ", "\\", "u hexadecimal character escape"),
                    ))
                }
            }
            Step::Neg => match c {
                b'0' => {
                    self.step = Step::Zero;
                    Ok(())
                }
                b'1'..=b'9' => {
                    self.step = Step::One;
                    Ok(())
                }
                _ => Err(bad(c, "in numeric literal")),
            },
            Step::One => {
                if c.is_ascii_digit() {
                    Ok(())
                } else {
                    self.step = Step::Zero;
                    self.feed(c)
                }
            }
            Step::Zero => match c {
                b'.' => {
                    self.step = Step::Dot;
                    Ok(())
                }
                b'e' | b'E' => {
                    self.step = Step::E;
                    Ok(())
                }
                _ => self.end_value(c),
            },
            Step::Dot => {
                if c.is_ascii_digit() {
                    self.step = Step::Dot0;
                    Ok(())
                } else {
                    Err(bad(c, "after decimal point in numeric literal"))
                }
            }
            Step::Dot0 => {
                if c.is_ascii_digit() {
                    Ok(())
                } else if matches!(c, b'e' | b'E') {
                    self.step = Step::E;
                    Ok(())
                } else {
                    self.end_value(c)
                }
            }
            Step::E => {
                if !matches!(c, b'+' | b'-') {
                    self.step = Step::ESign;
                    return self.feed(c);
                }
                self.step = Step::ESign;
                Ok(())
            }
            Step::ESign => {
                if c.is_ascii_digit() {
                    self.step = Step::E0;
                    Ok(())
                } else {
                    Err(bad(c, "in exponent of numeric literal"))
                }
            }
            Step::E0 => {
                if c.is_ascii_digit() {
                    Ok(())
                } else {
                    self.end_value(c)
                }
            }
            Step::Lit(word, pos) => {
                let want = word.as_bytes()[pos];
                if c != want {
                    return Err(bad(
                        c,
                        &format!("in literal {word} (expecting '{}')", want as char),
                    ));
                }
                self.step = if pos + 1 == word.len() {
                    Step::EndValue
                } else {
                    Step::Lit(word, pos + 1)
                };
                Ok(())
            }
        }
    }

    /// Go's scanner stops at 10000 open containers ("exceeded max depth").
    fn push(&mut self, f: Frame) -> Result<(), String> {
        if self.stack.len() >= 10_000 {
            return Err("exceeded max depth".into());
        }
        self.stack.push(f);
        Ok(())
    }

    fn begin_value(&mut self, c: u8) -> Result<(), String> {
        self.step = match c {
            b'{' => {
                self.push(Frame::Key)?;
                Step::BeginStringOrEmpty
            }
            b'[' => {
                self.push(Frame::Array)?;
                Step::BeginValueOrEmpty
            }
            b'"' => Step::InString,
            b'-' => Step::Neg,
            b'0' => Step::Zero,
            b'1'..=b'9' => Step::One,
            b't' => Step::Lit("true", 1),
            b'f' => Step::Lit("false", 1),
            b'n' => Step::Lit("null", 1),
            _ => return Err(bad(c, "looking for beginning of value")),
        };
        Ok(())
    }

    fn begin_string(&mut self, c: u8) -> Result<(), String> {
        if is_space(c) {
            Ok(())
        } else if c == b'"' {
            self.step = Step::InString;
            Ok(())
        } else {
            Err(bad(c, "looking for beginning of object key string"))
        }
    }

    fn end_value(&mut self, c: u8) -> Result<(), String> {
        let Some(top) = self.stack.last().copied() else {
            self.step = Step::EndTop;
            self.end_top = true;
            return self.feed(c);
        };
        if is_space(c) {
            self.step = Step::EndValue;
            return Ok(());
        }
        match (top, c) {
            (Frame::Key, b':') => {
                *self.stack.last_mut().expect("open object") = Frame::ObjectValue;
                self.step = Step::BeginValue;
                Ok(())
            }
            (Frame::Key, _) => Err(bad(c, "after object key")),
            (Frame::ObjectValue, b',') => {
                *self.stack.last_mut().expect("open object") = Frame::Key;
                self.step = Step::BeginString;
                Ok(())
            }
            (Frame::ObjectValue, b'}') | (Frame::Array, b']') => {
                self.stack.pop();
                self.step = Step::EndValue;
                Ok(())
            }
            (Frame::ObjectValue, _) => Err(bad(c, "after object key:value pair")),
            (Frame::Array, b',') => {
                self.step = Step::BeginValue;
                Ok(())
            }
            (Frame::Array, _) => Err(bad(c, "after array element")),
        }
    }

    fn eof(&mut self) -> Result<(), String> {
        if self.end_top {
            return Ok(());
        }
        self.feed(b' ')?;
        if self.end_top {
            return Ok(());
        }
        Err("unexpected end of JSON input".into())
    }
}

/// A byte as Go's quoteChar writes it in an error.
fn quote_char(c: u8) -> String {
    let body = match c {
        b'\'' => return "'\\''".to_string(),
        b'"' => return "'\"'".to_string(),
        7 => "\\a".to_string(),
        8 => "\\b".to_string(),
        12 => "\\f".to_string(),
        10 => "\\n".to_string(),
        13 => "\\r".to_string(),
        9 => "\\t".to_string(),
        11 => "\\v".to_string(),
        0x20..=0x7e => (c as char).to_string(),
        0..=0x1f | 0x7f => format!("\\x{c:02x}"),
        0x80..=0x9f => format!("{}u{:04x}", '\\', c as u32),
        _ => (c as char).to_string(),
    };
    format!("'{body}'")
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

fn hmac_sha384(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m = Hmac::<Sha384>::new_from_slice(key).expect("HMAC takes a key of any length");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

fn hmac_sha512(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m = Hmac::<Sha512>::new_from_slice(key).expect("HMAC takes a key of any length");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

/// Writes v as Go's json.Marshal writes a map[string]any that json.Unmarshal
/// filled: keys sorted, every number a float64, and <, >, & and the line
/// separators escaped.
fn go_marshal(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&go_float(n.as_f64().unwrap_or(0.0))),
        Value::String(s) => go_string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (i, x) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                go_marshal(x, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                go_string(k, out);
                out.push(':');
                go_marshal(map.get(k.as_str()).unwrap_or(&Value::Null), out);
            }
            out.push('}');
        }
    }
}

/// A float64 as Go writes it: plain decimal, or exponent form outside 1e-6 to 1e21.
fn go_float(f: f64) -> String {
    let abs = f.abs();
    if abs != 0.0 && !(1e-6..1e21).contains(&abs) {
        let s = format!("{f:e}");
        let (mant, exp) = s.split_once('e').unwrap_or((s.as_str(), "0"));
        let exp: i32 = exp.parse().unwrap_or(0);
        format!("{mant}e{}{}", if exp < 0 { "-" } else { "+" }, exp.abs())
    } else {
        format!("{f}")
    }
}

fn go_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        let code = c as u32;
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '<' | '>' | '&' => out.push_str(&format!("{}u{code:04x}", '\\')),
            _ if code < 0x20 || code == 0x2028 || code == 0x2029 => {
                out.push_str(&format!("{}u{code:04x}", '\\'))
            }
            _ => out.push(c),
        }
    }
    out.push('"');
}

// ----- AWS Signature Version 4 -----

/// The keys and scope a request is signed with.
#[derive(Debug, Clone, Copy)]
pub struct AwsCredentials<'a> {
    pub access_key: &'a str,
    pub secret_key: &'a str,
    /// Empty when there is no session token.
    pub session_token: &'a str,
    pub region: &'a str,
    pub service: &'a str,
}

/// The request as it will be sent. path is the escaped path ("" means "/"),
/// raw_query the query exactly as it goes on the request line, headers the
/// headers already set (name, value) and body the exact payload.
#[derive(Debug, Clone, Copy)]
pub struct AwsRequest<'a> {
    pub method: &'a str,
    pub host: &'a str,
    pub path: &'a str,
    pub raw_query: &'a str,
    pub headers: &'a [(String, String)],
    pub body: &'a [u8],
}

/// Signs the request as of now. It returns the headers to set (X-Amz-Date,
/// X-Amz-Content-Sha256, X-Amz-Security-Token when there is a session token,
/// and Authorization), with the names as Go sets them.
pub fn aws_sign(
    req: &AwsRequest,
    creds: &AwsCredentials,
    now: DateTime<Utc>,
) -> Vec<(String, String)> {
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let day = amz_date[..8].to_string();
    let payload_hash = hex::encode(Sha256::digest(req.body));

    // The headers the signature covers: the request's own, with the x-amz-*
    // headers set here replacing any the request already had.
    let mut own: Vec<(String, String)> = req.headers.to_vec();
    set_header(&mut own, "X-Amz-Date", amz_date.clone());
    set_header(&mut own, "X-Amz-Content-Sha256", payload_hash.clone());
    if !creds.session_token.is_empty() {
        set_header(
            &mut own,
            "X-Amz-Security-Token",
            creds.session_token.to_string(),
        );
    }

    // Canonical headers: host plus every x-amz-* and content-type header, by lower-case name.
    let mut canon: BTreeMap<String, Vec<String>> = BTreeMap::new();
    canon.insert("host".into(), vec![req.host.to_string()]);
    for (k, v) in &own {
        let lk = k.to_lowercase();
        if lk.starts_with("x-amz-") || lk == "content-type" {
            canon.entry(lk).or_default().push(v.clone());
        }
    }
    let mut headers_block = String::new();
    let mut names: Vec<&str> = Vec::new();
    for (name, vals) in &canon {
        headers_block.push_str(&format!("{name}:{}\n", vals.join(",").trim()));
        names.push(name.as_str());
    }
    let signed = names.join(";");

    let path = if req.path.is_empty() { "/" } else { req.path };
    let query = aws_canonical_query(req.raw_query);
    let canonical = [
        req.method,
        path,
        query.as_str(),
        headers_block.as_str(),
        signed.as_str(),
        payload_hash.as_str(),
    ]
    .join("\n");
    let scope = format!("{day}/{}/{}/aws4_request", creds.region, creds.service);
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        hex::encode(Sha256::digest(canonical.as_bytes()))
    );
    let secret = format!("AWS4{}", creds.secret_key);
    let key = hmac_sha256(secret.as_bytes(), day.as_bytes());
    let key = hmac_sha256(&key, creds.region.as_bytes());
    let key = hmac_sha256(&key, creds.service.as_bytes());
    let key = hmac_sha256(&key, b"aws4_request");
    let sig = hex::encode(hmac_sha256(&key, to_sign.as_bytes()));

    let mut out = vec![
        ("X-Amz-Date".to_string(), amz_date),
        ("X-Amz-Content-Sha256".to_string(), payload_hash),
    ];
    if !creds.session_token.is_empty() {
        out.push((
            "X-Amz-Security-Token".to_string(),
            creds.session_token.to_string(),
        ));
    }
    out.push((
        "Authorization".to_string(),
        format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={sig}",
            creds.access_key
        ),
    ));
    out
}

/// Sets name to value, replacing any header with the same name (case-insensitive).
fn set_header(headers: &mut Vec<(String, String)>, name: &str, value: String) {
    headers.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
    headers.push((name.to_string(), value));
}

/// The SigV4 canonical query for the query that is sent: each name and value
/// read the way a server reads it, then encoded the AWS way, sorted by name
/// then value. The rules are Go's awsCanonicalQuery (see auth.go): a bad % is
/// a plain percent sign, a semicolon is part of its pair, + is a space, and
/// an empty pair is skipped.
pub fn aws_canonical_query(raw: &str) -> String {
    let mut pairs: Vec<(String, String)> = raw
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (
                escape_bytes(&query_decode(k), false),
                escape_bytes(&query_decode(v), false),
            )
        })
        .collect();
    pairs.sort();
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// Reads one name or value of a sent query: %XX is a byte, + a space, and a %
/// that doesn't start a valid escape is itself.
fn query_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => match (hex_val(b[i + 1]), hex_val(b[i + 2])) {
                (Some(h), Some(l)) => {
                    out.push((h << 4) | l);
                    i += 2;
                }
                _ => out.push(b'%'),
            },
            c => out.push(c),
        }
        i += 1;
    }
    out
}

// ----- HTTP Digest -----

/// Answers a WWW-Authenticate: Digest challenge (RFC 7616, MD5 and SHA-256,
/// qop=auth) with a fresh client nonce.
pub fn digest_authorization(
    challenge: &str,
    method: &str,
    uri: &str,
    username: &str,
    password: &str,
) -> Result<String, String> {
    let nonce: [u8; 8] = rand::random();
    digest_with_cnonce(
        challenge,
        method,
        uri,
        username,
        password,
        &hex::encode(nonce),
    )
}

/// digest_authorization with the client nonce given, so the answer is fixed.
pub fn digest_with_cnonce(
    challenge: &str,
    method: &str,
    uri: &str,
    username: &str,
    password: &str,
    cnonce: &str,
) -> Result<String, String> {
    let rest = challenge
        .trim()
        .strip_prefix("Digest ")
        .ok_or("the server didn't offer Digest authentication")?;
    let mut params: HashMap<String, String> = HashMap::new();
    for part in split_params(rest) {
        let (k, v) = match part.split_once('=') {
            Some((k, v)) => (k, v),
            None => (part.as_str(), ""),
        };
        params.insert(
            k.trim().to_lowercase(),
            v.trim().trim_matches('"').to_string(),
        );
    }
    let p = |name: &str| params.get(name).cloned().unwrap_or_default();
    let algorithm = p("algorithm");
    let hash: fn(&[u8]) -> Vec<u8> = match algorithm.to_uppercase().as_str() {
        "" | "MD5" => |b| Md5::digest(b).to_vec(),
        "SHA-256" => |b| Sha256::digest(b).to_vec(),
        _ => return Err(format!("Digest algorithm {algorithm} isn't supported")),
    };
    let sum = |s: &str| hex::encode(hash(s.as_bytes()));
    let (realm, nonce) = (p("realm"), p("nonce"));
    let ha1 = sum(&format!("{username}:{realm}:{password}"));
    let ha2 = sum(&format!("{method}:{uri}"));
    let nc = "00000001";
    let qop = p("qop").contains("auth");
    let response = if qop {
        sum(&format!("{ha1}:{nonce}:{nc}:{cnonce}:auth:{ha2}"))
    } else {
        sum(&format!("{ha1}:{nonce}:{ha2}"))
    };
    // Go's quoteParam: quoted-string with \ and " escaped (RFC 7616), as #874 made Go do.
    let q = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let mut out = format!(
        "Digest username={}, realm={}, nonce={}, uri={}, response=\"{response}\"",
        q(username),
        q(&realm),
        q(&nonce),
        q(uri)
    );
    if !algorithm.is_empty() {
        out += &format!(", algorithm={algorithm}");
    }
    let opaque = p("opaque");
    if !opaque.is_empty() {
        out += &format!(", opaque={}", q(&opaque));
    }
    if qop {
        out += &format!(r#", qop=auth, nc={nc}, cnonce="{cnonce}""#);
    }
    Ok(out)
}

/// Splits a=b, c="d, e" on commas outside quotes.
fn split_params(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            ',' if !quoted => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;

#[cfg(test)]
mod float_tests {
    /// Go reads a payload number to the nearest float64 and signs its shortest
    /// form; serde_json needs float_roundtrip to read the same value.
    #[test]
    fn long_decimals_read_to_the_nearest_float_as_go_does() {
        let v: serde_json::Value = serde_json::from_str(r#"{"x":10.10684250284138794}"#).unwrap();
        assert_eq!(v["x"].as_f64(), Some(10.106842502841388));
    }
}

#[cfg(test)]
mod key_order_tests {
    use super::read_token_fields;

    #[test]
    fn the_last_key_of_any_case_wins_as_in_go() {
        let (tok, _) = read_token_fields(br#"{"access_token":"a","ACCESS_TOKEN":"b"}"#);
        assert_eq!(tok.access_token, "b");
    }
}
