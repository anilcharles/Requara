//! SAML sign-in routes (internal/api/signin.go: samlMetadata, samlACS):
//! GET /auth/saml/{id}/metadata and POST /auth/saml/{id}/acs. The SAML checks run in the Go
//! sidecar (auth::saml).

use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{MethodFilter, on},
};

use super::email::{MAX_FORM_BODY, now_unix, state_take};
use super::login::{Ctx, complete_sign_in, sign_in_failed};
use super::{AppState, remote_addr, user_agent};
use crate::app::get_only;
use crate::http::errors::http_error;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/auth/saml/{id}/metadata",
            get_only(on(MethodFilter::GET, metadata)),
        )
        .route("/auth/saml/{id}/acs", on(MethodFilter::POST, acs))
}

/// The first thing Go's url.ParseQuery refuses in a form: a semicolon in a pair, or a bad
/// percent escape in a key or value (the pair order and the messages are Go's).
fn check_form(body: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(body);
    for pair in text.split('&') {
        if pair.is_empty() {
            continue;
        }
        if pair.contains(';') {
            return Err("invalid semicolon separator in query".into());
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        for part in [key, value] {
            bad_escape(part)?;
        }
    }
    Ok(())
}

/// Go's unescape: "%" must be followed by two hex digits.
fn bad_escape(s: &str) -> Result<(), String> {
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            let ok = chars.len() >= i + 3
                && chars[i + 1].is_ascii_hexdigit()
                && chars[i + 2].is_ascii_hexdigit();
            if !ok {
                let bad: String = chars[i..chars.len().min(i + 3)].iter().collect();
                return Err(format!("invalid URL escape \"{bad}\""));
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    Ok(())
}

async fn metadata(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    match s.signin.saml_metadata(&id).await {
        Ok(xml) => (
            [(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/samlmetadata+xml"),
            )],
            xml,
        )
            .into_response(),
        Err(e) => http_error(StatusCode::NOT_FOUND, &e),
    }
}

async fn acs(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let ctx = Ctx {
        remote: remote_addr(&headers, Some(peer)),
        ua: user_agent(&headers),
        get: false,
    };
    let bytes = match axum::body::to_bytes(body, MAX_FORM_BODY + 1).await {
        Ok(b) if b.len() <= MAX_FORM_BODY => b,
        Ok(_) => return sign_in_failed(&s, &ctx, None, "The form is too large", vec![]).await,
        Err(_) => {
            return sign_in_failed(
                &s,
                &ctx,
                None,
                "The request was cut short before all of it arrived",
                vec![],
            )
            .await;
        }
    };
    let is_form = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';').next().is_some_and(|m| {
                m.trim()
                    .eq_ignore_ascii_case("application/x-www-form-urlencoded")
            })
        });
    // Go reads the posted form only when it is one, and refuses a form it cannot parse.
    if is_form && let Err(e) = check_form(&bytes) {
        return sign_in_failed(&s, &ctx, None, &format!("Invalid form: {e}"), vec![]).await;
    }
    // Go reads the posted form only when it is one.
    let relay = if is_form {
        url::form_urlencoded::parse(&bytes)
            .find(|(k, _)| k == "RelayState")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default()
    } else {
        String::new()
    };
    if let Err(msg) = s.signin.saml_precheck(&id, &relay) {
        tracing::warn!(provider = %id, err = %msg, "SAML sign-in failed");
        return sign_in_failed(&s, &ctx, None, &msg, vec![]).await;
    }
    // The state is used up here: each response is accepted once.
    let stored = state_take(&s.pool, &relay).await;
    let form = if is_form {
        String::from_utf8_lossy(&bytes).into_owned()
    } else {
        String::new()
    };
    match s.signin.finish_saml(&id, stored, &form, now_unix()).await {
        Ok(res) => complete_sign_in(&s, &ctx, res, vec![]).await,
        Err(msg) => {
            tracing::warn!(provider = %id, err = %msg, "SAML sign-in failed");
            sign_in_failed(&s, &ctx, None, &msg, vec![]).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms_are_checked_as_gos_parsequery_does() {
        assert_eq!(check_form(b"SAMLResponse=abc%2B&RelayState=x"), Ok(()));
        assert_eq!(
            check_form(b"RelayState=%zz"),
            Err("invalid URL escape \"%zz\"".into())
        );
        assert_eq!(
            check_form(b"a=1&b=%4"),
            Err("invalid URL escape \"%4\"".into())
        );
        assert_eq!(check_form(b"%=1"), Err("invalid URL escape \"%\"".into()));
        assert_eq!(
            check_form(b"a=1;b=2"),
            Err("invalid semicolon separator in query".into())
        );
    }
}
