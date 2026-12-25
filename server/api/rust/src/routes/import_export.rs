//! Collection import and export (internal/api/collections.go): Postman, Bruno and Insomnia
//! collections, a zip of files and cURL commands. The formats themselves are in core (import/,
//! postman.rs, files.rs, curl.rs).

use std::{collections::HashSet, sync::Arc};

use axum::{
    Router,
    http::{HeaderName, HeaderValue, Method, StatusCode},
    response::Response,
    routing::{MethodFilter, on},
};
use serde::Deserialize;
use serde_json::json;
use sqlx::{AssertSqlSafe, PgConnection, Row};

use super::{
    AppState,
    apis::attachment,
    call::{Call, only},
    collections::{delete_collection, inherit, load_settings, rename_collection},
    requests::{
        FILES_TOO_BIG, REQUEST_COLS, RequestDoc, Stored, collection_in_workspace, marshal,
        request_too_big, scan_request,
    },
    slug::slugify,
};
use crate::{
    call_handler,
    core::{
        curl, files,
        import::{self, Environment, Imported},
        left_out::{Format, left_out},
        model::{Collection, Example, Request},
        postman,
    },
    http::{
        errors::{http_error, server_error, write_json},
        identify::key_allows,
    },
};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/collections/import",
            // chi has PATCH and DELETE /api/collections/{id} too, which this path matches.
            only(
                on(MethodFilter::POST, call_handler!(import_collection))
                    .on(MethodFilter::PATCH, call_handler!(rename_collection))
                    .on(MethodFilter::DELETE, call_handler!(delete_collection)),
                &["DELETE", "PATCH", "POST"],
            ),
        )
        .route(
            "/api/collections/{id}/export",
            only(
                on(MethodFilter::GET, call_handler!(export_collection)),
                &["GET"],
            ),
        )
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct ImportIn {
    /// postman (the default: a Postman, Bruno or Insomnia file, told apart by its content), files
    /// (a base64 zip from Export as files, or of a Bruno collection's folder), requara (a
    /// collection with everything its requests have, which the desktop app's move sends) or curl.
    format: String,
    data: String,
    collection_id: Option<String>,
    folder: String,
}

/// A collection file or a zip becomes a new collection, with any environments that came with
/// it; a cURL command becomes a request in collectionId (or Scratch).
async fn import_collection(mut c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    let input: ImportIn = match c.json().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let parsed = match input.format.as_str() {
        "curl" => return import_curl(&c, input).await,
        "postman" | "" => import::parse(&input.data),
        "requara" => parse_requara(&input.data).map(|collection| Imported {
            collection,
            ..Imported::default()
        }),
        "files" => decode_base64(&input.data).and_then(|zip| import::parse_zip(&zip)),
        _ => {
            return http_error(
                StatusCode::BAD_REQUEST,
                "format is postman, files, requara or curl",
            );
        }
    };
    let mut imported = match parsed {
        Ok(v) => v,
        Err(msg) => return http_error(StatusCode::BAD_REQUEST, &msg),
    };
    // The scope for importing is collections:write; environments have one of their own.
    let may_add = |scopes| key_allows(scopes, &Method::POST, "/api/environments");
    let environments = !imported.environments.is_empty();
    if environments && !c.p.key_scopes.as_deref().is_none_or(may_add) {
        imported.environments.clear();
        let why = "Environments (the API key doesn't have the environments:write scope)";
        imported.left_out.push(why.into());
    }
    let coll = &imported.collection;
    if coll.requests.iter().any(|r| request_too_big(&to_doc(r))) {
        return http_error(StatusCode::PAYLOAD_TOO_LARGE, FILES_TOO_BIG);
    }
    match save_collection(&c, coll, &imported.environments).await {
        Ok((id, environments)) => {
            c.audit_write("collection.imported", "collection", &id, &coll.name)
                .await;
            for (env, name) in &environments {
                c.audit_write("environment.created", "environment", env, name)
                    .await;
            }
            write_json(
                StatusCode::CREATED,
                &json!({
                    "id": id,
                    "name": coll.name,
                    "requests": coll.requests.len(),
                    "environments": environments.len(),
                    "leftOut": imported.left_out,
                }),
            )
        }
        Err(e) => server_error(&e),
    }
}

/// A collection as [Collection]'s JSON: unlike the other formats it leaves nothing out.
fn parse_requara(data: &str) -> Result<Collection, String> {
    let mut coll: Collection =
        serde_json::from_str(data).map_err(|e| format!("not a Requara collection: {e}"))?;
    if coll.name.is_empty() {
        coll.name = "Imported collection".into();
    }
    if coll.auth.kind.is_empty() {
        coll.auth = inherit();
    }
    for r in &mut coll.requests {
        for (field, default) in [
            (&mut r.name, "Untitled request"),
            (&mut r.method, "GET"),
            (&mut r.body_mode, "none"),
        ] {
            if field.is_empty() {
                *field = default.into();
            }
        }
    }
    Ok(coll)
}

