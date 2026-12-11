//! What is left of the backup folder's recovery, for a copy that started
//! before the beta return to stable was removed: a return that was cut off
//! (a crash, a quit, the Windows installer) is finished or undone at start,
//! so the beta data it set aside is never lost.
//!
//! The beta data sits in `Backups/.beta-data-<pid>` while a return runs.
//! [`recover`] moves it back at the next start. Nothing new is ever set
//! aside: the return itself is gone.
//!
//! Every function takes the data folder as an argument, so the tests run on
//! temporary folders and never on the real one.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow, bail};

use crate::update::Version;

/// The folder inside the data folder that holds the backups.
pub const BACKUPS: &str = "Backups";

fn backups_dir(data: &Path) -> PathBuf {
    data.join(BACKUPS)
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

/// Held (an OS file lock on `Backups/.return.lock`) while recovery moves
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

    fn read(p: &Path) -> String {
        fs::read_to_string(p).unwrap()
    }

    /// A data folder with the beta data set aside as a return leaves it:
    /// `Backups/.beta-data-<pid>` holds the beta's files.
    fn aside_with_beta_data(d: &Path, pid: u32) -> PathBuf {
        let aside = d.join(BACKUPS).join(format!(".beta-data-{pid}"));
        fs::create_dir_all(&aside).unwrap();
        fs::write(aside.join("requests-v2.json"), "beta requests").unwrap();
        aside
    }

    #[test]
    fn a_second_copy_is_refused_until_the_first_quits() {
        let d = tempfile::tempdir().unwrap();
        let first = match claim(d.path(), std::time::Duration::ZERO).unwrap() {
            Claim::Ours(i) => i,
            Claim::Taken(_) => panic!("the first copy got the lock"),
        };
        assert!(matches!(
            claim(d.path(), std::time::Duration::ZERO).unwrap(),
            Claim::Taken(_)
        ));
        drop(first);
        assert!(matches!(
            claim(d.path(), std::time::Duration::ZERO).unwrap(),
            Claim::Ours(_)
        ));
    }

    #[test]
    fn a_start_with_nothing_to_recover_writes_nothing() {
        let d = tempfile::tempdir().unwrap();
        assert!(recover(d.path(), &v("0.1.6")).is_empty());
        assert!(!d.path().join(BACKUPS).exists(), "no folder is made");
    }

    #[test]
    fn a_cut_off_put_back_is_finished_at_start() {
        let d = tempfile::tempdir().unwrap();
        let aside = aside_with_beta_data(d.path(), 4242);
        fs::write(d.path().join("requests-v2.json"), "stable requests").unwrap();
        set_state(&aside, MOVED).unwrap();
        let r = recover(d.path(), &v("0.1.6-beta.1"));
        assert_eq!(r, vec![Recovery::PutBack(aside.clone())]);
        assert_eq!(read(&d.path().join("requests-v2.json")), "beta requests");
        assert!(!aside.exists(), "the set-aside folder is gone");
    }

    #[test]
    fn a_restored_return_is_dropped_once_the_stable_version_runs() {
        let d = tempfile::tempdir().unwrap();
        let aside = aside_with_beta_data(d.path(), 7);
        set_state(&aside, RESTORED).unwrap();
        let r = recover(d.path(), &v("0.1.6"));
        assert_eq!(r, vec![Recovery::Dropped(aside.clone())]);
        assert!(!aside.exists(), "the beta data goes");
    }

    #[test]
    fn a_state_file_this_version_doesnt_know_is_left_alone() {
        let d = tempfile::tempdir().unwrap();
        let aside = aside_with_beta_data(d.path(), 9);
        set_state(&aside, "from-the-future").unwrap();
        let r = recover(d.path(), &v("0.1.6-beta.1"));
        assert!(matches!(r.as_slice(), [Recovery::Failed(_, _)]));
        assert_eq!(read(&aside.join("requests-v2.json")), "beta requests");
    }
}
