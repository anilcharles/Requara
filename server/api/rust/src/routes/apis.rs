//! The API catalog, the design editor, versions and docs (internal/api/apis.go). Lint and change
//! detection run in the Go sidecar (spec/sidecar.rs). A stored document is always in the form
//! kin-openapi writes it (spec/marshal.rs): the server compares drafts and versions as jsonb.

use std::sync::Arc;

use axum::{
    Router,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{MethodFilter, on},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool, Row};

use super::{
    AppState,
    account::can_publish,
    apis_source::source_url,
    call::{Call, entry, no_content, only},
    go_time,
    import_file::{MAX_IMPORT_FILE, UploadError, read_upload},
    slug, spec_merge,
    sync_requests::{follow_names, sync_requests},
};
use crate::{
    call_handler,
    core::{self, ChangeFlag, OperationEdit, yaml},
    http::{
        audit::AuditEntry,
        body::{BODY_CUT_SHORT, BODY_TOO_SLOW},
        errors::{http_error, server_error},
    },
    jobs::{
        args::{KIND_PUBLISHED, PublishedArgs},
        queue,
    },
    spec::{
        self, Spec, gojson, marshal,
        sidecar::{self, Change},
    },
};

pub fn routes() -> Router<Arc<AppState>> {
    let get = |h| only(h, &["GET"]);
    let post = |h| only(h, &["POST"]);
    Router::new()
        .route(
            "/api/apis",
            only(
                on(MethodFilter::GET, call_handler!(list_apis))
                    .on(MethodFilter::POST, call_handler!(create_api)),
                &["GET", "POST"],
            ),
        )
        .route(
            "/api/apis/import",
            // chi has GET /api/apis/{id} too, which a GET of this path matches.
            on(MethodFilter::POST, call_handler!(import_api)).merge(only(
                on(MethodFilter::GET, call_handler!(get_api)),
                &["GET", "POST"],
            )),
        )
        .route(
            "/api/apis/{id}",
            get(on(MethodFilter::GET, call_handler!(get_api))),
        )
        .route(
            "/api/apis/{id}/operations",
            get(on(MethodFilter::GET, call_handler!(list_operations))),
        )
        .route(
            "/api/apis/{id}/operation",
            only(
                on(MethodFilter::GET, call_handler!(get_operation))
                    .on(MethodFilter::PUT, call_handler!(update_operation)),
                &["GET", "PUT"],
            ),
        )
        .route(
            "/api/apis/{id}/lint",
            get(on(MethodFilter::GET, call_handler!(lint_api))),
        )
        .route(
            "/api/apis/{id}/changes",
            get(on(MethodFilter::GET, call_handler!(api_changes))),
        )
        .route(
            "/api/apis/{id}/publish",
            post(on(MethodFilter::POST, call_handler!(publish_api))),
        )
        .route(
            "/api/apis/{id}/discard",
            post(on(MethodFilter::POST, call_handler!(discard_api))),
        )
        .route(
            "/api/apis/{id}/docs",
            get(on(MethodFilter::GET, call_handler!(api_docs))),
        )
        .route(
            "/api/apis/{id}/spec",
            get(on(MethodFilter::GET, call_handler!(download_spec))),
        )
}

/// Go's writeJSON for values with floats in them, which serde_json writes its own way.
pub(super) fn write_json<T: Serialize>(status: StatusCode, v: &T) -> Response {
    struct GoFloats;
    impl serde_json::ser::Formatter for GoFloats {
        fn write_f64<W: ?Sized + std::io::Write>(
            &mut self,
            w: &mut W,
            f: f64,
        ) -> std::io::Result<()> {
            w.write_all(gojson::float(f).as_bytes())
        }
    }
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, GoFloats);
    if let Err(e) = v.serialize(&mut ser) {
        return server_error(&e);
    }
    // These characters only occur inside strings, where Go escapes them.
    let mut text = String::from_utf8_lossy(&out).into_owned();
    for c in ['<', '>', '&', '\u{2028}', '\u{2029}'] {
        if text.contains(c) {
            text = text.replace(c, &format!("\\u{:04x}", c as u32));
        }
    }
    text.push('\n');
    (status, [(header::CONTENT_TYPE, "application/json")], text).into_response()
}

