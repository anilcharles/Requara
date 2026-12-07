//! The local data backup taken before the first beta installs, and putting
//! it back for "Return to stable" (design/proposals/2026-12-07-beta-safety.md).
//!
//! The data is everything in the app's folder (`settings::config_dir()`)
//! except the `Backups` folder itself. One backup is kept: the one taken
//! before the first beta after a stable version. Later betas keep it, so
//! returning always goes back to the last stable data.
//!
//! Every function takes the data folder as an argument, so the tests run on
//! temporary folders and never on the real one.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::update::Version;

/// The folder inside the data folder that holds the backups.
pub const BACKUPS: &str = "Backups";
/// The description written into each backup.
const META: &str = "backup.json";
/// Backup folder names start with this.
const PREFIX: &str = "pre-beta-";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Meta {
    /// The stable version whose data this is.
    stable: String,
    /// When it was taken (Unix seconds).
    taken: i64,
    /// The size of the data in bytes.
    bytes: u64,
}

/// A finished backup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    pub dir: PathBuf,
    pub stable: Version,
    pub taken: i64,
    pub bytes: u64,
}

/// Whether installing `target` over `current` needs a backup first: only
/// the first beta after a stable version. A beta after a beta keeps the
/// backup it already has.
pub fn needed(current: &Version, target: &Version) -> bool {
    target.is_pre() && !current.is_pre()
}

fn backups_dir(data: &Path) -> PathBuf {
    data.join(BACKUPS)
}

