//! The Requara desktop window, laid out like the Requara web app:
//!
//!   top bar:  logo · workspace · search (⌘K) · environment · theme · Share · account
//!   sidebar:  Requests / APIs / Environments / History / Mock servers / Monitors /
//!             Design / Docs / Cookies, then the Collections tree
//!   canvas:   the page on an inset panel; for Requests the open tabs, the request
//!             (name, method and address, Send) with the editor and the response
//!             side by side
//!
//! It works with no account: "My requests" are kept on this computer and sent
//! straight from it. Signing in to the organization's Requara server adds the
//! team's collections, environments, APIs, monitors and mock servers.

use gpui_kit::component::RopeExt as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use std::collections::HashMap;

use gpui_kit::base::input::TextareaState;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::api::{self, Client, Collection, Environments, Me, Provider, Workspace};
use crate::auth;
use crate::local::{self, Auth, Kv, LocalResponse, RequestDoc};
use crate::oauth;
use crate::settings::{Settings, normalize_server_url};
use crate::signin;
use crate::workspace::{self, Workspace as LocalWorkspace};

pub mod already_open;
mod ask;
mod ask_setup;
mod console;
mod design;
mod extras;
mod local_ws;
mod move_org_ui;
mod pages;
mod preferences;
mod sign_in;
mod style;
mod tokens;
mod transfer;
mod updater;
mod versions;
mod websocket;

use style::px;
use style::*;
pub use style::{ThemePref, apply_theme, load_fonts};

/// The smallest window the app allows (main.rs). Layout tests check the
/// screens fit it. Note: design/redesign/ux.md asks for 1180 (tokens.rs
/// `WINDOW_MIN_W`); the app has always allowed 960.
pub const MIN_WINDOW_W: f32 = 960.;
pub const MIN_WINDOW_H: f32 = 600.;
/// The narrowest response head that holds the tab row (96), the gap (8) and the status
/// (72) with time, size and buttons on one line. Below it they go under the tabs.
const RESP_HEAD_ONE_LINE: f32 = 380.;

actions!(
    requara,
    [
        SaveRequest,
        SendRequest,
        ToggleConsole,
        ToggleAsk,
        OpenSearch,
        FocusFilter,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        CheckForUpdates,
        OpenSettings,
        Quit,
        WsMenuNext,
        WsMenuPrev,
        CancelSend
    ]
);

/// Whether this run asks GitHub for updates. Only a screenshot run does not
/// (it shows sample data), and only a build with the `screenshot` feature has
/// screenshot runs: in a release build no environment variable turns the
/// update check off.
fn checks_for_updates() -> bool {
    #[cfg(feature = "screenshot")]
    let screenshot_run = std::env::var_os("REQUARA_SHOT").is_some();
    #[cfg(not(feature = "screenshot"))]
    let screenshot_run = false;
    !screenshot_run
}

#[cfg(test)]
mod shot_send_tests {
    use super::shot_send_target;

    /// The hook is on only with the screenshot feature and a non-empty URL.
    #[test]
    fn the_send_hook_is_off_without_the_feature_or_the_variable() {
        let url = Some("http://127.0.0.1:8765/zen");
        assert_eq!(shot_send_target(false, url), None, "no feature, no hook");
        assert_eq!(shot_send_target(true, None), None, "no variable, no hook");
        assert_eq!(shot_send_target(true, Some("")), None, "empty, no hook");
        assert_eq!(shot_send_target(true, Some("  ")), None, "blank, no hook");
        assert_eq!(
            shot_send_target(true, url).as_deref(),
            Some("http://127.0.0.1:8765/zen")
        );
    }
}

#[cfg(all(test, not(feature = "screenshot")))]
mod update_check_tests {
    /// Without the screenshot feature there is nothing to read: always on.
    #[test]
    fn a_build_without_screenshots_always_checks_for_updates() {
        assert!(super::checks_for_updates());
    }
}

/// The gate for REQUARA_SHOT_SEND=<url>: on only in a build with the `screenshot`
/// feature, and only with a non-empty URL.
#[cfg(any(test, feature = "screenshot"))]
fn shot_send_target(screenshot_feature: bool, value: Option<&str>) -> Option<String> {
    if !screenshot_feature {
        return None;
    }
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

/// The URL a screenshot run sends the open request to, if REQUARA_SHOT_SEND is set.
#[cfg(feature = "screenshot")]
fn shot_send_url() -> Option<String> {
    shot_send_target(
        cfg!(feature = "screenshot"),
        std::env::var("REQUARA_SHOT_SEND").ok().as_deref(),
    )
}

/// Sets the UI zoom (percent), saves it and redraws every window.
///
/// Not while the data folder is closed.
pub fn set_zoom(percent: u32, cx: &mut App) {
    if crate::writes::closed() {
        return;
    }
    let v = style::set_zoom_percent(percent);
    Settings::update_or_log(|s| s.zoom = (v != 100).then_some(v));
    style::apply_brand(cx);
    cx.refresh_windows();
}

/// Zoom shortcuts and the menu bar (App and View menus). Call once at start.
pub fn init_zoom(cx: &mut App) {
    // Screenshot runs ignore the saved zoom, so captures are at the design's
    // sizes (REQUARA_SHOT_ZOOM sets another zoom for one run).
    let shot = cfg!(feature = "screenshot") && std::env::var_os("REQUARA_SHOT").is_some();
    let saved = if shot { None } else { Settings::load().zoom };
    style::set_zoom_percent(saved.unwrap_or(100));
    cx.on_action(|_: &ZoomIn, cx| set_zoom(style::zoom_percent() + 10, cx));
    cx.on_action(|_: &ZoomOut, cx| set_zoom(style::zoom_percent().saturating_sub(10), cx));
    cx.on_action(|_: &ZoomReset, cx| set_zoom(100, cx));
    cx.on_action(|_: &Quit, cx| on_quit(cx));
    cx.set_menus(vec![
        gpui_kit::Menu {
            name: "Requara".into(),
            items: vec![
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action("Quit Requara", Quit),
            ],
            disabled: false,
        },
        gpui_kit::Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Actual Size", ZoomReset),
                MenuItem::action("Zoom In", ZoomIn),
                MenuItem::action("Zoom Out", ZoomOut),
            ],
            disabled: false,
        },
    ]);
}

/// ⌘S saves and ⌘↵ sends the open request, ⌘K searches (Ctrl on Windows and Linux).
/// The window's app, so ⌘Q and the menu's Quit reach it whatever has the
/// focus (or nothing does).
struct MainApp(WeakEntity<RequaraApp>);
impl Global for MainApp {}

/// The window's red close button (#568): the same path as ⌘Q. The window
/// never closes by itself: once nothing is left to decide, the quit ends
/// the app; with a team tab to decide, the unsaved-changes strip shows.
pub fn on_close_request(cx: &mut App) -> bool {
    match cx.try_global::<MainApp>().and_then(|m| m.0.upgrade()) {
        Some(app) => {
            app.update(cx, |app, cx| app.quit(cx));
            false
        }
        None => true,
    }
}

/// Quit: through the window's save-or-ask path ([`RequaraApp::quit`]), never
/// straight out.
fn on_quit(cx: &mut App) {
    match cx.try_global::<MainApp>().and_then(|m| m.0.upgrade()) {
        Some(app) => app.update(cx, |app, cx| app.quit(cx)),
        None => cx.quit(),
    }
}

pub fn bind_keys(cx: &mut App) {
    // Tab inside the workspace switcher cycles its rows (the window's own Tab
    // would move focus out of the open menu). Bound to the menu's key context.
    cx.bind_keys([
        KeyBinding::new("tab", WsMenuNext, Some("WsMenu")),
        KeyBinding::new("shift-tab", WsMenuPrev, Some("WsMenu")),
    ]);
    let key = |mac: &'static str, other: &'static str| {
        if cfg!(target_os = "macos") {
            mac
        } else {
            other
        }
    };
    cx.bind_keys([
        KeyBinding::new(key("cmd-s", "ctrl-s"), SaveRequest, None),
        KeyBinding::new(key("cmd-enter", "ctrl-enter"), SendRequest, None),
        KeyBinding::new(key("cmd-.", "ctrl-."), CancelSend, None),
        // ⌥⌘C, as in the web app.
        KeyBinding::new(key("cmd-alt-c", "ctrl-alt-c"), ToggleConsole, None),
        KeyBinding::new(key("cmd-k", "ctrl-k"), OpenSearch, None),
        KeyBinding::new(key("cmd-j", "ctrl-j"), ToggleAsk, None),
        // "/" opens the sidebar filter, unless a text field has focus.
        KeyBinding::new("/", FocusFilter, Some("!Input")),
        // UI zoom, 80% to 150% in 10% steps.
        KeyBinding::new(key("cmd-=", "ctrl-="), ZoomIn, None),
        KeyBinding::new(key("cmd-+", "ctrl-+"), ZoomIn, None),
        KeyBinding::new(key("cmd--", "ctrl--"), ZoomOut, None),
        KeyBinding::new(key("cmd-0", "ctrl-0"), ZoomReset, None),
        KeyBinding::new(key("cmd-,", "ctrl-,"), OpenSettings, None),
        KeyBinding::new(key("cmd-q", "ctrl-q"), Quit, None),
    ]);
}

/// The Send slot's width, shared by Send and Cancel (#474), measured from the
/// web's Send button in Firefox at 100%: 90.8 px, rounded.
const SEND_SLOT_W: f32 = 91.;

/// How long a send runs before any progress shows (design/interaction.md section 6),
/// so a quick answer never flashes a spinner, the bars or the dim.
const PROGRESS_DELAY: std::time::Duration = std::time::Duration::from_millis(150);

/// The meta line while sending: "Sending…", plus the time from 1 s on ("Sending… 3.2 s").
pub fn sending_text(took: std::time::Duration) -> String {
    let tenths = took.as_millis() / 100;
    if tenths < 10 {
        "Sending…".to_string()
    } else {
        format!("Sending… {}.{} s", tenths / 10, tenths % 10)
    }
}

/// The meta line after Cancel (design/interaction.md section 6): "Cancelled after 3.2 s.",
/// the time to one decimal, rounded down like the web.
pub fn cancelled_text(took: std::time::Duration) -> String {
    let tenths = took.as_millis() / 100;
    format!("Cancelled after {}.{} s.", tenths / 10, tenths % 10)
}

/// Whether a send started as `sent` is still the one awaited: no later send or
/// cancel has moved the request on, and it has no answer yet.
fn is_current_send(current: u64, sent: u64, loading: bool) -> bool {
    current == sent && loading
}

/// Something loaded or sent in the background.
enum Load<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

/// The focus of a dialog that is open.
struct FocusHold {
    /// Has the focus when the dialog has no field to give it to, so it hears Escape and
    /// nothing under it is typed into.
    focus: FocusHandle,
    /// The focus before the dialog took it. None while it isn't open.
    from: Option<Option<FocusHandle>>,
}

impl FocusHold {
    fn new(cx: &App) -> Self {
        FocusHold {
            focus: cx.focus_handle(),
            from: None,
        }
    }
}

impl<T> Load<T> {
    fn is_loading(&self) -> bool {
        matches!(self, Load::Loading)
    }
    fn ready(&self) -> Option<&T> {
        match self {
            Load::Ready(v) => Some(v),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Apis,
    Requests,
    Design,
    Docs,
    History,
    Mocks,
    Environments,
    Monitors,
}

impl View {
    /// The sidebar's sections, in the web app's order; Design and Docs are the
    /// desktop's own.
    const NAV: [View; 4] = [
        View::Requests,
        View::History,
        View::Environments,
        View::Mocks,
    ];

    fn label(self) -> &'static str {
        match self {
            View::Apis => "APIs",
            View::Requests => "Collections",
            View::Design => "Design",
            View::Docs => "Docs",
            View::History => "History",
            View::Mocks => "Mock servers",
            View::Environments => "Environments",
            View::Monitors => "Monitors",
        }
    }

    fn icon(self) -> IconName {
        match self {
            View::Requests => IconName::Layers,
            View::Apis => IconName::Boxes,
            View::Environments => IconName::Globe,
            View::History => IconName::Clock,
            View::Mocks => IconName::Server,
            View::Monitors => IconName::Activity,
            View::Design => IconName::PencilRuler,
            View::Docs => IconName::BookOpen,
        }
    }
}

/// Where a request tab sits in the strip, in the web's order (#597).
fn tab_index(tab: ConfigTab) -> usize {
    match tab {
        ConfigTab::Params => 0,
        ConfigTab::Headers => 1,
        ConfigTab::Body => 2,
        ConfigTab::Auth => 3,
        ConfigTab::Scripts => 4,
        ConfigTab::Settings => 5,
    }
}

/// The tab at strip position `ix` (the inverse of `tab_index`).
fn tab_at(ix: usize) -> ConfigTab {
    [
        ConfigTab::Params,
        ConfigTab::Headers,
        ConfigTab::Body,
        ConfigTab::Auth,
        ConfigTab::Scripts,
        ConfigTab::Settings,
    ][ix]
}

/// The 24 px fade on the side where request tabs are cut off (#597).
fn tab_fade(left: bool, canvas_bg: Hsla) -> Div {
    let from = linear_color_stop(canvas_bg.opacity(0.), 0.);
    let to = linear_color_stop(canvas_bg, 1.);
    let angle = if left { 270. } else { 90. };
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .w(px(24.))
        .when(left, |d| d.left_0())
        .when(!left, |d| d.right_0())
        .bg(linear_gradient(angle, from, to))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfigTab {
    Params,
    Auth,
    Headers,
    Body,
    Scripts,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RespTab {
    Body,
    Headers,
    Tests,
    Cookies,
    Timeline,
}

/// A row of the workspace switcher menu, as its click does.
#[derive(Clone)]
enum WsRow {
    Local,
    Team(String),
    SignIn,
    New,
}

/// The one dropdown that can be open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Method,
    AuthType,
    GrantType,
    JwtAlgorithm,
    Env,
    Account,
    Workspace,
    Theme,
    NewItem,
    More,
    /// The title row's "…": the open request's actions.
    Request,
}

/// The one dialog that can be open over the window.
#[derive(Clone, PartialEq, Eq)]
enum Dialog {
    Search,
    Share,
    Code,
    Cookies,
    Example(String),
    /// Import a collection or a cURL command (`transfer.rs`).
    Import,
    /// The in-app update, in whichever state it is (see `updater.rs`).
    Update,
    /// Settings › Preferences (see `preferences.rs`).
    Preferences,
    /// The data folder is closed: the stranded beta data dialog (see `updater`).
    Return,
    /// Mocks › New mock server (`pages.rs`).
    NewMock,
    /// Mocks › a mock server's settings.
    MockSettings(String),
    /// Mocks › delete a mock server.
    DeleteMock(String),
    /// APIs › New API: the Create an API dialog (`pages.rs`).
    NewApi,
    /// APIs › Import OpenAPI.
    ImportApi,
    /// Who answers in Ask Requara on this computer (`ask_setup.rs`).
    AskSetup,
    /// The versions of one of the organization's requests (`versions.rs`).
    Versions(String),
    /// The versions of one of the organization's environments (`versions.rs`).
    EnvVersions(String),
    /// The organization's deleted requests, collections and environments.
    Deleted,
    /// Asks before one of the organization's requests is deleted (`versions.rs`).
    DeleteRequest {
        id: String,
        name: String,
    },
    /// Asks before one of the organization's collections is deleted (`versions.rs`).
    DeleteCollection {
        id: String,
        name: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// Saved on this computer, sent from this computer.
    Local,
    /// Saved on the organization's server, sent from there.
    Team,
}

struct KvRow {
    key: Entity<InputState>,
    value: Entity<InputState>,
    desc: Entity<InputState>,
    enabled: bool,
}

/// A response from a local send or from the organization's server.
struct Resp {
    status: i64,
    status_text: String,
    duration_ms: i64,
    size_bytes: i64,
    headers: Vec<(String, String)>,
    request_headers: usize,
    body: String,
    error: Option<String>,
    tests: Vec<api::TestResult>,
    timeline: Vec<api::Phase>,
    logs: Vec<String>,
    script_error: Option<String>,
}

impl From<LocalResponse> for Resp {
    fn from(r: LocalResponse) -> Self {
        Resp {
            status: r.status as i64,
            status_text: r.status_text,
            duration_ms: r.duration_ms as i64,
            size_bytes: r.size_bytes as i64,
            headers: r.headers,
            request_headers: 0,
            body: r.body,
            error: None,
            tests: vec![],
            timeline: vec![],
            logs: vec![],
            script_error: None,
        }
    }
}

impl From<api::RunResult> for Resp {
    fn from(r: api::RunResult) -> Self {
        // Pretty-print JSON, like the web app.
        let body = serde_json::from_str::<serde_json::Value>(&r.body)
            .ok()
            .and_then(|v| serde_json::to_string_pretty(&v).ok())
            .unwrap_or(r.body);
        Resp {
            status: r.status,
            status_text: r.status_text,
            duration_ms: r.duration_ms,
            size_bytes: r.size_bytes,
            headers: r.headers.into_iter().map(|h| (h.key, h.value)).collect(),
            request_headers: r.request_headers.map_or(0, |h| h.len()),
            body,
            error: r.error.filter(|e| !e.is_empty()),
            tests: r.tests.unwrap_or_default(),
            timeline: r.timeline.unwrap_or_default(),
            logs: r.logs.unwrap_or_default(),
            script_error: r.script_error.filter(|e| !e.is_empty()),
        }
    }
}

/// One open request tab. Each keeps its own inputs, so unsaved edits survive
/// switching tabs.
struct Editor {
    origin: Origin,
    id: String,
    api: String,
    folder: String,
    /// As last saved; the tab is "dirty" when the inputs differ from it.
    doc: RequestDoc,
    name: Entity<InputState>,
    url: Entity<InputState>,
    /// The URL field has focus: show the raw input, else the coloured URL.
    url_focused: std::rc::Rc<std::cell::Cell<bool>>,
    method: String,
    params: Vec<KvRow>,
    headers: Vec<KvRow>,
    auth_kind: String,
    auth_in: String,
    auth_token: Entity<InputState>,
    auth_user: Entity<InputState>,
    auth_pass: Entity<InputState>,
    auth_key: Entity<InputState>,
    auth_value: Entity<InputState>,
    /// OAuth 2.0 (the web's AuthEditor): the grant and its fields.
    auth_grant: String,
    auth_pkce: String,
    auth_client_auth: String,
    auth_access: Entity<InputState>,
    auth_url: Entity<InputState>,
    auth_token_url: Entity<InputState>,
    auth_client_id: Entity<InputState>,
    auth_client_secret: Entity<InputState>,
    /// The scope, with the web's hint for the grant: "read write" for client
    /// credentials and password, OpenID's for the authorization code.
    auth_scope: Entity<InputState>,
    auth_scope_code: Entity<InputState>,
    auth_audience: Entity<InputState>,
    /// The authorization code grant: the tokens got by signing in.
    oauth_tokens: oauth::TokenSet,
    /// Set while signing in in the browser; storing true cancels it.
    oauth_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// The redirect URI of the last sign-in (its port is picked by the OS).
    oauth_redirect: Option<String>,
    /// The JWT payload box's height (unzoomed px), and a drag of its grip:
    /// the pointer's y where it started and the height then.
    payload_h: f32,
    payload_drag: Option<(f32, f32)>,
    /// JWT bearer.
    auth_alg: String,
    auth_secret: Entity<InputState>,
    auth_payload: Entity<TextareaState>,
    auth_prefix: Entity<InputState>,
    /// AWS Signature (Digest uses auth_user and auth_pass).
    auth_access_key: Entity<InputState>,
    auth_secret_key: Entity<InputState>,
    auth_session_token: Entity<InputState>,
    auth_region: Entity<InputState>,
    auth_service: Entity<InputState>,
    body_mode: String,
    body: Entity<TextareaState>,
    pre: Entity<TextareaState>,
    post: Entity<TextareaState>,
    tab: ConfigTab,
    pre_script_tab: bool,
    /// Per-request settings (followRedirects, verifySSL, encodeURL, timeoutMs and
    /// `transport::FIELDS`).
    settings: serde_json::Map<String, serde_json::Value>,
    timeout: Entity<InputState>,
    /// The Network settings: the proxy, then the certificate, its key and the CA
    /// certificates, in the order of `transport::FIELDS`.
    proxy: Entity<InputState>,
    pems: [Entity<TextareaState>; 3],
    /// Their heights; each has the web's resize grip at its bottom right.
    pem_h: [f32; 3],
    result: Load<Resp>,
    /// The answer before the send in flight: Cancel brings it back.
    previous: Load<Resp>,
    /// Counts each send; an answer from an earlier send (or one cancelled) is dropped.
    send_seq: u64,
    /// When the send in flight started, for "Cancelled after N s.".
    sent_at: Option<std::time::Instant>,
    /// Set by Cancel until the next send: the time it took to cancel.
    cancelled_after: Option<std::time::Duration>,
    /// The Send slot while it is Cancel: Esc cancels when it has the focus.
    cancel_focus: FocusHandle,
    /// Closes the connection of the send in flight.
    abort: Option<local::Abort>,
    resp_tab: RespTab,
    saving: bool,
    notice: Option<String>,
    /// A WebSocket request: its own fields, connection and log (`websocket.rs`).
    ws: Option<websocket::WsPane>,
    _subs: Vec<Subscription>,
}

/// The Auth tab's control height and row gap: the web AuthEditor's (30, 14).
const AUTH_CONTROL_H: f32 = 30.;
const AUTH_GAP: f32 = 14.;

/// `value`, or `default` when it is empty.
fn or(value: &str, default: &str) -> String {
    if value.is_empty() { default } else { value }.to_string()
}

fn text_input(
    placeholder: &'static str,
    value: &str,
    subs: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<RequaraApp>,
) -> Entity<InputState> {
    let value = value.to_string();
    let e = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(value)
    });
    style::register_field(&e.focus_handle(cx));
    // Re-render the window as people type (dirty dot, blank table row).
    subs.push(cx.subscribe(&e, |_, _, _: &InputEvent, cx| cx.notify()));
    e
}

/// A text input whose value is hidden until its eye is clicked (the web's Input.Password).
fn secret_input(
    placeholder: &'static str,
    value: &str,
    subs: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<RequaraApp>,
) -> Entity<InputState> {
    let e = text_input(placeholder, value, subs, window, cx);
    e.update(cx, |s, cx| s.set_masked(true, window, cx));
    e
}

fn text_area(
    placeholder: &'static str,
    value: &str,
    subs: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<RequaraApp>,
) -> Entity<TextareaState> {
    let value = value.to_string();
    let e = cx.new(|cx| {
        TextareaState::new(window, cx)
            .placeholder(placeholder)
            .default_value(value)
    });
    style::register_field(&e.focus_handle(cx));
    subs.push(cx.subscribe(&e, |_, _, _: &InputEvent, cx| cx.notify()));
    e
}

fn kv_row(
    kv: &Kv,
    key_hint: &'static str,
    subs: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<RequaraApp>,
) -> KvRow {
    KvRow {
        key: text_input(key_hint, &kv.key, subs, window, cx),
        // The design shows only the key's hint on the empty row.
        value: text_input("", &kv.value, subs, window, cx),
        desc: text_input("", &kv.description, subs, window, cx),
        enabled: kv.enabled,
    }
}

impl KvRow {
    fn read(&self, cx: &App) -> Kv {
        Kv {
            key: self.key.read(cx).value().to_string(),
            value: self.value.read(cx).value().to_string(),
            description: self.desc.read(cx).value().to_string(),
            enabled: self.enabled,
        }
    }
    fn is_blank(&self, cx: &App) -> bool {
        let kv = self.read(cx);
        kv.key.is_empty() && kv.value.is_empty() && kv.description.is_empty()
    }
}

impl Editor {
    /// Whether the send in flight has run long enough for its progress to show.
    fn shows_progress(&self) -> bool {
        self.result.is_loading()
            && self
                .sent_at
                .is_some_and(|at| at.elapsed() >= PROGRESS_DELAY)
    }

    fn new(
        origin: Origin,
        doc: RequestDoc,
        api: String,
        folder: String,
        window: &mut Window,
        cx: &mut Context<RequaraApp>,
    ) -> Self {
        let mut subs = vec![];
        let s = &mut subs;
        let a = doc.auth.clone();
        let settings = doc
            .extra
            .get("settings")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        let timeout_text = settings
            .get("timeoutMs")
            .and_then(|v| v.as_i64())
            .filter(|ms| *ms > 0)
            .map(|ms| ms.to_string())
            .unwrap_or_default();
        let is_ws = doc.is_websocket();
        let hint = if is_ws {
            "wss://echo.websocket.org"
        } else {
            "https://api.example.com/path"
        };
        let url = text_input(hint, &doc.url, s, window, cx);
        let ws = is_ws.then(|| websocket::WsPane::new(&doc, s, window, cx));
        // Enter in the URL bar sends (or connects), like the web app.
        let url_focused = std::rc::Rc::new(std::cell::Cell::new(false));
        let focus_flag = url_focused.clone();
        s.push(
            cx.subscribe(&url, move |this, _, event: &InputEvent, cx| match event {
                InputEvent::PressEnter { .. } if is_ws => this.ws_connect(cx),
                InputEvent::PressEnter { .. } => this.send_active(cx),
                InputEvent::Focus => {
                    focus_flag.set(true);
                    cx.notify();
                }
                InputEvent::Blur => {
                    focus_flag.set(false);
                    cx.notify();
                }
                _ => {}
            }),
        );
        Editor {
            origin,
            id: doc.id.clone(),
            api,
            folder,
            name: text_input("Request name", &doc.name, s, window, cx),
            url,
            url_focused,
            method: if doc.method.is_empty() && !is_ws {
                "GET".into()
            } else {
                doc.shown_method().to_string()
            },
            params: doc
                .params
                .iter()
                .map(|kv| kv_row(kv, "Key", s, window, cx))
                .collect(),
            headers: doc
                .headers
                .iter()
                .map(|kv| kv_row(kv, "Key", s, window, cx))
                .collect(),
            auth_kind: if a.kind.is_empty() {
                "inherit".into()
            } else {
                a.kind.clone()
            },
            auth_in: if a.location.is_empty() {
                "header".into()
            } else {
                a.location.clone()
            },
            auth_token: secret_input("{{token}}", &a.token, s, window, cx),
            auth_user: text_input("", &a.username, s, window, cx),
            auth_pass: secret_input("", &a.password, s, window, cx),
            auth_key: text_input("X-API-Key", &a.key, s, window, cx),
            auth_value: secret_input("{{api_key}}", &a.value, s, window, cx),
            auth_grant: or(&a.grant_type, "manual"),
            auth_pkce: or(&a.pkce, "S256"),
            auth_client_auth: or(&a.client_auth, "header"),
            auth_access: secret_input("{{access_token}}", &a.token, s, window, cx),
            auth_url: text_input(
                "https://auth.example.com/authorize",
                &a.auth_url,
                s,
                window,
                cx,
            ),
            auth_token_url: text_input(
                "https://auth.example.com/oauth/token",
                &a.token_url,
                s,
                window,
                cx,
            ),
            auth_client_id: text_input("", &a.client_id, s, window, cx),
            auth_client_secret: secret_input("", &a.client_secret, s, window, cx),
            auth_scope: text_input("read write", &a.scope, s, window, cx),
            auth_scope_code: text_input("openid profile offline_access", &a.scope, s, window, cx),
            auth_audience: text_input("https://api.example.com", &a.audience, s, window, cx),
            oauth_tokens: oauth::TokenSet {
                access_token: a.token.clone(),
                refresh_token: a.refresh_token.clone(),
                expires_at: a.expires_at,
            },
            oauth_cancel: None,
            oauth_redirect: None,
            payload_h: 95.,
            payload_drag: None,
            auth_alg: or(&a.algorithm, "HS256"),
            auth_secret: secret_input("{{jwt_secret}}", &a.secret, s, window, cx),
            auth_payload: text_area(
                r#"{"sub": "{{user_id}}", "exp": 1924992000}"#,
                &a.payload,
                s,
                window,
                cx,
            ),
            auth_prefix: text_input("Bearer", &a.header_prefix, s, window, cx),
            auth_access_key: text_input("{{aws_access_key_id}}", &a.access_key, s, window, cx),
            auth_secret_key: secret_input(
                "{{aws_secret_access_key}}",
                &a.secret_key,
                s,
                window,
                cx,
            ),
            auth_session_token: secret_input("", &a.session_token, s, window, cx),
            auth_region: text_input("us-east-1", &a.region, s, window, cx),
            auth_service: text_input("execute-api", &a.service, s, window, cx),
            body_mode: if doc.body_mode.is_empty() {
                "none".into()
            } else {
                doc.body_mode.clone()
            },
            body: text_area("Request body", &doc.body, s, window, cx),
            pre: text_area(
                "// runs before the request: req, env.get/set, console.log",
                &doc.pre_script,
                s,
                window,
                cx,
            ),
            post: text_area(
                "// runs after the response: res.status, res.json, test(), expect(), env.set",
                &doc.post_script,
                s,
                window,
                cx,
            ),
            tab: if doc.body_mode == "none" || doc.body_mode.is_empty() {
                ConfigTab::Params
            } else {
                ConfigTab::Body
            },
            pre_script_tab: false,
            timeout: text_input("30000", &timeout_text, s, window, cx),
            proxy: text_input(
                "http://proxy.example.com:3128",
                setting_text(&settings, "proxy"),
                s,
                window,
                cx,
            ),
            pem_h: [PEM_H; 3],
            pems: [
                ("clientCert", "{{client_cert}}"),
                ("clientKey", "{{client_key}}"),
                ("caCert", "-----BEGIN CERTIFICATE-----"),
            ]
            .map(|(key, hint)| text_area(hint, setting_text(&settings, key), s, window, cx)),
            settings,
            result: Load::Idle,
            previous: Load::Idle,
            send_seq: 0,
            sent_at: None,
            cancelled_after: None,
            cancel_focus: cx.focus_handle(),
            abort: None,
            resp_tab: RespTab::Body,
            saving: false,
            notice: None,
            ws,
            doc,
            _subs: subs,
        }
    }

    /// Keeps one empty row at the end of each table; typing in it makes a new entry.
    fn ensure_blank_rows(&mut self, window: &mut Window, cx: &mut Context<RequaraApp>) {
        for (rows, hint) in [
            (&mut self.params, "Add parameter"),
            (&mut self.headers, "Add header"),
        ] {
            if rows.last().is_none_or(|r| !r.is_blank(cx)) {
                rows.push(kv_row(
                    &Kv {
                        enabled: true,
                        ..Default::default()
                    },
                    hint,
                    &mut self._subs,
                    window,
                    cx,
                ));
            }
        }
    }

    /// The request as the inputs have it now.
    fn to_doc(&self, cx: &App) -> RequestDoc {
        let text = |e: &Entity<InputState>| e.read(cx).value().to_string();
        if let Some(ws) = &self.ws {
            return RequestDoc {
                name: text(&self.name),
                url: text(&self.url),
                ..ws.edited(&self.doc, cx)
            };
        }
        let rows = |rows: &Vec<KvRow>| {
            rows.iter()
                .filter(|r| !r.is_blank(cx))
                .map(|r| r.read(cx))
                .collect()
        };
        // The same type as saved: start from what was saved, so fields this
        // tab doesn't show (another grant's, AWS Signature's) are kept.
        let saved = &self.doc.auth;
        let same_kind =
            self.auth_kind == saved.kind || (saved.kind.is_empty() && self.auth_kind == "inherit");
        let mut auth = if same_kind {
            Auth {
                kind: self.auth_kind.clone(),
                ..saved.clone()
            }
        } else {
            Auth {
                kind: self.auth_kind.clone(),
                ..Default::default()
            }
        };
        // A choice left at its default is written as the saved request had it.
        let choice = |edited: &str, saved: &str, default: &str| {
            if saved.is_empty() && edited == default {
                String::new()
            } else {
                edited.to_string()
            }
        };
        match self.auth_kind.as_str() {
            "oauth2" => {
                let code = self.auth_grant == "authorization_code";
                auth.grant_type = choice(&self.auth_grant, &saved.grant_type, "manual");
                if code {
                    auth.token = self.oauth_tokens.access_token.clone();
                    auth.refresh_token = self.oauth_tokens.refresh_token.clone();
                    auth.expires_at = self.oauth_tokens.expires_at;
                    auth.scope = text(&self.auth_scope_code);
                } else {
                    if self.auth_grant == "manual" {
                        auth.token = text(&self.auth_access);
                    }
                    auth.scope = text(&self.auth_scope);
                }
                auth.auth_url = text(&self.auth_url);
                auth.token_url = text(&self.auth_token_url);
                auth.client_id = text(&self.auth_client_id);
                auth.client_secret = text(&self.auth_client_secret);
                auth.audience = text(&self.auth_audience);
                auth.username = text(&self.auth_user);
                auth.password = text(&self.auth_pass);
                auth.client_auth = choice(&self.auth_client_auth, &saved.client_auth, "header");
                auth.pkce = choice(&self.auth_pkce, &saved.pkce, "S256");
            }
            "jwt" => {
                auth.algorithm = choice(&self.auth_alg, &saved.algorithm, "HS256");
                auth.secret = text(&self.auth_secret);
                auth.payload = self.auth_payload.read(cx).value().to_string();
                auth.header_prefix = text(&self.auth_prefix);
            }
            "bearer" => auth.token = text(&self.auth_token),
            "awsv4" => {
                auth.access_key = text(&self.auth_access_key);
                auth.secret_key = text(&self.auth_secret_key);
                auth.session_token = text(&self.auth_session_token);
                auth.region = text(&self.auth_region);
                auth.service = text(&self.auth_service);
            }
            "basic" | "digest" => {
                auth.username = text(&self.auth_user);
                auth.password = text(&self.auth_pass);
            }
            "apikey" => {
                auth.key = text(&self.auth_key);
                auth.value = text(&self.auth_value);
                auth.location = self.auth_in.clone();
            }
            _ => {}
        }
        // Don't count an untouched auth block as an edit.
        if auth.kind == self.doc.auth.kind
            && auth.kind != "apikey"
            && self.doc.auth.location.is_empty()
        {
            auth.location = String::new();
        }
        if self.doc.auth.kind.is_empty() && auth.kind == "inherit" {
            auth.kind = String::new();
        }
        let mut extra = self.doc.extra.clone();
        let mut settings = self.settings.clone();
        set_timeout(&mut settings, self.timeout.read(cx).value().as_ref());
        let [proxy, cert, key, ca] = crate::transport::FIELDS;
        set_text(&mut settings, proxy, self.proxy.read(cx).value().as_ref());
        for (field, pem) in [cert, key, ca].into_iter().zip(&self.pems) {
            set_text(&mut settings, field, pem.read(cx).value().as_ref());
        }
        if !settings.is_empty() || extra.contains_key("settings") {
            extra.insert("settings".into(), settings.into());
        }
        RequestDoc {
            name: text(&self.name),
            method: self.method.clone(),
            url: text(&self.url),
            params: rows(&self.params),
            headers: rows(&self.headers),
            body_mode: if self.doc.body_mode.is_empty() && self.body_mode == "none" {
                String::new()
            } else {
                self.body_mode.clone()
            },
            body: self.body.read(cx).value().to_string(),
            auth,
            pre_script: self.pre.read(cx).value().to_string(),
            post_script: self.post.read(cx).value().to_string(),
            extra,
            ..self.doc.clone()
        }
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.to_doc(cx) != self.doc
    }

    /// `doc` is now what is saved. The tab's settings take its timeout, so a
    /// timeout typed and saved in this tab is cleared the same way as one the
    /// request was opened with. The switches are left as they are: one may
    /// have been flipped while the save was on its way.
    fn saved(&mut self, doc: RequestDoc) {
        match doc.extra.get("settings").and_then(|s| s.get("timeoutMs")) {
            Some(ms) => self.settings.insert("timeoutMs".into(), ms.clone()),
            None => self.settings.remove("timeoutMs"),
        };
        for field in crate::transport::FIELDS {
            match doc.extra.get("settings").and_then(|s| s.get(field)) {
                Some(v) => self.settings.insert(field.into(), v.clone()),
                None => self.settings.remove(field),
            };
        }
        self.doc = doc;
        self.notice = None;
    }
}

/// The Network textareas' height: the web's two rows.
const PEM_H: f32 = 56.;

/// Dragging a Network textarea's resize grip (its index in `Editor::pems`).
struct PemResize(usize);

/// A text setting of the request, empty when it has none.
fn setting_text<'a>(
    settings: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> &'a str {
    settings.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

/// Writes a text field into the settings to save, as typed. An emptied field is saved as
/// "", as the web does, and left out for a request that never had it.
fn set_text(settings: &mut serde_json::Map<String, serde_json::Value>, key: &str, text: &str) {
    if !text.is_empty() || settings.contains_key(key) {
        settings.insert(key.into(), text.into());
    }
}

/// Writes the timeout field into the settings to save. A time in milliseconds
/// is kept; anything else (empty, not a number, zero or less) means "the
/// default", written as 0 once the request has had a timeout, as the web
/// does, and left out for a request that never had one.
fn set_timeout(settings: &mut serde_json::Map<String, serde_json::Value>, field: &str) {
    match field.trim().parse::<i64>() {
        Ok(ms) if ms > 0 => {
            settings.insert("timeoutMs".into(), ms.into());
        }
        _ if settings.contains_key("timeoutMs") => {
            settings.insert("timeoutMs".into(), 0.into());
        }
        _ => {}
    }
}

/// Where sign-in stands, as the one line the end-to-end check reads:
/// `signed-in <email>` once the server answered for the account, `failed
/// <why>` when sign-in or that first call failed, otherwise the step it is at
/// (`loading` between the code exchange and the account, or the panel's name).
/// It never carries the session token or the sign-in code.
#[cfg(any(test, feature = "screenshot"))]
fn sign_in_state(
    signed_in: bool,
    account: Option<Result<&str, &str>>,
    panel: &str,
    error: Option<&str>,
) -> String {
    let one_line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    match (signed_in, account, error) {
        (true, Some(Ok(email)), _) => format!("signed-in {}", one_line(email)),
        (true, Some(Err(e)), _) => format!("failed {}", one_line(e)),
        (true, None, _) => "loading".into(),
        (false, _, Some(e)) => format!("failed {}", one_line(e)),
        (false, _, None) => panel.into(),
    }
}

/// Links the system handed the app before its window took them. `main`
/// moves them into the window (see `RequaraApp::open_links`).
pub static PENDING_LINKS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The optional sign-in panel (#539: see `app/sign_in.rs`).
#[derive(Clone)]
enum SignIn {
    Closed,
    /// The address field. `back`: the server remembered or named by a link,
    /// to go back to ("Use a different server" sets it; none on first use).
    Server {
        back: Option<String>,
    },
    /// Asking the server for its options. `server` is shown while it does.
    Checking {
        server: String,
    },
    Choose {
        server: String,
        org: String,
        providers: Vec<Provider>,
    },
    Waiting {
        server: String,
        provider: String,
    },
    /// The server didn't answer; "Try again" asks it again.
    Unreachable {
        server: String,
    },
    /// The server answered with no sign-in options.
    NoOptions {
        server: String,
    },
    /// A link names another server than the one remembered: confirm first.
    Switch {
        server: String,
    },
}

pub struct RequaraApp {
    settings: Settings,
    view: View,
    menu: Option<Menu>,
    dialog: Option<Dialog>,
    theme: ThemePref,
    /// Focus handles for the shared switches, by key, so each keeps its
    /// Tab stop and focus ring across frames.
    switch_focus: HashMap<String, FocusHandle>,

    // ----- requests -----
    /// Collections, environments and requests kept on this computer.
    ws: LocalWorkspace,
    /// Requests sent from this computer while signed out.
    sent: crate::history::History,
    local: local_ws::LocalUi,
    editors: Vec<Editor>,
    active: usize,
    /// Team requests fetched and waiting for the next render to get their inputs.
    pending_open: Vec<(RequestDoc, String, String)>,
    /// A request just made, whose address gets the focus when it opens.
    focus_url: Option<String>,
    opening: Option<String>,
    /// A dirty team tab the person asked to close.
    confirm_close: Option<String>,
    /// ⌘Q is waiting on the unsaved-changes strip; quits once every tab is decided.
    quitting: bool,
    /// The app was told to quit (what tests check).
    quit_requested: bool,
    filter: Entity<InputState>,
    /// Whether the Collections filter row is shown (the funnel icon or "/").
    filter_open: bool,
    tree_open: HashMap<String, bool>,
    banner: Option<String>,

    // ----- organization (optional) -----
    client: Option<Client>,
    server_input: Entity<InputState>,
    sign_in: SignIn,
    sign_in_attempt: u64,
    sign_in_error: Option<String>,
    /// The focus handles of the sign-in panel, in tab order (see `app/sign_in.rs`).
    sign_in_focus: Vec<FocusHandle>,
    /// Set when the sign-in panel opens: the address field is cleared and the
    /// focus goes into it, once per opening (#765).
    sign_in_focus_due: bool,
    /// Set when the address step is opened by the person: the field is cleared (#765).
    sign_in_clear_due: bool,
    /// The "Move to {org}…" dialog for a local collection (#541).
    move_org: Option<move_org_ui::MoveOrg>,
    /// The organization the server named, for the sign-in titles.
    org_name: Option<String>,
    me: Load<(Me, Vec<Workspace>)>,
    envs: Load<Environments>,
    active_env: Option<String>,
    ask: ask::Ask,
    collections: Load<Vec<Collection>>,
    /// Counts the loads of the organization's list: only the last one's answer is shown.
    collections_seq: u64,
    /// APIs, History, Environments and Mock servers.
    pages: pages::Pages,
    /// Design and Docs.
    design: design::Design,
    /// The log of this session's sends, at the foot of the work card.
    console: console::Console,
    /// Search, Share, Code, Cookies, Monitors and Examples.
    extras: extras::Extras,
    versions: versions::VersionsUi,
    transfer: transfer::Transfer,
    /// The in-app update: the sidebar row and its dialog.
    updater: updater::Updater,
    /// The MCP access card's state (`preferences.rs`).
    mcp: preferences::McpState,
    /// Set when the workspace changed: reload everything on the next frame.
    reload_org: bool,
    /// Screenshot mode: the dialog or menu to open once the window exists.
    #[allow(dead_code)]
    shot_dialog: Option<String>,
    /// Where the workspace and environment buttons are, for their menus' height.
    ws_spot: Spot,
    env_spot: Spot,
    /// The title row's "…" button: where it is, and its place in the Tab order.
    request_spot: Spot,
    request_focus: FocusHandle,
    /// The first row of its menu, focused when the keyboard opens it.
    request_first: FocusHandle,
    /// Whether the four OAuth grant types fit side by side in the Auth pane,
    /// as measured in the last frame; when not, they show as a select.
    grants_fit: std::rc::Rc<std::cell::Cell<bool>>,
    /// Whether the request pane is under 480 px wide, as measured in the last
    /// frame: the timeout setting then stacks under its label (#546).
    pane_narrow: std::rc::Rc<std::cell::Cell<bool>>,
    /// The request tabs' scroll position; the selected tab is kept in view (#597).
    tabs_scroll: ScrollHandle,
    /// The tab index last scrolled into view.
    tabs_seen: std::rc::Rc<std::cell::Cell<Option<usize>>>,
    /// The request tab that last had the keyboard focus, so Tab onto a tab that is cut off scrolls it into view (#345).
    tabs_focus_seen: std::rc::Rc<std::cell::Cell<Option<usize>>>,
    /// Keyboard focus for each request tab, in strip order.
    tab_focus: Vec<FocusHandle>,
    /// The response tabs' scroll position: they scroll when the meta takes room (#531).
    resp_tabs_scroll: ScrollHandle,
    /// The response head is under `RESP_HEAD_ONE_LINE` wide.
    resp_head_narrow: std::rc::Rc<std::cell::Cell<bool>>,
    /// Whether response tabs are cut off on the right, as measured in the last frame.
    resp_tabs_cut: std::rc::Rc<std::cell::Cell<bool>>,
    ws_scroll: ScrollHandle,
    /// The menu the last mouse press closed by landing outside it (see `leave_menu`).
    menu_left: Option<Menu>,
    dialog_hold: FocusHold,
    /// The same for Publish and Update from file in Design.
    panel_hold: FocusHold,
    /// The focus in the last frame.
    focus_seen: Option<FocusHandle>,
    /// Keyboard focus for the workspace button and the menu's "This computer" row.
    ws_focus: FocusHandle,
    ws_local_focus: FocusHandle,
    /// The switcher's other rows (team workspaces, sign-in, new), after "This computer".
    ws_row_focus: Vec<FocusHandle>,
    #[allow(dead_code)]
    shot_send: Option<String>,
    /// Screenshot mode: keep the workspace menu scrolled to its last row.
    #[allow(dead_code)]
    shot_menu_end: bool,
    /// Screenshot mode: REQUARA_SHOT_TAB/AUTH/SCROLL still to apply.
    #[cfg(feature = "screenshot")]
    shot_editor: bool,
    /// Screenshot mode: a response to show on the first opened request.
    shot_resp: Option<Resp>,
    /// Screenshot mode with the reference data: hide this computer's requests.
    shot_ref: bool,

    _subs: Vec<Subscription>,
}

/// Moves the focus `step` rows along the switcher menu, wrapping at either end.
fn cycle_ws_focus(rows: &[(FocusHandle, WsRow)], step: isize, window: &mut Window, cx: &mut App) {
    let Some(ix) = rows.iter().position(|(h, _)| h.is_focused(window)) else {
        return;
    };
    let n = rows.len() as isize;
    let next = (ix as isize + step).rem_euclid(n) as usize;
    window.focus(&rows[next].0, cx);
}

impl RequaraApp {
    /// The Tab-stop handle of the shared switch called `key`, made on first use.
    fn switch_focus(&mut self, key: &str, cx: &mut Context<Self>) -> FocusHandle {
        self.switch_focus
            .entry(key.to_string())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    /// The method the tree shows for a request: the open tab's draft, like the web, else the saved one.
    fn tree_method<'a>(&'a self, origin: Origin, id: &str, saved: &'a str) -> &'a str {
        self.editors
            .iter()
            .find(|e| e.origin == origin && e.id == id)
            .map_or(saved, |e| e.method.as_str())
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(MainApp(cx.entity().downgrade()));
        let settings = Settings::load();
        let ws = LocalWorkspace::load();
        let mut subs = vec![];
        let local = local_ws::LocalUi::new(&mut subs, window, cx);
        let filter = text_input("Filter", "", &mut subs, window, cx);
        let server_input = text_input("requara.yourcompany.com", "", &mut subs, window, cx);
        let theme = ThemePref::parse(settings.theme.as_deref());
        // With "Match system", follow the system's light/dark changes.
        subs.push(Self::close_menus_on_escape(cx));
        subs.push(cx.observe_window_appearance(window, |this, window, cx| {
            if this.theme == ThemePref::System {
                apply_theme(ThemePref::System, Some(window), cx);
            }
        }));

        // Signed in before? Reconnect quietly; the app still opens on the requests.
        let client = settings
            .server_url
            .as_deref()
            .and_then(|url| Some((url, auth::load_token(url)?)))
            .and_then(|(url, token)| Client::new(url, Some(token)).ok());

        let pages = pages::Pages::new(&mut subs, window, cx);
        let design = design::Design::new(&mut subs, window, cx);
        let console = console::Console::new(&mut subs, window, cx);
        let extras = extras::Extras::new(&mut subs, window, cx);
        let transfer = transfer::Transfer::new(&mut subs, window, cx);
        let updater = updater::Updater::new(&settings, cx);
        let ask = ask::Ask::new(&settings, &mut subs, window, cx);
        let mut this = Self {
            settings,
            view: View::Requests,
            menu: None,
            dialog: None,
            theme,
            switch_focus: HashMap::new(),
            ws,
            sent: crate::history::History::load(),
            local,
            editors: vec![],
            active: 0,
            pending_open: vec![],
            focus_url: None,
            opening: None,
            confirm_close: None,
            quitting: false,
            quit_requested: false,
            filter,
            filter_open: false,
            tree_open: HashMap::new(),
            banner: None,
            client,
            server_input,
            sign_in: SignIn::Closed,
            sign_in_attempt: 0,
            sign_in_error: None,
            sign_in_focus: Vec::new(),
            sign_in_focus_due: false,
            sign_in_clear_due: false,
            move_org: None,
            org_name: None,
            me: Load::Idle,
            envs: Load::Idle,
            active_env: None,
            ask,
            collections: Load::Idle,
            collections_seq: 0,
            pages,
            design,
            console,
            extras,
            versions: Default::default(),
            transfer,
            updater,
            mcp: preferences::McpState::default(),
            reload_org: false,
            shot_dialog: None,
            ws_spot: Spot::default(),
            env_spot: Spot::default(),
            request_spot: Spot::default(),
            request_focus: cx.focus_handle().tab_stop(true),
            request_first: cx.focus_handle().tab_stop(true),
            grants_fit: Default::default(),
            pane_narrow: Default::default(),
            tabs_scroll: ScrollHandle::new(),
            tabs_seen: Default::default(),
            tabs_focus_seen: Default::default(),
            tab_focus: (0..6).map(|_| cx.focus_handle().tab_stop(true)).collect(),
            resp_tabs_scroll: ScrollHandle::new(),
            resp_head_narrow: Default::default(),
            resp_tabs_cut: Default::default(),
            ws_scroll: ScrollHandle::new(),
            menu_left: None,
            dialog_hold: FocusHold::new(cx),
            panel_hold: FocusHold::new(cx),
            focus_seen: None,
            ws_focus: cx.focus_handle().tab_stop(true),
            ws_local_focus: cx.focus_handle(),
            ws_row_focus: Vec::new(),
            shot_send: None,
            shot_menu_end: false,
            #[cfg(feature = "screenshot")]
            shot_editor: false,
            shot_resp: None,
            shot_ref: false,
            _subs: subs,
        };
        if let Some(first) = this.ws.requests().next().cloned() {
            let (api, folder) = this.local_path(&first.id);
            this.editors
                .push(Editor::new(Origin::Local, first, api, folder, window, cx));
        }
        this.refresh_local();
        if this.client.is_some() {
            this.load_organization(cx);
        }
        if checks_for_updates() {
            this.start_update_checks(cx);
        }
        if let Some(n) = this.ws.notice.take() {
            this.toast_error_long(n, cx);
        }
        this
    }

    /// Screenshot mode (development builds only): go to the page and state
    /// named by REQUARA_SHOT_* so each screen can be rendered to a PNG.
    ///
    /// The request pane's state goes on the request in front once it has opened
    /// (also with REQUARA_SHOT_REF): REQUARA_SHOT_TAB (params, headers, body,
    /// auth, scripts, settings), REQUARA_SHOT_AUTH ("oauth2:client_credentials",
    /// "jwt", …) and REQUARA_SHOT_SCROLL=auth-end, which scrolls the pane to its
    /// end so the lower Auth fields and the footer show. REQUARA_SHOT_DIALOG=grant-type
    /// opens the OAuth grant-type menu (shown when the grants don't fit one row,
    /// e.g. with REQUARA_SHOT_ZOOM=130). REQUARA_SHOT_SCROLL=tree:<px> scrolls the
    /// sidebar's tree down that far; REQUARA_SHOT_TREE=long gives it enough rows to.
    #[cfg(feature = "screenshot")]
    /// Screenshot mode only: the design reference's data (design/redesign/ref),
    /// so the app can be compared with it pixel for pixel.
    fn shot_seed_reference(&mut self, dark: bool) {
        let mut cols = serde_json::json!([
            {"id": "c1", "kind": "collection", "name": "Users API", "folders": [{"name": "", "requests": [
                {"id": "r1", "name": "List users", "method": "GET"},
                {"id": "r2", "name": "Create user", "method": "POST"},
                {"id": "r3", "name": "Get user by id", "method": "GET"},
                {"id": "r4", "name": "Update profile", "method": "PATCH"},
                {"id": "r5", "name": "Remove user", "method": "DELETE"}]}]},
            {"id": "c2", "kind": "collection", "name": "Billing", "folders": [{"name": "", "requests": [
                {"id": "r6", "name": "Invoices", "method": "GET"},
                {"id": "r7", "name": "Charge card", "method": "POST"}]}]},
            {"id": "c3", "kind": "collection", "name": "Webhooks", "folders": []}
        ]);
        // REQUARA_SHOT_TREE=long: 40 more requests in Users API, so the tree scrolls.
        if std::env::var("REQUARA_SHOT_TREE").as_deref() == Ok("long")
            && let Some(list) = cols
                .pointer_mut("/0/folders/0/requests")
                .and_then(|l| l.as_array_mut())
        {
            list.extend((1..=40).map(|n| {
                serde_json::json!({"id": format!("x{n}"), "name": format!("Request {n}"), "method": "GET"})
            }));
        }
        if let Ok(cols) = serde_json::from_value(cols) {
            self.collections = Load::Ready(cols);
        }
        let doc = |id: &str,
                   name: &str,
                   method: &str,
                   url: &str,
                   params: serde_json::Value,
                   headers: serde_json::Value| {
            serde_json::from_value::<RequestDoc>(serde_json::json!({
                "id": id, "name": name, "method": method, "url": url,
                "params": params, "headers": headers,
            }))
            .ok()
        };
        let list = doc(
            "r1",
            "List users",
            "GET",
            "{{base_url}}/v1/users?limit=20&role=admin",
            serde_json::json!([
                {"key": "limit", "value": "20", "description": "Page size, max 100"},
                {"key": "role", "value": "admin", "description": "Filter by role"},
                {"key": "cursor", "value": "{{next_cursor}}", "description": "From previous page", "enabled": false}
            ]),
            serde_json::json!([
                {"key": "Accept", "value": "application/json"},
                {"key": "Authorization", "value": "Bearer {{token}}"},
                {"key": "X-Request-Id", "value": "{{$uuid}}"},
                {"key": "User-Agent", "value": "Requara"}
            ]),
        );
        let others = [
            doc(
                "r2",
                "Create user",
                "POST",
                "{{base_url}}/v1/users",
                serde_json::json!([]),
                serde_json::json!([]),
            ),
            doc(
                "r6",
                "Invoices",
                "GET",
                "{{base_url}}/v1/invoices",
                serde_json::json!([]),
                serde_json::json!([]),
            ),
        ];
        for d in std::iter::once(list).chain(others).flatten() {
            let api = if d.id == "r6" { "Billing" } else { "Users API" };
            self.pending_open.push((d, api.into(), api.into()));
        }
        let body = r#"{"data":[{"id":"usr_8f2k","name":"Ada Lovelace","email":"ada@fieldline.example","role":"admin","active":true,"created":"2026-11-02T09:14:00Z"},{"id":"usr_3m9q","name":"Grace Hopper","role":"member"}],"next_cursor":"c_20","total":2}"#;
        // REQUARA_SHOT_STATUS="404 Not Found" shows another status in the meta.
        let (status, status_text) = std::env::var("REQUARA_SHOT_STATUS")
            .ok()
            .and_then(|v| {
                let (code, text) = v.split_once(' ').unwrap_or((v.as_str(), ""));
                Some((code.parse().ok()?, text.to_string()))
            })
            .unwrap_or((200, "OK".to_string()));
        self.shot_resp = Some(Resp {
            status,
            status_text,
            duration_ms: 142,
            size_bytes: 2458,
            headers: (0..12)
                .map(|i| (format!("x-header-{i}"), String::new()))
                .collect(),
            request_headers: 0,
            body: body.into(),
            error: None,
            tests: vec![],
            timeline: vec![],
            logs: vec![],
            script_error: None,
        });
        let green = if dark { "#4ADE80" } else { "#15803D" };
        if let Ok(envs) = serde_json::from_value(serde_json::json!({
            "items": [{"id": "e1", "name": "Production", "color": green}],
            "activeId": "e1",
        })) {
            self.envs = Load::Ready(envs);
            self.active_env = Some("e1".into());
        }
        self.view = View::Requests;
        self.shot_ref = true;
    }

    /// Screenshot mode only: REQUARA_SHOT_TAB, REQUARA_SHOT_METHOD and REQUARA_SHOT_AUTH on the
    /// request in front, and REQUARA_SHOT_SCROLL=auth-end.
    #[cfg(feature = "screenshot")]
    fn shot_apply_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        // The sign-in address field, as typed in (REQUARA_SHOT_TYPED), for the
        // address-step shot (#765).
        if let Some(address) = var("REQUARA_SHOT_TYPED") {
            self.server_input
                .update(cx, |s, cx| s.set_value(address, window, cx));
        }
        // A request to a given URL, for the response screenshots. The send itself
        // is made once, by shot_setup and shot_send_now (REQUARA_SHOT_SEND=<url>).
        if let Some(url) = shot_send_url().or_else(|| var("REQUARA_SHOT_URL"))
            && let Some(input) = self.editors.get(self.active).map(|e| e.url.clone())
        {
            input.update(cx, |s, cx| s.set_value(url, window, cx));
        }
        // The open request as one in a collection, for the "Inherit from collection" label.
        if var("REQUARA_SHOT_IN_COLLECTION").is_some()
            && let Some(e) = self.editors.get_mut(self.active)
        {
            e.doc.extra.insert("apiId".into(), "c1".into());
        }
        if let Some(e) = self.editors.get_mut(self.active) {
            e.tab = match var("REQUARA_SHOT_TAB").as_deref() {
                Some("params") => ConfigTab::Params,
                Some("auth") => ConfigTab::Auth,
                Some("headers") => ConfigTab::Headers,
                Some("body") => ConfigTab::Body,
                Some("scripts") => ConfigTab::Scripts,
                Some("settings") => ConfigTab::Settings,
                _ => e.tab,
            };
            // An unsaved method on the open tab, as if picked from the method menu.
            if let Some(m) = var("REQUARA_SHOT_METHOD") {
                e.method = m;
            }
            // An auth type to show on the Auth tab: "oauth2:authorization_code", "jwt", …
            if let Some(kind) = var("REQUARA_SHOT_AUTH") {
                let (kind, grant) = kind.split_once(':').unwrap_or((&kind, ""));
                e.auth_kind = kind.to_string();
                if !grant.is_empty() {
                    e.auth_grant = grant.to_string();
                }
            }
        }
        // The unsaved-changes strip for the open tab (as after closing it with edits).
        if var("REQUARA_SHOT_CONFIRM_CLOSE").is_some() {
            self.confirm_close = self.editors.get(self.active).map(|e| e.id.clone());
        }
        // The request pane scrolled to its end, as a person would with the
        // wheel, so the lower Auth fields and the footer are in the picture.
        // Two frames later: the pane needs one to lay out the new tab.
        let scroll = var("REQUARA_SHOT_SCROLL");
        let tree = scroll
            .as_deref()
            .and_then(|s| s.strip_prefix("tree:")?.parse::<f32>().ok());
        if tree.is_some() || scroll.as_deref() == Some("auth-end") {
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |window, cx| {
                    // Inside the request pane (the card's left half) at any window size, or
                    // in the middle of the sidebar for its tree.
                    let size = window.viewport_size();
                    let (at, by) = match tree {
                        Some(by) => (
                            point(px(tokens::size::SIDEBAR / 2.), size.height * 0.6),
                            px(by),
                        ),
                        None => (point(size.width * 0.4, size.height * 0.6), px(5000.)),
                    };
                    window.dispatch_event(
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position: at,
                            ..Default::default()
                        }),
                        cx,
                    );
                    window.dispatch_event(
                        PlatformInput::Scroll(ScrollEvent {
                            position: at,
                            delta: ScrollDelta::Pixels(point(px(0.), -by)),
                            ..Default::default()
                        }),
                        cx,
                    );
                    window.refresh();
                });
            });
        }
    }

    /// Screenshot mode only: where sign-in stands, as one line, for the
    /// end-to-end check (dev/scripts/e2e_desktop_signin.py) to read from the
    /// file named by REQUARA_SHOT_STATE_FILE.
    #[cfg(feature = "screenshot")]
    pub fn shot_state(&self) -> String {
        let panel = match &self.sign_in {
            SignIn::Closed => "closed",
            SignIn::Server { .. } => "server",
            SignIn::Checking { .. } => "checking",
            SignIn::Choose { .. } => "choose",
            SignIn::Waiting { .. } => "waiting",
            SignIn::Unreachable { .. } => "unreachable",
            SignIn::NoOptions { .. } => "nooptions",
            SignIn::Switch { .. } => "switch",
        };
        let account = match &self.me {
            Load::Ready((me, _)) => Some(Ok(me.email.as_str())),
            Load::Failed(e) => Some(Err(e.as_str())),
            Load::Idle | Load::Loading => None,
        };
        sign_in_state(
            self.client.is_some(),
            account,
            panel,
            self.sign_in_error.as_deref(),
        )
    }

    #[cfg(feature = "screenshot")]
    pub fn shot_setup(&mut self, cx: &mut Context<Self>) {
        // The open request shows an answer (in memory only, no request sent, no file
        // written): REQUARA_SHOT_SCRIPT_ERROR=1 with a failing script's notice,
        // REQUARA_SHOT_TESTS=1 with one passed test.
        let script_error = std::env::var_os("REQUARA_SHOT_SCRIPT_ERROR").is_some();
        let tests = std::env::var_os("REQUARA_SHOT_TESTS").is_some();
        if (script_error || tests)
            && let Some(e) = self.editors.get_mut(self.active)
        {
            let mut r = Resp::from(LocalResponse {
                status: 200,
                status_text: "OK".into(),
                duration_ms: 42,
                size_bytes: 11,
                headers: vec![("content-type".into(), "application/json".into())],
                body: r#"{"ok":true}"#.into(),
            });
            r.script_error = script_error.then(|| "Pre-request: token is not defined".into());
            if tests
                && let Ok(t) = serde_json::from_value(
                    serde_json::json!([{"name": "Status is 200", "pass": true, "ms": 1.0}]),
                )
            {
                r.tests = t;
            }
            e.result = Load::Ready(r);
        }
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        if let (Some(server), Some(token)) = (var("REQUARA_SHOT_SERVER"), var("REQUARA_SHOT_TOKEN"))
            && let Ok(client) = Client::new(&server, Some(token))
        {
            self.client = Some(client);
            self.load_organization(cx);
        }
        let view = match var("REQUARA_SHOT_VIEW").as_deref() {
            Some("apis") => View::Apis,
            Some("design") => View::Design,
            Some("docs") => View::Docs,
            Some("history") => View::History,
            Some("mocks") => View::Mocks,
            Some("environments") => View::Environments,
            Some("monitors") => View::Monitors,
            _ => View::Requests,
        };
        self.open_view(view, cx);
        #[cfg(feature = "screenshot")]
        self.shot_history();
        // A team request by id, e.g. to show it sent.
        if let Some(id) = var("REQUARA_SHOT_OPEN") {
            self.open_team(
                id,
                var("REQUARA_SHOT_API").unwrap_or_default(),
                var("REQUARA_SHOT_FOLDER").unwrap_or_default(),
                cx,
            );
        }
        if let Some(t) = var("REQUARA_SHOT_THEME") {
            self.theme = ThemePref::parse(Some(&t));
            apply_theme(self.theme, None, cx);
        }
        // UI zoom for this run only (not saved).
        if let Some(z) = var("REQUARA_SHOT_ZOOM").and_then(|z| z.parse().ok()) {
            style::set_zoom_percent(z);
            style::apply_brand(cx);
        }
        if var("REQUARA_SHOT_REF").is_some() {
            self.shot_seed_reference(var("REQUARA_SHOT_THEME").as_deref() != Some("light"));
        }
        // A dialog or menu over the window.
        self.shot_dialog = var("REQUARA_SHOT_DIALOG");
        // The tab and auth type go on the request in front once the first
        // frame has opened it: with REQUARA_SHOT_REF the reference requests
        // only open then (`pending_open`), so setting them here would be lost.
        self.shot_editor = true;
        // An update state: available, package, downloading, installing, ready,
        // failed, checking, uptodate, checkfailed; "row-…" for the sidebar row alone.
        if let Some(state) = var("REQUARA_SHOT_UPDATE") {
            self.shot_update(&state);
        }
        if var("REQUARA_SHOT_PUBLISH").is_some() {
            self.design.shot_publish();
        }
        // The cancel states (#474): REQUARA_SHOT_SENDING shows the Send slot as Cancel
        // with a send in flight; REQUARA_SHOT_CANCELLED shows "Cancelled after 3.2 s.".
        if var("REQUARA_SHOT_SENDING").is_some()
            && let Some(e) = self.editors.get_mut(self.active)
        {
            e.result = Load::Loading;
            e.sent_at = Some(std::time::Instant::now());
        }
        if var("REQUARA_SHOT_CANCELLED").is_some()
            && let Some(e) = self.editors.get_mut(self.active)
        {
            e.cancelled_after = Some(std::time::Duration::from_millis(3249));
        }
        // The move-to-organization dialog on the first local collection (#541).
        // REQUARA_SHOT_MOVE=moving or failed shows that step; REQUARA_SHOT_ORG
        // names the organization; REQUARA_SHOT_SIGNED_IN signs the shot in (no
        // network); REQUARA_SHOT_MENU opens the collection's menu instead.
        if var("REQUARA_SHOT_SIGNED_IN").is_some() {
            self.client = Client::new("http://127.0.0.1:9", Some("shot".into())).ok();
        }
        if let Some(org) = var("REQUARA_SHOT_ORG") {
            self.org_name = Some(org);
        }
        if var("REQUARA_SHOT_MENU").is_some()
            && let Some(id) = self.ws.collections.first().map(|c| c.id.clone())
        {
            self.transfer.menu = Some(id);
        }
        if var("REQUARA_SHOT_MOVE").is_some()
            && let Some(id) = self.ws.collections.first().map(|c| c.id.clone())
        {
            self.open_move_org(&id, cx);
            match var("REQUARA_SHOT_MOVE").as_deref() {
                Some("moving") => {
                    if let Some(m) = self.move_org.as_mut() {
                        m.step = crate::app::move_org_ui::MoveStep::Moving;
                    }
                }
                Some("failed") => {
                    if let Some(m) = self.move_org.as_mut() {
                        m.step = move_org_ui::MoveStep::Failed(
                            "The move didn't finish: the server said no. This Mac is unchanged. If the organization already has a copy of this collection, check there before you try again, so it isn't made twice.".into(),
                        );
                    }
                }
                _ => {}
            }
        }
        if let Some(c) = var("REQUARA_SHOT_CONSOLE") {
            if c == "seed" {
                self.console.shot_seed();
            }
            self.console.toggle();
        }
        // The shot opens the panel, so its field is cleared and focused like a real opening.
        self.sign_in_focus_due = true;
        self.sign_in_clear_due = true;
        match var("REQUARA_SHOT_SIGNIN").as_deref() {
            // What a server with three sign-in options set up looks like.
            Some("choose") => {
                // The product is what the server sends for each button's mark.
                let provider = |id: &str, name: &str, product: &str, product_name: &str| Provider {
                    id: id.into(),
                    name: name.into(),
                    kind: "oidc".into(),
                    product: product.into(),
                    product_name: product_name.into(),
                };
                self.sign_in = SignIn::Choose {
                    server: "https://requara.fieldline.example".into(),
                    org: "Fieldline Logistics".into(),
                    providers: vec![
                        provider("keycloak", "Fieldline SSO", "keycloak", "Keycloak"),
                        provider("google", "Google", "google", "Google"),
                        provider("github", "GitHub", "github", "GitHub"),
                    ],
                };
            }
            // The whole sign-in, as typing the address and clicking the first
            // option would do it: "flow:localhost:8080".
            Some(s) if s.starts_with("flow:") => {
                self.check_server_at(s["flow:".len()..].to_string(), cx);
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(200))
                            .await;
                        let picked = this.update(cx, |this, cx| {
                            let SignIn::Choose {
                                server, providers, ..
                            } = &this.sign_in
                            else {
                                return false;
                            };
                            let (server, provider) = (server.clone(), providers[0].clone());
                            this.sign_in_with(server, provider, cx);
                            true
                        });
                        if !matches!(picked, Ok(false)) {
                            break;
                        }
                    }
                })
                .detach();
            }
            // The states of the sign-in panel for the visual check (#539), with
            // the Fieldline server remembered in memory only.
            Some("checking") => {
                self.sign_in = SignIn::Checking {
                    server: "https://requara.fieldline.example".into(),
                };
            }
            Some("unreachable") => {
                self.sign_in = SignIn::Unreachable {
                    server: "https://requara.fieldline.example".into(),
                };
            }
            Some("nooptions") => {
                self.sign_in = SignIn::NoOptions {
                    server: "https://requara.fieldline.example".into(),
                };
            }
            Some("remembered") => {
                self.settings.server_url = Some("https://requara.fieldline.example".into());
                self.sign_in = SignIn::Server {
                    back: Some("https://requara.fieldline.example".into()),
                };
            }
            Some("switch") => {
                self.settings.server_url = Some("https://requara.fieldline.example".into());
                self.sign_in = SignIn::Switch {
                    server: "https://requara.globex.example".into(),
                };
            }
            Some(_) => self.sign_in = SignIn::Server { back: None },
            None => {}
        }
        // Open an environment by name and, after REQUARA_SHOT_ENV_EDIT_AFTER
        // seconds, save a "key=value" edit to it.
        if let Some(name) = var("REQUARA_SHOT_ENV") {
            // Signed out, REQUARA_SHOT_ENV_SEED=1 makes the environment first,
            // with "host" (default) and "token" (secret).
            if self.client.is_none() && var("REQUARA_SHOT_ENV_SEED").is_some() {
                let _ = self.ws.change(|w| {
                    let e = w.create_environment(&name);
                    let mut p = crate::varpatch::VariablesPatch::default();
                    p.set.insert("host".into(), "a.example".into());
                    p.secrets.insert("token".into(), "abc".into());
                    p.order = vec!["host".into(), "token".into()];
                    w.patch_variables(&e, &p)
                });
                self.refresh_local();
            }
            let pair = |k: &str| {
                var(k).and_then(|e| {
                    e.split_once('=')
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                })
            };
            let edit = pair("REQUARA_SHOT_ENV_EDIT");
            // REQUARA_SHOT_ENV_KIND=host=secret changes a row's kind too.
            let kind = pair("REQUARA_SHOT_ENV_KIND");
            let after = var("REQUARA_SHOT_ENV_EDIT_AFTER")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            self.pages.shot_env = Some(pages::ShotEnv {
                name,
                edit,
                kind,
                go: false,
                waiting_logged: false,
            });
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(after))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(s) = &mut this.pages.shot_env {
                        s.go = true;
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        if shot_send_url().is_some() {
            match var("REQUARA_SHOT_OPEN") {
                // Send once the team request has loaded (see render).
                Some(id) => self.shot_send = Some(id),
                // Sent from render (with a window, for REQUARA_SHOT_URL).
                None => self.shot_send = self.editors.get(self.active).map(|e| e.id.clone()),
            }
        }
    }

    fn editor(&self) -> Option<&Editor> {
        self.editors.get(self.active)
    }

    /// Screenshot send of the active request. REQUARA_SHOT_SEND=<url> (or
    /// REQUARA_SHOT_URL=<url>) sends to that URL instead (e.g. a local server);
    /// REQUARA_SHOT_CANCEL_AFTER=<secs> cancels it after that long, through the
    /// same cancel the Send slot uses.
    #[cfg(feature = "screenshot")]
    fn shot_send_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(url) = shot_send_url().or_else(|| std::env::var("REQUARA_SHOT_URL").ok())
            && let Some(input) = self.editor().map(|e| e.url.clone())
        {
            input.update(cx, |s, cx| s.set_value(url, window, cx));
        }
        self.send_active(cx);
        if let Some(secs) = std::env::var("REQUARA_SHOT_CANCEL_AFTER")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
        {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(secs))
                    .await;
                let _ = this.update(cx, |this, cx| this.cancel_active(cx));
            })
            .detach();
        }
    }

    // ----- opening, saving, sending -----

    fn activate(&mut self, id: &str) -> bool {
        match self.editors.iter().position(|e| e.id == id) {
            Some(i) => {
                self.active = i;
                self.view = View::Requests;
                self.menu = None;
                true
            }
            None => false,
        }
    }

    fn open_local(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.activate(id)
            && let Some(doc) = self.ws.request(id).cloned()
        {
            let (api, folder) = self.local_path(id);
            self.editors
                .push(Editor::new(Origin::Local, doc, api, folder, window, cx));
            self.active = self.editors.len() - 1;
            self.view = View::Requests;
        }
        cx.notify();
    }

    /// Whether "New request" makes it in the organization's workspace, as on the web: signed
    /// in and allowed to change it. Otherwise it is made on this computer.
    fn makes_team_requests(&self) -> bool {
        self.client.is_some() && self.can_edit()
    }

    /// "New request" and "New WebSocket request" outside a collection's menu. `url` is what
    /// an organization's HTTP request starts with.
    fn new_request(
        &mut self,
        websocket: bool,
        url: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.view = View::Requests;
        if self.makes_team_requests() {
            self.new_team_request(None, websocket, url, cx);
        } else if websocket {
            self.add_local(RequestDoc::new_websocket(), None, window, cx);
        } else {
            self.new_local(window, cx);
        }
    }

    /// A new request in a collection or API of the organization (Scratch without one),
    /// shown in the sidebar and opened.
    fn new_team_request(
        &mut self,
        c: Option<Collection>,
        websocket: bool,
        url: &'static str,
        cx: &mut Context<Self>,
    ) {
        let (id, name) = c.as_ref().map_or_else(
            || ("scratch".to_string(), "Scratch".to_string()),
            |c| (c.id.clone(), c.name.clone()),
        );
        self.fetch_then(
            cx,
            move |client| client.create_request(c.as_ref(), websocket, url),
            move |this, r, cx| match r {
                Ok(doc) => {
                    this.view = View::Requests;
                    this.tree_open.insert(format!("c{id}"), true);
                    this.tree_open.insert(format!("c{id}/"), true);
                    this.focus_url = Some(doc.id.clone());
                    this.pending_open.push((doc, name, String::new()));
                    this.reload_collections(cx);
                }
                Err(e) => this.toast_error(format!("Couldn't add the request: {e}"), cx),
            },
        );
    }

    fn new_local(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_local_in(None, window, cx);
    }

    /// A new request in `place` (the first collection when `None`), opened.
    fn new_local_in(
        &mut self,
        place: Option<workspace::Place>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_local(RequestDoc::new_local("Untitled request"), place, window, cx);
    }

    /// Saves the new request `doc` in `place` (the first collection when `None`) and opens it.
    fn add_local(
        &mut self,
        doc: RequestDoc,
        place: Option<workspace::Place>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = doc.id.clone();
        let place = place.unwrap_or_else(|| self.ws.default_place());
        self.ws_edit(cx, move |w| w.add_request(&place, doc));
        self.open_local(&id, window, cx);
        if let Some(e) = self.editor() {
            let url = e.url.clone();
            url.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    fn open_team(&mut self, id: String, api: String, folder: String, cx: &mut Context<Self>) {
        if self.activate(&id) {
            cx.notify();
            return;
        }
        self.view = View::Requests;
        self.opening = Some(id.clone());
        self.banner = None;
        self.fetch(
            cx,
            move |c| c.request(&id),
            move |this, r| {
                this.opening = None;
                match r {
                    Ok(doc) => this.pending_open.push((doc, api, folder)),
                    Err(e) => this.banner = Some(e),
                }
            },
        );
        cx.notify();
    }

    fn save_active(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editors.get_mut(self.active) else {
            return;
        };
        let doc = e.to_doc(cx);
        match e.origin {
            Origin::Local => {
                e.saved(doc.clone());
                self.ws_edit(cx, |w| {
                    w.put_request(doc);
                    Ok(())
                });
            }
            Origin::Team => {
                e.saving = true;
                let id = e.id.clone();
                self.fetch(
                    cx,
                    move |c| c.save_request(&doc),
                    move |this, r| {
                        // The name or method may have changed in the tree. The list is loaded
                        // after the save, or it can still have the old one (#1069).
                        this.transfer.reload |= r.is_ok();
                        let Some(e) = this.editors.iter_mut().find(|e| e.id == id) else {
                            return;
                        };
                        e.saving = false;
                        match r {
                            Ok(saved) => e.saved(saved),
                            Err(err) => e.notice = Some(format!("Couldn't save: {err}")),
                        }
                    },
                );
            }
        }
        cx.notify();
    }

    /// Redraws while the answer to send `seq` of the request `id` is awaited: the progress
    /// shows from 150 ms and the elapsed time moves every 100 ms.
    fn redraw_while_sending(id: String, seq: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut wait = PROGRESS_DELAY;
            loop {
                cx.background_executor().timer(wait).await;
                wait = std::time::Duration::from_millis(100);
                let waiting = this.update(cx, |this, cx| {
                    let waiting = this.send_awaited(&id, seq);
                    if waiting {
                        cx.notify();
                    }
                    waiting
                });
                if !matches!(waiting, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn send_active(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editors.get_mut(self.active) else {
            return;
        };
        if e.ws.is_some() {
            return self.ws_send(cx);
        }
        if e.result.is_loading() {
            return;
        }
        let doc = e.to_doc(cx);
        let sent = doc.clone();
        let id = e.id.clone();
        e.previous = std::mem::replace(&mut e.result, Load::Loading);
        e.send_seq += 1;
        let seq = e.send_seq;
        e.sent_at = Some(std::time::Instant::now());
        e.cancelled_after = None;
        let abort = local::Abort::default();
        e.abort = Some(abort.clone());
        self.menu = None;
        Self::redraw_while_sending(id.clone(), seq, cx);
        match e.origin {
            Origin::Local => {
                // Signed out, `{{variables}}` come from the local environment.
                let signed_out = self.client.is_none();
                let vars = if signed_out {
                    self.ws.active_values()
                } else {
                    Default::default()
                };
                let env_name = if signed_out {
                    self.ws.active_name().unwrap_or_default()
                } else {
                    String::new()
                };
                // What History must not store: the secret variables' values
                // and the filled-in auth's credentials.
                let filled = workspace::fill_request(&doc, &vars);
                let mut secrets = crate::history::secrets_of(
                    if signed_out {
                        self.ws.active_secrets()
                    } else {
                        vec![]
                    },
                    &filled.auth,
                );
                // The client certificate's key and the proxy's password.
                secrets.auth.extend(crate::transport::secrets(&filled));
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { local::send_cancellable(&filled, &abort) })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        // Cancelled (or superseded) sends write nothing: no history, no console.
                        if !this.send_awaited(&id, seq) {
                            return;
                        }
                        let result = result.map_err(|err| format!("{err:#}"));
                        if signed_out {
                            this.remember_send(&sent, &env_name, &result, &secrets);
                            if let Some(entry) = this.sent.entries.first() {
                                this.ask.last_response.insert(id.clone(), entry.id.clone());
                            }
                        }
                        if let Some(e) = this.editors.iter_mut().find(|e| e.id == id) {
                            e.sent_at = None;
                            e.result = match result {
                                Ok(r) => Load::Ready(r.into()),
                                Err(err) => Load::Failed(err),
                            };
                            this.console.log(&sent, String::new(), &e.result);
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Origin::Team => {
                let env = self.active_env.clone();
                let env_name = self
                    .envs
                    .ready()
                    .and_then(|e| e.items.iter().find(|e| Some(&e.id) == env.as_ref()))
                    .map(|e| e.name.clone())
                    .unwrap_or_default();
                self.fetch(
                    cx,
                    move |c| c.send_cancellable(&doc, env.as_deref(), &abort),
                    move |this, r| {
                        if !this.send_awaited(&id, seq) {
                            return;
                        }
                        if let Some(e) = this.editors.iter_mut().find(|e| e.id == id) {
                            e.sent_at = None;
                            e.result = match r {
                                Ok(s) => {
                                    this.ask.last_response.insert(e.id.clone(), s.history_id);
                                    Load::Ready(s.result.into())
                                }
                                Err(err) => Load::Failed(err),
                            };
                            this.console.log(&sent, env_name, &e.result);
                        }
                    },
                );
            }
        }
        cx.notify();
    }

    /// Cancel (the Send slot, Esc on it, ⌘. or Ctrl+.): the answer is dropped and
    /// the request's earlier answer, if any, comes back. The abort closes the
    /// HTTP connection at once (local and server sends).
    fn cancel_active(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editors.get_mut(self.active) else {
            return;
        };
        if !e.result.is_loading() {
            return;
        }
        if let Some(abort) = e.abort.take() {
            abort.cancel();
        }
        e.cancelled_after = Some(e.sent_at.map(|t| t.elapsed()).unwrap_or_default());
        e.sent_at = None;
        e.send_seq += 1;
        e.result = std::mem::replace(&mut e.previous, Load::Idle);
        cx.notify();
    }

    /// Whether the send `seq` of the request `id` is still waiting for its answer.
    fn send_awaited(&self, id: &str, seq: u64) -> bool {
        self.editors
            .iter()
            .any(|e| e.id == id && is_current_send(e.send_seq, seq, e.result.is_loading()))
    }

    /// ⌘Q: local edits are saved (as closing their tab does); each team tab
    /// with edits asks first, with the same strip as closing it. Quits once
    /// nothing is left to decide.
    fn quit(&mut self, cx: &mut Context<Self>) {
        let local: Vec<RequestDoc> = self
            .editors
            .iter()
            .filter(|e| e.origin == Origin::Local && e.is_dirty(cx))
            .map(|e| e.to_doc(cx))
            .collect();
        if !local.is_empty() {
            let saved = self.ws_edit(cx, |w| {
                for doc in local {
                    w.put_request(doc);
                }
                Ok(())
            });
            if saved.is_none() {
                // Not saved: stay open so nothing is lost.
                self.quitting = false;
                return;
            }
        }
        if let Some(i) = self
            .editors
            .iter()
            .position(|e| e.origin == Origin::Team && e.is_dirty(cx))
        {
            self.quitting = true;
            self.view = View::Requests;
            self.active = i;
            self.confirm_close = Some(self.editors[i].id.clone());
            cx.notify();
            return;
        }
        self.quit_requested = true;
        // Tests check `quit_requested`; quitting would end the test app.
        #[cfg(not(test))]
        cx.quit();
    }

    /// "Keep editing" on the unsaved-changes strip: the tab stays, and a ⌘Q
    /// waiting on it is called off.
    fn keep_editing(&mut self, cx: &mut Context<Self>) {
        self.confirm_close = None;
        self.quitting = false;
        cx.notify();
    }

    fn close_tab(&mut self, id: &str, force: bool, cx: &mut Context<Self>) {
        let Some(i) = self.editors.iter().position(|e| e.id == id) else {
            return;
        };
        if !force && self.editors[i].is_dirty(cx) {
            match self.editors[i].origin {
                // Local requests are saved rather than lost.
                Origin::Local => {
                    let doc = self.editors[i].to_doc(cx);
                    self.ws_edit(cx, |w| {
                        w.put_request(doc);
                        Ok(())
                    });
                }
                Origin::Team => {
                    self.confirm_close = Some(id.to_string());
                    cx.notify();
                    return;
                }
            }
        }
        self.confirm_close = None;
        self.editors.remove(i);
        if self.active >= i && self.active > 0 {
            self.active -= 1;
        }
        cx.notify();
        if self.quitting {
            self.quit(cx);
        }
    }

    // ----- organization server work, off the UI thread -----

    /// Runs `work` with the signed-in client on a background thread, then
    /// hands the result to `done` on the UI thread. An expired session signs
    /// the person out (their own requests stay).
    fn fetch<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Client) -> anyhow::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, String>) + 'static,
    ) {
        let Some(client) = self.client.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { work(&client) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Err(e) if api::is_unauthorized(&e) => this.signed_out(Some(format!("{e}")), cx),
                    Err(e) => done(this, Err(format!("{e:#}"))),
                    Ok(v) => done(this, Ok(v)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reload_collections(&mut self, cx: &mut Context<Self>) {
        if self.client.is_none() {
            self.refresh_local();
            return;
        }
        self.collections_seq += 1;
        let seq = self.collections_seq;
        self.fetch(
            cx,
            |c| c.collections(),
            move |this, r| {
                if this.collections_seq != seq {
                    return; // a later load has the newer list
                }
                match r {
                    Ok(cols) => this.collections = Load::Ready(cols),
                    // A list that is shown stays when it can't be loaded again.
                    Err(_) if this.collections.ready().is_some() => {}
                    Err(e) => this.collections = Load::Failed(e),
                }
            },
        );
    }

    /// The organization's environments again, keeping the one in use.
    pub(super) fn reload_environment_list(&mut self, cx: &mut Context<Self>) {
        self.fetch(
            cx,
            |c| c.environments(),
            |this, r| {
                if let Ok(e) = r {
                    this.envs = Load::Ready(e);
                }
            },
        );
    }

    /// Everything the shell shows once signed in.
    fn load_organization(&mut self, cx: &mut Context<Self>) {
        self.me = Load::Loading;
        self.fetch(
            cx,
            |c| Ok((c.me()?, c.workspaces()?)),
            |this, r| this.me = r.map_or_else(Load::Failed, Load::Ready),
        );
        self.collections = Load::Loading;
        self.reload_collections(cx);
        self.fetch(
            cx,
            |c| c.environments(),
            |this, r| {
                if let Ok(e) = &r {
                    this.active_env = (!e.active_id.is_empty()).then(|| e.active_id.clone());
                }
                this.envs = r.map_or_else(Load::Failed, Load::Ready);
            },
        );
        self.fetch(
            cx,
            |c| c.mocks(),
            |this, r| this.pages.mocks = r.map_or_else(Load::Failed, Load::Ready),
        );
        self.load_ask(cx);
    }

    fn open_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        self.menu = None;
        self.load_page(view, cx);
        cx.notify();
    }

    // ----- optional sign-in -----

    /// "Sign in to organization": always the empty address field. A
    /// remembered server is not shown here (#765); nobody sees a server they
    /// didn't type or pick.
    fn open_sign_in(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        self.sign_in_error = None;
        // A check still running for an earlier opening must not write into this one.
        self.sign_in_attempt += 1;
        self.sign_in_focus_due = true;
        self.sign_in_clear_due = true;
        self.sign_in = SignIn::Server { back: None };
        cx.notify();
    }

    fn close_sign_in(&mut self, cx: &mut Context<Self>) {
        self.sign_in_attempt += 1; // forget a sign-in still waiting in the browser
        self.sign_in = SignIn::Closed;
        self.sign_in_error = None;
        cx.notify();
    }

    /// A `requara://signin?server=…` link: the options of that server. A
    /// different remembered server is confirmed first (`SignIn::Switch`).
    pub(super) fn open_server_link(&mut self, server: String, cx: &mut Context<Self>) {
        self.menu = None;
        self.sign_in_error = None;
        // Already signed in to this server: nothing to sign in to.
        if self.client.is_some()
            && !signin::needs_switch(self.settings.server_url.as_deref(), &server)
        {
            return;
        }
        self.sign_in_focus_due = true;
        if signin::needs_switch(self.settings.server_url.as_deref(), &server) {
            self.sign_in = SignIn::Switch { server };
            cx.notify();
            return;
        }
        self.remember_server(&server);
        self.check_server_at(server, cx);
    }

    /// Links the system handed the app (`requara://…`), from `main`. A link
    /// that doesn't name a server is ignored; its text is not logged.
    pub(super) fn open_links(&mut self, links: Vec<String>, cx: &mut Context<Self>) {
        for link in links {
            match signin::server_from_link(&link) {
                Some(server) => self.open_server_link(server, cx),
                None => eprintln!("requara: ignored a link it doesn't open"),
            }
        }
    }

    /// The person confirmed the switch: the session for the old server ends,
    /// and the new server's options open.
    fn switch_server(&mut self, server: String, cx: &mut Context<Self>) {
        self.sign_in_attempt += 1;
        self.sign_in_focus_due = true;
        if self.client.is_some() {
            self.sign_out(cx);
        }
        self.org_name = None;
        self.remember_server(&server);
        self.check_server_at(server, cx);
    }

    /// Remembers the server for the next "Sign in to organization". Not in a
    /// screenshot run, which leaves the saved settings as they were.
    fn remember_server(&mut self, server: &str) {
        self.settings.server_url = Some(server.to_string());
        if !auth::session_only() {
            let server = server.to_string();
            Settings::update_or_log(|s| s.server_url = Some(server));
        }
    }

    /// The address field's "Continue": check the typed address.
    fn check_server(&mut self, cx: &mut Context<Self>) {
        let typed = self.server_input.read(cx).value().to_string();
        if !signin::scheme_allowed(&typed) {
            self.sign_in_error = Some("Enter an http:// or https:// address.".into());
            cx.notify();
            return;
        }
        self.check_server_at(typed, cx);
    }

    /// Asks the server for its sign-in options and shows them, or why not.
    fn check_server_at(&mut self, typed: String, cx: &mut Context<Self>) {
        let Some(server) = normalize_server_url(&typed) else {
            self.sign_in = SignIn::Server { back: None };
            self.sign_in_error = Some("Enter an http:// or https:// address.".into());
            cx.notify();
            return;
        };
        self.sign_in = SignIn::Checking {
            server: server.clone(),
        };
        self.sign_in_error = None;
        cx.notify();
        let attempt = self.sign_in_attempt;
        cx.spawn(async move |this, cx| {
            let url = server.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let c = Client::new(&url, None)?;
                    // Only talk to servers whose API this build understands.
                    api::check_supported(&c.version()?)?;
                    c.providers()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Closed, or opened again since: the result is for a panel that is gone.
                if this.sign_in_attempt != attempt {
                    return;
                }
                match result {
                    Ok(p) if p.providers.is_empty() => {
                        this.org_name = Some(p.org);
                        this.sign_in = SignIn::NoOptions { server };
                    }
                    Ok(p) => {
                        this.org_name = Some(p.org.clone());
                        this.sign_in = SignIn::Choose {
                            server,
                            org: p.org,
                            providers: p.providers,
                        }
                    }
                    Err(e) => {
                        // The box says what to do; the reason goes to the log.
                        eprintln!("requara: couldn't reach {server}: {e:#}");
                        this.sign_in = SignIn::Unreachable { server };
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Step 2: sign in with the chosen provider in the browser.
    fn sign_in_with(&mut self, server: String, provider: Provider, cx: &mut Context<Self>) {
        self.sign_in_attempt += 1;
        let attempt = self.sign_in_attempt;
        self.sign_in = SignIn::Waiting {
            server: server.clone(),
            provider: provider.name.clone(),
        };
        self.sign_in_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let url = server.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let token = auth::sign_in(&url, &provider.id)?;
                    if !auth::session_only() {
                        auth::save_token(&url, &token)?;
                    }
                    Ok::<_, anyhow::Error>(token)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.sign_in_attempt != attempt {
                    return; // closed or cancelled
                }
                match result.and_then(|token| Client::new(&server, Some(token))) {
                    Ok(client) => {
                        this.settings.server_url = Some(server.clone());
                        // A screenshot run leaves the saved settings as they were.
                        if !auth::session_only() {
                            Settings::update_or_log(|s| s.server_url = Some(server));
                        }
                        this.client = Some(client);
                        this.sign_in = SignIn::Closed;
                        this.load_organization(cx);
                        // The page open at sign-in (Mock servers, for one) loads its own data (#922).
                        this.load_page(this.view, cx);
                    }
                    Err(e) => {
                        this.sign_in = SignIn::Server { back: None };
                        this.sign_in_error = Some(format!("{e:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        if let Some(client) = self.client.clone() {
            cx.background_executor()
                .spawn(async move {
                    let _ = client.logout();
                })
                .detach();
        }
        self.signed_out(None, cx);
    }

    fn signed_out(&mut self, reason: Option<String>, cx: &mut Context<Self>) {
        if let Some(c) = self.client.take() {
            auth::delete_token(c.base());
        }
        self.menu = None;
        self.me = Load::Idle;
        self.envs = Load::Idle;
        self.active_env = None;
        self.collections = Load::Idle;
        self.refresh_local();
        self.pages.reset();
        self.design.reset();
        self.extras.reset();
        self.ask.forget_organization();
        self.dialog = None;
        self.opening = None;
        self.confirm_close = None;
        // A ⌘Q that waited on a team tab is called off with it.
        self.quitting = false;
        // Team tabs can't be saved or sent any more; local ones stay.
        let active_id = self.editor().map(|e| e.id.clone());
        self.editors.retain(|e| e.origin == Origin::Local);
        self.active = active_id
            .and_then(|id| self.editors.iter().position(|e| e.id == id))
            .unwrap_or(0);
        if reason.is_some() {
            // The session ended on its own: say so where they'd sign in again.
            self.sign_in = SignIn::Server { back: None };
            self.sign_in_error = reason;
        }
        cx.notify();
    }

    /// Closes the workspace menu and gives focus back to its button.
    fn close_ws_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        window.focus(&self.ws_focus.clone(), cx);
        cx.notify();
    }

    /// Runs a switcher row the way a click on it does. Rows that leave the menu
    /// hand the focus back to the switcher button, so none is left on a row that
    /// is no longer drawn.
    fn run_ws_row(&mut self, row: WsRow, window: &mut Window, cx: &mut Context<Self>) {
        match row {
            // Signed in, "This computer" does nothing; signed out it is the current choice.
            WsRow::Local if self.client.is_none() => self.close_ws_menu(window, cx),
            WsRow::Local => {}
            WsRow::Team(id) => {
                self.switch_workspace(id, cx);
                self.focus_ws_button_if_closed(window, cx);
            }
            WsRow::SignIn => self.open_sign_in(cx),
            WsRow::New => {
                self.menu = None;
                self.ask_workspace_name(window, cx);
            }
        }
    }

    fn focus_ws_button_if_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu != Some(Menu::Workspace) {
            window.focus(&self.ws_focus.clone(), cx);
        }
    }

    fn toggle_menu(&mut self, m: Menu, cx: &mut Context<Self>) {
        self.transfer.menu = None;
        // The press of this click has closed the menu already when it was open.
        let was_open = self.menu == Some(m) || self.menu_left.take() == Some(m);
        self.menu = (!was_open).then_some(m);
        cx.notify();
    }

    /// Closes the open menu when a mouse press lands outside it. A press on the menu's own
    /// button is one too: `toggle_menu` then leaves it closed.
    fn menu_out(cx: &Context<Self>) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
        cx.listener(|this, _: &MouseDownEvent, _, cx| {
            this.menu_left = this.menu.take();
            cx.notify();
        })
    }

    /// Escape closes the open menu, or else Design's open panel, wherever the focus is. The workspace switcher and the
    /// request's "…" menu hear it themselves: they also give the focus back to their button.
    fn close_menus_on_escape(cx: &mut Context<Self>) -> Subscription {
        let app = cx.weak_entity();
        cx.intercept_keystrokes(move |e, _, cx| {
            if e.keystroke.key != "escape" || e.keystroke.modifiers.modified() {
                return;
            }
            let closed = app.update(cx, |this, cx| {
                let own = matches!(this.menu, Some(Menu::Workspace | Menu::Request));
                let row = this.local.menu.is_some() || this.transfer.menu.is_some();
                let open = (this.menu.is_some() && !own) || row || this.design.menu_open();
                if open {
                    this.menu = None;
                    this.local.menu = None;
                    this.transfer.menu = None;
                    this.design.close_menu();
                    cx.notify();
                    return true;
                }
                if this.ask.close_pick() {
                    this.ask.focus_due = true;
                    cx.notify();
                    return true;
                }
                let panel = !own && this.dialog.is_none() && this.design_panel_open();
                if panel {
                    this.design.close_panels();
                    cx.notify();
                }
                panel
            });
            if closed.unwrap_or(false) {
                cx.stop_propagation();
            }
        })
    }

    /// A dialog, or a panel of Design under it, takes the focus when it opens, unless it gave
    /// it to a field of its own, and gives it back when it closes.
    fn sync_dialog_focus(
        &mut self,
        panel: bool,
        dialog: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let seen = self.focus_seen.take();
        // What closed last was on top: the dialog gives the focus back before the panel does.
        for (hold, open) in [
            (&mut self.dialog_hold, dialog),
            (&mut self.panel_hold, panel),
        ] {
            if !open
                && let Some(before) = hold.from.take()
                && hold.focus.contains_focused(window, cx)
            {
                match before {
                    Some(h) => window.focus(&h, cx),
                    None => window.blur(cx),
                }
            }
        }
        for (hold, open) in [
            (&mut self.panel_hold, panel),
            (&mut self.dialog_hold, dialog),
        ] {
            if open && hold.from.is_none() {
                if window.focused(cx) == seen {
                    window.focus(&hold.focus, cx);
                }
                hold.from = Some(seen.clone());
            }
        }
        self.focus_seen = window.focused(cx);
    }

    /// Whether the focus is on something under the open dialog or panel.
    #[cfg(test)]
    fn focus_is_behind(&self, window: &Window, cx: &App) -> bool {
        let top = if self.dialog.is_some() {
            &self.dialog_hold.focus
        } else {
            &self.panel_hold.focus
        };
        !top.contains_focused(window, cx)
    }

    // ----- header -----

    /// The instance admin's banner, above the header.
    fn render_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Load::Ready((me, _)) = &self.me else {
            return None;
        };
        let b = me.banner.as_ref()?;
        let t = cx.theme();
        let color = match b.level.as_str() {
            "danger" => t.danger,
            "warning" => t.warning,
            _ => t.info,
        };
        Some(
            div()
                .flex_none()
                .px_5()
                .py_2()
                .text_sm()
                .bg(color.opacity(0.12))
                .border_b_1()
                .border_color(color.opacity(0.4))
                .child(b.message.clone())
                .into_any_element(),
        )
    }

    /// The workspace calls go to, when signed in.
    fn current_workspace(&self) -> Option<&Workspace> {
        let (me, ws) = self.me.ready()?;
        ws.iter()
            .find(|w| w.id == me.workspace_id)
            .or_else(|| ws.first())
    }

    fn switch_workspace(&mut self, id: String, cx: &mut Context<Self>) {
        self.menu = None;
        if self.current_workspace().is_some_and(|w| w.id == id) {
            return;
        }
        // Team tabs belong to the old workspace; local ones stay.
        self.editors.retain(|e| e.origin == Origin::Local);
        self.active = 0;
        self.pages.reset();
        self.design.reset();
        self.extras.reset();
        self.fetch(
            cx,
            move |c| c.set_workspace(&id),
            |this, r| match r {
                Ok(()) => this.reload_org = true,
                Err(e) => this.banner = Some(e),
            },
        );
        cx.notify();
    }

    fn set_theme(&mut self, pref: ThemePref, window: &mut Window, cx: &mut Context<Self>) {
        if crate::writes::closed() {
            return;
        }
        self.theme = pref;
        self.menu = None;
        let theme = Some(pref.key().to_string());
        self.settings.theme = theme.clone();
        Settings::update_or_log(|s| s.theme = theme);
        apply_theme(pref, Some(window), cx);
        cx.notify();
    }

    fn render_header(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, AnyElement, AnyElement) {
        let p = pal(cx);
        let window_h = window.viewport_size().height;
        let signed_in = self.client.is_some();

        // ----- brand and workspace, as wide as the sidebar -----
        let ws_name = match self.current_workspace() {
            Some(w) => w.name.clone(),
            None if signed_in => "Workspace".into(),
            None => "This computer".into(),
        };
        let workspaces: Vec<Workspace> = self
            .me
            .ready()
            .map(|(_, ws)| ws.clone())
            .unwrap_or_default();
        let can_create = signed_in
            && self
                .me
                .ready()
                .is_some_and(|(me, _)| me.allow_workspace_creation);
        let current_id = self.current_workspace().map(|w| w.id.clone());
        // Every row of the switcher menu, in order, with its focus handle.
        let mut kinds = vec![WsRow::Local];
        if signed_in {
            kinds.extend(workspaces.iter().map(|w| WsRow::Team(w.id.clone())));
        } else {
            kinds.push(WsRow::SignIn);
        }
        if can_create {
            kinds.push(WsRow::New);
        }
        while self.ws_row_focus.len() + 1 < kinds.len() {
            let h = cx.focus_handle();
            self.ws_row_focus.push(h);
        }
        let handles = std::iter::once(self.ws_local_focus.clone())
            .chain(self.ws_row_focus.iter().cloned())
            .take(kinds.len());
        let rows: Vec<(FocusHandle, WsRow)> = handles.zip(kinds).collect();
        let ws_menu = div()
            .relative()
            .min_w_0()
            .h(px(28.))
            .child(mark_spot(&self.ws_spot))
            .child(
                focus_ring(
                    btn("workspace", Btn::Ghost, false, &p)
                        .max_w(px(220.))
                        .pl(px(3.))
                        .pr(px(4.))
                        // Tighter than other buttons so "This computer" fits the 232px sidebar.
                        .when(!signed_in, |b| b.pr(px(2.)).gap(px(4.)))
                        .text_size(px(14.))
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .text_color(p.text)
                        .role(Role::Button)
                        .when(!signed_in, |b| b.child(laptop_icon(&p)))
                        .child(
                            div()
                                .debug_selector({
                                    let n = ws_name.clone();
                                    move || format!("ws-button:{n}")
                                })
                                .truncate()
                                .child(ws_name),
                        )
                        .child(icon(IconName::ChevronDown, 12., p.mute)),
                    &self.ws_focus,
                    p.frame,
                )
                // GPUI turns Enter/Space on the focused button into a click on key-up,
                // so the keyboard goes through here too and closes the menu as it opens it.
                // Escape on the button closes an open menu, as it does from a row.
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" && this.menu == Some(Menu::Workspace) {
                        cx.stop_propagation();
                        this.close_ws_menu(window, cx);
                    }
                }))
                .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                    this.toggle_menu(Menu::Workspace, cx);
                    // From the keyboard, focus moves into the menu, onto "This computer".
                    if matches!(e, ClickEvent::Keyboard(_)) && this.menu == Some(Menu::Workspace) {
                        window.focus(&this.ws_local_focus.clone(), cx);
                    }
                })),
            )
            .when(self.menu == Some(Menu::Workspace), |d| {
                let check = |on: bool| {
                    div()
                        .w(px(14.))
                        .when(on, |d| d.child(icon(IconName::Check, 14., p.mute)))
                };
                // Below the button, as on the web; a long list scrolls inside the window.
                let top = px(28. + MENU_GAP);
                let room = menu_room(&self.ws_spot, top, window_h);
                let mut m = menu_scroll("ws-menu", room, &p)
                    .track_scroll(&self.ws_scroll)
                    .top(top)
                    .left_0()
                    .w(px(250.));
                m = m
                    .child(
                        menu_focus(
                            menu_item("ws-local", &p)
                                .role(Role::MenuItem)
                                .child(check(!signed_in))
                                .child(laptop_icon(&p))
                                .child(
                                    div()
                                        .debug_selector(|| "ws-row:This computer".to_string())
                                        .flex_1()
                                        .child("This computer"),
                                )
                                .child(
                                    div()
                                        .text_size(fs_sm())
                                        .text_color(p.mute)
                                        .child("only you"),
                                ),
                            &rows[0].0.clone().tab_stop(true),
                        )
                        // Signed out it is the current choice: choosing it closes the menu.
                        .when(!signed_in, |row| {
                            row.on_click(
                                cx.listener(|this, _, window, cx| this.close_ws_menu(window, cx)),
                            )
                        }),
                    )
                    .child(menu_label("Team workspaces", &p));
                if signed_in {
                    m = m.children(workspaces.into_iter().enumerate().map(|(i, w)| {
                        let id = w.id.clone();
                        menu_focus(
                            menu_item(SharedString::from(format!("ws-{}", w.id)), &p)
                                .role(Role::MenuItem)
                                .child(check(current_id.as_deref() == Some(w.id.as_str())))
                                .child(div().flex_1().truncate().child(w.name.clone()))
                                .child(
                                    div()
                                        .text_size(fs_sm())
                                        .text_color(p.mute)
                                        .child(w.role.clone()),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.switch_workspace(id.clone(), cx);
                                    this.focus_ws_button_if_closed(window, cx);
                                })),
                            &rows[i + 1].0.clone().tab_stop(true),
                        )
                    }));
                } else {
                    m = m.child(menu_focus(
                        menu_item("ws-sign-in", &p)
                            .role(Role::MenuItem)
                            .child(check(false))
                            .child("Sign in to your organization…")
                            .on_click(cx.listener(|this, _, _, cx| this.open_sign_in(cx))),
                        &rows[1].0.clone().tab_stop(true),
                    ));
                }
                // As on the web: only for people the instance lets make workspaces.
                if can_create {
                    let ix = rows.len() - 1;
                    m = m.child(menu_sep(&p)).child(menu_focus(
                        menu_item("ws-new", &p)
                            .role(Role::MenuItem)
                            .child(icon(IconName::Plus, 14., p.mute))
                            .child("New team workspace…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.ask_workspace_name(window, cx)
                            })),
                        &rows[ix].0.clone().tab_stop(true),
                    ));
                }
                // Keys on any row: Enter and Space activate the focused row, Escape
                // closes the menu. Tab is bound to the menu's key context (below).
                let key_rows = rows.clone();
                let next_rows = rows.clone();
                let prev_rows = rows.clone();
                m = m
                    .key_context("WsMenu")
                    .on_action(move |_: &WsMenuNext, window, cx| {
                        cycle_ws_focus(&next_rows, 1, window, cx)
                    })
                    .on_action(move |_: &WsMenuPrev, window, cx| {
                        cycle_ws_focus(&prev_rows, -1, window, cx)
                    })
                    // Captured, so Escape and Enter reach here before the focused row.
                    .capture_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                        let key = e.keystroke.key.as_str();
                        if key == "escape" {
                            cx.stop_propagation();
                            this.close_ws_menu(window, cx);
                        } else if switch_key(key) {
                            let Some((_, row)) =
                                key_rows.iter().find(|(h, _)| h.is_focused(window))
                            else {
                                return;
                            };
                            cx.stop_propagation();
                            this.run_ws_row(row.clone(), window, cx);
                        }
                    }))
                    // A click outside the menu closes it; a click on the switcher button
                    // is left to the button, which opens or closes the menu itself.
                    .on_mouse_down_out(cx.listener(|this, e: &MouseDownEvent, window, cx| {
                        if !this.ws_spot.get().contains(&e.position) {
                            this.close_ws_menu(window, cx);
                        }
                    }));
                d.child(deferred(m))
            });
        let brand = h_flex()
            .flex_1()
            .gap(px(6.))
            .min_w_0()
            .child(
                h_flex()
                    .id("brand")
                    .gap(px(9.))
                    .flex_none()
                    .text_size(px(14.))
                    .font_weight(FontWeight::EXTRA_BOLD)
                    // The Requara icon as the web's header shows it (favicon.svg, 22px).
                    .child(gpui::img("icons/requara.svg").size(px(22.)).flex_none())
                    .on_click(cx.listener(|this, _, _, cx| this.open_view(View::Requests, cx))),
            )
            .child(ws_menu);

        // ----- environment -----
        let envs: Vec<_> = self
            .envs
            .ready()
            .map(|e| e.items.iter().filter(|e| !e.is_global).cloned().collect())
            .unwrap_or_default();
        // Always shown, with or without environments, as signed in.
        let env_picker = {
            let current = envs
                .iter()
                .find(|e| Some(&e.id) == self.active_env.as_ref());
            let label = current
                .map(|e| e.name.clone())
                .unwrap_or_else(|| "No environment".into());
            let color = current.and_then(|e| parse_hex(&e.color)).unwrap_or(p.mute);
            let active = self.active_env.clone();
            div()
                .relative()
                .flex_none()
                .h(px(30.))
                .child(mark_spot(&self.env_spot))
                .child(
                    // Design: padding 6px 10px, radius 8, the selected fill with
                    // a hairline ring, 12.5px bold.
                    h_flex()
                        .id("env")
                        .h(px(30.))
                        .px(px(10.))
                        .gap(px(7.))
                        .rounded(px(8.))
                        .bg(p.sel_chrome)
                        .border_1()
                        .border_color(p.sel_ring)
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.text)
                        .child(dot(color, 7.))
                        .child(label)
                        .child(icon(IconName::ChevronDown, 12., p.mute))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::Env, cx))),
                )
                .when(self.menu == Some(Menu::Env), |d| {
                    let top = px(30. + MENU_GAP);
                    let room = menu_room(&self.env_spot, top, window_h);
                    d.child(deferred(
                        menu_scroll("env-menu", room, &p)
                            .on_mouse_down_out(Self::menu_out(cx))
                            .top(top)
                            .right_0()
                            .w(px(220.))
                            .child(menu_label("Environment", &p))
                            .children(envs.iter().map(|e| {
                                let id = e.id.clone();
                                let on = active.as_deref() == Some(e.id.as_str());
                                menu_item(SharedString::from(format!("env-{}", e.id)), &p)
                                    .child(
                                        div()
                                            .mx(px(3.))
                                            .child(dot(parse_hex(&e.color).unwrap_or(p.mute), 7.)),
                                    )
                                    .child(div().flex_1().child(e.name.clone()))
                                    .when(on, |d| d.child(icon(IconName::Check, 13., p.mute)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.choose_env(Some(id.clone()), cx)
                                    }))
                            }))
                            // On this computer, sending with no environment is a choice too.
                            .when(!signed_in, |m| {
                                m.child(
                                    menu_item("env-none", &p)
                                        .child(div().mx(px(3.)).child(dot(p.mute, 7.)))
                                        .child(div().flex_1().child("No environment"))
                                        .when(active.is_none(), |d| {
                                            d.child(icon(IconName::Check, 13., p.mute))
                                        })
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.choose_env(None, cx)),
                                        ),
                                )
                            })
                            .child(menu_sep(&p))
                            .child(
                                menu_item("env-manage", &p)
                                    .child("Manage environments")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_view(View::Environments, cx)
                                    })),
                            ),
                    ))
                })
        };

        // ----- theme -----
        let theme_icon = match self.theme {
            ThemePref::System => IconName::Monitor,
            _ if cx.theme().is_dark() => IconName::Moon,
            _ => IconName::Sun,
        };
        let current_theme = self.theme;
        let theme_menu = div()
            .relative()
            .flex_none()
            .h(px(28.))
            .child(
                icon_btn("theme", theme_icon, 28., &p)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::Theme, cx))),
            )
            .when(self.menu == Some(Menu::Theme), |d| {
                d.child(deferred(
                    menu(&p)
                        .on_mouse_down_out(Self::menu_out(cx))
                        .top(px(28. + MENU_GAP))
                        .right_0()
                        .w(px(190.))
                        .children(
                            [
                                (ThemePref::Dark, "Dark", IconName::Moon),
                                (ThemePref::Light, "Light", IconName::Sun),
                                (ThemePref::System, "Match system", IconName::Monitor),
                            ]
                            .map(|(pref, label, i)| {
                                menu_item(SharedString::from(format!("theme-{}", pref.key())), &p)
                                    .child(icon(i, 14., p.mute))
                                    .child(div().flex_1().child(label))
                                    .when(pref == current_theme, |d| {
                                        d.child(icon(IconName::Check, 13., p.mute))
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.set_theme(pref, window, cx)
                                    }))
                            }),
                        ),
                ))
            });

        // ----- Share or Sign in -----
        let in_workspace = self.current_workspace().is_some();
        let share = (signed_in && in_workspace).then(|| {
            btn("share", Btn::Ghost, false, &p).child("Share").on_click(
                cx.listener(|this, _, window, cx| this.open_dialog(Dialog::Share, window, cx)),
            )
        });

        // ----- more: the other pages, Cookies and the Console -----
        let more = div()
            .relative()
            .flex_none()
            .h(px(28.))
            .child(
                icon_btn("more", IconName::Ellipsis, 28., &p)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::More, cx))),
            )
            .when(self.menu == Some(Menu::More), |d| {
                d.child(deferred(
                    menu(&p)
                        .on_mouse_down_out(Self::menu_out(cx))
                        .top(px(28. + MENU_GAP))
                        .right_0()
                        .w(px(190.))
                        .children(
                            [
                                (View::Apis, "APIs"),
                                (View::Monitors, "Monitors"),
                                (View::Design, "Design"),
                                (View::Docs, "Docs"),
                            ]
                            .map(|(v, label)| {
                                menu_item(SharedString::from(format!("more-{label}")), &p)
                                    .child(label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_view(v, cx);
                                    }))
                            }),
                        )
                        .child(menu_item("more-cookies", &p).child("Cookies").on_click(
                            cx.listener(|this, _, window, cx| {
                                this.menu = None;
                                this.open_dialog(Dialog::Cookies, window, cx);
                            }),
                        ))
                        .child(menu_item("more-console", &p).child("Console").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.menu = None;
                                this.console.toggle();
                                cx.notify();
                            }),
                        )),
                ))
            });

        // ----- account -----
        let (name, email, role) = match &self.me {
            Load::Ready((me, _)) => (me.name.clone(), me.email.clone(), me.member_role.clone()),
            Load::Failed(e) => ("Signed in".into(), e.clone(), String::new()),
            _ if signed_in => ("…".into(), String::new(), String::new()),
            _ => ("You".into(), String::new(), String::new()),
        };
        let is_admin = matches!(&self.me, Load::Ready((me, _)) if me.is_admin);
        let server = self.client.as_ref().map(|c| c.base().to_string());
        let account = div()
            .relative()
            .flex_none()
            .h(px(26.))
            .child(
                // The web's .rq-avatar: 26 px, 11 px initials.
                h_flex()
                    .id("avatar")
                    .size(px(26.))
                    .justify_center()
                    .rounded_full()
                    .bg(p.select)
                    .text_color(p.accent_text)
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if signed_in {
                        initials(&name)
                    } else {
                        "?".into()
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::Account, cx))),
            )
            .when(self.menu == Some(Menu::Account), |d| {
                let who = v_flex()
                    .px(px(8.))
                    .pt(px(6.))
                    .pb(px(4.))
                    .child(div().font_weight(FontWeight::MEDIUM).child(name.clone()))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(p.mute)
                            .child(if signed_in {
                                format!("{email} · {role}")
                            } else {
                                "Not signed in · kept on this computer".into()
                            }),
                    )
                    .children(
                        server
                            .clone()
                            .map(|s| div().text_size(px(11.5)).text_color(p.mute).child(s)),
                    );
                // The account row sits at the bottom of the sidebar: open upwards.
                let mut m = menu(&p)
                    .on_mouse_down_out(Self::menu_out(cx))
                    .bottom(px(26. + MENU_GAP))
                    .left_0()
                    .w(px(260.))
                    .child(who)
                    .child(menu_sep(&p))
                    .child(
                        h_flex()
                            .px(px(8.))
                            .py(px(4.))
                            .gap(px(4.))
                            .items_center()
                            .child(div().flex_1().child("Zoom"))
                            .child(
                                icon_btn("zoom-out", IconName::Minus, 24., &p)
                                    .on_click(|_, w, cx| w.dispatch_action(Box::new(ZoomOut), cx)),
                            )
                            .child(
                                div()
                                    .id("zoom-reset")
                                    .w(px(44.))
                                    .text_center()
                                    .cursor_pointer()
                                    .child(format!("{}%", style::zoom_percent()))
                                    .on_click(|_, w, cx| {
                                        w.dispatch_action(Box::new(ZoomReset), cx)
                                    }),
                            )
                            .child(
                                icon_btn("zoom-in", IconName::Plus, 24., &p)
                                    .on_click(|_, w, cx| w.dispatch_action(Box::new(ZoomIn), cx)),
                            ),
                    )
                    .child(menu_sep(&p))
                    .child(self.render_settings_menu_item(&p, cx))
                    .child(self.render_update_menu_item(&p, cx))
                    .child(menu_sep(&p));
                if signed_in {
                    let base = server.clone().unwrap_or_default();
                    let (profile, keys) = (
                        format!("{base}/settings/profile"),
                        format!("{base}/settings/keys"),
                    );
                    m = m
                        .child(menu_item("acct-profile", &p).child("Profile ↗").on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.menu = None;
                                let _ = open::that_detached(&profile);
                                cx.notify();
                            }),
                        ))
                        .child(menu_item("acct-keys", &p).child("API keys ↗").on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.menu = None;
                                let _ = open::that_detached(&keys);
                                cx.notify();
                            }),
                        ));
                    if is_admin {
                        let admin = format!("{base}/admin/overview");
                        m = m.child(menu_sep(&p)).child(
                            menu_item("admin-console", &p)
                                .child("Admin console ↗")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.menu = None;
                                    let _ = open::that_detached(&admin);
                                    cx.notify();
                                })),
                        );
                    }
                    m = m.child(menu_sep(&p)).child(
                        menu_item("sign-out", &p)
                            .text_color(p.err)
                            .child("Sign out")
                            .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx))),
                    );
                } else {
                    m = m.child(
                        menu_item("acct-sign-in", &p)
                            .child("Sign in to your organization")
                            .on_click(cx.listener(|this, _, _, cx| this.open_sign_in(cx))),
                    );
                }
                d.child(deferred(m))
            });

        let ask = self.render_ask_button(&p, cx);
        // The top bar's right cluster now sits on the chrome row; the brand goes in the sidebar.
        let right = h_flex()
            .flex_none()
            .gap(px(6.))
            .items_center()
            .child(env_picker)
            .child(theme_menu)
            .children(ask)
            .children(share)
            .child(more);
        (
            brand.into_any_element(),
            right.into_any_element(),
            account.into_any_element(),
        )
    }

    // ----- Collections sidebar -----

    fn is_open(&self, key: &str, default: bool, filtering: bool) -> bool {
        filtering || self.tree_open.get(key).copied().unwrap_or(default)
    }

    /// Opens or closes a node of the Collections tree.
    fn toggle(
        key: String,
        now: bool,
        cx: &Context<Self>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _, _, cx| {
            this.tree_open.insert(key.clone(), !now);
            cx.notify();
        })
    }

    fn render_sidebar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = pal(cx);
        let filter = self.filter.read(cx).value().to_lowercase();
        let filtering = !filter.is_empty();
        let matches = |name: &str, method: &str| {
            !filtering || format!("{name} {method}").to_lowercase().contains(&filter)
        };
        let in_design = matches!(self.view, View::Design | View::Docs);
        let selected = (self.view == View::Requests)
            .then(|| self.editor().map(|e| e.id.clone()))
            .flatten();

        // ----- sections -----
        let nav: Vec<AnyElement> = View::NAV
            .iter()
            .map(|&v| {
                let on = self.view == v;
                // A 32px box, as the web's .rq-row. The selected ring is a 1px box
                // shadow outside it (ui.css), so it takes no space and the hover fill stays 32px.
                row(v.label(), on, &p)
                    .h(px(32.))
                    .px(px(10.))
                    .border_0()
                    .when(on, |d| {
                        d.bg(p.frame.blend(p.sel_chrome))
                            .shadow(style::sel_shadows(&p, cx.theme().is_dark()))
                    })
                    .text_size(px(13.5))
                    .when(!on, |d| d.text_color(p.nav))
                    .child({
                        let c = if on { p.accent } else { p.mute };
                        // The design's History icon is Lucide "history", bundled by the app.
                        if v == View::History {
                            gpui_kit::component::Icon::default()
                                .path("icons/history.svg")
                                .size(px(15.))
                                .text_color(c)
                        } else {
                            icon(v.icon(), 15., c)
                        }
                    })
                    .child(v.label())
                    .on_click(cx.listener(move |this, _, _, cx| this.open_view(v, cx)))
                    .into_any_element()
            })
            .collect();

        // ----- collections -----
        // Design: requests pad 6px 8px 6px 10px with a 40px method column;
        // collections and folders pad 8px, chevron then a folder icon.
        // The selected ring is a 1px box shadow outside the 30px box, as the web's
        // .rq-row--tree (ui.css), so the box stays 30px and the ring takes no space.
        let dark = cx.theme().is_dark();
        let tree_row = |id: SharedString, depth: f32, active: bool| {
            // 1px top padding moves the centred text 0.5px down to the web's baseline.
            row(id, active, &p)
                .pt(px(1.))
                .gap(px(8.))
                .text_size(px(13.5))
                .pl(px(10. + depth * 16.))
                .pr(px(8.))
                .border_0()
                .when(!active, |d| d.text_color(p.nav))
                .when(active, |d| {
                    d.bg(p.frame.blend(p.sel_chrome))
                        .shadow(style::sel_shadows(&p, dark))
                })
        };
        let folder_row = |id: SharedString, depth: f32| {
            row(id, false, &p)
                .border_0()
                .gap(px(7.))
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text)
                .pl(px(8. + depth * 16.))
                .pr(px(8.))
        };
        let chevron = |open: bool| {
            icon(
                if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                },
                12.,
                p.mute,
            )
        };
        let mut tree: Vec<AnyElement> = vec![];

        // Signed in, the collections on this computer come first, each with its own menu (#1069).
        // Signed out, they are the list below.
        let signed_in = self.client.is_some();
        let on_this_computer = if signed_in && !self.shot_ref {
            self.ws.api_collections()
        } else {
            vec![]
        };
        let listed = self.collections.ready().map_or(&[][..], Vec::as_slice);
        for (ci, c) in on_this_computer
            .iter()
            .enumerate()
            .chain(listed.iter().enumerate())
        {
            let folders: Vec<_> = c
                .folders
                .iter()
                .map(|f| {
                    (
                        f,
                        f.requests
                            .iter()
                            .filter(|r| matches(&r.name, &r.method))
                            .collect::<Vec<_>>(),
                    )
                })
                .filter(|(_, rs)| !filtering || !rs.is_empty())
                .collect();
            if filtering && folders.is_empty() && !c.name.to_lowercase().contains(&filter) {
                continue;
            }
            let local = c.kind == workspace::LOCAL_KIND;
            let origin = if local { Origin::Local } else { Origin::Team };
            let ck = format!("c{}", c.id);
            let c_open = self.is_open(&ck, ci == 0 || self.shot_ref, filtering);
            tree.push(
                folder_row(SharedString::from(ck.clone()), 0.)
                    .group(SharedString::from(format!("cg-{}", c.id)))
                    .child(chevron(c_open))
                    .child(icon(IconName::Folder, 15., p.accent))
                    .child(div().flex_1().truncate().child(c.name.clone()))
                    .child(
                        div()
                            .text_size(fs_xs())
                            .text_color(p.mute)
                            .font_family(MONO)
                            .child(if local && signed_in {
                                "local".to_string()
                            } else {
                                c.version.clone()
                            }),
                    )
                    .child(self.collection_menu(c, &p, cx))
                    .on_click(Self::toggle(ck.clone(), c_open, cx))
                    .into_any_element(),
            );
            if !c_open {
                continue;
            }
            // A collection's only, unnamed folder adds nothing: its requests sit under the collection.
            let flat = folders.len() == 1 && folders[0].0.name.is_empty();
            for (fi, (f, requests)) in folders.iter().enumerate() {
                let fk = format!("{ck}/{}", f.name);
                let f_open = flat || self.is_open(&fk, ci == 0 && fi == 0, filtering);
                let folder_name = if f.name.is_empty() {
                    "Requests".to_string()
                } else {
                    f.name.clone()
                };
                if !flat {
                    tree.push(
                        folder_row(SharedString::from(fk.clone()), 1.)
                            .group(SharedString::from(format!("fg-{}", f.id)))
                            .child(chevron(f_open))
                            .child(icon(IconName::Folder, 15., p.accent))
                            .child(div().flex_1().truncate().child(folder_name.clone()))
                            .when(!f_open && !local, |d| {
                                d.child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(p.mute)
                                        .child(f.requests.len().to_string()),
                                )
                            })
                            .when(local && !f.id.is_empty(), |d| {
                                d.child(self.local_folder_menu(&c.id, &f.id, &p, cx))
                            })
                            .on_click(Self::toggle(fk, f_open, cx))
                            .into_any_element(),
                    );
                }
                if !f_open {
                    continue;
                }
                for r in requests {
                    // The tree's "Requests" level is not a folder, so the tab names none.
                    let (id, api, folder) = (r.id.clone(), c.name.clone(), f.name.clone());
                    let (api_id, op_key) = (c.id.clone(), r.operation_key.clone());
                    // In Design and Docs the tree picks an endpoint; elsewhere a request.
                    let active = if in_design {
                        !r.operation_key.is_empty()
                            && self.design.api_id.as_deref() == Some(c.id.as_str())
                            && self.design.op_key.as_deref() == Some(r.operation_key.as_str())
                    } else {
                        selected.as_deref() == Some(r.id.as_str())
                    };
                    tree.push(
                        tree_row(
                            SharedString::from(format!("r-{}", r.id)),
                            if flat { 0. } else { 1. },
                            active,
                        )
                        .group(SharedString::from(format!("rg-{}", r.id)))
                        .relative()
                        .child(method_badge(
                            self.tree_method(origin, &r.id, &r.method),
                            40.,
                        ))
                        .child(div().flex_1().truncate().child(r.name.clone()))
                        .when(local, |d| d.child(self.local_request_menu(&r.id, &p, cx)))
                        .when(!local && self.can_edit(), |d| {
                            d.child(self.team_request_menu(&r.id, &r.name, &p, cx))
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if local {
                                this.open_local(&id, window, cx)
                            } else if matches!(this.view, View::Design | View::Docs)
                                && !op_key.is_empty()
                            {
                                this.open_design(api_id.clone(), Some(op_key.clone()), cx)
                            } else {
                                this.view = View::Requests;
                                this.open_team(id.clone(), api.clone(), folder.clone(), cx)
                            }
                        }))
                        .into_any_element(),
                    );
                }
            }
        }
        match &self.collections {
            Load::Ready(_) | Load::Idle => {}
            Load::Loading => tree.push(note("Loading…", p.mute).into_any_element()),
            // As the web sidebar (Layouts.tsx, #976): too narrow for the kit alert, so the title
            // in the error colour, the server's reason in dim under it, and a small ghost Try
            // again; 10 px padding, 12.5 px text (#1051).
            Load::Failed(reason) => tree.push(
                v_flex()
                    .id("tree-load-error")
                    .debug_selector(|| "tree-load-error".to_string())
                    .role(Role::Alert)
                    .p(px(10.))
                    .text_size(px(12.5))
                    .child(
                        div()
                            .text_color(p.err)
                            .child("Couldn't load your collections"),
                    )
                    .child(div().mt(px(2.)).text_color(p.dim).child(reason.clone()))
                    .child(
                        h_flex().mt(px(6.)).ml(px(-8.)).child(
                            btn("tree-retry", Btn::Ghost, false, &p)
                                .h(px(24.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .text_size(px(12.))
                                .child("Try again")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.collections = Load::Loading;
                                    this.reload_collections(cx);
                                    cx.notify();
                                })),
                        ),
                    )
                    .into_any_element(),
            ),
        }
        let new_open = self.menu == Some(Menu::NewItem) && self.dialog.is_none();
        // Measured against the reference: label ink at y 208, first tree row at 238.
        let collections_head = h_flex()
            // The web's .rq-section: 28 high, padding 0 4px 0 10px, with 28x24 buttons.
            .h(px(28.))
            .mt(px(15.))
            .pl(px(10.))
            .pr(px(4.))
            .justify_between()
            .text_size(fs_sm())
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.nav)
            .child("Collections")
            .child(
                h_flex()
                    .gap(px(2.))
                    .when(self.client.is_some(), |d| {
                        d.child(
                            style::section_btn("recently-deleted", IconName::Trash, &p)
                                .debug_selector(|| "recently-deleted".to_string())
                                .role(Role::Button)
                                .aria_label("Recently deleted")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_dialog(Dialog::Deleted, window, cx)
                                })),
                        )
                    })
                    .child(
                        style::section_btn("filter-toggle", IconName::Funnel, &p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.filter_open = !this.filter_open;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        div()
                            .relative()
                            .child(style::section_btn("new", IconName::Plus, &p).on_click(
                                cx.listener(|this, _, _, cx| this.toggle_menu(Menu::NewItem, cx)),
                            ))
                            .when(new_open, |d| {
                                d.child(deferred(
                                    side_menu(24., &p)
                                        .on_mouse_down_out(Self::menu_out(cx))
                                        .child(
                                            menu_item("new-local", &p)
                                                .child("New request")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.menu = None;
                                                    this.new_request(false, "", window, cx)
                                                })),
                                        )
                                        .child(
                                            menu_item("new-websocket", &p)
                                                .child("New WebSocket request")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.menu = None;
                                                    this.new_request(true, "", window, cx)
                                                })),
                                        )
                                        // The two above are the organization's then (#1069
                                        // keeps this computer's collections beside them).
                                        .when(self.makes_team_requests(), |m| {
                                            m.child(
                                                menu_item("new-on-computer", &p)
                                                    .debug_selector(|| {
                                                        "new-on-computer".to_string()
                                                    })
                                                    .child("New request on this computer")
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.menu = None;
                                                            this.view = View::Requests;
                                                            this.new_local(window, cx)
                                                        },
                                                    )),
                                            )
                                        })
                                        .when(self.client.is_none(), |m| {
                                            m.child(
                                                menu_item("new-collection", &p)
                                                    .child("New collection")
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.ask_local_name(
                                                                local_ws::NameTarget::NewCollection,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    )),
                                            )
                                        })
                                        // Signed out, imports go to this computer; signed in,
                                        // to the organization, for people who can change it.
                                        .when(self.client.is_none() || self.can_edit(), |m| {
                                            m.child(menu_sep(&p)).child(
                                                menu_item("new-import", &p)
                                                    .debug_selector(|| "new-import".to_string())
                                                    .child("Import collection or cURL…")
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.menu = None;
                                                            this.open_import(None, window, cx)
                                                        },
                                                    )),
                                            )
                                        }),
                                ))
                            }),
                    ),
            );

        let mut filter_input = Input::new(&self.filter).small().appearance(false);
        filter_input = filter_input.prefix(icon(IconName::Funnel, 13., p.mute));
        v_flex()
            .w(px(tokens::size::SIDEBAR))
            .flex_1()
            .min_h_0()
            // Design: the sidebar pads 10px; nav rows sit 33px apart (32px rows, 1px gaps).
            .px(px(10.))
            .pb(px(8.))
            .bg(p.frame)
            .child(v_flex().gap(px(1.)).mt(px(-1.)).children(nav))
            .child(collections_head)
            .children((self.filter_open || filtering).then(|| {
                div()
                    .my(px(2.))
                    .mb(px(4.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .px(px(10.))
                    .rounded(px(7.))
                    .bg(p.raise)
                    .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        if ev.keystroke.key == "escape" {
                            this.filter_open = false;
                            this.filter.update(cx, |s, cx| s.set_value("", window, cx));
                            window.blur(cx);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .child(filter_input)
            }))
            .child(
                v_flex()
                    .id("tree")
                    .flex_1()
                    .min_h_0()
                    .mt(px(-1.))
                    .gap(px(1.))
                    .overflow_y_scrollbar()
                    .children(tree),
            )
            .into_any_element()
    }

    // ----- Requests: tabs, editor, response -----

    /// The open-request tabs, on the chrome row beside the right cluster.
    fn render_open_tabs(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = pal(cx);
        let active_id = self.editor().map(|e| e.id.clone());
        // Open requests: soft pills on the canvas, like the web app.
        let tabs = h_flex()
            .id("open-tabs")
            .h(px(44.))
            .flex_none()
            .gap(px(4.))
            .px(px(0.))
            .overflow_x_scroll()
            .children(self.editors.iter().map(|e| {
                let active = Some(&e.id) == active_id.as_ref();
                let (id, close_id) = (e.id.clone(), e.id.clone());
                // Design: 12.5px, padding 7px 12px, gap 7; the close button
                // shows on hover (and on the active tab) only.
                let group = SharedString::from(format!("tabg-{}", e.id));
                row(SharedString::from(format!("tab-{}", e.id)), active, &p)
                    .group(group.clone())
                    .h(px(31.))
                    .rounded(px(8.))
                    .when(active, |d| d.border_color(p.control_line))
                    .px(px(12.))
                    .gap(px(7.))
                    .text_size(px(12.5))
                    .max_w(px(240.))
                    .child(method_badge(&e.method, 0.))
                    .child(div().truncate().child(e.name.read(cx).value().to_string()))
                    .when(e.is_dirty(cx), |d| {
                        d.child(dot(p.mute, 8.).flex_none().ml(px(7.)))
                    })
                    .relative()
                    .child(
                        // Over the tab's right end, on the tab's own (solid) fill.
                        h_flex()
                            .id(SharedString::from(format!("close-{}", e.id)))
                            .absolute()
                            .right(px(4.))
                            .top_0()
                            .bottom_0()
                            .px(px(5.))
                            .rounded(px(6.))
                            .bg(if active {
                                p.frame.blend(p.sel_chrome)
                            } else {
                                p.hover
                            })
                            .invisible()
                            .group_hover(group, |d| d.visible())
                            .text_color(p.mute)
                            .hover(|d| d.text_color(p.text))
                            .child(icon(IconName::X, 12., p.mute))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_tab(&close_id, false, cx)
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.activate(&id);
                        cx.notify();
                    }))
            }))
            .child(
                icon_btn("tab-new", IconName::Plus, 28., &p).on_click(cx.listener(
                    |this, _, window, cx| {
                        // The web's "+" beside the tabs starts with the base URL.
                        this.new_request(false, "{{base_url}}/", window, cx)
                    },
                )),
            );
        tabs.into_any_element()
    }

    fn render_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = pal(cx);

        let confirm = self.confirm_close.clone().and_then(|id| {
            let name = self
                .editors
                .iter()
                .find(|e| e.id == id)?
                .name
                .read(cx)
                .value()
                .to_string();
            let (yes, _) = (id.clone(), id);
            Some(
                h_flex()
                    .px(px(24.))
                    .py(px(8.))
                    .gap(px(12.))
                    .bg(p.warn.opacity(0.12))
                    .text_size(fs())
                    .child(
                        div()
                            .flex_1()
                            .child(format!("“{name}” has changes you haven't saved.")),
                    )
                    .child(
                        Button::new("discard")
                            .small()
                            .danger()
                            .label("Discard")
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.close_tab(&yes, true, cx)),
                            ),
                    )
                    .child(
                        Button::new("keep")
                            .small()
                            .ghost()
                            .label("Keep editing")
                            .on_click(cx.listener(|this, _, _, cx| this.keep_editing(cx))),
                    ),
            )
        });

        let body: AnyElement = if self.opening.is_some() {
            note("Opening request…", p.mute)
                .p(px(24.))
                .into_any_element()
        } else if self.editor().is_some() {
            self.render_editor(window, cx)
        } else {
            v_flex()
                .mt(px(80.))
                .gap(px(10.))
                .items_center()
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("No request open"),
                )
                .child(
                    div()
                        .text_color(p.dim)
                        .child("Pick one from Collections, or start a new one."),
                )
                .child(
                    btn("empty-new", Btn::Primary, false, &p)
                        .child("New request")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.new_request(false, "", window, cx)
                        })),
                )
                .into_any_element()
        };

        v_flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .children(confirm)
            .children(self.banner.clone().map(|b| {
                div()
                    .px(px(24.))
                    .py(px(8.))
                    .text_size(fs())
                    .text_color(p.err)
                    .child(b)
            }))
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    /// A pill tab that changes something on the window. `count` comes with whether it
    /// belongs to the answer before the send in flight.
    fn page_tab(
        id: &'static str,
        label: String,
        count: Option<(String, bool)>,
        active: bool,
        p: &Pal,
        cx: &Context<Self>,
        on: impl Fn(&mut Self) + 'static,
    ) -> Stateful<Div> {
        let old_count = count.as_ref().is_some_and(|(_, old)| *old);
        sub_tab(id, label, count.map(|(n, _)| n), old_count, active, p).on_click(cx.listener(
            move |this, _, _, cx| {
                on(this);
                cx.notify();
            },
        ))
    }

    /// A pill tab that changes something on the active editor.
    fn tab(
        id: &'static str,
        label: String,
        count: Option<String>,
        active: bool,
        p: &Pal,
        cx: &Context<Self>,
        on: impl Fn(&mut Editor) + 'static,
    ) -> Stateful<Div> {
        sub_tab(id, label, count, false, active, p).on_click(cx.listener(move |this, _, _, cx| {
            if let Some(e) = this.editors.get_mut(this.active) {
                on(e);
            }
            cx.notify();
        }))
    }

    /// A segmented-control choice that changes something on the active editor.
    /// A labelled input, as the Auth tab lays them out (the web's AuthEditor
    /// fields are monospaced).
    /// A label with the web's 6px under it; the control is added after.
    fn auth_label(label: &'static str) -> Div {
        v_flex()
            .gap(px(6.))
            .child(div().text_size(fs()).child(label))
    }

    /// A labelled monospaced input.
    fn auth_field(label: &'static str, input: &Entity<InputState>) -> Div {
        Self::auth_label(label).child(
            div()
                .font_family(MONO)
                .child(field(Input::new(input)).h(px(AUTH_CONTROL_H))),
        )
    }

    /// A labelled secret (masked) input with the web's show/hide eye.
    fn auth_secret_field(label: &'static str, input: &Entity<InputState>) -> Div {
        Self::auth_label(label).child(
            div()
                .font_family(MONO)
                .child(field(Input::new(input)).mask_toggle().h(px(AUTH_CONTROL_H))),
        )
    }

    /// A labelled input in the UI font (names, not secrets or code).
    fn auth_text_field(label: &'static str, input: &Entity<InputState>) -> Div {
        Self::auth_label(label).child(field(Input::new(input)).h(px(AUTH_CONTROL_H)))
    }

    /// The web kit's Segmented control: a filled track, the chosen option filled.
    fn seg_track(items: Vec<Stateful<Div>>, cx: &Context<Self>) -> Div {
        let p = pal(cx);
        // The web kit's .rq-segmented: 2px padding, tabs 4px apart; it is as
        // wide as its options and wraps to a second row rather than clip.
        h_flex()
            .flex_none()
            .flex_wrap()
            .max_w_full()
            .p(px(2.))
            .gap(px(4.))
            .rounded(px(8.))
            .bg(p.field)
            .border_1()
            .border_color(p.line)
            .children(items)
    }

    fn track_segment(
        id: SharedString,
        label: &str,
        active: bool,
        cx: &Context<Self>,
        on: impl Fn(&mut Editor) + 'static,
    ) -> Stateful<Div> {
        let p = pal(cx);
        let hover = p.state_hover;
        let selector = id.to_string();
        h_flex()
            .id(id)
            .debug_selector(move || selector.clone())
            .flex_none()
            .h(px(28.))
            .px(px(10.))
            .justify_center()
            .whitespace_nowrap()
            .rounded(px(6.))
            .text_size(fs())
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if active { p.text } else { p.dim })
            .when(active, |d| d.bg(p.sel))
            .when(!active, |d| d.hover(move |d| d.bg(hover)))
            .child(label.to_string())
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(e) = this.editors.get_mut(this.active) {
                    on(e);
                }
                cx.notify();
            }))
    }

    /// The width the four grant types need side by side: each label in the
    /// segment's semibold body text with 10px padding a side, the track's 4px
    /// gaps, 2px padding and 1px border.
    fn grant_row_width(window: &Window) -> Pixels {
        let mut style = window.text_style();
        style.font_weight = FontWeight::SEMIBOLD;
        let labels: f32 = local::GRANT_TYPES
            .iter()
            .map(|(_, label)| {
                let run = style.to_run(label.len());
                let w = window
                    .text_system()
                    .shape_line((*label).into(), fs(), &[run], None)
                    .width;
                f32::from(w) + f32::from(px(20.))
            })
            .sum();
        gpui_kit::px(labels) + px(3. * 4. + 2. * 2. + 2.)
    }

    /// An invisible child that records whether the grant row fits its parent.
    /// Records in `cut` whether a scroll strip hides tabs past its right edge,
    /// as of this frame, and asks for another frame when that changes.
    fn measure_cut(
        scroll: &ScrollHandle,
        cut: &std::rc::Rc<std::cell::Cell<bool>>,
        view: EntityId,
    ) -> impl IntoElement + use<> {
        let (scroll, cut) = (scroll.clone(), cut.clone());
        canvas(
            move |_, window, app| {
                let now = scroll.max_offset().x + scroll.offset().x > px(0.5);
                if cut.replace(now) != now {
                    // The fade is drawn by render, so the view must render again
                    // (a frame alone does not re-run it): #911.
                    window.request_animation_frame();
                    app.notify(view);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// Records in `narrow` whether the response head is too narrow for its tabs and its
    /// status, time and size on one line.
    fn measure_resp_head(
        narrow: &std::rc::Rc<std::cell::Cell<bool>>,
        view: EntityId,
    ) -> impl IntoElement + use<> {
        let narrow = narrow.clone();
        canvas(
            move |bounds, window, app| {
                let now = bounds.size.width < px(RESP_HEAD_ONE_LINE);
                if narrow.replace(now) != now {
                    // As in `measure_cut`: render must run again.
                    window.request_animation_frame();
                    app.notify(view);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// Records in `narrow` whether the request pane is under 480 px wide (#546).
    fn measure_pane(narrow: &std::rc::Rc<std::cell::Cell<bool>>) -> impl IntoElement + use<> {
        let narrow = narrow.clone();
        canvas(
            move |bounds, window, _| {
                let now = bounds.size.width < px(480.);
                if narrow.replace(now) != now {
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    fn measure_grants(fit: &std::rc::Rc<std::cell::Cell<bool>>) -> impl IntoElement + use<> {
        let fit = fit.clone();
        canvas(
            move |bounds, window, _| {
                let now = Self::grant_row_width(window) <= bounds.size.width;
                if fit.replace(now) != now {
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// The grant types as a select, like the Type picker above it.
    fn grant_select(&self, e: &Editor, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let current = local::GRANT_TYPES
            .iter()
            .find(|(g, _)| *g == e.auth_grant)
            .map_or("Paste a token", |(_, l)| *l);
        div()
            .relative()
            .h(px(AUTH_CONTROL_H))
            .child(
                h_flex()
                    .id("grant-select")
                    .debug_selector(|| "grant-select".to_string())
                    .h(px(AUTH_CONTROL_H))
                    .px_3()
                    .justify_between()
                    .rounded_md()
                    .border_1()
                    // The web's select edge (--rq-control-line), as the text fields'.
                    .border_color(pal(cx).control_line)
                    .text_sm()
                    .bg(pal(cx).field)
                    .child(current.to_string())
                    .child(icon(IconName::ChevronDown, 14., muted))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::GrantType, cx))),
            )
            .when(self.menu == Some(Menu::GrantType), |d| {
                d.child(deferred(
                    menu(&pal(cx))
                        .on_mouse_down_out(Self::menu_out(cx))
                        .top(px(AUTH_CONTROL_H + MENU_GAP))
                        .left_0()
                        .w_full()
                        .children(local::GRANT_TYPES.map(|(grant, label)| {
                            menu_item(SharedString::from(format!("grant-{grant}")), &pal(cx))
                                .child(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(e) = this.editors.get_mut(this.active) {
                                        e.auth_grant = grant.to_string();
                                    }
                                    this.menu = None;
                                    cx.notify();
                                }))
                        })),
                ))
            })
            .into_any_element()
    }

    /// The OAuth 2.0 fields for the grant chosen, as the web's AuthEditor.
    fn render_oauth2(&self, e: &Editor, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let field = Self::auth_field;
        let segmented = Self::seg_track(
            local::GRANT_TYPES
                .map(|(grant, label)| {
                    Self::track_segment(
                        SharedString::from(format!("grant-{grant}")),
                        label,
                        e.auth_grant == grant,
                        cx,
                        move |e| e.auth_grant = grant.to_string(),
                    )
                })
                .into(),
            cx,
        );
        // One row when the pane has room for it (the web's look); a select
        // otherwise, rather than a segmented control wrapped to two rows.
        let fits = self.grants_fit.get();
        let grants = div()
            .relative()
            .w_full()
            .child(if fits {
                div().flex().child(segmented).into_any_element()
            } else {
                self.grant_select(e, cx)
            })
            .child(Self::measure_grants(&self.grants_fit));
        let client_auth = Self::seg_track(
            vec![
                Self::track_segment(
                    "client-header".into(),
                    "Client credentials in Basic header",
                    e.auth_client_auth != "body",
                    cx,
                    |e| e.auth_client_auth = "header".into(),
                ),
                Self::track_segment(
                    "client-body".into(),
                    "In the request body",
                    e.auth_client_auth == "body",
                    cx,
                    |e| e.auth_client_auth = "body".into(),
                ),
            ],
            cx,
        );
        let body = v_flex().gap(px(AUTH_GAP));
        let body = match e.auth_grant.as_str() {
            "client_credentials" | "password" => body
                .child(field("Access token URL", &e.auth_token_url))
                .child(field("Client ID", &e.auth_client_id))
                .child(Self::auth_secret_field(
                    "Client secret",
                    &e.auth_client_secret,
                ))
                .when(e.auth_grant == "password", |d| {
                    d.child(Self::auth_text_field("Username", &e.auth_user))
                        .child(Self::auth_secret_field("Password", &e.auth_pass))
                })
                .child(field("Scope", &e.auth_scope))
                .child(div().flex().child(client_auth))
                .child(div().text_size(fs_sm()).text_color(muted).child(
                    "Requara fetches the token before sending and reuses it until it expires.",
                )),
            "authorization_code" => {
                let has_secret = !e.auth_client_secret.read(cx).value().is_empty();
                let pkce = Self::seg_track(
                    [("S256", "SHA-256"), ("plain", "Plain"), ("off", "Off")]
                        .map(|(v, label)| {
                            Self::track_segment(
                                SharedString::from(format!("pkce-{v}")),
                                label,
                                e.auth_pkce == v,
                                cx,
                                move |e| e.auth_pkce = v.to_string(),
                            )
                        })
                        .into(),
                    cx,
                );
                body.child(field("Authorization URL", &e.auth_url))
                    .child(field("Access token URL", &e.auth_token_url))
                    .child(field("Client ID", &e.auth_client_id))
                    .child(Self::auth_secret_field(
                        "Client secret (leave empty for public clients)",
                        &e.auth_client_secret,
                    ))
                    .child(field("Scope", &e.auth_scope_code))
                    .child(field("Audience (optional)", &e.auth_audience))
                    .child(Self::auth_label("PKCE").child(div().flex().child(pkce)))
                    .when(has_secret, |d| d.child(div().flex().child(client_auth)))
                    .child(self.render_redirect_uri(e, cx))
                    .child(self.render_oauth_sign_in(e, cx))
            }
            _ => body.child(Self::auth_secret_field("Access token", &e.auth_access)),
        };
        v_flex()
            .gap(px(AUTH_GAP))
            .child(Self::auth_label("Grant type").child(grants))
            .child(body)
            .into_any_element()
    }

    /// The redirect URI to register with the identity provider, with a copy button.
    fn render_redirect_uri(&self, e: &Editor, cx: &Context<Self>) -> Div {
        let p = pal(cx);
        let uri = e
            .oauth_redirect
            .clone()
            .unwrap_or_else(|| oauth::REDIRECT_PATTERN.to_string());
        let copied = uri.clone();
        Self::auth_label("Redirect URI (register it with the identity provider)").child(
            h_flex()
                .gap(px(6.))
                .child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(p.hover)
                        .font_family(MONO)
                        .text_size(fs_sm())
                        .child(uri),
                )
                .child(
                    icon_btn("copy-redirect", IconName::Copy, 21., &p).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                            this.toast("Redirect URI copied", cx);
                        },
                    )),
                ),
        )
    }

    /// Get new access token, Cancel and Clear token, and where the token stands.
    fn render_oauth_sign_in(&self, e: &Editor, cx: &Context<Self>) -> Div {
        let p = pal(cx);
        let t = cx.theme();
        let busy = e.oauth_cancel.is_some();
        let tokens = &e.oauth_tokens;
        let now = oauth::now();
        let expired = tokens.expires_at != 0 && tokens.expires_at < now;
        let status = if tokens.access_token.is_empty() {
            "No token yet. Sign in to get one.".to_string()
        } else if tokens.expires_at != 0 {
            format!(
                "{} {}{}",
                if expired { "Expired" } else { "Expires" },
                crate::time::local_date_time(tokens.expires_at),
                if tokens.refresh_token.is_empty() {
                    "."
                } else {
                    ". Requara refreshes it when it expires."
                }
            )
        } else {
            "Signed in. The provider didn't say when the token expires.".to_string()
        };
        let danger = expired && tokens.refresh_token.is_empty();
        let get = btn("oauth-get-token", Btn::Primary, false, &p)
            .child(if busy {
                "Waiting for the browser…"
            } else {
                "Get new access token"
            })
            .when(!busy, |b| {
                b.on_click(cx.listener(|this, _, _, cx| this.oauth_sign_in(cx)))
            })
            .when(busy, |b| b.opacity(0.6));
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(get)
                    .when(busy, |d| {
                        d.child(
                            btn("oauth-cancel", Btn::Secondary, false, &p)
                                .child("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| this.oauth_cancel(cx))),
                        )
                    })
                    .when(!busy && !tokens.access_token.is_empty(), |d| {
                        d.child(
                            btn("oauth-clear", Btn::Secondary, false, &p)
                                .child("Clear token")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(e) = this.editors.get_mut(this.active) {
                                        e.oauth_tokens = oauth::TokenSet::default();
                                    }
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(if danger { t.danger } else { t.muted_foreground })
                    .child(status),
            )
    }

    /// The JWT bearer fields, as the web's AuthEditor.
    fn render_jwt(&self, e: &Editor, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        let muted = t.muted_foreground;
        let picker = div()
            .relative()
            .w(px(160.))
            .h(px(AUTH_CONTROL_H))
            .child(
                h_flex()
                    .id("jwt-algorithm")
                    .h(px(AUTH_CONTROL_H))
                    .px_3()
                    .justify_between()
                    .rounded_md()
                    .border_1()
                    // The web's select edge (--rq-control-line), as the text fields'.
                    .border_color(pal(cx).control_line)
                    .text_sm()
                    .bg(pal(cx).field)
                    .child(e.auth_alg.clone())
                    .child(icon(IconName::ChevronDown, 14., muted))
                    .on_click(
                        cx.listener(|this, _, _, cx| this.toggle_menu(Menu::JwtAlgorithm, cx)),
                    ),
            )
            .when(self.menu == Some(Menu::JwtAlgorithm), |d| {
                d.child(deferred(
                    menu(&pal(cx))
                        .on_mouse_down_out(Self::menu_out(cx))
                        .top(px(AUTH_CONTROL_H + MENU_GAP))
                        .left_0()
                        .w(px(160.))
                        .children(["HS256", "HS384", "HS512"].map(|alg| {
                            menu_item(SharedString::from(format!("jwt-{alg}")), &pal(cx))
                                .child(alg)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(e) = this.editors.get_mut(this.active) {
                                        e.auth_alg = alg.to_string();
                                    }
                                    this.menu = None;
                                    cx.notify();
                                }))
                        })),
                ))
            });
        let grip = div()
            .id("payload-grip")
            .absolute()
            .right(px(2.))
            .bottom(px(2.))
            .size(px(12.))
            .cursor(CursorStyle::ResizeUpDown)
            // The web textarea's corner grip: two short diagonal strokes.
            .child(
                div().absolute().right_0().bottom_0().child(
                    icon(IconName::Minus, 12., muted)
                        .rotate(gpui::radians(-std::f32::consts::FRAC_PI_4)),
                ),
            )
            .child(
                div().absolute().right(px(-2.)).bottom(px(-2.)).child(
                    icon(IconName::Minus, 6., muted)
                        .rotate(gpui::radians(-std::f32::consts::FRAC_PI_4)),
                ),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    if let Some(e) = this.editors.get_mut(this.active) {
                        e.payload_drag = Some((f32::from(ev.position.y), e.payload_h));
                    }
                    cx.stop_propagation();
                }),
            );
        v_flex()
            .gap(px(AUTH_GAP))
            .child(Self::auth_label("Algorithm").child(picker))
            .child(Self::auth_secret_field("Secret", &e.auth_secret))
            .child(
                Self::auth_label("Payload (JSON)").child(
                    div()
                        .relative()
                        .font_family(MONO)
                        .child(field(Textarea::new(&e.auth_payload)).h(px(e.payload_h)))
                        .child(grip),
                ),
            )
            .child(Self::auth_field("Header prefix", &e.auth_prefix))
            .into_any_element()
    }

    /// Authorization code: signs in in the browser and keeps the tokens on
    /// the tab's auth (saved with the request, as the web does).
    fn oauth_sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editors.get_mut(self.active) else {
            return;
        };
        if e.oauth_cancel.is_some() {
            return;
        }
        let auth = e.to_doc(cx).auth;
        let team = match e.origin {
            Origin::Local => None,
            Origin::Team => {
                let Some(client) = self.client.clone() else {
                    return;
                };
                let id = |k: &str| {
                    e.doc
                        .extra
                        .get(k)
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                };
                Some(oauth::Team {
                    client,
                    collection_id: id("collectionId")
                        .or(id("apiId"))
                        .unwrap_or_default()
                        .to_string(),
                    environment_id: self.active_env.clone().unwrap_or_default(),
                })
            }
        };
        let (listener, redirect) = match oauth::listen() {
            Ok(l) => l,
            Err(err) => {
                let message = format!("{err:#}");
                self.toast(message, cx);
                return;
            }
        };
        e.oauth_redirect = Some(redirect.clone());
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        e.oauth_cancel = Some(cancel.clone());
        let id = e.id.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let flag = cancel.clone();
            let result = cx
                .background_executor()
                .spawn(async move { oauth::sign_in(listener, &redirect, &auth, team, &flag) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(e) = this.editors.iter_mut().find(|e| e.id == id) else {
                    return;
                };
                // Cancelled, or a later sign-in took its place.
                if !e
                    .oauth_cancel
                    .as_ref()
                    .is_some_and(|c| std::sync::Arc::ptr_eq(c, &cancel))
                {
                    return;
                }
                e.oauth_cancel = None;
                let message = match result {
                    Ok(tokens) => {
                        e.oauth_tokens = tokens;
                        "Signed in. The token is saved with this request's auth.".to_string()
                    }
                    Err(err) => format!("{err:#}"),
                };
                this.toast(message, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn oauth_cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = self.editors.get_mut(self.active)
            && let Some(c) = e.oauth_cancel.take()
        {
            c.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        cx.notify();
    }

    fn segment(
        id: SharedString,
        label: &str,
        active: bool,
        cx: &Context<Self>,
        on: impl Fn(&mut Editor) + 'static,
    ) -> Stateful<Div> {
        let p = pal(cx);
        pill_tab(id, label.to_string(), None, active, &p)
            .h(px(24.))
            .px(px(8.))
            .text_size(fs_sm())
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(e) = this.editors.get_mut(this.active) {
                    on(e);
                }
                cx.notify();
            }))
    }

    /// The web's key/value table (`.rq-kv`): a quiet header, rows with a
    /// bottom line, no column borders.
    fn render_kv_table(&self, e: &Editor, params: bool, cx: &Context<Self>) -> AnyElement {
        let p = pal(cx);
        let rows = if params { &e.params } else { &e.headers };
        let last = rows.len().saturating_sub(1);
        // Design grid: 28 / 140 / 170 / rest, rows padded 10px 2px (about 37px).
        let col = |i: usize| match i {
            0 => h_flex().w(px(140.)).flex_none().min_w_0().h_full(),
            1 => h_flex().w(px(170.)).flex_none().min_w_0().h_full(),
            _ => h_flex().flex_1().min_w_0().h_full(),
        };
        v_flex()
            // The web's table runs 4 px past the pane's 28 px padding.
            .mr(px(-4.))
            .child(
                h_flex()
                    .px(px(2.))
                    .pt(px(16.))
                    .pb(px(8.))
                    .border_b_1()
                    .border_color(p.hairline)
                    .text_size(fs_sm())
                    .line_height(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.mute)
                    .child(div().w(px(28.)).flex_none())
                    .children(
                        ["Key", "Value", "Description"]
                            .into_iter()
                            .enumerate()
                            .map(|(i, h)| col(i).child(h)),
                    )
                    .child(div().w(px(34.)).flex_none()),
            )
            .children(rows.iter().enumerate().map(|(i, r)| {
                let blank = i == last && r.is_blank(cx);
                // Design: keys and values in the text colour, dimmer when the
                // row is off, {{variables}} in the key colour; descriptions faint.
                let on_fg = if r.enabled { p.text } else { p.dim };
                let value_fg = if r.value.read(cx).value().starts_with("{{") {
                    p.var
                } else {
                    on_fg
                };
                h_flex()
                    .id(SharedString::from(format!("kv-{params}-{i}")))
                    .group("kv")
                    .h(px(37.))
                    .px(px(2.))
                    .border_b_1()
                    .border_color(p.hairline)
                    .child(
                        h_flex().w(px(28.)).flex_none().child(
                            checkbox(
                                SharedString::from(format!("kv-on-{params}-{i}")),
                                r.enabled && !blank,
                                &p,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(e) = this.editors.get_mut(this.active) {
                                        let rows = if params {
                                            &mut e.params
                                        } else {
                                            &mut e.headers
                                        };
                                        if let Some(r) = rows.get_mut(i) {
                                            r.enabled = !r.enabled;
                                        }
                                    }
                                    cx.notify();
                                },
                            )),
                        ),
                    )
                    .child(
                        col(0).font_family(MONO).child(
                            Input::new(&r.key)
                                .appearance(false)
                                .text_size(px(13.))
                                .text_color(on_fg)
                                .px_0(),
                        ),
                    )
                    .child(
                        col(1).font_family(MONO).child(
                            Input::new(&r.value)
                                .appearance(false)
                                .text_size(px(13.))
                                .text_color(value_fg)
                                .px_0(),
                        ),
                    )
                    .child(
                        col(2).child(
                            Input::new(&r.desc)
                                .appearance(false)
                                .text_size(px(13.))
                                .text_color(p.mute)
                                .px_0(),
                        ),
                    )
                    .child(
                        h_flex()
                            .w(px(34.))
                            .flex_none()
                            .justify_center()
                            .when(!blank, |d| {
                                d.child(
                                    div()
                                        .id(SharedString::from(format!("kv-del-{params}-{i}")))
                                        .invisible()
                                        .group_hover("kv", |d| d.visible())
                                        .child(icon(IconName::X, 13., p.mute))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(e) = this.editors.get_mut(this.active) {
                                                let rows = if params {
                                                    &mut e.params
                                                } else {
                                                    &mut e.headers
                                                };
                                                if i < rows.len() {
                                                    rows.remove(i);
                                                }
                                            }
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
            }))
            .into_any_element()
    }

    /// The open request's actions, in the title row's "…" menu, in the web's order
    /// (design/redesign/decision.md item 11; Requests.tsx).
    fn request_menu_items(&self, p: &Pal, cx: &mut Context<Self>) -> Option<Vec<AnyElement>> {
        let e = self.editor()?;
        let dirty = e.is_dirty(cx);
        let doc = e.to_doc(cx);
        let save = menu_key_item("editor-save", "Save", p)
            .track_focus(&self.request_first)
            .when(!dirty, |d| d.opacity(0.45))
            .child("Save")
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu = None;
                this.save_active(cx);
            }))
            .into_any_element();
        // Only the organization's requests keep versions.
        let versions = (e.origin == Origin::Team).then(|| {
            let id = e.id.clone();
            menu_key_item("editor-versions", "Versions", p)
                .debug_selector(|| "editor-versions".to_string())
                .child("Versions")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.menu = None;
                    this.open_dialog(Dialog::Versions(id.clone()), window, cx);
                }))
                .into_any_element()
        });
        let delete = (e.origin == Origin::Team && self.can_edit()).then(|| {
            let (id, name) = (e.id.clone(), doc.name.clone());
            [
                menu_sep(p).into_any_element(),
                menu_key_item("editor-delete", "Delete", p)
                    .debug_selector(|| "editor-delete".to_string())
                    .child("Delete")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_delete_request(id.clone(), name.clone(), window, cx)
                    }))
                    .into_any_element(),
            ]
        });
        let delete = delete.into_iter().flatten();
        // The rest is about an HTTP send and its answer.
        if e.ws.is_some() {
            return Some(
                std::iter::once(save)
                    .chain(versions)
                    .chain(delete)
                    .collect(),
            );
        }
        let mut items: Vec<AnyElement> = vec![
            save,
            menu_key_item("save-send", "Save and send", p)
                .when(!dirty, |d| d.opacity(0.45))
                .child("Save and send")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    this.save_active(cx);
                    this.send_active(cx);
                }))
                .into_any_element(),
        ];
        // As on the web, always listed; off without an answer. A request on this computer
        // keeps its examples in the local workspace file, as the web's My workspace (#1041).
        let can_example = e.result.ready().is_some_and(|r| r.status > 0);
        items.push(
            menu_key_item("save-example", "Save response as example", p)
                .child("Save response as example")
                .when(!can_example, |d| d.opacity(0.45).cursor_default())
                .when(can_example, |d| {
                    d.on_click(cx.listener(|this, _, window, cx| {
                        this.menu = None;
                        this.ask_example_name(window, cx)
                    }))
                })
                .into_any_element(),
        );
        items.extend(versions);
        items.extend([
            menu_sep(p).into_any_element(),
            menu_key_item("editor-code", "Code snippet", p)
                // The web's Code2 (Lucide "code-xml").
                .child(
                    gpui_kit::component::Icon::default()
                        .path("icons/code-xml.svg")
                        .size(px(14.))
                        .text_color(p.mute),
                )
                .child("Code snippet")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.menu = None;
                    this.open_dialog(Dialog::Code, window, cx);
                }))
                .into_any_element(),
            menu_key_item("curl", "Copy as cURL", p)
                .child("Copy as cURL")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(local::curl(&doc)));
                    this.menu = None;
                    this.toast("Copied as cURL", cx);
                }))
                .into_any_element(),
        ]);
        let list = self
            .extras
            .examples
            .get(&e.id)
            .and_then(|l| l.ready())
            .cloned()
            .unwrap_or_default();
        if !list.is_empty() {
            items.push(menu_sep(p).into_any_element());
            items.push(menu_label(format!("Examples ({})", list.len()), p).into_any_element());
            for ex in list {
                let id = ex.id.clone();
                items.push(
                    menu_key_item(
                        SharedString::from(format!("ex-{}", ex.id)),
                        ex.name.clone(),
                        p,
                    )
                    .child(div().flex_1().truncate().child(ex.name.clone()))
                    .child(
                        div()
                            .text_size(fs_sm())
                            .text_color(p.mute)
                            .child(ex.status.to_string()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.menu = None;
                        this.open_dialog(Dialog::Example(id.clone()), window, cx)
                    }))
                    .into_any_element(),
                );
            }
        }
        items.extend(delete);
        Some(items)
    }

    fn render_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let handles: HashMap<&'static str, FocusHandle> =
            ["followRedirects", "verifySSL", "encodeURL"]
                .into_iter()
                .map(|k| (k, self.switch_focus(k, cx)))
                .collect();
        let request_items = (self.menu == Some(Menu::Request))
            .then(|| self.request_menu_items(&pal(cx), cx))
            .flatten();
        let Some(e) = self.editor() else {
            return div().into_any_element();
        };
        let t = cx.theme();
        let (muted, border) = (t.muted_foreground, t.border);
        let dirty = e.is_dirty(cx);
        let doc = e.to_doc(cx);
        let count = |rows: &Vec<Kv>| {
            let n = rows.iter().filter(|r| r.enabled).count();
            (n > 0).then(|| n.to_string())
        };

        let p = pal(cx);
        let is_local = e.origin == Origin::Local;

        // Where it lives, then its name as a title · Examples · Code · Save
        let place = if is_local {
            // As the tree: a request outside any folder sits right under its collection.
            // The tree shows a "Requests" level for them only when the
            // collection also has folders.
            let (api, folder) = self.ws.path_of(&e.id);
            let has_folders = self
                .ws
                .collections
                .iter()
                .find(|c| c.requests.iter().any(|r| r.id == e.id))
                .is_some_and(|c| !c.folders.is_empty());
            if folder.is_empty() && has_folders {
                format!("{api}  /  Requests")
            } else if folder.is_empty() {
                api
            } else {
                format!("{api}  /  {folder}")
            }
        } else {
            team_crumb(&e.api, &e.folder)
        };
        // The title box takes the title's measured width, so Saved sits 10px after it.
        let title_w = {
            let ts = cx.text_system();
            let mut f = font(SANS);
            f.weight = FontWeight::SEMIBOLD;
            let id = ts.resolve_font(&f);
            let w: f32 = e
                .name
                .read(cx)
                .value()
                .chars()
                .map(|ch| {
                    ts.advance(id, gpui_kit::px(20.), ch)
                        .map(|a| f32::from(a.width))
                        .unwrap_or(14.)
                })
                .sum();
            (w + 4.).clamp(80., 640.)
        };
        let top = h_flex()
            .items_end()
            .gap(px(6.))
            .px(px(28.))
            .pt(px(22.))
            // 11, not 12: the URL bar's top edge sits at y 120 in the reference.
            .pb(px(11.))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(10.))
                    .children(place.split("  /  ").map(|part| {
                        h_flex()
                            .flex_none()
                            .gap(px(10.))
                            .text_size(fs())
                            .text_color(p.mute)
                            .child(part.to_string())
                            .child(div().opacity(0.5).child("/"))
                    }))
                    .child(
                        div()
                            .h(px(36.))
                            .w(px(title_w))
                            .flex_none()
                            .line_height(px(26.))
                            // The `title-page` token (design/typography.md): 20 / 26, 600.
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(
                                Input::new(&e.name)
                                    .appearance(false)
                                    .text_size(px(20.))
                                    .line_height(px(26.))
                                    .h(px(36.))
                                    .px_0(),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .h(px(20.))
                            .px(px(6.))
                            .gap(px(4.))
                            .rounded(px(6.))
                            .bg(p.raise)
                            .text_size(px(12.))
                            .text_color(p.mute)
                            .child(if dirty {
                                dot(p.mute, 8.).into_any_element()
                            } else {
                                icon(IconName::Check, 12., p.mute).into_any_element()
                            })
                            .child(if dirty { "Unsaved" } else { "Saved" }),
                    ),
            )
            .children(
                e.notice
                    .clone()
                    .map(|n| div().text_size(fs()).text_color(p.err).child(n)),
            )
            .child(
                div()
                    .relative()
                    .flex_none()
                    .mb(px(8.))
                    // Escape, on the button or a row, closes the menu and returns the focus.
                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                        if e.keystroke.key == "escape" && this.menu == Some(Menu::Request) {
                            cx.stop_propagation();
                            this.menu = None;
                            window.focus(&this.request_focus.clone(), cx);
                            cx.notify();
                        }
                    }))
                    .child(mark_spot(&self.request_spot))
                    .child(focus_ring(
                        icon_btn("request-more", IconName::Ellipsis, 28., &p)
                            // Open: the pressed fill, as the web's ghost [data-state="open"].
                            .when(self.menu == Some(Menu::Request), |d| {
                                d.bg(p.hover).text_color(p.text)
                            })
                            .debug_selector(|| "request-more".to_string())
                            .role(Role::Button)
                            .aria_label("More request actions")
                            .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                                this.toggle_menu(Menu::Request, cx);
                                // From the keyboard, the focus moves into the menu.
                                if matches!(e, ClickEvent::Keyboard(_))
                                    && this.menu == Some(Menu::Request)
                                {
                                    window.focus(&this.request_first.clone(), cx);
                                }
                            })),
                        &self.request_focus,
                        p.canvas,
                    ))
                    .when_some(request_items, |d, items| {
                        let top = px(28. + MENU_GAP);
                        let room =
                            menu_room(&self.request_spot, top, window.viewport_size().height);
                        d.child(deferred(
                            menu_scroll("request-menu", room, &p)
                                .on_mouse_down_out(Self::menu_out(cx))
                                .top(top)
                                .right_0()
                                .w(px(190.))
                                .children(items),
                        ))
                    }),
            );

        // Method, address and Send as one field (design: radius 10, padding 5,
        // the subtle line, the field fill).
        let method_picker = div()
            .relative()
            .flex_none()
            .child(
                h_flex()
                    .id("method")
                    .h(px(32.))
                    .pl(px(2.))
                    .pr(px(10.))
                    .gap(px(6.))
                    .rounded(px(6.))
                    .hover(|d| d.bg(p.state_hover))
                    .child(method_label(&e.method, 12.).pl(px(8.)).pr(px(4.)))
                    .child(icon(IconName::ChevronDown, 12., p.mute))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::Method, cx))),
            )
            .when(self.menu == Some(Menu::Method), |d| {
                d.child(deferred(
                    menu(&p)
                        .on_mouse_down_out(Self::menu_out(cx))
                        .top(px(40.))
                        .left_0()
                        .w(px(140.))
                        .children(local::METHODS.map(|m| {
                            menu_item(SharedString::from(format!("m-{m}")), &p)
                                .child(method_label(m, 12.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(e) = this.editors.get_mut(this.active) {
                                        e.method = m.to_string();
                                    }
                                    this.menu = None;
                                    cx.notify();
                                }))
                        })),
                ))
            });
        let url_text = e.url.read(cx).value().to_string();
        // At rest the URL is drawn coloured: {{variables}} in the key colour,
        // "?", "=" and "&" faint. A click hands it to the input for editing.
        // A WebSocket's address stays as it is while connected.
        let url_fixed = self.ws_url_fixed(e);
        let url_view: AnyElement = if url_fixed || e.url_focused.get() || url_text.is_empty() {
            (Input::new(&e.url).appearance(false))
                .disabled(url_fixed)
                .into_any_element()
        } else {
            let mut hl: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
            let faint = HighlightStyle {
                color: Some(p.mute),
                ..Default::default()
            };
            let key = HighlightStyle {
                color: Some(p.var),
                ..Default::default()
            };
            let query_at = url_text.find('?');
            let mut i = 0;
            while i < url_text.len() {
                if url_text[i..].starts_with("{{") {
                    let end = url_text[i..]
                        .find("}}")
                        .map_or(url_text.len(), |j| i + j + 2);
                    hl.push((i..end, key));
                    i = end;
                    continue;
                }
                let ch = url_text[i..].chars().next().unwrap_or(' ');
                let in_query = query_at.is_some_and(|q| i >= q);
                // The design mutes each "?key=" and "&key="; only the values
                // are full colour.
                if in_query && matches!(ch, '?' | '&') {
                    let rest = &url_text[i + 1..];
                    let j = rest.find(['=', '&', '#']).unwrap_or(rest.len());
                    // A {{variable}} in the key keeps its own colour.
                    let stop = if rest[..j].contains("{{") {
                        i + 1
                    } else {
                        i + 1 + j + usize::from(rest[j..].starts_with('='))
                    };
                    hl.push((i..stop, faint));
                    i = stop;
                    continue;
                }
                if in_query && ch == '=' {
                    hl.push((i..i + 1, faint));
                }
                i += ch.len_utf8();
            }
            let url_input = e.url.clone();
            let url_flag = e.url_focused.clone();
            div()
                .id("url-view")
                .debug_selector(|| "url-view".to_string())
                .w_full()
                .px(px(12.))
                .cursor_text()
                .whitespace_nowrap()
                .overflow_hidden()
                .child(StyledText::new(url_text.clone()).with_highlights(hl))
                .on_click(move |_, window, cx| {
                    // The input isn't drawn yet, so its Focus event never
                    // comes: show it now, and the focus lands on it.
                    url_flag.set(true);
                    url_input.update(cx, |s, cx| s.focus(window, cx));
                    window.refresh();
                })
                .into_any_element()
        };
        if e.ws.is_some() {
            return self.render_websocket(top, url_view, cx);
        }
        let sending = e.result.is_loading();
        let progress = e.shows_progress();
        let cancel_focus = e.cancel_focus.clone();
        // Send: #3D8BFF at rest, padding 8px 18px, radius 8, white label (ruling).
        let white: Hsla = rgb(0xFFFFFF).into();
        // The slot keeps one width and place: Cancel takes Send's place (#474). Cancel is the
        // web's secondary button: a 1 px line2 edge, weight 500 and no fill. Its icon slot is
        // empty until the spinner shows, so the label doesn't move.
        let slot = h_flex()
            .id("send")
            .flex_none()
            .h(px(32.))
            .w(px(SEND_SLOT_W))
            .justify_center()
            .gap(px(8.))
            .rounded(px(8.))
            .cursor_pointer()
            .font_weight(FontWeight::BOLD)
            .track_focus(&cancel_focus);
        let send = if sending {
            slot.border_1()
                .border_color(p.line2)
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text)
                .hover(|d| d.bg(p.hover))
                .child(div().flex_none().size(px(14.)).when(progress, |d| {
                    d.child(style::spinner_arc(
                        "cancel-spin",
                        p.text,
                        cx.reduce_motion(),
                    ))
                }))
                .child("Cancel")
        } else {
            slot.bg(p.accent)
                .hover(|d| d.bg(p.accent_hover))
                .active(|d| d.bg(p.accent_press))
                .text_color(white)
                .child(icon(IconName::Send, 14., white))
                .child("Send")
        };
        let send = send
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                // Esc cancels only while Cancel itself has the focus.
                if sending && e.keystroke.key == "escape" {
                    this.cancel_active(cx);
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if sending {
                    this.cancel_active(cx);
                } else {
                    this.send_active(cx);
                }
            }));
        let field = h_flex()
            .flex_1()
            .min_w_0()
            // 4px plus the 1px line: the design's 5px inside an inset line, 42px tall.
            .p(px(4.))
            .items_center()
            .rounded(px(10.))
            .bg(p.field)
            .border_1()
            .border_color(p.hairline)
            .child(method_picker)
            .child(div().flex_none().w(px(1.)).h(px(20.)).bg(p.hairline))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(MONO)
                    .text_size(px(13.5))
                    .child(url_view),
            )
            .child(send);
        let url_row = h_flex().px(px(28.)).pb(px(18.)).child(field);

        // Params · Headers · Body · Auth · Scripts · Settings, as in the web app.
        // Scrolls sideways when the tabs do not fit, like the web's `.rq-tabs`
        // (`overflow-x: auto`, scrollbar hidden); tabs keep their size. The
        // selected tab is scrolled into view when it changes (#597).
        let selected = tab_index(e.tab);
        if self.tabs_seen.get() != Some(selected) {
            if self.tabs_scroll.bounds_for_item(selected).is_some() {
                self.tabs_scroll.scroll_to_item(selected);
                self.tabs_seen.set(Some(selected));
            } else {
                // Not laid out yet: try again on the next frame.
                cx.notify();
            }
        }
        // Tab (not only the arrows) onto a tab that is cut off brings it into view.
        let focused = (0..6).find(|&i| self.tab_focus[i].is_focused(window));
        match focused {
            Some(ix) if self.tabs_focus_seen.get() != focused => {
                if self.tabs_scroll.bounds_for_item(ix).is_some() {
                    self.tabs_scroll.scroll_to_item(ix);
                    self.tabs_focus_seen.set(focused);
                } else {
                    // Not laid out yet: try again on the next frame.
                    cx.notify();
                }
            }
            Some(_) => {}
            None => self.tabs_focus_seen.set(None),
        }
        let scroll_x = self.tabs_scroll.offset().x;
        let room = self.tabs_scroll.max_offset().x;
        let fade_left = scroll_x < px(0.);
        let fade_right = room + scroll_x > px(0.5);
        // Each tab is a keyboard stop: Left and Right move between tabs (and
        // select them), Enter or Space selects the focused one (#597).
        let tab_labels: [(&'static str, &str, Option<String>); 6] = [
            ("t-params", "Params", count(&doc.params)),
            ("t-headers", "Headers", count(&doc.headers)),
            ("t-body", "Body", None),
            ("t-auth", "Auth", None),
            ("t-scripts", "Scripts", None),
            ("t-settings", "Settings", None),
        ];
        let strip = tab_labels
            .into_iter()
            .enumerate()
            .map(|(ix, (id, label, count))| {
                let tab = tab_at(ix);
                let focus = self.tab_focus[ix].clone();
                let el = Self::tab(
                    id,
                    label.to_string(),
                    count,
                    e.tab == tab,
                    &p,
                    cx,
                    move |e| e.tab = tab,
                )
                .on_key_down(cx.listener(
                    move |this, ev: &KeyDownEvent, window, cx| {
                        let key = ev.keystroke.key.as_str();
                        let next = match key {
                            "left" => ix.checked_sub(1),
                            "right" => Some(ix + 1).filter(|n| *n < 6),
                            _ if style::switch_key(key) => {
                                cx.stop_propagation();
                                if let Some(e) = this.editors.get_mut(this.active) {
                                    e.tab = tab;
                                }
                                cx.notify();
                                return;
                            }
                            _ => return,
                        };
                        if let Some(n) = next {
                            cx.stop_propagation();
                            window.focus(&this.tab_focus[n], cx);
                            this.tabs_scroll.scroll_to_item(n);
                            if let Some(e) = this.editors.get_mut(this.active) {
                                e.tab = tab_at(n);
                            }
                            cx.notify();
                        }
                    },
                ));
                style::focus_ring_inset(el, &focus)
            });
        let config_tabs = div()
            .relative()
            .w_full()
            .child(
                h_flex()
                    .id("config-tabs")
                    .overflow_x_scroll()
                    .track_scroll(&self.tabs_scroll)
                    .gap(px(4.))
                    .pb(px(6.))
                    .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                    .children(strip),
            )
            .when(fade_left, |d| d.child(tab_fade(true, p.canvas)))
            .when(fade_right, |d| d.child(tab_fade(false, p.canvas)));

        let panel: AnyElement = match e.tab {
            ConfigTab::Params => self.render_kv_table(e, true, cx),
            ConfigTab::Headers => self.render_kv_table(e, false, cx),
            ConfigTab::Auth => {
                let inherit = e.doc.inherit_label();
                let label =
                    move |kind: &str, l: &'static str| if kind == "inherit" { inherit } else { l };
                let current = local::AUTH_TYPES
                    .iter()
                    .find(|(k, _)| *k == e.auth_kind)
                    .map_or("No auth", |(k, l)| label(k, l));
                let field = Self::auth_text_field;
                let type_picker = div()
                    .relative()
                    .h(px(AUTH_CONTROL_H))
                    .child(
                        h_flex()
                            .id("auth-type")
                            .h(px(AUTH_CONTROL_H))
                            .px_3()
                            .justify_between()
                            .rounded_md()
                            .border_1()
                            // The web's select edge (--rq-control-line), as the text fields'.
                            .border_color(pal(cx).control_line)
                            .text_sm()
                            .bg(pal(cx).field)
                            .child(current.to_string())
                            .child(icon(IconName::ChevronDown, 14., muted))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.toggle_menu(Menu::AuthType, cx)),
                            ),
                    )
                    .when(self.menu == Some(Menu::AuthType), |d| {
                        d.child(deferred(
                            menu(&pal(cx))
                                .on_mouse_down_out(Self::menu_out(cx))
                                .top(px(AUTH_CONTROL_H + MENU_GAP))
                                .left_0()
                                .w_full()
                                .children(local::AUTH_TYPES.map(|(kind, text)| {
                                    menu_item(SharedString::from(format!("auth-{kind}")), &pal(cx))
                                        .child(label(kind, text))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(e) = this.editors.get_mut(this.active) {
                                                e.auth_kind = kind.to_string();
                                            }
                                            this.menu = None;
                                            cx.notify();
                                        }))
                                })),
                        ))
                    });
                let fields: AnyElement = match e.auth_kind.as_str() {
                    "bearer" => Self::auth_secret_field("Token", &e.auth_token).into_any_element(),
                    "basic" => v_flex()
                        .gap(px(AUTH_GAP))
                        .child(field("Username", &e.auth_user))
                        .child(Self::auth_secret_field("Password", &e.auth_pass))
                        .into_any_element(),
                    "apikey" => v_flex()
                        .gap(px(AUTH_GAP))
                        .child(Self::auth_field("Key", &e.auth_key))
                        .child(Self::auth_secret_field("Value", &e.auth_value))
                        .child(Self::seg_track(
                            vec![
                                Self::track_segment("in-header".into(), "Header", e.auth_in != "query", cx, |e| {
                                    e.auth_in = "header".into()
                                }),
                                Self::track_segment("in-query".into(), "Query", e.auth_in == "query", cx, |e| {
                                    e.auth_in = "query".into()
                                }),
                            ],
                            cx,
                        ))
                        .into_any_element(),
                    "oauth2" => self.render_oauth2(e, cx),
                    "jwt" => self.render_jwt(e, cx),
                    // The web's AuthEditor: the same fields, in the same order.
                    "awsv4" => v_flex()
                        .gap(px(AUTH_GAP))
                        .child(Self::auth_field("Access key", &e.auth_access_key))
                        .child(Self::auth_secret_field("Secret key", &e.auth_secret_key))
                        .child(Self::auth_secret_field(
                            "Session token (optional)",
                            &e.auth_session_token,
                        ))
                        .child(Self::auth_field("Region", &e.auth_region))
                        .child(Self::auth_field("Service", &e.auth_service))
                        .into_any_element(),
                    "digest" => v_flex()
                        .gap(px(AUTH_GAP))
                        .child(Self::auth_field("Username", &e.auth_user))
                        .child(Self::auth_secret_field("Password", &e.auth_pass))
                        .into_any_element(),
                    // In a collection the web shows no hint: the label says it all.
                    "inherit" if e.doc.in_collection() => div().into_any_element(),
                    "inherit" => div()
                        .text_sm()
                        .text_color(muted)
                        .child(if is_local {
                            "Environments live on your organization's server, so requests on this computer send no inherited auth."
                        } else {
                            "Sends “Authorization: Bearer {{secret_key}}” when the environment defines secret_key."
                        })
                        .into_any_element(),
                    _ => div().into_any_element(),
                };
                // The web's AuthEditor: 560 wide at most, 14 between rows.
                let _ = is_local;
                let has_fields = e.auth_kind != "none" && e.auth_kind != "inherit";
                // The fields are 560 wide at most; the hint under them uses the
                // pane's width and wraps only when the pane is narrower.
                v_flex()
                    .w_full()
                    .gap(px(AUTH_GAP))
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(560.))
                            .gap(px(AUTH_GAP))
                            .child(Self::auth_label("Type").child(type_picker))
                            .child(fields),
                    )
                    .when(has_fields, |d| {
                        d.child(
                            div()
                                .id("auth-hint")
                                .debug_selector(|| "auth-hint".to_string())
                                .text_size(fs_sm())
                                .text_color(muted)
                                .child("Use {{variables}} for secrets and keep their values in an environment."),
                        )
                    })
                    .into_any_element()
            }
            ConfigTab::Body => {
                let modes = h_flex()
                    .gap_1()
                    .children(local::BODY_MODES.map(|(mode, label)| {
                        Self::segment(
                            SharedString::from(format!("mode-{mode}")),
                            label,
                            e.body_mode == mode,
                            cx,
                            move |e| e.body_mode = mode.to_string(),
                        )
                    }));
                let editor: AnyElement = if e.body_mode == "none" {
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child("This request has no body.")
                        .into_any_element()
                } else {
                    div()
                        .debug_selector(|| "body-editor".into())
                        .flex_1()
                        .min_h(px(200.))
                        .font_family(MONO)
                        .child(Textarea::new(&e.body).h_full())
                        .into_any_element()
                };
                v_flex()
                    .flex_1()
                    .gap_3()
                    .child(modes)
                    .child(editor)
                    .into_any_element()
            }
            ConfigTab::Scripts => {
                if is_local {
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child("Scripts and tests run on your organization's server. Sign in and open a team request to use them.")
                        .into_any_element()
                } else {
                    v_flex()
                        .flex_1()
                        .gap_3()
                        .child(
                            h_flex()
                                .justify_between()
                                .child(
                                    h_flex()
                                        .gap_1()
                                        .child(Self::segment("s-pre".into(), "Pre-request", e.pre_script_tab, cx, |e| {
                                            e.pre_script_tab = true
                                        }))
                                        .child(Self::segment("s-post".into(), "Post-response", !e.pre_script_tab, cx, |e| {
                                            e.pre_script_tab = false
                                        })),
                                )
                                .child(div().flex_1().min_w_0().pl_2().text_xs().text_color(muted).child(if e.pre_script_tab {
                                    "req, env.get/set, console.log · runs in a sandbox, 2 s limit"
                                } else {
                                    "res.status, res.json, res.time, test(), expect(), env.set · runs in a sandbox, 2 s limit"
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_h(px(200.))
                                .font_family(MONO)
                                .child(Textarea::new(if e.pre_script_tab { &e.pre } else { &e.post }).h_full()),
                        )
                        .into_any_element()
                }
            }
            ConfigTab::Settings => {
                let on = |key: &str| {
                    e.settings
                        .get(key)
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true)
                };
                // A row keeps its control beside the label, or (`stacked`) puts
                // the control under the label and description (#546).
                let narrow = self.pane_narrow.get();
                // The web's fields: the raise fill and the control-line edge (3:1) come from
                // `style::field`, the focus ring's colour while focused.
                let row = |label: &'static str,
                           desc: &'static str,
                           control: AnyElement,
                           stacked: bool| {
                    // The text wraps in a narrow pane, so the control stays inside it.
                    let text = v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::MEDIUM).child(label))
                        .child(div().text_sm().text_color(muted).child(desc));
                    if stacked {
                        v_flex()
                            .py_3p5()
                            .gap_2()
                            .border_b_1()
                            .border_color(border)
                            .child(text)
                            .child(control)
                    } else {
                        h_flex()
                            .py_3p5()
                            .gap_4()
                            .border_b_1()
                            .border_color(border)
                            .child(text)
                            .child(
                                div()
                                    .flex_none()
                                    .debug_selector(move || format!("setting:{label}"))
                                    .child(control),
                            )
                    }
                };
                let switch = |key: &'static str, label: &'static str| {
                    let v = on(key);
                    let flip = move |this: &mut Self, cx: &mut Context<Self>| {
                        if let Some(e) = this.editors.get_mut(this.active) {
                            e.settings.insert(key.into(), (!v).into());
                        }
                        cx.notify();
                    };
                    let handle = &handles[key];
                    style::switch(key, label, v, handle, p.canvas, &p)
                        .on_click(cx.listener(move |this, _, _, cx| flip(this, cx)))
                        .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                            if style::switch_key(e.keystroke.key.as_str()) {
                                cx.stop_propagation();
                                flip(this, cx);
                            }
                        }))
                        .into_any_element()
                };
                v_flex()
                    .debug_selector(|| "settings-panel".to_string())
                    .w_full()
                    .max_w(px(640.))
                    .child(row(
                        "Follow redirects",
                        "Follow 3xx responses automatically",
                        switch("followRedirects", "Follow redirects"),
                        false,
                    ))
                    .child(row(
                        "Verify SSL certificates",
                        "Reject self-signed and expired certificates",
                        switch("verifySSL", "Verify SSL certificates"),
                        false,
                    ))
                    .child(row(
                        "Encode URL automatically",
                        "Percent-encode the query before sending",
                        switch("encodeURL", "Encode URL automatically"),
                        false,
                    ))
                    .child(row(
                        "Request timeout",
                        // The web's is "Empty uses your default from Preferences"; the
                        // desktop has no such preference, its default is fixed.
                        "Empty uses the default (30000 ms)",
                        div()
                            .w(px(160.))
                            .max_w_full()
                            .child(style::field(Input::new(&e.timeout))
                                    .suffix(div().text_color(p.mute).child("ms")))
                            .into_any_element(),
                        narrow,
                    ))
                    .child(
                        div()
                            .mt(px(24.))
                            .text_size(px(14.))
                            .line_height(px(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Network"),
                    )
                    .child(row(
                        "Proxy",
                        // A team request is sent by the server; this one from here.
                        if is_local {
                            "Empty uses HTTPS_PROXY, if it is set on this computer. http://, https:// or socks5:// URL"
                        } else {
                            "Empty uses the server's (HTTPS_PROXY). http://, https:// or socks5:// URL"
                        },
                        div()
                            .w(px(280.))
                            .when(narrow, |d| d.w_full())
                            .font_family(MONO)
                            .child(style::field(Input::new(&e.proxy)))
                            .into_any_element(),
                        narrow,
                    ))
                    .children(
                        [
                            (
                                "Client certificate",
                                "For mutual TLS: the PEM certificate (chain). Use a {{variable}} to keep it in an environment.",
                            ),
                            (
                                "Client certificate key",
                                "Its unencrypted PEM private key. Keep it in a secret variable.",
                            ),
                            (
                                "CA certificates",
                                "PEM certificates to trust as well as the usual ones, for internal or self-signed servers.",
                            ),
                        ]
                        .into_iter()
                        .zip(&e.pems)
                        .enumerate()
                        .map(|(i, ((label, desc), pem))| {
                            row(
                                label,
                                desc,
                                div()
                                    .relative()
                                    .w_full()
                                    .font_family(MONO)
                                    // The grip resizes the field, as the browser's does on the web.
                                    .on_drag_move::<PemResize>(cx.listener(
                                        move |this, ev: &DragMoveEvent<PemResize>, _, cx| {
                                            if ev.drag(cx).0 != i {
                                                return;
                                            }
                                            let h = f32::from(ev.event.position.y - ev.bounds.top())
                                                .clamp(PEM_H * 0.75, 600.);
                                            if let Some(e) = this.editors.get_mut(this.active) {
                                                e.pem_h[i] = h;
                                                cx.notify();
                                            }
                                        },
                                    ))
                                    .child(style::field(Textarea::new(pem)).h(px(e.pem_h[i])))
                                    .child(
                                        div()
                                            .id(("pem-resize", i))
                                            .debug_selector(move || format!("pem-resize-{i}"))
                                            .absolute()
                                            .right(px(2.))
                                            .bottom(px(2.))
                                            .size(px(10.))
                                            .cursor(CursorStyle::ResizeUpDown)
                                            .text_color(p.mute)
                                            .child(
                                                gpui_kit::component::Icon::default()
                                                    .path("icons/grip-corner.svg")
                                                    .size(px(10.)),
                                            )
                                            .on_drag(PemResize(i), |_, _, _, cx| {
                                                cx.new(|_| EmptyView)
                                            }),
                                    )
                                    .into_any_element(),
                                true,
                            )
                        }),
                    )
                    .into_any_element()
            }
        };

        let response = self.render_response(
            &e.result,
            e.resp_tab,
            |this, tab| {
                if let Some(e) = this.editors.get_mut(this.active) {
                    e.resp_tab = tab;
                }
            },
            self.render_ask_why(cx),
            cx,
        );

        // The editor and the response side by side.
        v_flex()
            .size_full()
            .child(top)
            .child(url_row)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    // The half width sits on an outer box: the scrollbar wrapper keeps the
                    // width on its content too, so `relative(0.5)` there halved it twice.
                    .child(
                        div()
                            .relative()
                            .w(relative(0.5))
                            .h_full()
                            .flex_none()
                            .child(
                                v_flex()
                                    .id("config")
                                    .size_full()
                                    .pl(px(28.))
                                    .pr(px(28.))
                                    .pb(px(16.))
                                    .overflow_y_scrollbar()
                                    .child(config_tabs)
                                    .child(panel),
                            )
                            .child(Self::measure_pane(&self.pane_narrow)),
                    )
                    // The divider stops at the card's bottom padding (reference y 180-867).
                    .child(
                        v_flex()
                            .h_full()
                            .flex_none()
                            .pb(px(22.))
                            .child(div().w(px(1.)).flex_1().bg(p.line)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .pl(px(28.))
                            // The web's pane ends 24 px from the card's edge.
                            .pr(px(24.))
                            .child(response),
                    ),
            )
            .into_any_element()
    }

    fn render_response(
        &self,
        state: &Load<Resp>,
        current: RespTab,
        set: fn(&mut Self, RespTab),
        why: Option<AnyElement>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let t = cx.theme();
        let (muted, border, danger) = (t.muted_foreground, t.border, t.danger);
        // While the open request is being sent, its previous answer stays in view: as it is
        // for the first 150 ms, then dimmed. (The History panel draws a saved answer here,
        // which has no send of its own.)
        let own = self.editor().filter(|e| std::ptr::eq(&e.result, state));
        let sending = own.filter(|e| e.result.is_loading());
        let progress = sending
            .filter(|e| e.shows_progress())
            .and_then(|e| e.sent_at)
            .map(|at| at.elapsed());
        let state = sending.map_or(state, |e| &e.previous);
        let dimmed = progress.is_some() && !matches!(state, Load::Idle);
        let result = state.ready();
        let passed = result.map_or(0, |r| r.tests.iter().filter(|t| t.pass).count());
        let total_tests = result.map_or(0, |r| r.tests.len());
        let has_tests = self
            .editor()
            .is_some_and(|e| !e.post.read(cx).value().trim().is_empty());

        let p = pal(cx);
        let cancelled = own.and_then(|e| e.cancelled_after);
        // The web's red "Error" marker for a request that did not complete.
        let error_pill = || {
            h_flex()
                .gap(px(6.))
                .text_size(px(12.5))
                .text_color(rgb(tok().err))
                .child(
                    div()
                        .flex_none()
                        .size(px(7.))
                        .rounded_full()
                        .bg(rgb(tok().err)),
                )
                .child("Error")
                .into_any_element()
        };
        let narrow_head = self.resp_head_narrow.get();
        let status_meta: AnyElement = match &state {
            Load::Failed(_) => error_pill(),
            Load::Ready(r) if r.error.is_some() => error_pill(),
            Load::Ready(r) => {
                let body = r.body.clone();
                let status = r.status;
                let download = body.clone();
                let _ = status;
                // Dot, status, clock + time, size, copy, download (13px, gap 6, ui.css .rq-resp-meta).
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .flex_grow(1.)
                    // Shrinks only once the tab row is at its 96 px (#1043); then the status cuts.
                    .flex_shrink(1.)
                    .min_w_0()
                    .when(!narrow_head, |d| d.justify_end())
                    .whitespace_nowrap()
                    .text_size(fs())
                    .child(
                        div()
                            .id("resp-status")
                            .debug_selector(|| "resp-status".to_string())
                            // 12 px, weight 600, line 16 px: the web .rq-status (ui.css:303).
                            .text_size(px(12.))
                            // As the web .rq-status (ui.css, #1043): its own width, cut with an
                            // ellipsis down to 72 px once the tab row can't give more; the meta
                            // icons stay in view.
                            .flex_grow(0.)
                            .flex_shrink(1.)
                            .min_w(px(72.))
                            .overflow_hidden()
                            .child(
                                status_label_fill(r.status, &r.status_text, &p)
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .tooltip({
                                let full =
                                    format!("{} {}", r.status, r.status_text).trim().to_string();
                                move |window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(full.clone())
                                        .build(window, cx)
                                }
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(px(4.))
                            .text_color(p.dim)
                            .child(icon(IconName::Clock, 13., p.dim))
                            .child(format!("{} ms", r.duration_ms)),
                    )
                    // The size stays at every width, as the web's (#1043): the tabs and then
                    // the status give way instead.
                    .child(
                        div()
                            .flex_none()
                            .text_color(p.dim)
                            .child(bytes(r.size_bytes)),
                    )
                    .child(
                        icon_btn("copy-response", IconName::Copy, 21., &p)
                            .flex_none()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(body.clone()));
                                this.toast("Response copied", cx);
                            })),
                    )
                    .child(
                        icon_btn("download-response", IconName::Download, 21., &p)
                            .flex_none()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let dir = dirs::download_dir().or_else(dirs::home_dir);
                                let msg = match dir.map(|d| d.join("response.txt")) {
                                    Some(path) => {
                                        match std::fs::write(&path, download.as_bytes()) {
                                            Ok(()) => format!("Saved to {}", path.display()),
                                            Err(e) => format!("Couldn't save: {e}"),
                                        }
                                    }
                                    None => "No folder to save to".to_string(),
                                };
                                this.toast(msg, cx);
                            })),
                    )
                    .into_any_element()
            }
            _ => div().into_any_element(),
        };
        // While sending, the meta reads the time so far; after Cancel, the time to cancel.
        // Both are in the dim colour (no error styling), with figures of one width.
        let timing = |text: String| {
            h_flex()
                .gap(px(6.))
                .text_size(fs())
                .text_color(p.dim)
                .font_features(style::tabular_nums())
                .child(text)
        };
        let meta: AnyElement = match (progress, cancelled) {
            (Some(took), _) => h_flex()
                .gap(px(6.))
                .child(style::spinner_arc("meta-spin", p.dim, cx.reduce_motion()))
                .child(timing(sending_text(took)))
                .into_any_element(),
            (None, Some(took)) => timing(cancelled_text(took)).into_any_element(),
            (None, None) => status_meta,
        };

        // As the web's .rq-resp-head: the meta stays on the tab row and keeps its width
        // while the tab strip can still give up room (it scrolls and fades) down to its
        // 96 px, "Body" and the fade (planner, #1043); only then does the status cut.
        // Screenshot only (REQUARA_SHOT_SCROLL=resp-tabs-end): the strip at its end, so
        // Timeline shows whole beside a long status (as the web .rq-resp-head (ui.css)).
        #[cfg(feature = "screenshot")]
        if std::env::var("REQUARA_SHOT_SCROLL").as_deref() == Ok("resp-tabs-end") {
            let max = self.resp_tabs_scroll.max_offset().x;
            if max > px(0.) {
                self.resp_tabs_scroll.set_offset(point(-max, px(0.)));
            }
        }
        let tab_pills = h_flex()
            .id("resp-tabs")
            .w_full()
            .gap(px(4.))
            .overflow_x_scroll()
            .track_scroll(&self.resp_tabs_scroll)
            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
            .child(Self::page_tab(
                "r-body",
                "Body".into(),
                None,
                current == RespTab::Body,
                &p,
                cx,
                move |this| set(this, RespTab::Body),
            ))
            .child(Self::page_tab(
                "r-headers",
                "Headers".into(),
                result.map(|r| (r.headers.len().to_string(), dimmed)),
                current == RespTab::Headers,
                &p,
                cx,
                move |this| set(this, RespTab::Headers),
            ))
            .child(Self::page_tab(
                "r-cookies",
                "Cookies".into(),
                None,
                current == RespTab::Cookies,
                &p,
                cx,
                move |this| set(this, RespTab::Cookies),
            ))
            .children((has_tests || total_tests > 0).then(|| {
                Self::page_tab(
                    "r-tests",
                    "Tests".into(),
                    (total_tests > 0).then(|| (format!("{passed}/{total_tests}"), dimmed)),
                    current == RespTab::Tests,
                    &p,
                    cx,
                    move |this| set(this, RespTab::Tests),
                )
            }))
            .child(Self::page_tab(
                "r-timeline",
                "Timeline".into(),
                None,
                current == RespTab::Timeline,
                &p,
                cx,
                move |this| set(this, RespTab::Timeline),
            ));
        // The strip fades over its right 24 px while tabs are cut off there (#597's fade).
        let strip = div()
            .debug_selector(|| "resp-tabs-strip".to_string())
            .relative()
            // The tabs give up room first (and scroll): they shrink a million times as fast
            // as the meta, as the web's `flex: 0 1000000 auto; min-width: 96px` (#1043).
            .flex_grow(0.)
            .flex_shrink(1_000_000.)
            .min_w(px(96.))
            .child(tab_pills)
            .child(Self::measure_cut(
                &self.resp_tabs_scroll,
                &self.resp_tabs_cut,
                cx.entity_id(),
            ))
            .when(self.resp_tabs_cut.get(), |d| {
                d.child(tab_fade(false, p.canvas))
            });
        // Too narrow for both: the status, time and size take a line of their own under the
        // tabs, where they would otherwise be drawn over them (#1112).
        let has_meta = progress.is_some()
            || cancelled.is_some()
            || !matches!(state, Load::Idle | Load::Loading);
        let tabs = if narrow_head {
            v_flex()
                .gap(px(8.))
                .child(h_flex().w_full().min_w_0().child(strip))
                .when(has_meta, |d| {
                    d.child(h_flex().w_full().min_w_0().min_h(px(21.)).child(meta))
                })
        } else {
            h_flex().items_center().child(strip).child(
                h_flex()
                    .flex_grow(1.)
                    .flex_shrink(1.)
                    .min_w_0()
                    .justify_end()
                    .pl(px(8.))
                    .child(meta),
            )
        }
        .relative()
        .w_full()
        .min_w_0()
        .child(Self::measure_resp_head(
            &self.resp_head_narrow,
            cx.entity_id(),
        ));

        let empty = |text: &str| {
            div()
                .py(px(48.))
                .w_full()
                .text_center()
                .text_size(fs())
                .text_color(p.mute)
                .child(text.to_string())
        };
        let content: AnyElement = match (&state, current) {
            // Nothing to show yet: six still bars in the place of the body.
            (Load::Idle | Load::Loading, _) if progress.is_some() => v_flex()
                .id("response-skeleton")
                .debug_selector(|| "response-skeleton".to_string())
                .w_full()
                .pt(px(6.))
                .gap(px(10.))
                .children([0.38, 0.62, 0.54, 0.46, 0.58, 0.30].map(|w| {
                    div()
                        .h(px(10.))
                        .w(relative(w))
                        .rounded(px(4.))
                        .bg(p.raise)
                }))
                .into_any_element(),
            (Load::Idle, _) => h_flex()
                .w_full()
                .py(px(48.))
                .justify_center()
                .gap(px(3.))
                .text_color(p.mute)
                .child("Send the request to see the response.")
                .child(kbd(if cfg!(target_os = "macos") { "⌘↵" } else { "Ctrl ↵" }, &p))
                .into_any_element(),
            (Load::Loading, _) => div().h(px(140.)).rounded_lg().bg(t.muted).into_any_element(),
            (Load::Failed(err), _) => error_box("The request didn't complete", err, danger).into_any_element(),
            (Load::Ready(r), RespTab::Body) => match &r.error {
                Some(err) => error_box("The request didn't complete", err, danger).into_any_element(),
                None => {
                    // Very large bodies would make the text layout slow.
                    const MAX: usize = 200_000;
                    let mut body = r.body.clone();
                    if body.len() > MAX {
                        let cut = (0..=MAX).rev().find(|i| body.is_char_boundary(*i)).unwrap_or(0);
                        body.truncate(cut);
                        body.push_str("\n… (cut off here)");
                    }
                    if body.is_empty() {
                        empty("(empty body)").into_any_element()
                    } else {
                        code_view(&body, &p).into_any_element()
                    }
                }
            },
            (Load::Ready(r), RespTab::Headers) => v_flex()
                .rounded_lg()
                .border_1()
                .border_color(border)
                .overflow_hidden()
                .children(r.headers.iter().enumerate().map(|(i, (k, v))| {
                    h_flex()
                        .px_4()
                        .py_2()
                        .items_start()
                        .text_xs()
                        .font_family(MONO)
                        .when(i > 0, |d| d.border_t_1().border_color(border))
                        .child(div().w(px(260.)).flex_none().text_color(muted).child(k.clone()))
                        .child(div().flex_1().min_w_0().child(v.clone()))
                }))
                .when(r.request_headers > 0, |d| {
                    d.child(div().px_4().py_2().bg(t.muted).border_t_1().border_color(border).text_xs().text_color(muted).child(
                        format!("Sent {} request headers. Secret values are shown as ••••••••.", r.request_headers),
                    ))
                })
                .into_any_element(),
            (Load::Ready(r), RespTab::Tests) if r.tests.is_empty() => {
                empty("No tests. Add them under Scripts → Post-response.").into_any_element()
            }
            (Load::Ready(r), RespTab::Tests) => v_flex()
                .gap_3()
                .child(div().text_sm().text_color(muted).child(format!("{passed} passed · {} failed", total_tests - passed)))
                .child(v_flex().rounded_lg().border_1().border_color(border).children(r.tests.iter().enumerate().map(
                    |(i, test)| {
                        let color: Hsla = if test.pass { rgb(tok().ok).into() } else { danger };
                        h_flex()
                            .min_h(px(44.))
                            .px_4()
                            .gap_3()
                            .when(i > 0, |d| d.border_t_1().border_color(border))
                            .child(
                                div()
                                    .w(px(40.))
                                    .text_xs()
                                    .font_family(MONO)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(color)
                                    .child(if test.pass { "PASS" } else { "FAIL" }),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .text_sm()
                                    .child(test.name.clone())
                                    .children(test.error.clone().map(|e| div().text_xs().text_color(danger).child(e))),
                            )
                            .child(div().text_sm().text_color(muted).child(format!("{} ms", test.ms.round())))
                    },
                )))
                .when(!r.logs.is_empty(), |d| {
                    d.child(div().p_3().rounded_lg().bg(t.muted).text_xs().font_family(MONO).child(r.logs.join("\n")))
                })
                .into_any_element(),
            (Load::Ready(r), RespTab::Cookies) => {
                let set: Vec<&String> = r
                    .headers
                    .iter()
                    .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
                    .map(|(_, v)| v)
                    .collect();
                if set.is_empty() {
                    empty("No cookies were set by this response.").into_any_element()
                } else {
                    v_flex()
                        .rounded_lg()
                        .border_1()
                        .border_color(border)
                        .children(set.into_iter().enumerate().map(|(i, v)| {
                            div()
                                .px_4()
                                .py_2()
                                .text_xs()
                                .font_family(MONO)
                                .when(i > 0, |d| d.border_t_1().border_color(border))
                                .child(v.clone())
                        }))
                        .into_any_element()
                }
            }
            (Load::Ready(r), RespTab::Timeline) if r.timeline.is_empty() => {
                empty("The timeline is recorded when the request is sent from your organization's server.").into_any_element()
            }
            (Load::Ready(r), RespTab::Timeline) => {
                let total = (r.duration_ms.max(1)) as f32;
                v_flex()
                    .children(r.timeline.iter().map(|p| {
                        let (start, width) = ((p.start_ms as f32 / total).clamp(0., 1.), (p.ms as f32 / total).clamp(0.004, 1.));
                        h_flex()
                            .h(px(34.))
                            .gap_4()
                            .child(div().w(px(160.)).flex_none().text_sm().text_color(muted).child(p.name.clone()))
                            .child(
                                div().flex_1().h(px(12.)).rounded_sm().bg(t.muted).relative().child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .h_full()
                                        .left(relative(start))
                                        .w(relative(width.min(1. - start).max(0.004)))
                                        .rounded_sm()
                                        .bg(phase_color(&p.name)),
                                ),
                            )
                            .child(div().w(px(80.)).flex_none().text_sm().child(if p.ms < 1. {
                                format!("{:.2} ms", p.ms)
                            } else {
                                format!("{} ms", p.ms.round())
                            }))
                    }))
                    .child(
                        h_flex()
                            .mt_1p5()
                            .pt_2p5()
                            .justify_between()
                            .border_t_1()
                            .border_color(border)
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Total")
                            .child(format!("{} ms", r.duration_ms)),
                    )
                    .into_any_element()
            }
        };

        let script_error = result.and_then(|r| r.script_error.clone());
        let script = script_error.is_some();
        let under_notice = script || why.is_some();
        // The body starts 22 px under the tabs, as on the web: 16 px and the column's 6 px
        // gap. Under a script's notice it starts 12 px below that.
        v_flex()
            .id("response")
            .size_full()
            .pb(px(16.))
            .gap(px(6.))
            .overflow_y_scrollbar()
            .child(tabs)
            // The web's notice (ResponsePane.tsx): no fill, a 2 px warn bar on
            // the left, dim 12.5 px text, 12 px below.
            .children(script_error.map(|s| {
                div()
                    .mt(px(16.))
                    .when(dimmed, |d| d.opacity(OLD_ANSWER))
                    .py(px(2.))
                    .pl(px(10.))
                    .border_l_2()
                    .border_color(rgb(tok().warn))
                    .text_size(px(12.5))
                    .text_color(rgb(tok().dim))
                    .child(s)
            }))
            .children(why.map(|b| div().mt(px(if script { 6. } else { 16. })).child(b)))
            .child(
                div()
                    .w_full()
                    .pt(px(if under_notice { 6. } else { 16. }))
                    .when(dimmed, |d| d.opacity(OLD_ANSWER))
                    .child(content),
            )
            .into_any_element()
    }

    // ----- other pages -----

    /// A page that needs the organization's server, shown when signed out.
    fn render_needs_sign_in(&self, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        let what = match self.view {
            View::Apis => "Your organization's API catalog: versions, traffic and error rates.",
            View::Design => "Design APIs in OpenAPI with linting, change review and publishing.",
            View::Docs => "Documentation generated from your organization's APIs.",
            View::History => "Every request your team's server has sent for you.",
            View::Mocks => "Mock servers generated from your organization's API designs.",
            View::Environments => "Variables and encrypted secrets shared with your team.",
            View::Monitors => {
                "Collections run on a schedule, with an email when a test fails or a request errors."
            }
            View::Requests => "",
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(self.view.label()))
            .child(div().text_sm().text_color(t.muted_foreground).child(what))
            .child(
                Button::new("page-sign-in")
                    .primary()
                    .label("Sign in to your organization")
                    .on_click(cx.listener(|this, _, _, cx| this.open_sign_in(cx))),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(t.muted_foreground)
                    .child("Requests work without an account: open Requests to build and send them from this computer."),
            )
            .into_any_element()
    }
}

/// Where an organization's request lives, as the web's breadcrumb names it: the API or
/// collection, then the folder if there is one; "Scratch" when there is neither.
fn team_crumb(api: &str, folder: &str) -> String {
    match (api, folder) {
        ("", "") => "Scratch".to_string(),
        ("", one) | (one, "") => one.to_string(),
        (a, f) if a == f => a.to_string(),
        (a, f) => format!("{a}  /  {f}"),
    }
}

impl Render for RequaraApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Before anything draws: the focus look of the element that has the focus (#1047).
        style::sync_focus_ring(window, cx);
        // Team requests that finished loading get their inputs here, where a window is at hand.
        for (doc, api, folder) in std::mem::take(&mut self.pending_open) {
            let id = doc.id.clone();
            if !self.activate(&id) {
                self.editors
                    .push(Editor::new(Origin::Team, doc, api, folder, window, cx));
                self.active = self.editors.len() - 1;
            }
            if self.focus_url.as_deref() == Some(id.as_str()) {
                self.focus_url = None;
                if let Some(e) = self.editor() {
                    // As a click on the address: the input isn't drawn yet, so it
                    // must be told to show, or typing doesn't reach it.
                    e.url_focused.set(true);
                    let url = e.url.clone();
                    url.update(cx, |s, cx| {
                        // After a {{base_url}}/, ready for the path.
                        let end = s.text().offset_to_position(s.text().len());
                        s.set_cursor_position(end, window, cx);
                        s.focus(window, cx);
                    });
                }
            }
        }
        // Kept until a request is open to take it: a local request opens after the first frame.
        if !self.editors.is_empty()
            && let Some(r) = self.shot_resp.take()
        {
            // Screenshot mode: the reference's three tabs, List users in front. With no
            // team request open (a local one), the response goes to the active request.
            if self.editors.iter().any(|e| e.origin == Origin::Team) {
                self.editors.retain(|e| e.origin == Origin::Team);
            }
            self.active = 0;
            if let Some(e) = self.editors.first_mut() {
                e.result = Load::Ready(r);
                e.resp_tab = RespTab::Body;
            }
        }
        if self.active >= self.editors.len() {
            self.active = self.editors.len().saturating_sub(1);
        }
        if let Some(e) = self.editors.get_mut(self.active) {
            e.ensure_blank_rows(window, cx);
        }
        self.materialize_pages(window, cx);
        self.materialize_design(window, cx);
        self.after_fetch(window, cx);
        self.after_transfer(window, cx);
        self.after_import(window, cx);
        self.update_focus(window, cx);
        self.history_focus(window, cx);
        self.hold_for_return(cx);
        self.back_focus(window, cx);
        self.sign_in_focus_at_open(window, cx);
        self.sync_ask(window, cx);
        self.sync_setup(window, cx);
        #[cfg(feature = "screenshot")]
        if std::mem::take(&mut self.shot_editor) {
            self.shot_apply_editor(window, cx);
        }
        #[cfg(feature = "screenshot")]
        if let Some(d) = self.shot_dialog.take() {
            match d.as_str() {
                "search" => self.open_dialog(Dialog::Search, window, cx),
                "share" => {
                    self.open_dialog(Dialog::Share, window, cx);
                    self.shot_share_keys(window, cx);
                }
                "code" => self.open_dialog(Dialog::Code, window, cx),
                "cookies" => self.open_dialog(Dialog::Cookies, window, cx),
                "preferences" => self.open_dialog(Dialog::Preferences, window, cx),
                "preferences-focus-theme" => {
                    self.open_dialog(Dialog::Preferences, window, cx);
                    window.focus(&self.updater.theme_focus[1].clone(), cx);
                    if let Ok(k) = Keystroke::parse("f13") {
                        window.dispatch_keystroke(k, cx);
                    }
                }
                "preferences-focus-zoom" => {
                    self.open_dialog(Dialog::Preferences, window, cx);
                    window.focus(&self.updater.zoom_focus[1].clone(), cx);
                    if let Ok(k) = Keystroke::parse("f13") {
                        window.dispatch_keystroke(k, cx);
                    }
                }
                "new" => self.menu = Some(Menu::NewItem),
                // The APIs page dialogs (#485): empty, the Create an API one
                // with its name left out and sent, and Import OpenAPI with a URL.
                "new-api" => self.open_new_api(window, cx),
                "new-api-error" => {
                    self.open_new_api(window, cx);
                    self.submit_new_api(cx);
                }
                "import-api" => self.open_import_api(window, cx),
                d if d.starts_with("mock-") => self.shot_mock(d, window, cx),
                "import-api-url" => {
                    self.open_import_api(window, cx);
                    self.shot_import_url(window, cx);
                }
                d if d.starts_with("local-menu:") || d.starts_with("local-name:") => {
                    self.shot_local(d, window, cx)
                }
                "import" | "import-curl" | "import-file" | "import-error" => {
                    self.shot_import(&d, window, cx)
                }
                // Duplicate on a request with an unsaved edit (#583).
                "duplicate-edited" => {
                    let first = self.ws.requests().next().map(|r| r.id.clone());
                    if let Some(id) = first {
                        self.open_local(&id, window, cx);
                        if let Some(e) = self.editors.iter().find(|e| e.id == id) {
                            let url = e.url.clone();
                            url.update(cx, |s, cx| {
                                s.set_value("https://api.github.com/octocat", window, cx)
                            });
                        }
                        self.duplicate_local(&id, window, cx);
                    }
                }
                // The red close button with an edited team tab (#568): once the
                // tab from REQUARA_SHOT_OPEN has loaded, edit its URL and close.
                "close-window" => {
                    match self.editors.iter().position(|e| e.origin == Origin::Team) {
                        Some(i) => {
                            let url = self.editors[i].url.clone();
                            url.update(cx, |s, cx| {
                                let v = format!("{}?edited=1", s.value());
                                s.set_value(v, window, cx)
                            });
                            // What `on_close_request` runs (it can't from in here:
                            // this view is already being updated).
                            self.quit(cx);
                        }
                        // Not loaded yet: try again on the next frame.
                        None => self.shot_dialog = Some(d),
                    }
                }
                "collection-menu" => self.transfer.menu = Some("c1".into()),
                // The request's ⋯ menu with two examples listed (#1041), kept in memory only.
                "request-menu" => {
                    if let Some(id) = self.editor().map(|e| e.id.clone()) {
                        let ex = |id: &str, name: &str, status| api::Example {
                            id: id.into(),
                            name: name.into(),
                            status,
                            headers: vec![],
                            body: "{}".into(),
                        };
                        let list = vec![ex("x1", "201 Created", 201), ex("x2", "Not found", 404)];
                        self.extras.examples.insert(id, Load::Ready(list));
                    }
                    self.menu = Some(Menu::Request);
                }
                // The Save as example dialog for the request in front (#1041).
                "name-example-local" => {
                    self.ask_example_name(window, cx);
                }
                "workspace" => self.menu = Some(Menu::Workspace),
                // The switcher and its "This computer" row with the keyboard focus ring.
                "workspace-focus" | "workspace-focus-row" => {
                    let h = if d == "workspace-focus" {
                        self.ws_focus.clone()
                    } else {
                        self.menu = Some(Menu::Workspace);
                        self.ws_local_focus.clone()
                    };
                    window.focus(&h, cx);
                    // After this update, once the menu is drawn: a key press no
                    // binding uses puts the window in keyboard mode, as Tab would,
                    // so the focus ring shows.
                    if let Ok(k) = Keystroke::parse("f13") {
                        window.defer(cx, move |window, cx| {
                            window.dispatch_keystroke(k, cx);
                        });
                    }
                }
                // The long workspace menu, scrolled to its last row.
                "workspace-end" => {
                    self.menu = Some(Menu::Workspace);
                    self.shot_menu_end = true;
                }
                "env" => self.menu = Some(Menu::Env),
                "theme" => self.menu = Some(Menu::Theme),
                "account" => self.menu = Some(Menu::Account),
                "more" => self.menu = Some(Menu::More),
                "request-more" => self.menu = Some(Menu::Request),
                "auth-type" => self.menu = Some(Menu::AuthType),
                // The OAuth grant-type menu. It drops from the select the Auth
                // pane shows when the four grants don't fit one row, as at
                // REQUARA_SHOT_ZOOM=130 in the default window.
                "grant-type" => self.menu = Some(Menu::GrantType),
                "design-method" => self.design.open_method_menu(),
                // The "New workspace" dialog; "new-workspace:<name>" types a name,
                // "new-workspace-error:<name>" also shows the server refusing it.
                d if d.starts_with("new-workspace") => self.shot_new_workspace(d, window, cx),
                other => self.shot_extra_dialog(other, window, cx),
            }
        }
        // On every frame: the workspaces arrive after the menu has opened.
        #[cfg(feature = "screenshot")]
        if self.shot_menu_end {
            self.ws_scroll.scroll_to_bottom();
        }
        #[cfg(feature = "screenshot")]
        if self.shot_send.is_some() && self.editor().map(|e| &e.id) == self.shot_send.as_ref() {
            self.shot_send = None;
            self.shot_send_now(window, cx);
        }
        if std::mem::take(&mut self.reload_org) {
            self.load_organization(cx);
            self.load_page(self.view, cx);
        }
        // The component library re-applies its own theme (first frame, system
        // light/dark changes); keep the web app's colours on top of it.
        if !brand_applied(cx) {
            style::apply_brand(cx);
        }
        if self.view == View::Requests
            && let Some(id) = self.editor().map(|e| e.id.clone())
            && !self.extras.examples.contains_key(&id)
        {
            self.extras.examples.insert(id.clone(), Load::Loading);
            self.load_examples(id, cx);
        }

        let signed_in = self.client.is_some();
        let page: AnyElement = match self.view {
            View::Requests => self.render_requests(window, cx),
            // Environments work on this computer too.
            View::Environments => self.render_environments(cx),
            // So does History: signed out, it lists the sends from this computer.
            View::History => self.render_history(window, cx),
            View::Apis => self.render_apis(cx),
            // Mock servers run on this computer too: signed out, the page shows the
            // empty lists, as the web does (#922).
            View::Mocks => self.render_mocks(cx),
            _ if !signed_in => self.render_needs_sign_in(cx),
            View::Monitors => self.render_monitors(cx),
            View::Design => self.render_design(cx),
            View::Docs => self.render_docs(cx),
        };
        let (brand, right, account) = self.render_header(window, cx);
        let banner = self.render_banner(cx);
        let sidebar_body = self.render_sidebar(cx);
        let sign_in = self.render_sign_in(cx);
        let publish = self.render_publish_panel(cx);
        let source = self.render_source_panel(cx);
        let console = self.render_console(window, cx);
        let dialog = self.render_dialog(window, cx);
        let panel = publish.is_some() || source.is_some();
        self.sync_dialog_focus(panel, dialog.is_some(), window, cx);
        let toast = self.render_toast(cx);
        let update_row = self.render_update_row(cx);
        let ask_docked = self.render_ask_docked(window, cx);
        let ask_drawer = self.render_ask_drawer(window, cx);
        let p = pal(cx);
        let search_btn = icon_btn("search-open", IconName::Search, 28., &p).on_click(
            cx.listener(|this, _, window, cx| this.open_dialog(Dialog::Search, window, cx)),
        );
        let open_tabs = if self.view == View::Requests {
            self.render_open_tabs(cx)
        } else {
            div().into_any_element()
        };
        // The sidebar runs the full height: brand and search at its top.
        let sidebar = v_flex()
            .w(px(tokens::size::SIDEBAR))
            .h_full()
            .flex_none()
            .bg(p.frame)
            .child(
                h_flex()
                    .h(px(56.))
                    .flex_none()
                    .pl(px(16.))
                    .pr(px(16.))
                    .items_center()
                    .gap(px(3.))
                    .child(brand)
                    .child(search_btn),
            )
            // A flex column, so the sidebar body is bounded and its tree scrolls
            // (a block wrapper let `h_full` grow to the tree's height).
            .child(v_flex().flex_1().min_h_0().child(sidebar_body))
            // The foot: the update row when there is one, then the user row
            // (avatar and the account menu).
            // As on the web: the sidebar's 10 px sides and 8 px foot, the divider inset
            // with them, padding 10/4/4/6 under it, rows 6 apart.
            .child(
                div().flex_none().px(px(10.)).pb(px(8.)).child(
                    v_flex()
                        .mt(px(8.))
                        .pt(px(10.))
                        .pr(px(4.))
                        .pb(px(4.))
                        .pl(px(6.))
                        .gap(px(6.))
                        .border_t_1()
                        .border_color(p.line)
                        .children(update_row)
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .items_center()
                                .child(
                                    // The web's .rq-userbtn: padding 6, avatar and name 8 apart.
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .p(px(6.))
                                        .gap(px(8.))
                                        .items_center()
                                        .child(account)
                                        // Signed out, as on the web: the name and where things are kept.
                                        .when(self.client.is_none(), |d| {
                                            d.child(
                                                v_flex()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_size(px(13.))
                                                            .line_height(px(19.5))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(p.text)
                                                            .child("Not signed in"),
                                                    )
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_size(px(11.))
                                                            .line_height(px(16.5))
                                                            .text_color(p.mute)
                                                            .child("Kept on this computer"),
                                                    ),
                                            )
                                        }),
                                )
                                .child(
                                    icon_btn("user-settings", IconName::SlidersHorizontal, 28., &p)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_menu(Menu::Account, cx)
                                        })),
                                ),
                        )
                        .when(self.client.is_none() && !self.shot_ref, |d| {
                            d.child(
                                btn("sidebar-sign-in", Btn::Secondary, false, &p)
                                    .mr(px(2.))
                                    // The web's size="sm" button: 24px, 12px text, radius 6.
                                    .h(px(24.))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .text_size(px(12.))
                                    .child("Sign in")
                                    .on_click(cx.listener(|this, _, _, cx| this.open_sign_in(cx))),
                            )
                        }),
                ),
            );
        // The chrome row: open-request tabs, then the right cluster.
        // Design: the pills sit 14px from the top, the canvas 6px below them.
        let chrome = h_flex()
            .h(px(49.))
            .pt(px(8.))
            .flex_none()
            .pl(px(10.))
            .pr(px(10.))
            .gap(px(8.))
            .items_center()
            .child(div().flex_1().min_w_0().h_full().child(open_tabs))
            .child(right);
        v_flex()
            .relative()
            .size_full()
            .bg(p.frame)
            .text_color(p.text)
            .font_family(SANS)
            .text_size(fs())
            .on_action(cx.listener(|this, _: &FocusFilter, window, cx| {
                if this.page_covered() || this.ask_drawer_focused(window, cx) {
                    return;
                }
                this.filter_open = true;
                this.filter.update(cx, |s, cx| s.focus(window, cx));
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SaveRequest, _, cx| {
                // Nothing is saved (or marked saved) while the data folder is closed.
                if this.view == View::Requests && !crate::writes::closed() {
                    this.save_active(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SendRequest, _, cx| {
                if this.view == View::Requests {
                    this.send_active(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CancelSend, _, cx| {
                if this.view == View::Requests {
                    this.cancel_active(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleConsole, _, cx| {
                this.console.toggle();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpenSearch, window, cx| {
                this.open_dialog(Dialog::Search, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleAsk, window, cx| this.toggle_ask(window, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                this.open_preferences(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CheckForUpdates, window, cx| {
                this.open_updates(window, cx);
            }))
            // Before an open menu hears that the press is outside it.
            .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                this.menu_left = None;
                this.design.press();
            }))
            // Dragging the console's top edge resizes it.
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, cx| {
                if this.console.dragging {
                    let height = window.viewport_size().height;
                    this.console.drag_to(e.position.y.into(), height.into());
                    cx.notify();
                }
                // Dragging the JWT payload's grip makes the box taller or shorter.
                let y = f32::from(e.position.y);
                if let Some(ed) = this.editors.get_mut(this.active)
                    && let Some((start, h)) = ed.payload_drag
                {
                    ed.payload_h = (h + (y - start) / style::zoom()).clamp(60., 600.);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.console.dragging {
                        this.console.dragging = false;
                        cx.notify();
                    }
                    for e in &mut this.editors {
                        e.payload_drag = None;
                    }
                }),
            )
            .child(Self::ask_press_watch(cx))
            .children(banner)
            .child(
                // The sidebar runs the full height; the chrome row and the inset card sit beside it.
                h_flex().flex_1().min_h_0().child(sidebar).child(
                    v_flex().flex_1().h_full().min_w_0().child(chrome).child(
                        h_flex()
                            .flex_1()
                            .min_h_0()
                            .items_stretch()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .relative()
                                    .mx(px(tokens::size::CANVAS_INSET))
                                    .mb(px(tokens::size::CANVAS_INSET))
                                    .rounded(px(12.))
                                    // The web's ring is drawn outside the card, over the frame
                                    // (--rq-shadow-card), and the content starts 1 px lower.
                                    .border_1()
                                    .border_color(p.frame.blend(p.hairline))
                                    .pt(px(1.))
                                    .bg(p.canvas)
                                    .overflow_hidden()
                                    .flex()
                                    .flex_col()
                                    .child(div().flex_1().min_h_0().child(page))
                                    // The console docks at the foot of the card. Its bottom
                                    // bar stays when the console is closed (#771, as the web #767).
                                    .child(console),
                            )
                            .children(ask_docked),
                    ),
                ),
            )
            .children(ask_drawer)
            .children(publish)
            .children(source)
            .children(sign_in)
            .children(dialog)
            .children(toast)
    }
}

// ----- small pieces -----

fn dot(color: Hsla, size: f32) -> Div {
    div()
        .w(px(size))
        .h(px(size))
        .flex_none()
        .rounded_full()
        .bg(color)
}

fn note(text: impl Into<SharedString>, color: Hsla) -> Div {
    v_flex()
        .p_2()
        .child(div().text_sm().text_color(color).child(text.into()))
}

fn status<T>(state: &Load<T>, loading: &str, muted: Hsla, danger: Hsla) -> Div {
    match state {
        Load::Failed(e) => note(e.clone(), danger),
        _ => note(loading.to_string(), muted),
    }
}

fn error_box(title: &str, detail: &str, danger: Hsla) -> Div {
    v_flex()
        .p_3()
        .gap_1()
        .rounded_lg()
        .border_1()
        .border_color(danger.opacity(0.4))
        .bg(danger.opacity(0.08))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(title.to_string()),
        )
        .child(div().text_sm().child(detail.to_string()))
}

/// The status as a dot and coloured text, like the web's `StatusTag`.
fn status_tag(status: i64, text: &str) -> impl IntoElement {
    status_label(status, text, &Pal::current())
}

fn phase_color(name: &str) -> Hsla {
    match name {
        // Violet is retired from the request screen (decision section 9).
        "Socket wait" => rgb(tok().syn_punct),
        "DNS lookup" => rgb(tok().m_patch),
        "TCP connect" => rgb(tok().m_post),
        "TLS handshake" => rgb(tok().accent_text),
        "Request sent" => rgb(tok().accent),
        "Waiting (TTFB)" => rgb(tok().ok),
        _ => rgb(tok().accent),
    }
    .into()
}

fn bytes(n: i64) -> String {
    let n = n as f64;
    if n < 1024. {
        format!("{n} B")
    } else if n < 1024. * 1024. {
        format!("{:.1} KB", n / 1024.)
    } else {
        format!("{:.1} MB", n / 1024. / 1024.)
    }
}

fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|p| p.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

/// "#52C41A" → a colour.
fn parse_hex(s: &str) -> Option<Hsla> {
    let h = s.strip_prefix('#')?;
    (h.len() == 6)
        .then(|| u32::from_str_radix(h, 16).ok())
        .flatten()
        .map(|v| rgb(v).into())
}

/// The response body as the design's code view: a 30px gutter of line
/// numbers, mono 12.5px on 20px lines, JSON pretty-printed and coloured
/// (keys, strings, numbers, and punctuation in the punct grey).
fn code_view(body: &str, p: &Pal) -> Div {
    let pretty = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok());
    let is_json = pretty.is_some();
    let text = pretty.unwrap_or_else(|| body.to_string());
    let t = tok();
    let (key, string, number): (Hsla, Hsla, Hsla) = (
        rgb(t.syn_key).into(),
        rgb(t.syn_string).into(),
        rgb(t.syn_number).into(),
    );
    v_flex()
        .font_family(MONO)
        .text_size(px(12.5))
        .line_height(px(20.))
        .children(text.lines().enumerate().map(|(n, line)| {
            // JSON indents 16px a level, as in the design, not two spaces.
            let (indent, line) = if is_json {
                let body = line.trim_start_matches(' ');
                ((line.len() - body.len()) as f32 / 2. * 16., body)
            } else {
                (0., line)
            };
            let styled = if is_json {
                json_line(line, key, string, number, p.punct)
            } else {
                StyledText::new(line.to_string())
            };
            h_flex()
                .whitespace_nowrap()
                .child(
                    div()
                        .w(px(30.))
                        .flex_none()
                        .text_color(p.lnum)
                        .child((n + 1).to_string()),
                )
                .child(div().w(px(indent)).flex_none())
                .child(styled)
        }))
}

/// Colours one line of pretty-printed JSON.
fn json_line(line: &str, key: Hsla, string: Hsla, number: Hsla, punct: Hsla) -> StyledText {
    let color = |c: Hsla| HighlightStyle {
        color: Some(c),
        ..Default::default()
    };
    let b = line.as_bytes();
    let mut hl: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' => {
                let start = i;
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(b.len());
                let is_key = line[i..].trim_start().starts_with(':');
                hl.push((start..i, color(if is_key { key } else { string })));
            }
            b'{' | b'}' | b'[' | b']' | b',' | b':' => {
                hl.push((i..i + 1, color(punct)));
                i += 1;
            }
            b' ' => i += 1,
            _ => {
                let start = i;
                while i < b.len() && !matches!(b[i], b',' | b' ' | b']' | b'}') {
                    i += 1;
                }
                hl.push((start..i, color(number)));
            }
        }
    }
    StyledText::new(line.to_string()).with_highlights(hl)
}

/// View logic, run in GPUI's headless test app: no real window opens, the
/// settings and requests folder is a temporary one and the keychain is off
/// (see `settings::config_dir` and `auth::entry`).
#[cfg(test)]
mod tests {
    use super::{
        Load, Origin, RequaraApp, ThemePref, View, apply_theme, bind_keys, cancelled_text,
        is_current_send, load_fonts,
    };

    #[test]
    fn the_cancelled_line_gives_the_time_to_cancel_rounded_down() {
        use std::time::Duration;
        assert_eq!(
            cancelled_text(Duration::from_millis(400)),
            "Cancelled after 0.4 s."
        );
        assert_eq!(
            cancelled_text(Duration::from_millis(2000)),
            "Cancelled after 2.0 s."
        );
        assert_eq!(
            cancelled_text(Duration::from_millis(3249)),
            "Cancelled after 3.2 s."
        );
        assert_eq!(cancelled_text(Duration::ZERO), "Cancelled after 0.0 s.");
    }

    #[test]
    fn the_sending_line_counts_from_one_second_like_the_web() {
        use std::time::Duration;
        let text = |ms| super::sending_text(Duration::from_millis(ms));
        assert_eq!(text(0), "Sending…");
        assert_eq!(text(999), "Sending…");
        assert_eq!(text(1000), "Sending… 1.0 s");
        assert_eq!(text(3249), "Sending… 3.2 s");
    }

    #[test]
    fn an_answer_is_shown_only_for_the_send_still_awaited() {
        // The awaited send, still loading: shown.
        assert!(is_current_send(3, 3, true));
        // Cancelled (the sequence moved on) or the answer already in: dropped.
        assert!(!is_current_send(4, 3, true));
        assert!(!is_current_send(3, 3, false));
    }

    #[test]
    fn the_sign_in_state_line_says_where_sign_in_stands() {
        use super::sign_in_state as state;
        // Not signed in: the panel's step, or why it failed.
        assert_eq!(state(false, None, "closed", None), "closed");
        assert_eq!(state(false, None, "waiting", None), "waiting");
        assert_eq!(
            state(false, None, "server", Some("keychain is off")),
            "failed keychain is off"
        );
        // Signed in: nothing until the server answered for the account.
        assert_eq!(state(true, None, "closed", None), "loading");
        assert_eq!(
            state(true, Some(Ok("alex@fieldline.example")), "closed", None),
            "signed-in alex@fieldline.example"
        );
        assert_eq!(
            state(true, Some(Err("HTTP 500")), "closed", None),
            "failed HTTP 500"
        );
        // Always one line.
        assert_eq!(
            state(false, None, "server", Some("line one\r\n  line two\n")),
            "failed line one line two"
        );
        // An account from an earlier session doesn't count once signed out.
        assert_eq!(
            state(false, Some(Ok("alex@fieldline.example")), "server", None),
            "server"
        );
    }
    use super::SignIn;
    use crate::api::Client;
    use crate::local::{Auth, Kv, RequestDoc};
    use crate::testutil::{Reply, TestServer};
    use crate::workspace::Workspace as LocalWorkspace;
    use gpui_kit::component::input::InputState;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        self as gpui, AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext,
        WindowOptions,
    };

    fn kv(k: &str, v: &str) -> Kv {
        Kv {
            key: k.into(),
            value: v.into(),
            enabled: true,
            ..Default::default()
        }
    }

    /// Starts the app as `main` does, with `saved` as this computer's requests.
    pub(super) fn open(
        saved: Vec<RequestDoc>,
        cx: &mut TestAppContext,
    ) -> (Entity<RequaraApp>, VisualTestContext) {
        if !saved.is_empty() {
            let mut ws = LocalWorkspace::default();
            for doc in saved {
                ws.put_request(doc);
            }
            ws.save().unwrap();
        }
        let (window, app) = cx.update(|cx| {
            gpui_kit::init(cx);
            load_fonts(cx);
            apply_theme(ThemePref::Dark, None, cx);
            bind_keys(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| RequaraApp::new(window, cx))
            })
            .unwrap()
        });
        let mut cx = VisualTestContext::from_window(window, cx);
        frame(&mut cx);
        (app, cx)
    }

    /// The requests saved on this computer, in order.
    fn saved_requests() -> Vec<RequestDoc> {
        LocalWorkspace::load().requests().cloned().collect()
    }

    /// Lets finished work land and draws a frame, as the window would.
    pub(super) fn frame(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
    }

    pub(super) fn set(input: &Entity<InputState>, text: &str, cx: &mut VisualTestContext) {
        let input = input.clone();
        cx.update(|window, cx| input.update(cx, |s, cx| s.set_value(text.to_string(), window, cx)));
    }

    /// The request the active tab would save or send now.
    pub(super) fn draft(app: &Entity<RequaraApp>, cx: &mut VisualTestContext) -> RequestDoc {
        app.update(cx, |app, cx| app.editor().unwrap().to_doc(cx))
    }

    pub(super) fn dirty(app: &Entity<RequaraApp>, cx: &mut VisualTestContext) -> bool {
        app.update(cx, |app, cx| app.editor().unwrap().is_dirty(cx))
    }

    /// The progress of a send (design/interaction.md section 6): nothing for 150 ms, then
    /// the bars; with an earlier answer, that one stays and there are no bars.
    #[gpui::test]
    fn a_send_shows_the_bars_after_150_ms_unless_there_is_an_earlier_answer(
        cx: &mut TestAppContext,
    ) {
        let (app, mut cx) = open(vec![users()], cx);
        let sent = |ms: u64, previous: Load<super::Resp>, cx: &mut VisualTestContext| {
            app.update(cx, |app, cx| {
                let e = &mut app.editors[0];
                e.result = Load::Loading;
                e.previous = previous;
                e.sent_at =
                    std::time::Instant::now().checked_sub(std::time::Duration::from_millis(ms));
                cx.notify();
            });
            frame(cx);
            cx.debug_bounds("response-skeleton").is_some()
        };
        assert!(sent(200, Load::Idle, &mut cx), "bars once it takes long");
        assert!(
            !sent(200, Load::Failed("no".into()), &mut cx),
            "the old one"
        );
        // Just sent. The time is in the future, so a slow machine can't reach the 150 ms.
        app.update(&mut cx, |app, cx| {
            let e = &mut app.editors[0];
            e.previous = Load::Idle;
            e.sent_at = Some(std::time::Instant::now() + std::time::Duration::from_secs(3600));
            cx.notify();
        });
        frame(&mut cx);
        assert!(
            cx.debug_bounds("response-skeleton").is_none(),
            "nothing in the first 150 ms"
        );
    }

    /// #1043: the response tab row gives way first, down to 96 px, before the status is cut;
    /// then the status cuts down to 72 px.
    #[gpui::test]
    fn the_response_tabs_give_way_before_the_status_is_cut(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        app.update(&mut cx, |app, cx| {
            let mut r = super::Resp::from(crate::local::LocalResponse {
                status: 201,
                status_text: "Created".into(),
                duration_ms: 173,
                size_bytes: 267,
                headers: (0..8).map(|i| (format!("x-h{i}"), "v".into())).collect(),
                body: "{}".into(),
            });
            r.tests = serde_json::from_value(serde_json::json!([
                {"name": "a", "pass": true, "ms": 1.0},
                {"name": "b", "pass": true, "ms": 1.0},
                {"name": "c", "pass": true, "ms": 1.0},
                {"name": "d", "pass": true, "ms": 1.0}
            ]))
            .unwrap();
            app.editors[0].result = Load::Ready(r);
            cx.notify();
        });
        let at = |w: f32, cx: &mut VisualTestContext| {
            cx.simulate_resize(gpui::size(gpui::px(w), gpui::px(900.)));
            frame(cx);
            let status = cx.debug_bounds("resp-status").expect("status drawn");
            let strip = cx.debug_bounds("resp-tabs-strip").expect("tabs drawn");
            (f32::from(status.size.width), f32::from(strip.size.width))
        };
        let (whole, _) = at(3000., &mut cx);
        let (status, strip) = at(1440., &mut cx);
        assert!(
            (status - whole).abs() < 0.5,
            "201 Created whole at 1440: {status} of {whole}"
        );
        assert!(strip >= 95.5, "tab row {strip}");
        let (status, strip) = at(super::MIN_WINDOW_W, &mut cx);
        assert!(strip >= 95.5, "tab row keeps 96 px: {strip}");
        assert!(status >= 71.5, "status keeps 72 px: {status}");
        // #1112: at the smallest window the status is under the tabs, never over them.
        let pane = cx.debug_bounds("resp-status").unwrap();
        let tabs = cx.debug_bounds("resp-tabs-strip").unwrap();
        assert!(pane.top() >= tabs.bottom(), "{pane:?} under {tabs:?}");
        for w in [1024., 1100., 1200., 1300., 1440.] {
            at(w, &mut cx);
            let status = cx.debug_bounds("resp-status").unwrap();
            let tabs = cx.debug_bounds("resp-tabs-strip").unwrap();
            assert!(
                !status.intersects(&tabs),
                "at {w}: {status:?} over {tabs:?}"
            );
        }
    }

    /// #1041: a request on this computer saves its response as an example, lists it in the
    /// request menu and deletes it, all in the local workspace.
    #[gpui::test]
    fn a_local_request_saves_lists_and_deletes_examples(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        app.update(&mut cx, |app, cx| {
            app.editors[0].result = Load::Ready(super::Resp::from(crate::local::LocalResponse {
                status: 201,
                status_text: "Created".into(),
                duration_ms: 1,
                size_bytes: 2,
                headers: vec![("content-type".into(), "application/json".into())],
                body: "{}".into(),
            }));
            cx.notify();
        });
        frame(&mut cx);
        cx.update(|window, cx| app.update(cx, |app, cx| app.ask_example_name(window, cx)));
        app.update(&mut cx, |app, cx| {
            let id = app.editors[0].id.clone();
            assert_eq!(app.extras.naming_example.as_deref(), Some(id.as_str()));
            app.save_example(cx);
            let list = app.ws.examples(&id);
            assert_eq!(list.len(), 1);
            assert_eq!(
                (list[0].name.as_str(), list[0].status),
                ("201 Created", 201)
            );
            let shown = app
                .extras
                .examples
                .get(&id)
                .and_then(|l| l.ready())
                .cloned();
            assert_eq!(shown.map(|l| l.len()), Some(1), "listed for the menu");
            app.ws_edit(cx, |w| {
                w.delete_request(&id);
                Ok(())
            });
            assert!(app.ws.examples(&id).is_empty(), "gone with its request");
        });
    }

    /// The redraws of a send in flight stop with an answer, a cancel or a newer send.
    #[gpui::test]
    fn a_send_redraws_until_it_is_no_longer_awaited(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        let redraws = std::rc::Rc::new(std::cell::Cell::new(0));
        let seen = redraws.clone();
        let _watch = cx.update(|_, cx| cx.observe(&app, move |_, _| seen.set(seen.get() + 1)));
        // How often the app redraws in one second of test time.
        let second = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            redraws.set(0);
            for _ in 0..20 {
                cx.executor()
                    .advance_clock(std::time::Duration::from_millis(50));
                cx.run_until_parked();
            }
            redraws.get()
        };
        let idle = second(&mut cx);
        let start = |cx: &mut VisualTestContext| {
            app.update(cx, |app, cx| {
                let e = &mut app.editors[0];
                e.result = Load::Loading;
                e.sent_at = Some(std::time::Instant::now());
                e.send_seq += 1;
                let (id, seq) = (e.id.clone(), e.send_seq);
                RequaraApp::redraw_while_sending(id, seq, cx);
            });
        };

        start(&mut cx);
        let sending = second(&mut cx);
        assert!(sending >= idle + 7, "{sending} redraws, {idle} when idle");

        // An answer.
        app.update(&mut cx, |app, _| app.editors[0].result = Load::Idle);
        second(&mut cx);
        assert_eq!(second(&mut cx), idle, "after an answer");

        // Cancel.
        start(&mut cx);
        second(&mut cx);
        app.update(&mut cx, |app, cx| app.cancel_active(cx));
        second(&mut cx);
        assert_eq!(second(&mut cx), idle, "after a cancel");

        // A newer send: only its own redraws go on.
        start(&mut cx);
        second(&mut cx);
        start(&mut cx);
        second(&mut cx);
        let one = second(&mut cx);
        assert!(one <= sending + 2, "{one} redraws, {sending} with one send");
    }

    /// The title row's "…" opens from the keyboard, its rows are reached with Tab, and
    /// Escape closes it with the focus back on the button.
    #[gpui::test]
    fn the_request_menu_works_from_the_keyboard(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        cx.update(|window, cx| {
            let focus = app.read(cx).request_focus.clone();
            window.focus(&focus, cx);
        });
        frame(&mut cx);
        // A key press is a click on its release; simulate_keystrokes sends only the key down.
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert!(app.menu == Some(super::Menu::Request))
        });
        let on_first = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| app.read(cx).request_first.is_focused(window))
        };
        assert!(on_first(&mut cx), "the first row has the focus");
        cx.simulate_keystrokes("tab");
        frame(&mut cx);
        assert!(!on_first(&mut cx), "Tab moves on from it");
        cx.simulate_keystrokes("shift-tab");
        frame(&mut cx);
        assert!(on_first(&mut cx), "and Shift+Tab back");
        cx.simulate_keystrokes("escape");
        frame(&mut cx);
        app.update(&mut cx, |app, _| assert!(app.menu.is_none()));
        let button = cx.update(|window, cx| app.read(cx).request_focus.is_focused(window));
        assert!(button, "Escape returns the focus to the button");
    }

    /// Import gives its text box the focus each time it opens, not only the first.
    #[gpui::test]
    fn import_can_be_typed_into_every_time_it_opens(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        for text in ["first", "second"] {
            cx.update(|window, cx| app.update(cx, |app, cx| app.open_import(None, window, cx)));
            frame(&mut cx);
            cx.simulate_input(text);
            frame(&mut cx);
            assert_eq!(app.read_with(&cx, |app, cx| app.import_text(cx)), text);
            cx.simulate_keystrokes("escape");
            frame(&mut cx);
            assert!(app.read_with(&cx, |app, _| app.dialog.is_none()), "{text}");
        }
    }

    /// "/" and the Ask shortcut don't reach the page behind a dialog that has a state of its own.
    #[gpui::test]
    fn shortcuts_stay_out_of_the_page_behind_a_dialog(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.ask.mine.introduced = true;
                app.ask_workspace_name(window, cx);
            })
        });
        frame(&mut cx);
        // "/" is typed in a text box, so the focus is on the dialog itself.
        cx.update(|window, cx| {
            let hold = app.read(cx).dialog_hold.focus.clone();
            window.focus(&hold, cx);
        });
        frame(&mut cx);
        // The app hears both from there.
        for action in [&super::FocusFilter as &dyn gpui::Action, &super::ToggleAsk] {
            assert!(cx.update(|window, cx| window.is_action_available(action, cx)));
        }
        cx.simulate_keystrokes("/");
        cx.dispatch_action(super::ToggleAsk);
        app.read_with(&cx, |app, _| {
            assert!(app.extras.new_ws.is_some());
            assert!(!app.filter_open);
            assert!(!app.ask.open);
        });
    }

    /// Escape and a click elsewhere close an open menu, wherever the focus is. A click on the
    /// menu's own button closes it too, and doesn't open it again.
    #[gpui::test]
    fn a_menu_closes_on_escape_and_on_a_click_outside(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        let show = |cx: &mut VisualTestContext| {
            app.update(cx, |app, cx| {
                app.menu = Some(super::Menu::More);
                cx.notify();
            });
            frame(cx);
        };
        show(&mut cx);
        cx.simulate_keystrokes("escape");
        app.update(&mut cx, |app, _| assert!(app.menu.is_none(), "Escape"));

        show(&mut cx);
        let empty = gpui::point(gpui::px(700.), gpui::px(600.));
        cx.simulate_click(empty, gpui::Modifiers::default());
        app.update(&mut cx, |app, cx| {
            assert!(app.menu.is_none(), "a click outside");
            // What a press on the menu's button does: outside the menu, then the button's click.
            app.menu_left = Some(super::Menu::More);
            app.toggle_menu(super::Menu::More, cx);
            assert!(app.menu.is_none(), "its own button");
            app.toggle_menu(super::Menu::More, cx);
            assert!(app.menu == Some(super::Menu::More), "and opens it again");
        });
    }

    /// The body editor is as tall as the pane leaves room for, and never under 200 px.
    #[gpui::test]
    fn the_body_editor_fills_the_pane(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        app.update(&mut cx, |app, cx| {
            app.editors[0].tab = super::ConfigTab::Body;
            app.editors[0].body_mode = "json".into();
            cx.notify();
        });
        for (window, least) in [(1000., 500.), (420., 199.)] {
            cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(window)));
            frame(&mut cx);
            frame(&mut cx);
            let h = cx
                .debug_bounds("body-editor")
                .expect("it is drawn")
                .size
                .height;
            assert!(h > gpui::px(least), "{h:?} in a window of {window}");
        }
    }

    /// Dragging a Network textarea's grip down makes it taller, as the browser's grip
    /// does on the web; the other two keep their height.
    #[gpui::test]
    fn the_network_fields_resize_from_their_grip(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        app.update(&mut cx, |app, cx| {
            app.editors[0].tab = super::ConfigTab::Settings;
            cx.notify();
        });
        cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(2000.)));
        frame(&mut cx);
        frame(&mut cx);
        let grip = cx.debug_bounds("pem-resize-1").expect("the grip is drawn");
        let at = grip.center();
        let left = gpui::MouseButton::Left;
        let none = gpui::Modifiers::default();
        cx.simulate_mouse_down(at, left, none);
        for dy in [10., 40., 80.] {
            cx.simulate_mouse_move(at + gpui::point(gpui::px(0.), gpui::px(dy)), left, none);
        }
        cx.simulate_mouse_up(at + gpui::point(gpui::px(0.), gpui::px(80.)), left, none);
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            let h = app.editors[0].pem_h;
            assert!(h[1] > super::PEM_H + 60., "{h:?}");
            assert_eq!((h[0], h[2]), (super::PEM_H, super::PEM_H));
        });
    }

    /// In the smallest window the switches of the Settings tab stay inside the pane.
    #[gpui::test]
    fn the_settings_switches_stay_in_a_narrow_pane(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        app.update(&mut cx, |app, cx| {
            app.editors[0].tab = super::ConfigTab::Settings;
            cx.notify();
        });
        cx.simulate_resize(gpui::size(gpui::px(super::MIN_WINDOW_W), gpui::px(900.)));
        frame(&mut cx);
        frame(&mut cx);
        let panel = cx.debug_bounds("settings-panel").expect("panel is drawn");
        for id in [
            "setting:Follow redirects",
            "setting:Verify SSL certificates",
            "setting:Encode URL automatically",
        ] {
            let s = cx.debug_bounds(id).expect("switch is drawn");
            assert!(
                (f32::from(s.right()) - f32::from(panel.right())).abs() < 0.5,
                "{id}: {s:?} not at the edge of {panel:?}"
            );
        }
    }

    #[gpui::test]
    fn a_click_on_the_url_edits_it_again_after_it_lost_focus(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let id = app.ws.requests().next().unwrap().id.clone();
                app.open_local(&id, window, cx);
            })
        });
        frame(&mut cx);
        // Not focused: the coloured view is drawn, not the input.
        app.update(&mut cx, |app, _| {
            assert!(!app.editors[app.active].url_focused.get())
        });
        let view = cx.debug_bounds("url-view").expect("the URL view is drawn");
        cx.simulate_click(view.center(), gpui::Modifiers::default());
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert!(
                app.editors[app.active].url_focused.get(),
                "the input is shown"
            );
        });
        assert!(
            cx.debug_bounds("url-view").is_none(),
            "the view gave way to the input"
        );
    }

    /// Signed out, Mock servers loads nothing and starts no live feed (#922).
    #[gpui::test]
    fn mock_servers_signed_out_start_no_feed(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, cx| app.load_page(View::Mocks, cx));
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert!(app.client.is_none(), "the test runs signed out");
            assert!(
                matches!(app.pages.mocks, Load::Idle),
                "no mock servers are fetched"
            );
            assert!(
                matches!(app.pages.mock_calls, Load::Idle),
                "no calls are fetched"
            );
            assert!(app.pages.mock_feed_session.is_none(), "no live feed starts");
        });
    }

    /// Signing out clears the live flag and the feed session, so the old tag can't stay Live (#922).
    #[gpui::test]
    fn sign_out_clears_the_mock_feed(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, _| {
            app.pages.mock_live = true;
            app.pages.mock_feed_session = Some(1);
            app.pages.reset();
            assert!(!app.pages.mock_live, "the live flag is cleared");
            assert!(
                app.pages.mock_feed_session.is_none(),
                "the feed session is cleared"
            );
        });
    }

    /// A link to the server already signed in to opens nothing, and takes no focus.
    #[gpui::test]
    fn a_link_to_the_signed_in_server_opens_nothing(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, _| {
            app.settings.server_url = Some("http://127.0.0.1:9".into());
            app.client = Some(Client::new("http://127.0.0.1:9", Some("tok".into())).unwrap());
        });
        app.update(&mut cx, |app, cx| {
            app.open_server_link("http://127.0.0.1:9".into(), cx)
        });
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert!(matches!(app.sign_in, SignIn::Closed), "no panel opens");
            assert!(
                !app.sign_in_focus_due,
                "no focus is left waiting for a panel"
            );
        });
        let in_panel = cx.update(|window, cx| {
            app.read(cx)
                .sign_in_focus
                .iter()
                .any(|h| h.is_focused(window))
        });
        assert!(!in_panel, "the focus stays where it was");
    }

    /// A link's sign-in opens with the focus in the panel, so Escape closes it.
    #[gpui::test]
    fn escape_closes_the_sign_in_a_link_opened(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, cx| {
            app.open_server_link("http://127.0.0.1:9".into(), cx)
        });
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert!(
                !matches!(app.sign_in, SignIn::Closed),
                "the link opens the panel"
            )
        });
        let focused = cx.update(|window, cx| {
            let close = app.read(cx).sign_in_focus.first().cloned();
            close.is_some_and(|h| h.is_focused(window))
        });
        assert!(focused, "the focus is in the panel");
        let stroke = gpui::Keystroke::parse("escape").unwrap();
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: stroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(gpui::KeyUpEvent { keystroke: stroke });
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert!(matches!(app.sign_in, SignIn::Closed), "Escape closes it")
        });
    }

    /// A check that finishes after the panel was opened again is dropped: the
    /// address step stays, empty.
    #[gpui::test]
    fn a_check_that_ends_after_reopening_is_dropped(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, cx| {
            app.check_server_at("http://127.0.0.1:9".into(), cx)
        });
        app.update(&mut cx, |app, cx| app.open_sign_in(cx));
        frame(&mut cx);
        cx.run_until_parked();
        frame(&mut cx);
        app.update(&mut cx, |app, cx| {
            assert!(
                matches!(app.sign_in, SignIn::Server { back: None }),
                "the old check does not replace the address step"
            );
            assert_eq!(app.server_input.read(cx).value(), "");
        });
    }

    /// #765: the sign-in panel opens on an empty address field, never on a
    /// remembered server, every time it opens; the field has the focus; Escape
    /// closes the panel.
    #[gpui::test]
    fn sign_in_opens_on_an_empty_address_field_each_time_and_escape_closes_it(
        cx: &mut TestAppContext,
    ) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, _| {
            app.settings.server_url = Some("http://localhost:5173".into());
        });
        let focused = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                let field = app.read(cx).server_input.read(cx).focus_handle(cx);
                field.is_focused(window)
            })
        };
        for round in 0..2 {
            app.update(&mut cx, |app, cx| app.open_sign_in(cx));
            frame(&mut cx);
            app.update(&mut cx, |app, cx| {
                assert!(
                    matches!(app.sign_in, SignIn::Server { back: None }),
                    "round {round}: a remembered server is not shown"
                );
                assert_eq!(
                    app.server_input.read(cx).value(),
                    "",
                    "round {round}: the field starts empty"
                );
            });
            assert!(focused(&mut cx), "round {round}: the field has the focus");
            // The person types an address, then Escape closes the panel.
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.server_input
                        .update(cx, |s, cx| s.set_value("localhost:5173", window, cx))
                })
            });
            frame(&mut cx);
            let stroke = gpui::Keystroke::parse("escape").unwrap();
            cx.simulate_event(gpui::KeyDownEvent {
                keystroke: stroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            cx.simulate_event(gpui::KeyUpEvent { keystroke: stroke });
            frame(&mut cx);
            app.update(&mut cx, |app, _| {
                assert!(
                    matches!(app.sign_in, SignIn::Closed),
                    "round {round}: Escape closes it"
                )
            });
        }
    }

    #[gpui::test]
    fn the_move_dialog_works_from_the_keyboard(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        let id = app.update(&mut cx, |app, _| {
            let c = app.ws.collections[0].id.clone();
            app.ws.create_folder(&c, "v1").unwrap();
            app.ws.requests().next().unwrap().id.clone()
        });
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.local.moving = Some((id.clone(), None, false));
                app.local.move_focus[0].focus(window, cx);
                cx.notify();
            })
        });
        frame(&mut cx);
        // Tab is the kit's Root binding (focus_next); the test window has no Root.
        let key = |k: &'static str, cx: &mut VisualTestContext| {
            if k == "tab" {
                cx.update(|window, cx| window.focus_next(cx));
            } else if k == "shift-tab" {
                cx.update(|window, cx| window.focus_prev(cx));
            } else {
                // Down and up, as a key press is (Enter clicks on its key-up).
                let stroke = gpui::Keystroke::parse(k).unwrap();
                cx.simulate_event(gpui::KeyDownEvent {
                    keystroke: stroke.clone(),
                    is_held: false,
                    prefer_character_input: false,
                });
                cx.simulate_event(gpui::KeyUpEvent { keystroke: stroke });
            }
            frame(cx);
        };
        let focused = |i: usize, cx: &mut VisualTestContext| {
            cx.update(|window, cx| app.read(cx).local.move_focus[i].is_focused(window))
        };
        assert!(focused(0, &mut cx), "Cancel has the focus first");
        // The select sits above the buttons: Shift-Tab reaches it.
        key("shift-tab", &mut cx);
        assert!(focused(1, &mut cx), "Shift-Tab moves to the select");
        key("down", &mut cx);
        app.update(&mut cx, |app, _| {
            let m = app.local.moving.as_ref().unwrap();
            assert!(m.1.is_some(), "Down picks the folder");
        });
        // Enter opens the list; Esc closes the list only.
        key("enter", &mut cx);
        app.update(&mut cx, |app, _| {
            assert!(app.local.moving.as_ref().unwrap().2)
        });
        key("escape", &mut cx);
        app.update(&mut cx, |app, _| {
            let m = app.local.moving.as_ref().expect("the dialog stays");
            assert!(!m.2);
        });
        key("tab", &mut cx);
        assert!(focused(0, &mut cx), "Tab goes on to Cancel");
        key("tab", &mut cx);
        assert!(focused(2, &mut cx), "then to Move");
        key("enter", &mut cx);
        app.update(&mut cx, |app, _| {
            assert!(app.local.moving.is_none());
            assert!(
                app.ws.place_of(&id).unwrap().folder.is_some(),
                "moved into v1"
            );
        });
    }

    #[gpui::test]
    fn renaming_an_open_local_request_keeps_its_tab_saved(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        let id = app.update(&mut cx, |app, _| {
            app.ws.requests().next().unwrap().id.clone()
        });
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.open_local(&id, window, cx);
                app.ask_local_name(
                    super::local_ws::NameTarget::RenameRequest(id.clone()),
                    window,
                    cx,
                );
            })
        });
        let name = app.update(&mut cx, |app, _| app.local.name.clone());
        set(&name, "Renamed", &mut cx);
        cx.update(|window, cx| app.update(cx, |app, cx| app.submit_local_name(window, cx)));
        frame(&mut cx);
        assert!(!dirty(&app, &mut cx), "a saved rename isn't an edit");
        assert_eq!(draft(&app, &mut cx).name, "Renamed");
        assert_eq!(saved_requests()[0].name, "Renamed");
    }

    fn users() -> RequestDoc {
        RequestDoc {
            url: "https://api.fieldline.example/v1/users".into(),
            params: vec![kv("limit", "20")],
            headers: vec![kv("Accept", "application/json")],
            ..RequestDoc::new_local("List users")
        }
    }

    /// #1047: a focused text field's border is the text colour with no glow, as the web's
    /// `.rq-input:focus`; anything else keeps the accent focus ring.
    #[gpui::test]
    fn a_focused_text_field_takes_the_text_colour_border(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        let ring = |cx: &mut VisualTestContext| {
            frame(cx);
            cx.update(|_, cx| {
                use gpui_kit::component::ActiveTheme as _;
                (cx.theme().ring, cx.theme().focus_ring)
            })
        };
        let (text, accent) =
            cx.update(|_, cx| (super::style::pal(cx).text, super::style::pal(cx).accent));
        let field = app.update(&mut cx, |app, cx| {
            app.editors[0].url.read(cx).focus_handle(cx)
        });
        cx.update(|window, cx| window.focus(&field, cx));
        assert_eq!(ring(&mut cx), (text, false), "in a text field");
        let other = app.update(&mut cx, |app, _| app.ws_focus.clone());
        cx.update(|window, cx| window.focus(&other, cx));
        assert_eq!(ring(&mut cx), (accent, true), "elsewhere");
    }

    /// #1051: collections that didn't load say so as the web sidebar does, with Try again.
    #[gpui::test]
    fn the_sidebar_says_when_collections_did_not_load(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        assert!(cx.debug_bounds("tree-load-error").is_none());
        app.update(&mut cx, |app, cx| {
            app.collections = Load::Failed("Can't reach the Requara server at 127.0.0.1:9.".into());
            cx.notify();
        });
        frame(&mut cx);
        assert!(cx.debug_bounds("tree-load-error").is_some());
    }

    #[gpui::test]
    fn a_first_start_opens_the_example_request(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, _| {
            assert!(app.view == View::Requests);
            assert!(
                app.client.is_none(),
                "signed out: the keychain is off in tests"
            );
            assert_eq!(app.editors.len(), 1);
            assert!(app.editors[0].origin == Origin::Local);
        });
        let d = draft(&app, &mut cx);
        assert_eq!(d.name, "Example request");
        assert_eq!(d.method, "GET");
        assert!(!dirty(&app, &mut cx));
    }

    #[gpui::test]
    fn opening_a_request_gives_it_a_tab_once(cx: &mut TestAppContext) {
        let second = RequestDoc {
            method: "POST".into(),
            url: "https://api.fieldline.example/v1/charges".into(),
            body_mode: "json".into(),
            body: "{\"amount\": 4200}".into(),
            ..RequestDoc::new_local("Create charge")
        };
        let (app, mut cx) = open(vec![users(), second.clone()], cx);
        // The first saved request is open at the start, unchanged.
        assert_eq!(draft(&app, &mut cx), users_saved(&app, &mut cx, 0));
        assert!(!dirty(&app, &mut cx));

        let id = second.id.clone();
        cx.update(|window, cx| app.update(cx, |app, cx| app.open_local(&id, window, cx)));
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert_eq!((app.editors.len(), app.active), (2, 1));
        });
        assert_eq!(draft(&app, &mut cx), second);
        assert!(!dirty(&app, &mut cx));

        // Opening it again, or the first one, switches tabs; nothing is added.
        let first = users_saved(&app, &mut cx, 0).id;
        for (id, active) in [(second.id.clone(), 1), (first, 0), ("no-such-id".into(), 0)] {
            cx.update(|window, cx| app.update(cx, |app, cx| app.open_local(&id, window, cx)));
            app.update(&mut cx, |app, _| {
                assert_eq!((app.editors.len(), app.active), (2, active), "{id}");
            });
        }
    }

    fn users_saved(app: &Entity<RequaraApp>, cx: &mut VisualTestContext, i: usize) -> RequestDoc {
        app.update(cx, |app, _| app.ws.requests().nth(i).unwrap().clone())
    }

    #[gpui::test]
    fn opening_from_another_page_goes_back_to_the_requests(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        let id = users_saved(&app, &mut cx, 0).id;
        app.update(&mut cx, |app, cx| app.open_view(View::History, cx));
        app.update(&mut cx, |app, _| assert!(app.view == View::History));
        cx.update(|window, cx| app.update(cx, |app, cx| app.open_local(&id, window, cx)));
        app.update(&mut cx, |app, _| assert!(app.view == View::Requests));
    }

    #[gpui::test]
    fn editing_the_url_changes_what_would_be_sent(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        let url = app.update(&mut cx, |app, _| app.editors[0].url.clone());
        set(&url, "https://api.fieldline.example/v2/people", &mut cx);
        frame(&mut cx);
        let d = draft(&app, &mut cx);
        assert_eq!(d.url, "https://api.fieldline.example/v2/people");
        // Only the URL changed.
        assert_eq!(
            d,
            RequestDoc {
                url: d.url.clone(),
                ..users_saved(&app, &mut cx, 0)
            }
        );
        assert!(dirty(&app, &mut cx));
        // Back to what was saved: not an edit any more.
        set(&url, "https://api.fieldline.example/v1/users", &mut cx);
        assert!(!dirty(&app, &mut cx));
    }

    #[gpui::test]
    fn typing_in_a_params_field_edits_the_request(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        let value = app.update(&mut cx, |app, _| app.editors[0].params[0].value.clone());
        cx.update(|window, cx| value.update(cx, |s, cx| s.focus(window, cx)));
        frame(&mut cx);
        // Key by key, through the window, as from the keyboard. A field focused
        // from code has its caret at the start.
        cx.update(|window, cx| window.input("1 a", cx));
        frame(&mut cx);
        assert_eq!(draft(&app, &mut cx).params, [kv("limit", "1 a20")]);
        assert!(dirty(&app, &mut cx));
    }

    #[gpui::test]
    fn the_params_table_keeps_one_blank_row_that_is_not_sent(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        // One saved row and the blank one below it, in both tables.
        app.update(&mut cx, |app, _| {
            assert_eq!(app.editors[0].params.len(), 2);
            assert_eq!(app.editors[0].headers.len(), 2);
        });
        assert_eq!(draft(&app, &mut cx).params, [kv("limit", "20")]);
        assert!(!dirty(&app, &mut cx));

        // Typing in the blank row makes it a parameter, and a new blank row follows.
        let (key, value) = app.update(&mut cx, |app, _| {
            let row = &app.editors[0].params[1];
            (row.key.clone(), row.value.clone())
        });
        set(&key, "role", &mut cx);
        set(&value, "admin", &mut cx);
        frame(&mut cx);
        app.update(&mut cx, |app, _| assert_eq!(app.editors[0].params.len(), 3));
        assert_eq!(
            draft(&app, &mut cx).params,
            [kv("limit", "20"), kv("role", "admin")]
        );
        assert!(dirty(&app, &mut cx));
        // The headers were not touched.
        assert_eq!(
            draft(&app, &mut cx).headers,
            [kv("Accept", "application/json")]
        );
    }

    /// Clicks the checkbox of the first Params row.
    fn toggle_first_param(app: &Entity<RequaraApp>, cx: &mut VisualTestContext) {
        frame(cx);
        let key = app.update(cx, |app, _| app.editors[0].params[0].key.clone());
        let input = gpui::ElementId::NamedInteger("input".into(), key.entity_id().as_u64());
        let field = cx.update(|window, _| window.within("kv-true-0").find(input).bounds());
        let at = gpui::point(field.left() - gpui::px(21.), field.center().y);
        cx.simulate_click(at, gpui::Modifiers::default());
        frame(cx);
    }

    #[gpui::test]
    fn editing_and_switching_off_a_params_row(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        let value = app.update(&mut cx, |app, _| app.editors[0].params[0].value.clone());
        set(&value, "50", &mut cx);
        assert_eq!(draft(&app, &mut cx).params, [kv("limit", "50")]);

        // The row's checkbox, in the 28px column left of the key.
        toggle_first_param(&app, &mut cx);
        let d = draft(&app, &mut cx);
        assert_eq!(
            d.params,
            [Kv {
                enabled: false,
                ..kv("limit", "50")
            }]
        );
        // A row that is off stays in the request but is not sent.
        assert!(crate::local::params_to_add(&d.url, &d.params).is_empty());
        toggle_first_param(&app, &mut cx);
        assert_eq!(draft(&app, &mut cx).params, [kv("limit", "50")]);

        // Emptied: the row is no longer part of the request.
        let key = app.update(&mut cx, |app, _| app.editors[0].params[0].key.clone());
        set(&key, "", &mut cx);
        set(&value, "", &mut cx);
        assert!(draft(&app, &mut cx).params.is_empty());
    }

    #[gpui::test]
    fn send_uses_the_edits_not_the_saved_request(cx: &mut TestAppContext) {
        let server = TestServer::echo();
        let (app, mut cx) = open(vec![users()], cx);
        let (url, key, value) = app.update(&mut cx, |app, _| {
            let e = &app.editors[0];
            (
                e.url.clone(),
                e.params[1].key.clone(),
                e.params[1].value.clone(),
            )
        });
        set(&url, &format!("{}/v1/users?limit=20", server.url), &mut cx);
        set(&key, "role", &mut cx);
        set(&value, "team lead", &mut cx);
        frame(&mut cx);

        app.update(&mut cx, |app, cx| app.send_active(cx));
        app.update(&mut cx, |app, _| {
            assert!(app.editors[0].result.is_loading());
        });
        frame(&mut cx);

        let seen = server.seen();
        // `limit=20` is in the URL and in a row: sent once (#58).
        assert_eq!(
            (seen.method.as_str(), seen.target.as_str()),
            ("GET", "/v1/users?limit=20&role=team+lead")
        );
        assert_eq!(seen.header("accept"), Some("application/json"));
        app.update(&mut cx, |app, _| {
            let Load::Ready(r) = &app.editors[0].result else {
                panic!("the response should be shown");
            };
            assert_eq!(r.status, 200);
            assert_eq!(r.body, "{\n  \"ok\": true\n}");
        });
        // Sending doesn't save: the tab still has unsaved edits and the file is as it was.
        assert!(dirty(&app, &mut cx));
        assert_eq!(saved_requests()[0], users_saved(&app, &mut cx, 0));
        assert_eq!(
            users_saved(&app, &mut cx, 0).url,
            "https://api.fieldline.example/v1/users"
        );
    }

    #[gpui::test]
    fn signed_out_the_screens_show_the_local_workspace_and_sends_fill_variables(
        cx: &mut TestAppContext,
    ) {
        let server = TestServer::echo();
        let mut ws = LocalWorkspace::default();
        ws.put_request(RequestDoc {
            url: "{{base_url}}/v1/{{who}}".into(),
            ..users()
        });
        let c = ws.collections[0].id.clone();
        ws.create_folder(&c, "Admin").unwrap();
        let env = ws.create_environment("Local");
        ws.environments[0].variables = vec![
            crate::workspace::LocalVariable {
                key: "base_url".into(),
                value: server.url.clone(),
                enabled: true,
                kind: "default".into(),
            },
            crate::workspace::LocalVariable {
                key: "who".into(),
                value: "nobody".into(),
                enabled: false,
                kind: "default".into(),
            },
        ];
        ws.save().unwrap();
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, cx| {
            assert!(app.client.is_none());
            let cols = app.collections.ready().expect("local collections");
            assert_eq!(cols[0].name, "My requests");
            assert_eq!(cols[0].folders[1].name, "Admin");
            assert_eq!(app.envs.ready().unwrap().items[0].name, "Local");
            assert_eq!(app.active_env, None);
            app.choose_env(Some(env.clone()), cx);
            app.send_active(cx);
        });
        frame(&mut cx);
        // The picked environment is kept; a disabled variable stays as written.
        assert_eq!(LocalWorkspace::load().selected_environment, Some(env));
        assert_eq!(server.seen().target, "/v1/%7B%7Bwho%7D%7D?limit=20");
    }

    #[gpui::test]
    fn a_failed_send_shows_the_error(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        let url = app.update(&mut cx, |app, _| app.editors[0].url.clone());
        set(&url, "", &mut cx);
        app.update(&mut cx, |app, cx| app.send_active(cx));
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            let Load::Failed(e) = &app.editors[0].result else {
                panic!("the error should be shown");
            };
            assert_eq!(e, "Enter a URL to send the request to.");
        });
    }

    #[gpui::test]
    fn saving_writes_the_edits_to_this_computer(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        let (name, url) = app.update(&mut cx, |app, _| {
            (app.editors[0].name.clone(), app.editors[0].url.clone())
        });
        set(&name, "List people", &mut cx);
        set(&url, "https://api.fieldline.example/v2/people", &mut cx);
        assert!(dirty(&app, &mut cx));
        app.update(&mut cx, |app, cx| app.save_active(cx));
        assert!(!dirty(&app, &mut cx));
        let saved = saved_requests();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0], draft(&app, &mut cx));
        assert_eq!(
            (saved[0].name.as_str(), saved[0].url.as_str()),
            ("List people", "https://api.fieldline.example/v2/people")
        );
    }

    #[gpui::test]
    fn closing_a_tab_keeps_unsaved_edits_to_a_local_request(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        let id = users_saved(&app, &mut cx, 0).id;
        let url = app.update(&mut cx, |app, _| app.editors[0].url.clone());
        set(&url, "https://api.fieldline.example/v3/users", &mut cx);
        app.update(&mut cx, |app, cx| app.close_tab(&id, false, cx));
        app.update(&mut cx, |app, _| assert!(app.editors.is_empty()));
        assert_eq!(
            saved_requests()[0].url,
            "https://api.fieldline.example/v3/users"
        );
        frame(&mut cx); // the empty state draws
    }

    #[gpui::test]
    fn a_new_request_is_saved_opened_and_can_be_deleted(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        cx.update(|window, cx| app.update(cx, |app, cx| app.new_local(window, cx)));
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert_eq!((app.editors.len(), app.active), (2, 1));
        });
        let d = draft(&app, &mut cx);
        assert_eq!(
            (d.name.as_str(), d.method.as_str(), d.url.as_str()),
            ("Untitled request", "GET", "")
        );
        assert!(!dirty(&app, &mut cx));
        assert_eq!(saved_requests().len(), 2);

        // Delete in the tree row's menu (the title row's menu has none, as on the web).
        app.update(&mut cx, |app, cx| {
            let id = app.editors[1].id.clone();
            app.delete_local_thing(cx, move |w| w.delete_request(&id))
        });
        app.update(&mut cx, |app, _| {
            assert_eq!((app.editors.len(), app.active), (1, 0));
        });
        let left = saved_requests();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].name, "List users");
    }

    #[gpui::test]
    fn auth_and_body_of_the_other_kinds_are_not_part_of_the_request(cx: &mut TestAppContext) {
        let saved = RequestDoc {
            method: "POST".into(),
            auth: Auth {
                kind: "bearer".into(),
                token: "{{secret_key}}".into(),
                ..Default::default()
            },
            body_mode: "json".into(),
            body: "{}".into(),
            ..users()
        };
        let (app, mut cx) = open(vec![saved.clone()], cx);
        assert_eq!(draft(&app, &mut cx), saved);

        // Switch to an API key in the query; the bearer token is dropped from the request.
        let (key, value) = app.update(&mut cx, |app, _| {
            let e = &mut app.editors[0];
            e.auth_kind = "apikey".into();
            e.auth_in = "query".into();
            (e.auth_key.clone(), e.auth_value.clone())
        });
        set(&key, "api_key", &mut cx);
        set(&value, "abc", &mut cx);
        assert_eq!(
            draft(&app, &mut cx).auth,
            Auth {
                kind: "apikey".into(),
                key: "api_key".into(),
                value: "abc".into(),
                location: "query".into(),
                ..Default::default()
            }
        );
        // Back to bearer: the token typed before is still in its field.
        app.update(&mut cx, |app, _| app.editors[0].auth_kind = "bearer".into());
        assert_eq!(draft(&app, &mut cx).auth, saved.auth);
        assert!(!dirty(&app, &mut cx));
    }

    /// AWS Signature and Digest, saved by the web (its field names), open
    /// with their values, draw, and take edits in every field.
    #[gpui::test]
    fn aws_and_digest_auth_open_unchanged_and_take_edits(cx: &mut TestAppContext) {
        let auth: Auth = serde_json::from_str(
            r#"{"type":"awsv4","accessKey":"{{aws_access_key_id}}","secretKey":"{{aws_secret}}",
                "sessionToken":"st","region":"eu-west-1","service":"s3"}"#,
        )
        .unwrap();
        assert_eq!(
            (
                auth.access_key.as_str(),
                auth.secret_key.as_str(),
                auth.session_token.as_str(),
                auth.region.as_str(),
                auth.service.as_str()
            ),
            (
                "{{aws_access_key_id}}",
                "{{aws_secret}}",
                "st",
                "eu-west-1",
                "s3"
            )
        );
        assert!(auth.extra.is_empty());
        let saved = RequestDoc { auth, ..users() };
        let (app, mut cx) = open(vec![saved.clone()], cx);
        app.update(&mut cx, |app, cx| {
            app.editors[0].tab = super::ConfigTab::Auth;
            cx.notify();
        });
        frame(&mut cx);
        assert_eq!(draft(&app, &mut cx), saved);
        assert!(!dirty(&app, &mut cx));

        let inputs = app.update(&mut cx, |app, _| {
            let e = &app.editors[0];
            [
                e.auth_access_key.clone(),
                e.auth_secret_key.clone(),
                e.auth_session_token.clone(),
                e.auth_region.clone(),
                e.auth_service.clone(),
            ]
        });
        for (input, value) in inputs
            .iter()
            .zip(["AK", "{{sk}}", "", "us-east-1", "execute-api"])
        {
            set(input, value, &mut cx);
        }
        let a = draft(&app, &mut cx).auth;
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            serde_json::json!({"type":"awsv4","accessKey":"AK","secretKey":"{{sk}}",
                "region":"us-east-1","service":"execute-api"})
        );

        // Digest: username and password, nothing of AWS's kept.
        let (user, pass) = app.update(&mut cx, |app, cx| {
            let e = &mut app.editors[0];
            e.auth_kind = "digest".into();
            cx.notify();
            (e.auth_user.clone(), e.auth_pass.clone())
        });
        frame(&mut cx);
        set(&user, "ana", &mut cx);
        set(&pass, "{{pw}}", &mut cx);
        assert_eq!(
            draft(&app, &mut cx).auth,
            Auth {
                kind: "digest".into(),
                username: "ana".into(),
                password: "{{pw}}".into(),
                ..Default::default()
            }
        );
    }

    #[gpui::test]
    fn oauth2_and_jwt_auth_open_unchanged_and_take_edits(cx: &mut TestAppContext) {
        let saved = RequestDoc {
            auth: Auth {
                kind: "oauth2".into(),
                grant_type: "authorization_code".into(),
                auth_url: "https://id.test/authorize".into(),
                token_url: "https://id.test/token".into(),
                client_id: "app".into(),
                scope: "openid".into(),
                token: "at".into(),
                refresh_token: "rt".into(),
                expires_at: 1_900_000_000,
                ..Default::default()
            },
            ..users()
        };
        let (app, mut cx) = open(vec![saved.clone()], cx);
        assert_eq!(draft(&app, &mut cx), saved);
        assert!(!dirty(&app, &mut cx));

        // Client credentials: the other grant's fields stay, the scope field is its own.
        let scope = app.update(&mut cx, |app, _| {
            let e = &mut app.editors[0];
            e.auth_grant = "client_credentials".into();
            e.auth_client_auth = "body".into();
            e.auth_scope.clone()
        });
        set(&scope, "read", &mut cx);
        let a = draft(&app, &mut cx).auth;
        assert_eq!(
            (
                a.grant_type.as_str(),
                a.scope.as_str(),
                a.client_auth.as_str()
            ),
            ("client_credentials", "read", "body")
        );
        assert_eq!(
            (a.auth_url.as_str(), a.refresh_token.as_str()),
            ("https://id.test/authorize", "rt")
        );

        // JWT bearer: the algorithm left at HS256 isn't written.
        let (secret, payload) = app.update(&mut cx, |app, _| {
            let e = &mut app.editors[0];
            e.auth_kind = "jwt".into();
            (e.auth_secret.clone(), e.auth_payload.clone())
        });
        set(&secret, "{{jwt_secret}}", &mut cx);
        cx.update(|window, cx| {
            payload.update(cx, |s, cx| {
                s.set_value(r#"{"sub":"1"}"#.to_string(), window, cx)
            })
        });
        assert_eq!(
            draft(&app, &mut cx).auth,
            Auth {
                kind: "jwt".into(),
                secret: "{{jwt_secret}}".into(),
                payload: r#"{"sub":"1"}"#.into(),
                ..Default::default()
            }
        );
    }

    /// The grant types: one row of four, each showing its whole label, when
    /// the Auth pane has room; a select (never two rows) when it hasn't, as at
    /// the default 1440x900 window and 1.3 zoom. The hint is one line when wide.
    #[gpui::test]
    fn the_grant_types_fit_the_form_without_overlap(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        super::style::set_zoom_percent(130);
        app.update(&mut cx, |app, cx| {
            let e = &mut app.editors[0];
            e.tab = super::ConfigTab::Auth;
            e.auth_kind = "oauth2".into();
            e.auth_grant = "authorization_code".into();
            cx.notify();
        });
        let ids: Vec<&'static str> = crate::local::GRANT_TYPES
            .iter()
            .map(|(g, _)| &*Box::leak(format!("grant-{g}").into_boxed_str()))
            .collect();
        // The width the one row needs, measured with the UI font: each label
        // at 13px x 1.3 plus 10px x 1.3 padding a side, with the track's gaps.
        let need: Vec<f32> = cx.update(|window, _| {
            crate::local::GRANT_TYPES
                .iter()
                .map(|(_, label)| {
                    let mut style = window.text_style();
                    style.font_weight = gpui::FontWeight::SEMIBOLD;
                    let run = style.to_run(label.len());
                    let w = window
                        .text_system()
                        .shape_line((*label).into(), gpui::px(13. * 1.3), &[run], None)
                        .width;
                    f32::from(w) + 2. * 10. * 1.3
                })
                .collect()
        });
        let row: f32 = need.iter().sum::<f32>() + (3. * 4. + 2. * 2. + 2.) * 1.3;

        // Default window: the pane is narrower than the row, so a select.
        cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
        frame(&mut cx);
        frame(&mut cx);
        let pane = cx.debug_bounds("auth-hint").expect("hint is drawn");
        eprintln!(
            "pane {:.0}px, grant row needs {row:.0}px",
            f32::from(pane.size.width)
        );
        assert!(f32::from(pane.size.width) < row);
        assert!(
            cx.debug_bounds("grant-select").is_some(),
            "a select when narrow"
        );
        for id in &ids {
            assert!(
                cx.debug_bounds(id).is_none(),
                "{id}: no segments when narrow"
            );
        }

        // A wide window: the four in one row, in full, inside the pane.
        cx.simulate_resize(gpui::size(gpui::px(3000.), gpui::px(1400.)));
        frame(&mut cx);
        frame(&mut cx);
        assert!(
            cx.debug_bounds("grant-select").is_none(),
            "segments when wide"
        );
        let segs: Vec<_> = ids
            .iter()
            .map(|id| {
                cx.debug_bounds(id)
                    .unwrap_or_else(|| panic!("{id} is drawn"))
            })
            .collect();
        let pane = cx.debug_bounds("auth-hint").expect("hint is drawn");
        for (s, need) in segs.iter().zip(&need) {
            assert!(
                f32::from(s.size.width) >= need - 0.5,
                "{s:?} narrower than {need}"
            );
            assert_eq!(s.top(), segs[0].top(), "one row: {segs:?}");
            assert!(s.right() <= pane.right(), "{s:?} past the pane {pane:?}");
        }
        for w in segs.windows(2) {
            assert!(w[0].right() <= w[1].left(), "overlap: {w:?}");
        }
        // The hint is one line (13px x 1.3 type is under 30px a line).
        assert!(f32::from(pane.size.height) < 30., "hint wraps: {pane:?}");
        super::style::set_zoom_percent(100);
    }

    #[gpui::test]
    fn the_timeout_setting_is_kept_with_the_request(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        assert!(!draft(&app, &mut cx).extra.contains_key("settings"));
        let timeout = app.update(&mut cx, |app, _| app.editors[0].timeout.clone());
        set(&timeout, " 500 ", &mut cx);
        assert_eq!(draft(&app, &mut cx).extra["settings"]["timeoutMs"], 500);
        assert!(dirty(&app, &mut cx));
        for not_a_time in ["", "soon", "-5", "0"] {
            set(&timeout, not_a_time, &mut cx);
            assert!(!dirty(&app, &mut cx), "{not_a_time:?}");
        }
    }

    #[gpui::test]
    fn clearing_a_saved_timeout_sends_the_default(cx: &mut TestAppContext) {
        let mut saved = users();
        saved.extra.insert(
            "settings".into(),
            serde_json::json!({ "timeoutMs": 500, "followRedirects": false }),
        );
        let (app, mut cx) = open(vec![saved], cx);
        assert!(!dirty(&app, &mut cx));
        let timeout = app.update(&mut cx, |app, cx| {
            let t = app.editors[0].timeout.clone();
            assert_eq!(t.read(cx).value().as_ref(), "500");
            t
        });
        set(&timeout, "", &mut cx);
        // 0 is read as "the default" when sending; the other settings stay.
        assert_eq!(
            draft(&app, &mut cx).extra["settings"],
            serde_json::json!({ "timeoutMs": 0, "followRedirects": false })
        );
    }

    #[test]
    fn the_timeout_field_is_written_into_the_settings() {
        let write = |before: serde_json::Value, field: &str| {
            let mut settings = before.as_object().unwrap().clone();
            super::set_timeout(&mut settings, field);
            serde_json::Value::Object(settings)
        };
        assert_eq!(
            write(serde_json::json!({}), " 500 "),
            serde_json::json!({ "timeoutMs": 500 })
        );
        for cleared in ["", "soon", "-5", "0"] {
            // Never had a timeout: no key.
            assert_eq!(
                write(serde_json::json!({}), cleared),
                serde_json::json!({}),
                "{cleared:?}"
            );
            // Had one (or was cleared before): 0, as the web writes it.
            for had in [500, 0] {
                assert_eq!(
                    write(serde_json::json!({ "timeoutMs": had }), cleared),
                    serde_json::json!({ "timeoutMs": 0 }),
                    "{cleared:?}"
                );
            }
        }
    }

    #[gpui::test]
    fn clearing_a_timeout_saved_in_this_tab_saves_zero_too(cx: &mut TestAppContext) {
        // Opened without a timeout, then one is typed and saved in this tab.
        let (app, mut cx) = open(vec![users()], cx);
        let timeout = app.update(&mut cx, |app, _| app.editors[0].timeout.clone());
        set(&timeout, "5000", &mut cx);
        app.update(&mut cx, |app, cx| app.save_active(cx));
        assert!(!dirty(&app, &mut cx));
        assert_eq!(
            saved_requests()[0].extra["settings"],
            serde_json::json!({ "timeoutMs": 5000 })
        );

        // Cleared and saved again: the same document as for a request opened with a timeout.
        set(&timeout, "", &mut cx);
        assert!(dirty(&app, &mut cx));
        app.update(&mut cx, |app, cx| app.save_active(cx));
        assert!(!dirty(&app, &mut cx));
        let saved = saved_requests();
        assert_eq!(
            saved[0].extra["settings"],
            serde_json::json!({ "timeoutMs": 0 })
        );
        assert_eq!(saved[0], draft(&app, &mut cx));
    }

    #[gpui::test]
    fn a_request_that_never_had_a_timeout_saves_without_one(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        let (name, timeout) = app.update(&mut cx, |app, _| {
            (app.editors[0].name.clone(), app.editors[0].timeout.clone())
        });
        set(&name, "List people", &mut cx);
        set(&timeout, "", &mut cx);
        app.update(&mut cx, |app, cx| app.save_active(cx));
        assert!(!saved_requests()[0].extra.contains_key("settings"));
    }

    // ----- a request of the organization, through a server in the test process -----

    const TEAM_REQUEST: &str = r#"{"id":"r1","apiId":"a1","folder":"Users","name":"List users","method":"GET",
        "url":"{{base_url}}/v1/users","params":[{"key":"limit","value":"20","enabled":true}],"headers":null,
        "bodyMode":"none","body":"","auth":{"type":"inherit"},"preScript":"","postScript":"",
        "settings":{"timeoutMs":500},"updatedAt":"2026-01-01T00:00:00Z"}"#;

    fn team_server() -> TestServer {
        TestServer::start(|seen| match (seen.method.as_str(), seen.target.as_str()) {
            ("GET", "/api/requests/r1") => Reply::json(200, TEAM_REQUEST),
            ("PUT", "/api/requests/r1") => Reply::json(200, &seen.body),
            ("POST", "/api/requests/r1/send") => Reply::json(
                200,
                r#"{"result":{"status":201,"statusText":"Created","durationMs":7,"sizeBytes":8,
                    "headers":[{"key":"X-A","value":"1"}],"body":"{\"a\":1}"}}"#,
            ),
            ("GET", "/api/collections" | "/api/requests/r1/examples") => Reply::json(200, "[]"),
            _ => Reply::json(404, r#"{"error":"not found"}"#),
        })
    }

    /// The app signed in to `server`, with the organization's request r1 open.
    fn open_team(
        server: &TestServer,
        cx: &mut TestAppContext,
    ) -> (Entity<RequaraApp>, VisualTestContext) {
        let (app, mut cx) = open(vec![users()], cx);
        let client = Client::new(&server.url, Some("tok".into())).unwrap();
        app.update(&mut cx, |app, cx| {
            app.client = Some(client);
            app.open_team("r1".into(), "Users API".into(), "Users".into(), cx);
            assert_eq!(app.opening.as_deref(), Some("r1"));
        });
        // The fetch lands, then the tab gets its inputs on the next frame;
        // showing it also loads its examples.
        frame(&mut cx);
        frame(&mut cx);
        let fetched = server.drain();
        assert_eq!(fetched[0].target, "/api/requests/r1");
        assert_eq!(fetched[0].header("authorization"), Some("Bearer tok"));
        (app, cx)
    }

    /// The body of the request that `run` asks the organization to make.
    fn asks_for(
        can_edit: bool,
        cx: &mut TestAppContext,
        run: impl FnOnce(&mut RequaraApp, &mut gpui::Window, &mut gpui::Context<RequaraApp>),
    ) -> (Option<serde_json::Value>, bool, usize) {
        let server = TestServer::start(|seen| match (seen.method.as_str(), seen.target.as_str()) {
            ("POST", "/api/requests") => Reply::json(200, TEAM_REQUEST),
            ("GET", "/api/collections" | "/api/requests/r1/examples") => Reply::json(200, "[]"),
            _ => Reply::json(404, r#"{"error":"not found"}"#),
        });
        let (app, mut cx) = open(vec![], cx);
        let client = Client::new(&server.url, Some("tok".into())).unwrap();
        let before = app.update(&mut cx, |app, _| app.ws.requests().count());
        app.update_in(&mut cx, |app, window, cx| {
            app.client = Some(client);
            app.me = super::Load::Ready((
                serde_json::from_value(serde_json::json!(
                    {"name": "Alex", "email": "a@b.c", "canEdit": can_edit}
                ))
                .unwrap(),
                vec![],
            ));
            run(app, window, cx);
        });
        frame(&mut cx);
        frame(&mut cx);
        let posted = server.drain().into_iter().find(|s| s.method == "POST");
        app.update(&mut cx, |app, _| {
            let team = app.editor().is_some_and(|e| e.origin == Origin::Team);
            let made_here = app.ws.requests().count() - before;
            (posted.map(|s| s.json()), team, made_here)
        })
    }

    #[test]
    fn a_team_request_names_no_folder_it_is_not_in() {
        assert_eq!(super::team_crumb("Chat", ""), "Chat");
        assert_eq!(super::team_crumb("Scratch", ""), "Scratch");
        assert_eq!(super::team_crumb("", ""), "Scratch");
        assert_eq!(
            super::team_crumb("Users API", "Users"),
            "Users API  /  Users"
        );
    }

    #[gpui::test]
    fn signed_in_new_requests_are_made_in_the_organization(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        // "+ New" and the empty screen: Scratch.
        let (body, team, local) = asks_for(true, cx, |app, window, cx| {
            app.new_request(false, "", window, cx)
        });
        assert_eq!(
            body.unwrap(),
            serde_json::json!({"name": "Untitled request", "method": "GET", "url": "",
                "folder": "Scratch", "collectionId": null, "apiId": null, "kind": "http"})
        );
        assert!(team);
        assert_eq!(local, 0);
    }

    #[gpui::test]
    fn typing_goes_into_the_address_of_a_new_team_request(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        // An address with a variable is drawn coloured until it is being edited.
        let made = TEAM_REQUEST.replace(
            &serde_json::from_str::<serde_json::Value>(TEAM_REQUEST).unwrap()["url"].to_string(),
            r#""{{base_url}}/""#,
        );
        let server =
            TestServer::start(
                move |seen| match (seen.method.as_str(), seen.target.as_str()) {
                    ("POST", "/api/requests") => Reply::json(200, &made),
                    _ => Reply::json(200, "[]"),
                },
            );
        let (app, mut cx) = open(vec![], cx);
        let client = Client::new(&server.url, Some("tok".into())).unwrap();
        app.update(&mut cx, |app, cx| {
            app.client = Some(client);
            app.new_team_request(None, false, "{{base_url}}/", cx);
        });
        frame(&mut cx);
        frame(&mut cx);
        cx.simulate_input("ab");
        frame(&mut cx);
        cx.simulate_input("cd");
        app.update(&mut cx, |app, cx| {
            let url = app.editor().unwrap().url.read(cx).value().to_string();
            assert_eq!(url, "{{base_url}}/abcd");
        });
    }

    #[gpui::test]
    fn an_apis_add_request_makes_it_in_the_api(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        // An API's "Add request".
        let (body, _, _) = asks_for(true, cx, |app, _, cx| {
            let c = serde_json::from_value(serde_json::json!(
                {"id": "a1", "name": "Users API", "kind": "api", "folders": []}
            ));
            app.new_team_request(c.ok(), false, "", cx);
        });
        let body = body.unwrap();
        assert_eq!(body["apiId"], "a1");
        assert_eq!(body["collectionId"], serde_json::Value::Null);
        assert_eq!(body["folder"], "");
    }

    #[gpui::test]
    fn who_may_not_change_the_workspace_gets_a_new_request_on_this_computer(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        // Who may not change the workspace still gets one on this computer.
        let (body, team, local) = asks_for(false, cx, |app, window, cx| {
            app.new_request(false, "", window, cx)
        });
        assert_eq!(body, None);
        assert!(!team);
        assert_eq!(local, 1);
    }

    #[gpui::test]
    fn an_old_version_of_a_team_request_is_restored_after_a_second_click(cx: &mut TestAppContext) {
        let server = TestServer::start(|seen| match (seen.method.as_str(), seen.target.as_str()) {
            ("GET", "/api/requests/r1") => Reply::json(200, TEAM_REQUEST),
            ("GET", "/api/requests/r1/versions") => Reply::json(
                200,
                r#"{"retentionDays":90,"versions":[
                    {"id":"v2","author":"Sara","createdAt":"2026-01-02T10:15:00Z","action":"saved","secretsChanged":false,
                     "changes":[{"field":"URL","before":"a","after":"b"}]},
                    {"id":"v1","author":"","createdAt":"2026-01-01T10:00:00Z","action":"original","secretsChanged":false,"changes":[]}]}"#,
            ),
            ("POST", "/api/requests/r1/versions/v1/restore") => Reply::json(
                200,
                &format!(
                    r#"{{"request":{},"missing":[]}}"#,
                    TEAM_REQUEST.replace("List users", "List everyone")
                ),
            ),
            ("GET", "/api/collections" | "/api/requests/r1/examples") => Reply::json(200, "[]"),
            _ => Reply::json(404, r#"{"error":"not found"}"#),
        });
        let (app, mut cx) = open_team(&server, cx);
        app.update_in(&mut cx, |app, window, cx| {
            app.me = super::Load::Ready((
                serde_json::from_str(r#"{"name":"Alex","email":"a@b.c","canEdit":true}"#).unwrap(),
                vec![],
            ));
            app.open_dialog(super::Dialog::Versions("r1".into()), window, cx);
        });
        frame(&mut cx);
        frame(&mut cx);
        // It has no field to focus, and still hears Escape.
        cx.simulate_keystrokes("escape");
        frame(&mut cx);
        app.update_in(&mut cx, |app, window, cx| {
            assert!(app.dialog.is_none(), "Escape closes it");
            app.open_dialog(super::Dialog::Versions("r1".into()), window, cx);
        });
        frame(&mut cx);
        frame(&mut cx);
        server.drain();
        click_on("version-restore-1", &mut cx);
        assert!(
            server.drain().iter().all(|s| s.method != "POST"),
            "asks first"
        );
        click_on("version-restore-1", &mut cx);
        frame(&mut cx);
        assert!(
            server
                .drain()
                .iter()
                .any(|s| s.target == "/api/requests/r1/versions/v1/restore")
        );
        // The open tab holds what was restored.
        assert_eq!(draft(&app, &mut cx).name, "List everyone");
    }

    #[gpui::test]
    fn an_old_version_of_a_team_environment_is_restored_after_a_second_click(
        cx: &mut TestAppContext,
    ) {
        let server = TestServer::start(|seen| match (seen.method.as_str(), seen.target.as_str()) {
            ("GET", "/api/requests/r1") => Reply::json(200, TEAM_REQUEST),
            ("GET", "/api/environments/e1/versions") => Reply::json(
                200,
                r#"{"retentionDays":90,"versions":[
                    {"id":"v2","author":"Sara","createdAt":"2026-01-02T10:15:00Z","action":"saved","secretsChanged":false,
                     "changes":[{"field":"variables","before":"a = 1","after":"a = 2"}]},
                    {"id":"v1","author":"","createdAt":"2026-01-01T10:00:00Z","action":"original","secretsChanged":false,"changes":[]}]}"#,
            ),
            ("POST", "/api/environments/e1/versions/v1/restore") => {
                Reply::json(200, r#"{"missing":["pin"]}"#)
            }
            ("GET", "/api/environments") => Reply::json(200, r#"{"items":[],"activeId":""}"#),
            ("GET", "/api/environments/e1/variables") => Reply::json(200, "[]"),
            ("GET", "/api/collections" | "/api/requests/r1/examples") => Reply::json(200, "[]"),
            _ => Reply::json(404, r#"{"error":"not found"}"#),
        });
        let (app, mut cx) = open_team(&server, cx);
        app.update_in(&mut cx, |app, window, cx| {
            app.me = super::Load::Ready((
                serde_json::from_str(r#"{"name":"Alex","email":"a@b.c","canEdit":true}"#).unwrap(),
                vec![],
            ));
            app.open_dialog(super::Dialog::EnvVersions("e1".into()), window, cx);
        });
        frame(&mut cx);
        frame(&mut cx);
        server.drain();
        click_on("version-restore-1", &mut cx);
        assert!(
            server.drain().iter().all(|s| s.method != "POST"),
            "asks first"
        );
        click_on("version-restore-1", &mut cx);
        frame(&mut cx);
        frame(&mut cx);
        let seen = server.drain();
        for target in [
            "/api/environments/e1/versions/v1/restore",
            "/api/environments/e1/variables",
            "/api/environments",
        ] {
            assert!(seen.iter().any(|s| s.target == target), "{target}");
        }
    }

    /// Deleting a team's request asks first, then closes its tab. A viewer isn't offered it.
    #[gpui::test]
    fn a_team_request_is_deleted_after_a_question(cx: &mut TestAppContext) {
        let refuse = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let refused = refuse.clone();
        let server =
            TestServer::start(
                move |seen| match (seen.method.as_str(), seen.target.as_str()) {
                    ("GET", "/api/requests/r1") => Reply::json(200, TEAM_REQUEST),
                    ("DELETE", "/api/requests/r1")
                        if refused.swap(false, std::sync::atomic::Ordering::SeqCst) =>
                    {
                        Reply::json(500, r#"{"error":"try later"}"#)
                    }
                    ("DELETE", "/api/requests/r1") => Reply::json(204, ""),
                    ("GET", "/api/collections" | "/api/requests/r1/examples") => {
                        Reply::json(200, "[]")
                    }
                    _ => Reply::json(404, r#"{"error":"not found"}"#),
                },
            );
        let (app, mut cx) = open_team(&server, cx);
        let me = |can_edit: bool, cx: &mut VisualTestContext| {
            app.update(cx, |app, cx| {
                let me = format!(r#"{{"name":"Alex","email":"a@b.c","canEdit":{can_edit}}}"#);
                app.me = super::Load::Ready((serde_json::from_str(&me).unwrap(), vec![]));
                app.menu = Some(super::Menu::Request);
                cx.notify();
            });
            frame(cx);
        };
        me(false, &mut cx);
        assert!(cx.debug_bounds("editor-delete").is_none(), "not a viewer's");
        app.update(&mut cx, |app, cx| {
            app.menu = Some(super::Menu::NewItem);
            cx.notify();
        });
        frame(&mut cx);
        assert!(cx.debug_bounds("new-import").is_none(), "nor is importing");
        let imports = |view: View, cx: &mut VisualTestContext| {
            app.update(cx, |app, cx| {
                app.menu = None;
                app.view = view;
                cx.notify();
            });
            frame(cx);
            cx.debug_bounds("import-api").is_some()
        };
        assert!(!imports(View::Apis, &mut cx), "nor an API");
        me(true, &mut cx);
        assert!(imports(View::Apis, &mut cx));
        imports(View::Requests, &mut cx);
        me(true, &mut cx);
        server.drain();
        let deletes = || {
            let seen = server.drain();
            seen.iter().filter(|s| s.method == "DELETE").count()
        };
        click_on("editor-delete", &mut cx);
        assert_eq!(deletes(), 0, "asks first");

        // Refused: the dialog says why, and the tab stays.
        click_on("request-delete-ok", &mut cx);
        frame(&mut cx);
        assert_eq!(deletes(), 1);
        app.update(&mut cx, |app, _| {
            assert!(app.dialog.is_some());
            assert_eq!(app.editors.len(), 2);
        });

        click_on("request-delete-ok", &mut cx);
        frame(&mut cx);
        assert_eq!(deletes(), 1);
        app.update(&mut cx, |app, _| {
            assert!(app.dialog.is_none());
            assert!(app.editors.iter().all(|e| e.id != "r1"), "its tab closes");
        });
    }

    /// #1207: a team's collection is renamed and deleted from its menu; a refusal is said
    /// where it was asked, an API has Open in Design and Open docs instead, and a viewer
    /// changes nothing.
    #[gpui::test]
    fn a_team_collection_is_renamed_and_deleted_from_its_menu(cx: &mut TestAppContext) {
        use std::sync::atomic::{AtomicBool, Ordering};
        let refuse = std::sync::Arc::new(AtomicBool::new(true));
        let refused = refuse.clone();
        let server = TestServer::start(move |seen| {
            let no = || Reply::json(500, r#"{"error":"try later"}"#);
            match (seen.method.as_str(), seen.target.as_str()) {
                ("GET", "/api/requests/r1") => Reply::json(200, TEAM_REQUEST),
                ("PATCH" | "DELETE", "/api/collections/c1") => {
                    if refused.swap(false, Ordering::SeqCst) {
                        no()
                    } else {
                        Reply::json(200, "{}")
                    }
                }
                ("GET", "/api/collections") => Reply::json(
                    200,
                    r#"[{"id":"c1","name":"Users API","kind":"collection","folders":[{"name":"Users",
                        "requests":[{"id":"r1","name":"List users","method":"GET"}]}]},
                        {"id":"a1","name":"Billing","kind":"api","folders":[]}]"#,
                ),
                ("GET", "/api/requests/r1/examples") => Reply::json(200, "[]"),
                _ => Reply::json(404, r#"{"error":"not found"}"#),
            }
        });
        let (app, mut cx) = open_team(&server, cx);
        app.update(&mut cx, |app, cx| {
            app.reload_collections(cx);
        });
        frame(&mut cx);
        let menu = |id: &str, can_edit: bool, cx: &mut VisualTestContext| {
            app.update(cx, |app, cx| {
                let me = format!(r#"{{"name":"Alex","email":"a@b.c","canEdit":{can_edit}}}"#);
                app.me = super::Load::Ready((serde_json::from_str(&me).unwrap(), vec![]));
                app.view = View::Requests;
                app.transfer.menu = Some(id.into());
                cx.notify();
            });
            frame(cx);
        };
        menu("c1", false, &mut cx);
        assert!(cx.debug_bounds("cm-rename-c1").is_none(), "not a viewer's");
        assert!(cx.debug_bounds("cm-delete-c1").is_none());
        menu("a1", true, &mut cx);
        assert!(cx.debug_bounds("cm-design-a1").is_some());
        assert!(cx.debug_bounds("cm-docs-a1").is_some());
        assert!(cx.debug_bounds("cm-rename-a1").is_none(), "the APIs page's");

        let sent = |method: &str| {
            let seen = server.drain();
            seen.iter().filter(|s| s.method == method).count()
        };
        // Low in a short window the menu opens above its button: all of it can be reached,
        // and a second click on the button lands on no row.
        cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(380.)));
        menu("c1", true, &mut cx);
        frame(&mut cx);
        let last = cx.debug_bounds("cm-delete-c1").expect("the last row");
        let button = cx.debug_bounds("cm-button-c1").expect("its button");
        assert!(last.bottom() <= button.top(), "{last:?} {button:?}");
        assert!(last.left() >= button.right(), "{last:?} {button:?}");
        click_on("cm-button-c1", &mut cx);
        app.update(&mut cx, |app, _| {
            assert!(app.transfer.menu.is_none(), "closes");
            assert!(app.dialog.is_none(), "and runs nothing");
        });
        cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(280.)));
        menu("c1", true, &mut cx);
        frame(&mut cx);
        let button = cx.debug_bounds("cm-button-c1").expect("its button");
        let row = cx.debug_bounds("cm-delete-c1").expect("the last row");
        assert!(row.left() >= button.right(), "{row:?} {button:?}");
        click_on("cm-button-c1", &mut cx);
        cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));

        menu("c1", true, &mut cx);
        server.drain();
        click_on("cm-rename-c1", &mut cx);
        let name = app.update(&mut cx, |app, _| app.local.name.clone());
        set(&name, "People", &mut cx);
        click_on("local-name-save", &mut cx);
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert!(app.local.naming.is_some(), "stays, saying why");
            assert_eq!(
                app.versions.note.as_deref(),
                Some("Couldn't rename: try later")
            );
        });
        click_on("local-name-save", &mut cx);
        frame(&mut cx);
        assert_eq!(sent("PATCH"), 2);
        app.update(&mut cx, |app, _| {
            assert!(app.local.naming.is_none());
            let e = app.editors.iter().find(|e| e.id == "r1").unwrap();
            assert_eq!(e.api, "People", "the tab's crumb");
        });

        refuse.store(true, Ordering::SeqCst);
        menu("c1", true, &mut cx);
        click_on("cm-delete-c1", &mut cx);
        assert_eq!(sent("DELETE"), 0, "asks first");
        click_on("collection-delete-ok", &mut cx);
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert!(app.dialog.is_some());
            assert_eq!(app.editors.len(), 2);
        });
        click_on("collection-delete-ok", &mut cx);
        frame(&mut cx);
        assert_eq!(sent("DELETE"), 2);
        app.update(&mut cx, |app, _| {
            assert!(app.dialog.is_none());
            assert!(app.editors.iter().all(|e| e.id != "r1"), "its tab closes");
        });
    }

    #[gpui::test]
    fn opening_a_team_request_fetches_it_and_gives_it_a_tab(cx: &mut TestAppContext) {
        let server = team_server();
        let (app, mut cx) = open_team(&server, cx);
        app.update(&mut cx, |app, _| {
            assert_eq!(app.opening, None);
            assert_eq!((app.editors.len(), app.active), (2, 1));
            let e = &app.editors[1];
            assert!(e.origin == Origin::Team);
            assert_eq!((e.api.as_str(), e.folder.as_str()), ("Users API", "Users"));
        });
        let expected: RequestDoc = serde_json::from_str(TEAM_REQUEST).unwrap();
        // Untouched, it is exactly what the server sent, unknown fields included.
        assert_eq!(draft(&app, &mut cx), expected);
        assert!(!dirty(&app, &mut cx));

        // Opening it again switches to its tab without another fetch.
        app.update(&mut cx, |app, cx| {
            app.active = 0;
            app.open_team("r1".into(), "Users API".into(), "Users".into(), cx);
            assert_eq!((app.editors.len(), app.active), (2, 1));
        });
        frame(&mut cx);
        assert!(
            !server
                .drain()
                .iter()
                .any(|s| s.target == "/api/requests/r1")
        );
    }

    #[gpui::test]
    fn a_team_request_that_cannot_be_fetched_shows_the_servers_message(cx: &mut TestAppContext) {
        let server = team_server();
        let (app, mut cx) = open(vec![users()], cx);
        let client = Client::new(&server.url, Some("tok".into())).unwrap();
        app.update(&mut cx, |app, cx| {
            app.client = Some(client);
            app.open_team("gone".into(), "Users API".into(), "Users".into(), cx);
        });
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert_eq!(app.opening, None);
            assert_eq!(app.banner.as_deref(), Some("not found"));
            assert_eq!(app.editors.len(), 1);
        });
    }

    #[gpui::test]
    fn a_team_request_is_sent_by_the_server_with_the_edits(cx: &mut TestAppContext) {
        let server = team_server();
        let (app, mut cx) = open_team(&server, cx);
        let (url, key, value) = app.update(&mut cx, |app, _| {
            let e = &app.editors[1];
            (
                e.url.clone(),
                e.params[1].key.clone(),
                e.params[1].value.clone(),
            )
        });
        set(&url, "{{base_url}}/v2/users", &mut cx);
        set(&key, "role", &mut cx);
        set(&value, "admin", &mut cx);
        frame(&mut cx);
        app.update(&mut cx, |app, cx| {
            app.active_env = Some("env-1".into());
            app.send_active(cx);
        });
        frame(&mut cx);

        let seen = server
            .drain()
            .into_iter()
            .find(|s| s.method == "POST")
            .expect("the send reached the server");
        assert_eq!(seen.target, "/api/requests/r1/send");
        assert_eq!(seen.header("authorization"), Some("Bearer tok"));
        let body = seen.json();
        assert_eq!(body["environmentId"], "env-1");
        assert_eq!(body["draft"]["url"], "{{base_url}}/v2/users");
        assert_eq!(
            body["draft"]["params"],
            serde_json::json!([
                { "key": "limit", "value": "20", "enabled": true },
                { "key": "role", "value": "admin", "enabled": true }
            ])
        );
        // What the desktop doesn't edit goes along unchanged.
        assert_eq!(body["draft"]["apiId"], "a1");
        assert_eq!(body["draft"]["settings"]["timeoutMs"], 500);
        app.update(&mut cx, |app, _| {
            let Load::Ready(r) = &app.editors[1].result else {
                panic!("the response should be shown");
            };
            assert_eq!((r.status, r.status_text.as_str()), (201, "Created"));
            assert_eq!(r.body, "{\n  \"a\": 1\n}");
        });
    }

    #[gpui::test]
    fn the_tree_shows_an_open_tabs_unsaved_method_like_the_web(cx: &mut TestAppContext) {
        let server = team_server();
        let (app, mut cx) = open_team(&server, cx);
        app.update(&mut cx, |app, _| {
            let saved = app.editors[1].doc.method.clone();
            for m in ["POST", "GET", "DELETE"] {
                app.editors[1].method = m.into();
                assert_eq!(app.tree_method(Origin::Team, "r1", &saved), m);
            }
            // Another request, or a local one with the same id, keeps its saved method.
            assert_eq!(app.tree_method(Origin::Team, "r2", "PUT"), "PUT");
            assert_eq!(app.tree_method(Origin::Local, "r1", "GET"), "GET");
        });
    }

    /// ⌘Q as the key and the menu send it: an action to the focused window.
    /// ⌘Q or the menu's Quit, as the app handles it (`init_zoom`'s action).
    fn press_quit(_app: &Entity<RequaraApp>, cx: &mut VisualTestContext) {
        frame(cx);
        cx.update(|_, cx| super::on_quit(cx));
        frame(cx);
    }

    #[gpui::test]
    fn quit_with_nothing_focused_still_saves_local_edits(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let id = app.ws.requests().next().unwrap().id.clone();
                app.open_local(&id, window, cx);
            })
        });
        let url = app.update(&mut cx, |app, _| app.editors[app.active].url.clone());
        set(&url, "https://no-focus.test", &mut cx);
        cx.update(|window, cx| window.blur(cx));
        frame(&mut cx);
        assert!(
            cx.update(|window, cx| window.focused(cx).is_none()),
            "nothing has the focus"
        );
        // The action as `init_zoom` binds it, dispatched with nothing focused.
        cx.update(|_, cx| {
            cx.on_action(|_: &super::Quit, cx| super::on_quit(cx));
        });
        cx.update(|window, cx| window.dispatch_action(Box::new(super::Quit), cx));
        frame(&mut cx);
        app.update(&mut cx, |app, _| assert!(app.quit_requested));
        assert_eq!(saved_requests()[0].url, "https://no-focus.test");
    }

    #[gpui::test]
    fn duplicate_copies_unsaved_edits_and_leaves_the_original_tab_edited(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        let id = app.update(&mut cx, |app, _| {
            app.ws.requests().next().unwrap().id.clone()
        });
        cx.update(|window, cx| app.update(cx, |app, cx| app.open_local(&id, window, cx)));
        let url = app.update(&mut cx, |app, _| app.editors[app.active].url.clone());
        set(&url, "https://unsaved-edit.test", &mut cx);
        cx.update(|window, cx| app.update(cx, |app, cx| app.duplicate_local(&id, window, cx)));
        frame(&mut cx);
        app.update(&mut cx, |app, cx| {
            let copy = app.editor().unwrap();
            assert_ne!(copy.id, id, "the copy is in front");
            assert_eq!(copy.url.read(cx).value(), "https://unsaved-edit.test");
            let orig = app.editors.iter().find(|e| e.id == id).unwrap();
            assert!(orig.is_dirty(cx), "the original keeps its unsaved edit");
        });
        let saved = saved_requests();
        let orig = saved.iter().find(|r| r.id == id).unwrap();
        assert_ne!(
            orig.url, "https://unsaved-edit.test",
            "not saved by the copy"
        );
        assert!(saved.iter().any(|r| r.url == "https://unsaved-edit.test"));
    }

    #[gpui::test]
    fn quit_with_nothing_edited_quits_at_once(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        press_quit(&app, &mut cx);
        // The window's own handler took it (the global one would end the test app).
        app.update(&mut cx, |app, _| {
            assert!(app.quit_requested && !app.quitting)
        });
    }

    #[gpui::test]
    fn quit_saves_edited_local_tabs_first(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let id = app.ws.requests().next().unwrap().id.clone();
                app.open_local(&id, window, cx);
            })
        });
        let url = app.update(&mut cx, |app, _| app.editors[app.active].url.clone());
        set(&url, "https://saved-on-quit.test", &mut cx);
        assert!(dirty(&app, &mut cx));
        press_quit(&app, &mut cx);
        app.update(&mut cx, |app, _| assert!(app.quit_requested));
        assert_eq!(saved_requests()[0].url, "https://saved-on-quit.test");
    }

    #[gpui::test]
    fn quit_with_a_dirty_team_tab_asks_first(cx: &mut TestAppContext) {
        let server = team_server();
        let (app, mut cx) = open_team(&server, cx);
        let name = app.update(&mut cx, |app, _| app.editors[1].name.clone());
        set(&name, "List all users", &mut cx);
        app.update(&mut cx, |app, _| app.active = 0);
        press_quit(&app, &mut cx);
        app.update(&mut cx, |app, _| {
            // Not quit: the tab with edits is shown with the unsaved-changes strip.
            assert!(app.quitting && !app.quit_requested);
            assert_eq!(app.confirm_close.as_deref(), Some("r1"));
            assert_eq!(app.active, 1, "the edited tab is brought to the front");
            assert_eq!(app.editors.len(), 2);
        });
        // Keep editing: the quit is off, and closing a tab later doesn't quit.
        app.update(&mut cx, |app, cx| app.keep_editing(cx));
        app.update(&mut cx, |app, cx| {
            assert!(!app.quitting && app.confirm_close.is_none());
            app.close_tab("r1", true, cx);
            assert!(!app.quit_requested);
        });
    }

    #[gpui::test]
    fn the_close_button_with_a_dirty_team_tab_asks_first(cx: &mut TestAppContext) {
        let server = team_server();
        let (app, mut cx) = open_team(&server, cx);
        let name = app.update(&mut cx, |app, _| app.editors[1].name.clone());
        set(&name, "List all users", &mut cx);
        app.update(&mut cx, |app, _| app.active = 0);
        frame(&mut cx);
        let closes = cx.update(|_, cx| super::on_close_request(cx));
        frame(&mut cx);
        assert!(!closes, "the window stays open");
        app.update(&mut cx, |app, cx| {
            assert!(app.quitting && !app.quit_requested);
            assert_eq!(app.confirm_close.as_deref(), Some("r1"));
            assert_eq!(app.active, 1, "the edited tab is brought to the front");
            // Discard: nothing edited is left, so the app ends.
            app.close_tab("r1", true, cx);
            assert!(app.quit_requested);
        });
    }

    #[gpui::test]
    fn the_close_button_saves_local_edits_and_ends_the_app(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let id = app.ws.requests().next().unwrap().id.clone();
                app.open_local(&id, window, cx);
            })
        });
        let url = app.update(&mut cx, |app, _| app.editors[app.active].url.clone());
        set(&url, "https://saved-on-close.test", &mut cx);
        frame(&mut cx);
        cx.update(|_, cx| super::on_close_request(cx));
        app.update(&mut cx, |app, _| assert!(app.quit_requested));
        assert_eq!(saved_requests()[0].url, "https://saved-on-close.test");
    }

    #[gpui::test]
    fn discard_on_quit_quits_once_nothing_edited_is_left(cx: &mut TestAppContext) {
        let server = team_server();
        let (app, mut cx) = open_team(&server, cx);
        let name = app.update(&mut cx, |app, _| app.editors[1].name.clone());
        set(&name, "List all users", &mut cx);
        press_quit(&app, &mut cx);
        // Discard on the strip.
        app.update(&mut cx, |app, cx| {
            app.close_tab("r1", true, cx);
            assert!(app.quit_requested, "nothing edited is left");
        });
    }

    #[gpui::test]
    fn signing_out_calls_off_a_waiting_quit(cx: &mut TestAppContext) {
        let server = team_server();
        let (app, mut cx) = open_team(&server, cx);
        let name = app.update(&mut cx, |app, _| app.editors[1].name.clone());
        set(&name, "List all users", &mut cx);
        press_quit(&app, &mut cx);
        app.update(&mut cx, |app, cx| {
            assert!(app.quitting);
            app.signed_out(None, cx);
            assert!(!app.quitting);
            // Closing a tab afterwards doesn't quit.
            let id = app.editors[0].id.clone();
            app.close_tab(&id, true, cx);
            assert!(!app.quit_requested);
        });
    }

    #[gpui::test]
    fn a_dirty_team_tab_asks_before_closing_and_saving_goes_to_the_server(cx: &mut TestAppContext) {
        let server = team_server();
        let (app, mut cx) = open_team(&server, cx);
        let name = app.update(&mut cx, |app, _| app.editors[1].name.clone());
        set(&name, "List all users", &mut cx);
        app.update(&mut cx, |app, cx| {
            app.close_tab("r1", false, cx);
            assert_eq!(app.confirm_close.as_deref(), Some("r1"));
            assert_eq!(app.editors.len(), 2);
        });

        app.update(&mut cx, |app, cx| app.save_active(cx));
        frame(&mut cx);
        let put = server
            .drain()
            .into_iter()
            .find(|s| s.method == "PUT")
            .expect("the save reached the server");
        assert_eq!(put.target, "/api/requests/r1");
        assert_eq!(put.json()["name"], "List all users");
        assert!(!dirty(&app, &mut cx));
        // Nothing of the organization's is written to this computer.
        assert_eq!(saved_requests().len(), 1);

        // A timeout typed and saved in this tab, then cleared, is saved as 0.
        let timeout = app.update(&mut cx, |app, _| {
            app.editors[1].settings.remove("timeoutMs");
            app.editors[1].timeout.clone()
        });
        set(&timeout, "5000", &mut cx);
        app.update(&mut cx, |app, cx| app.save_active(cx));
        frame(&mut cx);
        set(&timeout, "", &mut cx);
        app.update(&mut cx, |app, cx| app.save_active(cx));
        frame(&mut cx);
        let puts: Vec<_> = server
            .drain()
            .into_iter()
            .filter(|s| s.method == "PUT")
            .map(|s| s.json()["settings"]["timeoutMs"].clone())
            .collect();
        assert_eq!(puts, [serde_json::json!(5000), serde_json::json!(0)]);
        assert!(!dirty(&app, &mut cx));

        app.update(&mut cx, |app, cx| {
            app.close_tab("r1", false, cx);
            assert_eq!(app.confirm_close, None);
            assert_eq!(app.editors.len(), 1);
        });
    }

    /// A server whose account has `count` team workspaces, w01 the current one.
    fn workspaces_server(count: usize) -> TestServer {
        let list: Vec<_> = (1..=count)
            .map(|i| serde_json::json!({"id": format!("w{i:02}"), "name": format!("Team {i:02}"), "role": "editor"}))
            .collect();
        let list = serde_json::to_string(&list).unwrap();
        TestServer::start(
            move |seen| match (seen.method.as_str(), seen.target.as_str()) {
                ("GET", "/api/me") => Reply::json(
                    200,
                    r#"{"name":"Alex","email":"alex@example.test","workspaceId":"w01"}"#,
                ),
                ("GET", "/api/workspaces") => Reply::json(200, &list),
                ("GET", "/api/environments") => Reply::json(200, r#"{"items":[],"activeId":""}"#),
                ("GET", "/api/instance") => Reply::json(200, "{}"),
                ("PATCH", "/api/me/preferences") => Reply::json(200, "{}"),
                ("GET", _) => Reply::json(200, "[]"),
                _ => Reply::json(404, r#"{"error":"not found"}"#),
            },
        )
    }

    /// The app signed in to `server`, in a window of the given size.
    fn open_signed_in(
        server: &TestServer,
        size: (f32, f32),
        cx: &mut TestAppContext,
    ) -> (Entity<RequaraApp>, VisualTestContext) {
        let (app, mut cx) = open(vec![users()], cx);
        cx.simulate_resize(gpui::size(gpui::px(size.0), gpui::px(size.1)));
        let client = Client::new(&server.url, Some("tok".into())).unwrap();
        app.update(&mut cx, |app, cx| {
            app.client = Some(client);
            app.load_organization(cx);
        });
        frame(&mut cx);
        frame(&mut cx);
        app.update(&mut cx, |app, _| assert!(app.me.ready().is_some()));
        (app, cx)
    }

    /// Where the workspace menu's panel is, and its row `ix` (0 is "This
    /// computer", 1 the "Team workspaces" heading, 2 the first team workspace).
    fn ws_menu(
        app: &Entity<RequaraApp>,
        ix: usize,
        cx: &mut VisualTestContext,
    ) -> (gpui::Bounds<gpui::Pixels>, gpui::Bounds<gpui::Pixels>) {
        app.update(cx, |app, _| {
            // The handle keeps each row's place in the list; scrolling moves it.
            let row = app.ws_scroll.bounds_for_item(ix).expect("the row is drawn");
            (app.ws_scroll.bounds(), row + app.ws_scroll.offset())
        })
    }

    /// Opens the workspace menu with a click on its button; returns the button's bounds.
    fn open_workspace_menu(
        app: &Entity<RequaraApp>,
        cx: &mut VisualTestContext,
    ) -> gpui::Bounds<gpui::Pixels> {
        let button = app.update(cx, |app, _| app.ws_spot.get());
        cx.simulate_click(button.center(), gpui::Modifiers::default());
        frame(cx);
        app.update(cx, |app, _| {
            assert!(app.menu == Some(super::Menu::Workspace))
        });
        button
    }

    /// At the default window size and at the smallest one the app allows (main.rs).
    const WINDOW_SIZES: [(f32, f32); 2] =
        [(1440., 900.), (super::MIN_WINDOW_W, super::MIN_WINDOW_H)];

    #[gpui::test]
    fn a_long_workspace_menu_stays_in_the_window_and_scrolls_to_every_workspace(
        cx: &mut TestAppContext,
    ) {
        for (w, h) in WINDOW_SIZES {
            let server = workspaces_server(30);
            let (app, mut cx) = open_signed_in(&server, (w, h), cx);
            let button = open_workspace_menu(&app, &mut cx);
            // Row 31 is the 30th team workspace, the last row.
            let (panel, first) = ws_menu(&app, 0, &mut cx);
            let (_, last) = ws_menu(&app, 31, &mut cx);

            // Below its button and inside the window, with the web's 8px margin.
            assert!(panel.top() >= button.bottom(), "{panel:?} {button:?}");
            assert!(panel.left() >= gpui::px(0.) && panel.right() <= gpui::px(w));
            assert!(panel.bottom() <= gpui::px(h - 8.), "{panel:?} in {w}x{h}");
            // The list starts at its top: the first row is in view, the last is not.
            assert!(first.top() >= panel.top() && first.bottom() <= panel.bottom());
            assert!(last.top() >= panel.bottom(), "{last:?} below {panel:?}");
            // The rows leave the web's gutter for the scrollbar on the right.
            assert_eq!(
                panel.right() - first.right(),
                gpui::px(4. + super::style::MENU_BAR_GUTTER),
                "{first:?} in {panel:?}"
            );

            // Scrolling brings the last workspace into view, and it can be chosen.
            cx.simulate_event(gpui::ScrollEvent {
                position: panel.center(),
                delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-5000.))),
                ..Default::default()
            });
            frame(&mut cx);
            let (panel, last) = ws_menu(&app, 31, &mut cx);
            assert!(
                last.top() >= panel.top() && last.bottom() <= panel.bottom(),
                "{last:?} in {panel:?}"
            );
            assert_eq!(last.size.height, gpui::px(30.), "rows keep their height");
            server.drain();
            cx.simulate_click(last.center(), gpui::Modifiers::default());
            frame(&mut cx);
            app.update(&mut cx, |app, _| assert!(app.menu.is_none()));
            let sent = server.drain();
            let switch = sent
                .iter()
                .find(|s| s.method == "PATCH")
                .expect("the choice goes to the server");
            assert_eq!(switch.target, "/api/me/preferences");
            assert_eq!(switch.json()["workspaceId"], "w30");
        }
    }

    #[gpui::test]
    fn signed_out_the_switcher_is_named_this_computer(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        frame(&mut cx);
        assert!(
            cx.debug_bounds("ws-button:This computer").is_some(),
            "the closed button says \"This computer\""
        );
        open_workspace_menu(&app, &mut cx);
        // The menu's first row is "This computer"; the old heading is gone.
        let (_, first) = ws_menu(&app, 0, &mut cx);
        let label = cx
            .debug_bounds("ws-row:This computer")
            .expect("the menu has a \"This computer\" row");
        assert!(first.contains(&label.center()), "{label:?} in {first:?}");
        assert!(cx.debug_bounds("menu-label:On this computer").is_none());
        assert!(cx.debug_bounds("menu-label:Team workspaces").is_some());
    }

    /// Presses and releases `key`: GPUI makes a click out of Enter/Space only
    /// on the key-up, which `simulate_keystrokes` doesn't send.
    fn press(key: &'static str, cx: &mut VisualTestContext) {
        cx.simulate_keystrokes(key);
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
        });
        frame(cx);
    }

    fn focus_ws_button(app: &Entity<RequaraApp>, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            let h = app.read(cx).ws_focus.clone();
            window.focus(&h, cx);
        });
        frame(cx);
    }

    #[gpui::test]
    fn the_switcher_opens_and_closes_from_the_keyboard(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        frame(&mut cx);
        focus_ws_button(&app, &mut cx);
        press("enter", &mut cx);
        cx.update(|window, cx| {
            let app = app.read(cx);
            assert!(app.menu == Some(super::Menu::Workspace));
            assert!(
                app.ws_local_focus.is_focused(window),
                "focus moves into the menu"
            );
        });
        // "This computer" is the current choice: Space chooses it and closes the menu.
        press("space", &mut cx);
        cx.update(|window, cx| {
            let app = app.read(cx);
            assert!(app.menu.is_none());
            assert!(
                app.ws_focus.is_focused(window),
                "focus goes back to the button"
            );
        });
    }

    #[gpui::test]
    fn enter_on_the_switcher_closes_an_open_menu(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![users()], cx);
        frame(&mut cx);
        let button = open_workspace_menu(&app, &mut cx);
        // A mouse click opens the menu and focuses the button, without moving focus.
        cx.update(|window, cx| {
            let app = app.read(cx);
            assert!(
                app.ws_focus.is_focused(window),
                "the click focuses the button"
            );
            assert!(!app.ws_local_focus.is_focused(window));
        });
        for key in ["enter", "space"] {
            focus_ws_button(&app, &mut cx);
            press(key, &mut cx);
            app.update(&mut cx, |app, _| {
                assert!(app.menu.is_none(), "{key} closes the menu")
            });
            // And a click opens it again.
            cx.simulate_click(button.center(), gpui::Modifiers::default());
            frame(&mut cx);
            app.update(&mut cx, |app, _| {
                assert!(
                    app.menu == Some(super::Menu::Workspace),
                    "a click reopens it"
                )
            });
        }
    }

    #[gpui::test]
    fn signed_in_enter_keeps_focus_on_the_switcher(cx: &mut TestAppContext) {
        let server = workspaces_server(2);
        let (app, mut cx) = open_signed_in(&server, WINDOW_SIZES[0], cx);
        focus_ws_button(&app, &mut cx);
        press("enter", &mut cx);
        cx.update(|window, cx| {
            let app = app.read(cx);
            assert!(app.menu == Some(super::Menu::Workspace));
            assert!(
                app.ws_local_focus.is_focused(window),
                "focus moves into the menu, onto \"This computer\""
            );
        });
        // Enter on that row does nothing signed in.
        press("enter", &mut cx);
        app.update(&mut cx, |app, _| {
            assert!(
                app.menu == Some(super::Menu::Workspace),
                "Enter does nothing here"
            )
        });
        press("escape", &mut cx);
        app.update(&mut cx, |app, _| assert!(app.menu.is_none()));
    }

    /// Tab cycles the switcher's rows in order; Enter on a team row switches to it.
    #[gpui::test]
    fn every_switcher_row_takes_the_keyboard(cx: &mut TestAppContext) {
        let server = workspaces_server(2);
        let (app, mut cx) = open_signed_in(&server, WINDOW_SIZES[0], cx);
        focus_ws_button(&app, &mut cx);
        press("enter", &mut cx);
        cx.update(|window, cx| {
            assert!(
                app.read(cx).ws_local_focus.is_focused(window),
                "the local row"
            );
        });
        press("tab", &mut cx);
        cx.update(|window, cx| {
            let app = app.read(cx);
            assert!(
                app.ws_row_focus[0].is_focused(window),
                "the first team workspace"
            );
        });
        press("tab", &mut cx);
        cx.update(|window, cx| {
            let app = app.read(cx);
            assert!(
                app.ws_row_focus[1].is_focused(window),
                "the second team workspace"
            );
        });
        // The last row wraps to the first: focus stays in the menu.
        press("tab", &mut cx);
        cx.update(|window, cx| {
            assert!(
                app.read(cx).ws_local_focus.is_focused(window),
                "wraps to the first row"
            );
        });
        press("shift-tab", &mut cx);
        cx.update(|window, cx| {
            let app = app.read(cx);
            assert!(
                app.ws_row_focus[1].is_focused(window),
                "Shift+Tab goes back"
            );
        });
        press("enter", &mut cx);
        app.update(&mut cx, |app, _| {
            // The switch itself goes to the server; the menu closing shows Enter ran the row.
            assert!(app.menu.is_none(), "Enter on a team row closes the menu");
        });
        cx.update(|window, cx| {
            assert!(
                app.read(cx).ws_focus.is_focused(window),
                "focus goes back to the button"
            );
        });
    }

    /// An organization whose list of collections changes: an import adds to it, a saved request
    /// takes its new name there, and `rename` stands in for a change made on the web.
    fn changing_server() -> (TestServer, std::sync::Arc<std::sync::Mutex<String>>) {
        let name = std::sync::Arc::new(std::sync::Mutex::new("List users".to_string()));
        let (shown, moved) = (name.clone(), std::cell::Cell::new(false));
        let server = TestServer::start(move |seen| {
            match (seen.method.as_str(), seen.target.as_str()) {
                ("GET", "/api/me") => Reply::json(
                    200,
                    r#"{"name":"Alex","email":"alex@example.test","workspaceId":"w01"}"#,
                ),
                ("GET", "/api/environments") => Reply::json(200, r#"{"items":[],"activeId":""}"#),
                ("GET", "/api/instance") => Reply::json(200, "{}"),
                ("GET", "/api/collections") => {
                    let mut list = vec![serde_json::json!({
                        "id": "c1", "name": "Users API", "kind": "collection",
                        "folders": [{"id": "f1", "name": "Users", "requests": [
                            {"id": "r1", "name": *shown.lock().unwrap(), "method": "GET"}]}],
                    })];
                    if moved.get() {
                        list.push(serde_json::json!({"id": "moved", "name": "My requests",
                            "kind": "collection", "folders": []}));
                    }
                    Reply::json(200, &serde_json::to_string(&list).unwrap())
                }
                ("GET", "/api/requests/r1") => Reply::json(200, TEAM_REQUEST),
                ("PUT", "/api/requests/r1") => {
                    // The list is asked for while the save runs, if it doesn't wait for it.
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    *shown.lock().unwrap() = seen.json()["name"].as_str().unwrap().to_string();
                    Reply::json(200, &seen.body)
                }
                ("POST", "/api/collections/import") => {
                    moved.set(true);
                    Reply::json(201, r#"{"id":"moved","name":"My requests","requests":1}"#)
                }
                ("GET", _) => Reply::json(200, "[]"),
                _ => Reply::json(404, r#"{"error":"not found"}"#),
            }
        });
        (server, name)
    }

    /// The names of the organization's collections, and of the first one's requests.
    fn team_tree(
        app: &Entity<RequaraApp>,
        cx: &mut VisualTestContext,
    ) -> (Vec<String>, Vec<String>) {
        app.update(cx, |app, _| {
            let cols = app.collections.ready().expect("the list is loaded");
            let requests = cols[0].folders.iter().flat_map(|f| &f.requests);
            (
                cols.iter().map(|c| c.name.clone()).collect(),
                requests.map(|r| r.name.clone()).collect(),
            )
        })
    }

    /// Clicks the middle of what a debug selector names.
    pub(super) fn click_on(selector: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(selector).expect(selector).center();
        cx.simulate_mouse_move(at, None, gpui::Modifiers::default());
        frame(cx);
        cx.simulate_click(at, gpui::Modifiers::default());
        frame(cx);
    }

    /// Issue #1069: signed in, a collection on this computer has its menu, and one moved from
    /// it is in the organization's list at once and no longer on this computer.
    #[gpui::test]
    fn signed_in_a_local_collection_moves_to_the_organization_from_its_menu(
        cx: &mut TestAppContext,
    ) {
        let (server, _) = changing_server();
        let (app, mut cx) = open_signed_in(&server, WINDOW_SIZES[0], cx);
        app.update(&mut cx, |app, _| {
            app.org_name = Some("Acme".into());
            assert_eq!(app.ws.collections.len(), 1);
            assert_eq!(app.editors.len(), 1, "the local request is open");
        });
        frame(&mut cx);
        click_on("local-collection-menu", &mut cx);
        click_on("move-org-item", &mut cx);
        app.update(&mut cx, |app, _| {
            let m = app.move_org.as_ref().expect("the dialog opens");
            assert_eq!((m.name.as_str(), m.org.as_str()), ("My requests", "Acme"));
        });
        app.update(&mut cx, |app, cx| app.start_move_org(cx));
        frame(&mut cx);
        frame(&mut cx);
        assert_eq!(team_tree(&app, &mut cx).0, ["Users API", "My requests"]);
        let sent = server.drain();
        let import = (sent.iter())
            .find(|s| s.target == "/api/collections/import")
            .expect("the import");
        assert_eq!(import.json()["format"], "requara");
        app.update(&mut cx, |app, _| {
            assert!(app.move_org.is_none(), "the dialog closes");
            assert_eq!(app.ws.requests().count(), 0);
            assert!(app.editors.is_empty(), "its tab goes with it");
            assert_eq!(
                app.extras.toast.as_deref(),
                Some("Moved My requests to Acme")
            );
        });
    }

    /// Issue #1069: a tab with unsaved edits stays open when its request moves.
    #[gpui::test]
    fn a_move_keeps_a_tab_with_unsaved_edits(cx: &mut TestAppContext) {
        let (server, _) = changing_server();
        let (app, mut cx) = open_signed_in(&server, WINDOW_SIZES[0], cx);
        let url = app.update(&mut cx, |app, _| app.editors[0].url.clone());
        set(&url, "https://api.fieldline.example/v9", &mut cx);
        app.update(&mut cx, |app, cx| {
            let id = app.ws.collections[0].id.clone();
            app.open_move_org(&id, cx);
            app.start_move_org(cx);
        });
        frame(&mut cx);
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert!(app.move_org.is_none());
            assert_eq!(app.editors.len(), 1);
        });
        assert_eq!(draft(&app, &mut cx).url, "https://api.fieldline.example/v9");
    }

    /// Issue #1069: the list is loaded after the save has finished, so it has the new name.
    #[gpui::test]
    fn the_sidebar_shows_the_new_name_after_a_save(cx: &mut TestAppContext) {
        let (server, _) = changing_server();
        let (app, mut cx) = open_signed_in(&server, WINDOW_SIZES[0], cx);
        app.update(&mut cx, |app, cx| {
            app.open_team("r1".into(), "Users API".into(), "Users".into(), cx)
        });
        frame(&mut cx);
        frame(&mut cx);
        server.drain();
        let name = app.update(&mut cx, |app, _| app.editors[1].name.clone());
        set(&name, "List people", &mut cx);
        app.update(&mut cx, |app, cx| app.save_active(cx));
        frame(&mut cx);
        frame(&mut cx);
        assert_eq!(team_tree(&app, &mut cx).1, ["List people"]);
        let order: Vec<_> = server
            .drain()
            .into_iter()
            .filter(|s| s.method == "PUT" || s.target == "/api/collections")
            .map(|s| s.method)
            .collect();
        assert_eq!(order, ["PUT", "GET"]);
    }

    /// Issue #1069: opening Collections shows what changed on the web; when the list can't be
    /// loaded again, the one that is shown stays.
    #[gpui::test]
    fn opening_collections_loads_the_list_again(cx: &mut TestAppContext) {
        let (server, name) = changing_server();
        let (app, mut cx) = open_signed_in(&server, WINDOW_SIZES[0], cx);
        app.update(&mut cx, |app, cx| app.open_view(View::Environments, cx));
        frame(&mut cx);
        *name.lock().unwrap() = "Renamed on the web".into();
        app.update(&mut cx, |app, cx| app.open_view(View::Requests, cx));
        frame(&mut cx);
        assert_eq!(team_tree(&app, &mut cx).1, ["Renamed on the web"]);

        app.update(&mut cx, |app, cx| {
            app.client = Some(Client::new("http://127.0.0.1:9", Some("tok".into())).unwrap());
            app.open_view(View::Requests, cx);
        });
        frame(&mut cx);
        assert_eq!(team_tree(&app, &mut cx).1, ["Renamed on the web"]);
    }

    /// Issue #1069: signed in, a cURL command imported into a collection of this computer
    /// stays on it.
    #[gpui::test]
    fn signed_in_import_curl_here_keeps_to_the_local_collection(cx: &mut TestAppContext) {
        let (server, _) = changing_server();
        let (app, mut cx) = open_signed_in(&server, WINDOW_SIZES[0], cx);
        server.drain();
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let id = app.ws.collections[0].id.clone();
                app.import_curl_into(id, "curl https://a.test/x", window, cx)
            })
        });
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert_eq!(app.ws.requests().count(), 2);
        });
        assert!(server.drain().iter().all(|s| s.method == "GET"));
    }

    /// #789: signed out, the .zip from Export as files imports as a new collection, and what
    /// a collection on this computer can't keep is named.
    #[gpui::test]
    fn signed_out_a_files_zip_imports_as_a_collection(cx: &mut TestAppContext) {
        use requara_engine::core::{files, model};
        let shared = model::Collection {
            name: "Users API".into(),
            pre_script: "pm.variables.set('a', 1)".into(),
            requests: vec![model::Request {
                name: "List".into(),
                method: "GET".into(),
                url: "https://a.test/users".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("users-api.zip");
        std::fs::write(&path, files::export_files(&shared).unwrap()).unwrap();
        let (app, mut cx) = open(vec![], cx);
        cx.update(|window, cx| app.update(cx, |app, cx| app.import_file(&path, window, cx)));
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            let c = app.ws.collections.last().unwrap();
            assert_eq!((c.name.as_str(), c.requests.len()), ("Users API", 1));
            assert_eq!(c.requests[0].url, "https://a.test/users");
            let toast = app.extras.toast.clone().unwrap();
            assert!(
                toast.starts_with("Imported Users API with 1 request."),
                "{toast}"
            );
            assert!(toast.contains("scripts were left out"), "{toast}");
        });
    }

    /// Escape closes the move dialog from its own focus, except while the move
    /// is sending (#541).
    #[gpui::test]
    fn escape_closes_the_move_dialog_except_while_it_sends(cx: &mut TestAppContext) {
        let server = workspaces_server(1);
        let (app, mut cx) = open_signed_in(&server, WINDOW_SIZES[0], cx);
        app.update(&mut cx, |app, cx| {
            let id = app.ws.collections.first().map(|c| c.id.clone());
            let id = id.expect("the fresh workspace has a collection");
            app.open_move_org(&id, cx);
        });
        frame(&mut cx);
        let close = app.read_with(&cx, |app, _| {
            app.move_org
                .as_ref()
                .expect("the dialog is open")
                .close
                .clone()
        });
        cx.update(|window, cx| window.focus(&close, cx));
        frame(&mut cx);

        // While the move sends, Escape does nothing.
        app.update(&mut cx, |app, _| {
            if let Some(m) = app.move_org.as_mut() {
                m.step = crate::app::move_org_ui::MoveStep::Moving;
            }
        });
        press("escape", &mut cx);
        app.update(&mut cx, |app, _| {
            assert!(app.move_org.is_some(), "Escape is ignored while it sends")
        });

        // Otherwise Escape closes it.
        app.update(&mut cx, |app, _| {
            if let Some(m) = app.move_org.as_mut() {
                m.step = crate::app::move_org_ui::MoveStep::Confirm;
            }
        });
        frame(&mut cx);
        cx.update(|window, cx| window.focus(&close, cx));
        frame(&mut cx);
        press("escape", &mut cx);
        app.update(&mut cx, |app, _| {
            assert!(app.move_org.is_none(), "Escape closes the dialog")
        });
    }

    /// Escape from a row closes the menu; a click outside closes it too, and in
    /// both cases focus goes back to the switcher button.
    #[gpui::test]
    fn escape_and_an_outside_click_close_the_switcher_and_return_focus(cx: &mut TestAppContext) {
        let server = workspaces_server(2);
        let (w, h) = WINDOW_SIZES[0];
        let (app, mut cx) = open_signed_in(&server, WINDOW_SIZES[0], cx);
        focus_ws_button(&app, &mut cx);
        press("enter", &mut cx);
        press("tab", &mut cx);
        press("escape", &mut cx);
        app.update(&mut cx, |app, _| {
            assert!(app.menu.is_none(), "Escape closes it")
        });
        cx.update(|window, cx| {
            assert!(
                app.read(cx).ws_focus.is_focused(window),
                "Escape returns focus"
            );
        });

        press("enter", &mut cx);
        cx.update(|window, cx| {
            assert!(app.read(cx).ws_local_focus.is_focused(window));
        });
        cx.simulate_click(
            gpui::point(gpui::px(w - 30.), gpui::px(h - 30.)),
            gpui::Modifiers::default(),
        );
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert!(app.menu.is_none(), "an outside click closes it")
        });
        cx.update(|window, cx| {
            assert!(
                app.read(cx).ws_focus.is_focused(window),
                "no focus is left on a row that is no longer drawn"
            );
        });
    }

    #[gpui::test]
    fn a_short_workspace_menu_is_as_tall_as_its_rows_and_does_not_scroll(cx: &mut TestAppContext) {
        let server = workspaces_server(2);
        let (app, mut cx) = open_signed_in(&server, WINDOW_SIZES[0], cx);
        let button = open_workspace_menu(&app, &mut cx);
        let (panel, first) = ws_menu(&app, 0, &mut cx);
        // Row 3 is the second team workspace, the last row.
        let (_, last) = ws_menu(&app, 3, &mut cx);
        assert!(panel.top() >= button.bottom());
        // Three 30px rows, a heading and the panel's padding: nowhere near the window's edge.
        assert!(panel.size.height < gpui::px(160.), "{panel:?}");
        assert!(first.top() >= panel.top() && last.bottom() <= panel.bottom());
        app.update(&mut cx, |app, _| {
            assert_eq!(app.ws_scroll.max_offset().y, gpui::px(0.));
        });
        // Nothing to scroll: no scrollbar, so no gutter either; only the panel's padding.
        assert_eq!(first.left() - panel.left(), gpui::px(4.));
        assert_eq!(
            panel.right() - first.right(),
            gpui::px(4.),
            "{first:?} in {panel:?}"
        );
    }
}