/// An imported request as the server keeps it (its lists, auth, files and settings).
fn to_doc(req: &Request) -> RequestDoc {
    RequestDoc {
        kind: if req.is_websocket() {
            "websocket"
        } else {
            "http"
        }
        .into(),
        params: req.params.clone(),
        headers: req.headers.clone(),
        auth: req.auth.clone(),
        form_data: req.form_data.clone(),
        body_file: req.body_file.clone(),
        settings: req.settings.clone(),
        messages: serde_json::value::to_raw_value(&req.messages).ok(),
        ..Default::default()
    }
}

async fn import_curl(c: &Call, input: ImportIn) -> Response {
    let mut req = match curl::parse_curl(&input.data) {
        Ok(r) => r,
        Err(msg) => return http_error(StatusCode::BAD_REQUEST, &msg),
    };
    let collection = match input.collection_id {
        Some(id) if collection_in_workspace(&c.s.pool, c.ws(), &id).await => Some(id),
        _ => None,
    };
    req.folder = input.folder;
    if collection.is_none() && req.folder.is_empty() {
        req.folder = "Scratch".into();
    }
    let saved = async {
        let mut tx = c.s.pool.begin().await?;
        let id = insert_imported(&mut tx, c.ws(), collection.as_deref(), &req, 1000).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(id)
    };
    match saved.await {
        Ok(id) => {
            c.audit_write("request.imported", "request", &id, &req.name)
                .await;
            write_json(
                StatusCode::CREATED,
                &json!({"name": req.name, "requestId": id}),
            )
        }
        Err(e) => server_error(&e),
    }
}

/// Go's base64.StdEncoding.DecodeString: padded, line ends left out, and an error that names the
/// byte where the data stops being base64.
fn decode_base64(s: &str) -> Result<Vec<u8>, String> {
    let bad = |at: usize| Err(format!("illegal base64 data at input byte {at}"));
    let bytes = s.as_bytes();
    let line_end = |b: u8| b == b'\n' || b == b'\r';
    let skip = |mut i: usize| {
        while i < bytes.len() && line_end(bytes[i]) {
            i += 1;
        }
        i
    };
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let mut group = [0u8; 4];
    let mut n = 0;
    let mut i = 0;
    loop {
        i = skip(i);
        let Some(&b) = bytes.get(i) else {
            return if n == 0 { Ok(out) } else { bad(i - n) };
        };
        let value = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' if n >= 2 => {
                // "xx==" or "xxx=", and nothing after it.
                let mut end = i + 1;
                if n == 2 {
                    end = skip(end);
                    match bytes.get(end) {
                        None => return bad(bytes.len()),
                        Some(b'=') => end += 1,
                        Some(_) => return bad(end - 1),
                    }
                }
                end = skip(end);
                if end < bytes.len() {
                    return bad(end);
                }
                group[n..].fill(0);
                out.extend(&three(group)[..n - 1]);
                return Ok(out);
            }
            _ => return bad(i),
        };
        group[n] = value;
        n += 1;
        i += 1;
        if n == 4 {
            out.extend(three(group));
            n = 0;
        }
    }
}

/// The three bytes of four base64 digits.
fn three([a, b, c, d]: [u8; 4]) -> [u8; 3] {
    [a << 2 | b >> 4, b << 4 | c >> 2, c << 6 | d]
}

fn to_json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

/// The collection and the environments that came with it; the id of each, and each
/// environment's name, which gets a number when the workspace has it already.
async fn save_collection(
    c: &Call,
    coll: &Collection,
    environments: &[Environment],
) -> Result<(String, Vec<(String, String)>), sqlx::Error> {
    let mut tx = c.s.pool.begin().await?;
    let id: String = sqlx::query_scalar(
        "INSERT INTO collections (workspace_id, name, description, variables, auth, pre_script, post_script, sort)
         VALUES ($1::uuid,$2,$3,$4::text::jsonb,$5::text::jsonb,$6,$7, COALESCE((SELECT max(sort) + 1 FROM collections WHERE workspace_id=$1::uuid), 0)) RETURNING id::text",
    )
    .bind(c.ws())
    .bind(&coll.name)
    .bind(&coll.description)
    .bind(to_json(&coll.variables))
    .bind(to_json(&coll.auth))
    .bind(&coll.pre_script)
    .bind(&coll.post_script)
    .fetch_one(&mut *tx)
    .await?;
    for (i, req) in coll.requests.iter().enumerate() {
        insert_imported(&mut tx, c.ws(), Some(&id), req, i as i32).await?;
    }
    let mut made = Vec::new();
    for env in environments {
        made.push(insert_environment(&mut tx, c.ws(), env).await?);
    }
    tx.commit().await?;
    Ok((id, made))
}