/// The day `taken` was, as `yyyy-mm-dd` (local time).
fn day(taken: i64) -> String {
    jiff::Timestamp::from_second(taken)
        .map(|t| {
            t.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_else(|_| "unknown".into())
}

/// Copies `from` to `to` (a file, or a folder and all it holds). Symbolic
/// links are copied as what they point to. Returns the bytes copied.
fn copy_tree(from: &Path, to: &Path) -> io::Result<u64> {
    let meta = fs::metadata(from)?;
    if meta.is_dir() {
        fs::create_dir_all(to)?;
        let mut total = 0;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            total += copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(total)
    } else {
        let n = fs::copy(from, to)?;
        // `fs::copy` can return before the data reaches the disk.
        fs::File::open(to)?.sync_all()?;
        Ok(n)
    }
}

/// The entries of the data folder that are data (everything but `Backups`).
fn data_entries(data: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(data)? {
        let entry = entry?;
        if entry.file_name() != BACKUPS {
            out.push(entry.path());
        }
    }
    out.sort();
    Ok(out)
}

fn remove(p: &Path) -> io::Result<()> {
    match fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(p),
        Ok(_) => fs::remove_file(p),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Backs up the data in `data` as the data of `stable`, taken at `now`.
/// Nothing is left behind if it fails. On success the older backups are
/// removed, so there is one.
pub fn create(data: &Path, stable: &Version, now: i64) -> Result<Backup> {
    let root = backups_dir(data);
    fs::create_dir_all(&root).with_context(|| format!("couldn't create {}", root.display()))?;
    let staging = root.join(format!(".partial-{}", std::process::id()));
    let _ = remove(&staging);
    let made = (|| -> Result<u64> {
        fs::create_dir(&staging)?;
        let mut bytes = 0;
        for entry in data_entries(data)? {
            let name = entry
                .file_name()
                .ok_or_else(|| anyhow!("a nameless entry"))?;
            bytes += copy_tree(&entry, &staging.join(name))
                .with_context(|| format!("couldn't copy {}", entry.display()))?;
        }
        let meta = Meta {
            stable: stable.to_string(),
            taken: now,
            bytes,
        };
        fs::write(staging.join(META), serde_json::to_vec_pretty(&meta)?)?;
        Ok(bytes)
    })();
    let bytes = match made {
        Ok(b) => b,
        Err(e) => {
            let _ = remove(&staging);
            return Err(e);
        }
    };
    let base = format!("{PREFIX}{stable}-{}", day(now));
    let mut dir = root.join(&base);
    let mut n = 2;
    while dir.exists() {
        dir = root.join(format!("{base}-{n}"));
        n += 1;
    }
    if let Err(e) = fs::rename(&staging, &dir) {
        let _ = remove(&staging);
        return Err(e).context("couldn't finish the backup");
    }
    for old in all(data) {
        if old.dir != dir {
            let _ = remove(&old.dir);
        }
    }
    Ok(Backup {
        dir,
        stable: stable.clone(),
        taken: now,
        bytes,
    })
}

/// Every finished backup in `data`.
fn all(data: &Path) -> Vec<Backup> {
    let Ok(entries) = fs::read_dir(backups_dir(data)) else {
        return vec![];
    };
    entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(PREFIX))
        .filter_map(|e| {
            let dir = e.path();
            let meta: Meta = serde_json::from_slice(&fs::read(dir.join(META)).ok()?).ok()?;
            Some(Backup {
                stable: Version::parse(&meta.stable)?,
                taken: meta.taken,
                bytes: meta.bytes,
                dir,
            })
        })
        .collect()
}

/// The backup "Return to stable" restores: the newest one.
pub fn latest(data: &Path) -> Option<Backup> {
    all(data).into_iter().max_by_key(|b| b.taken)
}

/// On a stable version, removes the backups of older stable versions: a
/// newer stable has run, so they are no longer needed.
pub fn prune(data: &Path, running: &Version) {
    if running.is_pre() {
        return;
    }
    for b in all(data) {
        if b.stable < *running {
            let _ = remove(&b.dir);
        }
    }
    // A backup that was cut off (the app quit while it ran).
    if let Ok(entries) = fs::read_dir(backups_dir(data)) {
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().starts_with(".partial-") {
                let _ = remove(&e.path());
            }
        }
    }
}

/// The beta data set aside by [`restore`] until the new version is in place.
#[must_use = "keep or undo the restore"]
pub struct Restored {
    data: PathBuf,
    aside: PathBuf,
}

impl Restored {
    /// The return is done: the beta data goes.
    pub fn commit(self) {
        let _ = remove(&self.aside);
    }

    /// The return failed after the restore: the beta data comes back as it was.
    pub fn undo(self) -> Result<()> {
        put_back(&self.data, &self.aside)
    }
}

/// Removes what is in `data` now (but `Backups`) and moves `aside`'s entries back.
fn put_back(data: &Path, aside: &Path) -> Result<()> {
    for entry in data_entries(data)? {
        remove(&entry).with_context(|| format!("couldn't remove {}", entry.display()))?;
    }
    for entry in fs::read_dir(aside)? {
        let entry = entry?;
        fs::rename(entry.path(), data.join(entry.file_name()))?;
    }
    fs::remove_dir(aside)?;
    Ok(())
}

/// Puts `backup` back as the data in `data`. The data there now is moved
/// aside first (a rename, so nothing is copied or lost) and comes back if
/// anything fails. Keep it with [`Restored::commit`] once the stable version
/// is installed, or bring it back with [`Restored::undo`].
pub fn restore(data: &Path, backup: &Backup) -> Result<Restored> {
    if !backup.dir.join(META).is_file() {
        bail!("the backup at {} is missing", backup.dir.display());
    }
    let aside = backups_dir(data).join(format!(".beta-data-{}", std::process::id()));
    if aside.exists() {
        remove(&aside)?;
    }
    fs::create_dir_all(&aside)?;
    // Move the beta data aside.
    for entry in data_entries(data)? {
        let name = entry
            .file_name()
            .ok_or_else(|| anyhow!("a nameless entry"))?;
        if let Err(e) = fs::rename(&entry, aside.join(name)) {
            let _ = put_back(data, &aside);
            return Err(e).context("couldn't set the beta data aside");
        }
    }
    let copied = (|| -> Result<()> {
        for entry in fs::read_dir(&backup.dir)? {
            let entry = entry?;
            if entry.file_name() == META {
                continue;
            }
            copy_tree(&entry.path(), &data.join(entry.file_name()))
                .with_context(|| format!("couldn't restore {}", entry.path().display()))?;
        }
        Ok(())
    })();
    if let Err(e) = copied {
        put_back(data, &aside).context("couldn't put the beta data back")?;
        return Err(e);
    }
    Ok(Restored {
        data: data.to_path_buf(),
        aside,
    })
}

/// The reason in "Couldn't back up your data (…)".
pub fn failure_reason(e: &anyhow::Error) -> String {
    let full = e
        .chain()
        .find_map(|c| c.downcast_ref::<io::Error>())
        .is_some_and(|io| io.kind() == io::ErrorKind::StorageFull || io.raw_os_error() == Some(28));
    if full {
        "not enough disk space".into()
    } else {
        format!("{e:#}")
    }
}

/// `path` with the home folder written as `~`, as the design shows it.
pub fn display_path(path: &Path) -> String {
    if cfg!(not(windows))
        && let Some(home) = dirs::home_dir()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return format!("~/{}", rest.display());
    }
    path.display().to_string()
}

