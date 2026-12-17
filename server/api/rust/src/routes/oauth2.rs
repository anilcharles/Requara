//! OAuth 2.0 authorization code (with PKCE) for a request's Auth tab (internal/api/oauth2.go).
//!
//! The browser makes the state and the PKCE code verifier and keeps them; it opens the
//! authorize URL from here in a popup, the identity provider sends the person to the web app's
//! /oauth2/callback page, which hands the code back to the opener, and the opener trades it for
//! tokens here. The server fills in {{variables}} (including secrets, such as the client
//! secret) and talks to the token endpoint, so secrets never reach the browser.
//!
//! Neither route writes an audit row of its own: they change no stored data. A failed MCP
//! call gets one from the MCP layer (http/mcp.rs).

use std::collections::HashMap;
use std::sync::Arc;

use axum::{
    Router,
    http::StatusCode,
    response::Response,
    routing::{MethodFilter, on},
};
use serde::Deserialize;
use serde_json::json;

use super::AppState;
use super::call::{Call, only};
use super::collections::load_settings;
use super::variables::resolve_vars;
use crate::call_handler;
use crate::http::errors::{http_error, server_error, write_json};
use crate::runner::auth::{OAuth2, authorize_url};
use crate::runner::gourl::parse_go_url;
use crate::runner::spec::{Auth, KV};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/oauth2/authorize",
            only(on(MethodFilter::POST, call_handler!(authorize)), &["POST"]),
        )
        .route(
            "/api/oauth2/token",
            only(on(MethodFilter::POST, call_handler!(token)), &["POST"]),
        )
}

/// Go's oauth2In.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct OAuth2In {
    auth: Auth,
    environment_id: String,
    /// Or an API id: whose variables apply.
    collection_id: String,
    redirect_uri: String,
    state: String,
    code_verifier: String,
    code: String,
}

/// Go's oauth2Vars: the redirect URI checked, then the variables of the collection (or API)
/// and the environment, secrets decrypted.
async fn oauth2_vars(c: &Call, input: &OAuth2In) -> Result<HashMap<String, String>, Response> {
    let redirect_ok = parse_go_url(&input.redirect_uri)
        .is_some_and(|u| u.scheme == "http" || u.scheme == "https");
    if !redirect_ok {
        return Err(http_error(
            StatusCode::BAD_REQUEST,
            "redirectUri must be an http or https URL",
        ));
    }
    let mut collection_vars: Vec<KV> = Vec::new();
    if !input.collection_id.is_empty()
        && let Ok(Some(settings)) = load_settings(&c.s.pool, c.ws(), &input.collection_id).await
    {
        collection_vars = settings
            .variables
            .into_iter()
            .map(|v| KV {
                key: v.key,
                value: v.value,
                description: v.description,
                enabled: v.enabled,
            })
            .collect();
    }
    match resolve_vars(&c.s, &c.p, &input.environment_id, &collection_vars).await {
        Ok(r) => Ok(r.vars),
        Err(e) => Err(server_error(&format!("{e:#}"))),
    }
}

/// Go's oauth2Authorize: answers {url}, where the popup signs in.
async fn authorize(mut c: Call) -> Response {
    let input: OAuth2In = match c.json().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if input.state.len() < 16 || input.code_verifier.len() < 43 || input.code_verifier.len() > 128 {
        return http_error(
            StatusCode::BAD_REQUEST,
            "state must be at least 16 characters and codeVerifier 43 to 128",
        );
    }
    let vars = match oauth2_vars(&c, &input).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match authorize_url(
        &OAuth2::from_auth(&input.auth),
        &vars,
        &input.redirect_uri,
        &input.state,
        &input.code_verifier,
    ) {
        Ok(url) => write_json(StatusCode::OK, &json!({ "url": url })),
        Err(e) => http_error(StatusCode::BAD_REQUEST, &e),
    }
}

/// Go's oauth2Token: trades the code from the callback for tokens.
async fn token(mut c: Call) -> Response {
    let input: OAuth2In = match c.json().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let vars = match oauth2_vars(&c, &input).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let exchanged =
        c.s.services
            .runner
            .exchange_code(
                &input.auth,
                &vars,
                &input.code,
                &input.code_verifier,
                &input.redirect_uri,
            )
            .await;
    match exchanged {
        Ok(ts) => write_json(StatusCode::OK, &ts),
        Err(e) => http_error(StatusCode::BAD_GATEWAY, &e),
    }
}
