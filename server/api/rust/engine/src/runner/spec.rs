//! The request as the runner receives it: Go's KV, Auth, File, Cookie, Settings
//! and Spec (internal/runner/runner.go), read from the same JSON. Field names
//! are Go's json tags. Settings' defaults follow Go: a setting left out is on.

use serde::{Deserialize, Serialize};

use super::body::FormField;
use crate::sandbox::types::{Info, Scopes};

/// One header, query parameter or form row (Go's KV).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KV {
    pub key: String,
    pub value: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub enabled: bool,
}

/// Go's Auth. The kind is "inherit", "none", "bearer", "basic", "apikey",
/// "oauth2", "jwt", "awsv4" or "digest".
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Auth {
    #[serde(rename = "type")]
    pub kind: String,
    pub token: String,
    pub username: String,
    pub password: String,
    pub key: String,
    pub value: String,
    #[serde(rename = "in")]
    pub location: String,
    pub grant_type: String,
    pub auth_url: String,
    pub token_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub scope: String,
    pub client_auth: String,
    #[serde(rename = "pkce")]
    pub pkce: String,
    pub audience: String,
    pub refresh_token: String,
    pub expires_at: i64,
    pub access_key: String,
    pub secret_key: String,
    pub session_token: String,
    pub region: String,
    pub service: String,
    pub algorithm: String,
    pub secret: String,
    pub payload: String,
    pub header_prefix: String,
}

/// Go's File: a binary request body, its data base64 encoded.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct File {
    pub name: String,
    pub content_type: String,
    pub data: String,
}

/// Go's Cookie as stored: sent back when it matches the URL.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SpecCookie {
    pub domain: String,
    pub path: String,
    pub name: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub secure: bool,
    #[serde(rename = "httpOnly", skip_serializing_if = "std::ops::Not::not")]
    pub http_only: bool,
}

/// Go's Settings. A nil (absent) flag means its default: follow redirects,
/// verify SSL and encode the URL.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub follow_redirects: Option<bool>,
    #[serde(rename = "verifySSL")]
    pub verify_ssl: Option<bool>,
    #[serde(rename = "encodeURL")]
    pub encode_url: Option<bool>,
    pub timeout_ms: i64,
    pub proxy: String,
    pub client_cert: String,
    pub client_key: String,
    #[serde(rename = "caCert")]
    pub ca_cert: String,
}

impl Settings {
    /// Go's follow(): true unless followRedirects is false.
    pub fn follow(&self) -> bool {
        self.follow_redirects.unwrap_or(true)
    }

    /// Go's verify(): true unless verifySSL is false.
    pub fn verify(&self) -> bool {
        self.verify_ssl.unwrap_or(true)
    }

    /// Go's encode(): true unless encodeURL is false.
    pub fn encode(&self) -> bool {
        self.encode_url.unwrap_or(true)
    }
}

/// Go's Spec: one request to send, with its scripts and settings.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Spec {
    pub method: String,
    pub url: String,
    pub params: Vec<KV>,
    pub headers: Vec<KV>,
    pub body_mode: String,
    pub body: String,
    pub form_data: Vec<FormField>,
    pub body_file: Option<File>,
    pub cookies: Vec<SpecCookie>,
    pub auth: Auth,
    pub pre_script: String,
    pub post_script: String,
    pub settings: Settings,
    pub scopes: Option<Scopes>,
    pub info: Info,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_reads_go_field_names() {
        let json = r#"{"method":"post","url":"https://x.test/a","bodyMode":"json",
            "body":"{}","headers":[{"key":"A","value":"1","enabled":true}],
            "auth":{"type":"apikey","in":"header","pkce":"S256","expiresAt":5},
            "settings":{"verifySSL":false,"encodeURL":false,"caCert":"PEM","timeoutMs":9},
            "cookies":[{"domain":"x.test","path":"/","name":"s","value":"v","httpOnly":true}],
            "bodyFile":{"name":"f","contentType":"text/plain","data":"aGk="},
            "info":{"requestName":"n","requestId":"id","iteration":2}}"#;
        let s: Spec = serde_json::from_str(json).expect("spec parses");
        assert_eq!(s.method, "post");
        assert_eq!(s.body_mode, "json");
        assert_eq!(s.headers[0].key, "A");
        assert!(s.headers[0].enabled);
        assert_eq!(s.auth.kind, "apikey");
        assert_eq!(s.auth.location, "header");
        assert_eq!(s.auth.pkce, "S256");
        assert_eq!(s.auth.expires_at, 5);
        assert!(!s.settings.verify());
        assert!(!s.settings.encode());
        assert!(s.settings.follow());
        assert_eq!(s.settings.ca_cert, "PEM");
        assert_eq!(s.settings.timeout_ms, 9);
        assert!(s.cookies[0].http_only);
        assert_eq!(s.body_file.as_ref().unwrap().content_type, "text/plain");
        assert_eq!(s.info.request_id, "id");
        assert_eq!(s.info.iteration, 2);
    }

    #[test]
    fn absent_settings_take_go_defaults() {
        let s: Spec = serde_json::from_str("{}").expect("empty spec parses");
        assert!(s.settings.follow());
        assert!(s.settings.verify());
        assert!(s.settings.encode());
        assert!(s.params.is_empty());
        assert!(s.scopes.is_none());
    }
}
