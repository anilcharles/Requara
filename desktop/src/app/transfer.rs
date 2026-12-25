//! Import and export, as in the web app (`shell/CollectionActions.tsx`): the
//! Import dialog (a Postman, Bruno or Insomnia collection, a `.zip`, or a cURL
//! command), "Import cURL here" on a collection, and the two exports.
//! Signed in, both go through the server (`POST /api/collections/import`,
//! `GET /api/collections/{id}/export`). Signed out, and for a collection of this
//! computer, all of it happens here (`crate::imports`), in the local workspace.

use super::*;
use base64::Engine as _;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The two halves of the Import dialog's switch.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ImportKind {
    Postman,
    Curl,
}

/// The Import dialog and the collection menu.
pub(super) struct Transfer {
    kind: ImportKind,
    /// Pasted (or read from a file) Postman JSON.
    postman: Entity<TextareaState>,
    curl: Entity<TextareaState>,
    /// A chosen `.zip` from Export as files: its name and base64 contents.
    zip: Option<(String, String)>,
    /// The JSON file read into `postman`, shown in the drop zone.
    file_name: Option<String>,
    /// "Import cURL here": the collection the request goes into.
    collection_id: Option<String>,
    error: Option<String>,
    busy: bool,
    /// The collection whose ··· menu is open.
    pub(super) menu: Option<String>,
    /// A file chosen in the open panel, read on the next frame.
    pending_file: Option<PathBuf>,
    /// After an import: reload the tree, and open the imported cURL request.
    pub(super) reload: bool,
    open_request: Option<(String, String)>,
    /// Signed out, after a cURL import: the local request to open.
    local_open: Option<String>,
    /// What an import made and what it didn't carry over, shown until it is read.
    report: Option<(String, Vec<String>)>,
}

impl Transfer {
    pub fn new(
        subs: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<RequaraApp>,
    ) -> Self {
        Self {
            kind: ImportKind::Postman,
            postman: text_area(
                "…or paste the collection’s JSON or YAML",
                "",
                subs,
                window,
                cx,
            ),
            curl: text_area(CURL_HINT, "", subs, window, cx),
            zip: None,
            file_name: None,
            collection_id: None,
            error: None,
            busy: false,
            menu: None,
            pending_file: None,
            reload: false,
            open_request: None,
            local_open: None,
            report: None,
        }
    }
}

const CURL_HINT: &str = "curl -X POST 'https://api.example.com/v1/orders' \\\n  -H 'Authorization: Bearer …' \\\n  -d '{\"sku\": \"A1\"}'";

/// The web's file-name slug: lower case, runs of anything else become "-".
pub(super) fn slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let s = out.trim_matches('-');
    if s.is_empty() {
        "untitled".into()
    } else {
        s.into()
    }
}

/// The file an export is saved as, the same names the web downloads.
pub(super) fn export_file_name(collection: &str, files: bool) -> String {
    if files {
        format!("{}.zip", slug(collection))
    } else {
        format!("{}.postman_collection.json", slug(collection))
    }
}

/// The toast after an export, with what the file leaves out.
fn saved_text(name: &str, left_out: &str) -> String {
    match left_out {
        "" => format!("Saved {name}"),
        text => format!("Saved {name}. {text}"),
    }
}

/// "1 request", "2 requests"
fn requests_text(n: i64) -> String {
    format!("{n} request{}", if n == 1 { "" } else { "s" })
}

/// "Imported Shop with 2 requests", with the environments that came too.
fn imported_text(name: &str, requests: i64, environments: i64) -> String {
    let envs = match environments {
        0 => String::new(),
        1 => " and 1 environment".into(),
        n => format!(" and {n} environments"),
    };
    format!("Imported {name} with {}{envs}", requests_text(requests))
}

/// The body of `POST /api/collections/import`, as the web sends it; `None`
/// when there is nothing to import yet.
pub(super) fn import_body(
    kind: ImportKind,
    text: &str,
    zip: Option<&str>,
    collection_id: Option<&str>,
) -> Option<Value> {
    match (kind, zip) {
        (ImportKind::Postman, Some(data)) => Some(json!({"format": "files", "data": data})),
        _ if text.trim().is_empty() => None,
        (ImportKind::Postman, None) => {
            Some(json!({"format": "postman", "data": text, "collectionId": collection_id}))
        }
        (ImportKind::Curl, _) => {
            Some(json!({"format": "curl", "data": text, "collectionId": collection_id}))
        }
    }
}

