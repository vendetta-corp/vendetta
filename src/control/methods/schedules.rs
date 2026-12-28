//! Schedules and the scheduler: previews, webhook triggers, and the schedule commands.

use super::*;
use vendetta_protocol::rpc::schedules::{
    DeleteSchedule, DisableSchedule, EnableSchedule, ListSchedules, Outcomes, PreviewSchedule,
    RunSchedule, ScheduleConfig, ScheduleHistory, ScheduleList, ScheduleRuns, ScheduleSnapshot,
    ScheduleSync, ScheduleSynced, SchedulerStatus, StartScheduler, StopScheduler, TriggerSchedule,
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
/// owner and the scheduler touch the Master's schedules, and when a schedule
/// was made is this worker's word.
fn schedule_sync(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let ScheduleSync { method, mut params } = serde_json::from_value(arguments)?;
    ensure!(
        matches!(method.as_str(), "schedules_commit" | "schedules_claim"),
        "schedule_sync carries schedules_commit or schedules_claim"
    );
    if !control.is_owner()? && !control.scheduler_caller() {
        let master = |record: &Value| record["schedule"]["master"] == true;
        let touches = params["record"].is_object() && master(&params["record"])
            || params["changes"].as_array().is_some_and(|changes| {
                changes
                    .iter()
                    .any(|change| master(&change["before"]) || master(&change["after"]))
            });
        ensure!(!touches, "Schedule ID not found");
    }
    date_changes(&mut params);
    let answer = vendetta_base::link::schedules(&method, params).inspect_err(|error| {
        eprintln!("Coordinator: {method} for the scheduler: {error:#}");
    })?;
    let synced: ScheduleSynced = serde_json::from_value(answer)?;
    Ok(serde_json::to_value(synced)?)
}

/// Dates each change's record: a new schedule is made now, and one there
/// already was made when its record says, which the coordinator compares with its own.
fn date_changes(params: &mut Value) {
    let now = chrono::Utc::now().timestamp().div_euclid(60);
    // What is no change is the coordinator's to refuse.
    let changes = params.get_mut("changes").and_then(Value::as_array_mut);
    for change in changes.into_iter().flatten() {
        let made = match &change["before"] {
            Value::Object(before) => before.get("created_minute").cloned(),
            _ => Some(json!(now)),
        };
        let after = change.get_mut("after").and_then(Value::as_object_mut);
        if let (Some(made), Some(after)) = (made, after) {
            after.insert("created_minute".into(), made);
        }
    }
}

fn preview_schedule(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: PreviewSchedule = serde_json::from_value(arguments)?;
    let preview = vendetta_scheduler::preview(
        args.cron.as_deref(),
        args.at.as_deref(),
        args.timezone.as_deref(),
    )?;
    Ok(serde_json::to_value(preview)?)
}

/// A plugin's run of one enabled schedule, such as a webhook's, with what
/// its trigger sent passed on as untrusted data when the plugin says so.
/// With a coordinator, a schedule another worker runs is triggered there,
/// and its outcome comes back; the coordinator's link brings such a run here.
fn trigger_schedule(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    if !control.is_coordinator_link() {
        control.require_supervised(name)?;
    }
    let args: TriggerSchedule = serde_json::from_value(arguments)?;
    let trigger = vendetta_scheduler::Trigger {
        source: args.source.clone(),
        name: args.name.clone(),
        run: args.run.clone(),
        data: args.data.clone(),
    };
    // A workflow's schedule runs in each trusted project that has it.
    let ids = vendetta_projects::projects::file::workflow_schedules(&args.id)?
        .unwrap_or(vec![args.id.clone()]);
    let mut outcomes = Vec::new();
    for id in ids {
        if let Some(worker) = runs_elsewhere(control, &id)? {
            let forwarded = TriggerSchedule { id, ..args.clone() };
            let ran: Outcomes = serde_json::from_value(crate::worker::fleet::schedule_call(
                &worker,
                name,
                serde_json::to_value(forwarded)?,
            )?)?;
            outcomes.extend(ran.outcomes);
            continue;
        }
        let ran = vendetta_scheduler::trigger(
            &vendetta_projects::scheduling::Worker,
            control.terminals.socket(),
            &id,
            &trigger,
        )?;
        let ran: Outcomes = serde_json::from_value(serde_json::json!({ "outcomes": ran }))?;
        outcomes.extend(ran.outcomes);
    }
    Ok(serde_json::to_value(Outcomes { outcomes })?)
}

/// The worker that runs schedule `id`, when it is another than this one
/// and the coordinator did not send the call here.
fn runs_elsewhere(control: &Control, id: &str) -> Result<Option<String>> {
    if control.is_coordinator_link() {
        return Ok(None);
    }
    let Some(me) = vendetta_base::enrollment::enrolled_id() else {
        return Ok(None);
    };
    Ok(vendetta_scheduler::records()?
        .into_iter()
        .find(|record| record.schedule.id == id)
        .and_then(|record| record.target)
        .map(|target| target.worker)
        .filter(|worker| *worker != me))
}

/// The owner's view: every schedule, including the Master's,
/// whether the worker runs, and the newest runs.
fn schedule_snapshot(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_not_agent(name)?;
    let _: ScheduleSnapshot = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(vendetta_scheduler::snapshot()?)?)
}

