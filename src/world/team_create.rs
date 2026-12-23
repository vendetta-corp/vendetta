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

/// A process no agent runs, as a script an agent started detached is, with
/// its connection to the worker.
struct Script {
    process: std::process::Child,
    control: Control,
}

impl Script {
    fn start(world: &World) -> Self {
        let mut command = std::process::Command::new("sleep");
        command
            .arg("600")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        // SAFETY: setsid only leaves this test's terminal, where the script
        // would be the owner; nothing else runs before exec.
        unsafe {
            use std::os::unix::process::CommandExt;
            command.pre_exec(|| match libc::setsid() {
                -1 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            });
        }
        let process = command.spawn().unwrap();
        let control = Control::new(world.terminals.clone())
            .owner(Owner::Gate(Arc::new(Gate::new(process.id()))))
            .peer(process.id());
        Self { process, control }
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// `VENDETTA_AGENT` names the agent a detached script creates and deletes for:
/// what it starts joins that agent's team, muted, and it deletes it there.
#[test]
fn a_detached_script_creates_and_deletes_in_the_team_of_the_agent_it_names() {
    let world = World::with_tmux();
    world.configure("[master.start]\n");
    let work = world.project("work");
    let lead = world.start("work", "lead", &work, "lead");
    let other = world.start("work", "other", &work, "other");
    let mut script = Script::start(&world);
    let created = |caller: Value| json!({"cwd": work, "provider": "fixture", "caller": caller});

    let receipt = script
        .control
        .call("create_agent", created(json!(lead.key())))
        .unwrap();
    assert_eq!(receipt["muted"], true, "{receipt}");
    let member = world.created(&receipt);
    let listed = world.listed(&member).unwrap();
    assert_eq!(listed["managers"], json!([lead.key()]), "{listed}");
    assert_eq!(listed["muted"], true, "{listed}");

    // An agent nobody knows starts nothing.
    let before = world.agents().len();
    let unknown = script
        .control
        .call("create_agent", created(json!("gone")))
        .unwrap_err();
    assert!(unknown.to_string().contains("Unknown caller"), "{unknown}");
    assert_eq!(world.agents().len(), before);

    // An agent's own process stays that agent, whatever it names.
    let own = world
        .call_as(&other, "create_agent", created(json!(lead.key())))
        .unwrap();
    let own = world.created(&own);
    assert_eq!(
        world.listed(&own).unwrap()["managers"],
        json!([other.key()])
    );
    world
        .call_as(&other, "create_agent", {
            let mut stray = created(json!("gone"));
            stray["check_only"] = json!(true);
            stray
        })
        .unwrap();

    // It deletes the members of the agent it names, no one else's, and
    // unnamed none.
    let mut delete = |agent: &Agent, caller: Value| {
        script
            .control
            .call(
                "delete_agent",
                json!({"agent": agent.key(), "caller": caller}),
            )
            .unwrap()
    };
    let refused = delete(&own, json!(lead.key()));
    assert_eq!(refused["rejected"], true, "{refused}");
    let refused = delete(&member, Value::Null);
    assert_eq!(refused["rejected"], true, "{refused}");
    wait("the member idle", || {
        world
            .listed(&member)
            .is_some_and(|it| it["state"] == "idle")
    });
    let gone = delete(&member, listed["managers"][0].clone());
    assert_eq!(gone["deleted"], true, "{gone}");
}
