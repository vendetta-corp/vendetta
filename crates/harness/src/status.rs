//! An agent's status record: what a harness's hook or native bridge last
//! saw of it, one JSON file per agent and conversation in the state
//! directory, which the worker reads on every scan.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
};
use vendetta_protocol::{State, history::Activity};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HookRecord {
    pub provider: String,
    pub pid: u32,
    pub process_start: String,
    pub session_id: String,
    pub state: State,
    #[serde(default)]
    pub activity: Option<Activity>,
    #[serde(default)]
    pub question_pending: Option<bool>,
    pub detail: String,
    /// When the observed state last changed.
    pub updated_ms: i64,
    /// The agent's working directory and terminal variables
    /// ([`vendetta_protocol::process::terminal_variables`]) as its hook ran: where the
    /// history places it once it has exited.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terminal: Vec<String>,
    /// Native marker liveness; never an activity time.
    #[serde(default)]
    pub heartbeat_ms: i64,
    /// A native record no helper keeps fresh: its Mod stopped reporting.
    /// The worker's reading, never written.
    #[serde(skip)]
    pub stale: bool,
}

impl HookRecord {
    /// Writes the record into `directory` whole, replacing the agent's last
    /// record of the same conversation.
    pub fn write(&self, directory: &Path) -> Result<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        let destination = directory.join(format!("{}-{}.json", self.pid, self.session_id));
        let temporary = directory.join(format!(".{}-{}.tmp", self.pid, std::process::id()));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        let written = file
            .write_all(&serde_json::to_vec(self)?)
            .and_then(|()| fs::rename(&temporary, destination));
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        Ok(written?)
    }
}
