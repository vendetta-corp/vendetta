//! Every enrolled worker is a place (once `tests/coordinator_fleet_places.py`):
//! A with a checkout of a project and `mac` with none, each on a tmux server
//! of its own. A offers mac, clonable, with its system; a launch from A on
//! mac clones there as a job, then starts there, and a second starts in the
//! session the first made; with mac gone, A still offers it, refused
//! `worker_unreachable` with its checkout, and the fleet's resources list
//! it unreachable; removed from the fleet, it is offered no more.

use super::*;

const ID: &str = "git:git.example.dev/team/shop";

fn project(worker: &Worker) -> Option<Value> {
    worker.call("list_projects", json!({}))["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|project| project["id"] == ID)
        .cloned()
}

fn place(worker: &Worker, name: &str) -> Option<Value> {
    project(worker)?["places"]
        .as_array()?
        .iter()
        .find(|place| place["place"] == name)
        .cloned()
}

/// Its own agents.
fn agents(worker: &Worker) -> Vec<Value> {
    worker.call("list_agents", json!({}))["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|agent| agent["worker"].is_null())
        .cloned()
        .collect()
}

/// The id of the chat an app started an agent for.
const CHAT: &str = "0b4f6a1e-3c1d-4d53-9a58-0d5f2c7e9b11";

#[test]
fn every_worker_is_a_place_that_clones_first_and_one_gone_is_refused() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("AGENT_SCAN", "250"),
        ("PROJECT_READ", "500"),
        ("RESOURCES_SLOW", "300"),
    ]);
    let forge = Forge::new();
    let url = forge.repo("team/shop", &[("README", "shop\n")]);
    let coordinator = Coordinator::start("");
    let (a, mac) = thread::scope(|scope| {
        let start = |name: &'static str| {
            let forge = &forge;
            scope.spawn(move || {
                Worker::with_tmux(name, Some(forge), |dir| {
                    format!("[sandboxes]\ncheckouts = {:?}\n", dir.join("projects"))
                })
            })
        };
        let (a, mac) = (start("a"), start("mac"));
        (a.join().unwrap(), mac.join().unwrap())
    });
    a.join(&coordinator, "a");
    let mac_id = mac.join(&coordinator, "mac");

    // A's checkout, with an agent in it, makes the record; mac has none.
    let checkout = a.0.dir.join("shop");
    forge.clone(&url, &checkout);
    a.owner(
        "create_agent",
        json!({"provider": "fixture", "cwd": checkout}),
    );
    // Its system comes with the coordinator's places, maybe after mac's first listing.
    let offered = wait(
        || format!("A offers mac: {:?}", project(&a)),
        || place(&a, "mac").filter(|place| place["os"].as_str().is_some_and(|os| !os.is_empty())),
    );
    assert_eq!(offered["clonable"], true, "{offered}");
    assert!(offered["checkout"].is_null(), "{offered}");
    assert!(offered["reason"].is_null(), "{offered}");
    assert_eq!(offered["os"], std::env::consts::OS, "{offered}");
    assert_eq!(offered["worker"], mac_id.as_str(), "{offered}");
    assert_eq!(offered["kind"], "host", "{offered}");

    // A launch from A on mac clones there as a job, then starts there; mac
    // needs its own copy of the records first.
    let cache = mac.state().join("projects.json");
    wait(
        || "mac gets the record".into(),
        || {
            std::fs::read_to_string(&cache)
                .is_ok_and(|text| text.contains(ID))
                .then_some(())
        },
    );
    let into = mac.0.dir.join("projects/shop");
    let started = a.owner(
        "create_agent",
        json!({"provider": "fixture", "project_id": ID, "place": "mac"}),
    );
    assert!(!started["job"].is_null(), "{started}");
    assert_eq!(
        started["clone"]["into"],
        into.to_str().unwrap(),
        "{started}"
    );
    wait(
        || format!("mac files its clone: {:?}", project(&mac)),
        || {
            project(&mac)?["checkouts"]
                .as_array()?
                .iter()
                .any(|checkout| {
                    checkout["path"] == into.to_str().unwrap()
                        && checkout["state"] == "present"
                        && checkout["worker"].as_str().is_none_or(str::is_empty)
                })
                .then_some(())
        },
    );
    assert!(into.join(".git").is_dir());
    let launched = a.owner(
        "create_agent",
        json!({"provider": "fixture", "project_id": ID, "place": "mac", "chat": CHAT}),
    );
    assert!(!launched["pane"].is_null(), "{launched}");
    assert!(
        launched["process_key"]
            .as_str()
            .unwrap()
            .starts_with("vendetta:worker:"),
        "{launched}"
    );
    wait(
        || format!("an agent starts on mac in its clone: {:?}", agents(&mac)),
        || {
            agents(&mac)
                .iter()
                .any(|agent| agent["cwd"] == into.to_str().unwrap())
                .then_some(())
        },
    );
    // It carries the id of the chat it was started for, whoever lists it.
    wait(
        || {
            format!(
                "A lists the chat's id: {}",
                a.call("list_agents", json!({}))
            )
        },
        || {
            let listed = a.call("list_agents", json!({}));
            let mut carry = listed["agents"]
                .as_array()?
                .iter()
                .filter(|agent| agent["chat"] == CHAT);
            let named = carry.next()?["process_key"] == launched["process_key"];
            (named && carry.next().is_none()).then_some(())
        },
    );
    wait(
        || format!("A shows mac's checkout: {:?}", place(&a, "mac")),
        || place(&a, "mac").filter(|place| place["checkout"] == into.to_str().unwrap()),
    );

    // A second launch there goes into the session the first made.
    let sessions = mac.tmux(&["list-sessions", "-F", "#{session_name}"]);
    let before = agents(&mac).len();
    let again = a.owner(
        "create_agent",
        json!({"provider": "fixture", "project_id": ID, "place": "mac"}),
    );
    assert!(!again["pane"].is_null(), "{again}");
    assert_ne!(again["pane"], launched["pane"], "{again}");
    wait(
        || format!("the second launch starts: {:?}", agents(&mac)),
        || (agents(&mac).len() == before + 1).then_some(()),
    );
    assert_eq!(
        mac.tmux(&["list-sessions", "-F", "#{session_name}"]),
        sessions
    );

    // A's own record holds mac's checkout, as the coordinator syncs it: a listing
    // shows it sooner, from mac itself.
    let record = a.state().join("projects.json");
    wait(
        || format!("A's record has mac's checkout: {:?}", project(&a)),
        || {
            std::fs::read_to_string(&record)
                .is_ok_and(|text| text.contains(into.to_str().unwrap()))
                .then_some(())
        },
    );

    // mac gone: still a place, refused while it does not answer, its checkout named.
    mac.0.kill().unwrap();
    let gone = wait(
        || format!("A shows mac unreachable: {:?}", place(&a, "mac")),
        || {
            place(&a, "mac").filter(|place| {
                place["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.starts_with("worker_unreachable:"))
            })
        },
    );
    assert_eq!(gone["clonable"], false, "{gone}");
    assert_eq!(
        gone["checkout"],
        into.to_str().unwrap(),
        "{gone}: {:?}",
        project(&a)
    );
    assert_eq!(gone["os"], std::env::consts::OS, "{gone}");
    assert_eq!(gone["kind"], "host", "{gone}");
    let fleet = a.call("fleet_resources", json!({}));
    assert!(
        fleet["workers"]
            .as_array()
            .unwrap()
            .contains(&json!({"id": mac_id, "name": "mac", "unreachable": true})),
        "{fleet}"
    );

    // mac removed from the fleet: no place any more, with nothing else changed.
    coordinator.call("coordinator_remove", json!({"id": mac_id}));
    wait(
        || format!("A offers mac no more: {:?}", place(&a, "mac")),
        || place(&a, "mac").is_none().then_some(()),
    );
}
