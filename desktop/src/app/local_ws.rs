//! The workspace on this computer (`crate::workspace`), as the screens use it
//! signed out: the sidebar shows its collections, the Environments page and
//! the environment picker its environments. Signed in, the organization's
//! server fills the same screens. The name dialog and the row menus here serve it too.
//!
//! Also new, rename and delete for local collections, folders, requests and
//! environments, and the rename of a team's collection.

use super::*;
use crate::workspace::Place;

/// What the name dialog names.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum NameTarget {
    NewCollection,
    NewFolder(String),
    RenameCollection(String),
    RenameFolder(String),
    RenameRequest(String),
    RenameEnvironment(String),
    /// One of the organization's collections, renamed on the server.
    RenameTeamCollection(String),
}

impl NameTarget {
    fn title(&self) -> &'static str {
        match self {
            NameTarget::NewCollection => "New collection",
            NameTarget::NewFolder(_) => "New folder",
            NameTarget::RenameCollection(_) | NameTarget::RenameTeamCollection(_) => {
                "Rename collection"
            }
            NameTarget::RenameFolder(_) => "Rename folder",
            NameTarget::RenameRequest(_) => "Rename request",
            NameTarget::RenameEnvironment(_) => "Rename environment",
        }
    }

    fn action(&self) -> &'static str {
        match self {
            NameTarget::NewCollection | NameTarget::NewFolder(_) => "Create",
            _ => "Rename",
        }
    }
}

pub(super) struct LocalUi {
    /// The name dialog, while it's open.
    pub naming: Option<NameTarget>,
    pub(super) name: Entity<InputState>,
    /// The open "…" menu of a local folder ("f-<id>") or request ("r-<id>").
    pub(super) menu: Option<String>,
    /// "Move to folder…": the request, the chosen place (`None`: the
    /// collection root), and whether the select's list is open.
    pub moving: Option<(String, Option<String>, bool)>,
    /// The Move dialog's Cancel, select and Move, in tab order.
    pub move_focus: [FocusHandle; 3],
}

impl LocalUi {
    pub fn new(
        subs: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<RequaraApp>,
    ) -> Self {
        let name = text_input("Name", "", subs, window, cx);
        subs.push(
            cx.subscribe_in(&name, window, |this, _, e: &InputEvent, window, cx| {
                if matches!(e, InputEvent::PressEnter { .. }) {
                    this.submit_local_name(window, cx);
                }
            }),
        );
        LocalUi {
            naming: None,
            name,
            menu: None,
            moving: None,
            move_focus: [
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
            ],
        }
    }
}

impl RequaraApp {
    /// Duplicate on a request: the copy takes what its tab shows, unsaved
    /// edits included (#583); the original and its tab stay as they are.
    pub(super) fn duplicate_local(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = self
            .editors
            .iter()
            .find(|e| e.origin == Origin::Local && e.id == id && e.is_dirty(cx))
            .map(|e| e.to_doc(cx));
        if let Some(copy) = self.ws_edit(cx, |w| w.duplicate_request(id, shown)) {
            self.view = View::Requests;
            self.open_local(&copy, window, cx);
        }
    }

    /// Signed out, the screens show the workspace on this computer.
    pub(super) fn refresh_local(&mut self) {
        if self.client.is_some() {
            return;
        }
        self.collections = Load::Ready(self.ws.api_collections());
        self.envs = Load::Ready(self.ws.api_environments());
        self.active_env = self.ws.selected_environment.clone();
    }

