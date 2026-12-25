//! Saved requests, the sidebar tree and search: the routes of internal/api/requests.go that need
//! no runner (getRequest, createRequest, updateRequest, deleteRequest, and collections, which
//! routes/collections.rs mounts next to createCollection), and search from account.go. Sending
//! is ported with the runner (#784).

use std::collections::HashMap;
use std::sync::Arc;

use axum::{
    Router,
    http::StatusCode,
    response::Response,
    routing::{MethodFilter, on},
};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sqlx::{PgConnection, Row, postgres::PgRow};

use super::{
    AppState,
    call::{Call, no_content, only},
    go_time, versions,
};
use crate::call_handler;
use crate::core::model::{Auth, FormField, Kv, RequestFile, RequestSettings};
use crate::http::{
    body::decode_json,
    errors::{go_json_string, http_error, server_error, write_json},
};
use crate::runner;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/requests",
            only(
                on(MethodFilter::POST, call_handler!(create_request)),
                &["POST"],
            ),
        )
        .route(
            "/api/requests/{id}",
            only(
                on(MethodFilter::GET, call_handler!(get_request))
                    .on(MethodFilter::PUT, call_handler!(update_request))
                    .on(MethodFilter::DELETE, call_handler!(delete_request)),
                &["DELETE", "GET", "PUT"],
            ),
        )
        .route(
            "/api/search",
            only(on(MethodFilter::GET, call_handler!(search)), &["GET"]),
        )
}

/// Reads a time.Time field of a body and drops it: no handler uses one, but Go refuses the body
/// when it is not an RFC 3339 time.
pub(super) fn body_time<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    use serde::de::Error;
    match serde_json::Value::deserialize(d)? {
        serde_json::Value::Null => {}
        serde_json::Value::String(s) => check_go_time(&s).map_err(D::Error::custom)?,
        _ => {
            return Err(D::Error::custom(
                "Time.UnmarshalJSON: input is not a JSON string",
            ));
        }
    }
    Ok(String::new())
}

/// Go's time.Parse(time.RFC3339, s): its error, word for word, or nothing.
fn check_go_time(s: &str) -> Result<(), String> {
    let quoted = go_json_string(s);
    let bad = |rest: &str, elem: &str| {
        let rest = go_json_string(rest);
        format!(
            r#"parsing time {quoted} as "2006-01-02T15:04:05Z07:00": cannot parse {rest} as "{elem}""#
        )
    };
    let range = |what: &str| format!("parsing time {quoted}: {what} out of range");
    let digits = |t: &str, n: usize| -> Option<u32> {
        let d = t.get(..n)?;
        if d.bytes().all(|b| b.is_ascii_digit()) {
            d.parse().ok()
        } else {
            None
        }
    };
    let mut t = s;
    let year = digits(t, 4).ok_or_else(|| bad(t, "2006"))?;
    t = &t[4..];
    let mut vals = [0u32; 5];
    // Each element: what stands before it, its layout, the lowest and highest value, its name.
    let parts = [
        ("-", "01", 1, 12, "month"),
        ("-", "02", 0, u32::MAX, "day"),
        ("T", "15", 0, 23, "hour"),
        (":", "04", 0, 59, "minute"),
        (":", "05", 0, 59, "second"),
    ];
    for (i, (before, elem, min, max, name)) in parts.into_iter().enumerate() {
        t = t.strip_prefix(before).ok_or_else(|| bad(t, before))?;
        // Only the hour may have one digit.
        let (v, n) = match (digits(t, 2), digits(t, 1)) {
            (Some(v), _) => (v, 2),
            (None, Some(v)) if name == "hour" => (v, 1),
            _ => return Err(bad(t, elem)),
        };
        if v < min || v > max {
            return Err(range(name));
        }
        vals[i] = v;
        t = &t[n..];
    }
    // A fraction of any length, after a point or a comma.
    if let Some(f) = t.strip_prefix(['.', ',']) {
        let n = f.bytes().take_while(u8::is_ascii_digit).count();
        if n > 0 {
            t = &f[n..];
        }
    }
    if let Some(rest) = t.strip_prefix('Z') {
        t = rest;
    } else {
        let b = t.as_bytes();
        let zone = b.len() >= 6
            && matches!(b[0], b'+' | b'-')
            && b[3] == b':'
            && [1, 2, 4, 5].iter().all(|&i| b[i].is_ascii_digit());
        if !zone {
            return Err(bad(t, "Z07:00"));
        }
        if digits(&t[1..], 2).is_some_and(|h| h > 24) {
            return Err(range("time zone offset hour"));
        }
        if digits(&t[4..], 2).is_some_and(|m| m > 60) {
            return Err(range("time zone offset minute"));
        }
        t = &t[6..];
    }
    if !t.is_empty() {
        return Err(format!(
            "parsing time {quoted}: extra text: {}",
            go_json_string(t)
        ));
    }
    // The day is checked against its month last.
    if chrono::NaiveDate::from_ymd_opt(year as i32, vals[0], vals[1]).is_none() {
        return Err(range("day"));
    }
    Ok(())
}

