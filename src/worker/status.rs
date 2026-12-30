//! `vendetta status`: this host at a glance, and the command that fixes each thing
//! wrong. It reads the config itself, so a broken one is among what it says.

use crate::plugins::switch;
use anyhow::Result;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
use vendetta_base::config::Config;
use vendetta_base::worker_state::{Paths, WorkerState};
use vendetta_protocol::rpc::coordinator::{CoordinatorStatusReply, LinkState};
use vendetta_protocol::rpc::harnesses::{HarnessList, ListHarnesses, UnfoundProgram};
use vendetta_protocol_rt::programs::RESTART_WORKER;

/// How long the worker may take to answer.
const ANSWERS: Duration = Duration::from_secs(5);

/// One line of it: what it is about, how it stands, and what to run when that is wrong.
struct Line {
    about: &'static str,
    says: String,
    fix: Option<String>,
}

impl Line {
    fn good(about: &'static str, says: impl Into<String>) -> Self {
        Self {
            about,
            says: says.into(),
            fix: None,
        }
    }

    fn wrong(about: &'static str, says: impl Into<String>, fix: impl Into<String>) -> Self {
        Self {
            about,
            says: says.into(),
            fix: Some(fix.into()),
        }
    }
}

pub(crate) fn command(config: Option<PathBuf>, as_json: bool) -> Result<()> {
    let path = config.unwrap_or_else(vendetta_base::config::default_path);
    let lines = lines(&path);
    let wrong = lines.iter().any(|line| line.fix.is_some());
    if as_json {
        let list: Vec<Value> = lines
            .iter()
            .map(|line| json!({"about": line.about, "says": line.says, "fix": line.fix}))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({"ok": !wrong, "lines": list}))?
        );
    } else {
        for line in &lines {
            let mark = if line.fix.is_some() { "!" } else { " " };
            println!("{mark} {:12} {}", line.about, line.says);
            if let Some(fix) = &line.fix {
                println!("  {:12} → {fix}", "");
            }
        }
    }
    if wrong {
        std::process::exit(1);
    }
    Ok(())
}

/// Whether a worker runs here, as its lock and state file say.
enum Running {
    No,
    Starting,
    Yes(WorkerState),
    /// Neither can be read, as from an agent that may not write there.
    Unread(String),
}

fn running() -> Running {
    let read = Paths::new().and_then(|paths| {
        if paths.lock("worker.lock")?.is_some() {
            return Ok(Running::No);
        }
        let state = paths.load::<WorkerState>("status.json").ok().flatten();
        Ok(match state.filter(|state| state.ready) {
            Some(state) => Running::Yes(state),
            None => Running::Starting,
        })
    });
    read.unwrap_or_else(|error| Running::Unread(why(&error)))
}

fn lines(path: &Path) -> Vec<Line> {
    let running = running();
    let link = link();
    let runs = !matches!(running, Running::No | Running::Unread(_)) || link.is_some();
    let coordinator_toml = vendetta_base::settings::coordinator_file::config_path();
    let coordinator_only = !runs && coordinator_toml.exists() && !path.exists();
    let mut lines = Vec::new();
    if !coordinator_only {
        lines.push(worker(&running, link.is_some()));
    }
    let mut joined = false;
    if !coordinator_only {
        let (config, loads) = config(path);
        lines.push(config);
        if let Some(loads) = loads {
            joined = loads.coordinator.is_some();
            lines.extend(plugins(path, &loads, runs));
        }
    }
    lines.extend(link.and_then(|link| linked(&link, joined)));
    if coordinator_toml.exists() {
        lines.push(coordinator(&coordinator_toml, coordinator_only));
    }
    lines
}

