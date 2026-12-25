//! Settings from a folder: a mounted Kubernetes Secret whose keys are "<name>.<key>", e.g.
//! postgres.url, s3.access_key, session.hash_key. Sealed Secrets and the External Secrets
//! Operator fill such a Secret too.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use futures::future::BoxFuture;

use super::{Secret, Settings};

pub struct Dir(PathBuf);

impl Dir {
    /// A folder that isn't there is a mistake, not a set of missing secrets: an empty admin list
    /// would take everyone's admin rights away.
    pub fn new(path: PathBuf) -> Result<Dir> {
        if !path.is_dir() {
            bail!("REQUARA_SECRETS_DIR {}: not a folder", path.display());
        }
        Ok(Dir(path))
    }

    fn read(&self, name: &str) -> Result<Option<Secret>> {
        let prefix = format!("{name}.");
        let mut out = Secret::new();
        let entries = std::fs::read_dir(&self.0)
            .with_context(|| format!("read the folder {}", self.0.display()))?;
        for entry in entries {
            let entry = entry?;
            let file = entry.file_name().to_string_lossy().into_owned();
            let Some(key) = file.strip_prefix(&prefix) else {
                continue;
            };
            let value = std::fs::read_to_string(entry.path())
                .with_context(|| format!("read {}", entry.path().display()))?;
            // A value typed with an editor ends in a newline.
            out.insert(
                key.to_string(),
                value.trim_end_matches(['\r', '\n']).to_string(),
            );
        }
        Ok((!out.is_empty()).then_some(out))
    }
}

impl Settings for Dir {
    fn get<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(async move { self.read(name) })
    }

    fn location(&self, name: &str) -> String {
        format!("{}/{name}.*", self.0.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_of_one_name() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("s3.access_key"), "a\n").unwrap();
        std::fs::write(tmp.path().join("s3.secret_key"), "b").unwrap();
        std::fs::write(tmp.path().join("s3x.other"), "c").unwrap();
        let dir = Dir::new(tmp.path().into()).unwrap();
        let s3 = dir.read("s3").unwrap().unwrap();
        assert_eq!(s3.len(), 2);
        assert_eq!(s3["access_key"], "a");
        assert_eq!(dir.read("smtp").unwrap(), None);
        assert!(Dir::new(tmp.path().join("nope")).is_err());
    }
}
