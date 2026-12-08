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

/// Copies `from` to `to` (a file, or a folder and all it holds). A symbolic
/// link is copied as a link (to the same place), never as what it points
/// to, so a link to a big or outside folder is not pulled into the backup.
/// Returns the bytes copied.
fn copy_tree(from: &Path, to: &Path) -> io::Result<u64> {
    let meta = fs::symlink_metadata(from)?;
    if meta.is_symlink() {
        copy_link(from, to)?;
        Ok(0)
    } else if meta.is_dir() {
        fs::create_dir_all(to)?;
        let mut total = 0;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            total += copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        sync_dir(to)?;
        Ok(total)
    } else {
        let n = fs::copy(from, to)?;
        // `fs::copy` can return before the data reaches the disk.
        fs::File::open(to)?.sync_all()?;
        Ok(n)
    }
}

/// Makes `to` a symbolic link to where the link `from` points.
#[cfg(unix)]
fn copy_link(from: &Path, to: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(fs::read_link(from)?, to)
}

/// Windows: a link to a folder and a link to a file are made differently.
#[cfg(windows)]
fn copy_link(from: &Path, to: &Path) -> io::Result<()> {
    let target = fs::read_link(from)?;
    let resolved = from
        .parent()
        .map_or(target.clone(), |dir| dir.join(&target));
    if resolved.is_dir() {
        std::os::windows::fs::symlink_dir(&target, to)
    } else {
        std::os::windows::fs::symlink_file(&target, to)
    }
}

/// Writes the names in folder `dir` to the disk, so a rename or a new
/// file in it survives a power cut. Windows has no such call for a folder.
fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Writes `bytes` to `path` and to the disk.
fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    let mut f = fs::File::create(path)?;
    f.write_all(bytes)?;
    f.sync_all()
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
        write_synced(&staging.join(META), &serde_json::to_vec_pretty(&meta)?)?;
        sync_dir(&staging)?;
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
    // The backup counts once its name is on the disk.
    if let Err(e) = sync_dir(&root).and_then(|()| sync_dir(&dir)) {
        let _ = remove(&dir);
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

/// Held (an OS file lock on `Backups/.return.lock`) while the app restores
/// the backup or recovers a cut-off return. Only one copy of the app runs
/// ([`claim`]); this is the backstop should two ever share a folder.
const LOCK: &str = ".return.lock";

#[derive(Debug)]
pub struct Lock(fs::File);

/// Unlocks before the file closes. Closing alone is not enough: the lock
/// belongs to the open file, and a process this one starts at that moment
/// (an update step, say) holds a copy of it until the new program runs, so
/// the lock would stay taken for that while. Unlocking frees it at once.
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Takes the return lock. An error when it is held elsewhere.
pub fn lock(data: &Path) -> Result<Lock> {
    let root = backups_dir(data);
    fs::create_dir_all(&root).with_context(|| format!("couldn't create {}", root.display()))?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(LOCK))
        .context("couldn't open the return lock")?;
    match file.try_lock() {
        Ok(()) => Ok(Lock(file)),
        Err(fs::TryLockError::WouldBlock) => {
            bail!("another copy of Requara is returning to stable")
        }
        Err(fs::TryLockError::Error(e)) => Err(e).context("couldn't take the return lock"),
    }
}

/// Held by the running copy of Requara from start to exit (an OS file lock
/// on `Backups/.instance.lock`), so no second copy reads or writes the data
/// folder while this one returns to stable. It is in `Backups`, which a
/// restore never moves, and holds the process id, for bringing the open copy
/// forward.
const INSTANCE: &str = ".instance.lock";

/// This copy is the only one running while it holds this.
#[derive(Debug)]
pub struct Instance(fs::File);

