//! The web app's design system (server/web/src/ui/ui.css), for GPUI: the
//! same colours in dark and light, Geist and Geist Mono at the same sizes,
//! and the small pieces the web builds every screen from (rows, pill tabs,
//! buttons, keyboard hints, menus).

use gpui_kit::component::{ActiveTheme as _, Icon, Theme, ThemeMode, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub use gpui_kit::assets::IconName;

/// Body text, like the web's 13px.
pub const FS: Pixels = px(13.);
/// Secondary text: captions, counts, table headers.
pub const FS_SM: Pixels = px(12.);
/// The smallest text: method badges, versions.
pub const FS_XS: Pixels = px(11.);

pub const SANS: &str = "Geist";
pub const MONO: &str = "Geist Mono";

/// Fonts bundled with the app (SIL Open Font License, assets/fonts/OFL.txt).
pub fn load_fonts(cx: &mut App) {
    let fonts: Vec<std::borrow::Cow<'static, [u8]>> = vec![
        include_bytes!("../../assets/fonts/Geist-Regular.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/Geist-Medium.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/Geist-SemiBold.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/Geist-Bold.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/GeistMono-Regular.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/GeistMono-Medium.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/GeistMono-SemiBold.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/GeistMono-Bold.ttf")
            .as_slice()
            .into(),
    ];
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("couldn't load the bundled fonts: {e:#}");
    }
}

/// The web app's colour tokens (`--rq-*`).
#[derive(Clone, Copy)]
pub struct Pal {
    /// The window frame: top bar and sidebar.
    pub frame: Hsla,
    /// The inset panel pages sit on.
    pub canvas: Hsla,
    /// Fields, selected rows and tabs.
    pub raise: Hsla,
    pub hover: Hsla,
    pub popover: Hsla,
    pub line: Hsla,
    pub line2: Hsla,
    pub text: Hsla,
    pub dim: Hsla,
    pub mute: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_soft: Hsla,
    /// {{variables}}
    pub var: Hsla,
    pub ok: Hsla,
    pub warn: Hsla,
    pub err: Hsla,
}

fn hex(v: u32) -> Hsla {
    rgb(v).into()
}

impl Pal {
    pub fn dark() -> Self {
        Self {
            frame: hex(0x0b0b0c),
            canvas: hex(0x131315),
            raise: hex(0x1a1a1d),
            hover: hex(0x1e1e21),
            popover: hex(0x1c1c1f),
            line: hex(0x232326),
            line2: hex(0x2c2c30),
            text: hex(0xededef),
            dim: hex(0xa1a1a9),
            mute: hex(0x6b6b74),
            faint: hex(0x45454c),
            accent: hex(0x3d8bff),
            accent_hover: hex(0x5a9cff),
            accent_soft: hex(0x3d8bff).opacity(0.14),
            var: hex(0x9cc3ff),
            ok: hex(0x4ade80),
            warn: hex(0xe5a54b),
            err: hex(0xf07a7a),
        }
    }

    pub fn light() -> Self {
        Self {
            frame: hex(0xf3f3f5),
            canvas: hex(0xffffff),
            raise: hex(0xf4f4f6),
            hover: hex(0xececef),
            popover: hex(0xffffff),
            line: hex(0xe6e6ea),
            line2: hex(0xd9d9df),
            text: hex(0x18181b),
            dim: hex(0x52525b),
            mute: hex(0x8a8a93),
            faint: hex(0xb4b4bc),
            accent: hex(0x2a6fe0),
            accent_hover: hex(0x3b7ff0),
            accent_soft: hex(0x2a6fe0).opacity(0.1),
            var: hex(0x2a6fe0),
            ok: hex(0x16a34a),
            warn: hex(0xc27c12),
            err: hex(0xdc2626),
        }
    }
}

/// The palette for the current light/dark mode.
pub fn pal(cx: &App) -> Pal {
    if cx.theme().is_dark() {
        Pal::dark()
    } else {
        Pal::light()
    }
}

/// Dark, light or the system's setting, as in the web app's theme menu.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ThemePref {
    Dark,
    Light,
    System,
}