    /// Changes the local workspace and saves it; a failed save is shown.
    pub(super) fn ws_edit<T>(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut LocalWorkspace) -> anyhow::Result<T>,
    ) -> Option<T> {
        let r = self.ws.change(change);
        self.refresh_local();
        cx.notify();
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                self.toast_error(format!("Couldn't save on this computer: {e:#}"), cx);
                None
            }
        }
    }

    /// The collection and folder a local request's tab shows.
    pub(super) fn local_path(&self, id: &str) -> (String, String) {
        let (c, f) = self.ws.path_of(id);
        (c, if f.is_empty() { "Requests".into() } else { f })
    }

    /// The environment picker: signed out, the choice is kept on this computer.
    pub(super) fn choose_env(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.menu = None;
        if self.client.is_none() {
            self.ws_edit(cx, |w| {
                w.select_environment(id);
                Ok(())
            });
        } else {
            self.active_env = id;
        }
        cx.notify();
    }

    /// Screenshot mode: REQUARA_SHOT_DIALOG=local-menu:<key> opens a "…" menu
    /// (a collection id, `f-<folder id>` or `r-<request id>`; `first-collection`,
    /// `first-folder`, `first-request` pick the first one), and
    /// local-name:<target> the name dialog (`new-collection`,
    /// `rename-collection`, `new-folder`, `rename-folder`, `rename-request`,
    /// `rename-environment`, each optionally `:<id>`; without an id, the first).
    #[cfg(feature = "screenshot")]
    pub(super) fn shot_local(&mut self, d: &str, window: &mut Window, cx: &mut Context<Self>) {
        let first_c = self.ws.collections.first().map(|c| c.id.clone());
        let first_f = self
            .ws
            .collections
            .iter()
            .flat_map(|c| c.folders.iter())
            .next()
            .map(|f| f.id.clone());
        let first_r = self.ws.requests().next().map(|r| r.id.clone());
        let first_e = self.ws.environments.first().map(|e| e.id.clone());
        if let Some(key) = d.strip_prefix("local-menu:") {
            match key {
                "first-collection" => self.transfer.menu = first_c,
                "first-folder" => self.local.menu = first_f.map(|f| format!("f-{f}")),
                "first-request" => self.local.menu = first_r.map(|r| format!("r-{r}")),
                k if k.starts_with("f-") || k.starts_with("r-") => {
                    self.local.menu = Some(k.to_string())
                }
                k => self.transfer.menu = Some(k.to_string()),
            }
            cx.notify();
        } else if let Some(rest) = d.strip_prefix("local-name:") {
            let (what, id) = match rest.split_once(':') {
                Some((w, i)) => (w, Some(i.to_string())),
                None => (rest, None),
            };
            let target = match what {
                "new-collection" => Some(NameTarget::NewCollection),
                "new-folder" => id.or(first_c).map(NameTarget::NewFolder),
                "rename-collection" => id.or(first_c).map(NameTarget::RenameCollection),
                "rename-folder" => id.or(first_f).map(NameTarget::RenameFolder),
                "rename-request" => id.or(first_r).map(NameTarget::RenameRequest),
                "rename-environment" => id.or(first_e).map(NameTarget::RenameEnvironment),
                _ => None,
            };
            if let Some(t) = target {
                self.ask_local_name(t, window, cx);
            }
        }
    }

    // ----- the name dialog -----

    pub(super) fn ask_local_name(
        &mut self,
        target: NameTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = match &target {
            NameTarget::RenameCollection(id) => self
                .ws
                .collections
                .iter()
                .find(|c| &c.id == id)
                .map(|c| c.name.clone()),
            NameTarget::RenameFolder(id) => self
                .ws
                .collections
                .iter()
                .flat_map(|c| &c.folders)
                .find(|f| &f.id == id)
                .map(|f| f.name.clone()),
            NameTarget::RenameRequest(id) => self.ws.request(id).map(|r| r.name.clone()),
            NameTarget::RenameEnvironment(id) => self
                .ws
                .environments
                .iter()
                .find(|e| &e.id == id)
                .map(|e| e.name.clone()),
            NameTarget::RenameTeamCollection(id) => self
                .collections
                .ready()
                .and_then(|all| all.iter().find(|c| &c.id == id))
                .map(|c| c.name.clone()),
            _ => None,
        };
        // The team's rename says here when the server refuses.
        self.versions = Default::default();
        self.menu = None;
        self.transfer.menu = None;
        self.local.menu = None;
        self.local.name.update(cx, |s, cx| {
            s.set_value(current.unwrap_or_default(), window, cx);
            s.focus(window, cx);
        });
        self.local.naming = Some(target);
        cx.notify();
    }

    pub(super) fn submit_local_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.local.name.read(cx).value().trim().to_string();
        let Some(target) = self.local.naming.clone() else {
            return;
        };
        if name.is_empty() {
            return;
        }
        // The server is asked first: the dialog stays until it has answered.
        if let NameTarget::RenameTeamCollection(id) = target {
            self.rename_team_collection(id, name, cx);
            return;
        }
        self.local.naming = None;
        let n = name.clone();
        match target {
            NameTarget::RenameTeamCollection(_) => unreachable!("sent to the server above"),
            NameTarget::NewCollection => {
                self.ws_edit(cx, |w| Ok(w.create_collection(&n)));
            }
            NameTarget::NewFolder(c) => {
                self.ws_edit(cx, |w| w.create_folder(&c, &n));
            }
            NameTarget::RenameCollection(id) => {
                self.ws_edit(cx, |w| w.rename_collection(&id, &n));
            }
            NameTarget::RenameFolder(id) => {
                self.ws_edit(cx, |w| w.rename_folder(&id, &n));
            }
            NameTarget::RenameEnvironment(id) => {
                self.ws_edit(cx, |w| w.rename_environment(&id, &n));
            }
            NameTarget::RenameRequest(id) => {
                let i = id.clone();
                self.ws_edit(cx, |w| w.rename_request(&i, &n));
                // An open tab takes the new name too.
                // The rename is saved, so it isn't an edit in the tab.
                if let Some(e) = self
                    .editors
                    .iter_mut()
                    .find(|e| e.origin == Origin::Local && e.id == id)
                {
                    e.name.update(cx, |s, cx| s.set_value(name, window, cx));
                    e.doc.name = n.clone();
                }
            }
        }
        cx.notify();
    }

    fn rename_team_collection(&mut self, id: String, name: String, cx: &mut Context<Self>) {
        if self.versions.busy {
            return;
        }
        self.versions.busy = true;
        self.versions.note = None;
        let (collection, new) = (id.clone(), name.clone());
        self.fetch_then(
            cx,
            move |c| c.rename_collection(&collection, &new),
            move |this, r, cx| {
                this.versions.busy = false;
                match r {
                    Ok(()) => {
                        let target = NameTarget::RenameTeamCollection(id.clone());
                        if this.local.naming == Some(target) {
                            this.close_dialog(cx);
                        }
                        // The crumbs of its open tabs take the new name.
                        let requests = this.team_collection_requests(&id);
                        for e in &mut this.editors {
                            if e.origin == Origin::Team && requests.contains(&e.id) {
                                e.api = name.clone();
                            }
                        }
                        this.reload_collections(cx);
                    }
                    Err(e) => this.versions.note = Some(format!("Couldn't rename: {e}")),
                }
            },
        );
        cx.notify();
    }

    pub(super) fn render_local_name(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let Some(target) = self.local.naming.clone() else {
            return div().into_any_element();
        };
        dialog(420., p)
            .child(dialog_title(target.title(), p).child(self.close_button(p, cx)))
            .child(field(Input::new(&self.local.name)))
            .children(
                self.versions
                    .note
                    .clone()
                    .map(|e| div().text_sm().text_color(p.err).child(e)),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        btn("local-name-cancel", Btn::Secondary, false, p)
                            .child("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                    )
                    .child(
                        btn("local-name-save", Btn::Primary, false, p)
                            .debug_selector(|| "local-name-save".to_string())
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(target.action())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_local_name(window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    // ----- moving a request -----

    fn submit_move(&mut self, cx: &mut Context<Self>) {
        let Some((id, to, _)) = self.local.moving.take() else {
            return;
        };
        if self
            .ws_edit(cx, |w| w.move_request(&id, to.as_deref()))
            .is_some()
        {
            // The tab's crumb shows the new folder.
            let (api, folder) = self.local_path(&id);
            if let Some(e) = self
                .editors
                .iter_mut()
                .find(|e| e.origin == Origin::Local && e.id == id)
            {
                e.api = api;
                e.folder = folder;
            }
        }
        cx.notify();
    }

    /// The places a request can move to in its collection: the top (named
    /// "Requests", as the tree and the crumb name it) and each folder.
    fn move_options(&self, id: &str) -> Vec<(Option<String>, String)> {
        let Some(place) = self.ws.place_of(id) else {
            return vec![];
        };
        let mut out = vec![(None, "Requests".to_string())];
        if let Some(c) = self
            .ws
            .collections
            .iter()
            .find(|c| c.id == place.collection)
        {
            out.extend(
                c.folders
                    .iter()
                    .map(|f| (Some(f.id.clone()), f.name.clone())),
            );
        }
        out
    }

    /// The select's arrows pick the place above or below. Enter and Space
    /// come as a click (GPUI clicks a focused element on their key-up).
    fn move_select_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some((id, to, open)) = self.local.moving.clone() else {
            return false;
        };
        let options = self.move_options(&id);
        let at = options.iter().position(|(f, _)| *f == to).unwrap_or(0);
        let pick = |i: usize| options.get(i).map(|(f, _)| f.clone());
        let (to, open) = match key {
            "down" => (
                pick((at + 1).min(options.len().saturating_sub(1))).unwrap_or(to),
                open,
            ),
            "up" => (pick(at.saturating_sub(1)).unwrap_or(to), open),
            _ => return false,
        };
        self.local.moving = Some((id, to, open));
        cx.notify();
        true
    }

    /// Esc with the select's list open closes the list, not the dialog.
    pub(super) fn move_list_escape(&mut self, cx: &mut Context<Self>) -> bool {
        match self.local.moving.as_mut() {
            Some(m) if m.2 => {
                m.2 = false;
                cx.notify();
                true
            }
            _ => false,
        }
    }

    /// "Move to folder…": one select with the request's collection's places,
    /// in the name dialog's style; Cancel, the select and Move take the focus.
    pub(super) fn render_move(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let Some((id, to, open)) = self.local.moving.clone() else {
            return div().into_any_element();
        };
        let Some(place) = self.ws.place_of(&id) else {
            return div().into_any_element();
        };
        let options = self.move_options(&id);
        let label = options
            .iter()
            .find(|(f, _)| *f == to)
            .map(|(_, n)| n.clone())
            .unwrap_or_default();
        let unchanged = to == place.folder;
        let [f_cancel, f_select, f_move] = self.local.move_focus.clone();
        // The name input's look (the web's .rq-select): 30 tall, radius 7.
        let select = focus_ring(
            h_flex()
                .id("move-select")
                .h(px(30.))
                .px(px(10.))
                .justify_between()
                .rounded(px(7.))
                .border_1()
                .border_color(p.line2)
                .bg(p.raise)
                .cursor_pointer()
                .role(Role::ComboBox)
                .aria_label("Folder")
                .child(div().truncate().child(label))
                .child(icon(IconName::ChevronDown, 14., p.mute)),
            &f_select,
            p.popover,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            if let Some(m) = this.local.moving.as_mut() {
                m.2 = !m.2;
            }
            cx.notify();
        }))
        .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
            if this.move_select_key(e.keystroke.key.as_str(), cx) {
                cx.stop_propagation();
            }
        }));
        let list = open.then(|| {
            menu(p)
                .top(px(30. + MENU_GAP))
                .left_0()
                .right_0()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    if let Some(m) = this.local.moving.as_mut() {
                        m.2 = false;
                    }
                    cx.notify();
                }))
                .children(options.into_iter().enumerate().map(|(i, (f, n))| {
                    let chosen = f == to;
                    menu_item(SharedString::from(format!("move-opt-{i}")), p)
                        .justify_between()
                        .child(div().truncate().child(n))
                        .when(chosen, |d| d.child(icon(IconName::Check, 14., p.accent)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(m) = this.local.moving.as_mut() {
                                m.1 = f.clone();
                                m.2 = false;
                            }
                            cx.notify();
                        }))
                }))
        });
        let cancel = focus_ring(
            btn("move-cancel", Btn::Secondary, false, p).role(Role::Button),
            &f_cancel,
            p.popover,
        )
        .child("Cancel")
        .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)));
        let go = if unchanged {
            // Nothing to do while the request's own place is chosen.
            let b = btn_primary_disabled("move-go", p.popover, p);
            focus_ring(
                b.font_weight(FontWeight::SEMIBOLD)
                    .role(Role::Button)
                    .child("Move"),
                &f_move,
                p.popover,
            )
        } else {
            let b = btn("move-go", Btn::Primary, false, p);
            focus_ring(
                b.font_weight(FontWeight::SEMIBOLD)
                    .role(Role::Button)
                    .child("Move"),
                &f_move,
                p.popover,
            )
            .on_click(cx.listener(|this, _, _, cx| this.submit_move(cx)))
        };
        dialog(420., p)
            .child(dialog_title("Move request", p).child(self.close_button(p, cx)))
            .child(div().relative().child(select).children(list.map(deferred)))
            .child(h_flex().justify_end().gap(px(8.)).child(cancel).child(go))
            .into_any_element()
    }

    // ----- deleting -----

    /// Tabs of local requests that are gone close, unsaved edits and all.
    pub(super) fn close_missing_tabs(&mut self, cx: &mut Context<Self>) {
        let gone: Vec<String> = self
            .editors
            .iter()
            .filter(|e| e.origin == Origin::Local && self.ws.request(&e.id).is_none())
            .map(|e| e.id.clone())
            .collect();
        for id in gone {
            self.close_tab(&id, true, cx);
        }
    }

    /// After a move to the organization: closes the tabs of the requests that left this
    /// computer. One with unsaved edits stays open, so they aren't lost.
    pub(super) fn close_moved_tabs(&mut self, cx: &mut Context<Self>) {
        let gone: Vec<String> = self
            .editors
            .iter()
            .filter(|e| e.origin == Origin::Local && self.ws.request(&e.id).is_none())
            .filter(|e| !e.is_dirty(cx))
            .map(|e| e.id.clone())
            .collect();
        for id in gone {
            self.close_tab(&id, true, cx);
        }
    }

    pub(super) fn delete_local_thing(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut LocalWorkspace),
    ) {
        self.transfer.menu = None;
        self.local.menu = None;
        self.ws_edit(cx, |w| {
            f(w);
            Ok(())
        });
        self.close_missing_tabs(cx);
    }

    // ----- menus -----

    /// The collection menu's entries for a collection on this computer.
    pub(super) fn local_collection_items(
        &self,
        c: &Collection,
        p: &Pal,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let id = c.id.clone();
        let item = |key: &str, label: &'static str| {
            menu_item(SharedString::from(format!("cm-{key}-{id}")), p).child(label)
        };
        let (a, b, r, d) = (id.clone(), id.clone(), id.clone(), id.clone());
        let w = id.clone();
        vec![
            item("new-request", "Add request")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.transfer.menu = None;
                    this.view = View::Requests;
                    let place = Place {
                        collection: a.clone(),
                        folder: None,
                    };
                    this.new_local_in(Some(place), window, cx)
                }))
                .into_any_element(),
            item("new-websocket", "Add WebSocket request")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.transfer.menu = None;
                    this.view = View::Requests;
                    let place = Place {
                        collection: w.clone(),
                        folder: None,
                    };
                    this.add_local(RequestDoc::new_websocket(), Some(place), window, cx)
                }))
                .into_any_element(),
            item("new-folder", "New folder")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.ask_local_name(NameTarget::NewFolder(b.clone()), window, cx)
                }))
                .into_any_element(),
            menu_sep(p).into_any_element(),
            item("rename", "Rename…")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.ask_local_name(NameTarget::RenameCollection(r.clone()), window, cx)
                }))
                .into_any_element(),
            item("delete", "Delete")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let id = d.clone();
                    this.delete_local_thing(cx, move |w| w.delete_collection(&id))
                }))
                .into_any_element(),
        ]
    }

    /// The "…" button and menu on a local folder row.
    pub(super) fn local_folder_menu(
        &self,
        collection: &str,
        folder: &str,
        p: &Pal,
        cx: &Context<Self>,
    ) -> AnyElement {
        let key = format!("f-{folder}");
        let (c, f) = (collection.to_string(), folder.to_string());
        let (r, d) = (f.clone(), f.clone());
        let ws_place = Place {
            collection: c.clone(),
            folder: Some(f.clone()),
        };
        let items = vec![
            menu_item(SharedString::from(format!("fm-new-{f}")), p)
                .child("New request")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.local.menu = None;
                    this.view = View::Requests;
                    let place = Place {
                        collection: c.clone(),
                        folder: Some(f.clone()),
                    };
                    this.new_local_in(Some(place), window, cx)
                }))
                .into_any_element(),
            menu_item(SharedString::from(format!("fm-new-ws-{r}")), p)
                .child("New WebSocket request")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.local.menu = None;
                    this.view = View::Requests;
                    let place = Some(ws_place.clone());
                    this.add_local(RequestDoc::new_websocket(), place, window, cx)
                }))
                .into_any_element(),
            menu_sep(p).into_any_element(),
            menu_item(SharedString::from(format!("fm-rename-{r}")), p)
                .child("Rename…")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.ask_local_name(NameTarget::RenameFolder(r.clone()), window, cx)
                }))
                .into_any_element(),
            menu_item(SharedString::from(format!("fm-delete-{d}")), p)
                .child("Delete")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let id = d.clone();
                    this.delete_local_thing(cx, move |w| w.delete_folder(&id))
                }))
                .into_any_element(),
        ];
        self.row_menu(key, format!("fg-{folder}"), items, p, cx)
    }

    /// The "…" button and menu on a local request row.
    pub(super) fn local_request_menu(&self, id: &str, p: &Pal, cx: &Context<Self>) -> AnyElement {
        let (r, d) = (id.to_string(), id.to_string());
        let (dup, mv) = (id.to_string(), id.to_string());
        let items = vec![
            menu_item(SharedString::from(format!("rm-duplicate-{id}")), p)
                .child("Duplicate")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.local.menu = None;
                    this.duplicate_local(&dup, window, cx);
                }))
                .into_any_element(),
            menu_item(SharedString::from(format!("rm-move-{id}")), p)
                .child("Move to folder…")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.local.menu = None;
                    this.menu = None;
                    let at = this.ws.place_of(&mv).and_then(|p| p.folder);
                    this.local.moving = Some((mv.clone(), at, false));
                    // Cancel first, as the #541 dialogs.
                    this.local.move_focus[0].focus(window, cx);
                    cx.notify();
                }))
                .into_any_element(),
            menu_sep(p).into_any_element(),
            menu_item(SharedString::from(format!("rm-rename-{id}")), p)
                .child("Rename…")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.ask_local_name(NameTarget::RenameRequest(r.clone()), window, cx)
                }))
                .into_any_element(),
            menu_item(SharedString::from(format!("rm-delete-{id}")), p)
                .child("Delete")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let id = d.clone();
                    this.delete_local_thing(cx, move |w| w.delete_request(&id))
                }))
                .into_any_element(),
        ];
        self.row_menu(format!("r-{id}"), format!("rg-{id}"), items, p, cx)
    }

    /// The "…" button and menu on an organization's request row.
    pub(super) fn team_request_menu(
        &self,
        id: &str,
        name: &str,
        p: &Pal,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (request, title) = (id.to_string(), name.to_string());
        let delete = menu_item(SharedString::from(format!("tm-delete-{id}")), p)
            .debug_selector(|| format!("tm-delete-{id}"))
            .child("Delete")
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.ask_delete_request(request.clone(), title.clone(), window, cx)
            }))
            .into_any_element();
        let (key, group) = (format!("t-{id}"), format!("rg-{id}"));
        let open = self.local.menu.as_deref() == Some(key.as_str());
        let bg = p.frame.blend(p.sel_chrome);
        // Laid over the row's end, so the name keeps the full width while the button is hidden.
        h_flex()
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(4.))
            .rounded(px(6.))
            .when(open, |d| d.bg(bg))
            .group_hover(SharedString::from(group.clone()), move |d| d.bg(bg))
            .child(self.row_menu(key, group, vec![delete], p, cx))
            .into_any_element()
    }

    /// A "…" button shown on hover of `group`, as the collection rows have.
    fn row_menu(
        &self,
        key: String,
        group: String,
        items: Vec<AnyElement>,
        p: &Pal,
        cx: &Context<Self>,
    ) -> AnyElement {
        let open = self.local.menu.as_deref() == Some(key.as_str());
        let k = key.clone();
        div()
            .relative()
            .flex_none()
            .child(
                icon_btn(
                    SharedString::from(format!("lm-{key}")),
                    IconName::Ellipsis,
                    22.,
                    p,
                )
                .when(!open, |d| {
                    d.invisible()
                        .group_hover(SharedString::from(group), |d| d.visible())
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.menu = None;
                        this.transfer.menu = None;
                        this.local.menu = (!open).then(|| k.clone());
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
                            this.local.menu = None;
                            cx.notify();
                        }))
                        .children(items),
                ))
            })
            .into_any_element()
    }

    /// Rename and Delete beside an environment's Save, signed out.
    pub(super) fn local_env_actions(&self, id: &str, cx: &Context<Self>) -> AnyElement {
        let p = pal(cx);
        let (r, d) = (id.to_string(), id.to_string());
        h_flex()
            .gap(px(8.))
            .child(
                btn("env-rename", Btn::Secondary, false, &p)
                    .child("Rename")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_local_name(NameTarget::RenameEnvironment(r.clone()), window, cx)
                    })),
            )
            .child(
                btn("env-delete", Btn::Secondary, false, &p)
                    .child("Delete")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = d.clone();
                        this.ws_edit(cx, |w| {
                            w.delete_environment(&id);
                            Ok(())
                        });
                        this.pages.forget_env();
                        this.load_page(View::Environments, cx);
                    })),
            )
            .into_any_element()
    }
}
