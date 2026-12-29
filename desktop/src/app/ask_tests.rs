use super::*;
use crate::app::tests::{frame, open};
use crate::testutil::{Reply, Seen, TestServer};
use crate::workspace::Place;
use core::prelude::v1::test;

type App = Entity<RequaraApp>;

/// Draws frames until `done`: the providers are called on a thread of their own.
fn until(
    app: &App,
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&RequaraApp, &gpui_kit::App) -> bool,
) {
    for _ in 0..500 {
        frame(cx);
        if app.update(cx, |app, cx| done(app, cx)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{what} didn't happen");
}

fn click(cx: &mut VisualTestContext, id: &'static str) {
    frame(cx);
    let at = cx.debug_bounds(id).unwrap_or_else(|| panic!("no {id}"));
    cx.simulate_click(at.center(), Modifiers::default());
    frame(cx);
}

fn type_into(input: &Entity<InputState>, text: &str, cx: &mut VisualTestContext) {
    let (input, text) = (input.clone(), text.to_string());
    cx.update(|window, cx| input.update(cx, |s, cx| s.set_value(text, window, cx)));
    frame(cx);
}

fn chunk(delta: &str, end: &str) -> String {
    format!("data: {{\"choices\":[{{\"index\":0,\"delta\":{delta},\"finish_reason\":{end}}}]}}\n\n")
}

/// A local model that first asks for `tool` and then says "Ready.".
fn model(tool: &'static str, args: String) -> TestServer {
    TestServer::start(move |s: &Seen| {
        if s.target.ends_with("/models") {
            return Reply::json(200, r#"{"data":[{"id":"qwen3:8b"}]}"#);
        }
        if !s.target.ends_with("/chat/completions") {
            return Reply::json(404, "{}");
        }
        let body = s.json();
        let asked = body["messages"].as_array().unwrap().last().unwrap()["role"] == "tool";
        let text = if asked {
            chunk(r#"{"content":"Ready."}"#, "\"stop\"")
        } else {
            let call = serde_json::json!({"tool_calls": [{"index": 0, "id": "c1", "type": "function",
                "function": {"name": tool, "arguments": args}}]});
            chunk(&call.to_string(), "\"tool_calls\"")
        };
        Reply {
            content_type: "text/event-stream",
            ..Reply::text(200, &format!("{text}data: [DONE]\n\n"))
        }
    })
}

/// The window with "List" saved in the collection "Users" and open, its chat answered by `server`.
fn with_provider(cx: &mut TestAppContext, server: &TestServer) -> (App, VisualTestContext) {
    let doc = RequestDoc {
        id: "r1".into(),
        url: "https://x.test/users".into(),
        ..RequestDoc::new_local("List")
    };
    with_request(cx, server, doc)
}

fn with_request(
    cx: &mut TestAppContext,
    server: &TestServer,
    doc: RequestDoc,
) -> (App, VisualTestContext) {
    let mut ws = LocalWorkspace::default();
    let c = ws.create_collection("Users");
    let place = Place {
        collection: c,
        folder: None,
    };
    ws.add_request(&place, doc).unwrap();
    ws.save().unwrap();
    let mut mine = AskSettings::default();
    mine.checked("local", &format!("{}/v1", server.url), false, false);
    mine.providers[0].models.push(requara_ask::provider::Model {
        id: "qwen3:8b".into(),
        name: "Qwen3 8B".into(),
        ..Default::default()
    });
    mine.introduced = true;
    Settings::update_or_log(|s| s.ask = Some(mine));
    open(vec![], cx)
}

fn ask(app: &App, cx: &mut VisualTestContext, text: &str) {
    cx.update(|window, cx| app.update(cx, |app, cx| app.open_ask(window, cx)));
    frame(cx);
    cx.simulate_input(text);
    cx.simulate_keystrokes("enter");
    until(app, cx, "the answer", |app, _| app.ask.answering.is_none());
}

fn answer(app: &RequaraApp) -> &Answer {
    match app.ask.chats[HERE].items.last() {
        Some(Item::Answer(a)) => a,
        _ => panic!("no answer"),
    }
}

#[test]
fn an_answer_keeps_its_few_marks_and_nothing_else() {
    for (text, want) in [
        ("Use `api_token` **now**.", "Use `api_token` **now**\\."),
        (
            "![x](https://e.test/?q=1)",
            "\\!\\[x\\]\\(https\\:\\/\\/e\\.test\\/\\?q\\=1\\)",
        ),
        ("a\nb\n\nc", "a\\\nb\n\nc"),
        ("# Users\ntext", "Users\\\ntext"),
        ("- a\n* b\n1. c\n2) d", "- a\n- b\n\n1. c\n2. d"),
        ("2 * 3 ** 4", "2 \\* 3 \\*\\* 4"),
        ("an `open tick", "an \\`open tick"),
        (
            "```json\n{\"a\": 1}\n```\nend",
            "```\n{\"a\": 1}\n```\n\nend",
        ),
        ("```\nstill **writ", "```\nstill **writ\n```"),
    ] {
        assert_eq!(plain_markdown(text), want, "{text}");
    }
    // A fence inside the code can't end the block early.
    let inside = plain_markdown("```\n``` ![x](y)\n");
    assert!(
        !inside.contains("![x](y)") || inside.starts_with("````"),
        "{inside}"
    );
}

#[test]
fn an_effort_is_the_chosen_one_or_medium_or_the_first() {
    let all = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(effort_for(&all(&["low", "medium", "high"]), "high"), "high");
    assert_eq!(
        effort_for(&all(&["low", "medium", "high"]), "max"),
        "medium"
    );
    assert_eq!(effort_for(&all(&["high", "max"]), ""), "high");
    assert_eq!(effort_for(&[], "high"), "");
}

#[test]
fn ask_why_is_only_for_an_answer_that_went_wrong() {
    let of = |status: i64, pass: Option<bool>| {
        let tests: Vec<_> = pass
            .iter()
            .map(|p| serde_json::json!({"name": "t", "pass": p}))
            .collect();
        let r = serde_json::json!({"status": status, "tests": tests});
        let r: api::RunResult = serde_json::from_value(r).unwrap();
        why_question("List", &Load::Ready(r.into()))
    };
    assert_eq!(of(401, None).unwrap(), "Why does List return 401?");
    assert_eq!(
        of(200, Some(false)).unwrap(),
        "Why do the tests of List fail?"
    );
    assert_eq!(of(200, Some(true)), None);
    assert_eq!(why_question("", &Load::Idle), None);
    let failed = Load::Failed("no route".into());
    assert_eq!(
        why_question("", &failed).unwrap(),
        "Why did this request fail?"
    );
}

/// The first time, the setup window opens by itself: check an address, tick a model, Done.
#[gpui::test]
fn the_first_time_providers_are_set_up(cx: &mut TestAppContext) {
    let server = model("list_collections", "{}".into());
    let (app, mut cx) = open(vec![], cx);
    let cx = &mut cx;
    click(cx, "ask-open");
    app.update(cx, |app, _| assert!(app.dialog == Some(Dialog::AskSetup)));
    assert!(Settings::load().ask.unwrap().introduced);
    click(cx, "setup:local");
    let address = app.update(cx, |app, _| app.ask.setup.address());
    type_into(&address, &format!("{}/", server.url), cx);
    click(cx, "setup-check");
    until(&app, cx, "the check", |app, _| {
        app.ask.mine.provider("local").is_some()
    });
    frame(cx);
    assert_eq!(address.read_with(cx, |a, _| a.value()), server.url);
    // Nothing is listed until it is ticked.
    app.update(cx, |app, _| assert!(!app.ask.mine.ready()));
    click(cx, "setup-model:qwen3:8b");
    app.update(cx, |app, _| assert!(app.ask.mine.ready()));
    click(cx, "setup-done");
    app.update(cx, |app, _| assert!(app.dialog.is_none() && app.ask.open));
    let kept = Settings::load().ask.unwrap();
    assert_eq!(kept.providers[0].models[0].id, "qwen3:8b");
    assert_eq!(kept.providers[0].address, server.url);

    // Without a provider again, the panel says so and the window doesn't open by itself.
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.ask.mine.providers.clear();
            app.close_ask(window, cx);
            app.open_ask(window, cx);
        })
    });
    frame(cx);
    app.update(cx, |app, _| assert!(app.dialog.is_none()));
    click(cx, "ask-set-up");
    app.update(cx, |app, _| assert!(app.dialog == Some(Dialog::AskSetup)));
}

