//! Requara desktop: the enterprise client for a Requara server, built with GPUI.
//!
//! The app holds no data of its own. People connect it to their company's
//! Requara server (self-hosted or hosted), sign in with SSO in the browser,
//! and work with the workspace their team shares.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod app;
mod ask;
mod auth;
mod backup;
mod history;
mod imports;
mod local;
mod local_mocks;
mod mask;
mod move_org;
mod oauth;
mod settings;
mod sigauth;
mod signin;
mod socket;
#[cfg(test)]
mod testutil;
mod time;
mod transport;
mod update;
mod varpatch;
mod workspace;
mod writes;

use gpui_kit::*;

// Icons beyond the component library's default set (Lucide, ISC licence).
gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Activity,
        BookOpen,
        Boxes,
        Check,
        CircleAlert,
        CircleCheck,
        ArrowUp,
        ChevronDown,
        ChevronRight,
        Clock,
        Code,
        CodeXml,
        Cookie,
        Copy,
        Download,
        // The console's Clear, loaded by path.
        Eraser,
        Ellipsis,
        ExternalLink,
        Funnel,
        Globe,
        Info,
        Key,
        // The local workspace ("This computer"), loaded by path: not in `IconName`.
        Laptop,
        Layers,
        Lock,
        LogOut,
        MessageCircleQuestionMark,
        Monitor,
        Moon,
        Package,
        PencilRuler,
        Play,
        Plus,
        RotateCw,
        RotateCcwClock,
        Server,
        Search,
        Send,
        Settings,
        ShieldAlert,
        SlidersHorizontal,
        SlidersVertical,
        SquareTerminal,
        Square,
        SquarePen,
        Sun,
        Trash,
        UserPlus,
        X
    ]
);

/// The component library's icons plus the extra ones above.
struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        // The design's History icon (Lucide "history", ISC licence), not in the kit.
        if path == "icons/history.svg" {
            return Ok(Some(
                include_bytes!("../assets/icons/history.svg")
                    .as_slice()
                    .into(),
            ));
        }
        // The turning arc of the update dialog's spinner.
        if path == "icons/spinner-arc.svg" {
            return Ok(Some(
                include_bytes!("../assets/icons/spinner-arc.svg")
                    .as_slice()
                    .into(),
            ));
        }
        // The update dialog's "current → new" arrow, at the mockup's weight.
        if path == "icons/arrow-thin.svg" {
            return Ok(Some(
                include_bytes!("../assets/icons/arrow-thin.svg")
                    .as_slice()
                    .into(),
            ));
        }
        // The Requara icon for the sidebar header, the web's favicon.svg as shipped.
        if path == "icons/requara.svg" {
            return Ok(Some(
                include_bytes!("../assets/icons/requara.svg")
                    .as_slice()
                    .into(),
            ));
        }
        // The checkbox tick, drawn at the weight of the browser's native one.
        if path == "icons/tick.svg" {
            return Ok(Some(
                include_bytes!("../assets/icons/tick.svg").as_slice().into(),
            ));
        }
        // The Console bar's `</>` (Lucide "code-xml", ISC licence), as on the web.
        if path == "icons/code-xml.svg" {
            return Ok(Some(
                include_bytes!("../assets/icons/code-xml.svg")
                    .as_slice()
                    .into(),
            ));
        }
        // The textarea's resize grip, as the browser draws it under the web's fields.
        if path == "icons/grip-corner.svg" {
            return Ok(Some(
                include_bytes!("../assets/icons/grip-corner.svg")
                    .as_slice()
                    .into(),
            ));
        }
        // The sign-in providers' logos, from branding/provider-logos (#799).
        if let Some(bytes) = signin::logo_asset(path) {
            return Ok(Some(bytes.into()));
        }
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }
    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

/// Writes panics to ~/Library/Logs/Requara/crash.log (or the platform's cache
/// dir), since a windowed app has no terminal to print them to.
fn log_panics() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(dir) = dirs::home_dir()
            .map(|h| h.join("Library/Logs/Requara"))
            .filter(|_| cfg!(target_os = "macos"))
            .or_else(|| dirs::cache_dir().map(|c| c.join("Requara")))
        {
            let _ = std::fs::create_dir_all(&dir);
            let entry = format!(
                "--- Requara {} ---\n{info}\n{}\n\n",
                env!("CARGO_PKG_VERSION"),
                std::backtrace::Backtrace::force_capture()
            );
            use std::io::Write as _;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("crash.log"))
            {
                let _ = f.write_all(entry.as_bytes());
            }
        }
        default(info);
    }));
}

