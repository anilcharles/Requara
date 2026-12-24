//! A WebSocket request's screen, as the web's (`server/web/src/pages/requests/WebSocket.tsx`):
//! the address and subprotocols, a message to write with the saved ones beside it, and the log
//! of what went both ways. The connection is this computer's (`crate::socket`), also for a
//! request of the organization, as on the web it is the browser's. It lasts while the
//! request's tab is open.

use super::*;
use crate::socket::{Event, Socket, is_ws_url};
use futures::StreamExt as _;
use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;

/// The log keeps this many lines, as the web's.
const LOG_LINES: usize = 1000;

/// A longer message is shown up to here; Copy takes all of it.
const SHOWN_CHARS: usize = 20_000;

const PROTOCOL_HEADER: &str = "Sec-WebSocket-Protocol";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WsState {
    Closed,
    Connecting,
    Open,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Dir {
    Out,
    In,
    Info,
    Error,
}

pub(super) struct LogLine {
    pub(super) dir: Dir,
    pub(super) text: String,
    at: String,
}

impl LogLine {
    /// The text to draw, and whether it is cut.
    fn shown(&self) -> (&str, bool) {
        match self.text.char_indices().nth(SHOWN_CHARS) {
            Some((end, _)) => (&self.text[..end], true),
            None => (&self.text, false),
        }
    }
}

/// What a WebSocket request's tab has beside its name and URL.
pub(super) struct WsPane {
    pub(super) protocols: Entity<InputState>,
    pub(super) compose: Entity<TextareaState>,
    pub(super) search: Entity<InputState>,
    /// The saved messages (`{id, name, body}`), as the request has them.
    pub(super) messages: Vec<serde_json::Value>,
    pub(super) state: WsState,
    socket: Option<Socket>,
    /// Counts the connections; events of an earlier one are dropped.
    seq: u64,
    /// Waiting for the variables of a message, so the next one can't overtake it.
    filling: bool,
    /// Disconnect was pressed and the server hasn't answered yet.
    closing: bool,
    pub(super) log: VecDeque<Rc<LogLine>>,
    /// The lines that match the search, which `list` draws.
    pub(super) shown: VecDeque<Rc<LogLine>>,
    list: ListState,
    /// The UI zoom the rows were measured at.
    zoom: Cell<u32>,
}

/// The subprotocols as the field shows them: the enabled headers of that name.
fn protocol_text(doc: &RequestDoc) -> String {
    let values: Vec<&str> = (doc.headers.iter())
        .filter(|h| h.enabled && h.key.eq_ignore_ascii_case(PROTOCOL_HEADER))
        .map(|h| h.value.as_str())
        .collect();
    values.join(", ")
}

/// A saved message's name: how it starts.
fn message_name(body: &str) -> String {
    let name: String = body.trim().chars().take(40).collect();
    or(&name, "Message")
}

fn text_of<'a>(message: &'a serde_json::Value, key: &str) -> &'a str {
    message.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

