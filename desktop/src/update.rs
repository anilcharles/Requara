//! In-app updates: find the newest desktop release on GitHub, download the
//! installer for this computer, check it against the published SHA-256 and
//! put it in place of the running copy.
//!
//! Nothing here touches the UI. Every call blocks, so the app runs them on a
//! background thread (see `app/updater.rs`). A failed or cancelled update
//! leaves the installed copy as it was: the new copy is staged beside it and
//! swapped in with a rename only once it is complete.

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

/// The public repository the releases are published in.
pub const REPO: &str = "anilcharles/Requara";
/// Desktop releases are tagged `desktop-vX.Y.Z` (the server has its own tags).
const TAG_PREFIX: &str = "desktop-v";

/// Tests and development builds only: read the release list from this URL
/// instead of GitHub. With it set, plain http downloads from any host are
/// allowed too (a local fixture). A release build has no such switch: it is
/// compiled without it, so nothing in the environment can point a shipped
/// app at another release list.
#[cfg(any(test, debug_assertions))]
pub const ENV_RELEASES_URL: &str = "REQUARA_UPDATE_RELEASES_URL";
/// Tests and development builds only: replace this app bundle or AppImage
/// instead of the running one. Compiled out of release builds as well.
#[cfg(any(test, debug_assertions))]
pub const ENV_TARGET: &str = "REQUARA_UPDATE_TARGET";

/// How long connecting to a server may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a download may go without a single byte arriving.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// How often a waiting download looks at its cancel flag.
const TICK: Duration = Duration::from_millis(200);
/// The most a download may be when the release does not say its size.
const MAX_DOWNLOAD: u64 = 1024 * 1024 * 1024;
/// Redirects followed for one request. GitHub uses one.
const MAX_REDIRECTS: usize = 5;
/// Files of an update that have not changed for this long belong to a run
/// that crashed, not to one under way.
const STALE_AFTER: Duration = Duration::from_secs(60 * 60);
/// How long a release's upload jobs get to add this platform's installer.
/// After that the file is taken to be missing for good (see [`newest_release`]).
const UPLOAD_GRACE: Duration = Duration::from_secs(6 * 60 * 60);

/// The system tools the macOS install uses, by full path: a program of the
/// same name earlier on `PATH` is never run in their place.
const CODESIGN: &str = "/usr/bin/codesign";
const SECURITY: &str = "/usr/bin/security";
const HDIUTIL: &str = "/usr/bin/hdiutil";
const DITTO: &str = "/usr/bin/ditto";

// ----- versions -----

/// An `X.Y.Z` version, with an optional pre-release tag (`0.1.6-beta.1`).
/// Ordered as semver orders them: `0.1.6-beta.1 < 0.1.6-beta.2 < 0.1.6`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// Empty for a stable release.
    pub pre: semver::Prerelease,
}

impl Version {
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
            pre: semver::Prerelease::EMPTY,
        }
    }

    /// Parses `X.Y.Z` or `X.Y.Z-pre`; build metadata (`+…`) is refused.
    pub fn parse(s: &str) -> Option<Self> {
        let v = semver::Version::parse(s.trim()).ok()?;
        v.build.is_empty().then_some(Self {
            major: v.major,
            minor: v.minor,
            patch: v.patch,
            pre: v.pre,
        })
    }

    /// Whether this is a pre-release (a beta).
    pub fn is_pre(&self) -> bool {
        !self.pre.is_empty()
    }

    /// The version this build was compiled as. Cargo checks the package
    /// version is semver, so this always parses; 0.0.0 is only a fallback.
    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Self::new(0, 0, 0))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if self.is_pre() {
            write!(f, "-{}", self.pre)?;
        }
        Ok(())
    }
}

// ----- releases -----

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// `sha256:<hex>` as GitHub publishes it, when it does.
    pub digest: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub tag: String,
    /// When it was published, as GitHub gives it (`2026-12-03T10:00:00Z`).
    pub published: Option<String>,
    /// The release notes: release-please markdown.
    pub notes: String,
    pub assets: Vec<Asset>,
}

impl Release {
    /// The release's page on GitHub. Built from the tag, never taken from the
    /// response, so the app only ever opens a github.com address.
    pub fn page_url(&self) -> String {
        format!("https://github.com/{REPO}/releases/tag/{}", self.tag)
    }
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<RawAsset>,
}

#[derive(Deserialize)]
struct RawAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

/// The newest published desktop release in GitHub's release list (JSON), by
/// version. Drafts, pre-releases and other components' tags are skipped.
///
/// Where the app installs the update itself, a release without this
/// platform's file is skipped at first: a release is published first and its
/// installers are uploaded by later jobs, so for a while the newest one has
/// nothing to download. An older release that has the file is offered instead.
///
/// Once such a release is older than [`UPLOAD_GRACE`] (`now` is seconds since
/// 1970) the file is not coming, say because that platform's job failed. The
/// release is then offered anyway, and the dialog sends the person to the
/// release page ([`NO_FILE`]) instead of saying "You're up to date" for good.
#[cfg(test)]
pub fn newest_release(json: &str, platform: Platform, now: i64) -> Result<Option<Release>> {
    newest_release_with(json, platform, now, false)
}

/// Whether the check counts betas: the "Beta updates" setting when the
/// person set it, otherwise the installed copy's kind (a beta copy follows
/// betas, a stable copy doesn't).
pub fn follows_betas(setting: Option<bool>, installed: &Version) -> bool {
    setting.unwrap_or_else(|| installed.is_pre())
}

/// [`newest_release`], also counting pre-releases (betas) when `betas` is
/// set: a beta copy is offered newer betas and the stable release after them;
/// a stable copy is never offered a beta.
pub fn newest_release_with(
    json: &str,
    platform: Platform,
    now: i64,
    betas: bool,
) -> Result<Option<Release>> {
    let raw: Vec<RawRelease> =
        serde_json::from_str(json).context("the release list is not what GitHub sends")?;
    Ok(raw
        .into_iter()
        .filter(|r| !r.draft && (betas || !r.prerelease))
        .filter_map(|r| {
            let version = Version::parse(r.tag_name.strip_prefix(TAG_PREFIX)?)?;
            if version.is_pre() && !betas {
                return None;
            }
            Some(Release {
                version,
                tag: r.tag_name,
                published: r.published_at,
                notes: r.body.unwrap_or_default(),
                assets: r
                    .assets
                    .into_iter()
                    .map(|a| Asset {
                        name: a.name,
                        url: a.browser_download_url,
                        size: a.size,
                        digest: a.digest,
                    })
                    .collect(),
            })
        })
        .filter(|r| {
            !platform.self_updates()
                || pick_asset(r, platform).is_some()
                || published_before(r, now - UPLOAD_GRACE.as_secs() as i64)
        })
        .max_by(|a, b| a.version.cmp(&b.version)))
}

/// Whether `release` says when it was published and that was before `then`
/// (seconds since 1970). A release without a readable date is not "before".
fn published_before(release: &Release, then: i64) -> bool {
    release
        .published
        .as_deref()
        .and_then(|p| p.parse::<jiff::Timestamp>().ok())
        .is_some_and(|p| p.as_second() < then)
}

/// What the dialog says when a release has no installer for this platform
/// and is past the time one would have been uploaded.
pub const NO_FILE: &str = "This release has no installer for this computer, so Requara can't install it. Download the new version from the release page.";

/// Where releases come from. A release build only has `GitHub`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The repository's releases on GitHub: https only, downloads only from
    /// this repository's release files, redirects only to GitHub's hosts.
    GitHub,
    /// Tests and development builds only: a release list at this URL, with
    /// downloads from wherever it says (a local fixture over plain http).
    #[cfg(any(test, debug_assertions))]
    Fixture(String),
}

impl Source {
    /// GitHub, unless a test or development build is pointed at a fixture.
    pub fn current() -> Self {
        #[cfg(any(test, debug_assertions))]
        if let Some(url) = std::env::var(ENV_RELEASES_URL)
            .ok()
            .filter(|s| !s.is_empty())
        {
            return Source::Fixture(url);
        }
        Source::GitHub
    }

    /// Where the release list is read from.
    pub fn releases_url(&self) -> String {
        match self {
            // The newest 100 releases of all components (server and desktop
            // share the list). The newest desktop release is always among
            // them unless 100 server releases come out after it; page through
            // the list if that ever becomes possible.
            Source::GitHub => {
                format!("https://api.github.com/repos/{REPO}/releases?per_page=100")
            }
            #[cfg(any(test, debug_assertions))]
            Source::Fixture(url) => url.clone(),
        }
    }

    /// Whether the GitHub-only rules apply.
    fn strict(&self) -> bool {
        matches!(self, Source::GitHub)
    }
}

/// Whether `url` is https on the standard port, without a user name or
/// password in it.
fn plain_https(url: &url::Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
}

/// Whether a redirect to `url` is followed: https to GitHub's own hosts.
/// GitHub answers a release download on github.com with a redirect to
/// `release-assets.githubusercontent.com` (checked 2026-12-05; before that
/// it was `objects.githubusercontent.com`).
pub fn redirect_allowed(url: &url::Url) -> bool {
    plain_https(url)
        && url.host_str().is_some_and(|h| {
            h == "github.com" || h == "api.github.com" || h.ends_with(".githubusercontent.com")
        })
}

/// Fails unless `url` is one of this repository's release files on GitHub:
/// `https://github.com/<REPO>/releases/download/…`.
pub fn check_download_url(url: &url::Url) -> Result<()> {
    if url.scheme() != "https" {
        bail!("the download address is not https ({url})");
    }
    let ours = plain_https(url)
        && url.host_str() == Some("github.com")
        && url
            .path()
            .strip_prefix(&format!("/{REPO}/releases/download/"))
            .is_some_and(|rest| !rest.is_empty());
    if !ours {
        bail!("the download address is not one of Requara's release files on GitHub ({url})");
    }
    Ok(())
}

fn http(source: &Source, timeout: Option<Duration>) -> Result<reqwest::blocking::Client> {
    let mut builder = reqwest::blocking::Client::builder()
        .user_agent(concat!("Requara-desktop/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(CONNECT_TIMEOUT)
        // A connection whose other end is gone is noticed and closed.
        .tcp_keepalive(Duration::from_secs(30))
        .timeout(timeout);
    if source.strict() {
        builder = builder
            .https_only(true)
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() > MAX_REDIRECTS {
                    attempt.error("too many redirects")
                } else if redirect_allowed(attempt.url()) {
                    attempt.follow()
                } else {
                    let to = attempt.url().host_str().unwrap_or("another address");
                    let message = format!("redirected to {to}, which is not GitHub");
                    attempt.error(message)
                }
            }));
    }
    Ok(builder.build()?)
}

/// Asks `source` for the release list. Returns the newest desktop release
/// `platform` can use when it is newer than `current`, and `None` when this
/// copy is up to date. Betas are offered only when `betas` (the "Beta
/// updates" switch) is on; with it off a beta copy is offered the next stable
/// release and never an older one.
pub fn check(
    source: &Source,
    current: Version,
    platform: Platform,
    betas: bool,
) -> Result<Option<Release>> {
    let (body, now) = release_list(source)?;
    offer(&body, platform, now, &current, betas)
}

/// The release list from `source`, and the time now (Unix seconds).
fn release_list(source: &Source) -> Result<(String, i64)> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let body = http(source, Some(Duration::from_secs(30)))?
        .get(source.releases_url())
        .header("Accept", "application/vnd.github+json")
        .send()?
        .error_for_status()?
        .text()?;
    Ok((body, now))
}

/// "Return to stable": the newest stable release for `platform`, even when
/// it is older than this copy (a beta).
pub fn newest_stable(source: &Source, platform: Platform) -> Result<Option<Release>> {
    let (body, now) = release_list(source)?;
    newest_release_with(&body, platform, now, false)
}

/// What [`check`] offers from the release list `json`: the newest release
/// for `platform` (betas only when `betas` is on), and only when it is newer
/// than `current`, so nothing is ever a downgrade.
fn offer(
    json: &str,
    platform: Platform,
    now: i64,
    current: &Version,
    betas: bool,
) -> Result<Option<Release>> {
    Ok(newest_release_with(json, platform, now, betas)?.filter(|r| r.version > *current))
}

// ----- which download fits this computer -----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    MacArm,
    MacIntel,
    Windows,
    /// Linux x86_64, running from its own AppImage (see [`appimage_of`]).
    AppImage,
    /// Linux, any other copy (.deb, pacman, the tar.gz, an AppImage for
    /// another processor): it can't replace itself. [`LinuxInstall`] says which.
    LinuxPackage,
}

/// The AppImage file `exe` runs from: `$APPIMAGE`, but only when `exe` is
/// inside that AppImage's mount (`$APPDIR`).
///
/// `$APPIMAGE` alone proves nothing: every program started from an AppImage
/// inherits it. A .deb Requara opened from, say, an AppImage file manager
/// would otherwise take that app's file for its own and replace it.
pub fn appimage_of(
    exe: &Path,
    appimage: Option<std::ffi::OsString>,
    appdir: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let appimage = PathBuf::from(appimage.filter(|s| !s.is_empty())?);
    let appdir = fs::canonicalize(appdir.filter(|s| !s.is_empty())?).ok()?;
    let exe = fs::canonicalize(exe).ok()?;
    (appimage.is_absolute() && exe != appdir && exe.starts_with(&appdir)).then_some(appimage)
}

/// The AppImage file this copy runs from, if it does.
fn own_appimage() -> Option<PathBuf> {
    appimage_of(
        &std::env::current_exe().ok()?,
        std::env::var_os("APPIMAGE"),
        std::env::var_os("APPDIR"),
    )
}

/// Which kind of copy a [`Platform::LinuxPackage`] is, for the dialog's
/// explanation of why it can't update itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinuxInstall {
    Deb,
    Pacman,
    /// An AppImage for a processor the releases have no AppImage for.
    AppImage,
    /// Anything else: the tar.gz, or a copy built from source.
    Other,
}

impl LinuxInstall {
    pub fn current() -> Self {
        // Elsewhere only the design fixture shows this: the approved wording.
        if !cfg!(target_os = "linux") {
            return LinuxInstall::Deb;
        }
        let exe = std::env::current_exe().unwrap_or_default();
        let exe = fs::canonicalize(&exe).unwrap_or(exe);
        Self::detect(
            &exe,
            own_appimage().is_some(),
            Path::new("/var/lib/pacman").exists(),
            Path::new("/var/lib/dpkg").exists(),
        )
    }

