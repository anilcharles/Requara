//! The collection, saved request, example and search routes (src/routes/{collections,requests}.rs)
//! against a real Postgres, as Go's collections_test.go, requests_test.go, permissions_test.go and
//! audit_writes_test.go run them. Needs REQUARA_TEST_DATABASE_URL (a role that may CREATE
//! DATABASE); each test makes its own throwaway database. Without it they print a skip and pass.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{HeaderMap, Request, StatusCode},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use requara_server::{
    app, auth::manager::Manager, db, http::identify::hash_token, routes::AppState,
};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, PgPool};
use tower::ServiceExt;

const MISSING: &str = "00000000-0000-0000-0000-000000000000";
const VIEW_ONLY: &str = "You have view-only access to this workspace";
const FILES_TOO_BIG: &str = "Files in a request can be up to 10 MB in total";
const TEN_MB: usize = 10 << 20;

struct Env {
    pool: PgPool,
    router: Router,
    db_name: String,
}

/// An answer: its status, headers and body.
struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    text: String,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or(Value::Null)
    }

    /// The body, when the status is the one wanted.
    #[track_caller]
    fn want(&self, status: u16) -> Value {
        let start: String = self.text.chars().take(300).collect();
        assert_eq!(self.status.as_u16(), status, "{start}");
        self.json()
    }

    /// Status and error message.
    #[track_caller]
    fn refused(&self, status: u16, msg: &str) {
        let v = self.want(status);
        assert_eq!(v["error"], msg);
    }
}

async fn admin_conn() -> PgConnection {
    let base = std::env::var("REQUARA_TEST_DATABASE_URL").unwrap();
    let mut u = url::Url::parse(&base).expect("REQUARA_TEST_DATABASE_URL");
    u.set_path("/postgres");
    PgConnection::connect(u.as_str())
        .await
        .expect("connect to postgres")
}

async fn setup(name: &str) -> Option<Env> {
    let base = requara_server::testdb::url()?;
    let db_name = format!("requara_rs_{name}_{}", std::process::id());
    let mut admin = admin_conn().await;
    for sql in [
        format!("DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"),
        format!("CREATE DATABASE \"{db_name}\""),
    ] {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut admin)
            .await
            .unwrap();
    }
    let _ = admin.close().await;
    let mut u = url::Url::parse(&base).unwrap();
    u.set_path(&format!("/{db_name}"));
    let pool = db::start(u.as_str(), None).await.unwrap();
    let state = Arc::new(AppState {
        pool: pool.clone(),
        frontend_url: "http://localhost".into(),
        org_name: "Test".into(),
        publisher_groups: vec![],
        admin_groups: vec![],
        admins: vec![],
        allowed_domains: vec![],
        admin: Default::default(),
        services: Default::default(),
        public_url: String::new(),
        hub: requara_server::events::Hub::new(),
        store: None,
        signin: Manager::new(
            vec![],
            "http://localhost",
            vec![0; 32],
            reqwest::Client::new(),
        ),
    });
    Some(Env {
        router: app::router_with_state(None, Some(state)),
        pool,
        db_name,
    })
}