/// What a chosen or dropped file holds.
#[derive(Debug, PartialEq)]
pub(super) enum Picked {
    /// A Requara files `.zip`: its name and base64 contents.
    Zip(String, String),
    /// A JSON file: its name and text.
    Json(String, String),
}

/// Reads a chosen or dropped file the way the web's drop zone does.
pub(super) fn read_picked(path: &Path) -> Result<Picked, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let bytes = std::fs::read(path).map_err(|e| format!("Can't read {name}: {e}"))?;
    if name.to_lowercase().ends_with(".zip") {
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        return Ok(Picked::Zip(name, data));
    }
    String::from_utf8(bytes)
        .map(|t| Picked::Json(name.clone(), t))
        .map_err(|_| {
            format!(
                "{name} is not a text file. Choose a Postman, Bruno or Insomnia file, or a .zip."
            )
        })
}

impl Transfer {
    /// Puts the cursor in the text box of the kind that is chosen.
    fn focus_text(&self, window: &mut Window, cx: &mut Context<RequaraApp>) {
        let text = match self.kind {
            ImportKind::Curl => &self.curl,
            ImportKind::Postman => &self.postman,
        };
        text.update(cx, |s, cx| s.focus(window, cx));
    }
}

impl RequaraApp {
    /// Opens the Import dialog; `collection_id` for "Import cURL here".
    pub(super) fn open_import(
        &mut self,
        collection_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let t = &mut self.transfer;
        t.menu = None;
        t.kind = if collection_id.is_some() {
            ImportKind::Curl
        } else {
            ImportKind::Postman
        };
        t.collection_id = collection_id;
        t.zip = None;
        t.file_name = None;
        t.error = None;
        t.busy = false;
        t.report = None;
        for e in [t.postman.clone(), t.curl.clone()] {
            e.update(cx, |s, cx| s.set_value("", window, cx));
        }
        t.focus_text(window, cx);
        self.open_dialog(Dialog::Import, window, cx);
    }

    pub(super) fn import_text(&self, cx: &App) -> String {
        let t = &self.transfer;
        match t.kind {
            ImportKind::Postman => t.postman.read(cx).value().to_string(),
            ImportKind::Curl => t.curl.read(cx).value().to_string(),
        }
    }

