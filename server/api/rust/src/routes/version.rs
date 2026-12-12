//! GET /api/version (internal/api/version.go and account.go's version): what
//! this server supports. It needs no sign-in.

use std::sync::Arc;

use axum::{
    Router,
    extract::State,
    http::StatusCode,
    response::Response,
    routing::{MethodFilter, on},
};
use serde_json::json;

use super::AppState;
use crate::http::errors::write_json;

/// The server release; Go sets it at build time (-X ...Version=).
pub const VERSION: &str = match option_env!("REQUARA_VERSION") {
    Some(v) => v,
    None => "dev",
};

/// Goes up when the HTTP API changes in a way older desktop apps can't handle.
pub const API_VERSION: u32 = 1;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new().route(
        "/api/version",
        crate::app::get_only(on(MethodFilter::GET, version)),
    )
}

async fn version(State(s): State<Arc<AppState>>) -> Response {
    write_json(StatusCode::OK, &body(&s.org_name))
}

/// Go's map is written with sorted keys.
fn body(org: &str) -> serde_json::Value {
    json!({
        "api": API_VERSION,
        "features": ["desktop-login", "auth-providers", "email-login", "saml", "admin", "audit-log", "scim", "banner"],
        "name": "requara",
        "org": org,
        "version": VERSION,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_is_go_json() {
        let s = serde_json::to_string(&body("Acme")).unwrap();
        assert_eq!(
            s,
            r#"{"api":1,"features":["desktop-login","auth-providers","email-login","saml","admin","audit-log","scim","banner"],"name":"requara","org":"Acme","version":"dev"}"#
        );
    }
}
