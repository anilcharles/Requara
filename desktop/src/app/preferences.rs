//! Settings › Preferences: the theme and the Updates card (installed
//! version, "Check for updates…" and the "Beta updates" switch). Built to
//! design/proposals/2026-12-06-settings-mcp-beta.md, section 3. The MCP
//! access card (#349) goes below Updates.

use super::*;
use gpui_kit::base::FocusTrapElement as _;

use super::updater::{Back, progress_bar, spinner};
use crate::backup::{self, Backup};
use crate::update::Version;

/// The help line under "Beta updates".
pub(super) const BETA_HELP: &str =
    "Get new versions early. Betas can have bugs. Takes effect at the next check.";

/// The extra line under "Beta updates" while it is off.
pub(super) const BACKUP_HELP: &str =
    "Before the first beta installs, Requara backs up your local data so you can return to stable.";

/// "Backup from 0.1.5": when, and how big.
pub(super) fn backup_help(taken_at: &str, bytes: u64) -> String {
    format!(
        "Taken {taken_at}, before the first beta. {} MB.",
        crate::update::megabytes(bytes)
    )
}

/// The missing-backup error in the Return to stable row.
pub(super) fn missing_line(stable: &str) -> String {
    format!(
        "The backup from {stable} is missing, so your data can't be restored. You can still install {stable}; your beta data stays as it is and may not open in the older version."
    )
}

/// The Return to stable warning: the first sentence in bold, then the rest.
pub(super) fn warning_rest(taken_on: &str) -> String {
    format!(
        "Requests, collections, environments and history you added or edited since {taken_on} on this computer go back to how they were. Anything already synced to your server stays there."
    )
}

/// "You're back on stable" after the restart.
pub(super) fn returned_line(version: &str, taken_on: &str) -> String {
    format!("You're back on stable {version} with your data from {taken_on}. Beta updates are off.")
}

/// The line shown while the switch is on: turning it off never downgrades.
pub(super) fn beta_keep_line(installed: &str) -> String {
    format!("Turning this off keeps {installed} until the next stable release is newer.")
}

/// The "keeps X until the next stable release" line: only while the switch
/// is on and the installed copy is a beta (a stable copy has nothing to keep).
pub(super) fn shows_keep_line(betas: bool, installed_is_beta: bool) -> bool {
    betas && installed_is_beta
}

/// A small tag after a label or a version: "New" (accent) or "Beta" (warn).
fn tag(text: &'static str, beta: bool, dark: bool, p: &Pal) -> Div {
    let (fg, bg) = if beta {
        (p.warn, p.warn.opacity(if dark { 0.12 } else { 0.08 }))
    } else {
        (
            Hsla::from(rgb(tok().accent_text)),
            tokens::accent_soft(dark),
        )
    };
    div()
        .flex_none()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(4.))
        .font_family(SANS)
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .bg(bg)
        .child(text)
}

/// A Settings nav entry: the current page, or a disabled placeholder.
///
/// Selected as the web's `.rq-row[aria-current="page"]`: dark, the
/// sel-chrome fill with a 1 px white 6% ring; light, white with a line2 ring.
fn nav_item(text: &'static str, on: bool, dark: bool, p: &Pal) -> Div {
    div()
        .px(px(10.))
        .py(px(6.))
        .rounded(px(6.))
        .border_1()
        .border_color(transparent_black())
        .when(on, |d| {
            let d = d.font_weight(FontWeight::MEDIUM);
            if dark {
                d.bg(p.sel_chrome).border_color(white().opacity(0.06))
            } else {
                d.bg(white()).border_color(p.line2)
            }
        })
        .when(!on, |d| d.text_color(p.faint))
        .child(text)
}

