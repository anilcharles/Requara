//! The Console: a bar at the foot of the work card that opens a log of every
//! request sent in this session, with script output and errors, like the web
//! app's. Kept in memory only; it clears when the app quits.

use std::collections::{HashMap, HashSet};

use super::*;

const MAX_ENTRIES: usize = 500;
/// Bodies longer than this are cut in the console (the response pane has the rest).
const MAX_BODY: usize = 6000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Network,
    Logs,
    Errors,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Detail {
    Request,
    Response,
    Timing,
    Tests,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Log,
    Warn,
    Error,
}

/// What came back, copied from the response pane's data.
struct Sent {
    status: i64,
    status_text: String,
    duration_ms: i64,
    size_bytes: i64,
    headers: Vec<(String, String)>,
    body: String,
    error: Option<String>,
    tests: Vec<api::TestResult>,
    timeline: Vec<api::Phase>,
    logs: Vec<String>,
    script_error: Option<String>,
}

struct Entry {
    id: u64,
    /// "14:03:22.118"
    at: String,
    name: String,
    env: String,
    method: String,
    url: String,
    request_headers: Vec<(String, String)>,
    request_body: String,
    /// None when the request never left (bad URL, no connection, server refused it).
    sent: Option<Sent>,
    error: Option<String>,
}

impl Entry {
    /// Worth a badge on the bar: failed sends, script errors, failed tests.
    fn has_problem(&self) -> bool {
        match &self.sent {
            None => true,
            Some(s) => {
                s.status == 0
                    || s.status >= 400
                    || s.error.is_some()
                    || s.script_error.is_some()
                    || s.tests.iter().any(|t| !t.pass)
            }
        }
    }

    /// Script logs, then problems, in the order things happened. The request row follows.
    fn messages(&self) -> Vec<(Kind, String)> {
        let mut out = vec![];
        if let Some(s) = &self.sent {
            out.extend(s.logs.iter().map(|l| (Kind::Log, l.clone())));
            out.extend(s.script_error.iter().map(|e| (Kind::Warn, e.clone())));
            out.extend(s.tests.iter().filter(|t| !t.pass).map(|t| {
                let why = t
                    .error
                    .as_deref()
                    .filter(|e| !e.is_empty())
                    .map(|e| format!(": {e}"))
                    .unwrap_or_default();
                (Kind::Error, format!("Test failed: {}{why}", t.name))
            }));
            out.extend(s.error.iter().map(|e| (Kind::Error, e.clone())));
        }
        out.extend(self.error.iter().map(|e| (Kind::Error, e.clone())));
        out
    }
}

pub(super) struct Console {
    entries: Vec<Entry>,
    next_id: u64,
    pub(super) open: bool,
    height: f32,
    pub(super) dragging: bool,
    filter: Filter,
    search: Entity<InputState>,
    expanded: HashSet<u64>,
    detail: Detail,
    /// Problems already seen by opening the console.
    seen: usize,
    scroll: ScrollHandle,
    /// Keyboard focus: the bar toggle, the four filters, Clear, Close, the search's clear-x.
    focus: [FocusHandle; 8],
    /// The detail sub-tabs of each open row.
    tab_focus: HashMap<u64, [FocusHandle; 4]>,
    /// Each network row's own focus, so Enter or Space opens it.
    row_focus: HashMap<u64, FocusHandle>,
}

impl Console {
    pub(super) fn new(
        subs: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<RequaraApp>,
    ) -> Self {
        Console {
            entries: vec![],
            next_id: 1,
            open: false,
            height: 280.,
            dragging: false,
            filter: Filter::All,
            search: text_input("Search URLs, status codes and logs", "", subs, window, cx),
            expanded: HashSet::new(),
            detail: Detail::Request,
            seen: 0,
            scroll: ScrollHandle::new(),
            focus: std::array::from_fn(|_| cx.focus_handle()),
            tab_focus: HashMap::new(),
            row_focus: HashMap::new(),
        }
    }

