//! Settings › Preferences: the theme, zoom and the Updates card (installed
//! version and "Check for updates…"). Built to
//! design/proposals/2026-12-06-settings-mcp-beta.md, section 3. The MCP
//! access card (#349) goes below Updates.

use super::*;
use gpui_kit::base::FocusTrapElement as _;

use super::updater::Back;
use crate::backup;
use crate::update::Version;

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
    /// The stranded-data dialog: beta data couldn't be put back, so the
    /// data folder is closed until Requara quits. Quit and the folder.
    pub(super) fn render_return(
        &mut self,
        p: &Pal,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = window;
        let dark = cx.theme().is_dark();
        let u = &self.updater;
        let (t, msg, folder) = match u.back.clone() {
            Some(Back::Stopped { title, msg, folder }) => (title, msg, folder),
            None => ("Couldn't return to stable".into(), String::new(), None),
        };
        let title = div()
            .text_size(px(16.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text)
            .child(t.clone());
        let body = v_flex()
            .gap(px(10.))
            .child(title)
            .child(
                msg_row(Msg::Err, msg, dark, p)
                    .id("return-error")
                    .role(Role::Alert),
            )
            .child(
                h_flex()
                    .mt(px(4.))
                    .gap(px(8.))
                    .justify_end()
                    .when_some(folder, |row, dir| {
                        row.child(act_btn(
                            btn("return-reveal", Btn::Secondary, false, p)
                                .rounded(px(8.))
                                .aria_label(backup::REVEAL_LABEL)
                                .child(backup::REVEAL_LABEL),
                            &u.back_confirm,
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
            );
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
            .aria_label(t)
            .child(body.focus_trap("return-dialog", &u.back_trap))
            .into_any_element()
    }

    /// The account menu's "Settings…" comes here.
    pub(super) fn open_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_dialog(Dialog::Preferences, window, cx);
    }

    pub(super) fn render_preferences(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let dark = cx.theme().is_dark();
        let installed = self.updater.installed();
        let is_beta = Version::parse(installed).is_some_and(|v| v.is_pre());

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

        let updates = card("Updates", p).child(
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
                        .on_click(cx.listener(|this, _, window, cx| this.open_updates(window, cx))),
                ),
        );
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
                        // Scrolls when the window is short.
                        v_flex()
                            .id("prefs-scroll")
                            .flex_1()
                            .min_w_0()
                            .max_h_full()
                            .overflow_y_scroll()
                            .gap(px(16.))
                            .child(appearance)
                            .child(updates),
                    ),
            )
            .into_any_element()
    }
}
