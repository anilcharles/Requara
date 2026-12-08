//! "Requara is already open": what a second copy of the app shows before it
//! quits. Only one copy runs at a time (`backup::claim` in `main`), so a
//! return to stable in one never has another reading or writing the data.

use gpui_kit::component::v_flex;
use gpui_kit::*;

use super::style::px;
use super::style::*;

pub const TITLE: &str = "Requara is already open";
pub const BODY: &str = "Switch to the Requara window that's open. Only one copy runs at a time.";

pub struct AlreadyOpen {
    ok: FocusHandle,
}

impl AlreadyOpen {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let ok = cx.focus_handle();
        ok.focus(window, cx);
        Self { ok }
    }
}

impl Render for AlreadyOpen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let ok = focus_ring(
            btn("already-open-ok", Btn::Primary, false, &p)
                .rounded(px(8.))
                .font_weight(FontWeight::SEMIBOLD)
                .role(Role::Button)
                .aria_label("OK")
                .child("OK"),
            &self.ok,
            p.popover,
        )
        .on_click(|_, _, cx| cx.quit());
        v_flex()
            .id("already-open")
            .role(Role::AlertDialog)
            .aria_label(TITLE)
            .size_full()
            .bg(p.popover)
            .px(px(24.))
            .py(px(20.))
            .gap(px(10.))
            .font_family(SANS)
            .on_key_down(|e: &KeyDownEvent, _, cx| {
                if matches!(e.keystroke.key.as_str(), "enter" | "escape" | "space") {
                    cx.quit();
                }
            })
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text)
                    .child(TITLE),
            )
            .child(div().text_size(fs()).text_color(p.dim).child(BODY))
            .child(
                gpui_kit::component::h_flex()
                    .mt_auto()
                    .justify_end()
                    .child(ok),
            )
    }
}

/// Opens the message in a small window of its own; OK, Enter, Esc or
/// closing it quits.
pub fn open(cx: &mut App) -> Option<AnyWindowHandle> {
    cx.on_window_closed(|cx, _| cx.quit()).detach();
    let bounds = Bounds::centered(None, size(px(420.), px(150.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        is_resizable: false,
        titlebar: Some(TitlebarOptions {
            title: Some("Requara".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let (handle, _) = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| AlreadyOpen::new(window, cx))
    })
    .ok()?;
    cx.activate(true);
    Some(handle)
}