    /// Screenshot mode: a 200, a 404 and a 500 with a script log, a script
    /// error (warn row) and a failed test (error row), to check the status display.
    #[cfg(feature = "screenshot")]
    pub(super) fn shot_seed(&mut self) {
        let sent = |status: i64, text: &str, ms: i64| Sent {
            status,
            status_text: text.into(),
            duration_ms: ms,
            size_bytes: 412,
            headers: vec![],
            body: String::new(),
            error: None,
            tests: vec![],
            timeline: vec![],
            logs: vec![],
            script_error: None,
        };
        let mut failing = sent(500, "Internal Server Error", 212);
        failing.logs = vec!["token refreshed".into()];
        failing.script_error = Some("pm.environment is deprecated, use rq.env".into());
        failing.tests = vec![api::TestResult {
            name: "status is 200".into(),
            pass: false,
            error: Some("expected 500 to equal 200".into()),
            ms: 0.4,
        }];
        for (i, (method, url, s)) in [
            (
                "GET",
                "https://api.fieldline.example/v2/shipments",
                sent(200, "OK", 84),
            ),
            (
                "GET",
                "https://api.fieldline.example/v2/does-not-exist",
                sent(404, "Not Found", 37),
            ),
            ("POST", "https://api.fieldline.example/v2/rates", failing),
        ]
        .into_iter()
        .enumerate()
        {
            self.entries.push(Entry {
                id: self.next_id,
                at: format!("14:03:2{i}.118"),
                name: String::new(),
                env: String::new(),
                method: method.into(),
                url: url.into(),
                request_headers: vec![],
                request_body: String::new(),
                sent: Some(s),
                error: None,
            });
            self.next_id += 1;
        }
    }

    fn problems(&self) -> usize {
        self.entries.iter().filter(|e| e.has_problem()).count()
    }

    /// Empties the log and forgets every row's state.
    fn clear(&mut self) {
        self.entries.clear();
        self.expanded.clear();
        self.tab_focus.clear();
        self.row_focus.clear();
        self.seen = 0;
    }

    /// Keeps the newest [`MAX_ENTRIES`], and drops the state of the rows that went.
    fn trim(&mut self) {
        if self.entries.len() <= MAX_ENTRIES {
            return;
        }
        let extra = self.entries.len() - MAX_ENTRIES;
        self.entries.drain(..extra);
        let first = self.entries[0].id;
        self.expanded.retain(|id| *id >= first);
        self.tab_focus.retain(|id, _| *id >= first);
        self.row_focus.retain(|id, _| *id >= first);
    }

    pub(super) fn toggle(&mut self) {
        self.open = !self.open;
        if self.open {
            self.seen = self.problems();
            self.scroll.scroll_to_bottom();
        }
    }

    /// Follows the pointer while the top edge is dragged.
    pub(super) fn drag_to(&mut self, pointer_y: f32, window_height: f32) {
        self.height = (window_height - pointer_y - 28. - tokens::size::CANVAS_INSET)
            .clamp(120., window_height * 0.75);
    }

    /// Records a finished send.
    pub(super) fn log(&mut self, doc: &RequestDoc, env: String, result: &Load<Resp>) {
        let (sent, error) = match result {
            Load::Ready(r) => (
                Some(Sent {
                    status: r.status,
                    status_text: r.status_text.clone(),
                    duration_ms: r.duration_ms,
                    size_bytes: r.size_bytes,
                    headers: r.headers.clone(),
                    body: clip(&r.body),
                    error: r.error.clone(),
                    tests: r.tests.clone(),
                    timeline: r.timeline.clone(),
                    logs: r.logs.clone(),
                    script_error: r.script_error.clone(),
                }),
                None,
            ),
            Load::Failed(e) => (None, Some(e.clone())),
            _ => return,
        };
        self.entries.push(Entry {
            id: self.next_id,
            at: jiff::ZonedDateTime::now()
                .strftime("%H:%M:%S%.3f")
                .to_string(),
            name: doc.name.clone(),
            env,
            method: doc.method.clone(),
            url: doc.url.clone(),
            request_headers: doc
                .headers
                .iter()
                .filter(|h| h.enabled && !h.key.is_empty())
                .map(|h| (h.key.clone(), h.value.clone()))
                .collect(),
            request_body: if doc.body_mode == "none" {
                String::new()
            } else {
                clip(&doc.body)
            },
            sent,
            error,
        });
        #[cfg(feature = "screenshot")]
        if std::env::var("REQUARA_SHOT_CONSOLE").as_deref() == Ok("expand") {
            self.expanded.insert(self.next_id);
        }
        self.next_id += 1;
        self.trim();
        if self.open {
            self.seen = self.problems();
        }
        // A screenshot of an expanded row shows the row from its top.
        #[cfg(feature = "screenshot")]
        if std::env::var("REQUARA_SHOT_CONSOLE").as_deref() == Ok("expand") {
            return;
        }
        self.scroll.scroll_to_bottom();
    }
}