/// A schedule command's arguments, read as its method's type.
struct Commanded {
    command: vendetta_scheduler::Command,
    /// The schedule it names.
    id: Option<String>,
    /// The configuration a person confirmed; the change applies only while
    /// it is still current.
    expected: Option<vendetta_scheduler::Schedule>,
}

fn commanded(name: &str, arguments: Value) -> Result<Commanded> {
    use vendetta_scheduler::Command;
    let named = |command, id: &str, expected| Commanded {
        command,
        id: Some(id.to_owned()),
        expected,
    };
    let bare = |command| Commanded {
        command,
        id: None,
        expected: None,
    };
    Ok(match name {
        "create_schedule" | "update_schedule" => {
            let mut config: ScheduleConfig = serde_json::from_value(arguments)?;
            let expected = config.expected.take();
            let id = config.id.clone();
            let args = config.into();
            let command = if name == "create_schedule" {
                Command::Add(args)
            } else {
                Command::Update(args)
            };
            named(command, &id, expected)
        }
        "enable_schedule" => {
            let args: EnableSchedule = serde_json::from_value(arguments)?;
            let command = Command::Enable {
                id: args.id.clone(),
                acknowledge_uncertain: args.acknowledge_uncertain,
            };
            named(command, &args.id, args.expected)
        }
        "schedule_history" => {
            let args: ScheduleHistory = serde_json::from_value(arguments)?;
            Commanded {
                id: args.id.clone(),
                command: Command::History { id: args.id },
                expected: None,
            }
        }
        "delete_schedule" => {
            let args: DeleteSchedule = serde_json::from_value(arguments)?;
            named(
                Command::Remove {
                    id: args.id.clone(),
                },
                &args.id,
                args.expected,
            )
        }
        "disable_schedule" => {
            let args: DisableSchedule = serde_json::from_value(arguments)?;
            named(
                Command::Disable {
                    id: args.id.clone(),
                },
                &args.id,
                args.expected,
            )
        }
        "run_schedule" => {
            let args: RunSchedule = serde_json::from_value(arguments)?;
            named(
                Command::RunNow {
                    id: args.id.clone(),
                },
                &args.id,
                args.expected,
            )
        }
        "list_schedules" => {
            let _: ListSchedules = serde_json::from_value(arguments)?;
            bare(Command::List)
        }
        "scheduler_status" => {
            let _: SchedulerStatus = serde_json::from_value(arguments)?;
            bare(Command::Status)
        }
        "start_scheduler" => {
            let _: StartScheduler = serde_json::from_value(arguments)?;
            bare(Command::Start)
        }
        "stop_scheduler" => {
            let _: StopScheduler = serde_json::from_value(arguments)?;
            bare(Command::Stop)
        }
        _ => unreachable!(),
    })
}