pub(super) struct ApiRow {
    pub(super) id: String,
    workspace_id: String,
    pub(super) name: String,
    slug: String,
    description: String,
    owner: String,
    status: String,
    current_version: String,
    draft_version: String,
    pub(super) draft_spec: String,
}

async fn load_api(pool: &PgPool, ws: &str, id: &str) -> Result<Option<ApiRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id::text AS id, workspace_id::text AS ws, name, slug, description, owner, status, current_version, draft_version,
                draft_spec::text AS draft_spec
         FROM apis WHERE workspace_id=$1::uuid AND id::text=$2",
    )
    .bind(ws)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    row.map(|r| {
        Ok(ApiRow {
            id: r.try_get("id")?,
            workspace_id: r.try_get("ws")?,
            name: r.try_get("name")?,
            slug: r.try_get("slug")?,
            description: r.try_get("description")?,
            owner: r.try_get("owner")?,
            status: r.try_get("status")?,
            current_version: r.try_get("current_version")?,
            draft_version: r.try_get("draft_version")?,
            draft_spec: r.try_get("draft_spec")?,
        })
    })
    .transpose()
}

/// Go's spec.FromJSON: a stored document, which was validated when it was saved.
pub(super) fn from_json(raw: &str) -> Result<Spec, serde_json::Error> {
    let doc: Value = serde_json::from_str(raw)?;
    Ok(Spec::new(marshal::canonical(&doc)))
}

/// Go's spec.ToJSON.
pub(super) fn to_json(doc: &Spec) -> String {
    gojson::marshal(&marshal::canonical(doc.root()))
}

/// The latest published document and its version, or None if never published.
async fn published(pool: &PgPool, api_id: &str) -> anyhow::Result<Option<(Spec, String)>> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT spec::text, version FROM api_versions WHERE api_id=$1::uuid ORDER BY published_at DESC LIMIT 1",
    )
    .bind(api_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some((raw, version)) => Ok(Some((from_json(&raw)?, version))),
        None => Ok(None),
    }
}

/// Go's apiOr404: the API and its draft document, or the answer.
pub(super) async fn api_or_404(c: &Call) -> Result<(ApiRow, Spec), Response> {
    let a = match load_api(&c.s.pool, c.ws(), &c.param("id")).await {
        Ok(Some(a)) => a,
        Ok(None) => return Err(http_error(StatusCode::NOT_FOUND, "API not found")),
        Err(e) => return Err(server_error(&e)),
    };
    match from_json(&a.draft_spec) {
        Ok(doc) => Ok((a, doc)),
        Err(e) => Err(server_error(&e)),
    }
}

// ----- catalog -----

/// Go's countOps: the operations in a document's paths.
fn count_ops(raw: &str) -> usize {
    let doc: Value = serde_json::from_str(raw).unwrap_or_default();
    let paths = doc.get("paths").and_then(Value::as_object);
    paths
        .into_iter()
        .flat_map(Map::values)
        .filter_map(Value::as_object)
        .flat_map(Map::keys)
        .filter(|m| {
            matches!(
                m.to_lowercase().as_str(),
                "get" | "post" | "put" | "patch" | "delete" | "head" | "options"
            )
        })
        .count()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    id: String,
    name: String,
    description: String,
    status: String,
    version: String,
    draft_version: String,
    owner: String,
    updated_at: String,
    endpoints: usize,
    has_draft_changes: bool,
    #[serde(rename = "calls24h")]
    calls: i64,
    p95_ms: Option<f64>,
    error_rate: Option<f64>,
}

