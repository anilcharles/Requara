//! The "Move to {org}…" dialog for a collection on this computer (#541, spec
//! design/proposals/2026-12-11-desktop-move-to-org.md). The move itself is in
//! `crate::move_org`: send first, remove the local copy only after that.

use super::*;
use crate::move_org::{self, MoveError};

/// Where the move dialog is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum MoveStep {
    /// The question, with Cancel focused first and Move.
    Confirm,
    /// Sending to the organization; nothing can be cancelled or closed.
    Moving,
    /// The move did not finish; the text says what is left where.
    Failed(String),
}

/// The move dialog's state: which collection, and the organization it goes to.
#[derive(Clone, Debug)]
pub(super) struct MoveOrg {
    pub(super) collection: String,
    pub(super) name: String,
    pub(super) org: String,
    pub(super) step: MoveStep,
}

/// The sentence the spec requires before Move: the secret values travel.
pub(super) fn secrets_line(org: &str) -> String {
    format!(
        "Secret values are sent to {org} in this move. Nothing is deleted from this Mac until the move succeeds."
    )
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
        self.transfer.menu = None;
        self.menu = None;
        self.move_org = Some(MoveOrg {
            collection: collection.to_string(),
            name: c.name.clone(),
            org,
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

    /// Move: send the collection, then remove the copy on this Mac.
    pub(super) fn start_move_org(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.move_org.clone() else {
            return;
        };
        if state.step != MoveStep::Confirm {
            return;
        }
        let fail = |this: &mut Self, why: String, cx: &mut Context<Self>| {
            if let Some(m) = this.move_org.as_mut() {
                m.step = MoveStep::Failed(why);
            }
            cx.notify();
        };
        let Some(client) = self.client.clone() else {
            fail(self, "Sign in to an organization first.".into(), cx);
            return;
        };
        let postman = match self.ws.export_postman(&state.collection) {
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
                    let removed = this.ws_edit(cx, move |w| {
                        w.delete_collection(&id);
                        Ok(())
                    });
                    if removed.is_some() {
                        this.move_org = None;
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
            MoveError::Unchanged(why) => {
                format!("The move didn't start: {why}. Nothing changed.")
            }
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

    /// The move dialog. Its three steps: the question, sending, and the failure.
    pub(super) fn render_move_org(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = self.move_org.clone() else {
            return div().into_any_element();
        };
        let title = format!("Move {} to {}", state.name, state.org);
        let empty = self
            .ws
            .collections
            .iter()
            .find(|c| c.id == state.collection)
            .is_none_or(|c| {
                c.requests.is_empty() && c.folders.iter().all(|f| f.requests.is_empty())
            });
        let mut body = v_flex().w_full().gap(px(12.)).child(
            h_flex()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::BOLD)
                        .child(title),
                )
                .child(
                    btn("move-org-close", Btn::Ghost, false, p)
                        .child("Close")
                        .when(state.step == MoveStep::Moving, |d| {
                            d.opacity(DISABLED).cursor_default()
                        })
                        .when(state.step != MoveStep::Moving, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| this.cancel_move_org(cx)))
                        }),
                ),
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
                        .child(if empty {
                            btn("move-org-go", Btn::Primary, false, p)
                                .child("Move")
                                .opacity(DISABLED)
                                .cursor_default()
                                .into_any_element()
                        } else {
                            btn("move-org-go", Btn::Primary, false, p)
                                .child("Move")
                                .on_click(cx.listener(|this, _, _, cx| this.start_move_org(cx)))
                                .into_any_element()
                        }),
                );
            }
            MoveStep::Moving => {
                body = body.child(
                    div()
                        .text_size(fs())
                        .text_color(p.dim)
                        .child(format!("Moving {} to {}…", state.name, state.org)),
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
                    msg_row(Msg::Err, text.clone(), cx.theme().is_dark(), p)
                        .id("move-org-error")
                        .role(Role::Alert),
                );
                body = body.child(
                    h_flex().w_full().justify_end().child(
                        btn("move-org-close-failed", Btn::Secondary, false, p)
                            .child("Close")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.move_org = None;
                                cx.notify();
                            })),
                    ),
                );
            }
        }
        dialog(440., p).child(body).into_any_element()
    }
}
