//! Controlling agents through the worker (once the worker half of
//! `tests/tmux_control.py`): waiting on a state, a stop ending a wait at once, input refused while a
//! question is pending, a guarded close refusing a dialog, Stop sending one
//! SIGTERM, an agent that ignores it reading stopping until Force stop, and a
//! handle refusing everything once its process is gone.

use super::plain_terminal::{LOOP, strict_agent};
use super::*;
use std::time::{Duration, Instant};

fn id_of(world: &World, agent: &Agent) -> Value {
    let mut listed = None;
    wait("the agent is listed", || {
        listed = world
            .listed(agent)
            .filter(|listed| listed["session_id"] != "");
        listed.is_some()
    });
    listed.unwrap()["id"].clone()
}

#[test]
fn waits_end_on_a_state_a_change_or_their_timeout() {
    let world = World::new();
    let agent = world.spawn(&world.project("work"), "waits");
    let id = id_of(&world, &agent);
    world.status(&agent, json!({"state": "idle"}));
    let began = Instant::now();
    let result = world
        .call(
            "wait_for_agent",
            json!({"id": id, "state": "running", "timeout_seconds": 1}),
        )
        .unwrap();
    assert_eq!(result["timed_out"], true, "{result}");
    assert_eq!(result["changed"], false, "{result}");
    assert_eq!(result["agent"]["state"], "idle", "{result}");
    assert!(began.elapsed() >= Duration::from_millis(800));
    // A change while it waits ends it.
    let stop = std::sync::atomic::AtomicBool::new(false);
    let record = vendetta_agents::agents::hooks::directory().join(format!("{}.json", agent.pid));
    let changing = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
                // As World::status does, from this thread.
                let mut value: Value =
                    serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
                value["state"] = json!("input");
                value["updated_ms"] = json!(chrono::Utc::now().timestamp_millis());
                let partial = record.with_extension("tmp");
                std::fs::write(&partial, value.to_string()).unwrap();
                std::fs::rename(partial, &record).unwrap();
            }
        });
        let result = world
            .call("wait_for_agent", json!({"id": id, "timeout_seconds": 3}))
            .unwrap();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        result
    });
    assert_eq!(changing["changed"], true, "{changing}");
    assert_eq!(changing["timed_out"], false, "{changing}");
    assert_eq!(changing["agent"]["state"], "input", "{changing}");
    let already = world
        .call(
            "wait_for_agent",
            json!({"id": id, "state": "input", "timeout_seconds": 0}),
        )
        .unwrap();
    assert_eq!(already["timed_out"], false, "{already}");
    assert_eq!(already["agent"]["state"], "input", "{already}");
}

