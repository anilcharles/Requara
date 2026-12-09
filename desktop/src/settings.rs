//! App settings kept between launches (the server to connect to).
//! The session token is not here: it lives in the OS keychain (see `auth`).

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Settings {
    /// Base URL of the Requara server, e.g. `https://requara.company.com`.
    pub server_url: Option<String>,
    /// "dark" (the default), "light" or "system", as in the web app's theme menu.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// UI zoom in percent, 80 to 150 (100 when unset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<u32>,
    /// The update the person chose to skip, e.g. "0.2.0": not offered again
    /// until a newer one is out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_skip: Option<String>,
    /// When GitHub was last asked for a newer version (Unix seconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_checked: Option<i64>,
    /// "Beta updates": also offer beta releases. `None` (never switched)
    /// follows the installed copy: a beta gets betas, a stable copy doesn't.
    /// Written only when the person flips the switch or returns to stable.
    /// Turning it off never downgrades (a beta copy waits for a newer stable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_betas: Option<bool>,
    /// "Return to stable" finished: the stable version and when its data
    /// was backed up, for the line in Settings after the restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_returned: Option<Returned>,
    /// Keys this build doesn't know (a newer version's): kept when saving.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Returned {
    pub version: String,
    pub taken: i64,
}

/// The folder the app keeps its settings and this computer's requests in.
/// A screenshot run gets a throwaway folder of its own instead, so it never
/// reads, creates, changes or moves anything in the real one.
#[cfg(not(test))]
pub fn config_dir() -> Option<PathBuf> {
    static SHOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    if screenshot_run() {
        return Some(SHOT.get_or_init(shot_dir).clone());
    }
    Some(dirs::config_dir()?.join("Requara"))
}

/// Whether this is a screenshot run (only builds with the feature have them).
pub fn screenshot_run() -> bool {
    cfg!(feature = "screenshot") && std::env::var_os("REQUARA_SHOT").is_some()
}

