//! The organization pages, laid out like the web app's: APIs, History,
//! Environments and Mock servers.

use super::*;
use crate::api::{ApiList, Client, HistoryItem, Mock, MockCall, Variable, is_conflict};
use crate::time;
use crate::varpatch::{VarEdit, VariablesPatch, variables_patch};
use gpui_kit::base::FocusTrapElement as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    Updated,
    Name,
    Traffic,
}

/// Screenshot mode: an environment to open and an edit to save in it.
#[cfg(feature = "screenshot")]
pub(super) struct ShotEnv {
    pub(super) name: String,
    pub(super) edit: Option<(String, String)>,
    /// A row's new kind: key, default | secret | script.
    pub(super) kind: Option<(String, String)>,
    pub(super) go: bool,
    /// "Variables haven't loaded" was printed once already.
    pub(super) waiting_logged: bool,
}

/// One editable row of an environment's variables.
struct VarRow {
    /// The variable this row was loaded from; none for a row added since.
    id: Option<String>,
    key: Entity<InputState>,
    value: Entity<InputState>,
    /// default | secret | script
    kind: String,
    enabled: bool,
}

/// Which History filter's menu is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HistoryMenu {
    Method,
    Status,
    Env,
}

/// Whether a History row passes the three filters (`None` is "All").
/// A status filter is "2xx" to "5xx", or "error" for a send that failed.
fn history_matches(
    h: &HistoryItem,
    method: Option<&str>,
    status: Option<&str>,
    env: Option<&str>,
) -> bool {
    method.is_none_or(|m| h.method.eq_ignore_ascii_case(m))
        && status.is_none_or(|s| match s {
            "error" => h.status == 0,
            class => class
                .strip_suffix("xx")
                .and_then(|d| d.parse::<i64>().ok())
                .is_some_and(|d| h.status / 100 == d),
        })
        && env.is_none_or(|e| h.env_name == e)
}

/// Whether a history entry is on screen: it matches the search and the three filters.
fn history_shown(p: &Pages, q: &str, h: &HistoryItem) -> bool {
    history_shown_with(
        p.history_method.as_deref(),
        p.history_status.as_deref(),
        p.history_env.as_deref(),
        q,
        h,
    )
}

/// The same test as `history_shown`, from the filter values, so Clear can ask it too.
fn history_shown_with(
    method: Option<&str>,
    status: Option<&str>,
    env: Option<&str>,
    q: &str,
    h: &HistoryItem,
) -> bool {
    (q.is_empty()
        || format!("{} {} {}", h.url, h.status, h.method)
            .to_lowercase()
            .contains(q))
        && history_matches(h, method, status, env)
}

/// The search box's starting text: REQUARA_SHOT_HISTORY_QUERY in a screenshot build, so a
/// run can show a search with entries (shot mode cannot type).
fn history_query() -> String {
    #[cfg(feature = "screenshot")]
    {
        std::env::var("REQUARA_SHOT_HISTORY_QUERY").unwrap_or_default()
    }
    #[cfg(not(feature = "screenshot"))]
    {
        String::new()
    }
}

pub(super) struct Pages {
    // APIs
    apis: Load<ApiList>,
    api_filter: &'static str,
    api_sort: Sort,
    api_search: Entity<InputState>,
    // Where the APIs table was drawn last frame: its width picks the columns to hide (#653).
    api_table: Spot,
    // The New API dialog (`Dialog::NewApi`), as the web's Create an API modal.
    new_api_name: Entity<InputState>,
    new_api_url: Entity<InputState>,
    new_api_version: Entity<InputState>,
    new_api_template: bool,
    new_api_error: Option<String>,
    new_api_busy: bool,
    // The Import OpenAPI dialog (`Dialog::ImportApi`): a file or a URL.
    import_api_url: Entity<InputState>,
    /// The chosen file: its name and its bytes.
    import_api_file: Option<(String, Vec<u8>)>,
    import_api_error: Option<String>,
    import_api_busy: bool,

    // History
    history: Load<Vec<HistoryItem>>,
    history_search: Entity<InputState>,
    /// The entry shown in the side panel: id, method, URL.
    pub(super) history_open: Option<(String, String, String)>,
    history_detail: Load<Resp>,
    history_request: Option<String>,
    history_tab: RespTab,
    confirm_clear: bool,
    /// The three filters: None is "All".
    history_method: Option<String>,
    history_status: Option<String>,
    history_env: Option<String>,
    history_menu: Option<HistoryMenu>,
    /// Each row's focus handle, by entry id: closing the panel returns the focus to the row.
    history_rows: HashMap<String, FocusHandle>,
    /// The entry that opened the panel, and its row.
    history_return: Option<(String, FocusHandle)>,
    /// The panel's focus trap: Tab and Shift+Tab stay inside it while it is open.
    history_panel: FocusHandle,
    /// Move the focus into the panel, or back to its row, on the next frame.
    history_focus_due: bool,
    history_restore_due: bool,

    // Environments
    env_selected: Option<String>,
    env_vars: Load<Vec<Variable>>,
    env_rows: Option<Vec<VarRow>>,
    env_saving: bool,
    env_notice: Option<String>,
    new_env: Entity<InputState>,
    env_subs: Vec<Subscription>,
    /// Screenshot mode (REQUARA_SHOT_ENV, REQUARA_SHOT_ENV_EDIT): the
    /// environment to open by name, and a `key=value` edit to make and save
    /// once `go` is set, as typing in the row and clicking Save would.
    #[cfg(feature = "screenshot")]
    pub(super) shot_env: Option<ShotEnv>,

    // Mock servers
    pub(super) mocks: Load<Vec<Mock>>,
    pub(super) mock_calls: Load<Vec<MockCall>>,
    /// The live calls stream is connected.
    pub(super) mock_live: bool,
    /// The width of the mock server card grid as last drawn, in window pixels: the web's
    /// `repeat(auto-fill, minmax(340px, 1fr))` takes its column count from it.
    pub(super) mock_grid_w: std::rc::Rc<std::cell::Cell<f32>>,
    /// Which sign-in the live feed serves (see `Client::session_key`).
    pub(super) mock_feed_session: Option<u64>,
    /// The live feed's generation: a newer feed bumps it, and the older
    /// thread and its task stop.
    mock_feed_gen: Arc<AtomicU64>,
    /// The New mock server / settings dialog's fields, while it is open.
    pub(super) mock_form: Option<MockForm>,
    /// The APIs the New mock server dialog picks from.
    mock_apis: Load<ApiList>,
    mock_saving: bool,
    pub(super) mock_error: Option<String>,
    /// Mock servers saved on this computer, used while signed out (#926).
    local_mocks: crate::local_mocks::Local,
    /// Whether the Mocks page is polling the local mock servers for calls.
    local_poll: bool,
}

/// The fields of the mock server dialog. `editing` is the mock being changed;
/// None is a new mock server.
pub(super) struct MockForm {
    editing: Option<String>,
    /// The API picked for a new mock server: id and label.
    api: Option<(String, String)>,
    api_menu: bool,
    name: Entity<InputState>,
    latency: Entity<InputState>,
    error_rate: Entity<InputState>,
    /// The info icons of Added latency and Error injection: tab stops whose tip shows on focus,
    /// as the web's `.rq-tip` (#974).
    tips: [FocusHandle; 2],
    /// Held so the Enter subscriptions live as long as the form.
    #[allow(dead_code)]
    subs: Vec<Subscription>,
}

impl Pages {
    /// A Create an API or an import is on its way to the server.
    pub(super) fn api_busy(&self) -> bool {
        self.new_api_busy || self.import_api_busy
    }

    pub(super) fn new(
        subs: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<RequaraApp>,
    ) -> Self {
        Pages {
            apis: Load::Idle,
            api_filter: "all",
            api_sort: Sort::Updated,
            api_table: Spot::default(),
            api_search: text_input("Search APIs", "", subs, window, cx),
            new_api_name: text_input("Ledger API", "", subs, window, cx),
            new_api_url: text_input("https://api.acme.dev/ledger", "", subs, window, cx),
            new_api_version: text_input("v1.0.0", "v1.0.0", subs, window, cx),
            new_api_template: false,
            new_api_error: None,
            new_api_busy: false,
            import_api_url: text_input("https://example.com/openapi.yaml", "", subs, window, cx),
            import_api_file: None,
            import_api_error: None,
            import_api_busy: false,
            history: Load::Idle,
            history_search: text_input(
                "Filter by URL or status",
                &history_query(),
                subs,
                window,
                cx,
            ),
            history_open: None,
            history_detail: Load::Idle,
            history_request: None,
            history_tab: RespTab::Body,
            confirm_clear: false,
            history_method: None,
            history_status: None,
            history_env: None,
            history_menu: None,
            history_rows: HashMap::new(),
            history_return: None,
            history_panel: cx.focus_handle(),
            history_focus_due: false,
            history_restore_due: false,
            env_selected: None,
            env_vars: Load::Idle,
            env_rows: None,
            env_saving: false,
            env_notice: None,
            new_env: text_input("New environment name, e.g. QA", "", subs, window, cx),
            env_subs: vec![],
            #[cfg(feature = "screenshot")]
            shot_env: None,
            mocks: Load::Idle,
            mock_calls: Load::Idle,
            mock_live: false,
            mock_grid_w: Default::default(),
            mock_feed_session: None,
            mock_feed_gen: Arc::new(AtomicU64::new(0)),
            mock_form: None,
            mock_apis: Load::Idle,
            mock_saving: false,
            mock_error: None,
            local_mocks: crate::local_mocks::Local::load(),
            local_poll: false,
        }
    }

    /// Signed out: forget everything from the server.
    /// No environment open on the Environments page (the next load picks one).
    pub(super) fn forget_env(&mut self) {
        self.env_selected = None;
        self.env_rows = None;
        self.env_vars = Load::Idle;
    }

    pub(super) fn reset(&mut self) {
        self.apis = Load::Idle;
        self.new_api_busy = false;
        self.import_api_busy = false;
        self.history = Load::Idle;
        self.history_open = None;
        self.history_return = None;
        self.history_rows.clear();
        self.history_detail = Load::Idle;
        self.confirm_clear = false;
        self.env_selected = None;
        self.env_vars = Load::Idle;
        self.env_rows = None;
        self.env_subs.clear();
        self.env_saving = false;
        self.env_notice = None;
        self.mocks = Load::Idle;
        self.mock_calls = Load::Idle;
        self.mock_form = None;
        self.mock_apis = Load::Idle;
        self.mock_saving = false;
        self.mock_error = None;
        // Stop the old sign-in's live feed (#922): a new generation makes its thread and task stop.
        self.mock_live = false;
        self.mock_feed_session = None;
        self.mock_feed_gen.fetch_add(1, Ordering::SeqCst);
    }
}

fn var_row(
    v: &Variable,
    local: bool,
    subs: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<RequaraApp>,
) -> VarRow {
    let secret = v.kind == "secret";
    let keep = secret && v.has_value;
    let (value, placeholder) = if secret {
        (
            String::new(),
            if keep && local {
                "•••••••••••• stored on this computer · type to replace"
            } else if keep {
                "•••••••••••• stored on the server · type to replace"
            } else {
                "Enter a secret value"
            },
        )
    } else {
        (v.value.clone(), "Value")
    };
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(value)
            .masked(secret)
    });
    super::style::register_field(&input.focus_handle(cx));
    subs.push(cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify()));
    VarRow {
        id: v.id.clone(),
        key: text_input("Add variable", &v.key, subs, window, cx),
        value: input,
        kind: if v.kind.is_empty() {
            "default".into()
        } else {
            v.kind.clone()
        },
        enabled: v.enabled,
    }
}

/// The rows as they are now, for working out what changed.
fn edits(rows: &[VarRow], cx: &App) -> Vec<VarEdit> {
    rows.iter()
        .map(|r| VarEdit {
            id: r.id.clone(),
            key: r.key.read(cx).value().to_string(),
            value: r.value.read(cx).value().to_string(),
            kind: r.kind.clone(),
            enabled: r.enabled,
        })
        .collect()
}

/// What saving would send: only what differs from `vars`, the list the rows
/// were loaded from. Two rows with the same name are an error.
/// Whether text is a full http or https URL, as the web's url rule asks.
fn is_full_url(text: &str) -> bool {
    ["http://", "https://"].iter().any(|scheme| {
        text.strip_prefix(scheme)
            .is_some_and(|rest| !rest.is_empty() && !rest.contains(char::is_whitespace))
    })
}

fn patch(vars: &[Variable], rows: &[VarRow], cx: &App) -> Result<VariablesPatch, String> {
    variables_patch(vars, &edits(rows, cx))
}

impl RequaraApp {
    /// Loads what a page shows when it's opened.
    pub(super) fn load_page(&mut self, view: View, cx: &mut Context<Self>) {
        match view {
            View::Apis => {
                if self.pages.apis.ready().is_none() {
                    self.pages.apis = Load::Loading;
                }
                self.fetch(
                    cx,
                    |c| c.apis(),
                    |this, r| this.pages.apis = r.map_or_else(Load::Failed, Load::Ready),
                );
            }
            // Others change the list too, on the web or on another computer (#1069).
            View::Requests => self.reload_collections(cx),
            View::Docs => self.load_docs(cx),
            View::Monitors => self.load_monitors(cx),
            View::History => self.load_history(cx),
            View::Mocks => self.load_mocks(cx),
            View::Environments if self.client.is_none() => {
                self.refresh_local();
                if self.pages.env_selected.is_none() {
                    let first = self.active_env.clone().or_else(|| {
                        self.envs
                            .ready()
                            .and_then(|e| e.items.first().map(|e| e.id.clone()))
                    });
                    if let Some(id) = first {
                        self.select_env(id, cx);
                    }
                }
            }
            View::Environments => {
                self.fetch(
                    cx,
                    |c| c.environments(),
                    |this, r| {
                        if let Ok(e) = r {
                            this.envs = Load::Ready(e);
                        }
                    },
                );
                if self.pages.env_selected.is_none() {
                    let first = self.active_env.clone().or_else(|| {
                        self.envs
                            .ready()
                            .and_then(|e| e.items.first().map(|e| e.id.clone()))
                    });
                    if let Some(id) = first {
                        self.select_env(id, cx);
                    }
                }
            }
            _ => {}
        }
    }

