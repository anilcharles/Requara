//! The API catalog and collection import and export (src/routes/{apis,import_export}.rs) against a
//! real Postgres: Go's apis_test.go, TestCreateAPIDatabaseErrorIs500 (requests_test.go) and a run
//! through create, edit, publish, discard, docs and download as the web app does it. Lint and
//! change detection run in the Go sidecar, built here from server/spec-tools. Needs
//! REQUARA_TEST_DATABASE_URL.

mod support;

use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicUsize, Ordering},
};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::ConnectInfo,
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use support::{Env, setup, setup_with};
use tower::ServiceExt;

/// Go's maxImportFile and maxImportBody.
const MAX_IMPORT_FILE: usize = 10 << 20;
const MAX_IMPORT_BODY: usize = MAX_IMPORT_FILE + (1 << 20);
const TOO_LARGE: &str = "Upload a file up to 10 MB";

/// The Go sidecar for lint and changes, built once for this test binary.
fn spec_tools() -> &'static str {
    static BIN: OnceLock<String> = OnceLock::new();
    BIN.get_or_init(|| {
        let out = format!("{}/spec-tools", env!("CARGO_TARGET_TMPDIR"));
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../spec-tools");
        let ok = std::process::Command::new("go")
            .args(["build", "-o", &out, "."])
            .current_dir(dir)
            .status()
            .expect("go build spec-tools (Go is needed for these tests)");
        assert!(ok.success(), "go build spec-tools failed");
        out
    })
}

/// A valid OpenAPI document of exactly n bytes: a small spec padded with one long extension value.
fn spec_of_size(n: usize) -> Vec<u8> {
    let head = r#"{"openapi":"3.0.3","info":{"title":"Big API","version":"1.0.0"},"paths":{"/pets":{"get":{"responses":{"200":{"description":"ok"}}}}},"x-pad":""#;
    let tail = r#""}"#;
    let pad = n - head.len() - tail.len();
    format!("{head}{}{tail}", "a".repeat(pad)).into_bytes()
}

const BOUNDARY: &str = "requara-test-boundary";

/// The opening lines of a multipart form with one file part named field.
fn form_head(field: &str) -> Vec<u8> {
    format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"openapi.json\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    )
    .into_bytes()
}

fn form(field: &str, file: &[u8]) -> Vec<u8> {
    let mut b = form_head(field);
    b.extend_from_slice(file);
    b.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
    b
}

/// Posts a multipart body to the import route; the status and the answer as JSON.
async fn upload(e: &Env, token: &str, body: Body) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method("POST")
        .uri("/api/apis/import")
        .header("authorization", format!("Bearer {token}"))
        .header(
            "content-type",
            format!("multipart/form-data; boundary={BOUNDARY}"),
        )
        .body(body)
        .unwrap();
    req.extensions_mut().insert(ConnectInfo(
        "10.0.0.9:5555".parse::<std::net::SocketAddr>().unwrap(),
    ));
    let res = e.router.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn ok(e: &Env, token: &str, method: &str, path: &str, body: Value, status: u16) -> Value {
    let body = (!body.is_null()).then_some(body);
    let (st, v) = e.call(token, method, path, body).await;
    assert_eq!(st.as_u16(), status, "{method} {path}: {v}");
    v
}

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