fn item(r: &sqlx::postgres::PgRow) -> Result<Item, sqlx::Error> {
    let draft_version: String = r.try_get("draft_version")?;
    let version: String = r.try_get("current_version")?;
    Ok(Item {
        id: r.try_get("id")?,
        name: r.try_get("name")?,
        description: r.try_get("description")?,
        status: r.try_get("status")?,
        version: if version.is_empty() {
            draft_version.clone()
        } else {
            version
        },
        draft_version,
        owner: r.try_get("owner")?,
        updated_at: go_time(r.try_get("updated")?),
        endpoints: count_ops(r.try_get("draft_spec")?),
        has_draft_changes: r.try_get("has_draft")?,
        calls: r.try_get("calls")?,
        p95_ms: r.try_get("p95")?,
        error_rate: r.try_get("err")?,
    })
}

async fn list_apis(c: Call) -> Response {
    let rows = sqlx::query(
        "SELECT a.id::text AS id, a.name, a.description, a.status, a.current_version, a.draft_version, a.owner,
                to_char(a.updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') AS updated, a.draft_spec::text AS draft_spec,
                a.draft_spec IS DISTINCT FROM (SELECT v.spec FROM api_versions v WHERE v.api_id=a.id ORDER BY v.published_at DESC LIMIT 1) AS has_draft,
                COALESCE(m.calls, 0) AS calls, m.p95::float8 AS p95, m.err::float8 AS err
         FROM apis a
         LEFT JOIN LATERAL (
           SELECT count(*) AS calls,
                  percentile_cont(0.95) WITHIN GROUP (ORDER BY h.duration_ms) FILTER (WHERE h.status > 0) AS p95,
                  avg(CASE WHEN h.status >= 500 OR h.status = 0 THEN 1.0 ELSE 0.0 END) AS err
           FROM history h WHERE h.api_id = a.id AND h.created_at > now() - interval '24 hours'
         ) m ON true
         WHERE a.workspace_id=$1::uuid AND ($2 = '' OR a.status = $2)
         ORDER BY a.updated_at DESC",
    )
    .bind(c.ws())
    .bind(c.q("status"))
    .fetch_all(&c.s.pool)
    .await;
    let items: Vec<Item> = match rows.and_then(|rows| rows.iter().map(item).collect()) {
        Ok(v) => v,
        Err(e) => return server_error(&e),
    };
    let (all, published, draft, deprecated): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE status='published'), count(*) FILTER (WHERE status='draft'),
                count(*) FILTER (WHERE status='deprecated')
         FROM apis WHERE workspace_id=$1::uuid",
    )
    .bind(c.ws())
    .fetch_one(&c.s.pool)
    .await
    .unwrap_or_default();
    #[derive(Serialize)]
    struct Out {
        counts: Value,
        items: Vec<Item>,
    }
    let counts =
        json!({"all": all, "deprecated": deprecated, "draft": draft, "published": published});
    write_json(StatusCode::OK, &Out { counts, items })
}

async fn get_api(c: Call) -> Response {
    let (a, doc) = match api_or_404(&c).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    // The source address may hold a token of the Git host: only editors see it.
    let source = if c.require_edit().is_ok() {
        let url = sqlx::query_scalar("SELECT source_url FROM apis WHERE id=$1::uuid")
            .bind(&a.id)
            .fetch_one(&c.s.pool)
            .await;
        match url {
            Ok(url) => url,
            Err(e) => return server_error(&e),
        }
    } else {
        String::new()
    };
    write_json(
        StatusCode::OK,
        &json!({
            "baseUrl": spec::base_url(&doc), "description": a.description, "draftVersion": a.draft_version,
            "id": a.id, "name": a.name, "owner": a.owner, "slug": a.slug, "sourceUrl": source,
            "status": a.status, "version": a.current_version,
        }),
    )
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "PascalCase")]
struct NewApi {
    name: String,
    #[serde(rename = "BaseURL")]
    base_url: String,
    version: String,
    start_from: String,
    description: String,
}