/// `6 Dec 2026, 14:02` (local time).
pub fn taken_at(taken: i64) -> String {
    jiff::Timestamp::from_second(taken)
        .map(|t| {
            t.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%-d %b %Y, %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// `6 Dec 2026` (local time).
pub fn taken_on(taken: i64) -> String {
    jiff::Timestamp::from_second(taken)
        .map(|t| {
            t.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%-d %b %Y")
                .to_string()
        })
        .unwrap_or_default()
}

/// Shows `dir` in the file manager.
pub fn reveal(dir: &Path) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open")
        .arg("-R")
        .arg(dir)
        .spawn();
    #[cfg(not(target_os = "macos"))]
    let _ = open::that_detached(dir);
}

/// The button that does [`reveal`].
pub const REVEAL_LABEL: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else if cfg!(windows) {
    "Show in Explorer"
} else {
    "Open folder"
};

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    /// A data folder like the app's: settings, requests and a subfolder.
    fn sample() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("settings.json"), r#"{"update_betas":true}"#).unwrap();
        fs::write(d.path().join("requests-v2.json"), "stable requests").unwrap();
        fs::create_dir(d.path().join("cache")).unwrap();
        fs::write(d.path().join("cache").join("a.bin"), [1u8, 2, 3]).unwrap();
        d
    }

    fn read(p: &Path) -> String {
        fs::read_to_string(p).unwrap()
    }

    const DEC6: i64 = 1_765_029_720; // 2025-12-06T14:02:00Z

    #[test]
    fn only_the_first_beta_after_stable_needs_a_backup() {
        assert!(needed(&v("0.1.5"), &v("0.1.6-beta.1")));
        assert!(!needed(&v("0.1.6-beta.1"), &v("0.1.6-beta.2")));
        assert!(!needed(&v("0.1.5"), &v("0.1.6")));
        assert!(!needed(&v("0.1.6-beta.2"), &v("0.1.6")));
    }

    #[test]
    fn a_backup_copies_the_data_but_not_the_backups() {
        let d = sample();
        let b = create(d.path(), &v("0.1.5"), DEC6).unwrap();
        assert!(b.dir.starts_with(d.path().join(BACKUPS)));
        let name = b.dir.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.starts_with("pre-beta-0.1.5-"), "{name}");
        assert_eq!(read(&b.dir.join("requests-v2.json")), "stable requests");
        assert_eq!(
            fs::read(b.dir.join("cache").join("a.bin")).unwrap(),
            [1, 2, 3]
        );
        assert!(!b.dir.join(BACKUPS).exists());
        assert_eq!(b.bytes, 15 + 21 + 3);
        assert_eq!(latest(d.path()), Some(b.clone()));
        // The data itself is untouched.
        assert_eq!(read(&d.path().join("requests-v2.json")), "stable requests");
        // A second backup replaces the first: one is kept.
        let b2 = create(d.path(), &v("0.1.7"), DEC6 + 86_400).unwrap();
        assert!(!b.dir.exists());
        assert_eq!(latest(d.path()), Some(b2));
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_backup_leaves_nothing_and_says_why() {
        use std::os::unix::fs::PermissionsExt;
        let d = sample();
        let locked = d.path().join("locked.json");
        fs::write(&locked, "x").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let err = create(d.path(), &v("0.1.5"), DEC6).unwrap_err();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(failure_reason(&err).contains("locked.json"), "{err:#}");
        assert_eq!(latest(d.path()), None);
        let left: Vec<_> = fs::read_dir(d.path().join(BACKUPS)).unwrap().collect();
        assert!(left.is_empty(), "the partial backup is removed");
    }

    #[test]
    fn a_full_disk_reads_as_not_enough_space() {
        let e = anyhow::Error::from(io::Error::from(io::ErrorKind::StorageFull))
            .context("couldn't copy x");
        assert_eq!(failure_reason(&e), "not enough disk space");
        let e = anyhow::Error::from(io::Error::from_raw_os_error(28));
        assert_eq!(failure_reason(&e), "not enough disk space");
    }

    #[test]
    fn restore_brings_back_the_stable_data_and_commit_drops_the_beta_data() {
        let d = sample();
        let b = create(d.path(), &v("0.1.5"), DEC6).unwrap();
        // The beta changes, adds and removes things.
        fs::write(d.path().join("requests-v2.json"), "beta requests").unwrap();
        fs::write(d.path().join("beta-only.json"), "new").unwrap();
        fs::remove_dir_all(d.path().join("cache")).unwrap();

        let r = restore(d.path(), &b).unwrap();
        assert_eq!(read(&d.path().join("requests-v2.json")), "stable requests");
        assert!(!d.path().join("beta-only.json").exists());
        assert_eq!(
            fs::read(d.path().join("cache").join("a.bin")).unwrap(),
            [1, 2, 3]
        );
        assert!(!d.path().join(META).exists(), "the description is not data");
        r.commit();
        let left: Vec<_> = fs::read_dir(d.path().join(BACKUPS))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(
            left,
            vec![b.dir.file_name().unwrap().to_owned()],
            "only the backup stays"
        );
        // The backup itself is still whole.
        assert_eq!(read(&b.dir.join("requests-v2.json")), "stable requests");
    }

    #[test]
    fn undo_puts_the_beta_data_back_exactly() {
        let d = sample();
        let b = create(d.path(), &v("0.1.5"), DEC6).unwrap();
        fs::write(d.path().join("requests-v2.json"), "beta requests").unwrap();
        fs::write(d.path().join("beta-only.json"), "new").unwrap();
        let r = restore(d.path(), &b).unwrap();
        r.undo().unwrap();
        assert_eq!(read(&d.path().join("requests-v2.json")), "beta requests");
        assert_eq!(read(&d.path().join("beta-only.json")), "new");
        assert!(latest(d.path()).is_some(), "the backup is kept");
        let names: Vec<_> = fs::read_dir(d.path().join(BACKUPS))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(names.iter().all(|n| n.starts_with(PREFIX)), "{names:?}");
    }

    #[test]
    fn a_missing_backup_changes_nothing() {
        let d = sample();
        let b = create(d.path(), &v("0.1.5"), DEC6).unwrap();
        fs::remove_dir_all(&b.dir).unwrap();
        fs::write(d.path().join("requests-v2.json"), "beta requests").unwrap();
        assert!(restore(d.path(), &b).is_err());
        assert_eq!(read(&d.path().join("requests-v2.json")), "beta requests");
        assert_eq!(latest(d.path()), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_restore_that_fails_halfway_puts_the_beta_data_back() {
        use std::os::unix::fs::PermissionsExt;
        let d = sample();
        let b = create(d.path(), &v("0.1.5"), DEC6).unwrap();
        fs::write(d.path().join("requests-v2.json"), "beta requests").unwrap();
        // A file in the backup that can't be read.
        let bad = b.dir.join("zz-unreadable");
        fs::write(&bad, "x").unwrap();
        fs::set_permissions(&bad, fs::Permissions::from_mode(0o000)).unwrap();
        let res = restore(d.path(), &b);
        fs::set_permissions(&bad, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(res.is_err());
        assert_eq!(read(&d.path().join("requests-v2.json")), "beta requests");
        assert!(!d.path().join("zz-unreadable").exists());
        assert_eq!(
            read(&d.path().join("settings.json")),
            r#"{"update_betas":true}"#
        );
    }

    #[test]
    fn a_newer_stable_removes_older_backups() {
        let d = sample();
        let b = create(d.path(), &v("0.1.5"), DEC6).unwrap();
        prune(d.path(), &v("0.1.6-beta.1"));
        assert!(b.dir.exists(), "kept on a beta");
        prune(d.path(), &v("0.1.5"));
        assert!(b.dir.exists(), "kept on the same stable");
        fs::create_dir(d.path().join(BACKUPS).join(".partial-1")).unwrap();
        prune(d.path(), &v("0.1.6"));
        assert!(!b.dir.exists());
        assert_eq!(fs::read_dir(d.path().join(BACKUPS)).unwrap().count(), 0);
    }

    #[test]
    fn formats_the_path_and_dates() {
        if let Some(home) = dirs::home_dir() {
            let p = home.join("Library/Application Support/Requara/Backups/x");
            if cfg!(not(windows)) {
                assert_eq!(
                    display_path(&p),
                    "~/Library/Application Support/Requara/Backups/x"
                );
            }
        }
        assert!(taken_on(DEC6).ends_with("Dec 2025"));
        assert!(taken_at(DEC6).contains("Dec 2025, "));
    }
}