/// The toolbar's request count. As the web: a narrow window gets the short form,
/// so the words are never cut.
fn count_label(n: usize, window_width: f32) -> String {
    let requests = if n == 1 { "request" } else { "requests" };
    if window_width < 1100. {
        format!("{n} {requests}")
    } else {
        format!("{n} {requests} this session")
    }
}

fn clip(body: &str) -> String {
    if body.len() <= MAX_BODY {
        return body.to_string();
    }
    let mut end = MAX_BODY;
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n… cut here; the response pane has the full body",
        &body[..end]
    )
}

impl RequaraApp {
    pub(super) fn render_console(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = pal(cx);
        // Focus handles for the sub-tabs of every open row.
        for id in self.console.expanded.clone() {
            self.console
                .tab_focus
                .entry(id)
                .or_insert_with(|| std::array::from_fn(|_| cx.focus_handle()));
        }
        let ids: Vec<u64> = self.console.entries.iter().map(|e| e.id).collect();
        for id in ids {
            self.console
                .row_focus
                .entry(id)
                .or_insert_with(|| cx.focus_handle());
        }
        let t = cx.theme();
        let (muted, border, danger) = (t.muted_foreground, t.border, t.danger);
        let c = &self.console;
        let unseen = c.problems().saturating_sub(c.seen);
        let surface = t.background;
        let ring = |el: Stateful<Div>, h: &FocusHandle| focus_ring(el, h, surface);

        // The open label: the dark accent, or the light accent text (the web's #3d8bff / #1d4ed8).
        let open_text = if t.is_dark() { p.accent } else { p.accent_text };
        // The bottom bar: the `</>` toggle, then the shortcut on the right.
        let toggle = h_flex()
            .id("console-toggle")
            .role(Role::Button)
            .aria_label("Console")
            .aria_expanded(c.open)
            .h(px(24.))
            .px(px(11.))
            .gap(px(4.))
            .rounded(px(6.))
            .text_size(px(12.))
            .text_color(if c.open { open_text } else { p.dim })
            .hover({
                let hover = p.hover;
                move |el| el.bg(hover)
            })
            .child(
                gpui_kit::component::Icon::default()
                    .path("icons/code-xml.svg")
                    .size(px(15.))
                    .text_color(if c.open { open_text } else { p.dim }),
            )
            .child(div().font_weight(FontWeight::MEDIUM).child("Console"))
            .when(unseen > 0 && !c.open, |el| {
                el.child(
                    h_flex()
                        .ml(px(4.))
                        .h(px(16.))
                        .min_w(px(16.))
                        .px(px(4.))
                        .justify_center()
                        .rounded(px(8.))
                        .bg(rgb(tok().accent))
                        .text_color(rgb(tok().on_accent))
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(unseen.to_string()),
                )
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.console.toggle();
                cx.notify();
            }));
        let bar = h_flex()
            .h(px(28.))
            .flex_none()
            .px(px(8.))
            .gap(px(4.))
            .when(c.open, |el| el.border_t_1().border_color(border))
            .child(ring(toggle, &c.focus[0]).test_support())
            .child(div().flex_1())
            .child(div().text_size(px(11.)).text_color(p.dim).child(
                if cfg!(target_os = "macos") {
                    "⌥⌘C"
                } else {
                    "Ctrl+Alt+C"
                },
            ));

        if !c.open {
            return v_flex()
                .flex_none()
                .border_t_1()
                .border_color(border)
                .bg(p.canvas)
                // gpui doesn't clip to the card's corners, so the fill rounds itself.
                .rounded_b(px(11.))
                .child(bar)
                .into_any_element();
        }