/// Go's requestDoc: a request as the API reads and writes it.
///
/// The lists, auth and files are core::model's, which import and export use too; [RequestDoc::spec]
/// gives the runner's.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestDoc {
    pub id: String,
    #[serde(rename = "apiId")]
    pub api_id: Option<String>,
    #[serde(rename = "collectionId")]
    pub collection_id: Option<String>,
    pub kind: String,
    pub folder: String,
    pub name: String,
    pub method: String,
    pub url: String,
    pub params: Vec<Kv>,
    pub headers: Vec<Kv>,
    #[serde(rename = "bodyMode")]
    pub body_mode: String,
    pub body: String,
    pub auth: Auth,
    #[serde(rename = "preScript")]
    pub pre_script: String,
    #[serde(rename = "postScript")]
    pub post_script: String,
    pub settings: RequestSettings,
    #[serde(rename = "operationKey")]
    pub operation_key: String,
    #[serde(rename = "formData")]
    pub form_data: Vec<FormField>,
    #[serde(rename = "bodyFile")]
    pub body_file: Option<RequestFile>,
    /// WebSocket: saved messages, as the text they came in (Go's json.RawMessage), so no number is
    /// rewritten. Decoding leaves it out: [decode_doc] takes it from the body itself.
    #[serde(skip_deserializing)]
    pub messages: Option<Box<RawValue>>,
    #[serde(rename = "updatedAt", deserialize_with = "body_time")]
    pub updated_at: String,
}

impl RequestDoc {
    /// The request as the runner takes it. Cookies and scopes are the caller's to fill in.
    pub fn spec(&self) -> runner::spec::Spec {
        // Auth and settings are the same Go struct on both sides, so their JSON is too.
        fn same<T: Serialize, U: serde::de::DeserializeOwned + Default>(t: &T) -> U {
            serde_json::to_value(t)
                .and_then(serde_json::from_value)
                .unwrap_or_default()
        }
        let kvs = |list: &[Kv]| {
            list.iter()
                .map(|kv| runner::spec::KV {
                    key: kv.key.clone(),
                    value: kv.value.clone(),
                    description: kv.description.clone(),
                    enabled: kv.enabled,
                })
                .collect()
        };
        runner::spec::Spec {
            method: self.method.clone(),
            url: self.url.clone(),
            params: kvs(&self.params),
            headers: kvs(&self.headers),
            body_mode: self.body_mode.clone(),
            body: self.body.clone(),
            form_data: self
                .form_data
                .iter()
                .map(|f| runner::body::FormField {
                    key: f.key.clone(),
                    value: f.value.clone(),
                    kind: f.kind.clone(),
                    file_name: f.file_name.clone(),
                    content_type: f.content_type.clone(),
                    enabled: f.enabled,
                })
                .collect(),
            body_file: self.body_file.as_ref().map(|f| runner::spec::File {
                name: f.name.clone(),
                content_type: f.content_type.clone(),
                data: f.data.clone(),
            }),
            auth: same(&self.auth),
            pre_script: self.pre_script.clone(),
            post_script: self.post_script.clone(),
            settings: same(&self.settings),
            info: crate::sandbox::types::Info {
                request_name: self.name.clone(),
                request_id: self.id.clone(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// The "messages" value of a body, as it was sent: the last key that names it, as Go picks it.
/// None when there is none, or it is null.
fn raw_messages(body: &[u8]) -> Option<Box<RawValue>> {
    struct Find;
    impl<'de> serde::de::Visitor<'de> for Find {
        type Value = Option<&'de RawValue>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an object")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut m: A,
        ) -> Result<Self::Value, A::Error> {
            let mut found = None;
            while let Some((k, v)) = m.next_entry::<String, &RawValue>()? {
                if k.eq_ignore_ascii_case("messages") {
                    found = Some(v);
                }
            }
            Ok(found)
        }
    }
    use serde::Deserializer;
    serde_json::Deserializer::from_slice(body)
        .deserialize_map(Find)
        .ok()
        .flatten()
        .filter(|v| v.get() != "null")
        .map(ToOwned::to_owned)
}

/// A request's body, decoded as Go fills its requestDoc.
pub(super) fn decode_doc(body: &[u8]) -> Result<RequestDoc, Response> {
    let mut d: RequestDoc =
        decode_json(body, MAX_REQUEST_BODY).map_err(|(s, m)| http_error(s, &m))?;
    d.messages = raw_messages(body);
    Ok(d)
}

/// JSON without the spaces between its tokens, as json.Marshal writes a RawMessage (Postgres
/// puts one after each comma and colon).
fn compact(json: &str) -> String {
    let (mut out, mut string, mut escaped) = (String::with_capacity(json.len()), false, false);
    for c in json.chars() {
        if string {
            string = escaped || c != '"';
            escaped = !escaped && c == '\\';
        } else if c.is_ascii_whitespace() {
            continue;
        } else {
            string = c == '"';
        }
        out.push(c);
    }
    out
}

/// Go's requestCols, as text so that sqlx needs no jsonb or uuid types.
pub const REQUEST_COLS: &str = "id::text AS id, api_id::text AS api_id, collection_id::text AS collection_id, kind, folder, name, method, url,
    params::text AS params, headers::text AS headers, body_mode, body, auth::text AS auth, pre_script, post_script,
    settings::text AS settings, operation_key, form_data::text AS form_data, body_file::text AS body_file,
    messages::text AS messages,
    to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') AS updated";

/// Go's scanRequest.
pub fn scan_request(r: &PgRow) -> Result<RequestDoc, sqlx::Error> {
    let s = |c: &str| r.try_get::<String, _>(c);
    let body_file: String = s("body_file")?;
    let mut d = RequestDoc {
        id: s("id")?,
        api_id: r.try_get("api_id")?,
        collection_id: r.try_get("collection_id")?,
        kind: s("kind")?,
        folder: s("folder")?,
        name: s("name")?,
        method: s("method")?,
        url: s("url")?,
        body_mode: s("body_mode")?,
        body: s("body")?,
        pre_script: s("pre_script")?,
        post_script: s("post_script")?,
        operation_key: s("operation_key")?,
        updated_at: go_time(&s("updated")?),
        params: serde_json::from_str(&s("params")?).unwrap_or_default(),
        headers: serde_json::from_str(&s("headers")?).unwrap_or_default(),
        auth: serde_json::from_str(&s("auth")?).unwrap_or_default(),
        settings: serde_json::from_str(&s("settings")?).unwrap_or_default(),
        form_data: serde_json::from_str(&s("form_data")?).unwrap_or_default(),
        messages: RawValue::from_string(compact(&s("messages")?)).ok(),
        ..Default::default()
    };
    if body_file != "{}" {
        d.body_file = serde_json::from_str(&body_file).unwrap_or_default();
    }
    Ok(d)
}

pub async fn load_request(
    pool: &sqlx::PgPool,
    ws: &str,
    id: &str,
) -> Result<Option<RequestDoc>, sqlx::Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {REQUEST_COLS} FROM requests WHERE workspace_id=$1::uuid AND id::text=$2"
    )))
    .bind(ws)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(scan_request).transpose()
}