fn schedule_command(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let owner = control.is_owner()?;
    ensure!(
        arguments
            .as_object()
            .is_some_and(|args| args.values().all(|value| !value.is_null())),
        "Schedule arguments must be an object; omit optional fields instead of null"
    );
    let Commanded {
        command,
        id,
        expected,
    } = commanded(name, arguments)?;
    let private = vendetta_scheduler::private()?;
    ensure!(
        owner || !id.as_ref().is_some_and(|id| private.contains(id)),
        "Schedule ID not found"
    );
    // With a coordinator, a schedule runs now on its target: another
    // worker's goes there, unless the coordinator sent it here.
    if let vendetta_scheduler::Command::RunNow { id } = &command
        && !control.is_coordinator_link()
        && let Some(me) = vendetta_base::enrollment::enrolled_id()
        && let Some(target) = vendetta_scheduler::records()?
            .into_iter()
            .find(|record| record.schedule.id == *id)
            .and_then(|record| record.target)
        && target.worker != me
    {
        let forwarded = RunSchedule {
            id: id.clone(),
            expected,
        };
        let outcomes: Outcomes = serde_json::from_value(crate::worker::fleet::schedule_call(
            &target.worker,
            name,
            serde_json::to_value(forwarded)?,
        )?)?;
        return Ok(serde_json::to_value(outcomes)?);
    }
    let value = match &expected {
        Some(expected) => vendetta_scheduler::request_confirmed(
            &vendetta_projects::scheduling::Worker,
            control.terminals.socket(),
            command,
            expected,
        )?,
        None => vendetta_scheduler::request(
            &vendetta_projects::scheduling::Worker,
            control.terminals.socket(),
            command,
        )?,
    };
    // This worker's own app shows the schedules this worker runs.
    let me = control
        .own_alone()
        .then(vendetta_base::enrollment::enrolled_id)
        .flatten();
    let shown = |record: &vendetta_scheduler::Record| {
        let target = record.target.as_ref();
        (owner || !record.schedule.master)
            && !me
                .as_ref()
                .is_some_and(|me| target.is_some_and(|target| target.worker != *me))
    };
    // Personal task prompts never escape through generic worker schedule tools.
    // Replies are objects, unlike `vendetta schedule`'s arrays.
    Ok(match name {
        "list_schedules" => {
            let mut schedules: Vec<vendetta_scheduler::Record> = serde_json::from_value(value)?;
            schedules.retain(shown);
            schedules.iter_mut().for_each(name_conversation);
            serde_json::to_value(ScheduleList { schedules })?
        }
        "scheduler_status" => {
            let mut status: vendetta_scheduler::Status = serde_json::from_value(value)?;
            status.schedules.retain(|listed| shown(&listed.record));
            let listed = status.schedules.iter_mut();
            listed.for_each(|listed| name_conversation(&mut listed.record));
            serde_json::to_value(status)?
        }
        "schedule_history" => {
            let mut history: Vec<vendetta_scheduler::History> = serde_json::from_value(value)?;
            if !owner {
                history.retain(|event| !private.contains(&event.id));
            }
            serde_json::to_value(ScheduleRuns {
                history,
                unanswered: Vec::new(),
            })?
        }
        "run_schedule" => serde_json::to_value(Outcomes {
            outcomes: serde_json::from_value(value)?,
        })?,
        "create_schedule" | "update_schedule" => {
            serde_json::to_value(serde_json::from_value::<vendetta_scheduler::Saved>(value)?)?
        }
        "enable_schedule" | "disable_schedule" => {
            serde_json::to_value(serde_json::from_value::<vendetta_scheduler::Record>(value)?)?
        }
        "delete_schedule" => serde_json::to_value(serde_json::from_value::<
            vendetta_scheduler::Removed,
        >(value)?)?,
        _ => serde_json::to_value(serde_json::from_value::<vendetta_scheduler::Running>(
            value,
        )?)?,
    })
}

/// A schedule another worker fires has its conversation there: the key it is listed by says so,
/// as that worker's agents' do.
fn name_conversation(record: &mut vendetta_scheduler::Record) {
    let me = vendetta_base::enrollment::enrolled_id();
    if let (Some(conversation), Some(target)) = (&mut record.conversation, &record.target)
        && me.is_some_and(|me| me != target.worker)
        && let Some(key) =
            vendetta_protocol::worker_key(&target.worker, &conversation.conversation_key)
    {
        conversation.conversation_key = key;
    }
}