impl WsPane {
    pub(super) fn new(
        doc: &RequestDoc,
        subs: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<RequaraApp>,
    ) -> Self {
        let protocols = text_input(
            "graphql-ws, v1.chat (optional)",
            &protocol_text(doc),
            subs,
            window,
            cx,
        );
        let search = text_input("Search messages", "", subs, window, cx);
        let id = doc.id.clone();
        subs.push(
            cx.subscribe(&search, move |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let q = input.read(cx).value().to_lowercase();
                    if let Some(ws) = this.ws_pane(&id) {
                        ws.search_for(&q);
                    }
                }
            }),
        );
        let list = ListState::new(0, ListAlignment::Top, gpui_kit::px(200.));
        list.set_follow_mode(FollowMode::Tail);
        WsPane {
            protocols,
            compose: text_area("Message", "", subs, window, cx),
            search,
            messages: (doc.extra.get("messages"))
                .and_then(|m| m.as_array())
                .cloned()
                .unwrap_or_default(),
            state: WsState::Closed,
            socket: None,
            seq: 0,
            filling: false,
            closing: false,
            log: VecDeque::new(),
            shown: VecDeque::new(),
            list,
            zoom: Cell::new(zoom_percent()),
        }
    }

    /// `doc` with this pane's edits: the subprotocols and the saved messages. What wasn't
    /// edited stays as it was saved.
    pub(super) fn edited(&self, doc: &RequestDoc, cx: &App) -> RequestDoc {
        let mut doc = doc.clone();
        let typed = self.protocols.read(cx).value().to_string();
        if typed != protocol_text(&doc) {
            (doc.headers).retain(|h| !h.key.eq_ignore_ascii_case(PROTOCOL_HEADER));
            if !typed.is_empty() {
                doc.headers.push(Kv {
                    key: PROTOCOL_HEADER.into(),
                    value: typed,
                    enabled: true,
                    ..Default::default()
                });
            }
        }
        let had = doc.extra.get("messages").is_some_and(|m| m.is_array());
        if had || !self.messages.is_empty() {
            (doc.extra).insert("messages".into(), self.messages.clone().into());
        }
        doc
    }

    fn asked_protocols(&self, cx: &App) -> Vec<String> {
        let typed = self.protocols.read(cx).value();
        let names = typed.split(',').map(str::trim);
        names.filter(|p| !p.is_empty()).map(Into::into).collect()
    }

    fn matches(line: &LogLine, q: &str) -> bool {
        q.is_empty() || line.text.to_lowercase().contains(q)
    }

    fn add(&mut self, dir: Dir, text: impl Into<String>, cx: &App) {
        let line = Rc::new(LogLine {
            dir,
            text: text.into(),
            at: crate::time::now_millis(),
        });
        if self.log.len() == LOG_LINES
            && let Some(old) = self.log.pop_front()
            && self.shown.front().is_some_and(|l| Rc::ptr_eq(l, &old))
        {
            self.shown.pop_front();
            self.list.splice(0..1, 0);
        }
        if Self::matches(&line, &self.search.read(cx).value().to_lowercase()) {
            let end = self.shown.len();
            self.shown.push_back(line.clone());
            self.list.splice(end..end, 1);
        }
        self.log.push_back(line);
    }

    fn search_for(&mut self, q: &str) {
        self.shown = (self.log.iter())
            .filter(|l| Self::matches(l, q))
            .cloned()
            .collect();
        self.list.reset(self.shown.len());
    }

    fn clear(&mut self) {
        self.log.clear();
        self.shown.clear();
        self.list.reset(0);
    }

    fn take(&mut self, event: Event, cx: &App) {
        match event {
            Event::Open(protocol) => {
                self.state = WsState::Open;
                let with = if protocol.is_empty() {
                    String::new()
                } else {
                    format!(" (protocol {protocol})")
                };
                self.add(Dir::Info, format!("Connected{with}"), cx);
            }
            Event::Text(text) => self.add(Dir::In, text, cx),
            Event::Binary(size) => self.add(Dir::In, format!("(binary, {size} bytes)"), cx),
            Event::Error(text) => self.add(Dir::Error, text, cx),
            Event::Closed { code, reason } => {
                let why = format!("{code} {reason}");
                self.disconnected(&format!("Disconnected ({})", why.trim_end()), cx);
            }
        }
    }

    fn disconnected(&mut self, text: &str, cx: &App) {
        self.state = WsState::Closed;
        self.socket = None;
        self.closing = false;
        self.add(Dir::Info, text, cx);
    }
}

impl RequaraApp {
    pub(super) fn ws_pane(&mut self, id: &str) -> Option<&mut WsPane> {
        let e = self.editors.iter_mut().find(|e| e.id == id)?;
        e.ws.as_mut()
    }

    /// Whether the person may change the workspace. While that isn't known, the server says.
    pub(super) fn can_edit(&self) -> bool {
        self.me.ready().is_none_or(|(me, _)| me.can_edit)
    }

    fn ws_read_only(&self, e: &Editor) -> bool {
        e.origin == Origin::Team && !self.can_edit()
    }

    /// Whether the address can't be edited now: connected, or not the person's to change.
    pub(super) fn ws_url_fixed(&self, e: &Editor) -> bool {
        (e.ws.as_ref()).is_some_and(|w| w.state != WsState::Closed || self.ws_read_only(e))
    }

    /// A new WebSocket request in a collection of the organization, opened.
    pub(super) fn new_team_websocket(&mut self, c: &Collection, cx: &mut Context<Self>) {
        let (c, name) = (c.clone(), c.name.clone());
        self.fetch_then(
            cx,
            move |client| client.create_websocket(&c),
            move |this, r, cx| match r {
                Ok(doc) => {
                    this.view = View::Requests;
                    this.pending_open.push((doc, name.clone(), name));
                    this.reload_collections(cx);
                }
                Err(e) => this.toast_error(format!("Couldn't add the request: {e}"), cx),
            },
        );
    }

