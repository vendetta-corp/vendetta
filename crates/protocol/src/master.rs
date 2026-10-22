use crate::SessionSettings;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The explicit directory and argv that start the Master agent.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MasterStart {
    pub cwd: PathBuf,
    pub command: Vec<String>,
}

impl MasterStart {
    pub fn validate(&self) -> Result<()> {
        let cwd = self.cwd.to_str().context("Master cwd must be UTF-8")?;
        ensure!(
            self.cwd.is_absolute() && self.cwd.is_dir() && !cwd.chars().any(char::is_control),
            "Master cwd must be an existing absolute directory"
        );
        ensure!(
            !self.command.is_empty()
                && !self.command[0].is_empty()
                && !self.command[0].starts_with('-')
                && !self.command[0].contains('=')
                && self.command.iter().all(|arg| !arg.contains('\0')),
            "Master command must be nonempty argv with a valid executable and no NUL bytes"
        );
        Ok(())
    }
}

/// The core-owned `[master]` table: which tmux server and project hold the
/// Master agent, how to start it, and the session capability profiles.
#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Master {
    pub socket: Option<PathBuf>,
    pub project: String,
    pub start: Option<MasterStart>,
    pub sessions: SessionSettings,
}

/// tmux's default server socket for this user, whether or not it is running.
pub fn default_tmux_socket() -> PathBuf {
    use std::os::unix::fs::MetadataExt;
    let directory = std::env::var_os("TMUX_TMPDIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let uid = std::fs::metadata("/proc/self").map_or(0, |metadata| metadata.uid());
    directory.join(format!("tmux-{uid}")).join("default")
}

impl Master {
    /// The tmux server that hosts managed agents and the Master.
    pub fn tmux_socket(&self) -> PathBuf {
        self.socket.clone().unwrap_or_else(default_tmux_socket)
    }

    pub fn validate(&self) -> Result<()> {
        self.sessions.validate()?;
        if let Some(start) = &self.start {
            start.validate()?;
            ensure!(
                !self.project.trim().is_empty(),
                "master.start requires master.project"
            );
        }
        Ok(())
    }
}

/// A messaging destination: a Telegram topic or Discord text channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    pub channel: String,
    /// Bound conversation destination: Telegram topic or Discord text channel.
    pub thread: Option<String>,
    /// Exact owning project category for a grouped conversation destination.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeletionState {
    Prepared,
    Ready,
    Uncertain,
    Deleted,
    Blocked,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopicRef {
    pub account: String,
    pub owner: String,
    pub destination: Destination,
}

/// An explicit local deletion request as the core reports it to plugins.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deletion {
    pub id: String,
    pub provider: String,
    pub conversation_key: String,
    pub process_key: String,
    pub topics: Vec<TopicRef>,
    pub state: DeletionState,
    /// The recorded process is confirmed gone.
    pub process_exited: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn master_start_is_opt_in_and_requires_explicit_directory_command_and_project() {
        let mut master: Master = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(master.start.is_none());
        master.validate().unwrap();
        let directory = tempfile::tempdir().unwrap();
        master.start = Some(MasterStart {
            cwd: directory.path().into(),
            command: vec!["omp-master".into()],
        });
        assert!(master.validate().is_err());
        master.project = "master".into();
        master.validate().unwrap();
        master.start.as_mut().unwrap().command.clear();
        assert!(master.validate().is_err());
        for value in [
            serde_json::json!({"command":["omp-master"]}),
            serde_json::json!({"cwd":directory.path()}),
            serde_json::json!({"cwd":directory.path(),"command":["omp-master"],"prompt":"not allowed"}),
        ] {
            assert!(
                serde_json::from_value::<Master>(
                    serde_json::json!({"project":"master","start":value})
                )
                .is_err()
            );
        }
        assert!(
            serde_json::from_value::<Master>(serde_json::json!({"master_project":"x"})).is_err()
        );
    }
}