/// A new, empty folder for one screenshot run, outside the real data folder.
pub fn shot_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "requara-shot-{}-{}",
        std::process::id(),
        crate::workspace::new_id("d")
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Under `cargo test` it is a temporary folder (one per test thread, removed
/// when the thread ends), so no test can read or write the real one.
#[cfg(test)]
pub fn config_dir() -> Option<PathBuf> {
    thread_local! {
        static DIR: tempfile::TempDir = tempfile::Builder::new()
            .prefix("requara-test-")
            .tempdir()
            .expect("a temporary folder for the test");
    }
    Some(DIR.with(|d| d.path().to_path_buf()))
}

fn path() -> Option<PathBuf> {
    Some(config_dir()?.join("settings.json"))
}

impl Settings {
    pub fn load() -> Self {
        path().map(|p| Self::load_from(&p)).unwrap_or_default()
    }

    /// What the file holds. `None` when there is no file, or an empty one
    /// (nothing to lose). A file that can't be read or is not settings is an
    /// error, so a caller can tell "nothing saved yet" from "can't tell".
    fn read_from(p: &Path) -> anyhow::Result<Option<Self>> {
        use anyhow::Context as _;
        let bytes = match fs::read(p) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("couldn't read {}", p.display())),
        };
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(None);
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .with_context(|| format!("{} is not a settings file", p.display()))
    }

    /// For reading only: defaults when the file is missing or can't be used.
    fn load_from(p: &Path) -> Self {
        Self::read_from(p).ok().flatten().unwrap_or_default()
    }

    /// Writes the whole file to a temporary one beside it and renames that
    /// into place, so a crash or a full disk mid-write leaves the old file.
    ///
    /// When `p` is a symbolic link (settings kept in a dotfiles folder), the
    /// file it points to is the one replaced: the link stays a link.
    ///
    /// The new file takes the permissions of the one it replaces, so a file
    /// made private (`0600`) stays private. A hard link is not kept: the other
    /// name keeps the old contents, which is what replacing by rename means.
    fn save_to(&self, p: &Path) -> anyhow::Result<()> {
        use std::io::Write as _;
        let p = &link_target(p)?;
        let (dir, name) = p
            .parent()
            .zip(p.file_name())
            .ok_or_else(|| anyhow::anyhow!("{} is not a file path", p.display()))?;
        fs::create_dir_all(dir)?;
        let bytes = serde_json::to_vec_pretty(self)?;
        let tmp = dir.join(format!(
            ".{}.{}.tmp",
            name.to_string_lossy(),
            std::process::id()
        ));
        let old = fs::metadata(p).ok().map(|m| m.permissions());
        let written = (|| {
            let mut file = create_like(&tmp, old.as_ref())?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            fs::rename(&tmp, p)
        })();
        if written.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        Ok(written?)
    }

    /// Changes the saved settings: reads the file, applies `change` and
    /// writes it back, so one part of the app saving its setting never drops
    /// what another part (the theme, the zoom, the update check) saved since.
    /// Every write goes through here; there is no "save what I hold".
    ///
    /// A file that is there but can't be read as settings is left exactly as
    /// it is and the change is not saved: a person's settings are never
    /// replaced with defaults.
    ///
    /// Nothing is written while Return to stable runs or the data folder is
    /// closed ([`crate::writes`]).
    pub fn update(change: impl FnOnce(&mut Settings)) -> anyhow::Result<()> {
        crate::writes::check()?;
        let p = path().ok_or_else(|| anyhow::anyhow!("no config directory on this system"))?;
        Self::update_at(&p, change)
    }

    /// Return to stable's own change to the restored settings (Beta updates
    /// off, the note for the next start): the one write allowed while it runs.
    pub fn update_for_return(change: impl FnOnce(&mut Settings)) -> anyhow::Result<()> {
        crate::writes::check_for_return()?;
        let p = path().ok_or_else(|| anyhow::anyhow!("no config directory on this system"))?;
        Self::update_at(&p, change)
    }

    /// [`Settings::update`] for callers that carry on either way: a change
    /// that could not be saved is reported on standard error, not dropped
    /// without a word.
    pub fn update_or_log(change: impl FnOnce(&mut Settings)) {
        if let Err(e) = Self::update(change) {
            eprintln!("requara: couldn't save the settings: {e:#}");
        }
    }

    fn update_at(p: &Path, change: impl FnOnce(&mut Settings)) -> anyhow::Result<()> {
        let mut saved = Self::read_from(p)?.unwrap_or_default();
        change(&mut saved);
        saved.save_to(p)
    }
}

/// A new, empty file at `tmp`. With `like` (the permissions of the file it
/// will replace) it is made with those from the start, so what is written to
/// it is never readable by more people than the old file was.
fn create_like(tmp: &Path, like: Option<&fs::Permissions>) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if let Some(like) = like {
        use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
        // A leftover of a crashed run may be in the way, with other permissions.
        let _ = fs::remove_file(tmp);
        let file = options.mode(like.mode() & 0o7777).open(tmp)?;
        // The mode given at creation is cut by the umask; this one is not.
        file.set_permissions(like.clone())?;
        return Ok(file);
    }
    #[cfg(not(unix))]
    let _ = like;
    options.open(tmp)
}

/// The file `p` names once symbolic links are followed. Unlike
/// `fs::canonicalize` this works when the file at the end isn't there yet
/// (the first save through a link into an empty dotfiles folder).
fn link_target(p: &Path) -> anyhow::Result<PathBuf> {
    let mut p = p.to_path_buf();
    // As many hops as the system itself follows before giving up.
    for _ in 0..40 {
        match fs::read_link(&p) {
            // A relative link is relative to the folder the link is in.
            Ok(to) => p = p.parent().map_or(to.clone(), |dir| dir.join(&to)),
            Err(_) => return Ok(p),
        }
    }
    anyhow::bail!("{} is a loop of symbolic links", p.display())
}

