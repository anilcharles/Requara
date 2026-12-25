//! What the tests of the runner's routes share: a throwaway database, the router with the runner
//! allowed to reach localhost, a fake OpenBao (Transit) and a fake S3, as Go's harness_test.go.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{ConnectInfo, Path, State},
    http::{Method, Request, StatusCode},
    response::IntoResponse,
    routing::{any, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use requara_server::{
    app,
    auth::manager::Manager,
    db,
    http::identify::hash_token,
    routes::AppState,
    runner::native::Runner,
    services::Services,
    storage::{self, S3},
};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, PgPool};
use tower::ServiceExt;

pub fn seal(plain: &str) -> String {
    format!("vault:v1:{}", STANDARD.encode(plain))
}

pub async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr.to_string()
}

/// Transit keys whose decryption fails ("encryption key not found").
type LostKeys = Arc<Mutex<HashSet<String>>>;

/// What the fake OpenBao knows: the tokens it still honours and the Transit keys it made.
#[derive(Clone, Default)]
pub struct BaoState {
    tokens: Arc<Mutex<HashSet<String>>>,
    issued: Arc<std::sync::atomic::AtomicUsize>,
    keys: Arc<Mutex<HashSet<String>>>,
    /// The KV v2 secrets by path: the newest data, and the metadata settings.
    pub kv: Arc<Mutex<HashMap<String, Value>>>,
    pub kv_meta: Arc<Mutex<HashMap<String, Value>>>,
    /// The policy doesn't let the server write KV secrets.
    pub refuse_kv: Arc<AtomicBool>,
}

impl BaoState {
    /// OpenBao stops honouring every token it gave out (it was restarted), as Go's
    /// fakeBao.RevokeTokens.
    pub fn revoke_tokens(&self) {
        self.tokens.lock().unwrap().clear();
    }

    pub fn has_key(&self, key: &str) -> bool {
        self.keys.lock().unwrap().contains(key)
    }
}

async fn fake_bao(lost: LostKeys, refuse_encrypt: Arc<AtomicBool>, bao: BaoState) -> String {
    let transit = |State((lost, refuse, bao)): State<(LostKeys, Arc<AtomicBool>, BaoState)>,
                   Path((op, key)): Path<(String, String)>,
                   headers: axum::http::HeaderMap,
                   Json(body): Json<Value>| async move {
        let token = headers
            .get("x-vault-token")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !bao.tokens.lock().unwrap().contains(token) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({"errors": ["permission denied"]})),
            );
        }
        if op == "keys" {
            bao.keys.lock().unwrap().insert(key);
            return (StatusCode::OK, Json(json!({})));
        }
        if op == "encrypt" && refuse.load(Ordering::SeqCst) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({"errors": ["permission denied"]})),
            );
        }
        if op == "encrypt" {
            let plain = STANDARD
                .decode(body["plaintext"].as_str().unwrap())
                .unwrap();
            let sealed = seal(std::str::from_utf8(&plain).unwrap());
            return (
                StatusCode::OK,
                Json(json!({"data": {"ciphertext": sealed}})),
            );
        }
        if lost.lock().unwrap().contains(&key) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"errors": ["encryption key not found"]})),
            );
        }
        let results: Vec<Value> = body["batch_input"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                match i["ciphertext"]
                    .as_str()
                    .and_then(|c| c.strip_prefix("vault:v1:"))
                {
                    Some(b64) => json!({"plaintext": b64}),
                    None => json!({"error": "invalid ciphertext"}),
                }
            })
            .collect();
        (
            StatusCode::OK,
            Json(json!({"data": {"batch_results": results}})),
        )
    };
    let login = |State((_, _, bao)): State<(LostKeys, Arc<AtomicBool>, BaoState)>| async move {
        let n = bao.issued.fetch_add(1, Ordering::SeqCst);
        let token = format!("tok-{n}");
        bao.tokens.lock().unwrap().insert(token.clone());
        Json(json!({"auth": {"client_token": token}}))
    };
    let app = Router::new()
        .route("/v1/auth/approle/login", post(login))
        .route("/v1/secret/{part}/{*path}", any(fake_kv))
        .route("/v1/transit/{op}/{key}", post(transit))
        .with_state((lost, refuse_encrypt, bao));
    format!("http://{}", serve(app).await)
}

