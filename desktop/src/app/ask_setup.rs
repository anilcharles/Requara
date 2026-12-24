//! "Set up Ask Requara": who answers in the workspace on this computer (#791). The web's
//! counterpart for a whole server is `ProviderSetup.tsx`. A key goes to this computer's keychain
//! and is never shown again; the settings file holds only the address and the ticked models.

use gpui_kit::base::FocusTrapElement as _;
use requara_ask::provider::{Kind, Model, OLLAMA};

use super::ask::{glyph, link, note, reach};
use super::*;
use crate::ask::{Checked, Saved, check, done, forget_key, spawn, test_model};

/// OpenRouter has hundreds; the rest are found with the search.
const SHOWN: usize = 60;
/// From this many, chosen models come first and there is a search.
const LONG: usize = 8;

pub(super) struct Setup {
    on: Kind,
    address: Entity<InputState>,
    key: Entity<InputState>,
    find: Entity<InputState>,
    typed: Entity<InputState>,
    /// Typing another key in place of the stored one.
    replacing: bool,
    removing: bool,
    /// What each provider offered when it was last asked.
    offered: HashMap<&'static str, Vec<Model>>,
    /// The work going on for the provider on screen; another one drops it.
    busy: Option<(Busy, Task<()>)>,
    /// Why a key or address was not kept, the models not listed, a typed one not added.
    error: Option<(Busy, String)>,
    clear_due: bool,
    kept: Option<String>,
    trap: FocusHandle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Busy {
    Check,
    List,
    Test,
}

impl Setup {
    pub fn new(
        subs: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<RequaraApp>,
    ) -> Self {
        let address = text_input("https://llm.example.com/v1", "", subs, window, cx);
        let key = secret_input("sk-ant-…", "", subs, window, cx);
        let find = text_input("Search models", "", subs, window, cx);
        let typed = text_input("Model name", "", subs, window, cx);
        for e in [&address, &key] {
            subs.push(cx.subscribe(e, |this, _, e: &InputEvent, cx| match e {
                InputEvent::PressEnter { .. } => this.setup_check(cx),
                InputEvent::Change => {
                    let s = &mut this.ask.setup;
                    if matches!(s.error, Some((Busy::Check, _))) {
                        s.error = None;
                    }
                }
                _ => {}
            }));
        }
        subs.push(cx.subscribe(&typed, |this, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::PressEnter { .. }) {
                this.setup_test(cx);
            }
        }));
        Setup {
            on: Kind::Anthropic,
            address,
            key,
            find,
            typed,
            replacing: false,
            removing: false,
            offered: HashMap::new(),
            busy: None,
            error: None,
            clear_due: false,
            kept: None,
            trap: cx.focus_handle(),
        }
    }

    #[cfg(test)]
    pub fn address(&self) -> Entity<InputState> {
        self.address.clone()
    }

    fn is_busy(&self, what: Busy) -> bool {
        self.busy.as_ref().is_some_and(|b| b.0 == what)
    }

    fn problem(&self, what: Busy) -> Option<&str> {
        let (at, text) = self.error.as_ref()?;
        (*at == what).then_some(text.as_str())
    }
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Anthropic => "Anthropic",
        Kind::OpenRouter => "OpenRouter",
        Kind::Local => "Local model",
        Kind::Other => "Other address",
    }
}

/// Who a model is listed under in the panel's menu.
pub(super) fn group_name(p: &Saved) -> String {
    match Kind::from_id(&p.id) {
        Some(Kind::Local) => "On this computer".into(),
        Some(Kind::Other) | None => p
            .address
            .split_once("://")
            .map_or(p.address.as_str(), |(_, rest)| rest)
            .split('/')
            .next()
            .unwrap_or_default()
            .to_string(),
        Some(kind) => kind_name(kind).into(),
    }
}

fn model_count(p: Option<&Saved>) -> String {
    match p.map(|p| p.models.len()) {
        None => "Not set up".into(),
        Some(1) => "1 model".into(),
        Some(n) => format!("{n} models"),
    }
}

