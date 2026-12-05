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
}

/// The folder the app keeps its settings and this computer's requests in.
#[cfg(not(test))]
pub fn config_dir() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("Requara"))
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

    /// Reads the settings file at `path`; a missing or unreadable file gives the defaults.
    fn load_from(path: &Path) -> Self {
        fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let p = path().ok_or_else(|| anyhow::anyhow!("no config directory on this system"))?;
        self.save_to(&p)
    }

    fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(path, serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }
}

/// Turns what a person typed ("requara.acme.com", "http://localhost:5173/")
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
    use super::{Settings, config_dir};
    use std::fs;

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
            server_url: Some("https://requara.acme.com".into()),
            theme: Some("light".into()),
            zoom: Some(120),
        };
        s.save_to(&path).unwrap();
        let back = Settings::load_from(&path);
        assert_eq!(back.server_url, s.server_url);
        assert_eq!(back.theme, s.theme);
        assert_eq!(back.zoom, s.zoom);
    }

    #[test]
    fn save_and_load_use_the_same_file() {
        let s = Settings {
            server_url: Some("http://localhost:8080".into()),
            ..Default::default()
        };
        s.save().unwrap();
        assert_eq!(Settings::load().server_url, s.server_url);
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
    fn normalizes() {
        assert_eq!(
            n("requara.acme.com").as_deref(),
            Some("https://requara.acme.com")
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
            n("localhost.acme.com").as_deref(),
            Some("https://localhost.acme.com")
        );
        assert_eq!(
            n(" http://localhost:5173/ ").as_deref(),
            Some("http://localhost:5173")
        );
        assert_eq!(n(""), None);
        assert_eq!(n("https://"), None);
    }
}
