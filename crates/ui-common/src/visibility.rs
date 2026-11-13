//! Which full choosers are open. The chooser writes its record; the worker
//! reads them, to know the owner's chooser and to tell desktop panels where
//! one shows (`window_viewports`).
use crate::{process::process_start, runtime::runtime_file};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize, Serialize)]
pub struct Record {
    pub pid: u32,
    pub start: String,
    pub tty: PathBuf,
    pub client: Option<String>,
}

/// Advertise only full chooser instances, including popups without tmux panes.
pub struct Chooser(PathBuf);

impl Chooser {
    pub fn new(socket: &Path, client: Option<&str>) -> Result<Self> {
        let directory = runtime_file(socket, "display.choosers")?;
        fs::create_dir_all(&directory)?;
        let pid = std::process::id();
        let record = Record {
            pid,
            start: process_start(pid),
            tty: crate::process::descriptor(pid, 0)
                .ok_or_else(|| std::io::Error::other("This process has no terminal"))?,
            client: client.map(str::to_owned),
        };
        let path = directory.join(format!("{pid}.json"));
        let temporary = path.with_extension("tmp");
        fs::write(&temporary, serde_json::to_vec(&record)?)?;
        fs::rename(temporary, &path)?;
        Ok(Self(path))
    }
}

impl Drop for Chooser {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// The records of choosers that are still running, removing stale ones.
pub fn live_records(directory: &Path) -> Vec<Record> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .filter_map(|entry| {
            let record: Record = serde_json::from_slice(&fs::read(entry.path()).ok()?).ok()?;
            if record.start.is_empty() || process_start(record.pid) != record.start {
                // A killed chooser must not leave the panel hidden, including PID reuse.
                let _ = fs::remove_file(entry.path());
                return None;
            }
            Some(record)
        })
        .collect()
}
