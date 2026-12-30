//! The coordinator's own computer (docs/coordinator.md): with `[coordinator] agents` off no agent
//! starts there, whichever way it is asked for, and no list offers it as a place; what runs there
//! already stays listed and reached. `agents = true` opens it, each with no restart.

use super::reopen_elsewhere::{agent, cli, gone, live};
use super::schedules::{listed, scheduler};
use super::*;
use vendetta_protocol::rpc::projects::AUTO;

const REFUSED: &str = "harness_denied";
const HOW: &str = "[coordinator] agents = true";

/// Its `coordinator.toml` with `agents` so, read while it runs.
fn agents_in_config(coordinator: &Coordinator, on: bool) {
    let path = (coordinator.world).run(vendetta_base::settings::coordinator_file::config_path);
    let text = std::fs::read_to_string(&path).unwrap();
    let mut lines: Vec<&str> = text
        .lines()
        .filter(|at| !at.starts_with("agents"))
        .collect();
    if on {
        lines.push("agents = true");
    }
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
}

/// Makes `worker` the one of the coordinator's own computer.
fn is_its_own(worker: &Worker, coordinator: &Coordinator) {
    let own = (coordinator.world).run(vendetta_base::enrollment::directory);
    std::fs::create_dir_all(&own).unwrap();
    std::fs::copy(
        worker.state().join("coordinator/enrollment.json"),
        own.join("enrollment.json"),
    )
    .unwrap();
}

/// Waits until every worker knows whether agents may start on `hub`.
fn told(workers: &[&Worker], hub: &str, open: bool) {
    for worker in workers {
        wait(
            || format!("agents on the hub: {open}"),
            || {
                let listed = worker.call("list_workers", json!({}));
                let own = (listed["workers"].as_array()?.iter()).find(|w| w["id"] == hub)?;
                (own["no_agents"] != true).eq(&open).then_some(())
            },
        );
    }
}

fn refused(what: &str, answer: Result<Value>) {
    let error = match answer {
        Ok(started) => panic!("{what} is let through: {started}"),
        Err(error) => format!("{error:#}"),
    };
    assert!(
        error.contains(REFUSED) && error.contains(HOW),
        "{what}: {error}"
    );
}

fn chat(place: &str) -> Value {
    json!({"provider": "fixture", "project_id": "chats", "place": place, "check_only": true})
}

/// The places `worker` offers: for its chats, and for any launch.
fn places(worker: &Worker) -> [Vec<String>; 2] {
    let projects = worker.owner("list_projects", json!({}));
    let options = worker.owner("launch_options", json!({}));
    let named = |place: &Value| place.as_str().unwrap().to_owned();
    let chats = (projects["projects"].as_array().unwrap().iter())
        .find(|project| project["id"] == "chats")
        .unwrap_or_else(|| panic!("no chats: {projects}"));
    let chats = chats["places"].as_array().unwrap().iter();
    let any = options["places"].as_array().unwrap().iter();
    [
        chats.map(|place| named(&place["place"])).collect(),
        any.map(named).collect(),
    ]
}

fn master_on(worker: &Worker) -> Option<String> {
    let path = worker.state().join("coordinator/master.json");
    let master: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    master["name"].as_str().map(str::to_owned)
}