    /// Builds inputs that need a window (called from `render`).
    pub(super) fn materialize_pages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.view != View::Environments {
            return;
        }
        // Pick an environment once the list has arrived: the active one, else the first.
        if self.pages.env_selected.is_none()
            && let Some(envs) = self.envs.ready()
            && let Some(id) = self
                .active_env
                .clone()
                .filter(|id| envs.items.iter().any(|e| e.id == *id))
                .or_else(|| envs.items.first().map(|e| e.id.clone()))
        {
            self.select_env(id, cx);
        }
        #[cfg(feature = "screenshot")]
        self.shot_env_step(window, cx);
        let local = self.client.is_none();
        let p = &mut self.pages;
        if p.env_rows.is_none()
            && let Load::Ready(vars) = &p.env_vars
        {
            p.env_subs.clear();
            let rows = vars
                .iter()
                .map(|v| var_row(v, local, &mut p.env_subs, window, cx))
                .collect();
            p.env_rows = Some(rows);
        }
        // One empty row at the end; typing in it adds a variable.
        if let Some(rows) = &mut p.env_rows
            && rows
                .last()
                .is_none_or(|r| !r.key.read(cx).value().is_empty())
        {
            let blank = Variable {
                id: None,
                key: String::new(),
                value: String::new(),
                kind: "default".into(),
                enabled: true,
                has_value: false,
            };
            rows.push(var_row(&blank, local, &mut p.env_subs, window, cx));
        }
    }

    // ----- APIs -----

    pub(super) fn render_apis(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let pl = pal(cx);
        let p = &self.pages;
        let q = p.api_search.read(cx).value().to_lowercase();

        // Signed out there is no organization list: the page shows the empty table, as the web does.
        let signed_out = self.client.is_none();
        let no_apis = Load::Ready(ApiList {
            items: Vec::new(),
            counts: ["all", "published", "draft", "deprecated"]
                .into_iter()
                .map(|k| (k.to_string(), 0))
                .collect(),
        });
        let apis = if self.client.is_none() {
            &no_apis
        } else {
            &p.apis
        };
        let (subtitle, counts) = match apis {
            Load::Ready(l) => (
                format!(
                    "{} and {}{}",
                    count(
                        l.counts.get("all").copied().unwrap_or(l.items.len() as i64),
                        "API"
                    ),
                    count(l.items.iter().map(|a| a.endpoints).sum(), "endpoint"),
                    if p.api_filter != "all" { " shown" } else { "" }
                ),
                l.counts.clone(),
            ),
            _ => (String::new(), Default::default()),
        };

        // The web's Segmented control: a raised box of pills, the count after each label.
        let filters = seg_group(&pl).children(
            [
                ("all", "All"),
                ("published", "Published"),
                ("draft", "Draft"),
                ("deprecated", "Deprecated"),
            ]
            .map(|(value, label)| {
                seg_tab(
                    SharedString::from(format!("f-{value}")),
                    label,
                    counts.get(value).map(|n| n.to_string()),
                    p.api_filter == value,
                    &pl,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pages.api_filter = value;
                    cx.notify();
                }))
            }),
        );
        let sorts = h_flex()
            .gap(px(6.))
            .items_center()
            .child(div().text_size(fs()).text_color(pl.mute).child("Sort by"))
            .child(
                seg_group(&pl).children(
                    [
                        (Sort::Updated, "Last updated"),
                        (Sort::Name, "Name"),
                        (Sort::Traffic, "Traffic"),
                    ]
                    .map(|(sort, label)| {
                        seg_tab(
                            SharedString::from(format!("s-{label}")),
                            label,
                            None,
                            p.api_sort == sort,
                            &pl,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pages.api_sort = sort;
                            cx.notify();
                        }))
                    }),
                ),
            );

        // The columns, in the web's order: name, then fixed widths (some right-aligned).
        // Key, label, width, right-aligned.
        const COLS: [(&str, &str, f32, bool); 8] = [
            ("version", "Version", 96., false),
            ("status", "Status", 120., false),
            ("endpoints", "Endpoints", 96., true),
            ("requests", "Requests · 24h", 112., true),
            ("p95", "p95 latency", 96., true),
            ("errors", "Error rate", 96., true),
            ("owner", "Owner", 136., false),
            ("updated", "Updated", 132., false),
        ];
        // A narrow table hides columns first, least useful first, until the rest fit the
        // width the table was drawn at last frame (the web's hiddenToFit, #653). At 1024 px
        // the web drops Requests, p95, Owner and Error rate.
        const NAME_MIN: f32 = 200.;
        // The width the pinned columns need; below it Version, Status and Updated stack under the name.
        const PINNED: f32 = NAME_MIN + 96. + 120. + 132.;
        const DROP_ORDER: [&str; 5] = ["requests", "p95", "owner", "errors", "endpoints"];
        let table_w = f32::from(p.api_table.get().size.width);
        // Below the pinned width the web stacks Version, Status and Updated under the name (#653).
        let stacked = table_w > 0. && table_w < PINNED;
        let mut hidden: Vec<&str> = Vec::new();
        if stacked {
            hidden.extend(["version", "status", "updated"]);
            hidden.extend(DROP_ORDER);
        } else if table_w > 0. {
            let mut total = NAME_MIN + COLS.iter().map(|c| c.2).sum::<f32>();
            for key in DROP_ORDER {
                if total <= table_w {
                    break;
                }
                hidden.push(key);
                total -= COLS.iter().find(|c| c.0 == key).map_or(0., |c| c.2);
            }
        }
        let shown = |key: &str| !hidden.contains(&key);
        let cell = |w: f32, right: bool| {
            h_flex()
                .w(px(w))
                .flex_none()
                .px(px(12.))
                .when(right, |d| d.justify_end())
        };
        // The table header: 28 high (system.md 5.5), 12 px weight 600, muted, a line under it.
        let header = h_flex()
            .h(px(tokens::size::TABLE_HEADER))
            .flex_none()
            .border_b_1()
            .border_color(pl.line)
            .text_size(fs_sm())
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(pl.mute)
            .child(div().flex_1().min_w(px(NAME_MIN)).px(px(12.)).child("API"))
            .children(
                COLS.iter()
                    .filter(|c| shown(c.0))
                    .map(|&(_, label, w, right)| cell(w, right).child(label)),
            );

        let failed = matches!(apis, Load::Failed(_));
        let body: AnyElement = match apis {
            Load::Ready(list) => {
                let mut rows: Vec<_> = list
                    .items
                    .iter()
                    .filter(|a| p.api_filter == "all" || a.status == p.api_filter)
                    .filter(|a| {
                        q.is_empty()
                            || format!("{}{}{}", a.name, a.description, a.owner)
                                .to_lowercase()
                                .contains(&q)
                    })
                    .collect();
                match p.api_sort {
                    Sort::Name => rows.sort_by_key(|a| a.name.to_lowercase()),
                    Sort::Traffic => rows.sort_by_key(|a| std::cmp::Reverse(a.calls_24h)),
                    Sort::Updated => {}
                }
                if rows.is_empty() {
                    apis_empty(&q, &pl).into_any_element()
                } else {
                    let dash = || div().text_color(pl.mute).child("—");
                    let num = |w: f32| cell(w, true).text_size(fs());
                    v_flex()
                        .children(rows.into_iter().map(|a| {
                            let status_color: Hsla = match a.status.as_str() {
                                "published" => pl.ok,
                                "deprecated" => pl.warn,
                                _ => pl.mute,
                            };
                            // Like the web: Published in the main text colour,
                            // Draft and Deprecated in the secondary one.
                            let status_text = if a.status == "published" {
                                pl.text
                            } else {
                                pl.dim
                            };
                            let api_id = a.id.clone();
                            let mut status = a.status.clone();
                            if let Some(f) = status.get_mut(0..1) {
                                f.make_ascii_uppercase();
                            }
                            // The values of the columns that are hidden, for the name's tooltip (as the web's).
                            let mut extra: Vec<String> = Vec::new();
                            // Its label may be cut beside a long name.
                            if a.has_draft_changes && a.status != "draft" {
                                extra.push("unpublished changes".into());
                            }
                            if !shown("endpoints") {
                                extra.push(count(a.endpoints, "endpoint"));
                            }
                            if !shown("requests") && a.calls_24h > 0 {
                                extra.push(format!(
                                    "{} requests in 24h",
                                    time::compact(a.calls_24h)
                                ));
                            }
                            if !shown("p95")
                                && let Some(ms) = a.p95_ms
                            {
                                extra.push(format!("p95 {} ms", ms.round()));
                            }
                            if !shown("errors")
                                && a.calls_24h > 0
                                && let Some(rate) = a.error_rate
                            {
                                extra.push(format!("{:.2}% errors", rate * 100.));
                            }
                            if !shown("owner") {
                                extra.push(format!("owner {}", a.owner));
                            }
                            let tip = extra.join(" · ");
                            let meta = h_flex()
                                .gap_2()
                                .text_sm()
                                .text_color(pl.mute)
                                .child(div().font_family(MONO).child(a.version.clone()))
                                .child(dot(status_color, 6.))
                                .child(div().text_color(status_text).child(status.clone()))
                                .child(time::ago(&a.updated_at));
                            let hover = pl.hover;
                            h_flex()
                                .id(SharedString::from(format!("api-{}", a.id)))
                                // One line when the API has no description, two when it has one.
                                .min_h(px(if a.description.is_empty() { 30. } else { 36. }))
                                .py(px(0.))
                                .border_b_1()
                                .border_color(pl.line)
                                .cursor_pointer()
                                .hover(move |d| d.bg(hover))
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w(px(NAME_MIN))
                                        .px(px(12.))
                                        .overflow_hidden()
                                        .id(SharedString::from(format!("api-name-{}", a.id)))
                                        .when(!tip.is_empty(), |d| {
                                            d.tooltip(move |window, cx| {
                                                gpui_kit::component::tooltip::Tooltip::new(
                                                    tip.clone(),
                                                )
                                                .build(window, cx)
                                            })
                                        })
                                        .child(
                                            // The label stays on the name's line and truncates
                                            // with an ellipsis, as on the web.
                                            h_flex()
                                                .min_w_0()
                                                .line_height(px(18.))
                                                .gap_x_2()
                                                .child(
                                                    div()
                                                        .debug_selector(|| "api-name".into())
                                                        .min_w_0()
                                                        .flex_shrink_1()
                                                        .truncate()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .child(a.name.clone()),
                                                )
                                                .when(
                                                    a.has_draft_changes && a.status != "draft",
                                                    |d| {
                                                        d.child(
                                                            div()
                                                                .min_w_0()
                                                                // Gives way before the name does.
                                                                .flex_shrink(1_000_000.)
                                                                .debug_selector(|| {
                                                                    "api-changes".into()
                                                                })
                                                                .truncate()
                                                                .text_xs()
                                                                .text_color(pl.warn)
                                                                .child("unpublished changes"),
                                                        )
                                                    },
                                                ),
                                        )
                                        .when(!a.description.is_empty(), |d| {
                                            d.child(
                                                div()
                                                    .text_sm()
                                                    .text_color(pl.mute)
                                                    .truncate()
                                                    .line_height(px(18.))
                                                    .child(a.description.clone()),
                                            )
                                        })
                                        .when(stacked, |d| d.child(meta)),
                                )
                                .when(shown("version"), |d| {
                                    d.child(
                                        cell(96., false)
                                            .text_sm()
                                            .font_family(MONO)
                                            .text_color(pl.mute)
                                            .child(a.version.clone()),
                                    )
                                })
                                .when(shown("status"), |d| {
                                    d.child(
                                        cell(120., false)
                                            .gap_2()
                                            .text_sm()
                                            .child(dot(status_color, 6.))
                                            .child(div().text_color(status_text).child(status)),
                                    )
                                })
                                .when(shown("endpoints"), |d| {
                                    d.child(num(96.).child(a.endpoints.to_string()))
                                })
                                .when(shown("requests"), |d| {
                                    d.child(if a.calls_24h > 0 {
                                        num(112.).child(time::compact(a.calls_24h))
                                    } else {
                                        num(112.).child(dash())
                                    })
                                })
                                .when(shown("p95"), |d| {
                                    d.child(match a.p95_ms {
                                        Some(ms) => num(96.).child(format!("{} ms", ms.round())),
                                        None => num(96.).child(dash()),
                                    })
                                })
                                .when(shown("errors"), |d| {
                                    d.child(match a.error_rate.filter(|_| a.calls_24h > 0) {
                                        Some(rate) => num(96.)
                                            .when(rate > 0.01, |d| d.text_color(pl.err))
                                            .child(format!("{:.2}%", rate * 100.)),
                                        None => num(96.).child(dash()),
                                    })
                                })
                                .when(shown("owner"), |d| {
                                    d.child(
                                        cell(136., false)
                                            .text_sm()
                                            .text_color(pl.mute)
                                            .child(div().truncate().child(a.owner.clone())),
                                    )
                                })
                                .when(shown("updated"), |d| {
                                    d.child(
                                        cell(132., false)
                                            .text_sm()
                                            .text_color(pl.mute)
                                            .child(time::ago(&a.updated_at)),
                                    )
                                })
                                // The API opens in Design, as in the web app.
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_view(View::Design, cx);
                                    this.open_design(api_id.clone(), None, cx);
                                }))
                        }))
                        .into_any_element()
                }
            }
            // Couldn't load: the web's error alert in place of the table (#977).
            Load::Failed(reason) => load_error(
                "apis-load-error",
                "Couldn't load APIs",
                reason.clone(),
                &pl,
                cx.listener(|this, _, _, cx| {
                    this.pages.apis = Load::Loading;
                    this.load_page(View::Apis, cx);
                    cx.notify();
                }),
            )
            .into_any_element(),
            // Loading: grey bars in the first row only.
            Load::Idle | Load::Loading => {
                let bar = |w: f32, right: bool, bar: Length| cell(w, right).child(skel(bar));
                h_flex()
                    .h(px(33.))
                    .border_b_1()
                    .border_color(pl.line)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(NAME_MIN))
                            .px(px(12.))
                            .child(skel(relative(0.7).into())),
                    )
                    .when(shown("version"), |d| {
                        d.child(bar(96., false, relative(0.6).into()))
                    })
                    .when(shown("status"), |d| {
                        d.child(bar(120., false, relative(0.6).into()))
                    })
                    .when(shown("endpoints"), |d| {
                        d.child(bar(96., true, px(24.).into()))
                    })
                    .when(shown("requests"), |d| {
                        d.child(bar(112., true, px(48.).into()))
                    })
                    .when(shown("p95"), |d| d.child(bar(96., true, px(40.).into())))
                    .when(shown("errors"), |d| d.child(bar(96., true, px(40.).into())))
                    .when(shown("owner"), |d| {
                        d.child(bar(136., false, relative(0.7).into()))
                    })
                    .when(shown("updated"), |d| {
                        d.child(bar(132., false, relative(0.6).into()))
                    })
                    .into_any_element()
            }
        };

        // The header wraps on a narrow window, as on the web (#653): the title
        // keeps its width and the actions move to the next line.
        let actions = h_flex()
            .flex_wrap()
            .gap(px(8.))
            .min_w_0()
            .child(div().w(px(260.)).max_w_full().child(
                field(Input::new(&p.api_search)).h(px(28.)).prefix(icon(
                    IconName::Search,
                    14.,
                    pl.mute,
                )),
            ))
            // A viewer can't create or import, as on the web.
            .when(signed_out || self.can_edit(), |d| {
                d.child(if signed_out {
                    btn("import-api", Btn::Secondary, false, &pl)
                        .opacity(DISABLED)
                        .cursor_default()
                        .child("Import OpenAPI")
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(SIGN_IN_TO_CREATE)
                                .build(window, cx)
                        })
                } else {
                    btn("import-api", Btn::Secondary, false, &pl)
                        .debug_selector(|| "import-api".to_string())
                        .child("Import OpenAPI")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_import_api(window, cx);
                        }))
                })
                .child(if signed_out {
                    btn("new-api", Btn::Primary, false, &pl)
                        .opacity(DISABLED)
                        .cursor_default()
                        .child(icon(IconName::Plus, 14., pl.on_accent))
                        .child("New API")
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(SIGN_IN_TO_CREATE)
                                .build(window, cx)
                        })
                } else {
                    btn("new-api", Btn::Primary, false, &pl)
                        .child(icon(IconName::Plus, 14., pl.on_accent))
                        .child("New API")
                        .on_click(cx.listener(|this, _, window, cx| this.open_new_api(window, cx)))
                })
            });
        let head = h_flex()
            .flex_wrap()
            .items_end()
            .gap(px(12.))
            .mb(px(4.))
            .child(
                v_flex()
                    .flex_auto()
                    .min_w_0()
                    .child(
                        // The title-page token (design/typography.md): 20px, 600, line height 26px.
                        div()
                            .text_size(px(20.))
                            .line_height(px(26.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("APIs"),
                    )
                    .child(div().text_sm().text_color(pl.mute).child(subtitle)),
            )
            .child(actions);

        v_flex()
            .id("apis")
            .size_full()
            // The list pages' padding, as the web's 28 32 32 (#1003).
            .px(px(tokens::size::PAGE_PAD_X))
            .pt(px(tokens::size::PAGE_PAD_TOP))
            .pb(px(tokens::size::PAGE_PAD_BOTTOM))
            .gap_4()
            .overflow_y_scrollbar()
            .child(head)
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap(px(12.))
                    .child(filters)
                    .child(sorts),
            )
            .child(
                v_flex()
                    .relative()
                    .child(mark_spot(&p.api_table))
                    .when(!failed, |d| d.child(header))
                    .child(body),
            )
            .into_any_element()
    }

    /// Opens the Create an API dialog, empty, with the web's default version.
    pub(super) fn open_new_api(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let p = &mut self.pages;
        p.new_api_error = None;
        p.new_api_template = false;
        for (input, value) in [
            (p.new_api_name.clone(), ""),
            (p.new_api_url.clone(), ""),
            (p.new_api_version.clone(), "v1.0.0"),
        ] {
            input.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        let name = self.pages.new_api_name.clone();
        self.open_dialog(Dialog::NewApi, window, cx);
        // The name field takes the typing, as the web's autoFocus.
        name.update(cx, |s, cx| s.focus(window, cx));
    }

    /// Screenshot mode: a URL typed into the Import OpenAPI dialog.
    #[cfg(feature = "screenshot")]
    pub(super) fn shot_import_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pages.import_api_url.update(cx, |s, cx| {
            s.set_value("https://api.acme.dev/openapi.yaml", window, cx)
        });
    }

    pub(super) fn open_import_api(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pages.import_api_file = None;
        self.pages.import_api_error = None;
        self.pages
            .import_api_url
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.open_dialog(Dialog::ImportApi, window, cx);
    }
    /// Asks for an OpenAPI file in the system panel. Too large is refused here,
    /// with the web's message, before it is read.
    fn choose_import_api_file(&mut self, cx: &mut Context<Self>) {
        if self.pages.import_api_busy {
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| this.take_import_api_file(&path, cx));
            }
        })
        .detach();
    }

    fn take_import_api_file(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        if self.pages.import_api_busy {
            return;
        }
        let p = &mut self.pages;
        p.import_api_error = None;
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if size > crate::api::MAX_IMPORT_FILE {
            p.import_api_file = None;
            p.import_api_error = Some(crate::api::IMPORT_TOO_LARGE.into());
        } else {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            match std::fs::read(path) {
                Ok(data) => {
                    // It can grow between the size check and the read, so the bytes are checked too.
                    if data.len() as u64 > crate::api::MAX_IMPORT_FILE {
                        p.import_api_file = None;
                        p.import_api_error = Some(crate::api::IMPORT_TOO_LARGE.into());
                    } else {
                        // A chosen file is sent in place of the URL.
                        p.import_api_file = Some((name, data));
                    }
                }
                Err(e) => {
                    p.import_api_file = None;
                    p.import_api_error = Some(format!("Couldn't read the file: {e}"));
                }
            }
        }
        cx.notify();
    }

    /// The web's Import OpenAPI dialog: drop or choose a file, or give a URL, then Import.
    pub(super) fn render_import_api(&self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.pages;
        let busy = s.import_api_busy;
        let has_url = !s.import_api_url.read(cx).value().trim().is_empty();
        let ready = !busy && (s.import_api_file.is_some() || has_url);
        let (accent, soft) = (p.accent, p.accent_soft);

        // The web's Upload.Dragger (`.rq-dropzone`): click to choose, or drop a file on it.
        let drop = v_flex()
            .id("import-api-drop")
            .flex_none()
            .items_center()
            .gap(px(6.))
            .px(px(16.))
            .py(px(22.))
            .rounded(px(10.))
            .border_1()
            .border_dashed()
            .border_color(p.line2)
            .bg(p.raise)
            .cursor_pointer()
            .hover(move |d| d.border_color(accent).bg(soft))
            .drag_over::<ExternalPaths>(move |d, _, _, _| d.border_color(accent).bg(soft))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if let Some(path) = paths.paths().first() {
                    this.take_import_api_file(&path.clone(), cx);
                }
            }))
            .on_click(cx.listener(|this, _, _, cx| this.choose_import_api_file(cx)))
            .child(icon(IconName::Inbox, 14., p.mute))
            .child(
                div()
                    .text_center()
                    .text_color(p.text)
                    .child("Drop an OpenAPI 3.x or Swagger 2.0 file"),
            )
            .child(
                div()
                    .text_center()
                    .text_size(fs_sm())
                    .text_color(p.mute)
                    .child("YAML or JSON, up to 10 MB. Requara creates the collection and docs."),
            );
        // The chosen file, under the drop zone, with a way to take it off.
        let file = s.import_api_file.as_ref().map(|(name, _)| {
            h_flex()
                .flex_none()
                .gap(px(8.))
                .px(px(8.))
                .h(px(28.))
                .rounded(px(6.))
                .bg(p.raise)
                .child(icon(IconName::File, 14., p.mute))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(p.text)
                        .child(name.clone()),
                )
                .child(
                    icon_btn("import-api-remove", IconName::Delete, 22., p).on_click(cx.listener(
                        |this, _, _, cx| {
                            if this.pages.import_api_busy {
                                return;
                            }
                            this.pages.import_api_file = None;
                            cx.notify();
                        },
                    )),
                )
        });
        // "or import from a URL", centred on a line (the web's plain Divider).
        let rule = || div().flex_1().h(px(1.)).bg(p.line);
        let divider = h_flex()
            .flex_none()
            .gap(px(12.))
            .items_center()
            .child(rule())
            .child(
                div()
                    .text_size(fs_sm())
                    .text_color(p.text)
                    .child("or import from a URL"),
            )
            .child(rule());

        dialog(520., p)
            .max_h(px(560.))
            .px(px(20.))
            .py(px(18.))
            .gap(px(16.))
            .child(
                dialog_title("Import OpenAPI", p)
                    .flex_none()
                    .child(self.close_button(p, cx)),
            )
            .when_some(s.import_api_error.clone(), |d, e| {
                d.child(error_alert(e, p))
            })
            .child(drop)
            .children(file)
            .child(divider)
            .child(
                // A chosen file is sent in place of the URL, so the URL waits.
                div().flex_none().font_family(MONO).child(
                    field(Input::new(&s.import_api_url))
                        .h(px(28.))
                        .disabled(s.import_api_file.is_some() || busy),
                ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(4.))
                    .child(
                        // Once sent, the import finishes and opens its API; it can't be cancelled.
                        if busy {
                            btn("import-api-cancel", Btn::Secondary, false, p)
                                .opacity(DISABLED)
                                .cursor_default()
                        } else {
                            btn("import-api-cancel", Btn::Secondary, false, p)
                                .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))
                        }
                        .child("Cancel"),
                    )
                    .child(
                        if ready {
                            btn("import-api-go", Btn::Primary, false, p)
                                .on_click(cx.listener(|this, _, _, cx| this.submit_import_api(cx)))
                        } else {
                            btn_primary_disabled("import-api-go", p.popover, p)
                        }
                        .child(if busy {
                            "Importing…"
                        } else {
                            "Import"
                        }),
                    ),
            )
            .into_any_element()
    }
    /// Imports the chosen file, or else the URL, as the web's import dialog does,
    /// then opens the new API in Design.
    fn submit_import_api(&mut self, cx: &mut Context<Self>) {
        if self.pages.import_api_busy {
            return;
        }
        let file = self.pages.import_api_file.clone();
        let url = self
            .pages
            .import_api_url
            .read(cx)
            .value()
            .trim()
            .to_string();
        if file.is_none() && url.is_empty() {
            return;
        }
        self.pages.import_api_error = None;
        self.pages.import_api_busy = true;
        cx.notify();
        self.fetch_then(
            cx,
            move |c| match file {
                Some((name, data)) => c.import_api_file(&name, &data),
                None => c.import_api_url(&url),
            },
            |this, r, cx| {
                this.pages.import_api_busy = false;
                match r {
                    Ok(done) => {
                        if matches!(this.dialog, Some(Dialog::ImportApi)) {
                            this.close_dialog(cx);
                        }
                        this.pages.import_api_file = None;
                        // The list reloads when it's opened next.
                        this.pages.apis = Load::Idle;
                        this.set_toast(format!(
                            "Imported {} with {}",
                            done.name,
                            count(done.operations, "endpoint")
                        ));
                        this.open_view(View::Design, cx);
                        this.open_design(done.id, None, cx);
                    }
                    Err(e) => this.pages.import_api_error = Some(e),
                }
            },
        );
    }

    /// The web's Create an API dialog: name, base URL, version, and where to start.
    pub(super) fn render_new_api(&self, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.pages;
        let busy = s.new_api_busy;
        let template = s.new_api_template;
        let error = s.new_api_error.clone();
        // A missing name or a bad URL shows under its field, as the web form does;
        // anything else (the server's answer) above the buttons.
        let field_error = |for_field: &str| {
            error
                .clone()
                .filter(|e| e == for_field)
                .map(|e| div().text_size(fs_sm()).text_color(p.err).child(e))
        };
        let other_error = error
            .clone()
            .filter(|e| e != NAME_REQUIRED && e != URL_INVALID)
            .map(|e| error_alert(e, p));
        let field = |label: &'static str, input: &Entity<InputState>, mono: bool| {
            v_flex()
                .flex_none()
                .gap(px(6.))
                .child(field_label(label, p))
                .child(
                    div()
                        .when(mono, |d| d.font_family(MONO))
                        .child(field(Input::new(input)).h(px(28.)).disabled(busy)),
                )
        };
        let start = |id: &'static str, label: &'static str, value: bool| {
            seg_radio(id, label, template == value, p).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.pages.new_api_template = value;
                    cx.notify();
                },
            ))
        };

        dialog(520., p)
            .max_h(px(600.))
            .px(px(20.))
            .py(px(18.))
            .gap(px(16.))
            .child(
                dialog_title("Create an API", p)
                    .flex_none()
                    .child(self.close_button(p, cx)),
            )
            .child(field("Name", &s.new_api_name, false).children(field_error(NAME_REQUIRED)))
            .child(field("Base URL", &s.new_api_url, true).children(field_error(URL_INVALID)))
            .child(field("Version", &s.new_api_version, true))
            .child(
                v_flex()
                    .flex_none()
                    .gap(px(6.))
                    .child(field_label("Start from", p))
                    .child(
                        seg_group(p)
                            .gap(px(2.))
                            .child(start("new-api-blank", "Blank", false))
                            .child(start("new-api-template", "REST resource template", true)),
                    ),
            )
            .children(other_error)
            .child(
                h_flex()
                    .flex_none()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(4.))
                    .child(
                        if busy {
                            btn("new-api-cancel", Btn::Secondary, false, p)
                                .opacity(DISABLED)
                                .cursor_default()
                        } else {
                            btn("new-api-cancel", Btn::Secondary, false, p)
                                .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))
                        }
                        .child("Cancel"),
                    )
                    .child(
                        if busy {
                            btn_primary_disabled("new-api-create", p.popover, p)
                        } else {
                            btn("new-api-create", Btn::Primary, false, p)
                                .on_click(cx.listener(|this, _, _, cx| this.submit_new_api(cx)))
                        }
                        .child("Create API"),
                    ),
            )
            .into_any_element()
    }
    /// Validates the dialog the way the web's form does, then creates the API and
    /// opens it in Design.
    pub(super) fn submit_new_api(&mut self, cx: &mut Context<Self>) {
        if self.pages.new_api_busy {
            return;
        }
        let name = self.pages.new_api_name.read(cx).value().trim().to_string();
        let base = self.pages.new_api_url.read(cx).value().trim().to_string();
        let version = self
            .pages
            .new_api_version
            .read(cx)
            .value()
            .trim()
            .to_string();
        let template = self.pages.new_api_template;
        if name.is_empty() {
            self.pages.new_api_error = Some(NAME_REQUIRED.into());
            cx.notify();
            return;
        }
        if !base.is_empty() && !is_full_url(&base) {
            self.pages.new_api_error = Some(URL_INVALID.into());
            cx.notify();
            return;
        }
        self.pages.new_api_error = None;
        self.pages.new_api_busy = true;
        cx.notify();
        self.fetch_then(
            cx,
            move |c| c.create_api(&name, &base, &version, template),
            |this, r, cx| {
                this.pages.new_api_busy = false;
                match r {
                    Ok(id) => {
                        if matches!(this.dialog, Some(Dialog::NewApi)) {
                            this.close_dialog(cx);
                        }
                        // The list reloads when it's opened next.
                        this.pages.apis = Load::Idle;
                        this.open_view(View::Design, cx);
                        this.open_design(id, None, cx);
                    }
                    Err(e) => this.pages.new_api_error = Some(e),
                }
            },
        );
    }

    /// `fetch`, but the callback also gets the context, so it can change the view.
    pub(super) fn fetch_then<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Client) -> anyhow::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) {
        let Some(client) = self.client.clone() else {
            done(self, Err("Sign in to continue.".into()), cx);
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { work(&client) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Err(e) if crate::api::is_unauthorized(&e) => {
                        this.signed_out(Some(format!("{e}")), cx)
                    }
                    Err(e) => done(this, Err(format!("{e:#}")), cx),
                    Ok(v) => done(this, Ok(v), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ----- History -----

    fn load_history(&mut self, cx: &mut Context<Self>) {
        if self.client.is_none() {
            self.load_history_now();
            return;
        }
        if self.pages.history.ready().is_none() {
            self.pages.history = Load::Loading;
        }
        self.fetch(
            cx,
            |c| c.history(),
            |this, r| this.pages.history = r.map_or_else(Load::Failed, Load::Ready),
        );
    }

    /// Signed out: keeps a finished send in the history on this computer.
    pub(super) fn remember_send(
        &mut self,
        doc: &RequestDoc,
        env_name: &str,
        result: &Result<crate::local::LocalResponse, String>,
        secrets: &crate::history::Secrets,
    ) {
        let entry = crate::history::Entry::new(
            Some(doc.id.clone()),
            &doc.method,
            &doc.url,
            env_name,
            result,
            secrets,
        );
        self.sent.push(entry);
        if let Err(e) = self.sent.save() {
            eprintln!("requara: couldn't save the history: {e:#}");
        }
        if self.view == View::History {
            self.load_history_now();
        }
    }

    fn load_history_now(&mut self) {
        self.pages.history = Load::Ready(self.sent.entries.iter().map(|e| e.item()).collect());
    }

    fn open_history(&mut self, h: &HistoryItem, row: FocusHandle, cx: &mut Context<Self>) {
        let id = h.id.clone();
        // Every open returns the focus to the row that was just clicked.
        self.pages.history_return = Some((h.id.clone(), row));
        self.pages.history_focus_due = true;
        self.pages.history_open = Some((h.id.clone(), h.method.clone(), h.url.clone()));
        self.pages.history_detail = Load::Loading;
        self.pages.history_request = None;
        if self.client.is_none() {
            let entry = self.sent.get(&id);
            self.pages.history_request = entry.and_then(|e| e.request_id.clone());
            self.pages.history_detail = match entry.map(|e| e.response()) {
                Some(Ok(r)) => Load::Ready(r.into()),
                Some(Err(e)) => Load::Failed(e),
                None => Load::Failed("This entry is no longer in the history.".into()),
            };
            cx.notify();
            return;
        }
        self.fetch(
            cx,
            move |c| c.history_item(&id),
            |this, r| match r {
                Ok(d) => {
                    this.pages.history_request = d.request_id;
                    this.pages.history_detail = Load::Ready(d.result.into());
                }
                Err(e) => this.pages.history_detail = Load::Failed(e),
            },
        );
        cx.notify();
    }

    /// Closes the panel and returns the focus to the row that opened it.
    pub(super) fn close_history(&mut self, cx: &mut Context<Self>) {
        self.pages.history_open = None;
        self.pages.history_restore_due = true;
        cx.notify();
    }

    /// Moves the focus back to the row that opened the History panel when it closes.
    pub(super) fn history_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.pages.history_restore_due)
            && let Some((id, row)) = self.pages.history_return.take()
        {
            // The row may have been filtered out, or left the list, since the panel opened.
            // Fall back to the first row on screen, or to no focus when none is shown.
            let q = self.pages.history_search.read(cx).value().to_lowercase();
            let p = &self.pages;
            let items = p.history.ready().map(Vec::as_slice).unwrap_or_default();
            let on_screen = items.iter().any(|h| h.id == id && history_shown(p, &q, h));
            if on_screen {
                window.focus(&row, cx);
            } else {
                let first = items
                    .iter()
                    .find(|h| history_shown(p, &q, h))
                    .and_then(|h| p.history_rows.get(&h.id))
                    .cloned();
                match first {
                    Some(h) => window.focus(&h, cx),
                    None => window.blur(cx),
                }
            }
        }
    }

    pub(super) fn render_history(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Opening the detail panel moves the keyboard into it, so Escape reaches it.
        if self.pages.history_focus_due && self.pages.history_open.is_some() {
            self.pages.history_focus_due = false;
            let handle = self.pages.history_panel.clone();
            window.focus(&handle, cx);
        }
        // Every listed row gets a focus handle, so the panel can return the focus to it.
        // Rows filtered out by the search keep theirs; handles for entries that left the list
        // (reload, sign-out) are dropped. history_focus checks a row is shown before using it.
        if let Some(items) = self.pages.history.ready() {
            let ids: Vec<String> = items.iter().map(|h| h.id.clone()).collect();
            let mut kept = HashMap::new();
            for id in ids {
                let handle = self
                    .pages
                    .history_rows
                    .remove(&id)
                    .unwrap_or_else(|| cx.focus_handle().tab_stop(true));
                kept.insert(id, handle);
            }
            self.pages.history_rows = kept;
        }
        let method_select = self.history_select(HistoryMenu::Method, cx);
        let pl = pal(cx);
        let status_select = self.history_select(HistoryMenu::Status, cx);
        let env_select = self.history_select(HistoryMenu::Env, cx);
        let t = cx.theme();
        let (muted, border) = (t.muted_foreground, t.border);
        let p = &self.pages;
        let q = p.history_search.read(cx).value().to_lowercase();
        // Clear follows the rows the filter leaves, as the web's Clear follows its filtered list.
        let has_items = p.history.ready().is_some_and(|h| {
            h.iter().any(|h| {
                history_shown_with(
                    p.history_method.as_deref(),
                    p.history_status.as_deref(),
                    p.history_env.as_deref(),
                    &q,
                    h,
                )
            })
        });

        let clear: AnyElement = if p.confirm_clear {
            h_flex()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child("Delete every request you sent, with stored responses?"),
                )
                .child(
                    Button::new("clear-yes")
                        .danger()
                        .label("Clear")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pages.confirm_clear = false;
                            this.pages.history_open = None;
                            this.pages.history_return = None;
                            this.pages.history_rows.clear();
                            if this.client.is_none() {
                                this.sent.clear();
                                if let Err(e) = this.sent.save() {
                                    eprintln!("requara: couldn't save the history: {e:#}");
                                }
                                this.pages.history = Load::Ready(vec![]);
                            } else {
                                this.fetch(
                                    cx,
                                    |c| c.clear_history(),
                                    |this, _| this.pages.history = Load::Ready(vec![]),
                                );
                            }
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("clear-no")
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pages.confirm_clear = false;
                            cx.notify();
                        })),
                )
                .into_any_element()
        } else {
            Button::new("clear")
                .outline()
                .label("Clear history")
                .disabled(!has_items)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.pages.confirm_clear = true;
                    cx.notify();
                }))
                .into_any_element()
        };

        // The column heads, as the web's table header (#912). Shown with the empty state too (#922).
        let head = || {
            // The web's header row: 32 px with its rule (ui.css `.rq-table--md th`).
            h_flex()
                .h(px(32.))
                .flex_none()
                .items_center()
                .border_b_1()
                .border_color(border)
                .text_size(fs_sm())
                .text_color(muted)
                .font_weight(FontWeight::MEDIUM)
                .child(div().w(px(72.)).flex_none().px(px(12.)).child("Time"))
                .child(div().w(px(72.)).flex_none().px(px(12.)).child("Method"))
                .child(div().flex_1().min_w_0().px(px(12.)).child("URL"))
                .child(div().w(px(110.)).flex_none().px(px(12.)).child("Status"))
                .child(
                    div()
                        .w(px(90.))
                        .flex_none()
                        .px(px(12.))
                        .text_right()
                        .child("Duration"),
                )
                .child(
                    div()
                        .w(px(120.))
                        .flex_none()
                        .px(px(12.))
                        .text_right()
                        .child("Environment"),
                )
                .into_any_element()
        };
        let list: AnyElement = match &p.history {
            Load::Ready(items) => {
                let shown: Vec<_> = items.iter().filter(|h| history_shown(p, &q, h)).collect();
                if shown.is_empty() {
                    v_flex()
                        .child(head())
                        .child(
                            h_flex()
                                .min_h(px(32.))
                                .px(px(12.))
                                .items_center()
                                .text_sm()
                                .text_color(t.foreground)
                                .child("Nothing sent yet. Requests you send show up here."),
                        )
                        .into_any_element()
                } else {
                    let mut rows: Vec<AnyElement> = vec![];
                    // The column heads, as the web's table header (#912).
                    rows.push(head());
                    let mut last = String::new();
                    for h in shown {
                        let day = time::day_label(&h.created_at);
                        if day != last {
                            rows.push(
                                // The web's band: 32 px with its rule, 12 px side padding, 13 px bold.
                                h_flex()
                                    .h(px(32.))
                                    .flex_none()
                                    .border_b_1()
                                    .border_color(border)
                                    .px(px(12.))
                                    // The web's band fill: its --rq-raise (the desktop token of
                                    // that name is lighter in dark).
                                    .bg(if cx.theme().is_dark() {
                                        rgb(0x1A1A1D)
                                    } else {
                                        rgb(0xF4F4F6)
                                    })
                                    .text_size(fs())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(day.clone())
                                    .into_any_element(),
                            );
                            last = day;
                        }
                        let item = h.clone();
                        let row_focus = p
                            .history_rows
                            .get(&h.id)
                            .cloned()
                            .unwrap_or_else(|| cx.focus_handle().tab_stop(true));
                        let open_focus = row_focus.clone();
                        let key_item = item.clone();
                        let key_focus = row_focus.clone();
                        let open = p
                            .history_open
                            .as_ref()
                            .is_some_and(|(id, _, _)| *id == h.id);
                        rows.push(
                            focus_ring_inset(
                                h_flex()
                                    .id(SharedString::from(format!("h-{}", h.id)))
                                    // The web's row is 32 px with its rule, which is under the row.
                                    .h(px(32.))
                                    .flex_none()
                                    // The web's table at 1024 px, measured in Firefox: six cells,
                                    // no gaps, each 12 px padding on both sides inside its width
                                    // (Time 72, Method 72, URL 244 of the 708 px table, Status 110,
                                    // Duration 90, Environment 120).
                                    .gap_0()
                                    .border_b_1()
                                    .border_color(border)
                                    .when(open, |d| d.bg(t.muted))
                                    .hover(|d| d.bg(t.muted))
                                    .child(
                                        div()
                                            .w(px(72.))
                                            .flex_none()
                                            .px(px(12.))
                                            // The web's cell text: 13 px, tabular digits.
                                            .text_size(fs())
                                            .font_features(tabular_nums())
                                            .text_color(muted)
                                            .child(time::clock(&h.created_at, false)),
                                    )
                                    // The method sits in its 72 px cell, with 12 px before the URL.
                                    .child(
                                        div()
                                            .w(px(72.))
                                            .flex_none()
                                            .px(px(12.))
                                            // The web sets a row's small text on the 13 px text's
                                            // baseline, which is lower than centred: 1 px for the
                                            // method, 2 px for the URL and the status.
                                            .relative()
                                            .top(px(1.))
                                            .child(method_badge(&h.method, 0.)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(MONO)
                                            // The web's code-sm: 12 / 16.
                                            .text_size(px(12.))
                                            .px(px(12.))
                                            .relative()
                                            .top(px(2.))
                                            .child(cut_anywhere(&h.url)),
                                    )
                                    .child(
                                        div()
                                            .w(px(110.))
                                            .flex_none()
                                            .px(px(12.))
                                            .relative()
                                            .top(px(2.))
                                            .child(if h.status > 0 {
                                                // The web's `.rq-status` in a table: 12 px, 600.
                                                status_label(h.status, "", &pl)
                                                    .text_size(fs_sm())
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .when(h.status < 300, |d| {
                                                        d.text_color(rgb(tok().ok_text))
                                                    })
                                                    .into_any_element()
                                            } else {
                                                // The error text shows on hover, as the web's tooltip does.
                                                h_flex()
                                                .id(SharedString::from(format!("h-err-{}", h.id)))
                                                .gap(px(6.))
                                                .text_size(fs_sm())
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.danger)
                                                .child(
                                                    div()
                                                        .flex_none()
                                                        .size(px(7.))
                                                        .rounded_full()
                                                        .bg(t.danger),
                                                )
                                                .child("Failed")
                                                .tooltip({
                                                    let tip = if h.error.is_empty() {
                                                        "Failed".to_string()
                                                    } else {
                                                        h.error.clone()
                                                    };
                                                    move |window, cx| {
                                                        gpui_kit::component::tooltip::Tooltip::new(
                                                            tip.clone(),
                                                        )
                                                        .build(window, cx)
                                                    }
                                                })
                                                .into_any_element()
                                            }),
                                    )
                                    .child(
                                        div()
                                            .w(px(90.))
                                            .flex_none()
                                            .px(px(12.))
                                            .text_right()
                                            .text_size(fs())
                                            .font_features(tabular_nums())
                                            .child(format!("{} ms", h.duration_ms)),
                                    )
                                    .child(
                                        div()
                                            .w(px(120.))
                                            .flex_none()
                                            .px(px(12.))
                                            .text_right()
                                            .text_sm()
                                            .text_color(muted)
                                            .truncate()
                                            .child(h.env_name.clone()),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_history(&item, open_focus.clone(), cx)
                                    }))
                                    // A row is a Tab stop, so Enter and Space open it too.
                                    .on_key_down(cx.listener(
                                        move |this, e: &KeyDownEvent, _, cx| {
                                            if matches!(e.keystroke.key.as_str(), "enter" | "space")
                                            {
                                                cx.stop_propagation();
                                                this.open_history(&key_item, key_focus.clone(), cx);
                                            }
                                        },
                                    )),
                                &row_focus,
                            )
                            .into_any_element(),
                        );
                    }
                    // No outer frame, as on the web: the rows' rules only.
                    v_flex().overflow_hidden().children(rows).into_any_element()
                }
            }
            // Couldn't load: the web's error alert in place of the table (#975).
            Load::Failed(reason) => load_error(
                "history-load-error",
                "Couldn't load your history",
                reason.clone(),
                &pl,
                cx.listener(|this, _, _, cx| {
                    this.pages.history = Load::Loading;
                    this.load_page(View::History, cx);
                    cx.notify();
                }),
            )
            .into_any_element(),
            other => status(other, "Loading history…", muted, t.danger).into_any_element(),
        };

        let main = v_flex()
            .id("history")
            .flex_1()
            .h_full()
            .min_w_0()
            .px(px(tokens::size::PAGE_PAD_X))
            .pt(px(tokens::size::PAGE_PAD_TOP))
            .pb(px(tokens::size::PAGE_PAD_BOTTOM))
            .gap_4()
            .overflow_y_scrollbar()
            .child(
                page_header(
                    "History",
                    "Requests you sent from this workspace. Variables marked Secret and auth credentials are redacted before they're stored. Secrets typed straight into headers, the query or the body are not, and neither are short values.",
                    muted,
                )
                .child(clear),
            )
            .child(
                // One row at 1024 px as on the web: the search gives up width
                // (320 down to 200) before the selects wrap.
                // The row wraps to a second line when the window is too narrow, as the
                // web's wrapping Space does at 960 px (#912).
                h_flex()
                    .flex_wrap()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(200.))
                            .max_w(px(320.))
                            .child(
                                field(Input::new(&p.history_search))
                                    .h(px(28.))
                                    .prefix(icon(IconName::Search, 14., pl.mute)),
                            ),
                    )
                    .child(method_select)
                    .child(status_select)
                    .child(env_select),
            )
            .child(list);

        // The response of the selected entry, in a panel on the right.
        let detail = p.history_open.as_ref().map(|(_, method, url)| {
            let request = p.history_request.clone();
            let panel = p.history_panel.clone();
            v_flex()
                .id("history-panel")
                .track_focus(&p.history_panel)
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(px(720.))
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_history(cx);
                    }
                }))
                .shadow_lg()
                .border_l_1()
                .border_color(border)
                .bg(t.background)
                .child(
                    h_flex()
                        .min_h(px(56.))
                        .flex_none()
                        .px_6()
                        .gap_3()
                        .border_b_1()
                        .border_color(border)
                        .child(method_badge(method, 0.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(MONO)
                                .text_sm()
                                .child(url.clone()),
                        )
                        // On every row, as the web. Disabled when the send has no request
                        // to open, or (signed out) that request is no longer here.
                        .child({
                            let target = request.filter(|id| {
                                self.client.is_some() || self.ws.request(id).is_some()
                            });
                            Button::new("open-request")
                                .outline()
                                .small()
                                .label("Open request")
                                .disabled(target.is_none())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let Some(id) = target.clone() else { return };
                                    if this.client.is_none() {
                                        this.view = View::Requests;
                                        this.open_local(&id, window, cx);
                                    } else {
                                        this.open_team(
                                            id.clone(),
                                            "Requests".into(),
                                            String::new(),
                                            cx,
                                        )
                                    }
                                }))
                        })
                        .child(
                            Button::new("close-detail")
                                .ghost()
                                .small()
                                .label("✕")
                                .on_click(cx.listener(|this, _, _, cx| this.close_history(cx))),
                        ),
                )
                .child(div().flex_1().min_h_0().px(px(20.)).pt(px(10.)).child(
                    self.render_response(
                        &p.history_detail,
                        p.history_tab,
                        |this, tab| this.pages.history_tab = tab,
                        None,
                        cx,
                    ),
                ))
                .focus_trap("history-detail", &panel)
        });

        // The web's dim scrim: a click outside the panel closes it.
        div()
            .relative()
            .size_full()
            .child(h_flex().size_full().child(main))
            .children(detail.is_some().then(|| {
                div()
                    .id("history-scrim")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .bg(gpui::black().opacity(0.45))
                    .occlude()
                    .on_click(cx.listener(|this, _, _, cx| this.close_history(cx)))
            }))
            .children(detail)
            .into_any_element()
    }

    /// Screenshot mode only (REQUARA_SHOT_DIALOG=mock-…, with REQUARA_SHOT_VIEW=mocks and
    /// REQUARA_SHOT_SIGNED_IN): one sample mock server card, and "mock-new", "mock-settings"
    /// or "mock-delete" opens that dialog; "mock-cards" leaves the page as it is.
    #[cfg(feature = "screenshot")]
    pub(super) fn shot_mock(&mut self, d: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mock: Result<api::Mock, _> = serde_json::from_str(
            r#"{"id":"m1","name":"Petstore mock","apiName":"Petstore","apiVersion":"1.0.0",
                "url":"https://mock.requara.dev/m1","enabled":true,"latencyMs":120,
                "errorRate":5,"callsToday":42}"#,
        );
        if let Ok(mock) = mock {
            self.pages.mocks = Load::Ready(vec![mock]);
        }
        match d {
            "mock-new" => {
                self.open_new_mock(window, cx);
                let api = serde_json::from_value::<api::ApiItem>(serde_json::json!({
                    "id": "a1", "name": "Petstore", "status": "", "version": "1.0.0",
                }));
                if let Ok(api) = api {
                    self.pages.mock_apis = Load::Ready(api::ApiList {
                        items: vec![api],
                        counts: Default::default(),
                    });
                }
            }
            "mock-settings" => self.open_mock_settings("m1".into(), window, cx),
            "mock-delete" => self.open_delete_mock("m1".into(), cx),
            _ => {}
        }
        cx.notify();
    }

    /// Screenshot mode only. REQUARA_SHOT_HISTORY=1 fills History with sample
    /// rows (one failed). REQUARA_SHOT_MENU=method|status|env opens that filter's
    /// menu. REQUARA_SHOT_OPEN_HISTORY=1 opens the first row's panel with a
    /// sample response.
    #[cfg(feature = "screenshot")]
    pub(super) fn shot_history(&mut self) {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        if var("REQUARA_SHOT_HISTORY").is_none() {
            return;
        }
        let row = |id: &str,
                   method: &str,
                   url: &str,
                   status: i64,
                   ms: i64,
                   env: &str,
                   error: &str,
                   at: &str| HistoryItem {
            id: id.into(),
            method: method.into(),
            url: url.into(),
            status,
            duration_ms: ms,
            env_name: env.into(),
            error: error.into(),
            created_at: at.into(),
        };
        let rows = vec![
            row(
                "s1",
                "GET",
                "https://api.example.test/v1/pets?limit=20",
                200,
                42,
                "Staging",
                "",
                "2026-12-11T09:14:00Z",
            ),
            row(
                "s2",
                "POST",
                "https://api.example.test/v1/pets",
                500,
                318,
                "Staging",
                "",
                "2026-12-11T09:12:00Z",
            ),
            row(
                "s3",
                "DELETE",
                "https://api.example.test/v1/pets/7",
                0,
                0,
                "Local",
                "connect ECONNREFUSED 127.0.0.1:8081",
                "2026-12-11T08:40:00Z",
            ),
            row(
                "s4",
                "PATCH",
                "https://api.example.test/v1/owners/3",
                404,
                12,
                "Staging",
                "",
                "2026-12-10T18:02:00Z",
            ),
        ];
        // REQUARA_SHOT_HISTORY=web: the rows the web's History shows for the same four sends.
        let web = var("REQUARA_SHOT_HISTORY").as_deref() == Some("web");
        let rows = if web {
            let at = "2026-12-12T13:25:00Z";
            vec![
                row(
                    "w1",
                    "GET",
                    "https://api.github.com/zen",
                    200,
                    18,
                    "Personal",
                    "",
                    at,
                ),
                row(
                    "w2",
                    "GET",
                    "https://api.github.com/users/octocat",
                    200,
                    350,
                    "Personal",
                    "",
                    at,
                ),
                row(
                    "w3",
                    "GET",
                    "https://api.github.com/nope",
                    404,
                    148,
                    "Personal",
                    "",
                    at,
                ),
                row(
                    "w4",
                    "GET",
                    "http://127.0.0.1:9/fail",
                    0,
                    0,
                    "Personal",
                    "connection refused",
                    at,
                ),
            ]
        } else {
            rows
        };
        self.pages.history = Load::Ready(rows.clone());
        // REQUARA_SHOT_HISTORY_FILTER=method=POST|status=error|status=5xx|env=Staging sets one filter.
        if let Some((k, v)) = var("REQUARA_SHOT_HISTORY_FILTER")
            .as_deref()
            .and_then(|f| f.split_once('='))
        {
            match k {
                "method" => self.pages.history_method = Some(v.into()),
                "status" => self.pages.history_status = Some(v.into()),
                "env" => self.pages.history_env = Some(v.into()),
                _ => {}
            }
        }
        match var("REQUARA_SHOT_MENU").as_deref() {
            Some("method") => self.pages.history_menu = Some(HistoryMenu::Method),
            Some("status") => self.pages.history_menu = Some(HistoryMenu::Status),
            Some("env") => self.pages.history_menu = Some(HistoryMenu::Env),
            _ => {}
        }
        if let Some(open) = var("REQUARA_SHOT_OPEN_HISTORY") {
            // "error" opens the failed row with its error text: the third row, or the
            // fourth in the web set (the one with no status).
            let failed = open == "error";
            let shown = match (failed, web) {
                (true, true) => &rows[3],
                (true, false) => &rows[2],
                _ => &rows[0],
            };
            self.pages.history_open =
                Some((shown.id.clone(), shown.method.clone(), shown.url.clone()));
            self.pages.history_focus_due = true;
            // The fixture's row opens a saved request, so the button has one to open.
            self.pages.history_request = self.ws.requests().next().map(|r| r.id.clone());
            // REQUARA_SHOT_HISTORY_NO_REQUEST=1: a row without a saved request, for the disabled button.
            if var("REQUARA_SHOT_HISTORY_NO_REQUEST").is_some() {
                self.pages.history_request = None;
            }
            self.pages.history_detail = if failed {
                Load::Failed("connect ECONNREFUSED 127.0.0.1:9".into())
            } else {
                Load::Ready(
                    LocalResponse {
                        status: 200,
                        status_text: "OK".into(),
                        duration_ms: if web { 18 } else { 42 },
                        size_bytes: if web { 26 } else { 118 },
                        headers: if web {
                            (1..=8)
                                .map(|i| (format!("header-{i}"), "value".into()))
                                .collect()
                        } else {
                            vec![("content-type".into(), "application/json".into())]
                        },
                        body: if web {
                            "Keep it logically awesome.".into()
                        } else {
                            "{\n  \"data\": [{ \"id\": 7, \"name\": \"Biscuit\" }]\n}".into()
                        },
                    }
                    .into(),
                )
            };
        }
    }

    /// One History filter: the web's borderless Select with its menu.
    fn history_select(&self, kind: HistoryMenu, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.pages;
        let pal = pal(cx);
        let envs: Vec<String> = self
            .envs
            .ready()
            .map(|e| {
                e.items
                    .iter()
                    .filter(|e| !e.is_global)
                    .map(|e| e.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        // (label, value): a None value is the "All" row.
        let (current, width, options): (String, f32, Vec<(String, Option<String>)>) = match kind {
            HistoryMenu::Method => (
                p.history_method
                    .clone()
                    .unwrap_or_else(|| "All methods".into()),
                140.,
                std::iter::once(("All methods".to_string(), None))
                    .chain(
                        ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"]
                            .into_iter()
                            .map(|m| (m.to_string(), Some(m.to_string()))),
                    )
                    .collect(),
            ),
            HistoryMenu::Status => (
                match p.history_status.as_deref() {
                    None => "All statuses".into(),
                    Some("error") => "Failed to send".into(),
                    Some(s) => s.to_string(),
                },
                140.,
                std::iter::once(("All statuses".to_string(), None))
                    .chain(
                        ["2xx", "3xx", "4xx", "5xx"]
                            .into_iter()
                            .map(|c| (c.to_string(), Some(c.to_string()))),
                    )
                    .chain(std::iter::once((
                        "Failed to send".to_string(),
                        Some("error".to_string()),
                    )))
                    .collect(),
            ),
            HistoryMenu::Env => (
                p.history_env
                    .clone()
                    .unwrap_or_else(|| "All environments".into()),
                160.,
                std::iter::once(("All environments".to_string(), None))
                    .chain(envs.into_iter().map(|n| (n.clone(), Some(n))))
                    .collect(),
            ),
        };
        let open = p.history_menu == Some(kind);
        let (id, selected) = match kind {
            HistoryMenu::Method => ("hf-method", p.history_method.clone()),
            HistoryMenu::Status => ("hf-status", p.history_status.clone()),
            HistoryMenu::Env => ("hf-env", p.history_env.clone()),
        };
        let trigger = h_flex()
            .id(id)
            .w(px(width))
            .h(px(28.))
            .px(px(10.))
            .gap(px(8.))
            .rounded(px(7.))
            .border_1()
            .border_color(pal.control_line)
            .bg(pal.raise)
            .text_sm()
            .text_color(pal.text)
            .hover(|d| d.bg(pal.hover))
            .child(div().flex_1().min_w_0().truncate().child(current))
            .child(icon(IconName::ChevronDown, 12., pal.mute))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.pages.history_menu = if open { None } else { Some(kind) };
                cx.notify();
            }));
        div()
            .relative()
            .flex_none()
            .child(trigger)
            .when(open, |d| {
                // Deferred, so the menu paints over the table below the row.
                d.child(deferred(
                    menu(&pal)
                        .top(px(32.))
                        .left_0()
                        .min_w(px(width))
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.pages.history_menu = None;
                            cx.notify();
                        }))
                        .children(options.into_iter().map(|(label, value)| {
                            let chosen = value == selected;
                            let item_id = format!("{id}-{label}");
                            menu_item(SharedString::from(item_id), &pal)
                                .justify_between()
                                .child(div().truncate().child(label))
                                .when(chosen, |d| d.child(icon(IconName::Check, 14., pal.accent)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    match kind {
                                        HistoryMenu::Method => {
                                            this.pages.history_method = value.clone()
                                        }
                                        HistoryMenu::Status => {
                                            this.pages.history_status = value.clone()
                                        }
                                        HistoryMenu::Env => this.pages.history_env = value.clone(),
                                    }
                                    this.pages.history_menu = None;
                                    cx.notify();
                                }))
                        })),
                ))
            })
            .into_any_element()
    }

    // ----- Environments -----

    /// Screenshot mode: opens REQUARA_SHOT_ENV and, once told to, types
    /// REQUARA_SHOT_ENV_EDIT's value into that row and saves.
    #[cfg(feature = "screenshot")]
    fn shot_env_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shot) = &self.pages.shot_env else {
            return;
        };
        let Some(id) = self
            .envs
            .ready()
            .and_then(|e| e.items.iter().find(|e| e.name == shot.name))
            .map(|e| e.id.clone())
        else {
            return;
        };
        if self.pages.env_selected.as_deref() != Some(id.as_str()) {
            self.select_env(id, cx);
            return;
        }
        if !shot.go {
            return;
        }
        let Some(rows) = &self.pages.env_rows else {
            if !shot.waiting_logged {
                eprintln!(
                    "screenshot: environment {:?}: variables haven't loaded yet, waiting before the edit",
                    shot.name
                );
                if let Some(shot) = &mut self.pages.shot_env {
                    shot.waiting_logged = true;
                }
            }
            return;
        };
        if let Some((key, value)) = &shot.edit {
            match rows.iter().find(|r| r.key.read(cx).value() == key.as_str()) {
                None => eprintln!(
                    "screenshot: environment {:?} has no variable {key:?}; nothing edited",
                    shot.name
                ),
                Some(row) if row.value.read(cx).value() == value.as_str() => eprintln!(
                    "screenshot: {key:?} in {:?} already has that value; nothing to save",
                    shot.name
                ),
                Some(row) => {
                    let value = value.clone();
                    row.value.update(cx, |s, cx| s.set_value(value, window, cx));
                }
            }
        }
        if let Some((key, kind)) = shot.kind.clone()
            && let Some(rows) = &mut self.pages.env_rows
            && let Some(row) = rows
                .iter_mut()
                .find(|r| r.key.read(cx).value() == key.as_str())
        {
            row.kind = kind;
        }
        self.pages.shot_env = None;
        self.save_env(cx);
    }

    /// Whether the variables table has unsaved edits.
    pub(super) fn env_edited(&self, cx: &App) -> bool {
        match (&self.pages.env_rows, &self.pages.env_vars) {
            (Some(rows), Load::Ready(vars)) => {
                patch(vars, rows, cx).map_or(true, |p| !p.is_empty())
            }
            _ => false,
        }
    }

    /// Reads the variables on screen again, unless they have edits that are not saved.
    pub(super) fn reload_env(&mut self, cx: &mut Context<Self>) {
        let edited = self.env_edited(cx);
        if let Some(id) = self.pages.env_selected.clone().filter(|_| !edited) {
            self.select_env(id, cx);
        }
    }

    pub(super) fn select_env(&mut self, id: String, cx: &mut Context<Self>) {
        self.pages.env_selected = Some(id.clone());
        self.pages.env_vars = Load::Loading;
        self.pages.env_rows = None;
        self.pages.env_notice = None;
        if self.client.is_none() {
            self.pages.env_vars = self
                .ws
                .variables(&id)
                .map_or_else(|e| Load::Failed(format!("{e:#}")), Load::Ready);
            cx.notify();
            return;
        }
        self.fetch(
            cx,
            move |c| c.variables(&id).map(|v| (id, v)),
            |this, r| match r {
                // Ignore an answer for an environment the person has since left.
                Ok((id, vars)) if this.pages.env_selected.as_deref() == Some(id.as_str()) => {
                    this.pages.env_vars = Load::Ready(vars);
                    this.pages.env_rows = None;
                }
                Ok(_) => {}
                Err(e) => this.pages.env_vars = Load::Failed(e),
            },
        );
        cx.notify();
    }

    fn save_env(&mut self, cx: &mut Context<Self>) {
        let (Some(id), Some(rows), Load::Ready(vars)) = (
            self.pages.env_selected.clone(),
            &self.pages.env_rows,
            &self.pages.env_vars,
        ) else {
            return;
        };
        let body = match patch(vars, rows, cx) {
            Ok(p) if p.is_empty() => return,
            Ok(p) => p,
            Err(e) => {
                self.pages.env_notice = Some(format!("Couldn't save: {e}"));
                cx.notify();
                return;
            }
        };
        if self.client.is_none() {
            // On this computer: applied and saved straight away.
            let r = self
                .ws
                .change(|w| w.patch_variables(&id, &body))
                .map_err(|e| format!("{e:#}"));
            self.env_saved(&id, r);
            self.refresh_local();
            cx.notify();
            return;
        }
        self.pages.env_saving = true;
        self.pages.env_notice = None;
        let saved = id.clone();
        self.fetch(
            cx,
            move |c| {
                c.patch_variables(&id, &body).map_err(|e| {
                    // A rename onto a name someone else has since taken; your
                    // edits stay on screen. The web's wording.
                    if is_conflict(&e) {
                        anyhow::anyhow!(
                            "{e}. Someone may have added it meanwhile: choose another name and save again."
                        )
                    } else {
                        e
                    }
                })
            },
            move |this, r| this.env_saved(&saved, r),
        );
        // The counts in the list and the header's environment picker.
        self.fetch(
            cx,
            |c| c.environments(),
            |this, r| {
                if let Ok(e) = r {
                    this.envs = Load::Ready(e);
                }
            },
        );
        cx.notify();
    }

    /// The server's answer to a save of environment `id`. Ignored, apart from
    /// the spinner, when the person has since opened another environment.
    fn env_saved(&mut self, id: &str, r: Result<Vec<Variable>, String>) {
        self.pages.env_saving = false;
        if self.pages.env_selected.as_deref() != Some(id) {
            return;
        }
        match r {
            Ok(vars) => {
                self.pages.env_vars = Load::Ready(vars);
                self.pages.env_rows = None; // rebuilt from what the server stored
            }
            Err(e) => self.pages.env_notice = Some(format!("Couldn't save: {e}")),
        }
    }

    fn create_env(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.pages.new_env.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        self.pages
            .new_env
            .update(cx, |s, cx| s.set_value("", window, cx));
        if self.client.is_none() {
            match self.ws.change(|w| Ok(w.create_environment(&name))) {
                Ok(id) => {
                    self.refresh_local();
                    self.pages.env_selected = Some(id);
                    self.pages.env_vars = Load::Ready(vec![]);
                    self.pages.env_rows = None;
                }
                Err(e) => {
                    self.pages.env_notice = Some(format!("Couldn't create the environment: {e:#}"))
                }
            }
            cx.notify();
            return;
        }
        self.fetch(
            cx,
            move |c| {
                let id = c.create_environment(&name)?;
                Ok((id, c.environments()?))
            },
            |this, r| match r {
                Ok((id, envs)) => {
                    this.envs = Load::Ready(envs);
                    this.pages.env_selected = Some(id);
                    this.pages.env_vars = Load::Ready(vec![]);
                    this.pages.env_rows = None;
                }
                Err(e) => {
                    this.pages.env_notice = Some(format!("Couldn't create the environment: {e}"))
                }
            },
        );
    }

    pub(super) fn render_environments(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme();
        let (muted, border) = (t.muted_foreground, t.border);
        let pl = pal(cx);
        let primary: Hsla = pl.accent;
        let dark = t.is_dark();
        let p = &self.pages;
        let envs = self
            .envs
            .ready()
            .map(|e| e.items.clone())
            .unwrap_or_default();
        let selected = envs.iter().find(|e| Some(&e.id) == p.env_selected.as_ref());

        // In a narrow window the list gives way first, then the Variable and Type columns.
        let list = v_flex()
            .w(px(240.))
            .flex_shrink(1_000_000.)
            .min_w(px(160.))
            .p(px(4.))
            .rounded_lg()
            .border_1()
            .border_color(border)
            .children(envs.iter().map(|e| {
                let active = Some(&e.id) == p.env_selected.as_ref();
                let id = e.id.clone();
                h_flex()
                    .id(SharedString::from(format!("env-row-{}", e.id)))
                    .h(px(36.))
                    // The web's `0 12px` and 10px gap; the count's glyphs sit half a
                    // pixel further in than the web's, hence the right side.
                    .pl(px(12.))
                    .pr(px(11.5))
                    .gap(px(10.))
                    .rounded_md()
                    .text_sm()
                    .when(active, |d| {
                        // The web's `controlItemBgActive` is `--rq-raise`.
                        d.bg(pl.raise)
                            .text_color(primary)
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .hover(|d| d.bg(t.muted))
                    .when(!e.is_global, |d| {
                        d.child(dot(parse_hex(&e.color).unwrap_or(muted), 6.))
                    })
                    .child(div().flex_1().truncate().child(e.name.clone()))
                    .child(
                        div()
                            .text_size(fs_sm())
                            .text_color(muted)
                            .child(e.count.to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.select_env(id.clone(), cx)))
            }));

        let table: AnyElement = match (&p.env_rows, &p.env_vars, selected) {
            (Some(rows), Load::Ready(vars), Some(env)) => {
                let dirty = !matches!(patch(vars, rows, cx), Ok(p) if p.is_empty());
                let last = rows.len().saturating_sub(1);
                let head = h_flex()
                    .h(px(40.))
                    .bg(t.muted)
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(pl.dim)
                    .child(div().w(px(44.)).flex_none())
                    // The web's `0 12px`, in pixels: `px_3()` follows the rem size.
                    .child(var_col(div()).px(px(12.)).child("Variable"))
                    .child(value_col(div()).px(px(12.)).child("Value"))
                    .child(type_col(div()).px(px(12.)).child("Type"))
                    .child(div().w(px(40.)).flex_none());
                let body =
                    rows.iter().enumerate().map(|(i, r)| {
                        let blank = i == last && r.key.read(cx).value().is_empty();
                        let kind_label = match r.kind.as_str() {
                            "secret" => "secret",
                            "script" => "set by script",
                            _ => "default",
                        };
                        h_flex()
                            .h(px(44.))
                            .border_t_1()
                            .border_color(border)
                            .child(h_flex().w(px(44.)).flex_none().justify_center().when(
                                !blank,
                                |d| {
                                    d.child(
                                        checkbox(
                                            SharedString::from(format!("var-on-{i}")),
                                            r.enabled,
                                            &pal(cx),
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if let Some(r) = this
                                                    .pages
                                                    .env_rows
                                                    .as_mut()
                                                    .and_then(|rows| rows.get_mut(i))
                                                {
                                                    r.enabled = !r.enabled;
                                                }
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                },
                            ))
                            .child(
                                var_col(div())
                                    .font_family(MONO)
                                    .child(Input::new(&r.key).appearance(false).pl(px(CELL_INSET))),
                            )
                            .child(
                                value_col(div())
                                    .debug_selector(move || format!("var-value-{i}"))
                                    .font_family(MONO)
                                    .child(
                                        // A secret has a lock in front, like the web.
                                        Input::new(&r.value)
                                            .appearance(false)
                                            .pl(px(CELL_INSET))
                                            .when(r.kind == "secret", |d| {
                                                d.prefix(icon(IconName::Lock, 14., pl.mute))
                                            }),
                                    ),
                            )
                            .child(
                                // Click to change the type: default → secret → set by script.
                                type_col(h_flex())
                                    .id(SharedString::from(format!("var-kind-{i}")))
                                    // The web's borderless Select: 1px edge plus 10px
                                    // padding, label filling, chevron at the right end.
                                    .px(px(11.))
                                    .gap(px(8.))
                                    .text_sm()
                                    .hover(|d| d.text_color(primary))
                                    .child(div().flex_1().min_w_0().truncate().child(kind_label))
                                    .child(icon(IconName::ChevronDown, 12., pl.mute))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(r) = this
                                            .pages
                                            .env_rows
                                            .as_mut()
                                            .and_then(|rows| rows.get_mut(i))
                                        {
                                            r.kind = match r.kind.as_str() {
                                                "default" => "secret",
                                                "secret" => "script",
                                                _ => "default",
                                            }
                                            .to_string();
                                            let secret = r.kind == "secret";
                                            r.value.update(cx, |s, cx| {
                                                s.set_masked(secret, window, cx)
                                            });
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                h_flex()
                                    .debug_selector(move || format!("var-del-cell-{i}"))
                                    .w(px(40.))
                                    .flex_none()
                                    .justify_center()
                                    .when(!blank, |d| {
                                        d.child(
                                            icon_btn(
                                                SharedString::from(format!("var-del-{i}")),
                                                IconName::Trash,
                                                24.,
                                                &pl,
                                            )
                                            // The web's text button is dim, not mute.
                                            .text_color(pl.dim)
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    if let Some(rows) = this.pages.env_rows.as_mut()
                                                        && i < rows.len()
                                                    {
                                                        rows.remove(i);
                                                    }
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                    }),
                            )
                    });
                let is_active = Some(&env.id) == self.active_env.as_ref();
                v_flex()
                    // The width at which every column has its full size.
                    .flex_basis(px(44. + VAR_COL + VALUE_MIN + TYPE_COL + 40.))
                    .flex_grow(1.)
                    .flex_shrink(1.)
                    .min_w_0()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(env.name.clone()))
                            // The web's tags carry a 4px right margin on top of the row's 8px gap.
                            .when(is_active, |d| d.child(tag("Active", tokens::tag_ok(dark)).mr(px(4.))))
                            .when(env.is_global, |d| d.child(tag_plain("Applies to every environment", &pl).mr(px(4.))))
                            .when(self.client.is_none(), |d| d.child(self.local_env_actions(&env.id, cx)))
                            // Environments on this computer keep no history.
                            .when(self.client.is_some(), |d| {
                                let id = env.id.clone();
                                d.child(
                                    div()
                                        .debug_selector(|| "env-versions".to_string())
                                        .child(
                                            Button::new("env-versions")
                                                .outline()
                                                .label("Versions")
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.open_dialog(
                                                        Dialog::EnvVersions(id.clone()),
                                                        window,
                                                        cx,
                                                    )
                                                })),
                                        ),
                                )
                            })
                            .child(
                                Button::new("save-env")
                                    .primary()
                                    .label("Save")
                                    .disabled(!dirty)
                                    .loading(p.env_saving)
                                    .on_click(cx.listener(|this, _, _, cx| this.save_env(cx))),
                            ),
                    )
                    .child(v_flex().rounded_lg().border_1().border_color(border).overflow_hidden().child(head).children(body))
                    .child(div().pt(px(1.)).child(if self.client.is_none() {
                        alert_warning(
                            "Signed out, environments are kept on this computer, secret values included, in workspace-v1.json.",
                            &pl,
                        )
                    } else {
                        alert_warning(
                            // The web's wording, with "this app" where the web says "the browser".
                            "Secret values are encrypted on the server and never sent back to this app, written to history, or included in shared links.",
                            &pl,
                        )
                    }))
                    .into_any_element()
            }
            // Couldn't load: the web's error alert in place of the table (#975).
            (_, Load::Failed(e), sel) => {
                let sel = sel.map(|s| s.id.clone());
                load_error(
                    "env-vars-load-error",
                    "Couldn't load this environment's variables",
                    e.clone(),
                    &pl,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(id) = sel.clone() {
                            this.select_env(id, cx);
                        }
                    }),
                )
                .into_any_element()
            }
            _ if envs.is_empty() && self.envs.ready().is_some() => {
                // The web's EnvironmentPane with no environments: a card with the
                // empty state, and a line that says where to add one.
                v_flex()
                    .items_center()
                    .py_8()
                    .px_6()
                    .rounded_lg()
                    .border_1()
                    .border_color(border)
                    .child(icon(IconName::Inbox, 22., muted).opacity(0.7).mb_2())
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("No environments yet"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child("Use New environment to add one."),
                    )
                    .into_any_element()
            }
            _ => note("Loading variables…", muted).into_any_element(),
        };

        v_flex()
            .id("environments")
            .size_full()
            .px(px(tokens::size::PAGE_PAD_X))
            .pt(px(tokens::size::PAGE_PAD_TOP))
            .pb(px(tokens::size::PAGE_PAD_BOTTOM))
            .gap_4()
            .overflow_y_scrollbar()
            .child(
                page_header(
                    "Environments",
                    "Variables resolve in URLs, headers, bodies and scripts as {{name}}.",
                    muted,
                )
                // The web's header has 20px under it; this page's gap is 16.
                .mb(px(4.))
                .child(div().w(px(240.)).child(field(Input::new(&p.new_env))))
                .child(
                    Button::new("new-env")
                        .primary()
                        .label("New environment")
                        .on_click(cx.listener(|this, _, window, cx| this.create_env(window, cx))),
                ),
            )
            .children(
                p.env_notice
                    .clone()
                    .map(|n| div().text_sm().text_color(t.danger).child(n)),
            )
            // The web's 16px, in pixels: `gap_4()` follows the rem size and came out at 15.
            // With no environments the web shows only its empty card: no list box.
            .child(
                h_flex()
                    .items_start()
                    .gap(px(16.))
                    .children((!envs.is_empty()).then_some(list))
                    .child(table),
            )
            .into_any_element()
    }

    // ----- Mock servers -----

    fn load_mocks(&mut self, cx: &mut Context<Self>) {
        // Signed out there is no server to read: the page shows empty lists (#922).
        if self.client.is_none() {
            return;
        }
        self.start_mock_feed(cx);
        self.fetch(
            cx,
            |c| c.mocks(),
            |this, r| this.pages.mocks = r.map_or_else(Load::Failed, Load::Ready),
        );
        self.fetch(
            cx,
            |c| c.mock_calls(),
            |this, r| this.pages.mock_calls = r.map_or_else(Load::Failed, Load::Ready),
        );
    }

    /// Starts the live calls stream for the current sign-in. A thread reads the
    /// server's stream and reconnects after a drop, backing off while it can't
    /// connect; a task moves what it reads onto the page. A new sign-in starts
    /// a new feed, and the older thread and task stop.
    fn start_mock_feed(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let session = client.session_key();
        if self.pages.mock_feed_session == Some(session) {
            return;
        }
        self.pages.mock_feed_session = Some(session);
        let generation = self.pages.mock_feed_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let current = self.pages.mock_feed_gen.clone();
        let (tx, rx) = std::sync::mpsc::channel::<crate::api::MockFeed>();
        let thread_current = current.clone();
        std::thread::spawn(move || {
            let mut failures: u32 = 0;
            loop {
                if thread_current.load(Ordering::SeqCst) != generation {
                    return;
                }
                let connected = std::cell::Cell::new(false);
                let started = std::time::Instant::now();
                let _ = client.mock_call_feed(|feed| {
                    if matches!(feed, crate::api::MockFeed::Live(true)) {
                        connected.set(true);
                    }
                    thread_current.load(Ordering::SeqCst) == generation && tx.send(feed).is_ok()
                });
                if thread_current.load(Ordering::SeqCst) != generation {
                    return;
                }
                // A stream that stayed up for a few seconds (it ran, or hit its
                // one-minute limit) reconnects at once. One that closed straight
                // away counts as a failure, so it backs off like one that never connected.
                if connected.get() && started.elapsed() >= std::time::Duration::from_secs(5) {
                    failures = 0;
                    continue;
                }
                if tx.send(crate::api::MockFeed::Live(false)).is_err() {
                    return;
                }
                // Back off while it can't connect: 6, 12, 24, 48, then 60 s.
                failures = failures.saturating_add(1);
                std::thread::sleep(std::time::Duration::from_secs(
                    (3u64 << failures.min(5)).min(60),
                ));
            }
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(200))
                    .await;
                if current.load(Ordering::SeqCst) != generation {
                    return;
                }
                let feeds: Vec<crate::api::MockFeed> = rx.try_iter().collect();
                let alive = this.update(cx, |this, cx| {
                    if !feeds.is_empty() {
                        // Calls made while the stream was between connections were not
                        // sent: each (re)connection reloads the list.
                        let connected = feeds
                            .iter()
                            .any(|f| matches!(f, crate::api::MockFeed::Live(true)));
                        this.apply_mock_feed(feeds);
                        if connected {
                            this.fetch(
                                cx,
                                |c| c.mock_calls(),
                                |this, r| {
                                    this.pages.mock_calls = r.map_or_else(Load::Failed, Load::Ready)
                                },
                            );
                        }
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn apply_mock_feed(&mut self, feeds: Vec<crate::api::MockFeed>) {
        for feed in feeds {
            match feed {
                crate::api::MockFeed::Live(on) => self.pages.mock_live = on,
                crate::api::MockFeed::Call(call) => {
                    if let Load::Ready(calls) = &mut self.pages.mock_calls {
                        calls.insert(0, call.clone());
                        calls.truncate(50);
                    }
                    if let Load::Ready(mocks) = &mut self.pages.mocks
                        && let Some(m) = mocks.iter_mut().find(|m| m.name == call.mock_name)
                    {
                        m.calls_today += 1;
                    }
                }
            }
        }
    }

    /// Repaints the Mocks page while a local mock server runs, when it logs a call (#926).
    /// The listeners run on their own threads, so the page checks a few times a second.
    /// The loop ends once no mock runs, and a mock that starts restarts it.
    pub(super) fn start_local_mock_poll(&mut self, cx: &mut Context<Self>) {
        if self.pages.local_poll {
            return;
        }
        self.pages.local_poll = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(250))
                    .await;
                let keep = this.update(cx, |this, cx| {
                    if this.pages.local_mocks.take_new_calls() {
                        cx.notify();
                    }
                    let running = this.pages.local_mocks.any_running();
                    if !running {
                        this.pages.local_poll = false;
                    }
                    running
                });
                if !matches!(keep, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// The New mock server dialog, empty, with the APIs to pick from.
    fn open_new_mock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = self.mock_form_with(None, "", "0", "0", window, cx);
        self.open_mock_form(form, Dialog::NewMock, cx);
        if self.client.is_none() {
            // Signed out, the APIs are the ones on this computer (#926).
            let items = self
                .ws
                .api_collections()
                .into_iter()
                .filter_map(|c| {
                    serde_json::from_value::<api::ApiItem>(serde_json::json!({
                        "id": c.id,
                        "name": c.name,
                        "status": "",
                        "version": c.version,
                    }))
                    .ok()
                })
                .collect();
            self.pages.mock_apis = Load::Ready(api::ApiList {
                items,
                counts: Default::default(),
            });
            return;
        }
        self.pages.mock_apis = Load::Loading;
        self.fetch(
            cx,
            |c| c.apis(),
            |this, r| this.pages.mock_apis = r.map_or_else(Load::Failed, Load::Ready),
        );
    }

    /// The settings dialog for a mock server, filled in from the page.
    fn open_mock_settings(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.mock_rows().into_iter().find(|m| m.id == id) else {
            return;
        };
        let form = self.mock_form_with(
            Some(id.clone()),
            &m.name,
            &m.latency_ms.to_string(),
            &m.error_rate.to_string(),
            window,
            cx,
        );
        self.open_mock_form(form, Dialog::MockSettings(id), cx);
    }

    fn open_delete_mock(&mut self, id: String, cx: &mut Context<Self>) {
        self.pages.mock_error = None;
        self.dialog = Some(Dialog::DeleteMock(id));
        cx.notify();
    }

    fn mock_form_with(
        &mut self,
        editing: Option<String>,
        name: &str,
        latency: &str,
        error_rate: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> MockForm {
        let mut subs = vec![];
        let name = text_input("Payments sandbox", name, &mut subs, window, cx);
        let latency = text_input("0", latency, &mut subs, window, cx);
        let error_rate = text_input("0", error_rate, &mut subs, window, cx);
        // Enter in any field saves, as the web's form does.
        for input in [&name, &latency, &error_rate] {
            subs.push(cx.subscribe(input, |this, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::PressEnter { .. }) {
                    this.save_mock_form(cx);
                }
            }));
        }
        MockForm {
            editing,
            api: None,
            api_menu: false,
            name,
            latency,
            error_rate,
            tips: [
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
            ],
            subs,
        }
    }

    fn open_mock_form(&mut self, form: MockForm, dialog: Dialog, cx: &mut Context<Self>) {
        self.pages.mock_form = Some(form);
        self.pages.mock_error = None;
        self.dialog = Some(dialog);
        cx.notify();
    }

    /// Creates the mock server, or saves its settings, and reloads the list.
    fn save_mock_form(&mut self, cx: &mut Context<Self>) {
        if self.pages.mock_saving {
            return;
        }
        let Some(form) = self.pages.mock_form.as_ref() else {
            return;
        };
        let name = form.name.read(cx).value().trim().to_string();
        let latency = form.latency.read(cx).value().trim().parse::<i64>();
        let error_rate = form.error_rate.read(cx).value().trim().parse::<i64>();
        let editing = form.editing.clone();
        let api = form.api.clone();
        let (Ok(latency), Ok(error_rate)) = (latency, error_rate) else {
            self.pages.mock_error =
                Some("Enter whole numbers for the latency and the error rate.".into());
            cx.notify();
            return;
        };
        if editing.is_none() && api.is_none() {
            self.pages.mock_error = Some("Pick the API to mock".into());
            cx.notify();
            return;
        }
        if !(0..=10000).contains(&latency) {
            self.pages.mock_error = Some("Added latency is 0 to 10000 ms.".into());
            cx.notify();
            return;
        }
        if !(0..=100).contains(&error_rate) {
            self.pages.mock_error = Some("Error injection is 0 to 100%.".into());
            cx.notify();
            return;
        }
        if self.client.is_none() {
            // Signed out, the mock server is saved and run on this computer (#926).
            // The name defaults to the API's name, as the web does when it is left out.
            let (api_name, api_version) = match &api {
                Some((id, label)) => self
                    .ws
                    .api_collections()
                    .into_iter()
                    .find(|c| &c.id == id)
                    .map(|c| (c.name, c.version))
                    .unwrap_or_else(|| (label.clone(), String::new())),
                None => (String::new(), String::new()),
            };
            let name = if name.is_empty() {
                api_name.clone()
            } else {
                name
            };
            let result = match &editing {
                Some(id) => self
                    .pages
                    .local_mocks
                    .update(id, &name, latency, error_rate),
                None if name.is_empty() => Err("Pick the API to mock".to_string()),
                None => self.pages.local_mocks.create(
                    &name,
                    &api_name,
                    &api_version,
                    latency,
                    error_rate,
                ),
            };
            self.start_local_mock_poll(cx);
            match result {
                Ok(()) => {
                    self.pages.mock_error = None;
                    self.pages.mock_form = None;
                    self.dialog = None;
                }
                Err(e) => self.pages.mock_error = Some(e),
            }
            cx.notify();
            return;
        }
        self.pages.mock_saving = true;
        self.pages.mock_error = None;
        self.fetch(
            cx,
            move |c| {
                match &editing {
                    Some(id) => c.update_mock(id, &name, latency, error_rate)?,
                    None => {
                        let api_id = api.map(|a| a.0).unwrap_or_default();
                        c.create_mock(&api_id, &name, latency, error_rate)?
                    }
                }
                c.mocks()
            },
            |this, r| {
                this.pages.mock_saving = false;
                match r {
                    Ok(mocks) => {
                        this.pages.mocks = Load::Ready(mocks);
                        this.pages.mock_form = None;
                        this.dialog = None;
                    }
                    Err(e) => this.pages.mock_error = Some(e),
                }
            },
        );
        cx.notify();
    }

    /// Deletes a mock server, then reloads the list and the calls.
    fn delete_mock(&mut self, id: String, cx: &mut Context<Self>) {
        if self.client.is_none() {
            match self.pages.local_mocks.delete(&id) {
                Ok(()) => self.dialog = None,
                Err(e) => self.pages.mock_error = Some(e),
            }
            cx.notify();
            return;
        }
        if self.pages.mock_saving {
            return;
        }
        self.pages.mock_saving = true;
        self.pages.mock_error = None;
        self.fetch(
            cx,
            move |c| {
                c.delete_mock(&id)?;
                Ok((c.mocks()?, c.mock_calls()?))
            },
            |this, r| {
                this.pages.mock_saving = false;
                match r {
                    Ok((mocks, calls)) => {
                        this.pages.mocks = Load::Ready(mocks);
                        this.pages.mock_calls = Load::Ready(calls);
                        this.dialog = None;
                    }
                    Err(e) => this.pages.mock_error = Some(e),
                }
            },
        );
        cx.notify();
    }

    /// The mock servers the page lists: the server's when signed in, this computer's when not.
    fn mock_rows(&self) -> Vec<api::Mock> {
        if self.client.is_some() {
            self.pages.mocks.ready().cloned().unwrap_or_default()
        } else {
            self.pages.local_mocks.rows()
        }
    }

    /// The New mock server and Mock server settings dialog, laid out as the web's.
    pub(super) fn render_mock_form(
        &self,
        p: &Pal,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(form) = self.pages.mock_form.as_ref() else {
            return mock_dialog(p)
                .child("This mock server is gone.")
                .into_any_element();
        };
        let creating = form.editing.is_none();
        let saving = self.pages.mock_saving;
        // A number field: its unit inside, and what it does in the info icon's tooltip. The
        // icon is a tab stop named "About …" whose tip also shows while it has the focus, so
        // the keyboard reaches it as on the web.
        let number = |id: &'static str,
                      label: &'static str,
                      tip: &'static str,
                      unit: &'static str,
                      input: &Entity<InputState>,
                      handle: &FocusHandle| {
            let focused = handle.is_focused(window);
            let info = focus_ring(
                div()
                    .id(id)
                    .relative()
                    .rounded(px(3.))
                    .role(Role::Button)
                    .aria_label(format!("About {label}"))
                    .child(icon(IconName::Info, 12., p.mute))
                    .when(!focused, |d| {
                        d.tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
                        })
                    }),
                handle,
                p.popover,
            )
            .when(focused, |d| {
                d.child(deferred(
                    div()
                        .absolute()
                        // Above the icon, as the web's tip (side="top", #974), so the field
                        // under it stays visible.
                        .bottom(px(18.))
                        .left(px(-8.))
                        .debug_selector(move || format!("{id}-tip"))
                        .whitespace_nowrap()
                        .py(px(2.))
                        .px(px(8.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(p.line2)
                        .bg(p.popover)
                        .shadow_md()
                        .text_sm()
                        .text_color(p.text)
                        .child(tip),
                ))
            });
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(6.))
                .child(
                    h_flex()
                        .gap(px(6.))
                        .child(field_label(label, p).line_height(px(18.)))
                        .child(info),
                )
                .child(
                    field(Input::new(input))
                        .h(px(28.))
                        .suffix(div().text_size(fs_sm()).text_color(p.mute).child(unit)),
                )
        };
        let mut body = mock_dialog(p).gap(px(16.)).child(self.mock_dialog_title(
            if creating {
                "New mock server".to_string()
            } else {
                "Mock server settings".to_string()
            },
            p,
            cx,
        ));
        if creating {
            body = body.child(
                v_flex()
                    .gap(px(6.))
                    .child(field_label("API", p).line_height(px(18.)))
                    .child(self.mock_api_picker(form, p, cx)),
            );
        }
        body = body
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(field_label("Name", p).line_height(px(18.)))
                    .child(field(Input::new(&form.name)).h(px(28.))),
            )
            .child(
                h_flex()
                    .gap(px(16.))
                    .child(number(
                        "mock-latency-info",
                        "Added latency",
                        "Delay added before each mock response",
                        "ms",
                        &form.latency,
                        &form.tips[0],
                    ))
                    .child(number(
                        "mock-error-info",
                        "Error injection",
                        "Share of calls that get a 500",
                        "%",
                        &form.error_rate,
                        &form.tips[1],
                    )),
            );
        if let Some(e) = self.pages.mock_error.clone() {
            body = body.child(div().text_sm().text_color(rgb(tok().err)).child(e));
        }
        body.child(
            h_flex()
                .justify_end()
                .gap(px(8.))
                // The web's last field has a 16 px bottom margin, and the buttons 20 px above;
                // measured against the web, 18 here puts them on the same line.
                .mt(px(18.))
                .child(
                    Button::new("mock-cancel")
                        .outline()
                        .h(px(28.))
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                )
                .child(
                    Button::new("mock-save")
                        .primary()
                        .h(px(28.))
                        .label(if creating { "Create" } else { "Save" })
                        .disabled(saving)
                        .on_click(cx.listener(|this, _, _, cx| this.save_mock_form(cx))),
                ),
        )
        .into_any_element()
    }

    /// The title row of a mock server dialog: 20 px, with the web's 22 px close button.
    pub(super) fn mock_dialog_title(&self, title: String, p: &Pal, cx: &mut Context<Self>) -> Div {
        dialog_title(title, p)
            .flex_none()
            .h(px(20.))
            .child(self.close_button(p, cx).size(px(22.)))
    }

    /// The API a new mock server is for: a field that opens the list of APIs.
    fn mock_api_picker(&self, form: &MockForm, p: &Pal, cx: &mut Context<Self>) -> AnyElement {
        let shown = form
            .api
            .as_ref()
            .map(|a| a.1.clone())
            .unwrap_or_else(|| "Pick an API".into());
        let mut picker = v_flex().child(
            h_flex()
                .id("mock-api")
                .h(px(28.))
                .px(px(10.))
                .gap(px(8.))
                .rounded(px(7.))
                .border_1()
                .border_color(p.control_line)
                .bg(p.raise)
                .text_sm()
                .text_color(if form.api.is_some() { p.text } else { p.mute })
                .child(div().flex_1().min_w_0().truncate().child(shown))
                .child(icon(IconName::ChevronDown, 12., p.mute))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(f) = this.pages.mock_form.as_mut() {
                        f.api_menu = !f.api_menu;
                    }
                    cx.notify();
                })),
        );
        if form.api_menu {
            let rows: Vec<AnyElement> = match &self.pages.mock_apis {
                Load::Ready(list) if list.items.is_empty() => vec![
                    div()
                        .p_2()
                        .text_sm()
                        .text_color(p.mute)
                        .child("No APIs yet. Create one first.")
                        .into_any_element(),
                ],
                Load::Ready(list) => list
                    .items
                    .iter()
                    .map(|a| {
                        let (id, label) = (a.id.clone(), format!("{} {}", a.name, a.version));
                        let shown = label.clone();
                        menu_item(SharedString::from(format!("mock-api-{}", a.id)), p)
                            .child(div().truncate().child(shown))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(f) = this.pages.mock_form.as_mut() {
                                    f.api = Some((id.clone(), label.clone()));
                                    f.api_menu = false;
                                }
                                cx.notify();
                            }))
                            .into_any_element()
                    })
                    .collect(),
                Load::Failed(e) => vec![
                    div()
                        .p_2()
                        .text_sm()
                        .text_color(rgb(tok().err))
                        .child(e.clone())
                        .into_any_element(),
                ],
                _ => vec![
                    div()
                        .p_2()
                        .text_sm()
                        .text_color(p.mute)
                        .child("Loading APIs…")
                        .into_any_element(),
                ],
            };
            picker = picker.child(
                v_flex()
                    .mt_1()
                    .p_1()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.line2)
                    .children(rows),
            );
        }
        picker.into_any_element()
    }

    /// Delete confirmation for a mock server.
    pub(super) fn render_mock_delete(
        &self,
        id: &str,
        p: &Pal,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = self
            .mock_rows()
            .into_iter()
            .find(|m| m.id == id)
            .map(|m| m.name)
            .unwrap_or_else(|| "this mock server".into());
        let id = id.to_string();
        let saving = self.pages.mock_saving;
        let mut body = mock_dialog(p)
            .gap(px(14.))
            .child(self.mock_dialog_title(format!("Delete {name}?"), p, cx))
            .child(div().text_sm().line_height(px(18.85)).text_color(p.mute).child(
                "Its URL stops working and its call history is deleted too. This can't be undone.",
            ));
        if let Some(e) = self.pages.mock_error.clone() {
            body = body.child(div().text_sm().text_color(rgb(tok().err)).child(e));
        }
        body.child(
            h_flex()
                .justify_end()
                .gap(px(8.))
                .mt(px(4.))
                .child(
                    Button::new("mock-delete-cancel")
                        .outline()
                        .h(px(28.))
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                )
                .child(
                    Button::new("mock-delete-ok")
                        .danger()
                        .h(px(28.))
                        .label("Delete")
                        .disabled(saving)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.delete_mock(id.clone(), cx)),
                        ),
                ),
        )
        .into_any_element()
    }

    fn toggle_mock(&mut self, id: String, enabled: bool, cx: &mut Context<Self>) {
        if self.client.is_none() {
            self.start_local_mock_poll(cx);
            if let Err(e) = self.pages.local_mocks.set_enabled(&id, enabled) {
                self.pages.mock_error = Some(e);
            }
            cx.notify();
            return;
        }
        // Show the change straight away; reload to confirm what the server did.
        if let Load::Ready(mocks) = &mut self.pages.mocks
            && let Some(m) = mocks.iter_mut().find(|m| m.id == id)
        {
            m.enabled = enabled;
        }
        self.fetch(
            cx,
            move |c| {
                c.set_mock_enabled(&id, enabled)?;
                c.mocks()
            },
            |this, r| this.pages.mocks = r.map_or_else(Load::Failed, Load::Ready),
        );
        cx.notify();
    }

    pub(super) fn render_mocks(&mut self, cx: &mut Context<Self>) -> AnyElement {
        // A card's tooltip stays drawn over an open dialog, so no tooltip is attached then (#924).
        let dialog_open = self.dialog.is_some();
        let keys: Vec<String> = self
            .mock_rows()
            .iter()
            // The switch, and the settings, delete and copy buttons: all tab stops.
            .flat_map(|m| {
                ["mock", "mock-set", "mock-del", "mock-copy"].map(|k| format!("{k}-{}", m.id))
            })
            .collect();
        let handles: HashMap<String, FocusHandle> = keys
            .into_iter()
            .map(|k| {
                let h = self.switch_focus(&k, cx);
                (k, h)
            })
            .collect();
        let pl = pal(cx);
        let still = cx.reduce_motion();
        let t = cx.theme();
        let (muted, border) = (t.muted_foreground, t.border);
        let p = &self.pages;
        // Signed out there is no server: the page shows the empty lists, as the web (#922).
        let signed_in = self.client.is_some();
        let local_rows = Load::Ready(self.pages.local_mocks.rows());
        // Signed out, the calls are this computer's mock servers' calls (#926).
        let local_calls = Load::Ready(self.pages.local_mocks.recent_calls());
        let mocks_data = if signed_in { &p.mocks } else { &local_rows };
        let calls_data = if signed_in {
            &p.mock_calls
        } else {
            &local_calls
        };

        let cards: AnyElement = match mocks_data {
            Load::Ready(m) if m.is_empty() => v_flex()
                .pt(px(36.))
                .pb(px(34.))
                .items_center()
                .text_sm()
                .text_color(muted)
                .child(icon(IconName::Inbox, 22., muted).opacity(0.7).mb_3())
                .child("No mock servers yet")
                .into_any_element(),
            Load::Ready(mocks) => div()
                .relative()
                .grid()
                .grid_cols(mock_grid_cols(p.mock_grid_w.get() / style::zoom()))
                .gap(px(16.))
                .child(measure_width(&p.mock_grid_w))
                .children(mocks.iter().map(|m| {
                    let id = m.id.clone();
                    let faded = if m.enabled { t.foreground } else { muted };
                    let stat = |label: &'static str, value: String| {
                        v_flex()
                            .flex_1()
                            .child(div().text_xs().text_color(muted).child(label))
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(faded)
                                    .child(value),
                            )
                    };
                    v_flex()
                        .min_w_0()
                        .p_5()
                        .gap_3p5()
                        .rounded_lg()
                        .border_1()
                        .border_color(border)
                        .child(
                            h_flex()
                                .items_start()
                                .gap_2()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            // The web's strong 16 px name.
                                            div()
                                                .text_size(px(16.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .truncate()
                                                .child(m.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(muted)
                                                .child(format!("{} {}", m.api_name, m.api_version)),
                                        ),
                                )
                                .child({
                                    let settings_id = m.id.clone();
                                    // The web's small icon button: 28 x 24 with a 15 px icon.
                                    let btn = icon_btn(
                                        format!("mock-settings-{}", m.id),
                                        IconName::Settings,
                                        24.,
                                        &pl,
                                    )
                                    .w(px(28.))
                                    .debug_selector(|| "mock-settings".to_string())
                                    .role(Role::Button)
                                    .aria_label("Mock server settings")
                                    .when(!dialog_open, |b| {
                                        b.tooltip(card_tip("Mock server settings"))
                                    });
                                    let key_id = settings_id.clone();
                                    focus_ring(
                                        btn,
                                        &handles[&format!("mock-set-{}", m.id)],
                                        pl.canvas,
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_mock_settings(settings_id.clone(), window, cx)
                                    }))
                                    .on_key_down(cx.listener(
                                        move |this, e: &KeyDownEvent, window, cx| {
                                            if switch_key(e.keystroke.key.as_str()) {
                                                cx.stop_propagation();
                                                this.open_mock_settings(key_id.clone(), window, cx)
                                            }
                                        },
                                    ))
                                })
                                .child({
                                    let delete_id = m.id.clone();
                                    // The web's small icon button: 28 x 24 with a 15 px icon.
                                    let btn = icon_btn(
                                        format!("mock-delete-{}", m.id),
                                        IconName::Trash,
                                        24.,
                                        &pl,
                                    )
                                    .w(px(28.))
                                    .debug_selector(|| "mock-delete".to_string())
                                    .role(Role::Button)
                                    .aria_label("Delete mock server")
                                    .when(!dialog_open, |b| {
                                        b.tooltip(card_tip("Delete mock server"))
                                    });
                                    let key_id = delete_id.clone();
                                    focus_ring(
                                        btn,
                                        &handles[&format!("mock-del-{}", m.id)],
                                        pl.canvas,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_delete_mock(delete_id.clone(), cx)
                                    }))
                                    .on_key_down(cx.listener(
                                        move |this, e: &KeyDownEvent, _, cx| {
                                            if switch_key(e.keystroke.key.as_str()) {
                                                cx.stop_propagation();
                                                this.open_delete_mock(key_id.clone(), cx)
                                            }
                                        },
                                    ))
                                })
                                .child({
                                    let key = format!("mock-{}", m.id);
                                    let on = m.enabled;
                                    let id2 = id.clone();
                                    switch(
                                        SharedString::from(key.clone()),
                                        format!("Enable {}", m.name),
                                        on,
                                        &handles[&key],
                                        pl.canvas,
                                        &pl,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_mock(id.clone(), !on, cx)
                                    }))
                                    .on_key_down(cx.listener(
                                        move |this, e: &KeyDownEvent, _, cx| {
                                            if switch_key(e.keystroke.key.as_str()) {
                                                cx.stop_propagation();
                                                this.toggle_mock(id2.clone(), !on, cx)
                                            }
                                        },
                                    ))
                                }),
                        )
                        .child({
                            let url = m.url.clone();
                            h_flex()
                                .px_2p5()
                                .py_1p5()
                                .gap_2()
                                .rounded_md()
                                .border_1()
                                .border_color(border)
                                .bg(t.muted)
                                // The URL with the web's copy button right after it.
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(12.))
                                                .font_family(MONO)
                                                .text_color(faded)
                                                .child(
                                                    m.url
                                                        .trim_start_matches("https://")
                                                        .trim_start_matches("http://")
                                                        .to_string(),
                                                ),
                                        )
                                        .child({
                                            let key_url = url.clone();
                                            focus_ring(
                                                copy_btn(format!("copy-{}", m.id), &pl),
                                                &handles[&format!("mock-copy-{}", m.id)],
                                                pl.raise,
                                            )
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    url.clone(),
                                                ))
                                            })
                                            .on_key_down(move |e: &KeyDownEvent, _, cx| {
                                                if switch_key(e.keystroke.key.as_str()) {
                                                    cx.stop_propagation();
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(key_url.clone()),
                                                    )
                                                }
                                            })
                                        }),
                                )
                        })
                        .child(
                            h_flex()
                                .child(stat("Calls today", m.calls_today.to_string()))
                                .child(stat(
                                    "Added latency",
                                    if m.latency_ms > 0 {
                                        format!("{} ms", m.latency_ms)
                                    } else {
                                        "—".into()
                                    },
                                ))
                                .child(stat("Error injection", format!("{}%", m.error_rate))),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .child(dot(
                                    if m.enabled {
                                        rgb(tok().ok).into()
                                    } else {
                                        rgb(tok().text_muted).into()
                                    },
                                    6.,
                                ))
                                .child(div().text_sm().text_color(muted).child(if m.enabled {
                                    "Running"
                                } else {
                                    "Stopped"
                                })),
                        )
                }))
                .into_any_element(),
            // Couldn't load: the web's error alert where the cards go (#975).
            Load::Failed(reason) => load_error(
                "mocks-load-error",
                "Couldn't load your mock servers",
                reason.clone(),
                &pl,
                cx.listener(|this, _, _, cx| {
                    this.pages.mocks = Load::Loading;
                    this.fetch(
                        cx,
                        |c| c.mocks(),
                        |this, r| this.pages.mocks = r.map_or_else(Load::Failed, Load::Ready),
                    );
                    cx.notify();
                }),
            )
            .into_any_element(),
            other => status(other, "Loading mock servers…", muted, t.danger).into_any_element(),
        };

        // Signed out there is no feed, so no live state (#922).
        // Signed out, the tag reads Live while a local mock server runs (#926).
        let live = if signed_in {
            p.mock_live
        } else {
            self.pages.local_mocks.any_running()
        };
        let calls: AnyElement = match calls_data {
            // The web's table empty row: one left-aligned line with a 12 px inset (#922).
            Load::Ready(c) if c.is_empty() => h_flex()
                .min_h(px(32.))
                .px(px(12.))
                .items_center()
                .text_sm()
                .text_color(t.foreground)
                .child("No calls yet. Send a request to a mock URL.")
                .into_any_element(),
            Load::Ready(calls) => v_flex()
                .children(calls.iter().take(50).enumerate().map(|(i, c)| {
                    h_flex()
                        .h(px(44.))
                        .px_6()
                        .gap_3()
                        .when(i > 0, |d| d.border_t_1().border_color(border))
                        .child(
                            div()
                                .w(px(84.))
                                .flex_none()
                                .text_xs()
                                .font_family(MONO)
                                .text_color(muted)
                                .child(time::clock(&c.created_at, true)),
                        )
                        .child(method_badge(&c.method, 48.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_family(MONO)
                                .child(c.path.clone()),
                        )
                        .child(status_tag(c.status, ""))
                        .child(
                            div()
                                .w(px(180.))
                                .flex_none()
                                .text_right()
                                .text_sm()
                                .text_color(muted)
                                .truncate()
                                .child(c.mock_name.clone()),
                        )
                }))
                .into_any_element(),
            // The web's table while it loads: a centred 18 px spinner, 24 px above and below.
            Load::Idle | Load::Loading => h_flex()
                .py(px(24.))
                .justify_center()
                .child(style::spinner_arc_sized(
                    "mock-calls-spin",
                    pl.mute,
                    still,
                    18.,
                ))
                .into_any_element(),
            // Couldn't load: the web's error alert in the card, 16 px in (#975).
            Load::Failed(reason) => div()
                .p(px(16.))
                .child(load_error(
                    "mock-calls-load-error",
                    "Couldn't load recent mock calls",
                    reason.clone(),
                    &pl,
                    cx.listener(|this, _, _, cx| {
                        this.pages.mock_calls = Load::Loading;
                        this.fetch(
                            cx,
                            |c| c.mock_calls(),
                            |this, r| {
                                this.pages.mock_calls = r.map_or_else(Load::Failed, Load::Ready)
                            },
                        );
                        cx.notify();
                    }),
                ))
                .into_any_element(),
        };

        v_flex()
            .id("mocks")
            .size_full()
            .px(px(tokens::size::PAGE_PAD_X))
            .pt(px(tokens::size::PAGE_PAD_TOP))
            .pb(px(tokens::size::PAGE_PAD_BOTTOM))
            .gap_5()
            .overflow_y_scrollbar()
            .child(
                page_header(
                    "Mock servers",
                    "Serve example responses from your specs. Send Prefer: code=402 to get a specific documented response.",
                    muted,
                )
                .child(
                    Button::new("new-mock")
                        .primary()
                        .label("New mock server")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_new_mock(window, cx)
                        }))
                        .into_any_element(),
                )
            )
            .child(cards)
            .child(
                v_flex()
                    .rounded_lg()
                    .border_1()
                    .border_color(border)
                    .child(
                        h_flex()
                            .h(px(44.))
                            .px_6()
                            .justify_between()
                            .border_b_1()
                            .border_color(border)
                            .child(
                                // The web card title: 500.
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("Recent mock calls"),
                            )
                            .child(if live {
                                tag("Live", rgb(tok().ok).into()).into_any_element()
                            } else if signed_in {
                                tag_plain("Reconnecting", &pl).into_any_element()
                            } else {
                                div().into_any_element()
                            }),
                    )
                    .child(calls),
            )
            .into_any_element()
    }
}