/// Go's marshalRequest and marshalExtras: the JSON stored for the request's lists.
pub struct Stored {
    pub params: String,
    pub headers: String,
    pub auth: String,
    pub settings: String,
    pub form_data: String,
    pub body_file: String,
    pub messages: String,
}

pub fn marshal(d: &RequestDoc) -> Stored {
    fn json<T: Serialize>(v: &T) -> String {
        serde_json::to_string(v).unwrap_or_default()
    }
    Stored {
        params: json(&d.params),
        headers: json(&d.headers),
        auth: json(&d.auth),
        settings: json(&d.settings),
        form_data: json(&d.form_data),
        body_file: d.body_file.as_ref().map_or("{}".into(), json),
        messages: d
            .messages
            .as_ref()
            .map_or("[]".into(), |m| m.get().to_string()),
    }
}

/// Go's strings.ToUpper: each character on its own, so "ß" stays.
fn go_upper(s: &str) -> String {
    s.chars()
        .map(|c| {
            let mut up = c.to_uppercase();
            match (up.next(), up.next()) {
                (Some(u), None) => u,
                _ => c,
            }
        })
        .collect()
}

/// Go's maxRequestBody and maxRequestFile.
pub const MAX_REQUEST_BODY: usize = 16 << 20;
const MAX_REQUEST_FILE: usize = 10 << 20;
pub const FILES_TOO_BIG: &str = "Files in a request can be up to 10 MB in total";

/// Go's base64Bytes: the bytes s decodes to, with or without padding.
fn base64_bytes(s: &str) -> usize {
    let mut n = (s.len() / 4 * 3) as isize;
    let rest = s.len() % 4;
    if rest > 0 {
        n += (rest * 3 / 4) as isize;
    } else if s.ends_with("==") {
        n -= 2;
    } else if s.ends_with('=') {
        n -= 1;
    }
    n.max(0) as usize
}

/// Go's requestTooBig: the bytes of the files, not their base64 length.
pub fn request_too_big(d: &RequestDoc) -> bool {
    let mut n: usize = d.form_data.iter().map(|f| base64_bytes(&f.value)).sum();
    if let Some(f) = &d.body_file {
        n += base64_bytes(&f.data);
    }
    n > MAX_REQUEST_FILE
}

pub async fn api_in_workspace(pool: &sqlx::PgPool, ws: &str, id: &str) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT true FROM apis WHERE workspace_id=$1::uuid AND id::text=$2",
    )
    .bind(ws)
    .bind(id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .unwrap_or(false)
}