    /// `text` with the active environment's variables filled in, given to `then`. A secret
    /// one stays as {{name}}, as on the web: its value never leaves the server.
    fn ws_fill(
        &mut self,
        origin: Origin,
        text: String,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<String, String>, &mut Context<Self>) + 'static,
    ) {
        if !text.contains("{{") {
            return then(self, Ok(text), cx);
        }
        match (origin, self.active_env.clone()) {
            // Signed in, a request on this computer has no environment, as when it is sent.
            (Origin::Local, _) => {
                let text = if self.client.is_none() {
                    workspace::fill(&text, &self.ws.active_plain_values())
                } else {
                    text
                };
                then(self, Ok(text), cx)
            }
            (Origin::Team, None) => then(self, Ok(text), cx),
            (Origin::Team, Some(env)) => self.fetch_then(
                cx,
                move |c| c.variables(&env),
                move |this, vars, cx| {
                    let filled = vars
                        .map(|v| workspace::fill(&text, &workspace::plain_values(&v)))
                        .map_err(|e| format!("Couldn't load the environment's variables: {e}"));
                    then(this, filled, cx)
                },
            ),
        }
    }

    /// Connect: the button, or Enter in the address.
    pub(super) fn ws_connect(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editors.get_mut(self.active) else {
            return;
        };
        let (id, origin, url) = (e.id.clone(), e.origin, e.url.read(cx).value().to_string());
        let Some(ws) = e.ws.as_mut().filter(|w| w.state == WsState::Closed) else {
            return;
        };
        ws.state = WsState::Connecting;
        ws.seq += 1;
        let seq = ws.seq;
        cx.notify();
        self.ws_fill(origin, url, cx, move |this, url, cx| {
            let Some(ws) = this.ws_pane(&id).filter(|w| w.seq == seq) else {
                return;
            };
            let url = match url {
                Ok(url) => url,
                Err(e) => {
                    ws.state = WsState::Closed;
                    return ws.add(Dir::Error, e, cx);
                }
            };
            if !is_ws_url(&url) {
                ws.state = WsState::Closed;
                return this.toast("A WebSocket URL starts with ws:// or wss://", cx);
            }
            let mut events = match Socket::connect(&url, &ws.asked_protocols(cx)) {
                Ok((socket, events)) => {
                    ws.socket = Some(socket);
                    ws.add(Dir::Info, format!("Connecting to {url}"), cx);
                    events
                }
                Err(e) => {
                    ws.state = WsState::Closed;
                    return ws.add(Dir::Error, format!("{e:#}"), cx);
                }
            };
            cx.spawn(async move |this, cx| {
                while let Some(first) = events.next().await {
                    // What has come in since goes in the same frame.
                    let mut batch = vec![first];
                    while batch.len() < 256
                        && let Ok(more) = events.try_recv()
                    {
                        batch.push(more);
                    }
                    let shown = this.update(cx, |this, cx| {
                        let Some(ws) = this.ws_pane(&id).filter(|w| w.seq == seq) else {
                            return false;
                        };
                        for event in batch {
                            ws.take(event, cx);
                        }
                        cx.notify();
                        true
                    });
                    if !matches!(shown, Ok(true)) {
                        break;
                    }
                }
            })
            .detach();
        });
    }

    pub(super) fn ws_disconnect(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = (self.editors.get_mut(self.active)).and_then(|e| e.ws.as_mut()) else {
            return;
        };
        if let Some(socket) = &ws.socket {
            socket.close();
            ws.closing = true;
        } else if ws.state == WsState::Connecting {
            // Still waiting for the variables: there is no connection to close.
            ws.seq += 1;
            ws.disconnected("Disconnected", cx);
        }
        cx.notify();
    }

    /// Whether there is a message and a connection to send it on.
    fn ws_can_send(ws: &WsPane, cx: &App) -> bool {
        ws.state == WsState::Open
            && !ws.closing
            && !ws.filling
            && !ws.compose.read(cx).value().is_empty()
    }

    /// Send: the button, or the app's Send shortcut.
    pub(super) fn ws_send(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editors.get_mut(self.active) else {
            return;
        };
        let (id, origin) = (e.id.clone(), e.origin);
        let Some(ws) = e.ws.as_mut().filter(|w| Self::ws_can_send(w, cx)) else {
            return;
        };
        ws.filling = true;
        let (seq, text) = (ws.seq, ws.compose.read(cx).value().to_string());
        self.ws_fill(origin, text, cx, move |this, text, cx| {
            let Some(ws) = this.ws_pane(&id) else {
                return;
            };
            ws.filling = false;
            match (text, &ws.socket) {
                (Err(e), _) => ws.add(Dir::Error, e, cx),
                // The connection it was for may have ended meanwhile.
                (Ok(text), Some(socket)) if ws.seq == seq && !ws.closing => {
                    socket.send(text.clone());
                    ws.add(Dir::Out, text, cx);
                }
                (Ok(_), _) => ws.add(Dir::Error, "Not sent: the connection has ended", cx),
            }
        });
        cx.notify();
    }

    /// Keeps the written message with the request; it is saved when the request is.
    pub(super) fn ws_save_message(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = (self.editors.get_mut(self.active)).and_then(|e| e.ws.as_mut()) else {
            return;
        };
        let body = ws.compose.read(cx).value().to_string();
        ws.messages.push(serde_json::json!({
            "id": workspace::new_id("msg"),
            "name": message_name(&body),
            "body": body,
        }));
        cx.notify();
    }

    /// The screen under the request's title row.
    pub(super) fn render_websocket(
        &mut self,
        top: Div,
        url_view: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = pal(cx);
        let [connect_focus, send_focus, save_focus, clear_focus] =
            ["connect", "send", "save", "clear"].map(|k| self.switch_focus(&format!("ws-{k}"), cx));
        let rows = self.ws_message_rows(&p, cx);
        let Some(e) = self.editor() else {
            return div().into_any_element();
        };
        let Some(ws) = &e.ws else {
            return div().into_any_element();
        };
        let read_only = self.ws_read_only(e);
        if ws.zoom.replace(zoom_percent()) != zoom_percent() {
            ws.list.remeasure();
        }

        let connect = if ws.state == WsState::Closed {
            btn("ws-connect", Btn::Primary, false, &p)
                .child("Connect")
                .on_click(cx.listener(|this, _, _, cx| this.ws_connect(cx)))
        } else {
            // Stays live while connecting: a server that never answers can be given up on.
            btn("ws-connect", Btn::Secondary, false, &p)
                .text_color(p.err)
                .child("Disconnect")
                .on_click(cx.listener(|this, _, _, cx| this.ws_disconnect(cx)))
        };
        let connect = connect
            .h(px(32.))
            .w(px(104.))
            .role(Role::Button)
            .debug_selector(|| "ws-connect".to_string());
        let address = h_flex()
            .flex_none()
            .p(px(4.))
            .rounded(px(10.))
            .bg(p.field)
            .border_1()
            .border_color(p.hairline)
            .child(
                tag("WS", method_color("PATCH"))
                    .ml(px(6.))
                    .font_weight(FontWeight::BOLD),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(MONO)
                    .text_size(px(13.5))
                    .child(url_view),
            )
            .child(focus_ring(connect, &connect_focus, p.canvas));
        let protocols = h_flex()
            .flex_none()
            .gap(px(10.))
            .child(
                div()
                    .flex_none()
                    .text_size(fs())
                    .text_color(p.dim)
                    .child("Subprotocols"),
            )
            .child(
                div().flex_1().min_w_0().child(
                    field(Input::new(&ws.protocols))
                        .aria_label("Subprotocols")
                        .disabled(read_only || ws.state != WsState::Closed),
                ),
            );

        let can_send = Self::ws_can_send(ws, cx);
        let send = if can_send {
            btn("ws-send", Btn::Primary, false, &p)
                .on_click(cx.listener(|this, _, _, cx| this.ws_send(cx)))
        } else {
            btn_primary_disabled("ws-send", p.canvas, &p)
        }
        .role(Role::Button)
        .debug_selector(|| "ws-send".to_string())
        .child("Send");
        let can_save = !read_only && !ws.compose.read(cx).value().is_empty();
        let save = btn("ws-save", Btn::Secondary, false, &p)
            .role(Role::Button)
            .debug_selector(|| "ws-save".to_string())
            .child("Save message")
            .when(!can_save, |d| d.opacity(DISABLED).cursor_default())
            .when(can_save, |d| {
                d.on_click(cx.listener(|this, _, _, cx| this.ws_save_message(cx)))
            });
        let compose = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(8.))
            .child(
                div().font_family(MONO).child(
                    field(Textarea::new(&ws.compose))
                        .aria_label("Message")
                        .h(px(124.)),
                ),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(focus_ring(send, &send_focus, p.canvas))
                    .child(focus_ring(save, &save_focus, p.canvas)),
            );
        let saved = v_flex()
            .id("ws-saved")
            .flex_none()
            .w(px(240.))
            .h(px(160.))
            .p(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.line)
            .overflow_y_scroll()
            .child(
                div()
                    .flex_none()
                    .text_size(fs_sm())
                    .text_color(p.dim)
                    .child("Saved messages"),
            )
            .when(rows.is_empty(), |d| {
                d.child(
                    div()
                        .mt(px(6.))
                        .text_size(fs_sm())
                        .text_color(p.mute)
                        .child("Save messages you send often."),
                )
            })
            .children(rows);

        let (label, color) = match ws.state {
            WsState::Open => ("Connected", Some(p.ok)),
            WsState::Connecting => ("Connecting", Some(p.accent_text)),
            WsState::Closed => ("Not connected", None),
        };
        let clear = btn("ws-clear", Btn::Secondary, false, &p)
            .role(Role::Button)
            .child("Clear")
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(ws) = this
                    .editors
                    .get_mut(this.active)
                    .and_then(|e| e.ws.as_mut())
                {
                    ws.clear();
                }
                cx.notify();
            }));
        let head = h_flex()
            .flex_none()
            .gap(px(8.))
            .child(
                div()
                    .text_size(fs())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Messages"),
            )
            .child(match color {
                Some(c) => tag(label, c),
                None => tag_plain(label, &p),
            })
            .child(div().flex_1())
            .child(
                div().w(px(200.)).child(
                    field(Input::new(&ws.search))
                        .aria_label("Search messages")
                        .cleanable(true)
                        .h(px(28.)),
                ),
            )
            .child(focus_ring(clear, &clear_focus, p.canvas));

        let log = div()
            .debug_selector(|| "ws-log".to_string())
            .relative()
            .flex_1()
            .min_h(px(120.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.line)
            .overflow_hidden()
            .map(|d| {
                if ws.shown.is_empty() {
                    let text = if ws.log.is_empty() {
                        "Connect, then send a message"
                    } else {
                        "No messages match"
                    };
                    return d.child(
                        h_flex()
                            .size_full()
                            .justify_center()
                            .text_size(fs())
                            .text_color(p.mute)
                            .child(text),
                    );
                }
                d.child(
                    list(ws.list.clone(), cx.processor(Self::ws_log_row))
                        .size_full()
                        .py(px(2.)),
                )
                .vertical_scrollbar(&ws.list)
            });

        v_flex()
            .size_full()
            .child(top)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .px(px(28.))
                    .pb(px(22.))
                    .gap(px(12.))
                    .child(address)
                    .child(protocols)
                    .child(
                        h_flex()
                            .flex_none()
                            .items_start()
                            .gap(px(12.))
                            .child(compose)
                            .child(saved),
                    )
                    .child(head)
                    .child(log),
            )
            .into_any_element()
    }

    /// The saved messages: a click writes one into the message field.
    fn ws_message_rows(&mut self, p: &Pal, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(e) = self.editor() else {
            return vec![];
        };
        let read_only = self.ws_read_only(e);
        let messages = e.ws.as_ref().map(|w| w.messages.clone());
        let mut rows = vec![];
        for (i, m) in messages.unwrap_or_default().into_iter().enumerate() {
            let use_focus = self.switch_focus(&format!("ws-message-{i}"), cx);
            let delete_focus = self.switch_focus(&format!("ws-message-delete-{i}"), cx);
            let (name, body) = (text_of(&m, "name").to_string(), text_of(&m, "body"));
            let body = body.to_string();
            let hover = p.hover;
            let row = h_flex()
                .id(("ws-message", i))
                .flex_1()
                .min_w_0()
                .h(px(26.))
                .px(px(6.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .role(Role::Button)
                .aria_label(name.clone())
                .debug_selector(move || format!("ws-message-{i}"))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(fs())
                        .child(name.clone()),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(ws) = this.editor().and_then(|e| e.ws.as_ref()) {
                        let body = body.clone();
                        (ws.compose.clone()).update(cx, |s, cx| s.set_value(body, window, cx));
                    }
                }));
            let delete = icon_btn(("ws-message-delete", i), IconName::Trash, 22., p)
                .role(Role::Button)
                .aria_label(format!("Delete {name}"))
                .debug_selector(move || format!("ws-message-delete-{i}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(ws) = this
                        .editors
                        .get_mut(this.active)
                        .and_then(|e| e.ws.as_mut())
                        && i < ws.messages.len()
                    {
                        ws.messages.remove(i);
                    }
                    cx.notify();
                }));
            rows.push(
                h_flex()
                    .flex_none()
                    .mt(px(2.))
                    .gap(px(2.))
                    .child(focus_ring_inset(row, &use_focus))
                    .when(!read_only, |d| {
                        d.child(focus_ring_inset(delete, &delete_focus))
                    })
                    .into_any_element(),
            );
        }
        rows
    }

    fn ws_log_row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = pal(cx);
        let line = (self.editor().and_then(|e| e.ws.as_ref())).and_then(|w| w.shown.get(ix));
        let Some(line) = line.cloned() else {
            return div().into_any_element();
        };
        let (name, mark, color) = match line.dir {
            Dir::Out => (IconName::ArrowUp, p.accent, p.text),
            Dir::In => (IconName::ArrowDown, p.ok, p.text),
            Dir::Info => (IconName::Info, p.mute, p.dim),
            Dir::Error => (IconName::Info, p.err, p.err),
        };
        let (text, cut) = line.shown();
        let group = SharedString::from(format!("ws-line-{ix}"));
        let copied = line.clone();
        h_flex()
            .group(group.clone())
            .w_full()
            .items_start()
            .gap(px(10.))
            .px(px(12.))
            .py(px(4.))
            .when(ix > 0, |d| d.border_t_1().border_color(p.line))
            .child(h_flex().flex_none().h(px(20.)).child(icon(name, 13., mark)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .font_family(MONO)
                    .text_size(fs_sm())
                    .line_height(px(20.))
                    .text_color(color)
                    .child(text.to_string())
                    .when(cut, |d| {
                        d.child(div().text_color(p.mute).child(format!(
                            "… cut here. The message is {}; Copy takes all of it.",
                            bytes(line.text.len() as i64)
                        )))
                    }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .h(px(20.))
                    .invisible()
                    .group_hover(group, |d| d.visible())
                    .child(
                        icon_btn(("ws-copy", ix), IconName::Copy, 20., &p)
                            .role(Role::Button)
                            .aria_label("Copy")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copied.text.clone(),
                                ));
                                this.toast("Copied", cx);
                            })),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .line_height(px(20.))
                    .text_size(fs_xs())
                    .text_color(p.mute)
                    .child(line.at.clone()),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{click_on, dirty, draft, frame, open, set};
    use super::*;
    use crate::testutil::{Reply, TestServer, ws_server};
    use crate::workspace::{LocalEnvironment, LocalVariable};
    use gpui_kit::{self as gpui, TestAppContext, VisualTestContext};
    use std::prelude::v1::test;

    type App = Entity<RequaraApp>;

    fn live(url: &str) -> RequestDoc {
        RequestDoc {
            url: url.into(),
            ..RequestDoc::new_websocket()
        }
    }

    fn pane<T>(app: &App, cx: &mut VisualTestContext, f: impl FnOnce(&WsPane) -> T) -> T {
        app.update(cx, |app, _| f(app.editor().unwrap().ws.as_ref().unwrap()))
    }

    /// The log so far, as the web test reads it: the direction and the text.
    fn log(app: &App, cx: &mut VisualTestContext) -> Vec<(Dir, String)> {
        pane(app, cx, |w| {
            w.log.iter().map(|l| (l.dir, l.text.clone())).collect()
        })
    }

    /// Draws frames until the log has `text`: the connection runs on a thread of its own.
    fn until(app: &App, text: &str, cx: &mut VisualTestContext) {
        for _ in 0..1000 {
            frame(cx);
            if log(app, cx).iter().any(|(_, t)| t == text) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("no “{text}” in {:?}", log(app, cx));
    }

    fn write(app: &App, text: &str, cx: &mut VisualTestContext) {
        let compose = pane(app, cx, |w| w.compose.clone());
        let text = text.to_string();
        cx.update(|window, cx| compose.update(cx, |s, cx| s.set_value(text, window, cx)));
        frame(cx);
    }

    fn written(app: &App, cx: &mut VisualTestContext) -> String {
        let compose = pane(app, cx, |w| w.compose.clone());
        cx.update(|_, cx| compose.read(cx).value().to_string())
    }

    #[gpui::test]
    fn it_connects_sends_and_shows_messages_both_ways_then_disconnects(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (url, _seen) = ws_server();
        let (app, mut cx) = open(vec![live(&url)], cx);
        let cx = &mut cx;
        app.update(cx, |app, _| assert_eq!(app.editor().unwrap().method, "WS"));
        assert!(!dirty(&app, cx));
        click_on("ws-connect", cx);
        until(&app, "Connected", cx);
        app.update(cx, |app, _| {
            assert!(app.ws_url_fixed(app.editor().unwrap()));
        });
        write(&app, "hello", cx);
        click_on("ws-send", cx);
        for _ in 0..1000 {
            if log(&app, cx).len() == 4 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            frame(cx);
        }
        click_on("ws-connect", cx);
        until(&app, "Disconnected (1005)", cx);
        let line = |dir, text: &str| (dir, text.to_string());
        assert_eq!(
            log(&app, cx),
            [
                line(Dir::Info, &format!("Connecting to {url}")),
                line(Dir::Info, "Connected"),
                line(Dir::Out, "hello"),
                line(Dir::In, "hello"),
                line(Dir::Info, "Disconnected (1005)"),
            ]
        );
        // Nothing goes out on a connection that has ended, and it can connect again.
        click_on("ws-send", cx);
        assert_eq!(log(&app, cx).len(), 5);
        click_on("ws-connect", cx);
        assert_ne!(pane(&app, cx, |w| w.state), WsState::Closed);
    }

    #[gpui::test]
    fn closing_the_tab_ends_the_connection(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", silent.local_addr().unwrap());
        let (app, mut cx) = open(vec![live(&url)], cx);
        let cx = &mut cx;
        click_on("ws-connect", cx);
        let (mut stream, _) = silent.accept().unwrap();
        app.update(cx, |app, cx| {
            let id = app.editor().unwrap().id.clone();
            app.close_tab(&id, false, cx);
        });
        // The handshake is read, then the end of the connection.
        let limit = std::time::Duration::from_secs(10);
        stream.set_read_timeout(Some(limit)).unwrap();
        let mut sent = vec![];
        std::io::Read::read_to_end(&mut stream, &mut sent).unwrap();
        assert!(String::from_utf8_lossy(&sent).contains("sec-websocket-key"));
    }

    #[gpui::test]
    fn a_url_that_is_not_a_websockets_is_refused(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![live("https://x.test")], cx);
        let cx = &mut cx;
        click_on("ws-connect", cx);
        assert_eq!(pane(&app, cx, |w| w.state), WsState::Closed);
        assert!(log(&app, cx).is_empty());
    }

    #[gpui::test]
    fn variables_are_filled_in_but_never_a_secret_one(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (url, seen) = ws_server();
        let doc = live(&format!("{url}/{{{{who}}}}?p={{{{pw}}}}&o={{{{off}}}}"));
        let (app, mut cx) = open(vec![doc], cx);
        let cx = &mut cx;
        let var = |key: &str, value: &str, kind: &str, enabled| LocalVariable {
            key: key.into(),
            value: value.into(),
            enabled,
            kind: kind.into(),
        };
        app.update(cx, |app, _| {
            app.ws.environments.push(LocalEnvironment {
                id: "e1".into(),
                name: "Dev".into(),
                variables: vec![
                    var("who", "ada", "default", true),
                    var("pw", "s3cr3t", "secret", true),
                    var("off", "x", "default", false),
                ],
            });
            app.ws.select_environment(Some("e1".into()));
        });
        click_on("ws-connect", cx);
        until(&app, "Connected", cx);
        let limit = std::time::Duration::from_secs(10);
        assert_eq!(seen.recv_timeout(limit).unwrap(), "/ada?p={{pw}}&o={{off}}");
        write(&app, "I am {{who}}, {{pw}}", cx);
        click_on("ws-send", cx);
        until(&app, "I am ada, {{pw}}", cx);
        assert!(!format!("{:?}", log(&app, cx)).contains("s3cr3t"));
    }

    #[gpui::test]
    fn subprotocols_are_kept_as_a_header_and_asked_for(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (url, _seen) = ws_server();
        let mut doc = live(&url);
        let kv = |key: &str, value: &str, enabled| Kv {
            key: key.into(),
            value: value.into(),
            enabled,
            ..Default::default()
        };
        doc.headers = vec![
            kv("X-Kept", "1", true),
            kv("sec-websocket-protocol", "old", false),
        ];
        let (app, mut cx) = open(vec![doc.clone()], cx);
        let cx = &mut cx;
        assert_eq!(draft(&app, cx), doc, "untouched, it is what was saved");
        let field = pane(&app, cx, |w| w.protocols.clone());
        set(&field, "graphql-ws, v1.chat", cx);
        frame(cx);
        assert_eq!(
            draft(&app, cx).headers,
            [
                kv("X-Kept", "1", true),
                kv(PROTOCOL_HEADER, "graphql-ws, v1.chat", true)
            ]
        );
        click_on("ws-connect", cx);
        until(&app, "Connected (protocol v1.chat)", cx);
    }

    #[gpui::test]
    fn messages_are_saved_used_again_and_deleted(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![live("wss://x.test")], cx);
        let cx = &mut cx;
        write(&app, "ping", cx);
        click_on("ws-save", cx);
        assert!(dirty(&app, cx));
        app.update(cx, |app, cx| app.save_active(cx));
        assert!(!dirty(&app, cx));
        // It is on the disk, so it is there after a restart.
        let saved = LocalWorkspace::load();
        let doc = saved.requests().next().unwrap();
        let message = &doc.extra["messages"][0];
        assert_eq!(
            (text_of(message, "name"), text_of(message, "body")),
            ("ping", "ping")
        );
        assert!(!text_of(message, "id").is_empty());
        assert_eq!((doc.method.as_str(), doc.shown_method()), ("GET", "WS"));

        write(&app, "", cx);
        click_on("ws-message-0", cx);
        assert_eq!(written(&app, cx), "ping");
        click_on("ws-message-delete-0", cx);
        assert_eq!(
            draft(&app, cx).extra["messages"],
            serde_json::Value::Array(vec![])
        );
    }

    #[gpui::test]
    fn the_log_is_searched_and_keeps_its_last_thousand_lines(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![live("wss://x.test")], cx);
        let cx = &mut cx;
        let add = |app: &App, cx: &mut VisualTestContext, texts: Vec<String>| {
            app.update(cx, |app, cx| {
                let id = app.editor().unwrap().id.clone();
                let ws = app.ws_pane(&id).unwrap();
                for text in texts {
                    ws.take(Event::Text(text), cx);
                }
            });
            frame(cx);
        };
        let counts = |app: &App, cx: &mut VisualTestContext| {
            pane(app, cx, |w| {
                (w.log.len(), w.shown.len(), w.list.item_count())
            })
        };
        add(&app, cx, (0..1003).map(|i| format!("Line {i}")).collect());
        assert_eq!(counts(&app, cx), (1000, 1000, 1000));
        assert_eq!(pane(&app, cx, |w| w.log[0].text.clone()), "Line 3");
        let search = pane(&app, cx, |w| w.search.clone());
        cx.update(|window, cx| {
            search.update(cx, |s, cx| {
                s.focus(window, cx);
            })
        });
        cx.simulate_input("line 3");
        frame(cx);
        // 3, 30 to 39 and 300 to 399.
        assert_eq!(counts(&app, cx), (1000, 111, 111));
        // Line 3 leaves the log, and with it the search's lines.
        add(&app, cx, vec!["other".into()]);
        assert_eq!(counts(&app, cx), (1000, 110, 110));
        add(&app, cx, vec!["line 3 again".into()]);
        assert_eq!(counts(&app, cx), (1000, 111, 111));
    }

    #[gpui::test]
    fn a_huge_message_is_drawn_cut_and_kept_whole(cx: &mut TestAppContext) {
        let (app, mut cx) = open(vec![live("wss://x.test")], cx);
        let cx = &mut cx;
        app.update(cx, |app, cx| {
            let id = app.editor().unwrap().id.clone();
            let text = "é".repeat(SHOWN_CHARS + 1);
            app.ws_pane(&id).unwrap().take(Event::Text(text), cx);
        });
        frame(cx);
        pane(&app, cx, |w| {
            let (text, cut) = w.log[0].shown();
            assert_eq!((text.chars().count(), cut), (SHOWN_CHARS, true));
            assert_eq!(w.log[0].text.chars().count(), SHOWN_CHARS + 1);
        });
    }

    /// An organization with one collection; a WebSocket request can be added to it.
    fn organization(can_edit: bool) -> TestServer {
        TestServer::start(move |seen| match (seen.method.as_str(), &seen.target[..]) {
            ("GET", "/api/me") => Reply::json(
                200,
                &format!(
                    r#"{{"name":"Alex","email":"alex@example.test","workspaceId":"w1","canEdit":{can_edit}}}"#
                ),
            ),
            ("GET", "/api/environments") => Reply::json(
                200,
                r#"{"items":[{"id":"e1","name":"Dev"}],"activeId":"e1"}"#,
            ),
            ("GET", "/api/environments/e1/variables") => Reply::json(
                200,
                r#"[{"key":"who","value":"ada","kind":"default","enabled":true},
                    {"key":"pw","value":"","hasValue":true,"kind":"secret","enabled":true}]"#,
            ),
            ("POST", "/api/requests") => {
                let mut doc = seen.json();
                doc["id"] = "w9".into();
                doc["headers"] = serde_json::json!([]);
                doc["messages"] = serde_json::json!([{"id": "m1", "name": "hi", "body": "hi"}]);
                Reply::json(201, &doc.to_string())
            }
            ("PUT", "/api/requests/w9") => Reply::json(200, &seen.body),
            ("GET", _) => Reply::json(200, "[]"),
            _ => Reply::json(404, r#"{"error":"not found"}"#),
        })
    }

    /// Signed in to `server`, with a new WebSocket request of collection c1 open.
    fn open_team(server: &TestServer, cx: &mut TestAppContext) -> (App, VisualTestContext) {
        let (app, mut cx) = open(vec![], cx);
        let client = Client::new(&server.url, Some("tok".into())).unwrap();
        app.update(&mut cx, |app, cx| {
            app.client = Some(client);
            app.load_organization(cx);
        });
        frame(&mut cx);
        app.update(&mut cx, |app, cx| {
            app.active_env = Some("e1".into());
            let c = serde_json::from_value(serde_json::json!(
                {"id": "c1", "name": "Chat", "kind": "collection", "folders": []}
            ));
            app.new_team_websocket(&c.unwrap(), cx);
        });
        frame(&mut cx);
        frame(&mut cx);
        (app, cx)
    }

    #[gpui::test]
    fn a_team_request_is_made_filled_in_and_saved_on_the_server(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let server = organization(true);
        let (app, mut cx) = open_team(&server, cx);
        let cx = &mut cx;
        let made = server.drain().into_iter().find(|s| s.method == "POST");
        assert_eq!(
            made.unwrap().json(),
            serde_json::json!({"name": "WebSocket request", "method": "GET", "url": "wss://",
                "folder": "", "collectionId": "c1", "apiId": null, "kind": "websocket"})
        );
        assert!(!dirty(&app, cx));
        let (url, seen) = ws_server();
        let field = app.update(cx, |app, _| app.editor().unwrap().url.clone());
        set(&field, &format!("{url}/{{{{who}}}}/{{{{pw}}}}"), cx);
        frame(cx);
        click_on("ws-connect", cx);
        until(&app, "Connected", cx);
        let limit = std::time::Duration::from_secs(10);
        assert_eq!(seen.recv_timeout(limit).unwrap(), "/ada/%7B%7Bpw%7D%7D");
        write(&app, "from {{who}}", cx);
        click_on("ws-save", cx);
        app.update(cx, |app, cx| app.save_active(cx));
        frame(cx);
        assert!(!dirty(&app, cx));
        let put = server.drain().into_iter().find(|s| s.method == "PUT");
        let saved = put.unwrap().json();
        assert_eq!(saved["kind"], "websocket");
        assert_eq!(saved["messages"][0]["body"], "hi");
        assert_eq!(saved["messages"][1]["body"], "from {{who}}");
        // Saving leaves the connection alone; the Send shortcut sends the message.
        app.update(cx, |app, cx| app.send_active(cx));
        until(&app, "from ada", cx);
    }

    #[gpui::test]
    fn a_viewer_cannot_change_the_request(cx: &mut TestAppContext) {
        let server = organization(false);
        let (app, mut cx) = open_team(&server, cx);
        let cx = &mut cx;
        assert!(cx.debug_bounds("ws-message-0").is_some());
        assert!(cx.debug_bounds("ws-message-delete-0").is_none());
        app.update(cx, |app, _| {
            assert!(app.ws_url_fixed(app.editor().unwrap()));
        });
        write(&app, "ping", cx);
        click_on("ws-save", cx);
        assert_eq!(pane(&app, cx, |w| w.messages.len()), 1);
    }

    /// At the smallest window everything stays inside it, the log included.
    #[gpui::test]
    fn the_screen_fits_the_smallest_window(cx: &mut TestAppContext) {
        let (_app, mut cx) = open(vec![live("wss://x.test")], cx);
        let size = size(px(MIN_WINDOW_W), px(MIN_WINDOW_H));
        cx.simulate_resize(size);
        frame(&mut cx);
        for name in ["ws-connect", "ws-send", "ws-save", "ws-log"] {
            let at = cx.debug_bounds(name).expect(name);
            assert!(
                at.right() <= size.width && at.bottom() <= size.height,
                "{name}: {at:?}"
            );
        }
        let log = cx.debug_bounds("ws-log").unwrap();
        assert!(log.size.height >= px(100.), "{log:?}");
    }
}
