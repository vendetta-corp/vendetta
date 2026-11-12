//! Schedules and the scheduler: previews, webhook triggers, and the schedule commands.

use super::*;

pub(super) const METHODS: &[Method] = &[
    ("preview_schedule", preview_schedule),
    ("trigger_schedule", trigger_schedule),
    ("schedule_snapshot", schedule_snapshot),
    ("list_schedules", schedule_command),
    ("create_schedule", schedule_command),
    ("update_schedule", schedule_command),
    ("delete_schedule", schedule_command),
    ("enable_schedule", schedule_command),
    ("disable_schedule", schedule_command),
    ("run_schedule", schedule_command),
    ("schedule_history", schedule_command),
    ("scheduler_status", schedule_command),
    ("start_scheduler", schedule_command),
    ("stop_scheduler", schedule_command),
];

fn preview_schedule(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let text = |key: &str| arguments[key].as_str();
    crate::scheduling::preview(text("cron"), text("at"), text("timezone"))
}

/// A webhook's run of one enabled schedule, with its request body
/// passed on as untrusted data when the hook says so.
fn trigger_schedule(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_supervised(name)?;
    let args: TriggerSchedule = serde_json::from_value(arguments)?;
    let trigger = crate::scheduling::Trigger {
        hook: args.hook,
        run: args.run,
        data: args.data,
    };
    Ok(json!({"outcomes":
            crate::scheduling::trigger(control.host.socket(), &args.id, &trigger)?}))
}

/// The owner's view: every schedule, including the Master's,
/// whether the worker runs, and the newest runs.
fn schedule_snapshot(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    empty(&arguments)?;
    let snapshot = crate::scheduling::snapshot()?;
    Ok(
        json!({"records":snapshot.records,"running":snapshot.running,
            "runs":snapshot.runs}),
    )
}

fn schedule_command(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    use crate::scheduling::{self, Command};
    let owner = control.is_owner();
    let mut arguments = arguments;
    // The configuration a person confirmed; the change applies only
    // while it is still current.
    let expected: Option<scheduling::Schedule> = arguments
        .as_object_mut()
        .and_then(|args| args.remove("expected"))
        .map(serde_json::from_value)
        .transpose()?;
    // Schedules that prompt the Master carry the owner's own
    // matters: only the owner sees or touches them.
    let private: std::collections::HashSet<String> = scheduling::snapshot()?
        .records
        .into_iter()
        .filter(|record| record.schedule.master)
        .map(|record| record.schedule.id)
        .collect();
    ensure!(
        owner
            || !arguments["id"]
                .as_str()
                .is_some_and(|id| private.contains(id)),
        "Schedule ID not found"
    );
    ensure!(
        arguments
            .as_object()
            .is_some_and(|args| args.values().all(|value| !value.is_null())),
        "Schedule arguments must be an object; omit optional fields instead of null"
    );
    let command = match name {
        "create_schedule" | "update_schedule" => {
            let args: ScheduleConfig = serde_json::from_value(arguments)?;
            if name == "create_schedule" {
                Command::Add {
                    id: args.id,
                    cron: args.cron,
                    at: args.at,
                    on_demand: args.on_demand,
                    timezone: args.timezone,
                    provider: args.provider,
                    session_id: args.session_id,
                    new: args.new,
                    reuse: args.reuse,
                    reuse_from: args.reuse_from,
                    session_file: args.session_file,
                    cwd: args.cwd,
                    tmux_session: args.tmux_session,
                    prompt: args.prompt,
                }
            } else {
                Command::Update {
                    id: args.id,
                    cron: args.cron,
                    at: args.at,
                    on_demand: args.on_demand,
                    timezone: args.timezone,
                    provider: args.provider,
                    session_id: args.session_id,
                    new: args.new,
                    reuse: args.reuse,
                    reuse_from: args.reuse_from,
                    session_file: args.session_file,
                    cwd: args.cwd,
                    tmux_session: args.tmux_session,
                    prompt: args.prompt,
                }
            }
        }
        "enable_schedule" => {
            let args: EnableSchedule = serde_json::from_value(arguments)?;
            Command::Enable {
                id: args.id,
                acknowledge_uncertain: args.acknowledge_uncertain,
            }
        }
        "schedule_history" => {
            let args: ScheduleHistory = serde_json::from_value(arguments)?;
            Command::History { id: args.id }
        }
        "delete_schedule" | "disable_schedule" | "run_schedule" => {
            let args: Id = serde_json::from_value(arguments)?;
            match name {
                "delete_schedule" => Command::Remove { id: args.id },
                "disable_schedule" => Command::Disable { id: args.id },
                _ => Command::RunNow { id: args.id },
            }
        }
        _ => {
            empty(&arguments)?;
            match name {
                "list_schedules" => Command::List,
                "scheduler_status" => Command::Status,
                "start_scheduler" => Command::Start,
                "stop_scheduler" => Command::Stop,
                _ => unreachable!(),
            }
        }
    };
    let mut value = match &expected {
        Some(expected) => scheduling::request_confirmed(control.host.socket(), command, expected)?,
        None => scheduling::request(control.host.socket(), command)?,
    };
    // Personal task prompts never escape through generic worker schedule tools.
    match name {
        _ if owner => (),
        "list_schedules" => {
            if let Some(records) = value.as_array_mut() {
                records.retain(|record| record["schedule"]["master"] != true);
            }
        }
        "scheduler_status" => {
            if let Some(records) = value["schedules"].as_array_mut() {
                records.retain(|record| record["schedule"]["master"] != true);
            }
        }
        "schedule_history" => {
            if let Some(records) = value.as_array_mut() {
                records
                    .retain(|record| !record["id"].as_str().is_some_and(|id| private.contains(id)));
            }
        }
        _ => (),
    }
    // Replies are objects, unlike `muxscope schedule`'s arrays.
    Ok(match name {
        "list_schedules" => json!({"schedules": value}),
        "schedule_history" => json!({"history": value}),
        "run_schedule" => json!({"outcomes": value}),
        _ => value,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScheduleConfig {
    id: String,
    cron: Option<String>,
    at: Option<String>,
    #[serde(default)]
    on_demand: bool,
    timezone: Option<String>,
    provider: Option<String>,
    session_id: Option<String>,
    #[serde(default)]
    new: bool,
    #[serde(default)]
    reuse: bool,
    reuse_from: Option<String>,
    session_file: Option<String>,
    cwd: PathBuf,
    tmux_session: String,
    prompt: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TriggerSchedule {
    id: String,
    hook: String,
    run: String,
    data: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnableSchedule {
    id: String,
    #[serde(default)]
    acknowledge_uncertain: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScheduleHistory {
    id: Option<String>,
}
