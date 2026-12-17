#![allow(dead_code)] // the full token set; not every token has a user yet

//! The request-screen design tokens (design/redesign/decision.md, section 3 and
//! the FINAL ruling). The web app's `server/web/src/ui/tokens.css` carries the
//! same names and values; keep the two in step.
//!
//! Hex values are 0xRRGGBB. Alpha tokens are (rgb, alpha) pairs so that they
//! sit on the frame and on the canvas alike.

use gpui_kit::*;

/// A colour from a 0xRRGGBB literal.
pub const fn hex(v: u32) -> u32 {
    v
}

/// One theme's tokens. `Pal` in `style.rs` holds the resolved colours.
pub struct Tokens {
    pub frame: u32,
    pub canvas: u32,
    pub raise: u32,
    pub select: u32,
    pub popover: u32,
    pub line: u32,
    pub line2: u32,
    pub control_line: u32,
    pub hover: u32,
    pub text: u32,
    pub dim: u32,
    pub nav: u32,
    pub text_muted: u32,
    pub syn_line_no: u32,
    pub accent: u32,
    pub accent_hover: u32,
    pub accent_press: u32,
    pub on_accent: u32,
    pub accent_text: u32,
    pub focus: u32,
    pub ok: u32,
    /// 2xx text (the dot beside it keeps `ok`).
    pub ok_text: u32,
    pub warn: u32,
    pub err: u32,
    /// The fill of a button that deletes; its label is `on_accent`.
    pub danger_fill: u32,
    pub m_get: u32,
    pub m_post: u32,
    pub m_patch: u32,
    pub m_delete: u32,
    pub syn_key: u32,
    pub syn_string: u32,
    pub syn_number: u32,
    pub syn_punct: u32,
    pub syn_var: u32,
}

pub const DARK: Tokens = Tokens {
    frame: hex(0x0F0F10),
    canvas: hex(0x171718),
    raise: hex(0x1A1A1D),
    select: hex(0x2B2B2C),
    popover: hex(0x1E1E20),
    line: hex(0x262627),
    line2: hex(0x2E2E30),
    control_line: hex(0x737379),
    hover: hex(0x1E1E1F),
    text: hex(0xF2F2F4),
    dim: hex(0xA1A1A9),
    nav: hex(0xC9C9CF),
    text_muted: hex(0x8A8A93),
    syn_line_no: hex(0x8A8A93),
    accent: hex(0x3D8BFF),
    accent_hover: hex(0x5AA0FF),
    accent_press: hex(0x3580E6),
    on_accent: hex(0xFFFFFF),
    accent_text: hex(0x8DB8FF),
    focus: hex(0x3D8BFF),
    ok: hex(0x4ADE80),
    ok_text: hex(0x4ADE80),
    warn: hex(0xE5A54B),
    err: hex(0xF87171),
    danger_fill: hex(0xB91C1C),
    m_get: hex(0x4ADE80),
    m_post: hex(0xF5B451),
    m_patch: hex(0x5EC8D8),
    m_delete: hex(0xF87171),
    syn_key: hex(0x8DB8FF),
    syn_string: hex(0xA6DDB4),
    syn_number: hex(0xF2B880),
    syn_punct: hex(0x8B8B92),
    syn_var: hex(0x8DB8FF),
};

pub const LIGHT: Tokens = Tokens {
    frame: hex(0xECEDF0),
    canvas: hex(0xFFFFFF),
    raise: hex(0xF4F4F6),
    select: hex(0xEBEBEB),
    popover: hex(0xFFFFFF),
    line: hex(0xE6E6E6),
    line2: hex(0xD9D9DF),
    control_line: hex(0x737379),
    hover: hex(0xF0F0F1),
    text: hex(0x0B0B0E),
    dim: hex(0x52525B),
    nav: hex(0x26262C),
    text_muted: hex(0x66666F),
    syn_line_no: hex(0x71717A),
    accent: hex(0x3D8BFF),
    accent_hover: hex(0x5AA0FF),
    accent_press: hex(0x3580E6),
    on_accent: hex(0xFFFFFF),
    accent_text: hex(0x1D4ED8),
    focus: hex(0x1D4ED8),
    ok: hex(0x15803D),
    ok_text: hex(0x166534),
    warn: hex(0x92400E),
    err: hex(0xB91C1C),
    danger_fill: hex(0xB91C1C),
    m_get: hex(0x166534),
    m_post: hex(0x9A3412),
    m_patch: hex(0x155E75),
    m_delete: hex(0xB91C1C),
    syn_key: hex(0x1D5FD6),
    syn_string: hex(0x15803D),
    syn_number: hex(0xB45309),
    syn_punct: hex(0x71717A),
    syn_var: hex(0x1D5FD6),
};

