//! The sign-in panel: "Sign in to your organization" over the window (#539).
//! It opens on the organization's sign-in options when a server is known
//! (remembered, or named by a `requara://signin` link), and on the address
//! field the first time. Built to design/proposals/2026-12-09-desktop-signin-options.md.

use std::time::Duration;

use super::*;
use crate::signin;

/// A button that takes the focus ring and runs `f` on a click or Space/Enter.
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

/// A sign-in panel's width, and the switch confirmation's.
const PANEL_W: f32 = 440.;
const SWITCH_W: f32 = 400.;

/// The focus handle at `i` in the panel's tab order (0 Close, 1 the server
/// link or Back, 2 the main action, 3 and on the provider buttons). Made on
/// first use and kept, so each keeps its focus ring across frames.
fn focus_at(app: &mut RequaraApp, i: usize, cx: &mut Context<RequaraApp>) -> FocusHandle {
    while app.sign_in_focus.len() <= i {
        let handle = cx.focus_handle().tab_stop(true);
        app.sign_in_focus.push(handle);
    }
    app.sign_in_focus[i].clone()
}

/// A line of text in the panel's muted colour.
fn muted(text: impl Into<SharedString>, p: &Pal) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(p.mute)
        .child(text.into())
}

/// The title of the panel: 18px, bold, as the spec has it.
fn title(text: impl Into<SharedString>, p: &Pal) -> Div {
    div()
        .text_size(px(18.))
        .line_height(px(24.))
        .font_weight(FontWeight::BOLD)
        .text_color(p.text)
        .child(text.into())
}

/// The footer sentence, above a rule.
fn footer(p: &Pal) -> Div {
    v_flex()
        .w_full()
        .pt(px(16.))
        .border_t_1()
        .border_color(p.line)
        .child(muted(
            "Signing in adds your team's collections, environments, APIs and mock servers. Your own requests stay on this computer.",
            p,
        ))
}

/// A note box in an error or warning tint: a 16 px icon, a bold line and a
/// second line in the dim colour.
fn note(icon_name: IconName, tint: Hsla, head: String, rest: &'static str, p: &Pal) -> Div {
    h_flex()
        .w_full()
        .gap(px(10.))
        .items_start()
        .px(px(12.))
        .py(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(tint.opacity(0.24))
        .bg(tint.opacity(0.09))
        .child(div().flex_none().child(icon(icon_name, 16., tint)))
        .child(
            v_flex()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(fs())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child(head),
                )
                .child(div().text_size(fs()).text_color(p.dim).child(rest)),
        )
}