/// A blank API or one from the REST resource template.
async fn create_api(mut c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    let input: NewApi = match c.json().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let name = input.name.trim();
    if name.is_empty() {
        return http_error(StatusCode::BAD_REQUEST, "Give the API a name");
    }
    let version = core::normalize_version(&input.version);
    let mut doc = spec::blank(name, &version, input.base_url.trim());
    if !input.description.is_empty() {
        doc["info"]["description"] = json!(input.description);
    }
    if input.start_from == "template" {
        core::add_resource_template(&mut doc);
    }
    let doc = Spec::new(doc);
    match save_new_api(&c, name, &input.description, &version, &doc, None).await {
        Ok(id) => {
            c.audit_write("api.created", "api", &id, name).await;
            write_json(StatusCode::CREATED, &json!({"id": id}))
        }
        Err(e) => e.answer(),
    }
}

/// Why a new API was not saved.
enum SaveError {
    /// The document is wrong: a 400 with the reason.
    Spec(String),
    Db(sqlx::Error),
}

impl From<sqlx::Error> for SaveError {
    fn from(e: sqlx::Error) -> Self {
        SaveError::Db(e)
    }
}

impl SaveError {
    fn answer(&self) -> Response {
        match self {
            SaveError::Spec(msg) => http_error(StatusCode::BAD_REQUEST, msg),
            SaveError::Db(e) => server_error(e),
        }
    }
}

/// Saves a new API under a slug that is free in its workspace.
async fn insert_api(
    tx: &mut PgConnection,
    c: &Call,
    name: &str,
    description: &str,
    version: &str,
    doc: &Spec,
    base_url: &str,
) -> Result<String, sqlx::Error> {
    let base = slug::slug_or(name, "api");
    for _ in 0..slug::TRIES {
        let taken: Vec<String> = sqlx::query_scalar(
            "SELECT slug FROM apis WHERE workspace_id=$1::uuid AND starts_with(slug, $2)",
        )
        .bind(c.ws())
        .bind(&base)
        .fetch_all(&mut *tx)
        .await?;
        let id: Option<String> = sqlx::query_scalar(
            "INSERT INTO apis (workspace_id, name, slug, description, owner, base_url, draft_spec, draft_version)
             VALUES ($1::uuid,$2,$3,$4,$5,$6,$7::text::jsonb,$8)
             ON CONFLICT (workspace_id, slug) DO NOTHING RETURNING id::text",
        )
        .bind(c.ws())
        .bind(name)
        .bind(slug::free(&base, &taken))
        .bind(core::first_sentence(description))
        .bind(&c.p.name)
        .bind(base_url)
        .bind(to_json(doc))
        .bind(version)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(id) = id {
            return Ok(id);
        }
    }
    Err(slug::none_free(&base))
}

