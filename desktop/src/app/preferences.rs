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

fn help(text: impl Into<SharedString>, p: &Pal) -> Div {
    div().text_size(fs()).text_color(p.mute).child(text.into())
}

/// The MCP scopes the card offers, and whether a new key starts with each one.
/// `runs:write` starts off (the web's default).
pub(super) const MCP_SCOPES: [(&str, bool); 6] = [
    ("collections:read", true),
    ("collections:write", false),
    ("environments:read", true),
    ("environments:write", false),
    ("history:read", true),
    ("runs:write", false),
];

/// The key expiry choices: days and the label.
pub(super) const MCP_EXPIRES: [(i64, &str); 3] =
    [(90, "In 90 days"), (30, "In 30 days"), (365, "In 1 year")];

/// The releases page: where "Install it" goes for a system without a download.
pub(super) const CLI_RELEASES: &str =
    "https://github.com/anilcharles/Requara/releases?q=server-v&expanded=true";

/// The state of the AI assistants card: the setup's fields and its key.
pub(super) struct McpState {
    /// The scopes ticked for the next key.
    pub(super) scopes: Vec<String>,
    /// Expiry in days.
    pub(super) days: i64,
    /// The assistant the command is written for.
    pub(super) assistant: &'static str,
    /// The key name field, made when the switch first turns on.
    pub(super) name: Option<Entity<InputState>>,
    subs: Vec<Subscription>,
    /// The key just made: the command shows it, once.
    pub(super) created: Option<crate::api::CreatedKey>,
    pub(super) busy: bool,
    pub(super) error: Option<String>,
    pub(super) copied: bool,
}

impl Default for McpState {
    fn default() -> Self {
        Self {
            scopes: vec![],
            days: 90,
            assistant: MCP_ASSISTANTS[0].0,
            name: None,
            subs: vec![],
            created: None,
            busy: false,
            error: None,
            copied: false,
        }
    }
}

/// The assistants the card writes the command for: the program's name and the
/// label. Both take the same arguments after their own name.
pub(super) const MCP_ASSISTANTS: [(&str, &str); 2] =
    [("claude", "Claude Code"), ("codex", "Codex")];

/// The command that adds the MCP server to an assistant.
pub(super) fn mcp_command(assistant: &str, server: &str, key: &str) -> String {
    format!("{assistant} mcp add requara -- requara-cli mcp --server {server} --key {key}")
}

