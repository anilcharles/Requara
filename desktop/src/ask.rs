//! Ask Requara on this computer (#791): the chat's answers for the workspace kept here, made by
//! the same code as the server's (`requara-ask`), with the providers the person set up. The keys
//! are in this computer's keychain and nowhere else. An organization's workspace is answered by
//! its server instead (`api::Client::ask`).

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::sync::{Mutex, MutexGuard, OnceLock};

use anyhow::Result;
use futures::future::{BoxFuture, FutureExt as _, ready};
use requara_ask::provider::{Kind, Model, OLLAMA, Provider, clean_address};
use requara_ask::tools::{self, Applied, Change, NotApplied};
use requara_ask::{Context, Event, Fail, Message, Question, Refused};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::history::{Entry, History};
use crate::local::{self, RequestDoc};
use crate::varpatch::VariablesPatch;
use crate::workspace::{self, MY_REQUESTS, Place, Workspace};

// ----- settings -----

/// What `settings.json` keeps of the chat. Never a key.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AskSettings {
    pub providers: Vec<Saved>,
    /// The model and effort last chosen, by workspace.
    pub choices: BTreeMap<String, Choice>,
    /// The setup window has opened by itself once.
    pub introduced: bool,
}

/// A provider whose key and address were checked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Saved {
    pub id: String,
    pub address: String,
    pub has_key: bool,
    /// The day the key was added: "Dec 24, 2026".
    pub key_added: String,
    /// The models the panel lists.
    pub models: Vec<Model>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    pub model: String,
    pub effort: String,
}

impl AskSettings {
    pub fn provider(&self, id: &str) -> Option<&Saved> {
        self.providers.iter().find(|p| p.id == id)
    }

    pub fn ready(&self) -> bool {
        self.providers.iter().any(|p| !p.models.is_empty())
    }

    /// What a check found: the address and whether there is a key. Another address is another
    /// service, so its models are others.
    pub fn checked(&mut self, id: &str, address: &str, new_key: bool, has_key: bool) {
        let i = match self.providers.iter().position(|p| p.id == id) {
            Some(i) => i,
            None => {
                self.providers.push(Saved {
                    id: id.into(),
                    ..Default::default()
                });
                // In the order they are listed, whichever was set up first.
                let order = |p: &Saved| Kind::ALL.iter().position(|k| k.id() == p.id);
                self.providers.sort_by_key(order);
                self.providers.iter().position(|p| p.id == id).unwrap_or(0)
            }
        };
        let p = &mut self.providers[i];
        if p.address != address {
            p.models.clear();
            p.address = address.into();
        }
        p.has_key = has_key;
        if new_key {
            p.key_added = jiff::ZonedDateTime::now()
                .strftime("%b %-d, %Y")
                .to_string();
        } else if !has_key {
            p.key_added.clear();
        }
    }
}

// ----- keys -----

fn in_memory() -> bool {
    // Tests and screenshot runs never touch the keychain, so they can't prompt for a password.
    cfg!(test) || crate::auth::session_only()
}

fn memory() -> MutexGuard<'static, BTreeMap<String, String>> {
    static KEYS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());
    KEYS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The keychain's name of a provider's key.
fn account(id: &str) -> String {
    format!("ask:{id}")
}

fn load_key(id: &str) -> Option<String> {
    if in_memory() {
        return memory().get(id).cloned();
    }
    crate::auth::load_token(&account(id))
}

fn save_key(id: &str, key: &str) -> Result<()> {
    if in_memory() {
        memory().insert(id.into(), key.into());
        return Ok(());
    }
    crate::auth::save_token(&account(id), key)
}

pub fn forget_key(id: &str) {
    if in_memory() {
        memory().remove(id);
    } else {
        crate::auth::delete_token(&account(id));
    }
}

// ----- the network, off the UI thread -----

/// One runtime for the whole time the app is open: the providers' connections live on it.
fn runtime() -> &'static tokio::runtime::Handle {
    static HANDLE: OnceLock<tokio::runtime::Handle> = OnceLock::new();
    HANDLE.get_or_init(|| {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime for the chat");
        let handle = rt.handle().clone();
        std::thread::Builder::new()
            .name("ask".into())
            .spawn(move || rt.block_on(std::future::pending::<()>()))
            .expect("a thread for the chat");
        handle
    })
}

/// Runs `work` there; its end can be awaited anywhere.
pub fn spawn<T: Send + 'static>(
    work: impl Future<Output = T> + Send + 'static,
) -> oneshot::Receiver<T> {
    let (tx, rx) = oneshot::channel();
    runtime().spawn(async move {
        let _ = tx.send(work.await);
    });
    rx
}

/// The end of work that was spawned, on the UI thread. GPUI's test scheduler takes no wake-up from
/// another thread, so tests wait on the spot; `next` does the same.
pub async fn done<T>(work: oneshot::Receiver<T>) -> Result<T, oneshot::error::RecvError> {
    if cfg!(test) {
        return work.blocking_recv();
    }
    work.await
}

/// The next event of an answer, on the UI thread.
pub async fn next(events: &mut mpsc::UnboundedReceiver<Event>) -> Option<Event> {
    if cfg!(test) {
        return events.blocking_recv();
    }
    events.recv().await
}

/// Reading or writing the keychain can wait for the person, so not on the runtime's own thread.
async fn keychain<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(f).await.ok()
}

/// What a check of a provider found, already kept in the keychain when there is a new key.
#[derive(Debug)]
pub struct Checked {
    pub address: String,
    pub new_key: bool,
    pub has_key: bool,
    pub models: Vec<Model>,
}

