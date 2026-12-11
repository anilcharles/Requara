//! The values a run is given and returns, as the Go sandbox declares them
//! (sandbox.go). The JSON names and the omitted fields match Go's.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

/// How many pm.sendRequest calls one script may make.
pub const MAX_SUB_REQUESTS: usize = 10;

pub type Vars = BTreeMap<String, String>;

/// What a pre-request script can read and change.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Request {
    #[serde(default, deserialize_with = "nullable")]
    pub method: String,
    #[serde(default, deserialize_with = "nullable")]
    pub url: String,
    #[serde(default, deserialize_with = "nullable")]
    pub headers: Vars,
    #[serde(default, deserialize_with = "nullable")]
    pub body: String,
}

/// What a tests script can read.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub status: i64,
    pub headers: Vars,
    pub body: String,
    pub time: i64,
}

/// Postman's variable scopes, narrowest last.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Scopes {
    #[serde(default, deserialize_with = "nullable")]
    pub globals: Vars,
    #[serde(default, deserialize_with = "nullable")]
    pub collection: Vars,
    #[serde(default, deserialize_with = "nullable")]
    pub environment: Vars,
    #[serde(default, deserialize_with = "nullable")]
    pub data: Vars,
}

/// pm.info.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub request_name: String,
    pub request_id: String,
    pub iteration: i64,
}

/// One pm.sendRequest call.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SubRequest {
    #[serde(default, deserialize_with = "nullable")]
    pub method: String,
    #[serde(default, deserialize_with = "nullable")]
    pub url: String,
    #[serde(default, deserialize_with = "nullable")]
    pub headers: Vars,
    #[serde(default, deserialize_with = "nullable")]
    pub body: String,
}

/// The answer to a SubRequest: a response, or an error.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubResponse {
    pub status: i64,
    pub status_text: String,
    pub headers: Vars,
    pub body: String,
    pub time: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// What a run is given (Input in Go).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Input {
    #[serde(default)]
    pub request: Request,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<Response>,
    #[serde(default, deserialize_with = "nullable")]
    pub env: Vars,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scopes: Option<Scopes>,
    pub info: Info,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub responses: Vec<SubResponse>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestResult {
    pub name: String,
    pub pass: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    pub ms: i64,
}

/// What a run returns (Output in Go).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Output {
    #[serde(default)]
    pub request: Request,
    #[serde(default, deserialize_with = "nullable")]
    pub env: Vars,
    #[serde(
        default,
        skip_serializing_if = "Vars::is_empty",
        deserialize_with = "nullable"
    )]
    pub globals: Vars,
    #[serde(
        default,
        skip_serializing_if = "Vars::is_empty",
        deserialize_with = "nullable"
    )]
    pub collection: Vars,
    #[serde(
        default,
        skip_serializing_if = "Vars::is_empty",
        deserialize_with = "nullable"
    )]
    pub local: Vars,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<SubRequest>,
    #[serde(default, deserialize_with = "nullable")]
    pub tests: Vec<TestResult>,
    #[serde(default, deserialize_with = "nullable")]
    pub logs: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// A JSON null reads as the empty value: Go's nil slices and maps encode as null.
fn nullable<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}