impl Env {
    async fn drop_db(self) {
        self.pool.close().await;
        let mut admin = admin_conn().await;
        let _ = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS \"{}\" WITH (FORCE)",
            self.db_name
        )))
        .execute(&mut admin)
        .await;
        let _ = admin.close().await;
    }

    async fn exec(&self, sql: &str, args: &[&str]) {
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_string()));
        for a in args {
            q = q.bind(a.to_string());
        }
        q.execute(&self.pool).await.unwrap();
    }

    async fn text(&self, sql: &str, args: &[&str]) -> String {
        let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()));
        for a in args {
            q = q.bind(a.to_string());
        }
        q.fetch_one(&self.pool).await.unwrap()
    }

    async fn count(&self, sql: &str, args: &[&str]) -> i64 {
        let n = self.text(&format!("SELECT ({sql})::text"), args).await;
        n.parse().unwrap()
    }

    /// A person with a desktop session, whose token is sd_<name>.
    async fn user(&self, name: &str) {
        self.exec("INSERT INTO users (id, username, email, name) VALUES ($1, $1, $1 || '@example.test', $1)", &[name]).await;
        sqlx::query("INSERT INTO sessions (id_hash, user_id, id_token, expires_at) VALUES ($1, $2, '', now() + interval '1 hour')")
            .bind(hash_token(&format!("sd_{name}")))
            .bind(name)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    async fn workspace(&self, name: &str) -> String {
        self.text(
            "INSERT INTO workspaces (name, slug) VALUES ($1, lower($1)) RETURNING id::text",
            &[name],
        )
        .await
    }

    async fn join(&self, ws: &str, user: &str, role: &str) {
        self.exec(
            "INSERT INTO members (workspace_id, user_id, role) VALUES ($1::uuid, $2, $3)",
            &[ws, user, role],
        )
        .await;
    }

    async fn api_key(&self, user: &str, name: &str, scope: &str) -> String {
        let token = format!("rk_test_{name}");
        sqlx::query("INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ($1, $2, 'rk_test', 'xxxx', $3, ARRAY[$4])")
            .bind(user)
            .bind(name)
            .bind(hash_token(&token))
            .bind(scope)
            .execute(&self.pool)
            .await
            .unwrap();
        token
    }

    /// One request; headers are "Name: value". An empty token is not signed in.
    async fn send(
        &self,
        token: &str,
        method: &str,
        path: &str,
        body: Option<String>,
        headers: &[&str],
    ) -> Answer {
        let mut req = Request::builder().method(method).uri(path);
        if !token.is_empty() {
            req = req.header("authorization", format!("Bearer {token}"));
        }
        for h in headers {
            let (k, v) = h.split_once(": ").unwrap();
            req = req.header(k, v);
        }
        let mut req = req.body(body.map_or_else(Body::empty, Body::from)).unwrap();
        req.extensions_mut()
            .insert(ConnectInfo("10.0.0.9:5555".parse::<SocketAddr>().unwrap()));
        let res = self.router.clone().oneshot(req).await.unwrap();
        let (status, headers) = (res.status(), res.headers().clone());
        let bytes = axum::body::to_bytes(res.into_body(), 64 << 20)
            .await
            .unwrap();
        Answer {
            status,
            headers,
            text: String::from_utf8(bytes.to_vec()).unwrap(),
        }
    }

    async fn call(&self, token: &str, method: &str, path: &str, body: Value) -> Answer {
        let body = (!body.is_null()).then(|| body.to_string());
        self.send(token, method, path, body, &[]).await
    }

    async fn get(&self, token: &str, path: &str) -> Answer {
        self.send(token, "GET", path, None, &[]).await
    }

    async fn new_collection(&self, token: &str, name: &str) -> String {
        let v = self
            .call(token, "POST", "/api/collections", json!({"name": name}))
            .await
            .want(201);
        assert_eq!(v["name"], name.trim());
        id_of(&v)
    }

    async fn new_request(&self, token: &str, body: Value) -> Value {
        self.call(token, "POST", "/api/requests", body)
            .await
            .want(201)
    }

    /// Waits for want rows (the writer is detached) and gives how many there are.
    async fn audit_rows(&self, want: i64, filter: &str, args: &[&str]) -> i64 {
        let sql = format!("SELECT count(*) FROM audit_events WHERE {filter}");
        for _ in 0..100 {
            if self.count(&sql, args).await >= want {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.count(&sql, args).await
    }
}

fn id_of(v: &Value) -> String {
    v["id"].as_str().expect("an id").to_string()
}

/// The usual start: one workspace and its owner, whose token is sd_olivia.
async fn one_workspace(name: &str) -> Option<(Env, String)> {
    let e = setup(name).await?;
    e.user("olivia").await;
    let ws = e.workspace("Acme").await;
    e.join(&ws, "olivia", "owner").await;
    Some((e, ws))
}

const OWNER: &str = "sd_olivia";

/// The names of the requests in a tree, in order.
fn request_names(tree: &Value) -> Vec<String> {
    let list = |v: &Value| v.as_array().unwrap().clone();
    list(tree)
        .iter()
        .flat_map(|c| list(&c["folders"]))
        .flat_map(|f| list(&f["requests"]))
        .map(|r| r["name"].as_str().unwrap().to_string())
        .collect()
}

// ----- collections_test.go -----

/// TestCollectionCreateListRenameDelete.
#[tokio::test]
async fn a_collection_is_created_listed_renamed_and_deleted() {
    let Some((e, _)) = one_workspace("coll_crud").await else {
        return;
    };
    let first = e.new_collection(OWNER, "  Orders  ").await;
    let second = e.new_collection(OWNER, "Billing").await;
    let tree = e.get(OWNER, "/api/collections").await;
    assert_eq!(
        tree.text,
        format!(
            "[{{\"id\":\"{first}\",\"kind\":\"collection\",\"name\":\"Orders\",\"version\":\"\",\"status\":\"draft\",\"folders\":[]}},\
             {{\"id\":\"{second}\",\"kind\":\"collection\",\"name\":\"Billing\",\"version\":\"\",\"status\":\"draft\",\"folders\":[]}}]\n"
        )
    );
    let path = format!("/api/collections/{first}");
    e.call(OWNER, "PATCH", &path, json!({"name": " Orders v2 "}))
        .await
        .want(204);
    let tree = e.get(OWNER, "/api/collections").await.want(200);
    assert_eq!(tree[0]["name"], "Orders v2");

    // Deleting a collection takes its requests and their examples with it.
    let r = id_of(
        &e.new_request(OWNER, json!({"name": "In it", "collectionId": first}))
            .await,
    );
    let examples = format!("/api/requests/{r}/examples");
    e.call(
        OWNER,
        "POST",
        &examples,
        json!({"name": "ok", "status": 200}),
    )
    .await
    .want(201);
    e.call(OWNER, "DELETE", &path, Value::Null).await.want(204);
    let tree = e.get(OWNER, "/api/collections").await.want(200);
    assert_eq!(tree.as_array().unwrap().len(), 1);
    assert_eq!(tree[0]["id"], second.as_str());
    e.get(OWNER, &format!("/api/requests/{r}")).await.want(404);
    let left = e.count("SELECT count(*) FROM request_examples", &[]).await;
    assert_eq!(left, 0);
    e.drop_db().await;
}

/// TestCollectionRefusals, without import and export.
#[tokio::test]
async fn collection_refusals() {
    let Some((e, _)) = one_workspace("coll_refuse").await else {
        return;
    };
    let id = e.new_collection(OWNER, "Orders").await;
    let missing = format!("/api/collections/{MISSING}");
    let no_name = "Give the collection a name";
    e.call(OWNER, "POST", "/api/collections", json!({"name": "   "}))
        .await
        .refused(400, no_name);
    let a = e
        .send(OWNER, "POST", "/api/collections", Some("nope".into()), &[])
        .await;
    assert!(
        a.want(400)["error"]
            .as_str()
            .unwrap()
            .starts_with("Invalid JSON: ")
    );
    e.send(OWNER, "POST", "/api/collections", None, &[])
        .await
        .refused(400, "Invalid JSON: the body is empty");
    let path = format!("/api/collections/{id}");
    e.call(OWNER, "PATCH", &path, json!({"name": ""}))
        .await
        .refused(400, no_name);
    let not_found = "Collection not found";
    e.call(OWNER, "PATCH", &missing, json!({"name": "x"}))
        .await
        .refused(404, not_found);
    let settings = format!("{missing}/settings");
    e.get(OWNER, &settings).await.refused(404, not_found);
    // The collection is looked up before the body is read.
    e.send(OWNER, "PUT", &settings, Some("nope".into()), &[])
        .await
        .refused(404, not_found);
    e.get(OWNER, "/api/collections/not-a-uuid/settings")
        .await
        .refused(404, not_found);
    // The path is compared as it was sent: an escaped id is another id.
    let escaped = format!(
        "/api/collections/%{:02x}{}/settings",
        id.as_bytes()[0],
        &id[1..]
    );
    e.get(OWNER, &escaped).await.refused(404, not_found);
    assert_eq!(e.count("SELECT count(*) FROM collections", &[]).await, 1);
    e.drop_db().await;
}

/// TestCollectionSettingsSavedIsWhatIsLoaded.
#[tokio::test]
async fn collection_settings_saved_is_what_is_loaded() {
    let Some((e, _)) = one_workspace("coll_settings").await else {
        return;
    };
    let id = e.new_collection(OWNER, "Orders").await;
    let path = format!("/api/collections/{id}/settings");
    let fresh = |name: &str| {
        json!({"id": id, "kind": "collection", "name": name, "description": "", "variables": [],
            "auth": {"type": "inherit"}, "preScript": "", "postScript": ""})
    };
    let got = e.get(OWNER, &path).await;
    assert_eq!(got.want(200), fresh("Orders"));
    assert_eq!(
        got.text,
        format!("{}\n", fresh("Orders")),
        "the keys' order"
    );

    let mut put = json!({"name": "Orders API", "description": "Everything <about> orders\nline two",
        "variables": [{"key": "base_url", "value": "https://api.test", "enabled": true},
            {"key": "off", "value": "x", "description": "unused", "enabled": false}],
        "auth": {"type": "basic", "username": "u", "password": "{{pw}}"},
        "preScript": "console.log('pre')", "postScript": "console.log('post')"});
    let saved = e.call(OWNER, "PUT", &path, put.clone()).await.want(200);
    put["id"] = json!(id);
    put["kind"] = json!("collection");
    assert_eq!(saved, put);
    assert_eq!(e.get(OWNER, &path).await.want(200), put);

    // Leaving things out: the name is kept, the rest is cleared.
    let emptied = e.call(OWNER, "PUT", &path, json!({})).await.want(200);
    assert_eq!(emptied, fresh("Orders API"));
    // A stored auth without a type inherits.
    e.exec("UPDATE collections SET auth = '{}'", &[]).await;
    assert_eq!(e.get(OWNER, &path).await.want(200), fresh("Orders API"));
    let n = e
        .audit_rows(
            2,
            "action = 'collection.updated' AND target_id = $1 AND target_label = 'Orders API'",
            &[&id],
        )
        .await;
    assert_eq!(n, 2);
    e.drop_db().await;
}

async fn new_api(e: &Env, ws: &str, name: &str) -> String {
    e.text("INSERT INTO apis (workspace_id, name, slug, draft_spec) VALUES ($1::uuid, $2, lower($2), '{}') RETURNING id::text", &[ws, name]).await
}

/// TestAPISettingsLiveInTheirOwnRow.
#[tokio::test]
async fn api_settings_live_in_their_own_row() {
    let Some((e, ws)) = one_workspace("api_settings").await else {
        return;
    };
    let api = new_api(&e, &ws, "Payments").await;
    let path = format!("/api/collections/{api}/settings");
    let what = |v: &Value| (v["kind"].clone(), v["name"].clone(), v["id"].clone());
    let want = (json!("api"), json!("Payments"), json!(api));
    assert_eq!(what(&e.get(OWNER, &path).await.want(200)), want);
    for _ in 0..2 {
        // The second save updates the same row.
        let v = e
            .call(OWNER, "PUT", &path, json!({"name": "Ignored", "variables": [{"key": "v", "value": "1", "enabled": true}]}))
            .await
            .want(200);
        assert_eq!(what(&v), want);
        assert_eq!(v["variables"].as_array().unwrap().len(), 1);
    }
    let rows = "SELECT count(*) FROM collections WHERE api_id::text = $1";
    assert_eq!(e.count(rows, &[&api]).await, 1);
    // An API's row is not a collection someone can rename, delete or put requests in.
    let row = e
        .text(
            "SELECT id::text FROM collections WHERE api_id::text = $1",
            &[&api],
        )
        .await;
    for id in [&api, &row] {
        let path = format!("/api/collections/{id}");
        e.call(OWNER, "PATCH", &path, json!({"name": "x"}))
            .await
            .want(404);
        e.call(OWNER, "DELETE", &path, Value::Null).await.want(204);
        e.call(OWNER, "POST", "/api/requests", json!({"collectionId": id}))
            .await
            .refused(400, "Collection not found");
    }
    assert_eq!(e.count(rows, &[&api]).await, 1);
    e.drop_db().await;
}

/// TestExamples.
#[tokio::test]
async fn examples_are_saved_listed_and_deleted() {
    let Some((e, _)) = one_workspace("examples").await else {
        return;
    };
    let r = id_of(&e.new_request(OWNER, json!({"name": "r"})).await);
    let path = format!("/api/requests/{r}/examples");
    assert_eq!(e.get(OWNER, &path).await.text, "[]\n");
    let header = json!([{"key": "Content-Type", "value": "application/json", "enabled": true}]);
    let made = e
        .call(OWNER, "POST", &path, json!({"name": "Not found", "status": 404, "body": "{\"error\":\"nope\"}", "headers": header}))
        .await
        .want(201);
    let made = id_of(&made);
    e.call(OWNER, "POST", &path, json!({"name": " "}))
        .await
        .want(201);
    let list = e.get(OWNER, &path).await.want(200);
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(list[0]["id"], made.as_str());
    assert_eq!(
        (&list[0]["name"], &list[0]["status"]),
        (&json!("Not found"), &json!(404))
    );
    assert_eq!(
        (&list[0]["body"], &list[0]["headers"]),
        (&json!("{\"error\":\"nope\"}"), &header)
    );
    assert!(list[0]["createdAt"].as_str().unwrap().starts_with("20"));
    assert_eq!(
        (&list[1]["name"], &list[1]["headers"]),
        (&json!("Example"), &json!([]))
    );

    let example = format!("/api/examples/{made}");
    e.call(OWNER, "DELETE", &example, Value::Null)
        .await
        .want(204);
    let list = e.get(OWNER, &path).await.want(200);
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_ne!(list[0]["id"], made.as_str());
    let not_found = "Request not found";
    let missing = format!("/api/requests/{MISSING}/examples");
    e.call(OWNER, "POST", &missing, json!({"name": "x"}))
        .await
        .refused(404, not_found);
    // A status the column can't hold is refused, not wrapped.
    e.call(OWNER, "POST", &path, json!({"status": 3_000_000_000_i64}))
        .await
        .refused(404, not_found);
    // createdAt is not used, but it has to be a time.
    e.call(
        OWNER,
        "POST",
        &path,
        json!({"createdAt": "2026-13-01T00:00:00Z"}),
    )
    .await
    .refused(
        400,
        "Invalid JSON: parsing time \"2026-13-01T00:00:00Z\": month out of range",
    );
    e.drop_db().await;
}

// ----- requests_test.go -----

fn full_request() -> Value {
    json!({"kind": "http", "folder": "Users", "name": "List users", "method": "post", "url": "{{base_url}}/v1/users",
        "params": [{"key": "limit", "value": "20", "enabled": true},
            {"key": "cursor", "value": "{{next}}", "description": "next page", "enabled": false}],
        "headers": [{"key": "Accept", "value": "application/json", "enabled": true}],
        "bodyMode": "json", "body": "{\n  \"name\": \"Zoë\",\n  \"emoji\": \"✓\"\n}",
        "auth": {"type": "bearer", "token": "{{secret_key}}"},
        "preScript": "env.set('a', '1');", "postScript": "test('ok', () => expect(res.status).toBe(200));",
        "settings": {"followRedirects": false, "timeoutMs": 1500},
        "formData": [{"key": "file", "value": "aGVsbG8=", "type": "file", "fileName": "hello.txt", "contentType": "text/plain", "enabled": true}],
        "bodyFile": {"name": "blob.bin", "contentType": "application/octet-stream", "data": "AAEC"},
        "messages": [{"name": "ping", "body": "{}"}]})
}

/// TestRequestSavedIsWhatIsLoaded.
#[tokio::test]
async fn a_request_saved_is_what_is_loaded() {
    let Some((e, _)) = one_workspace("req_saved").await else {
        return;
    };
    let created = e.new_request(OWNER, full_request()).await;
    let path = format!("/api/requests/{}", id_of(&created));
    let loaded = e.get(OWNER, &path).await.want(200);
    assert_eq!(created, loaded);
    let mut want = full_request();
    want["method"] = json!("POST"); // stored in upper case
    for k in ["id", "updatedAt"] {
        assert!(loaded[k].as_str().is_some_and(|v| !v.is_empty()), "{k}");
        want[k] = loaded[k].clone();
    }
    for k in ["apiId", "collectionId"] {
        want[k] = Value::Null;
    }
    want["operationKey"] = json!("");
    assert_eq!(loaded, want);
    let keys: Vec<&String> = loaded.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "id",
            "apiId",
            "collectionId",
            "kind",
            "folder",
            "name",
            "method",
            "url",
            "params",
            "headers",
            "bodyMode",
            "body",
            "auth",
            "preScript",
            "postScript",
            "settings",
            "operationKey",
            "formData",
            "bodyFile",
            "messages",
            "updatedAt"
        ]
    );
    // What was loaded can be saved as it is.
    let again = e.call(OWNER, "PUT", &path, loaded.clone()).await.want(200);
    want["updatedAt"] = again["updatedAt"].clone();
    assert_eq!(again, want);
    e.drop_db().await;
}

