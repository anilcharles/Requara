//! The "Move to {org}…" dialog for a collection on this computer (#541, spec
//! design/proposals/2026-12-11-desktop-move-to-org.md). The move itself is in
//! `crate::move_org`: send first, remove the local copy only after that.
//! Every item starts ticked; an unticked one stays on this Mac.

use super::updater::progress_bar;
use super::*;
use crate::move_org::{self, MoveError};

/// Where the move dialog is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum MoveStep {
    /// The checklist, with Cancel and Move.
    Confirm,
    /// Sending to the organization; nothing can be cancelled or closed.
    Moving,
    /// The move did not finish; the text says what is left where.
    Failed(String),
}

/// One row of the checklist: a request at the top of the collection, or a
/// folder (with its requests).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MoveItem {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) folder: bool,
    pub(super) checked: bool,
}

/// The move dialog's state.
#[derive(Clone, Debug)]
pub(super) struct MoveOrg {
    /// The header's Close, which takes the focus (Tab) and works with Enter or Space.
    pub(super) close: FocusHandle,
    pub(super) collection: String,
    pub(super) name: String,
    pub(super) org: String,
    pub(super) items: Vec<MoveItem>,
    pub(super) step: MoveStep,
}

impl MoveOrg {
    /// The ids of the ticked requests and folders: (requests, folders).
    pub(super) fn chosen(&self) -> (Vec<String>, Vec<String>) {
        let pick = |folder: bool| {
            self.items
                .iter()
                .filter(|i| i.checked && i.folder == folder)
                .map(|i| i.id.clone())
                .collect::<Vec<_>>()
        };
        (pick(false), pick(true))
    }

    /// Whether every item is ticked: the whole collection moves.
    pub(super) fn all_chosen(&self) -> bool {
        !self.items.is_empty() && self.items.iter().all(|i| i.checked)
    }
}

/// The sentence the spec requires before Move: the secret values travel.
pub(super) fn secrets_line(org: &str) -> String {
    format!(
        "Secret values are sent to {org} in this move. Nothing is deleted from this Mac until the move succeeds."
    )
}

/// Step text: 12 px in the muted colour.
fn muted_text(text: impl Into<SharedString>, p: &Pal) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(p.mute)
        .child(text.into())
}

/// The line that says a move is partial, when some items are unticked.
pub(super) fn partial_line(org: &str) -> String {
    format!("Only the ticked items move to {org}. The others stay on this Mac.")
}

impl RequaraApp {
    /// Opens the dialog for a collection on this computer, if it exists.
    pub(super) fn open_move_org(&mut self, collection: &str, cx: &mut Context<Self>) {
        let Some(c) = self.ws.collections.iter().find(|c| c.id == collection) else {
            return;
        };
        let org = self
            .org_name
            .clone()
            .unwrap_or_else(|| "your organization".into());
        let items = c
            .requests
            .iter()
            .map(|r| MoveItem {
                id: r.id.clone(),
                name: r.name.clone(),
                folder: false,
                checked: true,
            })
            .chain(c.folders.iter().map(|f| MoveItem {
                id: f.id.clone(),
                name: f.name.clone(),
                folder: true,
                checked: true,
            }))
            .collect();
        self.transfer.menu = None;
        self.menu = None;
        let close = cx.focus_handle().tab_stop(true);
        self.move_org = Some(MoveOrg {
            close,
            collection: collection.to_string(),
            name: c.name.clone(),
            org,
            items,
            step: MoveStep::Confirm,
        });
        cx.notify();
    }

    /// Closes the dialog. Not while the move is sending.
    pub(super) fn cancel_move_org(&mut self, cx: &mut Context<Self>) {
        if self
            .move_org
            .as_ref()
            .is_some_and(|m| m.step == MoveStep::Moving)
        {
            return;
        }
        self.move_org = None;
        cx.notify();
    }

    /// Ticks or unticks one row of the checklist.
    pub(super) fn toggle_move_item(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(m) = self.move_org.as_mut()
            && m.step == MoveStep::Confirm
            && let Some(item) = m.items.get_mut(index)
        {
            item.checked = !item.checked;
        }
        cx.notify();
    }

