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
    pub auth: Auth,
    #[serde(rename = "preScript")]
    pub pre_script: String,
    #[serde(rename = "postScript")]
    pub post_script: String,
    #[serde(deserialize_with = "null_as_empty")]
    pub examples: Vec<Example>,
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
