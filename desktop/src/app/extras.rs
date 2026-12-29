//! What the web app has around the request editor: search (⌘K), Share
//! (members and invites), Code (the request in other languages), Cookies,
//! Monitors and Examples (saved responses).

use gpui_kit::base::FocusTrapElement as _;

use super::*;
use crate::api::{Cookie, Example, Member, Monitor, MonitorRun, SearchHit};
use crate::local::{shell_method, sq};

/// The state of the "New workspace" dialog.
#[derive(Clone, Default)]
pub(super) struct NewWs {
    busy: bool,
}

/// The web dialogs' `top: 12vh`, in design pixels.
fn web_top(window: &Window) -> f32 {
    f32::from(window.viewport_size().height) * 0.12 / style::zoom()
}

/// Languages of the Code dialog, as in the web app.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Lang {
    Curl,
    Fetch,
    Python,
    Go,
    Httpie,
}

impl Lang {
    const ALL: [Lang; 5] = [
        Lang::Curl,
        Lang::Fetch,
        Lang::Python,
        Lang::Go,
        Lang::Httpie,
    ];
    fn label(self) -> &'static str {
        match self {
            Lang::Curl => "cURL",
            Lang::Fetch => "JavaScript",
            Lang::Python => "Python",
            Lang::Go => "Go",
            Lang::Httpie => "HTTPie",
        }
    }
}

/// Monitor schedules, as in the web app.
const INTERVALS: [(i64, &str); 6] = [
    (5, "Every 5 minutes"),
    (15, "Every 15 minutes"),
    (60, "Every hour"),
    (360, "Every 6 hours"),
    (1440, "Every day"),
    (10080, "Every week"),
];

/// Monitors table columns, in the web page's order. Like the web kit's
/// Table they get equal widths; the actions column has a fixed one.
const MONITOR_COLS: [&str; 5] = ["Monitor", "Collection", "Schedule", "Last run", "Next run"];

/// Width of the Run now / switch / Delete column: fits "Running…" (#381).
const MONITOR_ACTIONS_W: f32 = 176.;
/// Horizontal padding of a Monitors table row and the gap between its cells
/// (the web kit's `.rq-table td`, `padding: 6px 12px`).
const MONITOR_CELL_PAD: f32 = 12.;
/// Side padding of the Monitors page: the list pages' 32 px (the web's `padding: 28px 32px`, #1003).
const MONITORS_PAGE_PAD: f32 = tokens::size::PAGE_PAD_X;

/// Applies the Monitors column layout to a header or row cell: an equal
/// share of the width, allowed to shrink to nothing so the table never
/// overflows its pane. Long text wraps onto more lines, as on the web.
fn monitor_col<E: Styled>(e: E) -> E {
    e.flex_basis(px(0.))
        .flex_grow_1()
        .flex_shrink_1()
        .min_w_0()
        .overflow_hidden()
}

/// Pages of the Search dialog that need no server.
const PAGES: [(View, &str); 6] = [
    (View::Requests, "Workspace"),
    (View::Apis, "Catalog"),
    (View::History, "Sent requests"),
    (View::Mocks, "Live mocks"),
    (View::Environments, "Variables"),
    (View::Monitors, "Scheduled runs"),
];

/// The New monitor form.
pub(super) struct MonitorForm {
    name: Entity<InputState>,
    notify: Entity<InputState>,
    target: Option<String>,
    env: Option<String>,
    interval: i64,
    /// Which picker is open: "target", "env" or "interval".
    open: Option<&'static str>,
    error: Option<String>,
    saving: bool,
}

pub(super) struct Extras {
    search: Entity<InputState>,
    hits: Load<Vec<SearchHit>>,
    hit: usize,
    search_seq: u64,

    members: Load<Vec<Member>>,
    invite_email: Entity<InputState>,
    invite_role: &'static str,
    member_menu: Option<String>,
    share_error: Option<String>,
    /// Focus handles of the Share dialog's controls, by id (#821).
    share_focus: HashMap<String, FocusHandle>,

    code_lang: Lang,

    cookies: Load<Vec<Cookie>>,

    monitors: Load<Vec<Monitor>>,
    monitor_form: Option<MonitorForm>,
    /// The runs of one monitor: id, name, runs.
    runs: Option<(String, String, Load<Vec<MonitorRun>>)>,
    running: Option<String>,

    /// Saved responses per request id.
    pub examples: HashMap<String, Load<Vec<Example>>>,
    example_name: Entity<InputState>,
    /// The response being saved as an example: request id.
    pub(super) naming_example: Option<String>,

    /// The "New workspace" dialog: its name field, and whether it is open.
    ws_name: Entity<InputState>,
    pub new_ws: Option<NewWs>,

    /// A short message at the bottom of the window (`.rq-toast`).
    pub toast: Option<String>,
    toast_seq: u64,
    /// Whether the toast is an error (the web's `message.error`).
    toast_err: bool,

    // Follow-ups of finished calls, done on the next render (which has the window).
    pending_toast: Option<String>,
    pending_toast_err: bool,
    clear_invite: bool,
    reload_members: bool,
    reload_cookies: bool,
    reload_monitors: bool,
    reload_examples: Option<String>,
}

impl Extras {
    /// Closes the forms drawn over the dialogs (the stranded-data dialog holds the window).
    pub(super) fn drop_overlays(&mut self) {
        self.new_ws = None;
        self.naming_example = None;
        self.monitor_form = None;
        self.runs = None;
    }

    pub fn new(
        subs: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<RequaraApp>,
    ) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Jump to a page, request or API…"));
        super::style::register_field(&search.focus_handle(cx));
        subs.push(cx.subscribe_in(
            &search,
            window,
            |this, _, e: &InputEvent, window, cx| match e {
                InputEvent::Change => this.run_search(cx),
                InputEvent::PressEnter { .. } => this.open_hit(this.extras.hit, window, cx),
                _ => {}
            },
        ));
        let invite_email = text_input("Add people by email", "", subs, window, cx);
        subs.push(cx.subscribe(&invite_email, |this, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::PressEnter { .. }) {
                this.invite(cx);
            }
        }));
        let example_name = text_input("Example name", "", subs, window, cx);
        subs.push(cx.subscribe(&example_name, |this, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::PressEnter { .. }) {
                this.save_example(cx);
            }
        }));
        let ws_name = text_input("Platform team", "", subs, window, cx);
        subs.push(cx.subscribe(&ws_name, |this, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::PressEnter { .. }) {
                this.create_workspace(cx);
            }
        }));
        Self {
            search,
            hits: Load::Idle,
            hit: 0,
            search_seq: 0,
            members: Load::Idle,
            invite_email,
            invite_role: "editor",
            member_menu: None,
            share_error: None,
            share_focus: HashMap::new(),
            code_lang: Lang::Curl,
            cookies: Load::Idle,
            monitors: Load::Idle,
            monitor_form: None,
            runs: None,
            running: None,
            examples: HashMap::new(),
            example_name,
            naming_example: None,
            ws_name,
            new_ws: None,
            toast: None,
            toast_seq: 0,
            toast_err: false,
            pending_toast: None,
            pending_toast_err: false,
            clear_invite: false,
            reload_members: false,
            reload_cookies: false,
            reload_monitors: false,
            reload_examples: None,
        }
    }

    pub fn reset(&mut self) {
        self.hits = Load::Idle;
        self.members = Load::Idle;
        self.cookies = Load::Idle;
        self.monitors = Load::Idle;
        self.monitor_form = None;
        self.runs = None;
        self.examples.clear();
        self.naming_example = None;
    }
}

/// Whether Invite is enabled: an owner with an email typed (the web's rule, #821).
fn invite_enabled(is_owner: bool, email: &str) -> bool {
    is_owner && !email.trim().is_empty()
}

fn role_label(role: &str) -> &'static str {
    match role {
        "owner" => "Owner",
        "editor" => "Can edit",
        _ => "Can view",
    }
}

