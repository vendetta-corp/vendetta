//! Agents created in a team are in it from their start (once
//! `tests/team_create.py`): a watcher lists agents on every `agents` and
//! `teams` event and in between, from each create until the new agent first
//! reads idle, and fails if one ever lists without its manager or unmuted.
//! The worker holds each team change a moment after the launch
//! (`VENDETTA_TEST_JOIN_HOLD_MS`), so a listing in the gap would show.

use super::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use vendetta_protocol::Topic;

#[test]
fn agents_created_in_a_team_list_in_it_muted_from_their_start() {
    // SAFETY: set before the world starts any thread of this test process.
    unsafe { std::env::set_var("VENDETTA_TEST_JOIN_HOLD_MS", "200") };
    let world = World::with_tmux();
    world.configure("[master.start]\n");
    let work = world.project("work");
    let lead_agent = world.start("work", "lead", &work, "lead");
    let lead = lead_agent.key();
    let events = world.events(&[Topic::Agents, Topic::Teams]);
    let lister = world.events(&[]);
    let known: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(vec![lead_agent.pid.into()]));
    let sightings: Arc<Mutex<Vec<Value>>> = Arc::default();
    let stop = Arc::new(AtomicBool::new(false));
    let heard = Arc::new(AtomicUsize::new(0));
    let watcher = {
        let (known, sightings, stop, heard) = (
            known.clone(),
            sightings.clone(),
            stop.clone(),
            heard.clone(),
        );
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if events
                    .next_event(std::time::Duration::from_millis(50))
                    .unwrap()
                    .is_some()
                {
                    heard.fetch_add(1, Ordering::Relaxed);
                }
                let listing = lister.call("list_agents", json!({})).unwrap();
                let known = known.lock().unwrap().clone();
                for agent in listing["agents"].as_array().unwrap() {
                    if !known.contains(&agent["pid"].as_u64().unwrap()) {
                        sightings.lock().unwrap().push(agent.clone());
                    }
                }
            }
        })
    };
    let started = |receipt: &Value, manager: &str, what: &str| -> Agent {
        assert_eq!(receipt["muted"], true, "{what}: {receipt}");
        let agent = world.created(receipt);
        let seen = || -> Vec<Value> {
            sightings
                .lock()
                .unwrap()
                .iter()
                .filter(|seen| seen["pid"] == agent.pid)
                .cloned()
                .collect()
        };
        wait(what, || seen().iter().any(|seen| seen["state"] == "idle"));
        let wrong: Vec<Value> = seen()
            .into_iter()
            .filter(|seen| {
                !seen["managers"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(manager))
                    || seen["muted"] != true
            })
            .collect();
        assert!(
            wrong.is_empty(),
            "{what} listed without its manager or unmuted: {wrong:?}"
        );
        known.lock().unwrap().push(agent.pid.into());
        agent
    };
    let create = |extra: Value| {
        let mut arguments = json!({"provider": "fixture", "cwd": work, "project": "work"});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        arguments
    };

    let member = started(
        &world
            .call_as(&lead_agent, "create_agent", create(json!({})))
            .unwrap(),
        &lead,
        "a manager's create",
    );
    assert_eq!(
        world.call("teams", json!({})).unwrap()["managers"][member.key()],
        json!([lead])
    );
    let receipt = world
        .call_as(
            &lead_agent,
            "create_agent",
            create(json!({"manager": true, "task": "Fix the API"})),
        )
        .unwrap();
    let sub = started(&receipt, &lead, "a manager's create --manager");
    assert_eq!(receipt["manager"], true);
    assert_eq!(world.agents()[&sub.key()]["manager"], true);

    // The owner's create in a team: its manager is told.
    let before = lead_agent.typed().len();
    let owned = world
        .call("create_agent", create(json!({"managed_by": lead})))
        .unwrap();
    assert_eq!(owned["team"], true, "{owned}");
    let joined = started(&owned, &lead, "the owner's create in a team");
    let mut told = String::new();
    wait("the named manager is told", || {
        told = lead_agent.typed()[before..].to_owned();
        told.contains(&joined.key())
    });
    assert!(
        told.contains("joined") || told.contains("Your team"),
        "{told}"
    );
    assert!(
        heard.load(Ordering::Relaxed) > 0,
        "the watcher heard no agents or teams event"
    );
    stop.store(true, Ordering::Relaxed);
    watcher.join().unwrap();

    for (extra, why) in [
        (
            json!({"managed_by": lead, "placement": "terminal", "project": ""}),
            "not a terminal window",
        ),
        (
            json!({"managed_by": "vendetta:conversation:v1/7:fixture/7:unknown"}),
            "Unknown agent",
        ),
    ] {
        let error = format!(
            "{:#}",
            world.call("create_agent", create(extra)).unwrap_err()
        );
        assert!(error.contains(why), "{error}");
    }
}
