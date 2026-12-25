//! The hosts this worker made: `hosts/made.json` in its state, `{NAME:
//! {kind, cpus?, memory?, disk?, tags, worker_id?, created_ms, ending?}}`, written
//! only by the host jobs and the runs' sweep, under a lock. Never an enrollment code.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const FILE: &str = "made.json";
const LOCK: &str = "made.lock";
const MAX_BYTES: u64 = 256 * 1024;
/// The most hosts one worker makes.
pub const LIMIT: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Made {
    /// Its provisioner: `vm`, `microvm`, or a run's.
    pub kind: String,
    /// The sizes are a VM's.
    #[serde(default)]
    pub cpus: u32,
    #[serde(default)]
    pub memory: String,
    #[serde(default)]
    pub disk: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// The fleet's id of its worker, once it joined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_id: Option<String>,
    pub created_ms: i64,
    /// A run that is to end: the sweep goes on until it has.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ending: bool,
}

impl Made {
    /// Any kind that is not a VM's is a run.
    pub fn is_run(&self) -> bool {
        !super::vms::KINDS.contains(&self.kind.as_str())
    }
}

pub type Records = BTreeMap<String, Made>;

/// The private folder its files live in.
pub fn directory(state: &Path) -> Result<PathBuf> {
    vendetta_protocol_rt::private_state_directory(state)?;
    let directory = state.join("hosts");
    vendetta_protocol_rt::private_state_directory(&directory)?;
    Ok(directory)
}

/// Every host made here; none when the file does not exist yet.
pub fn read(state: &Path) -> Result<Records> {
    vendetta_protocol_rt::load_state(
        &state.join("hosts"),
        FILE,
        MAX_BYTES,
        "hosts/made.json exceeds its size limit",
        "Invalid hosts/made.json",
    )
}

/// Changes the records under their lock and saves them when they changed.
pub fn update<T>(state: &Path, change: impl FnOnce(&mut Records) -> Result<T>) -> Result<T> {
    let directory = directory(state)?;
    let lock = vendetta_protocol_rt::open_state_file(&directory, LOCK, true)?;
    lock.lock()?;
    let before = read(state)?;
    let mut records = before.clone();
    let result = change(&mut records)?;
    if records != before {
        ensure!(
            records.len() <= LIMIT,
            "This worker makes at most {LIMIT} hosts"
        );
        vendetta_base::files::write_replacing(
            &directory.join(FILE),
            &format!("{}\n", serde_json::to_string_pretty(&records)?),
            0o600,
        )?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn records_are_private_and_kept_whole() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        assert!(read(&state).unwrap().is_empty());
        update(&state, |records| {
            records.insert(
                "lab".into(),
                Made {
                    kind: "vm".into(),
                    cpus: 2,
                    memory: "4g".into(),
                    disk: "40G".into(),
                    tags: vec!["gpu".into()],
                    worker_id: None,
                    created_ms: 1,
                    ending: false,
                },
            );
            Ok(())
        })
        .unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&state.join("hosts")), 0o700);
        assert_eq!(mode(&state.join("hosts/made.json")), 0o600);
        assert_eq!(read(&state).unwrap()["lab"].kind, "vm");
    }
}