pub async fn collection_in_workspace(pool: &sqlx::PgPool, ws: &str, id: &str) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT true FROM collections WHERE workspace_id=$1::uuid AND id::text=$2 AND api_id IS NULL",
    )
    .bind(ws)
    .bind(id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .unwrap_or(false)
}

/// Go's majorVersion.
fn major_version(v: &str) -> String {
    let v = v.strip_prefix('v').unwrap_or(v);
    let v = match v.find('.') {
        Some(i) if i > 0 => &v[..i],
        _ => v,
    };
    if v.is_empty() {
        String::new()
    } else {
        format!("v{v}")
    }
}

#[derive(Serialize)]
struct TreeReq {
    id: String,
    name: String,
    method: String,
    #[serde(rename = "operationKey")]
    operation_key: String,
    /// Only with ?urls=1: the sidebar doesn't show it.
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
}

#[derive(Serialize)]
struct TreeFolder {
    name: String,
    requests: Vec<TreeReq>,
}

#[derive(Serialize)]
struct TreeColl {
    id: String,
    kind: String,
    name: String,
    version: String,
    status: String,
    folders: Vec<TreeFolder>,
}

fn put(c: &mut TreeColl, folder: &str, r: TreeReq) {
    let i = match c.folders.iter().position(|f| f.name == folder) {
        Some(i) => i,
        None => {
            c.folders.push(TreeFolder {
                name: folder.to_string(),
                requests: vec![],
            });
            c.folders.len() - 1
        }
    };
    c.folders[i].requests.push(r);
}

/// The sidebar tree: APIs, then collections, then Scratch.
pub(super) async fn collections(c: Call) -> Response {
    match tree(&c).await {
        Ok(out) => write_json(StatusCode::OK, &out),
        Err(e) => server_error(&e),
    }
}

async fn tree(c: &Call) -> Result<Vec<TreeColl>, sqlx::Error> {
    let pool = &c.s.pool;
    let ws = c.ws();
    let urls = c.q("urls") == "1";
    let mut out: Vec<TreeColl> = vec![];
    let mut by_id: HashMap<String, usize> = HashMap::new();
    let rows = sqlx::query(
        "SELECT a.id::text AS aid, a.name AS aname, a.current_version, a.draft_version, a.status,
                r.id::text AS rid, r.name AS rname, r.method AS rmethod, r.folder AS rfolder, r.operation_key AS rop, r.url AS rurl
         FROM apis a LEFT JOIN requests r ON r.api_id = a.id AND r.workspace_id = a.workspace_id
         WHERE a.workspace_id = $1::uuid
         ORDER BY a.status = 'deprecated', a.created_at, r.sort, r.name",
    )
    .bind(ws)
    .fetch_all(pool)
    .await?;
    for r in &rows {
        let aid: String = r.try_get("aid")?;
        let i = match by_id.get(&aid) {
            Some(&i) => i,
            None => {
                by_id.insert(aid.clone(), out.len());
                let cur: String = r.try_get("current_version")?;
                let draft: String = r.try_get("draft_version")?;
                let v = if cur.is_empty() { draft } else { cur };
                out.push(TreeColl {
                    id: aid,
                    kind: "api".into(),
                    name: r.try_get("aname")?,
                    version: major_version(&v),
                    status: r.try_get("status")?,
                    folders: vec![],
                });
                out.len() - 1
            }
        };
        let rid: Option<String> = r.try_get("rid")?;
        let Some(rid) = rid else { continue };
        let folder: String = r
            .try_get::<Option<String>, _>("rfolder")?
            .unwrap_or_default();
        put(
            &mut out[i],
            &folder,
            TreeReq {
                id: rid,
                name: r.try_get::<Option<String>, _>("rname")?.unwrap_or_default(),
                method: r
                    .try_get::<Option<String>, _>("rmethod")?
                    .unwrap_or_default(),
                operation_key: r.try_get::<Option<String>, _>("rop")?.unwrap_or_default(),
                url: r.try_get::<Option<String>, _>("rurl")?.filter(|_| urls),
            },
        );
    }
    let rows = sqlx::query(
        "SELECT c.id::text AS cid, c.name AS cname, r.id::text AS rid, r.name AS rname, r.method AS rmethod, r.folder AS rfolder, r.kind AS rkind, r.url AS rurl
         FROM collections c LEFT JOIN requests r ON r.collection_id = c.id AND r.workspace_id = c.workspace_id
         WHERE c.workspace_id = $1::uuid AND c.api_id IS NULL
         ORDER BY c.sort, c.created_at, r.sort, r.created_at",
    )
    .bind(ws)
    .fetch_all(pool)
    .await?;
    for r in &rows {
        let cid: String = r.try_get("cid")?;
        let i = match by_id.get(&cid) {
            Some(&i) => i,
            None => {
                by_id.insert(cid.clone(), out.len());
                out.push(TreeColl {
                    id: cid,
                    kind: "collection".into(),
                    name: r.try_get("cname")?,
                    version: String::new(),
                    status: "draft".into(),
                    folders: vec![],
                });
                out.len() - 1
            }
        };
        let rid: Option<String> = r.try_get("rid")?;
        let Some(rid) = rid else { continue };
        let folder: String = r
            .try_get::<Option<String>, _>("rfolder")?
            .unwrap_or_default();
        let kind: String = r.try_get::<Option<String>, _>("rkind")?.unwrap_or_default();
        let method = if kind == "websocket" {
            "WS".to_string()
        } else {
            r.try_get::<Option<String>, _>("rmethod")?
                .unwrap_or_default()
        };
        put(
            &mut out[i],
            &folder,
            TreeReq {
                id: rid,
                name: r.try_get::<Option<String>, _>("rname")?.unwrap_or_default(),
                method,
                operation_key: String::new(),
                url: r.try_get::<Option<String>, _>("rurl")?.filter(|_| urls),
            },
        );
    }
    let rows = sqlx::query(
        "SELECT id::text AS id, name, CASE WHEN kind = 'websocket' THEN 'WS' ELSE method END AS method, folder, url FROM requests
         WHERE workspace_id = $1::uuid AND api_id IS NULL AND collection_id IS NULL ORDER BY folder, sort, created_at",
    )
    .bind(ws)
    .fetch_all(pool)
    .await?;
    let mut scratch = TreeColl {
        id: "scratch".into(),
        kind: "scratch".into(),
        name: "Scratch".into(),
        version: String::new(),
        status: "draft".into(),
        folders: vec![],
    };
    for r in &rows {
        let mut folder: String = r.try_get("folder")?;
        if folder == "Scratch" {
            folder = String::new();
        }
        put(
            &mut scratch,
            &folder,
            TreeReq {
                id: r.try_get("id")?,
                name: r.try_get("name")?,
                method: r.try_get("method")?,
                operation_key: String::new(),
                url: r.try_get::<Option<String>, _>("url")?.filter(|_| urls),
            },
        );
    }
    if !scratch.folders.is_empty() {
        out.push(scratch);
    }
    Ok(out)
}

