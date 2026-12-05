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
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

/// The public repository the releases are published in.
pub const REPO: &str = "anilcharles/Requara";
/// Desktop releases are tagged `desktop-vX.Y.Z` (the server has its own tags).
const TAG_PREFIX: &str = "desktop-v";

/// For tests only: read the release list from this URL instead of GitHub.
/// With it set, plain http downloads are allowed too (a local fixture).
pub const ENV_RELEASES_URL: &str = "REQUARA_UPDATE_RELEASES_URL";
/// For tests only: replace this app bundle or AppImage instead of the running one.
pub const ENV_TARGET: &str = "REQUARA_UPDATE_TARGET";

// ----- versions -----

/// A plain `X.Y.Z` version. Pre-release tags do not parse, so they are never offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    pub fn parse(s: &str) -> Option<Self> {
        let mut parts = s.trim().split('.');
        let mut next = || -> Option<u64> {
            let p = parts.next()?;
            (!p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())).then(|| p.parse().ok())?
        };
        let v = Self {
            major: next()?,
            minor: next()?,
            patch: next()?,
        };
        parts.next().is_none().then_some(v)
    }

    /// The version this build was compiled as.
    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("the package version is X.Y.Z")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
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
pub fn newest_release(json: &str) -> Result<Option<Release>> {
    let raw: Vec<RawRelease> =
        serde_json::from_str(json).context("the release list is not what GitHub sends")?;
    Ok(raw
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| {
            let version = Version::parse(r.tag_name.strip_prefix(TAG_PREFIX)?)?;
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
        .max_by_key(|r| r.version))
}

/// Where the release list is read from.
pub fn releases_url() -> String {
    std::env::var(ENV_RELEASES_URL)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("https://api.github.com/repos/{REPO}/releases?per_page=100"))
}

/// True when the test override is set, which also allows plain http downloads.
pub fn is_test_source() -> bool {
    std::env::var_os(ENV_RELEASES_URL).is_some_and(|s| !s.is_empty())
}

fn http(timeout: Option<Duration>) -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .user_agent(concat!("Requara-desktop/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .timeout(timeout)
        .build()?)
}

/// Asks `url` for the release list. Returns the newest desktop release when it
/// is newer than `current`, and `None` when this copy is up to date.
pub fn check(url: &str, current: Version) -> Result<Option<Release>> {
    let body = http(Some(Duration::from_secs(30)))?
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .send()?
        .error_for_status()?
        .text()?;
    Ok(newest_release(&body)?.filter(|r| r.version > current))
}

// ----- which download fits this computer -----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    MacArm,
    MacIntel,
    Windows,
    /// Linux, running from an AppImage (`$APPIMAGE` is set).
    AppImage,
    /// Linux, installed some other way (.deb, pacman): it can't replace itself.
    LinuxPackage,
}

