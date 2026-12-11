//! Whether the app may write its data folder now.
//!
//! When beta data left by a return to stable couldn't be put back, the
//! folder is closed until the app quits or the next start puts it back: a
//! save would land in a folder that is half emptied. Otherwise the folder is
//! open.
//!
//! Every write to the data folder goes through [`check`]: the request store
//! (`LocalStore::save`), the workspaces and the settings (`Settings::update`).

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
    Stopped(Stop),
}

#[cfg(not(test))]
mod cell {
    use std::sync::Mutex;

    use super::State;

    static STATE: Mutex<State> = Mutex::new(State::Open);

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
    use std::cell::RefCell;

    use super::State;

    thread_local! {
        static STATE: RefCell<State> = RefCell::default();
    }

    pub fn get() -> State {
        STATE.with(|s| s.borrow().clone())
    }
    pub fn set(state: State) {
        STATE.with(|s| *s.borrow_mut() = state);
    }
}

/// Nothing writes the data folder: it is closed.
pub fn closed() -> bool {
    matches!(cell::get(), State::Stopped(_))
}

/// Why the folder is stopped, for the message.
pub fn stopped() -> Option<Stop> {
    match cell::get() {
        State::Stopped(stop) => Some(stop),
        State::Open => None,
    }
}

/// The folder closes until the app quits.
pub fn stop(why: Stop) {
    cell::set(State::Stopped(why));
}

/// Ok when the app may write its data folder.
pub fn check() -> Result<()> {
    match cell::get() {
        State::Open => Ok(()),
        State::Stopped(Stop::Stranded(_)) => bail!("the beta data isn't back in place"),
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
    fn a_stranded_folder_stays_closed() {
        reset();
        assert!(check().is_ok());
        assert!(!closed());
        stop(Stop::Stranded(PathBuf::from("/x")));
        assert!(check().is_err());
        assert!(closed());
        assert_eq!(stopped(), Some(Stop::Stranded(PathBuf::from("/x"))));
        reset();
    }
}