async fn fake_kv(
    State((_, _, bao)): State<(LostKeys, Arc<AtomicBool>, BaoState)>,
    method: Method,
    Path((part, path)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> axum::response::Response {
    let token = headers.get("x-vault-token").and_then(|v| v.to_str().ok());
    if !token.is_some_and(|t| bao.tokens.lock().unwrap().contains(t))
        || bao.refuse_kv.load(Ordering::SeqCst)
    {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"errors": ["permission denied"]})),
        )
            .into_response();
    }
    let (mut kv, mut meta) = (bao.kv.lock().unwrap(), bao.kv_meta.lock().unwrap());
    let given = || serde_json::from_slice::<Value>(&body).unwrap();
    match (method.as_str(), part.as_str()) {
        ("POST", "metadata") => {
            meta.insert(path, given());
            StatusCode::NO_CONTENT.into_response()
        }
        ("POST", "data") => {
            kv.insert(path, given()["data"].clone());
            Json(json!({"data": {"version": 1}})).into_response()
        }
        ("DELETE", "metadata") => {
            kv.remove(&path);
            meta.remove(&path);
            StatusCode::NO_CONTENT.into_response()
        }
        ("GET", "data") => match kv.get(&path) {
            Some(v) => Json(json!({"data": {"data": v, "metadata": {}}})).into_response(),
            None => (StatusCode::NOT_FOUND, Json(json!({"errors": []}))).into_response(),
        },
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

/// The objects of the fake S3 by key, without the bucket.
pub type Objects = Arc<Mutex<HashMap<String, Vec<u8>>>>;

async fn fake_s3(objects: Objects) -> String {
    let object = |State(o): State<Objects>,
                  method: Method,
                  Path((_, key)): Path<(String, String)>,
                  body: Bytes| async move {
        let mut o = o.lock().unwrap();
        match method.as_str() {
            "PUT" => {
                o.insert(key, body.to_vec());
                StatusCode::OK.into_response()
            }
            "DELETE" => {
                o.remove(&key);
                StatusCode::NO_CONTENT.into_response()
            }
            _ => match o.get(&key) {
                Some(b) => b.clone().into_response(),
                None => StatusCode::NOT_FOUND.into_response(),
            },
        }
    };
    let bucket = || async { "<LocationConstraint/>" };
    let app = Router::new()
        .route("/{bucket}", any(bucket))
        .route("/{bucket}/", any(bucket))
        .route("/{bucket}/{*key}", any(object))
        .with_state(objects);
    serve(app).await
}

pub struct Env {
    pub pool: PgPool,
    pub state: Arc<AppState>,
    pub router: Router,
    pub objects: Objects,
    pub lost_keys: LostKeys,
    /// Makes OpenBao refuse to encrypt.
    pub refuse_encrypt: Arc<AtomicBool>,
    /// The fake OpenBao's tokens and Transit keys.
    pub bao: BaoState,
    db_name: String,
}

async fn admin_sql(base: &str, sql: String) {
    let mut u = url::Url::parse(base).expect("REQUARA_TEST_DATABASE_URL");
    u.set_path("/postgres");
    let mut conn = PgConnection::connect(u.as_str())
        .await
        .expect("connect to postgres");
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(&mut conn)
        .await
        .unwrap();
    let _ = conn.close().await;
}

/// A fresh database and a server on it, or None (with a note) without a test database.
pub async fn setup(name: &str) -> Option<Env> {
    setup_with(name, true).await
}

/// The same, with the runner's guard on (allow_private false) or off.
pub async fn setup_with(name: &str, allow_private: bool) -> Option<Env> {
    let base = requara_server::testdb::url()?;
    let db_name = format!("requara_rs_{name}_{}", std::process::id());
    admin_sql(
        &base,
        format!("DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"),
    )
    .await;
    admin_sql(&base, format!("CREATE DATABASE \"{db_name}\"")).await;
    let mut u = url::Url::parse(&base).unwrap();
    u.set_path(&format!("/{db_name}"));
    let pool = db::start(u.as_str(), None).await.unwrap();
    let objects = Objects::default();
    let lost_keys = LostKeys::default();
    let refuse_encrypt = Arc::<AtomicBool>::default();
    let bao_state = BaoState::default();
    let s3 = S3::new(&fake_s3(objects.clone()).await, "a", "s", "bucket", false)
        .await
        .unwrap();
    let bao = requara_server::bao::Client::login(
        &fake_bao(lost_keys.clone(), refuse_encrypt.clone(), bao_state.clone()).await,
        "r",
        "s",
    )
    .await
    .unwrap();
    let state = Arc::new(AppState {
        pool: pool.clone(),
        frontend_url: "http://localhost".into(),
        org_name: "Test".into(),
        publisher_groups: vec![],
        admin_groups: vec![],
        admins: vec![],
        allowed_domains: vec![],
        admin: Default::default(),
        services: Services {
            objects: Some(Arc::new(storage::Objects::S3(s3))),
            runner: Runner {
                allow_private_network: allow_private,
                ..Default::default()
            },
            ask: requara_server::services::Ask {
                env: "test".into(),
                ..Default::default()
            },
            ..Default::default()
        },
        public_url: String::new(),
        store: Some(Arc::new(requara_server::secrets::Store::Bao(
            Arc::new(bao),
            requara_server::secrets::Provider::OpenBao,
        ))),
        hub: requara_server::events::Hub::new(),
        signin: Manager::new(
            vec![],
            "http://localhost",
            vec![0; 32],
            reqwest::Client::new(),
        ),
    });
    Some(Env {
        pool,
        router: app::router_with_state(None, Some(state.clone())),
        state,
        objects,
        lost_keys,
        refuse_encrypt,
        bao: bao_state,
        db_name,
    })
}

impl Env {
    pub async fn done(self) {
        let Env {
            pool,
            db_name,
            state,
            router,
            ..
        } = self;
        drop((state, router));
        pool.close().await;
        let base = std::env::var("REQUARA_TEST_DATABASE_URL").unwrap();
        admin_sql(
            &base,
            format!("DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"),
        )
        .await;
    }

    pub async fn exec(&self, sql: &str, args: &[&str]) {
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_string()));
        for a in args {
            q = q.bind(a.to_string());
        }
        q.execute(&self.pool).await.unwrap();
    }

    /// One text column of one row.
    pub async fn text(&self, sql: &str, args: &[&str]) -> String {
        let mut q = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.to_string()));
        for a in args {
            q = q.bind(a.to_string());
        }
        q.fetch_one(&self.pool).await.unwrap()
    }

    pub async fn count(&self, sql: &str, args: &[&str]) -> i64 {
        self.text(&format!("SELECT count(*)::text FROM {sql}"), args)
            .await
            .parse()
            .unwrap()
    }

    /// Audit rows are written beside the request: waits until there are want of them, and a
    /// little longer to see that no more come.
    pub async fn audits(&self, filter: &str, args: &[&str], want: i64) {
        let sql = format!("audit_events WHERE {filter}");
        for _ in 0..100 {
            if self.count(&sql, args).await >= want {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(self.count(&sql, args).await, want, "audit rows: {filter}");
    }

    pub async fn workspace(&self, name: &str) -> String {
        self.text(
            "INSERT INTO workspaces (name, slug) VALUES ($1, lower($1)) RETURNING id::text",
            &[name],
        )
        .await
    }

    /// A user with a desktop session; returns the session's token.
    pub async fn user(&self, id: &str) -> String {
        self.exec("INSERT INTO users (id, username, email, name) VALUES ($1, $1, $1 || '@example.com', $1)", &[id]).await;
        let token = format!("sd_{id}");
        self.session(id, &token).await;
        token
    }

    pub async fn session(&self, user: &str, token: &str) {
        sqlx::query("INSERT INTO sessions (id_hash, user_id, id_token, expires_at) VALUES ($1, $2, '', now() + interval '1 hour')")
            .bind(hash_token(token))
            .bind(user)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    pub async fn join(&self, ws: &str, user: &str, role: &str) {
        self.exec(
            "INSERT INTO members (workspace_id, user_id, role) VALUES ($1::uuid, $2, $3)",
            &[ws, user, role],
        )
        .await;
    }

    /// A full access API key of the user, who lets MCP in.
    pub async fn key(&self, user: &str) -> String {
        let token = format!("rk_test_{user}");
        sqlx::query("INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ($1, 'mcp', 'rk_test', 'xxxx', $2, '{\"full access\"}')")
            .bind(user)
            .bind(hash_token(&token))
            .execute(&self.pool)
            .await
            .unwrap();
        self.exec(
            "UPDATE users SET prefs = prefs || '{\"mcpAccess\": true}' WHERE id = $1",
            &[user],
        )
        .await;
        token
    }

    /// Olivia, who owns the workspace Acme: (workspace id, her token).
    pub async fn one_workspace(&self) -> (String, String) {
        let ws = self.workspace("Acme").await;
        let token = self.user("olivia").await;
        self.join(&ws, "olivia", "owner").await;
        (ws, token)
    }

    /// One call, with more headers as ("name", "value"); the answer's body as it was sent.
    pub async fn raw(
        &self,
        token: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
        headers: &[(&str, &str)],
    ) -> (StatusCode, String) {
        let mut req = Request::builder().method(method).uri(path);
        if !token.is_empty() {
            req = req.header("authorization", format!("Bearer {token}"));
        }
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = req
            .header("content-length", body.len())
            .body(Body::from(body))
            .unwrap();
        req.extensions_mut()
            .insert(ConnectInfo("10.0.0.9:5555".parse::<SocketAddr>().unwrap()));
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 32 << 20)
            .await
            .unwrap();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    pub async fn call(
        &self,
        token: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let (status, text) = self.raw(token, method, path, body, &[]).await;
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }
}