/// The worker, and whether it `answers`.
fn worker(running: &Running, answers: bool) -> Line {
    let state = match running {
        Running::Yes(state) => state,
        Running::Starting => return Line::good("Worker", "starting"),
        Running::Unread(_) if answers => return Line::good("Worker", "running"),
        Running::Unread(error) => {
            return Line::wrong(
                "Worker",
                format!("not known: {error}"),
                "vendetta status, at your own terminal",
            );
        }
        Running::No => {
            return Line::wrong(
                "Worker",
                "not running: no alerts, apps, or schedules",
                // One started beside its unit would keep the unit from running.
                match switch::service("is-enabled") {
                    true => RESTART_WORKER,
                    false => "vendetta notify start",
                },
            );
        }
    };
    if !answers {
        return Line::wrong("Worker", "running, but it does not answer", restart());
    }
    // A person's worker is the admin's to restart.
    let replaced = !vendetta_base::settings::person::is_person()
        && vendetta_base::files::replaced_binary(state.pid).is_some();
    if replaced {
        return Line::wrong(
            "Worker",
            "running an older Vendetta than the one installed",
            restart(),
        );
    }
    let since = vendetta_protocol::now_ms_i64() - state.started_ms;
    Line::good("Worker", format!("running for {}", span(since)))
}

/// What restarts the worker running here.
fn restart() -> &'static str {
    match switch::service("is-active") {
        true => RESTART_WORKER,
        false => "vendetta notify stop && vendetta notify start",
    }
}

/// `error` with its causes, on one line.
fn why(error: &anyhow::Error) -> String {
    // The chooser's own says its causes on lines below.
    let text = format!("{error:#}").replace("\n\nCaused by:\n", ": ");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// How the config stands, and the config itself when it loads.
fn config(path: &Path) -> (Line, Option<Config>) {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (
                Line::good("Config", format!("none at {}: defaults", path.display())),
                Some(Config::default()),
            );
        }
        Err(error) => {
            return (
                Line::wrong(
                    "Config",
                    format!("not read: {error}"),
                    format!("make it yours to read: ls -l {}", path.display()),
                ),
                None,
            );
        }
    };
    let wrong = |says: String| Line::wrong("Config", says, "vendetta config edit");
    let config = match vendetta_base::config::layered_with_unknown(path, &text) {
        Ok((_, config, _)) => config,
        Err(error) => return (wrong(format!("not applied: {}", why(&error))), None),
    };
    let broken = crate::worker::config_check::broken(path).unwrap_or_default();
    let line = match broken.first() {
        Some(problem) => wrong(problem.clone()),
        None => match crate::worker::config_reload::check_tui(path) {
            Err(error) => wrong(format!("the chooser does not read it: {}", why(&error))),
            Ok(()) => Line::good("Config", path.display().to_string()),
        },
    };
    (line, Some(config))
}

fn plugins(path: &Path, config: &Config, worker: bool) -> Vec<Line> {
    let Ok(rows) = switch::rows(path) else {
        return Vec::new();
    };
    let on: Vec<_> = rows.iter().filter(|row| row.on).collect();
    let mut lines = vec![Line::good(
        "Plugins",
        format!("{} on: `vendetta plugin list`", on.len()),
    )];
    for row in &on {
        if !row.installed {
            lines.push(Line::wrong(
                "Plugin",
                format!("{} is on, but not installed", row.name),
                format!("vendetta plugin install {}", row.name),
            ));
        } else if worker && row.state == "does not start" {
            lines.push(Line::wrong(
                "Plugin",
                format!("{} does not start", row.name),
                format!("see {}", switch::log()),
            ));
        }
    }
    let on: Vec<&str> = on
        .iter()
        .filter_map(|row| row.name.strip_prefix("harness-"))
        .collect();
    let known = if worker { harnesses() } else { None };
    lines.extend(agents(&on, config, known.as_ref()));
    lines
}