/// The Variable column of the Environments table, as on the web (200px).
const VAR_COL: f32 = 200.;
const TYPE_COL: f32 = 140.;
/// The least room a variable's value gets.
const VALUE_MIN: f32 = 160.;

// The columns of the variables table, shared by its heading and its rows. In a narrow
// window Variable and Type shrink so that Value keeps `VALUE_MIN`.
fn var_col(d: Div) -> Div {
    d.w(px(VAR_COL)).flex_shrink(1.).min_w(px(96.))
}

fn value_col(d: Div) -> Div {
    d.flex_basis(px(VALUE_MIN))
        .flex_grow(1.)
        .flex_shrink(0.)
        .min_w(px(VALUE_MIN))
}

fn type_col(d: Div) -> Div {
    // "set by script" with its chevron needs 120.
    d.w(px(TYPE_COL)).flex_shrink(1.).min_w(px(120.))
}

/// Left inset of a cell's text in that table: 10px left of its header label.
const CELL_INSET: f32 = 1.;

/// The Create an API form's own messages, shown under their field (the web's
/// form rules).
/// Shown on the create buttons while signed out: a new API needs the organization's server.
const SIGN_IN_TO_CREATE: &str = "Sign in to create APIs";
const NAME_REQUIRED: &str = "Give it a name";
const URL_INVALID: &str = "Enter a full URL";

