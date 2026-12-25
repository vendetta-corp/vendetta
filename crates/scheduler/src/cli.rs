//! `vendetta schedule …` as typed: each command takes its schedule's id alone
//! or as `--id`, and `list`, `status`, and `history` print lines at a terminal,
//! JSON elsewhere or with `--json`.

use crate::commands::{Command, ScheduleArgs, command, print_json, request};
use crate::state::absolute;
use crate::{Agents, Outcome, Status, StatusRecord};
use anyhow::Result;
use chrono::{DateTime, Local};
use serde_json::json;
use std::path::PathBuf;
use vendetta_protocol::{rpc::schedules::ScheduleRuns, secrets::SilentWorker};
use vendetta_protocol_rt::{person_reads, table};
use vendetta_schedule::History;

/// The schedule a command names.
#[derive(clap::Args)]
#[group(id = "named", required = true, multiple = false)]
pub struct Id {
    /// The schedule's id, as `vendetta schedule list` shows it.
    #[arg(value_name = "ID")]
    alone: Option<String>,
    /// The same, as an option.
    #[arg(long = "id", value_name = "ID")]
    flag: Option<String>,
}

impl Id {
    fn take(self) -> String {
        self.alone.or(self.flag).unwrap_or_default()
    }
}

/// A new or changed schedule, whole.
#[derive(clap::Args)]
pub struct Named {
    #[command(flatten)]
    id: Id,
    #[command(flatten)]
    args: ScheduleArgs,
}

impl Named {
    fn take(self) -> ScheduleArgs {
        ScheduleArgs {
            id: self.id.take(),
            ..self.args
        }
    }
}

#[derive(clap::Subcommand)]
pub enum Cli {
    /// Add a schedule: --cron, --at, or --on-demand says when it runs.
    ///
    /// Cron has five numeric fields, in UTC unless --timezone names a zone, with *, lists,
    /// ranges, and /steps; names, macros, seconds, L, W, # and ? are unsupported. When both day
    /// fields are restricted, either one matching is enough.
    #[command(mut_arg("alone", |id| id.help("A new id for it, up to 256 bytes")))]
    Add(Named),
    /// Replace a schedule's settings; whether it is on, and its history, stay.
    ///
    /// Takes the same options as `add`. While its last run is uncertain, only the timing and
    /// the prompt may change until you acknowledge it (`enable --acknowledge-uncertain`).
    Update(Named),
    /// Every schedule: when it runs, when next, and how the last run went.
    List {
        /// Print JSON, as it does when no terminal reads it.
        #[arg(long)]
        json: bool,
    },
    /// The latest 1000 runs, oldest first, removed schedules' too.
    History {
        /// Only this schedule's runs.
        #[arg(value_name = "ID")]
        alone: Option<String>,
        /// The same, as an option.
        #[arg(long = "id", value_name = "ID", conflicts_with = "alone")]
        flag: Option<String>,
        /// Print JSON, as it does when no terminal reads it.
        #[arg(long)]
        json: bool,
    },
    /// Remove a schedule; its history stays.
    Remove {
        #[command(flatten)]
        id: Id,
    },
    /// Turn a schedule on again: a one-time one whose time has passed runs at once.
    ///
    /// Cron runs missed while it was paused are not made up.
    Enable {
        #[command(flatten)]
        id: Id,
        /// Confirm you checked an uncertain run's agent; future runs resume.
        #[arg(long)]
        acknowledge_uncertain: bool,
    },
    /// Pause a schedule; its settings stay.
    Disable {
        #[command(flatten)]
        id: Id,
    },
    /// Run the scheduler in the foreground (for a service manager).
    ///
    /// One runs per state folder. An overdue one-time schedule runs once; missed cron minutes
    /// are not made up.
    Run {
        #[arg(long, hide = true)]
        startup_id: Option<String>,
    },
    /// Start the scheduler, detached.
    Start,
    /// Ask the scheduler to stop.
    Stop,
    /// Whether the scheduler runs, and every schedule.
    Status {
        /// Print JSON, as it does when no terminal reads it.
        #[arg(long)]
        json: bool,
    },
    /// Run what is due this minute, once, without the scheduler.
    Tick,
    /// Run a schedule once now, even a paused one: a real run, not a dry run.
    RunNow {
        #[command(flatten)]
        id: Id,
    },
}

