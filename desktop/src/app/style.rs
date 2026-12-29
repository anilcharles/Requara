//! The web app's design system (server/web/src/ui/ui.css), for GPUI: the
//! same colours in dark and light, Plus Jakarta Sans and JetBrains Mono at
//! the same sizes, and the small pieces the web builds every screen from
//! (rows, pill tabs, buttons, keyboard hints, menus).

use gpui_kit::component::{ActiveTheme as _, Icon, Theme, ThemeMode, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::tokens::{self, Tokens};

pub use gpui_kit::assets::IconName;

/// A setting every helper reads without a context: one for the app, and one
/// per thread in tests, so a test that zooms or turns the theme light can't
/// change the layout of another test running at the same time.
#[cfg(not(test))]
macro_rules! app_global {
    ($name:ident: $atomic:ty = $init:expr) => {
        static $name: $atomic = <$atomic>::new($init);
    };
}
#[cfg(test)]
macro_rules! app_global {
    ($name:ident: $atomic:ty = $init:expr) => {
        thread_local! {
            static $name: $atomic = const { <$atomic>::new($init) };
        }
    };
}
#[cfg(not(test))]
macro_rules! with_global {
    ($name:ident, |$v:ident| $body:expr) => {{
        let $v = &$name;
        $body
    }};
}
#[cfg(test)]
macro_rules! with_global {
    ($name:ident, |$v:ident| $body:expr) => {
        $name.with(|$v| $body)
    };
}

// UI zoom, in percent (80..=150). Every `px` in the app goes through it, so
// Cmd+= / Cmd+- / Cmd+0 scale the whole interface like zooming a web page.
app_global!(ZOOM: std::sync::atomic::AtomicU32 = 100);

pub const ZOOM_MIN: u32 = 80;
pub const ZOOM_MAX: u32 = 150;

pub fn zoom() -> f32 {
    zoom_percent() as f32 / 100.
}

pub fn zoom_percent() -> u32 {
    with_global!(ZOOM, |z| z.load(std::sync::atomic::Ordering::Relaxed))
}

/// Sets the zoom (clamped, snapped to 10% steps); returns the value used.
pub fn set_zoom_percent(v: u32) -> u32 {
    let v = (v.clamp(ZOOM_MIN, ZOOM_MAX) + 5) / 10 * 10;
    with_global!(ZOOM, |z| z.store(v, std::sync::atomic::Ordering::Relaxed));
    v
}

/// A length in design pixels, scaled by the UI zoom.
pub fn px(v: f32) -> Pixels {
    gpui_kit::px(v * zoom())
}

/// Body text, like the web's 13px.
pub fn fs() -> Pixels {
    px(13.)
}
/// Secondary text: captions, counts, table headers.
pub fn fs_sm() -> Pixels {
    px(12.)
}
/// The smallest text: method badges, versions.
pub fn fs_xs() -> Pixels {
    px(11.)
}

pub const SANS: &str = "Plus Jakarta Sans";
pub const MONO: &str = "JetBrains Mono";

/// Fonts bundled with the app (SIL Open Font License, assets/fonts/OFL.txt).
pub fn load_fonts(cx: &mut App) {
    let fonts: Vec<std::borrow::Cow<'static, [u8]>> = vec![
        include_bytes!("../../assets/fonts/PlusJakartaSans-Regular.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/PlusJakartaSans-Medium.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/PlusJakartaSans-SemiBold.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/PlusJakartaSans-Bold.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/PlusJakartaSans-ExtraBold.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/JetBrainsMono-Medium.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/JetBrainsMono-SemiBold.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/JetBrainsMono-Bold.ttf")
            .as_slice()
            .into(),
    ];
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("couldn't load the bundled fonts: {e:#}");
    }
}

/// The request-screen tokens for the current theme, resolved to colours
/// (`tokens.rs` holds the values; the web app's `tokens.css` matches them).
#[derive(Clone, Copy)]
pub struct Pal {
    /// The window frame: top bar and sidebar (`--rq-frame`).
    pub frame: Hsla,
    /// The inset panel pages sit on (`--rq-canvas`).
    pub canvas: Hsla,
    /// Fields and inputs on the canvas (`--rq-raise`).
    pub raise: Hsla,
    /// Solid hover on the canvas (`--rq-hover`).
    pub hover: Hsla,
    pub popover: Hsla,
    /// Decorative dividers (`--rq-line`).
    pub line: Hsla,
    /// Card and popover edges (`--rq-line2`).
    pub line2: Hsla,
    /// Boundaries that must reach 3:1 (URL bar, inputs, checkboxes).
    pub control_line: Hsla,
    /// Selected pill and sidebar row on the frame (`--rq-sel-chrome`).
    pub sel_chrome: Hsla,
    /// Hover on the frame (`--rq-state-hover`).
    pub state_hover: Hsla,
    pub text: Hsla,
    /// Unselected labels, prose (`--rq-dim`).
    pub dim: Hsla,
    /// Unselected sidebar rows and the section label (`--rq-nav`).
    pub nav: Hsla,
    /// Meta, counts, section labels (`--rq-text-muted`).
    pub mute: Hsla,
    /// Scrollbar hover and similar faint marks.
    pub faint: Hsla,
    /// Primary fill (`--rq-accent`).
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_press: Hsla,
    /// Label and icon on the accent fill (`--rq-on-accent`).
    pub on_accent: Hsla,
    /// Accent-coloured text and links (`--rq-accent-text`, also `--rq-var`).
    pub accent_text: Hsla,
    /// The neutral avatar fill (`--rq-select`).
    pub select: Hsla,
    /// The translucent accent tint behind accent text and on drop zones
    /// (`--rq-accent-soft`).
    pub accent_soft: Hsla,
    pub var: Hsla,
    pub ok: Hsla,
    pub warn: Hsla,
    pub err: Hsla,
    /// The design's subtle line, the URL field fill, line numbers, punctuation.
    pub hairline: Hsla,
    /// The selected sidebar row's ring: the web draws it outside the row, over the frame.
    pub sel_ring: Hsla,
    pub field: Hsla,
    /// Selected sub-tab fill (`--sel`).
    pub sel: Hsla,
    pub lnum: Hsla,
    pub punct: Hsla,
}

// Set by `apply_brand`, so helpers without a context can pick the theme's tokens.
app_global!(DARK_MODE: std::sync::atomic::AtomicBool = true);