/// Go keeps messages as the JSON it was sent: a number that fits no float, and a trailing zero,
/// come back as they were.
#[tokio::test]
async fn websocket_messages_keep_their_numbers() {
    let Some((e, _)) = one_workspace("req_messages").await else {
        return;
    };
    let body = r#"{"kind": "websocket", "messages": [{"n": 12345678901234567890123, "p": 1.10, "s": "a, b: <c>"}]}"#;
    let want = r#""messages":[{"n":12345678901234567890123,"p":1.10,"s":"a, b: @u003cc@u003e"}],"#
        .replace('@', r"\");
    let a = e
        .send(OWNER, "POST", "/api/requests", Some(body.into()), &[])
        .await;
    let id = id_of(&a.want(201));
    assert!(a.text.contains(&want), "{}", a.text);
    let path = format!("/api/requests/{id}");
    let a = e.get(OWNER, &path).await;
    assert!(a.text.contains(&want), "{}", a.text);
    let a = e.send(OWNER, "PUT", &path, Some(body.into()), &[]).await;
    assert!(a.text.contains(&want), "{}", a.text);
    e.drop_db().await;
}

/// TestRequestCreateDefaults.
#[tokio::test]
async fn a_new_request_has_defaults() {
    let Some((e, _)) = one_workspace("req_defaults").await else {
        return;
    };
    let d = e
        .new_request(OWNER, json!({"kind": "something-else"}))
        .await;
    let want = json!({"id": d["id"], "apiId": null, "collectionId": null, "kind": "http", "folder": "", "name": "Untitled request",
        "method": "GET", "url": "", "params": [], "headers": [], "bodyMode": "none", "body": "", "auth": {"type": "inherit"},
        "preScript": "", "postScript": "", "settings": {}, "operationKey": "", "formData": [], "bodyFile": null, "messages": [],
        "updatedAt": d["updatedAt"]});
    assert_eq!(d, want);
    let ws = e
        .new_request(
            OWNER,
            json!({"kind": "websocket", "url": "wss://echo.test"}),
        )
        .await;
    assert_eq!(ws["kind"], "websocket");
    e.drop_db().await;
}

/// TestRequestUpdate and TestRequestDelete.
#[tokio::test]
async fn a_request_is_updated_and_deleted() {
    let Some((e, _)) = one_workspace("req_update").await else {
        return;
    };
    let d = e.new_request(OWNER, full_request()).await;
    let path = format!("/api/requests/{}", id_of(&d));
    let mut change = json!({"name": "Renamed", "method": "patch", "url": "https://api.test/v2", "bodyMode": "none",
        "headers": [{"key": "X-New", "value": "1", "enabled": true}], "auth": {"type": "none"}});
    let updated = e.call(OWNER, "PUT", &path, change.clone()).await.want(200);
    let loaded = e.get(OWNER, &path).await.want(200);
    assert_eq!(updated, loaded);
    for (k, want) in [
        ("name", json!("Renamed")),
        ("method", json!("PATCH")),
        ("url", json!("https://api.test/v2")),
        ("auth", json!({"type": "none"})),
        ("body", json!("")),
        ("headers", change["headers"].clone()),
        // The update replaces every list: what was not sent is gone.
        ("params", json!([])),
        ("formData", json!([])),
        ("messages", json!([])),
        ("bodyFile", Value::Null),
        ("preScript", json!("")),
        ("settings", json!({})),
        // An empty folder leaves the request where it is.
        ("folder", json!("Users")),
    ] {
        assert_eq!(loaded[k], want, "{k}");
    }
    let time = |v: &Value| {
        v["updatedAt"]
            .as_str()
            .unwrap()
            .parse::<chrono::DateTime<chrono::Utc>>()
            .unwrap()
    };
    assert!(time(&loaded) > time(&d));
    change["folder"] = json!("Admin");
    let v = e.call(OWNER, "PUT", &path, change).await.want(200);
    assert_eq!(v["folder"], "Admin");

    let kept = e.new_request(OWNER, json!({"name": "Kept"})).await;
    // Deleting what is already gone is not an error.
    for _ in 0..2 {
        e.call(OWNER, "DELETE", &path, Value::Null).await.want(204);
        e.get(OWNER, &path).await.want(404);
    }
    e.get(OWNER, &format!("/api/requests/{}", id_of(&kept)))
        .await
        .want(200);
    e.drop_db().await;
}

/// TestRequestsAreListedInTheTree, with an API's requests.
#[tokio::test]
async fn requests_are_listed_in_the_tree() {
    let Some((e, ws)) = one_workspace("req_tree").await else {
        return;
    };
    let col = e.new_collection(OWNER, "Orders").await;
    for r in [
        json!({"name": "First", "collectionId": col, "folder": "A"}),
        json!({"name": "Second", "collectionId": col, "folder": "A"}),
        json!({"name": "Socket", "collectionId": col, "folder": "B", "kind": "websocket"}),
        json!({"name": "Loose", "method": "delete", "folder": "Scratch"}),
    ] {
        e.new_request(OWNER, r).await;
    }
    let old = new_api(&e, &ws, "Old").await;
    e.exec(
        "UPDATE apis SET status = 'deprecated', current_version = 'v2.3.1' WHERE id::text = $1",
        &[&old],
    )
    .await;
    let pay = new_api(&e, &ws, "Pay").await;
    e.exec(
        "UPDATE apis SET current_version = '', draft_version = '3.0' WHERE id::text = $1",
        &[&pay],
    )
    .await;
    let charge = e
        .new_request(
            OWNER,
            json!({"name": "Charge", "apiId": pay, "folder": "Charges"}),
        )
        .await;
    e.exec(
        "UPDATE requests SET operation_key = 'POST /charges' WHERE id::text = $1",
        &[&id_of(&charge)],
    )
    .await;

    let tree = e.get(OWNER, "/api/collections").await.want(200);
    let heads: Vec<(&str, &str, &str)> = tree
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["kind"].as_str().unwrap(),
                c["name"].as_str().unwrap(),
                c["version"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        heads,
        [
            ("api", "Pay", "v3"),
            ("api", "Old", "v2"),
            ("collection", "Orders", ""),
            ("scratch", "Scratch", "")
        ]
    );
    assert_eq!(
        request_names(&tree),
        ["Charge", "First", "Second", "Socket", "Loose"]
    );
    assert_eq!(
        tree[0]["folders"][0]["requests"][0]["operationKey"],
        "POST /charges"
    );
    let f = &tree[2]["folders"];
    assert_eq!((&f[0]["name"], &f[1]["name"]), (&json!("A"), &json!("B")));
    assert_eq!(f[1]["requests"][0]["method"], "WS");
    // "Scratch" is already the collection's name.
    assert_eq!(tree[3]["folders"][0]["name"], "");
    assert_eq!(tree[3]["folders"][0]["requests"][0]["method"], "DELETE");
    e.drop_db().await;
}

/// TestRequestCannotUseAnotherWorkspacesAPI.
#[tokio::test]
async fn a_request_cannot_use_another_workspaces_api() {
    let Some((e, ws)) = one_workspace("req_foreign_api").await else {
        return;
    };
    let other = e.workspace("Other").await;
    let theirs = new_api(&e, &other, "Theirs").await;
    e.call(
        OWNER,
        "POST",
        "/api/requests",
        json!({"name": "x", "apiId": theirs}),
    )
    .await
    .refused(400, "API not found");
    // A row that got there some other way still stays out of the owner's tree.
    let mine = new_api(&e, &ws, "Mine").await;
    e.exec("INSERT INTO requests (workspace_id, api_id, name, method, url) VALUES ($1::uuid, $2::uuid, 'foreign', 'GET', 'x')", &[&other, &mine]).await;
    let tree = e.get(OWNER, "/api/collections").await;
    tree.want(200);
    assert!(!tree.text.contains("foreign"), "{}", tree.text);
    e.drop_db().await;
}

fn file_of(n: usize) -> String {
    STANDARD.encode(vec![0u8; n])
}

/// TestRequestRefusals and TestRequestTakesAFileOfExactlyTenMB, without the sends.
#[tokio::test]
async fn request_refusals_and_size_limits() {
    let Some((e, _)) = one_workspace("req_refuse").await else {
        return;
    };
    let other = e.workspace("Other").await;
    let foreign = e
        .text("INSERT INTO collections (workspace_id, name) VALUES ($1::uuid, 'Theirs') RETURNING id::text", &[&other])
        .await;
    let a = e
        .send(
            OWNER,
            "POST",
            "/api/requests",
            Some("{not json".into()),
            &[],
        )
        .await;
    assert!(
        a.want(400)["error"]
            .as_str()
            .unwrap()
            .starts_with("Invalid JSON: ")
    );
    for id in [foreign.as_str(), ""] {
        e.call(
            OWNER,
            "POST",
            "/api/requests",
            json!({"name": "x", "collectionId": id}),
        )
        .await
        .refused(400, "Collection not found");
    }
    assert_eq!(e.count("SELECT count(*) FROM requests", &[]).await, 0);

    let d = e
        .new_request(OWNER, json!({"name": "small", "body": "kept"}))
        .await;
    let path = format!("/api/requests/{}", id_of(&d));
    let form = |a: usize, b: usize| json!({"name": "big", "formData": [{"key": "a", "type": "file", "value": file_of(a)}, {"key": "b", "type": "file", "value": file_of(b)}]});
    let body_file =
        |n: usize| json!({"name": "ten", "bodyFile": {"name": "ten.bin", "data": file_of(n)}});
    for big in [body_file(TEN_MB + 1), form(TEN_MB / 2, TEN_MB / 2 + 1)] {
        e.call(OWNER, "POST", "/api/requests", big.clone())
            .await
            .refused(413, FILES_TOO_BIG);
        e.call(OWNER, "PUT", &path, big)
            .await
            .refused(413, FILES_TOO_BIG);
    }
    // Over the cap for a request with files (16 MB), in a field the file check does not count.
    let huge = json!({"name": "huge", "body": "A".repeat(16 << 20)});
    let too_large = "The request is too large: it can be up to 16 MB";
    e.call(OWNER, "POST", "/api/requests", huge.clone())
        .await
        .refused(413, too_large);
    e.call(OWNER, "PUT", &path, huge)
        .await
        .refused(413, too_large);
    // Other endpoints keep the 5 MB cap.
    e.call(
        OWNER,
        "POST",
        "/api/collections",
        json!({"name": "A".repeat(5 << 20)}),
    )
    .await
    .refused(413, "The request is too large: it can be up to 5 MB");
    assert_eq!(
        e.count("SELECT count(*) FROM requests WHERE body = 'kept'", &[])
            .await,
        1
    );
    assert_eq!(e.count("SELECT count(*) FROM requests", &[]).await, 1);

    // Exactly 10 MB, in one file or split over two fields, is taken and stored whole.
    e.call(OWNER, "POST", "/api/requests", body_file(TEN_MB))
        .await
        .want(201);
    let v = e
        .call(OWNER, "PUT", &path, body_file(TEN_MB))
        .await
        .want(200);
    assert_eq!(
        v["bodyFile"]["data"].as_str().unwrap().len(),
        file_of(TEN_MB).len()
    );
    let v = e
        .call(OWNER, "PUT", &path, form(TEN_MB / 2, TEN_MB / 2))
        .await
        .want(200);
    assert_eq!(
        v["formData"][1]["value"].as_str().unwrap().len(),
        file_of(TEN_MB / 2).len()
    );

    let missing = format!("/api/requests/{MISSING}");
    let not_found = "Request not found";
    e.get(OWNER, &missing).await.refused(404, not_found);
    e.call(OWNER, "PUT", &missing, json!({"name": "x"}))
        .await
        .refused(404, not_found);
    e.get(OWNER, "/api/requests/not-a-uuid")
        .await
        .refused(404, not_found);
    e.drop_db().await;
}

/// Go's search (no Go test): the caller's workspace only, requests by name or URL, then APIs.
#[tokio::test]
async fn search_finds_requests_and_apis() {
    let Some((e, ws)) = one_workspace("search").await else {
        return;
    };
    let other = e.workspace("Other").await;
    let pay = new_api(&e, &ws, "Pay Orders").await;
    new_api(&e, &other, "Their orders").await;
    let charge = e
        .new_request(OWNER, json!({"name": "Charge", "apiId": pay, "method": "post", "url": "https://x.test/ORDERS"}))
        .await;
    let list = e.new_request(OWNER, json!({"name": "List orders"})).await;
    e.new_request(OWNER, json!({"name": "Other thing"})).await;
    let a = e.get(OWNER, "/api/search?q=+orders%20").await;
    assert_eq!(
        a.want(200),
        json!([
            {"kind": "request", "id": charge["id"], "title": "Charge", "meta": "Pay Orders", "method": "POST"},
            {"kind": "request", "id": list["id"], "title": "List orders", "meta": "", "method": "GET"},
            {"kind": "api", "id": pay, "title": "Pay Orders", "meta": "draft", "method": ""}
        ])
    );
    assert_eq!(e.get(OWNER, "/api/search?q=nothing").await.text, "[]\n");
    // Without q everything matches, up to 8 requests and 5 APIs.
    for i in 0..9 {
        e.new_request(OWNER, json!({"name": format!("R{i}")})).await;
    }
    let all = e.get(OWNER, "/api/search").await.want(200);
    assert_eq!(all.as_array().unwrap().len(), 9);
    e.drop_db().await;
}

// ----- permissions_test.go -----

/// Acme (olivia owns it, edith edits, victor views) and Other (mallory owns it); nomad is in
/// neither. What a call is aimed at is Acme's.
struct World {
    e: Env,
    acme: String,
    other: String,
    request: String,
    collection: String,
    example: String,
}

struct Endpoint {
    method: &'static str,
    path: String,
    body: Value,
    /// What an editor gets.
    ok: u16,
}

impl Endpoint {
    fn writes(&self) -> bool {
        self.method != "GET"
    }
}

impl World {
    async fn new(name: &str) -> Option<World> {
        let e = setup(name).await?;
        for u in ["olivia", "edith", "victor", "mallory", "nomad"] {
            e.user(u).await;
        }
        let (acme, other) = (e.workspace("Acme").await, e.workspace("Other").await);
        e.join(&acme, "olivia", "owner").await;
        e.join(&acme, "edith", "editor").await;
        e.join(&acme, "victor", "viewer").await;
        e.join(&other, "mallory", "owner").await;
        let collection = e.new_collection(OWNER, "Acme orders").await;
        let r =
            json!({"name": "Acme request", "url": "https://acme.test", "collectionId": collection});
        let request = id_of(&e.new_request(OWNER, r).await);
        let path = format!("/api/requests/{request}/examples");
        let x = e
            .call(OWNER, "POST", &path, json!({"name": "Acme example"}))
            .await
            .want(201);
        Some(World {
            acme,
            other,
            request,
            collection,
            example: id_of(&x),
            e,
        })
    }

    fn endpoints(&self) -> Vec<Endpoint> {
        let (r, c) = (
            format!("/api/requests/{}", self.request),
            format!("/api/collections/{}", self.collection),
        );
        let name = json!({"name": "Acme orders"});
        [
            ("GET", "/api/collections".to_string(), Value::Null, 200),
            ("GET", r.clone(), Value::Null, 200),
            ("GET", format!("{r}/examples"), Value::Null, 200),
            ("GET", format!("{c}/settings"), Value::Null, 200),
            ("GET", format!("{c}/export"), Value::Null, 200),
            ("GET", "/api/search?q=acm".into(), Value::Null, 200),
            ("POST", "/api/requests".into(), json!({"name": "new"}), 201),
            (
                "PUT",
                r.clone(),
                json!({"name": "Acme request", "method": "GET", "url": "https://acme.test"}),
                200,
            ),
            ("POST", format!("{r}/examples"), json!({"name": "e"}), 201),
            (
                "POST",
                "/api/collections".into(),
                json!({"name": "new"}),
                201,
            ),
            (
                "POST",
                "/api/collections/import".into(),
                json!({"format": "curl", "data": "curl https://x.test"}),
                201,
            ),
            ("PATCH", c.clone(), name.clone(), 204),
            ("PUT", format!("{c}/settings"), name, 200),
            // Deletes last: they remove what the calls above use.
            (
                "DELETE",
                format!("/api/examples/{}", self.example),
                Value::Null,
                204,
            ),
            ("DELETE", r, Value::Null, 204),
            ("DELETE", c, Value::Null, 204),
        ]
        .into_iter()
        .map(|(method, path, body, ok)| Endpoint {
            method,
            path,
            body,
            ok,
        })
        .collect()
    }

    async fn call(&self, token: &str, ep: &Endpoint, headers: &[&str]) -> Answer {
        let body = (!ep.body.is_null()).then(|| ep.body.to_string());
        self.e.send(token, ep.method, &ep.path, body, headers).await
    }

    /// Everything stored, to prove a refused call changed nothing.
    async fn snapshot(&self) -> String {
        self.e
            .text(
                "SELECT concat_ws(' | ',
                    (SELECT string_agg(r::text, ',' ORDER BY id) FROM requests r),
                    (SELECT string_agg(c::text, ',' ORDER BY id) FROM collections c),
                    (SELECT string_agg(x::text, ',' ORDER BY id) FROM request_examples x))",
                &[],
            )
            .await
    }
}