/// Unlocks before the file closes, as [`Lock`] does.
impl Drop for Instance {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[derive(Debug)]
pub enum Claim {
    /// This copy runs; keep it until the process ends.
    Ours(Instance),
    /// Another copy is open (its process id, when the file could be read).
    Taken(Option<u32>),
}

/// Takes the instance lock, trying for up to `wait` while another copy holds
/// it: a restart (macOS, the Windows installer) may start the new copy while
/// the old one is still quitting.
pub fn claim(data: &Path, wait: std::time::Duration) -> Result<Claim> {
    let root = backups_dir(data);
    fs::create_dir_all(&root).with_context(|| format!("couldn't create {}", root.display()))?;
    let path = root.join(INSTANCE);
    let mut file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .context("couldn't open the instance lock")?;
    let until = std::time::Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < until => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(fs::TryLockError::WouldBlock) => {
                // Windows locks keep others from reading it: no process id.
                let pid = fs::read_to_string(&path)
                    .ok()
                    .and_then(|s| s.trim().parse().ok());
                return Ok(Claim::Taken(pid));
            }
            Err(fs::TryLockError::Error(e)) => {
                return Err(e).context("couldn't take the instance lock");
            }
        }
    }
    use io::{Seek as _, Write as _};
    // Only a hint for a second copy: a failure here changes nothing.
    let _ = file
        .set_len(0)
        .and_then(|()| file.rewind())
        .and_then(|()| write!(file, "{}", std::process::id()));
    Ok(Claim::Ours(Instance(file)))
}

/// The beta data set aside by [`restore`] is in `Backups/.beta-data-<pid>`.
const ASIDE: &str = ".beta-data-";
/// Beside the aside folder, `.beta-data-<pid>.state` says how far a restore
/// got, so a restore cut off by a crash or a quit can be finished or undone
/// at the next start ([`recover`]):
/// - no file: the beta data is being moved aside. The data folder holds
///   only beta data, so putting back moves entries back and deletes nothing.
/// - [`MOVED`]: all the beta data is aside; the backup is being copied in.
/// - [`RESTORED`]: the backup is in place; the stable version is installing.
const STATE: &str = ".state";
const MOVED: &str = "moved";
const RESTORED: &str = "restored";

fn state_path(aside: &Path) -> PathBuf {
    let mut name = aside.file_name().unwrap_or_default().to_os_string();
    name.push(STATE);
    aside.with_file_name(name)
}

/// Records how far the restore got: written whole and to the disk.
fn set_state(aside: &Path, state: &str) -> io::Result<()> {
    let path = state_path(aside);
    let mut tmp = path.clone().into_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    write_synced(&tmp, state.as_bytes())?;
    fs::rename(&tmp, &path)?;
    sync_dir(aside.parent().unwrap_or(aside))
}

fn read_state(aside: &Path) -> Option<String> {
    fs::read_to_string(state_path(aside)).ok()
}

/// The beta data couldn't be put back after a failed return: it is still in
/// this folder. Found with `downcast_ref` on the error, for the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stranded(pub PathBuf);

impl std::fmt::Display for Stranded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the beta data is still in {}", self.0.display())
    }
}

/// Where the beta data is, when `e` says it couldn't be put back.
pub fn stranded(e: &anyhow::Error) -> Option<&Path> {
    // anyhow looks through every layer of context for it.
    e.downcast_ref::<Stranded>().map(|s| s.0.as_path())
}

/// The beta data set aside by [`restore`] until the new version is in place.
#[must_use = "keep or undo the restore"]
#[derive(Debug)]
pub struct Restored {
    data: PathBuf,
    aside: PathBuf,
    /// Let go once the return is kept, undone or left for the next start.
    _lock: Lock,
}

impl Restored {
    /// The return is done: the beta data goes.
    pub fn commit(self) {
        drop_aside(&self.aside);
    }

    /// The return failed after the restore: the beta data comes back as it
    /// was. On failure the error carries [`Stranded`] with the folder.
    pub fn undo(self) -> Result<()> {
        put_back(&self.data, &self.aside).context(Stranded(self.aside.clone()))
    }

    /// The return goes on after this app has quit (the Windows installer):
    /// the beta data stays aside, and the next start keeps it out (the
    /// stable version runs) or puts it back (the beta runs again).
    pub fn leave(self) {}
}

fn drop_aside(aside: &Path) {
    if remove(aside).is_ok() {
        let _ = fs::remove_file(state_path(aside));
    }
}

