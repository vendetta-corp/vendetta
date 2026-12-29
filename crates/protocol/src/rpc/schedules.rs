//! Schedules and the scheduler. Every optional field is left out rather
//! than null, which the worker refuses. A change a person confirmed may also
//! carry `expected`, the schedule as they saw it: the change applies only
//! while it is still current. Schedules are `vendetta_schedule`'s, as the
//! scheduler keeps them.

use super::{off, request};
use crate::secrets::SilentWorker;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
pub use vendetta_schedule::{
    History, Preview, Record, Removed, RunOutcome, Running, Saved, Schedule, Snapshot, Status,
};

/// Every schedule, including the Master's, whether the worker runs them,
/// and the newest runs: the owner's view.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduleSnapshot {}

request!(ScheduleSnapshot = "schedule_snapshot" => Snapshot);

/// Whether the scheduler runs, and every schedule with when it next runs;
/// the Master's only for the owner.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SchedulerStatus {}

request!(SchedulerStatus = "scheduler_status" => Status);

/// Every schedule's record; the Master's only for the owner.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListSchedules {}

request!(ListSchedules = "list_schedules" => ScheduleList);

/// Starts the scheduler, unless it runs.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StartScheduler {}

request!(StartScheduler = "start_scheduler" => Running);

/// Stops the scheduler.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StopScheduler {}

request!(StopScheduler = "stop_scheduler" => Running);

/// Pauses a schedule.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DisableSchedule {
    pub id: String,
    /// The schedule as the person confirming saw it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<Schedule>,
}

request!(DisableSchedule = "disable_schedule" => Record);

/// Removes a schedule; its runs stay in the history.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteSchedule {
    pub id: String,
    /// The schedule as the person confirming saw it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<Schedule>,
}

request!(DeleteSchedule = "delete_schedule" => Removed);

/// Runs a schedule now, paused or not, on the worker that fires it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunSchedule {
    pub id: String,
    /// The schedule as the person confirming saw it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<Schedule>,
}

request!(RunSchedule = "run_schedule" => Outcomes);

/// What a run now or a trigger came to.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Outcomes {
    #[serde(default)]
    pub outcomes: Vec<RunOutcome>,
}

/// `list_schedules`.
#[derive(Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ScheduleList {
    #[serde(default)]
    pub schedules: Vec<Record>,
}

/// `schedule_history`: occurrences, oldest first.
#[derive(Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ScheduleRuns {
    #[serde(default)]
    pub history: Vec<History>,
    /// The other workers that did not answer: the runs they keep are missing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unanswered: Vec<SilentWorker>,
}

impl ScheduleRuns {
    /// Whose runs are missing and why, a sentence each, as every client says it.
    pub fn missing(&self) -> Vec<String> {
        self.unanswered
            .iter()
            .map(|SilentWorker { name, why, .. }| {
                format!("{name} did not answer; the runs it keeps are missing. {why}")
            })
            .collect()
    }
}

/// When a draft timing would next run and its cron in words, for an
/// editor: exactly one of `cron` and `at`; a time zone only with `cron`.
/// An invalid one is refused with why.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewSchedule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
}

request!(PreviewSchedule = "preview_schedule" => Preview);

/// A scheduler or `vendetta schedule` beside the worker records a change
/// or a claim with the coordinator, through the worker's link.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduleSync {
    /// `schedules_commit` or `schedules_claim`.
    pub method: String,
    /// That coordinator method's arguments (docs/protocol.md, "Coordinator").
    #[serde(default)]
    pub params: Value,
}

request!(ScheduleSync = "schedule_sync" => ScheduleSynced);

/// The coordinator's answer: its version of the schedules after the change.
#[derive(Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ScheduleSynced {
    pub version: u64,
    /// `schedules_commit`: the changed records as it keeps them, each with
    /// its target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub records: Option<Vec<Record>>,
}

/// A schedule as `create_schedule` and `update_schedule` take it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduleConfig {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "off")]
    pub on_demand: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default)]
    pub new: bool,
    #[serde(default, skip_serializing_if = "off")]
    pub reuse: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reuse_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_file: Option<String>,
    /// Empty for one that names `project_id`.
    #[serde(default, skip_serializing_if = "is_empty_path")]
    pub cwd: PathBuf,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tmux_session: String,
    pub prompt: String,
    /// Runs in this project's checkout on `place` (its default place when
    /// absent), in `subdir`, instead of `cwd` and `tmux_session`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subdir: Option<String>,
    /// The host a run makes the project's own container place on.
    #[serde(rename = "host", default, skip_serializing_if = "Option::is_none")]
    pub on_host: Option<String>,
    /// Start a new agent headless (without a terminal) when true, or regular (in a terminal) when
    /// false; absent takes the computer's default. Only for a schedule that starts a new agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headless: Option<bool>,
    /// `update_schedule`: the schedule as the person confirming saw it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<Schedule>,
}

fn is_empty_path(path: &std::path::Path) -> bool {
    path.as_os_str().is_empty()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct CreateSchedule(pub ScheduleConfig);

request!(CreateSchedule = "create_schedule" => Saved);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct UpdateSchedule(pub ScheduleConfig);

request!(UpdateSchedule = "update_schedule" => Saved);

/// Enables a schedule; one whose last run is uncertain only once acknowledged.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnableSchedule {
    pub id: String,
    #[serde(default)]
    pub acknowledge_uncertain: bool,
    /// The schedule as the person confirming saw it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<Schedule>,
}

request!(EnableSchedule = "enable_schedule" => Record);

/// The runs of one schedule, or of all.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduleHistory {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

request!(ScheduleHistory = "schedule_history" => ScheduleRuns);

/// A plugin's run of one enabled schedule, such as a webhook's, what its
/// trigger sent passed on as untrusted data when the plugin says so.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TriggerSchedule {
    pub id: String,
    /// What kind of trigger it is, such as `webhook`.
    pub source: String,
    /// Which one of its kind, such as the hook's name.
    pub name: String,
    pub run: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
}

request!(TriggerSchedule = "trigger_schedule" => Outcomes);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::Request;
    use serde_json::json;

    #[test]
    fn a_schedule_leaves_out_what_it_does_not_set() {
        let create = CreateSchedule(ScheduleConfig {
            id: "daily".into(),
            cron: Some("0 9 * * *".into()),
            cwd: "/p".into(),
            tmux_session: "main".into(),
            prompt: "go".into(),
            ..Default::default()
        });
        assert_eq!(
            create.params().unwrap(),
            json!({"id": "daily", "cron": "0 9 * * *", "new": false, "cwd": "/p",
                "tmux_session": "main", "prompt": "go"})
        );
    }
}