#[test]
fn a_stop_ends_a_wait_under_way_at_once() {
    let mut world = World::new();
    let agent = world.spawn(&world.project("work"), "stopping");
    world.status(&agent, json!({"state": "idle"}));
    id_of(&world, &agent);
    let client = world.events(&[]);
    let pid = agent.pid;
    // A caller's longest wait, through the socket, on an agent that stays idle.
    let waiting = vendetta_instance::spawn(move || {
        let listing = client.call("list_agents", json!({}))?;
        let id = listing["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["pid"] == pid)
            .unwrap()["id"]
            .clone();
        client.call(
            "wait_for_agent",
            json!({"id": id, "state": "running", "timeout_seconds": 30}),
        )
    });
    wait("the wait is under way", || {
        crate::control::server::under_way()
            .iter()
            .any(|call| call.starts_with("wait_for_agent"))
    });
    // As the worker's loop ends: the wait answers, then the server stops.
    // Round 248: the wait held the stop for 15 s past the proxies' handover.
    let began = Instant::now();
    crate::control::server::begin_stop();
    let refused = waiting.join().unwrap().unwrap_err();
    assert!(
        format!("{refused:#}").contains("worker_stopping"),
        "{refused:#}"
    );
    world.stop_server();
    let took = began.elapsed();
    assert!(took < Duration::from_secs(2), "the stop took {took:?}");
}

#[test]
fn a_pending_question_refuses_ordinary_input() {
    let world = World::new();
    let agent = world.spawn(&world.project("work"), "question");
    let id = id_of(&world, &agent);
    world.status(&agent, json!({"state": "input", "question_pending": true}));
    wait("the question shows", || {
        world
            .listed(&agent)
            .is_some_and(|listed| listed["question_pending"] == true)
    });
    let snapshot = world
        .call("read_agent", json!({"id": id, "check_input": true}))
        .unwrap();
    assert_eq!(snapshot["input_ready"], false, "{snapshot}");
    assert_eq!(snapshot["input_blocked_reason"], "question_pending");
    let receipt = world
        .call(
            "send_message",
            json!({"id": id, "text": "must not answer a question"}),
        )
        .unwrap();
    assert_eq!(receipt["submitted"], false, "{receipt}");
    assert_eq!(receipt["rejected"], true, "{receipt}");
    assert_eq!(receipt["reason"], "question_pending", "{receipt}");
    assert!(agent.received().is_empty());
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "macOS names a script's process after its shell, so no harness detects it"
)]
fn stop_sends_one_sigterm_a_guard_spares_dialogs_and_a_gone_handle_refuses_all() {
    let world = World::new();
    let work = world.project("work");
    let signals = world.dir.path().join("signals");
    let agent = strict_agent(
        &world,
        &work,
        &format!(
            "trap 'printf T >> {}; exit 0' TERM\n{LOOP}",
            signals.display()
        ),
    );
    let peer = strict_agent(&world, &work, LOOP);
    let id = id_of(&world, &agent);
    id_of(&world, &peer);
    // A dialog is left alone by a guarded close.
    for state in ["question", "approval"] {
        let changes = if state == "question" {
            json!({"state": "input", "question_pending": true})
        } else {
            json!({"state": "approval", "question_pending": false})
        };
        world.status(&agent, changes);
        wait("the dialog shows", || {
            world.listed(&agent).is_some_and(|listed| {
                listed["state"]
                    == if state == "question" {
                        "input"
                    } else {
                        "approval"
                    }
            })
        });
        let guarded = world
            .call("close_agent", json!({"id": id, "guard_state": true}))
            .unwrap();
        assert_eq!(
            guarded,
            json!({"id": id, "terminated": false, "rejected": true}),
            "{state}"
        );
        assert!(agent.alive_as_started() && !signals.exists(), "{state}");
    }
    // Stop: exactly one SIGTERM, its process alone.
    let closed = world.call("close_agent", json!({"id": id})).unwrap();
    assert_eq!(closed, json!({"id": id, "terminated": true}));
    assert!(!agent.alive_as_started());
    assert_eq!(std::fs::read_to_string(&signals).unwrap(), "T");
    assert!(peer.alive_as_started(), "a peer was signalled");
    // The handle now names no process: everything refuses.
    for (method, extra) in [
        ("read_agent", json!({})),
        ("wait_for_agent", json!({"timeout_seconds": 0})),
    ] {
        let mut arguments = json!({"id": id});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert!(world.call(method, arguments).is_err(), "{method}");
    }
    assert_eq!(
        world.call("interrupt_agent", json!({"id": id})).unwrap(),
        json!({"id": id, "interrupt_sent": false, "rejected": true, "reason": "unavailable"})
    );
    assert_eq!(
        world
            .call("send_message", json!({"id": id, "text": "stale"}))
            .unwrap(),
        json!({"id": id, "submitted": false, "rejected": true, "reason": "unavailable"})
    );
    assert_eq!(
        world.call("close_agent", json!({"id": id})).unwrap(),
        json!({"id": id, "terminated": false, "rejected": true})
    );
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "macOS names a script's process after its shell, so no harness detects it"
)]
fn an_agent_that_ignores_stop_reads_stopping_until_force_stop_ends_it_once() {
    // SAFETY: each test runs in a process of its own; no other thread reads it yet.
    unsafe { std::env::set_var("VENDETTA_TEST_CLOSE_EXIT_MS", "300") };
    let world = World::new();
    let work = world.project("work");
    let signals = world.dir.path().join("signals");
    let agent = strict_agent(
        &world,
        &work,
        &format!("trap 'printf T >> {}' TERM\n{LOOP}", signals.display()),
    );
    let peer = strict_agent(&world, &work, LOOP);
    let id = id_of(&world, &agent);
    id_of(&world, &peer);
    // Never stopped: nothing to force.
    assert_eq!(
        world.call("kill_agent", json!({"id": id})).unwrap(),
        json!({"id": id, "killed": false, "rejected": true,
               "reason": "not_stopping: Force stop ends only an agent a Stop did not end; stop it first."})
    );
    let stopped = chrono::Utc::now().timestamp_millis();
    assert_eq!(
        world.call("close_agent", json!({"id": id})).unwrap(),
        json!({"id": id, "terminated": false, "stopping": true})
    );
    assert!(agent.alive_as_started(), "Stop escalated");
    // What waits for it, in whichever chat, is told of the Stop.
    let ended = |agent: &Value| {
        let key = json!({"process_key": agent["process_key"]});
        world.call("process_gone", key).unwrap()
    };
    let listed = world.listed(&agent).unwrap();
    assert_eq!(
        ended(&listed),
        json!({"gone": false, "project_removed": false, "ended": "stopped"})
    );
    assert!(ended(&world.listed(&peer).unwrap()).get("ended").is_none());
    // sh runs its trap once its sleep ends.
    wait("the agent heard the Stop", || signals.exists());
    assert_eq!(std::fs::read_to_string(&signals).unwrap(), "T");
    let listed = world.listed(&agent).unwrap();
    let since = listed["stopping_ms"].as_i64().unwrap();
    assert!(
        (stopped - 1000..=stopped + 5000).contains(&since),
        "{listed}"
    );
    assert!(world.listed(&peer).unwrap().get("stopping_ms").is_none());
    // Stopped again: the first Stop's time stands.
    assert_eq!(
        world.call("close_agent", json!({"id": id})).unwrap()["stopping"],
        true
    );
    assert_eq!(world.listed(&agent).unwrap()["stopping_ms"], since);
    assert_eq!(
        world.call("kill_agent", json!({"id": id})).unwrap(),
        json!({"id": id, "killed": true})
    );
    assert!(!agent.alive_as_started());
    assert_eq!(
        ended(&listed),
        json!({"gone": true, "project_removed": false, "ended": "stopped"})
    );
    assert_eq!(
        world.call("kill_agent", json!({"id": id})).unwrap()["killed"],
        false
    );
    assert!(peer.alive_as_started());
}