impl ThemePref {
    pub fn parse(s: Option<&str>) -> Self {
        match s {
            Some("light") => ThemePref::Light,
            Some("system") => ThemePref::System,
            // Dark by default, like the web app.
            _ => ThemePref::Dark,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            ThemePref::Dark => "dark",
            ThemePref::Light => "light",
            ThemePref::System => "system",
        }
    }
}

/// Switches light/dark for `pref`, then paints the component library with
/// the web app's colours, fonts and sizes.
pub fn apply_theme(pref: ThemePref, window: Option<&mut Window>, cx: &mut App) {
    match pref {
        ThemePref::Dark => Theme::change(ThemeMode::Dark, window, cx),
        ThemePref::Light => Theme::change(ThemeMode::Light, window, cx),
        ThemePref::System => Theme::sync_system_appearance(window, cx),
    }
    apply_brand(cx);
}

/// The component library's colours and type, set from the web app's tokens.
pub fn apply_brand(cx: &mut App) {
    let p = pal(cx);
    // `Theme::update` keeps the colours and the tokens buttons paint from in step.
    Theme::update(cx, |theme| {
        theme.font_family = SANS.into();
        theme.mono_font_family = MONO.into();
        // Also the rem size. The components draw their text at 0.875rem, so
        // this makes inputs, buttons and `text_sm` the web's 13px.
        theme.font_size = px(13. / 0.875);
        theme.mono_font_size = FS;
        theme.radius = px(7.);
        theme.radius_lg = px(10.);
        theme.shadow = true;

        let c = &mut theme.colors;
        c.background = p.canvas;
        c.foreground = p.text;
        c.border = p.line;
        c.input = p.line2;
        c.muted = p.raise;
        c.muted_foreground = p.mute;
        c.popover = p.popover;
        c.popover_foreground = p.text;
        c.accent = p.hover;
        c.accent_foreground = p.text;
        c.secondary = p.raise;
        c.secondary_hover = p.hover;
        c.secondary_active = p.hover;
        c.secondary_foreground = p.text;
        c.list = p.canvas;
        c.list_hover = p.hover;
        c.list_active = p.hover;
        c.list_active_border = p.line2;
        c.list_even = p.canvas;
        c.list_head = p.raise;
        c.table = p.canvas;
        c.table_head = p.raise;
        c.table_head_foreground = p.mute;
        c.table_hover = p.hover;
        c.table_active = p.hover;
        c.table_row_border = p.line;
        c.tab_bar = p.canvas;
        c.tab = p.canvas;
        c.tab_active = p.raise;
        c.tab_active_foreground = p.text;
        c.tab_foreground = p.mute;
        c.title_bar = p.frame;
        c.title_bar_border = p.line;
        c.sidebar = p.frame;
        c.sidebar_border = p.line;
        c.sidebar_foreground = p.dim;
        c.sidebar_accent = p.raise;
        c.sidebar_accent_foreground = p.text;
        c.sidebar_primary = p.accent;
        c.sidebar_primary_foreground = white();
        c.status_bar = p.frame;
        c.status_bar_border = p.line;
        c.window_border = p.line;
        c.scrollbar = transparent_black();
        c.scrollbar_thumb = p.line2;
        c.scrollbar_thumb_hover = p.faint;
        c.skeleton = p.raise;
        c.selection = p.accent.opacity(0.3);
        c.caret = p.text;
        c.ring = p.accent;
        c.link = p.var;
        c.link_hover = p.accent_hover;
        c.link_active = p.accent;
        c.switch = p.line2;
        c.switch_thumb = white();
        c.slider_bar = p.accent;
        c.slider_thumb = white();
        c.progress_bar = p.accent;
        c.drag_border = p.accent;
        c.drop_target = p.accent_soft;
        c.overlay = black().opacity(if theme.mode.is_dark() { 0.55 } else { 0.25 });

        c.primary = p.accent;
        c.primary_hover = p.accent_hover;
        c.primary_active = p.accent;
        c.primary_foreground = white();
        c.button_primary = p.accent;
        c.button_primary_hover = p.accent_hover;
        c.button_primary_active = p.accent;
        c.button_primary_foreground = white();
        c.button = transparent_black();
        c.button_hover = p.hover;
        c.button_active = p.hover;
        c.button_foreground = p.text;

        c.danger = p.err;
        c.danger_hover = p.err.opacity(0.85);
        c.danger_active = p.err;
        c.button_danger = p.err;
        c.button_danger_hover = p.err.opacity(0.85);
        c.button_danger_active = p.err;
        c.success = p.ok;
        c.success_hover = p.ok;
        c.success_active = p.ok;
        c.warning = p.warn;
        c.warning_hover = p.warn;
        c.warning_active = p.warn;
        c.info = p.accent;
    });
}

