//! Sign-in with the identity providers (internal/auth). Ported in pieces: the
//! claims, GitHub (OAuth 2 with PKCE) and OpenID Connect. SAML is not here yet.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};

pub mod claims;
pub mod github;
pub mod manager;
pub mod oidc;
pub mod query;
pub mod saml;

use serde::Deserialize;

/// The token endpoint's answer (the fields the sign-in reads).
#[derive(Debug, Deserialize)]
pub struct TokenResponse {
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub id_token: Option<String>,
}

/// The OAuth 2 code exchange as golang.org/x/oauth2 makes it: a form POST with the
/// client credentials as HTTP Basic (escaped, as the library escapes them), and
/// the errors of its RetrieveError and missing access_token.
pub async fn fetch_token(
    http: &reqwest::Client,
    token_url: &str,
    client_id: &str,
    client_secret: &str,
    form: &[(&str, String)],
) -> Result<TokenResponse, String> {
    use reqwest::header;
    let res = http
        .post(token_url)
        .basic_auth(
            query::query_escape(client_id),
            Some(query::query_escape(client_secret)),
        )
        .header(header::ACCEPT, "application/json")
        .form(form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = res.status();
    let body = res.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!(
            "oauth2: cannot fetch token: {} {}\nResponse: {body}",
            status.as_u16(),
            status.canonical_reason().unwrap_or("")
        ));
    }
    let tok: TokenResponse =
        serde_json::from_str(&body).map_err(|e| format!("oauth2: cannot parse response: {e}"))?;
    if tok.access_token.is_empty() {
        return Err("oauth2: server response missing access_token".into());
    }
    Ok(tok)
}

/// The sign-in state a provider call needs (the parts of auth.go's loginState
/// that the providers read).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoginState {
    pub state: String,
    pub nonce: String,
    pub verifier: String,
}

/// The PKCE S256 challenge for a verifier: base64url(sha256(verifier)), no padding.
pub fn s256_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}