/// The requara-cli download for a system, from the server's own download
/// files (as the web's `cliDownloadUrl`). A system with none goes to the releases page.
pub(super) fn cli_download_url(server: &str, os: &str, arch: &str) -> String {
    let cpu = match arch {
        "aarch64" => "arm64",
        "x86_64" => "amd64",
        _ => "",
    };
    let file = |name: String| format!("{server}/api/downloads/requara-cli-{name}");
    match os {
        "windows" => file("windows-amd64.zip".into()),
        "macos" if !cpu.is_empty() => file(format!("darwin-{cpu}.tar.gz")),
        "linux" if !cpu.is_empty() => file(format!("linux-{cpu}.tar.gz")),
        _ => CLI_RELEASES.to_string(),
    }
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

        let mcp = self.render_mcp_card(p, cx);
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
        let ready: Vec<_> = self
            .ask
            .mine
            .providers
            .iter()
            .filter(|s| !s.models.is_empty())
            .collect();
        let who = match ready.is_empty() {
            true => "Choose who answers in workspaces kept on this computer.".to_string(),
            false => ready
                .iter()
                .map(|s| ask_setup::group_name(s))
                .collect::<Vec<_>>()
                .join(", "),
        };
        let ask = card("Ask Requara", p).child(
            row(true, p)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(label("Providers"))
                        .child(help(who, p)),
                )
                .child(
                    ask::reach(
                        btn("pref-ask", Btn::Secondary, false, p),
                        "Set up providers",
                    )
                    .child("Set up providers…")
                    .on_click(cx.listener(|this, _, window, cx| this.open_ask_setup(window, cx))),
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
                            .child(updates)
                            .child(ask)
                            .child(mcp),
                    ),
            )
            .into_any_element()
    }
    /// The setup's key name field and default scopes, made where there is a
    /// window: when Settings opens (access may already be on) and when the
    /// switch turns on.
    pub(super) fn ensure_mcp_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mcp.name.is_none() {
            let name = text_input(
                "AI assistant on laptop",
                "AI assistant on laptop",
                &mut self.mcp.subs,
                window,
                cx,
            );
            self.mcp.name = Some(name);
        }
        if self.mcp.scopes.is_empty() {
            self.mcp.scopes = MCP_SCOPES
                .iter()
                .filter(|(_, on)| *on)
                .map(|(s, _)| s.to_string())
                .collect();
        }
    }

    /// Turns MCP access on or off for the signed-in person. On: the setup
    /// opens, with its key name field made now (it needs the window).
    fn toggle_mcp(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.client.is_none() {
            return;
        }
        if on {
            self.ensure_mcp_fields(window, cx);
        }
        // Show the change now; put it back if the server refuses.
        if let Load::Ready((me, _)) = &mut self.me {
            me.prefs.mcp_access = on;
        }
        self.mcp.error = None;
        self.fetch(
            cx,
            move |c| c.set_mcp_access(on),
            move |this, r| {
                if let Err(e) = r {
                    let _ = e;
                    // Only if no newer toggle has changed it since.
                    if let Load::Ready((me, _)) = &mut this.me
                        && me.prefs.mcp_access == on
                    {
                        me.prefs.mcp_access = !on;
                    }
                    this.mcp.error =
                        Some("Couldn't save. Check your connection and try again.".into());
                }
            },
        );
        cx.notify();
    }

    fn toggle_mcp_scope(&mut self, scope: &str, cx: &mut Context<Self>) {
        let scope = scope.to_string();
        if let Some(i) = self.mcp.scopes.iter().position(|s| *s == scope) {
            self.mcp.scopes.remove(i);
        } else {
            self.mcp.scopes.push(scope);
        }
        cx.notify();
    }

    /// Makes the key for the MCP command. The web's wording for a refusal.
    fn create_mcp_key(&mut self, cx: &mut Context<Self>) {
        if self.mcp.busy || self.mcp.scopes.is_empty() {
            return;
        }
        let name = self
            .mcp
            .name
            .as_ref()
            .map(|n| n.read(cx).value().trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "AI assistant on laptop".into());
        let (scopes, days) = (self.mcp.scopes.clone(), self.mcp.days);
        self.mcp.busy = true;
        self.mcp.error = None;
        self.fetch(
            cx,
            move |c| c.create_key(&name, &scopes, days),
            |this, r| {
                this.mcp.busy = false;
                match r {
                    Ok(key) => {
                        this.mcp.created = Some(key);
                        // The command changed, so it has not been copied.
                        this.mcp.copied = false;
                    }
                    Err(_) => {
                        this.mcp.error = Some(
                            "Couldn't create the key. You may not have permission to create API keys; ask your admin."
                                .into(),
                        )
                    }
                }
            },
        );
        cx.notify();
    }

    /// The AI assistants card: the MCP access switch, and the setup under it
    /// while it is on.
    fn render_mcp_card(&self, p: &Pal, cx: &mut Context<Self>) -> Div {
        let signed_in = self.client.is_some();
        let on = matches!(&self.me, Load::Ready((me, _)) if me.prefs.mcp_access);
        let text = if signed_in {
            "Let Claude Code, Codex and other MCP clients read and change your collections, environments and history with an API key."
        } else {
            "MCP access needs a server sign-in. Sign in to your organization to turn it on."
        };
        let toggle = switch(
            "pref-mcp-access",
            "MCP access",
            on,
            &self.updater.mcp_switch,
            p.popover,
            p,
        );
        let toggle = if signed_in {
            toggle
                .on_click(cx.listener(move |this, _, window, cx| this.toggle_mcp(!on, window, cx)))
                .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                    if switch_key(e.keystroke.key.as_str()) {
                        cx.stop_propagation();
                        this.toggle_mcp(!on, window, cx);
                    }
                }))
        } else {
            toggle
        };
        let mut body = v_flex().child(
            row(false, p)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(label("MCP access"))
                        .child(help(text, p)),
                )
                .child(toggle),
        );
        if let Some(e) = self.mcp.error.clone() {
            body = body.child(
                div()
                    .px_5()
                    .pb_2()
                    .text_sm()
                    .text_color(rgb(tok().err))
                    .child(e),
            );
        }
        if on && signed_in {
            body = body.child(self.render_mcp_setup(p, cx));
        }
        card("AI assistants", p).child(body)
    }

    /// The two steps under the switch: make a key, then run the command.
    fn render_mcp_setup(&self, p: &Pal, cx: &mut Context<Self>) -> Div {
        let server = self
            .client
            .as_ref()
            .map(|c| c.base().to_string())
            .unwrap_or_default();
        let key = self
            .mcp
            .created
            .as_ref()
            .map(|k| k.key.clone())
            .unwrap_or_else(|| "<key>".into());
        let command = mcp_command(self.mcp.assistant, &server, &key);
        let cli = cli_download_url(&server, std::env::consts::OS, std::env::consts::ARCH);
        let s = &self.mcp;

        let step = |n: &'static str, title: &'static str| {
            h_flex()
                .gap_3()
                .child(
                    div()
                        .flex_none()
                        .size(px(20.))
                        .rounded_full()
                        .border_1()
                        .border_color(p.line2)
                        .text_xs()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(n),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
        };

        let mut first = v_flex()
            .gap_2()
            .pl(px(32.))
            .child(step("1", "Create an API key for it"));
        if let Some(created) = &s.created {
            first = first.child(div().text_sm().text_color(p.mute).child(format!(
                "Key created: {} · {}",
                created.api_key.name,
                created.api_key.scopes.join(" · ")
            )));
        } else {
            let mut scopes = v_flex().gap_1p5();
            for (scope, _) in MCP_SCOPES {
                let checked = s.scopes.iter().any(|x| x == scope);
                let scope_name = scope.to_string();
                scopes = scopes.child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .child(checkbox(format!("mcp-scope-{scope}"), checked, p).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.toggle_mcp_scope(&scope_name, cx)
                            }),
                        ))
                        .child(div().font_family(MONO).child(scope)),
                );
            }
            let mut days = h_flex().gap_1p5();
            for (d, text) in MCP_EXPIRES {
                let picked = s.days == d;
                days = days.child(
                    btn(
                        format!("mcp-days-{d}"),
                        if picked { Btn::Primary } else { Btn::Secondary },
                        false,
                        p,
                    )
                    .child(text)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mcp.days = d;
                        cx.notify();
                    })),
                );
            }
            first = first.child(scopes).child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .children(
                        s.name
                            .clone()
                            .map(|n| div().w(px(220.)).child(field(Input::new(&n)))),
                    )
                    .child(days)
                    .child(
                        btn("mcp-create-key", Btn::Primary, false, p)
                            .when(s.busy || s.scopes.is_empty(), |d| d.opacity(0.5))
                            .child(if s.busy { "Creating…" } else { "Create key" })
                            .on_click(cx.listener(|this, _, _, cx| this.create_mcp_key(cx))),
                    ),
            );
        }

        let copied = s.copied;
        let mut assistants = h_flex().gap_1p5();
        for (program, text) in MCP_ASSISTANTS {
            let picked = s.assistant == program;
            assistants = assistants.child(
                btn(
                    format!("mcp-assistant-{program}"),
                    if picked { Btn::Primary } else { Btn::Secondary },
                    false,
                    p,
                )
                .child(text)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.mcp.assistant = program;
                    this.mcp.copied = false;
                    cx.notify();
                })),
            );
        }
        let mut second = v_flex()
            .gap_2()
            .pl(px(32.))
            .child(step("2", "Run this in a terminal"))
            .child(assistants)
            .child(
                h_flex()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(p.line2)
                    .bg(p.raise)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(MONO)
                            .text_xs()
                            .child(command.clone()),
                    )
                    .child(
                        btn("mcp-copy", Btn::Secondary, false, p)
                            .child(if copied { "Copied" } else { "Copy" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
                                this.mcp.copied = true;
                                cx.notify();
                            })),
                    ),
            );
        second = if s.created.is_some() {
            second.child(div().text_sm().text_color(rgb(tok().warn)).child(
                "Copy it now. The key won't be shown again; if you lose it, create a new one.",
            ))
        } else {
            second.child(
                h_flex()
                    .gap_1()
                    .text_sm()
                    .text_color(p.mute)
                    .child("Needs requara-cli.")
                    .child(
                        // A button, so it takes the keyboard and shows its focus ring.
                        Button::new("mcp-install")
                            .ghost()
                            .small()
                            .label("Install it")
                            .on_click(move |_, _, _| {
                                let _ = open::that_detached(&cli);
                            }),
                    ),
            )
        };

        v_flex()
            .gap_5()
            .px_5()
            .py_4()
            .border_t_1()
            .border_color(p.line)
            .child(first)
            .child(second)
    }
}