/// Moves `aside`'s entries back into `data` and removes `aside`. Deletes
/// none of the beta data. Where something has taken an entry's name in
/// `data` since it was set aside, a `.DS_Store` there (Finder's) is dropped;
/// anything else stays, and the beta entry comes back beside it as
/// `<name>.beta-<pid>`.
fn move_back(data: &Path, aside: &Path, mv: &mut Move<'_>) -> Result<()> {
    let pid = aside
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .trim_start_matches(ASIDE)
        .to_string();
    for entry in fs::read_dir(aside)? {
        let entry = entry?;
        let name = entry.file_name();
        let mut to = data.join(&name);
        if fs::symlink_metadata(&to).is_ok() {
            if name == ".DS_Store" {
                remove(&to).with_context(|| format!("couldn't remove {}", to.display()))?;
            } else {
                to = free_name(data, &name, &pid);
                eprintln!(
                    "requara: {} is in the way; the beta copy goes back as {}",
                    data.join(&name).display(),
                    to.display()
                );
            }
        }
        mv(&entry.path(), &to).with_context(|| format!("couldn't move back {}", to.display()))?;
    }
    sync_dir(data)?;
    fs::remove_dir(aside)?;
    let _ = fs::remove_file(state_path(aside));
    Ok(())
}

/// `<name>.beta-<pid>` in `data`, or `<name>.beta-<pid>-2` and so on when
/// that is taken too.
fn free_name(data: &Path, name: &std::ffi::OsStr, pid: &str) -> PathBuf {
    let base = format!("{}.beta-{pid}", name.to_string_lossy());
    let mut to = data.join(&base);
    let mut n = 2;
    while fs::symlink_metadata(&to).is_ok() {
        to = data.join(format!("{base}-{n}"));
        n += 1;
    }
    to
}

/// Removes what is in `data` now (but `Backups`): the restored, or partly
/// restored, stable data. Then moves `aside`'s entries back. Only for an
/// aside folder that holds all the beta data (state [`MOVED`] or later).
fn put_back(data: &Path, aside: &Path) -> Result<()> {
    put_back_with(data, aside, &mut |a, b| fs::rename(a, b))
}

fn put_back_with(data: &Path, aside: &Path, mv: &mut Move<'_>) -> Result<()> {
    // Undoing starts: a stable start that finds this half done must finish
    // putting the beta data back, not keep a half-removed restore.
    set_state(aside, MOVED)?;
    for entry in data_entries(data)? {
        remove(&entry).with_context(|| format!("couldn't remove {}", entry.display()))?;
    }
    sync_dir(data)?;
    // From here the data folder holds no stable data: if this is cut off,
    // the next try only moves back.
    match fs::remove_file(state_path(aside)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    move_back(data, aside, mv)
}

/// A rename, or a stand-in for one in the tests.
type Move<'a> = dyn FnMut(&Path, &Path) -> io::Result<()> + 'a;

/// Puts `backup` back as the data in `data`. The data there now is moved
/// aside first (a rename, so nothing is copied or lost) and comes back if
/// anything fails. Keep it with [`Restored::commit`] once the stable version
/// is installed, or bring it back with [`Restored::undo`].
///
/// When the beta data can't be put back after a failure, the error carries
/// [`Stranded`] with the folder it is in.
pub fn restore(data: &Path, backup: &Backup) -> Result<Restored> {
    restore_with(data, backup, &mut |a, b| fs::rename(a, b))
}

fn restore_with(data: &Path, backup: &Backup, mv: &mut Move<'_>) -> Result<Restored> {
    if !backup.dir.join(META).is_file() {
        bail!("the backup at {} is missing", backup.dir.display());
    }
    let lock = lock(data)?;
    let aside = backups_dir(data).join(format!("{ASIDE}{}", std::process::id()));
    // One left by a run with the same process id is someone's data: it is
    // put back at start ([`recover`]), never removed here.
    if fs::symlink_metadata(&aside).is_ok() || fs::symlink_metadata(state_path(&aside)).is_ok() {
        bail!("{} is in the way", aside.display());
    }
    fs::create_dir_all(backups_dir(data))?;
    fs::create_dir(&aside)?;
    sync_dir(&backups_dir(data))?;
    // Move the beta data aside. If one entry can't be moved, the ones moved
    // so far go back; the rest never left.
    let undo_moves = |e: anyhow::Error, mv: &mut Move<'_>| -> anyhow::Error {
        match move_back(data, &aside, mv) {
            Ok(()) => e.context("couldn't set the beta data aside"),
            Err(back) => back
                .context(Stranded(aside.clone()))
                .context(format!("couldn't set the beta data aside ({e:#})")),
        }
    };
    let entries = match data_entries(data) {
        Ok(entries) => entries,
        Err(e) => return Err(undo_moves(e.into(), mv)),
    };
    for entry in entries {
        let Some(name) = entry.file_name() else {
            continue;
        };
        if let Err(e) = mv(&entry, &aside.join(name)) {
            let e = anyhow::Error::from(e).context(format!("couldn't move {}", entry.display()));
            return Err(undo_moves(e, mv));
        }
    }
    if let Err(e) = sync_dir(data)
        .and_then(|()| sync_dir(&aside))
        .and_then(|()| set_state(&aside, MOVED))
    {
        let _ = fs::remove_file(state_path(&aside));
        return Err(undo_moves(e.into(), mv));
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
        sync_dir(data)?;
        set_state(&aside, RESTORED)?;
        Ok(())
    })();
    if let Err(e) = copied {
        if let Err(back) = put_back_with(data, &aside, mv) {
            return Err(back
                .context(Stranded(aside.clone()))
                .context(format!("{e:#}")));
        }
        return Err(e);
    }
    Ok(Restored {
        data: data.to_path_buf(),
        aside,
        _lock: lock,
    })
}