/// Turns what a person typed ("requara.fieldline.example", "http://localhost:5173/")
/// into a base URL: adds https:// when no scheme is given, drops the trailing slash.
pub fn normalize_server_url(input: &str) -> Option<String> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    let s = if s.starts_with("http://") || s.starts_with("https://") {
        s.to_string()
    } else {
        // A server on this machine is a local test one, which has no TLS.
        let host = s.split(['/', ':']).next().unwrap_or_default();
        let local = host == "localhost" || host == "127.0.0.1" || s.starts_with("[::1]");
        format!("{}://{s}", if local { "http" } else { "https" })
    };
    let s = s.trim_end_matches('/').to_string();
    url::Url::parse(&s)
        .ok()
        .filter(|u| u.host_str().is_some_and(|h| !h.is_empty()))?;
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::normalize_server_url as n;
    use super::{Settings, config_dir, link_target};
    use std::fs;

    /// #566: a screenshot run loads (and migrates, and saves) its workspace in a
    /// throwaway folder; the real one, with old requests in it, stays as it was.
    #[test]
    fn a_screenshot_run_never_touches_the_real_data_folder() {
        let real = tempfile::tempdir().unwrap();
        let old =
            br#"{"requests":[{"id":"r1","name":"Mine","method":"GET","url":"https://x.test"}]}"#;
        fs::write(real.path().join("requests-v2.json"), old).unwrap();
        let shot = super::shot_dir();
        assert!(!shot.starts_with(real.path()));
        assert_eq!(fs::read_dir(&shot).unwrap().count(), 0, "starts empty");
        let ws = crate::workspace::Workspace::load_from(&shot);
        ws.save_to(&shot).unwrap();
        assert!(shot.join(crate::workspace::FILE).is_file());
        let names: Vec<_> = fs::read_dir(real.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("requests-v2.json")]);
        assert_eq!(fs::read(real.path().join("requests-v2.json")).unwrap(), old);
        let other = super::shot_dir();
        assert_ne!(other, shot, "each run gets its own folder");
        let _ = fs::remove_dir_all(&shot);
        let _ = fs::remove_dir_all(&other);
    }

    fn file() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::Builder::new()
            .prefix("requara-test-")
            .tempdir()
            .unwrap();
        // One level down, so saving also has to create the folder.
        let path = dir.path().join("Requara").join("settings.json");
        (dir, path)
    }

    #[test]
    fn the_config_folder_under_test_is_temporary() {
        let dir = config_dir().unwrap();
        let name = dir.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with("requara-test-"), "{dir:?}");
        if let Some(real) = dirs::config_dir() {
            assert!(
                !dir.starts_with(real),
                "{dir:?} is the real settings folder"
            );
        }
    }

    #[test]
    fn no_file_gives_the_defaults() {
        let (_dir, path) = file();
        let s = Settings::load_from(&path);
        assert_eq!(s.server_url, None);
        assert_eq!(s.theme, None);
        assert_eq!(s.zoom, None);
        // Through the app's own entry point too (the per-test temporary folder).
        assert_eq!(Settings::load().server_url, None);
    }

    #[test]
    fn saved_settings_load_back_the_same() {
        let (_dir, path) = file();
        let s = Settings {
            server_url: Some("https://requara.fieldline.example".into()),
            theme: Some("light".into()),
            zoom: Some(120),
            ..Default::default()
        };
        s.save_to(&path).unwrap();
        let back = Settings::load_from(&path);
        assert_eq!(back.server_url, s.server_url);
        assert_eq!(back.theme, s.theme);
        assert_eq!(back.zoom, s.zoom);
    }

    #[test]
    fn save_and_load_use_the_same_file() {
        Settings::update(|s| s.server_url = Some("http://localhost:8080".into())).unwrap();
        assert_eq!(
            Settings::load().server_url.as_deref(),
            Some("http://localhost:8080")
        );
        assert!(config_dir().unwrap().join("settings.json").is_file());
    }

    #[test]
    fn unset_theme_and_zoom_are_left_out_of_the_file() {
        let (_dir, path) = file();
        Settings::default().save_to(&path).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(v, serde_json::json!({ "server_url": null }));
    }

    #[test]
    fn an_unknown_field_is_ignored() {
        let (_dir, path) = file();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"server_url":"https://a.test","theme":"dark","from_a_newer_build":{"x":[1,2]}}"#,
        )
        .unwrap();
        let s = Settings::load_from(&path);
        assert_eq!(s.server_url.as_deref(), Some("https://a.test"));
        assert_eq!(s.theme.as_deref(), Some("dark"));
    }

    #[test]
    fn a_file_with_only_some_fields_loads() {
        let (_dir, path) = file();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"zoom":90}"#).unwrap();
        let s = Settings::load_from(&path);
        assert_eq!(s.zoom, Some(90));
        assert_eq!(s.server_url, None);
    }

    #[test]
    fn a_corrupt_file_gives_the_defaults_without_panicking() {
        let (_dir, path) = file();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for bad in [
            &b"{\"server_url\": \"https://a.te"[..],
            b"",
            b"not json",
            b"[1,2,3]",
            b"{\"zoom\":\"big\"}",
            &[0xff, 0xfe, 0x00][..],
        ] {
            fs::write(&path, bad).unwrap();
            let s = Settings::load_from(&path);
            assert_eq!(s.server_url, None, "{bad:?}");
            assert_eq!(s.zoom, None, "{bad:?}");
        }
        // A folder where the file should be.
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert_eq!(Settings::load_from(&path).server_url, None);
    }

    #[test]
    fn old_beta_setting_files_still_load() {
        let dir = std::env::temp_dir().join(format!("requara-betas-old-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("settings.json");
        std::fs::write(&p, r#"{"zoom":100}"#).unwrap();
        assert_eq!(Settings::load_from(&p).update_betas, None, "missing key");
        std::fs::write(&p, r#"{"update_betas":true}"#).unwrap();
        assert_eq!(Settings::load_from(&p).update_betas, Some(true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn beta_updates_are_off_by_default_and_kept() {
        let dir = std::env::temp_dir().join(format!("requara-betas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("settings.json");
        Settings::update_at(&p, |s| s.zoom = Some(100)).unwrap();
        assert_eq!(
            Settings::load_from(&p).update_betas,
            None,
            "unset by default"
        );
        let raw = std::fs::read_to_string(&p).unwrap();
        assert!(!raw.contains("update_betas"), "unset is not written");
        Settings::update_at(&p, |s| s.update_betas = Some(true)).unwrap();
        assert_eq!(Settings::load_from(&p).update_betas, Some(true), "kept");
        Settings::update_at(&p, |s| s.update_betas = Some(false)).unwrap();
        assert_eq!(Settings::load_from(&p).update_betas, Some(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_settings_write_keeps_the_other_settings() {
        let dir = std::env::temp_dir().join(format!("requara-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("settings.json");

        // The app starts and holds a copy; the update check then saves its fields.
        Settings::update_at(&p, |s| s.server_url = Some("https://a.example".into())).unwrap();
        let held = Settings::load_from(&p);
        Settings::update_at(&p, |s| {
            s.update_checked = Some(1_796_000_000);
            s.update_skip = Some("0.2.0".into());
            s.zoom = Some(110);
        })
        .unwrap();
        assert_eq!(held.update_checked, None, "the held copy is older");

        // Changing the theme writes only the theme.
        Settings::update_at(&p, |s| s.theme = Some("light".into())).unwrap();
        let s = Settings::load_from(&p);
        assert_eq!(s.theme.as_deref(), Some("light"));
        assert_eq!(s.update_checked, Some(1_796_000_000));
        assert_eq!(s.update_skip.as_deref(), Some("0.2.0"));
        assert_eq!(s.zoom, Some(110));
        assert_eq!(s.server_url.as_deref(), Some("https://a.example"));

        // A key from a newer version is kept too.
        let mut raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        raw["from_a_newer_version"] = serde_json::json!({"a": 1});
        std::fs::write(&p, raw.to_string()).unwrap();
        Settings::update_at(&p, |s| s.theme = Some("dark".into())).unwrap();
        let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(raw["from_a_newer_version"]["a"], 1);
        assert_eq!(raw["update_checked"], 1_796_000_000_i64);
        assert_eq!(raw["theme"], "dark");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("requara-settings-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_settings_file_that_does_not_parse_is_never_replaced() {
        let dir = scratch("broken");
        let p = dir.join("settings.json");
        // Cut short, say by a full disk, or edited by hand.
        for broken in [
            r#"{"server_url": "https://a.example", "theme": "li"#,
            r#"["not", "settings"]"#,
            r#"{"zoom": "big"}"#,
        ] {
            std::fs::write(&p, broken).unwrap();
            let e = Settings::update_at(&p, |s| s.update_checked = Some(1)).unwrap_err();
            assert!(format!("{e:#}").contains("is not a settings file"), "{e:#}");
            assert_eq!(std::fs::read_to_string(&p).unwrap(), broken, "untouched");
            // Reading still works, with defaults.
            assert_eq!(Settings::load_from(&p).server_url, None);
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temp file");

        // No file, or an empty one, has nothing to lose: the change is saved.
        std::fs::remove_file(&p).unwrap();
        Settings::update_at(&p, |s| s.zoom = Some(110)).unwrap();
        assert_eq!(Settings::load_from(&p).zoom, Some(110));
        std::fs::write(&p, " \n").unwrap();
        Settings::update_at(&p, |s| s.zoom = Some(120)).unwrap();
        assert_eq!(Settings::load_from(&p).zoom, Some(120));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_settings_file_stays_a_link() {
        use std::os::unix::fs::symlink;
        let dir = scratch("symlink");
        let (config, dotfiles) = (dir.join("config"), dir.join("dotfiles"));
        std::fs::create_dir_all(&config).unwrap();
        std::fs::create_dir_all(&dotfiles).unwrap();
        let (p, real) = (config.join("settings.json"), dotfiles.join("requara.json"));
        std::fs::write(&real, r#"{"zoom": 110}"#).unwrap();
        // A relative link, through a second link.
        symlink("../dotfiles/requara.json", config.join("hop")).unwrap();
        symlink("hop", &p).unwrap();

        Settings::update_at(&p, |s| s.theme = Some("dark".into())).unwrap();
        assert!(std::fs::symlink_metadata(&p).unwrap().is_symlink());
        assert!(
            std::fs::symlink_metadata(config.join("hop"))
                .unwrap()
                .is_symlink()
        );
        let saved = Settings::load_from(&real);
        assert_eq!(
            (saved.zoom, saved.theme.as_deref()),
            (Some(110), Some("dark"))
        );
        assert_eq!(
            std::fs::read_dir(&dotfiles).unwrap().count(),
            1,
            "no temp file"
        );
        assert_eq!(std::fs::read_dir(&config).unwrap().count(), 2);

        // A link to a file that isn't there yet: the file is made there.
        std::fs::remove_file(&real).unwrap();
        Settings::update_at(&p, |s| s.zoom = Some(90)).unwrap();
        assert!(std::fs::symlink_metadata(&p).unwrap().is_symlink());
        assert_eq!(Settings::load_from(&real).zoom, Some(90));

        // A link that points at itself is an error, not a hang. Asked of the
        // loop guard itself and of a save: reading such a file fails before
        // either is reached, so `update_at` would pass without the guard.
        let round = config.join("round.json");
        symlink("round.json", &round).unwrap();
        for e in [
            link_target(&round).unwrap_err(),
            Settings::default().save_to(&round).unwrap_err(),
        ] {
            assert!(
                format!("{e:#}").contains("is a loop of symbolic links"),
                "{e:#}"
            );
        }
        assert!(Settings::update_at(&round, |s| s.zoom = Some(80)).is_err());
        assert!(std::fs::symlink_metadata(&round).unwrap().is_symlink());
        // Two links that point at each other, too.
        symlink("pong.json", config.join("ping.json")).unwrap();
        symlink("ping.json", config.join("pong.json")).unwrap();
        assert!(link_target(&config.join("ping.json")).is_err());
        // A long chain that ends is followed to its end.
        std::fs::write(config.join("chain-0"), "{}").unwrap();
        for i in 1..=39 {
            symlink(
                format!("chain-{}", i - 1),
                config.join(format!("chain-{i}")),
            )
            .unwrap();
        }
        assert_eq!(
            link_target(&config.join("chain-39")).unwrap(),
            config.join("chain-0")
        );
        assert_eq!(
            std::fs::read_dir(&config).unwrap().count(),
            45,
            "no temp file"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_settings_write_keeps_the_files_permissions() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = scratch("permissions");
        let p = dir.join("settings.json");
        let mode =
            |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;

        // A file made private stays private, and one opened up stays open:
        // the new file has the old one's permissions whatever the umask is.
        for want in [0o600, 0o640, 0o666, 0o400] {
            std::fs::write(&p, r#"{"zoom": 110}"#).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(want)).unwrap();
            Settings::update_at(&p, |s| s.theme = Some("dark".into())).unwrap();
            assert_eq!(mode(&p), want, "{want:o}");
            let s = Settings::load_from(&p);
            assert_eq!((s.zoom, s.theme.as_deref()), (Some(110), Some("dark")));
            std::fs::remove_file(&p).unwrap();
        }

        // Through a link it is the real file's permissions that are kept.
        let real = dir.join("real.json");
        std::fs::write(&real, "{}").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink("real.json", &p).unwrap();
        Settings::update_at(&p, |s| s.zoom = Some(90)).unwrap();
        assert_eq!(mode(&real), 0o600);
        assert!(std::fs::symlink_metadata(&p).unwrap().is_symlink());

        // A leftover temporary file of a crashed run, open to all, is not reused.
        let tmp = dir.join(format!(".real.json.{}.tmp", std::process::id()));
        std::fs::write(&tmp, "old").unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o666)).unwrap();
        Settings::update_at(&p, |s| s.zoom = Some(100)).unwrap();
        assert_eq!(mode(&real), 0o600);
        assert_eq!(Settings::load_from(&real).zoom, Some(100));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "no temp file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_settings_write_that_fails_keeps_the_old_file() {
        let dir = scratch("atomic");
        let p = dir.join("settings.json");
        Settings::update_at(&p, |s| s.server_url = Some("https://a.example".into())).unwrap();
        let before = std::fs::read(&p).unwrap();

        // The write goes to a temporary file and is renamed over the old one:
        // nothing else is left in the folder.
        Settings::update_at(&p, |s| s.zoom = Some(90)).unwrap();
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["settings.json"]);
        assert_ne!(std::fs::read(&p).unwrap(), before);

        // A write that can't finish (the folder can't be written to) fails
        // and leaves the saved file as it was.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let before = std::fs::read(&p).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
            let r = Settings::update_at(&p, |s| s.zoom = Some(150));
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(r.is_err());
            assert_eq!(std::fs::read(&p).unwrap(), before);
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalizes() {
        assert_eq!(
            n("requara.fieldline.example").as_deref(),
            Some("https://requara.fieldline.example")
        );
        assert_eq!(
            n("localhost:8080").as_deref(),
            Some("http://localhost:8080")
        );
        assert_eq!(
            n("127.0.0.1:8080/").as_deref(),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(
            n("localhost.fieldline.example").as_deref(),
            Some("https://localhost.fieldline.example")
        );
        assert_eq!(
            n(" http://localhost:5173/ ").as_deref(),
            Some("http://localhost:5173")
        );
        assert_eq!(n(""), None);
        assert_eq!(n("https://"), None);
    }
}