/// TestImportUploadAtTheLargestSize.
#[tokio::test]
async fn an_upload_of_the_largest_size_is_imported() {
    let Some(e) = setup("import_max").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let (st, out) = upload(
        &e,
        &owner,
        Body::from(form("file", &spec_of_size(MAX_IMPORT_FILE))),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{out}");
    assert_eq!(
        (out["name"].as_str(), out["operations"].as_i64()),
        (Some("Big API"), Some(1))
    );
    let id = out["id"].as_str().unwrap();
    assert_eq!(e.count("apis WHERE id::text=$1", &[id]).await, 1);
    e.done().await;
}

/// TestImportUploadOverTheCap: the server stops reading near the cap.
#[tokio::test]
async fn an_upload_over_the_cap_is_refused_without_reading_it_all() {
    let Some(e) = setup("import_cap").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    const SIZE: usize = 64 << 20;
    const CHUNK: usize = 64 << 10;
    let read = Arc::new(AtomicUsize::new(0));
    let counted = read.clone();
    let head = form_head("file");
    let chunks = std::iter::once(Bytes::from(head))
        .chain((0..SIZE / CHUNK).map(|_| Bytes::from(vec![b'0'; CHUNK])))
        .map(move |b| {
            counted.fetch_add(b.len(), Ordering::SeqCst);
            Ok::<_, std::io::Error>(b)
        });
    let body = Body::from_stream(futures::stream::iter(chunks));
    let (st, out) = upload(&e, &owner, body).await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(out["error"], TOO_LARGE);
    let n = read.load(Ordering::SeqCst);
    assert!(
        n <= MAX_IMPORT_BODY + (1 << 20),
        "read {n} bytes of the body"
    );
    assert_eq!(e.count("apis", &[]).await, 0);
    e.done().await;
}

/// TestImportUploadFileOverTheLimit and TestImportUploadWithoutAFile.
#[tokio::test]
async fn a_file_over_the_limit_or_no_file_is_refused() {
    let Some(e) = setup("import_limit").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let big = form("file", &spec_of_size(MAX_IMPORT_FILE + 1));
    let (st, out) = upload(&e, &owner, Body::from(big)).await;
    assert_eq!(
        (st, out["error"].as_str()),
        (StatusCode::PAYLOAD_TOO_LARGE, Some(TOO_LARGE))
    );
    let other = form("other", &spec_of_size(1024));
    let (st, out) = upload(&e, &owner, Body::from(other)).await;
    assert_eq!(
        (st, out["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("Choose a file to import"))
    );
    assert_eq!(e.count("apis", &[]).await, 0);
    e.done().await;
}

/// TestImportFromURL and TestImportFromURLHidesAddresses.
#[tokio::test]
async fn an_import_from_a_url_reads_it_and_never_names_the_address() {
    let Some(e) = setup("import_url").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let spec = spec_of_size(1024);
    let origin = serve(Router::new().fallback(move || {
        let spec = spec.clone();
        async move { spec }
    }))
    .await;
    let out = ok(
        &e,
        &owner,
        "POST",
        "/api/apis/import",
        json!({"url": origin}),
        201,
    )
    .await;
    assert_eq!(
        (out["name"].as_str(), out["operations"].as_i64()),
        (Some("Big API"), Some(1))
    );

    let v = ok(
        &e,
        &owner,
        "POST",
        "/api/apis/import",
        json!({"url": "ftp://example.test/spec"}),
        400,
    )
    .await;
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .starts_with("Couldn't read the spec: "),
        "{v}"
    );

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let dead = format!("http://127.0.0.1:{port}/spec.yaml");
    let v = ok(
        &e,
        &owner,
        "POST",
        "/api/apis/import",
        json!({"url": dead}),
        400,
    )
    .await;
    let msg = v["error"].as_str().unwrap();
    assert_eq!(msg, "Couldn't read the spec: Connection refused");
    for leak in ["127.0.0.1", "::1", &port.to_string()] {
        assert!(!msg.contains(leak), "{msg} names {leak}");
    }
    e.done().await;
}

/// TestCreateAPIDatabaseErrorIs500.
#[tokio::test]
async fn a_database_error_while_creating_an_api_is_a_500() {
    let Some(e) = setup("api_500").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    e.exec(
        "ALTER TABLE apis ADD CONSTRAINT apis_never CHECK (false) NOT VALID",
        &[],
    )
    .await;
    let v = ok(
        &e,
        &owner,
        "POST",
        "/api/apis",
        json!({"name": "Pets"}),
        500,
    )
    .await;
    assert_eq!(v["error"], "Something went wrong on our side");
    let v = ok(&e, &owner, "POST", "/api/apis", json!({"name": " "}), 400).await;
    assert_eq!(v["error"], "Give the API a name");
    e.done().await;
}

/// Create, import, edit an operation, see the changes, publish (a job is queued), edit again, discard,
/// then docs and the downloaded spec, as the web app does it.
#[tokio::test]
async fn an_api_is_designed_published_and_discarded() {
    let Some(e) = setup("api_flow").await else {
        return;
    };
    // SAFETY: set once, before any sidecar run of this test binary.
    unsafe { std::env::set_var("REQUARA_SPEC_TOOLS", spec_tools()) };
    let (_, owner) = e.one_workspace().await;
    ok(
        &e,
        &owner,
        "POST",
        "/api/apis",
        json!({"name": "Blank", "description": "Made empty"}),
        201,
    )
    .await;
    let pets = r#"{"openapi":"3.0.3","info":{"title":"Pets","version":"0.1.0"},"paths":{"/pets":{"get":{"responses":{"200":{"description":"ok"}}},"post":{"responses":{"201":{"description":"made"}}}}}}"#;
    let (st, made) = upload(&e, &owner, Body::from(form("file", pets.as_bytes()))).await;
    assert_eq!(
        (st, made["operations"].as_i64()),
        (StatusCode::CREATED, Some(2)),
        "{made}"
    );
    let id = made["id"].as_str().unwrap().to_string();
    let list = ok(&e, &owner, "GET", "/api/apis", Value::Null, 200).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 2, "{list}");
    assert_eq!(list["counts"]["all"], 2, "{list}");
    let api = format!("/api/apis/{id}");
    let got = ok(&e, &owner, "GET", &api, Value::Null, 200).await;
    assert_eq!(got["name"], "Pets", "{got}");

    // An edit of an operation, then its detail.
    let edit = json!({"key": "GET /pets", "summary": "List pets", "description": ""});
    let out = ok(&e, &owner, "PUT", &format!("{api}/operation"), edit, 200).await;
    let key = out["key"].as_str().unwrap_or("GET /pets").to_string();
    let ops = ok(
        &e,
        &owner,
        "GET",
        &format!("{api}/operations"),
        Value::Null,
        200,
    )
    .await;
    assert!(ops.to_string().contains("List pets"), "{ops}");
    let q = format!("{api}/operation?key={}", key.replace(' ', "%20"));
    let op = ok(&e, &owner, "GET", &q, Value::Null, 200).await;
    assert!(op.to_string().contains("List pets"), "{op}");
    ok(&e, &owner, "GET", &format!("{api}/lint"), Value::Null, 200).await;
    let changes = ok(
        &e,
        &owner,
        "GET",
        &format!("{api}/changes"),
        Value::Null,
        200,
    )
    .await;
    assert!(changes.get("suggestedVersion").is_some(), "{changes}");

    // Publish with notify: a version row and one "published" job; the same version again is
    // refused, and a publish without notify queues nothing.
    let published = ok(
        &e,
        &owner,
        "POST",
        &format!("{api}/publish"),
        json!({"version": "1.0.0", "notify": true}),
        200,
    )
    .await;
    assert!(
        published["version"].as_str().unwrap().contains("1.0.0"),
        "{published}"
    );
    assert_eq!(
        e.count("api_versions WHERE api_id::text=$1", &[&id]).await,
        1
    );
    assert_eq!(
        e.count("river_job WHERE kind = 'api_published'", &[]).await,
        1
    );
    ok(
        &e,
        &owner,
        "POST",
        &format!("{api}/publish"),
        json!({"version": "1.0.0"}),
        409,
    )
    .await;
    ok(
        &e,
        &owner,
        "POST",
        &format!("{api}/publish"),
        json!({"version": "1.1.0"}),
        200,
    )
    .await;
    assert_eq!(
        e.count("river_job WHERE kind = 'api_published'", &[]).await,
        1
    );

    // An edit after publishing, then discard goes back to the published document.
    let edit = json!({"key": "POST /pets", "summary": "Add a pet", "description": ""});
    ok(&e, &owner, "PUT", &format!("{api}/operation"), edit, 200).await;
    // A new summary is a change to publish, as a patch (#1200).
    let path = format!("{api}/changes");
    let changes = ok(&e, &owner, "GET", &path, Value::Null, 200).await;
    let texts: Vec<&str> = changes["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["text"].as_str())
        .collect();
    assert_eq!(texts, ["POST /pets: summary"], "{changes}");
    assert_eq!(changes["suggestedVersion"], "v1.1.1", "{changes}");
    let ops = ok(
        &e,
        &owner,
        "GET",
        &format!("{api}/operations"),
        Value::Null,
        200,
    )
    .await;
    assert!(ops.to_string().contains("Add a pet"), "{ops}");
    // The saved request made for the endpoint is called what the endpoint is called.
    let tree = ok(&e, &owner, "GET", "/api/collections", Value::Null, 200).await;
    assert!(tree.to_string().contains("Add a pet"), "{tree}");
    ok(
        &e,
        &owner,
        "POST",
        &format!("{api}/discard"),
        Value::Null,
        204,
    )
    .await;
    let ops = ok(
        &e,
        &owner,
        "GET",
        &format!("{api}/operations"),
        Value::Null,
        200,
    )
    .await;
    assert!(!ops.to_string().contains("Add a pet"), "{ops}");
    let tree = ok(&e, &owner, "GET", "/api/collections", Value::Null, 200).await;
    assert!(!tree.to_string().contains("Add a pet"), "{tree}");

    let (st, docs) = e
        .raw(&owner, "GET", &format!("{api}/docs"), None, &[])
        .await;
    assert_eq!(st, StatusCode::OK, "{docs}");
    let (st, yaml) = e
        .raw(&owner, "GET", &format!("{api}/spec?format=yaml"), None, &[])
        .await;
    assert_eq!(st, StatusCode::OK, "{yaml}");
    assert!(yaml.contains("List pets"), "{yaml}");

    // Discard with nothing published is Go's 400.
    let other = ok(
        &e,
        &owner,
        "POST",
        "/api/apis",
        json!({"name": "Fresh"}),
        201,
    )
    .await;
    let path = format!("/api/apis/{}/discard", other["id"].as_str().unwrap());
    let v = ok(&e, &owner, "POST", &path, Value::Null, 400).await;
    assert_eq!(
        v["error"],
        "Nothing published yet, so there's nothing to go back to"
    );
    e.done().await;
}

/// Import from a URL, edit in Requara, change the file, check and apply (#1137).
/// The draft is one document, so people who edit different endpoints at once write the same row.
#[tokio::test]
async fn edits_at_the_same_time_are_all_kept() {
    let Some(e) = setup("api_edits").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let names: Vec<String> = (0..6).map(|i| format!("/p{i}")).collect();
    let paths: serde_json::Map<String, Value> = (names.iter())
        .map(|p| {
            let get = json!({"get": {"responses": {"200": {"description": "ok"}}}});
            (p.clone(), get)
        })
        .collect();
    let doc =
        json!({"openapi": "3.0.3", "info": {"title": "P", "version": "1.0.0"}, "paths": paths});
    let (_, made) = upload(
        &e,
        &owner,
        Body::from(form("file", doc.to_string().as_bytes())),
    )
    .await;
    let api = format!("/api/apis/{}", made["id"].as_str().unwrap());
    let path = format!("{api}/operation");
    let mut edits = tokio::task::JoinSet::new();
    let e = std::sync::Arc::new(e);
    for p in &names {
        let (e, owner, path) = (e.clone(), owner.clone(), path.clone());
        let edit =
            json!({"key": format!("GET {p}"), "summary": format!("Edited {p}"), "description": ""});
        edits.spawn(async move { ok(&e, &owner, "PUT", &path, edit, 200).await });
    }
    while let Some(done) = edits.join_next().await {
        done.unwrap();
    }
    let ops = format!("{api}/operations");
    let ops = ok(&e, &owner, "GET", &ops, Value::Null, 200).await;
    for p in &names {
        assert!(
            ops.to_string().contains(&format!("Edited {p}")),
            "{p}: {ops}"
        );
    }
    let Ok(e) = std::sync::Arc::try_unwrap(e) else {
        panic!("the edits are done");
    };
    e.done().await;
}

#[tokio::test]
async fn an_api_is_updated_from_its_openapi_file() {
    let Some(e) = setup("api_source").await else {
        return;
    };
    // SAFETY: the value every test of this binary sets.
    unsafe { std::env::set_var("REQUARA_SPEC_TOOLS", spec_tools()) };
    let (ws, owner) = e.one_workspace().await;
    let viewer = e.user("vic").await;
    e.join(&ws, "vic", "viewer").await;

    let first = json!({"openapi": "3.0.3", "info": {"title": "Pets", "version": "1.0.0"},
        "components": {"schemas": {"Pet": {"type": "object", "properties": {"name": {"type": "string"}}}}},
        "paths": {"/pets": {
            "get": {"summary": "All pets", "responses": {"200": {"description": "ok"}}},
            "post": {"summary": "New pet", "requestBody": {"content": {"application/json": {"schema": {"$ref": "#/components/schemas/Pet"}}}},
                "responses": {"201": {"description": "made"}}}}}});
    let file = Arc::new(std::sync::Mutex::new(first.clone()));
    let served = file.clone();
    let origin = serve(Router::new().fallback(move || {
        let body = served.lock().unwrap().to_string();
        async move { body }
    }))
    .await;
    let url = format!("{origin}/openapi.json");
    let made = ok(
        &e,
        &owner,
        "POST",
        "/api/apis/import",
        json!({"url": url}),
        201,
    )
    .await;
    let id = made["id"].as_str().unwrap().to_string();
    let api = format!("/api/apis/{id}");
    let check = format!("{api}/source/check");
    let apply = format!("{api}/source/apply");

    let got = ok(&e, &owner, "GET", &api, Value::Null, 200).await;
    assert_eq!(got["sourceUrl"], url.as_str(), "{got}");
    let got = ok(&e, &viewer, "GET", &api, Value::Null, 200).await;
    assert_eq!(got["sourceUrl"], "", "{got}");
    ok(&e, &viewer, "POST", &check, json!({}), 403).await;
    ok(&e, &viewer, "POST", &apply, json!({"token": "x"}), 403).await;

    let none = ok(&e, &owner, "POST", &check, json!({}), 200).await;
    assert_eq!(none["upToDate"], true, "{none}");

    // A copy from My workspace is told where it came from.
    let keep = format!("{api}/source");
    let body = json!({"url": url, "spec": first});
    ok(&e, &viewer, "PUT", &keep, body.clone(), 403).await;
    ok(&e, &owner, "PUT", &keep, body, 200).await;
    let none = ok(&e, &owner, "POST", &check, json!({}), 200).await;
    assert_eq!(none["upToDate"], true, "{none}");

    // Saving an endpoint as Design does (every field, unchanged) is not an edit of its body.
    let q = format!("{api}/operation?key=POST%20/pets");
    let op = ok(&e, &owner, "GET", &q, Value::Null, 200).await;
    let edit = json!({"key": "POST /pets", "summary": "Add my pet", "description": "", "fields": op["fields"]});
    ok(&e, &owner, "PUT", &format!("{api}/operation"), edit, 200).await;
    let edit = json!({"key": "GET /pets", "summary": "My list", "description": ""});
    ok(&e, &owner, "PUT", &format!("{api}/operation"), edit, 200).await;
    let none = ok(&e, &owner, "POST", &check, json!({}), 200).await;
    assert_eq!(none["upToDate"], true, "{none}");

    // The file renames GET, adds a field to the shared schema and a new endpoint.
    let mut next = first.clone();
    next["paths"]["/pets"]["get"]["summary"] = json!("List every pet");
    next["components"]["schemas"]["Pet"]["properties"]["age"] = json!({"type": "integer"});
    next["paths"]["/owners"] = json!({"get": {"responses": {"200": {"description": "ok"}}}});
    *file.lock().unwrap() = next;
    let seen = ok(&e, &owner, "POST", &check, json!({}), 200).await;
    assert_eq!(seen["upToDate"], false, "{seen}");
    assert_eq!(seen["editsKnown"], true, "{seen}");
    assert_eq!(seen["overwritten"], json!(["GET /pets: summary"]), "{seen}");
    assert!(seen["changes"].to_string().contains("/owners"), "{seen}");
    // Checking changes nothing.
    let ops = ok(
        &e,
        &owner,
        "GET",
        &format!("{api}/operations"),
        Value::Null,
        200,
    )
    .await;
    assert!(!ops.to_string().contains("/owners"), "{ops}");

    // Only what was seen is applied.
    ok(&e, &owner, "POST", &apply, json!({"token": "old"}), 409).await;
    let token = json!({"token": seen["token"]});
    ok(&e, &owner, "POST", &apply, token.clone(), 200).await;
    ok(&e, &owner, "POST", &apply, token, 409).await;
    let ops = ok(
        &e,
        &owner,
        "GET",
        &format!("{api}/operations"),
        Value::Null,
        200,
    )
    .await
    .to_string();
    assert!(
        ops.contains("List every pet") && ops.contains("Add my pet") && ops.contains("/owners"),
        "{ops}"
    );
    let body = ok(&e, &owner, "GET", &q, Value::Null, 200).await;
    assert!(body["fields"].to_string().contains("\"age\""), "{body}");
    assert_eq!(e.count("requests WHERE api_id::text=$1", &[&id]).await, 3);
    assert_eq!(
        e.count("api_versions WHERE api_id::text=$1", &[&id]).await,
        0
    );
    let none = ok(&e, &owner, "POST", &check, json!({}), 200).await;
    assert_eq!(none["upToDate"], true, "{none}");

    // Discarding goes back to the published draft, and the file's newer content is offered again.
    ok(
        &e,
        &owner,
        "POST",
        &format!("{api}/publish"),
        json!({}),
        200,
    )
    .await;
    let mut third = file.lock().unwrap().clone();
    third["paths"]["/vets"] = json!({"get": {"responses": {"200": {"description": "ok"}}}});
    *file.lock().unwrap() = third;
    let seen = ok(&e, &owner, "POST", &check, json!({}), 200).await;
    assert_eq!(seen["overwritten"], json!([]), "{seen}");
    ok(
        &e,
        &owner,
        "POST",
        &apply,
        json!({"token": seen["token"]}),
        200,
    )
    .await;
    ok(
        &e,
        &owner,
        "POST",
        &format!("{api}/discard"),
        Value::Null,
        204,
    )
    .await;
    let seen = ok(&e, &owner, "POST", &check, json!({}), 200).await;
    assert_eq!(seen["upToDate"], false, "{seen}");

    // A new address is kept only once a file was read from it.
    ok(
        &e,
        &owner,
        "POST",
        &check,
        json!({"url": "ftp://example.test/a"}),
        400,
    )
    .await;
    let got = ok(&e, &owner, "GET", &api, Value::Null, 200).await;
    assert_eq!(got["sourceUrl"], url.as_str(), "{got}");
    let moved = format!("{origin}/moved.json");
    ok(&e, &owner, "POST", &check, json!({"url": moved}), 200).await;
    let got = ok(&e, &owner, "GET", &api, Value::Null, 200).await;
    assert_eq!(got["sourceUrl"], moved.as_str(), "{got}");
    e.done().await;
}

/// POST /api/collections/import (cURL and a Postman collection) and the export back.
#[tokio::test]
async fn a_collection_is_imported_and_exported() {
    let Some(e) = setup("coll_import").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let made = ok(
        &e,
        &owner,
        "POST",
        "/api/collections/import",
        json!({"format": "curl", "data": "curl -X POST https://x.test/orders -H 'X-Key: k' -d '{\"a\":1}'"}),
        201,
    )
    .await;
    // A cURL command becomes one scratch request (Go answers its name and id).
    assert_eq!(made["name"], "POST /orders", "{made}");
    assert!(made["requestId"].is_string(), "{made}");
    assert_eq!(
        e.count(
            "requests WHERE method = 'POST' AND url = 'https://x.test/orders'",
            &[]
        )
        .await,
        1
    );

    let postman = json!({
        "info": {"name": "Shop", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
        "variable": [{"key": "base", "value": "https://shop.test"}],
        "item": [{"name": "List orders", "request": {"method": "GET", "url": "{{base}}/orders"}}]
    });
    let made = ok(
        &e,
        &owner,
        "POST",
        "/api/collections/import",
        json!({"data": postman.to_string()}),
        201,
    )
    .await;
    let id = made["id"].as_str().unwrap();
    let (st, exported) = e
        .raw(
            &owner,
            "GET",
            &format!("/api/collections/{id}/export"),
            None,
            &[],
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{exported}");
    let back: Value = serde_json::from_str(&exported).unwrap();
    assert_eq!(back["info"]["name"], "Shop", "{back}");
    assert!(
        exported.contains("List orders") && exported.contains("{{base}}/orders"),
        "{exported}"
    );
    let v = ok(
        &e,
        &owner,
        "POST",
        "/api/collections/import",
        json!({"data": "not json"}),
        400,
    )
    .await;
    assert!(v["error"].is_string(), "{v}");
    e.done().await;
}

/// #1102: the "requara" format, which the desktop app's move sends, keeps settings, attached files
/// and WebSocket messages; an export as files gives them back but for the files' contents, and
/// both exports say what they leave out.
#[tokio::test]
async fn a_moved_collection_keeps_settings_files_and_websocket_requests() {
    let Some(e) = setup("coll_whole").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let settings = json!({"verifySSL": false, "timeoutMs": 500, "proxy": "http://p.test:3128", "clientKey": "{{key}}"});
    let messages = json!([{"id": "m1", "name": "ping", "body": "ping"}]);
    let whole = json!({"name": "Shop", "requests": [
        {"name": "A form", "method": "POST", "url": "https://a.test", "bodyMode": "form-data", "settings": settings,
            "formData": [{"key": "f", "type": "file", "fileName": "a.txt", "value": "aGk=", "enabled": true}]},
        {"name": "B binary", "method": "PUT", "url": "https://a.test", "bodyMode": "binary",
            "bodyFile": {"name": "b.bin", "data": "aGk="}},
        {"name": "C socket", "kind": "websocket", "url": "wss://a.test", "messages": messages},
    ]});
    let import = |format: &'static str, data: String| {
        let (e, owner) = (&e, &owner);
        async move {
            let body = json!({"format": format, "data": data});
            let made = ok(e, owner, "POST", "/api/collections/import", body, 201).await;
            let id = made["id"].as_str().unwrap().to_string();
            let mut docs = vec![];
            for name in ["A form", "B binary", "C socket"] {
                let r = e
                    .text(
                        "SELECT id::text FROM requests WHERE collection_id::text=$1 AND name=$2",
                        &[&id, name],
                    )
                    .await;
                let path = format!("/api/requests/{r}");
                docs.push(ok(e, owner, "GET", &path, Value::Null, 200).await);
            }
            (id, docs)
        }
    };
    let (id, docs) = import("requara", whole.to_string()).await;
    assert_eq!(docs[0]["settings"], settings);
    assert_eq!(docs[0]["formData"][0]["value"], "aGk=");
    assert_eq!(docs[0]["auth"]["type"], "inherit");
    assert_eq!(
        docs[1]["bodyFile"],
        json!({"name": "b.bin", "data": "aGk="})
    );
    assert_eq!(
        (&docs[2]["kind"], &docs[2]["messages"], &docs[2]["method"]),
        (&json!("websocket"), &messages, &json!("GET"))
    );

    let export = |query: &'static str| {
        let mut req = Request::builder()
            .uri(format!("/api/collections/{id}/export{query}"))
            .header("authorization", format!("Bearer {owner}"))
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(ConnectInfo(
            "10.0.0.9:5555".parse::<std::net::SocketAddr>().unwrap(),
        ));
        let router = e.router.clone();
        async move { router.oneshot(req).await.unwrap() }
    };
    let res = export("").await;
    assert_eq!(
        res.headers()["x-requara-left-out"],
        "Left out: 1 WebSocket request, the settings of 1 request and the contents of 2 attached files."
    );
    let res = export("?format=files").await;
    assert_eq!(
        res.headers()["x-requara-left-out"],
        "Left out: the contents of 2 attached files."
    );
    let zip = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let zip = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, zip);
    let (_, docs) = import("files", zip).await;
    assert_eq!(docs[0]["settings"], settings);
    assert_eq!(docs[0]["formData"][0]["fileName"], "a.txt");
    assert_eq!(docs[1]["bodyFile"], json!({"name": "b.bin"}));
    assert_eq!(docs[2]["messages"], messages);
    e.done().await;
}

/// TestImportFromURLHidesAddresses, the guard's half: with private networks not allowed, a
/// private address is refused in Go's words and not named.
#[tokio::test]
async fn an_import_from_a_private_address_is_blocked_without_naming_it() {
    let Some(e) = setup_with("import_blocked", false).await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let url = format!("http://localhost:{port}/spec.yaml");
    let v = ok(
        &e,
        &owner,
        "POST",
        "/api/apis/import",
        json!({"url": url}),
        400,
    )
    .await;
    let msg = v["error"].as_str().unwrap();
    assert_eq!(
        msg,
        "Couldn't read the spec: Blocked: the host is a private or internal address. Requara only calls public hosts."
    );
    for leak in ["127.0.0.1", "::1", &port.to_string()] {
        assert!(!msg.contains(leak), "{msg} names {leak}");
    }
    e.done().await;
}

/// A Postman response is kept as the request's example and exported back; a status past the
/// int4 column fails the whole import with a 500, as pgx's refusal does in Go.
#[tokio::test]
async fn an_import_keeps_examples_and_refuses_a_status_past_int4() {
    let Some(e) = setup("import_examples").await else {
        return;
    };
    let (_, owner) = e.one_workspace().await;
    let postman = |code: i64| {
        json!({
            "info": {"name": "Shop", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
            "item": [{"name": "List orders", "request": {"method": "GET", "url": "https://shop.test/orders"},
                "response": [{"name": "Two orders", "code": code, "header": [{"key": "Content-Type", "value": "application/json"}],
                    "body": "[{\"id\":1},{\"id\":2}]"}]}]
        })
        .to_string()
    };
    let made = ok(
        &e,
        &owner,
        "POST",
        "/api/collections/import",
        json!({"data": postman(200)}),
        201,
    )
    .await;
    let id = made["id"].as_str().unwrap();
    let request = e
        .text(
            "SELECT id::text FROM requests WHERE collection_id::text=$1",
            &[id],
        )
        .await;
    let examples = ok(
        &e,
        &owner,
        "GET",
        &format!("/api/requests/{request}/examples"),
        Value::Null,
        200,
    )
    .await;
    let ex = &examples[0];
    assert_eq!(
        (ex["name"].as_str(), ex["status"].as_i64()),
        (Some("Two orders"), Some(200)),
        "{examples}"
    );
    assert_eq!(ex["body"], "[{\"id\":1},{\"id\":2}]", "{examples}");
    assert!(
        ex["headers"].to_string().contains("application/json"),
        "{examples}"
    );
    let (st, exported) = e
        .raw(
            &owner,
            "GET",
            &format!("/api/collections/{id}/export"),
            None,
            &[],
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let back: Value = serde_json::from_str(&exported).unwrap();
    let response = &back["item"][0]["response"][0];
    assert_eq!(
        (response["name"].as_str(), response["code"].as_i64()),
        (Some("Two orders"), Some(200)),
        "{back}"
    );

    let (collections, requests) = (
        e.count("collections", &[]).await,
        e.count("requests", &[]).await,
    );
    let v = ok(
        &e,
        &owner,
        "POST",
        "/api/collections/import",
        json!({"data": postman(3_000_000_000)}),
        500,
    )
    .await;
    assert_eq!(v["error"], "Something went wrong on our side");
    assert_eq!(e.count("collections", &[]).await, collections);
    assert_eq!(e.count("requests", &[]).await, requests);
    assert_eq!(e.count("request_examples", &[]).await, 1);
    e.done().await;
}