    /// `pacman` and `dpkg`: whether that package manager is on this system.
    pub fn detect(exe: &Path, appimage: bool, pacman: bool, dpkg: bool) -> Self {
        // Packages install under /usr; /usr/local and everywhere else is
        // where a person puts things by hand.
        let packaged = exe.starts_with("/usr") && !exe.starts_with("/usr/local");
        match (appimage, packaged) {
            (true, _) => LinuxInstall::AppImage,
            (false, true) if pacman && !dpkg => LinuxInstall::Pacman,
            (false, true) if dpkg => LinuxInstall::Deb,
            _ => LinuxInstall::Other,
        }
    }

    /// The dialog's line on why this copy is updated by hand.
    pub fn why(self) -> String {
        match self {
            LinuxInstall::Deb | LinuxInstall::Pacman => {
                let how = if self == LinuxInstall::Pacman {
                    "pacman"
                } else {
                    ".deb"
                };
                format!(
                    "This copy was installed as a system package ({how}), so Requara can't replace it. Download the new package from the release page and install it the same way."
                )
            }
            LinuxInstall::AppImage => format!(
                "This copy is an AppImage for a processor ({}) that releases have no AppImage for, so Requara can't replace it. Download the new version from the release page.",
                std::env::consts::ARCH
            ),
            LinuxInstall::Other => "This copy was not installed from an AppImage, so Requara can't replace it. Download the new version from the release page and install it the same way.".to_string(),
        }
    }
}

impl Platform {
    pub fn current() -> Self {
        Self::detect(
            std::env::consts::OS,
            std::env::consts::ARCH,
            own_appimage().is_some(),
        )
    }

    /// `appimage`: whether this copy runs from its own AppImage.
    pub fn detect(os: &str, arch: &str, appimage: bool) -> Self {
        match (os, arch) {
            ("macos", "aarch64") => Platform::MacArm,
            ("macos", _) => Platform::MacIntel,
            ("windows", _) => Platform::Windows,
            (_, "x86_64") if appimage => Platform::AppImage,
            _ => Platform::LinuxPackage,
        }
    }

    /// Whether the app can install the update itself.
    pub fn self_updates(self) -> bool {
        self != Platform::LinuxPackage
    }

    /// How this platform's installer file name ends.
    fn asset_suffix(self) -> Option<&'static str> {
        match self {
            Platform::MacArm => Some("_aarch64.dmg"),
            Platform::MacIntel => Some("_x64.dmg"),
            Platform::Windows => Some("_x64-setup.exe"),
            Platform::AppImage => Some("_x86_64.AppImage"),
            Platform::LinuxPackage => None,
        }
    }
}

/// The release's download for `platform`, e.g. `Requara_0.2.0_aarch64.dmg`.
pub fn pick_asset(release: &Release, platform: Platform) -> Option<&Asset> {
    let suffix = platform.asset_suffix()?;
    release
        .assets
        .iter()
        .find(|a| a.name.to_ascii_lowercase().starts_with("requara_") && a.name.ends_with(suffix))
}

// ----- download -----

/// Shared between the download thread and the UI.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
}

impl Progress {
    /// 0 to 100.
    pub fn percent(&self) -> u32 {
        percent(
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }
}

pub fn percent(done: u64, total: u64) -> u32 {
    (done.min(total) * 100).checked_div(total).unwrap_or(0) as u32
}

#[derive(Debug)]
pub enum DownloadError {
    Cancelled,
    Failed(String),
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// What the dialog says when a release publishes no checksum for its file.
pub const NO_CHECKSUM: &str = "the release has no checksum, so the download can't be checked";

/// The SHA-256 (hex) in GitHub's `digest` field. A release without one, or
/// with one in a form this build can't check, is an error: a download that
/// can't be checked is never installed.
fn wanted_sha256(expected: Option<&str>) -> Result<&str> {
    let Some(expected) = expected.map(str::trim).filter(|s| !s.is_empty()) else {
        bail!(NO_CHECKSUM);
    };
    let Some(want) = expected.strip_prefix("sha256:") else {
        bail!(
            "the release's checksum ({expected}) is not SHA-256, so the download can't be checked"
        );
    };
    Ok(want)
}

/// Checks a file's SHA-256 (hex) against GitHub's `digest` field. No digest,
/// a digest that differs, or one in a form this build can't check, is an
/// error.
pub fn verify_digest(expected: Option<&str>, actual_hex: &str) -> Result<()> {
    let want = wanted_sha256(expected)?;
    if !want.eq_ignore_ascii_case(actual_hex) {
        bail!(
            "the download doesn't match the checksum published with the release (expected {want}, got {actual_hex})"
        );
    }
    Ok(())
}

/// Where downloads are kept until they are installed.
#[cfg(not(test))]
pub fn download_dir() -> Result<PathBuf> {
    Ok(dirs::cache_dir()
        .ok_or_else(|| anyhow!("no cache directory on this system"))?
        .join("Requara")
        .join("updates"))
}

/// Under `cargo test`, inside the test's temporary folder, never the real cache.
#[cfg(test)]
pub fn download_dir() -> Result<PathBuf> {
    Ok(crate::settings::config_dir()
        .ok_or_else(|| anyhow!("no test folder"))?
        .join("updates"))
}

/// Removes what earlier downloads left in `dir`: finished files, and the
/// part files of downloads that stopped without cleaning up. A part file
/// written to within the last hour is left alone: it may be a download that
/// is still running (each removes its own file when it ends).
pub fn clear_downloads(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            // An empty folder a disk image was mounted on.
            let _ = fs::remove_dir(&path);
        } else if path.extension().is_none_or(|e| e != "part") || stale(&meta) {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Whether a file was last changed long enough ago to be a leftover.
fn stale(meta: &fs::Metadata) -> bool {
    meta.modified()
        .ok()
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age >= STALE_AFTER)
}

/// Counts this process's downloads, so each has its own part file.
static DOWNLOADS: AtomicU64 = AtomicU64::new(0);

/// A part file no other download uses: `<name>.<pid>-<n>.part`.
fn part_path(dir: &Path, name: &Path) -> PathBuf {
    dir.join(format!(
        "{}.{}-{}.part",
        name.to_string_lossy(),
        std::process::id(),
        DOWNLOADS.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Downloads `asset` into `dir` and returns the file. The file only exists
/// under its final name once it is complete and its checksum matched. The
/// download writes to a part file of its own and removes only that one.
pub fn download(
    asset: &Asset,
    dir: &Path,
    progress: &Progress,
    source: &Source,
) -> Result<PathBuf, DownloadError> {
    download_with(asset, dir, progress, source, READ_TIMEOUT)
}

/// [`download`], failing when no byte arrives for `idle`.
fn download_with(
    asset: &Asset,
    dir: &Path,
    progress: &Progress,
    source: &Source,
    idle: Duration,
) -> Result<PathBuf, DownloadError> {
    let name = Path::new(&asset.name)
        .file_name()
        .map(PathBuf::from)
        .ok_or_else(|| DownloadError::Failed("the release's file has no name".into()))?;
    let dest = dir.join(&name);
    let part = part_path(dir, &name);
    let result = download_to(asset, &part, progress, source, idle);
    match result {
        Ok(()) => fs::rename(&part, &dest).map(|()| dest).map_err(|e| {
            let _ = fs::remove_file(&part);
            DownloadError::Failed(format!("couldn't keep the download: {e}"))
        }),
        Err(e) => {
            let _ = fs::remove_file(&part);
            Err(e)
        }
    }
}

/// What the thread talking to the server tells the download.
enum Received {
    /// The answer has started; the length it announces, if any.
    Started(Option<u64>),
    Bytes(Vec<u8>),
    End,
    Failed(String),
}

fn download_to(
    asset: &Asset,
    part: &Path,
    progress: &Progress,
    source: &Source,
    idle: Duration,
) -> Result<(), DownloadError> {
    let fail = |m: String| DownloadError::Failed(m);
    let url =
        url::Url::parse(&asset.url).map_err(|e| fail(format!("bad download address: {e}")))?;
    if source.strict() {
        check_download_url(&url).map_err(|e| fail(format!("{e}")))?;
    } else if !matches!(url.scheme(), "http" | "https") {
        return Err(fail(format!(
            "the download address is not https ({})",
            asset.url
        )));
    }
    // Before anything is fetched: a file that can't be checked is not wanted.
    wanted_sha256(asset.digest.as_deref()).map_err(|e| fail(format!("{e}")))?;
    if progress.cancel.load(Ordering::Relaxed) {
        return Err(DownloadError::Cancelled);
    }
    let host = url.host_str().unwrap_or("the server").to_string();
    if let Some(dir) = part.parent() {
        fs::create_dir_all(dir)
            .map_err(|e| fail(format!("couldn't create {}: {e}", dir.display())))?;
    }
    let limit = if asset.size > 0 {
        asset.size
    } else {
        MAX_DOWNLOAD
    };
    progress.total.store(asset.size, Ordering::Relaxed);
    progress.done.store(0, Ordering::Relaxed);
    let mut file =
        fs::File::create(part).map_err(|e| fail(format!("couldn't write the download: {e}")))?;

    // The request and every read block, and a blocked read can't be
    // interrupted. So they run on a thread of their own, and this one waits
    // for what it sends: that is where a cancel is seen at once and where a
    // connection gone quiet runs out of time. A thread left blocked ends when
    // its connection does; nothing it sends after this returns is used.
    let client = http(source, None).map_err(|e| fail(format!("{e:#} ({host})")))?;
    let (tx, rx) = mpsc::sync_channel::<Received>(8);
    std::thread::Builder::new()
        .name("requara-update-download".into())
        .spawn(move || {
            let sent = client
                .get(url)
                .send()
                .and_then(reqwest::blocking::Response::error_for_status);
            let mut resp = match sent {
                Ok(resp) => resp,
                Err(e) => {
                    let e = anyhow::Error::from(e);
                    let _ = tx.send(Received::Failed(format!("{e:#}")));
                    return;
                }
            };
            if tx.send(Received::Started(resp.content_length())).is_err() {
                return;
            }
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let message = match resp.read(&mut buf) {
                    Ok(0) => Received::End,
                    Ok(n) => Received::Bytes(buf[..n].to_vec()),
                    Err(e) => Received::Failed(e.to_string()),
                };
                let last = !matches!(message, Received::Bytes(_));
                if tx.send(message).is_err() || last {
                    return;
                }
            }
        })
        .map_err(|e| fail(format!("couldn't start the download: {e}")))?;

    let mut hasher = Sha256::new();
    let mut done = 0u64;
    let mut total = asset.size;
    let mut started = false;
    let mut heard = Instant::now();
    loop {
        if progress.cancel.load(Ordering::Relaxed) {
            return Err(DownloadError::Cancelled);
        }
        let so_far = |done: u64| format!("{} of {} MB", megabytes(done), megabytes(total));
        let received = match rx.recv_timeout(TICK) {
            Ok(received) => received,
            Err(mpsc::RecvTimeoutError::Timeout) if heard.elapsed() < idle => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let quiet = idle.as_secs();
                return Err(fail(if started {
                    format!(
                        "no data for {quiet} seconds after {} ({host})",
                        so_far(done)
                    )
                } else {
                    format!("no answer for {quiet} seconds ({host})")
                }));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(fail(format!(
                    "the download stopped after {} ({host})",
                    so_far(done)
                )));
            }
        };
        heard = Instant::now();
        match received {
            Received::Started(length) => {
                started = true;
                total = length.filter(|n| *n > 0).unwrap_or(asset.size);
                progress.total.store(total, Ordering::Relaxed);
            }
            Received::Bytes(bytes) => {
                done += bytes.len() as u64;
                // More than the release says is not the release's file.
                if done > limit {
                    return Err(fail(format!(
                        "the download is larger than the release says ({} MB) ({host})",
                        megabytes(limit)
                    )));
                }
                hasher.update(&bytes);
                file.write_all(&bytes)
                    .map_err(|e| fail(format!("couldn't write the download: {e}")))?;
                progress.done.store(done, Ordering::Relaxed);
            }
            Received::End => break,
            Received::Failed(e) if started => {
                return Err(fail(format!("{e} after {} ({host})", so_far(done))));
            }
            Received::Failed(e) => return Err(fail(format!("{e} ({host})"))),
        }
    }
    if asset.size > 0 && done != asset.size {
        return Err(fail(format!(
            "the download stopped after {} of {} MB ({host})",
            megabytes(done),
            megabytes(asset.size)
        )));
    }
    verify_digest(asset.digest.as_deref(), &hex(&hasher.finalize()))
        .map_err(|e| fail(format!("{e}")))?;
    // On the disk before it gets its final name.
    file.flush()
        .and_then(|()| file.sync_all())
        .map_err(|e| fail(format!("couldn't write the download: {e}")))
}

/// Bytes as megabytes with one decimal, like the release page: `42.6`.
pub fn megabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1024. * 1024.))
}

/// `2026-12-03T10:00:00Z` as `3 Dec 2026`.
pub fn release_date(published: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let date = published.get(..10)?;
    let mut parts = date.split('-');
    let year: u32 = parts.next()?.parse().ok()?;
    let month: usize = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    let month = MONTHS.get(month.checked_sub(1)?)?;
    (1..=31)
        .contains(&day)
        .then(|| format!("{day} {month} {year}"))
}

// ----- install -----

/// What "Restart now" has to do once an update is in place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Installed {
    /// The new copy is where the old one was: start it and quit.
    Replaced(PathBuf),
    /// Windows: the installer replaces the app once it has quit, then starts it.
    RunInstaller(PathBuf),
}

/// The copy of the app an update replaces: the running app bundle on macOS,
/// the AppImage file on Linux.
pub fn install_target(platform: Platform) -> Result<PathBuf> {
    #[cfg(any(test, debug_assertions))]
    if let Some(t) = std::env::var_os(ENV_TARGET).filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(t));
    }
    match platform {
        Platform::MacArm | Platform::MacIntel => {
            let exe = std::env::current_exe()?;
            bundle_of(&exe).ok_or_else(|| {
                anyhow!(
                    "Requara is not running from an app bundle ({}), so there is nothing to replace",
                    exe.display()
                )
            })
        }
        Platform::AppImage => {
            own_appimage().ok_or_else(|| anyhow!("Requara is not running from an AppImage"))
        }
        Platform::Windows | Platform::LinuxPackage => {
            bail!("this install is not replaced in place")
        }
    }
}

/// `/Applications/Requara.app` for `/Applications/Requara.app/Contents/MacOS/requara`.
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    (macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && bundle.extension()? == "app")
        .then(|| bundle.to_path_buf())
}

