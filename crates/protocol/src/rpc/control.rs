//! The worker's other agent, project, schedule, and resource methods (`src/control/methods/`).

use crate::schema::Typed;

/// This group's methods whose arguments and answer no wire type carries yet.
pub const UNTYPED: &[&str] = &[
    "adopt_declared",
    "agent_place",
    "caller_identity",
    "check_links",
    "check_project_file",
    "confirm_master_start",
    "delete_selection",
    "fleet_resources",
    "harness_call",
    "list_schedules",
    "master_feed",
    "notify_reply",
    "preview_schedule",
    "project_files",
    "resources_snapshot",
    "schedule_sync",
    "set_declared",
    "team_update",
];

/// This group's typed methods, as `crate::schema::typed::<T>()`.
pub(crate) fn schemas() -> Vec<Typed> {
    vec![]
}
