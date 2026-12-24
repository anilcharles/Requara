//! Token requests over the native client (auth.rs has what they say).

use std::time::Duration;

use super::auth::{
    Form, OAuth2, TokenAnswer, TokenNet, TokenSet, Vars, exchange_code_with, oauth2_token_with,
    request_token_with,
};
use super::guard::friendly_err;
use super::transport::Guarded;

const LIMIT: Duration = Duration::from_secs(20);

/// The client a token request goes out on, and the guard that checks its URL first.
struct Net<'a> {
    client: &'a reqwest::Client,
    guard: Option<&'a Guarded>,
}

impl TokenNet for Net<'_> {
    async fn post(
        &self,
        url: &str,
        headers: &[(&str, String)],
        body: String,
    ) -> Result<TokenAnswer, String> {
        // reqwest never asks the guard's resolver for an address written as the host; Go's
        // dialer refuses it before the request goes out.
        if let Some(g) = self.guard
            && let Ok(u) = reqwest::Url::parse(url)
        {
            g.check(&u).await.map_err(|b| b.to_string())?;
        }
        let mut req = self.client.post(url).timeout(LIMIT).body(body);
        for (k, v) in headers {
            req = req.header(*k, v);
        }
        let mut resp = req
            .send()
            .await
            .map_err(|e| friendly_err(&e, LIMIT, "POST", url))?;
        let status = resp.status();
        let reason = resp
            .extensions()
            .get::<hyper::ext::ReasonPhrase>()
            .map(|r| String::from_utf8_lossy(r.as_bytes()).into_owned())
            .unwrap_or_else(|| status.canonical_reason().unwrap_or("").to_string());
        // Read in chunks and stop at the 1 MB Go reads; a body that fails partway
        // keeps the bytes that arrived, as Go parses what it got.
        let mut body: Vec<u8> = Vec::new();
        while body.len() < (1 << 20) {
            match resp.chunk().await {
                Ok(Some(chunk)) => body.extend_from_slice(&chunk),
                Ok(None) | Err(_) => break,
            }
        }
        body.truncate(1 << 20);
        Ok(TokenAnswer {
            status: status.as_u16(),
            status_line: format!("{} {reason}", status.as_u16()),
            body,
        })
    }
}

/// Returns the access token to send, fetching or refreshing it when the grant
/// needs it. now is unix seconds.
pub async fn oauth2_token(
    client: &reqwest::Client,
    a: &OAuth2,
    vars: &Vars,
    now: i64,
) -> Result<String, String> {
    oauth2_token_with(
        &Net {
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
    oauth2_token_with(&net, a, vars, now).await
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
        &Net {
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
        &Net {
            client,
            guard: None,
        },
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
        &Net {
            client,
            guard: Some(g),
        },
        a,
        vars,
        code,
        code_verifier,
        redirect_uri,
        now,
    )
    .await
}
