//! Ask Requara, the chat about the open workspace (issue #791). Admins choose its providers and
//! models under /api/admin/ask; everyone signed in asks at /api/ask, as themselves: the chat reads
//! and changes the workspace through this server's own routes with the caller's session, so it can
//! do what the caller can and nothing else. What it may read, and how secrets stay hidden from the
//! provider, is in the requara-ask crate. It is off until an admin turns it on.
//!
//! The provider keys are kept by the secrets provider only (OpenBao, Vault, or encrypted). They are never returned, logged or audited.

use std::net::SocketAddr;
use std::sync::{Arc, Once};
use std::time::Duration;

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{ConnectInfo, Path, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, header},
    response::Response,
    routing::{MethodFilter, on},
};
use futures::future::BoxFuture;
use requara_ask::{
    Context, Event, Fail, Message, Question, Refused, Workspace, ask, masker,
    provider::{EFFORTS, Kind, Model, Provider, clean_address},
    tools::{self, Change, NotApplied},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use tower::ServiceExt;

use super::AppState;
use super::admin::{Call as AdminCall, admin_call};
use super::call::{self, Call, only};
use crate::http::{
    audit::AuditEntry,
    body::{MAX_JSON_BODY, decode_json},
    errors::{http_error, server_error, write_json},
    mcp::as_chat,
    mcpredact::{Routes, workspace_secrets},
};
use crate::secrets::Store;

pub fn routes(app: Routes) -> Router<Arc<AppState>> {
    let applied = app.clone();
    Router::new()
        .route(
            "/api/admin/ask",
            only(
                on(MethodFilter::GET, get_settings).on(MethodFilter::PUT, put_settings),
                &["GET", "PUT"],
            ),
        )
        .route(
            "/api/admin/ask/providers/{id}",
            only(
                on(MethodFilter::PUT, put_models).on(MethodFilter::DELETE, remove_provider),
                &["DELETE", "PUT"],
            ),
        )
        .route(
            "/api/admin/ask/providers/{id}/check",
            only(on(MethodFilter::POST, check_provider), &["POST"]),
        )
        .route(
            "/api/ask",
            only(
                on(MethodFilter::GET, crate::call_handler!(info)).on(
                    MethodFilter::POST,
                    move |State(s): State<Arc<AppState>>, req: Request| {
                        let caller = Caller::of(&s, &app, &req);
                        async move { call::run(s, req, move |c| question(c, caller)).await }
                    },
                ),
                &["GET", "POST"],
            ),
        )
        .route(
            "/api/ask/apply",
            only(
                on(
                    MethodFilter::POST,
                    move |State(s): State<Arc<AppState>>, req: Request| {
                        let caller = Caller::of(&s, &applied, &req);
                        async move { call::run(s, req, move |c| apply(c, caller)).await }
                    },
                ),
                &["POST"],
            ),
        )
}

// ----- settings -----

/// The row 'ask' of instance_settings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Settings {
    enabled: bool,
    /// "anthropic/claude-…": a provider's id and one of its models.
    default_model: String,
    providers: Vec<Saved>,
}

/// A provider whose key and address were checked.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Saved {
    id: String,
    address: String,
    has_key: bool,
    key_added_at: String,
    key_added_by: String,
    /// The models people may choose.
    models: Vec<Model>,
}

impl Settings {
    fn provider(&self, id: &str) -> Option<&Saved> {
        self.providers.iter().find(|p| p.id == id)
    }

    /// (provider, model) of "anthropic/claude-…", when people may choose it.
    fn model(&self, id: &str) -> Option<(&Saved, &Model)> {
        let (provider, model) = id.split_once('/')?;
        let p = self.provider(provider)?;
        Some((p, p.models.iter().find(|m| m.id == model)?))
    }

    /// The default is always one of the models, and without models the chat is off.
    fn settle(&mut self) {
        if self.model(&self.default_model).is_none() {
            self.default_model = self
                .providers
                .iter()
                .find_map(|p| Some(format!("{}/{}", p.id, p.models.first()?.id)))
                .unwrap_or_default();
        }
        self.enabled &= !self.default_model.is_empty();
    }
}