/// The APIs table with no rows: the web's "No APIs here yet", or no match for
/// the search.
fn apis_empty(q: &str, p: &Pal) -> Div {
    let text = if q.is_empty() {
        "No APIs here yet".to_string()
    } else {
        format!("No APIs match “{q}”")
    };
    h_flex()
        .px(px(12.))
        .py(px(10.))
        .border_b_1()
        .border_color(p.line)
        .text_size(fs())
        .text_color(p.text)
        .child(text)
}

/// An error note in a dialog, like the web's `<Alert type="error" showIcon>`:
/// the error tint, its edge, a 15 px mark and the message.
fn error_alert(text: String, p: &Pal) -> Div {
    let dark = is_dark();
    h_flex()
        .flex_none()
        .items_start()
        .gap(px(10.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(tokens::err_edge(dark))
        .bg(tokens::err_soft(dark))
        .text_size(fs())
        .text_color(p.text)
        .child(
            div()
                .flex_none()
                .mt(px(1.))
                .child(icon(IconName::CircleX, 15., p.err)),
        )
        .child(div().flex_1().min_w_0().child(text))
}

/// A count and its noun, as the web's `pluralize`: "1 API", "2 APIs", "0 APIs".
fn count(n: i64, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// A URL for a one-line cell. GPUI drops the punctuation before its "…", so a URL cut at an "&"
/// loses a character the web shows. A zero-width space after the punctuation keeps it. Runs such
/// as "://" stay whole, for the font's ligatures. For display only, never for a copied URL.
fn cut_anywhere(url: &str) -> String {
    let mut out = String::with_capacity(url.len() + 16);
    let mut chars = url.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c.is_ascii_punctuation() && chars.peek().is_some_and(|n| !n.is_ascii_punctuation()) {
            out.push('\u{200B}');
        }
    }
    out
}

/// Columns of the web's `repeat(auto-fill, minmax(340px, 1fr))` with a 16 px gap, for a grid
/// `width` design pixels wide (one at least).
fn mock_grid_cols(width: f32) -> u16 {
    (((width + 16.) / (340. + 16.)).floor() as u16).max(1)
}

/// An invisible child that records its parent's width, and asks for another frame when it
/// changes, so the grid's column count follows the window.
fn measure_width(width: &std::rc::Rc<std::cell::Cell<f32>>) -> impl IntoElement + use<> {
    let width = width.clone();
    canvas(
        move |bounds, window, _| {
            let now = f32::from(bounds.size.width);
            if (width.replace(now) - now).abs() > 0.5 {
                window.request_animation_frame();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

/// The web's copy button after a text (`.rq-copy`): 22 px, a 13 px icon, 4 px from the text.
fn copy_btn(id: String, p: &Pal) -> Stateful<Div> {
    icon_btn(SharedString::from(id), IconName::Copy, 22., p)
        .ml(px(4.))
        .rounded(px(5.))
        .role(Role::Button)
        .aria_label("Copy")
}

/// The box of the mock server dialogs: the web's 520 px, padded 18 / 20.
pub(super) fn mock_dialog(p: &Pal) -> Div {
    dialog(520., p).px(px(20.)).py(px(18.))
}

/// A mock card icon's tooltip. The selector lets the tests see whether it is drawn.
fn card_tip(text: &'static str) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |window, cx| {
        gpui_kit::component::tooltip::Tooltip::element(move |_, _| {
            div()
                .debug_selector(|| "card-tooltip".to_string())
                .child(text)
        })
        .build(window, cx)
    }
}

/// Title and subtitle on the left; add the page's buttons with `.child()`.
fn page_header(title: &str, subtitle: &str, muted: Hsla) -> Div {
    // With the page's 16 px gap this is the web header's 20 px bottom margin.
    h_flex().items_end().gap_3().mb(px(4.)).child(
        v_flex()
            .flex_1()
            .min_w_0()
            .child(
                // The title-page token (design/typography.md): 20px, 600, line height 26px.
                // Tracking (-0.4px) is not settable on the pinned gpui-kit (planner, 2026-12-10).
                div()
                    .text_size(px(20.))
                    .line_height(px(26.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_string()),
            )
            .child(
                div()
                    .text_sm()
                    // The web's body line height (13 px × 1.45).
                    .line_height(px(18.85))
                    .text_color(muted)
                    .child(subtitle.to_string()),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::super::tests::{frame, open};
    use super::super::{Dialog, Load, MIN_WINDOW_H, MIN_WINDOW_W, View, tokens};
    use super::VALUE_MIN;
    use crate::api::Variable;
    use gpui_kit::{self as gpui, TestAppContext, VisualTestContext, px};

    fn var(id: &str, key: &str, value: &str) -> Variable {
        Variable {
            id: Some(id.into()),
            key: key.into(),
            value: value.into(),
            kind: "default".into(),
            enabled: true,
            has_value: true,
        }
    }

    fn history_item(id: &str) -> crate::api::HistoryItem {
        serde_json::from_str(&format!(
            r#"{{"id":"{id}","method":"GET","url":"https://example.test/{id}"}}"#
        ))
        .unwrap()
    }

    #[gpui::test]
    fn history_panel_takes_the_focus_and_returns_it_to_the_row_that_opened_it(
        cx: &mut TestAppContext,
    ) {
        let (app, mut cx) = open(vec![], cx);
        let (a, b) = (history_item("a"), history_item("b"));
        app.update(&mut cx, |app, cx| {
            app.open_view(View::History, cx);
            app.pages.history = Load::Ready(vec![a.clone(), b.clone()]);
        });
        frame(&mut cx);
        let focused = |id: &'static str, cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                let handle = app.read(cx).pages.history_rows[id].clone();
                handle.is_focused(window)
            })
        };
        let panel_focused = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| app.read(cx).pages.history_panel.is_focused(window))
        };

        // Opening row a moves the focus into the panel.
        let row_a = app.read_with(&cx, |app, _| app.pages.history_rows["a"].clone());
        app.update(&mut cx, |app, cx| app.open_history(&a, row_a, cx));
        frame(&mut cx);
        assert!(panel_focused(&mut cx), "the panel has the focus while open");

        // Opening row b without closing still returns the focus to b, the last row clicked.
        let row_b = app.read_with(&cx, |app, _| app.pages.history_rows["b"].clone());
        app.update(&mut cx, |app, cx| app.open_history(&b, row_b, cx));
        frame(&mut cx);
        app.update(&mut cx, |app, cx| app.close_history(cx));
        frame(&mut cx);
        assert!(focused("b", &mut cx), "closing returns the focus to row b");
        assert!(!focused("a", &mut cx));

        // Enter on a focused row opens it, as a click does.
        app.update(&mut cx, |app, cx| app.close_history(cx));
        frame(&mut cx);
        let row_b = app.read_with(&cx, |app, _| app.pages.history_rows["b"].clone());
        cx.update(|window, cx| window.focus(&row_b, cx));
        frame(&mut cx);
        let stroke = gpui::Keystroke::parse("enter").unwrap();
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: stroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(gpui::KeyUpEvent { keystroke: stroke });
        frame(&mut cx);
        assert!(
            app.read_with(&cx, |app, _| app
                .pages
                .history_open
                .as_ref()
                .is_some_and(|o| o.0 == "b")),
            "Enter on row b opens it"
        );
        app.update(&mut cx, |app, cx| app.close_history(cx));
        frame(&mut cx);

        // Escape on the panel closes it and returns the focus to the row, as the close button does.
        let row_a = app.read_with(&cx, |app, _| app.pages.history_rows["a"].clone());
        app.update(&mut cx, |app, cx| app.open_history(&a, row_a, cx));
        frame(&mut cx);
        assert!(
            panel_focused(&mut cx),
            "the panel has the focus before Escape"
        );
        cx.simulate_keystrokes("/");
        assert!(
            !app.read_with(&cx, |app, _| app.filter_open),
            "\"/\" doesn't open the filter from the panel"
        );
        let stroke = gpui::Keystroke::parse("escape").unwrap();
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: stroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(gpui::KeyUpEvent { keystroke: stroke });
        frame(&mut cx);
        assert!(app.read_with(&cx, |app, _| app.pages.history_open.is_none()));
        assert!(focused("a", &mut cx), "Escape returns the focus to row a");
        cx.simulate_keystrokes("/");
        assert!(app.read_with(&cx, |app, _| app.filter_open));

        // Signing out with the panel open drops the row it would return to.
        let row_a = app.read_with(&cx, |app, _| app.pages.history_rows["a"].clone());
        app.update(&mut cx, |app, cx| app.open_history(&a, row_a, cx));
        app.update(&mut cx, |app, _| app.pages.reset());
        assert!(app.read_with(&cx, |app, _| app.pages.history_return.is_none()));
        assert!(app.read_with(&cx, |app, _| app.pages.history_rows.is_empty()));
    }

    #[gpui::test]
    fn closing_history_skips_a_row_the_filters_hid(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        let a = history_item("a");
        let mut b = history_item("b");
        b.method = "POST".into();
        app.update(&mut cx, |app, cx| {
            app.open_view(View::History, cx);
            app.pages.history = Load::Ready(vec![a.clone(), b.clone()]);
        });
        frame(&mut cx);
        let row_a = app.read_with(&cx, |app, _| app.pages.history_rows["a"].clone());
        app.update(&mut cx, |app, cx| app.open_history(&a, row_a, cx));
        frame(&mut cx);
        // Filter out a (GET) while the panel is open; only b (POST) stays on screen.
        app.update(&mut cx, |app, cx| {
            app.pages.history_method = Some("POST".into());
            app.close_history(cx);
        });
        frame(&mut cx);
        let focused = |id: &'static str, cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                let handle = app.read(cx).pages.history_rows[id].clone();
                handle.is_focused(window)
            })
        };
        assert!(
            !focused("a", &mut cx),
            "a filtered-out row must not get the focus"
        );
        assert!(
            focused("b", &mut cx),
            "closing falls back to the first row on screen"
        );
    }

    #[test]
    fn counts_agree_with_their_noun() {
        let line = |n| {
            format!(
                "{} and {}",
                super::count(n, "API"),
                super::count(n, "endpoint")
            )
        };
        assert_eq!(line(0), "0 APIs and 0 endpoints");
        assert_eq!(line(1), "1 API and 1 endpoint");
        assert_eq!(line(2), "2 APIs and 2 endpoints");
    }

    #[test]
    fn mock_cards_fill_columns_as_the_web_grid() {
        // 340 px columns with a 16 px gap, as many as fit, at least one.
        assert_eq!(super::mock_grid_cols(200.), 1);
        assert_eq!(super::mock_grid_cols(695.), 1);
        assert_eq!(super::mock_grid_cols(696.), 2);
        assert_eq!(super::mock_grid_cols(964.), 2);
        assert_eq!(super::mock_grid_cols(1052.), 3);
    }

    #[test]
    fn a_cut_url_keeps_its_last_punctuation() {
        assert_eq!(
            super::cut_anywhere("https://a.b/c?x=1&y"),
            "https://\u{200B}a.\u{200B}b/\u{200B}c?\u{200B}x=\u{200B}1&\u{200B}y"
        );
        assert_eq!(super::cut_anywhere("/"), "/");
        assert_eq!(super::cut_anywhere(""), "");
    }

    /// The help behind the info icons reaches the keyboard: each icon is a tab stop and its tip
    /// shows while it has the focus, as the web's `.rq-tip` (#967, #974).
    #[gpui::test]
    fn a_mock_dialog_info_tip_shows_on_focus(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        let mock: crate::api::Mock = serde_json::from_str(
            r#"{"id":"m1","name":"Pets","apiName":"Pets API","url":"http://127.0.0.1:1/pets","enabled":true}"#,
        )
        .unwrap();
        app.update(&mut cx, |app, cx| {
            app.client = crate::api::Client::new("http://127.0.0.1:9", Some("test".into())).ok();
            app.view = View::Mocks;
            app.pages.mocks = Load::Ready(vec![mock]);
            cx.notify();
        });
        frame(&mut cx);
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.open_mock_settings("m1".into(), window, cx)
            })
        });
        frame(&mut cx);
        assert!(cx.debug_bounds("mock-latency-info-tip").is_none());
        for (i, tip) in ["mock-latency-info-tip", "mock-error-info-tip"]
            .into_iter()
            .enumerate()
        {
            let handle = app.read_with(&cx, |app, _| {
                app.pages.mock_form.as_ref().unwrap().tips[i].clone()
            });
            assert!(handle.tab_stop, "{tip}: the icon is a tab stop");
            cx.update(|window, cx| window.focus(&handle, cx));
            frame(&mut cx);
            assert!(cx.debug_bounds(tip).is_some(), "{tip}: shown on focus");
        }
        assert!(
            cx.debug_bounds("mock-latency-info-tip").is_none(),
            "a tip goes when its icon loses the focus"
        );
    }

    /// A mock card's settings, delete and copy buttons are tab stops, and Enter or Space on
    /// them does what a click does (#1019).
    #[gpui::test]
    fn mock_card_buttons_work_from_the_keyboard(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        let mock: crate::api::Mock = serde_json::from_str(
            r#"{"id":"m1","name":"Pets","apiName":"Pets API","url":"http://127.0.0.1:1/pets","enabled":true}"#,
        )
        .unwrap();
        app.update(&mut cx, |app, cx| {
            app.client = crate::api::Client::new("http://127.0.0.1:9", Some("test".into())).ok();
            app.view = View::Mocks;
            app.pages.mocks = Load::Ready(vec![mock]);
            cx.notify();
        });
        frame(&mut cx);
        let press = |key: &'static str, cx: &mut VisualTestContext| {
            let stroke = gpui::Keystroke::parse(key).unwrap();
            cx.simulate_event(gpui::KeyDownEvent {
                keystroke: stroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            cx.simulate_event(gpui::KeyUpEvent { keystroke: stroke });
            frame(cx);
        };
        for (key, button, dialog) in [
            ("enter", "mock-set-m1", Dialog::MockSettings("m1".into())),
            ("space", "mock-del-m1", Dialog::DeleteMock("m1".into())),
        ] {
            let h = app.read_with(&cx, |app, _| app.switch_focus[button].clone());
            assert!(h.tab_stop, "{button} is a tab stop");
            cx.update(|window, cx| window.focus(&h, cx));
            frame(&mut cx);
            press(key, &mut cx);
            assert!(
                app.read_with(&cx, |app, _| app.dialog == Some(dialog.clone())),
                "{key} on {button} opens its dialog"
            );
            app.update(&mut cx, |app, cx| app.close_dialog(cx));
            frame(&mut cx);
        }
        let copy = app.read_with(&cx, |app, _| app.switch_focus["mock-copy-m1"].clone());
        assert!(copy.tab_stop, "the copy button is a tab stop");
    }

    /// GPUI keeps drawing a tooltip over a dialog that opens while the pointer rests on the icon
    /// (it checks the icon's bounds, not what covers it), so an open dialog takes the card
    /// tooltips away (#924, #967). Checked with a click, and with a dialog opened by other means.
    #[gpui::test]
    fn a_mock_card_tooltip_does_not_stay_over_the_dialog_it_opens(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        let mock: crate::api::Mock = serde_json::from_str(
            r#"{"id":"m1","name":"Pets","apiName":"Pets API","url":"http://127.0.0.1:1/pets","enabled":true}"#,
        )
        .unwrap();
        app.update(&mut cx, |app, cx| {
            // Signed in, the cards are the server's (nothing answers at this address).
            app.client = crate::api::Client::new("http://127.0.0.1:9", Some("test".into())).ok();
            app.view = View::Mocks;
            app.pages.mocks = Load::Ready(vec![mock]);
            cx.notify();
        });
        frame(&mut cx);
        let wait = |cx: &mut VisualTestContext| {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(800));
            frame(cx);
        };
        for (button, dialog) in [
            ("mock-settings", Dialog::MockSettings("m1".into())),
            ("mock-delete", Dialog::DeleteMock("m1".into())),
        ] {
            let at = cx.debug_bounds(button).expect("the icon is drawn").center();
            let none = gpui::Modifiers::default();
            cx.simulate_mouse_move(at, None, none);
            wait(&mut cx);
            assert!(
                cx.debug_bounds("card-tooltip").is_some(),
                "{button}: hovering shows the tooltip"
            );
            cx.simulate_mouse_down(at, gpui::MouseButton::Left, none);
            frame(&mut cx);
            let near = at + gpui::point(gpui::px(1.), gpui::px(0.));
            cx.simulate_mouse_move(near, gpui::MouseButton::Left, none);
            cx.simulate_mouse_up(near, gpui::MouseButton::Left, none);
            frame(&mut cx);
            assert!(app.read_with(&cx, |app, _| app.dialog == Some(dialog.clone())));
            wait(&mut cx);
            assert!(
                cx.debug_bounds("card-tooltip").is_none(),
                "{button}: no tooltip over the dialog"
            );
            app.update(&mut cx, |app, cx| app.close_dialog(cx));
            frame(&mut cx);

            // Opened without a press, which would have cleared the tooltip by itself.
            cx.simulate_mouse_move(at, None, none);
            wait(&mut cx);
            assert!(cx.debug_bounds("card-tooltip").is_some());
            app.update(&mut cx, |app, cx| app.open_delete_mock("m1".into(), cx));
            frame(&mut cx);
            assert!(
                cx.debug_bounds("card-tooltip").is_none(),
                "{button}: an open dialog takes the tooltip away"
            );
            app.update(&mut cx, |app, cx| app.close_dialog(cx));
            frame(&mut cx);
        }
    }

    #[gpui::test]
    fn new_api_opens_its_dialog_empty_and_a_missing_name_is_named(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.view = View::Apis;
                app.pages.new_api_error = Some("old".into());
                app.open_new_api(window, cx);
                assert!(app.dialog == Some(Dialog::NewApi));
                assert!(app.pages.new_api_error.is_none());
                assert_eq!(app.pages.new_api_version.read(cx).value(), "v1.0.0");
                // Create with no name: the web form's message, and nothing sent.
                app.submit_new_api(cx);
                assert_eq!(
                    app.pages.new_api_error.as_deref(),
                    Some(super::NAME_REQUIRED)
                );
                assert!(!app.pages.new_api_busy);
            })
        });
        frame(&mut cx);
        app.update(&mut cx, |app, cx| {
            app.close_dialog(cx);
            assert!(app.dialog.is_none());
        });
    }

    #[gpui::test]
    fn a_sent_import_keeps_its_dialog_open(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.view = View::Apis;
                app.open_import_api(window, cx);
                assert!(app.dialog == Some(Dialog::ImportApi));
                app.pages.import_api_busy = true;
                app.close_dialog(cx);
                assert!(app.dialog == Some(Dialog::ImportApi));
                app.pages.import_api_busy = false;
                app.close_dialog(cx);
                assert!(app.dialog.is_none());
            })
        });
    }

    #[gpui::test]
    fn the_apis_table_draws_its_loading_error_and_empty_states(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        for state in [
            Load::Loading,
            Load::Failed("offline".into()),
            Load::Ready(
                serde_json::from_value(serde_json::json!({"items": [], "counts": {}})).unwrap(),
            ),
        ] {
            app.update(&mut cx, |app, cx| {
                app.view = View::Apis;
                app.pages.apis = state;
                cx.notify();
            });
            frame(&mut cx);
        }
    }

    /// #1115: the "unpublished changes" label is cut before the API's name is.
    #[gpui::test]
    fn the_unpublished_label_is_cut_before_the_api_name(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, cx| {
            // The page lists APIs only when signed in; nothing is fetched here.
            app.client = Some(crate::api::Client::new("http://127.0.0.1:9", None).unwrap());
            app.view = View::Apis;
            app.pages.apis = Load::Ready(
                serde_json::from_value(serde_json::json!({"counts": {}, "items": [{
                    "id": "a1", "name": "Shipments API", "status": "published",
                    "version": "1.0.0", "hasDraftChanges": true
                }]}))
                .unwrap(),
            );
            cx.notify();
        });
        let at = |w: f32, cx: &mut VisualTestContext| {
            cx.simulate_resize(gpui::size(px(w), px(900.)));
            frame(cx);
            frame(cx);
            let name = cx.debug_bounds("api-name").expect("name drawn");
            let label = cx.debug_bounds("api-changes").expect("label drawn");
            (f32::from(name.size.width), f32::from(label.size.width))
        };
        let (whole_name, whole_label) = at(3000., &mut cx);
        for w in [1440., 1280., 1024., MIN_WINDOW_W] {
            let (name, _) = at(w, &mut cx);
            assert!(
                (name - whole_name).abs() < 0.5,
                "at {w}: {name} of {whole_name}"
            );
        }
        // The test font is wider than the app's, so the label is the part that is cut here.
        let (_, label) = at(1440., &mut cx);
        assert!(label < whole_label, "label {label} of {whole_label}");
    }

    /// #1111: at the smallest window every value has room and the delete buttons are in view.
    #[gpui::test]
    fn variable_values_and_delete_buttons_fit_the_smallest_window(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, cx| {
            let id = app
                .ws
                .change(|w| Ok(w.create_environment("Staging")))
                .unwrap();
            app.refresh_local();
            app.view = View::Environments;
            app.pages.env_selected = Some(id);
            app.pages.env_vars = Load::Ready(vec![var("v1", "base_url", "http://localhost")]);
            app.pages.env_rows = None;
            cx.notify();
        });
        for w in [MIN_WINDOW_W, 1024., 1440.] {
            cx.simulate_resize(gpui::size(px(w), px(MIN_WINDOW_H)));
            frame(&mut cx);
            frame(&mut cx);
            let value = cx.debug_bounds("var-value-0").expect("value drawn");
            let delete = cx.debug_bounds("var-del-cell-0").expect("delete drawn");
            assert!(value.size.width >= px(VALUE_MIN - 0.5), "at {w}: {value:?}");
            assert!(
                value.right() <= delete.left(),
                "at {w}: {value:?} {delete:?}"
            );
            assert!(
                delete.right() <= px(w - tokens::size::PAGE_PAD_X),
                "at {w}: {delete:?}"
            );
        }
    }

    #[gpui::test]
    fn signing_out_stops_the_save_spinner(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, cx| {
            app.pages.env_saving = true;
            app.signed_out(None, cx);
            assert!(!app.pages.env_saving);
        });
    }

    #[gpui::test]
    fn a_save_that_cannot_start_does_not_spin(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, cx| {
            app.view = View::Environments;
            app.pages.env_selected = Some("e1".into());
            app.pages.env_vars = Load::Ready(vec![var("v1", "host", "a")]);
            cx.notify();
        });
        frame(&mut cx);
        // An edit, so there's something to save; signed out, so no client.
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let row = app.pages.env_rows.as_ref().unwrap()[0].value.clone();
                row.update(cx, |s, cx| s.set_value("b", window, cx));
                assert!(app.client.is_none());
                app.save_env(cx);
                assert!(!app.pages.env_saving);
                assert!(app.pages.env_notice.is_some());
            })
        });
    }

    #[gpui::test]
    fn a_save_reply_only_lands_on_the_environment_it_saved(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, _| {
            let mine = vec![var("v2", "host", "other")];
            // Saved e1, then opened e2 before the answer came.
            app.pages.env_selected = Some("e2".into());
            app.pages.env_vars = Load::Ready(mine.clone());
            app.pages.env_saving = true;
            app.env_saved("e1", Ok(vec![var("v1", "host", "saved")]));
            assert!(!app.pages.env_saving);
            assert_eq!(app.pages.env_vars.ready(), Some(&mine));
            app.env_saved("e1", Err("boom".into()));
            assert_eq!(app.pages.env_notice, None);

            // The answer for the open environment is applied.
            let saved = vec![var("v2", "host", "saved")];
            app.env_saved("e2", Ok(saved.clone()));
            assert_eq!(app.pages.env_vars.ready(), Some(&saved));
            app.env_saved("e2", Err("boom".into()));
            assert_eq!(app.pages.env_notice.as_deref(), Some("Couldn't save: boom"));
        });
    }
}