/// Puts the downloaded `file` in place. `target` is from [`install_target`]
/// (not used on Windows, where the installer does the work at restart).
pub fn install(platform: Platform, file: &Path, target: Option<&Path>) -> Result<Installed> {
    let need = || target.ok_or_else(|| anyhow!("no install location"));
    match platform {
        Platform::MacArm | Platform::MacIntel => {
            let target = need()?;
            install_dmg(file, target)?;
            Ok(Installed::Replaced(target.to_path_buf()))
        }
        Platform::AppImage => {
            let target = need()?;
            install_appimage(file, target)?;
            Ok(Installed::Replaced(target.to_path_buf()))
        }
        Platform::Windows => Ok(Installed::RunInstaller(file.to_path_buf())),
        Platform::LinuxPackage => bail!("this copy was installed as a system package"),
    }
}

/// A name beside `target` for a copy in progress or the copy being replaced.
fn sibling(target: &Path, tag: &str) -> Result<PathBuf> {
    let (dir, name) = target
        .parent()
        .zip(target.file_name())
        .ok_or_else(|| anyhow!("{} is not an install location", target.display()))?;
    Ok(dir.join(format!(
        ".{}.{tag}-{}",
        name.to_string_lossy(),
        std::process::id()
    )))
}

/// Fails with the reason when a new copy can't be written beside `target`.
fn check_writable(target: &Path) -> Result<()> {
    let probe = sibling(target, "probe")?;
    let dir = probe.parent().unwrap_or(Path::new("."));
    match fs::File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(e) => bail!(
            "Requara can't write to {} ({e}). Move the app somewhere you can change, or install the update by hand.",
            dir.display()
        ),
    }
}

fn run(cmd: &mut Command, what: &str) -> Result<()> {
    let out = cmd
        .output()
        .with_context(|| format!("couldn't run {what}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = err.trim();
        let said = if err.is_empty() {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        } else {
            err.to_string()
        };
        let said = if said.is_empty() {
            "no output".into()
        } else {
            said
        };
        bail!("{what} failed ({}): {said}", out.status);
    }
    Ok(())
}

/// Swaps a complete `staged` copy in for `target`. If the swap can't be
/// finished the old copy is put back, so `target` is never left missing.
fn swap_in(staged: &Path, target: &Path) -> Result<()> {
    if !target.exists() {
        return fs::rename(staged, target)
            .with_context(|| format!("couldn't put the new copy at {}", target.display()));
    }
    let old = sibling(target, "old")?;
    remove_any(&old);
    fs::rename(target, &old)
        .with_context(|| format!("couldn't move the installed copy at {}", target.display()))?;
    if let Err(e) = fs::rename(staged, target) {
        // Put the old copy back.
        let _ = fs::rename(&old, target);
        return Err(e)
            .with_context(|| format!("couldn't put the new copy at {}", target.display()));
    }
    remove_any(&old);
    Ok(())
}

/// Removes what an update that crashed left beside `target`: a copy in
/// progress (`.Requara.app.update-<pid>`), a replaced copy (`.old-<pid>`) or
/// a write probe. Only this module's own names are touched, and only ones
/// that have not changed for an hour, so another running copy's update is
/// left alone. Nothing is removed when `target` itself is missing: a
/// replaced copy may then be the only one there is.
pub fn clean_leftovers(target: &Path) {
    let Some((dir, name)) = target.parent().zip(target.file_name()) else {
        return;
    };
    if !target.exists() {
        return;
    }
    let prefix = format!(".{}.", name.to_string_lossy());
    let own = std::process::id().to_string();
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let file = entry.file_name();
        let Some((tag, pid)) = file
            .to_str()
            .and_then(|f| f.strip_prefix(&prefix))
            .and_then(|rest| rest.split_once('-'))
        else {
            continue;
        };
        let ours = matches!(tag, "update" | "old" | "probe")
            && !pid.is_empty()
            && pid.bytes().all(|b| b.is_ascii_digit());
        let path = entry.path();
        if ours && pid != own && fs::symlink_metadata(&path).is_ok_and(|m| stale(&m)) {
            remove_any(&path);
        }
    }
}

fn remove_any(p: &Path) {
    if p.is_dir() && !p.is_symlink() {
        let _ = fs::remove_dir_all(p);
    } else {
        let _ = fs::remove_file(p);
    }
}

// ----- macOS: who signed the copy -----

/// The update is signed by someone else than the installed copy (or not at
/// all), so it was not put in place. macOS ties the keychain items an app may
/// read to the identity it is signed with: swapping in a copy signed
/// differently would make macOS ask for the keychain password.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignedDifferently;

/// What the dialog says when an update is refused for its signature.
pub const SIGNED_DIFFERENTLY: &str = "This copy of Requara is signed differently from the downloaded update, so Requara can't replace it. Download the new version from the release page and install it by hand.";

impl std::fmt::Display for SignedDifferently {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(SIGNED_DIFFERENTLY)
    }
}

impl std::error::Error for SignedDifferently {}

/// Whether a downloaded copy may take the installed copy's place, from the
/// two copies' signing teams (`None`: ad-hoc signed or not signed) and
/// whether the downloaded copy's signature holds
/// (`codesign --verify --deep --strict`).
///
/// An installed copy with no team has no stable identity to lose, so any
/// download replaces it, as release builds do today. One signed by a team is
/// only replaced by an intact copy from the same team.
pub fn may_replace(
    installed_team: Option<&str>,
    staged_team: Option<&str>,
    staged_ok: bool,
) -> bool {
    match installed_team {
        None => true,
        Some(installed) => staged_ok && staged_team == Some(installed),
    }
}

/// The team in what `codesign -dv` prints, e.g. `TeamIdentifier=AB12CD34EF`.
/// `not set` (ad-hoc) and no such line (not signed) are both `None`.
pub fn parse_team(codesign_output: &str) -> Option<String> {
    codesign_output
        .lines()
        .find_map(|l| l.trim().strip_prefix("TeamIdentifier="))
        .map(str::trim)
        .filter(|t| !t.is_empty() && *t != "not set")
        .map(str::to_string)
}

/// The signing team from one run of `codesign -dv`: whether it succeeded
/// and what it printed. `Ok(None)` is a copy known to have no team (ad-hoc
/// signed, or not signed at all). Anything that can't be read that way is an
/// error, so "couldn't find out" is never taken for "no team".
pub fn team_from(succeeded: bool, codesign_output: &str) -> Result<Option<String>> {
    if succeeded {
        if !codesign_output.contains("TeamIdentifier=") {
            bail!("codesign did not say who signed the copy");
        }
        Ok(parse_team(codesign_output))
    } else if codesign_output.contains("not signed at all") {
        Ok(None)
    } else {
        bail!("codesign failed: {}", codesign_output.trim());
    }
}

/// The team that signed the app bundle at `app`, if any, as `codesign` (the
/// program at that path) reports it.
fn team_of(codesign: &str, app: &Path) -> Result<Option<String>> {
    let out = Command::new(codesign)
        .arg("-dv")
        .arg(app)
        .output()
        .with_context(|| format!("couldn't run {codesign}"))?;
    // codesign describes the signature on stderr.
    team_from(out.status.success(), &String::from_utf8_lossy(&out.stderr))
}

/// The signing identifier in what `codesign -dv` prints
/// (`Identifier=dev.requara.desktop`).
pub fn parse_identifier(codesign_output: &str) -> Option<String> {
    codesign_output
        .lines()
        .find_map(|l| l.trim().strip_prefix("Identifier="))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// The SHA-1 hashes of the valid code-signing identities in what
/// `security find-identity -v -p codesigning` prints. Only the hashes are
/// kept: identity names are never written anywhere.
pub fn parse_identities(security_output: &str) -> Vec<String> {
    security_output
        .lines()
        .filter_map(|l| {
            let (n, rest) = l.trim().split_once(") ")?;
            n.parse::<u32>().ok()?;
            let hash = rest.split_whitespace().next()?;
            (hash.len() == 40 && hash.chars().all(|c| c.is_ascii_hexdigit()))
                .then(|| hash.to_string())
        })
        .collect()
}

/// How long one `codesign` signing run may take before it is stopped. A
/// keychain prompt or a locked keychain would otherwise hold the update.
const SIGN_TIMEOUT: Duration = Duration::from_secs(60);

/// The organisational units (subject and issuer `OU`) in a DER certificate.
/// A developer certificate's subject OU is its team.
pub fn cert_units(der: &[u8]) -> Vec<String> {
    // OID 2.5.4.11 (organizationalUnitName), then a string tag and length.
    const OU: [u8; 5] = [0x06, 0x03, 0x55, 0x04, 0x0B];
    let mut units = Vec::new();
    let mut i = 0;
    while i + OU.len() + 2 <= der.len() {
        if der[i..i + OU.len()] == OU {
            let len = der[i + OU.len() + 1] as usize;
            let start = i + OU.len() + 2;
            if len < 0x80
                && start + len <= der.len()
                && let Ok(t) = std::str::from_utf8(&der[start..start + len])
            {
                units.push(t.to_string());
            }
            i = start;
        } else {
            i += 1;
        }
    }
    units
}

/// The certificates in what `security find-certificate -a -Z -p` prints, as
/// (upper-case SHA-1 hash, DER bytes).
pub fn parse_certificates(security_output: &str) -> Vec<(String, Vec<u8>)> {
    use base64::Engine as _;
    let mut certs = Vec::new();
    let mut hash: Option<String> = None;
    let mut pem: Option<String> = None;
    for line in security_output.lines() {
        let line = line.trim();
        if let Some(h) = line.strip_prefix("SHA-1 hash:") {
            hash = Some(h.trim().to_ascii_uppercase());
        } else if line == "-----BEGIN CERTIFICATE-----" {
            pem = Some(String::new());
        } else if line == "-----END CERTIFICATE-----" {
            if let (Some(h), Some(b)) = (hash.take(), pem.take())
                && let Ok(der) = base64::engine::general_purpose::STANDARD.decode(b)
            {
                certs.push((h, der));
            }
        } else if let Some(b) = pem.as_mut() {
            b.push_str(line);
        }
    }
    certs
}

/// The SHA-1 hashes of this Mac's valid code-signing identities whose
/// certificate belongs to `team`. Only certificates are read here; no
/// private key is touched.
fn identities_for_team(security: &str, team: &str) -> Vec<String> {
    let listed = |args: &[&str]| {
        Command::new(security)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    };
    let Some(ids) = listed(&["find-identity", "-v", "-p", "codesigning"]) else {
        return Vec::new();
    };
    let Some(certs) = listed(&["find-certificate", "-a", "-Z", "-p"]) else {
        return Vec::new();
    };
    let certs = parse_certificates(&certs);
    parse_identities(&ids)
        .into_iter()
        .filter(|hash| {
            certs.iter().any(|(h, der)| {
                h.eq_ignore_ascii_case(hash) && cert_units(der).iter().any(|u| u == team)
            })
        })
        .collect()
}

/// Runs `cmd` with its output discarded; true when it exits with success
/// within `limit`. Past the limit it is killed and counts as failed.
fn succeeds_within(cmd: &mut Command, limit: Duration) -> bool {
    use std::process::Stdio;
    let Ok(mut child) = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// Re-signs the bundle at `staged` with a code-signing identity on this Mac
/// whose certificate belongs to `team`, keeping the signing identifier
/// `identifier`, as `desktop/scripts/install-local.sh` signs. Identities of
/// other teams are never used. Each signing run is stopped after
/// [`SIGN_TIMEOUT`]. Returns whether a signature that holds and names
/// `team` was made. Nothing the tools print is passed on, so identity names
/// stay out of messages and logs.
fn resign_for_team(
    codesign: &str,
    security: &str,
    staged: &Path,
    team: &str,
    identifier: Option<&str>,
    limit: Duration,
) -> bool {
    for hash in identities_for_team(security, team) {
        let mut cmd = Command::new(codesign);
        cmd.args(["--force", "--deep", "--options", "runtime"]);
        if let Some(id) = identifier {
            cmd.arg("--identifier").arg(id);
        }
        cmd.arg("--sign").arg(&hash).arg(staged);
        if succeeds_within(&mut cmd, limit)
            && signature_holds(codesign, staged)
            && team_of(codesign, staged).ok().flatten().as_deref() == Some(team)
        {
            return true;
        }
    }
    false
}

/// The signing identifier of the bundle at `app`, if `codesign` says.
fn identifier_of(codesign: &str, app: &Path) -> Option<String> {
    let out = Command::new(codesign).arg("-dv").arg(app).output().ok()?;
    parse_identifier(&String::from_utf8_lossy(&out.stderr))
}

/// Whether the signature of the bundle at `app` is present and intact.
fn signature_holds(codesign: &str, app: &Path) -> bool {
    Command::new(codesign)
        .args(["--verify", "--deep", "--strict"])
        .arg(app)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Whether `p` is a real folder, not a link to one.
fn real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

/// macOS: mounts the disk image, copies its app beside the installed bundle
/// and swaps the two. The running app keeps working from the old files.
/// An update signed differently from an installed copy that has a signing
/// team is not put in place: the error is [`SignedDifferently`].
fn install_dmg(dmg: &Path, target: &Path) -> Result<()> {
    install_dmg_using(dmg, target, CODESIGN, SECURITY, SIGN_TIMEOUT)
}

/// [`install_dmg`], asking the program at `codesign` about signatures and
/// the one at `security` for this Mac's signing identities.
///
/// When the installed copy has a team and the download doesn't match it,
/// the download is re-signed with this Mac's identity for that team, if it
/// has one (a copy installed with `install-local.sh`), and checked again.
fn install_dmg_using(
    dmg: &Path,
    target: &Path,
    codesign: &str,
    security: &str,
    sign_limit: Duration,
) -> Result<()> {
    if target.extension().is_none_or(|e| e != "app") {
        bail!("{} is not an app bundle", target.display());
    }
    check_writable(target)?;
    // First, and before anything is mounted: who signed the installed copy.
    // When that can't be found out, the copy is not replaced.
    let installed_identifier = if target.exists() {
        identifier_of(codesign, target)
    } else {
        None
    };
    let installed_team = if target.exists() {
        team_of(codesign, target).with_context(|| {
            format!(
                "Requara couldn't check how the installed copy at {} is signed, so it was not replaced",
                target.display()
            )
        })?
    } else {
        None
    };
    let staged = sibling(target, "update")?;
    let mount = dmg.with_extension("mount");
    remove_any(&staged);
    let _ = fs::create_dir_all(&mount);
    run(
        Command::new(HDIUTIL)
            .args([
                "attach",
                "-nobrowse",
                "-readonly",
                "-noautoopen",
                "-mountpoint",
            ])
            .arg(&mount)
            .arg(dmg),
        "opening the disk image",
    )?;
    let result = (|| {
        // A real folder: a link in the image could name any folder on this
        // computer, and its contents would be copied in as the app.
        let app = fs::read_dir(&mount)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "app") && real_dir(p))
            .ok_or_else(|| anyhow!("the disk image has no app in it"))?;
        let contents = app.join("Contents");
        if !real_dir(&contents) || !real_dir(&contents.join("MacOS")) {
            bail!("the app in the disk image is incomplete");
        }
        // ditto keeps symlinks, permissions and extended attributes.
        run(
            Command::new(DITTO).arg(&app).arg(&staged),
            "copying the new app",
        )?;
        // Decided here, after the download: only the copy itself says how it
        // is signed. Only an installed copy with a team needs the checks; a
        // new copy whose signature can't be read counts as having no team.
        if let Some(installed) = &installed_team {
            let fits = |staged: &Path| {
                may_replace(
                    Some(installed),
                    team_of(codesign, staged).ok().flatten().as_deref(),
                    signature_holds(codesign, staged),
                )
            };
            if !fits(&staged)
                && !(resign_for_team(
                    codesign,
                    security,
                    &staged,
                    installed,
                    installed_identifier.as_deref(),
                    sign_limit,
                ) && fits(&staged))
            {
                return Err(SignedDifferently.into());
            }
        }
        swap_in(&staged, target)
    })();
    let _ = Command::new(HDIUTIL)
        .args(["detach", "-force"])
        .arg(&mount)
        .output();
    let _ = fs::remove_dir(&mount);
    if result.is_err() {
        remove_any(&staged);
    }
    result
}

/// Linux: replaces the AppImage file and keeps it executable.
fn install_appimage(file: &Path, target: &Path) -> Result<()> {
    check_writable(target)?;
    let staged = sibling(target, "update")?;
    let result = (|| {
        fs::copy(file, &staged).context("couldn't copy the new AppImage")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            // The old file's mode, with the execute bits it must have.
            let mode = fs::metadata(target)
                .map(|m| m.permissions().mode() & 0o777)
                .unwrap_or(0o755);
            fs::set_permissions(&staged, fs::Permissions::from_mode(mode | 0o111))
                .context("couldn't make the new AppImage executable")?;
        }
        swap_in(&staged, target)
    })();
    if result.is_err() {
        remove_any(&staged);
    }
    result
}

