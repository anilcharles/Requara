//! The Ask Requara panel (#791), as on the web (`server/web/src/ask`): docked beside the page in
//! a wide window, a drawer over it in a narrower one. It follows the open workspace, with one
//! chat for each, kept while the app is open. An organization's workspace is answered by its
//! server with the models its admin allows; the one on this computer by the providers the person
//! set up (`ask_setup.rs`).

use std::time::{Duration, Instant};

use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::base::SelectableText;
use gpui_kit::component::Icon;
use gpui_kit::component::text::{TextView, TextViewStyle};
use requara_ask::provider::Kind;
use requara_ask::tools::{Applied, Change, Row};
use requara_ask::{Context as Open, Event, Message, Outcome};
use tokio::sync::mpsc::UnboundedReceiver;

use super::*;
use crate::ask::{
    AskSettings, Asked, Choice, Here, NotDone, ask_here, ask_server, calls_out, next,
};

/// The key of the workspace on this computer; an organization's is its server and id.
pub(super) const HERE: &str = "local";
/// The window's width from which the panel stands beside the page.
const DOCKED_FROM: f32 = 1400.;
const WIDTH: f32 = 380.;

pub(super) enum State {
    Waiting,
    Applying,
    Cancelled,
    Applied(Applied),
    Failed(NotDone),
}

pub(super) struct Proposed {
    pub change: Change,
    pub state: State,
}

#[derive(Default)]
pub(super) struct Answer {
    pub reads: Vec<(String, String, String)>,
    pub reads_open: bool,
    pub text: String,
    pub changes: Vec<Proposed>,
    /// What it is doing now; `None` once it has ended.
    pub status: Option<String>,
    pub stopped: bool,
    pub cut: bool,
    /// Its code and its words.
    pub error: Option<(String, String)>,
}

pub(super) enum Item {
    You(String),
    Answer(Box<Answer>),
}

#[derive(Default)]
pub(super) struct Chat {
    pub items: Vec<Item>,
    /// Typed and not sent, while another workspace is open.
    text: String,
    /// The open request that the person took out of the question.
    without: String,
}

/// The menu open under the text box.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pick {
    Model,
    Effort,
}

/// A model to choose, under the name of who answers with it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Offer {
    pub id: String,
    pub name: String,
    pub efforts: Vec<String>,
    pub group: String,
}

pub(super) struct Ask {
    pub open: bool,
    /// The providers of the workspace on this computer, and the last choices.
    pub mine: AskSettings,
    pub setup: ask_setup::Setup,
    chats: HashMap<String, Chat>,
    /// The workspace whose chat is on screen.
    shown: String,
    input: Entity<TextareaState>,
    pick: Option<Pick>,
    /// The menu that the latest press closed: a click on its own button leaves it closed.
    pick_left: Option<Pick>,
    /// Where the open menu is.
    pick_spot: Spot,
    /// What the organization's server offers, when it has said so.
    info: Option<api::AskInfo>,
    info_at: Option<Instant>,
    /// The History entry of the last response shown for a request.
    pub last_response: HashMap<String, String>,
    /// The answer being made; dropping it stops it.
    answering: Option<Task<()>>,
    scroll: ScrollHandle,
    /// The newest text stays in view, unless the person scrolled up to read.
    pinned: bool,
    /// Put in the text box on the next frame, which then takes the focus.
    fill: Option<String>,
    pub focus_due: bool,
    placeholder: &'static str,
    /// Requests changed by the chat: their tabs without unsaved edits show them on the next frame.
    renew: Vec<RequestDoc>,
    /// What had the focus when the panel opened.
    opener: Option<FocusHandle>,
    trap: FocusHandle,
}

impl Ask {
    pub fn new(
        settings: &Settings,
        subs: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<RequaraApp>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 6)
                .submit_on_enter(true)
        });
        style::register_field(&input.focus_handle(cx));
        subs.push(
            cx.subscribe_in(&input, window, |this, _, e: &InputEvent, _, cx| match e {
                InputEvent::PressEnter { shift: false, .. } => this.ask_send(cx),
                _ => cx.notify(),
            }),
        );
        // An admin may have turned the chat on or off since.
        subs.push(cx.observe_window_activation(window, |this, window, cx| {
            let old = this
                .ask
                .info_at
                .is_none_or(|t| t.elapsed() > Duration::from_secs(60));
            if window.is_window_active() && old {
                this.load_ask(cx);
            }
        }));
        Ask {
            open: false,
            mine: settings.ask.clone().unwrap_or_default(),
            setup: ask_setup::Setup::new(subs, window, cx),
            chats: HashMap::new(),
            shown: String::new(),
            input,
            pick: None,
            pick_left: None,
            pick_spot: Spot::default(),
            info: None,
            info_at: None,
            last_response: HashMap::new(),
            answering: None,
            scroll: ScrollHandle::new(),
            pinned: true,
            fill: None,
            focus_due: false,
            placeholder: "",
            renew: vec![],
            opener: None,
            trap: cx.focus_handle(),
        }
    }

    fn chat(&mut self) -> &mut Chat {
        self.chats.entry(self.shown.clone()).or_default()
    }

    fn last(&mut self) -> Option<&mut Answer> {
        match self.chat().items.last_mut() {
            Some(Item::Answer(a)) => Some(a),
            _ => None,
        }
    }

    /// Opens or closes a menu from its button. The press of a click has closed it already when
    /// it was open; a key has no press.
    fn toggle_pick(&mut self, which: Pick, e: &ClickEvent) {
        let left = self.pick_left.take();
        let left = left.filter(|_| !matches!(e, ClickEvent::Keyboard(_)));
        let was_open = self.pick.or(left) == Some(which);
        self.pick = (!was_open).then_some(which);
    }

    /// Closes the open menu without a choice; whether there was one.
    pub(super) fn close_pick(&mut self) -> bool {
        self.pick.take().is_some()
    }

    /// Stops the answer being made. What it said stays.
    fn stop(&mut self) {
        if self.answering.take().is_some()
            && let Some(a) = self.last()
            && a.status.take().is_some()
        {
            a.stopped = true;
        }
    }

    /// Signed out: nothing of the organization stays.
    pub fn forget_organization(&mut self) {
        self.stop();
        self.chats.retain(|k, _| k == HERE);
        self.info = None;
        self.info_at = None;
        self.last_response.clear();
        // Its text is not written into another workspace's chat either.
        self.shown.clear();
    }
}

pub(super) fn effort_name(e: &str) -> &str {
    match e {
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra high",
        "max" => "Max",
        e => e,
    }
}

/// The effort to use: the one chosen, else Medium, else the first that the model has.
fn effort_for(efforts: &[String], chosen: &str) -> String {
    [chosen, "medium"]
        .into_iter()
        .find(|e| efforts.iter().any(|x| x == e))
        .or(efforts.first().map(String::as_str))
        .unwrap_or_default()
        .to_string()
}

/// These don't get better by asking again: something has to change first.
fn is_final(code: &str) -> bool {
    matches!(
        code,
        "key_refused"
            | "no_credit"
            | "no_model"
            | "no_tools"
            | "bad_address"
            | "too_long"
            | "refused"
            | "too_many_steps"
            | "masking"
            | "400"
            | "403"
    )
}