/// What [`recover`] found and did.
#[derive(Debug, PartialEq, Eq)]
pub enum Recovery {
    /// A return didn't finish: the beta data is back in place.
    PutBack(PathBuf),
    /// A return finished (the stable version runs): its beta data is gone.
    Dropped(PathBuf),
    /// The beta data couldn't be put back: it is still in this folder.
    Failed(PathBuf, String),
}

/// At start, before anything reads the data: finishes or undoes a return
/// to stable that a crash, a quit or the Windows installer cut off.
///
/// A return that got its backup in place and now runs as a stable version
/// is done, and the beta data it set aside goes. Anything else (the beta
/// still runs, or the backup was not fully copied) puts the beta data back.
pub fn recover(data: &Path, running: &Version) -> Vec<Recovery> {
    let Ok(entries) = fs::read_dir(backups_dir(data)) else {
        return vec![];
    };
    let (found, states) = asides(entries);
    // Nothing to do: write nothing, not even the lock file.
    if found.is_empty() && states.is_empty() {
        return vec![];
    }
    // Held until every aside is dealt with.
    let _lock = match lock(data) {
        Ok(l) => l,
        // The lock file can't be made (a read-only folder): nothing can move.
        Err(e) => {
            return found
                .into_iter()
                .map(|a| Recovery::Failed(a, format!("{e:#}")))
                .collect();
        }
    };
    // Looked at again under the lock.
    let Ok(entries) = fs::read_dir(backups_dir(data)) else {
        return vec![];
    };
    let (asides, states) = asides(entries);
    let mut out = vec![];
    for aside in asides {
        let state = read_state(&aside);
        let done = match state.as_deref() {
            Some(RESTORED) if !running.is_pre() => {
                drop_aside(&aside);
                Ok(false)
            }
            Some(MOVED | RESTORED) => put_back(data, &aside).map(|()| true),
            Some(other) => Err(anyhow!(
                "it says {other:?}, which this version doesn't know"
            )),
            None => move_back(data, &aside, &mut |a, b| fs::rename(a, b)).map(|()| true),
        };
        out.push(match done {
            Ok(true) => Recovery::PutBack(aside),
            Ok(false) => Recovery::Dropped(aside),
            Err(e) => Recovery::Failed(aside, format!("{e:#}")),
        });
    }
    // A state file whose folder is gone: the folder was removed already.
    for state in states {
        let name = state.file_name().unwrap_or_default().to_string_lossy();
        let folder = state.with_file_name(name.trim_end_matches(".tmp").trim_end_matches(STATE));
        if !folder.exists() {
            let _ = fs::remove_file(&state);
        }
    }
    out
}

