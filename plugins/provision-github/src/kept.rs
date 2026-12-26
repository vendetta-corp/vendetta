//! The runs started here, by name, in a file only this user reads: the ID
//! GitHub gave each, by which alone it is listed and ended.

use crate::repository::Repository;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
};

/// GitHub ends every run by then: 35 days.
const LONGEST: i64 = 35 * 24 * 60 * 60;

/// No job goes on so long after its run was started: GitHub ends one that got no runner after 24
/// hours, and a running one after 6 hours on its own runners, 5 days on a self-hosted one.
pub const JOB_LONGEST: i64 = 6 * 24 * 60 * 60;

/// How long one that is over is kept for its `destroy`, which never comes for
/// one whose worker left by itself: each kept is asked about in every listing.
pub const OVER_KEPT: i64 = 60 * 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub repository: Repository,
    pub id: u64,
    /// When it was started, in seconds since 1970.
    pub created: i64,
    /// Since when every listing found it over; none while it goes on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over: Option<i64>,
}

impl Run {
    /// Its path in GitHub's API.
    pub fn api(&self) -> String {
        format!("{}/actions/runs/{}", self.repository.api(), self.id)
    }
}

pub type Runs = BTreeMap<String, Run>;

pub struct Kept {
    /// Its folder.
    pub folder: PathBuf,
}

impl Default for Kept {
    fn default() -> Self {
        let state = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state")
            });
        Self {
            folder: state.join("vendetta-provision-github"),
        }
    }
}

impl Kept {
    pub fn read(&self) -> Result<Runs> {
        let file = self.folder.join("runs.json");
        match fs::read(&file) {
            Ok(text) => {
                serde_json::from_slice(&text).with_context(|| format!("Read {}", file.display()))
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Runs::new()),
            Err(error) => Err(error).with_context(|| format!("Read {}", file.display())),
        }
    }

    /// Changes them, one call at a time: several runs start side by side.
    pub fn update(&self, change: impl FnOnce(&mut Runs)) -> Result<()> {
        let file = self.folder.join("runs.json");
        let writing = || -> Result<()> {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&self.folder)?;
            // Never replaced, unlike the runs' file: all lock the same one.
            let held = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(self.folder.join("lock"))?;
            held.lock()?;
            let mut runs = self.read()?;
            let now = chrono::Utc::now().timestamp();
            runs.retain(|_, run| now - run.created < LONGEST);
            change(&mut runs);
            vendetta_safe_fs::write_private(&file, &serde_json::to_vec_pretty(&runs)?)?;
            Ok(())
        };
        writing().with_context(|| format!("Write {}", file.display()))
    }
}
