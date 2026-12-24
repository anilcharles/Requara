//! The types a collection and its requests are stored as (internal/runner and
//! internal/core in Go). Field names, order and omitted fields follow the Go JSON
//! tags, so the API and the files carry the same bytes.

use serde::{Deserialize, Serialize};

/// A list that Go writes as null when it is nil; read as an empty list.
fn null_as_empty<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<Vec<T>>::deserialize(d).map(Option::unwrap_or_default)
}

fn is_zero_i64(n: &i64) -> bool {
    *n == 0
}

/// A name/value row (headers, params, variables).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Kv {
    pub key: String,
    pub value: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub enabled: bool,
}

/// Authentication for a request or a collection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Auth {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub token: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub password: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(rename = "in", skip_serializing_if = "String::is_empty")]
    pub location: String,
    #[serde(rename = "grantType", skip_serializing_if = "String::is_empty")]
    pub grant_type: String,
    #[serde(rename = "authUrl", skip_serializing_if = "String::is_empty")]
    pub auth_url: String,
    #[serde(rename = "tokenUrl", skip_serializing_if = "String::is_empty")]
    pub token_url: String,
    #[serde(rename = "clientId", skip_serializing_if = "String::is_empty")]
    pub client_id: String,
    #[serde(rename = "clientSecret", skip_serializing_if = "String::is_empty")]
    pub client_secret: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub scope: String,
    #[serde(rename = "clientAuth", skip_serializing_if = "String::is_empty")]
    pub client_auth: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pkce: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub audience: String,
    #[serde(rename = "refreshToken", skip_serializing_if = "String::is_empty")]
    pub refresh_token: String,
    #[serde(rename = "expiresAt", skip_serializing_if = "is_zero_i64")]
    pub expires_at: i64,
    #[serde(rename = "accessKey", skip_serializing_if = "String::is_empty")]
    pub access_key: String,
    #[serde(rename = "secretKey", skip_serializing_if = "String::is_empty")]
    pub secret_key: String,
    #[serde(rename = "sessionToken", skip_serializing_if = "String::is_empty")]
    pub session_token: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub region: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub service: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub algorithm: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub secret: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub payload: String,
    #[serde(rename = "headerPrefix", skip_serializing_if = "String::is_empty")]
    pub header_prefix: String,
}

/// One multipart/form-data field; files carry a file name, not the bytes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FormField {
    pub key: String,
    pub value: String,
    #[serde(rename = "type", skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(rename = "fileName", skip_serializing_if = "String::is_empty")]
    pub file_name: String,
    #[serde(rename = "contentType", skip_serializing_if = "String::is_empty")]
    pub content_type: String,
    pub enabled: bool,
}

/// A request's own settings. A flag that is absent has its default, on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestSettings {
    #[serde(rename = "followRedirects", skip_serializing_if = "Option::is_none")]
    pub follow_redirects: Option<bool>,
    #[serde(rename = "verifySSL", skip_serializing_if = "Option::is_none")]
    pub verify_ssl: Option<bool>,
    #[serde(rename = "encodeURL", skip_serializing_if = "Option::is_none")]
    pub encode_url: Option<bool>,
    #[serde(rename = "timeoutMs", skip_serializing_if = "is_zero_i64")]
    pub timeout_ms: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub proxy: String,
    #[serde(rename = "clientCert", skip_serializing_if = "String::is_empty")]
    pub client_cert: String,
    #[serde(rename = "clientKey", skip_serializing_if = "String::is_empty")]
    pub client_key: String,
    #[serde(rename = "caCert", skip_serializing_if = "String::is_empty")]
    pub ca_cert: String,
}

impl RequestSettings {
    fn is_unset(&self) -> bool {
        *self == Self::default()
    }

    /// Whether every setting does what a request without settings does.
    pub fn is_default(&self) -> bool {
        let on = |flag: Option<bool>| flag.unwrap_or(true);
        on(self.follow_redirects)
            && on(self.verify_ssl)
            && on(self.encode_url)
            && self.timeout_ms <= 0
            && [
                &self.proxy,
                &self.client_cert,
                &self.client_key,
                &self.ca_cert,
            ]
            .iter()
            .all(|s| s.trim().is_empty())
    }
}

/// A binary request body, base64.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestFile {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(rename = "contentType", skip_serializing_if = "String::is_empty")]
    pub content_type: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub data: String,
}

/// A message saved with a WebSocket request.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Message {
    pub id: String,
    pub name: String,
    pub body: String,
}

/// A saved response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Example {
    pub name: String,
    pub status: i64,
    #[serde(deserialize_with = "null_as_empty")]
    pub headers: Vec<Kv>,
    pub body: String,
}

/// One request in an imported or exported collection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Request {
    /// "websocket", or empty (or "http") for an HTTP request.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kind: String,
    pub folder: String,
    pub name: String,
    pub method: String,
    pub url: String,
    #[serde(deserialize_with = "null_as_empty")]
    pub params: Vec<Kv>,
    #[serde(deserialize_with = "null_as_empty")]
    pub headers: Vec<Kv>,
    #[serde(rename = "bodyMode")]
    pub body_mode: String,
    pub body: String,
    #[serde(rename = "formData")]
    #[serde(deserialize_with = "null_as_empty")]
    pub form_data: Vec<FormField>,
    #[serde(rename = "bodyFile", skip_serializing_if = "Option::is_none")]
    pub body_file: Option<RequestFile>,
    pub auth: Auth,
    #[serde(rename = "preScript")]
    pub pre_script: String,
    #[serde(rename = "postScript")]
    pub post_script: String,
    #[serde(deserialize_with = "null_as_empty")]
    pub examples: Vec<Example>,
    #[serde(skip_serializing_if = "RequestSettings::is_unset")]
    pub settings: RequestSettings,
    /// The saved messages of a WebSocket request.
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "null_as_empty"
    )]
    pub messages: Vec<Message>,
}

impl Request {
    pub fn is_websocket(&self) -> bool {
        self.kind == "websocket"
    }
}

/// A collection as Requara imports and exports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Collection {
    pub name: String,
    pub description: String,
    #[serde(deserialize_with = "null_as_empty")]
    pub variables: Vec<Kv>,
    pub auth: Auth,
    #[serde(rename = "preScript")]
    pub pre_script: String,
    #[serde(rename = "postScript")]
    pub post_script: String,
    #[serde(deserialize_with = "null_as_empty")]
    pub requests: Vec<Request>,
}