/// The agents among the harnesses `on`, and each the worker cannot start, by its word
/// `known`; none when it did not say, and this shell's `PATH` stands in for the worker's.
fn agents(on: &[&str], config: &Config, known: Option<&HarnessList>) -> Vec<Line> {
    let here = |program: &str| vendetta_protocol_rt::programs::on_path(program).ok();
    let wrong = |agent: &str| {
        let known = known?;
        if let Some(UnfoundProgram { id, program }) =
            known.unfound.iter().find(|lacks| lacks.id == *agent)
        {
            let key = format!("[harnesses.{id}] command");
            let fix = match here(program) {
                Some(path) => format!("set {key} to its full path, {}", path.display()),
                None => format!("install it, or set {key} to its full path"),
            };
            let says = vendetta_agents::agents::harnesses::lacks(id.as_str(), program);
            return Some(Line::wrong("Agents", says, fix));
        }
        known.undeclared.iter().any(|id| *id == *agent).then(|| {
            Line::wrong(
                "Agents",
                format!("{agent}'s plugin harness-{agent} has not declared it yet"),
                format!(
                    "wait a minute; if it stays so, see {}, or restart the worker: {}",
                    switch::log(),
                    restart()
                ),
            )
        })
    };
    let mut lines: Vec<Line> = on.iter().filter_map(|agent| wrong(agent)).collect();
    // One with a table of its own is on whether or not its program is here.
    let agents: Vec<&str> = on
        .iter()
        .copied()
        .filter(|agent| match known {
            Some(_) => wrong(agent).is_none(),
            None => {
                let program = config.harnesses.configured_program(agent).unwrap_or(agent);
                here(program).is_some()
            }
        })
        .collect();
    if agents.is_empty() && !lines.is_empty() {
        return lines;
    }
    // Off for want of its own program on `PATH`, though the config names another.
    let pointed = config
        .harnesses
        .commands()
        .into_iter()
        .find(|(_, command)| {
            let program = command.first();
            program.is_some_and(|program| here(program).is_some())
        });
    lines.push(if !agents.is_empty() {
        Line::good("Agents", agents.join(", "))
    } else if let Some((agent, _)) = pointed {
        Line::wrong(
            "Agents",
            format!("{agent} has a command in config.toml, but its plugin is off"),
            format!("vendetta plugin enable harness-{agent}"),
        )
    } else {
        Line::wrong(
            "Agents",
            "no agent program (claude, codex, opencode, …) on your PATH",
            "install one, then run `vendetta install claude` (or its name)",
        )
    });
    lines
}

/// The harnesses as the worker knows them; none when it does not answer.
fn harnesses() -> Option<HarnessList> {
    let socket = vendetta_protocol_rt::socket_path().ok()?;
    let worker = vendetta_protocol_rt::Client::connect(&socket, "status").ok()?;
    worker
        .request_timeout(&ListHarnesses::default(), ANSWERS)
        .ok()
}

/// The worker's word on its coordinator; none when it does not answer.
fn link() -> Option<CoordinatorStatusReply> {
    let socket = vendetta_protocol_rt::socket_path().ok()?;
    let worker = vendetta_protocol_rt::Client::connect(&socket, "status").ok()?;
    let said = worker.call_timeout("coordinator_status", json!({}), ANSWERS);
    serde_json::from_value(said.ok()?).ok()
}

/// This worker's link to its coordinator; `joined` says the config names one.
fn linked(status: &CoordinatorStatusReply, joined: bool) -> Option<Line> {
    let url = status.url.as_deref().unwrap_or_default();
    match status.state {
        LinkState::Off if joined => Some(Line::wrong(
            "Coordinator",
            "named in the config, but this worker has not joined it",
            "vendetta coordinator leave, then join it with a new code (`vendetta coordinator invite` there)",
        )),
        LinkState::Off => None,
        LinkState::Linked => Some(Line::good("Coordinator", format!("linked to {url}"))),
        LinkState::Linking => Some(Line::good("Coordinator", format!("linking to {url}"))),
        LinkState::Unreachable => Some(Line::wrong(
            "Coordinator",
            format!("{url} does not answer; this worker works on without it"),
            "vendetta coordinator status",
        )),
    }
}

