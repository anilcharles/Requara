//! Version history of the organization's saved requests and environments (the web's Versions
//! drawer and Recently deleted): what each save changed, going back to a version, and bringing
//! back what was deleted.

use super::extras::short_time;
use super::pages::mock_dialog;
use super::style::*;
use super::*;
use crate::api::{DeletedItem, FieldChange, Version};

pub(super) struct VersionsUi {
    pub list: Load<Vec<Version>>,
    pub deleted: Load<Vec<DeletedItem>>,
    /// Days the admin keeps both; 0 is for good, None until the server said it.
    pub days: Option<i64>,
    /// The version whose changes are shown.
    shown: Option<String>,
    /// The version a second click restores.
    confirm: Option<String>,
    /// What the last restore did, or why it failed.
    pub(super) note: Option<String>,
    pub(super) busy: bool,
}

impl Default for VersionsUi {
    fn default() -> Self {
        VersionsUi {
            list: Load::Idle,
            deleted: Load::Idle,
            days: None,
            shown: None,
            confirm: None,
            note: None,
            busy: false,
        }
    }
}

/// The names of fields as a list in a sentence: "URL, headers and body".
fn sentence_list(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// What a version did, as the web says it after the name of who did it.
pub(super) fn summary(v: &Version) -> String {
    if v.action == "original" {
        return "Before the first saved change".into();
    }
    let fields: Vec<String> = v.changes.iter().map(|c| c.field.clone()).collect();
    let fields = sentence_list(&fields);
    if v.action == "script" {
        return if fields.is_empty() {
            "Changed by a script".into()
        } else {
            format!("Changed by a script: {fields}")
        };
    }
    let what = match (v.action.as_str(), fields.is_empty()) {
        ("restored", true) => "Restored an earlier version".to_string(),
        ("restored", false) => format!("Restored an earlier version: {fields}"),
        (_, false) => format!("Changed the {fields}"),
        (_, true) if v.secrets_changed => "Changed a secret value".into(),
        _ => "Saved".into(),
    };
    if v.author.is_empty() {
        what
    } else {
        let mut chars = what.chars();
        let first = chars.next().map(|c| c.to_ascii_lowercase()).unwrap_or(' ');
        format!("{} {first}{}", v.author, chars.as_str())
    }
}

fn kept(days: i64) -> String {
    match days {
        0 => "Kept for good.".into(),
        1 => "Kept for 1 day.".into(),
        n => format!("Kept for {n} days."),
    }
}

fn missing_note(missing: &[String]) -> Option<String> {
    (!missing.is_empty()).then(|| {
        format!(
            "Secret values are not kept in history. Enter them again in: {}.",
            sentence_list(missing)
        )
    })
}

fn change_block(c: &FieldChange, p: &Pal) -> Div {
    let side = |sign: &str, text: &str| {
        h_flex()
            .items_start()
            .gap(px(8.))
            .p(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(p.line)
            .font_family(MONO)
            .text_size(fs_sm())
            .child(div().flex_none().text_color(p.mute).child(sign.to_string()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(if text.is_empty() { "(empty)" } else { text }.to_string()),
            )
    };
    v_flex()
        .gap(px(4.))
        .child(
            div()
                .text_size(fs_sm())
                .font_weight(FontWeight::SEMIBOLD)
                .child(heading(&c.field)),
        )
        .child(side("−", &c.before))
        .child(side("+", &c.after).bg(p.hover))
}

/// A field's name as a heading, as the web writes it.
fn heading(field: &str) -> String {
    let mut c = field.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

impl RequaraApp {
    /// Viewers look at history and restore nothing.
    fn may_restore(&self) -> bool {
        self.me.ready().is_some_and(|(me, _)| me.can_edit)
    }

    pub(super) fn load_versions(&mut self, id: String, env: bool, cx: &mut Context<Self>) {
        self.versions = VersionsUi {
            list: Load::Loading,
            ..Default::default()
        };
        self.fetch(
            cx,
            move |c| {
                if env {
                    c.environment_versions(&id)
                } else {
                    c.versions(&id)
                }
            },
            |this, r| {
                this.versions.list = match r {
                    Ok(v) => {
                        this.versions.days = Some(v.retention_days);
                        Load::Ready(v.versions)
                    }
                    Err(e) => Load::Failed(e),
                };
            },
        );
    }

    pub(super) fn load_deleted(&mut self, cx: &mut Context<Self>) {
        self.versions = VersionsUi {
            deleted: Load::Loading,
            ..Default::default()
        };
        self.fetch(
            cx,
            |c| c.deleted(),
            |this, r| {
                this.versions.deleted = match r {
                    Ok(v) => {
                        this.versions.days = Some(v.retention_days);
                        Load::Ready(v.items)
                    }
                    Err(e) => Load::Failed(e),
                };
            },
        );
    }

    fn restore_version(&mut self, request: String, version: String, cx: &mut Context<Self>) {
        if self.versions.busy {
            return;
        }
        self.versions.busy = true;
        self.versions.note = None;
        let id = request.clone();
        self.fetch(
            cx,
            move |c| c.restore_version(&id, &version),
            move |this, r| {
                this.versions.busy = false;
                this.versions.confirm = None;
                match r {
                    Ok(restored) => {
                        this.versions.note = Some(
                            missing_note(&restored.missing).unwrap_or_else(|| "Restored.".into()),
                        );
                        // The open tab is read again from what was restored; unsaved edits go.
                        if let Some(i) = this.editors.iter().position(|e| e.id == request) {
                            let e = this.editors.remove(i);
                            if this.active >= i && this.active > 0 {
                                this.active -= 1;
                            }
                            this.pending_open.push((restored.request, e.api, e.folder));
                        }
                        this.transfer.reload = true;
                        this.versions.shown = None;
                        this.versions.list = Load::Idle;
                    }
                    Err(e) => this.versions.note = Some(format!("Couldn't restore: {e}")),
                }
            },
        );
        cx.notify();
    }

    fn restore_environment_version(
        &mut self,
        env: String,
        version: String,
        cx: &mut Context<Self>,
    ) {
        if self.versions.busy {
            return;
        }
        self.versions.busy = true;
        self.versions.note = None;
        let id = env.clone();
        self.fetch_then(
            cx,
            move |c| c.restore_environment_version(&id, &version),
            move |this, r, cx| {
                this.versions.busy = false;
                this.versions.confirm = None;
                match r {
                    Ok(restored) => {
                        this.versions.note = Some(
                            missing_note(&restored.missing).unwrap_or_else(|| "Restored.".into()),
                        );
                        this.versions.shown = None;
                        this.versions.list = Load::Idle;
                        this.reload_environment_list(cx);
                        // The variables are read again; unsaved edits go.
                        this.select_env(env.clone(), cx);
                    }
                    Err(e) => this.versions.note = Some(format!("Couldn't restore: {e}")),
                }
            },
        );
        cx.notify();
    }

    fn restore_deleted(&mut self, item: DeletedItem, cx: &mut Context<Self>) {
        if self.versions.busy {
            return;
        }
        self.versions.busy = true;
        self.versions.note = None;
        let id = item.id.clone();
        self.fetch_then(
            cx,
            move |c| c.restore_deleted(&id),
            move |this, r, cx| {
                this.versions.busy = false;
                match r {
                    Ok(back) => {
                        let mut note = format!("{} is back.", item.name);
                        if let Some(more) = missing_note(&back.missing) {
                            note = format!("{note} {more}");
                        }
                        this.versions.note = Some(note);
                        if let Load::Ready(items) = &mut this.versions.deleted {
                            items.retain(|i| i.id != item.id);
                        }
                        if item.kind == "environment" {
                            this.reload_environment_list(cx);
                        } else {
                            this.transfer.reload = true;
                        }
                    }
                    Err(e) => this.versions.note = Some(format!("Couldn't restore: {e}")),
                }
            },
        );
        cx.notify();
    }

    pub(super) fn ask_delete_request(
        &mut self,
        id: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.local.menu = None;
        self.open_dialog(Dialog::DeleteRequest { id, name }, window, cx);
    }

    fn delete_team_request(&mut self, id: String, cx: &mut Context<Self>) {
        if self.versions.busy {
            return;
        }
        self.versions.busy = true;
        self.versions.note = None;
        let request = id.clone();
        self.fetch_then(
            cx,
            move |c| c.delete_request(&request),
            move |this, r, cx| {
                this.versions.busy = false;
                match r {
                    Ok(()) => {
                        if matches!(&this.dialog, Some(Dialog::DeleteRequest { id: open, .. }) if *open == id)
                        {
                            this.close_dialog(cx);
                        }
                        // Unsaved edits go with it.
                        this.close_tab(&id, true, cx);
                        this.reload_collections(cx);
                    }
                    Err(e) => this.versions.note = Some(format!("Couldn't delete: {e}")),
                }
            },
        );
        cx.notify();
    }

    fn delete_team_collection(&mut self, id: String, cx: &mut Context<Self>) {
        if self.versions.busy {
            return;
        }
        self.versions.busy = true;
        self.versions.note = None;
        let collection = id.clone();
        self.fetch_then(
            cx,
            move |c| c.delete_collection(&collection),
            move |this, r, cx| {
                this.versions.busy = false;
                match r {
                    Ok(()) => {
                        if matches!(&this.dialog, Some(Dialog::DeleteCollection { id: open, .. }) if *open == id)
                        {
                            this.close_dialog(cx);
                        }
                        // The tabs of its requests close, unsaved edits and all.
                        for request in this.team_collection_requests(&id) {
                            this.close_tab(&request, true, cx);
                        }
                        this.reload_collections(cx);
                    }
                    Err(e) => this.versions.note = Some(format!("Couldn't delete: {e}")),
                }
            },
        );
        cx.notify();
    }

    /// The ids of the requests in one of the organization's collections, as listed.
    pub(super) fn team_collection_requests(&self, id: &str) -> Vec<String> {
        (self.collections.ready().into_iter().flatten())
            .filter(|c| c.id == id)
            .flat_map(|c| &c.folders)
            .flat_map(|f| &f.requests)
            .map(|r| r.id.clone())
            .collect()
    }

    /// Asks before a request is deleted, in the web's words.
    pub(super) fn render_delete_request(
        &self,
        id: &str,
        name: &str,
        p: &Pal,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = id.to_string();
        self.confirm_delete(
            name,
            "Its saved examples are deleted too. You can bring it back from Recently deleted; secret values typed into it are not kept.",
            ["request-delete-cancel", "request-delete-ok"],
            move |this, cx| this.delete_team_request(id.clone(), cx),
            p,
            cx,
        )
    }

    /// Asks before a collection is deleted, in the web's words.
    pub(super) fn render_delete_collection(
        &self,
        id: &str,
        name: &str,
        p: &Pal,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = id.to_string();
        self.confirm_delete(
            name,
            "Its requests, examples and settings are deleted too. You can bring it back from Recently deleted; secret values typed into it are not kept.",
            ["collection-delete-cancel", "collection-delete-ok"],
            move |this, cx| this.delete_team_collection(id.clone(), cx),
            p,
            cx,
        )
    }

    /// "Delete {name}?" with Cancel and Delete; `ids` names those two.
    fn confirm_delete(
        &self,
        name: &str,
        what: &'static str,
        [cancel, ok]: [&'static str; 2],
        delete: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        p: &Pal,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        mock_dialog(p)
            .gap(px(14.))
            .child(self.mock_dialog_title(format!("Delete {name}?"), p, cx))
            .child(
                div()
                    .text_sm()
                    .line_height(px(18.85))
                    .text_color(p.mute)
                    .child(what),
            )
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
                    .mt(px(4.))
                    .child(
                        Button::new(cancel)
                            .outline()
                            .h(px(28.))
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                    )
                    .child(
                        div().debug_selector(move || ok.to_string()).child(
                            Button::new(ok)
                                .danger()
                                .h(px(28.))
                                .label("Delete")
                                .disabled(self.versions.busy)
                                .on_click(cx.listener(move |this, _, _, cx| delete(this, cx))),
                        ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_versions(
        &mut self,
        id: &str,
        env: bool,
        p: &Pal,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // A restore empties the list: it is read again, with the new version on top.
        if matches!(self.versions.list, Load::Idle) && !self.versions.busy {
            let (note, id) = (self.versions.note.take(), id.to_string());
            self.load_versions(id, env, cx);
            self.versions.note = note;
        }
        let dirty = if env {
            self.env_edited(cx)
        } else {
            self.editors.iter().any(|e| e.id == id && e.is_dirty(cx))
        };
        let can_edit = self.may_restore();
        let body: AnyElement = match &self.versions.list {
            Load::Ready(list) if list.is_empty() => div()
                .text_color(p.mute)
                .child(format!(
                    "No earlier versions yet. Each save that changes this {} is kept here.",
                    if env { "environment" } else { "request" }
                ))
                .into_any_element(),
            Load::Ready(list) => v_flex()
                .children(list.iter().enumerate().map(|(i, v)| {
                    let open = self.versions.shown.as_deref() == Some(v.id.as_str());
                    let confirm = self.versions.confirm.as_deref() == Some(v.id.as_str());
                    let (show_id, restore_id, request) =
                        (v.id.clone(), v.id.clone(), id.to_string());
                    let mut when = short_time(&v.created_at);
                    if i == 0 {
                        when.push_str(" · Current");
                    }
                    if v.secrets_changed && !v.changes.is_empty() {
                        when.push_str(" · A secret value changed too");
                    }
                    v_flex()
                        .py(px(10.))
                        .gap(px(8.))
                        .border_b_1()
                        .border_color(p.line)
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .child(div().child(summary(v)))
                                        .child(
                                            div().text_size(fs_sm()).text_color(p.mute).child(when),
                                        ),
                                )
                                .when(!v.changes.is_empty(), |d| {
                                    d.child(
                                        btn(
                                            SharedString::from(format!("version-show-{i}")),
                                            Btn::Ghost,
                                            false,
                                            p,
                                        )
                                        .child(if open { "Hide changes" } else { "Show changes" })
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.versions.shown =
                                                    (!open).then(|| show_id.clone());
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                })
                                .when(i > 0 && can_edit, |d| {
                                    d.child(
                                        btn(
                                            SharedString::from(format!("version-restore-{i}")),
                                            Btn::Secondary,
                                            false,
                                            p,
                                        )
                                        .debug_selector(move || format!("version-restore-{i}"))
                                        .child(match (confirm, dirty) {
                                            (false, _) => "Restore",
                                            (true, false) => "Restore for everyone",
                                            (true, true) => "Drop my edits and restore",
                                        })
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if confirm {
                                                    let (id, version) =
                                                        (request.clone(), restore_id.clone());
                                                    if env {
                                                        this.restore_environment_version(
                                                            id, version, cx,
                                                        );
                                                    } else {
                                                        this.restore_version(id, version, cx);
                                                    }
                                                } else {
                                                    this.versions.confirm =
                                                        Some(restore_id.clone());
                                                    cx.notify();
                                                }
                                            }),
                                        ),
                                    )
                                }),
                        )
                        .when(confirm, |d| {
                            d.child(div().text_size(fs_sm()).text_color(p.dim).child(if env {
                                "Secret values stay as they are now, and secrets added since stay."
                            } else {
                                "Secret values stay as they are now."
                            }))
                        })
                        .when(open, |d| {
                            d.children(v.changes.iter().map(|c| change_block(c, p)))
                        })
                }))
                .into_any_element(),
            Load::Failed(e) => load_error(
                "versions-load-error",
                "Couldn't load the versions",
                e.clone(),
                p,
                cx.listener(|this, _, _, cx| {
                    this.versions.list = Load::Idle;
                    cx.notify();
                }),
            )
            .into_any_element(),
            _ => div()
                .text_color(p.mute)
                .child("Loading…")
                .into_any_element(),
        };
        self.history_dialog("Versions", body, p, cx)
    }

    pub(super) fn render_deleted(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let can_edit = self.may_restore();
        let body: AnyElement = match &self.versions.deleted {
            Load::Ready(items) if items.is_empty() => div()
                .text_color(p.mute)
                .child(
                    "Nothing deleted. Deleted requests, collections and environments show up here.",
                )
                .into_any_element(),
            Load::Ready(items) => v_flex()
                .children(items.iter().enumerate().map(|(i, d)| {
                    let one = d.clone();
                    let what = if d.kind == "collection" {
                        let s = if d.requests == 1 { "" } else { "s" };
                        format!("Collection with {} request{s}", d.requests)
                    } else if d.kind == "environment" {
                        format!("Environment with {}", d.place)
                    } else {
                        format!("Request in {}", d.place)
                    };
                    let by = if d.deleted_by.is_empty() {
                        String::new()
                    } else {
                        format!(" by {}", d.deleted_by)
                    };
                    h_flex()
                        .py(px(10.))
                        .gap(px(8.))
                        .border_b_1()
                        .border_color(p.line)
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .truncate()
                                        .child(d.name.clone()),
                                )
                                .child(div().text_size(fs_sm()).text_color(p.mute).child(format!(
                                    "{what} · deleted {}{by}",
                                    short_time(&d.deleted_at)
                                ))),
                        )
                        .when(can_edit, |row| {
                            row.child(
                                btn(
                                    SharedString::from(format!("deleted-restore-{i}")),
                                    Btn::Secondary,
                                    false,
                                    p,
                                )
                                .debug_selector(move || format!("deleted-restore-{i}"))
                                .child("Restore")
                                .on_click(cx.listener(
                                    move |this, _, _, cx| this.restore_deleted(one.clone(), cx),
                                )),
                            )
                        })
                }))
                .into_any_element(),
            Load::Failed(e) => load_error(
                "deleted-load-error",
                "Couldn't load what was deleted",
                e.clone(),
                p,
                cx.listener(|this, _, _, cx| this.load_deleted(cx)),
            )
            .into_any_element(),
            _ => div()
                .text_color(p.mute)
                .child("Loading…")
                .into_any_element(),
        };
        self.history_dialog("Recently deleted", body, p, cx)
    }

    fn history_dialog(
        &self,
        title: &'static str,
        body: AnyElement,
        p: &Pal,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        dialog(640., p)
            .child(dialog_title(title, p).child(self.close_button(p, cx)))
            .children(
                self.versions
                    .note
                    .clone()
                    .map(|n| div().text_color(p.dim).child(n)),
            )
            .child(
                div()
                    .id("versions-list")
                    .max_h(px(420.))
                    .overflow_y_scrollbar()
                    .child(body),
            )
            .children(self.versions.days.map(|days| {
                div()
                    .text_size(fs_sm())
                    .text_color(p.mute)
                    .child(format!("{} Secret values are never kept.", kept(days)))
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{heading, summary};
    use crate::api::{FieldChange, Version};

    #[test]
    fn a_change_is_headed_like_the_web() {
        assert_eq!(heading("pre-request script"), "Pre-request script");
        assert_eq!(heading("URL"), "URL");
        assert_eq!(heading(""), "");
    }

    #[test]
    fn a_version_says_who_changed_what() {
        let mut v = Version {
            author: "Sara".into(),
            action: "saved".into(),
            changes: vec![
                FieldChange {
                    field: "URL".into(),
                    ..Default::default()
                },
                FieldChange {
                    field: "headers".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(summary(&v), "Sara changed the URL and headers");
        v.changes.clear();
        v.secrets_changed = true;
        assert_eq!(summary(&v), "Sara changed a secret value");
        v.action = "original".into();
        assert_eq!(summary(&v), "Before the first saved change");
    }
}