/// The question for an answer that went wrong; `None` when it didn't.
pub(super) fn why_question(name: &str, r: &Load<Resp>) -> Option<String> {
    let name = if name.is_empty() {
        "this request"
    } else {
        name
    };
    match r {
        Load::Failed(_) => Some(format!("Why did {name} fail?")),
        Load::Ready(r) if r.error.is_some() || r.status == 0 => {
            Some(format!("Why did {name} fail?"))
        }
        Load::Ready(r) if r.status >= 400 => Some(format!("Why does {name} return {}?", r.status)),
        Load::Ready(r) if r.tests.iter().any(|t| !t.pass) => {
            Some(format!("Why do the tests of {name} fail?"))
        }
        _ => None,
    }
}

/// What the model gets of the chat: the questions, the answers and what became of the changes.
fn sent(items: &[Item]) -> Vec<Message> {
    items
        .iter()
        .map(|i| match i {
            Item::You(text) => Message {
                role: "user".into(),
                text: text.clone(),
                changes: vec![],
            },
            Item::Answer(a) => Message {
                role: "assistant".into(),
                text: a.text.clone(),
                changes: a
                    .changes
                    .iter()
                    .map(|c| Outcome {
                        title: c.change.title.clone(),
                        status: match c.state {
                            State::Waiting | State::Applying => "waiting",
                            State::Applied(_) => "applied",
                            State::Cancelled => "cancelled",
                            State::Failed(_) => "failed",
                        }
                        .into(),
                    })
                    .collect(),
            },
        })
        .filter(|m| !m.text.is_empty() || !m.changes.is_empty())
        .collect()
}

// ----- the answer's text -----

/// The answer as Markdown that holds only paragraphs, lists, `code`, **bold** and code blocks.
/// Everything else a model writes is shown as it is written: a picture or a link could carry
/// what the model read to another server.
fn plain_markdown(text: &str) -> String {
    let mut out = String::new();
    // Every second part is a code block; one that is still being written has no end yet.
    let mut code: Option<String> = None;
    let mut was = 'n';
    for line in text.lines() {
        if line.starts_with("```") {
            match code.take() {
                Some(block) => out.push_str(&fenced(&block)),
                None => code = Some(String::new()),
            }
            was = 'n';
            continue;
        }
        if let Some(block) = &mut code {
            block.push_str(line);
            block.push('\n');
            continue;
        }
        let t = line.trim();
        let (kind, mark, rest) =
            if let Some(r) = ["- ", "* ", "• "].iter().find_map(|m| t.strip_prefix(m)) {
                ('u', "- ".to_string(), r)
            } else if let Some((n, r)) = number(t) {
                ('o', format!("{n}. "), r)
            } else if t.is_empty() {
                ('n', String::new(), "")
            } else {
                let head = t.trim_start_matches('#');
                let is_head = head.len() < t.len() && head.starts_with(' ');
                ('p', String::new(), if is_head { head.trim() } else { t })
            };
        if kind == 'n' {
            // The next line starts a paragraph or a list of its own.
        } else if kind != was {
            out.push_str("\n\n");
        } else if kind == 'p' {
            out.push_str("\\\n");
        } else {
            out.push('\n');
        }
        out.push_str(&mark);
        out.push_str(&inline(rest));
        was = kind;
    }
    if let Some(block) = code {
        out.push_str(&fenced(&block));
    }
    out.trim().to_string()
}

fn fenced(block: &str) -> String {
    // Longer than any fence inside it.
    let longest = block.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("\n\n{fence}\n{}\n{fence}", block.trim_end())
}

/// "3. text" and "3) text".
fn number(t: &str) -> Option<(&str, &str)> {
    let end = t
        .find(|c: char| !c.is_ascii_digit())
        .filter(|n| (1..=4).contains(n))?;
    let rest = t[end..].strip_prefix(['.', ')'])?;
    Some((&t[..end], rest.strip_prefix(' ')?))
}