impl Platform {
    pub fn current() -> Self {
        Self::detect(
            std::env::consts::OS,
            std::env::consts::ARCH,
            std::env::var_os("APPIMAGE").is_some_and(|s| !s.is_empty()),
        )
    }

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

/// Checks a file's SHA-256 (hex) against GitHub's `digest` field. No digest
/// means nothing to check; a digest that differs, or one in a form this
/// build can't check, is an error.
pub fn verify_digest(expected: Option<&str>, actual_hex: &str) -> Result<()> {
    let Some(expected) = expected.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let Some(want) = expected.strip_prefix("sha256:") else {
        bail!(
            "the release's checksum ({expected}) is not SHA-256, so the download can't be checked"
        );
    };
    if !want.eq_ignore_ascii_case(actual_hex) {
        bail!(
            "the download doesn't match the checksum published with the release (expected {want}, got {actual_hex})"
        );
    }
    Ok(())
}

/// Where downloads are kept until they are installed.
pub fn download_dir() -> Result<PathBuf> {
    Ok(dirs::cache_dir()
        .ok_or_else(|| anyhow!("no cache directory on this system"))?
        .join("Requara")
        .join("updates"))
}

/// Downloads `asset` into `dir` and returns the file. The file only exists
/// under its final name once it is complete and its checksum matched.
pub fn download(
    asset: &Asset,
    dir: &Path,
    progress: &Progress,
    allow_http: bool,
) -> Result<PathBuf, DownloadError> {
    let name = Path::new(&asset.name)
        .file_name()
        .map(PathBuf::from)
        .ok_or_else(|| DownloadError::Failed("the release's file has no name".into()))?;
    let dest = dir.join(&name);
    let part = dir.join(format!("{}.part", name.to_string_lossy()));
    let result = download_to(asset, &part, progress, allow_http);
    match result {
        Ok(()) => fs::rename(&part, &dest)
            .map(|()| dest)
            .map_err(|e| DownloadError::Failed(format!("couldn't keep the download: {e}"))),
        Err(e) => {
            let _ = fs::remove_file(&part);
            Err(e)
        }
    }
}

fn download_to(
    asset: &Asset,
    part: &Path,
    progress: &Progress,
    allow_http: bool,
) -> Result<(), DownloadError> {
    let fail = |m: String| DownloadError::Failed(m);
    let url =
        url::Url::parse(&asset.url).map_err(|e| fail(format!("bad download address: {e}")))?;
    if url.scheme() != "https" && !(allow_http && url.scheme() == "http") {
        return Err(fail(format!(
            "the download address is not https ({})",
            asset.url
        )));
    }
    let host = url.host_str().unwrap_or("the server").to_string();
    if let Some(dir) = part.parent() {
        fs::create_dir_all(dir)
            .map_err(|e| fail(format!("couldn't create {}: {e}", dir.display())))?;
    }
    let mut resp = http(None)
        .and_then(|c| Ok(c.get(url).send()?.error_for_status()?))
        .map_err(|e| fail(format!("{e:#} ({host})")))?;
    let total = resp
        .content_length()
        .filter(|n| *n > 0)
        .unwrap_or(asset.size);
    progress.total.store(total, Ordering::Relaxed);
    progress.done.store(0, Ordering::Relaxed);

    let mut file =
        fs::File::create(part).map_err(|e| fail(format!("couldn't write the download: {e}")))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    loop {
        if progress.cancel.load(Ordering::Relaxed) {
            return Err(DownloadError::Cancelled);
        }
        let n = resp.read(&mut buf).map_err(|e| {
            fail(format!(
                "{e} after {} of {} MB ({host})",
                megabytes(done),
                megabytes(total)
            ))
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])
            .map_err(|e| fail(format!("couldn't write the download: {e}")))?;
        done += n as u64;
        progress.done.store(done, Ordering::Relaxed);
    }
    file.flush()
        .map_err(|e| fail(format!("couldn't write the download: {e}")))?;
    if asset.size > 0 && done != asset.size {
        return Err(fail(format!(
            "the download stopped after {} of {} MB ({host})",
            megabytes(done),
            megabytes(asset.size)
        )));
    }
    verify_digest(asset.digest.as_deref(), &hex(&hasher.finalize()))
        .map_err(|e| fail(format!("{e}")))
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
        Platform::AppImage => std::env::var_os("APPIMAGE")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| anyhow!("Requara is not running from an AppImage")),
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
        bail!("{what} failed: {}", err.trim());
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

/// The team that signed the app bundle at `app`, if any.
fn team_of(app: &Path) -> Option<String> {
    let out = Command::new("codesign").arg("-dv").arg(app).output().ok()?;
    // codesign describes the signature on stderr.
    parse_team(&String::from_utf8_lossy(&out.stderr))
}

/// Whether the signature of the bundle at `app` is present and intact.
fn signature_holds(app: &Path) -> bool {
    Command::new("codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(app)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// macOS: mounts the disk image, copies its app beside the installed bundle
/// and swaps the two. The running app keeps working from the old files.
/// An update signed differently from an installed copy that has a signing
/// team is not put in place: the error is [`SignedDifferently`].
fn install_dmg(dmg: &Path, target: &Path) -> Result<()> {
    if target.extension().is_none_or(|e| e != "app") {
        bail!("{} is not an app bundle", target.display());
    }
    check_writable(target)?;
    let staged = sibling(target, "update")?;
    let mount = dmg.with_extension("mount");
    remove_any(&staged);
    let _ = fs::create_dir_all(&mount);
    run(
        Command::new("hdiutil")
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
        let app = fs::read_dir(&mount)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "app") && p.is_dir())
            .ok_or_else(|| anyhow!("the disk image has no app in it"))?;
        if !app.join("Contents").join("MacOS").is_dir() {
            bail!("the app in the disk image is incomplete");
        }
        // ditto keeps symlinks, permissions and extended attributes.
        run(
            Command::new("ditto").arg(&app).arg(&staged),
            "copying the new app",
        )?;
        // Decided here, after the download: only the copy itself says how it
        // is signed. Only an installed copy with a team needs the checks.
        if let Some(installed) = team_of(target)
            && !may_replace(
                Some(&installed),
                team_of(&staged).as_deref(),
                signature_holds(&staged),
            )
        {
            return Err(SignedDifferently.into());
        }
        swap_in(&staged, target)
    })();
    let _ = Command::new("hdiutil")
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

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn versions_parse_and_compare() {
        assert_eq!(
            v("0.2.0"),
            Version {
                major: 0,
                minor: 2,
                patch: 0
            }
        );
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
            "1.2.3-rc1",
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

    #[test]
    fn picks_the_newest_published_desktop_release() {
        let r = newest_release(LIST).unwrap().unwrap();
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
        assert_eq!(newest_release(none).unwrap(), None);
        assert_eq!(newest_release("[]").unwrap(), None);
        assert!(newest_release(r#"{"message":"rate limited"}"#).is_err());
    }

    #[test]
    fn picks_the_asset_for_each_platform() {
        let r = newest_release(LIST).unwrap().unwrap();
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
        let r = newest_release(LIST).unwrap().unwrap();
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
        assert!(verify_digest(None, &sum).is_ok());
        assert!(verify_digest(Some(""), &sum).is_ok());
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

    /// Serves `/releases` (the list, with the asset on this server) and
    /// `/asset` (the file; cut short when `truncate`). Returns the base URL.
    fn serve(asset: Vec<u8>, name: &str, digest: Option<String>, truncate: bool) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let list = serde_json::json!([
            {"tag_name": "server-v9.9.9", "assets": []},
            {"tag_name": "desktop-v9.9.9", "draft": false, "prerelease": false,
             "published_at": "2026-12-03T10:00:00Z", "body": "### Features\n\n* **desktop:** more",
             "assets": [{"name": name, "browser_download_url": format!("{base}/asset"),
                         "size": asset.len(), "digest": digest}]}
        ])
        .to_string();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut first = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let _ = reader.read_line(&mut first);
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                let (kind, body): (&str, &[u8]) = if first.contains("/asset") {
                    ("application/octet-stream", &asset)
                } else {
                    ("application/json", list.as_bytes())
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let send = if truncate && first.contains("/asset") {
                    &body[..body.len() / 2]
                } else {
                    body
                };
                let _ = stream.write_all(send);
            }
        });
        base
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
        assert_eq!(
            check(&format!("{base}/releases"), v("9.9.9")).unwrap(),
            None
        );
        let release = check(&format!("{base}/releases"), v("0.1.3"))
            .unwrap()
            .unwrap();
        assert_eq!(release.version, v("9.9.9"));
        let asset = pick_asset(&release, Platform::AppImage).unwrap();

        // https only, unless the test source is in use.
        let progress = Progress::default();
        let refused = download(asset, &dir.join("dl"), &progress, false);
        assert!(matches!(&refused, Err(DownloadError::Failed(m)) if m.contains("not https")));

        let file = download(asset, &dir.join("dl"), &progress, true).unwrap();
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
        let release = check(&format!("{base}/releases"), v("0.1.3"))
            .unwrap()
            .unwrap();
        let asset = pick_asset(&release, Platform::AppImage).unwrap();
        let r = download(asset, &dir, &Progress::default(), true);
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
        let release = check(&format!("{base}/releases"), v("0.1.3"))
            .unwrap()
            .unwrap();
        let asset = pick_asset(&release, Platform::AppImage).unwrap();
        let r = download(asset, &dir, &Progress::default(), true);
        assert!(
            matches!(&r, Err(DownloadError::Failed(m)) if m.contains(" MB (127.0.0.1)")),
            "{r:?}"
        );

        let cancelled = Progress::default();
        cancelled.cancel.store(true, Ordering::Relaxed);
        let r = download(asset, &dir, &cancelled, true);
        assert!(matches!(r, Err(DownloadError::Cancelled)));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "no file is kept");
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
        run(
            Command::new("hdiutil")
                .args([
                    "create",
                    "-quiet",
                    "-fs",
                    "HFS+",
                    "-volname",
                    "Requara",
                    "-srcfolder",
                ])
                .arg(&src)
                .arg(&dmg),
            "building the test disk image",
        )
        .unwrap();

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
            Command::new("codesign")
                .args(["--force", "--deep", "--sign", "-"])
                .arg(app),
            "signing the test app ad hoc",
        )
        .unwrap();
    }

    #[cfg(target_os = "macos")]
    fn disk_image(src: &Path, dmg: &Path) {
        run(
            Command::new("hdiutil")
                .args([
                    "create",
                    "-quiet",
                    "-fs",
                    "HFS+",
                    "-volname",
                    "Requara",
                    "-srcfolder",
                ])
                .arg(src)
                .arg(dmg),
            "building the test disk image",
        )
        .unwrap();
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
        assert_eq!(team_of(&target), None);

        install(Platform::MacArm, &dmg, Some(&target)).unwrap();
        let plist = fs::read_to_string(target.join("Contents/Info.plist")).unwrap();
        assert!(plist.contains("9.9.9"), "{plist}");
        assert!(signature_holds(&target));
        assert_eq!(fs::read_dir(dir.join("apps")).unwrap().count(), 1);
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
            Command::new("ditto").arg(&signed).arg(&target),
            "copying the signed app",
        )
        .unwrap();
        let team = team_of(&target).expect("the app has a TeamIdentifier");
        assert!(signature_holds(&target));
        let before = snapshot(&target);

        adhoc_app(&dir.join("src/Requara.app"), "9.9.9");
        let dmg = dir.join("Requara_9.9.9_aarch64.dmg");
        disk_image(&dir.join("src"), &dmg);

        let e = install(Platform::MacArm, &dmg, Some(&target)).unwrap_err();
        assert!(e.is::<SignedDifferently>(), "{e:#}");
        assert!(snapshot(&target) == before, "the installed copy changed");
        assert_eq!(team_of(&target), Some(team));
        assert!(signature_holds(&target));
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
            !target.starts_with("/Applications"),
            "refusing to replace an installed app"
        );
        let platform = Platform::current();
        let release = check(&releases_url(), v("0.0.1")).unwrap().unwrap();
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
        let file = download(asset, &dir, &progress, is_test_source()).unwrap();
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
