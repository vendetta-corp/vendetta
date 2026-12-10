//! `vendetta sandbox recreate --stop` resumes what was running: a host's
//! sandbox runs four fixture agents, three with a transcript; the owner
//! closes one, and the fourth has had no turn. Recreating the running
//! sandbox brings back exactly the two that were running with a
//! conversation, each on its own conversation, never the closed one or the
//! fourth (`Restore::of`'s tests name it as not restored).

use super::sandbox::Host;
use super::wait;
use serde_json::{Value, json};
use vendetta_people::people::sandboxes::cli::Command;

/// The sandbox's agents the host lists with a conversation, by session.
fn sessions(host: &Host, states: &[&str]) -> Vec<String> {
    let mut sessions: Vec<String> = host
        .agents("again")
        .iter()
        .filter(|agent| agent["session_id"] != "")
        .filter(|agent| {
            states.is_empty() || states.contains(&agent["state"].as_str().unwrap_or(""))
        })
        .map(|agent| agent["session_id"].as_str().unwrap().to_owned())
        .collect();
    sessions.sort();
    sessions
}

fn create_agent(host: &Host) -> Value {
    host.worker
        .call(
            "create_agent",
            json!({"project": "again", "provider": "fixture", "cwd": host.repos["again"]}),
        )
        .unwrap()
}

#[test]
fn recreate_stop_resumes_exactly_the_conversations_that_were_running() {
    let host = Host::start("host", &["again"], "");
    host.create("again");
    for _ in 0..3 {
        create_agent(&host);
    }
    wait("three sandbox agents idle", || {
        sessions(&host, &["idle"]).len() == 3
    });
    let agents: Vec<Value> = host
        .agents("again")
        .into_iter()
        .filter(|agent| agent["session_id"] != "")
        .collect();
    let closed = &agents[0];
    host.worker
        .call("close_agent", json!({"id": closed["id"]}))
        .unwrap();
    let mut kept: Vec<String> = agents[1..]
        .iter()
        .map(|agent| agent["session_id"].as_str().unwrap().to_owned())
        .collect();
    kept.sort();
    wait("the closed agent to exit", || sessions(&host, &[]) == kept);
    // One more, running but with no turn yet: no transcript to resume.
    let untranscribed = host
        .inside("again")
        .dir
        .join("home/.local/state/world/untranscribed");
    std::fs::write(&untranscribed, "").unwrap();
    create_agent(&host);
    wait("the agent with no turn idle", || {
        sessions(&host, &["idle"]).len() == 3
    });
    std::fs::remove_file(&untranscribed).unwrap();

    host.sandbox(Command::Recreate {
        name: "again".into(),
        stop: true,
        person: None,
    })
    .unwrap();
    wait("the two running conversations resumed", || {
        sessions(&host, &["idle", "input"]) == kept
    });
    let live = host.agents("again");
    assert_eq!(live.len(), 2, "{live:?}");
    let before: Vec<&Value> = agents.iter().map(|agent| &agent["process_key"]).collect();
    assert!(
        live.iter()
            .all(|agent| !before.contains(&&agent["process_key"])),
        "{live:?}"
    );
}