async fn insert_environment(
    tx: &mut PgConnection,
    ws: &str,
    env: &Environment,
) -> Result<(String, String), sqlx::Error> {
    let base = env.name.trim();
    let base = if base.is_empty() { "Environment" } else { base };
    let mut number = 1;
    let (id, name) = loop {
        let name = match number {
            1 => base.to_string(),
            n => format!("{base} ({n})"),
        };
        let id: Option<String> = sqlx::query_scalar(
            "INSERT INTO environments (workspace_id, name, color, sort) VALUES ($1::uuid,$2,'#1677FF', 100) ON CONFLICT DO NOTHING RETURNING id::text",
        )
        .bind(ws)
        .bind(&name)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(id) = id {
            break (id, name);
        }
        number += 1;
    };
    // A secret has no value to encrypt: the export doesn't hold one.
    let mut seen = HashSet::new();
    for (i, v) in env.variables.iter().enumerate() {
        let key = v.key.trim();
        if key.is_empty() || !seen.insert(key) {
            continue;
        }
        sqlx::query(
            "INSERT INTO env_vars (env_id, key, value, ciphertext, kind, enabled, sort) VALUES ($1::uuid,$2,$3,'',$4,$5,$6)",
        )
        .bind(&id)
        .bind(key)
        .bind(if v.secret { "" } else { v.value.as_str() })
        .bind(if v.secret { "secret" } else { "default" })
        .bind(v.enabled)
        .bind(i as i32)
        .execute(&mut *tx)
        .await?;
    }
    Ok((id, name))
}

/// One imported request and its examples.
async fn insert_imported(
    tx: &mut PgConnection,
    ws: &str,
    collection_id: Option<&str>,
    req: &Request,
    sort: i32,
) -> Result<String, sqlx::Error> {
    let mut doc = to_doc(req);
    if doc.auth.kind.is_empty() {
        doc.auth = crate::core::model::Auth {
            kind: inherit().kind,
            ..doc.auth
        };
    }
    let Stored {
        params,
        headers,
        auth,
        settings,
        form_data,
        body_file,
        messages,
    } = marshal(&doc);
    let id: String = sqlx::query_scalar(
        "INSERT INTO requests (workspace_id, collection_id, folder, name, method, url, params, headers, body_mode, body, auth, pre_script, post_script, settings, form_data, body_file, messages, sort, kind)
         VALUES ($1::uuid,$2::uuid,$3,$4,$5,$6,$7::text::jsonb,$8::text::jsonb,$9,$10,$11::text::jsonb,$12,$13,$14::text::jsonb,$15::text::jsonb,$16::text::jsonb,$17::text::jsonb,$18,$19) RETURNING id::text",
    )
    .bind(ws)
    .bind(collection_id)
    .bind(&req.folder)
    .bind(&req.name)
    .bind(&req.method)
    .bind(&req.url)
    .bind(params)
    .bind(headers)
    .bind(&req.body_mode)
    .bind(&req.body)
    .bind(auth)
    .bind(&req.pre_script)
    .bind(&req.post_script)
    .bind(settings)
    .bind(form_data)
    .bind(body_file)
    .bind(messages)
    .bind(sort)
    .bind(&doc.kind)
    .fetch_one(&mut *tx)
    .await?;
    for ex in &req.examples {
        // The column is an int4: a status past it fails the import as pgx's refusal does in Go.
        let status = i32::try_from(ex.status).map_err(|e| sqlx::Error::Encode(Box::new(e)))?;
        sqlx::query(
            "INSERT INTO request_examples (request_id, name, status, headers, body) VALUES ($1::uuid,$2,$3,$4::text::jsonb,$5)",
        )
        .bind(&id)
        .bind(&ex.name)
        .bind(status)
        .bind(to_json(&ex.headers))
        .bind(&ex.body)
        .execute(&mut *tx)
        .await?;
    }
    Ok(id)
}

