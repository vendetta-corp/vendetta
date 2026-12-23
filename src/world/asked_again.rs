//! A command queued behind a slow call on its caller's shared connection,
//! asked again on another by the same handle: that ask is the command, and
//! the queued one, once its turn comes, gets its result and runs nothing.
//! For a Stop and a send that run, and for a send and a Stop refused while a
//! question was open, which must not run once it is answered.

use super::*;
use std::time::Duration;
use vendetta_protocol_rt::Client;

/// How long the shared connection is asked before the command is asked again.
const FIRST: Duration = Duration::from_millis(50);

/// `agent`'s handle on `client`'s connection.
fn listed_on(client: &Client, agent: &Agent) -> Value {
    let mut id = Value::Null;
    wait("the agent is listed", || {
        let listing = client.call("list_agents", json!({})).unwrap();
        id = listing["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["pid"] == agent.pid && entry["session_id"] != "")
            .map_or(Value::Null, |entry| entry["id"].clone());
        id.is_string()
    });
    id
}

/// Asks `method` of `agent` behind a wait for `state` on the same connection,
/// then `ends` that wait: what the caller was answered, once the queued ask had
/// its turn too.
fn behind_a_wait(
    client: &Client,
    (id, state): (&Value, &str),
    (method, params): (&str, Value),
    ends: impl FnOnce(),
) -> Value {
    std::thread::scope(|scope| {
        let waiting = scope.spawn(move || {
            client.call(
                "wait_for_agent",
                json!({"id": id, "state": state, "timeout_seconds": 30}),
            )
        });
        wait("the wait is under way", || {
            crate::control::server::under_way()
                .iter()
                .any(|call| call.starts_with("wait_for_agent"))
        });
        let answer = client.call_once_within(method, params, FIRST).unwrap();
        ends();
        waiting.join().unwrap().unwrap();
        // Answered in order: the queued ask ended before this one.
        client.call("list_agents", json!({})).unwrap();
        answer
    })
}

#[test]
fn a_queued_command_asked_again_by_the_same_handle_runs_once() {
    let world = World::new();
    let agent = world.spawn(&world.project("work"), "queued");
    world.status(&agent, json!({"state": "idle"}));
    let client = world.events(&[]);
    let id = listed_on(&client, &agent);

    let send = json!({"id": id, "text": "once"});
    let sent = behind_a_wait(&client, (&id, "running"), ("send_message", send), || {
        world.status(&agent, json!({"state": "running"}));
    });
    assert_eq!(sent["submitted"], true, "{sent}");
    assert_eq!(sent["id"], id, "{sent}");
    assert_eq!(agent.received(), ["once"]);

    let stop = json!({"id": id});
    let stopped = behind_a_wait(&client, (&id, "idle"), ("close_agent", stop), || ());
    assert_eq!(stopped, json!({"id": id, "terminated": true}));
    assert!(!agent.alive_as_started());
}

#[test]
fn a_queued_command_refused_when_asked_again_never_runs() {
    let world = World::new();
    let agent = world.spawn(&world.project("work"), "refused");
    let client = world.events(&[]);
    let id = listed_on(&client, &agent);
    for (method, params) in [
        ("send_message", json!({"id": id, "text": "never"})),
        ("close_agent", json!({"id": id, "guard_state": true})),
    ] {
        world.status(&agent, json!({"state": "input", "question_pending": true}));
        wait("the question shows", || {
            let listing = client.call("list_agents", json!({})).unwrap();
            listing["agents"][0]["question_pending"] == true
        });
        let refused = behind_a_wait(&client, (&id, "idle"), (method, params), || {
            world.status(&agent, json!({"state": "idle", "question_pending": false}));
        });
        assert_eq!(refused["rejected"], true, "{method}: {refused}");
        assert!(agent.alive_as_started(), "{method}");
        assert!(agent.received().is_empty(), "{method}");
    }
}