#[test]
fn no_agent_starts_on_the_coordinators_own_computer_until_its_config_says_so() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("AGENT_SCAN", "250"),
        ("PROJECT_READ", "500"),
        ("HARNESSES", "300"),
    ]);
    let coordinator = Coordinator::start("agents = true");
    let [hub, a] = ["hub", "a"].map(|name| Worker::with_tmux(name, None, |_| String::new()));
    let hub_id = hub.join(&coordinator, "hub");
    is_its_own(&hub, &coordinator);
    let a_id = a.join(&coordinator, "a");
    let both = [&hub, &a];
    told(&both, &hub_id, true);
    for worker in both {
        wait(
            || "the hub, enrolled first, runs the Master".into(),
            || (master_on(worker).as_deref() == Some("hub")).then_some(()),
        );
        wait(
            || format!("the hub is offered: {:?}", places(worker)),
            || {
                let own = if worker.0.dir == hub.0.dir {
                    "host"
                } else {
                    "hub"
                };
                let offered = |list: &Vec<String>| list.iter().any(|place| place == own);
                places(worker).iter().all(offered).then_some(())
            },
        );
    }

    // While it is open: one agent that goes on running, one that ended, and a schedule.
    let (running, runs) = agent(&hub, "running");
    let (ending, ended) = agent(&hub, "ending");
    ending.kill();
    gone(&[(&hub, &ended)]);
    let later = json!({"id": "later", "cron": "0 4 * * *", "provider": "fixture", "prompt": "Look",
                       "new": true, "project_id": "chats", "place": "host"});
    hub.owner("create_schedule", later.clone());
    scheduler(&hub);

    agents_in_config(&coordinator, false);
    told(&both, &hub_id, false);

    // Each way in, from here and from another computer.
    refused("from a", a.try_owner("create_agent", chat("hub")));
    // Chats run in no sandbox, so what a start in one would be judged by.
    let denied =
        (a.0).run(|| vendetta_projects::rules::harness_denied("hub/demo", "fixture").unwrap());
    assert!(denied.unwrap().contains(HOW));
    refused("on its host", hub.try_owner("create_agent", chat("host")));
    refused("by its name", hub.try_owner("create_agent", chat("hub")));
    let folder = json!({"provider": "fixture", "cwd": hub.0.dir});
    refused("in a folder", hub.try_owner("create_agent", folder));
    let past = json!({"id": ended});
    refused("a resume", hub.try_owner("resume_agent", past));
    let from_a = vendetta_protocol::worker_key(&hub_id, &ended).unwrap();
    let past = json!({"id": from_a});
    refused("a resume from a", a.try_owner("resume_agent", past));
    let send = |worker: &Worker, to: &str| {
        cli(worker, &["send", to, "Go on"]).map(|()| json!("it is sent"))
    };
    refused("a prompt that resumes", send(&hub, &ended));
    refused("a prompt that resumes, from a", send(&a, &from_a));
    let theirs = vendetta_protocol::worker_key(&a_id, &ended).unwrap();
    let moving = json!({"chat": theirs, "to": hub_id, "term": 1});
    let moved = (a.0)
        .run(|| vendetta_base::link::ask_coordinator("home_move", moving, Duration::from_secs(10)));
    refused("a chat's move there", moved);
    let mut edited = later;
    edited["prompt"] = json!("Look again");
    edited["place"] = json!("hub");
    refused(
        "an edited schedule",
        hub.try_owner("update_schedule", edited.clone()),
    );
    edited["id"] = json!("new");
    refused("a new schedule", a.try_owner("create_schedule", edited));

    // One it had says why it does not run.
    assert!(listed(&hub, "later").is_some());
    hub.owner("run_schedule", json!({"id": "later"}));
    let error = wait(
        || "the schedule's run ends".into(),
        || {
            let runs = hub.call("schedule_history", json!({"id": "later"}));
            let run = runs["history"].as_array()?.last()?.clone();
            run["error"].as_str().map(str::to_owned)
        },
    );
    assert!(error.contains(HOW), "{error}");

    // No list offers it, Auto gives it no turn, and the Master is another's.
    for worker in both {
        for list in places(worker) {
            let own = worker.0.dir == hub.0.dir;
            let closed = if own { "host" } else { "hub" };
            assert!(!list.iter().any(|place| place == closed), "{list:?}");
        }
        for _ in 0..3 {
            let checked = wait(
                || "Auto finds a computer".into(),
                || worker.try_owner("create_agent", chat(AUTO)).ok(),
            );
            assert_eq!(checked["place"], "a", "{checked}");
        }
        wait(
            || "the Master moves to A".into(),
            || (master_on(worker).as_deref() == Some("a")).then_some(()),
        );
    }

    // With no other computer to take it, Auto says why this one doesn't.
    let alone = (a.0).run(|| {
        let asked = json!({"harness": "fixture", "refused": ["a"]});
        vendetta_base::link::ask_coordinator("fleet_pick_place", asked, Duration::from_secs(10))
    });
    refused("Auto with the hub alone", alone);

    // What runs there goes on, is listed from A, and takes a prompt.
    let from_a = vendetta_protocol::worker_key(&hub_id, &runs).unwrap();
    wait(
        || "A lists the hub's agent".into(),
        || {
            let listed = a.call("list_agents", json!({}));
            (listed["agents"].as_array()?.iter())
                .any(|agent| agent["conversation_key"] == from_a.as_str())
                .then_some(())
        },
    );
    assert!(live(&hub, &runs).is_some());
    cli(&a, &["send", &from_a, "Go on"]).unwrap();
    wait(
        || format!("the prompt reaches it: {:?}", running.received()),
        || (running.received().iter().any(|text| text.contains("Go on"))).then_some(()),
    );

    agents_in_config(&coordinator, true);
    told(&both, &hub_id, true);
    let checked = a.owner("create_agent", chat("hub"));
    assert_eq!(checked["checked"], true, "{checked}");
    hub.owner("resume_agent", json!({"id": ended}));
}