/// Windows: starts the NSIS installer in passive mode. It closes the running
/// app, installs over it and starts the new version (`/P` passive, `/R` restart).
pub fn run_installer(installer: &Path) -> Result<()> {
    Command::new(installer)
        .args(["/P", "/R"])
        .spawn()
        .with_context(|| format!("couldn't start {}", installer.display()))?;
    Ok(())
}

// ----- release notes (release-please markdown) -----

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    /// Inline code and commit ids: set in the code font.
    pub code: bool,
    /// An http(s) address to open in the browser.
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading(Vec<Span>),
    Bullet(Vec<Span>),
    Text(Vec<Span>),
}

/// Release notes as headings, bullets and paragraphs. The leading
/// `## [0.2.0](…) (date)` line is dropped: the dialog shows the version and
/// date itself.
pub fn parse_notes(md: &str) -> Vec<Block> {
    let mut out: Vec<Block> = vec![];
    // Whether the next plain line continues the block before it.
    let mut open = false;
    for line in md.lines() {
        let line = line.trim();
        if line.is_empty() {
            open = false;
            continue;
        }
        let hashes = line.bytes().take_while(|b| *b == b'#').count();
        if (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') {
            let spans = inline(line[hashes..].trim());
            let title: String = spans.iter().map(|s| s.text.as_str()).collect();
            let is_version = hashes <= 2
                && title
                    .trim_start_matches('v')
                    .split_whitespace()
                    .next()
                    .is_some_and(|t| Version::parse(t).is_some());
            if !is_version {
                out.push(Block::Heading(spans));
            }
            open = false;
        } else if let Some(item) = line.strip_prefix("* ").or_else(|| line.strip_prefix("- ")) {
            out.push(Block::Bullet(inline(item.trim())));
            open = true;
        } else {
            let mut spans = inline(line);
            match out.last_mut() {
                Some(Block::Bullet(prev) | Block::Text(prev)) if open => {
                    prev.push(Span {
                        text: " ".into(),
                        ..Default::default()
                    });
                    prev.append(&mut spans);
                }
                _ => out.push(Block::Text(spans)),
            }
            open = true;
        }
    }
    out
}