/// Finishes or undoes a "Return to stable" that was cut off (a crash, a
/// quit, the Windows installer), before anything reads the app's data.
fn recover_return() {
    let Some(data) = settings::config_dir() else {
        return;
    };
    for r in backup::recover(&data, &update::Version::current()) {
        match r {
            backup::Recovery::PutBack(aside) => eprintln!(
                "requara: a return to stable didn't finish; the beta data is back (from {})",
                aside.display()
            ),
            backup::Recovery::Dropped(aside) => eprintln!(
                "requara: the return to stable finished; removed the beta data in {}",
                aside.display()
            ),
            // The app opens with the folder closed and says where the data is.
            backup::Recovery::Failed(aside, why) => {
                eprintln!(
                    "requara: a return to stable didn't finish and the beta data couldn't be put back ({why}); it is in {}",
                    aside.display()
                );
                writes::stop(writes::Stop::Stranded(aside));
            }
        }
    }
}

/// Whether this is a screenshot run (only builds with the feature have them).
fn screenshot_run() -> bool {
    settings::screenshot_run()
}

/// One copy of Requara at a time: a second one would read and write the data
/// folder while the first recovers beta data left by a return to stable.
/// `Err` when another copy is open
/// (its process id, when known). A screenshot run takes no lock: its data
/// folder is a throwaway one of its own (`settings::config_dir`), so it
/// never touches the real folder.
fn claim_instance() -> Result<Option<backup::Instance>, Option<u32>> {
    if screenshot_run() {
        return Ok(None);
    }
    let Some(data) = settings::config_dir() else {
        return Ok(None);
    };
    // A restart (macOS) or the Windows installer may start this copy while
    // the old one is still quitting.
    match backup::claim(&data, std::time::Duration::from_secs(5)) {
        Ok(backup::Claim::Ours(instance)) => Ok(Some(instance)),
        Ok(backup::Claim::Taken(pid)) => Err(pid),
        // The app still opens.
        Err(e) => {
            eprintln!("requara: couldn't take the instance lock ({e:#})");
            Ok(None)
        }
    }
}

/// macOS: brings the open copy to the front. False when it couldn't, or when
/// the process isn't Requara (the id in the lock file may be stale and
/// reused by another app): then the "already open" dialog shows.
#[cfg(target_os = "macos")]
fn bring_forward(pid: Option<u32>) -> bool {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    use objc2_foundation::NSBundle;
    let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()) else {
        return false;
    };
    let Some(ours) = NSBundle::mainBundle().bundleIdentifier() else {
        return false;
    };
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid).is_some_and(|app| {
        app.bundleIdentifier()
            .is_some_and(|id| id.isEqualToString(&ours))
            && app.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows)
    })
}

#[cfg(not(target_os = "macos"))]
fn bring_forward(_pid: Option<u32>) -> bool {
    false
}

/// Another copy is open: bring it forward (macOS), or say so, and quit.
fn already_open(pid: Option<u32>) {
    eprintln!("requara: Requara is already open; quitting this copy");
    if bring_forward(pid) {
        return;
    }
    gpui_kit::application().with_assets(AppAssets).run(|cx| {
        gpui_kit::init(cx);
        app::load_fonts(cx);
        let pref = app::ThemePref::parse(settings::Settings::load().theme.as_deref());
        app::apply_theme(pref, None, cx);
        let _ = app::already_open::open(cx);
    });
}