/// TestNotSignedIn, TestSomeoneInNoWorkspace and TestAdminTokenIsNotAWorkspaceSignIn.
#[tokio::test]
async fn without_a_sign_in_or_a_workspace_nothing_answers() {
    let Some(w) = World::new("perm_none").await else {
        return;
    };
    sqlx::query("INSERT INTO admin_tokens (name, prefix, last4, hash, created_by) VALUES ('ci', 'sa_test', 'oken', $1, 'olivia')")
        .bind(hash_token("sa_test-admin-token"))
        .execute(&w.e.pool)
        .await
        .unwrap();
    let before = w.snapshot().await;
    for ep in w.endpoints() {
        for token in ["", "sd_made-up", "rk_made_up"] {
            let a = w.call(token, &ep, &[]).await;
            a.want(401);
            assert!(!a.text.to_lowercase().contains("acme"), "{}", a.text);
        }
        w.call("sd_nomad", &ep, &[])
            .await
            .refused(403, "You're not a member of any workspace");
        w.call("sa_test-admin-token", &ep, &[])
            .await
            .refused(403, "Admin tokens work only with /api/admin and /scim/v2");
    }
    assert_eq!(w.snapshot().await, before);
    w.e.drop_db().await;
}

/// TestEditorAndOwnerMayWrite and TestViewerReadsButCannotWrite.
#[tokio::test]
async fn editors_write_and_viewers_only_read() {
    let Some(w) = World::new("perm_roles").await else {
        return;
    };
    let before = w.snapshot().await;
    for ep in w.endpoints() {
        let a = w.call("sd_victor", &ep, &[]).await;
        if ep.writes() {
            a.refused(403, VIEW_ONLY);
        } else {
            a.want(ep.ok);
        }
    }
    assert_eq!(w.snapshot().await, before);
    for ep in w.endpoints() {
        w.call("sd_edith", &ep, &[]).await.want(ep.ok);
    }
    w.e.drop_db().await;
}