fn is_commit_id(s: &str) -> bool {
    (7..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `[text](url)` at the start of `s`: the text, the address and how long it is.
fn link_at(s: &str) -> Option<(&str, &str, usize)> {
    let close = s.find("](")?;
    let text = &s[1..close];
    if text.is_empty() || text.contains('[') || text.contains('\n') {
        return None;
    }
    let end = s[close + 2..].find(')')?;
    let url = &s[close + 2..close + 2 + end];
    Some((text, url, close + 2 + end + 1))
}

/// Bold (`**`), inline code and links within one line.
fn inline(s: &str) -> Vec<Span> {
    fn flush(buf: &mut String, bold: bool, out: &mut Vec<Span>) {
        if !buf.is_empty() {
            out.push(Span {
                text: std::mem::take(buf),
                bold,
                ..Default::default()
            });
        }
    }
    let mut out = vec![];
    let mut buf = String::new();
    let mut bold = false;
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        if rest.starts_with("**") {
            flush(&mut buf, bold, &mut out);
            bold = !bold;
            i += 2;
            continue;
        }
        if let Some(code) = rest.strip_prefix('`')
            && let Some(end) = code.find('`')
        {
            flush(&mut buf, bold, &mut out);
            out.push(Span {
                text: code[..end].to_string(),
                bold,
                code: true,
                link: None,
            });
            i += end + 2;
            continue;
        }
        if rest.starts_with('[')
            && let Some((text, url, len)) = link_at(rest)
        {
            flush(&mut buf, bold, &mut out);
            let web = url.starts_with("https://") || url.starts_with("http://");
            out.push(Span {
                text: text.to_string(),
                bold,
                code: is_commit_id(text),
                link: web.then(|| url.to_string()),
            });
            i += len;
            continue;
        }
        let c = rest.chars().next().unwrap_or(' ');
        buf.push(c);
        i += c.len_utf8();
    }
    flush(&mut buf, bold, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead as _, BufReader};
    use std::net::TcpListener;
    use std::time::SystemTime;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn versions_parse_and_compare() {
        assert_eq!(v("0.2.0"), Version::new(0, 2, 0));
        // Pre-releases, in semver order.
        assert!(v("0.1.6-beta.1") < v("0.1.6-beta.2"));
        assert!(v("0.1.6-beta.2") < v("0.1.6"));
        assert!(v("0.1.6-beta.10") > v("0.1.6-beta.9"), "numbers, not text");
        assert!(v("0.1.5") < v("0.1.6-beta.1"));
        assert!(v("0.1.6-beta.1").is_pre() && !v("0.1.6").is_pre());
        assert_eq!(v("0.1.6-beta.1").to_string(), "0.1.6-beta.1");
        assert!(v("0.2.0") > v("0.1.3"));
        assert!(v("0.10.0") > v("0.9.9"), "numbers, not text");
        assert!(v("1.0.0") > v("0.99.99"));
        assert!(v("0.1.3") == v("0.1.3"));
        assert_eq!(v("0.2.0").to_string(), "0.2.0");
        for bad in [
            "",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "v1.2.3",
            "1.2.3+build",
            "1.2.3-",
            "1..3",
            "+1.2.3",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert_eq!(Version::current().to_string(), env!("CARGO_PKG_VERSION"));
    }

    const LIST: &str = r###"[
      {"tag_name":"server-v9.0.0","draft":false,"prerelease":false,"assets":[]},
      {"tag_name":"desktop-v0.3.0","draft":true,"prerelease":false,"assets":[]},
      {"tag_name":"desktop-v0.2.5","draft":false,"prerelease":true,"assets":[]},
      {"tag_name":"desktop-v0.2.1-rc1","draft":false,"prerelease":false,"assets":[]},
      {"tag_name":"desktop-v0.1.9","draft":false,"prerelease":false,"assets":[]},
      {"tag_name":"desktop-v0.2.0","draft":false,"prerelease":false,
       "published_at":"2026-12-03T10:00:00Z",
       "html_url":"https://example.com/not-used",
       "body":"## [0.2.0](https://github.com/anilcharles/Requara/compare/desktop-v0.1.3...desktop-v0.2.0) (2026-12-03)\n\n\n### Features\n\n* **desktop:** import ([#52](https://github.com/anilcharles/Requara/issues/52)) ([a41c9e2](https://github.com/anilcharles/Requara/commit/a41c9e2))",
       "assets":[
        {"name":"PKGBUILD","browser_download_url":"https://github.com/x/PKGBUILD","size":539,"digest":"sha256:aa"},
        {"name":"Requara_0.2.0_aarch64.dmg","browser_download_url":"https://github.com/x/a.dmg","size":44669337,"digest":"sha256:bb"},
        {"name":"requara_0.2.0_amd64.deb","browser_download_url":"https://github.com/x/a.deb","size":1},
        {"name":"requara_0.2.0_x64-setup.exe","browser_download_url":"https://github.com/x/a.exe","size":2},
        {"name":"Requara_0.2.0_x64.dmg","browser_download_url":"https://github.com/x/x.dmg","size":3},
        {"name":"requara_0.2.0_x86_64.AppImage","browser_download_url":"https://github.com/x/a.AppImage","size":4},
        {"name":"requara_0.2.0_x86_64.tar.gz","browser_download_url":"https://github.com/x/a.tar.gz","size":5}
       ]},
      {"tag_name":"desktop-v0.1.10","draft":false,"prerelease":false,"assets":[]}
    ]"###;

    /// 2026-12-06T11:00:00Z, as seconds since 1970.
    const NOW: i64 = 1_796_554_800;

    #[test]
    fn picks_the_newest_published_desktop_release() {
        let r = newest_release(LIST, Platform::MacArm, NOW)
            .unwrap()
            .unwrap();
        assert_eq!(r.version, v("0.2.0"));
        assert_eq!(r.tag, "desktop-v0.2.0");
        assert_eq!(r.published.as_deref(), Some("2026-12-03T10:00:00Z"));
        assert_eq!(
            r.page_url(),
            "https://github.com/anilcharles/Requara/releases/tag/desktop-v0.2.0"
        );
        assert_eq!(r.assets.len(), 7);
        assert_eq!(r.assets[1].digest.as_deref(), Some("sha256:bb"));
        assert_eq!(r.assets[2].digest, None);

        // Only other components, drafts and pre-releases: nothing to offer.
        let none = r#"[{"tag_name":"server-v1.0.0"},{"tag_name":"desktop-v2.0.0","draft":true},
                       {"tag_name":"desktop-v2.0.0","prerelease":true}]"#;
        let p = Platform::LinuxPackage;
        assert_eq!(newest_release(none, p, NOW).unwrap(), None);
        assert_eq!(newest_release("[]", p, NOW).unwrap(), None);
        assert!(newest_release(r#"{"message":"rate limited"}"#, p, NOW).is_err());
    }

    #[test]
    fn betas_are_offered_only_to_beta_copies() {
        let rel = |tag: &str, pre: bool| {
            format!(
                r#"{{"tag_name":"desktop-v{tag}","draft":false,"prerelease":{pre},"assets":[]}}"#
            )
        };
        let p = Platform::LinuxPackage;
        let newest = |list: &[String], betas: bool| {
            newest_release_with(&format!("[{}]", list.join(",")), p, NOW, betas)
                .unwrap()
                .map(|r| r.version.to_string())
        };
        let betas = [
            rel("0.1.5", false),
            rel("0.1.6-beta.1", true),
            rel("0.1.6-beta.2", true),
        ];
        // beta -> beta: the newer beta.
        assert_eq!(newest(&betas, true).as_deref(), Some("0.1.6-beta.2"));
        // stable -> beta: never; the stable copy stays on the newest stable.
        assert_eq!(newest(&betas, false).as_deref(), Some("0.1.5"));
        // A beta tag without GitHub's pre-release flag is still a beta.
        assert_eq!(
            newest(&[rel("0.1.5", false), rel("0.1.6-beta.3", false)], false).as_deref(),
            Some("0.1.5")
        );
        // beta -> stable: the release after the betas wins.
        let mut all = betas.to_vec();
        all.push(rel("0.1.6", false));
        assert_eq!(newest(&all, true).as_deref(), Some("0.1.6"));
        assert_eq!(newest(&all, false).as_deref(), Some("0.1.6"));
    }

    #[test]
    fn with_no_setting_the_copy_decides() {
        let rel = |tag: &str, pre: bool| {
            format!(
                r#"{{"tag_name":"desktop-v{tag}","draft":false,"prerelease":{pre},"assets":[]}}"#
            )
        };
        let list = format!(
            "[{}]",
            [
                rel("0.1.5", false),
                rel("0.1.6-beta.1", true),
                rel("0.1.6-beta.2", true),
            ]
            .join(",")
        );
        let offered = |current: &str, setting: Option<bool>| {
            let current = v(current);
            let betas = follows_betas(setting, &current);
            offer(&list, Platform::LinuxPackage, NOW, &current, betas)
                .unwrap()
                .map(|r| r.version.to_string())
        };
        // A hand-installed beta with no setting is offered the newer beta.
        assert_eq!(
            offered("0.1.6-beta.1", None).as_deref(),
            Some("0.1.6-beta.2")
        );
        // A beta copy with the switch turned off is not.
        assert_eq!(offered("0.1.6-beta.1", Some(false)), None);
        // A stable copy with no setting is not offered a beta.
        assert_eq!(offered("0.1.5", None), None);
        // A stable copy that turned the switch on is.
        assert_eq!(
            offered("0.1.5", Some(true)).as_deref(),
            Some("0.1.6-beta.2")
        );
    }

    #[test]
    fn the_beta_switch_decides_and_nothing_is_a_downgrade() {
        let rel = |tag: &str, pre: bool| {
            format!(
                r#"{{"tag_name":"desktop-v{tag}","draft":false,"prerelease":{pre},"assets":[]}}"#
            )
        };
        let p = Platform::LinuxPackage;
        let offered = |list: &[String], current: &str, betas: bool| {
            offer(&format!("[{}]", list.join(",")), p, NOW, &v(current), betas)
                .unwrap()
                .map(|r| r.version.to_string())
        };
        let list = [
            rel("0.1.5", false),
            rel("0.1.6-beta.1", true),
            rel("0.1.6-beta.2", true),
        ];
        // Switch on: a stable copy is offered the newer beta.
        assert_eq!(
            offered(&list, "0.1.5", true).as_deref(),
            Some("0.1.6-beta.2")
        );
        // Switch off: no beta, and the stable copy is up to date.
        assert_eq!(offered(&list, "0.1.5", false), None);
        // Switch off on a beta copy with no newer stable: stays put; neither the
        // older stable nor a newer beta is offered.
        assert_eq!(offered(&list, "0.1.6-beta.1", false), None);
        // Switch on on the newest beta: nothing older is offered.
        assert_eq!(offered(&list, "0.1.6-beta.2", true), None);
        // Switch off on a beta copy once a newer stable is out: that stable.
        let mut all = list.to_vec();
        all.push(rel("0.1.6", false));
        assert_eq!(
            offered(&all, "0.1.6-beta.1", false).as_deref(),
            Some("0.1.6")
        );
    }

    #[test]
    fn a_release_without_this_platforms_file_is_not_offered() {
        // 0.3.0 is published; so far only the macOS (Apple silicon) job has
        // uploaded its installer.
        let list = LIST.replacen(
            r#"{"tag_name":"desktop-v0.1.10","draft":false,"prerelease":false,"assets":[]}"#,
            r#"{"tag_name":"desktop-v0.3.0","published_at":"2026-12-06T10:00:00Z","assets":[
                {"name":"Requara_0.3.0_aarch64.dmg","browser_download_url":"https://github.com/x/b.dmg","size":9}]}"#,
            1,
        );
        // One hour after 0.3.0 came out.
        let newest = |p| newest_release(&list, p, NOW).unwrap().map(|r| r.version);
        assert_eq!(newest(Platform::MacArm), Some(v("0.3.0")));
        // The others are offered the newest release they can download.
        for p in [Platform::MacIntel, Platform::Windows, Platform::AppImage] {
            assert_eq!(newest(p), Some(v("0.2.0")), "{p:?}");
        }
        // A package only gets the release page, so it hears of 0.3.0.
        assert_eq!(newest(Platform::LinuxPackage), Some(v("0.3.0")));

        // No release has the file yet: nothing to offer, not an error.
        let bare = r#"[{"tag_name":"desktop-v0.3.0","assets":[]}]"#;
        assert_eq!(newest_release(bare, Platform::Windows, NOW).unwrap(), None);
    }

    #[test]
    fn a_release_whose_file_never_came_is_offered_from_its_page() {
        let hour = 60 * 60;
        let list = |published: &str| {
            LIST.replacen(
                r#"{"tag_name":"desktop-v0.1.10","draft":false,"prerelease":false,"assets":[]}"#,
                &format!(
                    r#"{{"tag_name":"desktop-v0.3.0"{published},"assets":[
                    {{"name":"Requara_0.3.0_aarch64.dmg","browser_download_url":"https://github.com/x/b.dmg","size":9}}]}}"#
                ),
                1,
            )
        };
        let dated = list(r#","published_at":"2026-12-06T10:00:00Z""#);
        let newest = |list: &str, now| {
            newest_release(list, Platform::Windows, now)
                .unwrap()
                .unwrap()
        };
        // Within the time the upload jobs get: the release that has the file.
        for after in [0, hour, 6 * hour] {
            let r = newest(&dated, NOW - hour + after);
            assert_eq!(r.version, v("0.2.0"), "{after}");
            assert!(pick_asset(&r, Platform::Windows).is_some());
        }
        // Past it: 0.3.0 is offered, with nothing the app can install.
        for after in [6 * hour + 1, 30 * 24 * hour] {
            let r = newest(&dated, NOW - hour + after);
            assert_eq!(r.version, v("0.3.0"), "{after}");
            assert_eq!(pick_asset(&r, Platform::Windows), None);
            assert!(r.page_url().ends_with("/releases/tag/desktop-v0.3.0"));
        }
        // The platform that has its file is not affected by the age.
        let mac = newest_release(&dated, Platform::MacArm, NOW + 99 * hour).unwrap();
        assert_eq!(mac.unwrap().version, v("0.3.0"));
        // No date, or one that can't be read: its age is unknown, so it waits.
        for published in ["", r#","published_at":null"#, r#","published_at":"soon""#] {
            let r = newest(&list(published), NOW + 99 * hour);
            assert_eq!(r.version, v("0.2.0"), "{published}");
        }
        // A computer whose clock is far behind never brings the offer forward.
        assert_eq!(newest(&dated, 0).version, v("0.2.0"));
    }

    #[test]
    fn picks_the_asset_for_each_platform() {
        let r = newest_release(LIST, Platform::LinuxPackage, NOW)
            .unwrap()
            .unwrap();
        let name = |p| pick_asset(&r, p).map(|a| a.name.as_str());
        assert_eq!(name(Platform::MacArm), Some("Requara_0.2.0_aarch64.dmg"));
        assert_eq!(name(Platform::MacIntel), Some("Requara_0.2.0_x64.dmg"));
        assert_eq!(name(Platform::Windows), Some("requara_0.2.0_x64-setup.exe"));
        assert_eq!(
            name(Platform::AppImage),
            Some("requara_0.2.0_x86_64.AppImage")
        );
        assert_eq!(name(Platform::LinuxPackage), None);

        let mut bare = r.clone();
        bare.assets.retain(|a| !a.name.ends_with(".dmg"));
        assert_eq!(pick_asset(&bare, Platform::MacArm), None);
    }

    #[test]
    fn detects_the_platform() {
        use Platform::*;
        assert_eq!(Platform::detect("macos", "aarch64", false), MacArm);
        assert_eq!(Platform::detect("macos", "x86_64", false), MacIntel);
        assert_eq!(Platform::detect("windows", "x86_64", false), Windows);
        assert_eq!(Platform::detect("windows", "aarch64", false), Windows);
        assert_eq!(Platform::detect("linux", "x86_64", true), AppImage);
        assert_eq!(Platform::detect("linux", "x86_64", false), LinuxPackage);
        assert_eq!(Platform::detect("linux", "aarch64", true), LinuxPackage);
        assert!(MacArm.self_updates() && Windows.self_updates() && AppImage.self_updates());
        assert!(!LinuxPackage.self_updates());
    }

    #[test]
    fn an_inherited_appimage_variable_is_not_this_copy() {
        let dir = scratch("appimage-of");
        let mount = dir.join("mount");
        let inside = mount.join("usr/bin/requara");
        let outside = dir.join("usr/bin/requara");
        for exe in [&inside, &outside] {
            fs::create_dir_all(exe.parent().unwrap()).unwrap();
            fs::write(exe, b"").unwrap();
        }
        let other = dir.join("Files.AppImage");
        let env = |p: &Path| Some(p.as_os_str().to_os_string());

        // Running from inside the AppImage's mount: the file is this copy's.
        assert_eq!(
            appimage_of(&inside, env(&other), env(&mount)),
            Some(other.clone())
        );
        // A .deb copy started from another app's AppImage inherits both
        // variables, but is not inside that mount: never that app's file.
        assert_eq!(appimage_of(&outside, env(&other), env(&mount)), None);
        // `..` doesn't get around it.
        let sneaky = mount.join("../usr/bin/requara");
        assert_eq!(appimage_of(&sneaky, env(&other), env(&mount)), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            // Nor does a link inside the mount to a program outside it.
            let link = mount.join("usr/bin/linked");
            symlink(&outside, &link).unwrap();
            assert_eq!(appimage_of(&link, env(&other), env(&mount)), None);
            // A link from outside to the program in the mount is that copy,
            // and so is the mount named through a link.
            let alias = dir.join("alias");
            symlink(&inside, &alias).unwrap();
            assert_eq!(
                appimage_of(&alias, env(&other), env(&mount)),
                Some(other.clone())
            );
            let mount_link = dir.join("mount-link");
            symlink(&mount, &mount_link).unwrap();
            assert_eq!(
                appimage_of(&inside, env(&other), env(&mount_link)),
                Some(other.clone())
            );
            assert_eq!(appimage_of(&outside, env(&other), env(&mount_link)), None);
            // A copy unpacked by hand (`--appimage-extract`) and started from
            // another app's AppImage: the bundled AppRun leaves `APPDIR` as
            // it was inherited, so it still names the other app's mount.
            let unpacked = dir.join("squashfs-root/usr/bin/requara");
            fs::create_dir_all(unpacked.parent().unwrap()).unwrap();
            fs::write(&unpacked, b"").unwrap();
            assert_eq!(appimage_of(&unpacked, env(&other), env(&mount)), None);
        }
        // Without the mount there is nothing to check against.
        assert_eq!(appimage_of(&inside, env(&other), None), None);
        assert_eq!(appimage_of(&inside, env(&other), Some("".into())), None);
        assert_eq!(appimage_of(&inside, None, env(&mount)), None);
        assert_eq!(
            appimage_of(&inside, env(&other), env(&dir.join("gone"))),
            None
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn says_how_a_linux_copy_was_installed() {
        use LinuxInstall::*;
        let at = |exe: &str, appimage, pacman, dpkg| {
            LinuxInstall::detect(Path::new(exe), appimage, pacman, dpkg)
        };
        assert_eq!(at("/usr/bin/requara", false, false, true), Deb);
        assert_eq!(at("/usr/bin/requara", false, true, false), Pacman);
        // Both package managers on one system: the .deb wording, as before.
        assert_eq!(at("/usr/bin/requara", false, true, true), Deb);
        // The tar.gz, unpacked anywhere, on a system that has dpkg.
        assert_eq!(at("/home/a/requara/requara", false, false, true), Other);
        assert_eq!(at("/usr/local/bin/requara", false, true, false), Other);
        assert_eq!(at("/opt/requara/requara", false, false, false), Other);
        // An AppImage that is not self-updating is one for another processor.
        assert_eq!(
            at("/tmp/.mount_x/usr/bin/requara", true, false, true),
            AppImage
        );

        assert!(Deb.why().contains("system package (.deb)"));
        assert!(Pacman.why().contains("system package (pacman)"));
        for other in [AppImage, Other] {
            let why = other.why();
            assert!(
                !why.contains("system package") && !why.contains(".deb"),
                "{why}"
            );
            assert!(why.contains("Requara can't replace it") && why.contains("release page"));
        }
    }

    #[test]
    fn finds_the_app_bundle() {
        assert_eq!(
            bundle_of(Path::new(
                "/Applications/Requara.app/Contents/MacOS/requara"
            )),
            Some(PathBuf::from("/Applications/Requara.app"))
        );
        assert_eq!(bundle_of(Path::new("/x/target/release/requara")), None);
        assert_eq!(
            bundle_of(Path::new("/x/Requara/Contents/MacOS/requara")),
            None
        );
    }

    #[test]
    fn parses_release_notes() {
        let r = newest_release(LIST, Platform::LinuxPackage, NOW)
            .unwrap()
            .unwrap();
        let blocks = parse_notes(&r.notes);
        let plain = |t: &str| Span {
            text: t.into(),
            ..Default::default()
        };
        assert_eq!(
            blocks,
            vec![
                Block::Heading(vec![plain("Features")]),
                Block::Bullet(vec![
                    Span {
                        text: "desktop:".into(),
                        bold: true,
                        ..Default::default()
                    },
                    plain(" import ("),
                    Span {
                        text: "#52".into(),
                        link: Some("https://github.com/anilcharles/Requara/issues/52".into()),
                        ..Default::default()
                    },
                    plain(") ("),
                    Span {
                        text: "a41c9e2".into(),
                        code: true,
                        link: Some("https://github.com/anilcharles/Requara/commit/a41c9e2".into()),
                        ..Default::default()
                    },
                    plain(")"),
                ]),
            ]
        );
    }

    #[test]
    fn parses_inline_markdown() {
        let b = parse_notes(
            "Intro line\nsecond line\n\n### Bug Fixes\n- keep `{{variable}}` when **renamed** [x](javascript:void)\n  wrapped\n\n## Other\n# 1.2.3\n2 * 3 and [not a link] and **",
        );
        assert_eq!(b.len(), 5);
        let text = |spans: &[Span]| spans.iter().map(|s| s.text.as_str()).collect::<String>();
        let Block::Text(intro) = &b[0] else {
            panic!("{:?}", b[0])
        };
        assert_eq!(text(intro), "Intro line second line");
        assert!(matches!(&b[1], Block::Heading(h) if text(h) == "Bug Fixes"));
        let Block::Bullet(item) = &b[2] else {
            panic!("{:?}", b[2])
        };
        assert_eq!(text(item), "keep {{variable}} when renamed x wrapped");
        assert!(item[1].code && item[1].text == "{{variable}}");
        assert!(item[3].bold && item[3].text == "renamed");
        // Only web addresses become links.
        assert!(item.iter().all(|s| s.link.is_none()));
        assert!(matches!(&b[3], Block::Heading(h) if text(h) == "Other"));
        let Block::Text(last) = &b[4] else {
            panic!("{:?}", b[4])
        };
        assert_eq!(text(last), "2 * 3 and [not a link] and ");
    }

    #[test]
    fn checks_the_digest() {
        let sum = hex(&Sha256::digest(b"hello"));
        assert_eq!(
            sum,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        // No checksum is a failure, never "nothing to check".
        for none in [None, Some(""), Some("  ")] {
            let e = verify_digest(none, &sum).unwrap_err().to_string();
            assert_eq!(e, NO_CHECKSUM);
        }
        assert!(verify_digest(Some(&format!("sha256:{sum}")), &sum).is_ok());
        assert!(verify_digest(Some(&format!("sha256:{}", sum.to_uppercase())), &sum).is_ok());
        let e = verify_digest(Some("sha256:00ff"), &sum)
            .unwrap_err()
            .to_string();
        assert!(e.contains("doesn't match"), "{e}");
        assert!(verify_digest(Some("md5:5d41402abc4b2a76b9719d911017c592"), &sum).is_err());
        assert!(
            verify_digest(Some(&sum), &sum).is_err(),
            "no algorithm named"
        );
    }

    #[test]
    fn formats_sizes_dates_and_percent() {
        assert_eq!(megabytes(44_669_337), "42.6");
        assert_eq!(megabytes(0), "0.0");
        assert_eq!(
            release_date("2026-12-03T10:00:00Z").as_deref(),
            Some("3 Dec 2026")
        );
        assert_eq!(release_date("2026-01-31").as_deref(), Some("31 Jan 2026"));
        assert_eq!(release_date("2026-13-03T10:00:00Z"), None);
        assert_eq!(release_date("soon"), None);
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(179, 426), 42);
        assert_eq!(percent(500, 426), 100);
    }

    // ----- the whole flow against a local server -----

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("requara-update-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// How the fixture sends the asset.
    #[derive(Clone, Copy, PartialEq)]
    enum Body {
        Whole,
        /// Half of it, then the connection closes.
        Cut,
        /// Half of it, then nothing more, on a connection that stays open.
        Stall,
    }

    /// Serves `/releases` (the list, with the asset on this server) and
    /// `/asset` (the file; cut short when `truncate`). Returns the base URL.
    fn serve(asset: Vec<u8>, name: &str, digest: Option<String>, truncate: bool) -> String {
        let body = if truncate { Body::Cut } else { Body::Whole };
        serve_as(asset, name, digest, body, None)
    }

    /// [`serve`], choosing how the asset is sent and, with `size`, what size
    /// the release list claims for it.
    fn serve_as(
        asset: Vec<u8>,
        name: &str,
        digest: Option<String>,
        how: Body,
        size: Option<u64>,
    ) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let list = serde_json::json!([
            {"tag_name": "server-v9.9.9", "assets": []},
            {"tag_name": "desktop-v9.9.9", "draft": false, "prerelease": false,
             "published_at": "2026-12-03T10:00:00Z", "body": "### Features\n\n* **desktop:** more",
             "assets": [{"name": name, "browser_download_url": format!("{base}/asset"),
                         "size": size.unwrap_or(asset.len() as u64), "digest": digest}]}
        ])
        .to_string();
        std::thread::spawn(move || {
            // Connections kept open for `Body::Stall`.
            let mut held = vec![];
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut first = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let _ = reader.read_line(&mut first);
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                let is_asset = first.contains("/asset");
                let (kind, body): (&str, &[u8]) = if is_asset {
                    ("application/octet-stream", &asset)
                } else {
                    ("application/json", list.as_bytes())
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let send = if is_asset && how != Body::Whole {
                    &body[..body.len() / 2]
                } else {
                    body
                };
                let _ = stream.write_all(send);
                let _ = stream.flush();
                if is_asset && how == Body::Stall {
                    held.push(stream);
                }
            }
        });
        base
    }

    /// The fixture at `base` as a source, and its newest release.
    fn fixture(base: &str) -> (Source, Release) {
        let source = Source::Fixture(format!("{base}/releases"));
        let release = check(&source, v("0.1.3"), Platform::AppImage, false)
            .unwrap()
            .unwrap();
        (source, release)
    }

    fn sha(bytes: &[u8]) -> String {
        format!("sha256:{}", hex(&Sha256::digest(bytes)))
    }

    #[test]
    fn checks_downloads_and_replaces_an_appimage() {
        let new = b"#!/bin/sh\necho new\n".repeat(5000);
        let base = serve(
            new.clone(),
            "requara_9.9.9_x86_64.AppImage",
            Some(sha(&new)),
            false,
        );
        let dir = scratch("appimage");

        // Nothing newer than the newest.
        let (source, release) = fixture(&base);
        assert_eq!(
            check(&source, v("9.9.9"), Platform::AppImage, false).unwrap(),
            None
        );
        assert_eq!(release.version, v("9.9.9"));
        let asset = pick_asset(&release, Platform::AppImage).unwrap();

        // From GitHub (all a release build has): https only.
        let progress = Progress::default();
        let refused = download(asset, &dir.join("dl"), &progress, &Source::GitHub);
        assert!(matches!(&refused, Err(DownloadError::Failed(m)) if m.contains("not https")));
        assert!(!dir.join("dl").exists(), "nothing was fetched");

        let file = download(asset, &dir.join("dl"), &progress, &source).unwrap();
        assert_eq!(fs::read(&file).unwrap(), new);
        assert_eq!(progress.percent(), 100);
        assert_eq!(progress.done.load(Ordering::Relaxed), new.len() as u64);

        let target = dir.join("Requara.AppImage");
        fs::write(&target, b"old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&target, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let done = install(Platform::AppImage, &file, Some(&target)).unwrap();
        assert_eq!(done, Installed::Replaced(target.clone()));
        assert_eq!(fs::read(&target).unwrap(), new);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o711, "the old mode, and executable");
        }
        // Nothing left beside it.
        let left: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 2, "{left:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wrong_checksum_fails_and_keeps_nothing() {
        let body = b"not what was published".to_vec();
        let base = serve(
            body,
            "requara_9.9.9_x86_64.AppImage",
            Some(sha(b"something else")),
            false,
        );
        let dir = scratch("digest");
        let (source, release) = fixture(&base);
        let asset = pick_asset(&release, Platform::AppImage).unwrap();
        let r = download(asset, &dir, &Progress::default(), &source);
        assert!(
            matches!(&r, Err(DownloadError::Failed(m)) if m.contains("doesn't match")),
            "{r:?}"
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "no file is kept");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cut_or_cancelled_download_fails_and_keeps_nothing() {
        let body = vec![7u8; 400_000];
        let base = serve(
            body.clone(),
            "requara_9.9.9_x86_64.AppImage",
            Some(sha(&body)),
            true,
        );
        let dir = scratch("cut");
        let (source, release) = fixture(&base);
        let asset = pick_asset(&release, Platform::AppImage).unwrap();
        let r = download(asset, &dir, &Progress::default(), &source);
        assert!(
            matches!(&r, Err(DownloadError::Failed(m)) if m.contains(" MB (127.0.0.1)")),
            "{r:?}"
        );

        let cancelled = Progress::default();
        cancelled.cancel.store(true, Ordering::Relaxed);
        let r = download(asset, &dir, &cancelled, &source);
        assert!(matches!(r, Err(DownloadError::Cancelled)));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "no file is kept");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Finding 1: the only source a release build has is GitHub over https.
    /// (That the switches are compiled out is checked on the release binary.)
    #[test]
    fn github_is_the_source_without_a_fixture() {
        let url = Source::GitHub.releases_url();
        assert_eq!(
            url,
            "https://api.github.com/repos/anilcharles/Requara/releases?per_page=100"
        );
        assert!(Source::GitHub.strict());
        assert!(!Source::Fixture(url).strict());
        // A fixture's release list is not read by the GitHub client: http is refused.
        let base = serve(vec![1], "requara_9.9.9_x86_64.AppImage", None, false);
        let strict = http(&Source::GitHub, Some(Duration::from_secs(5))).unwrap();
        assert!(strict.get(format!("{base}/releases")).send().is_err());
    }

    /// Finding 2: a release that publishes no checksum is not downloaded.
    #[test]
    fn a_release_without_a_checksum_fails_and_keeps_nothing() {
        let body = b"anything".to_vec();
        for digest in [None, Some(String::new())] {
            let base = serve(body.clone(), "requara_9.9.9_x86_64.AppImage", digest, false);
            let dir = scratch("nodigest");
            let (source, release) = fixture(&base);
            let asset = pick_asset(&release, Platform::AppImage).unwrap();
            let r = download(asset, &dir, &Progress::default(), &source);
            assert!(
                matches!(&r, Err(DownloadError::Failed(m)) if m == NO_CHECKSUM),
                "{r:?}"
            );
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "no file is kept");
            let _ = fs::remove_dir_all(&dir);
        }
    }

    /// Finding 3: downloads come from this repository's release files, and
    /// redirects are followed only to GitHub's hosts.
    #[test]
    fn only_github_release_files_are_downloaded() {
        let url = |s: &str| url::Url::parse(s).unwrap();
        let ok = "https://github.com/anilcharles/Requara/releases/download/desktop-v0.1.4/Requara_0.1.4_aarch64.dmg";
        assert!(check_download_url(&url(ok)).is_ok());
        for bad in [
            "http://github.com/anilcharles/Requara/releases/download/desktop-v0.1.4/a.dmg",
            "https://github.com.evil.example/anilcharles/Requara/releases/download/x/a.dmg",
            "https://evil.example/anilcharles/Requara/releases/download/x/a.dmg",
            "https://api.github.com/anilcharles/Requara/releases/download/x/a.dmg",
            "https://github.com:8443/anilcharles/Requara/releases/download/x/a.dmg",
            "https://someone@github.com/anilcharles/Requara/releases/download/x/a.dmg",
            "https://github.com/someone/Requara/releases/download/x/a.dmg",
            "https://github.com/anilcharles/Other/releases/download/x/a.dmg",
            "https://github.com/anilcharles/Requara/releases/download/../../../../someone/x/a.dmg",
            "https://github.com/anilcharles/Requara/releases/download/%2e%2e/%2e%2e/x",
            "https://github.com/anilcharles/Requara/releases/download/",
            "https://github.com/anilcharles/Requara/archive/main.zip",
            "file:///tmp/a.dmg",
        ] {
            assert!(check_download_url(&url(bad)).is_err(), "{bad}");
        }
        let e = check_download_url(&url("http://github.com/x"))
            .unwrap_err()
            .to_string();
        assert!(e.contains("not https"), "{e}");

        for good in [
            ok,
            "https://release-assets.githubusercontent.com/github-production-release-asset/1/2?sig=x",
            "https://objects.githubusercontent.com/github-production-release-asset/1/2",
            "https://api.github.com/repositories/1/releases?per_page=100",
        ] {
            assert!(redirect_allowed(&url(good)), "{good}");
        }
        for bad in [
            "http://release-assets.githubusercontent.com/x",
            "https://githubusercontent.com.evil.example/x",
            "https://evilgithubusercontent.com/x",
            "https://githubusercontent.com/x",
            "https://release-assets.githubusercontent.com:8443/x",
            "https://user:pw@release-assets.githubusercontent.com/x",
            "https://evil.github.com/x",
            "https://example.com/x",
        ] {
            assert!(!redirect_allowed(&url(bad)), "{bad}");
        }

        // The asset the release list names is refused before any request.
        let mut asset = Asset {
            name: "requara_9.9.9_x86_64.AppImage".into(),
            url: "https://evil.example/anilcharles/Requara/releases/download/x/a".into(),
            size: 1,
            digest: Some(sha(b"x")),
        };
        let dir = scratch("host");
        let r = download(&asset, &dir, &Progress::default(), &Source::GitHub);
        assert!(
            matches!(&r, Err(DownloadError::Failed(m)) if m.contains("not one of Requara's release files")),
            "{r:?}"
        );
        asset.url = "ftp://github.com/a".into();
        let fixture = Source::Fixture(String::new());
        let r = download(&asset, &dir, &Progress::default(), &fixture);
        assert!(matches!(&r, Err(DownloadError::Failed(m)) if m.contains("not https")));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Finding 4: a connection that goes quiet fails the download, and a
    /// cancel ends one that is waiting for data.
    #[test]
    fn a_stalled_download_times_out_and_can_be_cancelled() {
        let body = vec![7u8; 400_000];
        let base = serve_as(
            body.clone(),
            "requara_9.9.9_x86_64.AppImage",
            Some(sha(&body)),
            Body::Stall,
            None,
        );
        let dir = scratch("stall");
        let (source, release) = fixture(&base);
        let asset = pick_asset(&release, Platform::AppImage).unwrap();

        let began = Instant::now();
        let quiet = Duration::from_secs(1);
        let r = download_with(asset, &dir, &Progress::default(), &source, quiet);
        assert!(
            matches!(&r, Err(DownloadError::Failed(m)) if m.contains("no data for 1 seconds after 0.2 of 0.4 MB (127.0.0.1)")),
            "{r:?}"
        );
        assert!(began.elapsed() < Duration::from_secs(10));

        // Cancelled while nothing arrives, long before the time runs out.
        // The cancel waits until the first half has been read, so it lands
        // while the download is waiting for data however busy the machine is.
        let progress = std::sync::Arc::new(Progress::default());
        let flag = progress.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            while flag.done.load(Ordering::Relaxed) < 200_000 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            flag.cancel.store(true, Ordering::Relaxed);
        });
        let began = Instant::now();
        let r = download_with(asset, &dir, &progress, &source, Duration::from_secs(60));
        assert!(matches!(r, Err(DownloadError::Cancelled)), "{r:?}");
        assert!(began.elapsed() < Duration::from_secs(20));
        assert_eq!(
            progress.done.load(Ordering::Relaxed),
            200_000,
            "it was waiting"
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "no file is kept");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Finding 5: each download has a part file of its own and removes only
    /// that one; clearing old downloads leaves a running one's part alone.
    #[test]
    fn a_download_removes_only_its_own_part_file() {
        let dir = scratch("parts");
        let name = Path::new("requara_9.9.9_x86_64.AppImage");
        let (a, b) = (part_path(&dir, name), part_path(&dir, name));
        assert_ne!(a, b);
        assert!(a.extension().is_some_and(|e| e == "part"));
        assert_eq!(a.parent(), Some(dir.as_path()));

        // Another download's part file, still being written.
        fs::write(&a, b"another download").unwrap();
        let body = b"not what was published".to_vec();
        let base = serve(
            body,
            "requara_9.9.9_x86_64.AppImage",
            Some(sha(b"x")),
            false,
        );
        let (source, release) = fixture(&base);
        let asset = pick_asset(&release, Platform::AppImage).unwrap();
        assert!(download(asset, &dir, &Progress::default(), &source).is_err());
        let left: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(left, vec![a.clone()], "only the failed one's is gone");

        // Old finished files, stale parts and empty folders go; the part
        // file in use stays.
        let old = SystemTime::now() - STALE_AFTER - Duration::from_secs(60);
        let stale_part = dir.join("requara_9.9.8_x86_64.AppImage.1-0.part");
        fs::write(&stale_part, b"crashed").unwrap();
        fs::File::options()
            .write(true)
            .open(&stale_part)
            .unwrap()
            .set_modified(old)
            .unwrap();
        fs::write(dir.join("requara_9.9.8_x86_64.AppImage"), b"finished").unwrap();
        fs::create_dir(dir.join("requara_9.9.8.mount")).unwrap();
        clear_downloads(&dir);
        let left: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(left, vec![a]);
        clear_downloads(&dir.join("missing"));
        let _ = fs::remove_dir_all(&dir);
    }

    /// Finding 10: a server that sends more than the release says is cut off.
    #[test]
    fn a_download_larger_than_the_release_says_is_stopped() {
        let body = vec![7u8; 2_000_000];
        let base = serve_as(
            body.clone(),
            "requara_9.9.9_x86_64.AppImage",
            Some(sha(&body)),
            Body::Whole,
            Some(100_000),
        );
        let dir = scratch("large");
        let (source, release) = fixture(&base);
        let asset = pick_asset(&release, Platform::AppImage).unwrap();
        let progress = Progress::default();
        let r = download(asset, &dir, &progress, &source);
        assert!(
            matches!(&r, Err(DownloadError::Failed(m)) if m.contains("larger than the release says (0.1 MB)")),
            "{r:?}"
        );
        assert!(
            progress.done.load(Ordering::Relaxed) <= 100_000,
            "nothing past the size was kept"
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "no file is kept");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Finding 9: what a crashed update left beside the app is removed at
    /// start; anything else, and anything recent, is not.
    #[test]
    fn leftovers_of_a_crashed_update_are_removed() {
        let dir = scratch("leftovers");
        let target = dir.join("Requara.app");
        let old = SystemTime::now() - STALE_AFTER - Duration::from_secs(60);
        let age = |p: &Path| {
            fs::File::open(p).unwrap().set_modified(old).unwrap();
        };
        let folder = |name: &str, aged: bool| {
            let p = dir.join(name);
            fs::create_dir_all(p.join("Contents")).unwrap();
            fs::write(p.join("Contents/v"), name).unwrap();
            if aged {
                age(&p);
            }
            p
        };
        let own = std::process::id();
        let gone = [
            folder(".Requara.app.update-1", true),
            folder(".Requara.app.old-22", true),
        ];
        let probe = dir.join(".Requara.app.probe-333");
        fs::write(&probe, "").unwrap();
        age(&probe);
        let kept = [
            folder(".Requara.app.update-4", false),
            folder(&format!(".Requara.app.old-{own}"), true),
            folder(".Requara.app.update-", true),
            folder(".Requara.app.update-12x", true),
            folder(".Requara.app.backup-1", true),
            folder(".Other.app.update-1", true),
            folder("Requara.app.update-1", true),
        ];

        // Without the app itself, nothing is removed.
        clean_leftovers(&target);
        assert!(gone.iter().all(|p| p.exists()) && probe.exists());

        folder("Requara.app", true);
        clean_leftovers(&target);
        for p in &gone {
            assert!(!p.exists(), "{}", p.display());
        }
        assert!(!probe.exists());
        for p in &kept {
            assert!(p.join("Contents/v").exists(), "{}", p.display());
        }
        assert!(target.join("Contents/v").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cant_be_written_fails_with_the_reason() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = scratch("readonly");
        let locked = dir.join("apps");
        fs::create_dir_all(&locked).unwrap();
        let target = locked.join("Requara.AppImage");
        fs::write(&target, b"old").unwrap();
        let new = dir.join("new.AppImage");
        fs::write(&new, b"new").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();

        let e = install(Platform::AppImage, &new, Some(&target))
            .unwrap_err()
            .to_string();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(e.contains("can't write to") && e.contains("apps"), "{e}");
        assert_eq!(
            fs::read(&target).unwrap(),
            b"old",
            "the installed copy is untouched"
        );
        assert_eq!(fs::read_dir(&locked).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_swap_replaces_a_folder_and_leaves_no_old_copy() {
        let dir = scratch("swap");
        let (staged, target) = (dir.join("staged"), dir.join("Requara.app"));
        fs::create_dir_all(staged.join("Contents")).unwrap();
        fs::write(staged.join("Contents/v"), "new").unwrap();
        fs::create_dir_all(target.join("Contents")).unwrap();
        fs::write(target.join("Contents/v"), "old").unwrap();
        swap_in(&staged, &target).unwrap();
        assert_eq!(
            fs::read_to_string(target.join("Contents/v")).unwrap(),
            "new"
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

        // A new copy that is not there: the old one is put back.
        assert!(swap_in(&dir.join("missing"), &target).is_err());
        assert_eq!(
            fs::read_to_string(target.join("Contents/v")).unwrap(),
            "new"
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    /// macOS: a real disk image, built with hdiutil, replaces an app bundle.
    #[cfg(target_os = "macos")]
    #[test]
    fn installs_a_disk_image_over_an_app_bundle() {
        let dir = scratch("dmg");
        let src = dir.join("src");
        let app = src.join("Requara.app/Contents/MacOS");
        fs::create_dir_all(&app).unwrap();
        fs::write(app.join("requara"), "new binary").unwrap();
        fs::write(src.join("Requara.app/Contents/Info.plist"), "<plist/>").unwrap();
        std::os::unix::fs::symlink("/Applications", src.join("Applications")).unwrap();
        let dmg = dir.join("Requara_9.9.9_aarch64.dmg");
        disk_image(&src, &dmg);

        let target = dir.join("apps/Requara.app");
        fs::create_dir_all(target.join("Contents/MacOS")).unwrap();
        fs::write(target.join("Contents/MacOS/requara"), "old binary").unwrap();
        fs::write(target.join("Contents/only-in-old"), "x").unwrap();

        let done = install(Platform::MacArm, &dmg, Some(&target)).unwrap();
        assert_eq!(done, Installed::Replaced(target.clone()));
        assert_eq!(
            fs::read_to_string(target.join("Contents/MacOS/requara")).unwrap(),
            "new binary"
        );
        assert!(
            !target.join("Contents/only-in-old").exists(),
            "replaced, not merged"
        );
        assert_eq!(
            fs::read_dir(dir.join("apps")).unwrap().count(),
            1,
            "no leftovers"
        );
        assert!(!dmg.with_extension("mount").exists(), "unmounted");

        // A file that is not a disk image: the bundle stays as it is.
        let junk = dir.join("junk.dmg");
        fs::write(&junk, "not a disk image").unwrap();
        assert!(install(Platform::MacArm, &junk, Some(&target)).is_err());
        assert_eq!(
            fs::read_to_string(target.join("Contents/MacOS/requara")).unwrap(),
            "new binary"
        );
        assert_eq!(fs::read_dir(dir.join("apps")).unwrap().count(), 1);
        assert!(install(Platform::MacArm, &dmg, Some(&dir.join("apps/Requara"))).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn decides_whether_a_download_may_replace_the_install() {
        // No team on the installed copy (ad-hoc or unsigned): as before.
        assert!(may_replace(None, None, true));
        assert!(may_replace(None, None, false), "unsigned release builds");
        assert!(may_replace(None, Some("TEAM1"), true));
        assert!(may_replace(None, Some("TEAM1"), false));
        // A team on the installed copy: the same team, and intact.
        assert!(may_replace(Some("TEAM1"), Some("TEAM1"), true));
        assert!(!may_replace(Some("TEAM1"), Some("TEAM1"), false));
        assert!(!may_replace(Some("TEAM1"), None, true), "ad-hoc download");
        assert!(
            !may_replace(Some("TEAM1"), None, false),
            "unsigned download"
        );
        assert!(!may_replace(Some("TEAM1"), Some("TEAM2"), true));
        assert!(!may_replace(Some("TEAM1"), Some("team1"), true));
    }

    #[test]
    fn reads_the_team_from_codesign() {
        let signed = "Executable=/Applications/Requara.app/Contents/MacOS/requara\nIdentifier=dev.requara.desktop\nSignature size=4785\nTeamIdentifier=AB12CD34EF\nSealed Resources version=2 rules=13 files=1\n";
        assert_eq!(parse_team(signed).as_deref(), Some("AB12CD34EF"));
        let adhoc = "Identifier=requara\nSignature=adhoc\nTeamIdentifier=not set\n";
        assert_eq!(parse_team(adhoc), None);
        assert_eq!(parse_team("TeamIdentifier=\n"), None);
        assert_eq!(
            parse_team("/x/Requara.app: code object is not signed at all\n"),
            None
        );
        assert_eq!(parse_team(""), None);
        assert_eq!(SignedDifferently.to_string(), SIGNED_DIFFERENTLY);

        // Finding 7: "no team" and "couldn't find out" are told apart.
        assert_eq!(
            team_from(true, signed).unwrap().as_deref(),
            Some("AB12CD34EF")
        );
        assert_eq!(team_from(true, adhoc).unwrap(), None);
        assert_eq!(
            team_from(false, "/x/Requara.app: code object is not signed at all\n").unwrap(),
            None
        );
        assert!(team_from(true, "").is_err(), "nothing readable");
        assert!(team_from(true, "Identifier=dev.requara.desktop\n").is_err());
        assert!(team_from(false, "").is_err(), "codesign failed");
        assert!(team_from(false, "/x/Requara.app: No such file or directory\n").is_err());
        assert!(
            team_from(false, signed).is_err(),
            "a failed run is not trusted"
        );
        assert!(team_of("/no/such/codesign", Path::new("/x/Requara.app")).is_err());
    }

    /// An app bundle with a real program in it, signed ad hoc (no key needed).
    #[cfg(target_os = "macos")]
    fn adhoc_app(app: &Path, marker: &str) {
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::copy("/usr/bin/true", app.join("Contents/MacOS/requara")).unwrap();
        fs::write(
            app.join("Contents/Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>requara</string>
<key>CFBundleIdentifier</key><string>dev.requara.test</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>{marker}</string>
</dict></plist>"#
            ),
        )
        .unwrap();
        run(
            Command::new(CODESIGN)
                .args(["--force", "--deep", "--sign", "-"])
                .arg(app),
            "signing the test app ad hoc",
        )
        .unwrap();
    }

    #[cfg(target_os = "macos")]
    fn disk_image(src: &Path, dmg: &Path) {
        // hdiutil create attaches a scratch image while it copies; two runs at
        // once (parallel tests) or a busy disk (CI under load) can make it
        // fail with no output. Run one at a time, and retry a failed run
        // without -quiet so a real failure still says why (#284).
        static HDIUTIL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = HDIUTIL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut last = None;
        for attempt in 1..=3 {
            let _ = fs::remove_file(dmg);
            let mut cmd = Command::new(HDIUTIL);
            cmd.arg("create");
            if attempt == 1 {
                cmd.arg("-quiet");
            }
            cmd.args(["-fs", "HFS+", "-volname", "Requara", "-srcfolder"])
                .arg(src)
                .arg(dmg);
            match run(&mut cmd, "building the test disk image") {
                Ok(()) => return,
                Err(e) => last = Some(e),
            }
            std::thread::sleep(std::time::Duration::from_millis(500 * attempt));
        }
        panic!("hdiutil failed 3 times: {:#}", last.unwrap());
    }

    /// Every file under `dir` with its bytes, to compare two states of a bundle.
    #[cfg(target_os = "macos")]
    fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
            for e in fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() && !p.is_symlink() {
                    walk(&p, root, out);
                } else {
                    let bytes = fs::read(&p).unwrap_or_default();
                    out.push((p.strip_prefix(root).unwrap().to_path_buf(), bytes));
                }
            }
        }
        let mut out = vec![];
        walk(dir, dir, &mut out);
        out.sort();
        out
    }

    /// macOS: an ad-hoc signed download replaces an ad-hoc signed install,
    /// and the copy put in place still has an intact signature.
    #[cfg(target_os = "macos")]
    #[test]
    fn an_adhoc_image_replaces_an_adhoc_install() {
        let dir = scratch("adhoc");
        adhoc_app(&dir.join("src/Requara.app"), "9.9.9");
        let dmg = dir.join("Requara_9.9.9_aarch64.dmg");
        disk_image(&dir.join("src"), &dmg);
        let target = dir.join("apps/Requara.app");
        adhoc_app(&target, "0.1.0");
        assert_eq!(team_of(CODESIGN, &target).unwrap(), None);

        install(Platform::MacArm, &dmg, Some(&target)).unwrap();
        let plist = fs::read_to_string(target.join("Contents/Info.plist")).unwrap();
        assert!(plist.contains("9.9.9"), "{plist}");
        assert!(signature_holds(CODESIGN, &target));
        assert_eq!(fs::read_dir(dir.join("apps")).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_identities_and_identifier() {
        let out = "  1) ACAB43646AEC61803C76A0E434BD5850AB241E08 \"Apple Development: A (B)\"\n  2) 0123456789abcdef0123456789abcdef01234567 \"X\"\n     2 valid identities found\n";
        assert_eq!(
            parse_identities(out),
            vec![
                "ACAB43646AEC61803C76A0E434BD5850AB241E08".to_string(),
                "0123456789abcdef0123456789abcdef01234567".to_string()
            ]
        );
        assert!(parse_identities("     0 valid identities found\n").is_empty());
        assert_eq!(
            parse_identifier("Executable=/x\nIdentifier=dev.requara.desktop\nFormat=app\n")
                .as_deref(),
            Some("dev.requara.desktop")
        );
        assert_eq!(parse_identifier("nothing"), None);
    }

    /// Stand-ins for `codesign` and `security` in `dir`. The fake codesign
    /// reads and writes an app's team in `Contents/team`; files in `dir`
    /// switch behaviour: `has-identity` (security lists one), `sign-fails`,
    /// `verify-fails`.
    #[cfg(target_os = "macos")]
    fn fake_tools(dir: &Path) -> (String, String) {
        use std::os::unix::fs::PermissionsExt as _;
        let d = dir.display();
        let codesign = dir.join("codesign");
        fs::write(
            &codesign,
            format!(
                r#"#!/bin/sh
for a; do app="$a"; done
case "$1" in
  -dv)
    echo "Identifier=dev.requara.desktop" >&2
    if [ -f "$app/Contents/team" ]; then echo "TeamIdentifier=$(cat "$app/Contents/team")" >&2
    else echo "TeamIdentifier=not set" >&2; fi ;;
  --verify) [ ! -f "{d}/verify-fails" ] || exit 1 ;;
  --force)
    echo "$@" >> "{d}/sign-log"
    [ ! -f "{d}/sign-hangs" ] || sleep 30
    [ ! -f "{d}/sign-fails" ] || exit 1
    echo TEAM1 > "$app/Contents/team" ;;
esac
"#
            ),
        )
        .unwrap();
        let security = dir.join("security");
        fs::write(
            &security,
            format!(
                r#"#!/bin/sh
case "$1" in
  find-certificate) cat "{d}/certs" ;;
  *)
    if [ -f "{d}/has-identity" ]; then
      echo '  1) BBBB43646AEC61803C76A0E434BD5850AB241E08 "Apple Development: O (Y)"'
      echo '  2) ACAB43646AEC61803C76A0E434BD5850AB241E08 "Apple Development: T (X)"'
      echo '     2 valid identities found'
    else echo '     0 valid identities found'; fi ;;
esac
"#
            ),
        )
        .unwrap();
        // Two certificates: OTHERTEAM's identity is listed first and must
        // never be used; TEAM1's is the one for the install.
        let cert = |hash: &str, team: &str| {
            use base64::Engine as _;
            let mut der = vec![0x30, 0x00, 0x06, 0x03, 0x55, 0x04, 0x0B, 0x0C, 2];
            der.extend_from_slice(b"G3");
            der.extend_from_slice(&[0x06, 0x03, 0x55, 0x04, 0x0B, 0x0C, team.len() as u8]);
            der.extend_from_slice(team.as_bytes());
            format!(
                "SHA-1 hash: {hash}\n-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
                base64::engine::general_purpose::STANDARD.encode(der)
            )
        };
        fs::write(
            dir.join("certs"),
            cert("BBBB43646AEC61803C76A0E434BD5850AB241E08", "OTHERTEAM")
                + &cert("ACAB43646AEC61803C76A0E434BD5850AB241E08", "TEAM1"),
        )
        .unwrap();
        for f in [&codesign, &security] {
            fs::set_permissions(f, fs::Permissions::from_mode(0o755)).unwrap();
        }
        (
            codesign.to_str().unwrap().to_string(),
            security.to_str().unwrap().to_string(),
        )
    }

    /// macOS (#601): an ad-hoc download over a team-signed install is
    /// re-signed with this Mac's identity for that team and put in place;
    /// with no identity, or a failed re-sign or check, the message is
    /// SIGNED_DIFFERENTLY and the installed copy is untouched.
    #[cfg(target_os = "macos")]
    #[test]
    fn an_adhoc_image_is_resigned_for_a_team_install() {
        let dir = scratch("resign");
        adhoc_app(&dir.join("src/Requara.app"), "9.9.9");
        let dmg = dir.join("Requara_9.9.9_aarch64.dmg");
        disk_image(&dir.join("src"), &dmg);
        let tools = dir.join("tools");
        fs::create_dir_all(&tools).unwrap();
        let (codesign, security) = fake_tools(&tools);
        let target = dir.join("apps/Requara.app");
        adhoc_app(&target, "0.1.0");
        fs::write(target.join("Contents/team"), "TEAM1\n").unwrap();
        let before = snapshot(&target);

        // No identity, then a failed signing, a check that fails, and a
        // signing run that hangs past the limit: refused.
        let limit = Duration::from_secs(1);
        for switch in ["", "sign-fails", "verify-fails", "sign-hangs"] {
            if !switch.is_empty() {
                fs::write(tools.join("has-identity"), "").unwrap();
                fs::write(tools.join(switch), "").unwrap();
            }
            // No elapsed-time limit here (#649): the mount and copy are not
            // what the limit covers, and they slow down under load. A signing
            // run that hangs is refused by its own limit; were it not, the fake
            // codesign would finish and the install would succeed, and the
            // unwrap_err below would fail.
            let e = install_dmg_using(&dmg, &target, &codesign, &security, limit).unwrap_err();
            assert!(e.is::<SignedDifferently>(), "{switch}: {e:#}");
            assert_eq!(e.to_string(), SIGNED_DIFFERENTLY);
            assert!(
                snapshot(&target) == before,
                "{switch}: the installed copy changed"
            );
            assert_eq!(fs::read_dir(dir.join("apps")).unwrap().count(), 1);
            if !switch.is_empty() {
                fs::remove_file(tools.join(switch)).unwrap();
            }
        }

        // A matching identity: re-signed, checked and put in place.
        fs::write(tools.join("has-identity"), "").unwrap();
        install_dmg_using(&dmg, &target, &codesign, &security, limit).unwrap();
        let plist = fs::read_to_string(target.join("Contents/Info.plist")).unwrap();
        assert!(plist.contains("9.9.9"), "{plist}");
        assert_eq!(
            team_of(&codesign, &target).unwrap().as_deref(),
            Some("TEAM1")
        );
        let log = fs::read_to_string(tools.join("sign-log")).unwrap();
        assert!(
            log.lines().last().unwrap().contains(
                "--identifier dev.requara.desktop --sign ACAB43646AEC61803C76A0E434BD5850AB241E08"
            ),
            "{log}"
        );
        assert!(
            !log.contains("BBBB"),
            "another team's identity was used: {log}"
        );
        assert_eq!(fs::read_dir(dir.join("apps")).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    /// The guard for the by-hand install tests: whether `target` would land in
    /// /Applications, however it is spelled (#605). The parent is canonicalized
    /// because the target itself may not exist yet. If the parent can't be
    /// resolved, the answer is yes.
    #[cfg(test)]
    fn is_under_applications(target: &Path) -> bool {
        let parent = target.parent().unwrap_or(Path::new("/"));
        let Ok(resolved) = fs::canonicalize(parent) else {
            return true;
        };
        ["/Applications", "/System/Volumes/Data/Applications"]
            .iter()
            .any(|root| resolved.starts_with(root))
    }

    #[test]
    fn the_guard_refuses_every_spelling_of_applications() {
        let dir = scratch("guard");
        assert!(!is_under_applications(&dir.join("Requara.app")));
        // A relative path that climbs out of the scratch dir into /Applications.
        let up = format!(
            "{}/{}Applications/Requara.app",
            dir.display(),
            "../".repeat(40)
        );
        assert!(is_under_applications(Path::new(&up)));
        // A symlink whose target is /Applications.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/Applications", dir.join("link")).unwrap();
            assert!(is_under_applications(&dir.join("link/Requara.app")));
        }
        // The data-volume spelling.
        assert!(is_under_applications(Path::new(
            "/System/Volumes/Data/Applications/Requara.app"
        )));
        let _ = fs::remove_dir_all(&dir);
    }

    /// #601, by hand with the real tools: installs the disk image at
    /// `REQUARA_REAL_DMG` over the app at `REQUARA_REAL_TARGET` (a scratch
    /// copy, never /Applications). Run with `--ignored`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn real_install_over_a_scratch_copy() {
        let dmg = PathBuf::from(std::env::var("REQUARA_REAL_DMG").unwrap());
        let target = PathBuf::from(std::env::var("REQUARA_REAL_TARGET").unwrap());
        assert!(
            !is_under_applications(&target),
            "refusing to install into /Applications"
        );
        install_dmg(&dmg, &target).unwrap();
        assert!(signature_holds(CODESIGN, &target));
    }

    /// Findings 6 and 7, macOS: the tools are run by full path, and when
    /// codesign can't be run the installed copy is not replaced.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_install_is_kept_when_codesign_cant_be_run() {
        for tool in [CODESIGN, HDIUTIL, DITTO] {
            assert!(tool.starts_with("/usr/bin/"), "{tool}");
            assert!(Path::new(tool).is_file(), "{tool}");
        }
        let dir = scratch("nocodesign");
        // Every case here is refused before the image is opened, so a
        // placeholder stands in for it: no hdiutil run, which stalls under
        // load. Installing a real image is covered by
        // an_adhoc_image_replaces_an_adhoc_install.
        let dmg = dir.join("Requara_9.9.9_aarch64.dmg");
        fs::write(&dmg, b"not a disk image").unwrap();
        let target = dir.join("apps/Requara.app");
        adhoc_app(&target, "0.1.0");
        let before = snapshot(&target);

        let missing = dir.join("no-such-codesign");
        let missing = missing.to_str().unwrap();
        assert!(team_of(missing, &target).is_err());
        let e =
            install_dmg_using(&dmg, &target, missing, "/usr/bin/false", SIGN_TIMEOUT).unwrap_err();
        assert!(!e.is::<SignedDifferently>());
        let e = format!("{e:#}");
        assert!(
            e.contains("couldn't check how the installed copy") && e.contains("was not replaced"),
            "{e}"
        );
        assert!(snapshot(&target) == before, "the installed copy changed");
        assert_eq!(fs::read_dir(dir.join("apps")).unwrap().count(), 1);
        assert!(!dmg.with_extension("mount").exists(), "nothing was mounted");

        // A tool that runs but reports nothing readable: refused as well.
        let e = install_dmg_using(
            &dmg,
            &target,
            "/usr/bin/true",
            "/usr/bin/false",
            SIGN_TIMEOUT,
        )
        .unwrap_err();
        assert!(format!("{e:#}").contains("did not say who signed"), "{e:#}");
        let e = install_dmg_using(
            &dmg,
            &target,
            "/usr/bin/false",
            "/usr/bin/false",
            SIGN_TIMEOUT,
        )
        .unwrap_err();
        assert!(format!("{e:#}").contains("codesign failed"), "{e:#}");
        assert!(snapshot(&target) == before, "the installed copy changed");
        assert!(!dmg.with_extension("mount").exists(), "nothing was mounted");
        let _ = fs::remove_dir_all(&dir);
    }

    /// A failed tool always says why: exit status, and its output or "no output".
    #[cfg(unix)]
    #[test]
    fn a_failed_command_says_why() {
        let e = run(&mut Command::new("/usr/bin/false"), "the step").unwrap_err();
        let e = format!("{e:#}");
        assert!(e.starts_with("the step failed (exit status: 1)"), "{e}");
        assert!(e.ends_with("no output"), "{e}");
        let e = run(
            Command::new("/bin/sh").args(["-c", "echo nope >&2; exit 3"]),
            "the step",
        )
        .unwrap_err();
        assert!(format!("{e:#}").contains("(exit status: 3): nope"), "{e:#}");
    }

    /// Finding 11, macOS: an app in the image that is a link is not followed.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_linked_app_in_the_image_is_not_installed() {
        let dir = scratch("linked");
        // A complete app, under a name that is not an app, and a link to it.
        adhoc_app(&dir.join("src/Payload"), "6.6.6");
        std::os::unix::fs::symlink("Payload", dir.join("src/Requara.app")).unwrap();
        let dmg = dir.join("Requara_9.9.9_aarch64.dmg");
        disk_image(&dir.join("src"), &dmg);
        let target = dir.join("apps/Requara.app");
        adhoc_app(&target, "0.1.0");
        let before = snapshot(&target);

        let e = install(Platform::MacArm, &dmg, Some(&target)).unwrap_err();
        assert!(format!("{e:#}").contains("has no app in it"), "{e:#}");
        assert!(snapshot(&target) == before, "the installed copy changed");
        assert_eq!(fs::read_dir(dir.join("apps")).unwrap().count(), 1);
        assert!(!dmg.with_extension("mount").exists(), "unmounted");

        // The same for the folders inside the app.
        let src = dir.join("src2");
        adhoc_app(&src.join("Real.bundle"), "6.6.6");
        fs::create_dir_all(src.join("Requara.app")).unwrap();
        std::os::unix::fs::symlink("../Real.bundle/Contents", src.join("Requara.app/Contents"))
            .unwrap();
        let dmg = dir.join("Requara_9.9.8_aarch64.dmg");
        disk_image(&src, &dmg);
        let e = install(Platform::MacArm, &dmg, Some(&target)).unwrap_err();
        assert!(format!("{e:#}").contains("incomplete"), "{e:#}");
        assert!(snapshot(&target) == before, "the installed copy changed");
        let _ = fs::remove_dir_all(&dir);
    }

    /// macOS, by hand: the guard against a copy signed with a real identity.
    /// `REQUARA_UPDATE_SIGNED_APP=/Applications/Requara.app cargo test guard_keeps -- --ignored --nocapture`
    /// The named app is only read: the test works on a copy of it.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "needs REQUARA_UPDATE_SIGNED_APP: an app signed with a team identity"]
    fn guard_keeps_a_signed_install_when_the_image_is_adhoc() {
        let signed = PathBuf::from(
            std::env::var_os("REQUARA_UPDATE_SIGNED_APP").expect("REQUARA_UPDATE_SIGNED_APP"),
        );
        let dir = scratch("guard");
        let target = dir.join("apps/Requara.app");
        fs::create_dir_all(dir.join("apps")).unwrap();
        run(
            Command::new(DITTO).arg(&signed).arg(&target),
            "copying the signed app",
        )
        .unwrap();
        let team = team_of(CODESIGN, &target)
            .unwrap()
            .expect("the app has a TeamIdentifier");
        assert!(signature_holds(CODESIGN, &target));
        let before = snapshot(&target);

        adhoc_app(&dir.join("src/Requara.app"), "9.9.9");
        let dmg = dir.join("Requara_9.9.9_aarch64.dmg");
        disk_image(&dir.join("src"), &dmg);

        let e = install(Platform::MacArm, &dmg, Some(&target)).unwrap_err();
        assert!(e.is::<SignedDifferently>(), "{e:#}");
        assert!(snapshot(&target) == before, "the installed copy changed");
        assert_eq!(team_of(CODESIGN, &target).unwrap(), Some(team));
        assert!(signature_holds(CODESIGN, &target));
        assert_eq!(
            fs::read_dir(dir.join("apps")).unwrap().count(),
            1,
            "the staged copy is removed"
        );
        assert!(!dmg.with_extension("mount").exists(), "unmounted");
        println!("refused, {} files unchanged: {e}", before.len());
        let _ = fs::remove_dir_all(&dir);
    }

    /// By hand only: the real thing against GitHub, into a copy of the app.
    /// `REQUARA_UPDATE_TARGET=/path/to/copy/Requara.app cargo test live_update -- --ignored --nocapture`
    /// It pretends to be 0.0.1, so the newest release is always an update.
    #[test]
    #[ignore = "downloads the newest release from GitHub; needs REQUARA_UPDATE_TARGET"]
    fn live_update_into_a_copy() {
        let Some(target) = std::env::var_os(ENV_TARGET).map(PathBuf::from) else {
            panic!("set {ENV_TARGET} to a copy of the app, never the installed one");
        };
        assert!(
            !is_under_applications(&target),
            "refusing to replace an installed app"
        );
        let platform = Platform::current();
        let source = Source::current();
        let release = check(&source, v("0.0.1"), platform, false)
            .unwrap()
            .unwrap();
        let asset = pick_asset(&release, platform).expect("an asset for this platform");
        println!(
            "newest: {} ({}, {} MB, {:?})",
            release.version,
            asset.name,
            megabytes(asset.size),
            asset.digest
        );
        println!("notes: {:?}", parse_notes(&release.notes));
        let dir = scratch("live");
        let progress = Progress::default();
        let file = download(asset, &dir, &progress, &source).unwrap();
        println!(
            "downloaded {} bytes, checksum ok",
            progress.done.load(Ordering::Relaxed)
        );
        match install(platform, &file, Some(&install_target(platform).unwrap())) {
            Ok(done) => println!("installed: {done:?}"),
            Err(e) if e.is::<SignedDifferently>() => println!("refused: {e}"),
            Err(e) => panic!("{e:#}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
