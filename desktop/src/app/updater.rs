//! The in-app update: the row at the foot of the sidebar, the update dialog
//! in each of its states, and the manual check. Built to
//! design/proposals/2026-12-05-desktop-update.md. The work itself (GitHub,
//! download, checksum, install) is in `crate::update` and always runs on a
//! background thread.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::component::Icon;

use super::*;
use crate::backup;
use crate::update::{
    self, Block, DownloadError, Installed, Platform, Progress, Release, Span, Version,
};

/// Seconds between automatic checks.
const DAY: i64 = 24 * 60 * 60;

/// Where the update is. Everything but `Idle` shows the sidebar row.
pub(super) enum Phase {
    Idle,
    Available,
    Downloading(Arc<Progress>),
    Installing { bytes: u64 },
    Ready(Installed),
    Failed { installing: bool, error: String },
}

/// A check found nothing: an offer that is only offered goes away; a download
/// or install under way keeps its release.
fn forget_offer(phase: &mut Phase, release: &mut Option<Release>) {
    if matches!(phase, Phase::Idle | Phase::Available) {
        *phase = Phase::Idle;
        *release = None;
    }
}

/// A manual check, shown in the dialog instead of the update itself.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Check {
    Checking,
    UpToDate,
    Failed,
}

/// What a control in the row, the menu or the dialog does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Act {
    Open,
    Close,
    Skip,
    Install,
    OpenPage,
    Cancel,
    Restart,
    Retry,
    Recheck,
}

/// The dialog that holds the window when a return to stable (an older
/// version) left beta data behind that couldn't be put back. Only Quit and
/// the folder are offered; the next start tries again ([`backup::recover`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Back {
    /// The data folder is closed until Requara quits ([`crate::writes`]).
    Stopped {
        title: String,
        msg: String,
        folder: Option<std::path::PathBuf>,
    },
}

impl Back {
    /// The stranded-data dialog holds the window until Requara quits.
    pub(super) fn holds(back: &Option<Back>) -> bool {
        matches!(back, Some(Back::Stopped { .. }))
    }
}

/// What the dialog says when the data folder is closed.
pub(super) fn stopped_back(stop: &crate::writes::Stop) -> Back {
    match stop {
        crate::writes::Stop::Stranded(aside) => Back::Stopped {
            title: "Couldn't return to stable".into(),
            msg: stranded_at_start(aside),
            folder: Some(aside.clone()),
        },
    }
}

/// At start: a return didn't finish and the beta data couldn't be put back.
pub(super) fn stranded_at_start(aside: &std::path::Path) -> String {
    format!(
        "A return to stable didn't finish, and your beta data couldn't be put back. It's in {}. Requara saves nothing until it's back, and tries again the next time it starts.",
        backup::display_path(aside)
    )
}

pub(super) struct Updater {
    release: Option<Release>,
    notes: Vec<Block>,
    phase: Phase,
    check: Option<Check>,
    /// The person skipped this version: no sidebar row for it.
    skipped: bool,
    /// macOS: the download was signed differently from this copy and was not
    /// put in place. The dialog then offers the release page, as it does for
    /// a system package.
    signed_differently: bool,
    platform: Platform,
    /// On Linux, how a copy that can't update itself was installed.
    linux_install: update::LinuxInstall,
    /// Counts downloads, so a cancelled one can't report back.
    job: u64,
    /// When GitHub was last asked (Unix seconds).
    checked: Option<i64>,
    /// The stranded-data dialog (see [`Back`]), if it is open.
    pub(super) back: Option<Back>,
    /// That dialog's Quit button and its focus trap, and whether the focus
    /// moves into it on the next frame.
    pub(super) back_confirm: FocusHandle,
    pub(super) back_trap: FocusHandle,
    pub(super) back_focus_due: bool,
    /// Screenshot mode: the installed version shown in Settings.
    pub(super) shot_installed: Option<&'static str>,

    row: FocusHandle,
    trap: FocusHandle,
    close: FocusHandle,
    left: FocusHandle,
    secondary: FocusHandle,
    primary: FocusHandle,
    notes_focus: FocusHandle,
    notes_scroll: ScrollHandle,
    /// Move the focus into the dialog on the next frame.
    focus_dialog: bool,
    /// The MCP access switch in Settings › Preferences.
    pub(super) mcp_switch: FocusHandle,
    /// Settings › Preferences: the Dark, Light and Match system buttons.
    pub(super) theme_focus: [FocusHandle; 3],
    /// Settings › Preferences: zoom out, reset and in.
    pub(super) zoom_focus: [FocusHandle; 3],
    /// What had the focus before the dialog opened.
    restore: Option<FocusHandle>,
    restore_due: bool,
}

impl Updater {
    pub(super) fn new(settings: &Settings, cx: &mut Context<RequaraApp>) -> Self {
        let stop = |cx: &mut Context<RequaraApp>| cx.focus_handle().tab_stop(true);
        Self {
            release: None,
            notes: vec![],
            phase: Phase::Idle,
            check: None,
            skipped: false,
            signed_differently: false,
            platform: Platform::current(),
            linux_install: update::LinuxInstall::current(),
            job: 0,
            checked: settings.update_checked,
            back: None,
            back_confirm: stop(cx),
            back_trap: cx.focus_handle(),
            back_focus_due: false,
            shot_installed: None,
            row: stop(cx),
            trap: cx.focus_handle(),
            close: stop(cx),
            left: stop(cx),
            secondary: stop(cx),
            primary: stop(cx),
            mcp_switch: stop(cx),
            theme_focus: [stop(cx), stop(cx), stop(cx)],
            zoom_focus: [stop(cx), stop(cx), stop(cx)],
            notes_focus: stop(cx),
            notes_scroll: ScrollHandle::new(),
            focus_dialog: false,
            restore: None,
            restore_due: false,
        }
    }

