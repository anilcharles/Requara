//! The pairing token: made once, kept in the user's config folder.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Where the token is kept.
pub fn file() -> PathBuf {
    config_dir()
        .unwrap_or_else(|| ".".into())
        .join("requara-agent")
        .join("token")
}

/// The user's config folder, where Go's os.UserConfigDir puts it: the agent was written in Go
/// before, and the browsers paired with it stay paired.
fn config_dir() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    if cfg!(windows) {
        return var("AppData").map(PathBuf::from);
    }
    let home = var("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        return home.map(|h| h.join("Library/Application Support"));
    }
    match var("XDG_CONFIG_HOME").map(PathBuf::from) {
        Some(dir) => dir.is_absolute().then_some(dir),
        None => home.map(|h| h.join(".config")),
    }
}

/// The token in the file at path; a new one, saved there, when there is none or renew is set.
pub fn load(path: &Path, renew: bool) -> io::Result<String> {
    if !renew
        && let Ok(kept) = std::fs::read_to_string(path)
        && kept.trim().len() >= 32
    {
        return Ok(kept.trim().to_string());
    }
    let secret: [u8; 24] = rand::random();
    let token = format!("ska_{}", hex::encode(secret));
    if let Some(dir) = path.parent() {
        make_dir(dir)?;
    }
    save(path, &token)?;
    Ok(token)
}

/// Makes the folder for this user only.
fn make_dir(dir: &Path) -> io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

/// Writes the token to a file only this user can read.
fn save(path: &Path, token: &str) -> io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    writeln!(o.open(path)?, "{token}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_made_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("requara-agent").join("token");
        let first = load(&path, false).unwrap();
        assert!(
            first.starts_with("ska_") && first.len() == 4 + 48,
            "{first}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(load(&path, false).unwrap(), first, "the next start");

        let renewed = load(&path, true).unwrap();
        assert_ne!(renewed, first);
        assert_eq!(load(&path, false).unwrap(), renewed);

        // A file too short to be a token is replaced, not used.
        std::fs::write(&path, "short\n").unwrap();
        assert!(load(&path, false).unwrap().starts_with("ska_"));
    }
}