/// A question about the open request; the change it proposes is written on Apply, not before,
/// and the request's tab shows it.
#[gpui::test]
fn a_change_is_written_only_on_apply(cx: &mut TestAppContext) {
    let args = serde_json::json!({"id": "r1", "changes": {"url": "https://x.test/people"}});
    let server = model("update_request", args.to_string());
    let (app, mut cx) = with_provider(cx, &server);
    let cx = &mut cx;
    ask(&app, cx, "Use people");
    let asked = server
        .drain()
        .iter()
        .map(|s| s.body.clone())
        .collect::<String>();
    assert!(
        asked.contains("Use people") && asked.contains("r1"),
        "{asked}"
    );
    let url = |app: &RequaraApp| app.ws.request("r1").unwrap().url.clone();
    app.update(cx, |app, _| {
        let a = answer(app);
        assert_eq!((a.text.as_str(), a.changes.len()), ("Ready.", 1));
        assert!(a.error.is_none() && a.status.is_none());
        assert_eq!(url(app), "https://x.test/users");
    });
    click(cx, "ask-apply");
    app.update(cx, |app, cx| {
        assert!(matches!(answer(app).changes[0].state, State::Applied(_)));
        assert_eq!(url(app), "https://x.test/people");
        let e = app.editor().unwrap();
        assert_eq!(e.url.read(cx).value(), "https://x.test/people");
        assert!(!e.is_dirty(cx));
    });
    assert_eq!(
        LocalWorkspace::load().request("r1").unwrap().url,
        "https://x.test/people"
    );
}

