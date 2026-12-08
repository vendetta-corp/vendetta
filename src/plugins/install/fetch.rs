//! A source fetched into a staging folder, and its commit: what plugins and
//! workflows both review before the owner confirms. Nothing is built or
//! read here; the folder goes when the `Staged` does, unless moved first.

use super::source::Source;
use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};

/// A clone in a staging folder.
pub struct Staged {
    pub source: Source,
    pub commit: String,
    /// The clone: moved into place by an install, else removed on drop.
    pub dir: PathBuf,
}

impl Staged {
    /// The source's folder in the clone.
    pub fn folder(&self) -> PathBuf {
        self.source.folder(&self.dir)
    }

    pub fn short_commit(&self) -> &str {
        &self.commit[..self.commit.len().min(12)]
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Clones `source` into a new folder in `staging`, with its folder checked.
pub fn stage(source: &Source, staging: &Path, quiet: bool) -> Result<Staged> {
    let dir = super::tempfile_in(staging, "clone")?;
    let mut staged = Staged {
        source: source.clone(),
        commit: String::new(),
        dir,
    };
    staged.commit = source.fetch(&staged.dir, quiet)?;
    ensure!(
        staged.folder().is_dir(),
        "{} has no folder {}",
        source.url,
        source.subdir.as_deref().unwrap_or_default()
    );
    Ok(staged)
}

/// Removes what runs that ended left in `staging` over a day ago.
pub fn sweep(staging: &Path) {
    let Ok(entries) = std::fs::read_dir(staging) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age > std::time::Duration::from_secs(24 * 3600));
        if old {
            let path = entry.path();
            let _ = std::fs::remove_dir_all(&path).or_else(|_| std::fs::remove_file(&path));
        }
    }
}
