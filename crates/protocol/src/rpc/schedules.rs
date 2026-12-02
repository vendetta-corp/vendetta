//! Schedules and the scheduler. Every optional field is left out rather
//! than null, which the worker refuses. A change a person confirmed may also
//! carry `expected`, the schedule as they saw it, which the worker takes
//! out before reading the rest.

use super::{off, request, requests};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

requests! {
    /// Every schedule, including the Master's, whether the worker runs them,
    /// and the newest runs: the owner's view.
    ScheduleSnapshot = "schedule_snapshot" {};
    SchedulerStatus = "scheduler_status" {};
    StartScheduler = "start_scheduler" {};
    StopScheduler = "stop_scheduler" {};
    DisableSchedule = "disable_schedule" {id};
    DeleteSchedule = "delete_schedule" {id};
    RunSchedule = "run_schedule" {id};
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
    /// The box a run makes the project's own container place on.
    #[serde(rename = "box", default, skip_serializing_if = "Option::is_none")]
    pub on_box: Option<String>,
}

fn is_empty_path(path: &std::path::Path) -> bool {
    path.as_os_str().is_empty()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct CreateSchedule(pub ScheduleConfig);

request!(CreateSchedule = "create_schedule");

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct UpdateSchedule(pub ScheduleConfig);

request!(UpdateSchedule = "update_schedule");

/// Enables a schedule; one whose last run is uncertain only once acknowledged.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnableSchedule {
    pub id: String,
    #[serde(default)]
    pub acknowledge_uncertain: bool,
}

request!(EnableSchedule = "enable_schedule");

/// The runs of one schedule, or of all.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduleHistory {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

request!(ScheduleHistory = "schedule_history");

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

request!(TriggerSchedule = "trigger_schedule");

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
