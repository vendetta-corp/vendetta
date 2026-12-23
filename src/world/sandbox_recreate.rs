//! `vendetta sandbox recreate --stop` resumes what was running: a host's
//! sandbox runs four fixture agents, three with a transcript; the owner
//! closes one, and the fourth has had no turn. Recreating the running
//! sandbox brings back exactly the two that were running with a
//! conversation, each on its own conversation, never the closed one or the
//! fourth (`Restore::of`'s tests name it as not restored). A running
//! sandbox that does not answer is restored from the host's copy of its
//! history.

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

/// A running sandbox that does not answer is still restored when it is
/// recreated: its agents are read from the host's copy of its history.
#[test]
fn recreate_stop_resumes_a_running_sandbox_that_does_not_answer() {
    let host = Host::start_with(
        "host",
        &["again"],
        "",
        &[("VENDETTA_TEST_SANDBOX_NAMED_CALL_MS", "300")],
    );
    host.create("again");
    create_agent(&host);
    wait("the sandbox agent idle", || {
        sessions(&host, &["idle"]).len() == 1
    });
    let before = host.agents("again")[0].clone();
    host.boxes
        .freeze(&format!("{}again", super::sandbox::PREFIX), true);

    host.sandbox(Command::Recreate {
        name: "again".into(),
        stop: true,
        person: None,
    })
    .unwrap();
    wait("its conversation resumed on a new process", || {
        let live = host.agents("again");
        live.len() == 1
            && live[0]["session_id"] == before["session_id"]
            && live[0]["process_key"] != before["process_key"]
    });
}

/// One cut after the old container went, before the new one was made; not while another
/// recreate is between the two.
#[test]
fn recreate_makes_the_container_that_a_cut_one_left_out() {
    let host = Host::start("host", &["again"], "");
    host.create("again");
    host.sandbox(Command::Remove {
        name: "again".into(),
        purge: false,
        force: false,
    })
    .unwrap();
    let recreate = || {
        host.sandbox(Command::Recreate {
            name: "again".into(),
            stop: false,
            person: None,
        })
    };
    let mark = host.worker.run(|| {
        vendetta_protocol_rt::state_directory()
            .join("sandboxes/again")
            .join(".updating")
    });
    // As this process, which runs, would write it.
    let pid = std::process::id();
    let start = vendetta_protocol_rt::process::process_start(pid);
    std::fs::write(&mark, format!("{pid} {start}\n")).unwrap();
    let refused = recreate().unwrap_err().to_string();
    assert!(refused.contains("being recreated already"), "{refused}");
    std::fs::remove_file(&mark).unwrap();
    recreate().unwrap();
    assert!(!mark.exists());
    host.wait_state("again", "running");
    create_agent(&host);
    wait("an agent in it idle", || {
        sessions(&host, &["idle"]).len() == 1
    });
}