async fn get_request(c: Call) -> Response {
    match load_request(&c.s.pool, c.ws(), &c.param("id")).await {
        Ok(Some(d)) => write_json(StatusCode::OK, &d),
        Ok(None) => http_error(StatusCode::NOT_FOUND, "Request not found"),
        Err(e) => server_error(&e),
    }
}

async fn create_request(mut c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    let mut d = match c
        .bytes_limit(MAX_REQUEST_BODY)
        .await
        .and_then(|b| decode_doc(&b))
    {
        Ok(v) => v,
        Err(r) => return r,
    };
    if d.name.is_empty() {
        d.name = "Untitled request".into();
    }
    if d.method.is_empty() {
        d.method = "GET".into();
    }
    if d.body_mode.is_empty() {
        d.body_mode = "none".into();
    }
    if d.auth.kind.is_empty() {
        d.auth.kind = "inherit".into();
    }
    if d.kind != "websocket" {
        d.kind = "http".into();
    }
    if request_too_big(&d) {
        return http_error(StatusCode::PAYLOAD_TOO_LARGE, FILES_TOO_BIG);
    }
    if let Some(id) = &d.collection_id
        && !collection_in_workspace(&c.s.pool, c.ws(), id).await
    {
        return http_error(StatusCode::BAD_REQUEST, "Collection not found");
    }
    if let Some(id) = &d.api_id
        && !api_in_workspace(&c.s.pool, c.ws(), id).await
    {
        return http_error(StatusCode::BAD_REQUEST, "API not found");
    }
    let row = match c.s.pool.acquire().await {
        Ok(mut conn) => insert_request(&mut conn, c.ws(), None, &d, None).await,
        Err(e) => Err(e),
    };
    match row {
        Ok(out) => {
            c.audit_write("request.created", "request", &out.id, &out.name)
                .await;
            write_json(StatusCode::CREATED, &out)
        }
        Err(e) => server_error(&e),
    }
}

async fn update_request(mut c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    let d = match c
        .bytes_limit(MAX_REQUEST_BODY)
        .await
        .and_then(|b| decode_doc(&b))
    {
        Ok(v) => v,
        Err(r) => return r,
    };
    if request_too_big(&d) {
        return http_error(StatusCode::PAYLOAD_TOO_LARGE, FILES_TOO_BIG);
    }
    match save(&c, &c.param("id"), &d).await {
        Ok(None) => http_error(StatusCode::NOT_FOUND, "Request not found"),
        Ok(Some(out)) => {
            c.audit_write("request.updated", "request", &out.id, &out.name)
                .await;
            write_json(StatusCode::OK, &out)
        }
        Err(e) => server_error(&e),
    }
}