/// TestMemberOfAnotherWorkspaceSeesAndChangesNothing and the X-Workspace refusals.
#[tokio::test]
async fn another_workspaces_member_sees_and_changes_nothing() {
    let Some(w) = World::new("perm_other").await else {
        return;
    };
    let before = w.snapshot().await;
    let acme = format!("X-Workspace: {}", w.acme);
    for ep in w.endpoints() {
        w.call("sd_mallory", &ep, &[&acme])
            .await
            .refused(403, "You're not a member of that workspace");
    }
    assert_eq!(w.snapshot().await, before);
    for ep in w.endpoints() {
        let a = w.call("sd_mallory", &ep, &[]).await;
        assert!(!a.text.to_lowercase().contains("acme"), "{}", a.text);
        let named = ep.path.contains(&w.request) || ep.path.contains(&w.collection);
        if ep.method == "GET" && ep.path.ends_with("/examples") {
            assert_eq!(a.text, "[]\n");
        } else if named && ep.method != "DELETE" {
            a.want(404);
        }
    }
    w.e.call(
        "sd_mallory",
        "POST",
        "/api/requests",
        json!({"collectionId": w.collection}),
    )
    .await
    .refused(400, "Collection not found");
    // Mallory's own creations went to Other (two requests: one created, one imported); nothing
    // of Acme's changed.
    for (table, made) in [("requests", 2), ("collections", 1)] {
        let n =
            w.e.count(
                &format!("SELECT count(*) FROM {table} WHERE workspace_id::text = $1"),
                &[&w.other],
            )
            .await;
        assert_eq!(n, made, "{table}");
        w.e.exec(
            &format!("DELETE FROM {table} WHERE workspace_id::text = $1"),
            &[&w.other],
        )
        .await;
    }
    assert_eq!(w.snapshot().await, before);
    w.e.drop_db().await;
}