impl RequaraApp {
    /// Moves the focus into the panel when it opens: the address field, so
    /// typing starts at once. Escape closes the panel from anywhere in it.
    pub(super) fn sign_in_focus_at_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.sign_in_focus_due) {
            return;
        }
        // An opening by the person starts with an empty address (#765); a link does not touch it.
        let clear = std::mem::take(&mut self.sign_in_clear_due);
        if matches!(self.sign_in, SignIn::Closed) {
            return;
        }
        if clear {
            self.server_input
                .update(cx, |s, cx| s.set_value("", window, cx));
        }
        #[cfg(feature = "screenshot")]
        {
            // A shot can put the focus on Close (0) or Continue (2), then
            // press real keys (REQUARA_SHOT_KEYS=tab,tab or escape). The focus
            // ring shows only after a key press no binding uses (f13), as Tab does.
            let target = match std::env::var("REQUARA_SHOT_FOCUS").as_deref() {
                Ok("continue") => Some(focus_at(self, 2, cx)),
                Ok("close") => Some(focus_at(self, 0, cx)),
                _ => None,
            };
            let keys = std::env::var("REQUARA_SHOT_KEYS").unwrap_or_default();
            let focused = target.is_some();
            if let Some(handle) = target {
                window.focus(&handle, cx);
            }
            if focused || !keys.is_empty() {
                let mut presses = Vec::new();
                if let Ok(ks) = Keystroke::parse("f13") {
                    presses.push(ks);
                }
                for k in keys.split(',') {
                    // Only the keys a shot needs (parse takes a 'static name).
                    let name: &'static str = match k.trim() {
                        "tab" => "tab",
                        "shift-tab" => "shift-tab",
                        "escape" => "escape",
                        "enter" => "enter",
                        _ => continue,
                    };
                    if let Ok(ks) = Keystroke::parse(name) {
                        presses.push(ks);
                    }
                }
                for ks in presses {
                    window.defer(cx, move |window, cx| {
                        window.dispatch_keystroke(ks, cx);
                    });
                }
            }
            if focused {
                return;
            }
        }
        // The address field on the address step; Close on every other step.
        let target = if matches!(self.sign_in, SignIn::Server { .. }) {
            self.server_input.read(cx).focus_handle(cx)
        } else {
            focus_at(self, 0, cx)
        };
        window.focus(&target, cx);
    }

    /// The panel, or the switch confirmation, while sign-in is open.
    pub(super) fn render_sign_in(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if matches!(self.sign_in, SignIn::Closed) {
            return None;
        }
        let p = pal(cx);
        let panel = if let SignIn::Switch { server } = self.sign_in.clone() {
            self.render_switch(&server, &p, cx)
        } else {
            self.render_box(&p, cx)
        };
        Some(
            deferred(
                div()
                    .id("sign-in-backdrop")
                    .capture_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                        if e.keystroke.key == "escape" {
                            this.close_sign_in(cx);
                            cx.stop_propagation();
                        }
                    }))
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(black().opacity(0.45))
                    .occlude()
                    .child(panel),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// The server line: a globe, the host in the dim colour, " · " and the
    /// link that opens the address field (remembering this server for Back).
    fn server_line(&mut self, server: &str, p: &Pal, cx: &mut Context<Self>) -> Div {
        let link = focus_at(self, 1, cx);
        let back = server.to_string();
        let link_el = focus_ring(
            div()
                .id("sign-in-other-server")
                .role(Role::Button)
                .cursor_pointer()
                .text_size(fs())
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.accent_text)
                .hover(|d| d.underline())
                .child("Use a different server"),
            &link,
            p.popover,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.sign_in = SignIn::Server {
                back: Some(back.clone()),
            };
            this.sign_in_error = None;
            cx.notify();
        }));
        h_flex()
            .gap(px(6.))
            .items_center()
            .text_size(fs())
            .child(div().flex_none().child(icon(IconName::Globe, 14., p.mute)))
            .child(div().text_color(p.dim).child(signin::host(server)))
            .child(div().text_color(p.dim).child(" · "))
            .child(link_el)
    }

    /// The panel itself: title, the state's body and the footer.
    fn render_box(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let state = self.sign_in.clone();
        let org = self.org_name.clone();
        let heading = match &state {
            SignIn::Choose { org, .. } => format!("Sign in to {org}"),
            SignIn::Waiting { .. } => org
                .map(|o| format!("Sign in to {o}"))
                .unwrap_or_else(|| "Sign in to your organization".into()),
            _ => "Sign in to your organization".into(),
        };
        let close = focus_at(self, 0, cx);
        let close_btn = act_btn(
            btn("close-sign-in", Btn::Ghost, false, p).child("Close"),
            &close,
            p.popover,
            cx,
            |this, _, cx| this.close_sign_in(cx),
        );
        let mut body = v_flex().w_full().gap(px(16.)).child(
            h_flex()
                .justify_between()
                .items_center()
                .child(title(heading, p))
                .child(close_btn),
        );
        let mut foot = true;
        match &state {
            SignIn::Closed | SignIn::Switch { .. } => {}
            SignIn::Server { back } => {
                body = body.child(self.address_body(back.clone(), p, cx));
            }
            SignIn::Checking { server } => {
                let server = server.clone();
                body = body
                    .child(self.server_line(&server, p, cx))
                    .child(self.skeleton(p, cx));
            }
            SignIn::Choose {
                server, providers, ..
            } => {
                let server = server.clone();
                let providers = providers.clone();
                body = body.child(self.server_line(&server, p, cx));
                body = body.child(self.provider_list(&server, &providers, p, cx));
                body = body.child(muted("Each option opens in your browser.", p));
            }
            SignIn::Waiting { server, provider } => {
                foot = false;
                let (server, provider) = (server.clone(), provider.clone());
                let action = focus_at(self, 2, cx);
                let back = server.clone();
                body = body
                    .child(div().text_size(fs()).text_color(p.text).child(format!(
                        "Finish signing in with {provider} in your browser."
                    )))
                    .child(muted(format!("Connecting to {}", signin::host(&server)), p))
                    .child(act_btn(
                        btn("sign-in-cancel", Btn::Secondary, false, p).child("Cancel"),
                        &action,
                        p.popover,
                        cx,
                        move |this, _, cx| {
                            // Back to the options: the server is asked again.
                            this.sign_in_attempt += 1;
                            this.check_server_at(back.clone(), cx);
                        },
                    ));
            }
            SignIn::Unreachable { server } => {
                let server = server.clone();
                let host = signin::host(&server);
                body = body.child(self.server_line(&server, p, cx));
                body = body.child(note(
                    IconName::CircleAlert,
                    p.err,
                    format!("Couldn't reach {host}"),
                    "Check your connection or VPN, then try again.",
                    p,
                ));
                let retry = focus_at(self, 2, cx);
                body = body.child(act_btn(
                    btn("sign-in-retry", Btn::Secondary, false, p).child("Try again"),
                    &retry,
                    p.popover,
                    cx,
                    move |this, _, cx| this.check_server_at(server.clone(), cx),
                ));
            }
            SignIn::NoOptions { server } => {
                let server = server.clone();
                body = body.child(self.server_line(&server, p, cx));
                body = body.child(note(
                    IconName::CircleAlert,
                    p.warn,
                    "No sign-in options are set up yet".into(),
                    "Ask your admin to add one on this server.",
                    p,
                ));
            }
        }
        if let Some(e) = self.sign_in_error.clone() {
            body = body.child(div().text_size(fs()).text_color(p.err).child(e));
        }
        if foot {
            body = body.child(footer(p));
        }
        dialog_shell("sign-in-panel", PANEL_W, p)
            .role(Role::Dialog)
            .child(body)
            .into_any_element()
    }

    /// The address field: the first-time copy (with the chip) and the "or"
    /// divider when nothing is remembered; "Back" when a server is.
    fn address_body(&mut self, back: Option<String>, p: &Pal, cx: &mut Context<Self>) -> Div {
        let mut body = v_flex().w_full().gap(px(12.));
        if back.is_none() {
            // The chip and its full stop stay together, so no line starts with punctuation.
            body = body.child(
                v_flex()
                    .gap(px(4.))
                    .text_size(fs())
                    .text_color(p.dim)
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(4.))
                            .child("Open your organization's Requara in the browser, then choose")
                            .child(
                                h_flex()
                                    .flex_none()
                                    .gap(px(2.))
                                    .items_center()
                                    .child(
                                        h_flex()
                                            .h(px(20.))
                                            .px(px(6.))
                                            .gap(px(4.))
                                            .items_center()
                                            .rounded(px(6.))
                                            .bg(p.raise)
                                            .text_color(p.text)
                                            .child(icon(IconName::Monitor, 12., p.dim))
                                            .child("Open in desktop app"),
                                    )
                                    .child("."),
                            ),
                    )
                    .child("Requara opens here with your sign-in options."),
            );
            body = body.child(
                h_flex()
                    .gap(px(10.))
                    .items_center()
                    .child(div().flex_1().h(px(1.)).bg(p.line))
                    .child(muted("or enter the server address", p))
                    .child(div().flex_1().h(px(1.)).bg(p.line)),
            );
        }
        let checking = false;
        let field = v_flex()
            .gap(px(6.))
            .child(
                div()
                    .text_size(fs())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text)
                    .child("Server address"),
            )
            .child(field(Input::new(&self.server_input)))
            .child(muted("Your admin can tell you the address.", p));
        body = body.child(field);
        let submit = focus_at(self, 2, cx);
        // Nothing to check until an address is typed: Continue is disabled.
        let empty = self.server_input.read(cx).value().trim().is_empty();
        let action = if empty {
            btn_primary_disabled("check-server", p.popover, p)
                .role(Role::Button)
                .aria_description("Type an address first.")
                .child("Continue")
        } else {
            act_btn(
                btn("check-server", Btn::Primary, false, p).child(if checking {
                    "Checking…"
                } else {
                    "Continue"
                }),
                &submit,
                p.popover,
                cx,
                |this, _, cx| this.check_server(cx),
            )
        };
        let mut row = h_flex().w_full().items_center().justify_end().gap(px(8.));
        if let Some(server) = back {
            let back_focus = focus_at(self, 1, cx);
            row = row.child(
                act_btn(
                    btn("sign-in-back", Btn::Ghost, false, p).child("Back"),
                    &back_focus,
                    p.popover,
                    cx,
                    move |this, _, cx| this.check_server_at(server.clone(), cx),
                )
                .mr_auto(),
            );
        }
        body.child(row.child(action))
    }

    /// The sign-in options, one full-width button each (the web's order).
    fn provider_list(
        &mut self,
        server: &str,
        providers: &[Provider],
        p: &Pal,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut list = v_flex().w_full().gap(px(10.));
        for (i, prov) in providers.iter().enumerate() {
            let handle = focus_at(self, 3 + i, cx);
            let line2 = signin::via(prov);
            // The 22 px slot, as on the web: a logo at 18 px with nothing behind
            // it, or the letter square for a provider without a logo.
            let slot = div()
                .flex_none()
                .min_w(px(22.))
                .h(px(22.))
                .flex()
                .items_center()
                .justify_center();
            let mark = match signin::mark(&prov.product, &prov.name) {
                // `svg()` paints one colour: right for the `currentColor` logos.
                signin::Mark::Logo { path, mono: true } => {
                    slot.child(svg().path(path).size(px(18.)).text_color(p.text))
                }
                // `img()` keeps every colour of the full-colour logos.
                signin::Mark::Logo { path, mono: false } => {
                    slot.child(img(path).size(px(18.)).flex_none())
                }
                signin::Mark::Letters { fill, text } => {
                    let small = text.chars().count() > 2;
                    slot.px(px(4.))
                        .rounded(px(6.))
                        .bg(Hsla::from(rgb(fill)))
                        .text_color(Hsla::from(rgb(0xFFFFFF)))
                        .text_size(px(if small { 9. } else { 11. }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(text)
                }
            };
            let label = v_flex()
                .min_w_0()
                .child(
                    div()
                        .text_size(fs())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text)
                        .child(format!("Continue with {}", prov.name)),
                )
                .when(!line2.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.mute)
                            .child(line2.clone()),
                    )
                });
            let (server, provider) = (server.to_string(), prov.clone());
            let button = focus_ring(
                h_flex()
                    .id(SharedString::from(format!("provider-{}", prov.id)))
                    .role(Role::Button)
                    .w_full()
                    .gap(px(10.))
                    .items_center()
                    .justify_center()
                    .px(px(16.))
                    .h(px(if line2.is_empty() { 36. } else { 52. }))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.line2)
                    .cursor_pointer()
                    .hover(move |d| d.bg(p.hover))
                    .child(mark)
                    .child(label),
                &handle,
                p.popover,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.sign_in_with(server.clone(), provider.clone(), cx)
            }));
            list = list.child(button);
        }
        list
    }

    /// Three bars standing in for the options while they load: 36 px, the
    /// last at 70 % width. They pulse, unless Reduce Motion is on.
    fn skeleton(&self, p: &Pal, cx: &Context<Self>) -> Div {
        let still = cx.reduce_motion();
        let bar = |w: Option<f32>| {
            let el = div()
                .h(px(36.))
                .rounded(px(8.))
                .bg(p.raise)
                .when_some(w, |d, w| d.w(relative(w)))
                .when(w.is_none(), |d| d.w_full());
            if still {
                el.into_any_element()
            } else {
                el.with_animation(
                    "sign-in-skeleton",
                    Animation::new(Duration::from_millis(1200)).repeat(),
                    |el, t| el.opacity(0.55 + 0.45 * (1.0 - (2.0 * t - 1.0).abs())),
                )
                .into_any_element()
            }
        };
        v_flex()
            .w_full()
            .gap(px(10.))
            .child(bar(None))
            .child(bar(None))
            .child(bar(Some(0.7)))
    }

    /// The 400 px confirmation before the app switches to another server.
    fn render_switch(&mut self, server: &str, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let current = self
            .settings
            .server_url
            .clone()
            .map(|s| signin::host(&s))
            .unwrap_or_default();
        let new_host = signin::host(server);
        let signed_in = self.client.is_some();
        let org = self
            .org_name
            .clone()
            .unwrap_or_else(|| "your organization".into());
        let cancel = focus_at(self, 0, cx);
        let switch = focus_at(self, 1, cx);
        let target = server.to_string();
        let mut body = v_flex()
            .w_full()
            .gap(px(12.))
            .child(title(format!("Switch to {new_host}?"), p))
            .child(
                div()
                    .text_size(fs())
                    .line_height(px(18.))
                    .text_color(p.dim)
                    .child(format!(
                        "Requara is set up for {current}. Switching shows the sign-in options for the new server. Requests on this computer stay."
                    )),
            );
        if signed_in {
            body = body.child(
                div()
                    .text_size(fs())
                    .line_height(px(18.))
                    .text_color(p.dim)
                    .child(format!("You'll be signed out of {org}.")),
            );
        }
        body = body.child(
            h_flex()
                .w_full()
                .justify_end()
                .gap(px(8.))
                .child(act_btn(
                    btn("switch-cancel", Btn::Secondary, false, p).child("Cancel"),
                    &cancel,
                    p.popover,
                    cx,
                    |this, _, cx| this.close_sign_in(cx),
                ))
                .child(act_btn(
                    btn("switch-confirm", Btn::Primary, false, p)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Switch server"),
                    &switch,
                    p.popover,
                    cx,
                    move |this, _, cx| this.switch_server(target.clone(), cx),
                )),
        );
        dialog_shell("switch-server", SWITCH_W, p)
            .role(Role::AlertDialog)
            .child(body)
            .into_any_element()
    }
}

/// The white-on-panel box both sign-in dialogs share: 24 px padding, 16 px
/// gaps, 12 px radius, the popover fill and a 1 px edge.
fn dialog_shell(id: &'static str, width: f32, p: &Pal) -> Stateful<Div> {
    v_flex()
        .id(id)
        .w(px(width))
        .p(px(24.))
        .gap(px(16.))
        .rounded(px(12.))
        .border_1()
        .border_color(p.line2)
        .bg(p.popover)
        .shadow_lg()
        .text_size(fs())
        .text_color(p.text)
        .occlude()
}