pub fn cli(agents: &dyn Agents, socket: Option<PathBuf>, typed: Cli) -> Result<()> {
    let person = person_reads(&std::io::stdout());
    let (command_, json) = match typed {
        Cli::Add(named) => (Command::Add(named.take()), true),
        Cli::Update(named) => (Command::Update(named.take()), true),
        Cli::List { json } => (Command::List, json || !person),
        Cli::History { alone, flag, json } => {
            (Command::History { id: alone.or(flag) }, json || !person)
        }
        Cli::Remove { id } => (Command::Remove { id: id.take() }, true),
        Cli::Enable {
            id,
            acknowledge_uncertain,
        } => (
            Command::Enable {
                id: id.take(),
                acknowledge_uncertain,
            },
            true,
        ),
        Cli::Disable { id } => (Command::Disable { id: id.take() }, true),
        Cli::Run { startup_id } => (Command::Run { startup_id }, true),
        Cli::Start => (Command::Start, true),
        Cli::Stop => (Command::Stop, true),
        Cli::Status { json } => (Command::Status, json || !person),
        Cli::Tick => (Command::Tick, true),
        Cli::RunNow { id } => (Command::RunNow { id: id.take() }, true),
    };
    // Another worker's schedule runs there, and its past runs are kept there.
    let mut silent: Vec<SilentWorker> = Vec::new();
    let asked = match &command_ {
        Command::RunNow { id } => {
            let answer = agents.ask_worker("run_schedule", json!({"id": id}))?;
            answer.map(|answer| answer["outcomes"].clone())
        }
        Command::History { id } => {
            let args = id.as_ref().map_or(json!({}), |id| json!({"id": id}));
            let answer = agents.ask_worker("schedule_history", args)?;
            let answer: Option<ScheduleRuns> = answer.map(serde_json::from_value).transpose()?;
            match answer {
                Some(answer) => {
                    silent = answer.unanswered;
                    Some(serde_json::to_value(answer.history)?)
                }
                None => None,
            }
        }
        _ => None,
    };
    // Beside the runs, so what reads them as JSON still can.
    for worker in &silent {
        eprintln!("{}", silent_text(worker));
    }
    if json {
        return match asked {
            Some(answer) => print_json(&answer),
            None => command(agents, socket, command_),
        };
    }
    let socket = absolute(&agents.resolve_socket(socket)?)?;
    // The status knows each schedule's next run and its cron in words.
    let status = || -> Result<Status> {
        Ok(serde_json::from_value(request(
            agents,
            &socket,
            Command::Status,
        )?)?)
    };
    if let Command::History { id } = &command_ {
        let id = id.clone();
        let events = match asked {
            Some(events) => events,
            None => request(agents, &socket, command_)?,
        };
        let events: Vec<History> = serde_json::from_value(events)?;
        if events.is_empty() {
            let schedules = status()?.schedules;
            println!("{}", no_runs(id.as_deref(), &schedules, silent.is_empty()));
        } else {
            print!("{}", history_text(&events));
        }
        return Ok(());
    }
    let listed = matches!(command_, Command::List);
    let status = status()?;
    if !listed || !status.running {
        println!("{}", running_text(&status));
    }
    print!("{}", list_text(&status.schedules));
    Ok(())
}

fn running_text(status: &Status) -> String {
    match &status.worker {
        Some(worker) if status.running => format!("The scheduler is running (PID {}).", worker.pid),
        _ => "The scheduler is not running, so no schedule runs; start it with `vendetta schedule start`.".into(),
    }
}

fn list_text(schedules: &[StatusRecord]) -> String {
    if schedules.is_empty() {
        return "No schedules. `vendetta schedule add --help` shows how to add one.\n".into();
    }
    let rows: Vec<Vec<String>> = schedules
        .iter()
        .map(|entry| {
            let schedule = &entry.record.schedule;
            let when = match (&schedule.at, &schedule.cron) {
                (Some(at), _) => format!("once, {}", local(at)),
                (None, Some(cron)) => {
                    let words = entry.description.clone().unwrap_or_else(|| cron.clone());
                    format!(
                        "{words} ({})",
                        schedule.timezone.as_deref().unwrap_or("UTC")
                    )
                }
                (None, None) => "on demand".into(),
            };
            vec![
                schedule.id.clone(),
                state(entry).into(),
                when,
                entry.next_run.as_deref().map_or_else(|| "-".into(), local),
                entry
                    .record
                    .last_outcome
                    .as_ref()
                    .map_or_else(|| "-".into(), last),
            ]
        })
        .collect();
    let mut text = table(&["ID", "STATE", "RUNS", "NEXT", "LAST RUN"], &rows);
    for entry in schedules
        .iter()
        .filter(|entry| entry.record.recovery_needed)
    {
        let id = &entry.record.schedule.id;
        text.push_str(&format!(
            "{id}: its last run may not have reached its agent. Check the agent, then `vendetta schedule enable {id} --acknowledge-uncertain`.\n"
        ));
    }
    text
}

fn state(entry: &StatusRecord) -> &'static str {
    let record = &entry.record;
    match &record.schedule.at {
        _ if record.recovery_needed => "held",
        Some(at) if record.last_claimed_at.as_ref() == Some(at) => "done",
        _ if record.schedule.enabled => "on",
        _ => "paused",
    }
}