/// True when the component library's colours are still the web app's
/// (it re-applies its own theme on the first frame and on system changes).
pub fn brand_applied(cx: &App) -> bool {
    let p = pal(cx);
    cx.theme().primary == p.accent && cx.theme().background == p.canvas
}

// ----- small pieces -----

/// A Lucide icon at the web's 15px, in `color`.
pub fn icon(name: IconName, size: f32, color: Hsla) -> Icon {
    Icon::new(name).size(px(size)).text_color(color)
}

/// A keyboard hint, like the web's `.rq-kbd`.
pub fn kbd(text: &str, p: &Pal) -> Div {
    div()
        .flex_none()
        .px(px(5.))
        .py(px(1.))
        .rounded(px(4.))
        .border_1()
        .border_color(p.line2)
        .text_size(px(10.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.mute)
        .child(text.to_string())
}

/// A sidebar row (`.rq-row`): 30px, rounded, dim until hovered or selected.
pub fn row(id: impl Into<ElementId>, selected: bool, p: &Pal) -> Stateful<Div> {
    let hover = p.hover;
    h_flex()
        .id(id)
        .flex_none()
        .h(px(30.))
        .px(px(10.))
        .gap(px(10.))
        .rounded(px(7.))
        .text_size(FS)
        .text_color(if selected { p.text } else { p.dim })
        .when(selected, |d| d.bg(p.raise))
        .when(!selected, |d| d.hover(move |d| d.bg(hover)))
}

/// A pill tab (`.rq-tab`): soft background when selected, no underline.
pub fn pill_tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    count: Option<String>,
    selected: bool,
    p: &Pal,
) -> Stateful<Div> {
    let dim = p.dim;
    h_flex()
        .id(id)
        .flex_none()
        .h(px(26.))
        .px(px(9.))
        .gap(px(6.))
        .rounded(px(6.))
        .text_size(FS)
        .text_color(if selected { p.text } else { p.mute })
        .when(selected, |d| d.bg(p.raise))
        .when(!selected, |d| d.hover(move |d| d.text_color(dim)))
        .child(label.into())
        .children(count.map(|c| div().text_size(FS_XS).text_color(p.mute).child(c)))
}

/// Button variants from the web kit (`.rq-btn`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    Primary,
    Secondary,
    Ghost,
}

/// A web-style button: 28px (36px when `large`), 13px medium text.
pub fn btn(id: impl Into<ElementId>, kind: Btn, large: bool, p: &Pal) -> Stateful<Div> {
    let (bg, hover_bg, fg) = match kind {
        Btn::Primary => (p.accent, p.accent_hover, white()),
        Btn::Secondary => (transparent_black(), p.hover, p.text),
        Btn::Ghost => (transparent_black(), p.hover, p.dim),
    };
    let text = p.text;
    h_flex()
        .id(id)
        .flex_none()
        .justify_center()
        .h(px(if large { 36. } else { 28. }))
        .px(px(if large { 16. } else { 11. }))
        .gap(px(6.))
        .rounded(px(if large { 8. } else { 7. }))
        .border_1()
        .border_color(if kind == Btn::Secondary {
            p.line2
        } else {
            transparent_black()
        })
        .bg(bg)
        .text_size(FS)
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .hover(move |d| {
            let d = d.bg(hover_bg);
            if kind == Btn::Ghost {
                d.text_color(text)
            } else {
                d
            }
        })
}

/// A square icon-only ghost button.
pub fn icon_btn(id: impl Into<ElementId>, name: IconName, size: f32, p: &Pal) -> Stateful<Div> {
    let (hover, text) = (p.hover, p.text);
    h_flex()
        .id(id)
        .flex_none()
        .justify_center()
        .size(px(size))
        .rounded(px(6.))
        .text_color(p.mute)
        .hover(move |d| d.bg(hover).text_color(text))
        .child(Icon::new(name).size(px(15.)))
}