impl RequaraApp {
    pub(super) fn open_ask_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_dialog(Dialog::AskSetup, window, cx);
        if self.dialog != Some(Dialog::AskSetup) {
            return;
        }
        // The provider in use, or the first.
        let on = self
            .ask
            .mine
            .providers
            .iter()
            .find(|p| !p.models.is_empty());
        let on = on
            .and_then(|p| Kind::from_id(&p.id))
            .unwrap_or(Kind::Anthropic);
        self.setup_show(on, window, cx);
    }

    /// Shows one provider, with nothing typed.
    fn setup_show(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self.ask.mine.provider(kind.id()).cloned();
        let s = &mut self.ask.setup;
        s.on = kind;
        s.replacing = false;
        s.removing = false;
        s.busy = None;
        s.error = None;
        let address = match &saved {
            Some(p) => p.address.as_str(),
            None if kind == Kind::Local => OLLAMA,
            None => "",
        };
        let hint = match kind {
            Kind::Anthropic => "sk-ant-…",
            Kind::OpenRouter => "sk-or-…",
            _ => "Optional",
        };
        s.address
            .update(cx, |i, cx| i.set_value(address, window, cx));
        s.key.update(cx, |i, cx| {
            i.set_value("", window, cx);
            i.set_placeholder(hint, window, cx);
        });
        for e in [&s.find, &s.typed] {
            e.update(cx, |i, cx| i.set_value("", window, cx));
        }
        let field = if kind.has_address() {
            &s.address
        } else {
            &s.key
        };
        if saved.is_none() {
            field.update(cx, |i, cx| i.focus(window, cx));
        } else {
            window.focus(&s.trap, cx);
        }
        if saved.is_some() && !self.ask.setup.offered.contains_key(kind.id()) {
            self.setup_run(Busy::List, String::new(), String::new(), cx);
        }
        cx.notify();
    }

    /// The window closed: a key that was typed and not checked is forgotten.
    pub(super) fn setup_closed(&mut self) {
        self.ask.setup.busy = None;
        self.ask.setup.clear_due = true;
        self.ask.focus_due = self.ask.open;
    }

    /// Before each frame: typed text that has served its purpose goes.
    pub(super) fn sync_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = &mut self.ask.setup;
        if std::mem::take(&mut s.clear_due) {
            for e in [&s.key, &s.typed] {
                e.update(cx, |i, cx| i.set_value("", window, cx));
            }
        }
        // The address as it is kept: without a last slash, for one.
        if let Some(address) = s.kept.take() {
            s.address
                .update(cx, |i, cx| i.set_value(address, window, cx));
        }
    }

    /// Another address than the kept one: another service, with another key.
    fn setup_moved(&self, cx: &App) -> bool {
        let s = &self.ask.setup;
        let typed = s.address.read(cx).value();
        s.on.has_address()
            && self
                .ask
                .mine
                .provider(s.on.id())
                .is_some_and(|p| p.address != typed.trim())
    }

    fn setup_can_check(&self, cx: &App) -> bool {
        let s = &self.ask.setup;
        let needed = if s.on.needs_key() { &s.key } else { &s.address };
        s.busy.as_ref().is_none_or(|b| b.0 == Busy::List)
            && !needed.read(cx).value().trim().is_empty()
    }

    fn setup_check(&mut self, cx: &mut Context<Self>) {
        if !self.setup_can_check(cx) {
            return;
        }
        let s = &self.ask.setup;
        let address = s.address.read(cx).value().to_string();
        let key = match s.on {
            Kind::Local => String::new(),
            _ => s.key.read(cx).value().to_string(),
        };
        self.setup_run(Busy::Check, address, key, cx);
    }

    /// Asks the provider for its models: with what was typed, or to list them, with what is kept.
    fn setup_run(&mut self, what: Busy, address: String, key: String, cx: &mut Context<Self>) {
        let kind = self.ask.setup.on;
        let saved = self.ask.mine.provider(kind.id()).cloned();
        let address = match &saved {
            Some(p) if what == Busy::List => p.address.clone(),
            _ => address,
        };
        let work = spawn(check(kind, address, key, saved));
        self.ask.setup.error = None;
        let task = cx.spawn(async move |this, cx| {
            let r = done(work).await;
            let _ = this.update(cx, |this, cx| {
                this.ask.setup.busy = None;
                match r {
                    Ok(Ok(c)) => this.setup_checked(kind, c),
                    Ok(Err(e)) => this.ask.setup.error = Some((what, sentence(&e.message))),
                    Err(_) => {
                        this.ask.setup.error = Some((what, "The check was interrupted.".into()))
                    }
                }
                cx.notify();
            });
        });
        self.ask.setup.busy = Some((what, task));
        cx.notify();
    }

    fn setup_checked(&mut self, kind: Kind, c: Checked) {
        let mine = &mut self.ask.mine;
        mine.checked(kind.id(), &c.address, c.new_key, c.has_key);
        self.ask.setup.kept = Some(c.address);
        self.ask.setup.offered.insert(kind.id(), c.models);
        self.ask.setup.replacing = false;
        self.ask.setup.clear_due = true;
        self.save_ask();
    }

    fn setup_test(&mut self, cx: &mut Context<Self>) {
        let s = &self.ask.setup;
        let model = s.typed.read(cx).value().trim().to_string();
        let kind = s.on;
        let Some(saved) = self.ask.mine.provider(kind.id()).cloned() else {
            return;
        };
        if model.is_empty() || s.busy.is_some() {
            return;
        }
        let work = spawn(test_model(kind, saved, model.clone()));
        self.ask.setup.error = None;
        let task = cx.spawn(async move |this, cx| {
            let r = done(work).await;
            let _ = this.update(cx, |this, cx| {
                this.ask.setup.busy = None;
                match r {
                    Ok(Ok(())) => {
                        this.ask.setup.clear_due = true;
                        let m = Model {
                            id: model.clone(),
                            name: model,
                            ..Default::default()
                        };
                        this.setup_tick(kind, m, Some(true), cx);
                    }
                    Ok(Err(e)) => {
                        this.ask.setup.error = Some((Busy::Test, sentence(&e.message)));
                    }
                    Err(_) => {
                        this.ask.setup.error =
                            Some((Busy::Test, "The test was interrupted.".into()));
                    }
                }
                cx.notify();
            });
        });
        self.ask.setup.busy = Some((Busy::Test, task));
        cx.notify();
    }

    /// Lists a model in the panel, or takes it out.
    fn setup_tick(&mut self, kind: Kind, m: Model, on: Option<bool>, cx: &mut Context<Self>) {
        let mut providers = self.ask.mine.providers.iter_mut();
        if let Some(p) = providers.find(|p| p.id == kind.id()) {
            let was = p.models.iter().any(|x| x.id == m.id);
            p.models.retain(|x| x.id != m.id);
            if on.unwrap_or(!was) {
                p.models.push(m);
            }
            self.save_ask();
        }
        cx.notify();
    }

    fn setup_remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kind = self.ask.setup.on;
        let had_key = self.ask.mine.provider(kind.id()).is_some_and(|p| p.has_key);
        self.ask.mine.providers.retain(|p| p.id != kind.id());
        self.ask.setup.offered.remove(kind.id());
        self.save_ask();
        if had_key {
            cx.background_executor()
                .spawn(async move { forget_key(kind.id()) })
                .detach();
        }
        self.setup_show(kind, window, cx);
    }

    pub(super) fn render_ask_setup(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let on = self.ask.setup.on;
        let ready = self.ask.mine.ready();
        let mut list = v_flex()
            .w(px(200.))
            .flex_none()
            .p(px(10.))
            .gap(px(2.))
            .border_r_1()
            .border_color(p.line);
        for kind in Kind::ALL {
            let saved = self.ask.mine.provider(kind.id());
            let picked = kind == on;
            let icon = match kind {
                Kind::Local => "laptop",
                Kind::Other => "globe",
                _ => "key",
            };
            let hover = p.hover;
            list = list.child(
                reach(
                    h_flex().id(SharedString::from(format!("setup:{}", kind.id()))),
                    kind_name(kind),
                )
                .aria_selected(picked)
                .w_full()
                .px(px(10.))
                .py(px(6.))
                .gap(px(10.))
                .items_center()
                .rounded(px(8.))
                .border_1()
                .border_color(if picked {
                    p.control_line
                } else {
                    transparent_black()
                })
                .when(picked, |d| d.bg(p.select))
                .when(!picked, |d| d.hover(move |d| d.bg(hover)))
                .child(glyph(icon, 15., p.text))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .line_height(px(16.))
                        .child(div().font_weight(FontWeight::MEDIUM).child(kind_name(kind)))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.mute)
                                .child(model_count(saved)),
                        ),
                )
                .when(saved.is_some_and(|s| !s.models.is_empty()), |d| {
                    d.child(glyph("check", 14., rgb(tok().ok_text).into()))
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.ask.setup.on != kind {
                        this.setup_show(kind, window, cx);
                    }
                })),
            );
        }
        let pane = if self.ask.setup.removing {
            self.setup_removing(p, cx)
        } else {
            self.setup_pane(p, cx)
        };
        let trap = self.ask.setup.trap.clone();
        let done = if ready {
            reach(btn("setup-done", Btn::Primary, false, p), "Done")
                .child("Done")
                .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))
        } else {
            btn_primary_disabled("setup-done", p.popover, p).child("Done")
        };
        style::dialog(720., p)
            .id("ask-setup")
            .debug_selector(|| "ask-setup".into())
            .p_0()
            .gap_0()
            .child(
                h_flex()
                    .flex_none()
                    .items_start()
                    .px(px(20.))
                    .pt(px(16.))
                    .pb(px(14.))
                    .border_b_1()
                    .border_color(p.line)
                    .child(
                        v_flex()
                            .flex_1()
                            .gap(px(4.))
                            .child(dialog_title("Set up Ask Requara", p))
                            .child(div().text_color(p.dim).child(
                                "Choose who answers in workspaces kept on this computer. You can \
                                 add more than one.",
                            )),
                    )
                    .child(self.close_button(p, cx)),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(196.))
                    .items_stretch()
                    .child(list)
                    .child(
                        v_flex()
                            .id("setup-pane")
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .px(px(20.))
                            .py(px(16.))
                            .gap(px(16.))
                            .children(pane),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .px(px(20.))
                    .py(px(12.))
                    .gap(px(12.))
                    .items_center()
                    .border_t_1()
                    .border_color(p.line)
                    .child(div().flex_1().text_color(p.dim).child(if ready {
                        "Secret values are never sent to a provider."
                    } else {
                        "Set up one provider to start asking."
                    }))
                    .child(done),
            )
            .role(Role::Dialog)
            .aria_label("Set up Ask Requara")
            .focus_trap("ask-setup", &trap)
            .into_any_element()
    }

    fn setup_removing(&self, p: &Pal, cx: &Context<Self>) -> Vec<AnyElement> {
        let id = self.ask.setup.on.id();
        let has_key = self.ask.mine.provider(id).is_some_and(|s| s.has_key);
        let others = self
            .ask
            .mine
            .providers
            .iter()
            .any(|s| s.id != id && !s.models.is_empty());
        let (ask, act) = if has_key {
            ("Remove the key?", "Remove key")
        } else {
            ("Remove this provider?", "Remove")
        };
        let then = if others {
            "Its models leave the panel."
        } else {
            "This is the only provider, so you can't ask until you set one up again."
        };
        let fill: Hsla = rgb(tok().danger_fill).into();
        vec![
            note(
                p.warn,
                v_flex().gap(px(8.)).child(format!("{ask} {then}")).child(
                    h_flex()
                        .gap(px(8.))
                        .child(
                            reach(btn("setup-keep", Btn::Secondary, false, p), "Cancel")
                                .child("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ask.setup.removing = false;
                                    cx.notify();
                                })),
                        )
                        .child(
                            reach(btn("setup-remove-now", Btn::Primary, false, p), act)
                                .bg(fill)
                                .child(act)
                                .on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.setup_remove(window, cx)
                                    }),
                                ),
                        ),
                ),
            )
            .into_any_element(),
        ]
    }

    fn setup_pane(&self, p: &Pal, cx: &Context<Self>) -> Vec<AnyElement> {
        let s = &self.ask.setup;
        let kind = s.on;
        let saved = self.ask.mine.provider(kind.id());
        let moved = self.setup_moved(cx);
        let stored = saved.is_some_and(|s| s.has_key);
        let still = cx.reduce_motion();
        let checking = s.is_busy(Busy::Check);
        let label = |t: &'static str| {
            div()
                .mb(px(6.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.dim)
                .child(t)
        };
        let small = |t: &'static str| div().mt(px(6.)).text_color(p.mute).child(t);
        let line = || h_flex().w_full().gap(px(8.)).items_center();
        let check_btn = || {
            let name = if kind.needs_key() {
                "Check key"
            } else {
                "Check"
            };
            let b = btn("setup-check", Btn::Secondary, false, p).h(px(30.));
            if checking {
                b.child(style::spinner_arc("setup-checking", p.dim, still))
                    .child(name)
            } else if self.setup_can_check(cx) {
                reach(b, name)
                    .child(name)
                    .on_click(cx.listener(|this, _, _, cx| this.setup_check(cx)))
            } else {
                b.opacity(DISABLED).child(name)
            }
        };
        let not_saved = s.problem(Busy::Check).map(|text| {
            let title = match kind {
                Kind::Local => "Not connected.",
                _ if kind.needs_key() => "Key not saved.",
                _ => "Not saved.",
            };
            let fix = if kind == Kind::Local && text.starts_with("Nothing answered") {
                " Start Ollama and check again."
            } else {
                ""
            };
            problem(title, format!("{text}{fix}"), p).mt(px(10.))
        });
        let mut out: Vec<AnyElement> = vec![];
        let mut not_saved = not_saved;
        if kind.has_address() {
            let local = kind == Kind::Local;
            out.push(
                div()
                    .child(label("Address"))
                    .child(
                        line()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(MONO)
                                    .child(field(Input::new(&s.address)).aria_label("Address")),
                            )
                            .when(local, |d| d.child(check_btn())),
                    )
                    .when(local, |d| d.children(not_saved.take()))
                    .child(small(if local {
                        "Ollama uses port 11434."
                    } else {
                        "Ends in /v1 for most services."
                    }))
                    .into_any_element(),
            );
        }
        if kind != Kind::Local {
            let ask_key = !stored || s.replacing || moved;
            let row = if ask_key {
                line()
                    .child(
                        div().flex_1().min_w_0().font_family(MONO).child(
                            field(Input::new(&s.key))
                                .mask_toggle()
                                .aria_label("API key"),
                        ),
                    )
                    .child(check_btn())
                    .when(s.replacing && !moved, |d| {
                        d.child(
                            reach(btn("setup-as-was", Btn::Ghost, false, p), "Cancel")
                                .child("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let s = &mut this.ask.setup;
                                    s.replacing = false;
                                    s.error = None;
                                    s.clear_due = true;
                                    cx.notify();
                                })),
                        )
                    })
            } else {
                let added = saved.map_or("", |s| s.key_added.as_str());
                line()
                    .child(
                        h_flex()
                            .flex_none()
                            .h(px(24.))
                            .px(px(8.))
                            .gap(px(6.))
                            .items_center()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(p.line2)
                            .child(glyph("check", 13., rgb(tok().ok_text).into()))
                            .child("Stored"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_color(p.dim)
                            .when(!added.is_empty(), |d| d.child(format!("Added {added}"))),
                    )
                    .child(
                        reach(btn("setup-replace", Btn::Secondary, false, p), "Replace")
                            .h(px(24.))
                            .child("Replace")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.ask.setup.replacing = true;
                                let key = this.ask.setup.key.clone();
                                key.update(cx, |i, cx| i.focus(window, cx));
                                cx.notify();
                            })),
                    )
                    .child(self.setup_remove_btn("Remove", p, cx))
            };
            out.push(
                div()
                    .child(label("API key"))
                    .child(row)
                    .children(not_saved)
                    .when(ask_key, |d| {
                        d.child(small(if moved && stored {
                            "The stored key is removed when the address changes, so it never goes \
                             to another service."
                        } else {
                            "Kept in this computer's keychain. You pay the provider for what you ask."
                        }))
                    })
                    .into_any_element(),
            );
        }
        out.push(
            div()
                .child(label("Models to list in the panel"))
                .children(self.setup_models(saved.filter(|_| !moved), p, cx))
                .into_any_element(),
        );
        if saved.is_some() && !stored && !moved {
            out.push(
                h_flex()
                    .child(self.setup_remove_btn("Remove this provider", p, cx))
                    .into_any_element(),
            );
        }
        out
    }

    fn setup_remove_btn(&self, text: &'static str, p: &Pal, cx: &Context<Self>) -> Stateful<Div> {
        reach(btn("setup-remove", Btn::Secondary, false, p), text)
            .h(px(24.))
            .child(text)
            .on_click(cx.listener(|this, _, _, cx| {
                this.ask.setup.removing = true;
                cx.notify();
            }))
    }

    fn setup_models(&self, saved: Option<&Saved>, p: &Pal, cx: &Context<Self>) -> Vec<AnyElement> {
        let s = &self.ask.setup;
        let kind = s.on;
        let quiet = |t: String| {
            div()
                .mt(px(6.))
                .text_color(p.mute)
                .child(t)
                .into_any_element()
        };
        let Some(saved) = saved else {
            let what = if kind.needs_key() { "key" } else { "address" };
            let text = format!("Check the {what} to see its models.");
            return vec![div().text_color(p.mute).child(text).into_any_element()];
        };
        let still = cx.reduce_motion();
        let offered = s.offered.get(kind.id());
        let mut out: Vec<AnyElement> = vec![];
        if s.is_busy(Busy::List) && offered.is_none() {
            out.push(
                h_flex()
                    .mb(px(8.))
                    .child(style::spinner_arc("setup-listing", p.dim, still))
                    .into_any_element(),
            );
        }
        if let Some(text) = s.problem(Busy::List) {
            out.push(
                note(
                    p.err,
                    v_flex()
                        .items_start()
                        .gap(px(2.))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Couldn't list the models."),
                        )
                        .child(text.to_string())
                        .child(link("setup-again", "Try again", p).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.setup_run(Busy::List, String::new(), String::new(), cx)
                            },
                        ))),
                )
                .mb(px(10.))
                .into_any_element(),
            );
        }
        let listed = offered.map_or(&[][..], Vec::as_slice);
        // A ticked model that the provider doesn't list any more can still be unticked.
        let gone = |m: &&Model| !listed.iter().any(|x| x.id == m.id);
        let all: Vec<&Model> = saved.models.iter().filter(gone).chain(listed).collect();
        let picked = |m: &Model| saved.models.iter().any(|x| x.id == m.id);
        let words = s.find.read(cx).value().trim().to_lowercase();
        let long = all.len() > LONG;
        let mut rows: Vec<&Model> = all
            .iter()
            .filter(|m| {
                !long
                    || format!("{} {}", m.name, m.id)
                        .to_lowercase()
                        .contains(&words)
            })
            .copied()
            .collect();
        if long && words.is_empty() {
            rows.sort_by_key(|m| !picked(m));
        }
        if !all.is_empty() {
            out.push(
                v_flex()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.line2)
                    .overflow_hidden()
                    .when(long, |d| {
                        d.child(
                            div()
                                .p(px(6.))
                                .border_b_1()
                                .border_color(p.line)
                                .child(field(Input::new(&s.find)).aria_label("Search models")),
                        )
                    })
                    .child(
                        v_flex()
                            .id("setup-models")
                            .max_h(px(216.))
                            .overflow_y_scroll()
                            .children(
                                rows.iter()
                                    .take(SHOWN)
                                    .map(|m| model_row(kind, m, picked(m), p, cx)),
                            )
                            .when(rows.is_empty(), |d| {
                                d.child(
                                    div()
                                        .p(px(10.))
                                        .text_color(p.mute)
                                        .child("Nothing matches."),
                                )
                            }),
                    )
                    .into_any_element(),
            );
        }
        if rows.len() > SHOWN {
            out.push(quiet(format!(
                "{} more. Search to find them.",
                rows.len() - SHOWN
            )));
        }
        if !all.is_empty() && saved.models.is_empty() {
            out.push(quiet("Tick the models you want to choose from.".into()));
        }
        if offered.is_some_and(Vec::is_empty) {
            let test = btn("setup-test", Btn::Secondary, false, p).h(px(30.));
            let test = if s.is_busy(Busy::Test) {
                test.child(style::spinner_arc("setup-testing", p.dim, still))
                    .child("Test")
            } else if s.typed.read(cx).value().trim().is_empty() {
                test.opacity(DISABLED).child("Test")
            } else {
                reach(test, "Test")
                    .child("Test")
                    .on_click(cx.listener(|this, _, _, cx| this.setup_test(cx)))
            };
            out.push(
                h_flex()
                    .when(!all.is_empty(), |d| d.mt(px(10.)))
                    .gap(px(8.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(MONO)
                            .child(field(Input::new(&s.typed)).aria_label("Model name")),
                    )
                    .child(test)
                    .into_any_element(),
            );
            out.push(match s.problem(Busy::Test) {
                Some(text) => problem("Not added.", text.to_string(), p)
                    .mt(px(10.))
                    .into_any_element(),
                None => quiet(
                    "This service doesn't list its models. Type a name; Test checks that it \
                     answers and can use tools."
                        .into(),
                ),
            });
        }
        out
    }
}

