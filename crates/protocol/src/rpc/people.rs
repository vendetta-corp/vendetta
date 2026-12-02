//! People, sharing, machines, container projects, jobs, and synced credentials.

use crate::schema::Typed;

/// This group's methods whose arguments and answer no wire type carries yet.
pub const UNTYPED: &[&str] = &[
    "jobs",
    "people_add",
    "people_connect",
    "people_rename",
    "people_master",
    "people_update",
    "people_remove_plan",
    "people_remove",
    "container_projects",
    "container_project_create",
    "container_project_finish",
    "container_project_remove_plan",
    "container_project_remove",
    "machine_start",
    "machine_stop",
    "machine_recreate",
    "machine_fetch",
    "machine_update",
    "machines_update_all",
    "people_overview",
    "sharing_set",
    "sharing_sources",
    "sharing_search",
    "people",
    "shares",
    "share",
    "unshare",
    "leave_share",
    "proxy_target",
    "chat_people",
    "add_person_note",
    "person_notes",
    "list_machines",
    "focus_machine_agent",
    "start_master",
    "delete_history",
    "read_agent_file_image",
    "read_agent_page",
    "credential_approve",
    "credential_forget",
    "credential_list",
    "credential_sync",
    "machine_stats",
];

/// This group's typed methods, as `crate::schema::typed::<T>()`.
pub(crate) fn schemas() -> Vec<Typed> {
    vec![]
}
