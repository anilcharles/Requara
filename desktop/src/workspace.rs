//! The workspace kept on this computer, for use without signing in:
//! collections (with folders and requests), environments and their
//! variables, and the selected environment. Kept in `workspace-v1.json` in
//! the config folder, next to the older `requests-v2.json`.
//!
//! It answers with the same types the organization server does
//! ([`api::Collection`], [`api::Environments`], [`api::Variable`]), so the
//! screens show it the same way signed in or out.

use std::collections::HashMap;
use std::fs;
use std::io::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::api;
use crate::local::{LocalStore, RequestDoc};
use crate::varpatch::VariablesPatch;

pub const FILE: &str = "workspace-v1.json";
const OLD_FILE: &str = "requests-v2.json";
const OLD_BACKUP: &str = "requests-v2.json.bak";
/// The first file format (`LocalStore::load_legacy`).
const LEGACY_FILE: &str = "requests.json";
/// The collection old requests move into, and the one a fresh install has.
pub const MY_REQUESTS: &str = "My requests";
/// `kind` of a local collection, as [`api::Collection::kind`] has it.
pub const LOCAL_KIND: &str = "local";
const VERSION: u32 = 1;
/// The accent, the colour the web gives a new environment.
const ENV_COLOR: &str = "#3D8BFF";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub version: u32,
    #[serde(default)]
    pub collections: Vec<LocalCollection>,
    #[serde(default)]
    pub environments: Vec<LocalEnvironment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_environment: Option<String>,
    /// Saved responses of the requests above (the web My workspace's `examples` table).
    /// Files from before them have none and open unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<LocalExample>,
    /// Set when the old `requests-v2.json` couldn't be moved in: the path of
    /// that file, kept as it is. Each start tries the move again until it works.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migration_failed: Option<String>,
    /// The saved file couldn't be read or kept aside: nothing is saved.
    #[serde(skip)]
    pub read_only: bool,
    /// What the app should tell the user once it starts, if anything.
    #[serde(skip)]
    pub notice: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct LocalCollection {
    pub id: String,
    pub name: String,
    /// Requests at the top of the collection, outside any folder.
    #[serde(default)]
    pub requests: Vec<RequestDoc>,
    #[serde(default)]
    pub folders: Vec<LocalFolder>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct LocalFolder {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub requests: Vec<RequestDoc>,
}

/// A response saved as an example of a request on this computer: the web's `ExampleRow`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LocalExample {
    pub id: String,
    pub request_id: String,
    pub name: String,
    pub status: i64,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct LocalEnvironment {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub variables: Vec<LocalVariable>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct LocalVariable {
    pub key: String,
    #[serde(default)]
    pub value: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// default | secret | script, as on the server. Files from before it
    /// was kept load as "default".
    #[serde(default = "default_kind")]
    pub kind: String,
}

fn default_kind() -> String {
    "default".into()
}

fn yes() -> bool {
    true
}

pub(crate) fn new_id(prefix: &str) -> String {
    use rand::RngCore as _;
    let mut b = [0u8; 8];
    rand::rng().fill_bytes(&mut b);
    format!(
        "{prefix}-{}",
        b.iter().map(|x| format!("{x:02x}")).collect::<String>()
    )
}

/// Where a new request goes: a collection, and optionally one of its folders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub collection: String,
    pub folder: Option<String>,
}

impl Workspace {
    fn empty() -> Self {
        Workspace {
            version: VERSION,
            ..Default::default()
        }
    }

    /// A fresh install: "My requests" with the example request in it.
    pub fn fresh() -> Self {
        let mut ws = Self::empty();
        let id = ws.create_collection(MY_REQUESTS);
        if let Some(c) = ws.collection_mut(&id) {
            c.requests = LocalStore::example().requests;
        }
        ws
    }

    /// Loads `workspace-v1.json`. Without one, moves the requests of
    /// `requests-v2.json` (or the first file format) into "My requests" once.
    pub fn load() -> Self {
        let Some(dir) = crate::settings::config_dir() else {
            return Self::fresh();
        };
        Self::load_from(&dir)
    }

    pub fn load_from(dir: &Path) -> Self {
        match fs::read(dir.join(FILE)) {
            Ok(bytes) => match serde_json::from_slice::<Workspace>(&bytes) {
                Ok(ws) if ws.migration_failed.is_some() => Self::retry_migration(dir, ws),
                Ok(mut ws) => {
                    // Files saved before #1051 kept an import's examples on the request.
                    ws.take_doc_examples();
                    ws
                }
                Err(e) => {
                    eprintln!("requara: can't read {FILE}: {e}");
                    Self::keep_broken(dir)
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => match Self::migrate(dir) {
                Ok(ws) => ws,
                Err(e) => {
                    eprintln!("requara: couldn't move the saved requests into {FILE}: {e:#}");
                    Self::failed_migration(dir)
                }
            },
            Err(e) => {
                // Can't even read it: don't touch it, don't save over it.
                eprintln!("requara: can't read {FILE}: {e}");
                let mut ws = Self::fresh();
                ws.read_only = true;
                ws.notice = Some(format!(
                    "Couldn't read your saved workspace ({}). Changes won't be saved until the app restarts.",
                    dir.join(FILE).display()
                ));
                ws
            }
        }
    }

    /// `workspace-v1.json` doesn't parse: copy it to a new name that is never
    /// reused, then start empty. If the copy fails, start read-only so the
    /// broken file is never saved over.
    fn keep_broken(dir: &Path) -> Self {
        let mut ws = Self::fresh();
        match Self::copy_aside(dir) {
            Ok(kept) => {
                ws.notice = Some(format!(
                    "Your saved workspace couldn't be read. It was kept as {}; starting empty.",
                    kept.display()
                ));
            }
            Err(e) => {
                eprintln!("requara: couldn't keep a copy of {FILE}: {e:#}");
                ws.read_only = true;
                ws.notice = Some(format!(
                    "Your saved workspace ({}) couldn't be read or copied. Changes won't be saved, so it isn't overwritten.",
                    dir.join(FILE).display()
                ));
            }
        }
        ws
    }

    /// Copies the broken file to `workspace-v1.broken-<seconds>[-n].json`,
    /// creating the copy new so an existing one is never overwritten.
    fn copy_aside(dir: &Path) -> Result<std::path::PathBuf> {
        crate::writes::check()?;
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut src = fs::File::open(dir.join(FILE)).context("opening the broken file")?;
        for n in 0..1000 {
            let name = if n == 0 {
                format!("workspace-v1.broken-{secs}.json")
            } else {
                format!("workspace-v1.broken-{secs}-{n}.json")
            };
            let path = dir.join(name);
            let mut dst = match create_private(&path) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e).context("creating the copy"),
            };
            let copied = std::io::copy(&mut src, &mut dst).and_then(|_| dst.sync_all());
            if let Err(e) = copied {
                let _ = fs::remove_file(&path);
                return Err(e).context("writing the copy");
            }
            return Ok(path);
        }
        bail!("no free name for the copy")
    }

    /// The move from `requests-v2.json` failed: start with "My requests",
    /// marked so the next start tries again. The old file is left alone.
    fn failed_migration(dir: &Path) -> Self {
        let mut ws = Self::fresh();
        let old = dir.join(OLD_FILE);
        ws.migration_failed = Some(old.display().to_string());
        ws.notice = Some(Self::migration_notice(&old));
        ws
    }

    fn migration_notice(old: &Path) -> String {
        format!(
            "Your earlier requests couldn't be read. The file is kept at {}; the app tries again at each start.",
            old.display()
        )
    }

    /// A workspace saved after a failed move: try the move again, and on
    /// success add the old requests as "My requests" and clear the mark.
    fn retry_migration(dir: &Path, mut ws: Self) -> Self {
        match Self::read_old(dir) {
            Ok(requests) => {
                // Into the "My requests" the failed start made, or a new one.
                let id = match ws.collections.iter().find(|c| c.name == MY_REQUESTS) {
                    Some(c) => c.id.clone(),
                    None => ws.create_collection(MY_REQUESTS),
                };
                if let Some(c) = ws.collection_mut(&id) {
                    for r in requests {
                        if !c.requests.iter().any(|x| x.id == r.id) {
                            c.requests.push(r);
                        }
                    }
                }
                ws.migration_failed = None;
                let saved = crate::writes::check().and_then(|_| ws.save_to(dir));
                if let Err(e) = saved {
                    // Not saved: the mark stays on disk, so the next start
                    // tries again; this start shows the requests.
                    eprintln!("requara: couldn't save {FILE}: {e:#}");
                    ws.notice = Some(format!(
                        "Your earlier requests were read but couldn't be saved into {}: {e:#}",
                        dir.join(FILE).display()
                    ));
                }
                ws
            }
            Err(e) => {
                eprintln!("requara: still can't move the saved requests: {e:#}");
                ws.notice = Some(Self::migration_notice(&dir.join(OLD_FILE)));
                ws
            }
        }
    }

    /// The requests of `requests-v2.json`, after a `.bak` copy of it.
    fn read_old(dir: &Path) -> Result<Vec<RequestDoc>> {
        let old = dir.join(OLD_FILE);
        let bytes = fs::read(&old).context("reading requests-v2.json")?;
        let store: LocalStore =
            serde_json::from_slice(&bytes).context("requests-v2.json is not readable")?;
        crate::writes::check()?;
        fs::copy(&old, dir.join(OLD_BACKUP)).context("writing requests-v2.json.bak")?;
        Ok(store.requests)
    }

    /// The one-time move from `requests-v2.json`: a `.bak` copy first, then
    /// every request into "My requests" with the same id and contents. The
    /// old file is left as it is. Nothing is written on failure.
    fn migrate(dir: &Path) -> Result<Self> {
        let requests = if dir.join(OLD_FILE).exists() {
            Self::read_old(dir)?
        } else {
            // The first file format, or nothing at all.
            let store = LocalStore::load_legacy(dir);
            if store.requests.is_empty() {
                let ws = Self::fresh();
                // A fresh install: written now, so the file is there from the
                // start. Not when a first-format file is there but couldn't be
                // read: it is tried again on the next start.
                if !dir.join(LEGACY_FILE).exists()
                    && let Err(e) = crate::writes::check().and_then(|_| ws.save_to(dir))
                {
                    eprintln!("requara: couldn't write {FILE}: {e:#}");
                }
                return Ok(ws);
            }
            store.requests
        };
        let mut ws = Self::empty();
        let id = ws.create_collection(MY_REQUESTS);
        if let Some(c) = ws.collection_mut(&id) {
            c.requests = requests;
        }
        crate::writes::check()?;
        ws.save_to(dir)?;
        Ok(ws)
    }

    /// Writes nothing while the data folder is closed.
    pub fn save(&self) -> Result<()> {
        if self.read_only {
            bail!("the saved workspace couldn't be read, so it isn't saved over");
        }
        crate::writes::check()?;
        let dir = crate::settings::config_dir().context("no config directory on this system")?;
        self.save_to(&dir)
    }

    /// Atomic: a temporary file in the same folder, renamed over the real one.
    pub fn save_to(&self, dir: &Path) -> Result<()> {
        fs::create_dir_all(dir)?;
        let bytes = serde_json::to_vec_pretty(self)?;
        let tmp = dir.join(format!(".{FILE}.{}", new_id("tmp")));
        let written = (|| -> Result<()> {
            let mut f = create_private(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            fs::rename(&tmp, dir.join(FILE))?;
            Ok(())
        })();
        if written.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        written
    }

    fn saved(&self) -> Result<()> {
        if let Err(e) = self.save() {
            eprintln!("requara: couldn't save {FILE}: {e:#}");
            return Err(e);
        }
        Ok(())
    }

    // ----- collections and folders -----

    fn collection_mut(&mut self, id: &str) -> Option<&mut LocalCollection> {
        self.collections.iter_mut().find(|c| c.id == id)
    }

    pub fn create_collection(&mut self, name: &str) -> String {
        let id = new_id("lc");
        self.collections.push(LocalCollection {
            id: id.clone(),
            name: name.trim().to_string(),
            ..Default::default()
        });
        id
    }

    pub fn rename_collection(&mut self, id: &str, name: &str) -> Result<()> {
        let c = self.collection_mut(id).context("no such collection")?;
        c.name = name.trim().to_string();
        Ok(())
    }

    pub fn delete_collection(&mut self, id: &str) {
        self.collections.retain(|c| c.id != id);
        self.prune_examples();
    }

    pub fn create_folder(&mut self, collection: &str, name: &str) -> Result<String> {
        let c = self
            .collection_mut(collection)
            .context("no such collection")?;
        let id = new_id("lf");
        c.folders.push(LocalFolder {
            id: id.clone(),
            name: name.trim().to_string(),
            requests: vec![],
        });
        Ok(id)
    }

    fn folder_mut(&mut self, id: &str) -> Option<&mut LocalFolder> {
        self.collections
            .iter_mut()
            .flat_map(|c| c.folders.iter_mut())
            .find(|f| f.id == id)
    }

    pub fn rename_folder(&mut self, id: &str, name: &str) -> Result<()> {
        let f = self.folder_mut(id).context("no such folder")?;
        f.name = name.trim().to_string();
        Ok(())
    }

    pub fn delete_folder(&mut self, id: &str) {
        for c in &mut self.collections {
            c.folders.retain(|f| f.id != id);
        }
        self.prune_examples();
    }

    // ----- requests -----

    fn lists_mut(&mut self) -> impl Iterator<Item = &mut Vec<RequestDoc>> {
        self.collections.iter_mut().flat_map(|c| {
            std::iter::once(&mut c.requests).chain(c.folders.iter_mut().map(|f| &mut f.requests))
        })
    }

    pub fn requests(&self) -> impl Iterator<Item = &RequestDoc> {
        self.collections.iter().flat_map(|c| {
            c.requests
                .iter()
                .chain(c.folders.iter().flat_map(|f| f.requests.iter()))
        })
    }

    pub fn request(&self, id: &str) -> Option<&RequestDoc> {
        self.requests().find(|r| r.id == id)
    }

    /// The collection and folder names a request sits in, for the tab's path.
    pub fn path_of(&self, id: &str) -> (String, String) {
        for c in &self.collections {
            if c.requests.iter().any(|r| r.id == id) {
                return (c.name.clone(), String::new());
            }
            for f in &c.folders {
                if f.requests.iter().any(|r| r.id == id) {
                    return (c.name.clone(), f.name.clone());
                }
            }
        }
        (MY_REQUESTS.into(), String::new())
    }

    /// The first collection, made if there is none: where new requests go
    /// when no place is given.
    pub fn default_place(&mut self) -> Place {
        if self.collections.is_empty() {
            self.create_collection(MY_REQUESTS);
        }
        Place {
            collection: self.collections[0].id.clone(),
            folder: None,
        }
    }

    pub fn add_request(&mut self, place: &Place, doc: RequestDoc) -> Result<()> {
        let c = self
            .collection_mut(&place.collection)
            .context("no such collection")?;
        let list = match &place.folder {
            None => &mut c.requests,
            Some(f) => {
                &mut c
                    .folders
                    .iter_mut()
                    .find(|x| &x.id == f)
                    .context("no such folder")?
                    .requests
            }
        };
        list.push(doc);
        Ok(())
    }

    /// A new collection from an import, with a folder for each folder path
    /// ("A / B" stays one folder of that name). Returns its id.
    pub fn import(&mut self, c: crate::imports::Imported) -> Result<String> {
        let id = self.create_collection(&c.name);
        let mut folders: Vec<(String, String)> = vec![];
        for (path, doc) in c.requests {
            let folder = if path.is_empty() {
                None
            } else if let Some((_, f)) = folders.iter().find(|(p, _)| *p == path) {
                Some(f.clone())
            } else {
                let f = self.create_folder(&id, &path)?;
                folders.push((path, f.clone()));
                Some(f)
            };
            self.add_request(
                &Place {
                    collection: id.clone(),
                    folder,
                },
                doc,
            )?;
        }
        // The file's saved responses become this computer's examples, in the file's order (#1051).
        self.take_doc_examples();
        for env in c.environments {
            self.import_environment(env);
        }
        Ok(id)
    }

    /// An environment that came with a collection. A name already taken gets a number.
    fn import_environment(&mut self, env: requara_engine::core::import::Environment) {
        let base = match env.name.trim() {
            "" => "Environment",
            name => name,
        };
        let mut name = base.to_string();
        let mut n = 2;
        while self.environments.iter().any(|e| e.name == name) {
            name = format!("{base} ({n})");
            n += 1;
        }
        let id = self.create_environment(&name);
        let mut seen = std::collections::HashSet::new();
        let variables = env
            .variables
            .into_iter()
            .filter(|v| !v.key.trim().is_empty() && seen.insert(v.key.trim().to_string()))
            .map(|v| LocalVariable {
                key: v.key.trim().to_string(),
                value: v.value,
                enabled: v.enabled,
                kind: if v.secret { "secret" } else { "default" }.into(),
            })
            .collect();
        if let Some(e) = self.environments.iter_mut().find(|e| e.id == id) {
            e.variables = variables;
        }
    }

    /// Moves examples kept on a request (an import's `examples`, from the Postman items'
    /// `response`) into the examples list, so they are listed, opened and exported as the
    /// ones saved here.
    fn take_doc_examples(&mut self) {
        let mut found = vec![];
        for list in self.lists_mut() {
            for r in list.iter_mut() {
                if let Some(serde_json::Value::Array(exs)) = r.extra.remove("examples") {
                    found.extend(exs.into_iter().map(|ex| (r.id.clone(), ex)));
                }
            }
        }
        for (request_id, ex) in found {
            let text = |v: &serde_json::Value, k: &str| {
                v.get(k)
                    .and_then(|x| x.as_str())
                    .unwrap_or_default()
                    .to_string()
            };
            let headers = ex
                .get("headers")
                .and_then(|h| h.as_array())
                .map(|hs| {
                    hs.iter()
                        .map(|h| (text(h, "key"), text(h, "value")))
                        .collect()
                })
                .unwrap_or_default();
            let name = text(&ex, "name");
            self.examples.push(LocalExample {
                id: new_id("lx"),
                request_id,
                name: if name.trim().is_empty() {
                    "Example".into()
                } else {
                    name
                },
                status: ex.get("status").and_then(|x| x.as_i64()).unwrap_or(0),
                headers,
                body: text(&ex, "body"),
            });
        }
    }

    /// A local collection as Postman v2.1 JSON; `None` when there is no such collection.
    pub fn export_postman(&self, id: &str) -> Option<Result<String>> {
        let c = self.collections.iter().find(|c| c.id == id)?;
        let folders: Vec<(String, Vec<RequestDoc>)> = c
            .folders
            .iter()
            .map(|f| (f.name.clone(), f.requests.clone()))
            .collect();
        Some(crate::imports::export_postman(
            &c.name,
            &c.requests,
            &folders,
            &self.postman_examples(),
        ))
    }

    /// A local collection as a .zip of YAML files; `None` when there is no such collection.
    pub fn export_files(&self, id: &str) -> Option<Result<Vec<u8>>> {
        let zip = |c| requara_engine::core::files::export_files(&c).map_err(|e| anyhow!(e));
        Some(self.engine_collection(id, None)?.and_then(zip))
    }

    /// What an export of a local collection can't hold, as a sentence; empty when nothing is
    /// left out.
    pub fn left_out(&self, id: &str, files: bool) -> String {
        use requara_engine::core::left_out::{Format, left_out};
        let format = if files {
            Format::Files
        } else {
            Format::Postman
        };
        match self.engine_collection(id, None) {
            Some(Ok(c)) => left_out(&c, format),
            _ => String::new(),
        }
    }

    /// A local collection as the engine has it, or only its `part`: the top-level requests and
    /// the folders with these ids. `None` when there is no such collection.
    fn engine_collection(
        &self,
        id: &str,
        part: Option<(&[String], &[String])>,
    ) -> Option<Result<requara_engine::core::model::Collection>> {
        use requara_engine::core::model::{Example, Kv};
        let c = self.collections.iter().find(|c| c.id == id)?;
        let top: Vec<RequestDoc> = c
            .requests
            .iter()
            .filter(|r| part.is_none_or(|(requests, _)| requests.contains(&r.id)))
            .cloned()
            .collect();
        let folders: Vec<(String, Vec<RequestDoc>)> = c
            .folders
            .iter()
            .filter(|f| part.is_none_or(|(_, folders)| folders.contains(&f.id)))
            .map(|f| (f.name.clone(), f.requests.clone()))
            .collect();
        let mut examples: HashMap<String, Vec<Example>> = HashMap::new();
        for e in &self.examples {
            let headers = e.headers.iter().map(|(k, v)| Kv {
                key: k.clone(),
                value: v.clone(),
                enabled: true,
                ..Default::default()
            });
            examples
                .entry(e.request_id.clone())
                .or_default()
                .push(Example {
                    name: e.name.clone(),
                    status: e.status,
                    headers: headers.collect(),
                    body: e.body.clone(),
                });
        }
        Some(crate::imports::collection(
            &c.name, &top, &folders, &examples,
        ))
    }

    /// The chosen parts of a local collection as a move to an organization sends them (#541,
    /// #1102): whole, and as a Postman file for a server that is too old for that. `None` when
    /// there is no such collection.
    pub fn move_part(
        &self,
        id: &str,
        requests: &[String],
        folders: &[String],
    ) -> Option<Result<crate::move_org::Parcel>> {
        let whole = self.engine_collection(id, Some((requests, folders)))?;
        let postman = self.export_postman_part(id, requests, folders)?;
        Some(whole.and_then(|c| {
            Ok(crate::move_org::Parcel {
                whole: serde_json::to_string(&c)?,
                postman: postman?,
                cut: c
                    .requests
                    .iter()
                    .filter(|r| requara_engine::core::left_out::postman_cuts(r))
                    .map(|r| r.name.clone())
                    .collect(),
            })
        }))
    }

    /// The chosen parts of a local collection as Postman v2.1 JSON, for a
    /// partial move (#541): the top-level requests and the folders (with their
    /// requests) whose ids are listed. `None` when there is no such collection.
    pub fn export_postman_part(
        &self,
        id: &str,
        requests: &[String],
        folders: &[String],
    ) -> Option<Result<String>> {
        let c = self.collections.iter().find(|c| c.id == id)?;
        let top: Vec<RequestDoc> = c
            .requests
            .iter()
            .filter(|r| requests.contains(&r.id))
            .cloned()
            .collect();
        let parts: Vec<(String, Vec<RequestDoc>)> = c
            .folders
            .iter()
            .filter(|f| folders.contains(&f.id))
            .map(|f| (f.name.clone(), f.requests.clone()))
            .collect();
        Some(crate::imports::export_postman(
            &c.name,
            &top,
            &parts,
            &self.postman_examples(),
        ))
    }

    /// The saved examples as Postman `response` entries, by request id, so a moved or
    /// exported collection takes them along (the server's import keeps them as examples).
    fn postman_examples(&self) -> HashMap<String, Vec<serde_json::Value>> {
        let mut out: HashMap<String, Vec<serde_json::Value>> = HashMap::new();
        for e in &self.examples {
            let header: Vec<serde_json::Value> = e
                .headers
                .iter()
                .map(|(k, v)| serde_json::json!({"key": k, "value": v}))
                .collect();
            out.entry(e.request_id.clone())
                .or_default()
                .push(serde_json::json!({
                    "name": e.name,
                    "code": e.status,
                    "header": header,
                    "body": e.body,
                }));
        }
        out
    }

    /// Removes the chosen parts (see [`export_postman_part`]) from a local
    /// collection, and the collection too once nothing is left in it.
    pub fn remove_part(&mut self, id: &str, requests: &[String], folders: &[String]) {
        if let Some(c) = self.collections.iter_mut().find(|c| c.id == id) {
            c.requests.retain(|r| !requests.contains(&r.id));
            c.folders.retain(|f| !folders.contains(&f.id));
        }
        self.prune_examples();
        if self
            .collections
            .iter()
            .any(|c| c.id == id && c.requests.is_empty() && c.folders.is_empty())
        {
            self.delete_collection(id);
        }
    }

    /// Replaces the request with the same id where it is, or adds it to the
    /// first collection.
    pub fn put_request(&mut self, doc: RequestDoc) {
        for list in self.lists_mut() {
            if let Some(r) = list.iter_mut().find(|r| r.id == doc.id) {
                *r = doc;
                return;
            }
        }
        let place = self.default_place();
        let _ = self.add_request(&place, doc);
    }

    /// A copy named "<name> copy" right after the request, in the same
    /// folder. `shown` is what its open tab shows, unsaved edits included
    /// (#583): the copy takes that, and the saved request stays as it is.
    /// Returns the copy's id.
    pub fn duplicate_request(&mut self, id: &str, shown: Option<RequestDoc>) -> Result<String> {
        for list in self.lists_mut() {
            if let Some(i) = list.iter().position(|r| r.id == id) {
                let mut copy = shown.unwrap_or_else(|| list[i].clone());
                copy.id = new_id("local");
                copy.name = format!("{} copy", copy.name);
                let new = copy.id.clone();
                list.insert(i + 1, copy);
                return Ok(new);
            }
        }
        bail!("no such request")
    }

    /// The collection a request is in, and its folder (`None` at the top).
    pub fn place_of(&self, id: &str) -> Option<Place> {
        self.collections.iter().find_map(|c| {
            if c.requests.iter().any(|r| r.id == id) {
                return Some(Place {
                    collection: c.id.clone(),
                    folder: None,
                });
            }
            c.folders
                .iter()
                .find(|f| f.requests.iter().any(|r| r.id == id))
                .map(|f| Place {
                    collection: c.id.clone(),
                    folder: Some(f.id.clone()),
                })
        })
    }

    /// Moves a request to the top of its collection (`None`) or into one of
    /// that collection's folders, at the end.
    pub fn move_request(&mut self, id: &str, folder: Option<&str>) -> Result<()> {
        let from = self.place_of(id).context("no such request")?;
        if from.folder.as_deref() == folder {
            return Ok(());
        }
        let c = self
            .collection_mut(&from.collection)
            .context("no such collection")?;
        if let Some(f) = folder
            && !c.folders.iter().any(|x| x.id == f)
        {
            bail!("no such folder");
        }
        let source = match &from.folder {
            None => &mut c.requests,
            Some(f) => {
                &mut c
                    .folders
                    .iter_mut()
                    .find(|x| &x.id == f)
                    .context("no such folder")?
                    .requests
            }
        };
        let i = source
            .iter()
            .position(|r| r.id == id)
            .context("no such request")?;
        let doc = source.remove(i);
        let target = match folder {
            None => &mut c.requests,
            Some(f) => {
                &mut c
                    .folders
                    .iter_mut()
                    .find(|x| x.id == f)
                    .context("no such folder")?
                    .requests
            }
        };
        target.push(doc);
        Ok(())
    }

    pub fn rename_request(&mut self, id: &str, name: &str) -> Result<()> {
        for list in self.lists_mut() {
            if let Some(r) = list.iter_mut().find(|r| r.id == id) {
                r.name = name.trim().to_string();
                return Ok(());
            }
        }
        bail!("no such request")
    }

    pub fn delete_request(&mut self, id: &str) {
        for list in self.lists_mut() {
            list.retain(|r| r.id != id);
        }
        self.prune_examples();
    }

    // ----- examples -----

    /// A request's examples, oldest first, as the server lists them.
    pub fn examples(&self, request_id: &str) -> Vec<api::Example> {
        self.examples
            .iter()
            .filter(|e| e.request_id == request_id)
            .map(|e| api::Example {
                id: e.id.clone(),
                name: e.name.clone(),
                status: e.status,
                headers: e
                    .headers
                    .iter()
                    .map(|(key, value)| api::KV {
                        key: key.clone(),
                        value: value.clone(),
                    })
                    .collect(),
                body: e.body.clone(),
            })
            .collect()
    }

    /// Whether an example is kept here (and not on a server).
    pub fn has_example(&self, id: &str) -> bool {
        self.examples.iter().any(|e| e.id == id)
    }

    /// Saves a response as an example of a request on this computer; returns its id.
    pub fn add_example(
        &mut self,
        request_id: &str,
        name: &str,
        status: i64,
        headers: &[(String, String)],
        body: &str,
    ) -> Result<String> {
        if self.request(request_id).is_none() {
            bail!("no such request");
        }
        let name = name.trim();
        let id = new_id("lx");
        self.examples.push(LocalExample {
            id: id.clone(),
            request_id: request_id.to_string(),
            name: if name.is_empty() { "Example" } else { name }.to_string(),
            status,
            headers: headers.to_vec(),
            body: body.to_string(),
        });
        Ok(id)
    }

    pub fn delete_example(&mut self, id: &str) {
        self.examples.retain(|e| e.id != id);
    }

    /// Drops the examples whose request is gone: a request goes with its examples, as on the web.
    fn prune_examples(&mut self) {
        if self.examples.is_empty() {
            return;
        }
        let ids: std::collections::HashSet<String> =
            self.requests().map(|r| r.id.clone()).collect();
        self.examples.retain(|e| ids.contains(&e.request_id));
    }

    /// The collections as the organization server lists them; the requests
    /// at the top of a collection are its unnamed folder.
    pub fn api_collections(&self) -> Vec<api::Collection> {
        let saved = |rs: &[RequestDoc]| {
            rs.iter()
                .map(|r| api::SavedRequest {
                    id: r.id.clone(),
                    name: r.name.clone(),
                    method: r.shown_method().to_string(),
                    operation_key: String::new(),
                })
                .collect()
        };
        self.collections
            .iter()
            .map(|c| {
                let mut folders = vec![];
                if !c.requests.is_empty() || c.folders.is_empty() {
                    folders.push(api::Folder {
                        id: String::new(),
                        name: String::new(),
                        requests: saved(&c.requests),
                    });
                }
                folders.extend(c.folders.iter().map(|f| api::Folder {
                    id: f.id.clone(),
                    name: f.name.clone(),
                    requests: saved(&f.requests),
                }));
                api::Collection {
                    id: c.id.clone(),
                    name: c.name.clone(),
                    kind: LOCAL_KIND.into(),
                    version: String::new(),
                    folders,
                }
            })
            .collect()
    }

    // ----- environments -----

    fn env_mut(&mut self, id: &str) -> Option<&mut LocalEnvironment> {
        self.environments.iter_mut().find(|e| e.id == id)
    }

    pub fn api_environments(&self) -> api::Environments {
        api::Environments {
            items: self
                .environments
                .iter()
                .map(|e| api::Environment {
                    id: e.id.clone(),
                    name: e.name.clone(),
                    count: e.variables.len() as i64,
                    color: ENV_COLOR.into(),
                    is_global: false,
                })
                .collect(),
            active_id: self.selected_environment.clone().unwrap_or_default(),
        }
    }

    pub fn create_environment(&mut self, name: &str) -> String {
        let id = new_id("le");
        self.environments.push(LocalEnvironment {
            id: id.clone(),
            name: name.trim().to_string(),
            variables: vec![],
        });
        id
    }

    pub fn rename_environment(&mut self, id: &str, name: &str) -> Result<()> {
        let e = self.env_mut(id).context("no such environment")?;
        e.name = name.trim().to_string();
        Ok(())
    }

    pub fn delete_environment(&mut self, id: &str) {
        self.environments.retain(|e| e.id != id);
        if self.selected_environment.as_deref() == Some(id) {
            self.selected_environment = None;
        }
    }

    pub fn select_environment(&mut self, id: Option<String>) {
        self.selected_environment = id.filter(|id| self.environments.iter().any(|e| &e.id == id));
    }

    /// The variables as the server lists them; a variable's id is its key.
    pub fn variables(&self, env: &str) -> Result<Vec<api::Variable>> {
        let e = self
            .environments
            .iter()
            .find(|e| e.id == env)
            .context("no such environment")?;
        Ok(e.variables
            .iter()
            // As the server lists them: a secret's value isn't shown, only
            // that it has one. Local sends still use the stored value.
            .map(|v| {
                let secret = v.kind == "secret";
                api::Variable {
                    id: Some(v.key.clone()),
                    key: v.key.clone(),
                    value: if secret {
                        String::new()
                    } else {
                        v.value.clone()
                    },
                    kind: v.kind.clone(),
                    enabled: v.enabled,
                    has_value: secret && !v.value.is_empty(),
                }
            })
            .collect())
    }

    /// Applies an edit of the Environments table, as the server's PATCH does.
    pub fn patch_variables(&mut self, env: &str, p: &VariablesPatch) -> Result<Vec<api::Variable>> {
        let e = self.env_mut(env).context("no such environment")?;
        // On a copy: a refused patch changes nothing, as on the server.
        let mut copy = e.variables.clone();
        let vars = &mut copy;
        vars.retain(|v| !p.remove.contains(&v.key));
        for (from, to) in &p.rename {
            if from != to && vars.iter().any(|v| &v.key == to) {
                bail!("a variable called {to} already exists");
            }
        }
        for (from, to) in &p.rename {
            if let Some(v) = vars.iter_mut().find(|v| &v.key == from) {
                v.key = to.clone();
            }
        }
        // Each value keeps the kind of the map it came in (secret values are
        // stored on this computer, and listed without their value).
        let values = (p.set.iter().map(|(k, v)| (k, (v, "default"))))
            .chain(p.secrets.iter().map(|(k, v)| (k, (v, "secret"))))
            .chain(p.script.iter().map(|(k, v)| (k, (v, "script"))));
        let values: HashMap<&String, (&String, &str)> = values.collect();
        // An empty secret keeps a stored secret's value; anything else (a new
        // key, or a variable that wasn't a secret) is refused, as the server
        // answers 400 with this message (#581).
        let mut empty: Vec<&String> = p
            .secrets
            .iter()
            .filter(|(_, v)| v.is_empty())
            .map(|(k, _)| k)
            .collect();
        empty.sort();
        for k in empty {
            if !vars.iter().any(|v| &v.key == k && v.kind == "secret") {
                bail!("Give the secret {k} a value");
            }
        }
        let mut keys: Vec<&String> = p.order.iter().collect();
        keys.extend(values.keys().filter(|k| !p.order.contains(k)));
        for k in keys {
            let Some((value, kind)) = values.get(k) else {
                continue;
            };
            match vars.iter_mut().find(|v| &v.key == k) {
                Some(v) => {
                    // A secret sent empty keeps the value it has.
                    if !(*kind == "secret" && value.is_empty()) {
                        v.value = (*value).clone();
                    }
                    v.kind = (*kind).to_string();
                }
                None => vars.push(LocalVariable {
                    key: k.clone(),
                    value: (*value).clone(),
                    enabled: true,
                    kind: (*kind).to_string(),
                }),
            }
        }
        for (k, on) in &p.enabled {
            if let Some(v) = vars.iter_mut().find(|v| &v.key == k) {
                v.enabled = *on;
            }
        }
        e.variables = copy;
        self.variables(env)
    }

    /// The name of the selected environment, if one is selected.
    pub fn active_name(&self) -> Option<String> {
        let id = self.selected_environment.as_deref()?;
        self.environments
            .iter()
            .find(|e| e.id == id)
            .map(|e| e.name.clone())
    }

    /// The selected environment's enabled secret values: what History masks.
    pub fn active_secrets(&self) -> Vec<String> {
        self.secrets_in(self.selected_environment.as_deref().unwrap_or_default())
    }

    /// The enabled secret values of one environment.
    pub fn secrets_in(&self, env: &str) -> Vec<String> {
        self.environments
            .iter()
            .filter(|e| e.id == env)
            .flat_map(|e| &e.variables)
            .filter(|v| v.enabled && v.kind == "secret" && !v.value.is_empty())
            .map(|v| v.value.clone())
            .collect()
    }

    /// The selected environment's enabled variables, for a local send.
    pub fn active_values(&self) -> HashMap<String, String> {
        self.values_in(self.selected_environment.as_deref().unwrap_or_default())
    }

    /// The selected environment's enabled variables without the secret ones: what a
    /// WebSocket request fills in, as on the web.
    pub fn active_plain_values(&self) -> HashMap<String, String> {
        let id = self.selected_environment.as_deref().unwrap_or_default();
        plain_values(&self.variables(id).unwrap_or_default())
    }

    /// The enabled variables of one environment.
    pub fn values_in(&self, env: &str) -> HashMap<String, String> {
        self.environments
            .iter()
            .filter(|e| e.id == env)
            .flat_map(|e| &e.variables)
            .filter(|v| v.enabled && !v.key.is_empty())
            .map(|v| (v.key.clone(), v.value.clone()))
            .collect()
    }

    /// Runs `change`, then saves. The caller shows the error, if any.
    pub fn change<T>(&mut self, change: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let v = change(self)?;
        self.saved()?;
        Ok(v)
    }

    /// Like [`change`], but all or nothing: when the save fails, the workspace
    /// is put back as it was, so what is on screen matches what is on disk
    /// (#541: a move must not remove local items the disk still has).
    pub fn change_or_undo<T>(&mut self, change: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let before = self.clone();
        let v = match change(self) {
            Ok(v) => v,
            Err(e) => {
                *self = before;
                return Err(e);
            }
        };
        if let Err(e) = self.saved() {
            *self = before;
            return Err(e);
        }
        Ok(v)
    }
}

/// The enabled variables that aren't secret, by name.
pub fn plain_values(vars: &[api::Variable]) -> HashMap<String, String> {
    vars.iter()
        .filter(|v| v.enabled && v.kind != "secret" && !v.key.is_empty())
        .map(|v| (v.key.clone(), v.value.clone()))
        .collect()
}

/// `{{name}}` replaced by its value; names not in `vars` stay as written.
pub fn fill(text: &str, vars: &HashMap<String, String>) -> String {
    if vars.is_empty() || !text.contains("{{") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let name = after[..end].trim();
                match vars.get(name) {
                    Some(v) => out.push_str(v),
                    None => out.push_str(&rest[start..start + 2 + end + 2]),
                }
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// The request with `{{variables}}` filled in the URL, params, headers,
/// auth, body and the Network settings. Nothing changes without variables.
pub fn fill_request(doc: &RequestDoc, vars: &HashMap<String, String>) -> RequestDoc {
    let mut d = doc.clone();
    if vars.is_empty() {
        return d;
    }
    let f = |s: &str| fill(s, vars);
    d.url = f(&d.url);
    d.body = f(&d.body);
    for kv in d.params.iter_mut().chain(d.headers.iter_mut()) {
        kv.key = f(&kv.key);
        kv.value = f(&kv.value);
    }
    // Every text field of the auth, whatever its type.
    if let Ok(mut v) = serde_json::to_value(&d.auth) {
        fill_json(&mut v, vars);
        if let Ok(a) = serde_json::from_value(v) {
            d.auth = a;
        }
    }
    if let Some(serde_json::Value::Object(settings)) = d.extra.get_mut("settings") {
        for key in crate::transport::FIELDS {
            if let Some(v) = settings.get_mut(key) {
                fill_json(v, vars);
            }
        }
    }
    d
}

/// Creates a new file only its owner can read or write: the workspace holds secret
/// values and keys as plain text. On Windows the user's profile folder does that.
fn create_private(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

fn fill_json(v: &mut serde_json::Value, vars: &HashMap<String, String>) {
    match v {
        serde_json::Value::String(s) => *s = fill(s, vars),
        serde_json::Value::Array(a) => a.iter_mut().for_each(|x| fill_json(x, vars)),
        serde_json::Value::Object(o) => o.values_mut().for_each(|x| fill_json(x, vars)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::{Auth, Kv};

    fn dir() -> std::path::PathBuf {
        crate::settings::config_dir().unwrap()
    }

    fn doc(id: &str, name: &str) -> RequestDoc {
        RequestDoc {
            id: id.into(),
            name: name.into(),
            method: "GET".into(),
            url: format!("https://x.test/{id}"),
            ..Default::default()
        }
    }

    fn vars(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    // ----- store -----

    #[cfg(unix)]
    #[test]
    fn the_saved_file_is_the_owners_alone_also_when_it_wasnt() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let mode = || fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let ws = Workspace::empty();
        ws.save_to(dir.path()).unwrap();
        assert_eq!(mode(), 0o600);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        ws.save_to(dir.path()).unwrap();
        assert_eq!(mode(), 0o600);
        // The copy of a file that couldn't be read.
        fs::write(&path, "{broken").unwrap();
        let copy = Workspace::copy_aside(dir.path()).unwrap();
        let mode = fs::metadata(copy).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn a_failed_save_puts_the_local_collection_back() {
        let mut ws = Workspace::empty();
        let c = ws.create_collection("Users");
        ws.add_request(
            &Place {
                collection: c.clone(),
                folder: None,
            },
            doc("r1", "List"),
        )
        .unwrap();
        // A read-only workspace refuses to save, so the save fails after the change.
        ws.read_only = true;
        let r = ws.change_or_undo(|w| {
            w.remove_part(&c, &["r1".to_string()], &[]);
            Ok(())
        });
        assert!(r.is_err(), "the save was refused");
        assert_eq!(
            ws.collections[0].requests.len(),
            1,
            "the local item is still there"
        );
    }

    #[test]
    fn a_partial_move_takes_only_the_ticked_parts_and_the_empty_collection_goes() {
        let mut ws = Workspace::empty();
        let c = ws.create_collection("Users");
        let f = ws.create_folder(&c, "Admin").unwrap();
        ws.add_request(
            &Place {
                collection: c.clone(),
                folder: None,
            },
            doc("r1", "List"),
        )
        .unwrap();
        ws.add_request(
            &Place {
                collection: c.clone(),
                folder: Some(f.clone()),
            },
            doc("r2", "Ban"),
        )
        .unwrap();
        // The export has only the ticked top-level request.
        let part = ws
            .export_postman_part(&c, &["r1".to_string()], &[])
            .unwrap()
            .unwrap();
        assert!(part.contains("List") && !part.contains("Ban"));
        // Removing only it leaves the folder, and the collection stays.
        ws.remove_part(&c, &["r1".to_string()], &[]);
        assert!(ws.collections[0].requests.is_empty());
        assert_eq!(ws.collections[0].folders.len(), 1);
        // Moving the folder (with its request) leaves nothing, so the collection goes.
        ws.remove_part(&c, &[], std::slice::from_ref(&f));
        assert!(ws.collections.is_empty(), "an empty collection is removed");
    }

    #[test]
    fn create_rename_and_delete_each_kind() {
        let mut ws = Workspace::empty();
        let c = ws.create_collection(" Users ");
        let f = ws.create_folder(&c, "Admin").unwrap();
        ws.add_request(
            &Place {
                collection: c.clone(),
                folder: None,
            },
            doc("r1", "List"),
        )
        .unwrap();
        ws.add_request(
            &Place {
                collection: c.clone(),
                folder: Some(f.clone()),
            },
            doc("r2", "Ban"),
        )
        .unwrap();
        let e = ws.create_environment("Staging");
        assert_eq!(ws.collections[0].name, "Users");
        assert_eq!(ws.path_of("r2"), ("Users".into(), "Admin".into()));

        ws.rename_collection(&c, "People").unwrap();
        ws.rename_folder(&f, "Admins").unwrap();
        ws.rename_request("r2", "Block").unwrap();
        ws.rename_environment(&e, "Prod").unwrap();
        assert_eq!(ws.collections[0].name, "People");
        assert_eq!(ws.collections[0].folders[0].name, "Admins");
        assert_eq!(ws.request("r2").unwrap().name, "Block");
        assert_eq!(ws.environments[0].name, "Prod");
        assert!(ws.rename_folder("nope", "x").is_err());

        ws.delete_request("r1");
        assert!(ws.request("r1").is_none());
        ws.delete_folder(&f);
        assert!(ws.request("r2").is_none());
        ws.select_environment(Some(e.clone()));
        ws.delete_environment(&e);
        assert!(ws.environments.is_empty() && ws.selected_environment.is_none());
        ws.delete_collection(&c);
        assert!(ws.collections.is_empty());
    }

    #[test]
    fn examples_are_kept_listed_and_go_with_their_request_folder_or_collection() {
        let mut ws = Workspace::empty();
        let c = ws.create_collection("Users");
        let f = ws.create_folder(&c, "Admin").unwrap();
        let top = Place {
            collection: c.clone(),
            folder: None,
        };
        let inner = Place {
            collection: c.clone(),
            folder: Some(f.clone()),
        };
        ws.add_request(&top, doc("r1", "List")).unwrap();
        ws.add_request(&top, doc("r2", "Get")).unwrap();
        ws.add_request(&inner, doc("r3", "Admin list")).unwrap();
        let headers = vec![("content-type".to_string(), "application/json".to_string())];
        let a = ws
            .add_example("r1", " 200 OK ", 200, &headers, "{}")
            .unwrap();
        let b = ws.add_example("r1", "", 404, &[], "").unwrap();
        ws.add_example("r2", "Two", 201, &[], "").unwrap();
        ws.add_example("r3", "Three", 200, &[], "").unwrap();
        assert!(ws.add_example("nope", "x", 200, &[], "").is_err());

        // Oldest first, named as typed (trimmed), "Example" when left empty.
        let list = ws.examples("r1");
        assert_eq!(list.len(), 2);
        assert_eq!(
            (list[0].id.as_str(), list[0].name.as_str()),
            (a.as_str(), "200 OK")
        );
        assert_eq!(list[0].headers[0].key, "content-type");
        assert_eq!(list[1].name, "Example");
        assert!(ws.has_example(&b));

        ws.delete_example(&b);
        assert_eq!(ws.examples("r1").len(), 1);
        ws.delete_request("r1");
        assert!(ws.examples("r1").is_empty() && !ws.has_example(&a));
        ws.delete_folder(&f);
        assert!(ws.examples("r3").is_empty());
        assert_eq!(ws.examples("r2").len(), 1);
        ws.delete_collection(&c);
        assert!(ws.examples.is_empty());
    }

    /// A move to the organization (and a file export) takes the examples along as Postman
    /// `response` entries, so removing the moved part loses nothing (review of #1041).
    #[test]
    fn exports_carry_the_examples_as_postman_responses() {
        let mut ws = Workspace::empty();
        let c = ws.create_collection("Users");
        let top = Place {
            collection: c.clone(),
            folder: None,
        };
        ws.add_request(&top, doc("r1", "List")).unwrap();
        ws.add_request(&top, doc("r2", "Get")).unwrap();
        let headers = vec![("content-type".to_string(), "application/json".to_string())];
        ws.add_example("r1", "Two users", 200, &headers, "[1,2]")
            .unwrap();
        let part = ws
            .export_postman_part(&c, &["r1".to_string()], &[])
            .unwrap()
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&part).unwrap();
        let resp = &v["item"][0]["response"][0];
        assert_eq!(resp["name"], "Two users");
        assert_eq!(resp["code"], 200);
        assert_eq!(resp["header"][0]["key"], "content-type");
        assert_eq!(resp["body"], "[1,2]");
        let whole: serde_json::Value =
            serde_json::from_str(&ws.export_postman(&c).unwrap().unwrap()).unwrap();
        assert!(
            whole["item"][1].get("response").is_none(),
            "none without examples"
        );
    }

    /// #789: signed out, a collection goes to YAML files and comes back the same.
    #[test]
    fn a_files_export_comes_back_the_same() {
        let mut ws = Workspace::empty();
        let c = ws.create_collection("Users API");
        let f = ws.create_folder(&c, "Admin").unwrap();
        let place = |folder| Place {
            collection: c.clone(),
            folder,
        };
        let sent: RequestDoc = serde_json::from_value(serde_json::json!({
            "id": "r1", "name": "Create", "method": "POST", "url": "{{base}}/users",
            "params": [{"key": "dry", "value": "1", "enabled": false}],
            "headers": [{"key": "X-Trace", "value": "yes", "description": "for support", "enabled": true}],
            "bodyMode": "form-data", "body": "",
            "formData": [{"key": "name", "value": "Ada", "type": "text", "enabled": true}],
            "auth": {"type": "basic", "username": "ana", "password": "{{pw}}"},
            "preScript": "pm.variables.set('a', 1)", "postScript": "pm.test('ok', () => {})",
            "settings": {"timeoutMs": 500, "verifySSL": false, "proxy": "http://proxy.test:3128",
                "clientCert": "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n"},
        }))
        .unwrap();
        ws.add_request(&place(None), sent.clone()).unwrap();
        ws.add_request(&place(Some(f)), doc("r2", "List")).unwrap();
        let headers = vec![("content-type".to_string(), "application/json".to_string())];
        ws.add_example("r1", "Made", 201, &headers, "{}").unwrap();

        let zip = ws.export_files(&c).unwrap().unwrap();
        let read = crate::imports::parse_files(&zip).unwrap();
        assert!(!read.left_out);
        let mut other = Workspace::empty();
        let id = other.import(read).unwrap();
        let back = other.collections.iter().find(|x| x.id == id).unwrap();
        assert_eq!(back.name, "Users API");
        let got = &back.requests[0];
        let same = RequestDoc {
            id: got.id.clone(),
            ..sent
        };
        assert_eq!(*got, same);
        assert_ne!(got.id, "r1");
        assert_eq!(back.folders[0].name, "Admin");
        assert_eq!(back.folders[0].requests[0].name, "List");
        let ex = other.examples(&got.id);
        assert_eq!(
            (ex.len(), ex[0].name.as_str(), ex[0].status),
            (1, "Made", 201)
        );
        assert_eq!(ex[0].headers[0].key, "content-type");
        assert!(ws.export_files("nope").is_none());
    }

    /// #1127: a WebSocket request, with its saved messages, goes through a save, a files export
    /// with its import, and a move, and the lists show it as WS.
    #[test]
    fn a_websocket_request_keeps_its_messages_wherever_it_goes() {
        let mut ws = Workspace::empty();
        let c = ws.create_collection("Chat");
        let mut sent = RequestDoc::new_websocket();
        sent.url = "wss://{{host}}/live".into();
        sent.headers = vec![Kv {
            key: "Sec-WebSocket-Protocol".into(),
            value: "graphql-ws, v1.chat".into(),
            enabled: true,
            ..Default::default()
        }];
        let messages = serde_json::json!([
            {"id": "m1", "name": "ping", "body": "ping"},
            {"id": "m2", "name": "{", "body": "{\n  \"n\": 1\n}"},
        ]);
        sent.extra.insert("messages".into(), messages.clone());
        let place = Place {
            collection: c.clone(),
            folder: None,
        };
        ws.add_request(&place, sent.clone()).unwrap();
        assert_eq!(ws.api_collections()[0].folders[0].requests[0].method, "WS");

        let dir = tempfile::tempdir().unwrap();
        ws.save_to(dir.path()).unwrap();
        let loaded = Workspace::load_from(dir.path());
        assert_eq!(loaded.request(&sent.id), Some(&sent));

        let zip = ws.export_files(&c).unwrap().unwrap();
        let mut other = Workspace::empty();
        let id = other
            .import(crate::imports::parse_files(&zip).unwrap())
            .unwrap();
        let back = other.collections.iter().find(|x| x.id == id).unwrap();
        let got = &back.requests[0];
        assert!(got.is_websocket());
        assert_eq!((&got.url, &got.headers), (&sent.url, &sent.headers));
        let kept = got.extra["messages"].as_array().unwrap();
        for (kept, saved) in kept.iter().zip(messages.as_array().unwrap()) {
            assert_eq!(
                (&kept["name"], &kept["body"]),
                (&saved["name"], &saved["body"])
            );
        }
        assert_eq!(kept.len(), 2);

        let parcel = ws
            .move_part(&c, std::slice::from_ref(&sent.id), &[])
            .unwrap()
            .unwrap();
        let whole: serde_json::Value = serde_json::from_str(&parcel.whole).unwrap();
        assert_eq!(whole["requests"][0]["kind"], "websocket");
        assert_eq!(whole["requests"][0]["messages"], messages);
        assert_eq!(parcel.cut, ["WebSocket request"]);
    }

    /// #1102: a move sends each request's settings and attached files, and names the requests
    /// that a Postman file would cut; an export says what it leaves out.
    #[test]
    fn a_move_takes_settings_and_files_and_an_export_says_what_it_leaves_out() {
        let mut ws = Workspace::empty();
        let c = ws.create_collection("Users API");
        let place = Place {
            collection: c.clone(),
            folder: None,
        };
        let sent: RequestDoc = serde_json::from_value(serde_json::json!({
            "id": "r1", "name": "Upload", "method": "POST", "url": "https://a.test/files",
            "bodyMode": "form-data",
            "formData": [{"key": "f", "value": "aGk=", "type": "file", "fileName": "a.txt", "enabled": true}],
            "auth": {"type": "oauth2", "grantType": "authorization_code", "authUrl": "https://a.test/auth", "refreshToken": "rt"},
            "settings": {"followRedirects": false, "clientKey": "{{client_key}}"},
        }))
        .unwrap();
        ws.add_request(&place, sent).unwrap();
        ws.add_request(&place, doc("r2", "List")).unwrap();

        let ids = ["r1".to_string(), "r2".to_string()];
        let parcel = ws.move_part(&c, &ids, &[]).unwrap().unwrap();
        assert_eq!(parcel.cut, ["Upload"]);
        let whole: serde_json::Value = serde_json::from_str(&parcel.whole).unwrap();
        let r = &whole["requests"][0];
        assert_eq!(r["formData"][0]["value"], "aGk=");
        assert_eq!(r["auth"]["refreshToken"], "rt");
        assert_eq!(
            r["settings"],
            serde_json::json!({"followRedirects": false, "clientKey": "{{client_key}}"})
        );
        let one = ws.move_part(&c, &ids[1..], &[]).unwrap().unwrap();
        assert!(one.cut.is_empty() && !one.whole.contains("Upload"));

        assert_eq!(
            ws.left_out(&c, true),
            "Left out: the contents of 1 attached file."
        );
        assert_eq!(
            ws.left_out(&c, false),
            "Left out: the settings of 1 request, some auth fields of 1 request and the contents of 1 attached file."
        );
    }

    /// #1051: a Postman file's saved responses become this computer's examples, in the
    /// file's order, and a new export writes them back.
    #[test]
    fn a_postman_import_keeps_its_examples_and_exports_them_again() {
        let file = serde_json::json!({
            "info": {"name": "Orders", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
            "item": [{
                "name": "List orders",
                "request": {"method": "GET", "url": "https://api.example.test/orders"},
                "response": [
                    {"name": "Two orders", "code": 200,
                     "header": [{"key": "Content-Type", "value": "application/json"}], "body": "[1,2]"},
                    {"name": "Not found", "code": 404, "header": [], "body": ""}
                ]
            }]
        })
        .to_string();
        let mut ws = Workspace::empty();
        let c = ws
            .import(crate::imports::parse_postman(&file).unwrap())
            .unwrap();
        let rid = ws.requests().next().unwrap().id.clone();
        assert!(!ws.request(&rid).unwrap().extra.contains_key("examples"));
        let list = ws.examples(&rid);
        let names: Vec<_> = list.iter().map(|e| (e.name.as_str(), e.status)).collect();
        assert_eq!(names, [("Two orders", 200), ("Not found", 404)]);
        assert_eq!(list[0].headers[0].value, "application/json");
        assert_eq!(list[0].body, "[1,2]");

        let out: serde_json::Value =
            serde_json::from_str(&ws.export_postman(&c).unwrap().unwrap()).unwrap();
        let resp = out["item"][0]["response"].as_array().unwrap();
        assert_eq!(resp.len(), 2);
        assert_eq!(
            (resp[0]["name"].as_str(), resp[1]["code"].as_i64()),
            (Some("Two orders"), Some(404))
        );
    }

    /// Files saved before #1051 kept an import's examples on the request: they move into the
    /// examples list on load.
    #[test]
    fn examples_kept_on_an_old_import_move_into_the_list_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let mut ws = Workspace::empty();
        let mut d = doc("r1", "One");
        d.extra.insert(
            "examples".into(),
            serde_json::json!([{"name": "OK", "status": 200, "headers": [], "body": "hi"}]),
        );
        ws.put_request(d);
        ws.save_to(dir.path()).unwrap();
        let back = Workspace::load_from(dir.path());
        assert_eq!(back.examples("r1")[0].body, "hi");
        assert!(!back.request("r1").unwrap().extra.contains_key("examples"));
    }

    #[test]
    fn examples_survive_a_save_and_old_files_open_without_them() {
        let dir = tempfile::tempdir().unwrap();
        let mut ws = Workspace::empty();
        ws.put_request(doc("r1", "One"));
        // No examples: the file is written as before, with no examples key.
        ws.save_to(dir.path()).unwrap();
        let text = fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(!text.contains("examples"));
        assert!(Workspace::load_from(dir.path()).examples.is_empty());

        ws.add_example("r1", "OK", 200, &[], "hi").unwrap();
        ws.save_to(dir.path()).unwrap();
        let back = Workspace::load_from(dir.path());
        assert_eq!(back.examples("r1")[0].body, "hi");
        assert_eq!(back, ws);
    }

    #[test]
    fn put_replaces_in_place_or_adds_to_the_first_collection() {
        let mut ws = Workspace::empty();
        ws.put_request(doc("r1", "One"));
        assert_eq!(ws.collections[0].name, MY_REQUESTS);
        let c = ws.collections[0].id.clone();
        let f = ws.create_folder(&c, "F").unwrap();
        ws.add_request(
            &Place {
                collection: c,
                folder: Some(f),
            },
            doc("r2", "Two"),
        )
        .unwrap();
        ws.put_request(doc("r2", "Two again"));
        assert_eq!(ws.collections[0].folders[0].requests[0].name, "Two again");
        assert_eq!(ws.requests().count(), 2);
    }

    #[test]
    fn save_and_load_round_trip() {
        let mut ws = Workspace::fresh();
        let c = ws.collections[0].id.clone();
        ws.create_folder(&c, "Folder").unwrap();
        let e = ws.create_environment("Local");
        ws.environments[0].variables.push(LocalVariable {
            key: "base_url".into(),
            value: "http://127.0.0.1".into(),
            enabled: false,
            kind: "default".into(),
        });
        ws.select_environment(Some(e));
        ws.save().unwrap();
        assert_eq!(Workspace::load(), ws);
    }

    #[test]
    fn saving_writes_through_a_temporary_file_and_leaves_none_behind() {
        let d = dir();
        let ws = Workspace::fresh();
        ws.save_to(&d).unwrap();
        let names: Vec<_> = fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, [FILE]);
    }

    #[test]
    fn a_failed_save_leaves_the_old_file_whole() {
        let d = dir();
        let ws = Workspace::fresh();
        ws.save_to(&d).unwrap();
        let before = fs::read(d.join(FILE)).unwrap();
        // A folder that can't be written: the save fails before the rename.
        let mut perms = fs::metadata(&d).unwrap().permissions();
        use std::os::unix::fs::PermissionsExt as _;
        perms.set_mode(0o500);
        fs::set_permissions(&d, perms.clone()).unwrap();
        let mut other = ws.clone();
        other.create_collection("More");
        let r = other.save_to(&d);
        perms.set_mode(0o700);
        fs::set_permissions(&d, perms).unwrap();
        assert!(r.is_err());
        assert_eq!(fs::read(d.join(FILE)).unwrap(), before);
        assert_eq!(
            fs::read_dir(&d).unwrap().count(),
            1,
            "no temporary file left"
        );
    }

    // ----- migration -----

    const OLD: &str = r#"{"requests":[
        {"id":"local-aa","name":"One","method":"GET","url":"https://a.test","futureField":1},
        {"id":"local-bb","name":"Two","method":"POST","url":"https://b.test","body":"x"}]}"#;

    #[test]
    fn old_requests_move_into_my_requests_once() {
        let d = dir();
        fs::write(d.join(OLD_FILE), OLD).unwrap();
        let ws = Workspace::load();
        assert_eq!(ws.collections.len(), 1);
        assert_eq!(ws.collections[0].name, MY_REQUESTS);
        let old: LocalStore = serde_json::from_str(OLD).unwrap();
        assert_eq!(
            ws.collections[0].requests, old.requests,
            "same ids and contents"
        );
        assert_eq!(fs::read_to_string(d.join(OLD_FILE)).unwrap(), OLD);
        assert_eq!(fs::read_to_string(d.join(OLD_BACKUP)).unwrap(), OLD);
        assert!(d.join(FILE).is_file());

        // A second start reads the workspace and doesn't migrate again.
        let mut ws = ws;
        ws.delete_request("local-aa");
        ws.save().unwrap();
        fs::remove_file(d.join(OLD_BACKUP)).unwrap();
        let again = Workspace::load();
        assert_eq!(again.requests().count(), 1);
        assert!(!d.join(OLD_BACKUP).exists());
        assert_eq!(fs::read_to_string(d.join(OLD_FILE)).unwrap(), OLD);
    }

    #[test]
    fn a_broken_old_file_is_kept_and_nothing_partial_is_written() {
        let d = dir();
        let bad = b"{\"requests\": [{\"id\"";
        fs::write(d.join(OLD_FILE), bad).unwrap();
        let ws = Workspace::load();
        assert_eq!(ws.collections[0].name, MY_REQUESTS);
        assert_eq!(fs::read(d.join(OLD_FILE)).unwrap(), bad);
        assert!(!d.join(FILE).exists());
        // It tries again next time, in case the file is fixed.
        fs::write(d.join(OLD_FILE), OLD).unwrap();
        assert_eq!(Workspace::load().requests().count(), 2);
    }

    fn broken_copies(d: &Path) -> Vec<std::path::PathBuf> {
        let mut v: Vec<_> = fs::read_dir(d)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("workspace-v1.broken-"))
            })
            .collect();
        v.sort();
        v
    }

    #[test]
    fn a_broken_workspace_is_copied_aside_and_never_migrated_over() {
        let d = dir();
        let bad = b"{\"version\": 1, \"collections\": [";
        fs::write(d.join(FILE), bad).unwrap();
        fs::write(d.join(OLD_FILE), OLD).unwrap();
        let ws = Workspace::load();
        assert!(!ws.read_only);
        let copies = broken_copies(&d);
        assert_eq!(copies.len(), 1);
        assert_eq!(fs::read(&copies[0]).unwrap(), bad);
        let notice = ws.notice.clone().unwrap();
        assert!(notice.contains(&copies[0].display().to_string()));
        // Not migrated, and the broken file itself is not written.
        assert_eq!(fs::read(d.join(FILE)).unwrap(), bad);
        assert!(!d.join(OLD_BACKUP).exists());
        assert_eq!(ws.requests().count(), 1, "only the example");
    }

    #[test]
    fn an_existing_broken_copy_is_never_overwritten() {
        let d = dir();
        let bad = b"not json";
        fs::write(d.join(FILE), bad).unwrap();
        let _ = Workspace::load();
        let first = broken_copies(&d);
        assert_eq!(first.len(), 1);
        fs::write(&first[0], b"earlier copy").unwrap();
        // Same second, same base name: a second start makes another copy.
        let _ = Workspace::load();
        let all = broken_copies(&d);
        assert_eq!(all.len(), 2);
        assert_eq!(fs::read(&first[0]).unwrap(), b"earlier copy");
        let other = all.iter().find(|p| **p != first[0]).unwrap();
        assert_eq!(fs::read(other).unwrap(), bad);
    }

    #[cfg(unix)]
    #[test]
    fn a_broken_workspace_that_cant_be_copied_starts_read_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = dir();
        let bad = b"not json";
        fs::write(d.join(FILE), bad).unwrap();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o555)).unwrap();
        let ws = Workspace::load();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(ws.read_only);
        assert!(ws.notice.is_some());
        assert!(broken_copies(&d).is_empty());
        let mut ws = ws;
        assert!(ws.change(|w| Ok(w.create_collection("X"))).is_err());
        assert_eq!(fs::read(d.join(FILE)).unwrap(), bad);
    }

    #[test]
    fn a_failed_migration_is_marked_and_retried_after_a_save() {
        let d = dir();
        let bad = b"{\"requests\": [{\"id\"";
        fs::write(d.join(OLD_FILE), bad).unwrap();
        let mut ws = Workspace::load();
        assert!(ws.notice.is_some());
        assert!(ws.migration_failed.is_some());
        // An edit saves the workspace, with the mark.
        ws.change(|w| Ok(w.create_collection("Mine"))).unwrap();
        ws.put_request(doc("mine-1", "Made after the failure"));
        ws.save().unwrap();
        let again = Workspace::load();
        assert!(again.migration_failed.is_some(), "still marked");
        assert!(again.notice.is_some());
        assert_eq!(fs::read(d.join(OLD_FILE)).unwrap(), bad);
        // Once the old file reads, its requests come in and the mark goes.
        fs::write(d.join(OLD_FILE), OLD).unwrap();
        let fixed = Workspace::load();
        assert!(fixed.migration_failed.is_none());
        assert!(fixed.request("local-aa").is_some());
        assert!(fixed.collections.iter().any(|c| c.name == "Mine"));
        let mine: Vec<_> = fixed
            .collections
            .iter()
            .filter(|c| c.name == MY_REQUESTS)
            .collect();
        assert_eq!(mine.len(), 1, "exactly one My requests");
        let ids: Vec<_> = mine[0].requests.iter().map(|r| r.id.as_str()).collect();
        for id in ["mine-1", "local-aa", "local-bb"] {
            assert!(ids.contains(&id), "{id} in My requests: {ids:?}");
        }
        let reread = Workspace::load();
        assert!(reread.migration_failed.is_none());
        assert_eq!(reread, fixed);
    }

    #[test]
    fn secret_variables_keep_their_kind_and_hide_their_value() {
        let mut ws = Workspace::fresh();
        let e = ws.create_environment("Local");
        ws.select_environment(Some(e.clone()));
        let mut p = VariablesPatch::default();
        p.set.insert("base_url".into(), "https://x.test".into());
        p.secrets.insert("token".into(), "s3cr3t-value".into());
        let listed = ws.patch_variables(&e, &p).unwrap();
        let token = listed.iter().find(|v| v.key == "token").unwrap();
        assert_eq!(
            (token.kind.as_str(), token.value.as_str(), token.has_value),
            ("secret", "", true)
        );
        let base = listed.iter().find(|v| v.key == "base_url").unwrap();
        assert_eq!(
            (base.kind.as_str(), base.value.as_str()),
            ("default", "https://x.test")
        );
        // Sends use the real value; History masks only the secret one.
        assert_eq!(ws.active_values()["token"], "s3cr3t-value");
        assert_eq!(ws.active_secrets(), ["s3cr3t-value"]);
        // The secret saved again blank: its stored value stays.
        let mut p = VariablesPatch::default();
        p.secrets.insert("token".into(), String::new());
        ws.patch_variables(&e, &p).unwrap();
        assert_eq!(ws.active_values()["token"], "s3cr3t-value");
    }

    /// The server's answers (#581, checked against a running server):
    /// a default made secret with no value, or a new secret with no value,
    /// is refused with 400 "Give the secret <key> a value" and nothing
    /// changes; a secret made default with no value is stored empty.
    #[test]
    fn empty_secrets_are_refused_and_empty_defaults_stored_as_the_server_does() {
        let mut ws = Workspace::fresh();
        let e = ws.create_environment("Local");
        ws.select_environment(Some(e.clone()));
        let mut p = VariablesPatch::default();
        p.set.insert("host".into(), "a.example".into());
        p.secrets.insert("token".into(), "abc".into());
        ws.patch_variables(&e, &p).unwrap();

        // A default made secret, nothing typed: refused, nothing changes.
        let mut p = VariablesPatch::default();
        p.secrets.insert("host".into(), String::new());
        p.set.insert("other".into(), "x".into());
        let err = ws.patch_variables(&e, &p).unwrap_err();
        assert_eq!(err.to_string(), "Give the secret host a value");
        let listed = ws.variables(&e).unwrap();
        assert_eq!(listed.len(), 2, "the rest of the patch isn't applied");
        let host = listed.iter().find(|v| v.key == "host").unwrap();
        assert_eq!(
            (host.kind.as_str(), host.value.as_str()),
            ("default", "a.example")
        );

        // A new secret with no value: refused.
        let mut p = VariablesPatch::default();
        p.secrets.insert("newkey".into(), String::new());
        let err = ws.patch_variables(&e, &p).unwrap_err();
        assert_eq!(err.to_string(), "Give the secret newkey a value");
        assert!(!ws.variables(&e).unwrap().iter().any(|v| v.key == "newkey"));

        // A secret made default with no value: stored as an empty default.
        let mut p = VariablesPatch::default();
        p.set.insert("token".into(), String::new());
        let listed = ws.patch_variables(&e, &p).unwrap();
        let token = listed.iter().find(|v| v.key == "token").unwrap();
        assert_eq!(
            (token.kind.as_str(), token.value.as_str(), token.has_value),
            ("default", "", false)
        );
        assert_eq!(ws.active_values()["token"], "");
    }

    #[test]
    fn variables_from_before_kind_load_as_default() {
        let v: LocalVariable =
            serde_json::from_str(r#"{"key": "a", "value": "b", "enabled": true}"#).unwrap();
        assert_eq!(v.kind, "default");
    }

    #[test]
    fn a_fresh_install_has_an_empty_my_requests_with_the_example() {
        let ws = Workspace::load();
        assert_eq!(ws.collections.len(), 1);
        assert_eq!(ws.collections[0].name, MY_REQUESTS);
        assert!(ws.collections[0].folders.is_empty());
        let names: Vec<_> = ws.requests().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Example request"]);
        // Written on the first start, and read back the same.
        assert!(dir().join(FILE).exists(), "written on the first start");
        let again = Workspace::load();
        assert_eq!(again.collections[0].id, ws.collections[0].id);
    }

    #[test]
    fn duplicate_and_move_a_request() {
        let mut ws = Workspace::fresh();
        let c = ws.collections[0].id.clone();
        let f = ws.create_folder(&c, "v1").unwrap();
        let first = ws.collections[0].requests[0].id.clone();
        let copy = ws.duplicate_request(&first, None).unwrap();
        let names: Vec<_> = ws.collections[0]
            .requests
            .iter()
            .map(|r| r.name.clone())
            .collect();
        assert_eq!(names, ["Example request", "Example request copy"]);
        assert_ne!(copy, first);
        ws.move_request(&copy, Some(&f)).unwrap();
        assert_eq!(ws.collections[0].requests.len(), 1);
        assert_eq!(ws.collections[0].folders[0].requests[0].id, copy);
        assert_eq!(
            ws.place_of(&copy).unwrap().folder.as_deref(),
            Some(f.as_str())
        );
        ws.move_request(&copy, None).unwrap();
        assert_eq!(ws.collections[0].requests.len(), 2);
        assert!(ws.collections[0].folders[0].requests.is_empty());
        assert!(ws.move_request(&copy, Some("nope")).is_err());
        assert!(ws.duplicate_request("nope", None).is_err());
    }

    #[test]
    fn duplicating_a_request_with_unsaved_edits_copies_the_edits() {
        let mut ws = Workspace::fresh();
        let first = ws.collections[0].requests[0].clone();
        let mut shown = first.clone();
        shown.url = "https://edited.test".into();
        shown.name = "Edited name".into();
        let copy = ws.duplicate_request(&first.id, Some(shown)).unwrap();
        let reqs = &ws.collections[0].requests;
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0], first, "the saved request is unchanged");
        assert_eq!(reqs[1].id, copy);
        assert_ne!(copy, first.id);
        assert_eq!(reqs[1].url, "https://edited.test");
        assert_eq!(reqs[1].name, "Edited name copy");
    }

    #[test]
    fn an_unreadable_first_format_file_is_tried_again_next_start() {
        fs::write(dir().join(LEGACY_FILE), b"{not json").unwrap();
        let ws = Workspace::load();
        assert_eq!(ws.collections[0].name, MY_REQUESTS);
        assert!(!dir().join(FILE).exists(), "nothing written over it");
        assert_eq!(fs::read(dir().join(LEGACY_FILE)).unwrap(), b"{not json");
    }

    #[test]
    fn an_existing_file_is_not_written_over_on_start() {
        let mut ws = Workspace::fresh();
        ws.create_collection("Mine");
        ws.save_to(&dir()).unwrap();
        let before = fs::read(dir().join(FILE)).unwrap();
        let loaded = Workspace::load();
        assert_eq!(loaded.collections.len(), 2);
        assert_eq!(fs::read(dir().join(FILE)).unwrap(), before);
    }

    #[test]
    fn the_first_file_format_is_carried_over_too() {
        fs::write(
            dir().join("requests.json"),
            r#"{"requests":[{"name":"Old","method":"POST","url":"https://x.test"}]}"#,
        )
        .unwrap();
        let ws = Workspace::load();
        assert_eq!(ws.requests().next().unwrap().name, "Old");
    }

    // ----- environments and variables -----

    #[test]
    fn the_variables_table_edits_apply_locally() {
        let mut ws = Workspace::empty();
        let e = ws.create_environment("Dev");
        let mut p = VariablesPatch::default();
        p.set.insert("base_url".into(), "http://a".into());
        p.set.insert("token".into(), "t".into());
        p.order = vec!["base_url".into(), "token".into()];
        ws.patch_variables(&e, &p).unwrap();
        let mut p = VariablesPatch::default();
        p.rename.insert("token".into(), "key".into());
        p.enabled.insert("key".into(), false);
        p.set.insert("base_url".into(), "http://b".into());
        let vars = ws.patch_variables(&e, &p).unwrap();
        assert_eq!(
            vars.iter()
                .map(|v| (v.key.as_str(), v.value.as_str(), v.enabled))
                .collect::<Vec<_>>(),
            [("base_url", "http://b", true), ("key", "t", false)]
        );
        let mut p = VariablesPatch::default();
        p.remove.push("key".into());
        assert_eq!(ws.patch_variables(&e, &p).unwrap().len(), 1);
        assert_eq!(ws.api_environments().items[0].count, 1);
    }

    #[test]
    fn variables_fill_url_params_headers_auth_and_body() {
        let v = vars(&[("base_url", "https://api.test"), ("t", "secret")]);
        let d = RequestDoc {
            url: "{{base_url}}/users?x={{nope}}".into(),
            params: vec![Kv {
                key: "q".into(),
                value: "{{t}}".into(),
                enabled: true,
                ..Default::default()
            }],
            headers: vec![Kv {
                key: "X-{{t}}".into(),
                value: "{{ t }}".into(),
                enabled: true,
                ..Default::default()
            }],
            auth: Auth {
                kind: "bearer".into(),
                token: "{{t}}".into(),
                ..Default::default()
            },
            body: r#"{"a":"{{t}}","b":"{{missing}}"}"#.into(),
            ..doc("r", "r")
        };
        let f = fill_request(&d, &v);
        assert_eq!(f.url, "https://api.test/users?x={{nope}}");
        assert_eq!(f.params[0].value, "secret");
        assert_eq!(
            (f.headers[0].key.as_str(), f.headers[0].value.as_str()),
            ("X-secret", "secret")
        );
        assert_eq!(f.auth.token, "secret");
        assert_eq!(f.body, r#"{"a":"secret","b":"{{missing}}"}"#);
        assert_eq!(
            fill_request(&d, &HashMap::new()),
            d,
            "no environment: no change"
        );
        assert_eq!(fill("{{unclosed", &v), "{{unclosed");
    }

    #[test]
    fn only_the_selected_environments_enabled_variables_count() {
        let mut ws = Workspace::empty();
        let e = ws.create_environment("Dev");
        ws.environments[0].variables = vec![
            LocalVariable {
                key: "on".into(),
                value: "1".into(),
                enabled: true,
                kind: "default".into(),
            },
            LocalVariable {
                key: "off".into(),
                value: "2".into(),
                enabled: false,
                kind: "default".into(),
            },
        ];
        assert!(ws.active_values().is_empty(), "none selected");
        ws.select_environment(Some(e));
        assert_eq!(ws.active_values(), vars(&[("on", "1")]));
        ws.select_environment(Some("gone".into()));
        assert!(ws.selected_environment.is_none());
    }

    #[test]
    fn a_local_send_goes_out_with_the_environments_values() {
        let server = crate::testutil::TestServer::echo();
        let v = vars(&[("base_url", &server.url), ("t", "tok")]);
        let d = RequestDoc {
            method: "POST".into(),
            url: "{{base_url}}/things".into(),
            params: vec![Kv {
                key: "q".into(),
                value: "{{t}}".into(),
                enabled: true,
                ..Default::default()
            }],
            headers: vec![Kv {
                key: "X-Undefined".into(),
                value: "{{nope}}".into(),
                enabled: true,
                ..Default::default()
            }],
            auth: Auth {
                kind: "bearer".into(),
                token: "{{t}}".into(),
                ..Default::default()
            },
            body_mode: "raw".into(),
            body: "{{t}}".into(),
            ..doc("r", "r")
        };
        crate::local::send(&fill_request(&d, &v)).unwrap();
        let seen = server.seen();
        assert_eq!(seen.target, "/things?q=tok");
        assert_eq!(seen.header("authorization"), Some("Bearer tok"));
        assert_eq!(seen.header("x-undefined"), Some("{{nope}}"));
        assert_eq!(seen.body, "tok");
    }
}