fn last(outcome: &Outcome) -> String {
    format!("{} {}", outcome.status, at_ms(outcome.at_ms))
}

/// What `history` says with no run to show, of `id`'s when it names one.
/// Why no run is listed; that there is none is known only when every worker
/// answered, `whole`.
fn no_runs(id: Option<&str>, schedules: &[StatusRecord], whole: bool) -> String {
    match id {
        Some(id) if !schedules.iter().any(|entry| entry.record.schedule.id == id) => {
            format!("There is no schedule {id}; `vendetta schedule list` shows them.")
        }
        _ if !whole => "No runs are listed.".into(),
        _ => "No runs yet.".into(),
    }
}

fn silent_text(worker: &SilentWorker) -> String {
    let SilentWorker { name, why, .. } = worker;
    format!("{name} did not answer; the runs it keeps are missing. {why}")
}

fn history_text(events: &[History]) -> String {
    let rows: Vec<Vec<String>> = events
        .iter()
        .map(|event| {
            vec![
                at_ms(event.started_ms),
                event.id.clone(),
                event.status.clone(),
                // One line of it: the whole is in the JSON.
                event
                    .error
                    .as_deref()
                    .and_then(|error| error.lines().next())
                    .unwrap_or_default()
                    .to_owned(),
            ]
        })
        .collect();
    table(&["STARTED", "ID", "RESULT", "ERROR"], &rows)
}

/// An RFC 3339 time in this host's zone; as given when it is none.
fn local(at: &str) -> String {
    DateTime::parse_from_rfc3339(at).map_or_else(|_| at.to_owned(), |at| shown(at.into()))
}

fn at_ms(ms: i64) -> String {
    DateTime::from_timestamp_millis(ms).map_or_else(|| "-".into(), |at| shown(at.into()))
}

fn shown(at: DateTime<Local>) -> String {
    at.format("%Y-%m-%d %H:%M").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(clap::Parser)]
    struct Typed {
        #[command(subcommand)]
        command: Cli,
    }

    fn typed(line: &str) -> Result<Cli, clap::Error> {
        Typed::try_parse_from(line.split(' ')).map(|typed| typed.command)
    }

    #[test]
    fn a_schedule_is_named_alone_or_by_its_flag() {
        for line in ["schedule remove review", "schedule remove --id review"] {
            let Ok(Cli::Remove { id }) = typed(line) else {
                panic!("{line}")
            };
            assert_eq!(id.take(), "review");
        }
        for line in [
            "schedule add review --on-demand --prompt p",
            "schedule update --id review --on-demand --prompt p",
        ] {
            let Ok(Cli::Add(named) | Cli::Update(named)) = typed(line) else {
                panic!("{line}")
            };
            assert_eq!(named.take().id, "review");
        }
        assert!(typed("schedule remove").is_err());
        assert!(typed("schedule remove a --id b").is_err());
        assert!(typed("schedule history").is_ok());
        assert!(typed("schedule add review --prompt p").is_err(), "no time");
    }

    #[test]
    fn a_person_reads_when_each_schedule_runs() {
        assert!(list_text(&[]).starts_with("No schedules."));
        let entry: StatusRecord = serde_json::from_value(serde_json::json!({
            "schedule": {"id": "review", "cron": "0 9 * * *", "enabled": true, "provider": "claude",
                "session_id": null, "session_file": null, "cwd": "/w", "tmux_session": "w", "prompt": "p"},
            "created_minute": 0, "last_claimed_minute": null, "recovery_needed": true,
            "last_outcome": {"at_ms": 0, "occurrence": "minute:0", "status": "uncertain"},
            "next_run": null, "description": "Every day at 09:00"
        }))
        .unwrap();
        let schedules = [entry];
        assert_eq!(no_runs(None, &schedules, true), "No runs yet.");
        assert_eq!(no_runs(Some("review"), &schedules, true), "No runs yet.");
        assert!(
            no_runs(Some("reviwe"), &schedules, true).starts_with("There is no schedule reviwe;")
        );
        // A worker that did not answer may keep some.
        assert_eq!(no_runs(None, &schedules, false), "No runs are listed.");
        let silent = SilentWorker {
            id: "w2".into(),
            name: "mini".into(),
            why: "Not linked to the coordinator now".into(),
            asked: false,
        };
        assert_eq!(
            silent_text(&silent),
            "mini did not answer; the runs it keeps are missing. Not linked to the coordinator now"
        );
        let text = list_text(&schedules);
        assert!(text.starts_with("ID      STATE  RUNS"), "{text}");
        assert!(
            text.contains("review  held   Every day at 09:00 (UTC)  -"),
            "{text}"
        );
        assert!(
            text.contains("enable review --acknowledge-uncertain"),
            "{text}"
        );
    }
}
