//! A sandbox's own schedules: added
//! inside, as its agents add them, to its own scheduler, which runs beside
//! its worker:
//!
//! - one a moment out reaches its agent;
//! - a one-time one whose time passes while the sandbox is stopped reaches
//!   its conversation once when the sandbox is made again, its run claimed
//!   for the time it was due.
//!
//! A run on the host, whose listing holds the sandbox's agent, gets past
//! finding its agent rather than failing on the sandbox agent's handle.
//! (A transcript named under sandboxes' folder before their rename is
//! `vendetta_harness::renamed`'s, tested there.)

use super::sandbox::{Host, PREFIX};
use super::wait;
use serde_json::{Value, json};
use vendetta_people::people::sandboxes::cli::{Command, Of};

const NAME: &str = "sched";

/// `seconds` from now, as `schedule add --at` takes it.
fn at(seconds: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::seconds(seconds))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// Runs `vendetta ARGS` in the sandbox, as its agents do.
fn inside(host: &Host, args: &[&str]) {
    let mut command = vec!["vendetta".to_owned()];
    command.extend(args.iter().map(|arg| (*arg).to_owned()));
    let ran = host
        .boxes
        .vendetta(Some(&format!("{PREFIX}{NAME}")), &command)
        .unwrap();
    assert!(ran.success(), "{args:?}: {}", ran.stderr);
}

/// What every fixture agent in the sandbox was given.
fn typed(host: &Host) -> String {
    let dir = host.home(NAME).join(".local/state/world");
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("input-"))
        .map(|entry| std::fs::read_to_string(entry.path()).unwrap_or_default())
        .collect()
}

fn history(host: &Host, id: &str) -> Vec<Value> {
    host.inside(NAME)
        .call("schedule_history", json!({"id": id}))
        .map(|history| history["history"].as_array().cloned().unwrap_or_default())
        .unwrap_or_default()
}

#[test]
fn a_sandboxs_schedules_reach_its_agent_and_a_missed_one_runs_once_it_is_back() {
    let host = Host::start("host", &[NAME], "");
    host.create(NAME);
    host.worker
        .call(
            "create_agent",
            json!({"project": NAME, "provider": "fixture", "cwd": host.repos[NAME]}),
        )
        .unwrap();
    let mut session = String::new();
    wait("the sandbox agent idle", || {
        let agents = host.agents(NAME);
        let idle = agents
            .iter()
            .find(|agent| agent["state"] == "idle" && agent["session_id"] != "");
        if let Some(agent) = idle {
            session = agent["session_id"].as_str().unwrap().to_owned();
        }
        idle.is_some()
    });
    let clone = host
        .inside(NAME)
        .run(|| vendetta_instance::var("VENDETTA_PROJECT_DIR").unwrap());

    // The host's listing holds the sandbox's agent, whose handle only the
    // sandbox route resolves: a host run finds its own agents past it.
    host.worker
        .call(
            "create_schedule",
            json!({"id": "host-run", "on_demand": true, "provider": "fixture",
                   "session_id": "00000000-0000-4000-8000-000000000391",
                   "prompt": "HOST RUN", "cwd": host.worker.dir, "tmux_session": NAME}),
        )
        .unwrap();
    host.worker
        .run(|| {
            vendetta_scheduler::command(
                &vendetta_projects::scheduling::Worker,
                Some(host.worker.dir.join("no-tmux")),
                vendetta_scheduler::Command::RunNow {
                    id: "host-run".into(),
                },
            )
        })
        .unwrap();
    let ran = host
        .worker
        .call("schedule_history", json!({"id": "host-run"}))
        .unwrap();
    let entry = &ran["history"][0];
    let error = entry["error"].as_str().unwrap_or_default();
    // No such conversation on the host: the run fails, past discovery.
    assert!(
        !error.is_empty() && !error.contains("Unknown agent handle"),
        "{ran}"
    );

    let add = |id: &str, when: &str, extra: &[&str]| {
        let prompt = format!("RUN {id}");
        let mut args = vec![
            "schedule",
            "add",
            "--id",
            id,
            "--at",
            when,
            "--provider",
            "fixture",
            "--session-id",
            &session,
            "--cwd",
            &clone,
            "--tmux-session",
            NAME,
            "--prompt",
            &prompt,
        ];
        args.extend(extra);
        inside(&host, &args);
    };
    add("soon", &at(1), &[]);
    wait("the soon schedule typed in its agent", || {
        typed(&host).contains("RUN soon")
    });
    wait("its run recorded", || {
        history(&host, "soon")
            .iter()
            .any(|run| run["status"] == "succeeded")
    });

    let due = at(2);
    add("missed", &due, &[]);
    host.sandbox(Command::Stop {
        name: NAME.into(),
        of: Of::default(),
    })
    .unwrap();
    let passed = chrono::DateTime::parse_from_rfc3339(&due).unwrap() + chrono::Duration::seconds(1);
    while chrono::Utc::now() < passed {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(!typed(&host).contains("RUN missed"), "it ran while stopped");
    host.sandbox(Command::Recreate {
        name: NAME.into(),
        stop: false,
        of: Of::default(),
    })
    .unwrap();
    wait("the missed schedule once the sandbox is back", || {
        history(&host, "missed")
            .iter()
            .any(|run| run["status"] == "succeeded")
    });
    assert!(typed(&host).contains("RUN missed"));
    let runs = history(&host, "missed");
    assert_eq!(runs.len(), 1, "{runs:?}");
    let listed = host.inside(NAME).call("list_schedules", json!({})).unwrap();
    let record = listed["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["schedule"]["id"] == "missed")
        .cloned()
        .unwrap();
    assert_eq!(record["last_claimed_at"], due.as_str(), "{record}");
}