/// The coordinator set up on this host by the file at `path`; `alone` when no worker runs
/// beside it. One no longer used leaves its file.
fn coordinator(path: &Path, alone: bool) -> Line {
    if let Err(error) = vendetta_base::settings::coordinator_file::Config::load(path) {
        return Line::wrong(
            "Coordinator",
            format!("coordinator.toml is not applied: {}", why(&error)),
            format!("edit {}", path.display()),
        );
    }
    let runs = vendetta_coordinator::coordinator::enroll::client().is_ok();
    match (runs, alone) {
        (true, _) => Line::good(
            "Coordinator",
            "runs on this host: `vendetta coordinator workers` lists the fleet",
        ),
        (false, false) => Line::good("Coordinator", "set up on this host, not running"),
        (false, true) => Line::wrong(
            "Coordinator",
            "set up on this host, but not running",
            if cfg!(target_os = "macos") {
                "vendetta coordinator run"
            } else {
                "systemctl --user enable --now vendetta-coordinator, or vendetta coordinator run"
            },
        ),
    }
}

/// A span in its largest whole unit.
fn span(ms: i64) -> String {
    let minutes = ms.max(0) / 60_000;
    match minutes {
        0 => "less than a minute".to_owned(),
        1..60 => format!("{minutes} min"),
        60..2880 => format!("{} h", minutes / 60),
        _ => format!("{} days", minutes / 1440),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_that_does_not_load_is_said_with_what_fixes_it() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        let at = |text: &str| {
            std::fs::write(&path, text).unwrap();
            config(&path)
        };
        let (line, loads) = at("icons = \"auto\"\n");
        assert!(loads.is_some() && line.fix.is_none());
        let (line, loads) = at("[env]\nAPI_KEY = sk-hunter2\n");
        assert!(loads.is_none() && line.fix.is_some());
        assert!(line.says.contains("line 2"), "{}", line.says);
        assert!(!line.says.contains("hunter2"), "{}", line.says);
        let (line, loads) = at("[plugins.telegram]\ntokn = 1\n");
        assert!(loads.is_some() && line.fix.is_some());
        assert!(line.says.contains("plugins.telegram.tokn"), "{}", line.says);
        // There, but not a file this user can read as text.
        let (line, loads) = config(temp.path());
        assert!(loads.is_none() && line.says.starts_with("not read"));
    }

    #[test]
    fn a_harness_whose_program_the_worker_lacks_is_said_with_its_key() {
        let lacks = |id: &str, program: &str| UnfoundProgram {
            id: vendetta_protocol::ProviderId::new(id).unwrap(),
            program: program.into(),
        };
        let config = Config::default();
        // `sh` is on this shell's PATH, not on the worker's; agy is off here.
        let known = HarnessList {
            unfound: vec![
                lacks("codex", "sh"),
                lacks("omp", "/no/omp"),
                lacks("agy", "agy"),
            ],
            undeclared: vec![vendetta_protocol::ProviderId::new("opencode").unwrap()],
            ..HarnessList::default()
        };
        let on = ["claude", "codex", "omp", "opencode"];
        let lines = agents(&on, &config, Some(&known));
        let [codex, omp, opencode, found] = &lines[..] else {
            panic!("{} lines", lines.len());
        };
        assert_eq!(codex.says, "codex's program sh is not on the worker's PATH");
        let fix = codex.fix.as_deref().unwrap();
        assert!(
            fix.starts_with("set [harnesses.codex] command to its full path, /"),
            "{fix}"
        );
        assert_eq!(omp.says, "omp's program /no/omp is not an executable file");
        assert!(
            omp.fix
                .as_deref()
                .unwrap()
                .contains("[harnesses.omp] command")
        );
        assert!(
            opencode
                .says
                .ends_with("harness-opencode has not declared it yet")
        );
        assert!(opencode.fix.is_some());
        assert!(found.says == "claude" && found.fix.is_none());
    }

    #[test]
    fn a_worker_that_never_joined_the_coordinator_it_names_is_wrong() {
        let off = CoordinatorStatusReply::default();
        assert!(linked(&off, false).is_none());
        assert!(linked(&off, true).is_some_and(|line| line.fix.is_some()));
    }
}
