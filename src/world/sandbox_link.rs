//! A sandbox's link when its reporter or container misbehaves:
//!
//! - a frozen reporter never slows the host's listings, and its link is
//!   replaced;
//! - a paused sandbox refuses calls about its agents up front with
//!   `sandbox_unreachable`, and the caller's connection stays;
//! - a reporter that ends is restarted, and only the new one runs;
//! - a prompt cut off on its way is uncertain, and asked again runs once.

use super::sandbox::{Host, PREFIX};
use super::wait;
use serde_json::{Value, json};

const NAME: &str = "demo";

fn state(host: &Host) -> Value {
    host.worker.call("list_sandboxes", json!({})).unwrap()["sandboxes"][0].clone()
}

#[test]
fn a_frozen_paused_or_ended_reporter_never_stalls_the_host_and_its_link_comes_back() {
    let host = Host::start_with(
        "host",
        &[NAME],
        "",
        &[
            ("VENDETTA_TEST_LINK_REFRESH_MS", "200"),
            ("VENDETTA_TEST_LINK_SILENCE_MS", "1000"),
        ],
    );
    host.create(NAME);
    let container = format!("{PREFIX}{NAME}");
    host.worker
        .call(
            "create_agent",
            json!({"project": NAME, "provider": "fixture", "cwd": host.repos[NAME]}),
        )
        .unwrap();
    let mut agent = Value::Null;
    wait("the sandbox agent idle", || {
        agent = host
            .agents(NAME)
            .into_iter()
            .find(|agent| agent["state"] == "idle")
            .unwrap_or(Value::Null);
        !agent.is_null()
    });

    // A frozen reporter never slows the host's listings; the link is replaced.
    host.boxes.freeze(&container, true);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let started = std::time::Instant::now();
        host.worker.call("list_agents", json!({})).unwrap();
        host.worker.call("list_history", json!({})).unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "a frozen sandbox slowed the host's listings"
        );
        let (running, frozen) = host.boxes.reporter_count(&container);
        if running > frozen && state(&host)["state"] == "running" {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the frozen link was never replaced"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    host.boxes.freeze(&container, false);

    // A paused sandbox refuses its agents' calls up front.
    host.boxes.pause(&container, true);
    wait("the sandbox to read paused", || {
        state(&host)["error"]
            .as_str()
            .is_some_and(|error| error.contains("paused"))
    });
    let owner = host.worker.owner();
    for (method, params, as_owner) in [
        (
            "focus_sandbox_agent",
            json!({"process_key": agent["process_key"]}),
            true,
        ),
        (
            "send_message",
            json!({"id": agent["id"], "text": "x"}),
            false,
        ),
    ] {
        let started = std::time::Instant::now();
        let refused = if as_owner {
            host.worker.as_agent(&owner, method, params)
        } else {
            host.worker.call(method, params)
        };
        let refused = format!("{:#}", refused.unwrap_err());
        assert!(
            refused.starts_with("sandbox_unreachable") && refused.contains("paused"),
            "{method}: {refused}"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "{method} waited on a paused sandbox"
        );
    }
    assert!(!state(&host).is_null(), "the connection survives a refusal");
    host.boxes.pause(&container, false);
    wait("running after unpause", || {
        state(&host)["state"] == "running"
    });

    // A reporter that ends is restarted; only the new one runs.
    host.boxes.end_reporters(&container);
    wait("the link back, with exactly one reporter", || {
        state(&host)["state"] == "running"
            && !host.agents(NAME).is_empty()
            && host.boxes.reporter_count(&container) == (1, 0)
    });

    // A prompt cut off on its way: uncertain, not refused. Asked again under
    // its ID once the link is back, it ran once, though what was cut off
    // arrives after all.
    let ask = json!({"id": agent["id"], "text": "once", "request_id": "turn-1"});
    host.boxes.freeze_at(&container, "send_message");
    let cut_off = host.worker.call("send_message", ask.clone()).unwrap_err();
    assert!(vendetta_protocol_rt::uncertain(&cut_off), "{cut_off:#}");
    let mut sent = Value::Null;
    wait("the prompt's result once the link is back", || {
        sent = host
            .worker
            .call("send_message", ask.clone())
            .unwrap_or_default();
        sent["submitted"] == true
    });
    host.boxes.freeze(&container, false);
    let log = host.home(NAME).join(format!(
        ".local/state/world/input-{}.log",
        agent["sandbox"]["pid"]
    ));
    let took = || {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .matches("once")
            .count()
    };
    wait("the agent to take it", || took() > 0);
    // Another prompt after it: whatever still came has come.
    let after = json!({"id": agent["id"], "text": "after"});
    host.worker.call("send_message", after).unwrap();
    assert_eq!(took(), 1);
    assert_eq!(host.worker.call("send_message", ask).unwrap(), sent);
}