/// The raw tokens of the current theme.
/// Whether the app is in dark mode (the flag `tok()` reads).
pub fn is_dark() -> bool {
    with_global!(DARK_MODE, |d| d.load(std::sync::atomic::Ordering::Relaxed))
}

pub fn tok() -> &'static Tokens {
    if is_dark() {
        &tokens::DARK
    } else {
        &tokens::LIGHT
    }
}

impl Pal {
    fn from_tokens(t: &Tokens) -> Self {
        let c = |v: u32| -> Hsla { rgb(v).into() };
        let dark = std::ptr::eq(t, &tokens::DARK);
        Self {
            frame: c(t.frame),
            canvas: c(t.canvas),
            raise: c(t.raise),
            hover: c(t.hover),
            popover: c(t.popover),
            line: c(t.line),
            line2: c(t.line2),
            control_line: c(t.control_line),
            sel_chrome: tokens::sel_chrome(dark),
            state_hover: tokens::state_hover(dark),
            text: c(t.text),
            dim: c(t.dim),
            nav: c(t.nav),
            mute: c(t.text_muted),
            faint: c(t.control_line),
            accent: c(t.accent),
            accent_hover: c(t.accent_hover),
            accent_press: c(t.accent_press),
            on_accent: c(t.on_accent),
            accent_text: c(t.accent_text),
            select: c(t.select),
            accent_soft: tokens::accent_soft(dark),
            var: c(t.syn_var),
            ok: c(t.ok),
            warn: c(t.warn),
            err: c(t.err),
            hairline: tokens::hairline(dark),
            sel_ring: if dark {
                c(t.frame).blend(white().opacity(0.06))
            } else {
                c(t.line2)
            },
            field: tokens::field(dark),
            sel: tokens::sel(dark),
            lnum: tokens::lnum(dark),
            punct: c(t.syn_punct),
        }
    }

    pub fn dark() -> Self {
        Self::from_tokens(&tokens::DARK)
    }

    pub fn light() -> Self {
        Self::from_tokens(&tokens::LIGHT)
    }