/// A line with everything but `code` and **bold** escaped.
fn inline(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    let mut bold = false;
    while let Some(c) = rest.chars().next() {
        if c == '`'
            && let Some(end) = rest[1..].find('`').filter(|n| *n > 0)
        {
            out.push_str(&rest[..end + 2]);
            rest = &rest[end + 2..];
        } else if rest.starts_with("**")
            && (bold || rest[2..].contains("**"))
            && rest[2..]
                .chars()
                .next()
                .is_none_or(|c| bold || (c != '*' && c != ' '))
        {
            out.push_str("**");
            bold = !bold;
            rest = &rest[2..];
        } else {
            if c.is_ascii_punctuation() {
                out.push('\\');
            }
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

// ----- what the panel does -----

impl RequaraApp {
    /// The workspace on screen: this computer's, or the organization's one the calls go to.
    fn ask_workspace(&self) -> Option<String> {
        match &self.client {
            None => Some(HERE.into()),
            Some(c) => Some(format!("{}/{}", c.base(), self.current_workspace()?.id)),
        }
    }

    /// Whether the chat can be used here: always on this computer, and in an organization once
    /// its admin has turned it on.
    pub(super) fn ask_on(&self) -> bool {
        match self.client {
            None => true,
            Some(_) => {
                self.current_workspace().is_some()
                    && self
                        .ask
                        .info
                        .as_ref()
                        .is_some_and(|i| i.enabled && !i.models.is_empty())
            }
        }
    }

    /// Asks the organization's server whether it has the chat, and with which models.
    pub(super) fn load_ask(&mut self, cx: &mut Context<Self>) {
        self.ask.info_at = Some(Instant::now());
        self.fetch(
            cx,
            |c| c.ask_info(),
            |this, r| {
                // What is known stays when the server can't be reached.
                if let Ok(i) = r {
                    this.ask.info = Some(i);
                }
            },
        );
    }

    fn ask_offers(&self) -> Vec<Offer> {
        if self.client.is_some() {
            let models = self.ask.info.iter().flat_map(|i| &i.models);
            return models
                .map(|m| Offer {
                    id: m.id.clone(),
                    name: m.name.clone(),
                    efforts: m.efforts.clone(),
                    group: String::new(),
                })
                .collect();
        }
        let of = |p: &crate::ask::Saved| {
            let group = ask_setup::group_name(p);
            p.models
                .iter()
                .map(|m| Offer {
                    id: format!("{}/{}", p.id, m.id),
                    name: m.name.clone(),
                    efforts: m.efforts.clone(),
                    group: group.clone(),
                })
                .collect::<Vec<_>>()
        };
        self.ask.mine.providers.iter().flat_map(of).collect()
    }

    /// The model and the effort that answer next.
    fn ask_choice(&self) -> Option<(Offer, String)> {
        let offers = self.ask_offers();
        let choice = self
            .ask_workspace()
            .and_then(|ws| self.ask.mine.choices.get(&ws));
        let find = |id: &str| offers.iter().find(|o| o.id == id);
        let default = self
            .ask
            .info
            .as_ref()
            .map_or("", |i| i.default_model.as_str());
        let offer = choice
            .and_then(|c| find(&c.model))
            .or_else(|| find(default))
            .or(offers.first())?
            .clone();
        let effort = effort_for(&offer.efforts, choice.map_or("", |c| c.effort.as_str()));
        Some((offer, effort))
    }

    fn ask_choose(&mut self, change: impl FnOnce(&mut Choice), cx: &mut Context<Self>) {
        self.ask.pick = None;
        self.ask.focus_due = true;
        if let Some(ws) = self.ask_workspace() {
            change(self.ask.mine.choices.entry(ws).or_default());
            self.save_ask();
        }
        cx.notify();
    }

    pub(super) fn save_ask(&self) {
        let mine = self.ask.mine.clone();
        Settings::update_or_log(|s| s.ask = Some(mine));
    }

    /// The open request that the question is about: one that the workspace on screen has.
    fn ask_about(&self, cx: &App) -> Option<(String, String, String)> {
        let origin = match self.client {
            None => Origin::Local,
            Some(_) => Origin::Team,
        };
        let e = self
            .editor()
            .filter(|e| self.view == View::Requests && e.origin == origin)?;
        let without = self
            .ask
            .chats
            .get(&self.ask.shown)
            .map(|c| c.without.as_str());
        (without != Some(e.id.as_str())).then(|| {
            let name = e.name.read(cx).value().to_string();
            (e.id.clone(), e.method.clone(), name)
        })
    }

    /// Whether the focus is in the drawer, which covers the page.
    pub(super) fn ask_drawer_focused(&self, window: &Window, cx: &App) -> bool {
        self.ask.open && self.ask.trap.contains_focused(window, cx)
    }

    pub(super) fn toggle_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page_covered() {
            return;
        }
        if self.ask.open {
            self.close_ask(window, cx);
        } else {
            self.open_ask(window, cx);
        }
    }

    pub(super) fn open_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ask_on() || self.page_covered() {
            return;
        }
        self.menu = None;
        if !self.ask.open {
            self.ask.opener = window.focused(cx);
        }
        self.ask.open = true;
        self.ask.pinned = true;
        self.ask.focus_due = true;
        // The setup window opens by itself the first time only.
        if self.client.is_none() && !self.ask.mine.ready() && !self.ask.mine.introduced {
            self.ask.mine.introduced = true;
            self.save_ask();
            self.open_ask_setup(window, cx);
        }
        cx.notify();
    }

    pub(super) fn close_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask.open = false;
        self.ask.pick = None;
        if let Some(h) = self.ask.opener.take() {
            window.focus(&h, cx);
        }
        cx.notify();
    }

    /// "Ask why": opens the panel with the question filled in; the person sends it.
    pub(super) fn ask_why(&mut self, q: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_ask(window, cx);
        if self.ask.open {
            self.sync_ask(window, cx);
            self.ask.chat().without.clear();
            self.ask.fill = Some(q);
        }
    }

    /// Before each frame: the chat of the workspace on screen, the text to fill in and the focus.
    pub(super) fn sync_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.ask_workspace().unwrap_or_default();
        if now != self.ask.shown {
            self.ask.stop();
            self.ask.pick = None;
            let typed = self.ask.input.read(cx).value().to_string();
            if !self.ask.shown.is_empty() {
                self.ask.chat().text = typed;
            }
            self.ask.shown = now;
            let text = std::mem::take(&mut self.ask.chat().text);
            self.ask.fill.get_or_insert(text);
            self.ask.pinned = true;
        }
        let chat_empty = self.ask.chat().items.is_empty();
        // Turned off while it is open: what was said stays readable until the panel is closed.
        if self.ask.open && self.client.is_some() && !self.ask_on() && chat_empty {
            self.ask.open = false;
        }
        for doc in std::mem::take(&mut self.ask.renew) {
            self.renew_tab(doc, window, cx);
        }
        let placeholder = if !self.ask_on() {
            "Ask Requara is off"
        } else if self.ask_choice().is_none() {
            "Set up a provider first"
        } else {
            "Ask or describe a change"
        };
        if self.ask.placeholder != placeholder {
            self.ask.placeholder = placeholder;
            let input = self.ask.input.clone();
            input.update(cx, |s, cx| s.set_placeholder(placeholder, window, cx));
        }
        if let Some(text) = self.ask.fill.take() {
            let input = self.ask.input.clone();
            input.update(cx, |s, cx| s.set_value(text, window, cx));
        }
        if self.ask.open && self.dialog.is_none() && std::mem::take(&mut self.ask.focus_due) {
            let input = self.ask.input.clone();
            input.update(cx, |s, cx| {
                s.focus(window, cx);
                let end = s.value().len();
                s.set_cursor_position(s.text().offset_to_position(end), window, cx);
            });
        }
        if self.ask.pinned {
            self.ask.scroll.scroll_to_bottom();
        }
    }

    /// The open tab of a request that the chat changed shows it, unless it has unsaved edits.
    fn renew_tab(&mut self, doc: RequestDoc, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.editors.iter().position(|e| e.id == doc.id) else {
            return;
        };
        if self.editors[i].is_dirty(cx) {
            return;
        }
        let (api, folder) = match self.editors[i].origin {
            Origin::Local => self.local_path(&doc.id),
            Origin::Team => (self.editors[i].api.clone(), self.editors[i].folder.clone()),
        };
        let mut new = Editor::new(self.editors[i].origin, doc, api, folder, window, cx);
        let old = &mut self.editors[i];
        new.tab = old.tab;
        new.resp_tab = old.resp_tab;
        // A send in flight still finds its place.
        new.send_seq = old.send_seq;
        new.sent_at = old.sent_at;
        new.abort = old.abort.take();
        new.result = std::mem::replace(&mut old.result, Load::Idle);
        new.previous = std::mem::replace(&mut old.previous, Load::Idle);
        self.editors[i] = new;
    }

    fn ask_send(&mut self, cx: &mut Context<Self>) {
        let text = self.ask.input.read(cx).value().trim().to_string();
        if text.is_empty() || self.ask.answering.is_some() || !self.ask_on() {
            return;
        }
        if self.ask_choice().is_none() {
            return;
        }
        self.ask.fill = Some(String::new());
        self.ask_question(text, cx);
    }

    /// Asks the last question again, in place of the answer that failed.
    fn ask_again(&mut self, cx: &mut Context<Self>) {
        let items = &mut self.ask.chat().items;
        while matches!(items.last(), Some(Item::Answer(_))) {
            items.pop();
        }
        if let Some(Item::You(text)) = items.pop() {
            self.ask_question(text, cx);
        }
    }

    fn ask_question(&mut self, text: String, cx: &mut Context<Self>) {
        let Some((model, effort)) = self.ask_choice() else {
            return;
        };
        let about = self.ask_about(cx).map(|a| a.0).unwrap_or_default();
        let context = Open {
            history_id: self
                .ask
                .last_response
                .get(&about)
                .cloned()
                .unwrap_or_default(),
            request_id: about,
            environment_id: self.active_env.clone().unwrap_or_default(),
        };
        let chat = self.ask.chat();
        chat.items.push(Item::You(text));
        let messages = sent(&chat.items);
        chat.items.push(Item::Answer(Box::new(Answer {
            status: Some("Thinking".into()),
            ..Default::default()
        })));
        self.ask.pinned = true;
        let events = match self.client.clone() {
            Some(client) => {
                let messages: Vec<_> = messages
                    .iter()
                    .map(|m| {
                        let changes: Vec<_> = m
                            .changes
                            .iter()
                            .map(|c| serde_json::json!({"title": c.title, "status": c.status}))
                            .collect();
                        serde_json::json!({"role": m.role, "text": m.text, "changes": changes})
                    })
                    .collect();
                let body = serde_json::json!({
                    "model": model.id, "effort": effort, "messages": messages,
                    "context": {"requestId": context.request_id, "historyId": context.history_id,
                        "environmentId": context.environment_id},
                });
                ask_server(client, body)
            }
            None => {
                let (id, name) = model.id.split_once('/').unwrap_or_default();
                let Some((kind, saved)) =
                    Kind::from_id(id).zip(self.ask.mine.provider(id).cloned())
                else {
                    return;
                };
                let q = Asked {
                    kind,
                    saved,
                    model: name.into(),
                    effort,
                    messages,
                    context,
                };
                ask_here(Here::new(self.ws.clone(), self.sent.clone()), q)
            }
        };
        self.ask.answering = Some(self.follow_answer(events, cx));
        cx.notify();
    }

    fn follow_answer(
        &self,
        mut events: UnboundedReceiver<Event>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                let e = next(&mut events).await;
                let more = this.update(cx, |this, cx| {
                    let more = this.ask_event(e, cx);
                    cx.notify();
                    more
                });
                if !matches!(more, Ok(true)) {
                    return;
                }
            }
        })
    }

    /// Takes in one event; false at the end of the answer.
    fn ask_event(&mut self, e: Option<Event>, cx: &mut Context<Self>) -> bool {
        let mut code = String::new();
        let Some(a) = self.ask.last() else {
            return false;
        };
        let more = match e {
            Some(Event::Text { text }) => {
                a.text.push_str(&text);
                true
            }
            Some(Event::Status { text }) => {
                a.status = Some(text);
                true
            }
            Some(Event::Read {
                label,
                detail,
                method,
            }) => {
                a.reads.push((method, label, detail));
                true
            }
            Some(Event::Change { change }) => {
                a.changes.push(Proposed {
                    change: *change,
                    state: State::Waiting,
                });
                true
            }
            Some(Event::Done { limit }) => {
                a.cut = limit;
                false
            }
            Some(Event::Error { code: c, message }) => {
                code = c.clone();
                a.error = Some((c, message));
                false
            }
            None => {
                a.error = Some(("cut_off".into(), "The answer was cut off.".into()));
                false
            }
        };
        if !more {
            a.status = None;
            self.ask.answering = None;
        }
        match code.as_str() {
            "401" => self.signed_out(Some("Your session has ended. Sign in again.".into()), cx),
            // It is off now, or offers other models: the panel learns it from the server.
            "403" | "no_model" => self.load_ask(cx),
            _ => {}
        }
        more
    }

    /// Finds the change again by where it is: item and place in it.
    fn ask_change(&mut self, ws: &str, at: (usize, usize)) -> Option<&mut Proposed> {
        match self.ask.chats.get_mut(ws)?.items.get_mut(at.0)? {
            Item::Answer(a) => a.changes.get_mut(at.1),
            Item::You(_) => None,
        }
    }

    /// Makes one change. Nothing is written before this click.
    fn ask_apply(&mut self, at: (usize, usize), cx: &mut Context<Self>) {
        let ws = self.ask.shown.clone();
        let Some(p) = self.ask_change(&ws, at) else {
            return;
        };
        if matches!(
            p.state,
            State::Applying | State::Applied(_) | State::Cancelled
        ) {
            return;
        }
        let change = p.change.clone();
        p.state = State::Applying;
        cx.notify();
        let Some(client) = self.client.clone() else {
            let mut here = Here::new(self.ws.clone(), self.sent.clone());
            if calls_out(&change) {
                cx.spawn(async move |this, cx| {
                    let work = cx.background_executor().spawn(async move {
                        let r = here.apply(&change);
                        (r, here.done().1)
                    });
                    let (r, sent) = work.await;
                    let _ = this.update(cx, |this, cx| {
                        this.ask_sent(sent);
                        this.ask_applied(&ws, at, r, cx);
                    });
                })
                .detach();
                return;
            }
            // At once and on this state of the workspace, so no edit can come between.
            let r = here.apply(&change).and_then(|done| {
                let new = here.done().0;
                self.ws
                    .change_or_undo(|w| {
                        *w = new;
                        Ok(())
                    })
                    .map(|()| done)
                    .map_err(|e| NotDone::Refused {
                        message: format!("Couldn't save on this computer: {e:#}"),
                        again: true,
                    })
            });
            self.ask_applied(&ws, at, r, cx);
            return;
        };
        cx.spawn(async move |this, cx| {
            let work = cx
                .background_executor()
                .spawn(async move { client.ask_apply(&change) });
            let r = work.await;
            let _ = this.update(cx, |this, cx| this.ask_applied(&ws, at, r, cx));
        })
        .detach();
    }

    /// What the chat sent goes into History, as other sends do.
    fn ask_sent(&mut self, sent: Vec<crate::history::Entry>) {
        if sent.is_empty() {
            return;
        }
        for e in sent {
            self.sent.push(e);
        }
        if let Err(e) = self.sent.save() {
            eprintln!("requara: couldn't save the history: {e:#}");
        }
    }

    fn ask_applied(
        &mut self,
        ws: &str,
        at: (usize, usize),
        r: Result<Applied, NotDone>,
        cx: &mut Context<Self>,
    ) {
        let request = r.as_ref().map(|a| a.request_id.clone()).unwrap_or_default();
        let done = r.is_ok();
        if let Some(p) = self.ask_change(ws, at) {
            p.state = match r {
                Ok(a) => State::Applied(a),
                Err(e) => State::Failed(e),
            };
        }
        cx.notify();
        // Another workspace is open by now: its screens have nothing to do with this.
        if !done || ws != self.ask_workspace().unwrap_or_default() {
            return;
        }
        if self.client.is_none() {
            self.refresh_local();
            self.close_missing_tabs(cx);
            let open = self.editors.iter().filter(|e| e.origin == Origin::Local);
            self.ask.renew = open
                .filter_map(|e| self.ws.request(&e.id).cloned())
                .collect();
        } else {
            self.reload_collections(cx);
            self.fetch(
                cx,
                |c| c.environments(),
                |this, r| {
                    if let Ok(e) = r {
                        this.envs = Load::Ready(e);
                    }
                },
            );
            if self.editors.iter().any(|e| e.id == request) {
                self.fetch(
                    cx,
                    move |c| c.request(&request),
                    |this, r| this.ask.renew.extend(r.ok()),
                );
            }
        }
        // The variables on screen are read again, unless someone is editing them.
        self.reload_env(cx);
        if self.view != View::Requests {
            self.load_page(self.view, cx);
        }
    }

    fn ask_cancel(&mut self, at: (usize, usize), cx: &mut Context<Self>) {
        let ws = self.ask.shown.clone();
        if let Some(p) = self.ask_change(&ws, at) {
            p.state = State::Cancelled;
        }
        cx.notify();
    }

    /// Opens what an applied change can be looked at in.
    fn ask_show(&mut self, a: &Applied, window: &mut Window, cx: &mut Context<Self>) {
        if !a.history_id.is_empty() {
            self.open_view(View::History, cx);
        } else if !a.request_id.is_empty() {
            if self.client.is_none() {
                self.open_local(&a.request_id, window, cx);
            } else {
                let at = self
                    .collections
                    .ready()
                    .into_iter()
                    .flatten()
                    .find_map(|c| {
                        let has =
                            |f: &&api::Folder| f.requests.iter().any(|r| r.id == a.request_id);
                        Some((c.name.clone(), c.folders.iter().find(has)?.name.clone()))
                    });
                let (api, folder) = at.unwrap_or_default();
                self.open_team(a.request_id.clone(), api, folder, cx);
            }
        } else if !a.environment_id.is_empty() {
            self.open_view(View::Environments, cx);
            self.select_env(a.environment_id.clone(), cx);
        } else {
            self.tree_open.insert(a.collection_id.clone(), true);
            self.open_view(View::Requests, cx);
        }
    }
}

