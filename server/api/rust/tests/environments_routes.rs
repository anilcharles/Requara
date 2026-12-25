//! The environment and variable routes (src/routes/environments.rs) against a real Postgres, as Go's
//! environments_test.go runs them, with a fake OpenBao for the Transit calls. Needs REQUARA_TEST_DATABASE_URL; without it
//! the test prints a skip and passes.

use std::net::SocketAddr;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{Method, Request, StatusCode},
};
use requara_server::{
    app, auth::manager::Manager, db, http::identify::hash_token, routes::AppState,
};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, PgPool};
use tower::ServiceExt;

/// A fake OpenBao: approle login and Transit (encrypt seals as Go's testbao does).
struct FakeBao {
    fail: AtomicBool,
    keys: Mutex<Vec<String>>,
}

fn seal(plain: &str) -> String {
    use base64::{Engine, engine::general_purpose::STANDARD};
    format!("vault:v1:{}", STANDARD.encode(plain))
}

async fn serve_bao(state: Arc<FakeBao>) -> String {
    use axum::{
        Json,
        extract::{Path, State},
        routing::post,
    };
    let app = Router::new()
        .route(
            "/v1/auth/approle/login",
            post(|| async { Json(json!({"auth": {"client_token": "tok"}})) }),
        )
        .route(
            "/v1/transit/{op}/{key}",
            post(
                |State(st): State<Arc<FakeBao>>,
                 Path((op, key)): Path<(String, String)>,
                 Json(body): Json<Value>| async move {
                    if st.fail.load(Ordering::SeqCst) {
                        return (
                            StatusCode::FORBIDDEN,
                            Json(json!({"errors": ["permission denied"]})),
                        );
                    }
                    if op == "keys" {
                        st.keys.lock().unwrap().push(key);
                        return (StatusCode::OK, Json(json!({})));
                    }
                    use base64::{Engine, engine::general_purpose::STANDARD};
                    if op == "decrypt" {
                        // seal's ciphertext holds the plaintext in base64, as Transit answers it.
                        let out: Vec<Value> = body["batch_input"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default()
                            .iter()
                            .map(|i| {
                                let c = i["ciphertext"].as_str().unwrap_or("");
                                json!({"plaintext": c.strip_prefix("vault:v1:").unwrap_or("")})
                            })
                            .collect();
                        return (
                            StatusCode::OK,
                            Json(json!({"data": {"batch_results": out}})),
                        );
                    }
                    let plain = body["plaintext"].as_str().unwrap_or("");
                    let plain = String::from_utf8(STANDARD.decode(plain).unwrap_or_default())
                        .unwrap_or_default();
                    (
                        StatusCode::OK,
                        Json(json!({"data": {"ciphertext": seal(&plain)}})),
                    )
                },
            ),
        )
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

struct Env {
    fake: Arc<FakeBao>,
    pool: PgPool,
    router: Router,
    db_name: String,
}

async fn admin_conn(base: &str) -> PgConnection {
    let mut u = url::Url::parse(base).expect("REQUARA_TEST_DATABASE_URL");
    u.set_path("/postgres");
    PgConnection::connect(u.as_str())
        .await
        .expect("connect to postgres")
}

async fn setup(name: &str) -> Option<Env> {
    let base = requara_server::testdb::url()?;
    let db_name = format!("requara_rs_{name}_{}", std::process::id());
    let mut admin = admin_conn(&base).await;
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
    let fake = Arc::new(FakeBao {
        fail: AtomicBool::new(false),
        keys: Mutex::new(vec![]),
    });
    let addr = serve_bao(fake.clone()).await;
    let bao = requara_server::bao::Client::login(&addr, "role", "secret")
        .await
        .unwrap();
    let state: Arc<AppState> = Arc::new(AppState {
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
        store: Some(Arc::new(requara_server::secrets::Store::Bao(
            Arc::new(bao),
            requara_server::secrets::Provider::OpenBao,
        ))),
        signin: Manager::new(
            vec![],
            "http://localhost",
            vec![0; 32],
            reqwest::Client::new(),
        ),
    });
    let router = app::router_with_state(None, Some(state));
    Some(Env {
        fake,
        pool,
        router,
        db_name,
    })
}

impl Env {
    async fn drop_db(self) {
        let Env { pool, db_name, .. } = self;
        pool.close().await;
        let base = std::env::var("REQUARA_TEST_DATABASE_URL").unwrap();
        let mut admin = admin_conn(&base).await;
        let _ = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"
        )))
        .execute(&mut admin)
        .await;
        let _ = admin.close().await;
    }

    async fn user(&self, id: &str) {
        sqlx::query("INSERT INTO users (id, username, email, name) VALUES ($1, $1, $1 || '@example.com', 'T ' || $1)")
            .bind(id)
            .execute(&self.pool)
            .await
            .unwrap();
        let ws: String = sqlx::query_scalar(
            "INSERT INTO workspaces (name, slug) VALUES ('W ' || $1, 'w-' || $1) RETURNING id::text",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO members (workspace_id, user_id, role) VALUES ($1::uuid, $2, 'owner')",
        )
        .bind(ws)
        .bind(id)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn session(&self, user: &str, token: &str, expires: &str) {
        sqlx::query(
            "INSERT INTO sessions (id_hash, user_id, id_token, user_agent, ip, expires_at)
             VALUES ($1, $2, '', 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Gecko/20100101 Firefox/120.0', '10.0.0.9', now() + $3::interval)",
        )
        .bind(hash_token(token))
        .bind(user)
        .bind(expires)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        auth: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let (st, text) = self
            .call_raw(method, path, auth, body.map(|b| b.to_string()))
            .await;
        (st, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn call_raw(
        &self,
        method: Method,
        path: &str,
        auth: &str,
        body: Option<String>,
    ) -> (StatusCode, String) {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("x-requested-with", "requara");
        // "mcp:<auth>" calls as requara-cli mcp does.
        let auth = match auth.strip_prefix("mcp:") {
            Some(rest) => {
                req = req.header("x-requara-client", "mcp");
                rest
            }
            None => auth,
        };
        req = if let Some(t) = auth.strip_prefix("cookie:") {
            req.header("cookie", format!("requara_session={t}"))
        } else {
            req.header("authorization", format!("Bearer {auth}"))
        };
        let mut req = req
            .body(
                body.map(|b| Body::from(b.to_string()))
                    .unwrap_or_else(Body::empty),
            )
            .unwrap();
        req.extensions_mut()
            .insert(ConnectInfo("10.0.0.9:5555".parse::<SocketAddr>().unwrap()));
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn count(&self, sql: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// A user with a workspace of their own (owner) and a session "cookie:t-<id>".
    async fn owner(&self, id: &str) -> String {
        self.user(id).await;
        self.session(id, &format!("t-{id}"), "1 hour").await;
        format!("cookie:t-{id}")
    }

    async fn make_env(&self, who: &str, name: &str) -> String {
        let (st, v) = self
            .call(
                Method::POST,
                "/api/environments",
                who,
                Some(json!({"name": name})),
            )
            .await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        v["id"].as_str().unwrap().to_string()
    }

    async fn ciphertext(&self, id: &str, key: &str) -> String {
        sqlx::query_scalar("SELECT ciphertext FROM env_vars WHERE env_id::text=$1 AND key=$2")
            .bind(id)
            .bind(key)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

/// The keys of a variable list, in order, as "key=value".
fn pairs(v: &Value) -> String {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| {
            format!(
                "{}={}",
                x["key"].as_str().unwrap(),
                x["value"].as_str().unwrap()
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}
fn keys(v: &Value) -> String {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x["key"].as_str().unwrap())
        .collect::<Vec<_>>()
        .join(",")
}
fn by_key(v: &Value, k: &str) -> Value {
    v.as_array()
        .unwrap()
        .iter()
        .find(|x| x["key"] == k)
        .cloned()
        .unwrap_or(Value::Null)
}

#[tokio::test]
async fn environments_and_variables_behave_as_go_does() {
    let Some(env) = setup("environments").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    env.user("u1").await;
    env.session("u1", "t1", "1 hour").await;
    let a = "cookie:t1";
    let (st, v) = env
        .call(
            Method::POST,
            "/api/environments",
            a,
            Some(json!({"name": " "})),
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("Give the environment a name"))
    );
    let (st, v) = env
        .call(
            Method::POST,
            "/api/environments",
            a,
            Some(json!({"name": "Staging"})),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let id = v["id"].as_str().unwrap().to_string();
    let (st, v) = env
        .call(
            Method::POST,
            "/api/environments",
            a,
            Some(json!({"name": "Staging"})),
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (
            StatusCode::CONFLICT,
            Some("An environment with that name already exists")
        )
    );
    let (_, list) = env.call(Method::GET, "/api/environments", a, None).await;
    assert_eq!(list["activeId"], id);
    assert_eq!(list["items"][0]["color"], "#1677FF");
    // a full save replaces the list; a stored secret stays with keep
    let path = format!("/api/environments/{id}/variables");
    sqlx::query("INSERT INTO env_vars (env_id, key, value, ciphertext, kind, enabled, sort) VALUES ($1::uuid, 'api_key', '', 'vault:v1:abc', 'secret', true, 0)")
        .bind(&id)
        .execute(&env.pool)
        .await
        .unwrap();
    let (st, vars) = env
        .call(
            Method::PUT,
            &path,
            a,
            Some(json!([
                {"key": "api_key", "kind": "secret", "keep": true, "enabled": true},
                {"key": "base", "value": "https://x", "enabled": true}
            ])),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(vars[0]["value"], "");
    assert_eq!(vars[0]["hasValue"], true);
    let ct: String = sqlx::query_scalar("SELECT ciphertext FROM env_vars WHERE key = 'api_key'")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(ct, "vault:v1:abc");
    let (st, v) = env
        .call(
            Method::PUT,
            &path,
            a,
            Some(json!([{"key": "t", "value": "1"}, {"key": "t", "value": "2"}])),
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("Variable t appears twice"))
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM env_vars")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(n, 2, "a refused save changes nothing");
    // patch: rename (a swap), enabled, remove
    let (st, vars) = env
        .call(
            Method::PATCH,
            &path,
            a,
            Some(json!({"set": {"one": "1", "two": "2"}, "order": ["one", "two"]})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(vars.as_array().unwrap().len(), 4);
    let (st, vars) = env
        .call(
            Method::PATCH,
            &path,
            a,
            Some(json!({"rename": {"one": "two", "two": "one"}, "enabled": {"base": false}, "remove": ["api_key"]})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let by: Vec<(String, String, bool)> = vars
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            (
                v["key"].as_str().unwrap().into(),
                v["value"].as_str().unwrap().into(),
                v["enabled"].as_bool().unwrap(),
            )
        })
        .collect();
    assert!(
        by.contains(&("two".into(), "1".into(), true))
            && by.contains(&("one".into(), "2".into(), true))
    );
    assert!(by.contains(&("base".into(), "https://x".into(), false)));
    assert_eq!(by.len(), 3);
    let (st, v) = env
        .call(
            Method::PATCH,
            &path,
            a,
            Some(json!({"rename": {"one": "base"}})),
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (
            StatusCode::CONFLICT,
            Some("A variable named base already exists")
        )
    );
    let (st, v) = env
        .call(
            Method::PATCH,
            &path,
            a,
            Some(json!({"secrets": {"nothing": ""}})),
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (
            StatusCode::BAD_REQUEST,
            Some("Give the secret nothing a value")
        )
    );
    // update and delete
    let (st, _) = env
        .call(
            Method::PATCH,
            &format!("/api/environments/{id}"),
            a,
            Some(json!({"name": "Prod"})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, v) = env
        .call(
            Method::PATCH,
            "/api/environments/00000000-0000-0000-0000-000000000000",
            a,
            Some(json!({})),
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::NOT_FOUND, Some("Environment not found"))
    );
    let (st, _) = env
        .call(Method::DELETE, &format!("/api/environments/{id}"), a, None)
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    env.drop_db().await;
}

const PUT_AUTH: &str = "cookie:t-olivia";

#[tokio::test]
async fn environment_list_refusals_and_updates() {
    let Some(env) = setup("envlist").await else {
        return;
    };
    let a = env.owner("olivia").await;
    // TestEnvironmentCreateAndList
    let (_, v) = env.call(Method::GET, "/api/environments", &a, None).await;
    assert_eq!(v, json!({"activeId": "", "items": []}));
    let ws: String = sqlx::query_scalar("SELECT id::text FROM workspaces")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    let (st, v) = env
        .call(
            Method::POST,
            "/api/environments",
            &a,
            Some(json!({"name": "  Staging ", "color": "#FAAD14"})),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let staging = v["id"].as_str().unwrap().to_string();
    let prod = env.make_env(&a, "Production").await;
    sqlx::query("INSERT INTO environments (workspace_id, name, is_global, sort) VALUES ($1::uuid, 'Globals', true, 0)")
        .bind(&ws).execute(&env.pool).await.unwrap();
    let (st, _) = env.call(Method::PUT, &format!("/api/environments/{prod}/variables"), &a,
        Some(json!([{"key": "a", "value": "1", "enabled": true}, {"key": "b", "value": "2", "enabled": true}]))).await;
    assert_eq!(st, StatusCode::OK);
    let (_, list) = env.call(Method::GET, "/api/environments", &a, None).await;
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(
        (
            items[0]["id"].as_str(),
            items[0]["count"].as_i64(),
            items[0]["color"].as_str()
        ),
        (Some(prod.as_str()), Some(2), Some("#1677FF"))
    );
    assert_eq!(
        (
            items[1]["id"].as_str(),
            items[1]["name"].as_str(),
            items[1]["color"].as_str(),
            items[1]["count"].as_i64()
        ),
        (
            Some(staging.as_str()),
            Some("Staging"),
            Some("#FAAD14"),
            Some(0)
        )
    );
    assert_eq!(items[2]["isGlobal"], true);
    assert_eq!(list["activeId"], prod.as_str());
    let globals = items[2]["id"].as_str().unwrap().to_string();
    for (pref, want) in [
        (staging.clone(), staging.clone()),
        (globals, prod.clone()),
        ("gone".to_string(), prod.clone()),
    ] {
        sqlx::query("UPDATE users SET prefs = jsonb_build_object('activeEnvironmentId', $1::text) WHERE id = 'olivia'")
            .bind(&pref).execute(&env.pool).await.unwrap();
        let (_, l) = env.call(Method::GET, "/api/environments", &a, None).await;
        assert_eq!(l["activeId"], want.as_str(), "preference {pref}");
    }

    // TestEnvironmentRefusals
    let missing = "/api/environments/00000000-0000-0000-0000-000000000000/variables";
    let (st, _) = env
        .call_raw(Method::POST, "/api/environments", &a, Some("{".into()))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(
        env.call(Method::GET, missing, &a, None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        env.call(Method::PUT, missing, &a, Some(json!([]))).await.0,
        StatusCode::NOT_FOUND
    );
    let (st, v) = env
        .call(
            Method::PUT,
            &format!("/api/environments/{staging}/variables"),
            &a,
            Some(json!({"key": "not a list"})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(
        v["error"].as_str().unwrap().starts_with(
            "Invalid JSON: json: cannot unmarshal object into Go value of type []struct {"
        ),
        "{v}"
    );

    // Go's decoder: null body, key case, null elements and values, wrong types
    let (st, v) = env
        .call(Method::POST, "/api/environments", &a, Some(Value::Null))
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("Give the environment a name"))
    );
    let (st, _) = env
        .call(
            Method::POST,
            "/api/environments",
            &a,
            Some(json!({"NAME": "Cased", "color": "#000000"})),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, _) = env
        .call(
            Method::PATCH,
            &format!("/api/environments/{staging}"),
            &a,
            Some(Value::Null),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, v) = env
        .call(
            Method::POST,
            "/api/environments",
            &a,
            Some(json!({"name": 5})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(
        v["error"],
        "Invalid JSON: json: cannot unmarshal number into Go struct field .Name of type string"
    );
    let path = format!("/api/environments/{staging}/variables");
    let (st, v) = env
        .call(
            Method::PUT,
            &path,
            &a,
            Some(json!([null, {"KEY": "k", "Value": "v", "enabled": true}])),
        )
        .await;
    assert_eq!((st, pairs(&v)), (StatusCode::OK, "k=v".to_string()));
    let (st, v) = env
        .call(
            Method::PUT,
            &path,
            &a,
            Some(json!([{"key": "k", "enabled": "yes"}])),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(
        v["error"],
        "Invalid JSON: json: cannot unmarshal string into Go struct field .enabled of type bool"
    );
    let (st, v) = env
        .call(
            Method::PATCH,
            &path,
            &a,
            Some(json!({"set": {"a": null}, "enabled": {"k": null}, "remove": [null]})),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(by_key(&v, "a")["value"], "");
    assert_eq!(by_key(&v, "k")["enabled"], false);
    let (st, v) = env
        .call(Method::PATCH, &path, &a, Some(json!({"SET": {"b": "1"}})))
        .await;
    assert_eq!(
        (st, by_key(&v, "b")["value"].clone()),
        (StatusCode::OK, json!("1"))
    );
    let (st, v) = env
        .call(Method::PATCH, &path, &a, Some(json!({"set": {"a": 5}})))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(
        v["error"],
        "Invalid JSON: json: cannot unmarshal number into Go struct field .set of type string"
    );
    // a body over the limit is 413
    let big = format!("{{\"name\": \"{}\"}}", "x".repeat(6 << 20));
    let (st, _) = env
        .call_raw(Method::POST, "/api/environments", &a, Some(big))
        .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);

    // TestEnvironmentUpdateErrors
    let (st, _) = env
        .call(
            Method::PATCH,
            &format!("/api/environments/{staging}"),
            &a,
            Some(json!({"name": "Production"})),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = env
        .call(
            Method::PATCH,
            &format!("/api/environments/{staging}"),
            &a,
            Some(json!({"name": "bad\u{0}name"})),
        )
        .await;
    assert_eq!(st, StatusCode::INTERNAL_SERVER_ERROR);
    let (st, _) = env
        .call(
            Method::PATCH,
            &format!("/api/environments/{staging}"),
            &a,
            Some(json!({"name": "QA"})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);

    // TestDeleteEnvironmentClearsPrefs
    sqlx::query("UPDATE users SET prefs = jsonb_build_object('activeEnvironmentId', $1::text, 'defaultEnvironmentId', $1::text, 'theme', 'dark') WHERE id = 'olivia'")
        .bind(&staging).execute(&env.pool).await.unwrap();
    let (st, _) = env
        .call(
            Method::DELETE,
            &format!("/api/environments/{staging}"),
            &a,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert_eq!(env.count("SELECT count(*) FROM users WHERE id='olivia' AND (prefs ? 'activeEnvironmentId') = false AND (prefs ? 'defaultEnvironmentId') = false AND prefs->>'theme' = 'dark'").await, 1);
    let _ = PUT_AUTH;
    env.drop_db().await;
}

#[tokio::test]
async fn saved_variables_secrets_and_all_or_nothing() {
    let Some(env) = setup("envvars").await else {
        return;
    };
    let a = env.owner("olivia").await;
    let ws: String = sqlx::query_scalar("SELECT id::text FROM workspaces")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    let id = env.make_env(&a, "Staging").await;
    let path = format!("/api/environments/{id}/variables");
    // TestVariablesSavedAreWhatIsLoaded
    let body = json!([
        {"key": " base_url ", "value": "https://staging.test/ü", "enabled": true},
        {"key": "", "value": "dropped", "enabled": true},
        {"key": "disabled", "value": "x", "enabled": false},
        {"key": "from_script", "value": "s", "kind": "script", "enabled": true},
        {"key": "empty", "value": "", "kind": "made-up", "enabled": true},
    ]);
    let (st, saved) = env.call(Method::PUT, &path, &a, Some(body)).await;
    assert_eq!(st, StatusCode::OK);
    let (_, loaded) = env.call(Method::GET, &path, &a, None).await;
    for got in [&saved, &loaded] {
        let rows: Vec<(String, String, String, bool, bool)> = got
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                assert!(!r["id"].as_str().unwrap().is_empty());
                (
                    r["key"].as_str().unwrap().into(),
                    r["value"].as_str().unwrap().into(),
                    r["kind"].as_str().unwrap().into(),
                    r["enabled"].as_bool().unwrap(),
                    r["hasValue"].as_bool().unwrap(),
                )
            })
            .collect();
        let s = |k: &str, v: &str, kind: &str, en: bool, hv: bool| {
            (k.to_string(), v.to_string(), kind.to_string(), en, hv)
        };
        assert_eq!(
            rows,
            vec![
                s("base_url", "https://staging.test/ü", "default", true, true),
                s("disabled", "x", "default", false, true),
                s("from_script", "s", "script", true, true),
                s("empty", "", "default", true, false),
            ]
        );
    }
    let (_, v) = env
        .call(
            Method::PUT,
            &path,
            &a,
            Some(json!([{"key": "only", "value": "1", "enabled": true}])),
        )
        .await;
    assert_eq!(pairs(&v), "only=1");
    let (_, v) = env.call(Method::PUT, &path, &a, Some(json!([]))).await;
    assert_eq!(v, json!([]));

    // TestSecretVariablesAreWriteOnly
    let (st, text) = env
        .call_raw(
            Method::PUT,
            &path,
            &a,
            Some(
                json!([
                    {"key": "api_key", "value": "sk-live-1234", "kind": "secret", "enabled": true},
                    {"key": "unset", "value": "", "kind": "secret", "enabled": true},
                ])
                .to_string(),
            ),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!text.contains("sk-live-1234"), "{text}");
    let vars: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (
            vars[0]["value"].as_str(),
            vars[0]["hasValue"].as_bool(),
            vars[0]["kind"].as_str()
        ),
        (Some(""), Some(true), Some("secret"))
    );
    assert_eq!(
        (vars[1]["value"].as_str(), vars[1]["hasValue"].as_bool()),
        (Some(""), Some(false))
    );
    let ct = env.ciphertext(&id, "api_key").await;
    assert_eq!(ct, seal("sk-live-1234"));
    assert_eq!(
        env.count("SELECT count(*) FROM env_vars WHERE key='api_key' AND value=''")
            .await,
        1
    );
    assert!(
        env.fake.keys.lock().unwrap().contains(&format!("ws-{ws}")),
        "encrypted under the workspace's key"
    );
    let (_, text) = env.call_raw(Method::GET, &path, &a, None).await;
    assert!(
        !text.contains("sk-live-1234") && !text.contains(&ct),
        "{text}"
    );
    let keep = json!([{"key": "api_key", "kind": "secret", "keep": true, "enabled": true}]);
    env.call(Method::PUT, &path, &a, Some(keep)).await;
    assert_eq!(env.ciphertext(&id, "api_key").await, ct);
    env.call(
        Method::PUT,
        &path,
        &a,
        Some(
            json!([{"key": "api_key", "value": "sk-live-5678", "kind": "secret", "enabled": true}]),
        ),
    )
    .await;
    assert_eq!(env.ciphertext(&id, "api_key").await, seal("sk-live-5678"));
    let (_, v) = env
        .call(
            Method::PUT,
            &path,
            &a,
            Some(json!([{"key": "api_key", "kind": "secret", "enabled": true}])),
        )
        .await;
    assert_eq!(
        (
            env.ciphertext(&id, "api_key").await,
            v[0]["hasValue"].clone()
        ),
        (String::new(), json!(false))
    );

    // TestSavingVariablesStopsWhenAStoredSecretCannotBeRead
    env.call(
        Method::PUT,
        &path,
        &a,
        Some(
            json!([{"key": "api_key", "value": "sk-live-1234", "kind": "secret", "enabled": true}]),
        ),
    )
    .await;
    sqlx::raw_sql("ALTER TABLE env_vars ALTER COLUMN ciphertext DROP NOT NULL")
        .execute(&env.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE env_vars SET ciphertext = NULL WHERE key = 'api_key'")
        .execute(&env.pool)
        .await
        .unwrap();
    let (st, v) = env
        .call(
            Method::PUT,
            &path,
            &a,
            Some(json!([{"key": "api_key", "kind": "secret", "keep": true, "enabled": true}])),
        )
        .await;
    assert_eq!(st, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(v["error"], "Something went wrong on our side", "{v}");
    assert_eq!(
        env.count("SELECT count(*) FROM env_vars WHERE key = 'api_key' AND ciphertext IS NULL")
            .await,
        1
    );
    env.drop_db().await;

    // TestSavingVariablesIsAllOrNothing
    let Some(env) = setup("envall").await else {
        return;
    };
    let a = env.owner("olivia").await;
    let id = env.make_env(&a, "Staging").await;
    let path = format!("/api/environments/{id}/variables");
    env.call(
        Method::PUT,
        &path,
        &a,
        Some(json!([{"key": "kept", "value": "1", "enabled": true}])),
    )
    .await;
    let (st, v) = env.call(Method::PUT, &path, &a, Some(json!([
        {"key": "new", "value": "1", "enabled": true}, {"key": "twice", "value": "a", "enabled": true}, {"key": "twice", "value": "b", "enabled": true}]))).await;
    assert_eq!(
        (st, v["error"].as_str()),
        (
            StatusCode::BAD_REQUEST,
            Some("Variable twice appears twice")
        )
    );
    let (_, v) = env.call(Method::GET, &path, &a, None).await;
    assert_eq!(pairs(&v), "kept=1");
    env.fake.fail.store(true, Ordering::SeqCst);
    let (st, _) = env.call(Method::PUT, &path, &a, Some(json!([
        {"key": "new", "value": "1", "enabled": true}, {"key": "s", "value": "secret", "kind": "secret", "enabled": true}]))).await;
    assert_eq!(st, StatusCode::INTERNAL_SERVER_ERROR);
    let (_, v) = env.call(Method::GET, &path, &a, None).await;
    assert_eq!(pairs(&v), "kept=1");
    env.drop_db().await;
}

#[tokio::test]
async fn patching_variables_as_go_does() {
    let Some(env) = setup("envpatch").await else {
        return;
    };
    let a = env.owner("olivia").await;
    let id = env.make_env(&a, "Staging").await;
    let path = format!("/api/environments/{id}/variables");
    let put = |rows: Value| env.call(Method::PUT, &path, &a, Some(rows));
    let patch = |body: Value| async { env.call(Method::PATCH, &path, &a, Some(body)).await };

    // TestEnvironmentPatchVariables
    put(json!([{"key": "a", "value": "1", "enabled": false}, {"key": "b", "value": "2", "enabled": true}, {"key": "c", "value": "3", "enabled": true}])).await;
    let (st, v) = patch(json!({"set": {"a": "10", "d": "4"}, "remove": ["b"]})).await;
    assert_eq!(
        (st, pairs(&v)),
        (StatusCode::OK, "a=10,c=3,d=4".to_string())
    );
    assert_eq!(v[0]["enabled"], false);
    assert_eq!(
        patch(json!({"set": {" ": "x"}})).await.0,
        StatusCode::BAD_REQUEST
    );
    let (st, _) = env
        .call(
            Method::PATCH,
            "/api/environments/00000000-0000-0000-0000-000000000000/variables",
            &a,
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // TestPatchVariablesEnabled
    put(json!([{"key": "on", "value": "1", "enabled": true}, {"key": "off", "value": "2", "enabled": false}])).await;
    let (_, v) = patch(json!({"set": {"on": "10", "off": "20", "new": "3"}})).await;
    assert_eq!(
        (
            by_key(&v, "on")["enabled"].clone(),
            by_key(&v, "off")["enabled"].clone(),
            by_key(&v, "new")["enabled"].clone(),
            by_key(&v, "off")["value"].clone()
        ),
        (json!(true), json!(false), json!(true), json!("20"))
    );
    let (_, v) = patch(json!({"set": {"fresh": "4"}, "enabled": {"on": false, "off": true, "fresh": false, "missing": true}})).await;
    assert_eq!(
        (
            by_key(&v, "on")["enabled"].clone(),
            by_key(&v, "off")["enabled"].clone(),
            by_key(&v, "fresh")["enabled"].clone(),
            by_key(&v, "new")["enabled"].clone()
        ),
        (json!(false), json!(true), json!(false), json!(true))
    );
    assert_eq!(v.as_array().unwrap().len(), 4);

    // TestPatchVariablesRename
    put(json!([{"key": "a", "value": "1", "enabled": true}, {"key": "b", "value": "2", "enabled": false}, {"key": "tok", "value": "sk-1", "kind": "secret", "enabled": true}, {"key": "c", "value": "3", "enabled": true}])).await;
    let ct = env.ciphertext(&id, "tok").await;
    let (_, v) = patch(json!({"rename": {"b": "bee", "tok": "token", "gone": "x"}})).await;
    assert_eq!(keys(&v), "a,bee,token,c");
    assert_eq!(
        (
            v[1]["value"].clone(),
            v[1]["enabled"].clone(),
            v[1]["kind"].clone()
        ),
        (json!("2"), json!(false), json!("default"))
    );
    assert_eq!(
        (v[2]["kind"].clone(), v[2]["hasValue"].clone()),
        (json!("secret"), json!(true))
    );
    assert_eq!(env.ciphertext(&id, "token").await, ct);
    let (st, _) =
        patch(json!({"remove": ["a"], "set": {"token": "changed"}, "rename": {"bee": "c"}})).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (_, v) = patch(json!({})).await;
    assert_eq!(
        (
            by_key(&v, "a")["value"].clone(),
            by_key(&v, "bee")["value"].clone(),
            by_key(&v, "c")["value"].clone(),
            by_key(&v, "token")["kind"].clone()
        ),
        (json!("1"), json!("2"), json!("3"), json!("secret"))
    );
    let (_, v) = patch(json!({"remove": ["c"], "rename": {"bee": "c"}})).await;
    assert_eq!(
        (
            by_key(&v, "bee"),
            by_key(&v, "c")["value"].clone(),
            v.as_array().unwrap().len()
        ),
        (Value::Null, json!("2"), 3)
    );
    let (_, v) = patch(json!({"rename": {"c": "bee"}})).await;
    assert_eq!(by_key(&v, "bee")["value"], "2");
    let (_, v) = patch(json!({"rename": {"a": "alpha"}, "set": {"alpha": "9"}})).await;
    assert_eq!(
        (by_key(&v, "a"), by_key(&v, "alpha")["value"].clone()),
        (Value::Null, json!("9"))
    );
    assert_eq!(
        patch(json!({"rename": {"alpha": " "}})).await.0,
        StatusCode::BAD_REQUEST
    );

    // TestPatchVariablesRenameTogether
    put(json!([{"key": "a", "value": "1", "enabled": true}, {"key": "b", "value": "2", "enabled": false}, {"key": "c", "value": "3", "enabled": true}])).await;
    let (_, v) = patch(json!({"rename": {"a": "b", "b": "a"}})).await;
    assert_eq!(pairs(&v), "b=1,a=2,c=3");
    assert_eq!(
        (
            by_key(&v, "b")["enabled"].clone(),
            by_key(&v, "a")["enabled"].clone()
        ),
        (json!(true), json!(false))
    );
    let (_, v) = patch(json!({"rename": {"b": "a", "a": "c", "c": "d"}})).await;
    assert_eq!(pairs(&v), "a=1,c=2,d=3");
    let (_, v) = patch(json!({"rename": {"d": "c", "c": "b", "a": "x"}})).await;
    assert_eq!(pairs(&v), "x=1,b=2,c=3");
    assert_eq!(
        patch(json!({"rename": {"x": "y", "b": "y"}})).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(pairs(&patch(json!({})).await.1), "x=1,b=2,c=3");
    assert_eq!(
        patch(json!({"rename": {"x": "b", "b": "c"}})).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(pairs(&patch(json!({})).await.1), "x=1,b=2,c=3");

    // TestPatchVariablesSecretsAndScript
    put(json!([{"key": "tok", "value": "sk-1", "kind": "secret", "enabled": true}, {"key": "plain", "value": "p", "enabled": true}])).await;
    let ct = env.ciphertext(&id, "tok").await;
    let (_, v) = patch(json!({"secrets": {"tok": ""}, "enabled": {"tok": false}})).await;
    assert_eq!(
        (
            env.ciphertext(&id, "tok").await,
            by_key(&v, "tok")["hasValue"].clone(),
            by_key(&v, "tok")["enabled"].clone()
        ),
        (ct, json!(true), json!(false))
    );
    for key in ["newsecret", "plain"] {
        assert_eq!(
            patch(json!({"secrets": {key: ""}})).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        env.count(
            "SELECT count(*) FROM env_vars WHERE key='newsecret' OR kind='secret' AND ciphertext=''"
        )
        .await,
        0
    );
    let (_, v) = patch(json!({"script": {"session": "abc", "plain": "q"}})).await;
    assert_eq!(
        (
            by_key(&v, "session")["kind"].clone(),
            by_key(&v, "session")["value"].clone(),
            by_key(&v, "session")["enabled"].clone()
        ),
        (json!("script"), json!("abc"), json!(true))
    );
    assert_eq!(
        (
            by_key(&v, "plain")["kind"].clone(),
            by_key(&v, "plain")["value"].clone()
        ),
        (json!("script"), json!("q"))
    );
    let (st, v) = patch(json!({"set": {"x": "1"}, "script": {"x": "2"}})).await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("Variable x appears twice"))
    );

    // TestPatchVariablesOrder
    put(json!([])).await;
    let (_, v) = patch(json!({"set": {"x": "1", "y": "2", "path": "/v1"}, "script": {"base": "b"}, "secrets": {"tok": "sk-1"}, "order": ["x", "y", "tok", "base", "path"]})).await;
    assert_eq!(keys(&v), "x,y,tok,base,path");
    let (_, v) = patch(json!({"set": {"x": "10", "b2": "1", "a2": "1", "c2": "1"}, "order": ["c2", "x", "gone", " c2 "]})).await;
    assert_eq!(keys(&v), "x,y,tok,base,path,c2,a2,b2");
    let (_, v) = patch(json!({"set": {"zz": "1", "aa": "1"}})).await;
    assert_eq!(keys(&v), "x,y,tok,base,path,c2,a2,b2,aa,zz");

    // TestPatchVariablesNeedsEditRights
    env.user("victor").await;
    let ws: String = sqlx::query_scalar("SELECT id::text FROM workspaces WHERE name = 'W olivia'")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM members WHERE user_id = 'victor'")
        .execute(&env.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO members (workspace_id, user_id, role) VALUES ($1::uuid, 'victor', 'viewer')",
    )
    .bind(&ws)
    .execute(&env.pool)
    .await
    .unwrap();
    env.session("victor", "t-victor", "1 hour").await;
    let (st, _) = env
        .call(
            Method::PATCH,
            &path,
            "cookie:t-victor",
            Some(json!({"set": {"a": "1"}})),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    env.drop_db().await;
}

/// Issue #980: a workspace secret pasted into a plain variable is masked in every answer to an
/// MCP caller; other callers and the stored rows are unchanged; a write-back keeps the value, and
/// a changed value with the mask is refused.
#[tokio::test]
async fn answers_to_mcp_callers_mask_the_workspace_secrets() {
    let Some(env) = setup("mcpmask").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    const S: &str = "tok-980-aaaaaaaa";
    let a = env.owner("m").await;
    sqlx::query("UPDATE users SET prefs = prefs || '{\"mcpAccess\": true}' WHERE id = 'm'")
        .execute(&env.pool)
        .await
        .unwrap();
    let mcp = format!("mcp:{a}");
    let id = env.make_env(&a, "Staging").await;
    let path = format!("/api/environments/{id}/variables");
    let (st, v) = env
        .call(
            Method::PUT,
            &path,
            &a,
            Some(json!([
                {"key": "tok", "value": S, "kind": "secret", "enabled": true},
                {"key": "pasted", "value": format!("Bearer {S}"), "enabled": true},
                {"key": "plain", "value": "x", "enabled": true}
            ])),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, text) = env.call_raw(Method::GET, &path, &mcp, None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !text.contains(S) && text.contains("Bearer ••••••••"),
        "{text}"
    );
    let (_, text) = env.call_raw(Method::GET, &path, &a, None).await;
    assert!(
        text.contains(&format!("Bearer {S}")),
        "others get it: {text}"
    );

    // Written back as read, in another order: the value is kept.
    let (_, mut read) = env.call(Method::GET, &path, &mcp, None).await;
    read.as_array_mut().unwrap().reverse();
    for v in read.as_array_mut().unwrap() {
        if v["kind"] == "secret" {
            v["keep"] = json!(true); // the API's way to keep a secret it doesn't show
        }
    }
    let (st, v) = env.call(Method::PUT, &path, &mcp, Some(read.clone())).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(!v.to_string().contains(S), "the answer is masked: {v}");
    let (_, text) = env.call_raw(Method::GET, &path, &a, None).await;
    assert!(text.contains(&format!("Bearer {S}")), "kept: {text}");

    // A changed value, or a new one, with the mask is refused and nothing changes.
    for body in [
        json!([{"key": "pasted", "value": "Token ••••••••", "enabled": true}]),
        json!([{"key": "new", "value": "••••••••", "enabled": true}]),
    ] {
        let (st, v) = env.call(Method::PUT, &path, &mcp, Some(body)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        assert!(
            v["error"].as_str().unwrap().starts_with("0 holds ••••••••"),
            "{v}"
        );
    }
    let (st, v) = env
        .call(
            Method::PATCH,
            &path,
            &mcp,
            Some(json!({"set": {"a": "••••••••"}})),
        )
        .await;
    assert_eq!(
        (
            st,
            v["error"].as_str().unwrap_or("").starts_with("set.a holds")
        ),
        (StatusCode::BAD_REQUEST, true),
        "{v}"
    );
    // With something after the value, which the handler ignores, and with the mask escaped.
    for body in [
        "{\"set\":{\"b\":\"••••••••\"}} {}".to_string(),
        format!("{{\"set\":{{\"b\":\"{}\"}}}}", "\\u2022".repeat(8)),
    ] {
        let (st, text) = env.call_raw(Method::PATCH, &path, &mcp, Some(body)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{text}");
    }
    let (_, text) = env.call_raw(Method::GET, &path, &a, None).await;
    assert!(
        text.contains(&format!("Bearer {S}")) && !text.contains("Token"),
        "{text}"
    );
    // Audit rows are written by a detached task.
    let mut refused = 0;
    for _ in 0..50 {
        refused = env
            .count("SELECT count(*) FROM audit_events WHERE outcome='failure' AND details->>'client'='mcp'")
            .await;
        if refused >= 5 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(refused, 5, "each refused change is audited");

    // When the secrets can't be read, the MCP caller gets an error, not the values.
    env.fake
        .fail
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (st, text) = env.call_raw(Method::GET, &path, &mcp, None).await;
    assert_eq!(st, StatusCode::INTERNAL_SERVER_ERROR, "{text}");
    assert!(!text.contains(S));
    env.drop_db().await;
}

#[tokio::test]
async fn environment_versions_and_a_deleted_one_never_hold_secrets() {
    let Some(env) = setup("env_versions").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let who = env.owner("vera").await;
    let id = env.make_env(&who, "Staging").await;
    let vars = format!("/api/environments/{id}/variables");
    let versions = format!("/api/environments/{id}/versions");
    let kept = "SELECT count(*) FROM item_versions WHERE doc::text LIKE '%plain-first%' OR doc::text LIKE '%hidden-%'";
    let patch = |body: Value| env.call(Method::PATCH, &vars, &who, Some(body));

    // "key1" starts as a plain value and is made a secret afterwards.
    patch(
        json!({"set": {"base": "https://one.test", "key1": "plain-first"}, "secrets": {"pin": "hidden-1"}}),
    )
    .await;
    patch(json!({"set": {"base": "https://two.test"}, "secrets": {"key1": "plain-first"}})).await;
    let (st, v) = env.call(Method::GET, &versions, &who, None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let list = v["versions"].as_array().unwrap();
    assert_eq!(list.len(), 3, "{v}");
    assert_eq!(list[2]["action"], "original");
    assert_eq!(list[0]["secretsChanged"], true);
    assert_eq!(env.count(kept).await, 0, "a secret value is kept");
    assert!(!v.to_string().contains("plain-first"), "{v}");

    // A script's change is not a save: the next one keeps it apart.
    sqlx::query("UPDATE env_vars SET value='https://script.test' WHERE key='base'")
        .execute(&env.pool)
        .await
        .unwrap();
    patch(json!({"set": {"extra": "1"}})).await;
    let (_, v) = env.call(Method::GET, &versions, &who, None).await;
    assert_eq!(v["versions"][1]["action"], "script", "{v}");
    assert_eq!(v["versions"][0]["changes"][0]["field"], "variables");

    // Back to the first save: the secrets stay as they are, one added since too.
    let first = v["versions"].as_array().unwrap();
    let first = first[first.len() - 2]["id"].as_str().unwrap().to_string();
    patch(json!({"secrets": {"later": "hidden-2"}, "rename": {"pin": "code"}})).await;
    let sealed = env.ciphertext(&id, "code").await;
    let (st, back) = env
        .call(
            Method::POST,
            &format!("{versions}/{first}/restore"),
            &who,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{back}");
    assert_eq!(back["missing"], json!(["pin"]));
    let (_, now) = env.call(Method::GET, &vars, &who, None).await;
    assert_eq!(by_key(&now, "base")["value"], "https://one.test");
    assert_eq!(by_key(&now, "extra"), Value::Null);
    // It was a plain value then, but a restore doesn't turn a secret back.
    assert_eq!(by_key(&now, "key1")["kind"], "secret");
    assert_eq!(by_key(&now, "later")["hasValue"], true);
    assert_eq!(env.ciphertext(&id, "code").await, sealed);
    assert_eq!(by_key(&now, "pin")["hasValue"], false);

    // Deleted and brought back under the same id, with its versions and without its secrets.
    let (st, _) = env
        .call(
            Method::DELETE,
            &format!("/api/environments/{id}"),
            &who,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    requara_server::jobs::schedule::prune(&env.pool, 0).await;
    env.make_env(&who, "Staging").await;
    // A key without the environment scopes doesn't reach deleted environments either.
    sqlx::query("INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ('vera', 'c', 'rk_test', 'xxxx', $1, ARRAY['collections:read','collections:write'])")
        .bind(hash_token("rk_test_colls"))
        .execute(&env.pool)
        .await
        .unwrap();
    let (st, mine) = env
        .call(Method::GET, "/api/deleted", "rk_test_colls", None)
        .await;
    assert_eq!((st, &mine["items"]), (StatusCode::OK, &json!([])), "{mine}");
    let (_, all) = env.call(Method::GET, "/api/deleted", &who, None).await;
    let hidden = all["items"][0]["id"].as_str().unwrap();
    let (st, _) = env
        .call(
            Method::POST,
            &format!("/api/deleted/{hidden}/restore"),
            "rk_test_colls",
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (_, d) = env.call(Method::GET, "/api/deleted", &who, None).await;
    assert_eq!(d["items"][0]["kind"], "environment", "{d}");
    assert_eq!(d["items"][0]["place"], "5 variables");
    let item = d["items"][0]["id"].as_str().unwrap();
    let (st, back) = env
        .call(
            Method::POST,
            &format!("/api/deleted/{item}/restore"),
            &who,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{back}");
    assert_eq!(back["id"], json!(id));
    assert_eq!(back["missing"], json!(["code", "key1", "later", "pin"]));
    let (_, now) = env.call(Method::GET, &vars, &who, None).await;
    assert_eq!(by_key(&now, "base")["value"], "https://one.test");
    let (_, v) = env.call(Method::GET, &versions, &who, None).await;
    assert!(!v["versions"].as_array().unwrap().is_empty());
    assert_eq!(env.count(kept).await, 0);
    env.drop_db().await;
}