/// Writes a request and keeps its version, in one transaction. None when there is no such
/// request.
async fn save(c: &Call, id: &str, d: &RequestDoc) -> Result<Option<RequestDoc>, sqlx::Error> {
    // A version must hold no secret: when the workspace's can't be read, the save goes on and
    // keeps none.
    let masker = match versions::masker(&c.s, c.ws()).await {
        Ok(m) => Some(m),
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "version history: read the secrets to hide");
            None
        }
    };
    let mut tx = c.s.pool.begin().await?;
    let old = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {REQUEST_COLS} FROM requests WHERE workspace_id=$1::uuid AND id::text=$2 FOR UPDATE"
    )))
    .bind(c.ws())
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(old) = old.as_ref().map(scan_request).transpose()? else {
        return Ok(None);
    };
    let out = write_request(&mut tx, c.ws(), &old.id, d).await?;
    if let (Some(out), Some(masker)) = (&out, &masker) {
        versions::keep(&mut tx, c, masker, &old, out, "saved").await?;
    }
    tx.commit().await?;
    Ok(out)
}

/// The UPDATE of a saved request: what it holds after it.
pub(super) async fn write_request(
    conn: &mut PgConnection,
    ws: &str,
    id: &str,
    d: &RequestDoc,
) -> Result<Option<RequestDoc>, sqlx::Error> {
    let st = marshal(d);
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE requests SET name=$3, method=$4, url=$5, params=$6::jsonb, headers=$7::jsonb, body_mode=$8, body=$9, auth=$10::jsonb,
                pre_script=$11, post_script=$12, settings=$13::jsonb, form_data=$14::jsonb, body_file=$15::jsonb, messages=$16::jsonb,
                folder=COALESCE(NULLIF($17,''), folder), updated_at=now()
         WHERE workspace_id=$1::uuid AND id::text=$2 RETURNING {REQUEST_COLS}"
    )))
    .bind(ws)
    .bind(id)
    .bind(&d.name)
    .bind(go_upper(&d.method))
    .bind(&d.url)
    .bind(&st.params)
    .bind(&st.headers)
    .bind(&d.body_mode)
    .bind(&d.body)
    .bind(&st.auth)
    .bind(&d.pre_script)
    .bind(&d.post_script)
    .bind(&st.settings)
    .bind(&st.form_data)
    .bind(&st.body_file)
    .bind(&st.messages)
    .bind(&d.folder)
    .fetch_optional(conn)
    .await?;
    row.as_ref().map(scan_request).transpose()
}

/// A new request's row. An id and a place in the order are given when a deleted one comes back.
pub(super) async fn insert_request(
    conn: &mut PgConnection,
    ws: &str,
    id: Option<&str>,
    d: &RequestDoc,
    sort: Option<i32>,
) -> Result<RequestDoc, sqlx::Error> {
    let st = marshal(d);
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO requests (id, workspace_id, api_id, collection_id, kind, folder, name, method, url, params, headers, body_mode, body, auth, pre_script, post_script, settings, form_data, body_file, messages, operation_key, sort)
         VALUES (COALESCE($20::uuid, gen_random_uuid()),$1::uuid,$2::uuid,$3::uuid,$4,$5,$6,$7,$8,$9::jsonb,$10::jsonb,$11,$12,$13::jsonb,$14,$15,$16::jsonb,$17::jsonb,$18::jsonb,$19::jsonb,$21,
                 COALESCE($22::int, (SELECT max(sort) + 1 FROM requests WHERE workspace_id = $1::uuid AND collection_id IS NOT DISTINCT FROM $3::uuid AND api_id IS NOT DISTINCT FROM $2::uuid), 0))
         RETURNING {REQUEST_COLS}"
    )))
    .bind(ws)
    .bind(&d.api_id)
    .bind(&d.collection_id)
    .bind(&d.kind)
    .bind(&d.folder)
    .bind(&d.name)
    .bind(go_upper(&d.method))
    .bind(&d.url)
    .bind(&st.params)
    .bind(&st.headers)
    .bind(&d.body_mode)
    .bind(&d.body)
    .bind(&st.auth)
    .bind(&d.pre_script)
    .bind(&d.post_script)
    .bind(&st.settings)
    .bind(&st.form_data)
    .bind(&st.body_file)
    .bind(&st.messages)
    .bind(id)
    // Only a request that comes back keeps the operation it was made for.
    .bind(if id.is_some() { d.operation_key.as_str() } else { "" })
    .bind(sort)
    .fetch_one(conn)
    .await?;
    scan_request(&row)
}

async fn delete_request(c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    let id = c.param("id");
    match versions::delete_request(&c, &id).await {
        Ok(deleted) => {
            if let Some(name) = deleted {
                c.audit_write("request.deleted", "request", &id, &name)
                    .await;
            }
            no_content()
        }
        Err(e) => server_error(&e),
    }
}

#[derive(Serialize)]
struct Hit {
    kind: String,
    id: String,
    title: String,
    meta: String,
    method: String,
}

