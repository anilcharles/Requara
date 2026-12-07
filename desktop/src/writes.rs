//! Whether the app may write its data folder now
//! (design/proposals/2026-12-07-beta-safety.md).
//!
//! "Return to stable" replaces the whole folder. From the moment it starts
//! until the app restarts (or the return fails with the beta data back in
//! place), nothing else may write there: a save of the open request, the
//! zoom, the theme or the hourly update check would land in the restored
//! data, or in a folder that is half emptied. When the beta data couldn't be
//! put back, the folder stays closed until the next start puts it back.
//!
//! Every write to the data folder goes through [`check`]: the request store
//! (`LocalStore::save`) and the settings (`Settings::update`).

use std::path::PathBuf;

use anyhow::{Result, bail};

/// Why the data folder is closed for good (until the app quits).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// A return to stable didn't finish and the beta data couldn't be put
    /// back: it is in this folder.
    Stranded(PathBuf),
    /// Another copy of Requara is returning to stable.
    Busy,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Open,
    /// This copy is returning to stable: only the return itself writes.
    Returning,
    Stopped(Stop),
}

#[cfg(not(test))]
mod cell {
    use std::sync::Mutex;

    use super::State;

    static STATE: Mutex<State> = Mutex::new(State::Open);
    /// Held while the folder is stopped, so another copy of the app sees a
    /// return under way and leaves the folder alone.
    static LOCK: Mutex<Option<crate::backup::Lock>> = Mutex::new(None);

    pub fn get() -> State {
        STATE.lock().map(|s| s.clone()).unwrap_or(State::Open)
    }
    pub fn set(state: State) {
        if let Ok(mut s) = STATE.lock() {
            *s = state;
        }
    }
    pub fn keep(lock: crate::backup::Lock) {
        if let Ok(mut l) = LOCK.lock() {
            *l = Some(lock);
        }
    }
}

/// Under `cargo test` one per test thread, like `settings::config_dir`.
#[cfg(test)]
mod cell {
    use std::cell::RefCell;

    use super::State;

    thread_local! {
        static STATE: RefCell<State> = RefCell::default();
        static LOCK: RefCell<Option<crate::backup::Lock>> = RefCell::default();
    }

    pub fn get() -> State {
        STATE.with(|s| s.borrow().clone())
    }
    pub fn set(state: State) {
        STATE.with(|s| *s.borrow_mut() = state);
    }
    pub fn keep(lock: crate::backup::Lock) {
        LOCK.with(|l| *l.borrow_mut() = Some(lock));
    }
}

pub fn state() -> State {
    cell::get()
}

/// Nothing but the return itself writes: it is running, or the folder is
/// stopped. The actions that change data or settings do nothing.
pub fn closed() -> bool {
    state() != State::Open
}

/// This copy is returning to stable: quitting would cut it off.
pub fn returning() -> bool {
    state() == State::Returning
}

/// Why the folder is stopped, for the message.
pub fn stopped() -> Option<Stop> {
    match state() {
        State::Stopped(stop) => Some(stop),
        _ => None,
    }
}

/// Return to stable starts. False when the folder is stopped.
pub fn begin_return() -> bool {
    match state() {
        State::Open | State::Returning => {
            cell::set(State::Returning);
            true
        }
        State::Stopped(_) => false,
    }
}

/// The return failed and the beta data is back as it was.
pub fn end_return() {
    if returning() {
        cell::set(State::Open);
    }
}

/// The folder closes until the app quits.
pub fn stop(why: Stop) {
    if let Stop::Stranded(_) = why
        && let Some(data) = crate::settings::config_dir()
        && let Ok(lock) = crate::backup::lock(&data)
    {
        cell::keep(lock);
    }
    cell::set(State::Stopped(why));
}

/// Ok when the app may write its data folder. Another copy returning to
/// stable stops this one for good: what it holds is the beta data the
/// return replaces.
pub fn check() -> Result<()> {
    match state() {
        State::Open => {}
        State::Returning => bail!("Requara is returning to stable"),
        State::Stopped(Stop::Stranded(_)) => bail!("the beta data isn't back in place"),
        State::Stopped(Stop::Busy) => bail!("another copy of Requara is returning to stable"),
    }
    if crate::settings::config_dir().is_some_and(|d| crate::backup::locked_elsewhere(&d)) {
        stop(Stop::Busy);
        bail!("another copy of Requara is returning to stable");
    }
    Ok(())
}

/// For the return's own writes (Beta updates off, the note for the next
/// start): allowed while this copy returns, never while stopped.
pub fn check_for_return() -> Result<()> {
    match state() {
        State::Open | State::Returning => Ok(()),
        State::Stopped(_) => bail!("the data folder is closed"),
    }
}

#[cfg(test)]
pub fn reset() {
    cell::set(State::Open);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_return_closes_the_folder_and_a_failed_one_opens_it() {
        reset();
        assert!(check().is_ok());
        assert!(begin_return());
        assert!(check().is_err());
        assert!(check_for_return().is_ok());
        assert!(returning() && closed());
        end_return();
        assert!(check().is_ok());
        assert!(!closed());
    }

    #[test]
    fn a_stranded_folder_stays_closed() {
        reset();
        assert!(begin_return());
        stop(Stop::Stranded(PathBuf::from("/x")));
        end_return();
        assert!(check().is_err());
        assert!(check_for_return().is_err());
        assert!(!begin_return(), "no new return while the data is aside");
        assert!(!returning(), "quitting is allowed");
        assert_eq!(stopped(), Some(Stop::Stranded(PathBuf::from("/x"))));
        reset();
    }

    #[test]
    fn another_copy_returning_stops_writes_for_good() {
        reset();
        let data = crate::settings::config_dir().unwrap();
        let held = crate::backup::lock(&data).unwrap();
        assert!(check().is_err());
        drop(held);
        assert!(
            check().is_err(),
            "stays stopped after the other return ends"
        );
        assert_eq!(stopped(), Some(Stop::Busy));
        reset();
    }
}