fn main() {
    log_panics();
    #[cfg(feature = "screenshot")]
    if std::env::var("REQUARA_SHOT_DIALOG").as_deref() == Ok("already-open") {
        return shot_already_open();
    }
    // Held until the process ends.
    let _instance = match claim_instance() {
        Ok(instance) => instance,
        Err(pid) => return already_open(pid),
    };
    recover_return();
    let application = gpui_kit::application().with_assets(AppAssets);
    // Links the system opens the app with (requara://signin?server=…) are
    // queued here and handed to the window (see below). Registered before
    // the app starts, so a link that launched it is not missed.
    application.on_open_urls(|urls| {
        if let Ok(mut queue) = app::PENDING_LINKS.lock() {
            queue.extend(urls);
        }
    });
    application.run(|cx| {
        gpui_kit::init(cx);
        app::load_fonts(cx);
        app::init_zoom(cx);
        // Dark by default like the web app, or what was picked in the theme menu.
        let pref = app::ThemePref::parse(settings::Settings::load().theme.as_deref());
        app::apply_theme(pref, None, cx);
        app::bind_keys(cx);

        // Screenshot runs can ask for another window size (REQUARA_SHOT_WIDTH, _HEIGHT).
        let height = std::env::var("REQUARA_SHOT_HEIGHT")
            .ok()
            .filter(|_| cfg!(feature = "screenshot"))
            .and_then(|h| h.parse().ok())
            .unwrap_or(900.);
        let width = std::env::var("REQUARA_SHOT_WIDTH")
            .ok()
            .filter(|_| cfg!(feature = "screenshot"))
            .and_then(|w| w.parse().ok())
            .unwrap_or(1440.);
        let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(app::MIN_WINDOW_W), px(app::MIN_WINDOW_H))),
            titlebar: Some(TitlebarOptions {
                title: Some("Requara".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        #[allow(unused_variables)]
        let (handle, view) = gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| app::RequaraApp::new(window, cx))
        })
        .expect("failed to open the Requara window");
        // The red close button goes the ⌘Q way (#568): local edits are
        // saved, a team tab with edits asks first.
        let _ = handle.update(cx, |_, window, cx| {
            window.on_window_should_close(cx, |_, cx| app::on_close_request(cx));
        });
        cx.activate(true);

        // The queue of links is read a few times a second.
        let weak = view.downgrade();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(250))
                    .await;
                let links = app::PENDING_LINKS
                    .lock()
                    .map(|mut q| std::mem::take(&mut *q))
                    .unwrap_or_default();
                if !links.is_empty()
                    && weak
                        .update(cx, |app, cx| app.open_links(links, cx))
                        .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        #[cfg(feature = "screenshot")]
        if let Ok(path) = std::env::var("REQUARA_SHOT") {
            view.update(cx, |app, cx| app.shot_setup(cx));
            // The end-to-end sign-in check follows the app through this file.
            if let Ok(file) = std::env::var("REQUARA_SHOT_STATE_FILE") {
                let app = view.downgrade();
                cx.spawn(async move |cx| {
                    let mut written = String::new();
                    while let Ok(state) = app.update(cx, |app, _| app.shot_state()) {
                        if state != written && std::fs::write(&file, &state).is_ok() {
                            written = state;
                        }
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(200))
                            .await;
                    }
                })
                .detach();
            }
            cx.spawn(async move |cx| {
                let wait = std::env::var("REQUARA_SHOT_WAIT")
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(3);
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(wait))
                    .await;
                if let Ok(steps) = std::env::var("REQUARA_SHOT_MOUSE") {
                    for step in steps.split(';') {
                        shot_mouse_step(step, handle, cx).await;
                    }
                }
                // Draw first: the picture is of the last frame drawn, and macOS
                // stops asking for frames when the window can't be seen (the
                // display is asleep or locked), which would give a stale one.
                match cx.update_window(handle, |_, window, cx| {
                    let drawn = window.draw(cx);
                    let image = window.render_to_image();
                    drawn.clear(cx);
                    image
                }) {
                    Ok(Ok(image)) => match image.save(&path) {
                        Ok(()) => eprintln!("screenshot saved to {path}"),
                        Err(e) => eprintln!("couldn't save the screenshot: {e}"),
                    },
                    Ok(Err(e)) => eprintln!("couldn't render the window: {e:#}"),
                    Err(e) => eprintln!("the window is gone: {e:#}"),
                }
                std::process::exit(0);
            })
            .detach();
        }
    });
}