// ----- how it looks -----

pub(super) fn glyph(name: &str, size: f32, color: Hsla) -> Icon {
    Icon::default()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .flex_none()
        .size(px(size))
        .text_color(color)
}

/// A control the keyboard reaches, with the focus ring; Enter and Space click it.
pub(super) fn reach(mut el: Stateful<Div>, name: impl Into<SharedString>) -> Stateful<Div> {
    let focus: Hsla = rgb(tok().focus).into();
    if let Some(id) = el.interactivity().element_id.clone() {
        el = el.debug_selector(move || id.to_string());
    }
    el.role(Role::Button)
        .aria_label(name)
        .cursor_pointer()
        .tab_index(0)
        .focus_visible(move |s| {
            s.shadow(vec![BoxShadow {
                color: focus,
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(2.),
                inset: false,
            }])
        })
}

/// An underlined text button.
pub(super) fn link(id: impl Into<ElementId>, text: &'static str, p: &Pal) -> Stateful<Div> {
    reach(div().id(id), text)
        .flex_none()
        .rounded(px(3.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.accent_text)
        .underline()
        .child(text)
}

/// A note with its mark, on the tint of its colour.
pub(super) fn note(color: Hsla, child: impl IntoElement) -> Div {
    h_flex()
        .w_full()
        .items_start()
        .gap(px(10.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(8.))
        .bg(color.opacity(if is_dark() { 0.12 } else { 0.08 }))
        .line_height(px(18.))
        .child(div().mt(px(1.)).child(glyph("circle-alert", 15., color)))
        .child(div().flex_1().min_w_0().child(child))
}

const MARK: f32 = 14.;

impl RequaraApp {
    /// "Ask" in the top bar; not there while the organization's chat is off.
    pub(super) fn render_ask_button(&self, p: &Pal, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.ask_on() && !self.ask.open {
            return None;
        }
        let (on, hover, text) = (self.ask.open, p.sel_chrome, p.text);
        let mac = cfg!(target_os = "macos");
        let hint = if mac {
            "Ask Requara (⌘J)"
        } else {
            "Ask Requara (Ctrl+J)"
        };
        Some(
            reach(h_flex().id("ask-open"), "Ask Requara")
                .debug_selector(|| "ask-open".into())
                .aria_expanded(on)
                .flex_none()
                .h(px(28.))
                .px(px(10.))
                .gap(px(6.))
                .items_center()
                .rounded(px(7.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if on { p.text } else { p.dim })
                .when(on, |d| d.bg(hover))
                .hover(move |d| d.bg(hover).text_color(text))
                .child(glyph(
                    "message-circle-question-mark",
                    15.,
                    if on { p.text } else { p.dim },
                ))
                .child("Ask")
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(hint).build(window, cx)
                })
                .on_click(cx.listener(|this, _, window, cx| this.toggle_ask(window, cx)))
                .into_any_element(),
        )
    }

    /// "Ask why" under a response that went wrong.
    pub(super) fn render_ask_why(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let e = self.editor()?;
        let here = match self.client {
            None => Origin::Local,
            Some(_) => Origin::Team,
        };
        if !self.ask_on() || e.origin != here {
            return None;
        }
        let q = why_question(e.name.read(cx).value().trim(), &e.result)?;
        let p = pal(cx);
        Some(
            reach(btn("ask-why", Btn::Secondary, false, &p), "Ask why")
                .debug_selector(|| "ask-why".into())
                .w(px(92.))
                .child(glyph("message-circle-question-mark", 14., p.text))
                .child("Ask why")
                .on_click(
                    cx.listener(move |this, _, window, cx| this.ask_why(q.clone(), window, cx)),
                )
                .into_any_element(),
        )
    }

    pub(super) fn ask_docked(window: &Window) -> bool {
        f32::from(window.viewport_size().width) / style::zoom() >= DOCKED_FROM
    }

    /// The panel beside the page, in a window wide enough for both.
    pub(super) fn render_ask_docked(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.ask.open || !Self::ask_docked(window) {
            return None;
        }
        let p = pal(cx);
        Some(
            v_flex()
                .id("ask")
                .debug_selector(|| "ask-docked".into())
                .role(Role::Complementary)
                .aria_label("Ask Requara")
                .flex_none()
                .w(px(WIDTH))
                .h_full()
                .mr(px(tokens::size::CANVAS_INSET))
                .pb(px(tokens::size::CANVAS_INSET))
                .child(
                    self.ask_body(p.canvas, 47., window, cx)
                        .rounded(px(12.))
                        .border_1()
                        .border_color(p.frame.blend(p.hairline)),
                )
                .into_any_element(),
        )
    }

    /// The panel over the page, at the right.
    pub(super) fn render_ask_drawer(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.ask.open || Self::ask_docked(window) {
            return None;
        }
        let p = pal(cx);
        let trap = self.ask.trap.clone();
        let body = self
            .ask_body(p.popover, 52., window, cx)
            .id("ask")
            .debug_selector(|| "ask-drawer".into())
            .role(Role::Dialog)
            .aria_label("Ask Requara")
            .w(px(WIDTH))
            .h_full()
            .border_l_1()
            .border_color(p.line2)
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_ask(window, cx);
                }
            }));
        Some(
            h_flex()
                .id("ask-overlay")
                .absolute()
                .inset_0()
                .justify_end()
                .bg(cx.theme().overlay)
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_ask(window, cx)),
                )
                .child(body.focus_trap("ask-drawer", &trap))
                .into_any_element(),
        )
    }

    fn ask_body(
        &mut self,
        surface: Hsla,
        head: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = pal(cx);
        let local = self.client.is_none();
        let off = !self.ask_on();
        let choice = self.ask_choice();
        let unset = local && choice.is_none();
        let working = self.ask.answering.is_some();
        let empty = self.ask.chat().items.is_empty();
        let about = self.ask_about(cx).filter(|_| !off && !unset);

        let head_btn = |id: &'static str, name: &'static str, icon: &'static str| {
            let (hover, text) = (p.hover, p.text);
            reach(h_flex().id(id), name)
                .flex_none()
                .justify_center()
                .size(px(28.))
                .rounded(px(7.))
                .hover(move |d| d.bg(hover).text_color(text))
                .child(glyph(icon, 15., p.dim))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(name).build(window, cx)
                })
        };
        let header = h_flex()
            .h(px(head))
            .flex_none()
            .items_center()
            .gap(px(2.))
            .pl(px(16.))
            .pr(px(10.))
            .border_b_1()
            .border_color(p.line)
            .child(
                div()
                    .flex_1()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Ask Requara"),
            )
            .when(local, |d| {
                d.child(
                    head_btn("ask-setup", "Set up providers", "sliders-horizontal").on_click(
                        cx.listener(|this, _, window, cx| this.open_ask_setup(window, cx)),
                    ),
                )
            })
            .child(if empty {
                h_flex()
                    .justify_center()
                    .size(px(28.))
                    .child(glyph("square-pen", 15., p.dim.opacity(DISABLED)))
                    .into_any_element()
            } else {
                head_btn("ask-new", "New chat", "square-pen")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ask.stop();
                        this.ask.chat().items.clear();
                        this.ask.focus_due = true;
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .child(
                head_btn("ask-close", "Close", "x")
                    .on_click(cx.listener(|this, _, window, cx| this.close_ask(window, cx))),
            );

        let still = cx.reduce_motion();
        let mut log = v_flex()
            .id("ask-log")
            .debug_selector(|| "ask-log".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.ask.scroll)
            .on_scroll(cx.listener(|this, _, _, cx| {
                let s = &this.ask.scroll;
                this.ask.pinned = s.max_offset().y + s.offset().y < px(24.);
                cx.notify();
            }))
            .p(px(16.))
            .gap(px(14.));
        if unset && empty {
            log = log.child(self.ask_unset(&p, cx));
        } else if empty {
            log = log.child(self.ask_empty(about.as_ref().map(|a| a.2.as_str()), &p, cx));
        }
        let count = self.ask.chat().items.len();
        let ws = self.ask.shown.clone();
        if let Some(chat) = self.ask.chats.get(&ws) {
            for (n, i) in chat.items.iter().enumerate() {
                log = log.child(match i {
                    Item::You(text) => h_flex()
                        .flex_none()
                        .w_full()
                        .justify_end()
                        .child(
                            div()
                                .max_w(relative(0.88))
                                .px(px(12.))
                                .py(px(7.))
                                .rounded(px(10.))
                                .bg(p.select)
                                .child(SelectableText::new(("ask-you", n), text.clone())),
                        )
                        .into_any_element(),
                    Item::Answer(a) => {
                        let again = n + 1 == count && !off && choice.is_some();
                        self.ask_answer(n, a, again, !off, still, &p, cx)
                    }
                });
            }
        }
        if off {
            log = log.child(
                note(
                    p.warn,
                    "An admin turned Ask Requara off. You can read this chat until you close it.",
                )
                .flex_none(),
            );
        }

        // ----- the text box -----
        let value = self.ask.input.read(cx).value();
        let can_send = !off && choice.is_some() && !value.trim().is_empty();
        let send = if working {
            reach(btn("ask-stop", Btn::Secondary, false, &p), "Stop")
                .w(px(28.))
                .px_0()
                .child(glyph("square", MARK, p.text))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ask.stop();
                    this.ask.focus_due = true;
                    cx.notify();
                }))
        } else if can_send {
            reach(btn("ask-send", Btn::Primary, false, &p), "Ask")
                .w(px(28.))
                .px_0()
                .child(glyph("arrow-up", MARK, p.on_accent))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ask_send(cx);
                    this.ask.focus_due = true;
                }))
        } else {
            btn_primary_disabled("ask-send", surface, &p)
                .w(px(28.))
                .px_0()
                .child(glyph(
                    "arrow-up",
                    MARK,
                    faded(p.on_accent, DISABLED, surface),
                ))
        };
        let focused = self.ask.input.focus_handle(cx).contains_focused(window, cx);
        let ctx_chip = about.map(|(id, method, name)| {
            let read = self.ask.last_response.contains_key(&id);
            let text = if read {
                format!("{name} and its last response")
            } else {
                name.clone()
            };
            h_flex()
                .debug_selector(|| "ask-context".into())
                .max_w_full()
                .h(px(24.))
                .mb(px(6.))
                .pl(px(8.))
                .pr(px(2.))
                .gap(px(6.))
                .items_center()
                .border_1()
                .border_color(p.line2)
                .rounded(px(6.))
                .text_size(px(12.))
                .text_color(p.dim)
                .child(method_label(&method, 10.))
                .child(div().min_w_0().truncate().child(text))
                .child(
                    reach(h_flex().id("ask-without"), format!("Don't include {name}"))
                        .flex_none()
                        .justify_center()
                        .size(px(20.))
                        .rounded(px(5.))
                        .child(glyph("x", 12., p.dim))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.ask.chat().without = id.clone();
                            this.ask.focus_due = true;
                            cx.notify();
                        })),
                )
        });
        let foot = v_flex()
            .flex_none()
            .px(px(12.))
            .pb(px(12.))
            .child(
                v_flex()
                    .items_start()
                    .p(px(8.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if focused { p.text } else { p.control_line })
                    .bg(rgb(tok().raise))
                    .children(ctx_chip)
                    .child(
                        h_flex()
                            .w_full()
                            .items_end()
                            .gap(px(8.))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Textarea::new(&self.ask.input)
                                        .appearance(false)
                                        .disabled(off || unset)
                                        .aria_label("Ask about this workspace"),
                                ),
                            )
                            .child(send),
                    ),
            )
            .children(
                choice
                    .filter(|_| !off)
                    .map(|(model, effort)| self.ask_picks(&model, &effort, &p, cx)),
            );
        v_flex()
            .size_full()
            .overflow_hidden()
            .bg(surface)
            .text_color(p.text)
            .text_size(fs())
            .line_height(px(20.))
            .child(header)
            .child(log)
            .child(foot)
    }

    /// Closes the open menu when a mouse press lands outside it. The menu can't hear that itself:
    /// a disabled field stops the press before it gets there. This goes first in the window, so
    /// it hears every press before anything else does.
    pub(super) fn ask_press_watch(cx: &Context<Self>) -> impl IntoElement + use<> {
        let app = cx.weak_entity();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
                    if !phase.capture() {
                        return;
                    }
                    let _ = app.update(cx, |this, cx| {
                        let ask = &mut this.ask;
                        ask.pick_left = None;
                        if ask.pick.is_some() && !ask.pick_spot.get().contains(&e.position) {
                            ask.pick_left = ask.pick.take();
                            cx.notify();
                        }
                    });
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// The model and its effort, each a button with a menu above it.
    fn ask_picks(&self, model: &Offer, effort: &str, p: &Pal, cx: &mut Context<Self>) -> Div {
        let offers = self.ask_offers();
        let org = self.client.is_some();
        let hover: Hsla = p.sel_chrome;
        let text = p.text;
        let pick = |id: &'static str, name: &str, value: String, which: Pick| {
            let on = self.ask.pick == Some(which);
            reach(h_flex().id(id), format!("{name}: {value}. Change"))
                .debug_selector(move || id.to_string())
                .min_w_0()
                .h(px(24.))
                .px(px(6.))
                .gap(px(6.))
                .items_center()
                .rounded(px(6.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if on { p.text } else { p.dim })
                .when(on, |d| d.bg(hover))
                .hover(move |d| d.bg(hover).text_color(text))
                .child(div().min_w_0().truncate().child(value))
                .child(glyph("chevron-down", 12., p.dim))
                .on_click(cx.listener(move |this, e, _, cx| {
                    this.ask.toggle_pick(which, e);
                    cx.notify();
                }))
        };
        let row = |id: String, name: String, on: bool| {
            menu_key_item(SharedString::from(id.clone()), name.clone(), p)
                .debug_selector(move || id)
                .role(Role::MenuItemRadio)
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .child(
                    div()
                        .w(px(14.))
                        .flex_none()
                        .when(on, |d| d.child(glyph("check", 14., p.text))),
                )
                .child(div().flex_1().min_w_0().truncate().child(name))
        };
        let panel = |id: &'static str, width: f32, rows: Vec<AnyElement>| {
            deferred(
                menu_scroll(id, px(360.), p)
                    .bottom(px(24. + MENU_GAP))
                    .left_0()
                    .w(px(width))
                    .mark_spot(&self.ask.pick_spot)
                    .children(rows),
            )
        };
        let models = (self.ask.pick == Some(Pick::Model)).then(|| {
            let default = self.ask.info.as_ref().map(|i| i.default_model.clone());
            let mut rows: Vec<AnyElement> = vec![];
            if org {
                rows.push(
                    menu_label("", p)
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .items_center()
                                .child(glyph("lock", 12., p.mute))
                                .child("Provided by your organization"),
                        )
                        .into_any_element(),
                );
            }
            let mut group = "";
            for o in &offers {
                if !org && o.group != group {
                    if !group.is_empty() {
                        rows.push(menu_sep(p).into_any_element());
                    }
                    rows.push(menu_label(o.group.clone(), p).into_any_element());
                    group = &o.group;
                }
                let id = o.id.clone();
                rows.push(
                    row(format!("ask-model:{id}"), o.name.clone(), o.id == model.id)
                        .when(org && default.as_deref() == Some(id.as_str()), |d| {
                            d.child(div().text_size(px(12.)).text_color(p.mute).child("Default"))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let id = id.clone();
                            this.ask_choose(|c| c.model = id, cx)
                        }))
                        .into_any_element(),
                );
            }
            panel("ask-models", WIDTH - 24., rows)
        });
        let efforts = (self.ask.pick == Some(Pick::Effort)).then(|| {
            let mut rows = vec![menu_label("Higher is slower, costs more", p).into_any_element()];
            for e in &model.efforts {
                let id = e.clone();
                rows.push(
                    row(
                        format!("ask-effort:{e}"),
                        effort_name(e).to_string(),
                        e == effort,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = id.clone();
                        this.ask_choose(|c| c.effort = id, cx)
                    }))
                    .into_any_element(),
                );
            }
            panel("ask-efforts", 220., rows)
        });
        h_flex()
            .relative()
            .h(px(24.))
            .mt(px(6.))
            .gap(px(6.))
            .items_center()
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(p.mute)
            .child(if offers.len() > 1 {
                pick("ask-model", "Model", model.name.clone(), Pick::Model).into_any_element()
            } else {
                div()
                    .px(px(4.))
                    .min_w_0()
                    .truncate()
                    .child(model.name.clone())
                    .into_any_element()
            })
            .when(!effort.is_empty(), |d| {
                let text = format!("{} effort", effort_name(effort));
                d.child(pick("ask-effort", "Effort", text, Pick::Effort).flex_none())
            })
            .children(models)
            .children(efforts)
    }

    fn ask_unset(&self, p: &Pal, cx: &mut Context<Self>) -> Div {
        v_flex()
            .my_auto()
            .items_start()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Set up a provider first"),
            )
            .child(div().mb(px(8.)).text_color(p.dim).child(
                "This workspace is kept on your computer, so you choose who answers. \
                 Secret values are never sent.",
            ))
            .child(
                reach(
                    btn("ask-set-up", Btn::Primary, false, p),
                    "Set up providers",
                )
                .child("Set up providers")
                .on_click(cx.listener(|this, _, window, cx| this.open_ask_setup(window, cx))),
            )
    }

    fn ask_empty(&self, request: Option<&str>, p: &Pal, cx: &mut Context<Self>) -> Div {
        let first = match request {
            Some(name) if !name.is_empty() => format!("What does {name} do?"),
            _ => "What is in this workspace?".into(),
        };
        let (line, hover) = (p.line2, p.hover);
        let ideas = [
            first,
            "Which requests have no tests?".into(),
            "Add a request that lists users".into(),
        ];
        v_flex()
            .my_auto()
            .w_full()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Ask about this workspace"),
            )
            .child(div().mb(px(8.)).text_color(p.dim).child(
                "It reads your requests, environments and History. You approve every change \
                 before it happens. Secret values are never sent.",
            ))
            .children(ideas.into_iter().enumerate().map(|(i, text)| {
                reach(div().id(("ask-idea", i)), text.clone())
                    .w_full()
                    .px(px(12.))
                    .py(px(8.))
                    .border_1()
                    .border_color(line)
                    .rounded(px(8.))
                    .font_weight(FontWeight::MEDIUM)
                    .line_height(px(18.))
                    .hover(move |d| d.bg(hover))
                    .child(text.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ask.fill = Some(text.clone());
                        this.ask.focus_due = true;
                        cx.notify();
                    }))
            }))
    }

    #[allow(clippy::too_many_arguments)]
    fn ask_answer(
        &self,
        n: usize,
        a: &Answer,
        again: bool,
        on: bool,
        still: bool,
        p: &Pal,
        cx: &Context<Self>,
    ) -> AnyElement {
        let quiet = |text: &'static str| div().text_color(p.mute).child(text);
        v_flex()
            .flex_none()
            .w_full()
            .gap(px(8.))
            .when(!a.reads.is_empty(), |d| {
                d.child(self.ask_reads(n, a, p, cx))
            })
            .when(!a.text.is_empty(), |d| d.child(answer_text(n, &a.text, p)))
            .children(
                a.changes
                    .iter()
                    .enumerate()
                    .map(|(i, c)| self.ask_change_card((n, i), c, on, still, p, cx)),
            )
            .children(a.status.clone().map(|s| {
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .text_color(p.dim)
                    .child(style::spinner_arc("ask-working", p.dim, still))
                    .child(s)
            }))
            .when(a.cut, |d| {
                d.child(quiet("The answer reached its longest length."))
            })
            .when(a.stopped, |d| d.child(quiet("You stopped this answer.")))
            .children(a.error.as_ref().map(|(code, message)| {
                note(
                    p.err,
                    v_flex()
                        .items_start()
                        .gap(px(4.))
                        .child(message.clone())
                        .when(again && !is_final(code), |d| {
                            d.child(
                                link("ask-again", "Try again", p)
                                    .on_click(cx.listener(|this, _, _, cx| this.ask_again(cx))),
                            )
                        })
                        // On this computer the key is the person's own to put right.
                        .when(
                            self.client.is_none()
                                && matches!(
                                    code.as_str(),
                                    "key_refused" | "bad_address" | "no_model"
                                ),
                            |d| {
                                d.child(link("ask-fix", "Set up providers", p).on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.open_ask_setup(window, cx)
                                    }),
                                ))
                            },
                        ),
                )
            }))
            .into_any_element()
    }

    fn ask_reads(&self, n: usize, a: &Answer, p: &Pal, cx: &Context<Self>) -> Div {
        let items = if a.reads.len() == 1 { "item" } else { "items" };
        let label = format!("Read {} {items}", a.reads.len());
        let (open, text) = (a.reads_open, p.text);
        let mark = if open {
            "chevron-down"
        } else {
            "chevron-right"
        };
        v_flex()
            .items_start()
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(p.mute)
            .child(
                reach(h_flex().id(("ask-reads", n)), label.clone())
                    .aria_expanded(open)
                    .h(px(24.))
                    .gap(px(6.))
                    .items_center()
                    .rounded(px(6.))
                    .hover(move |d| d.text_color(text))
                    .child(glyph(mark, 12., p.mute))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(Item::Answer(a)) = this.ask.chat().items.get_mut(n) {
                            a.reads_open = !a.reads_open;
                        }
                        cx.notify();
                    })),
            )
            .when(open, |d| {
                d.children(a.reads.iter().map(|(method, label, detail)| {
                    h_flex()
                        .w_full()
                        .min_h(px(24.))
                        .pl(px(18.))
                        .gap(px(8.))
                        .items_center()
                        .text_color(p.dim)
                        .when(!method.is_empty(), |d| d.child(method_label(method, 10.)))
                        .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                        .child(div().flex_none().text_color(p.mute).child(detail.clone()))
                }))
            })
    }

    /// One proposed change: what it does, old and new, and its own Apply.
    fn ask_change_card(
        &self,
        at: (usize, usize),
        c: &Proposed,
        on: bool,
        still: bool,
        p: &Pal,
        cx: &Context<Self>,
    ) -> Div {
        let id = |what: &str| SharedString::from(format!("ask-{what}-{}-{}", at.0, at.1));
        let ch = &c.change;
        let gone = matches!(c.state, State::Cancelled);
        let applying = matches!(c.state, State::Applying);
        let buttons = |again: bool| {
            let fill: Hsla = rgb(tok().danger_fill).into();
            let apply = if again { "Try again" } else { "Apply" };
            let hint = match (applying, again) {
                (true, _) => "Applying".to_string(),
                (_, true) => String::new(),
                _ => ch.note.clone(),
            };
            h_flex()
                .px(px(14.))
                .pt(px(10.))
                .pb(px(12.))
                .gap(px(8.))
                .items_center()
                .border_t_1()
                .border_color(p.line)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(p.mute)
                        .child(hint),
                )
                .when(applying, |d| {
                    d.child(style::spinner_arc("ask-applying", p.dim, still))
                })
                .when(!applying, |d| {
                    d.child(
                        reach(btn(id("cancel"), Btn::Secondary, false, p), "Cancel")
                            .child("Cancel")
                            .on_click(cx.listener(move |this, _, _, cx| this.ask_cancel(at, cx))),
                    )
                    .child(
                        reach(btn(id("apply"), Btn::Primary, false, p), apply)
                            .debug_selector(|| "ask-apply".into())
                            .when(ch.danger, |b| b.bg(fill))
                            .child(apply)
                            .on_click(cx.listener(move |this, _, _, cx| this.ask_apply(at, cx))),
                    )
                })
        };
        let result = |color: Hsla, tint: bool, mark: &str, body: AnyElement| {
            h_flex()
                .items_start()
                .gap(px(8.))
                .px(px(14.))
                .py(px(10.))
                .border_t_1()
                .border_color(p.line)
                .when(tint, |d| {
                    d.bg(color.opacity(if is_dark() { 0.12 } else { 0.08 }))
                })
                .text_size(px(12.))
                .child(div().mt(px(2.)).child(glyph(mark, 14., color)))
                .child(div().flex_1().min_w_0().child(body))
        };
        let bold = |t: &'static str| div().font_weight(FontWeight::SEMIBOLD).child(t);
        let foot: AnyElement = match &c.state {
            State::Waiting | State::Applying => buttons(false).into_any_element(),
            State::Applied(a) => {
                let place = [
                    (&a.history_id, "Open History"),
                    (&a.request_id, "Open request"),
                    (&a.collection_id, "Open collection"),
                    (&a.environment_id, "Open environment"),
                ]
                .into_iter()
                .find(|(id, _)| !id.is_empty());
                let edited = a.history_id.is_empty()
                    && self
                        .editors
                        .iter()
                        .any(|e| e.id == a.request_id && e.is_dirty(cx));
                let show = a.clone();
                let ok = rgb(tok().ok_text).into();
                let body = v_flex()
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(px(4.))
                            .child(bold("Applied."))
                            .when(!a.summary.is_empty(), |d| d.child(a.summary.clone()))
                            .children(place.map(|(_, label)| {
                                link(id("show"), label, p).on_click(cx.listener(
                                    move |this, _, window, cx| this.ask_show(&show, window, cx),
                                ))
                            })),
                    )
                    .when(edited, |d| {
                        d.child(
                            "This request also has unsaved edits. Saving them replaces this change.",
                        )
                    });
                result(ok, true, "check", body.into_any_element()).into_any_element()
            }
            State::Cancelled => result(
                p.dim,
                false,
                "x",
                div()
                    .text_color(p.dim)
                    .child("Cancelled. Nothing changed.")
                    .into_any_element(),
            )
            .into_any_element(),
            State::Failed(NotDone::OutOfDate) => {
                let title = ch.title.clone();
                let body =
                    h_flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .child(bold("Not applied."))
                        .child("It was changed after this preview.")
                        .when(on, |d| {
                            d.child(link(id("preview"), "Make a new preview", p).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if this.ask.answering.is_none() {
                                        let q =
                                            format!("Make a new preview of this change: {title}");
                                        this.ask_question(q, cx);
                                    }
                                }),
                            ))
                        });
                result(p.warn, true, "circle-alert", body.into_any_element()).into_any_element()
            }
            State::Failed(NotDone::Unsure) => result(
                p.err,
                true,
                "circle-alert",
                "The connection was lost, so it may have been applied. Check before you ask for \
                 it again."
                    .into_any_element(),
            )
            .into_any_element(),
            State::Failed(NotDone::Refused { message, again }) => v_flex()
                .child(result(
                    p.err,
                    true,
                    "circle-alert",
                    v_flex()
                        .child(bold("Not applied."))
                        .child(message.clone())
                        .into_any_element(),
                ))
                .when(*again, |d| d.child(buttons(true)))
                .into_any_element(),
        };
        v_flex()
            .debug_selector(|| "ask-change".into())
            .w_full()
            .rounded(px(10.))
            .border_1()
            .border_color(p.line2)
            .overflow_hidden()
            .line_height(px(18.))
            .child(
                v_flex()
                    .px(px(14.))
                    .pt(px(12.))
                    .pb(px(10.))
                    .gap(px(4.))
                    .when(gone, |d| d.text_color(p.mute))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(px(20.))
                            .child(ch.title.clone()),
                    )
                    .child(
                        h_flex()
                            .gap(px(7.))
                            .items_center()
                            .text_size(px(12.))
                            .text_color(if gone { p.mute } else { p.dim })
                            .when(!ch.method.is_empty(), |d| {
                                d.child(method_label(&ch.method, 10.))
                            })
                            .child(div().min_w_0().child(ch.target.clone())),
                    ),
            )
            .when(!ch.rows.is_empty(), |d| {
                d.child(
                    v_flex()
                        .id(id("rows"))
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .px(px(14.))
                        .py(px(8.))
                        .border_t_1()
                        .border_color(p.line)
                        .children(ch.rows.iter().map(|r| change_row(r, p))),
                )
            })
            .child(foot)
    }
}