    /// Move: send the ticked items, then remove them from this Mac.
    pub(super) fn start_move_org(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.move_org.clone() else {
            return;
        };
        if state.step != MoveStep::Confirm {
            return;
        }
        let (reqs, folders) = state.chosen();
        let fail = |this: &mut Self, why: String, cx: &mut Context<Self>| {
            if let Some(m) = this.move_org.as_mut() {
                m.step = MoveStep::Failed(why);
            }
            cx.notify();
        };
        if reqs.is_empty() && folders.is_empty() {
            fail(self, "Tick at least one item to move.".into(), cx);
            return;
        }
        let Some(client) = self.client.clone() else {
            fail(self, "Sign in to an organization first.".into(), cx);
            return;
        };
        let postman = match self
            .ws
            .export_postman_part(&state.collection, &reqs, &folders)
        {
            Some(Ok(p)) => p,
            Some(Err(e)) => {
                fail(
                    self,
                    format!("The collection couldn't be read: {e:#}. Nothing changed."),
                    cx,
                );
                return;
            }
            None => {
                fail(self, "This collection is gone. Nothing changed.".into(), cx);
                return;
            }
        };
        if let Some(m) = self.move_org.as_mut() {
            m.step = MoveStep::Moving;
        }
        cx.notify();
        let org = state.org.clone();
        cx.spawn(async move |this, cx| {
            let sent = cx
                .background_executor()
                .spawn({
                    let client = client.clone();
                    async move { move_org::send(&client, &postman) }
                })
                .await;
            let _ = this.update(cx, |this, cx| match sent {
                Err(e) => this.move_org_failed(e, &org, cx),
                Ok(server_id) => {
                    // The copy on this Mac goes only now, after the organization has it.
                    let id = state.collection.clone();
                    // All or nothing: if the save fails, the local collection is put back as it was.
                    let removed = this.ws.change_or_undo(|w| {
                        w.remove_part(&id, &reqs, &folders);
                        Ok(())
                    });
                    this.refresh_local();
                    if let Err(e) = &removed {
                        this.toast_error(format!("Couldn't save on this computer: {e:#}"), cx);
                    }
                    if removed.is_ok() {
                        this.move_org = None;
                        this.close_moved_tabs(cx);
                        // The organization's list has it now: load it and show it open.
                        this.tree_open.insert(format!("c{server_id}"), true);
                        this.reload_collections(cx);
                        this.toast(format!("Moved {} to {org}", state.name), cx);
                        cx.notify();
                    } else {
                        // The local copy could not be removed: the organization's copy goes.
                        this.move_org_undo(client, server_id, org, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// The move failed before the local copy was removed: say what is left.
    fn move_org_failed(&mut self, e: MoveError, org: &str, cx: &mut Context<Self>) {
        let text = match e {
            MoveError::Unchanged(why) => format!(
                "The move didn't finish: {why}. This Mac is unchanged. If the organization already has a copy of this collection, check there before you try again, so it isn't made twice."
            ),
            MoveError::RolledBack(why) => {
                format!("The move was undone ({why}). Nothing changed on this Mac or on {org}.")
            }
            MoveError::NotRolledBack { server_id, why } => format!(
                "The collection is still on this Mac. The copy on {org} ({server_id}) couldn't be removed again: {why}. Delete it on the server by hand."
            ),
        };
        if let Some(m) = self.move_org.as_mut() {
            m.step = MoveStep::Failed(text);
        }
        cx.notify();
    }

    /// The local copy could not be removed after the organization took it:
    /// delete the organization's copy again, then say what happened.
    fn move_org_undo(
        &mut self,
        client: crate::api::Client,
        server_id: String,
        org: String,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let undone = cx
                .background_executor()
                .spawn(async move {
                    move_org::undo_send(
                        &client,
                        &server_id,
                        "the copy on this Mac couldn't be removed",
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| this.move_org_failed(undone, &org, cx));
        })
        .detach();
    }

    /// The move dialog: the checklist, sending, or the failure.
    pub(super) fn render_move_org(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = self.move_org.clone() else {
            return div().into_any_element();
        };
        let title = format!("Move {} to {}", state.name, state.org);
        let (reqs, folders) = state.chosen();
        let any_chosen = !reqs.is_empty() || !folders.is_empty();
        let empty = state.items.is_empty();
        let moving = state.step == MoveStep::Moving;
        let mut body = v_flex().w_full().gap(px(12.)).child(
            h_flex()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_size(px(18.))
                        .line_height(px(24.))
                        .font_weight(FontWeight::BOLD)
                        .child(title),
                )
                .child({
                    let close = btn("move-org-close", Btn::Ghost, false, p)
                        .child("Close")
                        .when(moving, |d| d.opacity(DISABLED).cursor_default());
                    if moving {
                        close.into_any_element()
                    } else {
                        focus_ring(close.role(Role::Button), &state.close, p.popover)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_move_org(cx)))
                            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                                if switch_key(e.keystroke.key.as_str())
                                    || e.keystroke.key.as_str() == "escape"
                                {
                                    cx.stop_propagation();
                                    this.cancel_move_org(cx);
                                }
                            }))
                            .into_any_element()
                    }
                }),
        );
        match &state.step {
            MoveStep::Confirm => {
                if empty {
                    body = body.child(
                        div()
                            .text_size(fs())
                            .text_color(p.dim)
                            .child("This collection has no requests yet."),
                    );
                } else {
                    body = body.child(
                        div()
                            .text_size(fs())
                            .text_color(p.dim)
                            .child(secrets_line(&state.org)),
                    );
                    if !state.all_chosen() {
                        body = body.child(
                            div()
                                .text_size(fs())
                                .text_color(p.dim)
                                .child(partial_line(&state.org)),
                        );
                    }
                    body = body.child(self.move_checklist(&state, p, cx));
                }
                body = body.child(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            btn("move-org-cancel", Btn::Secondary, false, p)
                                .child("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| this.cancel_move_org(cx))),
                        )
                        .child(if any_chosen {
                            btn("move-org-go", Btn::Primary, false, p)
                                .child("Move")
                                .on_click(cx.listener(|this, _, _, cx| this.start_move_org(cx)))
                                .into_any_element()
                        } else {
                            btn("move-org-go", Btn::Primary, false, p)
                                .child("Move")
                                .opacity(DISABLED)
                                .cursor_default()
                                .into_any_element()
                        }),
                );
            }
            MoveStep::Moving => {
                let still = cx.reduce_motion();
                body = body.child(
                    v_flex()
                        .w_full()
                        .gap(px(8.))
                        .child(muted_text(
                            format!("Moving {} to {}…", state.name, state.org),
                            p,
                        ))
                        .child(progress_bar(None, still, p)),
                );
                body = body.child(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            btn("move-org-cancel", Btn::Secondary, false, p)
                                .child("Cancel")
                                .opacity(DISABLED)
                                .cursor_default(),
                        )
                        .child(
                            btn("move-org-go", Btn::Primary, false, p)
                                .child("Move")
                                .opacity(DISABLED)
                                .cursor_default(),
                        ),
                );
            }
            MoveStep::Failed(text) => {
                body = body.child(
                    h_flex()
                        .id("move-org-error")
                        .role(Role::Alert)
                        .w_full()
                        .items_start()
                        .gap(px(10.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.err.opacity(0.24))
                        .bg(p.err.opacity(0.09))
                        .child(
                            div()
                                .flex_none()
                                .child(icon(IconName::CircleAlert, 16., p.err)),
                        )
                        .child(
                            v_flex()
                                .min_w_0()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child("Couldn't finish the move"),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .line_height(px(16.))
                                        .text_color(p.dim)
                                        .child(text.clone()),
                                ),
                        ),
                );
            }
        }
        // The spec's 24 px padding and 16 px gaps; the shared dialog helper uses
        // 18 px, which is the web's .rq-dialog vertical padding (see the PR).
        // Esc closes the dialog from any control in it, except while it is sending.
        dialog(440., p)
            .p(px(24.))
            .gap(px(16.))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key.as_str() == "escape" {
                    this.cancel_move_org(cx);
                }
            }))
            .child(body)
            .into_any_element()
    }

    /// The checklist: one row per request and folder, each ticked or not.
    fn move_checklist(&self, state: &MoveOrg, p: &Pal, cx: &Context<Self>) -> Div {
        let mut list = v_flex()
            .w_full()
            .rounded(px(8.))
            .border_1()
            .border_color(p.line2)
            .overflow_hidden();
        for (i, item) in state.items.iter().enumerate() {
            let label = if item.folder {
                format!("{} (folder)", item.name)
            } else {
                item.name.clone()
            };
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("move-item-{i}")))
                    .h(px(28.))
                    .px(px(8.))
                    .gap(px(8.))
                    .items_center()
                    .cursor_pointer()
                    .hover(|d| d.bg(p.hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_move_item(i, cx)))
                    .child(checkbox(
                        SharedString::from(format!("move-check-{i}")),
                        item.checked,
                        p,
                    ))
                    .child(div().text_size(fs()).text_color(p.text).child(label)),
            );
        }
        list
    }
}