/// One step of REQUARA_SHOT_MOUSE, the pointer in a screenshot run: "move:x,y", "down:x,y",
/// "up:x,y", "click:x,y" (window pixels), "key:tab" (a keystroke) or "wait:ms", separated by ";". It sends the app the
/// events a real mouse would, so hover states, tooltips and what a click opens can be in the
/// picture.
#[cfg(feature = "screenshot")]
async fn shot_mouse_step(step: &str, handle: AnyWindowHandle, cx: &mut AsyncApp) {
    let (kind, value) = step.trim().split_once(':').unwrap_or((step, ""));
    if kind == "key" {
        // A keystroke such as "tab", to show what the keyboard focus looks like.
        // `Keystroke::parse` takes a static string, so the keys are named here.
        let key = match value {
            "tab" => Keystroke::parse("tab").ok(),
            "shift-tab" => Keystroke::parse("shift-tab").ok(),
            "enter" => Keystroke::parse("enter").ok(),
            "escape" => Keystroke::parse("escape").ok(),
            _ => None,
        };
        if key.is_none() {
            eprintln!("REQUARA_SHOT_MOUSE: no key \"{value}\" (tab, shift-tab, enter, escape)");
        }
        let sent = cx.update_window(handle, move |_, window, cx| {
            window.draw(cx).clear(cx);
            if let Some(k) = key {
                window.dispatch_keystroke(k, cx);
            }
        });
        if let Err(e) = sent {
            eprintln!("the window is gone: {e:#}");
        }
        return;
    }
    if kind == "wait" {
        let ms = value.parse().unwrap_or(0);
        cx.background_executor()
            .timer(std::time::Duration::from_millis(ms))
            .await;
        return;
    }
    let at = value
        .split_once(',')
        .and_then(|(x, y)| Some(point(px(x.parse().ok()?), px(y.parse().ok()?))));
    let (Some(position), "move" | "down" | "up" | "click") = (at, kind) else {
        eprintln!("REQUARA_SHOT_MOUSE: can't read the step \"{step}\"");
        return;
    };
    let moved = PlatformInput::MouseMove(MouseMoveEvent {
        position,
        ..Default::default()
    });
    let down = PlatformInput::MouseDown(MouseDownEvent {
        position,
        click_count: 1,
        ..Default::default()
    });
    let up = PlatformInput::MouseUp(MouseUpEvent {
        position,
        click_count: 1,
        ..Default::default()
    });
    let events = match kind {
        "move" => vec![moved],
        "down" => vec![down],
        "up" => vec![up],
        _ => vec![moved, down, up],
    };
    for event in events {
        // Each event meets a fresh frame, as it does when the window is on screen.
        let sent = cx.update_window(handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.dispatch_event(event, cx);
        });
        if let Err(e) = sent {
            eprintln!("the window is gone: {e:#}");
        }
    }
}

/// Screenshot run of the "already open" message (REQUARA_SHOT_DIALOG=already-open).
#[cfg(feature = "screenshot")]
fn shot_already_open() {
    gpui_kit::application().with_assets(AppAssets).run(|cx| {
        gpui_kit::init(cx);
        app::load_fonts(cx);
        let pref = app::ThemePref::parse(std::env::var("REQUARA_SHOT_THEME").ok().as_deref());
        app::apply_theme(pref, None, cx);
        let Some(handle) = app::already_open::open(cx) else {
            std::process::exit(1);
        };
        let path = std::env::var("REQUARA_SHOT").unwrap_or_default();
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(2))
                .await;
            match cx.update_window(handle, |_, window, cx| {
                let drawn = window.draw(cx);
                let image = window.render_to_image();
                drawn.clear(cx);
                image
            }) {
                Ok(Ok(image)) => match image.save(&path) {
                    Ok(()) => eprintln!("screenshot saved to {path}"),
                    Err(e) => eprintln!("couldn't save the screenshot: {e}"),
                },
                Ok(Err(e)) => eprintln!("couldn't render the window: {e:#}"),
                Err(e) => eprintln!("the window is gone: {e:#}"),
            }
            std::process::exit(0);
        })
        .detach();
    });
}

#[cfg(test)]
mod tests {
    use super::{AppAssets, AssetSource as _};

    #[test]
    fn the_icons_loaded_by_path_are_bundled() {
        // Not in `IconName`: an icon missing here draws nothing, with no error.
        for path in ["icons/laptop.svg", "icons/history.svg", "icons/tick.svg"] {
            let svg = AppAssets.load(path).unwrap().expect(path);
            assert!(svg.starts_with(b"<svg"), "{path}");
        }
    }
}