#[cfg(test)]
mod mcp_tests {
    use super::{CLI_RELEASES, cli_download_url, mcp_command};

    #[test]
    fn the_command_names_this_server_and_the_key() {
        assert_eq!(
            mcp_command("claude", "https://requara.example", "rq_key"),
            "claude mcp add requara -- requara-cli mcp --server https://requara.example --key rq_key"
        );
        assert_eq!(
            mcp_command("codex", "https://requara.example", "rq_key"),
            "codex mcp add requara -- requara-cli mcp --server https://requara.example --key rq_key"
        );
    }

    #[test]
    fn each_system_gets_its_own_download_and_others_the_releases_page() {
        let s = "https://requara.example";
        assert_eq!(
            cli_download_url(s, "macos", "aarch64"),
            "https://requara.example/api/downloads/requara-cli-darwin-arm64.tar.gz"
        );
        assert_eq!(
            cli_download_url(s, "macos", "x86_64"),
            "https://requara.example/api/downloads/requara-cli-darwin-amd64.tar.gz"
        );
        assert_eq!(
            cli_download_url(s, "linux", "x86_64"),
            "https://requara.example/api/downloads/requara-cli-linux-amd64.tar.gz"
        );
        assert_eq!(
            cli_download_url(s, "windows", "x86_64"),
            "https://requara.example/api/downloads/requara-cli-windows-amd64.zip"
        );
        assert_eq!(cli_download_url(s, "freebsd", "x86_64"), CLI_RELEASES);
        assert_eq!(cli_download_url(s, "linux", "riscv64"), CLI_RELEASES);
    }
}