/// Selected pill fill on the frame (decision 3.1): white at 9 percent in dark,
/// solid white in light.
pub fn sel_chrome(dark: bool) -> Hsla {
    if dark {
        rgba(0xFFFFFF17).into()
    } else {
        rgb(0xFFFFFF).into()
    }
}

/// Hover fill on the frame (`--rq-state-hover`).
pub fn state_hover(dark: bool) -> Hsla {
    if dark {
        rgba(0xFFFFFF0D).into()
    } else {
        rgba(0x0000000A).into()
    }
}

/// Text of a success tag (the web's `<Tag color="success">`, `--rq-ok` in
/// `tokens.css`).
pub fn tag_ok(dark: bool) -> Hsla {
    if dark {
        rgb(DARK.ok).into()
    } else {
        rgb(LIGHT.ok).into()
    }
}

/// Sizes in px (decision sections 4 and 5).
pub mod size {
    pub const TOPBAR: f32 = 40.;
    pub const SIDEBAR: f32 = 232.;
    pub const SIDEBAR_MIN: f32 = 216.;
    pub const SIDEBAR_MAX: f32 = 360.;
    /// The page card's margin from the window edges: 9 px, plus its 1 px ring drawn inside
    /// the margin, gives the web's .rq-canvas 10 px (its ring sits outside the box).
    pub const CANVAS_INSET: f32 = 9.;
    /// Page padding, as the web's pages: 28 px top, 32 px sides and bottom.
    pub const PAGE_PAD_X: f32 = 32.;
    pub const PAGE_PAD_TOP: f32 = 28.;
    pub const PAGE_PAD_BOTTOM: f32 = 32.;
    pub const TAB_PILL: f32 = 32.;
    pub const SUBTAB_PILL: f32 = 28.;
    pub const CONTROL_SM: f32 = 28.;
    pub const CONTROL_XS: f32 = 24.;
    pub const URL_BAR: f32 = 36.;
    pub const TREE_ROW: f32 = 32.;
    pub const TABLE_ROW: f32 = 32.;
    pub const TABLE_HEADER: f32 = 28.;
    pub const WINDOW_MIN_W: f32 = 1180.;
    pub const WINDOW_MIN_H: f32 = 600.;
}

pub mod radius {
    pub const SM: f32 = 6.;
    pub const MD: f32 = 8.;
    pub const LG: f32 = 12.;
}

/// The design's subtle line (`--line` in Main.dc.html): the URL field outline.
pub fn hairline(dark: bool) -> Hsla {
    if dark {
        rgba(0xFFFFFF12).into()
    } else {
        rgba(0x0000001A).into()
    }
}

/// The selected sub-tab fill (`--sel` in Main.dc.html).
pub fn sel(dark: bool) -> Hsla {
    if dark {
        rgba(0xFFFFFF14).into()
    } else {
        rgba(0x00000014).into()
    }
}

/// The URL field fill (`--field`).
pub fn field(dark: bool) -> Hsla {
    if dark {
        rgba(0xFFFFFF0B).into()
    } else {
        rgba(0x0000000A).into()
    }
}

/// JSON viewer line numbers (`--lnum`).
pub fn lnum(dark: bool) -> Hsla {
    if dark {
        rgb(0x55555B).into()
    } else {
        rgb(0xB4B4BB).into()
    }
}

/// The tint behind accent-coloured text and on drop zones
/// (`--rq-accent-soft`): `#3D8BFF` at 14% in both themes, as on the web.
pub fn accent_soft(_dark: bool) -> Hsla {
    rgba(0x3D8BFF24).into()
}

/// `accent_soft` under the pointer: the same accent at 22%.
pub fn accent_soft_hover(_dark: bool) -> Hsla {
    rgba(0x3D8BFF38).into()
}

/// The error tint: `err` at 9% in dark, 6% in light.
pub fn err_soft(dark: bool) -> Hsla {
    if dark {
        rgba(0xF8717117).into()
    } else {
        rgba(0xB91C1C0F).into()
    }
}

/// The edge of an error box: `err` at 24%.
pub fn err_edge(dark: bool) -> Hsla {
    if dark {
        rgba(0xF871713D).into()
    } else {
        rgba(0xB91C1C3D).into()
    }
}