    /// The installed version (a beta in some screenshots).
    pub(super) fn installed(&self) -> &'static str {
        self.shot_installed.unwrap_or(env!("CARGO_PKG_VERSION"))
    }

    /// An update the person has not skipped, or one under way.
    pub(super) fn known(&self) -> bool {
        match self.phase {
            Phase::Idle => false,
            Phase::Available => !self.skipped,
            _ => true,
        }
    }

    /// Whether "install" means opening the release page: a system package,
    /// a copy the download may not replace, or a release without this
    /// platform's installer.
    fn by_hand(&self) -> bool {
        !self.platform.self_updates() || self.signed_differently || self.no_file()
    }

    /// Whether the release has no installer this copy could put in place.
    fn no_file(&self) -> bool {
        self.platform.self_updates()
            && self
                .release
                .as_ref()
                .is_some_and(|r| update::pick_asset(r, self.platform).is_none())
    }

    /// The notes are read from the top each time the dialog opens or shows
    /// another release, not from where they were last left.
    fn notes_to_top(&self) {
        self.notes_scroll.set_offset(point(px(0.), px(0.)));
    }

    /// The new version as text, e.g. `0.2.0`.
    fn version(&self) -> String {
        self.release
            .as_ref()
            .map(|r| r.version.to_string())
            .unwrap_or_default()
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

use super::style::focus_ring as ring;

/// How wide `text` really is. GPUI rounds every text element up to a whole
/// point, so a row built from many small ones (the words of the release
/// notes, a button's label) comes out wider than the same text in the mockup.
fn text_width(
    text: &str,
    family: &'static str,
    weight: FontWeight,
    size: Pixels,
    window: &Window,
) -> Pixels {
    let run = TextRun {
        len: text.len(),
        font: Font {
            weight,
            ..font(family)
        },
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.to_string().into(), size, &[run], None)
        .width
}

/// `text` in a box of exactly its own width (see `text_width`). The family,
/// weight and size must be the ones it is drawn with.
fn exact(
    text: &str,
    family: &'static str,
    weight: FontWeight,
    size: Pixels,
    window: &Window,
) -> Div {
    div()
        .flex_none()
        .w(text_width(text, family, weight, size, window))
        .whitespace_nowrap()
        .child(text.to_string())
}

/// The system's own UI font, for the characters the UI font has no drawing
/// for (see `font_runs`).
const SYSTEM: &str = ".SystemUIFont";

/// Whether `c` is a keyboard symbol or an arrow ("⌘", "⌥", "⇧", "⏎", "→").
/// Plus Jakarta Sans has none of these, so the system picks another font for
/// them, and not the one a browser picks for the same text: its "⌘" is wider.
fn is_symbol(c: char) -> bool {
    matches!(c, '\u{2190}'..='\u{21FF}' | '\u{2300}'..='\u{23FF}')
}

/// `word` cut into the parts drawn in the UI font (`false`) and the parts
/// drawn in the system font (`true`), in order. Nothing is left out.
fn font_runs(word: &str) -> Vec<(&str, bool)> {
    let mut runs: Vec<(&str, bool)> = Vec::new();
    let mut start = 0;
    let mut kind = None;
    for (i, c) in word.char_indices() {
        let symbol = is_symbol(c);
        if kind.is_some_and(|k| k != symbol) {
            runs.extend(kind.map(|k| (&word[start..i], k)));
            start = i;
        }
        kind = Some(symbol);
    }
    runs.extend(kind.map(|k| (&word[start..], k)));
    runs
}

/// Digits that all take the same width, for numbers that change or line up.
fn tabular() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
}

fn body(text: impl Into<SharedString>, p: &Pal) -> Div {
    div()
        .text_size(fs())
        .line_height(px(18.))
        .text_color(p.dim)
        .child(text.into())
}

fn hint(text: impl Into<SharedString>, p: &Pal) -> Div {
    div()
        .text_size(fs_sm())
        .line_height(px(16.))
        .text_color(p.mute)
        .child(text.into())
}

/// A version chip: the installed one on `raise`, the new one on the accent tint.
fn chip(text: &str, new: bool, dark: bool, p: &Pal) -> Div {
    h_flex()
        .flex_none()
        .h(px(24.))
        .px(px(8.))
        .rounded(px(6.))
        .font_family(MONO)
        .text_size(fs_sm())
        .map(|d| {
            if new {
                d.bg(tokens::accent_soft(dark))
                    .text_color(p.accent_text)
                    .font_weight(FontWeight::SEMIBOLD)
            } else {
                d.bg(p.raise).text_color(p.dim)
            }
        })
        .child(text.to_string())
}

/// The 14px spinner: a `line2` ring with a turning arc in the accent text colour.
pub(super) fn spinner(p: &Pal) -> Div {
    div()
        .relative()
        .flex_none()
        .size(px(14.))
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded_full()
                .border_2()
                .border_color(p.line2),
        )
        .child(
            svg()
                .path("icons/spinner-arc.svg")
                .absolute()
                .inset_0()
                .size(px(14.))
                .text_color(p.accent_text)
                .with_animation(
                    "update-spin",
                    Animation::new(Duration::from_millis(800)).repeat(),
                    |el, t| el.with_transformation(Transformation::rotate(percentage(t))),
                ),
        )
}

/// The 6px progress bar. `None` is the moving segment shown while installing.
///
/// GPUI clips to a rectangle, never to rounded corners, so nothing here
/// relies on the track cutting a child to its round ends: each fill is a
/// pill that stays inside the track.
pub(super) fn progress_bar(percent: Option<u32>, still: bool, p: &Pal) -> Div {
    let track = div()
        .relative()
        .h(px(6.))
        .w_full()
        .rounded_full()
        .bg(p.raise)
        .shadow(vec![BoxShadow {
            color: p.line2,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: true,
        }]);
    let fill = || div().h_full().rounded_full().bg(p.accent);
    match percent {
        Some(pc) => track.child(fill().w(relative(pc.min(100) as f32 / 100.))),
        // Reduced motion: a still, full bar at half strength.
        None if still => track.child(fill().w_full().opacity(0.5)),
        None => track.child(fill().absolute().top_0().w(relative(0.32)).with_animation(
            "update-installing",
            Animation::new(Duration::from_millis(1200)).repeat(),
            // From just off the left edge to just off the right one. Only
            // the part inside the track is drawn, as a pill of its own: the
            // track's round ends and their edge stay clear.
            |el, t| {
                let start = -0.352 + 1.408 * t;
                let (from, to) = (start.max(0.), (start + 0.32).min(1.));
                el.left(relative(from)).w(relative((to - from).max(0.)))
            },
        )),
    }
}

impl RequaraApp {
    // ----- the stranded data folder -----

    /// The data folder closed (at start, the beta data couldn't be put back):
    /// the dialog says so and holds the window until Requara quits. While
    /// the return runs, the dialog stays in front of everything.
    pub(super) fn hold_for_return(&mut self, cx: &mut Context<Self>) {
        if let Some(stop) = crate::writes::stopped()
            && !matches!(self.updater.back, Some(Back::Stopped { .. }))
        {
            self.updater.back = Some(stopped_back(&stop));
            self.updater.back_focus_due = true;
        }
        if Back::holds(&self.updater.back) && self.dialog != Some(Dialog::Return) {
            self.menu = None;
            self.extras.drop_overlays();
            self.dialog = Some(Dialog::Return);
            self.updater.back_focus_due = true;
            cx.notify();
        }
    }