/// "2026-12-04T19:29:30+01:00" → "Dec 4, 19:29".
pub(super) fn short_time(s: &str) -> String {
    s.parse::<jiff::Timestamp>()
        .map(|t| {
            t.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%b %-d, %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| s.to_string())
}

impl RequaraApp {
    /// Follow-ups of calls that finished since the last frame.
    pub(super) fn after_fetch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let x = &mut self.extras;
        if std::mem::take(&mut x.clear_invite) {
            x.invite_email
                .update(cx, |s, cx| s.set_value("", window, cx));
        }
        if let Some(t) = self.extras.pending_toast.take() {
            if std::mem::take(&mut self.extras.pending_toast_err) {
                self.toast_error(t, cx);
            } else {
                self.toast(t, cx);
            }
        }
        if std::mem::take(&mut self.extras.reload_members) {
            self.load_members(cx);
        }
        if std::mem::take(&mut self.extras.reload_cookies) {
            self.load_cookies(cx);
        }
        if std::mem::take(&mut self.extras.reload_monitors) {
            self.load_monitors(cx);
        }
        if let Some(id) = self.extras.reload_examples.take() {
            self.load_examples(id, cx);
        }
    }

    // ----- toast -----

    /// A toast from a finished call; it shows on the next render.
    pub(super) fn set_toast(&mut self, text: impl Into<String>) {
        self.extras.pending_toast = Some(text.into());
        self.extras.pending_toast_err = false;
    }

    /// An error toast from a finished call; it shows on the next render.
    pub(super) fn set_toast_error(&mut self, text: impl Into<String>) {
        self.extras.pending_toast = Some(text.into());
        self.extras.pending_toast_err = true;
    }

    pub(super) fn toast(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        // Long enough to read what an import or an export says it left out.
        let ms = if text.chars().count() > 60 {
            8000
        } else {
            2400
        };
        self.show_toast(text, false, ms, cx);
    }

    /// As the web's `message.error`: a red mark, shown two seconds longer.
    pub(super) fn toast_error(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.show_toast(text.into(), true, 4400, cx);
    }

    /// An error that names a file: shown long enough to read the path.
    pub(super) fn toast_error_long(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.show_toast(text.into(), true, 12000, cx);
    }

    fn show_toast(&mut self, text: String, err: bool, ms: u64, cx: &mut Context<Self>) {
        self.extras.toast = Some(text);
        self.extras.toast_err = err;
        self.extras.toast_seq += 1;
        let seq = self.extras.toast_seq;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(ms))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.extras.toast_seq == seq {
                    this.extras.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_toast(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let text = self.extras.toast.clone()?;
        let p = pal(cx);
        Some(
            h_flex()
                .absolute()
                .bottom(px(40.))
                .left_0()
                .right_0()
                .justify_center()
                .child(
                    h_flex()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(9.))
                        .border_1()
                        .border_color(p.line2)
                        .bg(p.popover)
                        .shadow_lg()
                        .text_size(fs())
                        .child(if self.extras.toast_err {
                            icon(IconName::CircleX, 14., p.err)
                        } else {
                            icon(IconName::Check, 14., p.ok)
                        })
                        .child(text),
                )
                .into_any_element(),
        )
    }

    // ----- dialogs -----

    pub(super) fn open_dialog(&mut self, d: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        // The stranded-data dialog holds the window until Requara quits.
        if updater::Back::holds(&self.updater.back) {
            return;
        }
        self.menu = None;
        self.ask.close_pick();
        match &d {
            Dialog::Search => {
                self.extras.search.update(cx, |s, cx| {
                    s.set_value("", window, cx);
                    s.focus(window, cx);
                });
                self.extras.hit = 0;
                self.run_search(cx);
            }
            Dialog::Share => {
                self.extras.share_error = None;
                self.extras.member_menu = None;
                self.load_members(cx);
            }
            Dialog::Cookies => self.load_cookies(cx),
            Dialog::Versions(id) => self.load_versions(id.clone(), false, cx),
            Dialog::EnvVersions(id) => self.load_versions(id.clone(), true, cx),
            Dialog::Deleted => self.load_deleted(cx),
            Dialog::DeleteRequest { .. } | Dialog::DeleteCollection { .. } => {
                self.versions = Default::default()
            }
            Dialog::Code
            | Dialog::Example(_)
            | Dialog::Import
            | Dialog::Update
            | Dialog::Return
            | Dialog::NewMock
            | Dialog::MockSettings(_)
            | Dialog::DeleteMock(_)
            | Dialog::NewApi
            | Dialog::ImportApi
            | Dialog::AskSetup => {}
            Dialog::Preferences => self.ensure_mcp_fields(window, cx),
        }
        self.dialog = Some(d);
        cx.notify();
    }

    pub(super) fn close_dialog(&mut self, cx: &mut Context<Self>) {
        // A sent import or create finishes and opens its API; it can't be cancelled.
        if matches!(self.dialog, Some(Dialog::NewApi | Dialog::ImportApi)) && self.pages.api_busy()
        {
            return;
        }
        self.pages.mock_form = None;
        self.pages.mock_error = None;
        // An update being installed keeps its dialog until it is done.
        if self.update_dialog_locked() {
            return;
        }
        // The stranded-data dialog can't be left until Requara quits.
        if self.dialog == Some(Dialog::Return) {
            if !updater::Back::holds(&self.updater.back) {
                self.updater.back = None;
                self.updater.back_focus_due = true;
                self.dialog = Some(Dialog::Preferences);
                cx.notify();
            }
            return;
        }
        if self.dialog == Some(Dialog::Update) {
            self.update_dialog_closed();
        }
        if self.dialog == Some(Dialog::AskSetup) {
            self.setup_closed();
        }
        self.dialog = None;
        self.extras.naming_example = None;
        self.extras.new_ws = None;
        self.local.naming = None;
        self.local.moving = None;
        cx.notify();
    }

    /// Whether a dialog, a panel of Design or History, or sign-in is over the page.
    pub(super) fn page_covered(&self) -> bool {
        self.dialog.is_some()
            || self.local.naming.is_some()
            || self.local.moving.is_some()
            || self.move_org.is_some()
            || self.extras.new_ws.is_some()
            || self.extras.naming_example.is_some()
            || self.extras.monitor_form.is_some()
            || self.extras.runs.is_some()
            || !matches!(self.sign_in, SignIn::Closed)
            || self.design_panel_open()
            || (self.view == View::History && self.pages.history_open.is_some())
    }

    pub(super) fn render_dialog(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // A key made in Settings is shown once: any dialog that replaces
        // Settings (or closes it) forgets it, so it is not shown on reopen.
        if self.dialog != Some(Dialog::Preferences) {
            self.mcp.created = None;
            self.mcp.copied = false;
        }
        let p = pal(cx);
        let (top, body): (f32, AnyElement) = if self.local.naming.is_some() {
            (140., self.render_local_name(&p, cx))
        } else if self.local.moving.is_some() {
            (140., self.render_move(&p, cx))
        } else if self.move_org.is_some() {
            (90., self.render_move_org(&p, cx))
        } else if self.extras.new_ws.is_some() {
            (140., self.render_new_workspace(&p, cx))
        } else if self.extras.naming_example.is_some() {
            (140., self.render_name_example(&p, cx))
        } else if self.extras.monitor_form.is_some() {
            (90., self.render_monitor_form(&p, cx))
        } else if self.extras.runs.is_some() {
            (70., self.render_runs(&p, cx))
        } else {
            match self.dialog.clone()? {
                Dialog::Search => (96., self.render_search(&p, cx)),
                Dialog::Share => (108., self.render_share(&p, window, cx)),
                Dialog::Code => (70., self.render_code(&p, cx)),
                Dialog::Cookies => (70., self.render_cookies(&p, cx)),
                Dialog::Example(id) => (70., self.render_example(&id, &p, cx)),
                Dialog::Import => (90., self.render_import(&p, cx)),
                Dialog::Update => (120., self.render_update_dialog(&p, window, cx)),
                Dialog::Preferences => (90., self.render_preferences(&p, cx)),
                Dialog::Return => (140., self.render_return(&p, window, cx)),
                Dialog::NewMock | Dialog::MockSettings(_) => {
                    (web_top(window), self.render_mock_form(&p, window, cx))
                }
                Dialog::DeleteMock(id) => (web_top(window), self.render_mock_delete(&id, &p, cx)),
                Dialog::NewApi => (90., self.render_new_api(&p, cx)),
                Dialog::ImportApi => (90., self.render_import_api(&p, cx)),
                Dialog::AskSetup => (web_top(window), self.render_ask_setup(&p, cx)),
                Dialog::Versions(id) => (70., self.render_versions(&id, false, &p, cx)),
                Dialog::EnvVersions(id) => (70., self.render_versions(&id, true, &p, cx)),
                Dialog::Deleted => (70., self.render_deleted(&p, cx)),
                Dialog::DeleteRequest { id, name } => (
                    web_top(window),
                    self.render_delete_request(&id, &name, &p, cx),
                ),
                Dialog::DeleteCollection { id, name } => (
                    web_top(window),
                    self.render_delete_collection(&id, &name, &p, cx),
                ),
            }
        };
        // Every dialog dims per theme, as the web's ui.css: black at 55% dark, 25% light.
        let scrim = cx.theme().overlay;
        let own_trap = matches!(
            self.dialog,
            Some(Dialog::Update | Dialog::Return | Dialog::AskSetup)
        );
        let slot = dialog_slot(top)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(body);
        Some(
            overlay("dialog-overlay", &p)
                // Those with a focus trap of their own keep Tab inside themselves.
                .when(own_trap, |d| d.track_focus(&self.dialog_hold.focus))
                .bg(scrim)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.extras.monitor_form = None;
                        this.extras.runs = None;
                        this.close_dialog(cx);
                    }),
                )
                .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    match e.keystroke.key.as_str() {
                        // An open option list closes first.
                        "escape" if this.move_list_escape(cx) => cx.stop_propagation(),
                        "escape" => {
                            this.extras.monitor_form = None;
                            this.extras.runs = None;
                            this.close_dialog(cx);
                        }
                        "down" if this.dialog == Some(Dialog::Search) => {
                            this.extras.hit += 1;
                            cx.stop_propagation();
                            cx.notify();
                        }
                        "up" if this.dialog == Some(Dialog::Search) => {
                            this.extras.hit = this.extras.hit.saturating_sub(1);
                            cx.stop_propagation();
                            cx.notify();
                        }
                        _ => {}
                    }
                    let _ = window;
                }))
                .child(if own_trap {
                    slot.into_any_element()
                } else {
                    slot.focus_trap("dialog", &self.dialog_hold.focus)
                        .into_any_element()
                })
                .into_any_element(),
        )
    }

    pub(super) fn close_button(&self, p: &Pal, cx: &Context<Self>) -> Stateful<Div> {
        icon_btn("dialog-close", IconName::X, 26., p).on_click(cx.listener(|this, _, _, cx| {
            this.extras.monitor_form = None;
            this.extras.runs = None;
            this.close_dialog(cx);
        }))
    }

    // ----- search -----

    /// Everything the Search dialog lists: pages, then the server's hits.
    fn search_items(
        &self,
        cx: &App,
    ) -> Vec<(String, String, String, Option<String>, SearchTarget)> {
        let q = self.extras.search.read(cx).value().to_lowercase();
        let mut items: Vec<_> = PAGES
            .iter()
            .filter(|(v, _)| q.is_empty() || v.label().to_lowercase().contains(&q))
            .map(|(v, meta)| {
                (
                    "Go to".to_string(),
                    v.label().to_string(),
                    meta.to_string(),
                    None,
                    SearchTarget::Page(*v),
                )
            })
            .collect();
        // Requests on this computer.
        items.extend(
            self.ws
                .requests()
                .filter(|r| !q.is_empty() && r.name.to_lowercase().contains(&q))
                .map(|r| {
                    (
                        "My requests".to_string(),
                        r.name.clone(),
                        "On this computer".to_string(),
                        Some(r.shown_method().to_string()),
                        SearchTarget::Local(r.id.clone()),
                    )
                }),
        );
        if let Load::Ready(hits) = &self.extras.hits {
            for h in hits {
                if h.kind == "api" {
                    items.push((
                        "APIs".into(),
                        h.title.clone(),
                        h.meta.clone(),
                        None,
                        SearchTarget::Api,
                    ));
                } else {
                    items.push((
                        "Requests".into(),
                        h.title.clone(),
                        h.meta.clone(),
                        Some(h.method.clone()),
                        SearchTarget::Request(h.id.clone(), h.meta.clone()),
                    ));
                }
            }
        }
        items
    }

    fn run_search(&mut self, cx: &mut Context<Self>) {
        self.extras.hit = 0;
        self.extras.search_seq += 1;
        let seq = self.extras.search_seq;
        let q = self.extras.search.read(cx).value().to_string();
        self.fetch(
            cx,
            move |c| c.search(&q),
            move |this, r| {
                if this.extras.search_seq == seq {
                    this.extras.hits = r.map_or_else(Load::Failed, Load::Ready);
                }
            },
        );
        cx.notify();
    }

    fn open_hit(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.search_items(cx);
        let Some((_, _, _, _, target)) = items.get(i.min(items.len().saturating_sub(1))).cloned()
        else {
            return;
        };
        self.close_dialog(cx);
        match target {
            SearchTarget::Page(v) => self.open_view(v, cx),
            SearchTarget::Local(id) => {
                self.view = View::Requests;
                self.open_local(&id, window, cx);
            }
            SearchTarget::Request(id, api) => {
                self.view = View::Requests;
                self.open_team(id, api, String::new(), cx);
            }
            SearchTarget::Api => self.open_view(View::Apis, cx),
        }
    }

    fn render_search(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let items = self.search_items(cx);
        if self.extras.hit >= items.len() {
            self.extras.hit = items.len().saturating_sub(1);
        }
        let mut list: Vec<AnyElement> = vec![];
        let mut last = String::new();
        for (i, (group, title, meta, method, _)) in items.iter().enumerate() {
            if *group != last {
                last = group.clone();
                list.push(
                    div()
                        .px(px(12.))
                        .pt(px(8.))
                        .pb(px(4.))
                        .text_size(fs_sm())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.mute)
                        .child(group.clone())
                        .into_any_element(),
                );
            }
            let active = i == self.extras.hit;
            list.push(
                h_flex()
                    .id(SharedString::from(format!("hit-{i}")))
                    .h(px(38.))
                    .px(px(12.))
                    .gap(px(12.))
                    .rounded(px(6.))
                    .when(active, |d| d.bg(p.hover))
                    .children(method.as_ref().map(|m| method_badge(m, 36.)))
                    .child(div().flex_1().truncate().child(title.clone()))
                    .child(
                        div()
                            .text_size(fs_sm())
                            .text_color(p.mute)
                            .child(meta.clone()),
                    )
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.extras.hit != i {
                            this.extras.hit = i;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_hit(i, window, cx)))
                    .into_any_element(),
            );
        }
        let q = self.extras.search.read(cx).value().to_string();
        if items.is_empty() {
            list.push(
                div()
                    .p(px(16.))
                    .text_color(p.mute)
                    .child(format!("Nothing matches “{q}”."))
                    .into_any_element(),
            );
        }
        let hint = |k: &str, label: &str| {
            h_flex()
                .gap(px(6.))
                .child(kbd(k, p))
                .child(label.to_string())
        };
        v_flex()
            .w(px(640.))
            .rounded(px(12.))
            .border_1()
            .border_color(p.line2)
            .bg(p.popover)
            .shadow_lg()
            .overflow_hidden()
            .text_size(fs())
            .child(
                h_flex()
                    .h(px(52.))
                    .px(px(16.))
                    .gap(px(12.))
                    .border_b_1()
                    .border_color(p.line)
                    .child(icon(IconName::Search, 16., p.mute))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(15.))
                            .child(Input::new(&self.extras.search).appearance(false)),
                    )
                    .child(kbd("esc", p)),
            )
            .child(
                v_flex()
                    .id("hits")
                    .max_h(px(420.))
                    .overflow_y_scrollbar()
                    .p(px(8.))
                    .children(list),
            )
            .child(
                h_flex()
                    .h(px(36.))
                    .px(px(16.))
                    .gap(px(16.))
                    .border_t_1()
                    .border_color(p.line)
                    .bg(p.raise)
                    .text_size(fs_sm())
                    .text_color(p.mute)
                    .child(hint("↑↓", "Navigate"))
                    .child(hint("↵", "Open"))
                    .child(hint("esc", "Close")),
            )
            .into_any_element()
    }

    // ----- share -----

    fn load_members(&mut self, cx: &mut Context<Self>) {
        if self.extras.members.ready().is_none() {
            self.extras.members = Load::Loading;
        }
        self.fetch(
            cx,
            |c| c.members(),
            |this, r| this.extras.members = r.map_or_else(Load::Failed, Load::Ready),
        );
    }

    /// Whether the signed-in person owns the current workspace, the only
    /// role the server lets invite people.
    fn is_owner(&self) -> bool {
        is_owner_role(self.me.ready().map(|(m, _)| m.member_role.as_str()))
    }

    fn invite(&mut self, cx: &mut Context<Self>) {
        // #493: the Invite button and Enter in the email field both land here,
        // so non-owners are stopped before any request goes out.
        if !self.is_owner() {
            return;
        }
        let email = self.extras.invite_email.read(cx).value().trim().to_string();
        if email.is_empty() {
            return;
        }
        let role = self.extras.invite_role;
        self.extras.share_error = None;
        self.fetch(
            cx,
            move |c| c.invite(&email, role).map(|_| email),
            |this, r| match r {
                Ok(email) => {
                    this.extras.clear_invite = true;
                    this.extras.reload_members = true;
                    this.set_toast(format!("Invite sent to {email}"));
                }
                Err(e) => this.extras.share_error = Some(e),
            },
        );
    }

    fn change_member(&mut self, m: Member, role: &'static str, cx: &mut Context<Self>) {
        self.extras.member_menu = None;
        self.fetch(
            cx,
            move |c| c.change_member(&m, role),
            |this, r| match r {
                Ok(()) => this.extras.reload_members = true,
                Err(e) => this.extras.share_error = Some(e),
            },
        );
    }

    /// Screenshot runs: focus the Share dialog's email field, then press the
    /// keys in REQUARA_SHOT_KEYS (tab, shift-tab) after an f13 that shows focus rings.
    #[cfg(feature = "screenshot")]
    pub(super) fn shot_share_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keys = std::env::var("REQUARA_SHOT_KEYS").unwrap_or_default();
        let focus = self.extras.invite_email.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        let mut presses = Vec::new();
        if let Ok(ks) = Keystroke::parse("f13") {
            presses.push(ks);
        }
        for k in keys.split(',') {
            let name: &'static str = match k.trim() {
                "tab" => "tab",
                "shift-tab" => "shift-tab",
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

    /// The focus handle of a Share control, made on first use. Every control
    /// in the dialog is a tab stop, so the keyboard reaches it (#821).
    fn share_handle(&mut self, id: &str, cx: &mut Context<Self>) -> FocusHandle {
        self.extras
            .share_focus
            .entry(id.to_string())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    /// Enter or Space runs `run`, as a click does (the keyboard's press).
    fn press_on_key(
        el: Stateful<Div>,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        el.on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
            if switch_key(e.keystroke.key.as_str()) {
                cx.stop_propagation();
                run(this, cx);
            }
        }))
    }

    fn toggle_member_menu(&mut self, key: String, cx: &mut Context<Self>) {
        self.extras.member_menu = if self.extras.member_menu.as_deref() == Some(key.as_str()) {
            None
        } else {
            Some(key)
        };
        cx.notify();
    }

    fn copy_share_link(&mut self, cx: &mut Context<Self>) {
        let server = self
            .client
            .as_ref()
            .map(|c| c.base().to_string())
            .unwrap_or_default();
        cx.write_to_clipboard(ClipboardItem::new_string(server));
        self.toast("Link copied", cx);
    }

    fn render_share(&mut self, p: &Pal, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let me = self.me.ready().map(|(m, _)| m.clone());
        let is_owner = self.is_owner();
        let my_email = me.as_ref().map(|m| m.email.clone()).unwrap_or_default();
        let ws_name = self.current_workspace().map(|w| w.name.clone());
        let role = self.extras.invite_role;
        let role_menu_open = self.menu == Some(Menu::NewItem);
        // Invite is enabled only for an owner with an email typed, as on the web (#821).
        let can_invite =
            invite_enabled(is_owner, self.extras.invite_email.read(cx).value().as_ref());

        let role_focus = self.share_handle("share-role", cx);
        let invite_focus = self.share_handle("share-invite", cx);
        let copy_focus = self.share_handle("share-copy", cx);
        let done_focus = self.share_handle("share-done", cx);
        let close_focus = self.share_handle("share-close", cx);
        let mut invite_menu_focus = vec![];
        for r in ["owner", "editor", "viewer"] {
            invite_menu_focus.push(self.share_handle(&format!("share-inv-{r}"), cx));
        }

        // Per person: the role control and its four menu items, each a tab stop.
        let members: Vec<Member> = match &self.extras.members {
            Load::Ready(ms) => ms.clone(),
            _ => vec![],
        };
        let mut member_focus: Vec<(FocusHandle, Vec<FocusHandle>)> = vec![];
        for m in &members {
            let key = format!("{}|{}", m.user_id, m.email);
            let control = self.share_handle(&format!("share-role-{key}"), cx);
            let mut items = vec![];
            for r in ["owner", "editor", "viewer", "remove"] {
                items.push(self.share_handle(&format!("share-set-{key}-{r}"), cx));
            }
            member_focus.push((control, items));
        }

        let people: AnyElement = match &self.extras.members {
            Load::Ready(ms) => v_flex()
                .gap(px(12.))
                .children(ms.iter().enumerate().map(|(i, m)| {
                    let name = if m.name.is_empty() {
                        m.email.clone()
                    } else {
                        m.name.clone()
                    };
                    let you = m.email == my_email;
                    let key = format!("{}|{}", m.user_id, m.email);
                    let open = self.extras.member_menu.as_deref() == Some(key.as_str());
                    let editable = is_owner && !you;
                    let (control_focus, item_focus) = member_focus[i].clone();
                    let control: AnyElement =
                        if editable {
                            let k2 = key.clone();
                            let trigger = focus_ring(
                                btn(
                                    SharedString::from(format!("role-{key}")),
                                    Btn::Ghost,
                                    false,
                                    p,
                                )
                                .child(role_label(&m.role))
                                .child(icon(
                                    IconName::ChevronDown,
                                    12.,
                                    p.mute,
                                )),
                                &control_focus,
                                p.popover,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| this.toggle_member_menu(k2.clone(), cx),
                            ));
                            let k3 = key.clone();
                            let trigger = Self::press_on_key(trigger, cx, move |this, cx| {
                                this.toggle_member_menu(k3.clone(), cx)
                            });
                            div()
                                .relative()
                                .h(px(28.))
                                .child(trigger)
                                .when(open, |d| {
                                    d.child(deferred(
                                        menu(p)
                                            .on_mouse_down_out(Self::menu_out(cx))
                                            .top(px(28. + MENU_GAP))
                                            .right_0()
                                            .w(px(160.))
                                            .children(
                                                [
                                                    ("owner", "Owner"),
                                                    ("editor", "Can edit"),
                                                    ("viewer", "Can view"),
                                                    (
                                                        "remove",
                                                        if m.pending {
                                                            "Cancel invite"
                                                        } else {
                                                            "Remove"
                                                        },
                                                    ),
                                                ]
                                                .into_iter()
                                                .enumerate()
                                                .map(|(n, (r, label))| {
                                                    let m = m.clone();
                                                    let m2 = m.clone();
                                                    let el = menu_focus(
                                                        menu_item(
                                                            SharedString::from(format!(
                                                                "set-{key}-{r}"
                                                            )),
                                                            p,
                                                        )
                                                        .when(r == "remove", |d| {
                                                            d.text_color(p.err)
                                                        })
                                                        .child(div().flex_1().child(label))
                                                        .when(r == m.role, |d| {
                                                            d.child(icon(
                                                                IconName::Check,
                                                                13.,
                                                                p.mute,
                                                            ))
                                                        }),
                                                        &item_focus[n],
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.change_member(m.clone(), r, cx)
                                                    }));
                                                    Self::press_on_key(el, cx, move |this, cx| {
                                                        this.change_member(m2.clone(), r, cx)
                                                    })
                                                }),
                                            ),
                                    ))
                                })
                                .into_any_element()
                        } else {
                            div()
                                .text_color(p.mute)
                                .child(role_label(&m.role))
                                .into_any_element()
                        };
                    h_flex()
                        .gap(px(12.))
                        .child(
                            h_flex()
                                .size(px(28.))
                                .flex_none()
                                .justify_center()
                                .rounded_full()
                                .bg(rgb(tok().select))
                                .text_color(rgb(tok().accent_text))
                                .text_size(fs_sm())
                                .font_weight(FontWeight::MEDIUM)
                                .child(initials(&name)),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    h_flex()
                                        .gap(px(4.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(name)
                                        .when(you, |d| {
                                            d.child(
                                                div()
                                                    .font_weight(FontWeight::NORMAL)
                                                    .text_color(p.mute)
                                                    .child("(you)"),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(fs_sm())
                                        .text_color(p.mute)
                                        .child(m.email.clone()),
                                ),
                        )
                        .when(m.pending, |d| {
                            d.child(
                                div()
                                    .px(px(7.))
                                    .h(px(20.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(5.))
                                    .bg(p.raise)
                                    .text_size(px(11.5))
                                    .text_color(p.dim)
                                    .child("Invited"),
                            )
                        })
                        .child(control)
                }))
                .into_any_element(),
            Load::Failed(e) => load_error(
                "members-load-error",
                "Couldn't load the people with access",
                e.clone(),
                p,
                cx.listener(|this, _, _, cx| {
                    this.extras.members = Load::Loading;
                    this.load_members(cx);
                    cx.notify();
                }),
            )
            .into_any_element(),
            _ => div()
                .text_color(p.mute)
                .child("Loading…")
                .into_any_element(),
        };

        // Email, role and Invite form one joined group: one 1 px outline, square
        // inside corners and dividers between them (the web's joined invite row, #821).
        let divider = || div().w(px(1.)).h_full().flex_none().bg(p.line2);
        let role_trigger = focus_ring(
            btn("invite-role", Btn::Ghost, false, p)
                .h_full()
                .w(px(110.))
                .rounded(px(0.))
                .border_0()
                .child(div().flex_1().child(role_label(role)))
                .child(icon(IconName::ChevronDown, 12., p.mute)),
            &role_focus,
            p.popover,
        )
        .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::NewItem, cx)));
        let role_trigger = Self::press_on_key(role_trigger, cx, |this, cx| {
            this.toggle_menu(Menu::NewItem, cx)
        });
        let role_control =
            div()
                .relative()
                .h_full()
                .flex_none()
                .child(role_trigger)
                .when(role_menu_open && is_owner, |d| {
                    d.child(deferred(
                        menu(p)
                            .on_mouse_down_out(Self::menu_out(cx))
                            .top(px(32. + MENU_GAP))
                            .right_0()
                            .w(px(150.))
                            .children(
                                [
                                    ("owner", "Owner"),
                                    ("editor", "Can edit"),
                                    ("viewer", "Can view"),
                                ]
                                .into_iter()
                                .enumerate()
                                .map(|(n, (r, label))| {
                                    let el = menu_focus(
                                        menu_item(SharedString::from(format!("inv-{r}")), p)
                                            .child(div().flex_1().child(label))
                                            .when(r == role, |d| {
                                                d.child(icon(IconName::Check, 13., p.mute))
                                            }),
                                        &invite_menu_focus[n],
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.extras.invite_role = r;
                                        this.menu = None;
                                        cx.notify();
                                    }));
                                    Self::press_on_key(el, cx, move |this, cx| {
                                        this.extras.invite_role = r;
                                        this.menu = None;
                                        cx.notify();
                                    })
                                }),
                            ),
                    ))
                });
        let invite = if can_invite {
            let el = focus_ring(
                btn("invite", Btn::Primary, false, p)
                    .h_full()
                    .rounded_l(px(0.))
                    .rounded_r(px(7.))
                    .border_0()
                    .child("Invite"),
                &invite_focus,
                p.popover,
            )
            .on_click(cx.listener(|this, _, _, cx| this.invite(cx)));
            Self::press_on_key(el, cx, |this, cx| this.invite(cx)).into_any_element()
        } else {
            btn_primary_disabled("invite", p.popover, p)
                .h_full()
                .rounded_l(px(0.))
                .rounded_r(px(7.))
                .border_0()
                .child("Invite")
                .into_any_element()
        };
        let email_field = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .px(px(10.))
            .flex()
            .items_center()
            .child(
                Input::new(&self.extras.invite_email)
                    .appearance(false)
                    .disabled(!is_owner),
            );
        // The email field has no own focus style (appearance off), so the group takes
        // the same 2 px ring as the other controls while the field has focus (#821).
        let email_focused = self
            .extras
            .invite_email
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let ring = |color: Hsla, spread: f32| BoxShadow {
            color,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(spread),
            inset: false,
        };
        let group = h_flex()
            .flex_none()
            .when(email_focused, |d| {
                d.shadow(vec![ring(rgb(tok().focus).into(), 4.), ring(p.popover, 2.)])
            })
            .h(px(32.))
            .w_full()
            .rounded(px(8.))
            .border_1()
            .border_color(p.line2)
            .bg(p.raise)
            .child(email_field)
            .child(divider())
            .child(role_control)
            .child(divider())
            .child(invite);

        let copy_link = focus_ring(
            btn("copy-link", Btn::Secondary, false, p).child("Copy link"),
            &copy_focus,
            p.popover,
        )
        .on_click(cx.listener(|this, _, _, cx| this.copy_share_link(cx)));
        let copy_link = Self::press_on_key(copy_link, cx, |this, cx| this.copy_share_link(cx));
        let done = focus_ring(
            btn("share-done", Btn::Primary, false, p).child("Done"),
            &done_focus,
            p.popover,
        )
        .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)));
        let done = Self::press_on_key(done, cx, |this, cx| this.close_dialog(cx));

        dialog(520., p)
            .relative()
            .child(dialog_title(
                ws_name.map_or("Share workspace".to_string(), |n| format!("Share {n}")),
                p,
            ))
            .child(group)
            .when(!is_owner, |d| {
                d.child(
                    div()
                        .text_size(fs_sm())
                        .text_color(p.mute)
                        .child("Only workspace owners can invite."),
                )
            })
            .children(
                self.extras
                    .share_error
                    .clone()
                    .map(|e| div().text_color(p.err).child(e)),
            )
            .child(
                div()
                    .mt(px(8.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.mute)
                    .child("People with access"),
            )
            .child(
                div()
                    .id("people")
                    .max_h(px(320.))
                    .overflow_y_scrollbar()
                    .child(people),
            )
            .child(
                h_flex()
                    .mt(px(6.))
                    .gap(px(8.))
                    .justify_end()
                    .child(copy_link)
                    .child(done),
            )
            // Last in the tree, so Tab reaches Close after Done, as on the web.
            // Placed at the title row's top right, where the dialog title's close sat.
            .child(
                div()
                    .absolute()
                    .top(px(16.))
                    .right(px(18.))
                    .child(Self::press_on_key(
                        focus_ring(self.close_button(p, cx), &close_focus, p.popover),
                        cx,
                        |this, cx| this.close_dialog(cx),
                    )),
            )
            .into_any_element()
    }

    // ----- code -----

    fn render_code(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let Some(doc) = self.editor().map(|e| e.to_doc(cx)) else {
            return dialog(400., p)
                .child("Open a request first.")
                .into_any_element();
        };
        let lang = self.extras.code_lang;
        let code = snippet(&doc, lang);
        let copy = code.clone();
        dialog(760., p)
            .child(dialog_title("Code snippet", p).child(self.close_button(p, cx)))
            .child(
                h_flex().child(
                    h_flex()
                        .p(px(2.))
                        .gap(px(2.))
                        .rounded(px(8.))
                        .bg(p.raise)
                        .border_1()
                        .border_color(p.line)
                        .children(Lang::ALL.map(|l| {
                            pill_tab(
                                SharedString::from(format!("lang-{}", l.label())),
                                l.label(),
                                None,
                                l == lang,
                                p,
                            )
                            .when(l == lang, |d| {
                                d.bg(p.hover).border_1().border_color(p.line2)
                            })
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.extras.code_lang = l;
                                    cx.notify();
                                },
                            ))
                        })),
                ),
            )
            .child(
                div()
                    .id("code")
                    .h(px(360.))
                    .p(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.line)
                    .bg(p.canvas)
                    .overflow_y_scrollbar()
                    .font_family(MONO)
                    .text_size(px(12.5))
                    .child(code),
            )
            .child(
                h_flex().justify_end().child(
                    btn("code-copy", Btn::Primary, false, p)
                        .child(icon(IconName::Copy, 14., white()))
                        .child("Copy")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                            this.toast("Copied", cx);
                        })),
                ),
            )
            .into_any_element()
    }

    // ----- cookies -----

    fn load_cookies(&mut self, cx: &mut Context<Self>) {
        self.extras.cookies = Load::Loading;
        self.fetch(
            cx,
            |c| c.cookies(),
            |this, r| this.extras.cookies = r.map_or_else(Load::Failed, Load::Ready),
        );
    }

    fn delete_cookie(&mut self, one: Option<Cookie>, cx: &mut Context<Self>) {
        self.fetch(
            cx,
            move |c| c.delete_cookies(one.as_ref()),
            |this, r| {
                if let Err(e) = r {
                    this.extras.cookies = Load::Failed(e);
                } else {
                    this.extras.reload_cookies = true;
                }
            },
        );
    }

    fn render_cookies(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let signed_in = self.client.is_some();
        let head = |w: Option<f32>, label: &str| {
            div()
                .when_some(w, |d, w| d.w(px(w)).flex_none())
                .when(w.is_none(), |d| d.flex_1().min_w_0())
                .child(label.to_string())
        };
        let table: AnyElement = if !signed_in {
            div()
                .text_color(p.mute)
                .child("Cookies are kept by your organization's server, which sends the team's requests. Sign in to see them.")
                .into_any_element()
        } else {
            match &self.extras.cookies {
                Load::Ready(cs) if cs.is_empty() => div()
                    .py(px(28.))
                    .w_full()
                    .text_center()
                    .text_color(p.mute)
                    .child("No cookies yet")
                    .into_any_element(),
                Load::Ready(cs) => v_flex()
                    .child(
                        h_flex()
                            .h(px(34.))
                            .px(px(12.))
                            .gap(px(12.))
                            .border_b_1()
                            .border_color(p.line)
                            .text_size(fs_sm())
                            .text_color(p.mute)
                            .child(head(Some(160.), "Domain"))
                            .child(head(Some(140.), "Name"))
                            .child(head(None, "Value"))
                            .child(head(Some(70.), "Path"))
                            .child(head(Some(110.), "Expires"))
                            .child(div().w(px(28.)).flex_none()),
                    )
                    .children(cs.iter().enumerate().map(|(i, c)| {
                        let one = c.clone();
                        h_flex()
                            .h(px(40.))
                            .px(px(12.))
                            .gap(px(12.))
                            .border_b_1()
                            .border_color(p.line)
                            .child(
                                div()
                                    .w(px(160.))
                                    .flex_none()
                                    .truncate()
                                    .child(c.domain.clone()),
                            )
                            .child(
                                div()
                                    .w(px(140.))
                                    .flex_none()
                                    .truncate()
                                    .font_family(MONO)
                                    .child(c.name.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(MONO)
                                    .text_size(fs_sm())
                                    .child(c.value.clone()),
                            )
                            .child(div().w(px(70.)).flex_none().child(c.path.clone()))
                            .child(
                                div().w(px(110.)).flex_none().text_color(p.dim).child(
                                    c.expires
                                        .as_deref()
                                        .map_or("Session".to_string(), short_time),
                                ),
                            )
                            .child(
                                icon_btn(
                                    SharedString::from(format!("cookie-del-{i}")),
                                    IconName::Trash,
                                    26.,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| this.delete_cookie(Some(one.clone()), cx),
                                )),
                            )
                    }))
                    .into_any_element(),
                Load::Failed(e) => load_error(
                    "cookies-load-error",
                    "Couldn't load your cookies",
                    e.clone(),
                    p,
                    cx.listener(|this, _, _, cx| {
                        this.load_cookies(cx);
                        cx.notify();
                    }),
                )
                .into_any_element(),
                _ => div()
                    .text_color(p.mute)
                    .child("Loading…")
                    .into_any_element(),
            }
        };
        let any = self.extras.cookies.ready().is_some_and(|c| !c.is_empty());
        dialog(820., p)
            .child(dialog_title("Cookies", p).child(self.close_button(p, cx)))
            .child(div().text_color(p.dim).child("Cookies that responses set are kept here and sent with later requests to the same site, like a browser."))
            .child(div().id("cookies").max_h(px(420.)).overflow_y_scrollbar().child(table))
            .when(any, |d| {
                d.child(h_flex().child(
                    btn("cookies-clear", Btn::Secondary, false, p)
                        .text_color(p.err)
                        .child("Delete all")
                        .on_click(cx.listener(|this, _, _, cx| this.delete_cookie(None, cx))),
                ))
            })
            .into_any_element()
    }

    // ----- examples -----

    pub(super) fn load_examples(&mut self, request_id: String, cx: &mut Context<Self>) {
        // A request on this computer keeps its examples in the local workspace file.
        if self.ws.request(&request_id).is_some() {
            let list = self.ws.examples(&request_id);
            self.extras.examples.insert(request_id, Load::Ready(list));
            return;
        }
        let id = request_id.clone();
        self.fetch(
            cx,
            move |c| c.examples(&id),
            move |this, r| {
                this.extras
                    .examples
                    .insert(request_id, r.map_or_else(Load::Failed, Load::Ready));
            },
        );
    }

    /// Asks for a name, then saves the active tab's response as an example.
    pub(super) fn ask_example_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.editor() else { return };
        let Some(r) = e.result.ready() else { return };
        let name = format!("{} {}", r.status, r.status_text).trim().to_string();
        let id = e.id.clone();
        self.menu = None;
        self.extras.example_name.update(cx, |s, cx| {
            s.set_value(name, window, cx);
            s.focus(window, cx);
        });
        self.extras.naming_example = Some(id);
        cx.notify();
    }

    pub(super) fn save_example(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.extras.naming_example.take() else {
            return;
        };
        let name = self.extras.example_name.read(cx).value().trim().to_string();
        let Some(r) = self
            .editors
            .iter()
            .find(|e| e.id == id)
            .and_then(|e| e.result.ready())
        else {
            return;
        };
        if name.is_empty() {
            return;
        }
        let (status, headers, body) = (r.status, r.headers.clone(), r.body.clone());
        if self.ws.request(&id).is_some() {
            let saved = self.ws_edit(cx, |w| w.add_example(&id, &name, status, &headers, &body));
            if saved.is_some() {
                self.set_toast("Saved as an example");
                self.load_examples(id, cx);
            }
            cx.notify();
            return;
        }
        let rid = id.clone();
        self.fetch(
            cx,
            move |c| c.save_example(&rid, &name, status, &headers, &body),
            move |this, r| match r {
                Ok(()) => {
                    this.set_toast("Saved as an example");
                    this.extras.reload_examples = Some(id);
                }
                Err(e) => this.set_toast(e),
            },
        );
        cx.notify();
    }

    /// Screenshot runs: the dialogs that need a server, with made-up content.
    #[cfg(feature = "screenshot")]
    pub(super) fn shot_extra_dialog(
        &mut self,
        d: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match d {
            "monitor" => self.new_monitor(window, cx),
            // A monitor shown mid-run ("Running…"), by id: "running:<id>".
            d if d.starts_with("running:") => {
                self.extras.running = Some(d.trim_start_matches("running:").into())
            }
            "name-example" => self.extras.naming_example = Some("shot".into()),
            "example" => self.open_dialog(Dialog::Example("shot".into()), window, cx),
            "runs" => {
                let runs = (0..40)
                    .map(|i| crate::api::MonitorRun {
                        started_at: format!("2026-12-06T{:02}:00:00Z", i % 24),
                        duration_ms: 120 + i,
                        passed: 12,
                        failed: i % 3,
                        errors: 0,
                    })
                    .collect();
                self.extras.runs = Some((
                    "shot".into(),
                    "Checkout API health".into(),
                    Load::Ready(runs),
                ));
            }
            _ => {}
        }
        cx.notify();
    }

    fn render_name_example(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let here = self
            .extras
            .naming_example
            .as_deref()
            .is_some_and(|id| self.ws.request(id).is_some());
        dialog(420., p)
            .child(dialog_title("Save as example", p).child(self.close_button(p, cx)))
            .child(div().text_color(p.dim).child(if here {
                "Name this response. Examples are kept with the request on this computer."
            } else {
                "Name this response. Examples are kept with the request on the server."
            }))
            .child(field(Input::new(&self.extras.example_name)))
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        btn("ex-cancel", Btn::Secondary, false, p)
                            .child("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                    )
                    .child(
                        btn("ex-save", Btn::Primary, false, p)
                            .child("Save")
                            .on_click(cx.listener(|this, _, _, cx| this.save_example(cx))),
                    ),
            )
            .into_any_element()
    }

    /// Opens the "New workspace" dialog (as the web's `CreateWorkspaceModal`).
    pub(super) fn ask_workspace_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.extras.ws_name.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        self.extras.new_ws = Some(NewWs::default());
        cx.notify();
    }

    #[cfg(feature = "screenshot")]
    pub(super) fn shot_new_workspace(
        &mut self,
        d: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_workspace_name(window, cx);
        if let Some((kind, name)) = d.split_once(':') {
            self.extras
                .ws_name
                .update(cx, |s, cx| s.set_value(name.to_string(), window, cx));
            if kind.ends_with("-error") {
                self.toast_error(
                    format!("A workspace called \u{201c}{name}\u{201d} already exists."),
                    cx,
                );
            }
        }
    }

    /// Makes the workspace, then switches to it and saves that on the server.
    fn create_workspace(&mut self, cx: &mut Context<Self>) {
        let name = self.extras.ws_name.read(cx).value().trim().to_string();
        let Some(f) = self.extras.new_ws.as_mut() else {
            return;
        };
        if name.is_empty() || f.busy {
            return;
        }
        f.busy = true;
        self.fetch(
            cx,
            move |c| {
                let ws = c.create_workspace(&name)?;
                c.set_workspace(&ws.id)?;
                Ok(ws)
            },
            |this, r| match r {
                Ok(_) => {
                    this.extras.new_ws = None;
                    // Team tabs belong to the old workspace; local ones stay.
                    this.editors.retain(|e| e.origin == Origin::Local);
                    this.active = 0;
                    this.pages.reset();
                    this.design.reset();
                    this.extras.reset();
                    this.reload_org = true;
                }
                // As the web: the server's message as a toast; the dialog
                // stays open with the typed name.
                Err(e) => {
                    if let Some(f) = this.extras.new_ws.as_mut() {
                        f.busy = false;
                    }
                    this.set_toast_error(e);
                }
            },
        );
        cx.notify();
    }

    fn render_new_workspace(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let f = self.extras.new_ws.clone().unwrap_or_default();
        let blank = self.extras.ws_name.read(cx).value().trim().is_empty();
        let off = blank || f.busy;
        // Sized to its content: `dialog`'s relative max height resolves against
        // the overlay's unsized wrapper and would clip the buttons.
        dialog(420., p)
            .max_h(px(480.))
            .child(
                dialog_title("New workspace", p)
                    .flex_none()
                    .child(self.close_button(p, cx)),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(p.dim)
                    .child("You'll be its owner and can invite people."),
            )
            .child(
                div()
                    .flex_none()
                    .child(field(Input::new(&self.extras.ws_name)).disabled(f.busy)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        btn("ws-cancel", Btn::Secondary, false, p)
                            .child("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                    )
                    .child(
                        if off {
                            btn_primary_disabled("ws-create", p.popover, p)
                        } else {
                            btn("ws-create", Btn::Primary, false, p)
                                .on_click(cx.listener(|this, _, _, cx| this.create_workspace(cx)))
                        }
                        .child(if f.busy {
                            "Creating…"
                        } else {
                            "Create"
                        }),
                    ),
            )
            .into_any_element()
    }

    fn render_example(&mut self, id: &str, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let ex = self
            .extras
            .examples
            .values()
            .filter_map(|l| l.ready())
            .flatten()
            .find(|e| e.id == id)
            .cloned();
        let Some(ex) = ex else {
            return dialog(400., p)
                .child("This example is gone.")
                .into_any_element();
        };
        let body = serde_json::from_str::<serde_json::Value>(&ex.body)
            .ok()
            .and_then(|v| serde_json::to_string_pretty(&v).ok())
            .unwrap_or(ex.body.clone());
        let ex_id = ex.id.clone();
        dialog(760., p)
            .child(dialog_title(ex.name.clone(), p).child(self.close_button(p, cx)))
            .child(h_flex().child(status_label(ex.status, "", p)))
            .when(!ex.headers.is_empty(), |d| {
                d.child(v_flex().font_family(MONO).text_size(fs_sm()).children(
                    ex.headers.iter().map(|h| {
                        h_flex()
                            .gap(px(6.))
                            .child(div().text_color(p.mute).child(format!("{}:", h.key)))
                            .child(h.value.clone())
                    }),
                ))
            })
            .child(
                div()
                    .id("example-body")
                    .h(px(320.))
                    .p(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.line)
                    .bg(p.canvas)
                    .overflow_y_scrollbar()
                    .font_family(MONO)
                    .text_size(px(12.5))
                    .child(body),
            )
            .child(
                h_flex().child(
                    btn("ex-delete", Btn::Secondary, false, p)
                        .text_color(p.err)
                        .child("Delete example")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let id = ex_id.clone();
                            if this.ws.has_example(&id) {
                                let deleted = this.ws_edit(cx, |w| {
                                    w.delete_example(&id);
                                    Ok(())
                                });
                                if deleted.is_some() {
                                    this.dialog = None;
                                    if let Some(e) = this.editor() {
                                        let rid = e.id.clone();
                                        this.load_examples(rid, cx);
                                    }
                                }
                                return;
                            }
                            this.fetch(
                                cx,
                                move |c| c.delete_example(&id),
                                |this, r| {
                                    if r.is_ok() {
                                        this.dialog = None;
                                        if let Some(e) = this.editor() {
                                            this.extras.reload_examples = Some(e.id.clone());
                                        }
                                    }
                                },
                            );
                        })),
                ),
            )
            .into_any_element()
    }

    // ----- monitors -----

    pub(super) fn load_monitors(&mut self, cx: &mut Context<Self>) {
        if self.extras.monitors.ready().is_none() {
            self.extras.monitors = Load::Loading;
        }
        self.fetch(
            cx,
            |c| c.monitors(),
            |this, r| this.extras.monitors = r.map_or_else(Load::Failed, Load::Ready),
        );
    }

    pub(super) fn new_monitor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut subs = vec![];
        let name = text_input("Checkout API health", "", &mut subs, window, cx);
        let notify = text_input("oncall@fieldline.example", "", &mut subs, window, cx);
        self._subs.extend(subs);
        self.extras.monitor_form = Some(MonitorForm {
            name,
            notify,
            target: None,
            env: None,
            interval: 60,
            open: None,
            error: None,
            saving: false,
        });
        cx.notify();
    }

    fn create_monitor(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.extras.monitor_form.as_mut() else {
            return;
        };
        let name = f.name.read(cx).value().trim().to_string();
        let notify = f.notify.read(cx).value().trim().to_string();
        let Some(target) = f.target.clone() else {
            f.error = Some("Pick a collection.".into());
            cx.notify();
            return;
        };
        if name.is_empty() {
            f.error = Some("Give the monitor a name.".into());
            cx.notify();
            return;
        }
        let (env, interval) = (f.env.clone(), f.interval);
        f.saving = true;
        f.error = None;
        self.fetch(
            cx,
            move |c| c.create_monitor(&name, &target, env.as_deref(), interval, &notify),
            |this, r| match r {
                Ok(()) => {
                    this.extras.monitor_form = None;
                    this.extras.reload_monitors = true;
                }
                Err(e) => {
                    if let Some(f) = this.extras.monitor_form.as_mut() {
                        f.saving = false;
                        f.error = Some(e);
                    }
                }
            },
        );
        cx.notify();
    }

    fn monitor_action(
        &mut self,
        id: String,
        action: &'static str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if action == "run" {
            self.extras.running = Some(id.clone());
        }
        self.fetch(
            cx,
            move |c| match action {
                "run" => c.run_monitor(&id).map(Some),
                "toggle" => c.set_monitor_enabled(&id, !enabled).map(|_| None),
                _ => c.delete_monitor(&id).map(|_| None),
            },
            |this, r| {
                this.extras.running = None;
                match r {
                    Ok(Some(run)) => {
                        this.set_toast(format!(
                            "{} passed, {} failed, {} errors",
                            run.passed, run.failed, run.errors
                        ));
                    }
                    Ok(None) => {}
                    Err(e) => this.set_toast(e),
                }
                this.extras.reload_monitors = true;
            },
        );
        cx.notify();
    }

    fn open_runs(&mut self, m: &Monitor, cx: &mut Context<Self>) {
        let id = m.id.clone();
        self.extras.runs = Some((m.id.clone(), m.name.clone(), Load::Loading));
        self.fetch(
            cx,
            move |c| c.monitor_runs(&id),
            |this, r| {
                if let Some(runs) = this.extras.runs.as_mut() {
                    runs.2 = r.map_or_else(Load::Failed, Load::Ready);
                }
            },
        );
        cx.notify();
    }

    pub(super) fn render_monitors(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let keys: Vec<String> = match &self.extras.monitors {
            Load::Ready(ms) => ms.iter().map(|m| format!("en-{}", m.id)).collect(),
            _ => vec![],
        };
        let handles: HashMap<String, FocusHandle> = keys
            .into_iter()
            .map(|k| {
                let h = self.switch_focus(&k, cx);
                (k, h)
            })
            .collect();
        let p = pal(cx);
        let dark = cx.theme().is_dark();
        let table: AnyElement = match &self.extras.monitors {
            Load::Ready(ms) if ms.is_empty() => v_flex()
                .py(px(48.))
                .items_center()
                .gap(px(6.))
                .child(div().text_color(p.dim).child("No monitors yet"))
                .child(div().text_size(fs_sm()).text_color(p.mute).child(
                    "A monitor runs a collection on a schedule and emails you when a test fails.",
                ))
                .into_any_element(),
            Load::Ready(ms) => {
                // Header and rows share one column spec, so they line up and
                // the table always fits its pane (#381).
                let head = |label: &&'static str| monitor_col(div()).truncate().child(*label);
                v_flex()
                    .child(
                        h_flex()
                            .h(px(34.))
                            .px(px(MONITOR_CELL_PAD))
                            .gap(px(MONITOR_CELL_PAD))
                            .border_b_1()
                            .border_color(p.line)
                            .text_size(fs_sm())
                            .text_color(p.mute)
                            .children(MONITOR_COLS.iter().map(head))
                            .child(div().w(px(MONITOR_ACTIONS_W)).flex_none()),
                    )
                    .children(ms.iter().map(|m| {
                        let failed = m.last_failed.unwrap_or(0) + m.last_errors.unwrap_or(0) > 0;
                        let schedule = INTERVALS
                            .iter()
                            .find(|(v, _)| *v == m.interval_min)
                            .map_or(format!("Every {} min", m.interval_min), |(_, l)| {
                                l.to_string()
                            });
                        let (id1, id2, id3, en) =
                            (m.id.clone(), m.id.clone(), m.id.clone(), m.enabled);
                        let open = m.clone();
                        let running = self.extras.running.as_deref() == Some(m.id.as_str());
                        h_flex()
                            .id(SharedString::from(format!("mon-{}", m.id)))
                            // Like the web's `.rq-table td`: at least 44 high,
                            // 6 px above and below, so wrapped text grows the row.
                            .min_h(px(44.))
                            .py(px(6.))
                            .px(px(MONITOR_CELL_PAD))
                            .gap(px(MONITOR_CELL_PAD))
                            .line_height(relative(1.45))
                            .border_b_1()
                            .border_color(p.line)
                            .hover(|d| d.bg(p.hover.opacity(0.6)))
                            .on_click(cx.listener(move |this, _, _, cx| this.open_runs(&open, cx)))
                            .child(
                                monitor_col(div())
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(m.name.clone()),
                            )
                            .child(monitor_col(div()).child(m.target_name.clone()))
                            .child(monitor_col(div()).child(schedule))
                            .child(
                                monitor_col(div()).child(match &m.last_run_at {
                                    // The web's `<Space size={6}>` plus the tag's 4 px
                                    // right margin: 10 px from the badge to the time.
                                    // In a narrow column the time goes under the badge and wraps
                                    // there, never one letter per line.
                                    Some(t) => h_flex()
                                        .flex_wrap()
                                        .gap_x(px(10.))
                                        .gap_y(px(2.))
                                        .child(if failed {
                                            tag("Failed", p.err)
                                        } else {
                                            tag("Passed", tokens::tag_ok(dark))
                                        })
                                        .child(
                                            div()
                                                .max_w_full()
                                                .text_color(p.mute)
                                                .child(crate::time::ago(t)),
                                        )
                                        .into_any_element(),
                                    None => {
                                        div().text_color(p.mute).child("Not yet").into_any_element()
                                    }
                                }),
                            )
                            .child(monitor_col(div()).child(if m.enabled {
                                short_time(&m.next_run_at)
                            } else {
                                "Paused".into()
                            }))
                            .child(
                                h_flex()
                                    .w(px(MONITOR_ACTIONS_W))
                                    .flex_none()
                                    .justify_end()
                                    .gap(px(8.))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .child(
                                        btn(
                                            SharedString::from(format!("run-{}", m.id)),
                                            Btn::Secondary,
                                            false,
                                            &p,
                                        )
                                        // The web's small button: 24 high, 8 px sides.
                                        .h(px(24.))
                                        .px(px(8.))
                                        .rounded(px(6.))
                                        .text_size(fs_sm())
                                        .child(if running { "Running…" } else { "Run now" })
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.monitor_action(id1.clone(), "run", en, cx)
                                            }),
                                        ),
                                    )
                                    .child({
                                        let key = format!("en-{}", m.id);
                                        let id4 = id2.clone();
                                        switch_small(
                                            SharedString::from(key.clone()),
                                            format!("Enable {}", m.name),
                                            en,
                                            &handles[&key],
                                            p.canvas,
                                            &p,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.monitor_action(id2.clone(), "toggle", en, cx)
                                        }))
                                        .on_key_down(
                                            cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                                                if switch_key(e.keystroke.key.as_str()) {
                                                    cx.stop_propagation();
                                                    this.monitor_action(
                                                        id4.clone(),
                                                        "toggle",
                                                        en,
                                                        cx,
                                                    )
                                                }
                                            }),
                                        )
                                    })
                                    .child(
                                        btn(
                                            SharedString::from(format!("del-{}", m.id)),
                                            Btn::Ghost,
                                            false,
                                            &p,
                                        )
                                        .h(px(24.))
                                        .text_size(fs_sm())
                                        .text_color(p.err)
                                        .child("Delete")
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.monitor_action(id3.clone(), "delete", en, cx)
                                            }),
                                        ),
                                    ),
                            )
                    }))
                    .into_any_element()
            }
            Load::Failed(e) => load_error(
                "monitors-load-error",
                "Couldn't load your monitors",
                e.clone(),
                &p,
                cx.listener(|this, _, _, cx| {
                    this.extras.monitors = Load::Loading;
                    this.load_monitors(cx);
                    cx.notify();
                }),
            )
            .into_any_element(),
            _ => div()
                .text_color(p.mute)
                .child("Loading…")
                .into_any_element(),
        };
        v_flex()
            .id("monitors")
            .size_full()
            .px(px(MONITORS_PAGE_PAD))
            .py(px(28.))
            .gap(px(20.))
            .overflow_y_scrollbar()
            .child(
                // The web's PageHeader: an h3 title (17 px, 600, line height
                // 1.3) over the secondary subtitle, the button at the bottom.
                h_flex()
                    .items_end()
                    .gap(px(12.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(17.)).line_height(relative(1.3)).font_weight(FontWeight::SEMIBOLD).child("Monitors"))
                            .child(div().line_height(relative(1.45)).text_color(p.mute).child("Run a collection on a schedule and get an email when a test fails or a request errors")),
                    )
                    .child(btn("new-monitor", Btn::Primary, false, &p).child("New monitor").on_click(cx.listener(|this, _, window, cx| this.new_monitor(window, cx)))),
            )
            .child(table)
            .into_any_element()
    }

    fn render_monitor_form(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let cols: Vec<(String, String)> = self
            .collections
            .ready()
            .map(|cs| {
                cs.iter()
                    .filter(|c| !c.id.is_empty())
                    .map(|c| (c.id.clone(), c.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let envs: Vec<(String, String)> = self
            .envs
            .ready()
            .map(|e| {
                e.items
                    .iter()
                    .filter(|e| !e.is_global)
                    .map(|e| (e.id.clone(), e.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let Some(f) = self.extras.monitor_form.as_ref() else {
            return div().into_any_element();
        };
        let label = |t: &str| div().text_color(p.dim).child(t.to_string());
        let picker = |key: &'static str, current: String, options: Vec<(String, String)>| {
            let open = f.open == Some(key);
            div()
                .relative()
                .h(px(28.))
                .child(
                    btn(
                        SharedString::from(format!("pick-{key}")),
                        Btn::Secondary,
                        false,
                        p,
                    )
                    .w_full()
                    .bg(p.raise)
                    .child(div().flex_1().truncate().child(current))
                    .child(icon(IconName::ChevronDown, 12., p.mute))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(f) = this.extras.monitor_form.as_mut() {
                            f.open = if f.open == Some(key) { None } else { Some(key) };
                        }
                        cx.notify();
                    })),
                )
                .when(open, |d| {
                    d.child(deferred(
                        menu_scroll(SharedString::from(format!("opts-{key}")), px(240.), p)
                            .top(px(28. + MENU_GAP))
                            .left_0()
                            .w_full()
                            .children(options.into_iter().map(|(v, l)| {
                                menu_item(SharedString::from(format!("opt-{key}-{v}")), p)
                                    .child(l)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(f) = this.extras.monitor_form.as_mut() {
                                            match key {
                                                "target" => f.target = Some(v.clone()),
                                                "env" => f.env = (!v.is_empty()).then(|| v.clone()),
                                                _ => f.interval = v.parse().unwrap_or(60),
                                            }
                                            f.open = None;
                                        }
                                        cx.notify();
                                    }))
                            })),
                    ))
                })
        };
        let target_name = f
            .target
            .as_ref()
            .and_then(|t| cols.iter().find(|(id, _)| id == t))
            .map_or("Pick a collection".to_string(), |(_, n)| n.clone());
        let env_name = f
            .env
            .as_ref()
            .and_then(|t| envs.iter().find(|(id, _)| id == t))
            .map_or("No environment".to_string(), |(_, n)| n.clone());
        let interval_name = INTERVALS
            .iter()
            .find(|(v, _)| *v == f.interval)
            .map_or("Every hour", |(_, l)| l)
            .to_string();
        let mut env_opts = vec![(String::new(), "No environment".to_string())];
        env_opts.extend(envs);
        dialog(480., p)
            .child(dialog_title("New monitor", p).child(self.close_button(p, cx)))
            .child(
                // The fields scroll in a short window; the title and buttons stay.
                v_flex()
                    .id("monitor-fields")
                    .flex_1()
                    .min_h_0()
                    .gap(px(12.))
                    .overflow_y_scrollbar()
                    .child(
                        v_flex()
                            .gap(px(6.))
                            .child(label("Name"))
                            .child(field(Input::new(&f.name))),
                    )
                    .child(
                        v_flex()
                            .gap(px(6.))
                            .child(label("Collection"))
                            .child(picker("target", target_name, cols)),
                    )
                    .child(
                        v_flex()
                            .gap(px(6.))
                            .child(label("Environment"))
                            .child(picker("env", env_name, env_opts)),
                    )
                    .child(
                        v_flex().gap(px(6.)).child(label("Run")).child(picker(
                            "interval",
                            interval_name,
                            INTERVALS
                                .iter()
                                .map(|(v, l)| (v.to_string(), l.to_string()))
                                .collect(),
                        )),
                    )
                    .child(
                        v_flex()
                            .gap(px(6.))
                            .child(label("Email on failure"))
                            .child(field(Input::new(&f.notify)))
                            .child(
                                div()
                                    .text_size(fs_sm())
                                    .text_color(p.mute)
                                    .child("Comma-separated. Needs email set up on the server."),
                            ),
                    )
                    .child(
                        div()
                            .text_size(fs_sm())
                            .text_color(p.mute)
                            .child("The monitor runs as you, with your access to this workspace."),
                    )
                    .children(f.error.clone().map(|e| div().text_color(p.err).child(e))),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        btn("mon-cancel", Btn::Secondary, false, p)
                            .child("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.extras.monitor_form = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        btn("mon-create", Btn::Primary, false, p)
                            .child(if f.saving { "Creating…" } else { "Create" })
                            .on_click(cx.listener(|this, _, _, cx| this.create_monitor(cx))),
                    ),
            )
            .into_any_element()
    }

    /// Try again on runs that didn't load: asks for the open monitor's runs again.
    fn reload_runs(&mut self, cx: &mut Context<Self>) {
        let Some((id, _, runs)) = self.extras.runs.as_mut() else {
            return;
        };
        *runs = Load::Loading;
        let id = id.clone();
        self.fetch(
            cx,
            move |c| c.monitor_runs(&id),
            |this, r| {
                if let Some(runs) = this.extras.runs.as_mut() {
                    runs.2 = r.map_or_else(Load::Failed, Load::Ready);
                }
            },
        );
    }

    fn render_runs(&mut self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let Some((_, name, runs)) = self.extras.runs.as_ref() else {
            return div().into_any_element();
        };
        let body: AnyElement = match runs {
            Load::Ready(rs) if rs.is_empty() => div()
                .py(px(28.))
                .w_full()
                .text_center()
                .text_color(p.mute)
                .child("No runs yet")
                .into_any_element(),
            Load::Ready(rs) => v_flex()
                .children(rs.iter().map(|r| {
                    let failed = r.failed + r.errors > 0;
                    h_flex()
                        .h(px(36.))
                        .px(px(12.))
                        .gap(px(12.))
                        .border_b_1()
                        .border_color(p.line)
                        .child(
                            div()
                                .w(px(150.))
                                .flex_none()
                                .child(short_time(&r.started_at)),
                        )
                        .child(
                            div()
                                .w(px(80.))
                                .flex_none()
                                .text_color(if failed { p.err } else { p.ok })
                                .child(if failed { "Failed" } else { "Passed" }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_color(p.dim)
                                .child(format!("{} ✓ / {} ✗", r.passed, r.failed)),
                        )
                        .child(
                            div()
                                .w(px(70.))
                                .flex_none()
                                .text_color(p.dim)
                                .child(format!("{} errors", r.errors)),
                        )
                        .child(
                            div()
                                .w(px(60.))
                                .flex_none()
                                .text_color(p.dim)
                                .child(format!("{:.1} s", r.duration_ms as f64 / 1000.)),
                        )
                }))
                .into_any_element(),
            Load::Failed(e) => load_error(
                "runs-load-error",
                "Couldn't load this monitor's runs",
                e.clone(),
                p,
                cx.listener(|this, _, _, cx| {
                    this.reload_runs(cx);
                    cx.notify();
                }),
            )
            .into_any_element(),
            _ => div()
                .text_color(p.mute)
                .child("Loading…")
                .into_any_element(),
        };
        dialog(640., p)
            .child(dialog_title(name.clone(), p).child(self.close_button(p, cx)))
            .child(
                div()
                    .id("runs")
                    .max_h(px(480.))
                    .overflow_y_scrollbar()
                    .child(body),
            )
            .into_any_element()
    }
}

#[derive(Clone)]
enum SearchTarget {
    Page(View),
    Local(String),
    Request(String, String),
    Api,
}

// ----- code snippets (server/web/src/components/CodeSnippet.tsx) -----

fn dq(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// The request as code in `lang`. {{variables}} are left as they are.
pub(super) fn snippet(r: &RequestDoc, lang: Lang) -> String {
    let (url, headers, body) = crate::local::code_parts(r);
    let m = r.method.to_uppercase();
    match lang {
        Lang::Curl => crate::local::curl(r),
        Lang::Httpie => {
            let mut lines = vec![format!("http {} {}", shell_method(&m), sq(&url))];
            lines.extend(
                headers
                    .iter()
                    .map(|(k, v)| format!("  {}", sq(&format!("{k}:{v}")))),
            );
            let cmd = lines.join(" \\\n");
            if body.is_empty() {
                cmd
            } else {
                format!("echo {} | {cmd}", sq(&body))
            }
        }
        Lang::Fetch => {
            let mut opts = vec![format!("  method: {},", dq(&m))];
            if !headers.is_empty() {
                let hs: Vec<String> = headers
                    .iter()
                    .map(|(k, v)| format!("    {}: {},", dq(k), dq(v)))
                    .collect();
                opts.push(format!("  headers: {{\n{}\n  }},", hs.join("\n")));
            }
            if !body.is_empty() {
                opts.push(if r.body_mode == "json" {
                    format!("  body: JSON.stringify({}),", body.trim())
                } else {
                    format!("  body: {},", dq(&body))
                });
            }
            format!(
                "const res = await fetch({}, {{\n{}\n}});\nconsole.log(res.status, await res.text());",
                dq(&url),
                opts.join("\n")
            )
        }
        Lang::Python => {
            let mut lines = vec![
                "import requests".to_string(),
                String::new(),
                format!("url = {}", dq(&url)),
            ];
            let mut args = vec![format!("\"{m}\""), "url".to_string()];
            if !headers.is_empty() {
                let hs: Vec<String> = headers
                    .iter()
                    .map(|(k, v)| format!("    {}: {},", dq(k), dq(v)))
                    .collect();
                lines.push(format!("headers = {{\n{}\n}}", hs.join("\n")));
                args.push("headers=headers".into());
            }
            if !body.is_empty() {
                lines.push(format!("payload = {}", dq(&body)));
                args.push("data=payload".into());
            }
            lines.push(String::new());
            lines.push(format!("response = requests.request({})", args.join(", ")));
            lines.push("print(response.status_code, response.text)".into());
            lines.join("\n")
        }
        Lang::Go => {
            let mut lines: Vec<String> = [
                "package main",
                "",
                "import (",
                "\t\"fmt\"",
                "\t\"io\"",
                "\t\"net/http\"",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();
            if !body.is_empty() {
                lines.push("\t\"strings\"".into());
            }
            lines.extend([")", "", "func main() {"].map(String::from));
            lines.push(if body.is_empty() {
                "\tvar body io.Reader".into()
            } else {
                format!("\tbody := strings.NewReader({})", dq(&body))
            });
            lines.push(format!(
                "\treq, err := http.NewRequest({}, {}, body)",
                dq(&m),
                dq(&url)
            ));
            lines.extend(["\tif err != nil {", "\t\tpanic(err)", "\t}"].map(String::from));
            lines.extend(
                headers
                    .iter()
                    .map(|(k, v)| format!("\treq.Header.Set({}, {})", dq(k), dq(v))),
            );
            lines.extend(
                [
                    "\tres, err := http.DefaultClient.Do(req)",
                    "\tif err != nil {",
                    "\t\tpanic(err)",
                    "\t}",
                    "\tdefer res.Body.Close()",
                    "\tout, _ := io.ReadAll(res.Body)",
                    "\tfmt.Println(res.Status, string(out))",
                    "}",
                ]
                .map(String::from),
            );
            lines.join("\n")
        }
    }
}

/// `role` is the signed-in person's role in the current workspace, if known.
fn is_owner_role(role: Option<&str>) -> bool {
    role == Some("owner")
}

#[cfg(test)]
mod tests {
    // Not `super::*`: that brings GPUI's own `test` attribute.
    use super::{
        Lang, MONITOR_ACTIONS_W, MONITOR_CELL_PAD, MONITOR_COLS, MONITORS_PAGE_PAD, is_owner_role,
        snippet,
    };
    use crate::app::{MIN_WINDOW_W, tokens};
    use crate::local::{Auth, Kv, RequestDoc};

    /// #493: only owners may invite; editors, viewers and a not-yet-loaded
    /// profile may not, so `invite()` sends nothing for them.
    #[test]
    fn only_owners_may_invite() {
        assert!(is_owner_role(Some("owner")));
        assert!(!is_owner_role(Some("editor")));
        assert!(!is_owner_role(Some("viewer")));
        assert!(!is_owner_role(Some("")));
        assert!(!is_owner_role(None));
    }

    /// #381: same columns, same order as the web Monitors page.
    #[test]
    fn monitor_columns_match_the_web_page() {
        assert_eq!(
            MONITOR_COLS,
            ["Monitor", "Collection", "Schedule", "Last run", "Next run"]
        );
    }

    /// #381: only the actions column has a fixed width. In the smallest
    /// window the app allows, with the sidebar dragged to its widest and the
    /// page padding taken off, every column still gets room for a word.
    #[test]
    fn monitor_table_fits_the_narrowest_pane() {
        let pane = MIN_WINDOW_W - tokens::size::SIDEBAR_MAX - 2. * MONITORS_PAGE_PAD;
        let cols = MONITOR_COLS.len() as f32;
        // Row padding on both sides, and a gap before each column's neighbour.
        let fixed = MONITOR_ACTIONS_W + 2. * MONITOR_CELL_PAD + cols * MONITOR_CELL_PAD;
        let per_col = (pane - fixed) / cols;
        assert!(per_col >= 40., "only {per_col} px per column");
    }

    #[test]
    fn empty_bearer_token_gives_no_authorization_line() {
        let mut d = doc();
        d.auth.token = String::new();
        for lang in Lang::ALL {
            assert!(!snippet(&d, lang).contains("Authorization"));
        }
        assert!(!crate::local::curl(&d).contains("Authorization"));
        d.auth.token = "t".into();
        assert!(snippet(&d, Lang::Curl).contains("Authorization: Bearer t"));
        assert!(crate::local::curl(&d).contains("Authorization: Bearer t"));
    }

    fn doc() -> RequestDoc {
        let mut d = RequestDoc::new_local("Create");
        d.method = "POST".into();
        d.url = "{{base_url}}/v2/charges".into();
        d.params = vec![Kv {
            key: "expand".into(),
            value: "customer id".into(),
            enabled: true,
            ..Default::default()
        }];
        d.headers = vec![Kv {
            key: "X-Off".into(),
            value: "1".into(),
            enabled: false,
            ..Default::default()
        }];
        d.body_mode = "json".into();
        d.body = "{\"amount\": 4200}".into();
        d.auth.kind = "bearer".into();
        d.auth.token = "{{secret_key}}".into();
        d
    }

    #[test]
    fn curl_has_params_auth_and_body_but_not_disabled_headers() {
        let s = snippet(&doc(), Lang::Curl);
        assert!(
            s.starts_with("curl -X POST '{{base_url}}/v2/charges?expand=customer+id'"),
            "{s}"
        );
        assert!(s.contains("-H 'Authorization: Bearer {{secret_key}}'"));
        assert!(s.contains("-H 'Content-Type: application/json'"));
        assert!(s.contains("--data-raw '{\"amount\": 4200}'"));
        assert!(!s.contains("X-Off"));
    }

    #[test]
    fn a_param_the_url_already_carries_is_shown_once() {
        let mut d = doc();
        d.url = "{{base_url}}/v1/users?limit=20&role=admin&q=a%20b".into();
        d.params = ["limit=20", "role=admin", "q=a b", "tag=x"]
            .iter()
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap();
                Kv {
                    key: k.into(),
                    value: v.into(),
                    enabled: true,
                    ..Default::default()
                }
            })
            .collect();
        let s = snippet(&d, Lang::Curl);
        assert!(
            s.starts_with("curl -X POST '{{base_url}}/v1/users?limit=20&role=admin&q=a%20b&tag=x'"),
            "{s}"
        );
    }

    #[test]
    fn a_param_repeated_with_another_value_is_shown_as_written() {
        let mut d = doc();
        d.url = "{{base_url}}/v1/users?tag=a".into();
        d.params[0].key = "tag".into();
        d.params[0].value = "b".into();
        assert!(
            snippet(&d, Lang::Curl).starts_with("curl -X POST '{{base_url}}/v1/users?tag=a&tag=b'")
        );
    }

    #[test]
    fn every_language_names_the_url() {
        for l in Lang::ALL {
            assert!(
                snippet(&doc(), l).contains("{{base_url}}/v2/charges"),
                "{}",
                l.label()
            );
        }
    }

    #[test]
    fn single_quotes_are_escaped_for_the_shell() {
        let mut d = doc();
        d.body = "it's".into();
        d.body_mode = "raw".into();
        assert!(snippet(&d, Lang::Curl).contains("--data-raw 'it'\\''s'"));
    }

    #[test]
    fn api_key_in_query_goes_on_the_url() {
        let mut d = doc();
        d.params.clear();
        d.auth.kind = "apikey".into();
        d.auth.key = "api_key".into();
        d.auth.value = "abc".into();
        d.auth.location = "query".into();
        assert!(
            snippet(&d, Lang::Python).contains("url = \"{{base_url}}/v2/charges?api_key=abc\"")
        );
    }

    /// The URL the cURL snippet shows.
    fn shown(d: &RequestDoc) -> String {
        let s = snippet(d, Lang::Curl);
        let first = s.lines().next().unwrap().trim_end_matches(" \\");
        first
            .strip_prefix(&format!("curl -X {} '", d.method.to_uppercase()))
            .and_then(|u| u.strip_suffix('\''))
            .unwrap_or_else(|| panic!("{s}"))
            .to_string()
    }

    fn row(key: &str, value: &str) -> Kv {
        Kv {
            key: key.into(),
            value: value.into(),
            enabled: true,
            ..Default::default()
        }
    }

    /// GET `url` with `rows` and, if given, a query API key.
    fn get(url: &str, rows: Vec<Kv>, key: Option<(&str, &str)>, encode: bool) -> RequestDoc {
        let mut d = RequestDoc::new_local("t");
        d.url = url.into();
        d.params = rows;
        if let Some((k, v)) = key {
            d.auth.kind = "apikey".into();
            d.auth.location = "query".into();
            d.auth.key = k.into();
            d.auth.value = v.into();
        }
        if !encode {
            d.extra
                .insert("settings".into(), serde_json::json!({ "encodeURL": false }));
        }
        d
    }

    /// Issue #112: the query API key is in the query once, before the
    /// fragment: in place of a typed one, of one from a Params row, or added.
    #[test]
    fn the_query_api_key_is_in_the_query_once_before_the_fragment() {
        let key = Some(("api_key", "new"));
        for encode in [true, false] {
            for (url, rows, want) in [
                // The key is typed in the URL.
                (
                    "https://x.test/items?api_key=old&a=1",
                    vec![],
                    "https://x.test/items?api_key=new&a=1",
                ),
                // The key is a Params row.
                (
                    "https://x.test/items",
                    vec![row("api_key", "old"), row("a", "1")],
                    "https://x.test/items?api_key=new&a=1",
                ),
                // The key is nowhere else.
                (
                    "https://x.test/items?a=1",
                    vec![],
                    "https://x.test/items?a=1&api_key=new",
                ),
                // The URL has a fragment, with and without a query.
                (
                    "https://x.test/items?api_key=old#top",
                    vec![row("q", "1")],
                    "https://x.test/items?api_key=new&q=1#top",
                ),
                (
                    "https://x.test/items#top",
                    vec![row("q", "1")],
                    "https://x.test/items?q=1&api_key=new#top",
                ),
            ] {
                assert_eq!(shown(&get(url, rows, key, encode)), want, "{url} {encode}");
            }
        }
    }

    #[test]
    fn params_rows_go_before_the_fragment_without_an_api_key() {
        let d = get("https://x.test/items#top", vec![row("q", "1")], None, true);
        assert_eq!(shown(&d), "https://x.test/items?q=1#top");
    }

    /// Issue #112: the snippet follows "Encode URL automatically" like the send.
    #[test]
    fn the_query_follows_the_encode_url_setting() {
        let rows = || vec![row("q", "a b"), row("r", "c%20d")];
        let on = get("https://x.test/items", rows(), None, true);
        assert_eq!(shown(&on), "https://x.test/items?q=a+b&r=c%2520d");
        let off = get("https://x.test/items", rows(), None, false);
        assert_eq!(shown(&off), "https://x.test/items?q=a b&r=c%20d");
    }

    /// Issue #112: a `{{name}}` in a row or in the query API key stays readable.
    #[test]
    fn variables_in_the_query_stay_readable() {
        for encode in [true, false] {
            let d = get(
                "{{base_url}}/items",
                vec![row("q", "{{term}}")],
                Some(("api_key", "{{token}}")),
                encode,
            );
            assert_eq!(shown(&d), "{{base_url}}/items?q={{term}}&api_key={{token}}");
        }
    }

    #[test]
    fn every_language_shows_the_same_url() {
        let d = get(
            "https://x.test/items?api_key=old#top",
            vec![row("q", "a b")],
            Some(("api_key", "{{token}}")),
            true,
        );
        for l in Lang::ALL {
            let s = snippet(&d, l);
            assert!(
                s.contains("https://x.test/items?api_key={{token}}&q=a+b#top"),
                "{}: {s}",
                l.label()
            );
            assert!(!s.contains("old"), "{}: {s}", l.label());
        }
    }

    // ----- one snippet per language, whole -----

    /// POST with a param, an enabled and a disabled header, bearer auth and a JSON body.
    fn full() -> RequestDoc {
        let mut d = doc();
        d.headers.insert(
            0,
            Kv {
                key: "Accept".into(),
                value: "application/json".into(),
                enabled: true,
                ..Default::default()
            },
        );
        d
    }

    /// GET with nothing else.
    fn bare() -> RequestDoc {
        let mut d = RequestDoc::new_local("Ping");
        d.method = "get".into();
        d.url = "https://x.test/ping".into();
        d
    }

    const URL: &str = "{{base_url}}/v2/charges?expand=customer+id";

    #[test]
    fn copy_as_curl_and_the_curl_snippet_are_the_same_command() {
        let auths = [
            Auth {
                kind: "bearer".into(),
                token: "{{tok}}".into(),
                ..Default::default()
            },
            Auth {
                kind: "basic".into(),
                username: "ann".into(),
                password: "pw".into(),
                ..Default::default()
            },
            Auth {
                kind: "apikey".into(),
                key: "X-Key".into(),
                value: "k1".into(),
                location: "header".into(),
                ..Default::default()
            },
            Auth {
                kind: "apikey".into(),
                key: "api_key".into(),
                value: "k2".into(),
                location: "query".into(),
                ..Default::default()
            },
        ];
        for auth in auths {
            let r = RequestDoc {
                method: "post".into(),
                url: "https://x.test/v1".into(),
                body_mode: "json".into(),
                body: "{\n  \"a\": \"it's\"\n}".into(),
                auth,
                ..Default::default()
            };
            let snip = snippet(&r, Lang::Curl);
            assert_eq!(snip, crate::local::curl(&r));
            assert!(snip.contains("Content-Type: application/json"), "{snip}");
            assert!(snip.contains("--data-raw"), "{snip}");
        }
    }

    #[test]
    fn curl_snippet() {
        assert_eq!(
            snippet(&full(), Lang::Curl),
            format!(
                "curl -X POST '{URL}' \\\n  -H 'Accept: application/json' \\\n  -H 'Authorization: Bearer {{{{secret_key}}}}' \\\n  -H 'Content-Type: application/json' \\\n  --data-raw '{{\"amount\": 4200}}'"
            )
        );
        assert_eq!(
            snippet(&bare(), Lang::Curl),
            "curl -X GET 'https://x.test/ping'"
        );
    }

    #[test]
    fn httpie_snippet() {
        assert_eq!(
            snippet(&full(), Lang::Httpie),
            format!(
                "echo '{{\"amount\": 4200}}' | http POST '{URL}' \\\n  'Accept:application/json' \\\n  'Authorization:Bearer {{{{secret_key}}}}' \\\n  'Content-Type:application/json'"
            )
        );
        assert_eq!(
            snippet(&bare(), Lang::Httpie),
            "http GET 'https://x.test/ping'"
        );
    }

    #[test]
    fn javascript_snippet() {
        assert_eq!(
            snippet(&full(), Lang::Fetch),
            [
                &format!("const res = await fetch(\"{URL}\", {{"),
                "  method: \"POST\",",
                "  headers: {",
                "    \"Accept\": \"application/json\",",
                "    \"Authorization\": \"Bearer {{secret_key}}\",",
                "    \"Content-Type\": \"application/json\",",
                "  },",
                "  body: JSON.stringify({\"amount\": 4200}),",
                "});",
                "console.log(res.status, await res.text());",
            ]
            .join("\n")
        );
        assert_eq!(
            snippet(&bare(), Lang::Fetch),
            "const res = await fetch(\"https://x.test/ping\", {\n  method: \"GET\",\n});\nconsole.log(res.status, await res.text());"
        );
        // A body that isn't JSON is a string.
        let mut d = bare();
        d.method = "POST".into();
        d.body_mode = "raw".into();
        d.body = "say \"hi\"\n".into();
        assert!(snippet(&d, Lang::Fetch).contains("\n  body: \"say \\\"hi\\\"\\n\",\n"));
    }

    #[test]
    fn python_snippet() {
        assert_eq!(
            snippet(&full(), Lang::Python),
            [
                "import requests",
                "",
                &format!("url = \"{URL}\""),
                "headers = {",
                "    \"Accept\": \"application/json\",",
                "    \"Authorization\": \"Bearer {{secret_key}}\",",
                "    \"Content-Type\": \"application/json\",",
                "}",
                "payload = \"{\\\"amount\\\": 4200}\"",
                "",
                "response = requests.request(\"POST\", url, headers=headers, data=payload)",
                "print(response.status_code, response.text)",
            ]
            .join("\n")
        );
        assert_eq!(
            snippet(&bare(), Lang::Python),
            "import requests\n\nurl = \"https://x.test/ping\"\n\nresponse = requests.request(\"GET\", url)\nprint(response.status_code, response.text)"
        );
    }

    #[test]
    fn go_snippet() {
        assert_eq!(
            snippet(&full(), Lang::Go),
            [
                "package main",
                "",
                "import (",
                "\t\"fmt\"",
                "\t\"io\"",
                "\t\"net/http\"",
                "\t\"strings\"",
                ")",
                "",
                "func main() {",
                "\tbody := strings.NewReader(\"{\\\"amount\\\": 4200}\")",
                &format!("\treq, err := http.NewRequest(\"POST\", \"{URL}\", body)"),
                "\tif err != nil {",
                "\t\tpanic(err)",
                "\t}",
                "\treq.Header.Set(\"Accept\", \"application/json\")",
                "\treq.Header.Set(\"Authorization\", \"Bearer {{secret_key}}\")",
                "\treq.Header.Set(\"Content-Type\", \"application/json\")",
                "\tres, err := http.DefaultClient.Do(req)",
                "\tif err != nil {",
                "\t\tpanic(err)",
                "\t}",
                "\tdefer res.Body.Close()",
                "\tout, _ := io.ReadAll(res.Body)",
                "\tfmt.Println(res.Status, string(out))",
                "}",
            ]
            .join("\n")
        );
        // No body: no "strings" import, a nil reader.
        let s = snippet(&bare(), Lang::Go);
        assert!(!s.contains("\"strings\""), "{s}");
        assert!(
            s.contains(
                "\tvar body io.Reader\n\treq, err := http.NewRequest(\"GET\", \"https://x.test/ping\", body)"
            ),
            "{s}"
        );
    }

    #[test]
    fn the_languages_are_listed_as_in_the_web_app() {
        let labels: Vec<&str> = Lang::ALL.iter().map(|l| l.label()).collect();
        assert_eq!(labels, ["cURL", "JavaScript", "Python", "Go", "HTTPie"]);
    }

    fn headers_of(d: &RequestDoc) -> String {
        snippet(d, Lang::Curl)
    }

    #[test]
    fn each_auth_kind_in_a_snippet() {
        let mut d = bare();
        for kind in ["none", "inherit", ""] {
            d.auth.kind = kind.into();
            d.auth.token = "stale".into();
            assert_eq!(
                headers_of(&d),
                "curl -X GET 'https://x.test/ping'",
                "{kind}"
            );
        }
        d.auth.kind = "basic".into();
        d.auth.username = "alex".into();
        d.auth.password = "hunter2".into();
        let s = headers_of(&d);
        // The password is never written into a snippet.
        assert!(
            s.contains("-H 'Authorization: Basic <base64 of alex:…>'"),
            "{s}"
        );
        assert!(!s.contains("hunter2"));
        d.auth.password.clear();
        assert!(headers_of(&d).contains("-H 'Authorization: Basic <base64 of alex:>'"));

        d.auth.kind = "apikey".into();
        d.auth.key = "X-API-Key".into();
        d.auth.value = "{{api_key}}".into();
        d.auth.location = "header".into();
        assert_eq!(
            headers_of(&d),
            "curl -X GET 'https://x.test/ping' \\\n  -H 'X-API-Key: {{api_key}}'"
        );
        d.auth.location = "query".into();
        d.auth.value = "a b".into();
        d.url = "https://x.test/ping?x=1".into();
        assert_eq!(
            headers_of(&d),
            "curl -X GET 'https://x.test/ping?x=1&X-API-Key=a+b'"
        );
        // No key name: nothing is added.
        d.auth.key.clear();
        assert_eq!(headers_of(&d), "curl -X GET 'https://x.test/ping?x=1'");

        // AWS Signature and Digest are signed or answered when sending: the
        // web's snippets add no header for them, and no secret is written.
        d.url = "https://x.test/ping".into();
        d.auth = crate::local::Auth {
            kind: "awsv4".into(),
            access_key: "AKID".into(),
            secret_key: "hunter2".into(),
            session_token: "tok".into(),
            region: "us-east-1".into(),
            service: "execute-api".into(),
            ..Default::default()
        };
        assert_eq!(headers_of(&d), "curl -X GET 'https://x.test/ping'");
        d.auth = crate::local::Auth {
            kind: "digest".into(),
            username: "alex".into(),
            password: "hunter2".into(),
            ..Default::default()
        };
        assert_eq!(headers_of(&d), "curl -X GET 'https://x.test/ping'");
        for lang in Lang::ALL {
            assert!(!snippet(&d, lang).contains("hunter2"), "{}", lang.label());
        }
    }

    #[test]
    fn each_body_mode_in_a_snippet() {
        let mut d = bare();
        d.method = "POST".into();
        d.body = "a=1".into();
        let first = "curl -X POST 'https://x.test/ping'";
        for (mode, expected) in [
            ("none", first.to_string()),
            ("", first.to_string()),
            ("raw", format!("{first} \\\n  --data-raw 'a=1'")),
            (
                "json",
                format!("{first} \\\n  -H 'Content-Type: application/json' \\\n  --data-raw 'a=1'"),
            ),
            (
                "graphql",
                format!("{first} \\\n  -H 'Content-Type: application/json' \\\n  --data-raw 'a=1'"),
            ),
            (
                "form-urlencoded",
                format!(
                    "{first} \\\n  -H 'Content-Type: application/x-www-form-urlencoded' \\\n  --data-raw 'a=1'"
                ),
            ),
        ] {
            d.body_mode = mode.into();
            assert_eq!(snippet(&d, Lang::Curl), expected, "{mode}");
        }
    }

    #[test]
    fn a_content_type_header_of_your_own_is_not_doubled() {
        let mut d = full();
        d.headers[0].key = "content-type".into();
        d.headers[0].value = "application/vnd.fieldline+json".into();
        let s = snippet(&d, Lang::Curl);
        assert!(s.contains("-H 'content-type: application/vnd.fieldline+json'"));
        assert!(!s.contains("Content-Type: application/json"), "{s}");
    }

    #[test]
    fn quotes_and_backslashes_are_escaped_in_code_strings() {
        let mut d = bare();
        d.headers = vec![Kv {
            key: "X-Note".into(),
            value: "a \"quoted\" \\ value".into(),
            enabled: true,
            ..Default::default()
        }];
        let escaped = "\"a \\\"quoted\\\" \\\\ value\"";
        assert!(snippet(&d, Lang::Fetch).contains(&format!("    \"X-Note\": {escaped},")));
        assert!(snippet(&d, Lang::Python).contains(&format!("    \"X-Note\": {escaped},")));
        assert!(snippet(&d, Lang::Go).contains(&format!("req.Header.Set(\"X-Note\", {escaped})")));
        // The shell ones use single quotes, so only `'` needs care.
        d.headers[0].value = "it's".into();
        assert!(snippet(&d, Lang::Curl).contains("-H 'X-Note: it'\\''s'"));
        assert!(snippet(&d, Lang::Httpie).contains("'X-Note:it'\\''s'"));
    }

    #[test]
    fn keyless_and_disabled_params_are_left_out_and_values_are_escaped() {
        let mut d = bare();
        d.params = [("q", "a&b=c/d", true), ("", "x", true), ("off", "1", false)]
            .iter()
            .map(|(k, v, on)| Kv {
                key: k.to_string(),
                value: v.to_string(),
                enabled: *on,
                ..Default::default()
            })
            .collect();
        assert_eq!(
            snippet(&d, Lang::Curl),
            "curl -X GET 'https://x.test/ping?q=a%26b%3Dc%2Fd'"
        );
    }
}

#[cfg(test)]
mod share_tests {
    use super::invite_enabled;

    #[test]
    fn invite_needs_an_owner_and_an_email() {
        assert!(invite_enabled(true, "ana@example.com"));
        assert!(invite_enabled(true, "  ana@example.com  "));
        assert!(!invite_enabled(true, ""));
        assert!(!invite_enabled(true, "   "));
        assert!(!invite_enabled(false, "ana@example.com"));
    }
}