/// A dropdown panel (`.rq-menu`); position it with `.top()`/`.left()`/`.right_0()`.
pub fn menu(p: &Pal) -> Div {
    gpui_kit::component::v_flex()
        .absolute()
        .min_w(px(190.))
        .p(px(4.))
        .rounded(px(9.))
        .border_1()
        .border_color(p.line2)
        .bg(p.popover)
        .shadow_lg()
        .text_size(FS)
        .text_color(p.text)
        .occlude()
}

/// A menu row (`.rq-menu-item`).
pub fn menu_item(id: impl Into<ElementId>, p: &Pal) -> Stateful<Div> {
    let hover = p.hover;
    h_flex()
        .id(id)
        .h(px(30.))
        .px(px(8.))
        .gap(px(8.))
        .rounded(px(6.))
        .hover(move |d| d.bg(hover))
}

/// A menu's small grey heading (`.rq-menu-label`).
pub fn menu_label(text: impl Into<SharedString>, p: &Pal) -> Div {
    div()
        .pt(px(6.))
        .pb(px(3.))
        .px(px(8.))
        .text_size(px(11.5))
        .text_color(p.mute)
        .child(text.into())
}

pub fn menu_sep(p: &Pal) -> Div {
    div().h(px(1.)).my(px(4.)).mx(px(2.)).bg(p.line)
}

/// A centred dialog over a dimmed window (`.rq-dialog`).
pub fn dialog(width: f32, p: &Pal) -> Div {
    gpui_kit::component::v_flex()
        .w(px(width))
        .max_h(relative(0.76))
        .p(px(18.))
        .pt(px(16.))
        .gap(px(12.))
        .rounded(px(12.))
        .border_1()
        .border_color(p.line2)
        .bg(p.popover)
        .shadow_lg()
        .text_size(FS)
        .text_color(p.text)
        .occlude()
}

/// The full-window layer a dialog sits on; clicking outside it calls `on_close`.
pub fn overlay(id: impl Into<ElementId>, top: f32, p: &Pal) -> Stateful<Div> {
    let _ = p;
    gpui_kit::component::v_flex()
        .id(id)
        .absolute()
        .inset_0()
        .items_center()
        .pt(px(top))
        .bg(black().opacity(0.55))
        .occlude()
}

/// A dialog title row with a close button.
pub fn dialog_title(title: impl Into<SharedString>, p: &Pal) -> Div {
    h_flex()
        .justify_between()
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
        .text_color(p.text)
}

/// Method colours from the web app (`methodColor` in server/web/src/lib.ts).
pub fn method_color(method: &str) -> Hsla {
    match method {
        "GET" => hex(0x389E0D),
        "POST" => hex(0xD46B08),
        "PUT" => hex(0x0958D9),
        "PATCH" => hex(0x531DAB),
        "DELETE" => hex(0xCF1322),
        _ => hex(0x8C8C8C),
    }
}

pub fn short_method(method: &str) -> &str {
    match method {
        "DELETE" => "DEL",
        "OPTIONS" => "OPT",
        m => m,
    }
}

/// The method in the collections tree and tabs: 10.5px mono, coloured.
pub fn method_badge(method: &str, width: f32) -> Div {
    div()
        .when(width > 0., |d| d.w(px(width)))
        .flex_none()
        .text_size(px(10.5))
        .font_family(MONO)
        .font_weight(FontWeight::MEDIUM)
        .text_color(method_color(method))
        .child(short_method(method).to_string())
}

/// Response status like the web's `Status`: a dot and the code, coloured.
pub fn status_color(status: i64, p: &Pal) -> Hsla {
    match status {
        0 => p.err,
        s if s < 300 => p.ok,
        s if s < 400 => p.dim,
        s if s < 500 => p.warn,
        _ => p.err,
    }
}

pub fn status_label(status: i64, text: &str, p: &Pal) -> Div {
    let color = status_color(status, p);
    h_flex()
        .gap(px(6.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(div().size(px(7.)).rounded_full().bg(color))
        .child(if status == 0 {
            "Error".to_string()
        } else {
            format!("{status} {text}").trim().to_string()
        })
}