async fn load<'e, E>(db: E) -> Result<Settings, sqlx::Error>
where
    E: sqlx::PgExecutor<'e>,
{
    let raw: Option<String> =
        sqlx::query_scalar("SELECT value::text FROM instance_settings WHERE key = 'ask'")
            .fetch_optional(db)
            .await?;
    Ok(raw
        .and_then(|r| serde_json::from_str(&r).ok())
        .unwrap_or_default())
}

/// Changes the settings, one change at a time.
async fn change(
    s: &AppState,
    by: &str,
    f: impl FnOnce(&mut Settings) -> Result<(), Response> + Send,
) -> Result<Settings, Response> {
    let run = async {
        let mut tx = s.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('requara:ask'))")
            .execute(&mut *tx)
            .await?;
        let mut v = load(&mut *tx).await?;
        if let Err(r) = f(&mut v) {
            return Ok(Err(r));
        }
        v.settle();
        sqlx::query(
            "INSERT INTO instance_settings (key, value, updated_by, updated_at) VALUES ('ask', $1::text::jsonb, $2, now())
             ON CONFLICT (key) DO UPDATE SET value = $1::text::jsonb, updated_by = $2, updated_at = now()",
        )
        .bind(serde_json::to_string(&v).unwrap_or_default())
        .bind(by)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Ok(v))
    };
    match run.await {
        Ok(r) => r,
        Err(e) => Err(server_error(&e as &sqlx::Error)),
    }
}

fn bad(msg: &str) -> Response {
    http_error(StatusCode::BAD_REQUEST, msg)
}

/// A provider's or the chat's failure, with its code for the panel.
fn failed(status: StatusCode, f: &Fail) -> Response {
    write_json(status, &json!({"error": f.message, "code": f.code}))
}

async fn body<T: serde::de::DeserializeOwned>(b: Body) -> Result<T, Response> {
    let bytes = super::account::read_body(b).await?;
    decode_json(&bytes, MAX_JSON_BODY).map_err(|(s, m)| http_error(s, &m))
}

fn who(c: &AdminCall) -> String {
    if c.p.kind == "token" {
        format!("token:{}", c.p.token_name)
    } else {
        c.p.email.clone()
    }
}

async fn audited(c: &AdminCall, s: &AppState, action: &str, provider: &str, details: Value) {
    let e = AuditEntry {
        action: action.into(),
        target_type: "settings".into(),
        target_id: provider.into(),
        target_label: "Ask Requara".into(),
        details: details.as_object().cloned().unwrap_or_default(),
        ..Default::default()
    };
    c.audit(s, e).await;
}

fn kind(id: &str) -> Result<Kind, Response> {
    Kind::from_id(id).ok_or_else(|| http_error(StatusCode::NOT_FOUND, "Not found"))
}

fn key_path(s: &AppState, id: &str) -> String {
    format!("requara/{}/ask/{id}", s.services.ask.env)
}

const NO_STORE: &str = "This server has no secrets provider to keep the key in";

/// What an admin reads when the provider refuses a key.
fn key_refused(store: &Store) -> String {
    let name = store.name();
    match store.provider() {
        p if p.is_bao() => format!(
            "{name} didn't let the server use its Ask Requara keys. Update the server's {name} policy: see Ask Requara in the install guide"
        ),
        _ => "The server couldn't use its Ask Requara keys: see the server log".to_string(),
    }
}

async fn stored_key(s: &AppState, id: &str) -> Result<Option<String>, Response> {
    let Some(store) = &s.store else {
        return Err(http_error(StatusCode::SERVICE_UNAVAILABLE, NO_STORE));
    };
    store.value(&key_path(s, id)).await.map_err(|e| {
        tracing::error!(error = %format!("{e:#}"), "ask requara: read the provider key");
        http_error(StatusCode::BAD_GATEWAY, &key_refused(store))
    })
}