    /// The palette of the theme `apply_brand` last set, for helpers without a context.
    pub fn current() -> Self {
        Self::from_tokens(tok())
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

/// A focused text field takes the web's focus look (#1047): its border turns `--rq-text`, with no
/// accent ring or glow (`.rq-input:focus`, `.rq-textarea:focus`, `.rq-affix:focus-within`).
/// gpui-component draws that border in `theme.ring`, which also draws the buttons' and
/// checkboxes' focus ring (`--rq-focus` on the web). Only one element has the focus, so the
/// ring follows it: the text colour with no glow while a text field (see [`register_field`])
/// has it, the brand focus ring otherwise. Called at the top of each frame.
pub fn sync_focus_ring(window: &Window, cx: &mut App) {
    let focused = window.focused(cx);
    let in_field = focused.is_some_and(|f| {
        FIELDS.with(|fields| {
            let mut fields = fields.borrow_mut();
            fields.retain(|w| w.upgrade().is_some());
            fields.iter().any(|w| w.upgrade().as_ref() == Some(&f))
        })
    });
    let p = pal(cx);
    let (ring, glow) = if in_field {
        (p.text, false)
    } else {
        (p.accent, true)
    };
    let theme = cx.theme();
    if theme.ring != ring || theme.focus_ring != glow {
        Theme::update(cx, |t| {
            t.colors.ring = ring;
            t.focus_ring = glow;
        });
    }
}

thread_local! {
    /// The focus handles of the app's text fields, for [`sync_focus_ring`].
    static FIELDS: std::cell::RefCell<Vec<WeakFocusHandle>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Marks a text field (an `InputState` or `TextareaState`) as one, for [`sync_focus_ring`].
pub fn register_field(handle: &FocusHandle) {
    FIELDS.with(|f| f.borrow_mut().push(handle.downgrade()));
}

/// The component library's colours and type, set from the web app's tokens.
pub fn apply_brand(cx: &mut App) {
    let p = pal(cx);
    let dark = cx.theme().is_dark();
    with_global!(DARK_MODE, |d| d
        .store(dark, std::sync::atomic::Ordering::Relaxed));
    // `Theme::update` keeps the colours and the tokens buttons paint from in step.
    Theme::update(cx, |theme| {
        theme.font_family = SANS.into();
        theme.mono_font_family = MONO.into();
        // Also the rem size. The components draw their text at 0.875rem, so
        // this makes inputs, buttons and `text_sm` the web's 13px.
        theme.font_size = px(13. / 0.875);
        theme.mono_font_size = fs();
        theme.radius = px(tokens::radius::MD);
        theme.radius_lg = px(tokens::radius::LG);
        theme.shadow = true;
        // Scrolling panes show their scrollbar while scrolled and fade it out
        // after, like the web's overlay scrollbars on macOS. A screenshot run
        // can keep it shown, to capture it in a still image.
        #[cfg(feature = "screenshot")]
        if std::env::var("REQUARA_SHOT_SCROLLBARS").as_deref() == Ok("always") {
            theme.scrollbar_mode = gpui_kit::component::scroll::ScrollbarMode::Always;
        }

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
        c.primary_foreground = p.on_accent;
        c.button_primary = p.accent;
        c.button_primary_hover = p.accent_hover;
        c.button_primary_active = p.accent_press;
        c.button_primary_foreground = p.on_accent;
        c.button = transparent_black();
        c.button_hover = p.hover;
        c.button_active = p.hover;
        c.button_foreground = p.text;

        c.danger = p.err;
        c.danger_hover = p.err.opacity(0.85);
        c.danger_active = p.err;
        // White on the fill reaches 6.47:1 in both themes; on the dark `err` it was 2.77:1.
        let danger: Hsla = rgb(tok().danger_fill).into();
        c.button_danger = danger;
        c.button_danger_hover = danger.opacity(0.85);
        c.button_danger_active = danger;
        c.danger_foreground = p.on_accent;
        c.button_danger_foreground = p.on_accent;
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

/// The local workspace's laptop (Lucide "laptop", from the kit's assets; it
/// isn't in `IconName`): 14px, muted.
pub fn laptop_icon(p: &Pal) -> Icon {
    Icon::default()
        .path("icons/laptop.svg")
        .flex_none()
        .size(px(14.))
        .text_color(p.mute)
}

/// A coloured tag, like the web's `<Tag color=…>` (`.rq-tag`): 20 high,
/// 12px medium text in `color` on the same colour at 13%.
pub fn tag(text: &str, color: Hsla) -> Div {
    h_flex()
        .flex_none()
        .h(px(20.))
        .px(px(7.))
        .rounded(px(5.))
        .bg(color.opacity(0.13))
        .text_size(fs_sm())
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(text.to_string())
}

/// The web's default `<Tag>`: dim text on the raise fill.
pub fn tag_plain(text: &str, p: &Pal) -> Div {
    tag(text, p.dim).bg(p.raise)
}

/// A warning note with its icon, like the web's `<Alert type="warning"
/// showIcon>` (`.rq-alert`): warn at 9% with a 1px edge of warn at 24%.
pub fn alert_warning(text: &str, p: &Pal) -> Div {
    h_flex()
        .items_start()
        .gap(px(10.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(p.warn.opacity(0.24))
        .bg(p.warn.opacity(0.09))
        .text_size(fs())
        .line_height(relative(1.5))
        .child(
            div()
                .flex_none()
                .mt(px(1.))
                .child(icon(IconName::TriangleAlert, 15., p.warn)),
        )
        .child(div().flex_1().min_w_0().child(text.to_string()))
}

/// The couldn't-load state of a list, in place of the list (planner, #975 and #977): the web's
/// `<Alert type="error" showIcon message="Couldn't load …" description={reason}
/// action={<Button size="small">Try again</Button>}>`. Error tint at 9% with a 24% edge, the
/// title in 500, the server's reason in dim under it, and the small Try again button.
pub fn load_error(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    reason: impl Into<SharedString>,
    p: &Pal,
    retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    let reason: SharedString = reason.into();
    let selector = id.to_string();
    h_flex()
        .id(id.clone())
        .debug_selector(move || selector.clone())
        .role(Role::Alert)
        .flex_none()
        .items_start()
        .gap(px(10.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(p.err.opacity(0.24))
        .bg(p.err.opacity(0.09))
        .text_size(fs())
        .line_height(relative(1.5))
        .text_color(p.text)
        .child(
            div()
                .flex_none()
                .mt(px(1.))
                .child(icon(IconName::CircleX, 15., p.err)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().font_weight(FontWeight::MEDIUM).child(title.into()))
                .when(!reason.is_empty(), |d| {
                    d.child(div().mt(px(3.)).text_color(p.dim).child(reason))
                }),
        )
        .child(
            btn(
                SharedString::from(format!("{id}-retry")),
                Btn::Secondary,
                false,
                p,
            )
            .h(px(24.))
            .px(px(8.))
            .rounded(px(6.))
            .text_size(px(12.))
            .child("Try again")
            .on_click(retry),
        )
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
        .text_size(fs())
        .text_color(if selected { p.text } else { p.dim })
        // Design: white with a hairline ring in light, white at 9% in dark.
        .border_1()
        .border_color(if selected {
            p.sel_ring
        } else {
            transparent_black()
        })
        .when(selected, |d| {
            d.bg(p.sel_chrome)
                .text_color(p.text)
                .font_weight(FontWeight::BOLD)
        })
        .when(!selected, |d| d.hover(move |d| d.bg(hover)))
}

/// The selected row's ring and, in light, the web's soft drop (ui.css:573 and 594).
/// The ring is a 1px box shadow outside the row, so the row keeps its size. GPUI also
/// paints a shadow under the box, so callers make the fill opaque (see the nav and tree rows).
/// Dark has no drop. Tuned on screen against the live web (#345, #965); change it here only.
pub fn sel_shadows(p: &Pal, dark: bool) -> Vec<BoxShadow> {
    let mut shadows = vec![BoxShadow {
        color: p.sel_ring,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(1.),
        inset: false,
    }];
    if !dark {
        shadows.push(BoxShadow {
            color: gpui::black().opacity(0.04),
            offset: point(px(0.), px(3.)),
            blur_radius: px(2.),
            spread_radius: px(-2.),
            inset: false,
        });
    }
    shadows
}

/// A pill tab (decision 8.2): 32 high, radius 8. Selected is a fill, a 1px ring
/// and weight 600, never colour alone; unselected is dim with a frame hover.
pub fn pill_tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    count: Option<String>,
    selected: bool,
    p: &Pal,
) -> Stateful<Div> {
    let hover = p.state_hover;
    h_flex()
        .id(id)
        .flex_none()
        .h(px(32.))
        .px(px(12.))
        .gap(px(7.))
        .rounded(px(8.))
        .border_1()
        .border_color(if selected {
            p.control_line
        } else {
            transparent_black()
        })
        .text_size(fs())
        .font_weight(if selected {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if selected { p.text } else { p.dim })
        .when(selected, |d| d.bg(p.sel))
        .when(!selected, |d| d.hover(move |d| d.bg(hover)))
        .child(label.into())
        .children(count.map(|c| {
            div()
                .text_size(fs_xs())
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.mute)
                .child(c)
        }))
}

/// The web's `Segmented` box (`.rq-segmented`): padding 2, radius 8, the
/// raise fill and a 1 px `--rq-line` edge. Its pills are [`seg_tab`]s.
pub fn seg_group(p: &Pal) -> Div {
    h_flex()
        .flex_none()
        .p(px(2.))
        .gap(px(4.))
        .rounded(px(8.))
        .bg(p.raise)
        .border_1()
        .border_color(p.line)
}

/// A pill in a [`seg_group`] on the canvas (`.rq-tabs--sm .rq-tab` as
/// measured in the web, 26 high in the 32 px box): padding 0 10, radius 8,
/// 13 px. Selected is `--rq-sel-surf`, weight 700 and a 1 px
/// `--rq-control-line` ring; the rest are dim, weight 500, with the canvas
/// hover. `count` follows the label in 12 px muted text.
pub fn seg_tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    count: Option<String>,
    selected: bool,
    p: &Pal,
) -> Stateful<Div> {
    let (hover, text) = (p.hover, p.text);
    h_flex()
        .id(id)
        .flex_none()
        .h(px(26.))
        .px(px(10.))
        .gap(px(3.))
        .rounded(px(8.))
        .border_1()
        .border_color(if selected {
            p.control_line
        } else {
            transparent_black()
        })
        .text_size(fs())
        .font_weight(if selected {
            FontWeight::BOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if selected { p.text } else { p.dim })
        .when(selected, |d| d.bg(p.sel))
        .when(!selected, |d| {
            d.cursor_pointer()
                .hover(move |d| d.bg(hover).text_color(text))
        })
        .child(label.into())
        .children(count.map(|c| {
            div()
                .text_size(fs_sm())
                .font_weight(FontWeight::NORMAL)
                .text_color(p.mute)
                .child(c)
        }))
}

/// A choice in a full-width two-way switch inside a dialog (the web's
/// `Radio.Button` in a `.rq-segmented`): 24 high, 12 px, padding 0 12,
/// radius 8, sharing the row. Selected is the hover fill with a 1 px
/// `--rq-line2` ring and weight 600.
pub fn seg_radio(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    p: &Pal,
) -> Stateful<Div> {
    let (hover, text) = (p.state_hover, p.text);
    h_flex()
        .id(id)
        .flex_1()
        .min_w_0()
        .justify_center()
        .h(px(24.))
        .px(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(if selected {
            p.line2
        } else {
            transparent_black()
        })
        .text_size(fs_sm())
        .font_weight(if selected {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if selected { p.text } else { p.dim })
        .when(selected, |d| d.bg(p.hover))
        .when(!selected, |d| {
            d.cursor_pointer()
                .hover(move |d| d.bg(hover).text_color(text))
        })
        .child(label.into())
}

/// A form label above its field (`.rq-form-label` in the web's dialogs):
/// 12.5 px, dim.
pub fn field_label(text: impl Into<SharedString>, p: &Pal) -> Div {
    div()
        .text_size(px(12.5))
        .text_color(p.dim)
        .child(text.into())
}

/// A grey loading bar (`.skel` in the proposal): 10 high, radius 4, the
/// `--rq-select` fill.
pub fn skel(width: Length) -> Div {
    div()
        .h(px(10.))
        .w(width)
        .rounded(px(4.))
        .bg(rgb(tok().select))
}

/// The opacity of the previous answer while the next one is on its way.
pub const OLD_ANSWER: f32 = 0.4;

/// Digits that all take the same width, for numbers that change or line up.
pub fn tabular_nums() -> FontFeatures {
    FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))
}

/// The web's 14px `.rq-spin` (Lucide "loader-circle", one turn in 0.8 s), in
/// `color`. `still` (Reduce Motion) draws it without the turn.
pub fn spinner_arc(id: &'static str, color: Hsla, still: bool) -> AnyElement {
    spinner_arc_sized(id, color, still, 14.)
}

/// [`spinner_arc`] at another size, e.g. the web's 18 px `Spin` in a loading table.
pub fn spinner_arc_sized(id: &'static str, color: Hsla, still: bool, size: f32) -> AnyElement {
    let arc = svg()
        .path("icons/loader-circle.svg")
        .flex_none()
        .size(px(size))
        .text_color(color);
    if still {
        return arc.into_any_element();
    }
    arc.with_animation(
        id,
        Animation::new(std::time::Duration::from_millis(800)).repeat(),
        |el, t| el.with_transformation(Transformation::rotate(percentage(t))),
    )
    .into_any_element()
}

/// A text field as the web's `.rq-input` and `.rq-textarea`: the `--rq-control-line` edge
/// (#737379, 3:1 against the page) on the `--rq-raise` fill. Wrap every bordered `Input` or
/// `Textarea` in it; a bare one (`appearance(false)`) draws neither (#1021).
pub fn field<S: Styled>(f: S) -> S {
    let t = tok();
    f.border_color(rgb(t.control_line)).bg(rgb(t.raise))
}

/// The selected tab's 1px `--rq-control-line` ring (ui.css, `.rq-tab`, #498). It is
/// drawn inside the pill, so the tab keeps its size.
pub fn sel_tab_ring(p: &Pal) -> BoxShadow {
    BoxShadow {
        color: p.control_line,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(1.),
        inset: true,
    }
}

/// A request or response sub-tab (design: padding 5px 10px, radius 8, the
/// count right after the label at 11.5px, faint). Selected: fill, bold and the
/// [`sel_tab_ring`]. `old_count` dims a count that belongs to the answer before
/// the send in flight.
pub fn sub_tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    count: Option<String>,
    old_count: bool,
    selected: bool,
    p: &Pal,
) -> Stateful<Div> {
    let hover = p.state_hover;
    h_flex()
        .id(id)
        .flex_none()
        .h(px(26.))
        .px(px(10.))
        .gap(px(4.))
        .rounded(px(8.))
        .text_size(fs())
        .font_weight(if selected {
            FontWeight::BOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if selected { p.text } else { p.dim })
        .when(selected, |d| d.bg(p.sel).shadow(vec![sel_tab_ring(p)]))
        .when(!selected, |d| d.hover(move |d| d.bg(hover)))
        .child(label.into())
        .children(count.map(|c| {
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.mute)
                .when(old_count, |d| d.opacity(OLD_ANSWER))
                .child(c)
        }))
}

/// Button variants from the web kit (`.rq-btn`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    Primary,
    Secondary,
    Ghost,
}

/// The label weight of a button kind: `.rq-btn` is 500 and
/// `.rq-btn--primary` 600 in the web kit.
pub fn btn_weight(kind: Btn) -> FontWeight {
    match kind {
        Btn::Primary => FontWeight::SEMIBOLD,
        Btn::Secondary | Btn::Ghost => FontWeight::MEDIUM,
    }
}

/// A web-style button: 28px (36px when `large`), 13px text, weight per
/// [`btn_weight`].
pub fn btn(id: impl Into<ElementId>, kind: Btn, large: bool, p: &Pal) -> Stateful<Div> {
    let (bg, hover_bg, fg) = match kind {
        Btn::Primary => (p.accent, p.accent_hover, p.on_accent),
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
        .text_size(fs())
        .font_weight(btn_weight(kind))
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

/// A disabled [`Btn::Primary`] built without a hover style, for where the
/// focus ring goes on it too (GPUI allows one hover style per element).
pub fn btn_primary_disabled(id: impl Into<ElementId>, under: Hsla, p: &Pal) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_none()
        .justify_center()
        .h(px(28.))
        .px(px(11.))
        .gap(px(6.))
        .rounded(px(7.))
        .border_1()
        .border_color(transparent_black())
        .bg(faded(p.accent, DISABLED, under))
        .text_size(fs())
        .font_weight(btn_weight(Btn::Primary))
        .text_color(faded(p.on_accent, DISABLED, under))
        .cursor_default()
}

/// `top` at `alpha` over `under`, as one solid colour. A disabled control is
/// painted with this instead of `.opacity()`: GPUI fades the label a second
/// time, on top of the faded fill.
pub fn faded(top: Hsla, alpha: f32, under: Hsla) -> Hsla {
    let (t, u) = (Rgba::from(top), Rgba::from(under));
    let mix = |t: f32, u: f32| t * alpha + u * (1. - alpha);
    Rgba {
        r: mix(t.r, u.r),
        g: mix(t.g, u.g),
        b: mix(t.b, u.b),
        a: 1.,
    }
    .into()
}

/// A disabled control's strength (the proposal's "Disabled: opacity 0.45").
pub const DISABLED: f32 = 0.45;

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

/// A button in the sidebar's section header: 28x24 with a 10px icon, as the web's
/// `size="sm"` icon button draws it there.
pub fn section_btn(id: impl Into<ElementId>, name: IconName, p: &Pal) -> Stateful<Div> {
    let (hover, text) = (p.hover, p.text);
    h_flex()
        .id(id)
        .flex_none()
        .justify_center()
        .w(px(28.))
        .h(px(24.))
        .rounded(px(6.))
        .text_color(p.dim)
        .hover(move |d| d.bg(hover).text_color(text))
        .child(Icon::new(name).size(px(10.)))
}

/// A dropdown panel (`.rq-menu`); position it with `.top()`/`.left()`/`.right_0()`.
/// For a list that can grow without limit, use [`menu_scroll`].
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
        .text_size(fs())
        .text_color(p.text)
        .occlude()
}

/// A dropdown panel that is never taller than `max_h` and scrolls when its
/// rows need more, like the web's `.rq-menu[role="menu"]`. A short list looks
/// the same as in [`menu`].
///
/// A list that scrolls shows the web's thin scrollbar (`scrollbar-width: thin;
/// scrollbar-color: var(--rq-line2) transparent`) in a gutter on its right; a
/// list that fits shows none and keeps its full width.
pub fn menu_scroll(id: impl Into<ElementId>, max_h: Pixels, p: &Pal) -> MenuScroll {
    MenuScroll {
        id: id.into(),
        // The padding moves to the list, so the scrollbar sits at the panel's edge.
        panel: menu(p).p(px(0.)).max_h(max_h),
        rows: Vec::new(),
        handle: None,
        thumb: p.line2,
    }
}

/// Gap between a trigger and the menu it opens, as the web's `sideOffset={6}`.
pub const MENU_GAP: f32 = 6.;

/// Width of the sidebar's "…" and "+" menus, so every one is the same.
pub const SIDE_MENU_W: f32 = 240.;

/// A sidebar "…" or "+" menu under a trigger `trigger_h` tall: left edge on
/// the trigger's left edge, opening down and right (the sidebar is narrower
/// than the menu). A menu that may not fit there goes through [`side_menu_in_window`].
pub fn side_menu(trigger_h: f32, p: &Pal) -> Div {
    menu(p)
        .top(px(trigger_h + MENU_GAP))
        .left_0()
        .w(px(SIDE_MENU_W))
}

/// A [`side_menu`] that stays in the window: below its button, or above it when there is no
/// room below (a collection low in the sidebar). It starts at the button's right edge, so it
/// never covers the button, not even when it fits neither way and has to slide: a second click
/// there would run whichever row had landed on it. Goes beside the button, in the same
/// `relative()` box; `trigger` is that button's side.
pub fn side_menu_in_window(trigger: f32, menu: impl IntoElement) -> Div {
    let button = Bounds::new(point(px(0.), px(0.)), size(px(trigger), px(trigger)));
    div().absolute().top_0().left_0().child(deferred(
        anchored()
            .position_mode(AnchoredPositionMode::Local)
            .attach(button, Anchor::BottomRight)
            .offset(point(px(0.), px(MENU_GAP)))
            .snap_to_window_with_margin(px(8.))
            .child(menu),
    ))
}

/// The gutter a scrolling menu keeps for its scrollbar, as the web does.
pub const MENU_BAR_GUTTER: f32 = 11.;
/// The scrollbar's thumb: this wide, this far from the panel's edge, fully rounded.
const MENU_BAR_THUMB: f32 = 6.;
const MENU_BAR_INSET: f32 = 2.;

/// The panel [`menu_scroll`] builds. Rows go in with `.child()`, and the
/// panel is placed with `.top()`/`.left()`/`.w()`, as with [`menu`].
#[derive(IntoElement)]
pub struct MenuScroll {
    id: ElementId,
    panel: Div,
    rows: Vec<AnyElement>,
    handle: Option<ScrollHandle>,
    thumb: Hsla,
}

impl MenuScroll {
    /// Use the caller's handle, to read or set how far the list is scrolled.
    pub fn track_scroll(mut self, handle: &ScrollHandle) -> Self {
        self.handle = Some(handle.clone());
        self
    }
}

impl MenuScroll {
    /// Keys pressed on any row (the panel is their ancestor), in the capture
    /// phase so they are seen before the window handles Tab itself.
    pub fn capture_key_down(
        mut self,
        listener: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.panel = self.panel.capture_key_down(listener);
        self
    }

    /// Names the panel's key context, so its key bindings apply to the rows.
    pub fn key_context(mut self, context: &'static str) -> Self {
        self.panel = self.panel.key_context(context);
        self
    }

    /// An action dispatched to a row inside the panel.
    pub fn on_action<A: Action>(
        mut self,
        listener: impl Fn(&A, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.panel = self.panel.on_action(listener);
        self
    }

    /// Records where the panel is drawn.
    pub fn mark_spot(mut self, spot: &Spot) -> Self {
        self.panel = self.panel.child(mark_spot(spot));
        self
    }

    /// A mouse press outside the panel.
    pub fn on_mouse_down_out(
        mut self,
        listener: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.panel = self.panel.on_mouse_down_out(listener);
        self
    }
}

impl Styled for MenuScroll {
    fn style(&mut self) -> &mut StyleRefinement {
        self.panel.style()
    }
}

impl ParentElement for MenuScroll {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.rows.extend(elements)
    }
}

impl RenderOnce for MenuScroll {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};

        let handle = self.handle.unwrap_or_else(|| {
            window
                .use_keyed_state(self.id.clone(), cx, |_, _| ScrollHandle::new())
                .read(cx)
                .clone()
        });
        // Known from the last frame; the canvas below asks for one more frame
        // when this one turns out different.
        let scrolls = handle.max_offset().y > px(0.);
        let thumb = self.thumb;
        let bar = move |s: gpui_kit::component::scroll::ScrollbarThumbStyle| {
            s.bg(thumb)
                .width(px(MENU_BAR_THUMB))
                .inset(px(MENU_BAR_INSET))
                .radius(px(MENU_BAR_THUMB / 2.))
                .min_length(px(24.))
        };
        let seen = handle.clone();
        self.panel
            .child(
                gpui_kit::component::v_flex()
                    .id(self.id)
                    // A flex item of the panel, so it shrinks to the panel's maximum height.
                    .flex_1()
                    .min_h_0()
                    .p(px(4.))
                    .when(scrolls, |d| d.pr(px(4. + MENU_BAR_GUTTER)))
                    .overflow_y_scroll()
                    .track_scroll(&handle)
                    .children(self.rows),
            )
            .child(
                canvas(
                    move |_, window, _| {
                        if (seen.max_offset().y > px(0.)) != scrolls {
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_0(),
            )
            // Always there while the list scrolls, in one colour, like the web's.
            .child(
                Scrollbar::vertical(&handle)
                    .mode(ScrollbarMode::Always)
                    .styles(|s| {
                        s.track(|t| t.bg(transparent_black()).width(px(MENU_BAR_GUTTER)))
                            .thumb(bar)
                            .thumb_hover(bar)
                            .thumb_active(bar)
                    }),
            )
    }
}

/// Where an element was drawn in the window in the last frame.
pub type Spot = std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>;

/// An invisible child that records where its `.relative()` parent is drawn,
/// so a menu hanging from that parent knows how much room the window leaves.
pub fn mark_spot(spot: &Spot) -> impl IntoElement + use<> {
    let spot = spot.clone();
    canvas(
        move |bounds, window, _| {
            // A menu already open was sized from the old place: draw once more.
            if spot.replace(bounds) != bounds {
                window.request_animation_frame();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

/// The space the window keeps free around a menu (the web's `collisionPadding`).
const MENU_EDGE: f32 = 8.;
/// A menu never gets shorter than this, however small the window is.
const MENU_MIN: f32 = 120.;

/// The tallest a menu may be when it opens `top` below the top edge of
/// `anchor` in a window `window_h` high: down to the window's edge, less a margin.
pub fn menu_room(anchor: &Spot, top: Pixels, window_h: Pixels) -> Pixels {
    (window_h - anchor.get().top() - top - px(MENU_EDGE)).max(px(MENU_MIN))
}

/// A menu row (`.rq-menu-item`).
/// The highlighted item takes the `--rq-select` fill, as the web's `.rq-menu-item[data-highlighted]`:
/// `--rq-hover` is too close to the popover to see (design/system.md, #974).
pub fn menu_item(id: impl Into<ElementId>, p: &Pal) -> Stateful<Div> {
    let hover = p.select;
    h_flex()
        .id(id)
        .h(px(30.))
        .flex_none()
        .px(px(8.))
        .gap(px(8.))
        .rounded(px(6.))
        .hover(move |d| d.bg(hover))
}

/// A [`menu_item`] the keyboard reaches: a Tab stop which Enter and Space click. Reached by
/// the keyboard it takes the highlight fill plus a 2 px `--rq-focus` bar on its left edge, the
/// web's `inset 2px 0 0 var(--rq-focus)` (planner, #974); pointer hover stays the fill only.
pub fn menu_key_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    p: &Pal,
) -> Stateful<Div> {
    let select = p.select;
    menu_item(id, p)
        .role(Role::MenuItem)
        .aria_label(label)
        .tab_index(0)
        .focus_visible(move |s| s.bg(select).shadow(vec![menu_key_bar()]))
}

/// The keyboard highlight's left-edge bar: an inset shadow moved 2 px right, so only a 2 px
/// strip of `--rq-focus` shows along the left edge (CSS `box-shadow: inset 2px 0 0`).
pub fn menu_key_bar() -> BoxShadow {
    BoxShadow {
        color: rgb(tok().focus).into(),
        offset: point(px(2.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(0.),
        inset: true,
    }
}

/// A menu's small grey heading (`.rq-menu-label`).
pub fn menu_label(text: impl Into<SharedString>, p: &Pal) -> Div {
    let text: SharedString = text.into();
    let name = text.clone();
    div()
        .debug_selector(move || format!("menu-label:{name}"))
        .flex_none()
        .pt(px(6.))
        .pb(px(3.))
        .px(px(8.))
        .text_size(px(11.5))
        .text_color(p.mute)
        .child(text)
}

pub fn menu_sep(p: &Pal) -> Div {
    div().h(px(1.)).flex_none().my(px(4.)).mx(px(2.)).bg(p.line)
}

/// A centred dialog over a dimmed window (`.rq-dialog`).
pub fn dialog(width: f32, p: &Pal) -> Div {
    gpui_kit::component::v_flex()
        .w(px(width))
        // A flex item of its [`dialog_slot`], so it shrinks to the slot's
        // maximum height; the parts that scroll give way, so the title and
        // the buttons stay inside the box.
        .min_h_0()
        .overflow_hidden()
        .p(px(18.))
        .pt(px(16.))
        .gap(px(12.))
        .rounded(px(12.))
        .border_1()
        .border_color(p.line2)
        .bg(p.popover)
        .shadow_lg()
        .text_size(fs())
        .text_color(p.text)
        .occlude()
}

/// The full-window layer a dialog sits on; clicking outside it calls `on_close`.
/// Dark's scrim by default; the caller sets the theme's (`cx.theme().overlay`).
/// Its dialog goes in a [`dialog_slot`].
pub fn overlay(id: impl Into<ElementId>, p: &Pal) -> Stateful<Div> {
    let _ = p;
    gpui_kit::component::v_flex()
        .id(id)
        .absolute()
        .inset_0()
        .items_center()
        .bg(black().opacity(0.55))
        .occlude()
}

/// What holds a [`dialog`] on its [`overlay`]: `top` pixels down and at
/// most 76% of the window tall, like the web's `max-height: 76vh`. Its height
/// is definite, so the dialog's own maximum height resolves against it.
pub fn dialog_slot(top: f32) -> Div {
    div()
        .mt(px(top))
        .flex()
        .flex_col()
        .items_center()
        .max_h(relative(0.76))
        .min_h_0()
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

/// Method colours (decision 3.5). PUT is the neutral text token, like HEAD and OPTIONS.
pub fn method_color(method: &str) -> Hsla {
    let t = tok();
    let v = match method {
        "GET" => t.m_get,
        "POST" => t.m_post,
        "PATCH" => t.m_patch,
        "DELETE" => t.m_delete,
        _ => t.dim,
    };
    rgb(v).into()
}

pub fn short_method(method: &str) -> &str {
    match method {
        "DELETE" => "DEL",
        "OPTIONS" => "OPT",
        m => m,
    }
}

/// The method in the collections tree and tabs: the UI sans at 800, 10px,
/// coloured. With a width, it sits right-aligned in that column so the names
/// after it line up (design: 40px in the tree).
pub fn method_badge(method: &str, width: f32) -> Div {
    method_label(method, 10.).when(width > 0., |d| d.w(px(width)).text_right())
}

/// A method label at any size (12px in the URL bar). GPUI has no letter
/// spacing, so the design's 0.08em tracking is not drawn.
pub fn method_label(method: &str, size: f32) -> Div {
    div()
        .flex_none()
        .text_size(px(size))
        .font_family(SANS)
        .font_weight(FontWeight::EXTRA_BOLD)
        .text_color(method_color(method))
        .child(short_method(method).to_string())
}

/// The colour of a response status, per the design rule (design/redesign/decision.md,
/// §8.6 "Status tones" and §11 item 9):
/// 2xx ok, 3xx dim, every 4xx (404 included) warn, 5xx and "no response" (0)
/// err.
pub fn status_color(status: i64, p: &Pal) -> Hsla {
    match status {
        0 => p.err,
        s if s < 300 => p.ok,
        s if s < 400 => p.dim,
        s if s < 500 => p.warn,
        _ => p.err,
    }
}

/// The web kit's `colorWarningBg` and `colorErrorBg`: 14% of the token.
pub const TONE_BG: f32 = 0.14;

/// Response status like the web's `StatusTag`: a 7px dot and the status in its
/// colour, weight 500, tabular digits, no box.
pub fn status_label(status: i64, text: &str, p: &Pal) -> Div {
    status_label_in(status, text, p, false)
}

/// The response head's status, as the web's `.rq-resp-meta > .rq-status > .rq-status-text`
/// (`width: 0; min-width: 0; flex: 1 1 0`): the text has no size of its own, so it fills
/// whatever room its status box gets and is cut with an ellipsis when that runs out.
pub fn status_label_fill(status: i64, text: &str, p: &Pal) -> Div {
    status_label_in(status, text, p, true)
}

fn status_label_in(status: i64, text: &str, p: &Pal, fill: bool) -> Div {
    let color = status_color(status, p);
    let label = if status == 0 {
        "Error".to_string()
    } else {
        format!("{status} {text}").trim().to_string()
    };
    // The text gives way with an ellipsis when the room is short (the full text is
    // in the response's tooltip); the dot never does.
    h_flex()
        .when(fill, |d| d.w_full())
        .min_w_0()
        .gap(px(6.))
        .font_weight(FontWeight::MEDIUM)
        .font_features(FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])))
        .text_color(color)
        .child(div().flex_none().size(px(7.)).rounded_full().bg(color))
        .child(if fill {
            // As the web .rq-status: one line, cut with an ellipsis once the room is short.
            div().min_w_0().whitespace_nowrap().truncate().child(label)
        } else {
            div().min_w_0().truncate().child(label)
        })
}

/// A 14px checkbox like the browser's native one in the design (Main.dc.html:
/// `accent-color: var(--acc)`): unchecked is a white box with a 1px #767676
/// edge in both themes, checked is the accent fill with a white tick.
pub fn checkbox(id: impl Into<ElementId>, checked: bool, p: &Pal) -> Stateful<Div> {
    let white: Hsla = rgb(0xFFFFFF).into();
    h_flex()
        .id(id)
        .flex_none()
        .justify_center()
        .size(px(14.))
        .rounded(px(2.5))
        .border_1()
        .cursor_pointer()
        .map(|d| {
            if checked {
                d.bg(p.accent).border_color(p.accent).child(
                    Icon::default()
                        .path("icons/tick.svg")
                        .size(px(14.))
                        .text_color(white),
                )
            } else {
                d.bg(white).border_color(rgb(0x767676))
            }
        })
}

/// The kit switch (design/proposals/2026-12-06-settings-mcp-beta.md, decision 6),
/// shared by every switch in the app: 30×18, radius 9, a 12 px knob at inset 2.
/// Off: a 1 px control-line border, no fill and a muted knob; on: accent with
/// a white knob. It is a Tab stop with the 2 px focus ring on `surface`, and
/// says "switch", its `label` and on/off to screen readers. The caller adds
/// the click and the Space/Enter key (see [`switch_key`]).
pub fn switch(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    handle: &FocusHandle,
    surface: Hsla,
    p: &Pal,
) -> Stateful<Div> {
    switch_sized(id, label, on, handle, surface, p, false)
}

/// The small [`switch`] (`.rq-switch--sm`): 26×16 with a 10 px knob, for
/// dense table rows.
pub fn switch_small(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    handle: &FocusHandle,
    surface: Hsla,
    p: &Pal,
) -> Stateful<Div> {
    switch_sized(id, label, on, handle, surface, p, true)
}

fn switch_sized(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    handle: &FocusHandle,
    surface: Hsla,
    p: &Pal,
    small: bool,
) -> Stateful<Div> {
    // Width, height and knob; the knob travels width - knob - 2 × (border + inset).
    let (w, h, k) = if small {
        (26., 16., 10.)
    } else {
        (30., 18., 12.)
    };
    let (border, track, knob) = if on {
        (p.accent, p.accent, gpui_kit::white())
    } else {
        (p.control_line, transparent_black(), p.mute)
    };
    let el = div()
        .id(id)
        .flex_none()
        .w(px(w))
        .h(px(h))
        .rounded(px(h / 2.))
        .border_1()
        .border_color(border)
        .bg(track)
        .cursor_pointer()
        .relative()
        .role(Role::Switch)
        .aria_label(label)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .child(
            div()
                .absolute()
                // Inset 2 inside the 1 px border.
                .top(px(2.))
                .left(px(if on { w - k - 4. } else { 2. }))
                .size(px(k))
                .rounded_full()
                .bg(knob),
        );
    focus_ring(el, handle, surface)
}

/// Whether a key press toggles a [`switch`]: Space or Enter, as on the web.
pub fn switch_key(key: &str) -> bool {
    matches!(key, "space" | "enter")
}

/// The 2px focus ring, 2px away from the control, on `surface`.
pub fn focus_ring(el: Stateful<Div>, handle: &FocusHandle, surface: Hsla) -> Stateful<Div> {
    let focus: Hsla = rgb(tok().focus).into();
    let shadow = |color, spread: f32| BoxShadow {
        color,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(spread),
        inset: false,
    };
    el.track_focus(handle)
        .focus_visible(move |s| s.shadow(vec![shadow(focus, 4.), shadow(surface, 2.)]))
}

/// The 2px focus ring inside the control's edge, for rows in a menu, where a
/// ring outside would touch the next row.
pub fn focus_ring_inset(el: Stateful<Div>, handle: &FocusHandle) -> Stateful<Div> {
    let focus: Hsla = rgb(tok().focus).into();
    el.track_focus(handle).focus_visible(move |s| {
        s.shadow(vec![BoxShadow {
            color: focus,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(2.),
            inset: true,
        }])
    })
}

/// [`menu_key_item`]'s keyboard highlight for a menu row that owns a focus handle (the
/// workspace menu, the role pickers): the fill and the 2 px left-edge `--rq-focus` bar.
pub fn menu_focus(el: Stateful<Div>, handle: &FocusHandle) -> Stateful<Div> {
    let select: Hsla = rgb(tok().select).into();
    el.track_focus(handle)
        .focus_visible(move |s| s.bg(select).shadow(vec![menu_key_bar()]))
}

/// Which note a [`msg_row`] is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Msg {
    Err,
}

/// The settings note row (`.msg`): a mark in the kind's colour and the text,
/// on the kind's tint (12% dark, 8% light), radius 8, padding 8/12, 13 px.
pub fn msg_row(kind: Msg, text: impl IntoElement, dark: bool, p: &Pal) -> Div {
    let (color, mark) = match kind {
        Msg::Err => (p.err, "!"),
    };
    h_flex()
        .w_full()
        .items_start()
        .gap(px(8.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(8.))
        .bg(color.opacity(if dark { 0.12 } else { 0.08 }))
        .text_size(fs())
        .text_color(p.text)
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::BOLD)
                .text_color(color)
                .child(mark),
        )
        .child(div().flex_1().min_w_0().child(text))
}

#[cfg(test)]
mod status_tests {
    use super::{Pal, status_color};

    #[test]
    fn status_colours_follow_the_design_rule() {
        for p in [Pal::dark(), Pal::light()] {
            assert_eq!(status_color(0, &p), p.err);
            assert_eq!(status_color(200, &p), p.ok);
            assert_eq!(status_color(204, &p), p.ok);
            assert_eq!(status_color(301, &p), p.dim);
            assert_eq!(status_color(400, &p), p.warn);
            assert_eq!(status_color(404, &p), p.warn);
            assert_eq!(status_color(429, &p), p.warn);
            assert_eq!(status_color(499, &p), p.warn);
            assert_eq!(status_color(500, &p), p.err);
        }
    }

    // `drop_target` is `accent_soft`: the web's `--rq-accent-soft`,
    // rgba(61, 139, 255, 0.14) in both themes, never a solid colour.
    #[test]
    fn accent_soft_is_the_webs_translucent_tint() {
        let web: gpui_kit::Hsla = gpui_kit::rgba(0x3D8BFF24).into();
        for p in [Pal::dark(), Pal::light()] {
            assert!(p.accent_soft.a < 1.0, "accent_soft must be translucent");
            assert_eq!(p.accent_soft, web);
            assert_ne!(p.accent_soft, p.accent_text);
        }
    }
}

// GPUI checks hover styles with `debug_assert!`, so these only run in debug.
#[cfg(all(test, debug_assertions))]
mod disabled_button_tests {
    use super::{Btn, Pal, btn, btn_primary_disabled};
    use gpui_kit::{InteractiveElement, hsla};

    // GPUI's `.hover()` has `debug_assert!(hover_style.is_none())`, and tests
    // build in debug: adding one more hover style panics if one is set.
    #[test]
    fn disabled_primary_sets_no_hover_style() {
        let p = Pal::dark();
        for id in ["imp-go", "invite", "ws-create"] {
            let _ = btn_primary_disabled(id, hsla(0., 0., 0.1, 1.), &p).hover(|s| s);
        }
    }

    #[test]
    #[should_panic(expected = "hover style already set")]
    fn enabled_primary_sets_a_hover_style() {
        let _ = btn("go", Btn::Primary, false, &Pal::dark()).hover(|s| s);
    }

    /// The selected row's ring is one shadow in dark and two in light (the web's
    /// drop, ui.css:573). These numbers were tuned on screen (#345, #965): pin them.
    #[test]
    fn dark_selected_row_has_only_the_ring() {
        let p = Pal::dark();
        let s = super::sel_shadows(&p, true);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].color, p.sel_ring);
        assert_eq!(s[0].spread_radius, gpui_kit::px(1.));
        assert_eq!(s[0].blur_radius, gpui_kit::px(0.));
        assert_eq!(
            s[0].offset,
            gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(0.))
        );
    }

    #[test]
    fn light_selected_row_adds_the_soft_drop() {
        let p = Pal::light();
        let s = super::sel_shadows(&p, false);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].color, p.sel_ring);
        assert_eq!(s[0].spread_radius, gpui_kit::px(1.));
        assert_eq!(s[1].color, gpui_kit::black().opacity(0.04));
        assert_eq!(
            s[1].offset,
            gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(3.))
        );
        assert_eq!(s[1].blur_radius, gpui_kit::px(2.));
        assert_eq!(s[1].spread_radius, gpui_kit::px(-2.));
    }
}
