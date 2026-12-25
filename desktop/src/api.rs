//! A small blocking client for the Requara server's HTTP API.
//! Calls run on GPUI's background executor, never on the UI thread.

use std::time::Duration;

use anyhow::{Result, anyhow};
use requara_ask::Event;
use requara_ask::tools::{Applied, Change as AskChange};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::local::{RequestDoc, null_default};
use crate::varpatch::VariablesPatch;

/// The server API versions this build understands (`/api/version` → `api`).
pub const SUPPORTED_API: std::ops::RangeInclusive<u32> = 1..=1;

/// Whether this build can talk to a server at that version. The error says
/// which side to update.
pub fn check_supported(v: &ServerVersion) -> Result<()> {
    if SUPPORTED_API.contains(&v.api) {
        return Ok(());
    }
    Err(anyhow!(
        "This server runs Requara {} (API v{}), which this app doesn't support. {}",
        v.version,
        v.api,
        if v.api > *SUPPORTED_API.end() {
            "Update the Requara app."
        } else {
            "Ask your admin to upgrade the server."
        }
    ))
}

#[derive(Clone)]
pub struct Client {
    base: String,
    token: Option<String>,
    http: reqwest::blocking::Client,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ServerVersion {
    pub version: String,
    pub api: u32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Me {
    /// The person's own preferences (`GET /api/me`).
    #[serde(default)]
    pub prefs: MePrefs,
    pub name: String,
    pub email: String,
    #[serde(default)]
    pub can_edit: bool,
    #[serde(default)]
    pub can_publish: bool,
    /// Instance admin (listed in REQUARA_ADMIN_EMAILS on the server).
    #[serde(default)]
    pub is_admin: bool,
    /// The workspace calls go to (the saved preference, or the first one).
    #[serde(default)]
    pub workspace_id: String,
    /// owner, editor or viewer in that workspace.
    #[serde(default)]
    pub member_role: String,
    /// The admin's banner (`GET /api/instance`), filled in by `Client::me`.
    #[serde(skip)]
    pub banner: Option<Banner>,
    /// Whether this person may make team workspaces (`GET /api/instance`).
    #[serde(skip)]
    pub allow_workspace_creation: bool,
}

/// The preferences the desktop reads: the MCP access switch.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MePrefs {
    #[serde(default)]
    pub mcp_access: bool,
}

/// A key just made (`POST /api/me/keys`): the secret, shown once, and its record.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedKey {
    pub key: String,
    pub api_key: KeyInfo,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyInfo {
    pub name: String,
    #[serde(default)]
    pub scopes: Vec<String>,
}

/// A message an instance admin shows to everyone.
#[derive(Clone, Debug, Deserialize)]
pub struct Banner {
    pub message: String,
    #[serde(default)]
    pub level: String, // info | warning | danger
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Instance {
    #[serde(default)]
    banner: Option<Banner>,
    #[serde(default)]
    allow_workspace_creation: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Workspace {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub role: String,
}

/// A request or API found by `GET /api/search`.
#[derive(Clone, Debug, Deserialize)]
pub struct SearchHit {
    pub kind: String,
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub meta: String,
    #[serde(default)]
    pub method: String,
}

/// Someone in the workspace, or invited to it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub name: String,
    pub email: String,
    pub role: String,
    #[serde(default)]
    pub pending: bool,
}

/// A saved response of a request.
#[derive(Clone, Debug, Deserialize)]
pub struct Example {
    pub id: String,
    pub name: String,
    pub status: i64,
    #[serde(default, deserialize_with = "null_default")]
    pub headers: Vec<KV>,
    #[serde(default)]
    pub body: String,
}

/// One field a save changed, as text.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct FieldChange {
    pub field: String,
    #[serde(default)]
    pub before: String,
    #[serde(default)]
    pub after: String,
}

/// A kept version of a saved request or an environment (`…/{id}/versions`).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Version {
    pub id: String,
    pub author: String,
    pub created_at: String,
    pub action: String,
    pub secrets_changed: bool,
    pub changes: Vec<FieldChange>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Versions {
    pub versions: Vec<Version>,
    pub retention_days: i64,
}

#[derive(Debug, Deserialize)]
pub struct RestoredVersion {
    pub request: RequestDoc,
    #[serde(default)]
    pub missing: Vec<String>,
}

/// What restoring a version of an environment could not give back.
#[derive(Debug, Deserialize)]
pub struct RestoredItem {
    #[serde(default)]
    pub missing: Vec<String>,
}

/// A deleted request, collection or environment that can be brought back.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DeletedItem {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub place: String,
    pub requests: i64,
    pub deleted_by: String,
    pub deleted_at: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Deleted {
    pub items: Vec<DeletedItem>,
    pub retention_days: i64,
}

#[derive(Debug, Deserialize)]
pub struct Restored {
    #[serde(default)]
    pub missing: Vec<String>,
}

/// A cookie the server's request runner keeps for the workspace.
#[derive(Clone, Debug, Deserialize)]
pub struct Cookie {
    pub domain: String,
    pub path: String,
    pub name: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub expires: Option<String>,
}

/// A collection run on a schedule.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Monitor {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub target_name: String,
    pub interval_min: i64,
    pub enabled: bool,
    #[serde(default)]
    pub next_run_at: String,
    #[serde(default)]
    pub last_run_at: Option<String>,
    #[serde(default)]
    pub last_failed: Option<i64>,
    #[serde(default)]
    pub last_errors: Option<i64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorRun {
    pub started_at: String,
    pub duration_ms: i64,
    pub passed: i64,
    pub failed: i64,
    pub errors: i64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiItem {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub status: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub endpoints: i64,
    #[serde(default)]
    pub has_draft_changes: bool,
    #[serde(default, rename = "calls24h")]
    pub calls_24h: i64,
    #[serde(default)]
    pub p95_ms: Option<f64>,
    #[serde(default)]
    pub error_rate: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ApiList {
    #[serde(default)]
    pub items: Vec<ApiItem>,
    #[serde(default)]
    pub counts: std::collections::HashMap<String, i64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    pub id: String,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub status: i64,
    #[serde(default)]
    pub duration_ms: i64,
    #[serde(default)]
    pub env_name: String,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryDetail {
    #[serde(default)]
    pub request_id: Option<String>,
    pub result: RunResult,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Variable {
    /// Matches an edited row back to the variable it was loaded from.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub value: String,
    /// default | secret | script
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub enabled: bool,
    /// A secret that has a stored value (the value itself never leaves the server).
    #[serde(default)]
    pub has_value: bool,
}

/// What the mock calls stream reports (see `Client::mock_call_feed`).
#[derive(Debug)]
pub enum MockFeed {
    /// The stream is connected (true) or has dropped (false).
    Live(bool),
    Call(MockCall),
}

/// One stream line as a mock call: `data: {"type":"mock_call","data":{...}}`.
/// Comments, pings and other event types give None.
pub fn parse_mock_event(line: &str) -> Option<MockCall> {
    let v: Value = serde_json::from_str(line.strip_prefix("data:")?.trim()).ok()?;
    if v.get("type")?.as_str()? != "mock_call" {
        return None;
    }
    serde_json::from_value(v.get("data")?.clone()).ok()
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MockCall {
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub status: i64,
    #[serde(default)]
    pub mock_name: String,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Collection {
    pub id: String,
    pub name: String,
    /// "collection", "api" or "scratch".
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub folders: Vec<Folder>,
}

/// What `POST /api/apis/import` made: the API, and how many operations it has.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiImported {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub operations: i64,
}

/// The largest file an OpenAPI import takes (the server's maxImportFile).
pub const MAX_IMPORT_FILE: u64 = 10 << 20;
/// The import dialog's message for a file over that limit, as the web's.
pub const IMPORT_TOO_LARGE: &str = "Upload a file up to 10 MB";

/// A multipart/form-data body with one file part. The file name is kept to
/// one line with its quotes escaped, so it can't end the part's headers early.
fn multipart_file(boundary: &str, field: &str, file_name: &str, data: &[u8]) -> Vec<u8> {
    let safe: String = file_name
        .chars()
        .map(|c| match c {
            '"' | '\\' | '\r' | '\n' => '_',
            c => c,
        })
        .collect();
    let mut out = Vec::with_capacity(data.len() + 256);
    out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    out.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"{field}\"; filename=\"{safe}\"\r\n")
            .as_bytes(),
    );
    out.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
    out.extend_from_slice(data);
    out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    out
}

/// What `POST /api/collections/import` made: a collection, or one request (cURL).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Imported {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub requests: Option<i64>,
    #[serde(default)]
    pub environments: Option<i64>,
    /// What the file had that the collection doesn't, a sentence each.
    #[serde(default)]
    pub left_out: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Folder {
    /// Set for folders on this computer ([`crate::workspace`]); the server sends none.
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub requests: Vec<SavedRequest>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SavedRequest {
    pub id: String,
    pub name: String,
    pub method: String,
    /// "POST /v2/charges": the API operation this request calls, if any.
    #[serde(default)]
    pub operation_key: String,
}

// ----- Design and Docs -----

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiDetail {
    pub name: String,
    #[serde(default)]
    pub version: String,
    /// Where its OpenAPI file is; empty for viewers and when there is none.
    #[serde(default, rename = "sourceUrl")]
    pub source_url: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct OperationRef {
    pub key: String,
}

/// One field of a request body. Sent back when the operation is saved, so
/// what the app doesn't edit (format, example) is kept in `extra`.
#[derive(Clone, Debug, Default, Deserialize, serde::Serialize, PartialEq)]
pub struct Field {
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default, rename = "enum", skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub depth: usize,
    /// Added since the last published version.
    #[serde(default, rename = "new", skip_serializing)]
    pub is_new: bool,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Param {
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "in")]
    pub location: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub description: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ResponseInfo {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub example: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationDetail {
    pub key: String,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default, deserialize_with = "null_default")]
    pub fields: Vec<Field>,
    #[serde(default, deserialize_with = "null_default")]
    pub params: Vec<Param>,
    #[serde(default, deserialize_with = "null_default")]
    pub responses: Vec<ResponseInfo>,
    #[serde(default, deserialize_with = "null_default")]
    pub samples: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct LintIssue {
    #[serde(default)]
    pub rule: String,
    #[serde(default)]
    pub severity: String,
    #[serde(default)]
    pub message: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct LintReport {
    #[serde(default, deserialize_with = "null_default")]
    pub issues: Vec<LintIssue>,
    #[serde(default, deserialize_with = "null_default")]
    pub passed: Vec<String>,
    #[serde(default)]
    pub rules: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Change {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub operation: String,
    #[serde(default)]
    pub breaking: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeReport {
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub suggested_version: String,
    #[serde(default, deserialize_with = "null_default")]
    pub changes: Vec<Change>,
    #[serde(default)]
    pub breaking: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Docs {
    pub name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub mock_url: String,
    #[serde(default, deserialize_with = "null_default")]
    pub operations: Vec<OperationDetail>,
}

/// What applying the API's OpenAPI file to the draft would do.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceCheck {
    #[serde(default)]
    pub up_to_date: bool,
    /// Names what was seen; applying sends it back.
    pub token: String,
    #[serde(default, deserialize_with = "null_default")]
    pub changes: Vec<Change>,
    /// Edits made in Requara that the update replaces.
    #[serde(default, deserialize_with = "null_default")]
    pub overwritten: Vec<String>,
    #[serde(default)]
    pub edits_known: bool,
}

/// What `PUT /api/apis/{id}/operation` takes.
#[derive(Clone, Debug, serde::Serialize, PartialEq)]
pub struct OperationInput {
    pub key: String,
    pub method: String,
    pub path: String,
    pub summary: String,
    pub description: String,
    pub fields: Vec<Field>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct KV {
    pub key: String,
    pub value: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunResult {
    pub status: i64,
    #[serde(default)]
    pub status_text: String,
    #[serde(default)]
    pub duration_ms: i64,
    #[serde(default)]
    pub size_bytes: i64,
    #[serde(default)]
    pub headers: Vec<KV>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub request_headers: Option<Vec<KV>>,
    #[serde(default)]
    pub tests: Option<Vec<TestResult>>,
    #[serde(default)]
    pub timeline: Option<Vec<Phase>>,
    #[serde(default)]
    pub logs: Option<Vec<String>>,
    #[serde(default)]
    pub script_error: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TestResult {
    pub name: String,
    pub pass: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub ms: f64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Phase {
    pub name: String,
    #[serde(default)]
    pub start_ms: f64,
    #[serde(default)]
    pub ms: f64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Environment {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub count: i64,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub is_global: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Environments {
    #[serde(default)]
    pub items: Vec<Environment>,
    #[serde(default)]
    pub active_id: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SendResult {
    pub result: RunResult,
    /// Its entry in History, from servers that say so.
    #[serde(default, rename = "historyId")]
    pub history_id: String,
}

/// `GET /api/ask`: whether the organization has the chat, and with which models.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AskInfo {
    pub enabled: bool,
    pub models: Vec<AskModel>,
    pub default_model: String,
}

/// A model to choose in the chat; its id is "provider/model".
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct AskModel {
    pub id: String,
    pub name: String,
    pub efforts: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mock {
    pub id: String,
    pub name: String,
    pub api_name: String,
    #[serde(default)]
    pub api_version: String,
    pub url: String,
    pub enabled: bool,
    #[serde(default)]
    pub latency_ms: i64,
    #[serde(default)]
    pub error_rate: i64,
    #[serde(default)]
    pub calls_today: i64,
}

/// A way to sign in that the server offers (`GET /auth/providers`).
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    /// "oidc", "saml" or "email" (the server's `type`); "" when not sent.
    #[serde(default, rename = "type")]
    pub kind: String,
    /// The identity provider behind the button (keycloak, okta, …).
    #[serde(default)]
    pub product: String,
    #[serde(default, rename = "productName")]
    pub product_name: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Providers {
    pub org: String,
    pub providers: Vec<Provider>,
}

#[derive(Deserialize)]
pub struct TokenResponse {
    pub token: String,
}

impl Client {
    pub fn new(base: &str, token: Option<String>) -> Result<Self> {
        let http = reqwest::blocking::Client::builder()
            .user_agent(concat!("Requara-Desktop/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self {
            base: base.trim_end_matches('/').to_string(),
            token,
            http,
        })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    fn request_builder(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> reqwest::blocking::RequestBuilder {
        let mut rb = self.http.request(method, format!("{}{}", self.base, path));
        if let Some(t) = &self.token {
            rb = rb.bearer_auth(t);
        }
        rb
    }

    fn read<T: DeserializeOwned>(res: reqwest::blocking::Response) -> Result<T> {
        let status = res.status();
        let bytes = res.bytes()?;
        Self::read_body(status, &bytes)
    }

    fn read_body<T: DeserializeOwned>(status: reqwest::StatusCode, bytes: &[u8]) -> Result<T> {
        if !status.is_success() {
            // The server answers {"error": "..."} or a problem+json {"title": "..."}.
            let msg = serde_json::from_slice::<Value>(bytes)
                .ok()
                .and_then(|v| {
                    v.get("error")
                        .or_else(|| v.get("title"))
                        .and_then(|m| m.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| format!("{status}"));
            return Err(if status == reqwest::StatusCode::UNAUTHORIZED {
                anyhow!(Unauthorized(msg))
            } else if status == reqwest::StatusCode::CONFLICT {
                anyhow!(Conflict(msg))
            } else {
                anyhow!(msg)
            });
        }
        // 204 No Content (deletes, role changes) reads as `null`.
        let bytes: &[u8] = if bytes.is_empty() { b"null" } else { bytes };
        serde_json::from_slice(bytes)
            .map_err(|e| anyhow!("Unexpected response from the server: {e}"))
    }

    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        Self::read(
            self.request_builder(reqwest::Method::GET, path)
                .send()
                .map_err(connect_error)?,
        )
    }

    fn post<T: DeserializeOwned>(&self, path: &str, body: Value) -> Result<T> {
        Self::read(
            self.request_builder(reqwest::Method::POST, path)
                .json(&body)
                .send()
                .map_err(connect_error)?,
        )
    }

    pub fn version(&self) -> Result<ServerVersion> {
        self.get("/api/version")
    }

    pub fn providers(&self) -> Result<Providers> {
        self.get("/auth/providers")
    }

    pub fn exchange(&self, code: &str, verifier: &str) -> Result<TokenResponse> {
        self.post(
            "/auth/desktop/token",
            json!({ "code": code, "verifier": verifier }),
        )
    }

    /// Who is signed in, with the server's banner (older servers have none).
    pub fn me(&self) -> Result<Me> {
        let mut me: Me = self.get("/api/me")?;
        if let Ok(i) = self.get::<Instance>("/api/instance") {
            me.allow_workspace_creation = i.allow_workspace_creation;
            me.banner = i.banner.filter(|b| !b.message.trim().is_empty());
        }
        Ok(me)
    }

    pub fn workspaces(&self) -> Result<Vec<Workspace>> {
        self.get("/api/workspaces")
    }

    /// Makes a team workspace (the caller becomes its owner) and returns it.
    pub fn create_workspace(&self, name: &str) -> Result<Workspace> {
        self.post("/api/workspaces", json!({ "name": name }))
    }

    pub fn apis(&self) -> Result<ApiList> {
        self.get("/api/apis")
    }

    fn send_json<T: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Value,
    ) -> Result<T> {
        Self::read(
            self.request_builder(method, path)
                .json(&body)
                .send()
                .map_err(connect_error)?,
        )
    }

    /// Requests and APIs whose names match `q`.
    pub fn search(&self, q: &str) -> Result<Vec<SearchHit>> {
        self.get(&format!("/api/search?q={}", encode(q)))
    }

    /// Makes `id` the workspace every later call is about (saved on the server,
    /// so the web app follows too).
    pub fn set_workspace(&self, id: &str) -> Result<()> {
        let _: Value = self.send_json(
            reqwest::Method::PATCH,
            "/api/me/preferences",
            json!({ "workspaceId": id }),
        )?;
        Ok(())
    }

    pub fn members(&self) -> Result<Vec<Member>> {
        self.get("/api/members")
    }

    pub fn invite(&self, email: &str, role: &str) -> Result<()> {
        let _: Value = self.post(
            "/api/members/invite",
            json!({ "email": email, "role": role }),
        )?;
        Ok(())
    }

    /// A new role for someone, or "remove" to take them (or their invite) out.
    pub fn change_member(&self, m: &Member, role: &str) -> Result<()> {
        let _: Value = match (role, m.pending) {
            ("remove", true) => self.send_json(
                reqwest::Method::DELETE,
                &format!("/api/members/invite?email={}", encode(&m.email)),
                json!({}),
            )?,
            ("remove", false) => self.send_json(
                reqwest::Method::DELETE,
                &format!("/api/members/{}", encode(&m.user_id)),
                json!({}),
            )?,
            (_, true) => self.post(
                "/api/members/invite",
                json!({ "email": m.email, "role": role }),
            )?,
            (_, false) => self.send_json(
                reqwest::Method::PATCH,
                &format!("/api/members/{}", encode(&m.user_id)),
                json!({ "role": role }),
            )?,
        };
        Ok(())
    }

    pub fn examples(&self, request_id: &str) -> Result<Vec<Example>> {
        self.get(&format!("/api/requests/{request_id}/examples"))
    }

    pub fn save_example(
        &self,
        request_id: &str,
        name: &str,
        status: i64,
        headers: &[(String, String)],
        body: &str,
    ) -> Result<()> {
        let headers: Vec<Value> = headers
            .iter()
            .map(|(k, v)| json!({ "key": k, "value": v, "enabled": true }))
            .collect();
        let _: Value = self.post(
            &format!("/api/requests/{request_id}/examples"),
            json!({ "name": name, "status": status, "headers": headers, "body": body }),
        )?;
        Ok(())
    }

    pub fn delete_example(&self, id: &str) -> Result<()> {
        let _: Value = self.send_json(
            reqwest::Method::DELETE,
            &format!("/api/examples/{id}"),
            json!({}),
        )?;
        Ok(())
    }

    pub fn cookies(&self) -> Result<Vec<Cookie>> {
        self.get("/api/cookies")
    }

    /// Deletes one cookie, or all of them when `one` is None.
    pub fn delete_cookies(&self, one: Option<&Cookie>) -> Result<()> {
        let path = match one {
            Some(c) => format!(
                "/api/cookies?domain={}&path={}&name={}",
                encode(&c.domain),
                encode(&c.path),
                encode(&c.name)
            ),
            None => "/api/cookies".to_string(),
        };
        let _: Value = self.send_json(reqwest::Method::DELETE, &path, json!({}))?;
        Ok(())
    }

    pub fn monitors(&self) -> Result<Vec<Monitor>> {
        self.get("/api/monitors")
    }

    pub fn create_monitor(
        &self,
        name: &str,
        collection_id: &str,
        environment_id: Option<&str>,
        interval_min: i64,
        notify: &str,
    ) -> Result<()> {
        let _: Value = self.post(
            "/api/monitors",
            json!({
                "name": name,
                "target": collection_id,
                "environmentId": environment_id,
                "intervalMin": interval_min,
                "notify": notify,
            }),
        )?;
        Ok(())
    }

    pub fn set_monitor_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        let _: Value = self.send_json(
            reqwest::Method::PATCH,
            &format!("/api/monitors/{id}"),
            json!({ "enabled": enabled }),
        )?;
        Ok(())
    }

    pub fn delete_monitor(&self, id: &str) -> Result<()> {
        let _: Value = self.send_json(
            reqwest::Method::DELETE,
            &format!("/api/monitors/{id}"),
            json!({}),
        )?;
        Ok(())
    }

    pub fn run_monitor(&self, id: &str) -> Result<MonitorRun> {
        self.post(&format!("/api/monitors/{id}/run"), json!({}))
    }

    pub fn monitor_runs(&self, id: &str) -> Result<Vec<MonitorRun>> {
        self.get(&format!("/api/monitors/{id}/runs"))
    }

    pub fn api(&self, id: &str) -> Result<ApiDetail> {
        self.get(&format!("/api/apis/{id}"))
    }

    pub fn operations(&self, api_id: &str) -> Result<Vec<OperationRef>> {
        self.get(&format!("/api/apis/{api_id}/operations"))
    }

    pub fn operation(&self, api_id: &str, key: &str) -> Result<OperationDetail> {
        self.get(&format!("/api/apis/{api_id}/operation?key={}", encode(key)))
    }

    /// Saves the draft of an operation; returns its key (it changes with the method or path).
    pub fn save_operation(&self, api_id: &str, input: &OperationInput) -> Result<String> {
        let v: Value = self.send_json(
            reqwest::Method::PUT,
            &format!("/api/apis/{api_id}/operation"),
            json!(input),
        )?;
        Ok(v.get("key")
            .and_then(|k| k.as_str())
            .unwrap_or(&input.key)
            .to_string())
    }

    pub fn lint(&self, api_id: &str) -> Result<LintReport> {
        self.get(&format!("/api/apis/{api_id}/lint"))
    }

    pub fn changes(&self, api_id: &str) -> Result<ChangeReport> {
        self.get(&format!("/api/apis/{api_id}/changes"))
    }

    /// Reads the API's OpenAPI file and says what an update would do. `url` is kept as the
    /// API's source address once the file at it has been read.
    pub fn check_source(&self, api_id: &str, url: &str) -> Result<SourceCheck> {
        self.post(
            &format!("/api/apis/{api_id}/source/check"),
            json!({ "url": url }),
        )
    }

    /// Applies to the draft what [Self::check_source] showed.
    pub fn apply_source(&self, api_id: &str, token: &str) -> Result<()> {
        let _: Value = self.post(
            &format!("/api/apis/{api_id}/source/apply"),
            json!({ "token": token }),
        )?;
        Ok(())
    }

    pub fn publish(&self, api_id: &str, version: &str, notify: bool) -> Result<String> {
        let v: Value = self.post(
            &format!("/api/apis/{api_id}/publish"),
            json!({ "version": version, "notify": notify }),
        )?;
        Ok(v.get("version")
            .and_then(|k| k.as_str())
            .unwrap_or(version)
            .to_string())
    }

    pub fn discard(&self, api_id: &str) -> Result<()> {
        let _: Value = self.post(&format!("/api/apis/{api_id}/discard"), json!({}))?;
        Ok(())
    }

    /// `draft` previews unpublished changes.
    pub fn docs(&self, api_id: &str, draft: bool) -> Result<Docs> {
        self.get(&format!(
            "/api/apis/{api_id}/docs?source={}",
            if draft { "draft" } else { "" }
        ))
    }

    /// The OpenAPI document, as "yaml" or "json".
    pub fn spec(&self, api_id: &str, format: &str) -> Result<String> {
        let res = self
            .request_builder(
                reqwest::Method::GET,
                &format!("/api/apis/{api_id}/spec?format={format}"),
            )
            .send()
            .map_err(connect_error)?;
        if !res.status().is_success() {
            return Err(anyhow!("Couldn't download the spec ({})", res.status()));
        }
        Ok(res.text()?)
    }

    pub fn history(&self) -> Result<Vec<HistoryItem>> {
        self.get("/api/history")
    }

    pub fn history_item(&self, id: &str) -> Result<HistoryDetail> {
        self.get(&format!("/api/history/{id}"))
    }

    pub fn clear_history(&self) -> Result<()> {
        let _: Value = self.send_json(reqwest::Method::DELETE, "/api/history", json!({}))?;
        Ok(())
    }

    pub fn variables(&self, env_id: &str) -> Result<Vec<Variable>> {
        self.get(&format!("/api/environments/{env_id}/variables"))
    }

    /// Changes only the variables in `patch`; the others stay as the server
    /// has them, so someone else's edits saved meanwhile aren't overwritten.
    pub fn patch_variables(&self, env_id: &str, patch: &VariablesPatch) -> Result<Vec<Variable>> {
        self.send_json(
            reqwest::Method::PATCH,
            &format!("/api/environments/{env_id}/variables"),
            json!(patch),
        )
    }

    /// Creates an API the way the web's New API dialog does: a name, an optional
    /// base URL, a version, and a blank or REST-template start. Returns its id.
    pub fn create_api(
        &self,
        name: &str,
        base_url: &str,
        version: &str,
        template: bool,
    ) -> Result<String> {
        let start = if template { "template" } else { "blank" };
        let v: Value = self.post(
            "/api/apis",
            json!({ "name": name, "baseUrl": base_url, "version": version, "startFrom": start }),
        )?;
        Ok(v.get("id")
            .and_then(|i| i.as_str())
            .unwrap_or_default()
            .to_string())
    }

    /// Imports an OpenAPI file the way the web's Import OpenAPI dialog does:
    /// a multipart form with one "file" part. The size check is the dialog's,
    /// before anything is sent; the server checks it again.
    pub fn import_api_file(&self, name: &str, data: &[u8]) -> Result<ApiImported> {
        let boundary = format!("requara{:032x}", rand::random::<u128>());
        let body = multipart_file(&boundary, "file", name, data);
        let res = self
            .request_builder(reqwest::Method::POST, "/api/apis/import")
            .header(
                reqwest::header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body)
            .send()
            .map_err(connect_error)?;
        Self::read(res)
    }

    /// Imports an OpenAPI document from a URL (JSON `{"url": ...}`).
    pub fn import_api_url(&self, url: &str) -> Result<ApiImported> {
        self.post("/api/apis/import", json!({ "url": url }))
    }

    pub fn create_environment(&self, name: &str) -> Result<String> {
        // The accent, the same colour the web gives a new environment.
        let v: Value = self.post(
            "/api/environments",
            json!({ "name": name, "color": "#3D8BFF" }),
        )?;
        Ok(v.get("id")
            .and_then(|i| i.as_str())
            .unwrap_or_default()
            .to_string())
    }

    pub fn mock_calls(&self) -> Result<Vec<MockCall>> {
        self.get("/api/mocks/calls")
    }

    pub fn set_mock_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        let _: Value = self.send_json(
            reqwest::Method::PATCH,
            &format!("/api/mocks/{id}"),
            json!({ "enabled": enabled }),
        )?;
        Ok(())
    }

    /// Makes a mock server for `api_id` (the web's `POST /api/mocks`).
    pub fn create_mock(
        &self,
        api_id: &str,
        name: &str,
        latency_ms: i64,
        error_rate: i64,
    ) -> Result<()> {
        let _: Value = self.post(
            "/api/mocks",
            json!({ "apiId": api_id, "name": name, "latencyMs": latency_ms, "errorRate": error_rate }),
        )?;
        Ok(())
    }

    /// Changes a mock server's name, latency and error rate.
    pub fn update_mock(
        &self,
        id: &str,
        name: &str,
        latency_ms: i64,
        error_rate: i64,
    ) -> Result<()> {
        let _: Value = self.send_json(
            reqwest::Method::PATCH,
            &format!("/api/mocks/{id}"),
            json!({ "name": name, "latencyMs": latency_ms, "errorRate": error_rate }),
        )?;
        Ok(())
    }

    /// Deletes a mock server; its recorded calls go with it.
    pub fn delete_mock(&self, id: &str) -> Result<()> {
        let _: Value = self.send_json(
            reqwest::Method::DELETE,
            &format!("/api/mocks/{id}"),
            json!({}),
        )?;
        Ok(())
    }

    /// Turns the MCP access preference on or off for the signed-in person.
    pub fn set_mcp_access(&self, on: bool) -> Result<()> {
        let _: Value = self.send_json(
            reqwest::Method::PATCH,
            "/api/me/preferences",
            json!({ "mcpAccess": on }),
        )?;
        Ok(())
    }

    /// Identifies the server and the token this client signs in with, so a
    /// feature can tell a new sign-in from the one it started with.
    pub fn session_key(&self) -> u64 {
        use std::hash::{Hash as _, Hasher as _};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.base.hash(&mut h);
        self.token.hash(&mut h);
        h.finish()
    }

    /// Live mock calls from `GET /api/mocks/stream` (Server-Sent Events). It
    /// reports `Live(true)` once connected, then each call, until the stream
    /// ends or `on_feed` returns false. It blocks: run it on its own thread.
    /// The request's time limit is one minute, so a stalled connection ends
    /// and the caller reconnects; a healthy one is re-opened once a minute.
    pub fn mock_call_feed(&self, mut on_feed: impl FnMut(MockFeed) -> bool) -> Result<()> {
        let res = self
            .request_builder(reqwest::Method::GET, "/api/mocks/stream")
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .timeout(Duration::from_secs(60))
            .send()
            .map_err(connect_error)?;
        if !res.status().is_success() {
            return Err(anyhow!("the mock calls stream answered {}", res.status()));
        }
        if !on_feed(MockFeed::Live(true)) {
            return Ok(());
        }
        use std::io::BufRead as _;
        for line in std::io::BufReader::new(res).lines() {
            if let Some(call) = parse_mock_event(&line?)
                && !on_feed(MockFeed::Call(call))
            {
                break;
            }
        }
        Ok(())
    }

    /// Makes an API key with `scopes`, expiring in `days` days.
    pub fn create_key(&self, name: &str, scopes: &[String], days: i64) -> Result<CreatedKey> {
        self.post(
            "/api/me/keys",
            json!({ "name": name, "scopes": scopes, "expiresInDays": days }),
        )
    }

    pub fn collections(&self) -> Result<Vec<Collection>> {
        self.get("/api/collections")
    }

    /// Imports a Postman, Bruno or Insomnia collection, a Requara files zip or a cURL command,
    /// the same call the web's Import dialog makes.
    pub fn import_collection(&self, body: Value) -> Result<Imported> {
        self.post("/api/collections/import", body)
    }

    /// Deletes a saved request. Recently deleted keeps it for a while.
    pub fn delete_request(&self, id: &str) -> Result<()> {
        let _: Value = self.send_json(
            reqwest::Method::DELETE,
            &format!("/api/requests/{}", encode(id)),
            json!({}),
        )?;
        Ok(())
    }

    pub fn rename_collection(&self, id: &str, name: &str) -> Result<()> {
        let _: Value = self.send_json(
            reqwest::Method::PATCH,
            &format!("/api/collections/{}", encode(id)),
            json!({ "name": name }),
        )?;
        Ok(())
    }

    /// Deletes a collection on the server. Recently deleted keeps it for a while.
    pub fn delete_collection(&self, id: &str) -> Result<()> {
        let _: Value = self.send_json(
            reqwest::Method::DELETE,
            &format!("/api/collections/{}", encode(id)),
            json!({}),
        )?;
        Ok(())
    }

    /// A collection as a Postman v2.1 file, or as a zip of YAML files.
    /// The file, and what the server says it leaves out (empty for nothing).
    pub fn export_collection(&self, id: &str, files: bool) -> Result<(Vec<u8>, String)> {
        let q = if files { "?format=files" } else { "" };
        let res = self
            .request_builder(
                reqwest::Method::GET,
                &format!("/api/collections/{id}/export{q}"),
            )
            .send()
            .map_err(connect_error)?;
        if !res.status().is_success() {
            // Same error reading as the JSON calls.
            return Self::read::<Value>(res).map(|_| Default::default());
        }
        let left_out = (res.headers().get("x-requara-left-out"))
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        Ok((res.bytes()?.to_vec(), left_out))
    }

    pub fn request(&self, id: &str) -> Result<RequestDoc> {
        self.get(&format!("/api/requests/{id}"))
    }

    pub fn versions(&self, request_id: &str) -> Result<Versions> {
        self.get(&format!("/api/requests/{}/versions", encode(request_id)))
    }

    pub fn restore_version(&self, request_id: &str, version: &str) -> Result<RestoredVersion> {
        self.post(
            &format!(
                "/api/requests/{}/versions/{}/restore",
                encode(request_id),
                encode(version)
            ),
            json!({}),
        )
    }

    pub fn environment_versions(&self, env_id: &str) -> Result<Versions> {
        self.get(&format!("/api/environments/{}/versions", encode(env_id)))
    }

    pub fn restore_environment_version(&self, env_id: &str, version: &str) -> Result<RestoredItem> {
        self.post(
            &format!(
                "/api/environments/{}/versions/{}/restore",
                encode(env_id),
                encode(version)
            ),
            json!({}),
        )
    }

    pub fn deleted(&self) -> Result<Deleted> {
        self.get("/api/deleted")
    }

    pub fn restore_deleted(&self, id: &str) -> Result<Restored> {
        self.post(&format!("/api/deleted/{}/restore", encode(id)), json!({}))
    }

    /// A new request of the organization, as the web makes it: in a collection or API, or in
    /// Scratch without one. A WebSocket request has its own name and address; `url` is for HTTP.
    pub fn create_request(
        &self,
        c: Option<&Collection>,
        websocket: bool,
        url: &str,
    ) -> Result<RequestDoc> {
        let place = |kind: &str| c.filter(|c| c.kind == kind).map(|c| &c.id);
        let (collection, api) = (place("collection"), place("api"));
        self.post(
            "/api/requests",
            json!({
                "name": if websocket { "WebSocket request" } else { "Untitled request" },
                "method": "GET",
                "url": if websocket { "wss://" } else { url },
                "folder": if collection.is_some() || api.is_some() { "" } else { "Scratch" },
                "collectionId": collection,
                "apiId": api,
                "kind": if websocket { "websocket" } else { "http" },
            }),
        )
    }

    pub fn save_request(&self, doc: &RequestDoc) -> Result<RequestDoc> {
        Self::read(
            self.request_builder(reqwest::Method::PUT, &format!("/api/requests/{}", doc.id))
                .json(doc)
                .send()
                .map_err(connect_error)?,
        )
    }

    /// Sends the request from the organization's server, with unsaved edits
    /// and the chosen environment.
    #[cfg(test)]
    pub fn send(&self, draft: &RequestDoc, environment_id: Option<&str>) -> Result<SendResult> {
        self.post(
            &format!("/api/requests/{}/send", draft.id),
            json!({ "draft": draft, "environmentId": environment_id.unwrap_or("") }),
        )
    }

    /// [`Client::send`], but `abort` closes the connection at once (#684). The
    /// server's own work on the request is not stopped by this.
    pub fn send_cancellable(
        &self,
        draft: &RequestDoc,
        environment_id: Option<&str>,
        abort: &crate::local::Abort,
    ) -> Result<SendResult> {
        let body = json!({ "draft": draft, "environmentId": environment_id.unwrap_or("") });
        let http = reqwest::Client::builder()
            .user_agent(concat!("Requara-Desktop/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(60))
            .build()?;
        let mut rb = http
            .post(format!("{}/api/requests/{}/send", self.base, draft.id))
            .json(&body);
        if let Some(t) = &self.token {
            rb = rb.bearer_auth(t);
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let exchange = async {
            let res = rb.send().await.map_err(connect_error)?;
            let status = res.status();
            let bytes = res.bytes().await?;
            Ok::<_, anyhow::Error>((status, bytes))
        };
        let (status, bytes) = runtime.block_on(async {
            match futures::future::select(Box::pin(exchange), Box::pin(abort.cancelled())).await {
                futures::future::Either::Left((done, _)) => done,
                futures::future::Either::Right(_) => Err(anyhow!("Cancelled")),
            }
        })?;
        Self::read_body(status, &bytes)
    }

    /// OAuth 2.0 authorization code: where the browser signs in. The server
    /// fills in the auth's {{variables}} (server/api/rust/src/routes/oauth2.rs).
    pub fn oauth2_authorize(
        &self,
        auth: &crate::local::Auth,
        collection_id: &str,
        environment_id: &str,
        redirect_uri: &str,
        state: &str,
        code_verifier: &str,
    ) -> Result<String> {
        #[derive(Deserialize)]
        struct Url {
            url: String,
        }
        let u: Url = self.post(
            "/api/oauth2/authorize",
            json!({ "auth": auth, "collectionId": collection_id, "environmentId": environment_id,
                    "redirectUri": redirect_uri, "state": state, "codeVerifier": code_verifier }),
        )?;
        Ok(u.url)
    }

    /// OAuth 2.0 authorization code: trades the code for tokens on the server.
    pub fn oauth2_token(
        &self,
        auth: &crate::local::Auth,
        collection_id: &str,
        environment_id: &str,
        redirect_uri: &str,
        code_verifier: &str,
        code: &str,
    ) -> Result<crate::oauth::TokenSet> {
        self.post(
            "/api/oauth2/token",
            json!({ "auth": auth, "collectionId": collection_id, "environmentId": environment_id,
                    "redirectUri": redirect_uri, "codeVerifier": code_verifier, "code": code }),
        )
    }

    pub fn environments(&self) -> Result<Environments> {
        self.get("/api/environments")
    }

    pub fn mocks(&self) -> Result<Vec<Mock>> {
        // "Calls today" follows this computer's day, not the server's.
        let tz = jiff::tz::TimeZone::system()
            .iana_name()
            .unwrap_or("UTC")
            .to_string();
        self.get(&format!("/api/mocks?tz={}", tz.replace('/', "%2F")))
    }

    /// Ends this desktop session on the server.
    /// Whether the chat is on here. A server from before it has no such page: that is off, too.
    pub fn ask_info(&self) -> Result<AskInfo> {
        let res = self
            .request_builder(reqwest::Method::GET, "/api/ask")
            .send()
            .map_err(connect_error)?;
        if res.status().is_client_error() && res.status() != reqwest::StatusCode::UNAUTHORIZED {
            return Ok(AskInfo::default());
        }
        Self::read(res)
    }

    /// Asks the organization's chat; what happens arrives on `tx`, the end or the failure last.
    /// Dropping the other end stops the answer.
    pub async fn ask(self, body: Value, tx: tokio::sync::mpsc::UnboundedSender<Event>) {
        let end = tokio::select! {
            r = self.ask_events(&body, &tx) => r,
            _ = tx.closed() => return,
        };
        let _ = tx.send(match end {
            Ok(last) => last,
            Err(_) => fail(
                "network",
                "The server can't be reached. Check your connection.",
            ),
        });
    }

    async fn ask_events(
        &self,
        body: &Value,
        tx: &tokio::sync::mpsc::UnboundedSender<Event>,
    ) -> Result<Event> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("Requara-Desktop/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            // The server sends a sign of life every 15 s.
            .read_timeout(Duration::from_secs(60))
            .build()?;
        let mut rb = http.post(format!("{}/api/ask", self.base)).json(body);
        if let Some(t) = &self.token {
            rb = rb.bearer_auth(t);
        }
        let mut res = rb.send().await?;
        let status = res.status();
        if !status.is_success() {
            let v: Value = serde_json::from_slice(&res.bytes().await?).unwrap_or_default();
            let message = v["error"]
                .as_str()
                .map_or(status.to_string(), str::to_string);
            let code = v["code"].as_str().unwrap_or_default();
            let status = status.as_u16().to_string();
            return Ok(fail(if code.is_empty() { &status } else { code }, &message));
        }
        let mut rest: Vec<u8> = vec![];
        while let Some(chunk) = res.chunk().await? {
            rest.extend_from_slice(&chunk);
            while let Some(end) = rest.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = rest.drain(..=end).collect();
                // Comments (the signs of life) and events of a newer server are passed over.
                let event = line
                    .strip_prefix(b"data:")
                    .and_then(|l| serde_json::from_slice::<Event>(l).ok());
                match event {
                    Some(e @ (Event::Done { .. } | Event::Error { .. })) => return Ok(e),
                    Some(e) => {
                        let _ = tx.send(e);
                    }
                    None => {}
                }
            }
        }
        Ok(fail(
            "cut_off",
            "The answer was cut off. Check your connection.",
        ))
    }

    /// Applies one change that the chat showed.
    pub fn ask_apply(&self, change: &AskChange) -> Result<Applied, crate::ask::NotDone> {
        use crate::ask::NotDone;
        let res = self
            .request_builder(reqwest::Method::POST, "/api/ask/apply")
            .json(&json!({ "tool": change.tool, "args": change.args, "stamp": change.stamp }))
            .send()
            .map_err(|_| NotDone::Unsure)?;
        let status = res.status();
        let bytes = res.bytes().map_err(|_| NotDone::Unsure)?;
        if status.is_success() {
            return serde_json::from_slice(&bytes).map_err(|_| NotDone::Unsure);
        }
        if status == reqwest::StatusCode::CONFLICT {
            return Err(NotDone::OutOfDate);
        }
        let v: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        Err(NotDone::Refused {
            message: v["error"]
                .as_str()
                .map_or(status.to_string(), str::to_string),
            again: status != reqwest::StatusCode::FORBIDDEN,
        })
    }

    pub fn logout(&self) -> Result<()> {
        let _: Value = self.post("/auth/logout", json!({}))?;
        Ok(())
    }
}

/// The session token is no longer valid; the app should ask to sign in again.
#[derive(Debug)]
pub struct Unauthorized(pub String);

impl std::fmt::Display for Unauthorized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unauthorized {}

pub fn is_unauthorized(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Unauthorized>().is_some()
}

/// The server answered 409: what was asked clashes with something that is
/// there now (e.g. a rename onto a name someone else has since taken).
#[derive(Debug)]
pub struct Conflict(pub String);

impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Conflict {}

pub fn is_conflict(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Conflict>().is_some()
}

fn fail(code: &str, message: &str) -> Event {
    Event::Error {
        code: code.into(),
        message: message.into(),
    }
}

fn connect_error(e: reqwest::Error) -> anyhow::Error {
    if e.is_connect() || e.is_timeout() {
        // The server's address, not reqwest's text with the whole URL and query (#1041).
        let at = e
            .url()
            .and_then(|u| {
                let host = u.host_str()?;
                Some(match u.port() {
                    Some(port) => format!(" at {host}:{port}"),
                    None => format!(" at {host}"),
                })
            })
            .unwrap_or_default();
        anyhow!("Can't reach the Requara server{at}. Check the server address and your network.")
    } else {
        anyhow!(e)
    }
}

fn encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Reply, TestServer};

    #[test]
    fn a_stream_line_is_a_mock_call_and_other_lines_are_not() {
        let line = r#"data: {"type":"mock_call","data":{"id":"c1","method":"GET","path":"/pets","status":200,"mockName":"Pets sandbox","createdAt":"2026-12-11T10:00:00Z"}}"#;
        let call = parse_mock_event(line).expect("a mock call");
        assert_eq!(call.path, "/pets");
        assert_eq!(call.mock_name, "Pets sandbox");
        assert_eq!(call.status, 200);
        assert!(parse_mock_event(": ping").is_none());
        assert!(parse_mock_event("").is_none());
        assert!(parse_mock_event(r#"data: {"type":"other","data":{}}"#).is_none());
        assert!(parse_mock_event("data: not json").is_none());
    }

    fn version(api: u32) -> ServerVersion {
        ServerVersion {
            version: "9.9.9".into(),
            api,
        }
    }

    #[test]
    fn a_supported_api_level_is_accepted() {
        for api in SUPPORTED_API {
            assert!(check_supported(&version(api)).is_ok(), "api {api}");
        }
    }

    #[test]
    fn a_newer_server_is_refused_and_says_to_update_the_app() {
        let e = check_supported(&version(SUPPORTED_API.end() + 1)).unwrap_err();
        assert_eq!(
            e.to_string(),
            format!(
                "This server runs Requara 9.9.9 (API v{}), which this app doesn't support. Update the Requara app.",
                SUPPORTED_API.end() + 1
            )
        );
        assert!(check_supported(&version(u32::MAX)).is_err());
    }

    #[test]
    fn an_older_server_is_refused_and_says_to_upgrade_the_server() {
        let below = SUPPORTED_API.start() - 1;
        let e = check_supported(&version(below)).unwrap_err();
        assert_eq!(
            e.to_string(),
            format!(
                "This server runs Requara 9.9.9 (API v{below}), which this app doesn't support. Ask your admin to upgrade the server."
            )
        );
    }

    #[test]
    fn the_version_is_read_from_the_server_and_checked() {
        for (api, ok) in [(1, true), (2, false), (0, false)] {
            let server = TestServer::start(move |_| {
                Reply::json(
                    200,
                    &format!(r#"{{"version":"0.4.0","api":{api},"commit":"abc"}}"#),
                )
            });
            let v = Client::new(&server.url, None).unwrap().version().unwrap();
            assert_eq!((v.version.as_str(), v.api), ("0.4.0", api));
            assert_eq!(check_supported(&v).is_ok(), ok, "api {api}");
            let seen = server.seen();
            assert_eq!(
                (seen.method.as_str(), seen.target.as_str()),
                ("GET", "/api/version")
            );
            // Not signed in yet: no token goes out.
            assert_eq!(seen.header("authorization"), None);
        }
    }

    #[test]
    fn calls_carry_the_session_token_and_say_who_is_calling() {
        let server = TestServer::start(|_| Reply::json(200, "[]"));
        let c = Client::new(&format!("{}/", server.url), Some("tok-123".into())).unwrap();
        assert_eq!(c.base(), server.url);
        assert!(c.workspaces().unwrap().is_empty());
        let seen = server.seen();
        assert_eq!(seen.target, "/api/workspaces");
        assert_eq!(seen.header("authorization"), Some("Bearer tok-123"));
        assert_eq!(
            seen.header("user-agent"),
            Some(concat!("Requara-Desktop/", env!("CARGO_PKG_VERSION")))
        );
    }

    #[test]
    fn picking_a_workspace_is_saved_on_the_server_with_the_token() {
        // The workspace isn't sent on each call: the server keeps it per person.
        let server = TestServer::start(|_| Reply::json(204, ""));
        let c = Client::new(&server.url, Some("tok".into())).unwrap();
        c.set_workspace("ws-2").unwrap();
        let seen = server.seen();
        assert_eq!(
            (seen.method.as_str(), seen.target.as_str()),
            ("PATCH", "/api/me/preferences")
        );
        assert_eq!(seen.header("authorization"), Some("Bearer tok"));
        assert_eq!(seen.header("content-type"), Some("application/json"));
        assert_eq!(seen.json(), json!({ "workspaceId": "ws-2" }));
    }

    #[test]
    fn a_new_workspace_is_made_on_the_server() {
        let server = TestServer::start(|_| {
            Reply::json(
                201,
                r#"{"id":"ws-9","name":"Platform team","role":"owner"}"#,
            )
        });
        let c = Client::new(&server.url, Some("tok".into())).unwrap();
        let ws = c.create_workspace("Platform team").unwrap();
        assert_eq!((ws.id.as_str(), ws.role.as_str()), ("ws-9", "owner"));
        let seen = server.seen();
        assert_eq!(
            (seen.method.as_str(), seen.target.as_str()),
            ("POST", "/api/workspaces")
        );
        assert_eq!(seen.header("authorization"), Some("Bearer tok"));
        assert_eq!(seen.json(), json!({ "name": "Platform team" }));
    }

    #[test]
    fn an_openapi_file_is_sent_as_one_multipart_file_part() {
        let server = TestServer::start(|_| {
            Reply::json(201, r#"{"id":"api-3","name":"Ledger","operations":4}"#)
        });
        let c = Client::new(&server.url, Some("tok".into())).unwrap();
        let done = c
            .import_api_file("spec.json", br#"{"openapi":"3.0.0"}"#)
            .unwrap();
        assert_eq!((done.id.as_str(), done.operations), ("api-3", 4));
        let seen = server.seen();
        assert_eq!(
            (seen.method.as_str(), seen.target.as_str()),
            ("POST", "/api/apis/import")
        );
        let ct = seen.header("content-type").unwrap();
        let boundary = ct.strip_prefix("multipart/form-data; boundary=").unwrap();
        assert!(seen.body.starts_with(&format!("--{boundary}\r\n")));
        assert!(seen.body.contains(r#"name="file"; filename="spec.json""#));
        assert!(seen.body.contains(r#"{"openapi":"3.0.0"}"#));
        assert!(seen.body.ends_with(&format!("\r\n--{boundary}--\r\n")));
    }

    #[test]
    fn an_openapi_url_is_sent_as_json() {
        let server = TestServer::start(|_| Reply::json(201, r#"{"id":"api-4"}"#));
        let c = Client::new(&server.url, Some("tok".into())).unwrap();
        assert_eq!(
            c.import_api_url("https://example.com/openapi.yaml")
                .unwrap()
                .id,
            "api-4"
        );
        assert_eq!(
            server.seen().json(),
            json!({ "url": "https://example.com/openapi.yaml" })
        );
    }

    #[test]
    fn a_file_name_cannot_end_the_multipart_headers_early() {
        let body = multipart_file("b", "file", "a\"b\\c\r\nd.json", b"{}");
        let text = String::from_utf8(body).unwrap();
        assert!(text.contains(r#"filename="a_b_c__d.json""#), "{text}");
    }

    #[test]
    fn a_new_environment_gets_the_accent_colour_like_the_web() {
        let server = TestServer::start(|_| Reply::json(201, r#"{"id":"env-7"}"#));
        let c = Client::new(&server.url, Some("tok".into())).unwrap();
        assert_eq!(c.create_environment("Check colour").unwrap(), "env-7");
        let seen = server.seen();
        assert_eq!(
            (seen.method.as_str(), seen.target.as_str()),
            ("POST", "/api/environments")
        );
        assert_eq!(
            seen.json(),
            json!({ "name": "Check colour", "color": "#3D8BFF" })
        );
    }

    #[test]
    fn a_refused_workspace_name_says_why() {
        let server = TestServer::start(|_| Reply::json(400, r#"{"error":"name is required"}"#));
        let c = Client::new(&server.url, Some("tok".into())).unwrap();
        let e = c.create_workspace(" ").unwrap_err().to_string();
        assert!(e.contains("name is required"), "{e}");
    }

    #[test]
    fn me_reads_the_workspace_and_the_banner() {
        let server = TestServer::start(|seen| match seen.target.as_str() {
            "/api/me" => Reply::json(
                200,
                r#"{"name":"Alex Chen","email":"alex@fieldline.example","canEdit":true,"workspaceId":"ws-1","memberRole":"owner","new":1}"#,
            ),
            "/api/instance" => Reply::json(
                200,
                r#"{"banner":{"message":"Maintenance at 5","level":"warning"},"allowWorkspaceCreation":true}"#,
            ),
            _ => Reply::json(404, r#"{"error":"not found"}"#),
        });
        let me = Client::new(&server.url, Some("tok".into()))
            .unwrap()
            .me()
            .unwrap();
        assert_eq!(me.name, "Alex Chen");
        assert!(me.can_edit && !me.can_publish && !me.is_admin);
        assert_eq!(me.workspace_id, "ws-1");
        assert_eq!(me.member_role, "owner");
        assert!(me.allow_workspace_creation);
        assert_eq!(me.banner.unwrap().message, "Maintenance at 5");
        for _ in 0..2 {
            assert_eq!(server.seen().header("authorization"), Some("Bearer tok"));
        }
    }

    #[test]
    fn me_works_without_a_banner_or_on_an_older_server() {
        for instance in [
            Reply::json(404, r#"{"error":"not found"}"#),
            Reply::json(200, r#"{"banner":null}"#),
            Reply::json(200, r#"{"banner":{"message":"   "}}"#),
        ] {
            let server = TestServer::start(move |seen| {
                if seen.target == "/api/me" {
                    Reply::json(200, r#"{"name":"A","email":"a@fieldline.example"}"#)
                } else {
                    Reply {
                        status: instance.status,
                        content_type: instance.content_type,
                        body: instance.body.clone(),
                        location: None,
                        challenge: None,
                    }
                }
            });
            let me = Client::new(&server.url, None).unwrap().me().unwrap();
            assert!(me.banner.is_none());
            assert!(!me.allow_workspace_creation);
            assert_eq!(me.workspace_id, "");
        }
    }

    #[test]
    fn the_code_and_verifier_are_traded_for_a_token() {
        let server = TestServer::start(|_| Reply::json(200, r#"{"token":"session-token"}"#));
        let t = Client::new(&server.url, None)
            .unwrap()
            .exchange("the-code", "the-verifier")
            .unwrap();
        assert_eq!(t.token, "session-token");
        let seen = server.seen();
        assert_eq!(
            (seen.method.as_str(), seen.target.as_str()),
            ("POST", "/auth/desktop/token")
        );
        assert_eq!(
            seen.json(),
            json!({ "code": "the-code", "verifier": "the-verifier" })
        );
        assert_eq!(seen.header("authorization"), None);
    }

    #[test]
    fn a_search_term_is_escaped() {
        let server = TestServer::start(|_| Reply::json(200, "[]"));
        let c = Client::new(&server.url, Some("t".into())).unwrap();
        c.search("list users & more/?#é").unwrap();
        assert_eq!(
            server.seen().target,
            "/api/search?q=list+users+%26+more%2F%3F%23%C3%A9"
        );
    }

    fn failing(status: u16, content_type: &'static str, body: &'static str) -> anyhow::Error {
        let server = TestServer::start(move |_| Reply {
            status,
            content_type,
            body: body.into(),
            location: None,
            challenge: None,
        });
        Client::new(&server.url, Some("t".into()))
            .unwrap()
            .workspaces()
            .unwrap_err()
    }

    #[test]
    fn the_servers_error_message_is_surfaced() {
        let e = failing(
            403,
            "application/json",
            r#"{"error":"You can't edit this workspace."}"#,
        );
        assert_eq!(e.to_string(), "You can't edit this workspace.");
        assert!(!is_unauthorized(&e));
        // problem+json
        let e = failing(
            422,
            "application/problem+json",
            r#"{"title":"Name is required","status":422}"#,
        );
        assert_eq!(e.to_string(), "Name is required");
    }

    #[test]
    fn an_error_without_a_message_names_the_status() {
        assert_eq!(
            failing(500, "text/plain", "boom").to_string(),
            "500 Internal Server Error"
        );
        assert_eq!(failing(502, "text/html", "").to_string(), "502 Bad Gateway");
        assert_eq!(
            failing(400, "application/json", r#"{"error":42}"#).to_string(),
            "400 Bad Request"
        );
    }

    #[test]
    fn an_expired_session_is_told_apart_from_other_errors() {
        let e = failing(401, "application/json", r#"{"error":"Session expired"}"#);
        assert!(is_unauthorized(&e));
        assert_eq!(e.to_string(), "Session expired");
        assert!(is_unauthorized(&failing(401, "text/plain", "")));
        assert!(!is_unauthorized(&failing(403, "text/plain", "")));
    }

    #[test]
    fn an_answer_that_is_not_the_expected_json_is_an_error() {
        let server = TestServer::start(|_| Reply::text(200, "<html>a proxy's login page</html>"));
        let e = Client::new(&server.url, None)
            .unwrap()
            .version()
            .unwrap_err();
        assert!(
            e.to_string()
                .starts_with("Unexpected response from the server:"),
            "{e}"
        );
        // The right JSON type, the wrong shape.
        let server = TestServer::start(|_| Reply::json(200, r#"{"version":"1.0.0"}"#));
        assert!(Client::new(&server.url, None).unwrap().version().is_err());
    }

    #[test]
    fn an_empty_answer_is_fine_where_nothing_is_expected() {
        let server = TestServer::start(|_| Reply::json(204, ""));
        let c = Client::new(&server.url, Some("t".into())).unwrap();
        c.logout().unwrap();
        let seen = server.seen();
        assert_eq!(
            (seen.method.as_str(), seen.target.as_str()),
            ("POST", "/auth/logout")
        );
        assert_eq!(seen.header("authorization"), Some("Bearer t"));
    }

    #[test]
    fn a_server_that_is_not_there_says_so() {
        // Port 1 is never handed out to a listener, so no parallel test can
        // be bound there: the connection is always refused.
        let e = Client::new("http://127.0.0.1:1", None)
            .unwrap()
            .version()
            .unwrap_err();
        let text = e.to_string();
        assert!(
            text == "Can't reach the Requara server at 127.0.0.1:1. Check the server address and your network.",
            "{text}"
        );
        assert!(
            text.ends_with("Check the server address and your network."),
            "{text}"
        );
        assert!(!is_unauthorized(&e));
    }

    fn doc() -> RequestDoc {
        serde_json::from_value(json!({
            "id": "r1", "name": "List users", "method": "GET",
            "url": "{{base_url}}/v1/users",
            "params": [{ "key": "limit", "value": "20", "enabled": true }],
            "headers": null, "bodyMode": "none", "body": "",
            "auth": { "type": "inherit" },
            "apiId": "a1", "settings": { "timeoutMs": 500 }
        }))
        .unwrap()
    }

    #[test]
    fn saving_a_request_sends_it_whole_and_reads_the_saved_one() {
        let server = TestServer::start(|seen| Reply::json(200, &seen.body));
        let c = Client::new(&server.url, Some("tok".into())).unwrap();
        let saved = c.save_request(&doc()).unwrap();
        assert_eq!(saved, doc());
        let seen = server.seen();
        assert_eq!(
            (seen.method.as_str(), seen.target.as_str()),
            ("PUT", "/api/requests/r1")
        );
        assert_eq!(seen.header("authorization"), Some("Bearer tok"));
        let body = seen.json();
        // Fields the desktop doesn't edit go back unchanged.
        assert_eq!(body["apiId"], "a1");
        assert_eq!(body["settings"]["timeoutMs"], 500);
        assert_eq!(body["bodyMode"], "none");
        assert_eq!(body["params"][0]["key"], "limit");
    }

    /// The server path closes the connection at once when the send is cancelled
    /// (#474, as the local path does): the server that never answers sees the
    /// client go within a second of Cancel.
    #[test]
    fn cancelling_a_server_send_closes_the_connection_at_once() {
        use std::io::Read as _;
        use std::net::TcpListener;
        use std::sync::mpsc::channel;
        use std::time::Instant;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (closed_tx, closed_rx) = channel();
        let (arrived_tx, arrived_rx) = channel();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let _ = arrived_tx.send(());
            let n = s.read(&mut buf).unwrap_or(0);
            let _ = closed_tx.send(n);
        });
        let client = Client::new(&format!("http://127.0.0.1:{port}"), None).unwrap();
        let abort = crate::local::Abort::default();
        let stop = abort.clone();
        let sender = std::thread::spawn(move || {
            client.send_cancellable(&RequestDoc::new_local("t"), None, &abort)
        });
        arrived_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the request reached the server");
        let cancelled_at = Instant::now();
        stop.cancel();
        assert_eq!(
            closed_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            0,
            "the server saw the client disconnect"
        );
        assert!(cancelled_at.elapsed() < Duration::from_secs(1));
        assert!(sender.join().unwrap().is_err());
    }

    #[test]
    fn sending_through_the_server_carries_the_draft_and_the_environment() {
        let server = TestServer::start(|_| {
            Reply::json(
                200,
                r#"{"result":{"status":200,"statusText":"OK","durationMs":12,"sizeBytes":2,
                    "headers":[{"key":"Content-Type","value":"application/json"}],"body":"{}",
                    "tests":[{"name":"is ok","pass":true}],"logs":null}}"#,
            )
        });
        let c = Client::new(&server.url, Some("tok".into())).unwrap();
        let r = c.send(&doc(), Some("env-1")).unwrap().result;
        assert_eq!(
            (r.status, r.status_text.as_str(), r.duration_ms),
            (200, "OK", 12)
        );
        assert_eq!(r.headers[0].key, "Content-Type");
        assert!(r.tests.unwrap()[0].pass);
        assert!(r.logs.is_none());
        let seen = server.seen();
        assert_eq!(
            (seen.method.as_str(), seen.target.as_str()),
            ("POST", "/api/requests/r1/send")
        );
        assert_eq!(seen.header("authorization"), Some("Bearer tok"));
        let body = seen.json();
        assert_eq!(body["environmentId"], "env-1");
        assert_eq!(body["draft"]["url"], "{{base_url}}/v1/users");
        assert_eq!(body["draft"]["params"][0]["value"], "20");

        // No environment picked.
        c.send(&doc(), None).unwrap();
        assert_eq!(server.seen().json()["environmentId"], "");
    }

    #[test]
    fn providers_and_lists_are_read() {
        let server = TestServer::start(|seen| match seen.target.as_str() {
            "/auth/providers" => Reply::json(
                200,
                r#"{"org":"Fieldline Logistics","providers":[{"id":"google","name":"Google"},{"id":"oidc","name":"Fieldline SSO"}]}"#,
            ),
            "/api/workspaces" => Reply::json(
                200,
                r#"[{"id":"ws-1","name":"Payments","role":"owner"},{"name":"Old"}]"#,
            ),
            _ => Reply::json(404, r#"{"error":"not found"}"#),
        });
        let c = Client::new(&server.url, Some("t".into())).unwrap();
        let p = c.providers().unwrap();
        assert_eq!(p.org, "Fieldline Logistics");
        assert_eq!(p.providers[1].id, "oidc");
        let w = c.workspaces().unwrap();
        assert_eq!((w[0].id.as_str(), w[0].role.as_str()), ("ws-1", "owner"));
        assert_eq!((w[1].id.as_str(), w[1].name.as_str()), ("", "Old"));
        assert_eq!(c.request("nope").unwrap_err().to_string(), "not found");
    }

    #[test]
    fn importing_posts_what_the_web_posts_and_reads_the_result() {
        let server =
            TestServer::start(|_| Reply::json(201, r#"{"id":"c9","name":"Orders","requests":3}"#));
        let c = Client::new(&server.url, Some("tok".into())).unwrap();
        let body = serde_json::json!({"format": "postman", "data": "{}", "collectionId": null});
        let done = c.import_collection(body.clone()).unwrap();
        assert_eq!(done.id.as_deref(), Some("c9"));
        assert_eq!((done.name.as_str(), done.requests), ("Orders", Some(3)));
        let seen = server.seen();
        assert_eq!(
            (seen.method.as_str(), seen.target.as_str()),
            ("POST", "/api/collections/import")
        );
        assert_eq!(seen.json(), body);
    }

    #[test]
    fn a_curl_import_names_the_new_request() {
        let server =
            TestServer::start(|_| Reply::json(201, r#"{"requestId":"r7","name":"orders"}"#));
        let c = Client::new(&server.url, None).unwrap();
        let done = c
            .import_collection(
                serde_json::json!({"format": "curl", "data": "curl https://x.test/orders"}),
            )
            .unwrap();
        assert_eq!(done.request_id.as_deref(), Some("r7"));
        assert!(done.id.is_none());
    }

    #[test]
    fn a_bad_import_shows_the_servers_reason() {
        let server =
            TestServer::start(|_| Reply::json(400, r#"{"error":"not a Postman collection"}"#));
        let c = Client::new(&server.url, None).unwrap();
        let err = c
            .import_collection(serde_json::json!({"format": "postman", "data": "nope"}))
            .unwrap_err();
        assert_eq!(format!("{err}"), "not a Postman collection");
    }

    #[test]
    fn exporting_asks_for_the_format_and_returns_the_file() {
        let server = TestServer::start(|seen| Reply::text(200, &seen.target));
        let c = Client::new(&server.url, None).unwrap();
        assert_eq!(
            c.export_collection("c1", false).unwrap().0,
            b"/api/collections/c1/export"
        );
        assert_eq!(
            c.export_collection("c1", true).unwrap().0,
            b"/api/collections/c1/export?format=files"
        );
        let failing =
            TestServer::start(|_| Reply::json(404, r#"{"error":"Collection not found"}"#));
        let c = Client::new(&failing.url, None).unwrap();
        assert_eq!(
            format!("{}", c.export_collection("x", false).unwrap_err()),
            "Collection not found"
        );
    }

    #[test]
    fn import_export_import_round_trips() {
        // A server that keeps what was imported and exports it back unchanged.
        let kept = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let k = kept.clone();
        let server = TestServer::start(move |seen| {
            if seen.method == "POST" {
                let data = seen.json()["data"].as_str().unwrap_or_default().to_string();
                *k.lock().unwrap() = data;
                Reply::json(201, r#"{"id":"c1","name":"Orders","requests":1}"#)
            } else {
                Reply::json(200, &k.lock().unwrap())
            }
        });
        let c = Client::new(&server.url, None).unwrap();
        let postman = r#"{"info":{"name":"Orders","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},"item":[{"name":"List","request":{"method":"GET","url":"https://x.test/orders"}}]}"#;
        c.import_collection(serde_json::json!({"format": "postman", "data": postman}))
            .unwrap();
        let exported = String::from_utf8(c.export_collection("c1", false).unwrap().0).unwrap();
        assert_eq!(exported, postman);
        c.import_collection(serde_json::json!({"format": "postman", "data": exported}))
            .unwrap();
        let posts: Vec<_> = server
            .drain()
            .into_iter()
            .filter(|s| s.method == "POST")
            .collect();
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[0].json()["data"], posts[1].json()["data"]);
    }
}