fn card(title: &'static str, p: &Pal) -> Div {
    v_flex()
        .w_full()
        .rounded(px(10.))
        .border_1()
        .border_color(p.line)
        .child(
            div()
                .px(px(24.))
                .py(px(12.))
                .border_b_1()
                .border_color(p.line)
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
}

fn row(first: bool, p: &Pal) -> Div {
    h_flex()
        .w_full()
        .px(px(24.))
        .py(px(14.))
        .gap(px(24.))
        .items_center()
        .when(!first, |d| d.border_t_1().border_color(p.line))
}

fn label(text: &'static str) -> Div {
    h_flex()
        .gap(px(8.))
        .items_center()
        .text_size(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .child(text)
}

fn label_owned(text: String) -> Div {
    h_flex()
        .gap(px(8.))
        .items_center()
        .text_size(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .child(text)
}

fn help(text: impl Into<SharedString>, p: &Pal) -> Div {
    div().text_size(fs()).text_color(p.mute).child(text.into())
}

/// A button that runs `f` on click, Enter or Space, with the focus ring.
fn act_btn(
    el: Stateful<Div>,
    handle: &FocusHandle,
    surface: Hsla,
    cx: &Context<RequaraApp>,
    f: impl Fn(&mut RequaraApp, &mut Window, &mut Context<RequaraApp>) + Clone + 'static,
) -> Stateful<Div> {
    let g = f.clone();
    focus_ring(el.role(Role::Button), handle, surface)
        .on_click(cx.listener(move |this, _, window, cx| f(this, window, cx)))
        .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
            if switch_key(e.keystroke.key.as_str()) {
                cx.stop_propagation();
                g(this, window, cx);
            }
        }))
}

impl RequaraApp {
    /// Keyboard focus on "Show in Finder" (`row` 0) or "Return to stable
    /// now…" (1), by Tab or when the Return dialog closes: the row scrolls
    /// into view, which a short window (900 px) can leave below the fold.
    pub(super) fn reveal_pref_row(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog != Some(Dialog::Preferences) {
            return;
        }
        if let Some(anchor) = self.updater.row_anchors.get(row) {
            anchor.scroll_to(window, cx);
            cx.notify();
        }
    }

    /// The backup's path with "Show in Finder".
    pub(super) fn reveal_box(&self, b: &Backup, p: &Pal, cx: &Context<Self>) -> Div {
        let dir = b.dir.clone();
        let button = act_btn(
            small_btn("backup-reveal", p)
                .aria_label(backup::REVEAL_LABEL)
                .child(backup::REVEAL_LABEL),
            &self.updater.reveal_focus,
            p.canvas,
            cx,
            move |_, _, _| backup::reveal(&dir),
        );
        path_box(backup::display_path(&b.dir), button, p)
    }