/// TestXWorkspaceHeader: the role and the data are the chosen workspace's.
#[tokio::test]
async fn the_x_workspace_header_picks_the_workspace() {
    let Some(w) = World::new("perm_header").await else {
        return;
    };
    let third = w.e.workspace("Third").await;
    w.e.join(&third, "edith", "viewer").await;
    w.e.exec("INSERT INTO requests (workspace_id, name, method, url) VALUES ($1::uuid, 'Third request', 'GET', 'https://third.test')", &[&third]).await;
    let (acme, third) = (
        format!("X-Workspace: {}", w.acme),
        format!("X-Workspace: {third}"),
    );
    for (header, name) in [(&acme, "Acme request"), (&third, "Third request")] {
        let a =
            w.e.send("sd_edith", "GET", "/api/collections", None, &[header])
                .await;
        assert_eq!(request_names(&a.want(200)), [name]);
    }
    let body = Some(r#"{"name":"n"}"#.to_string());
    let post = |h| {
        w.e.send("sd_edith", "POST", "/api/requests", body.clone(), h)
    };
    let (in_third, in_acme): ([&str; 1], [&str; 1]) = ([&third], [&acme]);
    post(&in_third).await.refused(403, VIEW_ONLY);
    post(&in_acme).await.want(201);
    let path = format!("/api/requests/{}", w.request);
    w.e.send("sd_edith", "GET", &path, None, &[&third])
        .await
        .want(404);
    w.e.drop_db().await;
}

/// TestCookieSessionNeedsTheAppHeaderForWrites and TestAPIKeyScopes.
#[tokio::test]
async fn browser_sessions_and_api_keys_are_held_to_their_rules() {
    let Some(w) = World::new("perm_keys").await else {
        return;
    };
    let cookie = "Cookie: requara_session=sd_edith";
    let read = w.e.api_key("edith", "read", "collections:read").await;
    let write = w.e.api_key("edith", "write", "collections:write").await;
    let before = w.snapshot().await;
    for ep in w.endpoints() {
        let status = if ep.writes() { 403 } else { ep.ok };
        // A write from another site's page carries the cookie but not our header.
        w.call("", &ep, &[cookie]).await.want(status);
        w.call(&read, &ep, &[]).await.want(status);
        if !ep.writes() {
            w.call(&write, &ep, &[]).await.want(403);
        }
    }
    assert_eq!(w.snapshot().await, before);
    for ep in w.endpoints().iter().filter(|ep| ep.writes()) {
        if ep.method == "DELETE" {
            break;
        }
        w.call("", ep, &[cookie, "X-Requested-With: requara"])
            .await
            .want(ep.ok);
        w.call(&write, ep, &[]).await.want(ep.ok);
    }
    // A send and a collection run need runs:write (Go's TestAPIKeyScopes): neither the read nor
    // the write key has it, so nothing is sent and no History is written.
    let send = format!("/api/requests/{}/send", w.request);
    let run = format!("/api/collections/{}/run", w.collection);
    for key in [&read, &write] {
        for path in [&send, &run] {
            w.e.send(key, "POST", path, None, &[])
                .await
                .refused(403, "This API key doesn't have the scope for this call");
        }
    }
    assert_eq!(w.e.count("SELECT count(*) FROM history", &[]).await, 0);
    let runs = w.e.api_key("edith", "runs", "runs:write").await;
    w.e.send(&runs, "POST", &run, None, &[]).await.want(200);
    w.e.drop_db().await;
}

/// chi's 405, and no HEAD for a GET route.
#[tokio::test]
async fn other_methods_are_chis_405() {
    let Some((e, _)) = one_workspace("methods").await else {
        return;
    };
    for (method, path, allow) in [
        ("HEAD", "/api/collections", vec!["GET", "POST"]),
        ("PUT", "/api/collections", vec!["GET", "POST"]),
        ("GET", "/api/collections/x", vec!["DELETE", "PATCH"]),
        ("DELETE", "/api/collections/x/settings", vec!["GET", "PUT"]),
        ("GET", "/api/requests", vec!["POST"]),
        ("PATCH", "/api/requests/x", vec!["DELETE", "GET", "PUT"]),
        ("PUT", "/api/requests/x/examples", vec!["GET", "POST"]),
        ("GET", "/api/examples/x", vec!["DELETE"]),
        ("HEAD", "/api/search", vec!["GET"]),
    ] {
        let a = e.send("", method, path, None, &[]).await;
        assert_eq!(a.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
        let got: Vec<_> = a.headers.get_all("allow").iter().collect();
        assert_eq!(got, allow, "{method} {path}");
        assert_eq!(a.text, "");
    }
    e.drop_db().await;
}

// ----- audit_writes_test.go -----

/// TestWritesAreAudited (its MCP half is the audit layer's) and TestFailedWritesAreNotAudited.
#[tokio::test]
async fn writes_that_change_something_are_audited() {
    let Some(w) = World::new("audit").await else {
        return;
    };
    let key = w.e.api_key("edith", "ci", "full access").await;
    let key_id =
        w.e.text("SELECT id::text FROM api_keys WHERE name = 'ci'", &[])
            .await;
    let c = id_of(
        &w.e.call(&key, "POST", "/api/collections", json!({"name": "By key"}))
            .await
            .want(201),
    );
    let r = id_of(
        &w.e.new_request(&key, json!({"name": "r", "collectionId": c}))
            .await,
    );
    let (cp, rp) = (
        format!("/api/collections/{c}"),
        format!("/api/requests/{r}"),
    );
    let x = id_of(
        &w.e.call(
            &key,
            "POST",
            &format!("{rp}/examples"),
            json!({"name": "ex"}),
        )
        .await
        .want(201),
    );
    w.e.call(&key, "PUT", &rp, json!({"name": "r2"}))
        .await
        .want(200);
    w.e.call(&key, "PUT", &format!("{cp}/settings"), json!({}))
        .await
        .want(200);
    w.e.call(&key, "PATCH", &cp, json!({"name": " Renamed "}))
        .await
        .want(204);
    w.e.call(&key, "DELETE", &format!("/api/examples/{x}"), Value::Null)
        .await
        .want(204);
    w.e.call(&key, "DELETE", &rp, Value::Null).await.want(204);
    for (action, kind, target, label) in [
        ("collection.created", "collection", &c, "By key"),
        ("request.created", "request", &r, "r"),
        ("example.created", "example", &x, "ex"),
        ("request.updated", "request", &r, "r2"),
        ("collection.updated", "collection", &c, "By key"),
        ("collection.renamed", "collection", &c, "Renamed"),
        ("example.deleted", "example", &x, "ex"),
        ("request.deleted", "request", &r, "r2"),
    ] {
        let n = w
            .e
            .audit_rows(
                1,
                "action=$1 AND target_type=$2 AND target_id=$3 AND target_label=$4 AND actor_id='edith' AND outcome='success'
                 AND workspace_id::text=$5 AND ip='10.0.0.9' AND details=jsonb_build_object('apiKeyId', $6::text)",
                &[action, kind, target, label, &w.acme, &key_id],
            )
            .await;
        assert_eq!(n, 1, "{action}");
    }
    w.e.call("sd_edith", "DELETE", &cp, Value::Null)
        .await
        .want(204);
    let n =
        w.e.audit_rows(
            1,
            "action='collection.deleted' AND target_id=$1 AND target_label='Renamed' AND details='{}'",
            &[&c],
        )
        .await;
    assert_eq!(n, 1);

    // Reads, and writes that change nothing, add no row.
    let before = w.e.count("SELECT count(*) FROM audit_events", &[]).await;
    w.e.get(&key, "/api/collections").await.want(200);
    let missing = |what: &str| format!("/api/{what}/{MISSING}");
    w.e.call(&key, "PATCH", &missing("collections"), json!({"name": "X"}))
        .await
        .want(404);
    for what in ["collections", "requests", "examples"] {
        w.e.call(&key, "DELETE", &missing(what), Value::Null)
            .await
            .want(204);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        w.e.count("SELECT count(*) FROM audit_events", &[]).await,
        before
    );
    w.e.drop_db().await;
}

#[tokio::test]
async fn a_bruno_collection_is_imported_with_its_environments() {
    let Some((e, ws)) = one_workspace("coll_import").await else {
        return;
    };
    e.call(
        OWNER,
        "POST",
        "/api/environments",
        json!({"name": "Development"}),
    )
    .await
    .want(201);
    let data = include_str!("../engine/tests/fixtures/import/bruno-export.json");
    let v = e
        .call(
            OWNER,
            "POST",
            "/api/collections/import",
            json!({"format": "postman", "data": data}),
        )
        .await
        .want(201);
    assert_eq!(
        (&v["name"], &v["requests"], &v["environments"]),
        (&json!("Shop API"), &json!(6), &json!(2))
    );
    assert!(v["leftOut"].as_array().is_some_and(|l| !l.is_empty()));
    let names = e
        .text(
            "SELECT string_agg(name, ',' ORDER BY name) FROM environments WHERE workspace_id=$1::uuid",
            &[&ws],
        )
        .await;
    assert_eq!(names, "Development,Development (2),Production");
    let vars = e
        .text(
            "SELECT string_agg(v.key || '=' || v.value || ':' || v.kind, ',' ORDER BY v.sort) FROM env_vars v JOIN environments n ON n.id=v.env_id WHERE n.name=$1",
            &["Production"],
        )
        .await;
    assert_eq!(
        vars,
        "base_url=https://api.example.com:default,token=:secret"
    );
    let audited = e
        .audit_rows(
            3,
            "action IN ($1, 'collection.imported')",
            &["environment.created"],
        )
        .await;
    assert!(audited >= 3);

    // A key that may not write environments imports the collection alone.
    let key = e.api_key("olivia", "importer", "collections:write").await;
    let body = json!({"format": "postman", "data": data});
    let v = e
        .call(&key, "POST", "/api/collections/import", body)
        .await
        .want(201);
    assert_eq!((&v["requests"], &v["environments"]), (&json!(6), &json!(0)));
    let left = v["leftOut"].to_string();
    assert!(left.contains("environments:write scope"), "{left}");
    assert_eq!(e.count("SELECT count(*) FROM environments", &[]).await, 3);
    e.drop_db().await;
}

// ----- version history -----

/// What a request held for longer than the retention can still be brought back after an edit.
#[tokio::test]
async fn the_version_an_edit_replaced_outlives_its_own_age() {
    let Some((e, _)) = one_workspace("versions_age").await else {
        return;
    };
    let mut r = e.new_request(OWNER, json!({"name": "Old"})).await;
    let id = id_of(&r);
    e.exec(
        "UPDATE requests SET updated_at = now() - interval '200 days'",
        &[],
    )
    .await;
    r["name"] = json!("New");
    e.call(OWNER, "PUT", &format!("/api/requests/{id}"), r)
        .await
        .want(200);
    requara_server::jobs::schedule::prune(&e.pool, 0).await;
    let v = versions_of(&e, &id).await;
    assert_eq!(v.len(), 2, "{v:?}");
    assert_eq!(v[1]["action"], "original");

    // Replaced longer ago than that, it goes; the newest stays.
    e.exec(
        "UPDATE request_versions SET created_at = created_at - interval '91 days'",
        &[],
    )
    .await;
    requara_server::jobs::schedule::prune(&e.pool, 0).await;
    let v = versions_of(&e, &id).await;
    assert_eq!(v.len(), 1, "{v:?}");
    assert_eq!(v[0]["action"], "saved");
    e.drop_db().await;
}

/// The versions of a request, newest first.
async fn versions_of(e: &Env, id: &str) -> Vec<Value> {
    e.get(OWNER, &format!("/api/requests/{id}/versions"))
        .await
        .want(200)["versions"]
        .as_array()
        .unwrap()
        .clone()
}

#[tokio::test]
async fn a_save_keeps_a_version_and_an_old_one_comes_back_without_holding_secrets() {
    let Some((e, _)) = one_workspace("versions").await else {
        return;
    };
    let mut r = e
        .new_request(
            OWNER,
            json!({"name": "Get order", "url": "https://api.test/1",
                   "auth": {"type": "bearer", "token": "literal-token-1"},
                   "bodyMode": "binary", "bodyFile": {"name": "a.bin", "contentType": "x/y", "data": "aGVsbG8="}}),
        )
        .await;
    let id = id_of(&r);
    assert!(versions_of(&e, &id).await.is_empty());

    // Saving it as it is keeps nothing.
    let path = format!("/api/requests/{id}");
    r = e.call(OWNER, "PUT", &path, r.clone()).await.want(200);
    assert!(versions_of(&e, &id).await.is_empty());

    r["url"] = json!("https://api.test/2");
    r["auth"]["token"] = json!("literal-token-2");
    e.call(OWNER, "PUT", &path, r.clone()).await.want(200);
    let v = versions_of(&e, &id).await;
    assert_eq!(v.len(), 2);
    assert_eq!(v[0]["author"], "olivia");
    assert_eq!(v[0]["action"], "saved");
    assert_eq!(v[0]["secretsChanged"], true);
    assert_eq!(
        v[0]["changes"],
        json!([{"field": "URL", "before": "https://api.test/1", "after": "https://api.test/2"}])
    );
    assert_eq!(v[1]["action"], "original");
    let kept = e
        .text(
            "SELECT string_agg(doc::text, ' ') FROM request_versions",
            &[],
        )
        .await;
    assert!(!kept.contains("literal-token"), "{kept}");
    assert_eq!(e.count("SELECT count(*) FROM version_files", &[]).await, 1);

    // Back to the first: the URL returns, the token is the one it has now.
    let first = v[1]["id"].as_str().unwrap();
    let back = e
        .call(
            OWNER,
            "POST",
            &format!("{path}/versions/{first}/restore"),
            Value::Null,
        )
        .await
        .want(200);
    assert_eq!(back["missing"], json!([]));
    assert_eq!(back["request"]["url"], "https://api.test/1");
    assert_eq!(back["request"]["auth"]["token"], "literal-token-2");
    assert_eq!(back["request"]["bodyFile"]["data"], "aGVsbG8=");
    let v = versions_of(&e, &id).await;
    assert_eq!((v.len(), &v[0]["action"]), (3, &json!("restored")));

    // Someone who may only look sees them and can't restore.
    let ws = e.text("SELECT id::text FROM workspaces LIMIT 1", &[]).await;
    e.user("vera").await;
    e.join(&ws, "vera", "viewer").await;
    e.get("sd_vera", &format!("{path}/versions"))
        .await
        .want(200);
    e.call(
        "sd_vera",
        "POST",
        &format!("{path}/versions/{first}/restore"),
        Value::Null,
    )
    .await
    .refused(403, VIEW_ONLY);
    e.get(OWNER, &format!("/api/requests/{MISSING}/versions"))
        .await
        .want(404);
    e.drop_db().await;
}

#[tokio::test]
async fn a_deleted_collection_and_request_come_back() {
    let Some((e, _)) = one_workspace("deleted").await else {
        return;
    };
    let coll = e.new_collection(OWNER, "Orders").await;
    e.call(
        OWNER,
        "PUT",
        &format!("/api/collections/{coll}/settings"),
        json!({"name": "Orders", "description": "d", "auth": {"type": "basic", "username": "u", "password": "pw-literal"},
               "variables": [{"key": "base", "value": "https://api.test", "enabled": true}]}),
    )
    .await
    .want(200);
    let r = e
        .new_request(
            OWNER,
            json!({"name": "List", "collectionId": coll, "folder": "A", "url": "{{base}}/o"}),
        )
        .await;
    let id = id_of(&r);
    e.call(
        OWNER,
        "POST",
        &format!("/api/requests/{id}/examples"),
        json!({"name": "ok", "status": 200, "headers": [{"key": "Set-Cookie", "value": "sid=abc123", "enabled": true}], "body": "hi"}),
    )
    .await
    .want(201);

    e.call(
        OWNER,
        "DELETE",
        &format!("/api/collections/{coll}"),
        Value::Null,
    )
    .await
    .want(204);
    let d = e.get(OWNER, "/api/deleted").await.want(200);
    assert_eq!(d["retentionDays"], 90);
    assert_eq!(d["items"][0]["kind"], "collection");
    assert_eq!(d["items"][0]["name"], "Orders");
    assert_eq!(d["items"][0]["requests"], 1);
    assert_eq!(d["items"][0]["deletedBy"], "olivia");
    let kept = e.text("SELECT doc::text FROM deleted_items", &[]).await;
    assert!(
        !kept.contains("pw-literal") && !kept.contains("abc123"),
        "{kept}"
    );

    let item = d["items"][0]["id"].as_str().unwrap();
    let back = e
        .call(
            OWNER,
            "POST",
            &format!("/api/deleted/{item}/restore"),
            Value::Null,
        )
        .await
        .want(200);
    assert_eq!(back["id"], json!(coll));
    assert_eq!(
        back["missing"],
        json!(["List (saved examples)", "collection authorization"])
    );
    let again = e.get(OWNER, &format!("/api/requests/{id}")).await.want(200);
    assert_eq!(
        (&again["folder"], &again["url"]),
        (&json!("A"), &json!("{{base}}/o"))
    );
    assert_eq!(again["collectionId"], json!(coll));
    assert_eq!(
        e.count("SELECT count(*) FROM request_examples", &[]).await,
        1
    );
    let s = e
        .get(OWNER, &format!("/api/collections/{coll}/settings"))
        .await
        .want(200);
    assert_eq!(s["variables"][0]["value"], "https://api.test");
    assert_eq!(s["auth"]["username"], "u");

    // A single request, then retention removes what is old.
    e.call(OWNER, "DELETE", &format!("/api/requests/{id}"), Value::Null)
        .await
        .want(204);
    let d = e.get(OWNER, "/api/deleted").await.want(200);
    assert_eq!(
        (&d["items"][0]["kind"], &d["items"][0]["place"]),
        (&json!("request"), &json!("Orders"))
    );
    e.exec(
        "UPDATE deleted_items SET deleted_at = now() - interval '91 days'",
        &[],
    )
    .await;
    requara_server::jobs::schedule::prune(&e.pool, 0).await;
    assert_eq!(e.count("SELECT count(*) FROM deleted_items", &[]).await, 0);
    assert_eq!(
        e.count("SELECT count(*) FROM request_versions", &[]).await,
        0
    );
    e.drop_db().await;
}

#[tokio::test]
async fn collection_settings_keep_versions_and_an_old_one_comes_back() {
    let Some((e, _)) = one_workspace("coll_versions").await else {
        return;
    };
    let coll = e.new_collection(OWNER, "Orders").await;
    let settings = format!("/api/collections/{coll}/settings");
    let versions = format!("/api/collections/{coll}/versions");
    let list = async || {
        e.get(OWNER, &versions).await.want(200)["versions"]
            .as_array()
            .unwrap()
            .clone()
    };
    assert!(list().await.is_empty());

    let mut s = e.get(OWNER, &settings).await.want(200);
    s["variables"] = json!([{"key": "base", "value": "https://one.test", "enabled": true}]);
    s["auth"] = json!({"type": "bearer", "token": "literal-token-1"});
    e.call(OWNER, "PUT", &settings, s.clone()).await.want(200);
    s["variables"][0]["value"] = json!("https://two.test");
    s["auth"]["token"] = json!("literal-token-2");
    s["preScript"] = json!("pm.x = 1;");
    e.call(OWNER, "PUT", &settings, s.clone()).await.want(200);
    // Saving it as it is keeps nothing.
    e.call(OWNER, "PUT", &settings, s.clone()).await.want(200);
    let v = list().await;
    assert_eq!(v.len(), 3, "{v:?}");
    assert_eq!(v[2]["action"], "original");
    assert_eq!(v[0]["secretsChanged"], true);
    assert_eq!(
        v[0]["changes"],
        json!([
            {"field": "variables", "before": "base = https://one.test", "after": "base = https://two.test"},
            {"field": "pre-request script", "before": "", "after": "pm.x = 1;"}
        ])
    );
    let kept = e
        .text("SELECT string_agg(doc::text, ' ') FROM item_versions", &[])
        .await;
    assert!(!kept.contains("literal-token"), "{kept}");

    // Back to the first save: the token is the one it has now.
    let first = v[1]["id"].as_str().unwrap();
    let back = e
        .call(
            OWNER,
            "POST",
            &format!("{versions}/{first}/restore"),
            Value::Null,
        )
        .await
        .want(200);
    assert_eq!(back["missing"], json!([]));
    let now = e.get(OWNER, &settings).await.want(200);
    assert_eq!(now["variables"][0]["value"], "https://one.test");
    assert_eq!(now["auth"]["token"], "literal-token-2");
    assert_eq!(now["preScript"], "");
    assert_eq!(list().await[0]["action"], "restored");

    // A rename is a version too, and deleting the collection keeps them all.
    e.call(
        OWNER,
        "PATCH",
        &format!("/api/collections/{coll}"),
        json!({"name": "Orders v2"}),
    )
    .await
    .want(204);
    assert_eq!(list().await[0]["changes"][0]["field"], "name");
    let count = list().await.len();
    e.call(
        OWNER,
        "DELETE",
        &format!("/api/collections/{coll}"),
        Value::Null,
    )
    .await
    .want(204);
    requara_server::jobs::schedule::prune(&e.pool, 0).await;
    let d = e.get(OWNER, "/api/deleted").await.want(200);
    let item = d["items"][0]["id"].as_str().unwrap();
    e.call(
        OWNER,
        "POST",
        &format!("/api/deleted/{item}/restore"),
        Value::Null,
    )
    .await
    .want(200);
    assert_eq!(list().await.len(), count);
    e.drop_db().await;
}
