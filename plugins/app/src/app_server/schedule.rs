//! Schedules and tasks from the app, as the scheduler's and worker's calls.
use super::*;

/// The scheduler tool behind an app action. Personal hub reminders stay out
/// of reach: the core hides and refuses them for every schedule tool.
pub(super) fn schedule_call(action: &str, args: &Value) -> Result<(&'static str, Value)> {
    let method = match action {
        "list" => "scheduler_status",
        "history" => "schedule_history",
        "create" => "create_schedule",
        "update" => "update_schedule",
        "enable" => "enable_schedule",
        "disable" => "disable_schedule",
        "run" => "run_schedule",
        "delete" => "delete_schedule",
        "start" => "start_scheduler",
        "preview" => "preview_schedule",
        _ => bail!("Unsupported schedule action"),
    };
    let arguments = match args {
        Value::Null => json!({}),
        Value::Object(_) => args.clone(),
        _ => bail!("Schedule arguments must be an object"),
    };
    Ok((method, arguments))
}

/// Whether a plugin serves the `tasks` service now.
pub(super) fn tasks_served(control: &std::path::Path) -> bool {
    vendetta_protocol::Client::connect(control, "messaging")
        .is_ok_and(|client| tasks_served_by(&client))
}

/// [`tasks_served`] on a connection already open.
pub(super) fn tasks_served_by(client: &vendetta_protocol::Client) -> bool {
    client
        .call_timeout("services", json!({}), CALL_TIMEOUT)
        .is_ok_and(|listed| {
            listed["services"].as_array().is_some_and(|services| {
                services
                    .iter()
                    .any(|service| service["name"] == vendetta_protocol::tasks::SERVICE)
            })
        })
}

/// The personal hub's active tasks for the Master's task view, with each
/// task's hash so an edit conflicts instead of overwriting a newer version.
pub(super) fn tasks(shared: &Shared) -> wire::TaskList {
    let unavailable = |message: &str| wire::TaskList {
        available: false,
        message: Some(message.to_owned()),
        ..Default::default()
    };
    if !shared.tasks.load(Ordering::Relaxed) {
        return unavailable("No plugin serves tasks");
    }
    let result = client(shared).and_then(|client| {
        client.call_timeout(
            "service_call",
            tasks_call(vendetta_protocol::tasks::PROJECTION, json!({})),
            CALL_TIMEOUT,
        )
    });
    match result {
        Ok(projection) if projection["complete"] == true => {
            const FIELDS: [&str; 13] = [
                "id",
                "hash",
                "title",
                "details",
                "status",
                "priority",
                "scheduled",
                "deadline",
                "snoozed_until",
                "next_reminder",
                "reminder_times",
                "project_ids",
                "updated_at",
            ];
            let tasks = projection["tasks"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|task| {
                    FIELDS
                        .iter()
                        .filter_map(|field| Some((field.to_string(), task.get(*field)?.clone())))
                        .collect()
                })
                .collect();
            wire::TaskList {
                available: true,
                message: None,
                tasks: Some(tasks),
                timezone: Some(projection["timezone"].clone()),
                as_of: Some(projection["as_of"].clone()),
                project_names: Some(projection["project_names"].clone()),
                pending: Some(projection["pending"].as_array().map_or(0, Vec::len)),
            }
        }
        // A partly unreadable vault is never shown as a shorter list.
        Ok(_) => unavailable("Some personal tasks could not be read"),
        Err(error) => {
            if error
                .downcast_ref::<vendetta_protocol::Uncertain>()
                .is_some()
            {
                *shared.client.lock().unwrap_or_else(|p| p.into_inner()) = None;
            }
            unavailable("Personal tasks are unavailable right now")
        }
    }
}