fn provider(s: &AppState, kind: Kind, address: &str, key: String) -> Provider {
    // The provider clients take the process's TLS provider. Making a rustls configuration sets
    // it to the only one this server is built with.
    static TLS: Once = Once::new();
    TLS.call_once(|| {
        let _ = rustls::ClientConfig::builder();
    });
    let ask = &s.services.ask;
    Provider {
        kind,
        address: match kind {
            Kind::Anthropic => ask.anthropic.clone(),
            Kind::OpenRouter => ask.openrouter.clone(),
            _ => address.to_string(),
        },
        key,
    }
}

/// admin_call, or its refusal as the answer.
macro_rules! admin {
    ($s:expr, $method:expr, $uri:expr, $headers:expr, $peer:expr) => {
        match admin_call(&$s, &$method, &$uri, &$headers, $peer).await {
            Ok(c) => c,
            Err(r) => return r,
        }
    };
}

macro_rules! ok {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
}

async fn get_settings(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let _call = admin!(s, method, uri, headers, peer);
    match load(&s.pool).await {
        Ok(v) => write_json(StatusCode::OK, &v),
        Err(e) => server_error(&e),
    }
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct SettingsIn {
    enabled: Option<bool>,
    default_model: Option<String>,
}

async fn put_settings(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    raw: Body,
) -> Response {
    let c = admin!(s, method, uri, headers, peer);
    let input: SettingsIn = ok!(body(raw).await);
    let by = who(&c);
    let v = change(&s, &by, |v| {
        if let Some(m) = input.default_model {
            if v.model(&m).is_none() {
                return Err(bad("Choose one of the models that people may use"));
            }
            v.default_model = m;
        }
        if let Some(on) = input.enabled {
            if on && v.providers.iter().all(|p| p.models.is_empty()) {
                return Err(bad("Set up a provider and choose a model first"));
            }
            v.enabled = on;
        }
        Ok(())
    });
    let v = ok!(v.await);
    let details = json!({"enabled": v.enabled, "defaultModel": v.default_model});
    audited(&c, &s, "ask.settings_updated", "", details).await;
    write_json(StatusCode::OK, &v)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CheckIn {
    key: String,
    address: String,
    /// Only tests whether this model can use tools; nothing is stored.
    model: String,
}

/// Asks a provider for its models with the key and the address given, or with the stored ones,
/// and keeps them when it answers.
async fn check_provider(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    raw: Body,
) -> Response {
    let c = admin!(s, method, uri, headers, peer);
    let kind = ok!(kind(&id));
    let input: CheckIn = ok!(body(raw).await);
    let settings = match load(&s.pool).await {
        Ok(v) => v,
        Err(e) => return server_error(&e),
    };
    let saved = settings.provider(&id).cloned().unwrap_or_default();
    let address = match (kind.has_address(), input.address.trim()) {
        (false, _) => String::new(),
        (true, "") if !saved.address.is_empty() => saved.address.clone(),
        (true, "") if kind == Kind::Local => requara_ask::provider::OLLAMA.into(),
        (true, a) => match clean_address(a) {
            Ok(a) => a,
            Err(f) => return failed(StatusCode::BAD_REQUEST, &f),
        },
    };
    let new_key = input.key.trim().to_string();
    // A stored key only goes to the address it was given for.
    let key = if !new_key.is_empty() {
        new_key.clone()
    } else if saved.has_key && saved.address == address {
        ok!(stored_key(&s, &id).await).unwrap_or_default()
    } else {
        String::new()
    };
    if key.is_empty() && kind.needs_key() {
        return bad("Enter the key first");
    }
    let has_key = !key.is_empty();
    let p = provider(&s, kind, &address, key);
    if !input.model.is_empty() {
        return match p.test_model(&input.model).await {
            Ok(()) => write_json(StatusCode::OK, &json!({"ok": true})),
            Err(f) => failed(StatusCode::UNPROCESSABLE_ENTITY, &f),
        };
    }
    let models = match p.models().await {
        Ok(m) => m,
        Err(f) => return failed(StatusCode::UNPROCESSABLE_ENTITY, &f),
    };
    if !new_key.is_empty() {
        let Some(store) = &s.store else {
            return http_error(StatusCode::SERVICE_UNAVAILABLE, NO_STORE);
        };
        if let Err(e) = store.put_value(&key_path(&s, &id), &new_key).await {
            tracing::error!(error = %format!("{e:#}"), "ask requara: store the provider key");
            return http_error(StatusCode::BAD_GATEWAY, &key_refused(store));
        }
    } else if saved.has_key && !has_key {
        ok!(forget_key(&s, &id).await);
    }
    let by = who(&c);
    let v = change(&s, &by, |v| {
        if v.provider(&id).is_none() {
            v.providers.push(Saved {
                id: id.clone(),
                ..Default::default()
            });
        }
        let Some(p) = v.providers.iter_mut().find(|p| p.id == id) else {
            return Ok(());
        };
        if p.address != address {
            // Another service: its models are others.
            p.models.clear();
            p.address = address.clone();
        }
        p.has_key = has_key;
        if !new_key.is_empty() {
            p.key_added_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            p.key_added_by = by.clone();
        } else if !has_key {
            (p.key_added_at, p.key_added_by) = Default::default();
        }
        // What the provider says about a chosen model may have changed.
        for m in &mut p.models {
            if let Some(now) = models.iter().find(|n| n.id == m.id) {
                *m = now.clone();
            }
        }
        Ok(())
    });
    let v = ok!(v.await);
    if !new_key.is_empty() || saved.address != address || settings.provider(&id).is_none() {
        let details = json!({"provider": id, "address": address, "newKey": !new_key.is_empty()});
        audited(&c, &s, "ask.provider_saved", &id, details).await;
    }
    write_json(StatusCode::OK, &json!({"settings": v, "models": models}))
}

async fn forget_key(s: &AppState, id: &str) -> Result<(), Response> {
    let Some(store) = &s.store else {
        return Ok(());
    };
    store.delete_value(&key_path(s, id)).await.map_err(|e| {
        tracing::error!(error = %format!("{e:#}"), "ask requara: remove the provider key");
        http_error(StatusCode::BAD_GATEWAY, &key_refused(store))
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ModelsIn {
    models: Vec<Model>,
}

/// The models of a provider that people may choose.
async fn put_models(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    raw: Body,
) -> Response {
    let c = admin!(s, method, uri, headers, peer);
    ok!(kind(&id));
    let ModelsIn { mut models } = ok!(body(raw).await);
    if models.len() > 100 {
        return bad("Choose at most 100 models");
    }
    for m in &mut models {
        m.id = m.id.trim().into();
        m.name = m.name.trim().into();
        if m.name.is_empty() {
            m.name = m.id.clone();
        }
        if m.id.is_empty() || m.id.len() > 200 || m.name.len() > 200 {
            return bad("A model needs a name of up to 200 characters");
        }
        if m.tools == Some(false) {
            return bad(&format!(
                "{} can't use tools, and the chat needs them",
                m.name
            ));
        }
        m.efforts.retain(|e| EFFORTS.contains(&e.as_str()));
    }
    let names: Vec<String> = models.iter().map(|m| m.id.clone()).collect();
    let by = who(&c);
    let v = change(&s, &by, |v| {
        match v.providers.iter_mut().find(|p| p.id == id) {
            Some(p) => p.models = models,
            None => return Err(bad("Check the provider first")),
        }
        Ok(())
    });
    let v = ok!(v.await);
    let details = json!({"provider": id, "models": names});
    audited(&c, &s, "ask.models_updated", &id, details).await;
    write_json(StatusCode::OK, &v)
}

async fn remove_provider(
    State(s): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let c = admin!(s, method, uri, headers, peer);
    ok!(kind(&id));
    // The key first: when that fails, the console still shows that there is one.
    ok!(forget_key(&s, &id).await);
    let by = who(&c);
    let v = change(&s, &by, |v| {
        v.providers.retain(|p| p.id != id);
        Ok(())
    });
    let v = ok!(v.await);
    audited(&c, &s, "ask.provider_removed", &id, json!({"provider": id})).await;
    write_json(StatusCode::OK, &v)
}

// ----- the chat -----

fn session_only(c: &Call) -> Result<(), Response> {
    if c.p.session_hash.is_none() {
        return Err(http_error(
            StatusCode::FORBIDDEN,
            "Ask Requara works in the Requara app, not with an API key",
        ));
    }
    Ok(())
}

/// What the panel offers: whether the chat is on, and the models with their effort levels.
async fn info(c: Call) -> Response {
    ok!(session_only(&c));
    let v = match load(&c.s.pool).await {
        Ok(v) => v,
        Err(e) => return server_error(&e),
    };
    if !v.enabled {
        return write_json(StatusCode::OK, &json!({"enabled": false}));
    }
    let models: Vec<Value> = v
        .providers
        .iter()
        .flat_map(|p| {
            p.models.iter().map(move |m| {
                json!({"id": format!("{}/{}", p.id, m.id), "name": m.name, "efforts": m.efforts})
            })
        })
        .collect();
    write_json(
        StatusCode::OK,
        &json!({"enabled": true, "models": models, "defaultModel": v.default_model}),
    )
}

/// The caller, for the calls the chat makes to this server's own routes.
struct Caller {
    s: Arc<AppState>,
    app: Routes,
    headers: HeaderMap,
    peer: Option<ConnectInfo<SocketAddr>>,
}

/// What the routes read about who calls, from where.
const PASSED_ON: [&str; 8] = [
    "authorization",
    "cookie",
    "x-workspace",
    "x-requested-with",
    "user-agent",
    "true-client-ip",
    "x-real-ip",
    "x-forwarded-for",
];

impl Caller {
    fn of(s: &Arc<AppState>, app: &Routes, req: &Request) -> Caller {
        let mut headers = HeaderMap::new();
        for h in PASSED_ON {
            for v in req.headers().get_all(h) {
                headers.append(HeaderName::from_static(h), v.clone());
            }
        }
        Caller {
            s: s.clone(),
            app: app.clone(),
            headers,
            peer: req.extensions().get().copied(),
        }
    }

    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, Refused> {
        let lost = |status: StatusCode| Refused {
            status: status.as_u16(),
            message: "Something went wrong on our side".into(),
        };
        let internal = || lost(StatusCode::INTERNAL_SERVER_ERROR);
        let router = self.app.get().ok_or_else(internal)?.clone();
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_LENGTH, body.len())
            .body(Body::from(body))
            .map_err(|_| internal())?;
        req.headers_mut().extend(self.headers.clone());
        if let Some(p) = self.peer {
            req.extensions_mut().insert(p);
        }
        let Ok(res) = router.oneshot(req).await;
        let status = res.status();
        let bytes = to_bytes(res.into_body(), 64 << 20)
            .await
            .map_err(|_| internal())?;
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if !status.is_success() {
            return Err(match v["error"].as_str() {
                Some(m) => Refused {
                    status: status.as_u16(),
                    message: m.into(),
                },
                None => lost(status),
            });
        }
        Ok(v)
    }
}

/// The caller's workspace.
struct Open {
    caller: Caller,
    id: String,
}

impl Workspace for Open {
    fn keeps_deleted(&self) -> bool {
        true
    }

    fn read<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<Value, Refused>> {
        Box::pin(self.caller.call("GET", path, None))
    }

    fn write<'a>(
        &'a self,
        method: &'a str,
        path: &'a str,
        body: Option<Value>,
    ) -> BoxFuture<'a, Result<Value, Refused>> {
        Box::pin(as_chat(self.caller.call(method, path, body)))
    }

    fn secrets<'a>(&'a self) -> BoxFuture<'a, Result<Vec<String>, Refused>> {
        Box::pin(async move {
            workspace_secrets(&self.caller.s, &self.id)
                .await
                .map_err(|e| {
                    tracing::error!(error = %format!("{e:#}"), "ask requara: read the secrets to hide");
                    Refused {
                        status: 500,
                        message: "Something went wrong on our side".into(),
                    }
                })
        })
    }
}

