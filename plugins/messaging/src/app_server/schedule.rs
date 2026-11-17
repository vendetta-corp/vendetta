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
        .and_then(|client| client.call_timeout("services", json!({}), CALL_TIMEOUT))
        .is_ok_and(|listed| {
            listed["services"].as_array().is_some_and(|services| {
                services
                    .iter()
                    .any(|service| service["name"] == vendetta_protocol::tasks::SERVICE)
            })
        })
}

/// A call to the `tasks` service.
pub(crate) fn tasks_call(method: &str, args: Value) -> Value {
    json!({"service": vendetta_protocol::tasks::SERVICE, "method": method, "args": args})
}

/// The personal hub's active tasks for the Master's task view, with each
/// task's hash so an edit conflicts instead of overwriting a newer version.
pub(super) fn tasks(shared: &Shared) -> Value {
    if !shared.tasks.load(Ordering::Relaxed) {
        return json!({"type":"tasks","available":false,"message":"No plugin serves tasks"});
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
            let tasks: Vec<Value> = projection["tasks"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|task| {
                    FIELDS
                        .iter()
                        .filter_map(|field| Some((field.to_string(), task.get(*field)?.clone())))
                        .collect::<serde_json::Map<_, _>>()
                        .into()
                })
                .collect();
            json!({"type":"tasks","available":true,"tasks":tasks,
                   "timezone":projection["timezone"],"as_of":projection["as_of"],
                   "project_names":projection["project_names"],
                   "pending":projection["pending"].as_array().map_or(0, Vec::len)})
        }
        // A partly unreadable vault is never shown as a shorter list.
        Ok(_) => {
            json!({"type":"tasks","available":false,"message":"Some personal tasks could not be read"})
        }
        Err(error) => {
            if error
                .downcast_ref::<vendetta_protocol::Uncertain>()
                .is_some()
            {
                *shared.client.lock().unwrap_or_else(|p| p.into_inner()) = None;
            }
            json!({"type":"tasks","available":false,"message":"Personal tasks are unavailable right now"})
        }
    }
}