/// A request's saved responses. Go leaves out what it can't read.
async fn examples(c: &Call, request_id: &str) -> Vec<Example> {
    let rows = sqlx::query(
        "SELECT name, status, headers::text AS headers, body FROM request_examples WHERE request_id=$1::uuid ORDER BY created_at",
    )
    .bind(request_id)
    .fetch_all(&c.s.pool)
    .await
    .unwrap_or_default();
    rows.iter()
        .map(|r| Example {
            name: r.try_get("name").unwrap_or_default(),
            status: r.try_get::<i32, _>("status").unwrap_or_default().into(),
            headers: r
                .try_get::<String, _>("headers")
                .ok()
                .and_then(|h| serde_json::from_str(&h).ok())
                .unwrap_or_default(),
            body: r.try_get("body").unwrap_or_default(),
        })
        .collect()
}

/// A collection, an API's requests or Scratch, as a Postman Collection v2.1 or a zip of files.
async fn export_collection(c: Call) -> Response {
    let id = c.param("id");
    let mut coll = Collection {
        auth: inherit(),
        ..Default::default()
    };
    let mut which = "collection_id::text = $2";
    if id == "scratch" {
        coll.name = "Scratch".into();
        which = "api_id IS NULL AND collection_id IS NULL AND $2 = 'scratch'";
    } else {
        let Ok(Some(set)) = load_settings(&c.s.pool, c.ws(), &id).await else {
            return http_error(StatusCode::NOT_FOUND, "Collection not found");
        };
        if set.kind == "api" {
            which = "api_id::text = $2";
        }
        coll = Collection {
            name: set.name,
            description: set.description,
            variables: set.variables,
            auth: set.auth,
            pre_script: set.pre_script,
            post_script: set.post_script,
            requests: vec![],
        };
    }
    let rows = sqlx::query(AssertSqlSafe(format!(
        "SELECT {REQUEST_COLS} FROM requests WHERE workspace_id=$1::uuid AND {which} ORDER BY folder, sort, name"
    )))
    .bind(c.ws())
    .bind(&id)
    .fetch_all(&c.s.pool)
    .await;
    let docs: Vec<RequestDoc> = match rows.and_then(|rows| rows.iter().map(scan_request).collect())
    {
        Ok(d) => d,
        Err(e) => return server_error(&e),
    };
    for d in docs {
        coll.requests.push(Request {
            examples: examples(&c, &d.id).await,
            kind: if d.kind == "http" {
                String::new()
            } else {
                d.kind
            },
            settings: d.settings,
            body_file: d.body_file,
            messages: d
                .messages
                .and_then(|m| serde_json::from_str::<Vec<serde_json::Value>>(m.get()).ok())
                .into_iter()
                .flatten()
                .filter_map(|m| serde_json::from_value(m).ok())
                .collect(),
            folder: d.folder,
            name: d.name,
            method: d.method,
            url: d.url,
            params: d.params,
            headers: d.headers,
            body_mode: d.body_mode,
            body: d.body,
            form_data: d.form_data,
            auth: d.auth,
            pre_script: d.pre_script,
            post_script: d.post_script,
        });
    }
    if c.q("format") == "files" {
        return match files::export_files(&coll) {
            Ok(zip) => with_left_out(
                attachment(
                    "application/zip",
                    &format!("{}.zip", files::slug(&coll.name)),
                    zip,
                ),
                &left_out(&coll, Format::Files),
            ),
            Err(e) => server_error(&e),
        };
    }
    with_left_out(
        attachment(
            "application/json",
            &format!("{}.postman_collection.json", slugify(&coll.name)),
            postman::export_postman(&coll).into_bytes(),
        ),
        &left_out(&coll, Format::Postman),
    )
}

/// The header that tells the apps what the file leaves out, when it leaves something out.
const LEFT_OUT: HeaderName = HeaderName::from_static("x-requara-left-out");

fn with_left_out(mut res: Response, text: &str) -> Response {
    if let Some(v) = HeaderValue::from_str(text).ok().filter(|v| !v.is_empty()) {
        res.headers_mut().insert(LEFT_OUT, v);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The errors are those of Go's base64.StdEncoding.
    #[test]
    fn base64_is_read_as_go_reads_it() {
        let ok = |s: &str| String::from_utf8(decode_base64(s).unwrap()).unwrap();
        assert_eq!(ok(""), "");
        assert_eq!(ok("aGVs\r\nbG8="), "hello");
        assert_eq!(ok("aGVsbA=\n=\n"), "hell");
        for (s, at) in [
            ("aGVsbG8", 4),
            ("a", 0),
            ("aGV%bG8=", 3),
            ("=", 0),
            ("a===", 1),
            ("aG=x", 2),
            ("aG=", 3),
            ("aGVsbG8=x", 8),
            ("aGVsbA==aGVs", 8),
        ] {
            assert_eq!(
                decode_base64(s).unwrap_err(),
                format!("illegal base64 data at input byte {at}"),
                "{s}"
            );
        }
    }
}