/// Requests and APIs whose name (or URL) holds ?q=.
async fn search(c: Call) -> Response {
    let rows = sqlx::query(
        "(SELECT 'request', r.id::text, r.name, COALESCE(a.name,''), r.method
            FROM requests r LEFT JOIN apis a ON a.id = r.api_id
           WHERE r.workspace_id=$1::uuid AND (r.name ILIKE $2 OR r.url ILIKE $2) ORDER BY r.name LIMIT 8)
         UNION ALL
         (SELECT 'api', id::text, name, status, '' FROM apis WHERE workspace_id=$1::uuid AND name ILIKE $2 ORDER BY name LIMIT 5)",
    )
    .bind(c.ws())
    .bind(format!("%{}%", c.q("q").trim()))
    .fetch_all(&c.s.pool)
    .await;
    let hits = rows.and_then(|rows| {
        rows.iter()
            .map(|r| {
                Ok(Hit {
                    kind: r.try_get(0)?,
                    id: r.try_get(1)?,
                    title: r.try_get(2)?,
                    meta: r.try_get(3)?,
                    method: r.try_get(4)?,
                })
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()
    });
    match hits {
        Ok(hits) => write_json(StatusCode::OK, &hits),
        Err(e) => server_error(&e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn major_versions_are_gos() {
        assert_eq!(major_version("v2.3.1"), "v2");
        assert_eq!(major_version("1.0"), "v1");
        assert_eq!(major_version(""), "");
        assert_eq!(major_version("v"), "");
    }

    /// Go's TestRequestTooBigCountsFormFieldsAndTheBodyFile.
    #[test]
    fn files_are_counted_in_bytes_with_or_without_padding() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let of = |n: usize| STANDARD.encode(vec![0u8; n]);
        for n in 0..50 {
            assert_eq!(base64_bytes(&of(n)), n);
            assert_eq!(base64_bytes(of(n).trim_end_matches('=')), n);
        }
        let file = |data: &str| RequestDoc {
            body_file: Some(RequestFile {
                data: data.into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let with = |mut d: RequestDoc, fields: &[usize]| {
            d.form_data = fields
                .iter()
                .map(|&n| FormField {
                    value: of(n),
                    ..Default::default()
                })
                .collect();
            d
        };
        let (ten, over, half) = (
            of(MAX_REQUEST_FILE),
            of(MAX_REQUEST_FILE + 1),
            MAX_REQUEST_FILE / 2,
        );
        assert_eq!(ten.len(), 13_981_016);
        for (name, doc, big) in [
            ("nothing", RequestDoc::default(), false),
            ("10 MB", file(&ten), false),
            ("10 MB, unpadded", file(ten.trim_end_matches('=')), false),
            ("one over", file(&over), true),
            ("one over, unpadded", file(over.trim_end_matches('=')), true),
            (
                "together 10 MB",
                with(file(&of(half)), &[half - 1, 1]),
                false,
            ),
            ("together over", with(file(&of(half)), &[half, 1]), true),
        ] {
            assert_eq!(request_too_big(&doc), big, "{name}");
        }
    }

    #[test]
    fn a_request_reads_and_writes_gos_json() {
        let d = decode_doc(
            br#"{"name":"a","auth":{"type":"bearer","token":"t"},"settings":{"timeoutMs":5}}"#,
        )
        .unwrap();
        let st = marshal(&d);
        assert_eq!(st.settings, r#"{"timeoutMs":5}"#);
        assert_eq!(st.messages, "[]");
        assert_eq!(st.body_file, "{}");
        assert_eq!(st.params, "[]");
    }

    #[test]
    fn messages_are_stored_as_they_were_sent() {
        let sent = r#"[{"n": 12345678901234567890123, "p": 1.10, "b": 1, "a": "x\n y"}]"#;
        let d = decode_doc(format!(r#"{{"messages":[1], "Messages" : {sent} }}"#).as_bytes());
        assert_eq!(marshal(&d.unwrap()).messages, sent);
        let d = decode_doc(br#"{"messages":[1],"messages":null}"#).unwrap();
        assert_eq!(marshal(&d).messages, "[]");
        assert_eq!(
            compact(r#"[{"a b": 1.10, "q": "x\" , \\"}, {}]"#),
            r#"[{"a b":1.10,"q":"x\" , \\"},{}]"#
        );
    }

    #[test]
    fn upper_case_is_gos() {
        assert_eq!(go_upper("patch-ß-é"), "PATCH-ß-É");
    }

    #[test]
    fn the_runner_gets_the_same_request() {
        let d = decode_doc(
            br#"{"name":"n","method":"GET","url":"u","params":[{"key":"k","value":"v","enabled":true}],
                "auth":{"type":"apikey","in":"query","clientId":"c","expiresAt":5},
                "settings":{"verifySSL":false,"encodeURL":false,"caCert":"P","timeoutMs":9},
                "formData":[{"key":"f","type":"file","fileName":"a","contentType":"t","enabled":true}],
                "bodyFile":{"name":"b","contentType":"c","data":"QQ=="}}"#,
        )
        .unwrap();
        let s = d.spec();
        assert_eq!((s.params[0].key.as_str(), s.params[0].enabled), ("k", true));
        assert_eq!(
            (
                s.auth.location.as_str(),
                s.auth.client_id.as_str(),
                s.auth.expires_at
            ),
            ("query", "c", 5)
        );
        assert!(!s.settings.verify() && !s.settings.encode() && s.settings.follow());
        assert_eq!(
            (s.settings.ca_cert.as_str(), s.settings.timeout_ms),
            ("P", 9)
        );
        assert_eq!(
            (
                s.form_data[0].file_name.as_str(),
                s.form_data[0].kind.as_str()
            ),
            ("a", "file")
        );
        assert_eq!(s.body_file.unwrap().data, "QQ==");
        assert_eq!(s.info.request_name, "n");
    }

    /// The texts are what Go's json.Unmarshal into a time.Time answers.
    #[test]
    fn a_time_is_refused_as_go_refuses_it() {
        for (s, want) in [
            ("2026-12-17T10:00:00Z", ""),
            ("2026-12-17T1:00:00Z", ""),
            ("2026-12-17T10:00:00.123456789012+05:30", ""),
            ("2026-12-17T10:00:00,5Z", ""),
            ("2024-02-29T00:00:00-24:60", ""),
            ("0000-01-01T00:00:00Z", ""),
            (
                "",
                r#"parsing time "" as "2006-01-02T15:04:05Z07:00": cannot parse "" as "2006""#,
            ),
            (
                "x",
                r#"parsing time "x" as "2006-01-02T15:04:05Z07:00": cannot parse "x" as "2006""#,
            ),
            (
                "2026",
                r#"parsing time "2026" as "2006-01-02T15:04:05Z07:00": cannot parse "" as "-""#,
            ),
            (
                "2026-1-02T00:00:00Z",
                r#"parsing time "2026-1-02T00:00:00Z" as "2006-01-02T15:04:05Z07:00": cannot parse "1-02T00:00:00Z" as "01""#,
            ),
            (
                "2026-13-01T00:00:00Z",
                r#"parsing time "2026-13-01T00:00:00Z": month out of range"#,
            ),
            (
                "2026-00-01T00:00:00Z",
                r#"parsing time "2026-00-01T00:00:00Z": month out of range"#,
            ),
            (
                "2026-02-30T00:00:00Z",
                r#"parsing time "2026-02-30T00:00:00Z": day out of range"#,
            ),
            (
                "2026-02-00T00:00:00Z",
                r#"parsing time "2026-02-00T00:00:00Z": day out of range"#,
            ),
            (
                "2026-02-40T00:00:00Z",
                r#"parsing time "2026-02-40T00:00:00Z": day out of range"#,
            ),
            (
                "2026-02-03 00:00:00Z",
                r#"parsing time "2026-02-03 00:00:00Z" as "2006-01-02T15:04:05Z07:00": cannot parse " 00:00:00Z" as "T""#,
            ),
            (
                "2026-02-03T25:00:00Z",
                r#"parsing time "2026-02-03T25:00:00Z": hour out of range"#,
            ),
            (
                "2026-02-03Tx0:00:00Z",
                r#"parsing time "2026-02-03Tx0:00:00Z" as "2006-01-02T15:04:05Z07:00": cannot parse "x0:00:00Z" as "15""#,
            ),
            (
                "2026-02-03T10:60:00Z",
                r#"parsing time "2026-02-03T10:60:00Z": minute out of range"#,
            ),
            (
                "2026-02-03T10:00:60Z",
                r#"parsing time "2026-02-03T10:00:60Z": second out of range"#,
            ),
            (
                "2026-02-03T10:00:00",
                r#"parsing time "2026-02-03T10:00:00" as "2006-01-02T15:04:05Z07:00": cannot parse "" as "Z07:00""#,
            ),
            (
                "2026-02-03T10:00:00+0530",
                r#"parsing time "2026-02-03T10:00:00+0530" as "2006-01-02T15:04:05Z07:00": cannot parse "+0530" as "Z07:00""#,
            ),
            (
                "2026-02-03T10:00:00+25:00",
                r#"parsing time "2026-02-03T10:00:00+25:00": time zone offset hour out of range"#,
            ),
            (
                "2026-02-03T10:00:00+05:61",
                r#"parsing time "2026-02-03T10:00:00+05:61": time zone offset minute out of range"#,
            ),
            (
                "2026-02-03T10:00:00Zjunk",
                r#"parsing time "2026-02-03T10:00:00Zjunk": extra text: "junk""#,
            ),
            (
                "2026-02-03T10:00:00.Z",
                r#"parsing time "2026-02-03T10:00:00.Z" as "2006-01-02T15:04:05Z07:00": cannot parse ".Z" as "Z07:00""#,
            ),
            (
                "2026-02-40T99:00:00Z",
                r#"parsing time "2026-02-40T99:00:00Z": hour out of range"#,
            ),
        ] {
            assert_eq!(check_go_time(s).err().unwrap_or_default(), want, "{s}");
        }
    }
}