const OFF: &str = "Ask Requara is off on this server. An admin can turn it on";

#[derive(Deserialize, Default)]
#[serde(default)]
struct QuestionIn {
    model: String,
    effort: String,
    messages: Vec<Message>,
    context: Context,
}

/// Answers a question as a stream of events, each `data: {"type": …}`.
async fn question(mut c: Call, caller: Caller) -> Response {
    ok!(session_only(&c));
    let input: QuestionIn = ok!(c.json().await);
    let v = match load(&c.s.pool).await {
        Ok(v) => v,
        Err(e) => return server_error(&e),
    };
    if !v.enabled {
        return http_error(StatusCode::FORBIDDEN, OFF);
    }
    let Some((saved, model)) = v.model(&input.model) else {
        let f = Fail::new(
            "no_model",
            "Your admin no longer offers this model. Choose another",
        );
        return failed(StatusCode::BAD_REQUEST, &f);
    };
    let kind = ok!(kind(&saved.id));
    let key = if saved.has_key {
        ok!(stored_key(&c.s, &saved.id).await).unwrap_or_default()
    } else {
        String::new()
    };
    let provider = provider(&c.s, kind, &saved.address, key);
    let (model, efforts) = (model.id.clone(), model.efforts.clone());
    let ws = Open {
        id: c.p.workspace_id.clone(),
        caller,
    };
    let (tx, rx) = mpsc::unbounded_channel::<Event>();
    // The work ends when the browser goes away: the stream drops rx.
    tokio::spawn(async move {
        let q = Question {
            provider: &provider,
            model: &model,
            effort: efforts
                .iter()
                .find(|e| **e == input.effort)
                .map(String::as_str),
            messages: &input.messages,
            context: &input.context,
        };
        ask(&ws, q, &tx).await;
    });
    let mut ping = tokio::time::interval(Duration::from_secs(15));
    ping.reset();
    let events = futures::stream::unfold((rx, ping), |(mut rx, mut ping)| async move {
        let chunk = tokio::select! {
            e = rx.recv() => format!("data: {}\n\n", serde_json::to_string(&e?).ok()?),
            _ = ping.tick() => ": ping\n\n".to_string(),
        };
        Some((Ok::<_, std::convert::Infallible>(chunk), (rx, ping)))
    });
    let mut res = Response::new(Body::from_stream(events));
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert("x-accel-buffering", HeaderValue::from_static("no"));
    res
}

