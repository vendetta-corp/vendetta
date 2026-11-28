//! Schedules and the scheduler: previews, webhook triggers, and the schedule commands.

use super::*;
use vendetta_protocol::rpc::schedules::{
    EnableSchedule, ScheduleConfig, ScheduleHistory, TriggerSchedule,
};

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
    ("schedule_sync", schedule_sync),
];

/// A scheduler or `vendetta schedule` beside this worker records a change
/// or a claim with the coordinator, through this worker's link. Only the
/// owner and the scheduler touch the Master's schedules.
fn schedule_sync(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let method = arguments["method"].as_str().unwrap_or_default();
    ensure!(
        matches!(method, "schedules_commit" | "schedules_claim"),
        "schedule_sync carries schedules_commit or schedules_claim"
    );
    let params = arguments.get("params").cloned().unwrap_or(Value::Null);
    if !control.is_owner() && !control.scheduler_caller() {
        let master = |record: &Value| record["schedule"]["master"] == true;
        let touches = params["record"].is_object() && master(&params["record"])
            || params["changes"].as_array().is_some_and(|changes| {
                changes
                    .iter()
                    .any(|change| master(&change["before"]) || master(&change["after"]))
            });
        ensure!(!touches, "Schedule ID not found");
    }
    crate::worker::fleet::schedules(method, params).inspect_err(|error| {
        eprintln!("Coordinator: {method} for the scheduler: {error:#}");
    })
}

fn preview_schedule(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let text = |key: &str| arguments[key].as_str();
    vendetta_scheduler::preview(text("cron"), text("at"), text("timezone"))
}

/// A plugin's run of one enabled schedule, such as a webhook's, with what
/// its trigger sent passed on as untrusted data when the plugin says so.
fn trigger_schedule(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_supervised(name)?;
    let args: TriggerSchedule = serde_json::from_value(arguments)?;
    let trigger = vendetta_scheduler::Trigger {
        source: args.source,
        name: args.name,
        run: args.run,
        data: args.data,
    };
    Ok(json!({"outcomes":
            vendetta_scheduler::trigger(&crate::scheduling::Worker, control.host.socket(), &args.id, &trigger)?}))
}

/// The owner's view: every schedule, including the Master's,
/// whether the worker runs, and the newest runs.
fn schedule_snapshot(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_not_agent(name)?;
    empty(&arguments)?;
    let snapshot = vendetta_scheduler::snapshot()?;
    Ok(
        json!({"records":snapshot.records,"running":snapshot.running,
            "runs":snapshot.runs}),
    )
}

fn schedule_command(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    use vendetta_scheduler::Command;
    let owner = control.is_owner();
    let mut arguments = arguments;
    // The configuration a person confirmed; the change applies only
    // while it is still current.
    let expected: Option<vendetta_scheduler::Schedule> = arguments
        .as_object_mut()
        .and_then(|args| args.remove("expected"))
        .map(serde_json::from_value)
        .transpose()?;
    // Schedules that prompt the Master carry the owner's own
    // matters: only the owner sees or touches them.
    let private: std::collections::HashSet<String> = vendetta_scheduler::snapshot()?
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
    // With a coordinator, a schedule runs now on its target: another
    // worker's goes there, unless the coordinator sent it here.
    if name == "run_schedule"
        && !control.is_coordinator_link()
        && let Some(me) = crate::worker::coordinator::enrolled_id()
        && let Some(target) = vendetta_scheduler::records()?
            .into_iter()
            .find(|record| Some(record.schedule.id.as_str()) == arguments["id"].as_str())
            .and_then(|record| record.target)
        && target.worker != me
    {
        let mut forwarded = arguments.clone();
        if let Some(expected) = &expected {
            forwarded["expected"] = serde_json::to_value(expected)?;
        }
        return crate::worker::fleet::schedule_call(&target.worker, name, forwarded);
    }
    let command = match name {
        "create_schedule" | "update_schedule" => {
            let args = serde_json::from_value::<ScheduleConfig>(arguments)?.into();
            if name == "create_schedule" {
                Command::Add(args)
            } else {
                Command::Update(args)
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
        Some(expected) => vendetta_scheduler::request_confirmed(
            &crate::scheduling::Worker,
            control.host.socket(),
            command,
            expected,
        )?,
        None => {
            vendetta_scheduler::request(&crate::scheduling::Worker, control.host.socket(), command)?
        }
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
    // Replies are objects, unlike `vendetta schedule`'s arrays.
    Ok(match name {
        "list_schedules" => json!({"schedules": value}),
        "schedule_history" => json!({"history": value}),
        "run_schedule" => json!({"outcomes": value}),
        _ => value,
    })
}