#[test]
fn shared_listing_caches_reflect_writes_immediately() {
    let world = World::new();
    let project = world.project("alpha");
    let agent = world.spawn(&project, "cached");
    let listed = world.listed(&agent).unwrap();
    let conversation_key = listed["conversation_key"].as_str().unwrap().to_owned();

    // Warm the shared caches.
    assert!(world.history().contains_key(&conversation_key));
    let projects = world.call("list_projects", json!({})).unwrap();
    let alpha = projects["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "alpha")
        .unwrap()
        .clone();
    let alpha_id = alpha["id"].as_str().unwrap().to_owned();

    // rename_agent is reflected immediately in list_agents and list_history.
    world
        .call(
            "rename_agent",
            json!({"conversation_key": conversation_key, "name": "Renamed"}),
        )
        .unwrap();
    assert_eq!(world.listed(&agent).unwrap()["title"], "Renamed");
    assert_eq!(world.history()[&conversation_key]["title"], "Renamed");

    // set_pin is reflected immediately in pins.
    world
        .call(
            "set_pin",
            json!({"agent": conversation_key, "pinned": true}),
        )
        .unwrap();
    let pins = world.call("pins", json!({})).unwrap();
    assert!(
        pins["agents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p.as_str() == Some(conversation_key.as_str())),
        "{pins}"
    );

    // project_set is reflected immediately in list_projects.
    world
        .call(
            "project_set",
            json!({"id": alpha_id, "name": "alpha-renamed"}),
        )
        .unwrap();
    let projects_after = world.call("list_projects", json!({})).unwrap();
    assert!(
        projects_after["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == alpha_id && p["name"] == "alpha-renamed"),
        "{projects_after}"
    );
}

#[test]
fn an_unknown_agent_says_why_it_takes_no_message_and_never_its_bridges_marker() {
    let world = World::new();
    let agent = world.spawn(&world.project("work"), "unknown");
    let id = id_of(&world, &agent);
    let told = |detail: &str| {
        world.status(&agent, json!({"state": "unknown", "detail": detail}));
        wait("the agent reads unknown", || {
            world
                .listed(&agent)
                .is_some_and(|listed| listed["detail"] == detail)
        });
        let sent = world
            .call("send_message", json!({"id": id, "text": "hello"}))
            .unwrap();
        assert_eq!(sent["reason"], "unknown_state", "{sent}");
        let key = world.listed(&agent).unwrap()["process_key"].clone();
        let held = world
            .call(
                "deliver_first",
                json!({"agent": key, "prompt": "hello", "wait_ms": 1}),
            )
            .unwrap();
        assert_eq!(held["outcome"], "waiting", "{held}");
        (sent["message"].clone(), held["reason"].clone())
    };
    let why = "Takes messages once its first prompt is typed";
    let yet = "The agent is not taking input yet.";
    assert_eq!(
        told(why),
        (json!(format!("{why}.")), json!(format!("{yet} {why}.")))
    );
    let (message, reason) = told("fixture-native-unknown");
    assert_eq!(message, Value::Null);
    let unknown = vendetta_protocol::InputBlockReason::UnknownState.message();
    assert_eq!(reason, format!("{yet} {unknown}"));
}

#[test]
fn with_only_background_work_delete_and_interrupt_both_say_that_stopping_ends_it() {
    let world = World::new();
    let agent = world.spawn(&world.project("work"), "background");
    let id = id_of(&world, &agent);
    world.status(
        &agent,
        json!({"state": "idle", "background": [{"id": "b1", "kind": "shell"}]}),
    );
    wait("its background work shows", || {
        world
            .listed(&agent)
            .is_some_and(|listed| listed["background"]["jobs"] == 1)
    });
    let interrupted = world.call("interrupt_agent", json!({"id": id})).unwrap();
    assert_eq!(interrupted["interrupt_sent"], false, "{interrupted}");
    assert_eq!(interrupted["reason"], "background_only", "{interrupted}");
    let key = world.listed(&agent).unwrap()["conversation_key"].clone();
    let deleted = world.call("delete_agent", json!({"agent": key})).unwrap();
    assert_eq!(deleted["rejected"], true, "{deleted}");
    let reason = deleted["reason"].as_str().unwrap();
    assert!(reason.contains("stop it first"), "{deleted}");
    assert!(!reason.contains("interrupt"), "{deleted}");
    // omp's record says running past its turn's end, naming the work.
    world.status(
        &agent,
        json!({"state": "running", "detail": "Working", "background": [{"id": "bg_1", "kind": "shell"}]}),
    );
    wait("it reads as in a turn", || {
        world
            .listed(&agent)
            .is_some_and(|listed| listed["background"].is_null() && listed["state"] == "running")
    });
    let interrupted = world.call("interrupt_agent", json!({"id": id})).unwrap();
    assert_eq!(interrupted["reason"], "background_only", "{interrupted}");
    let deleted = world.call("delete_agent", json!({"agent": key})).unwrap();
    let reason = deleted["reason"].as_str().unwrap();
    assert!(reason.contains("stop it first"), "{deleted}");
    assert!(!reason.contains("interrupt"), "{deleted}");
    // A turn of its own is waited for or interrupted.
    world.status(
        &agent,
        json!({"state": "running", "detail": "On its own", "background": []}),
    );
    wait("its turn shows", || {
        world
            .listed(&agent)
            .is_some_and(|listed| listed["detail"] == "On its own")
    });
    let interrupted = world.call("interrupt_agent", json!({"id": id})).unwrap();
    assert_eq!(interrupted["reason"], "unavailable", "{interrupted}");
    let deleted = world.call("delete_agent", json!({"agent": key})).unwrap();
    let reason = deleted["reason"].as_str().unwrap();
    assert!(reason.contains("interrupt it first"), "{deleted}");
}