/// The address to call: as typed, or a local model's usual one.
fn address_of(kind: Kind, typed: &str) -> Result<String, Fail> {
    match (kind.has_address(), typed.trim()) {
        (false, _) => Ok(String::new()),
        (true, "") if kind == Kind::Local => Ok(OLLAMA.into()),
        (true, a) => clean_address(a),
    }
}

/// The process's TLS provider, which Anthropic's client takes and doesn't bring itself. It is the
/// one reqwest uses for everything else here.
fn install_tls() {
    // An error means that there is one already.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

/// The provider with the key typed, or with the stored one when the address is still the same: a
/// key only goes to the address it was given for.
async fn provider(
    kind: Kind,
    address: String,
    key: &str,
    saved: Option<&Saved>,
) -> Result<Provider, Fail> {
    let mut key = key.trim().to_string();
    if key.is_empty() && saved.is_some_and(|s| s.has_key && s.address == address) {
        key = keychain(move || load_key(kind.id()))
            .await
            .flatten()
            .ok_or_else(|| {
                Fail::new(
                    "key_refused",
                    "The key can't be read from this computer's keychain. Enter it again",
                )
            })?;
    }
    if key.is_empty() && kind.needs_key() {
        return Err(Fail::new("key_refused", "Enter the key first"));
    }
    install_tls();
    Ok(Provider { kind, address, key })
}

/// Asks a provider for its models, and keeps a new key once it answers.
pub async fn check(
    kind: Kind,
    address: String,
    key: String,
    saved: Option<Saved>,
) -> Result<Checked, Fail> {
    check_at(kind, address_of(kind, &address)?, key, saved).await
}

async fn check_at(
    kind: Kind,
    address: String,
    key: String,
    saved: Option<Saved>,
) -> Result<Checked, Fail> {
    let p = provider(kind, address.clone(), &key, saved.as_ref()).await?;
    let models = p.models().await?;
    let new_key = !key.trim().is_empty();
    let has_key = !p.key.is_empty();
    if new_key {
        let key = p.key.clone();
        let kept = keychain(move || save_key(kind.id(), &key)).await;
        if !matches!(kept, Some(Ok(()))) {
            return Err(Fail::new(
                "keychain",
                "This computer's keychain didn't take the key",
            ));
        }
    } else if !has_key && saved.is_some_and(|s| s.has_key) {
        keychain(move || forget_key(kind.id())).await;
    }
    Ok(Checked {
        address,
        new_key,
        has_key,
        models,
    })
}

/// Whether a model whose name was typed answers and can use tools.
pub async fn test_model(kind: Kind, saved: Saved, model: String) -> Result<(), Fail> {
    let p = provider(kind, saved.address.clone(), "", Some(&saved)).await?;
    p.test_model(&model).await
}

/// A question about the workspace on this computer.
pub struct Asked {
    pub kind: Kind,
    pub saved: Saved,
    pub model: String,
    pub effort: String,
    pub messages: Vec<Message>,
    pub context: Context,
}

/// Answers; the events arrive on the receiver, and dropping it stops the answer.
pub fn ask_here(here: Here, q: Asked) -> mpsc::UnboundedReceiver<Event> {
    let (tx, rx) = mpsc::unbounded_channel();
    runtime().spawn(async move {
        let p = match provider(q.kind, q.saved.address.clone(), "", Some(&q.saved)).await {
            Ok(p) => p,
            Err(f) => {
                let _ = tx.send(Event::Error {
                    code: f.code.into(),
                    message: f.message,
                });
                return;
            }
        };
        let question = Question {
            provider: &p,
            model: &q.model,
            effort: Some(q.effort.as_str()).filter(|e| !e.is_empty()),
            messages: &q.messages,
            context: &q.context,
        };
        requara_ask::ask(&here, question, &tx).await;
    });
    rx
}

/// A question to the organization's server, the same way.
pub fn ask_server(client: crate::api::Client, body: Value) -> mpsc::UnboundedReceiver<Event> {
    let (tx, rx) = mpsc::unbounded_channel();
    runtime().spawn(client.ask(body, tx));
    rx
}

// ----- applying -----

/// Why a change wasn't made.
#[derive(Clone, Debug, PartialEq)]
pub enum NotDone {
    /// What it changes is no longer what the preview showed.
    OutOfDate,
    Refused {
        message: String,
        /// Trying once more can help.
        again: bool,
    },
    /// The answer never came, so it may have been made.
    Unsure,
}

/// Whether applying it calls other services, so it takes a while and changes nothing here but
/// History.
pub fn calls_out(change: &Change) -> bool {
    matches!(change.tool.as_str(), "send_request" | "run_collection")
}

impl Here {
    /// Makes a change that a preview showed. [`Here::done`] gives what came
    /// of it; nothing is saved yet.
    pub fn apply(&mut self, change: &Change) -> Result<Applied, NotDone> {
        // The server's folders are gone with their last request; the ones here only when that
        // is what was asked.
        self.tidy = matches!(change.tool.as_str(), "rename_folder" | "delete_folder");
        let here: &Here = self;
        // Everything here answers at once or blocks, so there is nothing to wait for.
        futures::executor::block_on(async {
            let mask = requara_ask::masker(here)
                .await
                .map_err(|f| NotDone::Refused {
                    message: f.message,
                    again: true,
                })?;
            tools::apply(here, change, &mask)
                .await
                .map_err(|e| match e {
                    NotApplied::OutOfDate => NotDone::OutOfDate,
                    NotApplied::Refused(r) => NotDone::Refused {
                        message: r.message,
                        again: true,
                    },
                })
        })
    }

    /// The workspace as it is now, and what was sent from it.
    pub fn done(self) -> (Workspace, Vec<Entry>) {
        (
            self.ws.into_inner().unwrap_or_else(|e| e.into_inner()),
            self.sent.into_inner().unwrap_or_else(|e| e.into_inner()),
        )
    }
}

// ----- the workspace on this computer, by the paths of the HTTP API -----

/// A copy of the workspace, so that a question or a change works on one state of it.
pub struct Here {
    ws: Mutex<Workspace>,
    history: History,
    /// What applying a change sent, oldest first.
    sent: Mutex<Vec<Entry>>,
    tidy: bool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn refused(status: u16, message: impl Into<String>) -> Refused {
    Refused {
        status,
        message: message.into(),
    }
}

fn gone(what: &str) -> Refused {
    refused(404, format!("This {what} is no longer here"))
}

fn failed(e: anyhow::Error) -> Refused {
    refused(400, format!("{e:#}"))
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}

impl Here {
    pub fn new(ws: Workspace, history: History) -> Here {
        Here {
            ws: Mutex::new(ws),
            history,
            sent: Mutex::new(vec![]),
            tidy: false,
        }
    }

    fn get(&self, path: &str) -> Result<Value, Refused> {
        let ws = lock(&self.ws);
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let parts: Vec<&str> = path.trim_start_matches("/api/").split('/').collect();
        Ok(match parts[..] {
            // With ?urls=1 each request says its URL, as on the server.
            ["collections"] => {
                let urls: HashMap<&str, &str> = match query {
                    "urls=1" => ws
                        .requests()
                        .map(|r| (r.id.as_str(), r.url.as_str()))
                        .collect(),
                    _ => HashMap::new(),
                };
                json!(
                ws.api_collections()
                    .iter()
                    .map(|c| {
                        let folders: Vec<Value> = c
                            .folders
                            .iter()
                            .map(|f| {
                                let requests: Vec<Value> = f
                                    .requests
                                    .iter()
                                    .map(|r| {
                                        let mut v = json!({"id": r.id, "name": r.name, "method": r.method});
                                        if let Some(u) = urls.get(r.id.as_str()) {
 v["url"] = json!(u);
                                        }
                                        v
                                    })
                                    .collect();
                                json!({"name": f.name, "requests": requests})
                            })
                            .collect();
                        json!({"id": c.id, "name": c.name, "kind": "collection", "folders": folders})
                    })
                    .collect::<Vec<_>>()
            )
            }
            // Collections here have no variables or auth of their own.
            ["collections", _, "settings"] => json!({"variables": []}),
            ["requests", id] => request(&ws, id).ok_or_else(|| gone("request"))?,
            ["environments"] => {
                let e = ws.api_environments();
                let items: Vec<Value> = e
                    .items
                    .iter()
                    .map(|e| json!({"id": e.id, "name": e.name, "count": e.count}))
                    .collect();
                json!({"activeId": e.active_id, "items": items})
            }
            ["environments", id, "variables"] => {
                let vars = ws.variables(id).map_err(|_| gone("environment"))?;
                json!(
                    vars.iter()
                        .map(|v| json!({"key": v.key, "value": v.value, "kind": v.kind, "enabled": v.enabled, "hasValue": v.has_value}))
                        .collect::<Vec<_>>()
                )
            }
            ["history"] => {
                let mut want: BTreeMap<String, String> = BTreeMap::new();
                for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
                    want.insert(k.into_owned(), v.to_lowercase());
                }
                let is = |k: &str, f: &dyn Fn(&str) -> bool| want.get(k).is_none_or(|v| f(v));
                json!(
                    self.history
                        .entries
                        .iter()
                        .filter(|e| is("method", &|m| e.method.eq_ignore_ascii_case(m)))
                        .filter(|e| is("q", &|q| e.url.to_lowercase().contains(q)))
                        .map(|e| {
                            json!({"id": e.id, "requestId": e.request_id, "method": e.method, "url": e.url,
                                "status": e.status, "durationMs": e.duration_ms, "envName": e.env_name,
                                "error": e.error, "createdAt": e.created_at})
                        })
                        .collect::<Vec<_>>()
                )
            }
            ["history", id] => {
                let e = self.history.get(id).ok_or_else(|| gone("entry"))?;
                json!({"id": e.id, "requestId": e.request_id, "method": e.method, "url": e.url,
                    "envName": e.env_name, "createdAt": e.created_at, "result": result(e)})
            }
            _ => return Err(refused(404, "Not found")),
        })
    }

    fn change(&self, method: &str, path: &str, body: Value) -> Result<Value, Refused> {
        let parts: Vec<&str> = path.trim_start_matches("/api/").split('/').collect();
        // These call other services; the lock is not held meanwhile.
        match (method, &parts[..]) {
            ("POST", ["requests", id, "send"]) => {
                let e = self.send(id, text(&body, "environmentId"))?;
                return Ok(json!({"result": result(&e), "historyId": e.id}));
            }
            ("POST", ["collections", id, "run"]) => return self.run(id, &body),
            _ => {}
        }
        let mut ws = lock(&self.ws);
        let ws = &mut *ws;
        Ok(match (method, &parts[..]) {
            ("POST", ["collections"]) => json!({"id": ws.create_collection(text(&body, "name"))}),
            ("PATCH", ["collections", id]) => {
                ws.rename_collection(id, text(&body, "name"))
                    .map_err(|_| gone("collection"))?;
                json!({"id": id})
            }
            ("DELETE", ["collections", id]) => {
                ws.delete_collection(id);
                Value::Null
            }
            ("POST", ["requests"]) => {
                let mut doc = RequestDoc::new_local(text(&body, "name"));
                let mut v = serde_json::to_value(&doc).map_err(|e| failed(e.into()))?;
                for (k, x) in body.as_object().into_iter().flatten() {
                    if !matches!(k.as_str(), "id" | "collectionId" | "folder") {
                        v[k] = x.clone();
                    }
                }
                doc = serde_json::from_value(v).map_err(|e| failed(e.into()))?;
                let mut place = ws.default_place();
                if !text(&body, "collectionId").is_empty() {
                    place.collection = text(&body, "collectionId").into();
                }
                place.folder = folder(ws, &place.collection, text(&body, "folder"), None)?;
                let id = doc.id.clone();
                ws.add_request(&place, doc)
                    .map_err(|_| gone("collection"))?;
                json!({"id": id})
            }
            ("PUT", ["requests", id]) => {
                let (old, place) = ws
                    .request(id)
                    .cloned()
                    .zip(ws.place_of(id))
                    .ok_or_else(|| gone("request"))?;
                let to = text(&body, "folder").to_string();
                let mut doc: RequestDoc =
                    serde_json::from_value(body).map_err(|e| failed(e.into()))?;
                // Where it is, is said by the tree here, not by the request.
                for k in ["collectionId", "folder"] {
                    match old.extra.get(k) {
                        Some(v) => doc.extra.insert(k.into(), v.clone()),
                        None => doc.extra.remove(k),
                    };
                }
                doc.id = id.to_string();
                ws.put_request(doc);
                if to != ws.path_of(id).1 {
                    let into = folder(ws, &place.collection, &to, place.folder.as_deref())?;
                    ws.move_request(id, into.as_deref()).map_err(failed)?;
                    self.tidy(ws, &place);
                }
                json!({"id": id})
            }
            ("DELETE", ["requests", id]) => {
                let place = ws.place_of(id).ok_or_else(|| gone("request"))?;
                ws.delete_request(id);
                self.tidy(ws, &place);
                Value::Null
            }
            ("POST", ["environments"]) => json!({"id": ws.create_environment(text(&body, "name"))}),
            ("PATCH", ["environments", id]) => {
                if text(&body, "name").is_empty() {
                    return Err(refused(400, "Environments on this computer have no colour"));
                }
                ws.rename_environment(id, text(&body, "name"))
                    .map_err(|_| gone("environment"))?;
                json!({"id": id})
            }
            ("DELETE", ["environments", id]) => {
                ws.delete_environment(id);
                Value::Null
            }
            ("PATCH", ["environments", id, "variables"]) => {
                let strings = |k: &str| -> Vec<(String, String)> {
                    let of = |v: &Value| v.as_str().unwrap_or_default().to_string();
                    let all = body[k].as_object().into_iter().flatten();
                    all.map(|(k, v)| (k.clone(), of(v))).collect()
                };
                let set = strings("set");
                let patch = VariablesPatch {
                    order: set.iter().map(|(k, _)| k.clone()).collect(),
                    set: set.into_iter().collect(),
                    remove: serde_json::from_value(body["remove"].clone()).unwrap_or_default(),
                    ..Default::default()
                };
                ws.patch_variables(id, &patch).map_err(failed)?;
                json!({"id": id})
            }
            _ => return Err(refused(404, "Not found")),
        })
    }

    /// A folder that a renamed or deleted folder's last request has left goes too.
    fn tidy(&self, ws: &mut Workspace, place: &Place) {
        let empty = |f: &str| {
            ws.collections
                .iter()
                .flat_map(|c| &c.folders)
                .any(|x| x.id == f && x.requests.is_empty())
        };
        if self.tidy
            && let Some(f) = place.folder.as_deref().filter(|f| empty(f))
        {
            ws.delete_folder(f);
        }
    }

    /// Sends a saved request from this computer, as the Send button does, and keeps it for
    /// History.
    fn send(&self, id: &str, env: &str) -> Result<Entry, Refused> {
        let (doc, filled, name, secrets) = {
            let ws = lock(&self.ws);
            let doc = ws.request(id).cloned().ok_or_else(|| gone("request"))?;
            if doc.is_websocket() {
                return Err(refused(
                    400,
                    "A WebSocket request can't be sent from here. Open it and press Connect",
                ));
            }
            let filled = workspace::fill_request(&doc, &ws.values_in(env));
            let mut secrets = crate::history::secrets_of(ws.secrets_in(env), &filled.auth);
            secrets.auth.extend(crate::transport::secrets(&filled));
            let name = ws.environments.iter().find(|e| e.id == env);
            let name = name.map(|e| e.name.clone()).unwrap_or_default();
            (doc, filled, name, secrets)
        };
        let result = local::send_cancellable(&filled, &local::Abort::default());
        let result = result.map_err(|e| format!("{e:#}"));
        let id = Some(doc.id.clone());
        let e = Entry::new(id, &doc.method, &doc.url, &name, &result, &secrets);
        lock(&self.sent).push(e.clone());
        Ok(e)
    }

    fn run(&self, id: &str, body: &Value) -> Result<Value, Refused> {
        let ids: Vec<String> = {
            let ws = lock(&self.ws);
            let c = ws.api_collections().into_iter().find(|c| c.id == id);
            let c = c.ok_or_else(|| gone("collection"))?;
            let requests = c.folders.into_iter().flat_map(|f| f.requests);
            // HTTP only, as a run on the server.
            let http = requests.filter(|r| r.method != "WS");
            http.map(|r| r.id).collect()
        };
        let times = body["iterations"].as_u64().unwrap_or(1);
        let (mut made, mut bad) = (0, 0);
        for _ in 0..times {
            for id in &ids {
                made += 1;
                if !(1..400).contains(&self.send(id, text(body, "environmentId"))?.status) {
                    bad += 1;
                }
            }
        }
        let calls = if made == 1 { "call" } else { "calls" };
        // Tests need the organization's server, so there is no count of them here.
        Ok(
            json!({"summary": format!("{made} {calls} made, {bad} failed or answered with an error.")}),
        )
    }
}

/// A request as the server gives it, with where it is.
fn request(ws: &Workspace, id: &str) -> Option<Value> {
    let mut v = serde_json::to_value(ws.request(id)?).ok()?;
    v["collectionId"] = json!(ws.place_of(id)?.collection);
    v["folder"] = json!(ws.path_of(id).1);
    Some(v)
}

fn result(e: &Entry) -> Value {
    let headers: Vec<Value> = e
        .headers
        .iter()
        .map(|(k, v)| json!({"key": k, "value": v}))
        .collect();
    json!({"status": e.status, "statusText": e.status_text, "durationMs": e.duration_ms,
        "sizeBytes": e.size_bytes, "headers": headers, "body": e.body, "error": e.error})
}

/// The folder of this name in a collection, made (after `after`, when given) if there is none.
fn folder(
    ws: &mut Workspace,
    collection: &str,
    name: &str,
    after: Option<&str>,
) -> Result<Option<String>, Refused> {
    if name.is_empty() {
        return Ok(None);
    }
    let c = ws.collections.iter().find(|c| c.id == collection);
    let c = c.ok_or_else(|| gone("collection"))?;
    if let Some(f) = c.folders.iter().find(|f| f.name == name) {
        return Ok(Some(f.id.clone()));
    }
    let id = ws.create_folder(collection, name).map_err(failed)?;
    let c = ws.collections.iter_mut().find(|c| c.id == collection);
    if let Some(c) = c
        && let Some(i) = c.folders.iter().position(|f| Some(f.id.as_str()) == after)
        && let Some(new) = c.folders.pop()
    {
        c.folders.insert(i + 1, new);
    }
    Ok(Some(id))
}

impl requara_ask::Workspace for Here {
    fn read<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<Value, Refused>> {
        ready(self.get(path)).boxed()
    }

    /// Only applying writes, and it runs where it may block.
    fn write<'a>(
        &'a self,
        method: &'a str,
        path: &'a str,
        body: Option<Value>,
    ) -> BoxFuture<'a, Result<Value, Refused>> {
        async move { self.change(method, path, body.unwrap_or_default()) }.boxed()
    }

    fn secrets<'a>(&'a self) -> BoxFuture<'a, Result<Vec<String>, Refused>> {
        let ws = lock(&self.ws);
        let vars = ws.environments.iter().flat_map(|e| &e.variables);
        let secret = vars.filter(|v| v.kind == "secret" && !v.value.is_empty());
        ready(Ok(secret.map(|v| v.value.clone()).collect())).boxed()
    }

    fn home(&self) -> String {
        let ws = lock(&self.ws);
        let first = ws.collections.first().map(|c| c.name.clone());
        first.unwrap_or_else(|| MY_REQUESTS.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Reply, Seen, TestServer};
    use crate::workspace::{LocalEnvironment, LocalVariable};
    use requara_ask::Workspace as _;

    const SECRET: &str = "s3cr3t-value-91";

    fn doc(id: &str, name: &str, url: &str) -> RequestDoc {
        RequestDoc {
            id: id.into(),
            url: url.into(),
            ..RequestDoc::new_local(name)
        }
    }

    /// "Users" with "List" at its top and "Get" and "Make" in the folder "Admin", and an
    /// environment with a plain and a secret variable.
    fn workspace(url: &str) -> Workspace {
        let mut ws = Workspace::default();
        let c = ws.create_collection("Users");
        let f = ws.create_folder(&c, "Admin").unwrap();
        ws.create_folder(&c, "Zoo").unwrap();
        let at = |folder: Option<&String>| Place {
            collection: c.clone(),
            folder: folder.cloned(),
        };
        ws.add_request(&at(None), doc("r1", "List", url)).unwrap();
        ws.add_request(&at(Some(&f)), doc("r2", "Get", url))
            .unwrap();
        ws.add_request(&at(Some(&f)), doc("r3", "Make", url))
            .unwrap();
        let var = |key: &str, value: &str, kind: &str| LocalVariable {
            key: key.into(),
            value: value.into(),
            enabled: true,
            kind: kind.into(),
        };
        ws.environments.push(LocalEnvironment {
            id: "e1".into(),
            name: "Production".into(),
            variables: vec![
                var("page_size", "20", "default"),
                var("api_token", SECRET, "secret"),
            ],
        });
        ws.select_environment(Some("e1".into()));
        ws
    }

    fn plan(here: &Here, tool: &str, args: Value) -> Result<Change, String> {
        let args = args.as_object().cloned().unwrap_or_default();
        futures::executor::block_on(async {
            let mask = requara_ask::masker(here).await.unwrap();
            let p = tools::plan(here, tool, &args, &mask).await?;
            Ok(p.change)
        })
    }

    /// Previews and applies a change, and gives the workspace after it.
    fn make(ws: &Workspace, tool: &str, args: Value) -> (Applied, Workspace) {
        let mut here = Here::new(ws.clone(), History::default());
        let change = plan(&here, tool, args).unwrap();
        let applied = here.apply(&change).unwrap();
        (applied, here.done().0)
    }

    fn tree(ws: &Workspace) -> Vec<(String, Vec<String>)> {
        let names = |r: &[RequestDoc]| r.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
        ws.collections
            .iter()
            .flat_map(|c| {
                std::iter::once((c.name.clone(), names(&c.requests))).chain(
                    c.folders
                        .iter()
                        .map(|f| (f.name.clone(), names(&f.requests))),
                )
            })
            .collect()
    }

    fn at(name: &str, requests: &[&str]) -> (String, Vec<String>) {
        (
            name.into(),
            requests.iter().map(|r| r.to_string()).collect(),
        )
    }

    #[test]
    fn a_key_is_refused_by_anthropic_and_not_before_it_is_asked() {
        let server = TestServer::start(|_| Reply::json(401, "{}"));
        let key = "sk-ant-not-a-key".to_string();
        let work = spawn(check_at(Kind::Anthropic, server.url.clone(), key, None));
        let fail = work.blocking_recv().unwrap().unwrap_err();
        let seen = server.drain();
        assert_eq!(seen.len(), 1, "{fail:?}");
        assert!(seen[0].target.starts_with("/v1/models"), "{seen:?}");
        assert_eq!(fail.code, "key_refused");
    }

    #[test]
    fn a_folder_is_renamed_in_its_place_and_deleted_with_its_requests() {
        let ws = workspace("https://x.test");
        let id = ws.collections[0].id.clone();
        let args = json!({"collection": id, "folder": "Admin", "name": "Staff"});
        let (_, new) = make(&ws, "rename_folder", args);
        let want = [
            at("Users", &["List"]),
            at("Staff", &["Get", "Make"]),
            at("Zoo", &[]),
        ];
        assert_eq!(tree(&new), want);
        let args = json!({"collection": "users", "folder": "Admin"});
        let (_, new) = make(&ws, "delete_folder", args);
        assert_eq!(tree(&new), [at("Users", &["List"]), at("Zoo", &[])]);
    }

    #[test]
    fn deleting_a_folders_last_request_leaves_the_folder() {
        let (_, ws) = make(
            &workspace("https://x.test"),
            "delete_request",
            json!({"id": "r2"}),
        );
        let (_, ws) = make(&ws, "delete_request", json!({"id": "r3"}));
        assert_eq!(
            tree(&ws),
            [at("Users", &["List"]), at("Admin", &[]), at("Zoo", &[])]
        );
    }

    #[test]
    fn a_change_far_into_a_script_shows_and_leaves_the_files() {
        let mut ws = workspace("https://x.test");
        let tests: String = (0..100).map(|i| format!("check({i});\n")).collect();
        let form = json!([{"key": "photo", "type": "file", "fileName": "me.png", "value": "Zm9ybQ==", "enabled": true}]);
        let mut r = ws.request("r1").unwrap().clone();
        r.extra.insert("postScript".into(), json!(tests));
        r.extra.insert("formData".into(), form.clone());
        ws.put_request(r);
        let args = json!({"id": "r1", "changes": {"postScript": format!("{tests}last();")}});
        let here = Here::new(ws.clone(), History::default());
        let rows = plan(&here, "update_request", args.clone()).unwrap().rows;
        assert_eq!(rows[0].new, "… 100 unchanged lines …\nlast();");
        let (_, new) = make(&ws, "update_request", args);
        let new = serde_json::to_value(new.request("r1").unwrap()).unwrap();
        assert_eq!(new["formData"], form);
        assert_eq!(new["postScript"], format!("{tests}last();"));
    }

    #[test]
    fn any_of_2000_requests_is_found() {
        let mut ws = workspace("https://x.test");
        let mut place = ws.place_of("r2").unwrap();
        for i in 0..2000 {
            place.folder = place.folder.filter(|_| i < 1000);
            let url = format!("https://x.test/item/{i}?token={SECRET}");
            ws.add_request(&place, doc(&format!("n{i}"), &format!("Item {i}"), &url))
                .unwrap();
        }
        let here = Here::new(ws, History::default());
        let read = |tool: &str, args: Value| {
            futures::executor::block_on(async {
                let mask = requara_ask::masker(&here).await.unwrap();
                let args = args.as_object().unwrap();
                tools::read(&here, tool, args, &mask).await.unwrap().0
            })
        };
        let all = read("list_collections", json!({}));
        assert!(
            all["note"].as_str().unwrap().contains("2003 in all"),
            "{all}"
        );
        for (i, folder) in [(999, "Admin"), (1999, "")] {
            let hit = read("find_requests", json!({"q": format!("/item/{i}?")}));
            assert_eq!(hit.as_array().unwrap().len(), 1, "{hit}");
            assert_eq!(
                (&hit[0]["id"], &hit[0]["folder"]),
                (&json!(format!("n{i}")), &json!(folder))
            );
            assert!(!hit.to_string().contains(SECRET));
            let r = read("get_request", json!({"id": hit[0]["id"]}));
            assert_eq!(r["name"], format!("Item {i}"));
        }
    }

    #[test]
    fn a_new_request_goes_where_the_preview_says() {
        let ws = workspace("https://x.test");
        let here = Here::new(ws.clone(), History::default());
        let args = json!({"name": "Ping", "url": "https://x.test/ping"});
        let change = plan(&here, "create_request", args.clone()).unwrap();
        assert_eq!(change.target, "Ping, in Users");
        let (applied, new) = make(&ws, "create_request", args);
        assert_eq!(tree(&new)[0], at("Users", &["List", "Ping"]));
        let made = new.request(&applied.request_id).unwrap();
        assert_eq!(
            (made.method.as_str(), made.url.as_str()),
            ("GET", "https://x.test/ping")
        );
        // Into a folder, which is made when there is none.
        let args =
            json!({"name": "Ping", "collectionId": ws.collections[0].id, "folder": "Health"});
        let (_, new) = make(&ws, "create_request", args);
        assert_eq!(tree(&new).last(), Some(&at("Health", &["Ping"])));
    }

    #[test]
    fn a_changed_request_keeps_everything_else() {
        let mut ws = workspace("https://x.test");
        let mut old = ws.request("r2").cloned().unwrap();
        old.extra
            .insert("settings".into(), json!({"timeoutMs": 500}));
        ws.put_request(old.clone());
        let args =
            json!({"id": "r2", "changes": {"auth": {"type": "bearer", "token": "{{api_token}}"}}});
        let (applied, new) = make(&ws, "update_request", args);
        assert_eq!(applied.request_id, "r2");
        let doc = new.request("r2").unwrap();
        assert_eq!(
            (doc.auth.kind.as_str(), doc.auth.token.as_str()),
            ("bearer", "{{api_token}}")
        );
        old.auth = doc.auth.clone();
        assert_eq!(*doc, old);
        assert_eq!(new.place_of("r2"), ws.place_of("r2"));
        // To another folder.
        let args = json!({"id": "r2", "changes": {"folder": "Zoo"}});
        let (_, new) = make(&ws, "update_request", args);
        assert_eq!(new.path_of("r2"), ("Users".into(), "Zoo".into()));
    }

    #[test]
    fn variables_change_and_a_secret_cant_be_set_or_seen() {
        let ws = workspace("https://x.test");
        let args = json!({"id": "e1", "set": {"page_size": "50", "region": "eu"}});
        let (_, new) = make(&ws, "set_environment_variables", args);
        let values = new.values_in("e1");
        assert_eq!(values["page_size"], "50");
        assert_eq!(values["region"], "eu");
        assert_eq!(values["api_token"], SECRET);
        let here = Here::new(ws, History::default());
        assert!(
            plan(
                &here,
                "set_environment_variables",
                json!({"id": "e1", "set": {"api_token": "x"}})
            )
            .is_err()
        );
        let read = here.get("/api/environments/e1/variables").unwrap();
        assert!(!read.to_string().contains(SECRET));
        assert_eq!(
            futures::executor::block_on(here.secrets()).unwrap(),
            [SECRET]
        );
    }

    #[test]
    fn a_change_made_since_the_preview_is_not_written_over() {
        let ws = workspace("https://x.test");
        let here = Here::new(ws.clone(), History::default());
        let change = plan(&here, "delete_request", json!({"id": "r1"})).unwrap();
        let mut ws = ws;
        ws.rename_request("r1", "List all").unwrap();
        let mut here = Here::new(ws.clone(), History::default());
        assert_eq!(here.apply(&change), Err(NotDone::OutOfDate));
        assert_eq!(here.done().0, ws);
    }

    #[test]
    fn a_websocket_request_is_not_sent_and_a_run_leaves_it_out() {
        let server = TestServer::echo();
        let mut ws = workspace(&server.url);
        let live = RequestDoc::new_websocket();
        let (id, c) = (live.id.clone(), ws.collections[0].id.clone());
        let place = Place {
            collection: c.clone(),
            folder: None,
        };
        ws.add_request(&place, live).unwrap();
        let here = Here::new(ws, History::default());
        let refused = here.send(&id, "").err().unwrap();
        assert!(refused.message.contains("press Connect"));
        let ran = here.run(&c, &json!({})).ok().unwrap();
        assert_eq!(
            ran["summary"],
            "3 calls made, 0 failed or answered with an error."
        );
    }

    #[test]
    fn a_send_goes_out_filled_in_and_into_history_masked() {
        let server =
            TestServer::start(|s: &Seen| Reply::text(200, s.header("authorization").unwrap_or("")));
        let mut ws = workspace(&server.url);
        let mut doc = ws.request("r1").cloned().unwrap();
        doc.auth.kind = "bearer".into();
        doc.auth.token = "{{api_token}}".into();
        ws.put_request(doc);
        let mut here = Here::new(ws, History::default());
        let change = plan(&here, "send_request", json!({"id": "r1"})).unwrap();
        assert!(calls_out(&change));
        let applied = here.apply(&change).unwrap();
        let bearer = format!("Bearer {SECRET}");
        assert_eq!(server.seen().header("authorization"), Some(bearer.as_str()));
        assert!(
            applied.summary.starts_with("200 OK, "),
            "{}",
            applied.summary
        );
        let sent = here.done().1;
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].id, applied.history_id);
        assert_eq!(sent[0].env_name, "Production");
        assert!(!sent[0].body.contains(SECRET), "{}", sent[0].body);
    }

    #[test]
    fn a_run_says_how_many_calls_failed() {
        let server = TestServer::start(|_| Reply::text(500, "no"));
        let mut here = Here::new(workspace(&server.url), History::default());
        let args = json!({"id": "Users", "iterations": 2});
        let change = plan(&here, "run_collection", args).unwrap();
        let applied = here.apply(&change).unwrap();
        assert_eq!(
            applied.summary,
            "6 calls made, 6 failed or answered with an error."
        );
        assert_eq!(here.done().1.len(), 6);
    }

    /// The events of an answer, waited for off the runtime.
    fn events(mut rx: mpsc::UnboundedReceiver<Event>) -> Vec<Event> {
        let mut all = vec![];
        while let Some(e) = rx.blocking_recv() {
            all.push(e);
        }
        all
    }

    #[test]
    fn a_local_model_is_checked_and_answers_without_seeing_a_secret() {
        let server = TestServer::start(|s: &Seen| match s.target.as_str() {
            "/v1/models" => Reply::json(200, r#"{"data":[{"id":"qwen3:8b"}]}"#),
            _ => Reply {
                content_type: "text/event-stream",
                ..Reply::text(
                    200,
                    "data: {\"choices\":[{\"delta\":{\"content\":\"It lists users.\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                )
            },
        });
        let address = format!("{}/v1/", server.url);
        let found = spawn(check(Kind::Local, address, String::new(), None));
        let found = found.blocking_recv().unwrap().unwrap();
        assert_eq!(found.address, format!("{}/v1", server.url));
        assert!(!found.new_key && !found.has_key);
        assert_eq!(found.models[0].id, "qwen3:8b");
        server.drain();
        let mut ws = workspace("https://x.test");
        let mut doc = ws.request("r1").cloned().unwrap();
        doc.body = format!("token is {SECRET}");
        ws.put_request(doc);
        let rx = ask_here(
            Here::new(ws, History::default()),
            Asked {
                kind: Kind::Local,
                saved: Saved {
                    address: found.address,
                    ..Default::default()
                },
                model: "qwen3:8b".into(),
                effort: String::new(),
                messages: vec![Message {
                    role: "user".into(),
                    text: format!("What does it do with {SECRET}?"),
                    changes: vec![],
                }],
                context: Context {
                    request_id: "r1".into(),
                    ..Default::default()
                },
            },
        );
        let all = events(rx);
        assert!(
            all.contains(&Event::Text {
                text: "It lists users.".into()
            }),
            "{all:?}"
        );
        assert_eq!(all.last(), Some(&Event::Done { limit: false }));
        let body = server.seen().body;
        assert!(body.contains("token is"), "{body}");
        assert!(!body.contains(SECRET), "{body}");
    }

    #[test]
    fn a_key_only_goes_to_the_address_it_was_given_for() {
        let server = TestServer::start(|_| Reply::json(200, r#"{"data":[]}"#));
        save_key("other", "k-12345678").unwrap();
        let saved = |address: String| {
            Some(Saved {
                id: "other".into(),
                address,
                has_key: true,
                ..Default::default()
            })
        };
        let ask = |saved| {
            spawn(check(Kind::Other, server.url.clone(), String::new(), saved))
                .blocking_recv()
                .unwrap()
                .unwrap()
        };
        assert!(ask(saved(server.url.clone())).has_key);
        assert_eq!(
            server.seen().header("authorization"),
            Some("Bearer k-12345678")
        );
        assert!(!ask(saved("https://llm.example.com/v1".into())).has_key);
        assert_eq!(server.seen().header("authorization"), None);
        // The key of the other address is forgotten with it.
        assert_eq!(load_key("other"), None);
    }

    #[test]
    fn nothing_answering_names_the_address() {
        let r = spawn(check(
            Kind::Local,
            "http://127.0.0.1:9/v1".into(),
            String::new(),
            None,
        ));
        let f = r.blocking_recv().unwrap().unwrap_err();
        assert_eq!(f.message, "Nothing answered at 127.0.0.1:9");
        let r = spawn(check(Kind::Anthropic, String::new(), " ".into(), None));
        assert_eq!(
            r.blocking_recv().unwrap().unwrap_err().message,
            "Enter the key first"
        );
    }

    #[test]
    fn the_servers_answer_is_read_as_it_comes() {
        let server = TestServer::start(|s: &Seen| match s.json()["model"].as_str() {
            Some("off") => Reply::json(403, r#"{"error":"Ask Requara is off"}"#),
            Some("cut") => Reply {
                content_type: "text/event-stream",
                ..Reply::text(200, "data: {\"type\":\"text\",\"text\":\"Hel\"}\n\n")
            },
            _ => Reply {
                content_type: "text/event-stream",
                ..Reply::text(
                    200,
                    ": ping\n\ndata: {\"type\":\"read\",\"label\":\"List\",\"detail\":\"request\"}\n\ndata: {\"type\":\"later\"}\n\ndata: {\"type\":\"done\",\"limit\":true}\n\n",
                )
            },
        });
        let ask = |model: &str| {
            let c = crate::api::Client::new(&server.url, Some("t0ken".into())).unwrap();
            events(ask_server(c, json!({"model": model})))
        };
        let read = Event::Read {
            label: "List".into(),
            detail: "request".into(),
            method: String::new(),
        };
        assert_eq!(ask("m"), [read, Event::Done { limit: true }]);
        assert_eq!(server.seen().header("authorization"), Some("Bearer t0ken"));
        let code = |e: Vec<Event>| match e.last() {
            Some(Event::Error { code, .. }) => code.clone(),
            e => panic!("{e:?}"),
        };
        assert_eq!(code(ask("off")), "403");
        assert_eq!(code(ask("cut")), "cut_off");
    }

    #[test]
    fn another_address_drops_the_models_of_the_old_one() {
        let mut s = AskSettings::default();
        s.checked("other", "https://a.test/v1", true, true);
        s.checked("anthropic", "", true, true);
        assert_eq!(s.providers[0].id, "anthropic");
        assert!(!s.ready());
        s.providers[1].models = vec![Model {
            id: "m".into(),
            ..Default::default()
        }];
        assert!(s.ready() && !s.providers[1].key_added.is_empty());
        s.checked("other", "https://a.test/v1", false, true);
        assert!(s.ready());
        s.checked("other", "https://b.test/v1", false, false);
        assert!(!s.ready() && s.providers[1].key_added.is_empty());
    }
}
