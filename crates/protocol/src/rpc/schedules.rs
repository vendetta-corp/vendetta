//! Schedules and the scheduler. Every optional field is left out rather
//! than null, which the worker refuses. A change a person confirmed may also
//! carry `expected`, the schedule as they saw it, which the worker takes
//! out before reading the rest.

use super::{Request, off, requests};
use serde::{Deserialize, Serialize};
use serde_json::Value;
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
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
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
    pub cwd: PathBuf,
    pub tmux_session: String,
    pub prompt: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CreateSchedule(pub ScheduleConfig);

impl Request for CreateSchedule {
    const METHOD: &'static str = "create_schedule";
    type Reply = Value;
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UpdateSchedule(pub ScheduleConfig);

impl Request for UpdateSchedule {
    const METHOD: &'static str = "update_schedule";
    type Reply = Value;
}

/// Enables a schedule; one whose last run is uncertain only once acknowledged.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnableSchedule {
    pub id: String,
    #[serde(default)]
    pub acknowledge_uncertain: bool,
}

impl Request for EnableSchedule {
    const METHOD: &'static str = "enable_schedule";
    type Reply = Value;
}

/// The runs of one schedule, or of all.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleHistory {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

impl Request for ScheduleHistory {
    const METHOD: &'static str = "schedule_history";
    type Reply = Value;
}

/// A plugin's run of one enabled schedule, such as a webhook's, what its
/// trigger sent passed on as untrusted data when the plugin says so.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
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

impl Request for TriggerSchedule {
    const METHOD: &'static str = "trigger_schedule";
    type Reply = Value;
}

#[cfg(test)]
mod tests {
    use super::*;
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