fn model_row(
    kind: Kind,
    m: &Model,
    picked: bool,
    p: &Pal,
    cx: &Context<RequaraApp>,
) -> Stateful<Div> {
    let id = SharedString::from(format!("setup-model:{}", m.id));
    let can = m.tools != Some(false);
    let detail = match (can, m.efforts.is_empty()) {
        (false, _) => "Can't use tools",
        (true, false) => "Effort",
        _ => "",
    };
    let (model, hover) = (m.clone(), p.hover);
    let row = h_flex().id(id).flex_none().w_full().px(px(12.)).h(px(32.));
    let row = if can {
        let on = if picked {
            Toggled::True
        } else {
            Toggled::False
        };
        reach(row, m.name.clone())
            .role(Role::CheckBox)
            .aria_toggled(on)
            .hover(move |d| d.bg(hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.setup_tick(kind, model.clone(), None, cx);
            }))
    } else {
        row.text_color(p.mute)
    };
    row.gap(px(10.))
        .items_center()
        .child(checkbox(("tick", 0usize), picked, p).when(!can, |d| d.opacity(DISABLED)))
        .child(div().flex_1().min_w_0().truncate().child(m.name.clone()))
        .child(
            div()
                .flex_none()
                .text_size(px(12.))
                .text_color(p.mute)
                .child(detail),
        )
}

fn problem(title: &'static str, text: String, p: &Pal) -> Div {
    note(
        p.err,
        v_flex()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(text),
    )
}

/// With its full stop: the reasons come without one.
fn sentence(text: &str) -> String {
    match text.ends_with(['.', '!', '?']) {
        true => text.to_string(),
        false => format!("{text}."),
    }
}