#[cfg(test)]
mod history_filter_tests {
    use super::{history_matches, history_shown_with};
    use crate::api::HistoryItem;

    fn item(method: &str, status: i64, env: &str) -> HistoryItem {
        HistoryItem {
            id: "h".into(),
            method: method.into(),
            url: "https://example.test".into(),
            status,
            env_name: env.into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_search_hit_under_a_hiding_filter_is_not_a_shown_row() {
        // Clear asks this same test: a search that only matches a 200 row, with the 5xx filter on,
        // leaves no row on screen, so Clear must be disabled.
        let row = item("GET", 200, "");
        assert!(!history_shown_with(
            None,
            Some("5xx"),
            None,
            "example",
            &row
        ));
        assert!(history_shown_with(None, Some("2xx"), None, "example", &row));
    }

    #[test]
    fn no_filter_keeps_every_row() {
        assert!(history_matches(&item("GET", 200, ""), None, None, None));
        assert!(history_matches(&item("GET", 0, "QA"), None, None, None));
    }

    #[test]
    fn method_and_environment_must_match_exactly() {
        let h = item("POST", 201, "QA");
        assert!(history_matches(&h, Some("POST"), None, None));
        assert!(!history_matches(&h, Some("GET"), None, None));
        assert!(history_matches(&h, None, None, Some("QA")));
        assert!(!history_matches(&h, None, None, Some("Prod")));
    }

    #[test]
    fn status_classes_and_failed_sends() {
        assert!(history_matches(
            &item("GET", 404, ""),
            None,
            Some("4xx"),
            None
        ));
        assert!(!history_matches(
            &item("GET", 404, ""),
            None,
            Some("5xx"),
            None
        ));
        assert!(!history_matches(
            &item("GET", 0, ""),
            None,
            Some("2xx"),
            None
        ));
        assert!(history_matches(
            &item("GET", 0, ""),
            None,
            Some("error"),
            None
        ));
        assert!(!history_matches(
            &item("GET", 500, ""),
            None,
            Some("error"),
            None
        ));
    }

    #[test]
    fn filters_combine() {
        let h = item("GET", 500, "QA");
        assert!(history_matches(&h, Some("GET"), Some("5xx"), Some("QA")));
        assert!(!history_matches(&h, Some("GET"), Some("2xx"), Some("QA")));
    }
}
