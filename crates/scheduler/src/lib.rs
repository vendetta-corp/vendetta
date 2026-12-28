//! Native, per-tmux-socket scheduling (cron in UTC or an IANA time zone). Claims are synced before dispatch and
//! are never retried. Failed/uncertain dispatches require reconciliation and
//! `enable --acknowledge-uncertain`; neither restart nor enable replays a claim.
//! History retains the latest 1000 occurrences across configuration removal.
//! What it needs of agents, the worker gives it as [`Agents`]: the harnesses it
//! knows, conversations on disk, and the dispatch of a due run.
//!
//! With a coordinator ([`Agents::coordinated`]) the schedules are the
//! coordinator's: `state.json` is this worker's cache of them, every change
//! is recorded there first ([`Agents::commit`], refused while it cannot be
//! reached), and a run fires only on the record's [`Target`], which tells the
//! coordinator of each claim at the target's epoch ([`Agents::claim`]). A claim
//! made while the coordinator is down is kept `unsynced` and told on relink.

#[cfg(test)]
use anyhow::ensure;
use anyhow::{Result, bail};
#[cfg(test)]
use chrono::{SecondsFormat, Utc};
#[cfg(test)]
use std::os::unix::fs::MetadataExt;

mod cli;
mod commands;
mod dispatch;
mod state;
mod sync;
mod worker;

use serde_json::Value;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::{fs, thread, time::Duration};
use vendetta_harness::Capabilities;

pub use cli::{Cli, cli};
pub use commands::{Command, ScheduleArgs, command, request, request_confirmed, serve};
pub use dispatch::{
    DispatchUncertain, MAX_HOOK_DATA, NotYet, Trigger, not_yet, trigger, uncertain,
};
pub use state::{
    SCHEDULE_PREFIX, conversation_of, is_under_way, normalize_at, normalize_given_at, private,
    records, schedule_id, snapshot, validate, validate_prompt,
};
pub use sync::{
    Change, Claimed, Committed, MAX_PLUGIN_SCHEDULES, cache, left, plugin_remove, plugin_upsert,
    ran_as, sync_claims, sync_file,
};
pub use worker::is_worker;

pub trait Agents {
    /// Whether a schedule may name harness `provider` here: in the worker,
    /// one it knows or one an enabled plugin is about to declare; elsewhere any.
    fn knows_harness(&self, provider: &str) -> bool;
    /// What harness `provider` declared; the default when it declared nothing.
    fn capabilities(&self, provider: &str) -> Capabilities;
    /// `attempt`, waited on while `provider`'s harness plugin is starting.
    fn while_starting(
        &self,
        provider: &str,
        attempt: &mut dyn FnMut() -> Result<Capabilities>,
    ) -> Result<Capabilities>;
    /// The harness a schedule runs when it names none.
    fn default_provider(&self) -> Result<String>;
    /// The transcript the history last saw for a conversation.
    fn session_file_of(&self, provider: &str, session_id: &str) -> Option<String>;
    /// Whether a conversation was deleted.
    fn conversation_deleted(&self, provider: &str, session_id: &str) -> Result<bool>;
    /// The transcript of a conversation `schedule` can resume, if it still can.
    fn reusable(
        &self,
        schedule: &Schedule,
        session_id: &str,
        hint: Option<&Path>,
    ) -> Result<Option<PathBuf>>;
    /// Runs `schedule` on tmux server `socket`: its receipt, or why it failed;
    /// a [`DispatchUncertain`] error when it may have run.
    /// `beat` is called between its waits, for the caller's heartbeat.
    fn dispatch(&self, socket: &Path, schedule: &Schedule, beat: &dyn Fn()) -> Result<Value>;
    /// The tmux server a command names, or the configured one.
    fn resolve_socket(&self, socket: Option<PathBuf>) -> Result<PathBuf>;
    /// The config file the worker was given.
    fn config_path(&self) -> Option<PathBuf>;
    /// The config read now: how many finished schedules it keeps. Reading it
    /// identifies the harness plugins' kept declarations too.
    fn keep_finished(&self) -> Result<usize>;
    /// Placement rules' word on `provider` on the explicit place `place`:
    /// refused `harness_denied` where no start of it may run there.
    fn check_place(&self, place: &str, provider: &str) -> Result<()> {
        let _ = (place, provider);
        Ok(())
    }
    /// With a coordinator, this worker's id there: the schedules are the
    /// coordinator's, and `state.json` caches them. None alone.
    fn coordinated(&self) -> Option<String> {
        None
    }
    /// The worker's answer to `method`, which asks the other workers too; `None`
    /// without a coordinator, or when no worker runs here.
    fn ask_worker(&self, method: &str, params: Value) -> Result<Option<Value>> {
        let _ = (method, params);
        Ok(None)
    }
    /// Records `changes` with the coordinator first: the changed records as
    /// it keeps them, or why not (`coordinator_unreachable`, `schedule_conflict`).
    fn commit(&self, changes: &[Change]) -> Result<Committed> {
        let _ = changes;
        bail!("No coordinator keeps these schedules")
    }
    /// Tells the coordinator of `record`'s claim, or its outcome, at its
    /// target's epoch.
    fn claim(&self, record: &Record) -> Claimed {
        let _ = record;
        Claimed::Recorded { version: 0 }
    }
    /// The conversation of the agent running this command, if one does.
    fn caller(&self) -> Result<Option<Caller>> {
        Ok(None)
    }
}

/// The agent running a command: where `schedule add` names nothing else,
/// its own conversation, folder, and project.
pub struct Caller {
    pub provider: String,
    pub session_id: String,
    pub session_file: Option<String>,
    pub cwd: PathBuf,
    /// Its project's terminal session, or its folder's project name.
    pub project: String,
}

pub use vendetta_schedule::{
    Conversation, Cron, History, Outcome, Placement, Preview, Record, Removed, Run, RunOutcome,
    Running, Saved, Schedule, Snapshot, Source, Status, StatusRecord, Target, Worker,
    describe_cron, finished, next_run, parse_at, parse_plain_at, preview, zone,
};

#[cfg(test)]
use commands::{own_conversation, request_at};
#[cfg(test)]
use dispatch::{MAX_PROMPT, execute_with, hooked_prompt};
#[cfg(test)]
use state::{MAX_BYTES, Paths, State, absolute, conversation, snapshot_at, validate_changed_at};
#[cfg(test)]
use sync::{
    cache_at, left_at, plugin_remove_in, plugin_upsert_in, prune_finished, store, sync_claims_at,
    sync_file_in,
};
#[cfg(test)]
use worker::{acquire_worker, process_start};

#[cfg(test)]
mod tests;
