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

/// Its bridge had the text and went without an answer: sent again, it would come twice.
#[test]
fn a_text_the_bridge_had_when_it_went_is_uncertain() {
    let world = World::new();
    let agent = world.spawn(&world.project("work"), "silent");
    let id = id_of(&world, &agent);
    std::fs::write(world.dir.path().join("silent"), "").unwrap();
    let error = world
        .call("send_message", json!({"id": id, "text": "once"}))
        .unwrap_err();
    assert!(vendetta_protocol_rt::uncertain(&error), "{error:#}");
    assert_eq!(agent.received(), ["once"]);
}

#[test]
fn a_picture_the_bridge_had_when_it_went_is_uncertain() {
    let world = World::new();
    let agent = world.spawn(&world.project("work"), "silent");
    id_of(&world, &agent);
    std::fs::write(world.dir.path().join("silent"), "").unwrap();
    let mut owner = Control::new(world.terminals.clone()).owner(Owner::Always);
    let listed = owner.call("list_agents", json!({})).unwrap();
    let id = listed["agents"][0]["id"].as_str().unwrap();
    let image = crate::control::methods::decode_image("image/png", create_photos::PNG).unwrap();
    let error = owner.send_image(id, &[image], "once", None).unwrap_err();
    assert!(vendetta_protocol_rt::uncertain(&error), "{error:#}");
    assert_eq!((agent.received().len(), agent.photos().len()), (1, 1));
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
        // Nor does an interrupt type into it, the owner's own neither.
        for approval in [false, true] {
            let refused = world
                .call("interrupt_agent", json!({"id": id, "approval": approval}))
                .unwrap();
            assert_eq!(refused["rejected"], true, "{state}: {refused}");
            let why = if state == "question" {
                "question_pending"
            } else {
                "approval"
            };
            assert_eq!(refused["reason"], why);
        }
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
        json!({"gone": true, "project_removed": false, "ended": "stopped",
               "conversation_key": listed["conversation_key"]})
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
fn a_handle_outlasts_its_agents_first_conversation_name_and_no_other() {
    let world = World::new();
    let agent = world.spawn(&world.project("work"), "unlisted");
    let listed_in = |session: &str| {
        world.status(&agent, json!({"session_id": session}));
        let mut listed = Value::Null;
        wait("the listing has its conversation", || {
            listed = world.listed(&agent).unwrap_or_default();
            listed["session_id"] == session
        });
        listed
    };
    let looked = |id: &Value| {
        world
            .call("wait_for_agent", json!({"id": id, "timeout_seconds": 0}))
            .ok()
            .filter(|waited| waited["unavailable"] != true)
    };
    let id = listed_in("")["id"].clone();
    // Named between the listing and the call: the process is the one listed.
    world.status(&agent, json!({"session_id": "first"}));
    let waited = looked(&id).unwrap();
    let first = listed_in("first");
    assert_eq!(first["id"], id, "one agent, one handle");
    assert_eq!(
        waited["agent"]["conversation_key"],
        first["conversation_key"]
    );

    // With none again, as Codex after /new, it may get any: another handle,
    // which the next name leaves behind.
    let between = listed_in("")["id"].clone();
    assert_ne!(between, id);
    assert!(looked(&id).is_none());
    world.status(&agent, json!({"session_id": "second"}));
    assert!(looked(&between).is_none());
    let second = listed_in("second")["id"].clone();
    assert!(second != id && second != between);
    for (handle, terminated) in [(&id, false), (&between, false), (&second, true)] {
        let closed = world.call("close_agent", json!({"id": handle})).unwrap();
        assert_eq!(closed["terminated"], terminated, "{closed}");
    }
}

/// The listing the handle came from is the only one before the stop.
#[test]
fn an_agent_that_names_its_conversation_after_the_listing_is_still_stopped() {
    let world = World::new();
    let agent = world.spawn(&world.project("work"), "unlisted");
    world.status(&agent, json!({"session_id": ""}));
    let mut listed = Value::Null;
    wait("listed with no conversation", || {
        listed = world.listed(&agent).unwrap_or_default();
        listed["session_id"] == ""
    });
    world.status(&agent, json!({"session_id": "first"}));
    let closed = world
        .call("close_agent", json!({"id": listed["id"]}))
        .unwrap();
    assert_eq!(closed["terminated"], true, "{closed}");
}

/// Its first prompt came after Delete was asked: that conversation is not the
/// one to delete, so the agent runs on.
#[test]
fn a_delete_leaves_an_agent_that_began_its_first_conversation() {
    let world = World::new();
    let agent = world.spawn(&world.project("work"), "unlisted");
    world.status(&agent, json!({"session_id": "", "state": "idle"}));
    let mut process = String::new();
    wait("listed", || {
        let listed = world.listed(&agent).unwrap_or_default();
        process = listed["process_key"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        !process.is_empty()
    });
    let mut worker = world.worker();
    let mut listed = Value::Null;
    wait("listed with no conversation", || {
        let listing = worker.call("list_agents", json!({})).unwrap();
        listed = (listing["agents"].as_array().unwrap().iter())
            .find(|listed| listed["process_key"] == process.as_str())
            .cloned()
            .unwrap_or_default();
        listed["session_id"] == "" && listed["state"] == "idle"
    });
    world.status(&agent, json!({"session_id": "first", "state": "running"}));
    let deleted = worker.stop_and_delete(&process, &[listed], true).unwrap();
    assert!(
        deleted.is_err_and(|why| why.contains("changed while being stopped")),
        "deleted with its first conversation"
    );
    assert!(world.listed(&agent).is_some(), "stopped");
}

/// Its terminal closed: no listing has it, and its process takes a moment to exit. A delete
/// waits for that, and refuses only one that runs on.
#[test]
fn a_delete_waits_for_one_that_is_exiting_unlisted() {
    use vendetta_agents::agents::history;
    let world = World::new();
    let agent = world.spawn(&world.project("work"), "listed");
    wait("recorded", || {
        world.listed(&agent);
        !history::recorded(&agent.key()).is_empty()
    });
    let mut entry = history::recorded(&agent.key()).remove(0);
    let mut worker = world.worker();
    for (session, runs, deleted) in [("leaving", "1", true), ("staying", "600", false)] {
        if !deleted {
            // SAFETY: nextest runs each test in its own process.
            unsafe { std::env::set_var("VENDETTA_TEST_DELETE_EXIT_MS", "300") };
        }
        let mut process = std::process::Command::new("sleep")
            .arg(runs)
            .spawn()
            .unwrap();
        entry.pid = process.id();
        entry.process_start = vendetta_protocol_rt::process::process_start(entry.pid);
        entry.session_id = session.into();
        entry.session_file = String::new();
        history::save_before_idle_stop(&entry).unwrap();
        let key = vendetta_agents::agents::lifecycle::conversation(&entry);
        assert_eq!(history::running(&key).len(), 1);
        let answer = worker.stop_and_delete(&key, &[], true).unwrap();
        assert_eq!(answer.is_ok(), deleted, "{session}: {answer:?}");
        let _ = process.kill();
        process.wait().unwrap();
    }
}