    /// Moves the focus into the stranded-data dialog when it opens.
    pub(super) fn back_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.updater.back_focus_due) {
            return;
        }
        if self.dialog == Some(Dialog::Return) {
            let target = self.updater.back_confirm.clone();
            window.focus(&target, cx);
        }
    }

    // ----- checking -----

    /// Checks at start, then once a day while the app stays open.
    pub(super) fn start_update_checks(&mut self, cx: &mut Context<Self>) {
        // What an update that crashed left beside the app goes first.
        let platform = self.updater.platform;
        cx.background_executor()
            .spawn(async move {
                if let Ok(target) = update::install_target(platform) {
                    update::clean_leftovers(&target);
                }
            })
            .detach();
        cx.spawn(async move |this, cx| {
            let mut first = true;
            loop {
                let alive = this.update(cx, |this, cx| {
                    if first || now() - this.updater.checked.unwrap_or(0) >= DAY {
                        this.run_update_check(false, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
                first = false;
                // Hourly, so a day is noticed after the computer slept too.
                cx.background_executor()
                    .timer(Duration::from_secs(60 * 60))
                    .await;
            }
        })
        .detach();
    }

    fn run_update_check(&mut self, manual: bool, cx: &mut Context<Self>) {
        let source = update::Source::current();
        let current = Version::current();
        let platform = self.updater.platform;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { update::check(&source, current, platform) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.update_checked(result, manual);
                cx.notify();
            });
        })
        .detach();
    }

    fn update_checked(&mut self, result: anyhow::Result<Option<Release>>, manual: bool) {
        // An automatic check that fails says nothing; only a manual one reports.
        let showing = manual
            && self.dialog == Some(Dialog::Update)
            && self.updater.check == Some(Check::Checking);
        let found = match result {
            Ok(found) => found,
            Err(_) => {
                if showing {
                    self.updater.check = Some(Check::Failed);
                    self.updater.focus_dialog = true;
                }
                return;
            }
        };
        let at = now();
        self.updater.checked = Some(at);
        self.save_update_settings(|s| s.update_checked = Some(at));
        match found {
            Some(release) => {
                // A download or install under way keeps its own release.
                if matches!(self.updater.phase, Phase::Idle | Phase::Available) {
                    self.updater.skipped = self.settings.update_skip.as_deref()
                        == Some(release.version.to_string().as_str());
                    // A newer release may be signed like this copy: try it.
                    if self.updater.release.as_ref().map(|r| &r.version) != Some(&release.version) {
                        self.updater.signed_differently = false;
                    }
                    if self.updater.release.as_ref().map(|r| &r.version) != Some(&release.version) {
                        self.updater.notes_to_top();
                    }
                    self.updater.notes = update::parse_notes(&release.notes);
                    self.updater.release = Some(release);
                    self.updater.phase = Phase::Available;
                }
                if showing {
                    self.updater.check = None;
                    self.updater.focus_dialog = true;
                }
            }
            None => {
                // Nothing to offer now: drop an offer that hasn't started
                // downloading.
                forget_offer(&mut self.updater.phase, &mut self.updater.release);
                if showing {
                    self.updater.check = Some(Check::UpToDate);
                    self.updater.focus_dialog = true;
                }
            }
        }
    }

    /// Changes the saved settings without dropping what else is in the file.
    fn save_update_settings(&mut self, change: impl Fn(&mut Settings)) {
        change(&mut self.settings);
        // Not while the data folder is closed.
        if !crate::writes::closed() {
            Settings::update_or_log(|s| change(s));
        }
    }

    // ----- actions -----

    /// The sidebar row, "Check for updates…" and the app menu all come here:
    /// an update already known opens its dialog, otherwise GitHub is asked.
    pub(super) fn open_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.updater.restore = window.focused(cx);
        if self.updater.known() {
            self.updater.check = None;
        } else {
            self.updater.check = Some(Check::Checking);
            self.run_update_check(true, cx);
        }
        self.dialog = Some(Dialog::Update);
        self.updater.focus_dialog = true;
        self.updater.notes_to_top();
        cx.notify();
    }

    /// The dialog can't be closed while the new copy is being put in place.
    pub(super) fn update_dialog_locked(&self) -> bool {
        self.dialog == Some(Dialog::Update)
            && self.updater.check.is_none()
            && matches!(self.updater.phase, Phase::Installing { .. })
    }

    /// Called when the dialog closes. Closing never stops a download.
    pub(super) fn update_dialog_closed(&mut self) {
        self.updater.check = None;
        self.updater.restore_due = true;
    }

    /// Moves the focus into the dialog when it opens or changes state, and
    /// back to what opened it when it closes.
    pub(super) fn update_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let u = &mut self.updater;
        if self.dialog == Some(Dialog::Update) {
            if std::mem::take(&mut u.focus_dialog) {
                let target = match (&u.check, &u.phase) {
                    (Some(Check::Checking), _) => &u.close,
                    (Some(_), _) => &u.primary,
                    (None, Phase::Downloading(_)) => &u.secondary,
                    (None, Phase::Installing { .. }) => &u.trap,
                    (None, _) => &u.primary,
                };
                window.focus(target, cx);
            }
        } else if std::mem::take(&mut u.restore_due) {
            match u.restore.take() {
                Some(h) => window.focus(&h, cx),
                None => window.blur(cx),
            }
        }
    }

    pub(super) fn update_act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            Act::Open => self.open_updates(window, cx),
            Act::Close => self.close_dialog(cx),
            Act::Skip => {
                let v = self.updater.version();
                self.save_update_settings(|s| s.update_skip = Some(v.clone()));
                self.updater.skipped = true;
                self.close_dialog(cx);
            }
            Act::Install => {
                if self.updater.by_hand() {
                    self.open_release_page();
                    self.close_dialog(cx);
                } else {
                    self.start_update(cx);
                }
            }
            Act::OpenPage => self.open_release_page(),
            Act::Cancel => {
                if let Phase::Downloading(progress) = &self.updater.phase {
                    progress.cancel.store(true, Ordering::Relaxed);
                }
                self.updater.job += 1;
                self.updater.phase = Phase::Available;
                self.close_dialog(cx);
            }
            Act::Restart => self.restart_into_update(cx),
            Act::Retry => self.start_update(cx),
            Act::Recheck => {
                self.updater.check = Some(Check::Checking);
                self.updater.focus_dialog = true;
                self.run_update_check(true, cx);
            }
        }
        cx.notify();
    }

    fn open_release_page(&self) {
        if let Some(r) = &self.updater.release {
            let _ = open::that_detached(r.page_url());
        }
    }

    /// Downloads the update, checks it and installs it, off the UI thread.
    fn start_update(&mut self, cx: &mut Context<Self>) {
        let Some(release) = self.updater.release.clone() else {
            return;
        };
        self.updater.check = None;
        self.updater.focus_dialog = true;
        self.updater.job += 1;
        let job = self.updater.job;
        let platform = self.updater.platform;
        let Some(asset) = update::pick_asset(&release, platform).cloned() else {
            self.updater.phase = Phase::Failed {
                installing: false,
                error: format!(
                    "Release {} has no download for this computer",
                    release.version
                ),
            };
            return;
        };
        self.start_download(release, asset, job, cx);
    }

    /// The download and install that [`start_update`] starts.
    fn start_download(
        &mut self,
        release: Release,
        asset: update::Asset,
        job: u64,
        cx: &mut Context<Self>,
    ) {
        let _ = release;
        let platform = self.updater.platform;
        let progress = Arc::new(Progress::default());
        progress.total.store(asset.size, Ordering::Relaxed);
        self.updater.phase = Phase::Downloading(progress.clone());

        // Redraw the numbers while the download runs.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let running = this.update(cx, |this, cx| {
                    let on = this.updater.job == job
                        && matches!(this.updater.phase, Phase::Downloading(_));
                    if on {
                        cx.notify();
                    }
                    on
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        })
        .detach();

        let source = update::Source::current();
        cx.spawn(async move |this, cx| {
            let downloaded = cx
                .background_executor()
                .spawn(async move {
                    let dir = update::download_dir()
                        .map_err(|e| DownloadError::Failed(format!("{e:#}")))?;
                    // Earlier downloads are no longer needed. One that is
                    // still running keeps its part file and removes it itself.
                    update::clear_downloads(&dir);
                    update::download(&asset, &dir, &progress, &source)
                })
                .await;
            let file = this.update(cx, |this, cx| {
                if this.updater.job != job {
                    return None;
                }
                this.updater.focus_dialog = true;
                cx.notify();
                match downloaded {
                    Ok(file) => {
                        let bytes = std::fs::metadata(&file).map_or(0, |m| m.len());
                        this.updater.phase = Phase::Installing { bytes };
                        Some(file)
                    }
                    Err(DownloadError::Cancelled) => None,
                    Err(DownloadError::Failed(error)) => {
                        this.updater.phase = Phase::Failed {
                            installing: false,
                            error,
                        };
                        None
                    }
                }
            });
            let Ok(Some(file)) = file else {
                return;
            };
            let installed = cx
                .background_executor()
                .spawn(async move {
                    let target = match platform {
                        Platform::Windows => None,
                        _ => Some(update::install_target(platform)?),
                    };
                    update::install(platform, &file, target.as_deref())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.updater.job != job {
                    return;
                }
                this.updater.phase = match installed {
                    Ok(done) => Phase::Ready(done),
                    // Nothing was changed: back to the offer, which now
                    // explains and opens the release page instead.
                    Err(e) if e.is::<update::SignedDifferently>() => {
                        this.updater.signed_differently = true;
                        this.updater.skipped = false;
                        Phase::Available
                    }
                    Err(e) => Phase::Failed {
                        installing: true,
                        error: format!("{e:#}"),
                    },
                };
                this.updater.focus_dialog = true;
                cx.notify();
            });
        })
        .detach();
    }

    /// Starts the new version and quits this one.
    fn restart_into_update(&mut self, cx: &mut Context<Self>) {
        let Phase::Ready(installed) = &self.updater.phase else {
            return;
        };
        match installed.clone() {
            Installed::Replaced(path) => {
                cx.set_restart_path(path);
                cx.restart();
            }
            Installed::RunInstaller(installer) => match update::run_installer(&installer) {
                Ok(()) => cx.quit(),
                Err(e) => {
                    self.updater.phase = Phase::Failed {
                        installing: true,
                        error: format!("{e:#}"),
                    };
                    self.updater.focus_dialog = true;
                }
            },
        }
    }

    // ----- the sidebar row -----

    /// A control that does `act` on click, Enter or Space.
    fn update_control(
        &self,
        el: Stateful<Div>,
        act: Act,
        handle: &FocusHandle,
        surface: Hsla,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        ring(el, handle, surface)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| this.update_act(act, window, cx)))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    this.update_act(act, window, cx);
                }
            }))
    }

    /// The row above the account row. Absent when there is no update.
    pub(super) fn render_update_row(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let u = &self.updater;
        if !u.known() {
            return None;
        }
        let p = pal(cx);
        let dark = cx.theme().is_dark();
        let version = u.version();
        let accent = p.accent_text;
        // Label, right side, icon, colours and what a screen reader says.
        let (label, right, glyph, glyph_color, fg, name) = match &u.phase {
            Phase::Idle => return None,
            Phase::Available => (
                "Update available",
                Some(version.clone()),
                IconName::Download,
                accent,
                accent,
                format!("Update available, version {version}. Open details"),
            ),
            Phase::Downloading(pr) => (
                "Downloading",
                Some(format!("{}%", pr.percent())),
                IconName::Download,
                accent,
                accent,
                format!("Downloading version {version}, {} percent", pr.percent()),
            ),
            Phase::Installing { .. } => (
                "Installing",
                Some(version.clone()),
                IconName::Download,
                accent,
                accent,
                format!("Installing version {version}"),
            ),
            Phase::Ready(_) => (
                "Restart to update",
                Some(version.clone()),
                IconName::CircleCheck,
                p.ok,
                p.text,
                format!("Version {version} is installed. Restart to update"),
            ),
            Phase::Failed { .. } => (
                "Update failed",
                None,
                IconName::CircleAlert,
                p.err,
                p.err,
                "Update failed. Open details".to_string(),
            ),
        };
        let tip: Option<SharedString> = match &u.phase {
            Phase::Idle | Phase::Failed { .. } => None,
            Phase::Downloading(pr) => {
                Some(format!("Downloading version {version}, {} percent", pr.percent()).into())
            }
            _ => Some(format!("Version {version}").into()),
        };
        let failed = matches!(u.phase, Phase::Failed { .. });
        let (fill, hover) = if failed {
            (tokens::err_soft(dark), tokens::err_soft(dark))
        } else {
            (tokens::accent_soft(dark), tokens::accent_soft_hover(dark))
        };
        let bar = match &u.phase {
            Phase::Downloading(pr) => Some(pr.percent()),
            _ => None,
        };
        let row = h_flex()
            .id("update-row")
            .relative()
            .flex_none()
            .h(px(32.))
            .w_full()
            .px(px(8.))
            .gap(px(8.))
            .rounded(px(6.))
            .bg(fill)
            .hover(move |d| d.bg(hover))
            .text_size(fs())
            .line_height(px(18.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(fg)
            .role(Role::Button)
            .aria_label(name)
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            // The full version on hover: the text below may be cut short.
            .when_some(tip, |d, tip| {
                d.tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
            })
            // Too narrow (zoom, the narrowest sidebar): only the version
            // gives way, with an ellipsis; the icon and the label never clip.
            .child(div().flex_none().child(icon(glyph, 16., glyph_color)))
            .child(div().flex_none().child(label))
            // The version takes all the room left after the icon and label
            // (no spacer: that cost a gap and shared the shrink), right
            // aligned, and only shortens when it truly doesn't fit.
            .children(right.map(|r| {
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .truncate()
                    .font_family(MONO)
                    .text_size(fs_sm())
                    .line_height(px(16.))
                    .font_weight(FontWeight::NORMAL)
                    .font_features(tabular())
                    .text_color(accent)
                    .child(r)
            }))
            // The 2px bar follows the row's round corners. GPUI clips to a
            // rectangle only, so the bar is a copy of the row's shape in the
            // accent colour, seen through a 2px-high window at the bottom.
            .children(bar.filter(|pc| *pc > 0).map(|pc| {
                let pc = pc.min(100) as f32;
                div()
                    .absolute()
                    .left_0()
                    .bottom_0()
                    .h(px(2.))
                    .w(relative(pc / 100.))
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .bottom_0()
                            .h(px(32.))
                            .w(relative(100. / pc))
                            .rounded(px(6.))
                            .bg(accent),
                    )
            }));
        Some(
            self.update_control(row, Act::Open, &u.row, p.frame, cx)
                .into_any_element(),
        )
    }

    /// "Check for updates…" in the account menu, with the installed version.
    /// The account menu's way into Settings › Preferences (⌘,).
    pub(super) fn render_settings_menu_item(&self, p: &Pal, cx: &Context<Self>) -> Stateful<Div> {
        menu_item("open-settings", p)
            .cursor_pointer()
            .child("Settings…")
            .child(div().flex_1())
            .child(div().text_size(px(11.5)).text_color(p.mute).child(
                if cfg!(target_os = "macos") {
                    "⌘,"
                } else {
                    "Ctrl+,"
                },
            ))
            .on_click(cx.listener(|this, _, window, cx| this.open_preferences(window, cx)))
    }

    pub(super) fn render_update_menu_item(&self, p: &Pal, cx: &Context<Self>) -> Stateful<Div> {
        menu_item("check-updates", p)
            .cursor_pointer()
            .child("Check for updates…")
            .child(div().flex_1())
            .children(
                self.updater
                    .known()
                    .then(|| div().flex_none().size(px(6.)).rounded_full().bg(p.accent)),
            )
            .child(
                div()
                    .font_family(MONO)
                    .text_size(px(11.5))
                    .text_color(p.mute)
                    .child(env!("CARGO_PKG_VERSION")),
            )
            .on_click(cx.listener(|this, _, window, cx| this.open_updates(window, cx)))
    }

    // ----- the dialog -----

    #[allow(clippy::too_many_arguments)]
    fn update_button(
        &self,
        id: &'static str,
        kind: Btn,
        label: &'static str,
        glyph: Option<(IconName, bool)>,
        act: Option<Act>,
        handle: &FocusHandle,
        p: &Pal,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let press = p.accent_press;
        // The note's sizes: radius 6; 12 at the sides of a primary, 10 otherwise.
        let b = btn(id, kind, false, p)
            .rounded(px(6.))
            .px(px(match kind {
                Btn::Primary => 11.,
                Btn::Secondary => 10.,
                Btn::Ghost => 9.,
            }))
            .map(|b| match kind {
                Btn::Primary => b.active(move |s| s.bg(press)),
                Btn::Secondary => b.border_color(p.control_line),
                Btn::Ghost => b,
            });
        let glyph_el = |name: IconName| Icon::new(name).size(px(14.));
        let label = exact(label, SANS, btn_weight(kind), fs(), window);
        let b = match glyph {
            Some((name, true)) => b.child(glyph_el(name)).child(label),
            Some((name, false)) => b.child(label).child(glyph_el(name)),
            None => b.child(label),
        };
        match act {
            Some(act) => self.update_control(b, act, handle, p.popover, cx),
            None => {
                let (fill, fg) = match kind {
                    Btn::Primary => (
                        faded(p.accent, DISABLED, p.popover),
                        faded(p.on_accent, DISABLED, p.popover),
                    ),
                    Btn::Secondary => (p.popover, faded(p.text, DISABLED, p.popover)),
                    Btn::Ghost => (p.popover, faded(p.dim, DISABLED, p.popover)),
                };
                b.bg(fill)
                    .text_color(fg)
                    .when(kind == Btn::Secondary, |b| {
                        b.border_color(faded(p.control_line, DISABLED, p.popover))
                    })
                    .hover(move |s| s.bg(fill).text_color(fg))
                    .cursor_default()
            }
        }
    }

    fn update_title(
        &self,
        title: impl Into<SharedString>,
        mark: Option<AnyElement>,
        closable: bool,
        p: &Pal,
        cx: &Context<Self>,
    ) -> Div {
        let close = closable.then(|| {
            let (hover, text) = (p.hover, p.text);
            let x = h_flex()
                .id("update-close")
                .flex_none()
                .justify_center()
                .size(px(24.))
                .rounded(px(6.))
                .text_color(p.mute)
                .hover(move |d| d.bg(hover).text_color(text))
                .role(Role::Button)
                .aria_label("Close")
                .child(Icon::new(IconName::X).size(px(14.)));
            self.update_control(x, Act::Close, &self.updater.close, p.popover, cx)
        });
        h_flex()
            .justify_between()
            .gap(px(8.))
            .child(
                h_flex()
                    .gap(px(8.))
                    // As tall as the close button; without one, the title's own 20.
                    .when(closable, |d| d.min_h(px(24.)))
                    .children(mark)
                    .child(
                        div()
                            .text_size(px(15.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child(title.into()),
                    ),
            )
            .children(close)
    }

    /// One line of release notes: words that wrap, with bold, code and links.
    /// Every word is its own element so that a link can be clicked and a
    /// commit id can be in the smaller code font; each gets its real width and
    /// the words are a real space apart, so a line is as long as plain text.
    /// The space is part of the width of the word before it, not a gap: the
    /// layout snaps a gap to whole device pixels (2.2 becomes 2), which adds
    /// up over a line, while a width's rounding does not.
    fn update_rich(
        &self,
        spans: &[Span],
        block: usize,
        heading: bool,
        p: &Pal,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let base = if heading {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        };
        let space_w = text_width(" ", SANS, base, fs(), window);
        let mut line = h_flex()
            .flex_wrap()
            .items_baseline()
            .text_size(fs())
            .line_height(px(18.))
            .font_weight(base);
        // Words that touch, like "(" "#52" ")", stay together on a line.
        // The open group and the width of its words so far.
        let mut group: Option<(Div, Pixels)> = None;
        let mut space = false;
        let mut n = 0usize;
        for span in spans {
            for (i, word) in span.text.split(' ').enumerate() {
                if i > 0 {
                    space = true;
                }
                if word.is_empty() {
                    continue;
                }
                n += 1;
                let (family, size) = if span.code {
                    (MONO, fs_sm())
                } else {
                    (SANS, fs())
                };
                let weight = if span.bold {
                    FontWeight::SEMIBOLD
                } else {
                    base
                };
                // "⌘F," is "⌘" in the system font and "F," in the UI font, as
                // in a browser. Code keeps its own font throughout.
                let runs = if span.code {
                    vec![(word, false)]
                } else {
                    font_runs(word)
                };
                let part = |text: &str, symbol: bool| {
                    let family = if symbol { SYSTEM } else { family };
                    (
                        text_width(text, family, weight, size, window),
                        exact(text, family, weight, size, window)
                            .when(symbol, |d| d.font_family(SYSTEM)),
                    )
                };
                let (width, atom) = match runs.as_slice() {
                    [(text, false)] => part(text, false),
                    runs => {
                        let mut row = h_flex().flex_none().items_baseline();
                        let mut width = px(0.);
                        for (text, symbol) in runs {
                            let (w, el) = part(text, *symbol);
                            width += w;
                            row = row.child(el);
                        }
                        (width, row.w(width))
                    }
                };
                let mut atom = atom
                    .id(("update-word", block * 1000 + n))
                    .font_weight(weight)
                    .when(span.bold, |d| d.text_color(p.text))
                    .when(span.code, |d| {
                        d.font_family(MONO).text_size(fs_sm()).line_height(px(16.))
                    });
                if let Some(url) = span.link.clone() {
                    atom = atom
                        .text_color(p.accent_text)
                        .underline()
                        .cursor_pointer()
                        .on_click(cx.listener(move |_, _, _, _| {
                            let _ = open::that_detached(&url);
                        }));
                }
                let new_group = || h_flex().flex_none().items_baseline();
                group = Some(match group.take() {
                    Some((g, w)) if !space => (g.child(atom), w + width),
                    Some((g, w)) => {
                        // Followed by a space: that is on the right, so a
                        // wrapped line still starts level with the first one.
                        line = line.child(g.w(w + space_w));
                        (new_group().child(atom), width)
                    }
                    None => (new_group().child(atom), width),
                });
                space = false;
            }
        }
        line = line.children(group.map(|(g, w)| g.w(w)));
        line
    }

    fn update_notes(
        &self,
        max_h: f32,
        p: &Pal,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let u = &self.updater;
        let mut list = v_flex().pt(px(4.)).px(px(16.)).pb(px(12.));
        let mut after_item = false;
        for (i, block) in u.notes.iter().enumerate() {
            let el = match block {
                Block::Heading(spans) => {
                    after_item = false;
                    self.update_rich(spans, i, true, p, window, cx)
                        .mt(px(12.))
                        .mb(px(6.))
                        .text_color(p.text)
                }
                Block::Bullet(spans) => h_flex()
                    .items_start()
                    .when(std::mem::replace(&mut after_item, true), |d| d.mt(px(6.)))
                    .child(
                        div()
                            .flex_none()
                            .w(px(18.))
                            .pl(px(1.5))
                            .line_height(px(18.))
                            .text_color(p.mute)
                            .child("•"),
                    )
                    .child(
                        self.update_rich(spans, i, false, p, window, cx)
                            .flex_1()
                            .min_w_0(),
                    ),
                Block::Text(spans) => self
                    .update_rich(spans, i, false, p, window, cx)
                    .when(std::mem::replace(&mut after_item, true), |d| d.mt(px(6.))),
            };
            list = list.child(el);
        }
        if u.notes.is_empty() {
            list = list.child(hint("No release notes.", p).mt(px(8.)));
        }
        let scroll = u.notes_scroll.clone();
        let box_ = div()
            .id("update-notes")
            // The limit includes the 1px edge; the padding is on the list.
            .max_h(px(max_h))
            .overflow_y_scroll()
            .track_scroll(&u.notes_scroll)
            .rounded(px(8.))
            .border_1()
            .border_color(p.line2)
            .bg(p.canvas)
            .text_color(p.dim)
            .role(Role::Region)
            .aria_label("Release notes")
            .child(list)
            // Focusable, so the keyboard can scroll it.
            .on_key_down(move |e: &KeyDownEvent, _, cx| {
                let step = match e.keystroke.key.as_str() {
                    "down" => 36.,
                    "up" => -36.,
                    "pagedown" | "space" => 180.,
                    "pageup" => -180.,
                    "end" => f32::MAX,
                    "home" => f32::MIN,
                    _ => return,
                };
                let max = f32::from(scroll.max_offset().y);
                let mut at = scroll.offset();
                let y = (-f32::from(at.y) + step * zoom()).clamp(0., max.max(0.));
                at.y = gpui_kit::px(-y);
                scroll.set_offset(at);
                cx.stop_propagation();
                cx.refresh_windows();
            });
        ring(box_, &u.notes_focus, p.popover)
    }

    pub(super) fn render_update_dialog(
        &mut self,
        p: &Pal,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dark = cx.theme().is_dark();
        let still = cx.reduce_motion();
        let u = &self.updater;
        let current = env!("CARGO_PKG_VERSION");
        let version = u.version();
        let ok_mark = || icon(IconName::CircleCheck, 16., p.ok).into_any_element();
        let err_mark = || icon(IconName::CircleAlert, 16., p.err).into_any_element();
        let footer = || h_flex().mt(px(4.)).gap(px(8.)).items_center();
        let spacer = || div().flex_1();
        let error_box = |text: &str| {
            div()
                .w_full()
                .rounded(px(8.))
                .border_1()
                .border_color(tokens::err_edge(dark))
                .bg(tokens::err_soft(dark))
                .px(px(12.))
                .py(px(10.))
                .font_family(MONO)
                .text_size(fs_sm())
                .line_height(px(16.))
                .text_color(p.err)
                .child(text.to_string())
        };

        let chips = || {
            h_flex()
                .gap(px(8.))
                .flex_wrap()
                .child(chip(current, false, dark, p))
                // The mockup's "→": 11.7 from chip gap to chip gap, the
                // ink 9.5 by 8 with a thin stroke, half a point below the
                // middle. Drawn, because the fallback font's arrow is
                // heavier and sits lower.
                .child(
                    h_flex().flex_none().w(px(11.7)).pl(px(1.)).child(
                        svg()
                            .path("icons/arrow-thin.svg")
                            .flex_none()
                            .mt(px(1.))
                            .w(px(10.))
                            .h(px(8.))
                            .text_color(p.mute),
                    ),
                )
                .child(chip(&version, true, dark, p))
        };
        let (width, alert, content): (f32, bool, Div) = match (&u.check, &u.phase) {
            (Some(Check::Checking), _) => (
                440.,
                false,
                v_flex()
                    .gap(px(12.))
                    .child(self.update_title(
                        "Checking for updates…",
                        Some(spinner(p).into_any_element()),
                        true,
                        p,
                        cx,
                    ))
                    .child(hint(format!("Installed: Requara {current}"), p)),
            ),
            (Some(Check::UpToDate), _) => (
                440.,
                false,
                v_flex()
                    .gap(px(12.))
                    .child(self.update_title("You're up to date", Some(ok_mark()), true, p, cx))
                    .child(body(format!("Requara {current} is the newest version."), p))
                    .child(hint(
                        "Checked just now. Requara also checks when it starts and once a day.",
                        p,
                    ))
                    .child(footer().child(spacer()).child(self.update_button(
                        "update-ok",
                        Btn::Primary,
                        "OK",
                        None,
                        Some(Act::Close),
                        &u.primary,
                        p,
                        window,
                        cx,
                    ))),
            ),
            (Some(Check::Failed), _) => (
                440.,
                true,
                v_flex()
                    .gap(px(12.))
                    .child(self.update_title(
                        "Couldn't check for updates",
                        Some(err_mark()),
                        true,
                        p,
                        cx,
                    ))
                    .child(body(
                        "Requara could not reach GitHub. Check your connection and try again.",
                        p,
                    ))
                    .child(
                        footer()
                            .child(spacer())
                            .child(self.update_button(
                                "update-close-btn",
                                Btn::Secondary,
                                "Close",
                                None,
                                Some(Act::Close),
                                &u.secondary,
                                p,
                                window,
                                cx,
                            ))
                            .child(self.update_button(
                                "update-recheck",
                                Btn::Primary,
                                "Try again",
                                None,
                                Some(Act::Recheck),
                                &u.primary,
                                p,
                                window,
                                cx,
                            )),
                    ),
            ),
            (None, Phase::Idle | Phase::Available) => {
                let package = u.by_hand();
                let size = u
                    .release
                    .as_ref()
                    .and_then(|r| update::pick_asset(r, u.platform))
                    .map(|a| format!("{} MB", update::megabytes(a.size)));
                let released = u
                    .release
                    .as_ref()
                    .and_then(|r| update::release_date(r.published.as_deref()?))
                    .map(|d| format!("Released {d}"));
                let meta = [released, size.filter(|_| !package)]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · ");
                let versions = chips()
                    .child(spacer())
                    .child(hint(meta, p).font_features(tabular()));
                let why = if u.signed_differently {
                    update::SIGNED_DIFFERENTLY.to_string()
                } else if u.no_file() {
                    update::NO_FILE.to_string()
                } else {
                    u.linux_install.why()
                };
                let why_icon = if u.signed_differently {
                    IconName::ShieldAlert
                } else {
                    IconName::Package
                };
                let note = package.then(|| {
                    h_flex()
                        .items_start()
                        .gap(px(8.))
                        .rounded(px(8.))
                        .bg(p.raise)
                        .px(px(12.))
                        .py(px(10.))
                        .child(div().mt(px(1.)).child(icon(why_icon, 16., p.mute)))
                        .child(body(why.clone(), p).flex_1().min_w_0())
                });
                let install = if package {
                    self.update_button(
                        "update-install",
                        Btn::Primary,
                        "Download",
                        Some((IconName::ExternalLink, false)),
                        Some(Act::Install),
                        &u.primary,
                        p,
                        window,
                        cx,
                    )
                } else {
                    self.update_button(
                        "update-install",
                        Btn::Primary,
                        "Update and install",
                        None,
                        Some(Act::Install),
                        &u.primary,
                        p,
                        window,
                        cx,
                    )
                };
                (
                    520.,
                    false,
                    v_flex()
                        .gap(px(12.))
                        .child(self.update_title("Update available", None, true, p, cx))
                        .child(versions)
                        .child(self.update_notes(if package { 150. } else { 232. }, p, window, cx))
                        .children(note)
                        .child(
                            footer()
                                .child(self.update_button(
                                    "update-skip",
                                    Btn::Ghost,
                                    "Skip this version",
                                    None,
                                    Some(Act::Skip),
                                    &u.left,
                                    p,
                                    window,
                                    cx,
                                ))
                                .child(spacer())
                                .child(self.update_button(
                                    "update-later",
                                    Btn::Secondary,
                                    "Later",
                                    None,
                                    Some(Act::Close),
                                    &u.secondary,
                                    p,
                                    window,
                                    cx,
                                ))
                                .child(install),
                        ),
                )
            }
            (None, Phase::Downloading(pr)) => {
                let (done, total) = (
                    pr.done.load(Ordering::Relaxed),
                    pr.total.load(Ordering::Relaxed),
                );
                let pc = pr.percent();
                (
                    440.,
                    false,
                    v_flex()
                        .gap(px(12.))
                        .child(self.update_title(
                            format!("Downloading Requara {version}"),
                            None,
                            true,
                            p,
                            cx,
                        ))
                        .child(progress_bar(Some(pc), still, p))
                        .child(
                            h_flex()
                                .justify_between()
                                .font_features(tabular())
                                .child(hint(
                                    format!(
                                        "{} of {} MB",
                                        update::megabytes(done),
                                        update::megabytes(total)
                                    ),
                                    p,
                                ))
                                .child(
                                    hint(format!("{pc}%"), p)
                                        .text_color(p.text)
                                        .font_weight(FontWeight::SEMIBOLD),
                                ),
                        )
                        .child(hint(
                            "You can keep working. Close this and the download continues; progress shows in the sidebar.",
                            p,
                        ))
                        .child(footer().child(spacer()).child(self.update_button(
                            "update-cancel",
                            Btn::Secondary,
                            "Cancel",
                            None,
                            Some(Act::Cancel),
                            &u.secondary,
                            p,
                            window,
                            cx,
                        ))),
                )
            }
            (None, Phase::Installing { bytes }) => (
                440.,
                false,
                v_flex()
                    .gap(px(12.))
                    .child(self.update_title(
                        format!("Installing {version}…"),
                        Some(spinner(p).into_any_element()),
                        false,
                        p,
                        cx,
                    ))
                    .child(progress_bar(None, still, p))
                    .child(hint(
                        format!(
                            "Download complete ({} MB). Don't quit Requara until this finishes.",
                            update::megabytes(*bytes)
                        ),
                        p,
                    ))
                    .child(footer().child(spacer()).child(self.update_button(
                        "update-restart",
                        Btn::Primary,
                        "Restart now",
                        None,
                        None,
                        &u.primary,
                        p,
                        window,
                        cx,
                    ))),
            ),
            (None, Phase::Ready(_)) => (
                440.,
                false,
                v_flex()
                    .gap(px(12.))
                    .child(self.update_title("Restart to finish", Some(ok_mark()), true, p, cx))
                    .child(body(
                        format!("Requara {version} is installed. Restart to start using it."),
                        p,
                    ))
                    .child(
                        footer()
                            .child(spacer())
                            .child(self.update_button(
                                "update-later",
                                Btn::Secondary,
                                "Later",
                                None,
                                Some(Act::Close),
                                &u.secondary,
                                p,
                                window,
                                cx,
                            ))
                            .child(self.update_button(
                                "update-restart",
                                Btn::Primary,
                                "Restart now",
                                Some((IconName::RotateCw, true)),
                                Some(Act::Restart),
                                &u.primary,
                                p,
                                window,
                                cx,
                            )),
                    ),
            ),
            (None, Phase::Failed { installing, error }) => {
                let what = if *installing {
                    "installed"
                } else {
                    "downloaded"
                };
                let page = self
                    .update_button(
                        "update-page",
                        Btn::Ghost,
                        "Download from GitHub",
                        Some((IconName::ExternalLink, false)),
                        Some(Act::OpenPage),
                        &u.left,
                        p,
                        window,
                        cx,
                    )
                    .text_color(p.accent_text);
                (
                    440.,
                    true,
                    v_flex()
                        .gap(px(12.))
                        .child(self.update_title("Update failed", Some(err_mark()), true, p, cx))
                        .child(body(
                            format!(
                                "Requara {version} could not be {what}. You are still on {current} and nothing was changed."
                            ),
                            p,
                        ))
                        .child(error_box(error))
                        .child(
                            footer()
                                .child(page)
                                .child(spacer())
                                .child(self.update_button(
                                    "update-close-btn",
                                    Btn::Secondary,
                                    "Close",
                                    None,
                                    Some(Act::Close),
                                    &u.secondary,
                                    p,
                                    window,
                                    cx,
                                ))
                                .child(self.update_button(
                                    "update-retry",
                                    Btn::Primary,
                                    "Try again",
                                    None,
                                    Some(Act::Retry),
                                    &u.primary,
                                    p,
                                    window,
                                    cx,
                                )),
                        ),
                )
            }
        };
        dialog(width, p)
            // `dialog()` caps the height at 76% for dialogs with a scrolling
            // body; here only the notes box scrolls, at its own height.
            .max_h(relative(1.))
            .id("update-dialog")
            .role(if alert {
                Role::AlertDialog
            } else {
                Role::Dialog
            })
            .child(content.focus_trap("update-dialog", &u.trap))
            .into_any_element()
    }

    // ----- screenshots -----

    /// Screenshot mode: one of the update states with the mockup's sample
    /// data (0.2.0), without asking GitHub.
    #[cfg(feature = "screenshot")]
    pub(super) fn shot_update(&mut self, state: &str) {
        const MB: u64 = 1024 * 1024;
        let size = 426 * MB / 10;
        let notes = "## [0.2.0](https://github.com/anilcharles/Requara/compare/desktop-v0.1.3...desktop-v0.2.0) (2026-12-03)\n\n\n### Features\n\n\
* **desktop:** import a collection from an OpenAPI file ([#52](https://github.com/anilcharles/Requara/issues/52)) ([a41c9e2](https://github.com/anilcharles/Requara/commit/a41c9e2))\n\
* **desktop:** response search with ⌘F, with match count ([#50](https://github.com/anilcharles/Requara/issues/50)) ([7be0d14](https://github.com/anilcharles/Requara/commit/7be0d14))\n\
* **desktop:** per-request timeout in Request settings ([#49](https://github.com/anilcharles/Requara/issues/49)) ([19f3a07](https://github.com/anilcharles/Requara/commit/19f3a07))\n\n\n### Bug Fixes\n\n\
* **desktop:** keep the cursor position when a `{{variable}}` is renamed ([#51](https://github.com/anilcharles/Requara/issues/51)) ([c2d88b5](https://github.com/anilcharles/Requara/commit/c2d88b5))\n\
* **desktop:** List users no longer resends the previous page cursor ([#48](https://github.com/anilcharles/Requara/issues/48)) ([5e7710c](https://github.com/anilcharles/Requara/commit/5e7710c))\n\
* **desktop:** build the Linux AppImage again ([#47](https://github.com/anilcharles/Requara/issues/47)) ([c0f9e80](https://github.com/anilcharles/Requara/commit/c0f9e80))\n\
* **desktop:** light theme: status text meets contrast on the tab row ([#46](https://github.com/anilcharles/Requara/issues/46)) ([8a02f6d](https://github.com/anilcharles/Requara/commit/8a02f6d))";
        let asset = |name: &str| update::Asset {
            name: name.into(),
            url: String::new(),
            size,
            digest: None,
        };
        let u = &mut self.updater;
        u.notes = update::parse_notes(notes);
        u.release = Some(Release {
            version: Version::new(0, 2, 0),
            tag: "desktop-v0.2.0".into(),
            published: Some("2026-12-03T10:00:00Z".into()),
            notes: notes.into(),
            assets: vec![
                asset("Requara_0.2.0_aarch64.dmg"),
                asset("Requara_0.2.0_x64.dmg"),
            ],
        });
        // A longer version for the narrow-row check, e.g. 0.1.6-beta.2.
        if let Some(r) = &mut u.release
            && let Some(v) = std::env::var("REQUARA_SHOT_UPDATE_VERSION")
                .ok()
                .and_then(|v| Version::parse(&v))
        {
            r.tag = format!("desktop-v{v}");
            r.version = v;
        }
        let (state, open) = match state.strip_prefix("row-") {
            Some(s) => (s, false),
            None => (state, true),
        };
        let progress = Progress::default();
        progress.total.store(size, Ordering::Relaxed);
        progress.done.store(179 * MB / 10, Ordering::Relaxed);
        u.phase = match state {
            "downloading" => Phase::Downloading(Arc::new(progress)),
            "installing" => Phase::Installing { bytes: size },
            "ready" => Phase::Ready(Installed::Replaced(Default::default())),
            "failed" => Phase::Failed {
                installing: false,
                error: "Connection reset after 17.9 of 42.6 MB (github.com)".into(),
            },
            "uptodate" | "checking" | "checkfailed" => Phase::Idle,
            _ => Phase::Available,
        };
        u.check = match state {
            "checking" => Some(Check::Checking),
            "uptodate" => Some(Check::UpToDate),
            "checkfailed" => Some(Check::Failed),
            _ => None,
        };
        if state == "package" {
            u.platform = Platform::LinuxPackage;
        }
        // The release is past its upload time and has no file for this computer.
        if state == "nofile"
            && let Some(r) = &mut u.release
        {
            r.assets.clear();
        }
        u.signed_differently = state == "signed";
        if open {
            self.dialog = Some(Dialog::Update);
        }
        self.updater.notes_to_top();
    }
}

#[cfg(test)]
mod tests {
    use super::{DISABLED, faded, font_runs};
    use crate::app::tokens;
    use gpui_kit::{Hsla, Rgba, rgb};

    fn hex(c: Hsla) -> [i32; 3] {
        let c = Rgba::from(c);
        [c.r, c.g, c.b].map(|v| (v * 255.).round() as i32)
    }

    fn near(got: Hsla, want: u32) {
        let want = hex(rgb(want).into());
        let got = hex(got);
        assert!(
            got.iter().zip(want).all(|(g, w)| (g - w).abs() <= 2),
            "{got:?} is not {want:?}"
        );
    }

    /// The disabled "Restart now": the whole button at 45% on the dialog, the
    /// label faded once (the owner's decision: the web's colours, dark and light).
    #[test]
    fn a_disabled_primary_button_is_the_design_at_45_percent() {
        for (t, fill, label) in [
            (&tokens::DARK, 0x2B4E85, 0x838384),
            (&tokens::LIGHT, 0xA7CAFF, 0xFFFFFF),
        ] {
            let on = |v: u32| faded(rgb(v).into(), DISABLED, rgb(t.popover).into());
            near(on(t.accent), fill);
            near(on(t.on_accent), label);
        }
    }

    /// Keyboard symbols and arrows go to the system font, everything else
    /// stays in the UI font, and no character is lost or moved.
    #[test]
    fn only_symbols_the_ui_font_lacks_leave_it() {
        assert_eq!(font_runs("⌘F,"), [("⌘", true), ("F,", false)]);
        assert_eq!(font_runs("⇧⌘P"), [("⇧⌘", true), ("P", false)]);
        assert_eq!(
            font_runs("a→b⏎"),
            [("a", false), ("→", true), ("b", false), ("⏎", true)]
        );
        assert_eq!(font_runs("⌥"), [("⌥", true)]);
        // Plain words, accents, punctuation the UI font has, and emoji.
        for word in ["desktop:", "(#52)", "naïve", "“ok”", "0.2.0…", "•", "🎉"] {
            assert_eq!(font_runs(word), [(word, false)], "{word}");
        }
        assert_eq!(font_runs(""), []);
        for word in ["⌘F,", "x⌘", "⌘⌘a⌥b", "é⇧é"] {
            let joined: String = font_runs(word).iter().map(|(t, _)| *t).collect();
            assert_eq!(joined, word);
        }
    }

    #[test]
    fn fading_fully_or_not_at_all_gives_one_of_the_two_colours() {
        let (top, under): (Hsla, Hsla) = (rgb(0x3D8BFF).into(), rgb(0x1E1E20).into());
        near(faded(top, 1., under), 0x3D8BFF);
        near(faded(top, 0., under), 0x1E1E20);
    }
}

#[cfg(test)]
mod offer_tests {
    use super::{Phase, forget_offer};
    use crate::update::{Release, Version};
    use std::sync::Arc;

    fn offered() -> Option<Release> {
        Some(Release {
            version: Version::parse("1.2.0").unwrap(),
            tag: "v1.2.0".into(),
            published: None,
            notes: String::new(),
            assets: Vec::new(),
        })
    }

    #[test]
    fn finding_nothing_drops_an_offered_release() {
        let (mut phase, mut release) = (Phase::Available, offered());
        forget_offer(&mut phase, &mut release);
        assert!(matches!(phase, Phase::Idle));
        assert!(release.is_none());
    }

    #[test]
    fn finding_nothing_keeps_a_download_under_way() {
        let (mut phase, mut release) = (Phase::Downloading(Arc::default()), offered());
        forget_offer(&mut phase, &mut release);
        assert!(matches!(phase, Phase::Downloading(_)));
        assert!(release.is_some());
    }
}