    fn take_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let t = &mut self.transfer;
        t.error = None;
        match read_picked(path) {
            Ok(Picked::Zip(name, data)) => {
                t.zip = Some((name, data));
                t.file_name = None;
                t.postman.update(cx, |s, cx| s.set_value("", window, cx));
            }
            Ok(Picked::Json(name, text)) => {
                t.zip = None;
                t.file_name = Some(name);
                t.postman.update(cx, |s, cx| s.set_value(text, window, cx));
            }
            Err(e) => t.error = Some(e),
        }
        cx.notify();
    }

    fn choose_file(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| {
                    this.transfer.pending_file = Some(path);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// A file chosen in the open panel, read on the next frame (it needs the window).
    pub(super) fn after_transfer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.transfer.pending_file.take() {
            self.take_file(&path, window, cx);
        }
    }

    fn run_import(&mut self, cx: &mut Context<Self>) {
        // Signed in, "Import cURL here" on a collection of this computer stays on it.
        let here = self.transfer.kind == ImportKind::Curl
            && self
                .transfer
                .collection_id
                .as_ref()
                .is_some_and(|id| self.ws.collections.iter().any(|c| &c.id == id));
        if self.client.is_none() || here {
            self.run_local_import(cx);
            return;
        }
        let text = self.import_text(cx);
        let t = &mut self.transfer;
        let Some(body) = import_body(
            t.kind,
            &text,
            t.zip.as_ref().map(|z| z.1.as_str()),
            t.collection_id.as_deref(),
        ) else {
            return;
        };
        if t.busy {
            return;
        }
        t.busy = true;
        t.error = None;
        self.fetch(
            cx,
            move |c| c.import_collection(body),
            |this, r| {
                this.transfer.busy = false;
                match r {
                    Err(e) => this.transfer.error = Some(e),
                    Ok(done) => {
                        this.dialog = None;
                        this.transfer.reload = true;
                        if let Some(id) = done.request_id {
                            this.view = View::Requests;
                            // The tab's crumb names the collection the request went into.
                            let col = match (&this.collections, &this.transfer.collection_id) {
                                (Load::Ready(cs), Some(cid)) => {
                                    cs.iter().find(|c| &c.id == cid).map(|c| c.name.clone())
                                }
                                _ => None,
                            };
                            this.transfer.open_request =
                                Some((id, col.unwrap_or_else(|| "Scratch".into())));
                        } else {
                            // Show the new collection open in the tree, as the web opens its page.
                            if let Some(id) = done.id {
                                this.tree_open.insert(format!("c{id}"), true);
                            }
                            let text = imported_text(
                                &done.name,
                                done.requests.unwrap_or(0),
                                done.environments.unwrap_or(0),
                            );
                            if done.left_out.is_empty() {
                                this.set_toast(text);
                            } else {
                                this.dialog = Some(Dialog::Import);
                                this.transfer.report = Some((text, done.left_out));
                            }
                        }
                    }
                }
            },
        );
        cx.notify();
    }

    /// The import goes into the workspace on this computer.
    fn run_local_import(&mut self, cx: &mut Context<Self>) {
        let text = self.import_text(cx);
        let t = &mut self.transfer;
        if t.busy {
            return;
        }
        t.error = None;
        let kind = t.kind;
        let zip = (t.zip.as_ref())
            .filter(|_| kind == ImportKind::Postman)
            .map(|z| z.1.clone());
        if zip.is_none() && text.trim().is_empty() {
            return;
        }
        let target = t.collection_id.clone();
        match kind {
            ImportKind::Curl => {
                let doc = match crate::imports::parse_curl(&text) {
                    Ok(d) => d,
                    Err(e) => {
                        self.transfer.error = Some(format!("{e:#}"));
                        cx.notify();
                        return;
                    }
                };
                let id = doc.id.clone();
                let done = self.ws_edit(cx, |w| {
                    let place = match target.filter(|c| w.collections.iter().any(|x| &x.id == c)) {
                        Some(collection) => crate::workspace::Place {
                            collection,
                            folder: None,
                        },
                        None => w.default_place(),
                    };
                    w.add_request(&place, doc)
                });
                if done.is_some() {
                    self.dialog = None;
                    self.view = View::Requests;
                    self.transfer.local_open = Some(id);
                }
            }
            ImportKind::Postman => {
                let read = match zip {
                    Some(data) => base64::engine::general_purpose::STANDARD
                        .decode(data)
                        .map_err(anyhow::Error::from)
                        .and_then(|zip| crate::imports::parse_files(&zip)),
                    None => crate::imports::parse_collection(&text),
                };
                let c = match read {
                    Ok(c) => c,
                    Err(e) => {
                        self.transfer.error = Some(format!("{e:#}"));
                        cx.notify();
                        return;
                    }
                };
                let count = c.requests.len();
                let name = c.name.clone();
                let environments = c.environments.len();
                let notes = c.notes.clone();
                // Folders nested deeper than one level are kept as one folder "A / B";
                // the summary says so, so nothing is lost without a word.
                let flattened = match (c.flattened.len(), c.flattened_requests) {
                    (0, _) => String::new(),
                    (1, n) => format!(
                        " The folder \"{}\" was nested deeper than one level and was flattened into one level ({}).",
                        c.flattened[0],
                        requests_text(n as i64)
                    ),
                    (f, n) => format!(
                        " {f} folders nested deeper than one level were flattened into one level ({}).",
                        requests_text(n as i64)
                    ),
                };
                let left_out = if c.left_out {
                    " The collection's own variables, auth and scripts were left out: collections on this computer don't have them."
                } else {
                    ""
                };
                let done = self.ws_edit(cx, |w| w.import(c));
                if let Some(id) = done {
                    self.dialog = None;
                    self.tree_open.insert(format!("c{id}"), true);
                    let text = imported_text(&name, count as i64, environments as i64);
                    if notes.is_empty() {
                        self.set_toast(format!("{text}.{flattened}{left_out}"));
                    } else {
                        let lines = [flattened.trim(), left_out.trim()]
                            .into_iter()
                            .filter(|l| !l.is_empty())
                            .map(str::to_string)
                            .chain(notes)
                            .collect();
                        self.dialog = Some(Dialog::Import);
                        self.transfer.report = Some((text, lines));
                    }
                }
            }
        }
        cx.notify();
    }

    /// Follow-ups of a finished import, run where `cx` allows new calls.
    pub(super) fn after_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.transfer.local_open.take() {
            self.open_local(&id, window, cx);
        }
        if std::mem::take(&mut self.transfer.reload) {
            self.reload_collections(cx);
            // The header's picker offers the environments that came with the collection.
            if self.client.is_some() {
                self.fetch(
                    cx,
                    |c| c.environments(),
                    |this, r| {
                        if let Ok(e) = r {
                            this.envs = Load::Ready(e);
                        }
                    },
                );
            }
        }
        if let Some((id, col)) = self.transfer.open_request.take() {
            self.open_team(id, col, String::new(), cx);
        }
    }

    /// Export: ask where to save first (like a download), then fetch and write.
    pub(super) fn export(&mut self, c: &Collection, files: bool, cx: &mut Context<Self>) {
        self.transfer.menu = None;
        let name = export_file_name(&c.name, files);
        let dir = dirs::download_dir().unwrap_or_else(|| PathBuf::from("."));
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        let id = c.id.clone();
        let local = (c.kind == crate::workspace::LOCAL_KIND)
            .then(|| {
                if files {
                    self.ws.export_files(&id)
                } else {
                    let json = self.ws.export_postman(&id)?;
                    Some(json.map(String::into_bytes))
                }
            })
            .flatten();
        let local_left_out = if local.is_some() {
            self.ws.left_out(&id, files)
        } else {
            String::new()
        };
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(bytes) = local {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    match bytes.and_then(|b| Ok(std::fs::write(&path, b)?)) {
                        Ok(()) => this.set_toast(saved_text(&name, &local_left_out)),
                        Err(e) => this.set_toast(format!("Export failed: {e:#}")),
                    }
                    cx.notify();
                    return;
                }
                this.fetch(
                    cx,
                    move |c| {
                        let (bytes, left_out) = c.export_collection(&id, files)?;
                        std::fs::write(&path, bytes)?;
                        Ok((path, left_out))
                    },
                    |this, r| match r {
                        Ok((path, left_out)) => {
                            let name = path.file_name().map(|n| n.to_string_lossy());
                            this.set_toast(saved_text(&name.unwrap_or_default(), &left_out))
                        }
                        Err(e) => this.set_toast(format!("Export failed: {e}")),
                    },
                );
            });
        })
        .detach();
        cx.notify();
    }

    /// Tests: "Import cURL here" on a collection, with a command pasted in.
    #[cfg(test)]
    pub(super) fn import_curl_into(
        &mut self,
        collection: String,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_import(Some(collection), window, cx);
        self.transfer
            .curl
            .update(cx, |s, cx| s.set_value(command.to_string(), window, cx));
        self.run_import(cx);
    }

    /// Tests: the Import dialog with a file chosen in it.
    #[cfg(test)]
    pub(super) fn import_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.open_import(None, window, cx);
        self.take_file(path, window, cx);
        self.run_import(cx);
    }

    /// Screenshot mode: the Import dialog in one of its states.
    #[cfg(feature = "screenshot")]
    pub(super) fn shot_import(&mut self, state: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_import((state == "import-curl").then(|| "c1".into()), window, cx);
        let t = &mut self.transfer;
        match state {
            "import-curl" => t.curl.update(cx, |s, cx| {
                s.set_value("curl -X POST 'https://api.example.com/v1/users' \\\n  -H 'Content-Type: application/json' \\\n  -d '{\"name\": \"Ada\"}'", window, cx)
            }),
            "import-file" | "import-error" => {
                t.file_name = Some("users.postman_collection.json".into());
                t.postman.update(cx, |s, cx| {
                    s.set_value("{\"info\": {\"name\": \"Users API\"}, \"item\": [ … ]}", window, cx)
                });
                if state == "import-error" {
                    t.error = Some("only Postman Collection v2.0 and v2.1 are supported; export again as v2.1".into());
                }
            }
            _ => {}
        }
    }

    // ----- collection menu -----

    /// The ··· button on a collection row and its menu, like the web's.
    pub(super) fn collection_menu(
        &self,
        c: &Collection,
        p: &Pal,
        cx: &Context<Self>,
    ) -> AnyElement {
        let open = self.transfer.menu.as_deref() == Some(c.id.as_str());
        let id = c.id.clone();
        let mut items: Vec<AnyElement> = vec![];
        if c.kind == crate::workspace::LOCAL_KIND {
            items = self.local_collection_items(c, p, cx);
            let cid = c.id.clone();
            items.push(menu_sep(p).into_any_element());
            items.push(
                menu_item(SharedString::from(format!("cm-curl-{}", c.id)), p)
                    .child("Import cURL here")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_import(Some(cid.clone()), window, cx)
                    }))
                    .into_any_element(),
            );
            // #541: the move to the organization. Disabled, with the hint, while signed out.
            let signed_in = self.client.is_some();
            let org = self
                .org_name
                .clone()
                .unwrap_or_else(|| "organization".into());
            let mv_id = SharedString::from(format!("cm-move-org-{}", c.id));
            let mv = if signed_in {
                let mid = c.id.clone();
                menu_item(mv_id, p)
                    .debug_selector(|| "move-org-item".to_string())
                    .child(format!("Move to {org}…"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_move_org(&mid, cx)
                    }))
            } else {
                // The hint goes under the label, so it stays inside the menu (#995).
                menu_item(mv_id, p)
                    .h_auto()
                    .py(px(5.))
                    .opacity(DISABLED)
                    .cursor_default()
                    .child(
                        v_flex().min_w_0().child("Move to organization…").child(
                            div()
                                .text_size(px(11.))
                                .text_color(p.mute)
                                .child("Sign in to an organization first"),
                        ),
                    )
            };
            items.push(mv.into_any_element());
        } else {
            if c.kind == "api" {
                for (view, key, label) in [
                    (View::Design, "design", "Open in Design"),
                    (View::Docs, "docs", "Open docs"),
                ] {
                    let api = c.id.clone();
                    items.push(
                        menu_item(SharedString::from(format!("cm-{key}-{}", c.id)), p)
                            .debug_selector(|| format!("cm-{key}-{}", c.id))
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.transfer.menu = None;
                                this.view = view;
                                this.open_design(api.clone(), None, cx)
                            }))
                            .into_any_element(),
                    );
                }
                items.push(menu_sep(p).into_any_element());
            }
            let can_edit = self.can_edit();
            if can_edit {
                let col = c.clone();
                items.push(
                    menu_item(SharedString::from(format!("cm-request-{}", c.id)), p)
                        .debug_selector(|| format!("cm-request-{}", col.id))
                        .child("Add request")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.transfer.menu = None;
                            this.new_team_request(Some(col.clone()), false, "", cx)
                        }))
                        .into_any_element(),
                );
                let col = c.clone();
                items.push(
                    menu_item(SharedString::from(format!("cm-websocket-{}", c.id)), p)
                        .child("Add WebSocket request")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.transfer.menu = None;
                            this.new_team_request(Some(col.clone()), true, "", cx)
                        }))
                        .into_any_element(),
                );
            }
            if can_edit && c.kind == "collection" {
                let cid = c.id.clone();
                items.push(
                    menu_item(SharedString::from(format!("cm-curl-{}", c.id)), p)
                        .child("Import cURL here")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_import(Some(cid.clone()), window, cx)
                        }))
                        .into_any_element(),
                );
            }
            if can_edit {
                items.push(menu_sep(p).into_any_element());
            }
        }
        for (files, label) in [
            (false, "Export (Postman v2.1)"),
            (true, "Export as files (YAML, for Git)"),
        ] {
            let col = c.clone();
            items.push(
                menu_item(SharedString::from(format!("cm-export-{files}-{}", c.id)), p)
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.export(&col, files, cx)
                    }))
                    .into_any_element(),
            );
        }
        if c.kind == "collection" && self.can_edit() {
            let (rid, did, name) = (c.id.clone(), c.id.clone(), c.name.clone());
            items.push(menu_sep(p).into_any_element());
            items.push(
                menu_item(SharedString::from(format!("cm-rename-{}", c.id)), p)
                    .debug_selector(|| format!("cm-rename-{}", c.id))
                    .child("Rename…")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        let target = local_ws::NameTarget::RenameTeamCollection(rid.clone());
                        this.ask_local_name(target, window, cx)
                    }))
                    .into_any_element(),
            );
            items.push(
                menu_item(SharedString::from(format!("cm-delete-{}", c.id)), p)
                    .debug_selector(|| format!("cm-delete-{}", c.id))
                    .child("Delete")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.transfer.menu = None;
                        let (id, name) = (did.clone(), name.clone());
                        this.open_dialog(Dialog::DeleteCollection { id, name }, window, cx)
                    }))
                    .into_any_element(),
            );
        }
        div()
            .relative()
            .flex_none()
            .child(
                icon_btn(
                    SharedString::from(format!("cm-{}", c.id)),
                    IconName::Ellipsis,
                    22.,
                    p,
                )
                .debug_selector(|| match c.kind.as_str() {
                    crate::workspace::LOCAL_KIND => "local-collection-menu".to_string(),
                    _ => format!("cm-button-{}", c.id),
                })
                .when(!open, |d| {
                    d.invisible()
                        .group_hover(SharedString::from(format!("cg-{}", c.id)), |d| d.visible())
                })
                // Open: the pressed fill, as the web's ghost [data-state="open"].
                .when(open, |d| d.bg(p.hover).text_color(p.text))
                // Toggles from what was shown, so it agrees with the menu's
                // own close-on-outside-press, whichever runs first.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.menu = None;
                        this.transfer.menu = (!open).then(|| id.clone());
                        cx.notify();
                    }),
                ),
            )
            .when(open, |d| {
                d.child(style::side_menu_in_window(
                    22.,
                    side_menu(22., p)
                        .relative()
                        .top_0()
                        .font_weight(FontWeight::NORMAL)
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.transfer.menu = None;
                            cx.notify();
                        }))
                        .children(items),
                ))
            })
            .into_any_element()
    }

    // ----- the dialog -----

    pub(super) fn render_import(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        if let Some((done, lines)) = self.transfer.report.clone() {
            return dialog(620., p)
                .max_h(px(640.))
                .child(dialog_title("Import", p).child(self.close_button(p, cx)))
                .child(div().flex_none().child(done))
                .child(
                    div()
                        .flex_none()
                        .text_color(p.mute)
                        .child("Not carried over:"),
                )
                .child(
                    v_flex()
                        .id("import-left-out")
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .gap(px(6.))
                        .children(lines.into_iter().map(|l| div().flex_none().child(l))),
                )
                .into_any_element();
        }
        let t = &self.transfer;
        let kind = t.kind;
        let text = self.import_text(cx);
        let ready =
            !t.busy && (t.zip.is_some() && kind == ImportKind::Postman || !text.trim().is_empty());
        let switch = h_flex().child(
            h_flex()
                .p(px(2.))
                .gap(px(2.))
                .rounded(px(8.))
                .bg(p.raise)
                .border_1()
                .border_color(p.line)
                .children(
                    [
                        (ImportKind::Postman, "Collection"),
                        (ImportKind::Curl, "cURL command"),
                    ]
                    .map(|(k, label)| {
                        pill_tab(
                            SharedString::from(format!("imp-{label}")),
                            label,
                            None,
                            k == kind,
                            p,
                        )
                        .when(k == kind, |d| {
                            d.bg(p.hover).border_1().border_color(p.line2)
                        })
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.transfer.kind = k;
                                this.transfer.error = None;
                                // The other box may have had the focus, and is gone now.
                                this.transfer.focus_text(window, cx);
                                cx.notify();
                            },
                        ))
                    }),
                ),
        );
        let drop_text = match (&t.zip, &t.file_name) {
            (Some((name, _)), _) | (None, Some(name)) => name.clone(),
            _ => "Drop a Postman, Bruno or Insomnia collection here, or click to choose it".into(),
        };
        let (accent, line, hover) = (p.accent, p.line2, p.hover);
        let body = if kind == ImportKind::Postman {
            v_flex()
                .gap(px(12.))
                .child(
                    v_flex()
                        .id("import-drop")
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .px(px(16.))
                        .py(px(20.))
                        .rounded(px(10.))
                        .border_1()
                        .border_dashed()
                        .border_color(line)
                        .bg(p.raise)
                        .cursor_pointer()
                        .hover(move |d| d.border_color(accent))
                        .drag_over::<ExternalPaths>(move |d, _, _, _| d.border_color(accent).bg(hover))
                        .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                            if let Some(path) = paths.paths().first() {
                                this.take_file(&path.clone(), window, cx);
                            }
                        }))
                        .on_click(cx.listener(|this, _, _, cx| this.choose_file(cx)))
                        .child(icon(IconName::Inbox, 32., p.accent))
                        .child(div().text_center().text_color(p.text).child(drop_text))
                        .child(
                            div().text_center().text_size(fs_sm()).text_color(p.mute).child(
                                "Postman v2.0 or v2.1, Bruno export or OpenCollection, Insomnia YAML or JSON. For a folder of files (Bruno, or Requara’s Export as files), zip it first.",
                            ),
                        ),
                )
                .child(
                    div().h(px(112.)).flex_none().child(
                        field(Textarea::new(&t.postman))
                            .h_full()
                            .font_family(MONO)
                            .text_size(px(12.)),
                    ),
                )
        } else {
            v_flex().h(px(172.)).flex_none().child(
                field(Textarea::new(&t.curl))
                    .h_full()
                    .font_family(MONO)
                    .text_size(px(12.)),
            )
        };
        // Taller than the shared cap: the drop zone, the paste box and the footer all show.
        dialog(620., p)
            .max_h(px(640.))
            .child(dialog_title("Import", p).child(self.close_button(p, cx)))
            .child(switch)
            .child(body.flex_none())
            .when_some(t.error.clone(), |d, e| {
                d.child(
                    h_flex()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.err.opacity(0.4))
                        .bg(p.err.opacity(0.1))
                        .child(icon(IconName::CircleX, 14., p.err))
                        .child(div().flex_1().min_w_0().child(e)),
                )
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        btn("imp-cancel", Btn::Secondary, false, p)
                            .child("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                    )
                    .child(
                        if ready {
                            btn("imp-go", Btn::Primary, false, p)
                                .on_click(cx.listener(|this, _, _, cx| this.run_import(cx)))
                        } else {
                            btn_primary_disabled("imp-go", p.popover, p)
                        }
                        .child(if t.busy {
                            "Importing…"
                        } else {
                            "Import"
                        }),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: that brings GPUI's own `test` attribute.
    use super::{ImportKind, Picked, export_file_name, import_body, read_picked};
    use serde_json::json;

    #[test]
    fn file_names_match_the_web() {
        assert_eq!(
            export_file_name("Orders API", false),
            "orders-api.postman_collection.json"
        );
        assert_eq!(export_file_name("Orders API", true), "orders-api.zip");
        assert_eq!(export_file_name("  Ünïcode / v2 ", true), "n-code-v2.zip");
        assert_eq!(
            export_file_name("!!!", false),
            "untitled.postman_collection.json"
        );
    }

    #[test]
    fn postman_import_sends_the_json() {
        let b = import_body(ImportKind::Postman, "{\"info\":{}}", None, None).unwrap();
        assert_eq!(b["format"], "postman");
        assert_eq!(b["data"], "{\"info\":{}}");
        assert!(b["collectionId"].is_null());
    }

    #[test]
    fn a_zip_imports_as_files() {
        let b = import_body(ImportKind::Postman, "", Some("UEsDBA=="), None).unwrap();
        assert_eq!(b, json!({"format": "files", "data": "UEsDBA=="}));
    }

    #[test]
    fn curl_import_goes_into_the_collection() {
        let b = import_body(ImportKind::Curl, "curl https://x.test", None, Some("c1")).unwrap();
        assert_eq!(b["format"], "curl");
        assert_eq!(b["collectionId"], "c1");
    }

    #[test]
    fn nothing_to_import_sends_nothing() {
        assert!(import_body(ImportKind::Curl, "  \n", None, None).is_none());
        assert!(import_body(ImportKind::Postman, "", None, None).is_none());
    }

    #[test]
    fn picked_files_are_read_like_the_web() {
        let dir = tempfile::tempdir().unwrap();
        let json_path = dir.path().join("orders.postman_collection.json");
        std::fs::write(&json_path, "{\"item\":[]}").unwrap();
        assert_eq!(
            read_picked(&json_path).unwrap(),
            Picked::Json(
                "orders.postman_collection.json".into(),
                "{\"item\":[]}".into()
            )
        );
        let zip_path = dir.path().join("orders.zip");
        std::fs::write(&zip_path, [0x50, 0x4b, 0x03, 0x04]).unwrap();
        assert_eq!(
            read_picked(&zip_path).unwrap(),
            Picked::Zip("orders.zip".into(), "UEsDBA==".into())
        );
        let bin = dir.path().join("x.json");
        std::fs::write(&bin, [0xff, 0xfe, 0x00]).unwrap();
        assert!(read_picked(&bin).is_err());
        assert!(read_picked(&dir.path().join("missing.json")).is_err());
    }
}