async fn save_new_api(
    c: &Call,
    name: &str,
    description: &str,
    version: &str,
    doc: &Spec,
    // The address the document was read from ("" for an uploaded file), when it was imported.
    imported: Option<&str>,
) -> Result<String, SaveError> {
    let doc = Spec::new(marshal::canonical(doc.root()));
    spec::validate_spec(&doc).map_err(|e| SaveError::Spec(format!("invalid OpenAPI: {e}")))?;
    let description = if description.is_empty() {
        spec::str_of(&doc.root()["info"], "description")
    } else {
        description.to_string()
    };
    let mut tx = c.s.pool.begin().await?;
    let base = spec::base_url(&doc);
    let id = insert_api(&mut tx, c, name, &description, version, &doc, &base).await?;
    sync_requests(&mut tx, c.ws(), &id, &doc, &base).await?;
    if let Some(url) = imported {
        sqlx::query("UPDATE apis SET source_url=$2, source_spec=draft_spec WHERE id=$1::uuid")
            .bind(&id)
            .bind(url)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(id)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ImportUrl {
    #[serde(rename = "URL")]
    url: String,
}

/// The file to import, uploaded (multipart "file") or fetched ({"url": "..."}), and the address
/// to keep for updates.
async fn import_data(c: &mut Call) -> Result<(Vec<u8>, String), Response> {
    const TOO_LARGE: &str = "Upload a file up to 10 MB";
    let content_type = c.headers.get(header::CONTENT_TYPE);
    let content_type = content_type
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if content_type.starts_with("multipart/") {
        return read_upload(&content_type, c.take_body())
            .await
            .map(|data| (data, String::new()))
            .map_err(|e| {
                let (status, msg) = match e {
                    UploadError::TooLarge => (StatusCode::PAYLOAD_TOO_LARGE, TOO_LARGE),
                    UploadError::CutShort => (StatusCode::BAD_REQUEST, BODY_CUT_SHORT),
                    UploadError::TooSlow => (StatusCode::REQUEST_TIMEOUT, BODY_TOO_SLOW),
                    UploadError::NotAForm => (
                        StatusCode::BAD_REQUEST,
                        "Couldn't read the upload: it is not a complete multipart form",
                    ),
                    UploadError::NoFile => (StatusCode::BAD_REQUEST, "Choose a file to import"),
                };
                http_error(status, msg)
            });
    }
    let input: ImportUrl = c.json().await?;
    let data = fetch_spec(c, input.url.trim()).await?;
    let keep = source_url(&input.url).unwrap_or("").to_string();
    Ok((data, keep))
}

/// Downloads an OpenAPI file from a public address, up to the size an upload may have.
pub(super) async fn fetch_spec(c: &Call, url: &str) -> Result<Vec<u8>, Response> {
    let fetched = c.s.services.runner.fetch(url, MAX_IMPORT_FILE as u64);
    fetched.await.map_err(|e| {
        if let Some(cause) = &e.cause {
            // The cause can name the target's addresses: log it, never answer it.
            tracing::warn!(err = %cause, "import fetch failed");
        }
        http_error(
            StatusCode::BAD_REQUEST,
            &format!("Couldn't read the spec: {}", e.msg),
        )
    })
}

async fn import_api(mut c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    let (data, url) = match import_data(&mut c).await {
        Ok(d) => d,
        Err(r) => return r,
    };
    let doc = match spec::parse(&data) {
        Ok(d) => d,
        Err(msg) => return http_error(StatusCode::BAD_REQUEST, &msg),
    };
    let info = &doc.root()["info"];
    let mut name = spec::str_of(info, "title");
    if name.is_empty() {
        name = "Imported API".into();
    }
    let version = core::normalize_version(&spec::str_of(info, "version"));
    let description = spec::str_of(info, "description");
    match save_new_api(&c, &name, &description, &version, &doc, Some(&url)).await {
        Ok(id) => {
            c.audit_write("api.imported", "api", &id, &name).await;
            let operations = spec::operations(&doc).len();
            write_json(
                StatusCode::CREATED,
                &json!({"id": id, "name": name, "operations": operations}),
            )
        }
        Err(e) => e.answer(),
    }
}

// ----- design -----

async fn list_operations(c: Call) -> Response {
    match api_or_404(&c).await {
        Ok((_, doc)) => write_json(StatusCode::OK, &spec::operations(&doc)),
        Err(r) => r,
    }
}

async fn get_operation(c: Call) -> Response {
    let (a, doc) = match api_or_404(&c).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let live = match published(&c.s.pool, &a.id).await {
        Ok(p) => p.map(|(doc, _)| doc),
        Err(e) => return server_error(&e),
    };
    match core::operation_detail(&doc, live.as_ref(), &c.q("key")) {
        // Go answers a map: its own keys are sorted, those of the structs inside are not.
        Ok(Value::Object(mut m)) => {
            m.sort_keys();
            write_json(StatusCode::OK, &m)
        }
        Ok(v) => write_json(StatusCode::OK, &v),
        Err(msg) => http_error(StatusCode::NOT_FOUND, &msg),
    }
}

async fn update_operation(mut c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    if let Err(r) = api_or_404(&c).await {
        return r;
    }
    let input: OperationEdit = match c.json().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    // The draft is one document: an edit someone else saved since it was read here stays, and
    // this one is made again on top of it.
    let mut tries = 0;
    let (a, key, names) = loop {
        let (a, mut doc) = match api_or_404(&c).await {
            Ok(v) => v,
            Err(r) => return r,
        };
        let before = doc.clone();
        let key = match core::update_operation(&mut doc, &input) {
            Ok(k) => k,
            Err(e) => {
                let status = StatusCode::from_u16(e.status).unwrap_or(StatusCode::BAD_REQUEST);
                return http_error(status, &e.msg);
            }
        };
        let saved = sqlx::query(
            "UPDATE apis SET draft_spec=$2::text::jsonb, updated_at=now()
             WHERE id=$1::uuid AND draft_spec=$3::text::jsonb",
        )
        .bind(&a.id)
        .bind(to_json(&doc))
        .bind(&a.draft_spec)
        .execute(&c.s.pool)
        .await;
        match saved {
            Ok(done) if done.rows_affected() > 0 => {
                let names = core::renamed(&before, &doc, Some((&input.key, &key)));
                break (a, key, names);
            }
            Ok(_) if tries < 20 => tries += 1,
            Ok(_) => return http_error(StatusCode::CONFLICT, DRAFT_CHANGED),
            Err(e) => return server_error(&e),
        }
    };
    if key != input.key {
        let (method, _) = spec::split_key(&key).unwrap_or_default();
        let _ = sqlx::query(
            "UPDATE requests SET operation_key=$3, method=$4 WHERE api_id=$1::uuid AND operation_key=$2",
        )
        .bind(&a.id)
        .bind(&input.key)
        .bind(&key)
        .bind(method)
        .execute(&c.s.pool)
        .await;
    }
    if let Err(e) = rename_requests(&c.s.pool, &a.id, &names).await {
        return server_error(&e);
    }
    c.audit(AuditEntry {
        details: Map::from_iter([("operation".to_string(), json!(key))]),
        ..entry(&c, "api.operation_updated", "api", &a.id, &a.name)
    })
    .await;
    write_json(StatusCode::OK, &json!({"key": key}))
}

async fn rename_requests(
    pool: &PgPool,
    api_id: &str,
    names: &[core::Renamed],
) -> Result<(), sqlx::Error> {
    if names.is_empty() {
        return Ok(());
    }
    follow_names(&mut *pool.acquire().await?, api_id, names).await
}

async fn lint_api(c: Call) -> Response {
    let (a, _) = match api_or_404(&c).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match sidecar::lint(a.draft_spec.as_bytes()).await {
        // The sidecar's report is the answer's bytes: Go's encoder wrote both.
        Ok(report) => {
            let kind = [(header::CONTENT_TYPE, "application/json")];
            (StatusCode::OK, kind, report).into_response()
        }
        Err(e) => server_error(&e),
    }
}

/// What changed in the draft since the published version.
struct Changes {
    list: Vec<Change>,
    from: String,
    next: String,
}

/// Go's changesFor and core.Changes.
async fn changes_for(pool: &PgPool, a: &ApiRow, draft: &Spec) -> anyhow::Result<Changes> {
    let Some((live, from)) = published(pool, &a.id).await? else {
        return Ok(Changes {
            list: vec![],
            from: String::new(),
            next: a.draft_version.clone(),
        });
    };
    let list = sidecar::diff(Some(live.root()), draft.root())
        .await
        .map_err(anyhow::Error::msg)?;
    // What the comparison passes over, such as a summary, is published too. It is listed, and
    // leaves the suggested version a patch.
    let places = spec_merge::unpublished(live.root(), draft.root());
    let flags: Vec<ChangeFlag> = list
        .iter()
        .map(|c| ChangeFlag {
            kind: c.kind.clone(),
            breaking: c.breaking,
        })
        .collect();
    let next = core::bump(&from, &flags);
    Ok(Changes {
        list: spec_merge::listed(list, places),
        from,
        next,
    })
}

async fn api_changes(c: Call) -> Response {
    let (a, doc) = match api_or_404(&c).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match changes_for(&c.s.pool, &a, &doc).await {
        Ok(ch) => write_json(
            StatusCode::OK,
            &json!({
                "breaking": ch.list.iter().any(|c| c.breaking), "changes": ch.list, "from": ch.from,
                "suggestedVersion": ch.next,
            }),
        ),
        Err(e) => server_error(&e),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PublishIn {
    version: String,
    notify: bool,
}

async fn publish_api(mut c: Call) -> Response {
    if !can_publish(&c.p, &c.s.publisher_groups) {
        return http_error(
            StatusCode::FORBIDDEN,
            "Publishing needs a publisher role or group from your identity provider (ask your admin), or workspace owner access",
        );
    }
    let (a, mut doc) = match api_or_404(&c).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: PublishIn = match c.json().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let changes = match changes_for(&c.s.pool, &a, &doc).await {
        Ok(ch) => ch,
        Err(e) => return server_error(&e),
    };
    let version = if input.version.trim().is_empty() {
        changes.next
    } else {
        core::normalize_version(&input.version)
    };
    let plain = version.strip_prefix('v').unwrap_or(&version);
    doc.root_mut()["info"]["version"] = json!(plain);
    match publish(&c, &a, &doc, &version, &changes.list, input.notify).await {
        Ok(Published::Done) => {}
        Ok(Published::Taken) => {
            return http_error(
                StatusCode::CONFLICT,
                &format!("{version} is already published. Pick a new version."),
            );
        }
        Ok(Published::DraftChanged) => return http_error(StatusCode::CONFLICT, DRAFT_CHANGED),
        Err(e) => return server_error(&e),
    }
    let label = format!("{} {version}", a.name);
    c.audit_write("api.published", "api", &a.id, &label).await;
    write_json(
        StatusCode::OK,
        &json!({"changes": changes.list, "version": version}),
    )
}

/// Someone else saved the draft while it was worked on here.
const DRAFT_CHANGED: &str = "The draft was edited a moment ago. Look at it and try again.";

enum Published {
    Done,
    /// The version can't be added, which Go takes to mean that it exists.
    Taken,
    /// The draft isn't the one that was read: what was added to it since would be lost.
    DraftChanged,
}

/// Saves the new version, its requests and its email job together.
async fn publish(
    c: &Call,
    a: &ApiRow,
    doc: &Spec,
    version: &str,
    changes: &[Change],
    notify: bool,
) -> anyhow::Result<Published> {
    let raw = to_json(doc);
    let mut tx = c.s.pool.begin().await?;
    let added = sqlx::query(
        "INSERT INTO api_versions (api_id, version, spec, changes, published_by, source_spec)
         VALUES ($1::uuid,$2,$3::text::jsonb,$4::text::jsonb,$5,(SELECT source_spec FROM apis WHERE id=$1::uuid))",
    )
    .bind(&a.id)
    .bind(version)
    .bind(&raw)
    .bind(serde_json::to_string(changes)?)
    .bind(&c.p.user_id)
    .execute(&mut *tx)
    .await;
    if added.is_err() {
        return Ok(Published::Taken);
    }
    let done = sqlx::query(
        "UPDATE apis SET draft_spec=$2::text::jsonb, current_version=$3, draft_version=$3,
                status = CASE WHEN status='deprecated' THEN status ELSE 'published' END, updated_at=now()
         WHERE id=$1::uuid AND draft_spec=$4::text::jsonb",
    )
    .bind(&a.id)
    .bind(&raw)
    .bind(version)
    .bind(&a.draft_spec)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(Published::DraftChanged);
    }
    sync_requests(&mut tx, &a.workspace_id, &a.id, doc, "{{base_url}}").await?;
    if notify {
        let mut lines: Vec<String> = changes.iter().map(|c| c.text.clone()).collect();
        if lines.is_empty() {
            lines.push("No API changes".into());
        }
        let args = PublishedArgs {
            workspace_id: a.workspace_id.clone(),
            api_name: a.name.clone(),
            version: version.into(),
            changes: Some(lines),
            docs_url: format!("{}/docs/{}", c.s.frontend_url, a.id),
        };
        queue::insert(&mut *tx, KIND_PUBLISHED, &args).await?;
    }
    tx.commit().await?;
    Ok(Published::Done)
}

async fn discard_api(c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    let (a, draft) = match api_or_404(&c).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let live = match published(&c.s.pool, &a.id).await {
        Ok(p) => p.map(|(doc, _)| doc),
        Err(e) => return server_error(&e),
    };
    let res = sqlx::query(
        "UPDATE apis SET draft_spec = v.spec, draft_version = v.version, source_spec = v.source_spec, updated_at = now()
         FROM (SELECT spec, version, source_spec FROM api_versions WHERE api_id=$1::uuid ORDER BY published_at DESC LIMIT 1) v
         WHERE apis.id = $1::uuid",
    )
    .bind(&a.id)
    .execute(&c.s.pool)
    .await;
    match res {
        Err(e) => server_error(&e),
        Ok(r) if r.rows_affected() == 0 => http_error(
            StatusCode::BAD_REQUEST,
            "Nothing published yet, so there's nothing to go back to",
        ),
        Ok(_) => {
            let names = live.map(|live| core::renamed(&draft, &live, None));
            if let Err(e) = rename_requests(&c.s.pool, &a.id, &names.unwrap_or_default()).await {
                return server_error(&e);
            }
            c.audit_write("api.discarded", "api", &a.id, &a.name).await;
            no_content()
        }
    }
}

// ----- docs -----

async fn api_docs(c: Call) -> Response {
    let (a, draft) = match api_or_404(&c).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let live = match published(&c.s.pool, &a.id).await {
        Ok(p) => p.filter(|_| c.q("source") != "draft"),
        Err(e) => return server_error(&e),
    };
    let is_draft = live.is_none();
    let (doc, version) = live.unwrap_or((draft, a.draft_version));
    let slug: Option<String> = sqlx::query_scalar(
        "SELECT slug FROM mock_servers WHERE api_id=$1::uuid AND enabled ORDER BY created_at LIMIT 1",
    )
    .bind(&a.id)
    .fetch_optional(&c.s.pool)
    .await
    .ok()
    .flatten();
    let mock_url = slug.map(|s| format!("{}/mock/{s}", c.s.public_url));
    write_json(
        StatusCode::OK,
        &json!({
            "baseUrl": spec::base_url(&doc), "description": spec::str_of(&doc.root()["info"], "description"),
            "draft": is_draft, "id": a.id, "mockUrl": mock_url.unwrap_or_default(), "name": a.name,
            "operations": core::doc_operations(&doc), "version": version,
        }),
    )
}

async fn download_spec(c: Call) -> Response {
    let (a, mut doc) = match api_or_404(&c).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if c.q("source") != "draft"
        && let Ok(Some((live, _))) = published(&c.s.pool, &a.id).await
    {
        doc = live;
    }
    let (kind, ext, body) = if c.q("format") == "json" {
        ("application/json", "json", to_json(&doc))
    } else {
        let text = yaml::marshal_json(&marshal::canonical(doc.root()));
        ("application/yaml", "yaml", text)
    };
    attachment(kind, &format!("{}.{ext}", a.slug), body.into_bytes())
}

/// A file to download. The name is a slug, so it needs no escaping.
pub(super) fn attachment(kind: &'static str, name: &str, body: Vec<u8>) -> Response {
    let mut res = ([(header::CONTENT_TYPE, kind)], body).into_response();
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
        res.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operations_are_counted_by_method() {
        let raw = r#"{"paths":{"/a":{"get":{},"POST":{},"parameters":[]},"/b":{"trace":{},"delete":{}}}}"#;
        assert_eq!(count_ops(raw), 3);
        assert_eq!(count_ops("{}"), 0);
    }

    #[tokio::test]
    async fn floats_and_html_are_written_as_go_writes_them() {
        let v = json!({"a": 0.00001, "b": 1e21, "c": "<a&b>", "d": 120.0});
        let body = write_json(StatusCode::OK, &v).into_body();
        let body = axum::body::to_bytes(body, 1000).await.unwrap();
        let want = "{\"a\":0.00001,\"b\":1e+21,\"c\":\"#3ca#26b#3e\",\"d\":120}\n";
        assert_eq!(body, want.replace('#', "\\u00"));
    }
}
