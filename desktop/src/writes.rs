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
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::State;

    static STATE: Mutex<State> = Mutex::new(State::Open);
    static UNGUARDED: AtomicBool = AtomicBool::new(false);

    pub fn unguarded() -> bool {
        UNGUARDED.load(Ordering::Relaxed)
    }
    pub fn set_unguarded() {
        UNGUARDED.store(true, Ordering::Relaxed);
    }
    pub fn get() -> State {
        STATE.lock().map(|s| s.clone()).unwrap_or(State::Open)
    }
    pub fn set(state: State) {
        if let Ok(mut s) = STATE.lock() {
            *s = state;
        }
    }
}

/// Under `cargo test` one per test thread, like `settings::config_dir`.
#[cfg(test)]
mod cell {
    use std::cell::{Cell, RefCell};

    use super::State;

    thread_local! {
        static STATE: RefCell<State> = RefCell::default();
        static UNGUARDED: Cell<bool> = const { Cell::new(false) };
    }

    pub fn unguarded() -> bool {
        UNGUARDED.with(Cell::get)
    }
    pub fn set_unguarded() {
        UNGUARDED.with(|u| u.set(true));
    }
    pub fn clear_unguarded() {
        UNGUARDED.with(|u| u.set(false));
    }

    pub fn get() -> State {
        STATE.with(|s| s.borrow().clone())
    }
    pub fn set(state: State) {
        STATE.with(|s| *s.borrow_mut() = state);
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

/// Why Return to stable can't start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The data folder is stopped.
    Stopped,
    /// This copy runs without the instance lock ([`unguarded`]).
    Unguarded,
}

/// `main` couldn't take the instance lock (an IO error, not another copy):
/// the app runs, but another copy could be open and save while this one
/// returns to stable, so no return starts.
pub fn run_unguarded() {
    cell::set_unguarded();
}

/// This copy runs without the instance lock.
pub fn unguarded() -> bool {
    cell::unguarded()
}

/// Return to stable starts. Refused when the folder is stopped or this copy
/// doesn't hold the instance lock.
pub fn begin_return() -> Result<(), Refused> {
    if unguarded() {
        return Err(Refused::Unguarded);
    }
    match state() {
        State::Open | State::Returning => {
            cell::set(State::Returning);
            Ok(())
        }
        State::Stopped(_) => Err(Refused::Stopped),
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
    cell::set(State::Stopped(why));
}

/// Ok when the app may write its data folder. No other copy of Requara
/// runs at the same time (`backup::claim` in `main`), so only this one's
/// state counts.
pub fn check() -> Result<()> {
    match state() {
        State::Open => Ok(()),
        State::Returning => bail!("Requara is returning to stable"),
        State::Stopped(Stop::Stranded(_)) => bail!("the beta data isn't back in place"),
    }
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
    cell::clear_unguarded();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_return_closes_the_folder_and_a_failed_one_opens_it() {
        reset();
        assert!(check().is_ok());
        assert_eq!(begin_return(), Ok(()));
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
        assert_eq!(begin_return(), Ok(()));
        stop(Stop::Stranded(PathBuf::from("/x")));
        end_return();
        assert!(check().is_err());
        assert!(check_for_return().is_err());
        assert_eq!(
            begin_return(),
            Err(Refused::Stopped),
            "no new return while the data is aside"
        );
        assert!(!returning(), "quitting is allowed");
        assert_eq!(stopped(), Some(Stop::Stranded(PathBuf::from("/x"))));
        reset();
    }

    #[test]
    fn no_return_without_the_instance_lock() {
        reset();
        run_unguarded();
        assert_eq!(begin_return(), Err(Refused::Unguarded));
        assert!(!returning() && !closed(), "the app still saves");
        assert!(check().is_ok());
        reset();
        assert_eq!(begin_return(), Ok(()));
        reset();
    }
}
