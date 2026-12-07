//! Requara desktop: the enterprise client for a Requara server, built with GPUI.
//!
//! The app holds no data of its own. People connect it to their company's
//! Requara server (self-hosted or hosted), sign in with SSO in the browser,
//! and work with the workspace their team shares.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod app;
mod auth;
mod backup;
mod local;
mod oauth;
mod settings;
mod sigauth;
#[cfg(test)]
mod testutil;
mod time;
mod update;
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
        ChevronDown,
        ChevronRight,
        Clock,
        CodeXml,
        Cookie,
        Copy,
        Download,
        Ellipsis,
        ExternalLink,
        Funnel,
        Layers,
        Lock,
        LogOut,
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
            backup::Recovery::Busy => {
                eprintln!("requara: another copy is returning to stable; this one saves nothing");
                writes::stop(writes::Stop::Busy);
            }
        }
    }
}

fn main() {
    log_panics();
    recover_return();
    gpui_kit::application().with_assets(AppAssets).run(|cx| {
        gpui_kit::init(cx);
        app::load_fonts(cx);
        app::init_zoom(cx);
        // Dark by default like the web app, or what was picked in the theme menu.
        let pref = app::ThemePref::parse(settings::Settings::load().theme.as_deref());
        app::apply_theme(pref, None, cx);
        app::bind_keys(cx);

        // Screenshot runs can ask for a shorter window (REQUARA_SHOT_HEIGHT).
        let height = std::env::var("REQUARA_SHOT_HEIGHT")
            .ok()
            .filter(|_| cfg!(feature = "screenshot"))
            .and_then(|h| h.parse().ok())
            .unwrap_or(900.);
        let bounds = Bounds::centered(None, size(px(1440.), px(height)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(960.), px(600.))),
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
        // Closing the window mid-return would cut it off; it restarts the app.
        let _ = handle.update(cx, |_, window, cx| {
            window.on_window_should_close(cx, |_, _| !writes::returning());
        });
        cx.activate(true);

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