/// The aside folders in `Backups`, and their state files.
fn asides(entries: fs::ReadDir) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut asides: Vec<PathBuf> = vec![];
    let mut states: Vec<PathBuf> = vec![];
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with(ASIDE) {
            continue;
        }
        if name.ends_with(STATE) || name.ends_with(".tmp") {
            states.push(e.path());
        } else if e.path().is_dir() {
            asides.push(e.path());
        }
    }
    asides.sort();
    (asides, states)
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
            .filter(|n| n != LOCK)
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
        assert!(
            names.iter().all(|n| n.starts_with(PREFIX) || n == LOCK),
            "{names:?}"
        );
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

    /// The names in `Backups`, but the backups themselves.
    fn leftovers(d: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(d.join(BACKUPS))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| !n.starts_with(PREFIX) && n != LOCK && n != INSTANCE)
            .collect();
        names.sort();
        names
    }

    #[cfg(unix)]
    #[test]
    fn an_undo_cut_off_halfway_is_finished_even_on_the_stable_version() {
        use std::os::unix::fs::PermissionsExt;
        let d = sample();
        // A folder last in name order, which can't be removed once locked.
        fs::create_dir(d.path().join("zz-locked")).unwrap();
        fs::write(d.path().join("zz-locked").join("f"), "stable").unwrap();
        let b = create(d.path(), &v("0.1.5"), DEC6).unwrap();
        fs::write(d.path().join("requests-v2.json"), "beta requests").unwrap();
        let r = restore(d.path(), &b).unwrap();
        let locked = d.path().join("zz-locked");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        // The install failed; undoing removes the restored entries in name
        // order and stops at zz-locked: the folder is half removed.
        let err = r.undo().unwrap_err();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        let aside = stranded(&err).unwrap().to_path_buf();
        assert!(!d.path().join("requests-v2.json").exists(), "half removed");
        assert_eq!(read_state(&aside).as_deref(), Some(MOVED));
        // The stable version starts (the installer ran, say): it must not
        // keep the half-removed restore and drop the beta data.
        let r = recover(d.path(), &v("0.1.5"));
        assert_eq!(r, vec![Recovery::PutBack(aside)]);
        assert_eq!(read(&d.path().join("requests-v2.json")), "beta requests");
        assert_eq!(read(&d.path().join("zz-locked").join("f")), "stable");
        assert!(leftovers(d.path()).is_empty());
    }

    #[test]
    fn a_start_with_nothing_to_recover_writes_nothing() {
        let d = sample();
        create(d.path(), &v("0.1.5"), DEC6).unwrap();
        assert!(recover(d.path(), &v("0.1.5")).is_empty());
        assert!(!d.path().join(BACKUPS).join(LOCK).exists());
    }

    #[test]
    fn a_second_copy_is_refused_until_the_first_quits() {
        let d = sample();
        let wait = std::time::Duration::from_millis(300);
        let Claim::Ours(first) = claim(d.path(), wait).unwrap() else {
            panic!("the first copy runs");
        };
        let started = std::time::Instant::now();
        match claim(d.path(), wait).unwrap() {
            Claim::Taken(pid) => assert_eq!(pid, Some(std::process::id())),
            Claim::Ours(_) => panic!("a second copy must not run"),
        }
        assert!(started.elapsed() >= wait, "it waits before refusing");
        drop(first);
        assert!(matches!(claim(d.path(), wait).unwrap(), Claim::Ours(_)));
        // Not in the data the restore moves.
        assert!(d.path().join(BACKUPS).join(INSTANCE).is_file());
        assert!(
            !data_entries(d.path())
                .unwrap()
                .iter()
                .any(|e| e.ends_with(INSTANCE))
        );
    }

    #[test]
    fn a_return_holds_the_return_lock() {
        let d = sample();
        let b = create(d.path(), &v("0.1.5"), DEC6).unwrap();
        fs::write(d.path().join("requests-v2.json"), "beta requests").unwrap();
        let first = restore(d.path(), &b).unwrap();
        // A second restore can't start while it runs.
        let err = restore(d.path(), &b).unwrap_err();
        assert!(
            format!("{err:#}").contains("returning to stable"),
            "{err:#}"
        );
        first.undo().unwrap();
        assert_eq!(read(&d.path().join("requests-v2.json")), "beta requests");
        assert!(recover(d.path(), &v("0.1.6-beta.1")).is_empty());
    }

    /// A process started while the lock is held keeps a copy of the lock's
    /// file until its program runs (#452). Letting go must free the lock
    /// even then; a cloned handle stands in for that copy.
    #[test]
    fn a_lock_let_go_is_free_while_a_copy_of_its_file_is_open() {
        let d = tempfile::tempdir().unwrap();
        let held = lock(d.path()).unwrap();
        let copy = held.0.try_clone().unwrap();
        drop(held);
        lock(d.path()).expect("the return lock is free again");
        drop(copy);

        let Claim::Ours(held) = claim(d.path(), std::time::Duration::ZERO).unwrap() else {
            panic!("the first claim is ours");
        };
        let copy = held.0.try_clone().unwrap();
        drop(held);
        assert!(matches!(
            claim(d.path(), std::time::Duration::ZERO).unwrap(),
            Claim::Ours(_)
        ));
        drop(copy);
    }

    #[test]
    fn an_entry_in_the_way_doesnt_block_putting_the_beta_data_back() {
        let d = sample();
        create(d.path(), &v("0.1.5"), DEC6).unwrap();
        // A crash while setting aside; since then Finder wrote a .DS_Store
        // and something wrote a requests file.
        let aside = d.path().join(BACKUPS).join(".beta-data-4242");
        fs::create_dir(&aside).unwrap();
        fs::write(d.path().join(".DS_Store"), "beta finder").unwrap();
        fs::rename(d.path().join(".DS_Store"), aside.join(".DS_Store")).unwrap();
        fs::rename(
            d.path().join("requests-v2.json"),
            aside.join("requests-v2.json"),
        )
        .unwrap();
        fs::write(d.path().join(".DS_Store"), "new finder").unwrap();
        fs::write(d.path().join("requests-v2.json"), "newcomer").unwrap();
        fs::write(d.path().join("requests-v2.json.beta-4242"), "older").unwrap();
        let r = recover(d.path(), &v("0.1.6-beta.1"));
        assert_eq!(r, vec![Recovery::PutBack(aside.clone())]);
        assert_eq!(read(&d.path().join(".DS_Store")), "beta finder");
        assert_eq!(read(&d.path().join("requests-v2.json")), "newcomer");
        assert_eq!(read(&d.path().join("requests-v2.json.beta-4242")), "older");
        assert_eq!(
            read(&d.path().join("requests-v2.json.beta-4242-2")),
            "stable requests",
            "the beta copy is kept beside it"
        );
        assert!(!aside.exists());
        assert!(leftovers(d.path()).is_empty());
        // The next start has nothing to do.
        assert!(recover(d.path(), &v("0.1.6-beta.1")).is_empty());
    }

    #[test]
    fn a_second_entry_that_cant_be_set_aside_moves_only_the_first_back() {
        let d = sample();
        let b = create(d.path(), &v("0.1.5"), DEC6).unwrap();
        fs::write(d.path().join("requests-v2.json"), "beta requests").unwrap();
        // The entries go in name order: cache, requests-v2.json, settings.json.
        let mut n = 0;
        let res = restore_with(d.path(), &b, &mut |from, to| {
            n += 1;
            if n == 2 {
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            } else {
                fs::rename(from, to)
            }
        });
        let err = res.unwrap_err();
        assert!(stranded(&err).is_none(), "{err:#}");
        assert!(format!("{err:#}").contains("couldn't set the beta data aside"));
        // Nothing was lost: the moved entry is back, the others never left.
        assert_eq!(
            fs::read(d.path().join("cache").join("a.bin")).unwrap(),
            [1, 2, 3]
        );
        assert_eq!(read(&d.path().join("requests-v2.json")), "beta requests");
        assert_eq!(
            read(&d.path().join("settings.json")),
            r#"{"update_betas":true}"#
        );
        assert!(leftovers(d.path()).is_empty(), "{:?}", leftovers(d.path()));
    }

    #[test]
    fn beta_data_that_cant_be_moved_back_is_named_and_kept() {
        let d = sample();
        let b = create(d.path(), &v("0.1.5"), DEC6).unwrap();
        // Setting aside works; moving back after a failure doesn't.
        let mut n = 0;
        let res = restore_with(d.path(), &b, &mut |from, to| {
            n += 1;
            match n {
                1 => fs::rename(from, to),
                _ => Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            }
        });
        let err = res.unwrap_err();
        let aside = stranded(&err)
            .expect("the error names the folder")
            .to_path_buf();
        assert!(aside.starts_with(d.path().join(BACKUPS)));
        assert_eq!(
            fs::read(aside.join("cache").join("a.bin")).unwrap(),
            [1, 2, 3],
            "the beta data is in the folder named"
        );
        // The rest never left.
        assert!(d.path().join("requests-v2.json").exists());
        // The next start puts it back.
        let r = recover(d.path(), &v("0.1.6-beta.1"));
        assert_eq!(r, vec![Recovery::PutBack(aside)]);
        assert_eq!(
            fs::read(d.path().join("cache").join("a.bin")).unwrap(),
            [1, 2, 3]
        );
        assert!(leftovers(d.path()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_put_back_after_a_failed_copy_names_the_folder() {
        use std::os::unix::fs::PermissionsExt;
        let d = sample();
        let b = create(d.path(), &v("0.1.5"), DEC6).unwrap();
        fs::write(d.path().join("requests-v2.json"), "beta requests").unwrap();
        let bad = b.dir.join("zz-unreadable");
        fs::write(&bad, "x").unwrap();
        fs::set_permissions(&bad, fs::Permissions::from_mode(0o000)).unwrap();
        let mut n = 0;
        let res = restore_with(d.path(), &b, &mut |from, to| {
            n += 1;
            // Three entries go aside; the first one back fails.
            if n <= 3 {
                fs::rename(from, to)
            } else {
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            }
        });
        fs::set_permissions(&bad, fs::Permissions::from_mode(0o600)).unwrap();
        let err = res.unwrap_err();
        let aside = stranded(&err)
            .expect("the error names the folder")
            .to_path_buf();
        assert!(format!("{err:#}").contains("zz-unreadable"), "{err:#}");
        assert_eq!(read(&aside.join("requests-v2.json")), "beta requests");
        let r = recover(d.path(), &v("0.1.6-beta.1"));
        assert_eq!(r, vec![Recovery::PutBack(aside)]);
        assert_eq!(read(&d.path().join("requests-v2.json")), "beta requests");
        assert!(leftovers(d.path()).is_empty());
    }

    #[test]
    fn a_restore_left_in_place_is_undone_while_the_beta_runs() {
        let d = sample();
        let b = create(d.path(), &v("0.1.5"), DEC6).unwrap();
        fs::write(d.path().join("requests-v2.json"), "beta requests").unwrap();
        fs::write(d.path().join("beta-only.json"), "new").unwrap();
        // The app quit (or the installer didn't run) after the restore.
        restore(d.path(), &b).unwrap().leave();
        assert_eq!(read(&d.path().join("requests-v2.json")), "stable requests");
        let r = recover(d.path(), &v("0.1.6-beta.1"));
        assert!(matches!(r.as_slice(), [Recovery::PutBack(_)]), "{r:?}");
        assert_eq!(read(&d.path().join("requests-v2.json")), "beta requests");
        assert_eq!(read(&d.path().join("beta-only.json")), "new");
        assert!(leftovers(d.path()).is_empty());
        assert_eq!(latest(d.path()), Some(b), "the backup is kept");
    }

    #[test]
    fn a_restore_left_in_place_is_kept_once_the_stable_version_runs() {
        let d = sample();
        let b = create(d.path(), &v("0.1.5"), DEC6).unwrap();
        fs::write(d.path().join("requests-v2.json"), "beta requests").unwrap();
        restore(d.path(), &b).unwrap().leave();
        let r = recover(d.path(), &v("0.1.5"));
        assert!(matches!(r.as_slice(), [Recovery::Dropped(_)]), "{r:?}");
        assert_eq!(read(&d.path().join("requests-v2.json")), "stable requests");
        assert!(leftovers(d.path()).is_empty());
        // Nothing to do the next time.
        assert!(recover(d.path(), &v("0.1.5")).is_empty());
    }

    #[test]
    fn a_restore_cut_off_while_setting_aside_moves_back_and_deletes_nothing() {
        let d = sample();
        create(d.path(), &v("0.1.5"), DEC6).unwrap();
        // A crash after the first entry went aside: no state file yet.
        let aside = d.path().join(BACKUPS).join(".beta-data-999999");
        fs::create_dir(&aside).unwrap();
        fs::rename(d.path().join("cache"), aside.join("cache")).unwrap();
        let r = recover(d.path(), &v("0.1.5"));
        assert_eq!(r, vec![Recovery::PutBack(aside)]);
        assert_eq!(
            fs::read(d.path().join("cache").join("a.bin")).unwrap(),
            [1, 2, 3]
        );
        assert_eq!(read(&d.path().join("requests-v2.json")), "stable requests");
        assert!(leftovers(d.path()).is_empty());
    }

    #[test]
    fn a_restore_cut_off_while_copying_puts_the_beta_data_back_on_any_version() {
        let d = sample();
        create(d.path(), &v("0.1.5"), DEC6).unwrap();
        let aside = d.path().join(BACKUPS).join(".beta-data-999999");
        fs::create_dir(&aside).unwrap();
        for name in ["cache", "requests-v2.json", "settings.json"] {
            fs::rename(d.path().join(name), aside.join(name)).unwrap();
        }
        set_state(&aside, MOVED).unwrap();
        // Half the backup was copied in.
        fs::write(d.path().join("requests-v2.json"), "half").unwrap();
        let r = recover(d.path(), &v("0.1.5"));
        assert_eq!(r, vec![Recovery::PutBack(aside)]);
        assert_eq!(read(&d.path().join("requests-v2.json")), "stable requests");
        assert!(d.path().join("settings.json").exists());
        assert!(leftovers(d.path()).is_empty());
    }

    #[test]
    fn a_state_file_this_version_doesnt_know_is_left_alone() {
        let d = sample();
        create(d.path(), &v("0.1.5"), DEC6).unwrap();
        let aside = d.path().join(BACKUPS).join(".beta-data-999999");
        fs::create_dir(&aside).unwrap();
        fs::write(aside.join("x.json"), "beta").unwrap();
        set_state(&aside, "later").unwrap();
        let r = recover(d.path(), &v("0.1.5"));
        assert!(matches!(r.as_slice(), [Recovery::Failed(..)]), "{r:?}");
        assert_eq!(read(&aside.join("x.json")), "beta");
        assert!(d.path().join("requests-v2.json").exists());
    }

    #[test]
    fn a_leftover_aside_folder_is_never_overwritten() {
        let d = sample();
        let b = create(d.path(), &v("0.1.5"), DEC6).unwrap();
        let aside = d
            .path()
            .join(BACKUPS)
            .join(format!("{ASIDE}{}", std::process::id()));
        fs::create_dir(&aside).unwrap();
        fs::write(aside.join("older-beta.json"), "keep me").unwrap();
        assert!(restore(d.path(), &b).is_err());
        assert_eq!(read(&aside.join("older-beta.json")), "keep me");
        assert!(d.path().join("requests-v2.json").exists());
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_are_backed_up_as_links() {
        use std::os::unix::fs::symlink;
        let d = sample();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("big.bin"), vec![0u8; 4096]).unwrap();
        symlink(outside.path(), d.path().join("linked-folder")).unwrap();
        symlink("requests-v2.json", d.path().join("linked-file")).unwrap();
        let b = create(d.path(), &v("0.1.5"), DEC6).unwrap();
        let copied = b.dir.join("linked-folder");
        assert!(fs::symlink_metadata(&copied).unwrap().is_symlink());
        assert_eq!(fs::read_link(&copied).unwrap(), outside.path());
        assert_eq!(
            fs::read_link(b.dir.join("linked-file")).unwrap(),
            Path::new("requests-v2.json")
        );
        assert_eq!(b.bytes, 15 + 21 + 3, "what a link points to isn't counted");
        // And restored as links.
        fs::remove_file(d.path().join("linked-folder")).unwrap();
        restore(d.path(), &b).unwrap().commit();
        assert!(
            fs::symlink_metadata(d.path().join("linked-folder"))
                .unwrap()
                .is_symlink()
        );
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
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
