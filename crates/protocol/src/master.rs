use crate::SessionSettings;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Where the Master starts and with what: its harness's own launcher, given
/// `arguments`, or a `command` of the owner's instead.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MasterStart {
    pub cwd: PathBuf,
    /// The harness whose launcher starts it, by id; the default harness
    /// without, unless `command` is set.
    #[serde(default)]
    pub harness: Option<String>,
    /// Passed to the harness's launcher, such as `--model`.
    #[serde(default)]
    pub arguments: Vec<String>,
    /// An argv of the owner's own that starts it instead of a harness's.
    #[serde(default)]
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
            self.command.is_empty() || (self.harness.is_none() && self.arguments.is_empty()),
            "Set master.start.command, or a harness and its arguments, not both"
        );
        if let Some(harness) = &self.harness {
            ensure!(
                crate::ProviderId::valid(harness),
                "Invalid master.start.harness {harness:?}"
            );
        }
        ensure!(
            self.command.is_empty()
                || (!self.command[0].is_empty()
                    && !self.command[0].starts_with('-')
                    && !self.command[0].contains('=')),
            "Master command must be argv with a valid executable"
        );
        ensure!(
            self.command
                .iter()
                .chain(&self.arguments)
                .all(|arg| !arg.contains('\0')),
            "Master command and arguments must have no NUL bytes"
        );
        Ok(())
    }
}

/// The core-owned `[master]` table: which project holds the Master agent, how
/// to start it, and the session capability profiles.
#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Master {
    pub project: String,
    /// A project kept for a Master that is off, with `project` empty: no
    /// agent starts there, and the apps list it and its chats nowhere.
    pub kept: String,
    pub start: Option<MasterStart>,
    pub sessions: SessionSettings,
}

impl Master {
    pub fn validate(&self) -> Result<()> {
        self.sessions.validate()?;
        if let Some(start) = &self.start {
            start.validate()?;
            ensure!(
                !self.project.trim().is_empty(),
                "master.start requires master.project"
            );
        }
        ensure!(
            self.kept.is_empty() || self.project.is_empty(),
            "master.kept is only for a Master that is off: master.project is empty"
        );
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
    fn master_start_is_opt_in_and_requires_explicit_directory_and_project() {
        let mut master: Master = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(master.start.is_none());
        master.validate().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let start = |harness: Option<&str>, arguments: &[&str], command: &[&str]| MasterStart {
            cwd: directory.path().into(),
            harness: harness.map(str::to_owned),
            arguments: arguments.iter().map(|part| (*part).to_owned()).collect(),
            command: command.iter().map(|part| (*part).to_owned()).collect(),
        };
        master.start = Some(start(None, &[], &[]));
        assert!(master.validate().is_err());
        master.project = "master".into();
        // The default harness's launcher, a named one with arguments, or the owner's command.
        master.validate().unwrap();
        master.start = Some(start(Some("claude"), &["--model", "opus"], &[]));
        master.validate().unwrap();
        master.start = Some(start(None, &[], &["/bin/my-master"]));
        master.validate().unwrap();
        for bad in [
            start(Some("claude"), &[], &["/bin/my-master"]),
            start(None, &["--model"], &["/bin/my-master"]),
            start(Some("Not An Id"), &[], &[]),
            start(None, &[], &["--flag"]),
        ] {
            master.start = Some(bad);
            assert!(master.validate().is_err());
        }
        for value in [
            serde_json::json!({"command":["/bin/my-master"]}),
            serde_json::json!({"cwd":directory.path(),"harness":"claude","prompt":"not allowed"}),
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