/// What the panel sends back of a preview.
#[derive(Deserialize)]
struct ApplyIn {
    tool: String,
    #[serde(default)]
    args: Map<String, Value>,
    #[serde(default)]
    stamp: String,
}

async fn apply(mut c: Call, caller: Caller) -> Response {
    ok!(session_only(&c));
    let input: ApplyIn = ok!(c.json().await);
    match load(&c.s.pool).await {
        Ok(v) if v.enabled => {}
        Ok(_) => return http_error(StatusCode::FORBIDDEN, OFF),
        Err(e) => return server_error(&e),
    }
    let ws = Open {
        id: c.p.workspace_id.clone(),
        caller,
    };
    let mask = match masker(&ws).await {
        Ok(m) => m,
        Err(f) => return failed(StatusCode::INTERNAL_SERVER_ERROR, &f),
    };
    let change = Change {
        tool: input.tool,
        args: input.args,
        stamp: input.stamp,
        ..Default::default()
    };
    match tools::apply(&ws, &change, &mask).await {
        Ok(done) => write_json(StatusCode::OK, &done),
        Err(NotApplied::OutOfDate) => http_error(
            StatusCode::CONFLICT,
            "This has changed since the preview was made. Ask again to get a new one",
        ),
        Err(NotApplied::Refused(r)) => http_error(
            StatusCode::from_u16(r.status).unwrap_or(StatusCode::BAD_REQUEST),
            &mask.text(&r.message),
        ),
    }
}
