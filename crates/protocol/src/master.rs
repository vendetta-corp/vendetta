//! Wire types for Master configuration, destinations, and topic deletions.

use crate::SessionSettings;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

/// How the Master starts: its harness's own launcher, given `arguments`, or a
/// `command` of the owner's instead. It runs in Chats, in the Master's folder.
#[derive(Clone, Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct MasterStart {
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

/// The core-owned `[master]` table: how to start the Master, which is on when
/// `start` is set, and the session capability profiles.
#[derive(Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Master {
    pub start: Option<MasterStart>,
    /// Session profiles for the Master's launches.
    pub sessions: SessionSettings,
}

impl Master {
    pub fn validate(&self) -> Result<()> {
        self.sessions.validate()?;
        if let Some(start) = &self.start {
            start.validate()?;
        }
        Ok(())
    }

    /// Whether there is a Master: `[master.start]` is set.
    pub fn on(&self) -> bool {
        self.start.is_some()
    }
}

/// A messaging destination: a Telegram topic or Discord text channel.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    pub channel: String,
    /// Bound conversation destination: Telegram topic or Discord text channel.
    pub thread: Option<String>,
    /// Exact owning project category for a grouped conversation destination.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeletionState {
    Prepared,
    Ready,
    Uncertain,
    Deleted,
    Blocked,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TopicRef {
    pub account: String,
    pub owner: String,
    pub destination: Destination,
    /// The service that said it is bound (`bound_topics`), as the worker
    /// asked it: only that service's router deletes it, so two plugins of one
    /// platform and account (a worker's app and its coordinator's) never
    /// take each other's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub service: String,
}

/// An explicit local deletion request as the core reports it to plugins.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DeletionRequest")]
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
    fn the_master_is_on_with_a_start_and_takes_no_project_or_folder() {
        let mut master: Master = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(!master.on());
        master.validate().unwrap();
        let start = |harness: Option<&str>, arguments: &[&str], command: &[&str]| MasterStart {
            harness: harness.map(str::to_owned),
            arguments: arguments.iter().map(|part| (*part).to_owned()).collect(),
            command: command.iter().map(|part| (*part).to_owned()).collect(),
        };
        // The default harness's launcher, a named one with arguments, or the owner's command.
        for good in [
            start(None, &[], &[]),
            start(Some("claude"), &["--model", "opus"], &[]),
            start(None, &[], &["/bin/my-master"]),
        ] {
            master.start = Some(good);
            assert!(master.on());
            master.validate().unwrap();
        }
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
            serde_json::json!({"project":"master"}),
            serde_json::json!({"kept":"master"}),
        ] {
            let master: Master = serde_json::from_value(value).unwrap();
            assert!(!master.on());
        }
        let master: Master = serde_json::from_value(
            serde_json::json!({"start":{"harness":"claude","prompt":"ignored"}}),
        )
        .unwrap();
        assert_eq!(master.start.unwrap().harness.as_deref(), Some("claude"));
    }
}