/// A field of the change: its name, the old value struck through, the new one under it.
fn change_row(r: &Row, p: &Pal) -> Div {
    h_flex()
        .flex_none()
        .items_start()
        .gap(px(10.))
        .py(px(4.))
        .text_size(px(12.))
        .line_height(px(18.))
        .child(
            div()
                .w(px(76.))
                .flex_none()
                .text_color(p.mute)
                .child(r.label.clone()),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .when(!r.old.is_empty(), |d| {
                    d.child(div().line_through().text_color(p.mute).child(r.old.clone()))
                })
                .when(!r.new.is_empty() || !r.method.is_empty(), |d| {
                    d.child(
                        h_flex()
                            .items_start()
                            .gap(px(6.))
                            .font_weight(FontWeight::MEDIUM)
                            .when(!r.method.is_empty(), |d| {
                                d.child(method_label(&r.method, 10.))
                            })
                            .child(div().flex_1().min_w_0().child(r.new.clone())),
                    )
                }),
        )
}

fn answer_text(n: usize, text: &str, p: &Pal) -> AnyElement {
    let code = HighlightStyle {
        color: Some(rgb(tok().syn_var).into()),
        background_color: Some(transparent_black()),
        ..Default::default()
    };
    let block = StyleRefinement::default()
        .bg(rgb(tok().raise))
        .text_size(px(12.));
    TextView::markdown(("ask-text", n), plain_markdown(text))
        .style(
            TextViewStyle::default()
                .paragraph_gap(rems(0.5))
                .inline_code(code)
                .code_block(block),
        )
        .selectable(true)
        .text_color(p.text)
        .into_any_element()
}

#[cfg(test)]
#[path = "ask_tests.rs"]
mod tests;