        // The web kit's Segmented: a filled track, the chosen item filled.
        let segment = |i: usize, label: &'static str, f: Filter| {
            let on = c.filter == f;
            let hover = p.state_hover;
            ring(
                h_flex()
                    .id(SharedString::from(format!("cf-{i}")))
                    .flex_none()
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .text_size(px(13.))
                    .font_weight(if on {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if on { p.text } else { p.dim })
                    .when(on, |el| el.bg(p.sel))
                    .when(!on, |el| el.hover(move |el| el.bg(hover)))
                    .child(label),
                &c.focus[1 + i],
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.console.filter = f;
                cx.notify();
            }))
        };
        let filter = h_flex()
            .flex_none()
            .p(px(2.))
            .gap(px(4.))
            .rounded(px(8.))
            .bg(p.raise)
            .border_1()
            .border_color(p.line)
            .child(segment(0, "All", Filter::All))
            .child(segment(1, "Network", Filter::Network))
            .child(segment(2, "Logs", Filter::Logs))
            .child(segment(3, "Errors", Filter::Errors));

        // A ghost 28x24 icon button with a tooltip.
        let tool = |id: &'static str, path: &'static str, tip: &'static str, h: &FocusHandle| {
            let (hover, text) = (p.hover, p.text);
            ring(
                h_flex()
                    .id(id)
                    .flex_none()
                    .justify_center()
                    .w(px(28.))
                    .h(px(24.))
                    .rounded(px(6.))
                    .text_color(p.dim)
                    .hover(move |el| el.bg(hover).text_color(text))
                    .child(
                        gpui_kit::component::Icon::default()
                            .path(path)
                            .size(px(15.)),
                    )
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
                    }),
                h,
            )
        };
        let close_tip = if cfg!(target_os = "macos") {
            "Close (⌥⌘C)"
        } else {
            "Close (Ctrl+Alt+C)"
        };

        let query = c.search.read(cx).value();
        let search_focused = c.search.read(cx).focus_handle(cx).is_focused(window);
        let search = h_flex()
            .flex_shrink(1.)
            .min_w(px(160.))
            .w(px(280.))
            .h(px(26.))
            .px(px(8.))
            .gap(px(4.))
            .rounded(px(7.))
            .border_1()
            .border_color(if search_focused {
                Hsla::from(rgb(tok().focus))
            } else {
                p.line2
            })
            .bg(p.raise)
            .child(icon(IconName::Search, 14., p.mute))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.))
                    .child(Input::new(&c.search).appearance(false).pl(px(4.)).pr_0()),
            )
            .when(!query.is_empty(), |el| {
                let hover = p.hover;
                el.child(
                    ring(
                        h_flex()
                            .id("console-search-clear")
                            .flex_none()
                            .justify_center()
                            .size(px(22.))
                            .mr(px(-6.))
                            .rounded(px(5.))
                            .text_color(p.mute)
                            .hover(move |el| el.bg(hover))
                            .child(icon(IconName::X, 12., p.mute)),
                        &c.focus[7],
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.console
                            .search
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        cx.notify();
                    })),
                )
            });

        let toolbar = h_flex()
            .flex_none()
            .pt(px(0.))
            .px(px(12.))
            .pb(px(6.))
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .mr(px(8.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Console"),
            )
            .child(search)
            .child(filter)
            .child(div().flex_1())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(p.dim)
                    .child(count_label(
                        c.entries.len(),
                        f32::from(window.viewport_size().width) / zoom(),
                    )),
            )
            .child(
                tool(
                    "console-clear",
                    "icons/eraser.svg",
                    "Clear console",
                    &c.focus[5],
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.console.clear();
                    cx.notify();
                })),
            )
            .child(
                tool("console-close", "icons/x.svg", close_tip, &c.focus[6]).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.console.open = false;
                        cx.notify();
                    },
                )),
            );

        let q = c.search.read(cx).value().trim().to_lowercase();
        let time = |at: &str| {
            div()
                .flex_none()
                .text_color(muted.opacity(0.7))
                .child(at.to_string())
        };
        let mut rows: Vec<AnyElement> = vec![];
        for e in &c.entries {
            for (i, (kind, text)) in e.messages().into_iter().enumerate() {
                let show = match c.filter {
                    Filter::All | Filter::Logs => true,
                    Filter::Network => false,
                    Filter::Errors => kind != Kind::Log,
                };
                if !show || (!q.is_empty() && !text.to_lowercase().contains(&q)) {
                    continue;
                }
                let (color, bg): (Hsla, Hsla) = match kind {
                    Kind::Log => (t.foreground, transparent_black()),
                    Kind::Warn => (
                        rgb(tok().warn).into(),
                        Hsla::from(rgb(tok().warn)).opacity(TONE_BG),
                    ),
                    Kind::Error => (danger, danger.opacity(TONE_BG)),
                };
                rows.push(
                    h_flex()
                        .id(SharedString::from(format!("cl-{}-{i}", e.id)))
                        .items_start()
                        .px_3()
                        .py_1()
                        .gap_3()
                        .border_b_1()
                        .border_color(border)
                        .bg(bg)
                        .child(time(&e.at))
                        .child(div().w(px(16.)).flex_none())
                        .child(div().flex_1().min_w_0().text_color(color).child(text))
                        .into_any_element(),
                );
            }
            let show = match c.filter {
                Filter::All | Filter::Network => true,
                Filter::Logs => false,
                Filter::Errors => e.has_problem(),
            };
            let hay = format!(
                "{} {} {} {}",
                e.method,
                e.url,
                e.sent.as_ref().map_or(0, |s| s.status),
                e.name
            )
            .to_lowercase();
            if !show || (!q.is_empty() && !hay.contains(&q)) {
                continue;
            }
            let open = c.expanded.contains(&e.id);
            let id = e.id;
            let (hover, open_bg) = (p.hover, p.hover);
            // 25 px like the web's row (4 px padding round a 17 px line).
            let head = h_flex()
                .id(SharedString::from(format!("cn-{id}")))
                .flex_none()
                .h(px(25.))
                .px_3()
                .gap_3()
                .when(open, |el| el.bg(open_bg))
                .hover(move |el| el.bg(hover));
            let head = match c.row_focus.get(&id) {
                Some(h) => focus_ring_inset(head, h),
                None => head,
            };
            rows.push(
                v_flex()
                    .flex_none()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        head.child(time(&e.at))
                            .child(h_flex().w(px(16.)).flex_none().justify_center().child(icon(
                                if open {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                },
                                10.,
                                muted.opacity(0.7),
                            )))
                            // The web's Method: mono 600 11, a 34 px column, left-aligned.
                            .child(
                                div()
                                    .w(px(35.))
                                    .flex_none()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(11.))
                                    .text_color(method_color(&e.method))
                                    .child(short_method(&e.method).to_string()),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(e.url.clone()))
                            .child(match &e.sent {
                                Some(s) => status_tag(s.status, &s.status_text).into_any_element(),
                                None => status_tag(0, "").into_any_element(),
                            })
                            .child(
                                div()
                                    .w(px(64.))
                                    .flex_none()
                                    .text_right()
                                    .text_color(muted)
                                    .child(e.sent.as_ref().map_or("—".to_string(), |s| {
                                        format!("{} ms", s.duration_ms)
                                    })),
                            )
                            .child(
                                div()
                                    .w(px(72.))
                                    .flex_none()
                                    .text_right()
                                    .text_color(muted)
                                    .child(
                                        e.sent
                                            .as_ref()
                                            .map(|s| bytes(s.size_bytes))
                                            .unwrap_or_default(),
                                    ),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.console.expanded.remove(&id) {
                                    this.console.tab_focus.remove(&id);
                                } else {
                                    this.console.expanded.insert(id);
                                }
                                cx.notify();
                            })),
                    )
                    .when(open, |el| el.child(self.render_console_details(e, cx)))
                    .into_any_element(),
            );
        }
        let empty = rows.is_empty();
        let list = v_flex()
            .id("console-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&c.scroll)
            .vertical_scrollbar(&c.scroll)
            .border_t_1()
            .border_color(border)
            .font_family(MONO)
            // The web list's 12 px (text_xs draws smaller here).
            .text_size(px(12.))
            .children(rows)
            .when(empty, |el| {
                el.child(
                    div()
                        .py(px(24.))
                        .w_full()
                        .text_center()
                        .text_size(px(12.))
                        .text_color(muted)
                        .child(if c.entries.is_empty() {
                            "Send a request to see its details, script logs and errors here."
                        } else {
                            "Nothing matches the filter."
                        }),
                )
            });

        // The web's dock edge: 1 px of --rq-line. Escape closes the console when
        // the focus is in it and the search is empty; the bar takes the focus back.
        v_flex()
            .flex_none()
            .border_t_1()
            .border_color(p.line)
            .bg(p.canvas)
            .rounded_b(px(11.))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key != "escape" {
                    return;
                }
                // As the web: a search field with text clears on Escape and keeps the console open.
                let search = this.console.search.clone();
                let in_search = search.read(cx).focus_handle(cx).is_focused(window);
                if in_search && !search.read(cx).value().is_empty() {
                    search.update(cx, |s, cx| s.set_value("", window, cx));
                } else {
                    this.console.toggle();
                    let bar = this.console.focus[0].clone();
                    window.focus(&bar, cx);
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                v_flex()
                    .h(px(c.height))
                    .child(
                        div()
                            .id("console-resize")
                            .h(px(5.))
                            .mt(px(-3.))
                            .flex_none()
                            .cursor_row_resize()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.console.dragging = true;
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(toolbar)
                    .child(list),
            )
            .child(bar)
            .into_any_element()
    }

    fn render_console_details(&self, e: &Entry, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        let (muted, danger) = (t.muted_foreground, t.danger);
        let wrap = || {
            v_flex()
                .pl(px(52.))
                .pr(px(12.))
                .pb(px(8.))
                // 12 px, as the web list (text_xs here is smaller).
                .text_size(px(12.))
                // The web kit's 1.5715 line height.
                .line_height(px(12. * 1.5715))
                .bg(pal(cx).raise)
        };
        let Some(s) = &e.sent else {
            return wrap()
                .pt_2()
                .text_color(danger)
                .child(e.error.clone().unwrap_or_default())
                .into_any_element();
        };
        let section = |title: String| {
            div()
                .mt_2()
                .mb(px(2.))
                .font_family(MONO)
                // 700, not the web's 600: the SemiBold face is registered (OS/2
                // weight 600) but GPUI's font matching draws it as Regular.
                .font_weight(FontWeight::BOLD)
                .text_color(muted)
                .child(title)
        };
        let none = |text: &'static str| div().text_color(muted).child(text);
        let headers = |list: &[(String, String)]| {
            if list.is_empty() {
                return none("None").into_any_element();
            }
            v_flex()
                .children(list.iter().map(|(k, v)| {
                    h_flex()
                        .items_start()
                        .gap_4()
                        .child(
                            div()
                                .w(px(200.))
                                .flex_none()
                                .text_color(muted)
                                .child(k.clone()),
                        )
                        .child(div().flex_1().min_w_0().child(v.clone()))
                }))
                .into_any_element()
        };
        let body = |id: &'static str, text: &str| {
            if text.is_empty() {
                return none("No body").into_any_element();
            }
            div()
                .id(SharedString::from(format!("{id}-{}", e.id)))
                .max_h(px(220.))
                .overflow_y_scrollbar()
                .p_2()
                .rounded_md()
                .bg(t.muted)
                .child(text.to_string())
                .into_any_element()
        };
        let detail = if self.console.detail == Detail::Tests && s.tests.is_empty() {
            Detail::Request
        } else {
            self.console.detail
        };
        let p = pal(cx);
        let handles = self.console.tab_focus.get(&e.id);
        let tab = |id: &'static str, label: String, d: Detail| {
            let on = detail == d;
            let hover = p.state_hover;
            let el = div()
                .id(SharedString::from(format!("{id}-{}", e.id)))
                .flex_none()
                .h(px(28.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(8.))
                .font_family(MONO)
                .text_size(px(13.))
                .text_color(if on { p.text } else { p.dim })
                .font_weight(if on {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .when(on, |el| el.bg(p.sel))
                .when(!on, |el| el.hover(move |el| el.bg(hover)))
                .child(label);
            let i = match d {
                Detail::Request => 0,
                Detail::Response => 1,
                Detail::Timing => 2,
                Detail::Tests => 3,
            };
            match handles {
                Some(h) => focus_ring(el, &h[i], t.background),
                None => el,
            }
            .on_click(cx.listener(move |this, _, _, cx| {
                this.console.detail = d;
                cx.notify();
            }))
        };
        let passed = s.tests.iter().filter(|t| t.pass).count();
        let tabs = h_flex()
            .pb(px(9.))
            .gap(px(4.))
            .child(tab("cd-req", "Request".into(), Detail::Request))
            .child(tab("cd-res", "Response".into(), Detail::Response))
            .child(tab("cd-time", "Timing".into(), Detail::Timing))
            .when(!s.tests.is_empty(), |el| {
                el.child(tab(
                    "cd-tests",
                    format!("Tests {passed}/{}", s.tests.len()),
                    Detail::Tests,
                ))
            });
        let content = match detail {
            Detail::Request => v_flex()
                .child(section("General".into()))
                .child(format!("{} {}", e.method, e.url))
                .child(div().text_color(muted).child(if e.env.is_empty() {
                    e.name.clone()
                } else {
                    format!("{} · environment: {}", e.name, e.env)
                }))
                .child(section("Request headers".into()))
                .child(headers(&e.request_headers))
                .child(section("Request body".into()))
                .child(body("cb-req", &e.request_body)),
            Detail::Response => v_flex()
                .children(s.error.clone().map(|err| {
                    v_flex()
                        .child(section("Error".into()))
                        .child(div().text_color(danger).child(err))
                }))
                .child(section("Response headers".into()))
                .child(headers(&s.headers))
                .child(section("Response body".into()))
                .child(body("cb-res", &s.body)),
            Detail::Timing => v_flex()
                .child(section(format!("Total {} ms", s.duration_ms)))
                .children(s.timeline.iter().map(|p| {
                    let ms = if p.ms < 1. {
                        format!("{:.2} ms", p.ms)
                    } else {
                        format!("{} ms", p.ms.round())
                    };
                    h_flex()
                        .child(div().w(px(160.)).text_color(muted).child(p.name.clone()))
                        .child(div().w(px(80.)).text_right().child(ms))
                })),
            Detail::Tests => v_flex().pt_2().children(s.tests.iter().map(|test| {
                let why = test
                    .error
                    .as_deref()
                    .filter(|x| !x.is_empty())
                    .map(|x| format!(": {x}"))
                    .unwrap_or_default();
                div()
                    .text_color(if test.pass {
                        Hsla::from(rgb(tok().ok))
                    } else {
                        danger
                    })
                    .child(format!(
                        "{} {}{why}",
                        if test.pass { "PASS" } else { "FAIL" },
                        test.name
                    ))
            })),
        };
        wrap().child(tabs).child(content).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{frame, open};
    use super::{Filter, Load, MAX_ENTRIES, RequaraApp, RequestDoc};
    use gpui_kit::Focusable as _;
    use gpui_kit::test::TestQueryExt as _;
    use gpui_kit::{self as gpui, Keystroke, Role, TestAppContext, VisualTestContext};

    /// In the search field, Escape clears its text and keeps the console open;
    /// with the search empty, Escape closes the console from the search too.
    #[gpui::test]
    fn escape_in_the_search_clears_it_then_closes_the_console(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, _| app.console.toggle());
        frame(&mut cx);
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.console
                    .search
                    .update(cx, |s, cx| s.set_value("GET", window, cx))
            })
        });
        frame(&mut cx);
        cx.update(|window, cx| {
            let search = app.read(cx).console.search.clone();
            let field = search.read(cx).focus_handle(cx);
            window.focus(&field, cx);
        });
        let stroke = Keystroke::parse("escape").unwrap();
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: stroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(gpui::KeyUpEvent { keystroke: stroke });
        frame(&mut cx);
        app.update(&mut cx, |app, cx| {
            assert!(app.console.open, "the first Escape keeps the console open");
            assert_eq!(
                app.console.search.read(cx).value(),
                "",
                "and clears the search"
            );
        });
        // Now the search is empty: Escape closes the console and returns to the bar.
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: Keystroke::parse("escape").unwrap(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: Keystroke::parse("escape").unwrap(),
        });
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert!(!app.console.open, "the second Escape closes it")
        });
    }

    /// Escape closes the open console from its bar, and gives the focus back to the bar.
    #[gpui::test]
    fn escape_closes_the_console_and_returns_to_its_bar(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, _| app.console.toggle());
        frame(&mut cx);
        cx.update(|window, cx| {
            let bar = app.read(cx).console.focus[0].clone();
            window.focus(&bar, cx);
        });
        let stroke = Keystroke::parse("escape").unwrap();
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: stroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(gpui::KeyUpEvent { keystroke: stroke });
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert!(!app.console.open, "Escape closes it")
        });
        let on_bar = cx.update(|window, cx| {
            let bar = app.read(cx).console.focus[0].clone();
            bar.is_focused(window)
        });
        assert!(on_bar, "the focus is back on the bar");
    }

    /// The bar is a button named "Console" that reports whether the console is open.
    #[gpui::test]
    fn the_bar_is_a_button_that_reports_whether_the_console_is_open(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        frame(&mut cx);
        assert_eq!(bar_state(&mut cx), (Some(Role::Button), Some(false)));
        app.update(&mut cx, |app, _| app.console.toggle());
        frame(&mut cx);
        assert_eq!(bar_state(&mut cx), (Some(Role::Button), Some(true)));
    }

    /// The bar's role, and whether the console is expanded, as the frame reports them.
    fn bar_state(cx: &mut VisualTestContext) -> (Option<Role>, Option<bool>) {
        cx.update(|window, _| {
            let bar = window.find_by_label("Console");
            (bar.role(), bar.expanded())
        })
    }

    /// With the focus on a filter inside the open console, Escape closes it and
    /// puts the focus back on the bar.
    #[gpui::test]
    fn escape_from_inside_the_open_console_returns_the_focus_to_the_bar(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, _| app.console.toggle());
        frame(&mut cx);
        cx.update(|window, cx| {
            let filter = app.read(cx).console.focus[1].clone();
            window.focus(&filter, cx);
        });
        frame(&mut cx);
        let inside = cx.update(|window, cx| app.read(cx).console.focus[1].is_focused(window));
        assert!(inside, "the focus starts on a filter in the console");
        let stroke = Keystroke::parse("escape").unwrap();
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: stroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(gpui::KeyUpEvent { keystroke: stroke });
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert!(!app.console.open, "Escape closes the console")
        });
        let on_bar = cx.update(|window, cx| app.read(cx).console.focus[0].is_focused(window));
        assert!(on_bar, "the focus is back on the bar");
        assert_eq!(bar_state(&mut cx), (Some(Role::Button), Some(false)));
    }

    fn failed(app: &mut RequaraApp) {
        app.console.log(
            &RequestDoc::default(),
            String::new(),
            &Load::Failed("no connection".into()),
        );
    }

    #[gpui::test]
    fn clear_empties_the_log_and_its_row_state(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, _| {
            failed(app);
            failed(app);
            app.console.toggle();
            let id = app.console.entries[0].id;
            app.console.expanded.insert(id);
            assert_eq!(app.console.seen, 2);
        });
        frame(&mut cx);
        app.update(&mut cx, |app, _| {
            assert!(!app.console.tab_focus.is_empty());
            app.console.clear();
            let c = &app.console;
            assert!(c.entries.is_empty());
            assert!(c.expanded.is_empty());
            assert!(c.tab_focus.is_empty());
            assert!(c.row_focus.is_empty());
            assert_eq!(c.seen, 0);
        });
    }

    #[gpui::test]
    fn dropped_rows_lose_their_open_state(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, cx| {
            failed(app);
            let first = app.console.entries[0].id;
            app.console.expanded.insert(first);
            app.console
                .tab_focus
                .insert(first, std::array::from_fn(|_| cx.focus_handle()));
            for _ in 0..MAX_ENTRIES {
                failed(app);
            }
            let c = &app.console;
            assert_eq!(c.entries.len(), MAX_ENTRIES);
            assert!(!c.expanded.contains(&first));
            assert!(!c.tab_focus.contains_key(&first));
        });
    }

    #[gpui::test]
    fn each_filter_segment_sets_its_filter_from_the_keyboard(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![], cx);
        app.update(&mut cx, |app, _| app.console.toggle());
        frame(&mut cx);
        for (i, want) in [Filter::Network, Filter::Logs, Filter::Errors, Filter::All]
            .into_iter()
            .enumerate()
        {
            let i = [1, 2, 3, 0][i];
            let h = app.update(&mut cx, |app, _| app.console.focus[1 + i].clone());
            cx.update(|window, cx| window.focus(&h, cx));
            frame(&mut cx);
            let key = Keystroke::parse("space").unwrap();
            cx.simulate_event(gpui::KeyDownEvent {
                keystroke: key.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            cx.simulate_event(gpui::KeyUpEvent { keystroke: key });
            frame(&mut cx);
            app.update(&mut cx, |app, _| {
                assert!(app.console.filter == want, "segment {i}")
            });
        }
    }
}