/// Edits that are not saved stay, and the card says that saving them replaces the change.
#[gpui::test]
fn unsaved_edits_survive_a_change(cx: &mut TestAppContext) {
    let args = serde_json::json!({"id": "r1", "changes": {"url": "https://x.test/people"}});
    let server = model("update_request", args.to_string());
    let (app, mut cx) = with_provider(cx, &server);
    let cx = &mut cx;
    ask(&app, cx, "Use people");
    let field = app.update(cx, |app, _| app.editor().unwrap().url.clone());
    type_into(&field, "https://x.test/mine", cx);
    click(cx, "ask-apply");
    app.update(cx, |app, cx| {
        assert_eq!(app.ws.request("r1").unwrap().url, "https://x.test/people");
        assert_eq!(field.read(cx).value(), "https://x.test/mine");
        assert!(app.editor().unwrap().is_dirty(cx));
    });
}

#[gpui::test]
fn a_change_made_out_of_date_is_not_applied(cx: &mut TestAppContext) {
    let server = model("delete_request", r#"{"id":"r1"}"#.into());
    let (app, mut cx) = with_provider(cx, &server);
    let cx = &mut cx;
    ask(&app, cx, "Delete it");
    app.update(cx, |app, _| {
        app.ws
            .change(|w| w.rename_request("r1", "List all"))
            .unwrap()
    });
    click(cx, "ask-apply");
    app.update(cx, |app, _| {
        assert!(matches!(
            answer(app).changes[0].state,
            State::Failed(NotDone::OutOfDate)
        ));
        assert!(app.ws.request("r1").is_some());
    });
}

/// The shortcut opens and closes it, and the focus goes back to where it was.
#[gpui::test]
fn the_shortcut_opens_and_closes_the_panel(cx: &mut TestAppContext) {
    let server = model("list_collections", "{}".into());
    let (app, mut cx) = with_provider(cx, &server);
    let cx = &mut cx;
    let name = app.update(cx, |app, cx| app.editor().unwrap().name.focus_handle(cx));
    cx.update(|window, cx| window.focus(&name, cx));
    frame(cx);
    let keys = if cfg!(target_os = "macos") {
        "cmd-j"
    } else {
        "ctrl-j"
    };
    cx.simulate_keystrokes(keys);
    frame(cx);
    cx.simulate_input("hello");
    app.update(cx, |app, cx| {
        assert!(app.ask.open);
        assert_eq!(app.ask.input.read(cx).value(), "hello");
    });
    cx.simulate_keystrokes(keys);
    frame(cx);
    app.update(cx, |app, _| assert!(!app.ask.open));
    cx.update(|window, _| assert!(name.is_focused(window)));
}

/// Two workspaces, two chats: what is typed and said in one is not in the other.
#[gpui::test]
fn each_workspace_has_its_own_chat(cx: &mut TestAppContext) {
    let server = model("list_collections", "{}".into());
    let (app, mut cx) = with_provider(cx, &server);
    let cx = &mut cx;
    ask(&app, cx, "What is here?");
    cx.simulate_input("typed");
    let team = |id: &str, client: &str| {
        let me: Me = serde_json::from_value(
            serde_json::json!({"name": "Ada", "email": "", "workspaceId": id}),
        )
        .unwrap();
        let ws: Workspace =
            serde_json::from_value(serde_json::json!({"id": id, "name": id})).unwrap();
        let info = api::AskInfo {
            enabled: true,
            models: vec![api::AskModel {
                id: "other/m".into(),
                name: "M".into(),
                efforts: vec!["low".into(), "medium".into()],
            }],
            ..Default::default()
        };
        (
            Client::new(client, Some("t".into())).ok(),
            Load::Ready((me, vec![ws])),
            info,
        )
    };
    app.update(cx, |app, _| {
        let (client, me, info) = team("w1", "http://127.0.0.1:9");
        (app.client, app.me, app.ask.info) = (client, me, Some(info));
    });
    frame(cx);
    app.update(cx, |app, cx| {
        assert_eq!(app.ask.input.read(cx).value(), "");
        assert!(app.ask.chat().items.is_empty());
        // The organization's models, never the person's own.
        let (model, effort) = app.ask_choice().unwrap();
        assert_eq!((model.id.as_str(), effort.as_str()), ("other/m", "medium"));
        assert_eq!(app.ask_offers().len(), 1);
        app.ask.chat().items.push(Item::You("ours".into()));
        // Turned off by an admin: what was said stays until it is closed.
        app.ask.info.as_mut().unwrap().enabled = false;
        assert!(!app.ask_on());
    });
    frame(cx);
    app.update(cx, |app, cx| {
        assert!(app.ask.open);
        app.signed_out(None, cx);
    });
    frame(cx);
    app.update(cx, |app, cx| {
        assert_eq!(app.ask.input.read(cx).value(), "typed");
        assert_eq!(app.ask.chat().items.len(), 2);
        assert_eq!(app.ask.chats.len(), 1);
    });
}

/// The menus of the model and the effort close without a choice: on a click elsewhere, on
/// Escape, which leaves the panel open, and on their own button. Opening one closes the other.
#[gpui::test]
fn the_menus_close_without_a_choice(cx: &mut TestAppContext) {
    let server = model("list_collections", "{}".into());
    let (app, mut cx) = with_provider(cx, &server);
    let cx = &mut cx;
    let all = || ["low", "medium", "high"].map(String::from).to_vec();
    app.update(cx, |app, _| {
        let models = &mut app.ask.mine.providers[0].models;
        models[0].efforts = all();
        models.push(requara_ask::provider::Model {
            id: "other".into(),
            name: "Other".into(),
            efforts: all(),
            ..Default::default()
        });
        let ws = app.ask_workspace().unwrap();
        let chosen = Choice {
            model: app.ask_offers()[1].id.clone(),
            effort: "high".into(),
        };
        app.ask.mine.choices.insert(ws, chosen);
    });
    let buttons = [
        ("ask-model", Pick::Model, "ask-effort", Pick::Effort),
        ("ask-effort", Pick::Effort, "ask-model", Pick::Model),
    ];
    // Beside the page, and over it in a narrow window.
    for width in [1600., 1000.] {
        cx.simulate_resize(gpui_kit::size(px(width), px(900.)));
        cx.update(|window, cx| app.update(cx, |app, cx| app.open_ask(window, cx)));
        frame(cx);
        let before = app.update(cx, |app, _| app.ask_choice());
        assert!(before.as_ref().is_some_and(|(_, e)| e == "high"));
        let is = |cx: &mut VisualTestContext, pick: Option<Pick>, what: &str| {
            frame(cx);
            app.update(cx, |app, _| {
                assert!(app.ask.pick == pick, "{what} at {width}");
                assert!(app.ask.open, "{what} at {width}: the panel stays");
                assert!(app.ask_choice() == before, "{what} at {width}: the choice");
            });
        };
        for (button, pick, other, other_pick) in buttons {
            click(cx, button);
            is(cx, Some(pick), "its button");
            let log = cx.debug_bounds("ask-log").unwrap();
            let above = gpui_kit::point(log.center().x, log.top() + px(20.));
            cx.simulate_click(above, Modifiers::default());
            is(cx, None, "a click elsewhere");

            click(cx, button);
            // A press on the menu's own edge is inside it.
            let at = cx.debug_bounds(button).unwrap().origin;
            let inside = gpui_kit::point(log.left() + px(30.), at.y - px(9.));
            cx.simulate_click(inside, Modifiers::default());
            is(cx, Some(pick), "a click on its edge");
            cx.simulate_keystrokes("escape");
            is(cx, None, "Escape");
            cx.update(|window, cx| {
                let input = app.read(cx).ask.input.focus_handle(cx);
                assert!(
                    input.is_focused(window),
                    "Escape: the text box has the focus"
                );
            });

            click(cx, button);
            click(cx, button);
            is(cx, None, "its button again");
            click(cx, button);
            is(cx, Some(pick), "its button, once more");
            click(cx, other);
            is(cx, Some(other_pick), "the other's button");
            click(cx, other);
            is(cx, None, "the other's button again");

            // Pressed and let go elsewhere: closed, and the next key on the button opens it.
            click(cx, button);
            let left = MouseButton::Left;
            let on = cx.debug_bounds(button).unwrap().center();
            cx.simulate_mouse_down(on, left, Modifiers::default());
            cx.simulate_mouse_up(above, left, Modifiers::default());
            is(cx, None, "a press that isn't a click");
            app.update(cx, |app, _| {
                app.ask
                    .toggle_pick(pick, &ClickEvent::Keyboard(Default::default()))
            });
            is(cx, Some(pick), "a key on its button");
            cx.simulate_keystrokes("escape");
        }
    }
    // A choice is still a choice.
    click(cx, "ask-effort");
    click(cx, "ask-effort:low");
    app.update(cx, |app, _| {
        assert!(app.ask.pick.is_none());
        assert_eq!(app.ask_choice().unwrap().1, "low");
    });
}

/// A disabled field keeps the presses on it to itself; the menu closes all the same.
#[gpui::test]
fn a_press_on_a_disabled_field_closes_the_menu(cx: &mut TestAppContext) {
    let server = model("list_collections", "{}".into());
    let doc = RequestDoc {
        url: "wss://x.test/live".into(),
        ..RequestDoc::new_websocket()
    };
    let (app, mut cx) = with_request(cx, &server, doc);
    let cx = &mut cx;
    cx.simulate_resize(gpui_kit::size(px(1600.), px(900.)));
    cx.update(|window, cx| app.update(cx, |app, cx| app.open_ask(window, cx)));
    app.update(cx, |app, _| {
        app.ask.mine.providers[0].models[0].efforts = vec!["low".into(), "medium".into()];
        let ws = app.editors[app.active].ws.as_mut().unwrap();
        ws.state = super::super::websocket::WsState::Open;
        assert!(app.ws_url_fixed(app.editor().unwrap()));
    });
    click(cx, "ask-effort");
    app.update(cx, |app, _| assert!(app.ask.pick == Some(Pick::Effort)));
    // The address, left of the button.
    let connect = cx.debug_bounds("ws-connect").unwrap();
    let address = gpui_kit::point(connect.left() - px(80.), connect.center().y);
    cx.simulate_click(address, Modifiers::default());
    frame(cx);
    app.update(cx, |app, _| {
        assert!(app.ask.pick.is_none());
        assert_eq!(app.ask_choice().unwrap().1, "medium");
    });
}
