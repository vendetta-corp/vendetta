//! `vendetta sandbox update-all` moves a running sandbox onto the host's image
//! only at rest:
//!
//! - one whose image speaks a newer link protocol than the host, as after the
//!   host went back to an older build, is linked and waited for while an agent
//!   works, then made again on the host's image, its conversation resumed;
//! - one whose link is down is not taken for idle: it is waited for, and after
//!   a while without its link updated all the same, its conversations resumed
//!   from the host's copy of its history;
//! - one paused or removed while it is waited for is left alone, and stops the
//!   update of no other.

use super::sandbox::{Host, PREFIX};
use super::wait;
use serde_json::{Value, json};
use std::sync::Arc;
use vendetta_people::people::sandboxes::cli::Command;

const NAME: &str = "box";
const PROTOCOL: &str = "VENDETTA_TEST_WORLD_LINK_PROTOCOL";

/// A host with sandboxes `names`, whose update looks once at a busy one and
/// leaves it.
fn start(names: &[&str], vars: &[(&str, &str)]) -> Host {
    let mut all = vec![
        ("VENDETTA_TEST_LINK_REFRESH_MS", "300"),
        ("VENDETTA_TEST_SANDBOX_BUSY_MS", "20"),
        ("VENDETTA_TEST_SANDBOX_BUSY_WAIT_MS", "0"),
    ];
    all.extend(vars);
    let host = Host::start_with("host", names, "", &all);
    for name in names {
        host.create(name);
    }
    host
}

fn update(host: &Host) {
    host.sandbox(Command::UpdateAll {
        wait: false,
        run: true,
    })
    .unwrap();
}

/// An agent started in sandbox `name`, once it is idle.
fn agent(host: &Host, name: &str) -> Value {
    host.worker
        .call(
            "create_agent",
            json!({"project": name, "provider": "fixture", "cwd": host.repos[name]}),
        )
        .unwrap();
    listed(host, name, "idle")
}

/// Sandbox `name`'s one agent, once the host lists it in `state`.
fn listed(host: &Host, name: &str, state: &str) -> Value {
    let mut found = Value::Null;
    wait(&format!("the sandbox agent {state}"), || {
        found = host
            .agents(name)
            .into_iter()
            .find(|agent| agent["state"] == state && agent["session_id"] != "")
            .unwrap_or(Value::Null);
        !found.is_null()
    });
    found
}

fn working() -> Value {
    json!({"state": "running", "detail": "Working"})
}

fn sandbox(host: &Host) -> Value {
    host.worker.call("list_sandboxes", json!({})).unwrap()["sandboxes"][0].clone()
}

/// The sandbox runs `image` in a new container, `before`'s conversation in a
/// new process.
fn moved(host: &Host, image: &str, before: &Value) {
    wait("its conversation resumed on a new process", || {
        host.agents(NAME).iter().any(|agent| {
            agent["session_id"] == before["session_id"]
                && agent["process_key"] != before["process_key"]
        })
    });
    let sandbox = sandbox(host);
    assert_eq!(sandbox["name"], NAME);
    assert_eq!(sandbox["image"], image, "{sandbox}");
    assert_eq!(sandbox["image_current"], true, "{sandbox}");
}

#[test]
fn a_sandbox_of_a_newer_link_protocol_is_updated_once_its_agent_rests() {
    let host = start(&[NAME], &[(PROTOCOL, "5")]);
    let idle = agent(&host, NAME);
    let inside = host.inside(NAME);
    let reporting = inside.agent_at(idle["sandbox"]["pid"].as_u64().unwrap() as u32);
    inside.status(&reporting, working());
    listed(&host, NAME, "running");
    // The host's own image, which speaks what the host does.
    host.worker.instance.remove_var(PROTOCOL);
    let image = host.rebuild_image();

    update(&host);
    assert!(
        Arc::ptr_eq(&inside, &host.inside(NAME)),
        "made again in the middle of a turn"
    );
    assert_eq!(
        listed(&host, NAME, "running")["process_key"],
        idle["process_key"]
    );

    inside.status(&reporting, json!({"state": "idle"}));
    listed(&host, NAME, "idle");
    update(&host);
    moved(&host, &image, &idle);
}

#[test]
fn a_sandbox_whose_link_is_down_is_waited_for_then_updated_all_the_same() {
    let host = start(&[NAME], &[]);
    let idle = agent(&host, NAME);
    let inside = host.inside(NAME);
    wait("the host's copy of its history", || {
        let history = host.worker.call("list_history", json!({})).unwrap();
        history["entries"].as_array().is_some_and(|entries| {
            entries
                .iter()
                .filter(|entry| entry["conversation_key"] == idle["conversation_key"])
                .any(|entry| {
                    entry["session_file"]
                        .as_str()
                        .is_some_and(|file| !file.is_empty())
                })
        })
    });
    // A link this host refuses never comes back.
    inside.instance.set_var(PROTOCOL, "3");
    host.boxes.end_reporters(&format!("{PREFIX}{NAME}"));
    wait("its link refused", || {
        sandbox(&host)["error"]
            .as_str()
            .is_some_and(|error| error.contains("protocol mismatch"))
    });
    let image = host.rebuild_image();

    update(&host);
    assert!(
        Arc::ptr_eq(&inside, &host.inside(NAME)),
        "taken for idle while it could not be asked"
    );

    host.worker
        .instance
        .set_var("VENDETTA_TEST_SANDBOX_SILENT_WAIT_MS", "0");
    update(&host);
    moved(&host, &image, &idle);
}

#[test]
fn a_sandbox_paused_or_removed_while_it_is_waited_for_is_left_and_the_others_updated() {
    let host = start(
        &[NAME, "gone", "paused"],
        &[("VENDETTA_TEST_SANDBOX_SILENT_WAIT_MS", "0")],
    );
    let idle = agent(&host, NAME);
    for name in ["gone", "paused"] {
        let agent = agent(&host, name);
        let inside = host.inside(name);
        let reporting = inside.agent_at(agent["sandbox"]["pid"].as_u64().unwrap() as u32);
        inside.status(&reporting, working());
        listed(&host, name, "running");
    }
    let paused = host.inside("paused");
    let image = host.rebuild_image();
    host.worker
        .instance
        .set_var("VENDETTA_TEST_SANDBOX_BUSY_WAIT_MS", "60000");
    std::thread::scope(|scope| {
        let updating = scope.spawn(|| update(&host));
        // Once the idle one is moved, the two busy ones are waited for.
        moved(&host, &image, &idle);
        assert!(!updating.is_finished());
        host.boxes.pause(&format!("{PREFIX}paused"), true);
        host.sandbox(Command::Remove {
            name: "gone".into(),
            purge: false,
            force: false,
        })
        .unwrap();
        // It ends, and as no failure.
        updating.join().unwrap();
    });
    assert!(Arc::ptr_eq(&paused, &host.inside("paused")));
    host.boxes.pause(&format!("{PREFIX}paused"), false);
}