    /// Settings › Return to stable: the warning, the progress or the failure.
    pub(super) fn render_return(
        &mut self,
        p: &Pal,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = window;
        let dark = cx.theme().is_dark();
        let u = &self.updater;
        let stable = self.stable_version().unwrap_or_else(|| "stable".into());
        let on = u
            .backup
            .as_ref()
            .map(|b| backup::taken_on(b.taken))
            .unwrap_or_default();
        let title = |t: String| {
            div()
                .text_size(px(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text)
                .child(t)
        };
        let para = |t: String| div().text_size(fs()).text_color(p.dim).child(t);
        let acts = || h_flex().mt(px(4.)).gap(px(8.)).justify_end();
        let cancel = |disabled: bool| {
            let b = btn("return-cancel", Btn::Secondary, false, p)
                .rounded(px(8.))
                .aria_label("Cancel")
                .child("Cancel");
            if disabled {
                b.opacity(0.45).cursor_default()
            } else {
                act_btn(b, &u.back_cancel, p.canvas, cx, |this, window, cx| {
                    this.back_close(window, cx)
                })
            }
        };
        let body = match u.back.clone() {
            Some(Back::Confirm { missing: false }) | None => v_flex()
                .gap(px(10.))
                .child(title(format!("Return to stable {stable}?")))
                .child(para(format!(
                    "Requara will install {stable} and restore your data from the backup taken on {on}, before the beta."
                )))
                .child(msg_row(
                    Msg::Warn,
                    {
                        // The first sentence bold, the rest running on after it.
                        let lead = "Changes made on the beta will be lost.";
                        let text = format!("{lead} {}", warning_rest(&on));
                        let bold = HighlightStyle {
                            font_weight: Some(FontWeight::SEMIBOLD),
                            ..Default::default()
                        };
                        StyledText::new(text).with_highlights(vec![(0..lead.len(), bold)])
                    },
                    dark,
                    p,
                ))
                .child(para(
                    "Beta updates will be turned off. Requara restarts when it's done.".into(),
                ))
                .child(acts().child(cancel(false)).child(act_btn(
                    danger_btn("return-confirm")
                        .aria_label("Return to stable")
                        .child("Return to stable"),
                    &u.back_confirm,
                    p.canvas,
                    cx,
                    |this, _, cx| this.back_go(cx),
                ))),
            Some(Back::Confirm { missing: true }) => v_flex()
                .gap(px(10.))
                .child(title(format!("Install {stable} anyway?")))
                .child(msg_row(Msg::Err, missing_line(&stable), dark, p))
                .child(para(
                    "Beta updates will be turned off. Requara restarts when it's done.".into(),
                ))
                .child(acts().child(cancel(false)).child(act_btn(
                    danger_btn("return-confirm")
                        .aria_label(format!("Install {stable} anyway"))
                        .child("Install anyway"),
                    &u.back_confirm,
                    p.canvas,
                    cx,
                    |this, _, cx| this.back_go(cx),
                ))),
            Some(Back::Running(step)) => {
                let still = cx.reduce_motion();
                let pc = match step {
                    0 => u.back_progress.as_ref().map_or(0, |pr| pr.percent()) * 6 / 10,
                    1 => 70,
                    _ => 90,
                };
                let line = |i: u8, text: String| {
                    let (mark, color, weight): (AnyElement, Hsla, FontWeight) = if i < step {
                        (
                            div().w(px(14.)).text_color(p.ok).child("✓").into_any_element(),
                            p.dim,
                            FontWeight::NORMAL,
                        )
                    } else if i == step {
                        (spinner(p).into_any_element(), p.text, FontWeight::MEDIUM)
                    } else {
                        (div().w(px(14.)).into_any_element(), p.mute, FontWeight::NORMAL)
                    };
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .text_size(fs())
                        .text_color(color)
                        .font_weight(weight)
                        .child(mark)
                        .child(text)
                };
                v_flex()
                    .gap(px(8.))
                    .child(title("Returning to stable…".into()))
                    .child(progress_bar(Some(pc), still, p))
                    .child(
                        v_flex()
                            .gap(px(4.))
                            .id("return-steps")
                            .role(Role::Status)
                            .child(line(
                                0,
                                if step == 0 {
                                    format!("Downloading {stable}")
                                } else {
                                    format!("Downloaded {stable}")
                                },
                            ))
                            .when(u.backup.is_some(), |d| {
                                d.child(line(1, "Restoring your data from the backup".into()))
                            })
                            .child(line(2, format!("Installing {stable} and restarting"))),
                    )
                    .child(acts().child(cancel(true)))
            }
            Some(Back::Failed(msg)) => v_flex()
                .gap(px(10.))
                .child(title("Couldn't return to stable".into()))
                .child(msg_row(Msg::Err, msg, dark, p)
                        .id("return-error")
                        .role(Role::Alert))
                .child(
                    acts()
                        .child(act_btn(
                            btn("return-close", Btn::Secondary, false, p)
                                .rounded(px(8.))
                                .child("Close"),
                            &u.back_cancel,
                            p.canvas,
                            cx,
                            |this, window, cx| this.back_close(window, cx),
                        ))
                        .child(act_btn(
                            btn("return-retry", Btn::Primary, false, p)
                                .rounded(px(8.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Try again"),
                            &u.back_confirm,
                            p.canvas,
                            cx,
                            |this, _, cx| this.back_go(cx),
                        )),
                ),
            Some(Back::Refused(msg)) => v_flex()
                .gap(px(10.))
                .child(title("Can't return to stable".into()))
                .child(msg_row(Msg::Err, msg, dark, p)
                        .id("return-refused")
                        .role(Role::Alert))
                .child(
                    acts().child(act_btn(
                        btn("return-close", Btn::Secondary, false, p)
                            .rounded(px(8.))
                            .child("Close"),
                        &u.back_cancel,
                        p.canvas,
                        cx,
                        |this, window, cx| this.back_close(window, cx),
                    )),
                ),
            Some(Back::Stopped { title: t, msg, folder }) => v_flex()
                .gap(px(10.))
                .child(title(t))
                .child(msg_row(Msg::Err, msg, dark, p)
                        .id("return-error")
                        .role(Role::Alert))
                .child(
                    acts()
                        .when_some(folder, |row, dir| {
                            row.child(act_btn(
                                btn("return-reveal", Btn::Secondary, false, p)
                                    .rounded(px(8.))
                                    .aria_label(backup::REVEAL_LABEL)
                                    .child(backup::REVEAL_LABEL),
                                &u.back_cancel,
                                p.canvas,
                                cx,
                                move |_, _, _| backup::reveal(&dir),
                            ))
                        })
                        .child(act_btn(
                            btn("return-quit", Btn::Primary, false, p)
                                .rounded(px(8.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Quit Requara"),
                            &u.back_confirm,
                            p.canvas,
                            cx,
                            |_, _, cx| cx.quit(),
                        )),
                ),
        };
        let running = matches!(u.back, Some(Back::Running(_)));
        dialog(440., p)
            .bg(p.canvas)
            .px(px(24.))
            .py(px(20.))
            .shadow(vec![BoxShadow {
                color: black().opacity(0.4),
                offset: point(px(0.), px(16.)),
                blur_radius: px(48.),
                spread_radius: px(0.),
                inset: false,
            }])
            .id("return-dialog")
            .role(Role::AlertDialog)
            .aria_label(if running {
                "Returning to stable".to_string()
            } else {
                format!("Return to stable {stable}")
            })
            .child(body.focus_trap("return-dialog", &u.back_trap))
            .into_any_element()
    }

    /// The account menu's "Settings…" comes here.
    pub(super) fn open_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_dialog(Dialog::Preferences, window, cx);
    }

    fn set_beta_updates(&mut self, on: bool, cx: &mut Context<Self>) {
        if crate::writes::closed() {
            return;
        }
        self.settings.update_betas = Some(on);
        Settings::update_or_log(|s| s.update_betas = Some(on));
        cx.notify();
    }

    pub(super) fn render_preferences(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let dark = cx.theme().is_dark();
        let installed = self.updater.installed();
        let is_beta = Version::parse(installed).is_some_and(|v| v.is_pre());
        let betas = self.settings.update_betas.unwrap_or(is_beta);

        const PREFS: [ThemePref; 3] = [ThemePref::Dark, ThemePref::Light, ThemePref::System];
        // One Tab stop for the group (the chosen theme); arrows move inside it.
        for (i, pref) in PREFS.iter().enumerate() {
            let _ = self.updater.theme_focus[i]
                .clone()
                .tab_stop(*pref == self.theme);
        }
        let theme_choice = |pref: ThemePref, text: &'static str, id: &'static str| {
            let on = self.theme == pref;
            let i = PREFS.iter().position(|x| *x == pref).unwrap_or(0);
            let b = btn(id, if on { Btn::Secondary } else { Btn::Ghost }, false, p)
                .when(on, |b| b.bg(p.sel_chrome).text_color(p.text))
                .role(Role::RadioButton)
                .aria_label(text)
                .aria_selected(on)
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .child(text);
            focus_ring(b, &self.updater.theme_focus[i], p.popover)
                .on_click(cx.listener(move |this, _, window, cx| this.set_theme(pref, window, cx)))
                .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                    let key = e.keystroke.key.as_str();
                    let step: Option<usize> = match key {
                        "right" | "down" => Some(1),
                        "left" | "up" => Some(PREFS.len() - 1),
                        _ => None,
                    };
                    if let Some(step) = step {
                        cx.stop_propagation();
                        let j = (i + step) % PREFS.len();
                        this.set_theme(PREFS[j], window, cx);
                        window.focus(&this.updater.theme_focus[j].clone(), cx);
                    } else if switch_key(key) {
                        cx.stop_propagation();
                        this.set_theme(pref, window, cx);
                    }
                }))
        };
        let appearance = card("Appearance", p).child(
            row(true, p)
                .child(div().flex_1().child(label("Theme")))
                .child(
                    h_flex()
                        .gap(px(4.))
                        .child(theme_choice(ThemePref::Dark, "Dark", "pref-dark"))
                        .child(theme_choice(ThemePref::Light, "Light", "pref-light"))
                        .child(theme_choice(
                            ThemePref::System,
                            "Match system",
                            "pref-system",
                        )),
                ),
        );
        let zoom_ctl =
            |el: Stateful<Div>, i: usize, label: &'static str, act: fn() -> Box<dyn Action>| {
                let el = el.role(Role::Button).aria_label(label);
                focus_ring(el, &self.updater.zoom_focus[i], p.popover)
                    .on_click(move |_, w, cx| w.dispatch_action(act(), cx))
                    .on_key_down(move |e: &KeyDownEvent, w, cx| {
                        if switch_key(e.keystroke.key.as_str()) {
                            cx.stop_propagation();
                            w.dispatch_action(act(), cx);
                        }
                    })
            };
        let appearance = appearance.child(
            row(false, p)
                .child(div().flex_1().child(label("Zoom")))
                .child(
                    h_flex()
                        .gap(px(4.))
                        .items_center()
                        .child(zoom_ctl(
                            icon_btn("pref-zoom-out", IconName::Minus, 28., p),
                            0,
                            "Zoom out",
                            || Box::new(ZoomOut),
                        ))
                        .child(zoom_ctl(
                            div()
                                .id("pref-zoom-reset")
                                .w(px(48.))
                                .h(px(28.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .cursor_pointer()
                                .child(format!("{}%", style::zoom_percent())),
                            1,
                            "Reset zoom",
                            || Box::new(ZoomReset),
                        ))
                        .child(zoom_ctl(
                            icon_btn("pref-zoom-in", IconName::Plus, 28., p),
                            2,
                            "Zoom in",
                            || Box::new(ZoomIn),
                        )),
                ),
        );

        // After a return: "You're back on stable …", first in the card.
        let returned = self.updater.returned.as_ref().map(|r| {
            div().px(px(24.)).pt(px(12.)).child(
                msg_row(
                    Msg::Ok,
                    returned_line(&r.version, &backup::taken_on(r.taken)),
                    dark,
                    p,
                )
                .id("returned-note")
                .role(Role::Status),
            )
        });
        let updates = card("Updates", p)
            .children(returned)
            .child(
                row(true, p)
                    .child(
                        v_flex().flex_1().gap(px(2.)).child(label("Version")).child(
                            h_flex()
                                .gap(px(8.))
                                .items_center()
                                .child(
                                    div()
                                        .font_family(MONO)
                                        .text_size(fs())
                                        .text_color(p.mute)
                                        .child(installed),
                                )
                                .when(is_beta, |d| d.child(tag("Beta", true, dark, p))),
                        ),
                    )
                    .child(
                        btn("pref-check-updates", Btn::Secondary, false, p)
                            .child("Check for updates…")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_updates(window, cx)),
                            ),
                    ),
            )
            .child(
                row(false, p)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                label("Beta updates")
                                    .when(!betas, |d| d.child(tag("New", false, dark, p))),
                            )
                            .child(help(BETA_HELP, p))
                            .when(shows_keep_line(betas, is_beta), |d| {
                                d.child(help(beta_keep_line(installed), p).mt(px(4.)))
                            })
                            .when(!betas, |d| d.child(help(BACKUP_HELP, p).mt(px(4.)))),
                    )
                    .child(
                        switch(
                            "pref-beta-updates",
                            "Beta updates",
                            betas,
                            &self.updater.beta_switch,
                            p.popover,
                            p,
                        )
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.set_beta_updates(!betas, cx)),
                        )
                        .on_key_down(cx.listener(
                            move |this, e: &KeyDownEvent, _, cx| {
                                if switch_key(e.keystroke.key.as_str()) {
                                    cx.stop_propagation();
                                    this.set_beta_updates(!betas, cx);
                                }
                            },
                        )),
                    ),
            );

        // While a beta is installed: the backup and Return to stable.
        let can_return = is_beta && self.updater.platform_self_updates();
        let updates = if can_return {
            let stable = self.stable_version();
            let updates = match self.updater.backup.clone() {
                Some(b) => updates.child(
                    row(false, p)
                        .id("pref-backup-row")
                        .anchor_scroll(Some(self.updater.row_anchors[0].clone()))
                        .items_start()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(label_owned(format!("Backup from {}", b.stable)))
                                .child(help(backup_help(&backup::taken_at(b.taken), b.bytes), p))
                                .child(self.reveal_box(&b, p, cx)),
                        ),
                ),
                None => updates,
            };
            let stable = stable.unwrap_or_else(|| "stable".into());
            let missing = self.updater.backup.is_none();
            let text = if missing {
                format!("Install {stable} anyway…")
            } else {
                "Return to stable now…".to_string()
            };
            let button = act_btn(
                danger_outline_btn("pref-return", dark, p)
                    .aria_label(text.trim_end_matches('…').to_string())
                    .child(text),
                &self.updater.back_focus,
                p.popover,
                cx,
                move |this, _, cx| this.back_open(missing, cx),
            );
            updates.child(
                row(false, p)
                    .id("pref-return-row")
                    .anchor_scroll(Some(self.updater.row_anchors[1].clone()))
                    .when(missing, |d| d.items_start())
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(label("Return to stable"))
                            .when(!missing, |d| {
                                d.child(help(
                                    format!("Installs {stable} and restores the backup above."),
                                    p,
                                ))
                            })
                            .when(missing, |d| {
                                d.child(
                                    msg_row(
                                        Msg::Err,
                                        missing_line(
                                            &self
                                                .updater
                                                .stable
                                                .as_ref()
                                                .map(|r| r.version.to_string())
                                                .unwrap_or_else(|| stable.clone()),
                                        ),
                                        dark,
                                        p,
                                    )
                                    .mt(px(4.))
                                    .id("return-missing")
                                    .role(Role::Alert),
                                )
                            }),
                    )
                    .child(button),
            )
        } else {
            updates
        };
        dialog(640., p)
            .child(dialog_title("Settings", p).child(self.close_button(p, cx)))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .gap(px(16.))
                    .child(
                        v_flex()
                            .w(px(132.))
                            .flex_none()
                            .gap(px(2.))
                            // As on the web's Settings; Profile and API keys
                            // are web pages and are not built here yet.
                            .child(nav_item("Profile", false, dark, p))
                            .child(nav_item("Preferences", true, dark, p))
                            .child(nav_item("API keys", false, dark, p)),
                    )
                    .child(
                        // Scrolls when the window is short (a beta adds rows).
                        v_flex()
                            .id("prefs-scroll")
                            .flex_1()
                            .min_w_0()
                            .max_h_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.updater.prefs_scroll)
                            .gap(px(16.))
                            .child(appearance)
                            .child(updates),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BACKUP_HELP, BETA_HELP, backup_help, beta_keep_line, missing_line, returned_line,
        shows_keep_line, warning_rest,
    };

    #[test]
    fn the_beta_safety_copy_matches_the_approved_note() {
        assert_eq!(
            BACKUP_HELP,
            "Before the first beta installs, Requara backs up your local data so you can return to stable."
        );
        assert_eq!(
            backup_help("6 Dec 2026, 14:02", 3_355_443),
            "Taken 6 Dec 2026, 14:02, before the first beta. 3.2 MB."
        );
        assert_eq!(
            missing_line("0.1.5"),
            "The backup from 0.1.5 is missing, so your data can't be restored. You can still install 0.1.5; your beta data stays as it is and may not open in the older version."
        );
        assert_eq!(
            warning_rest("6 Dec 2026"),
            "Requests, collections, environments and history you added or edited since 6 Dec 2026 on this computer go back to how they were. Anything already synced to your server stays there."
        );
        assert_eq!(
            returned_line("0.1.5", "6 Dec 2026"),
            "You're back on stable 0.1.5 with your data from 6 Dec 2026. Beta updates are off."
        );
    }

    #[test]
    fn the_copy_matches_the_approved_note() {
        assert_eq!(
            beta_keep_line("0.1.6-beta.1"),
            "Turning this off keeps 0.1.6-beta.1 until the next stable release is newer."
        );
        assert!(BETA_HELP.ends_with("Takes effect at the next check."));
    }

    #[test]
    fn the_keep_line_shows_only_on_a_beta_with_the_switch_on() {
        assert!(shows_keep_line(true, true));
        assert!(!shows_keep_line(true, false), "a stable copy keeps nothing");
        assert!(!shows_keep_line(false, true));
        assert!(!shows_keep_line(false, false));
    }
}
