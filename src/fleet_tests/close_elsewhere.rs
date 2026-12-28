//! A project file's agent placed on another worker is stopped, named and deleted
//! alike from each computer: A runs the file, B its agent, and C neither. A stop
//! lasts until someone starts the agent again, though A was off when it was made,
//! or never comes back and B runs the file from then on.

use super::reopen_elsewhere::{gone, live, writer};
use super::*;
use vendetta_agents::agents::bindings;

const FILE: &str = "[agents.writer]\nprovider = \"fixture\"\non = { place = \"b\" }\n";

#[test]
fn a_declared_agent_on_another_worker_stays_stopped_wherever_it_is_closed() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("AGENT_SCAN", "250"),
        ("PROJECT_READ", "500"),
        ("PROJECT_FETCH", "500"),
        ("SANDBOX_GONE", "300"),
    ]);
    // SAFETY: as in `timers`.
    unsafe { std::env::set_var("VENDETTA_TEST_FAST_RESTARTS", "1") };
    let forge = Forge::new();
    let url = forge.repo("team/shop", &[("vendetta.toml", FILE)]);
    let coordinator = Coordinator::start("");
    let [a, b] = ["a", "b"].map(|name| Worker::with_tmux(name, Some(&forge), |_| String::new()));
    let c = Worker::start("c", "");
    let checkouts = [&a, &b].map(|worker| worker.0.dir.join("shop"));
    let a_id = a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    c.join(&coordinator, "c");
    for (worker, checkout) in [(&a, &checkouts[0]), (&b, &checkouts[1])] {
        forge.clone(&url, checkout);
        worker.owner(
            "create_agent",
            json!({"provider": "fixture", "cwd": checkout}),
        );
    }
    wait(
        || "A offers place b".into(),
        || {
            a.call("list_projects", json!({}))["projects"]
                .as_array()?
                .iter()
                .flat_map(|project| project["places"].as_array().into_iter().flatten())
                .any(|place| place["place"] == "b")
                .then_some(())
        },
    );
    let folder = checkouts[0].to_str().unwrap();
    let known = super::reopen_elsewhere::declared(&a, folder);
    let (at, own) = vendetta_protocol::worker_identity(&known).unwrap();
    assert_eq!(at, b_id);
    let callers = [&a, &b, &c].map(|worker| worker.0.start_agent(&worker.0.dir, "caller"));
    let asks = [(&a, &known[..]), (&b, own), (&c, &known[..])];
    for (worker, key) in asks {
        wait(
            || format!("{key} is listed as declared"),
            || {
                let listed = worker.call("list_agents", json!({}));
                let there = listed["agents"].as_array()?.iter();
                let there = { there }.any(|agent| agent["conversation_key"] == key);
                (there && worker.0.run(|| bindings::is_declared(key, ""))).then_some(())
            },
        );
    }

    let running = || live(&b, own).map(|agent| agent["process_key"].clone());
    for ((worker, key), caller) in asks.into_iter().zip(&callers) {
        let ask = |method: &str, args: Value| worker.0.as_agent(caller, method, args);
        let before = running();
        let named = ask("rename_agent", json!({"id": key, "name": "Other"})).unwrap_err();
        assert!(format!("{named:#}").contains("named_in_file"), "{named:#}");
        let idle = ask(
            "close_idle_agent",
            json!({"id": key, "activity_key": "another"}),
        );
        assert_eq!(idle.unwrap()["rejected"], true);
        // Its manager here may not delete it either.
        let manager = caller.key();
        worker.owner(
            "assign_agents",
            json!({"manager": manager, "members": [key]}),
        );
        let deleted = ask("delete_agent", json!({"agent": key})).unwrap();
        assert_eq!(
            deleted["reason"],
            vendetta_protocol::rpc::teams::DECLARED,
            "{deleted}"
        );
        worker.owner(
            "release_agents",
            json!({"manager": manager, "agents": [key]}),
        );
        assert_eq!(running(), before);

        let closed = ask("close_agent", json!({"id": key})).unwrap();
        assert_eq!(closed["terminated"], true, "{closed}");
        writer(&a, folder, "paused");
        gone(&asks);
        // So a message that waited there doesn't start it, wherever it was closed.
        let past = b.call("list_history", json!({"conversation_key": own}));
        assert_eq!(past["entries"][0]["closed"], true, "{past}");
        // A has seen it gone, and leaves it.
        writer(&a, folder, "paused");
        assert_eq!(running(), None);
        // Its folder is the file's to say, whichever computer has that.
        let moved = json!({"id": key, "cwd": worker.0.dir});
        let said = worker.try_owner("resume_agent", moved).unwrap_err();
        assert!(format!("{said:#}").contains("declared: "), "{said:#}");
        writer(&a, folder, "paused");
        ask("resume_agent", json!({"id": key})).unwrap();
        writer(&a, folder, "running");
    }

    // A off, it is stopped the same. B keeps that on disk until A asks.
    let (mut a, mut b) = (a, b);
    for from_b in [true, false] {
        a.0.stop_now().unwrap();
        let (worker, key, caller) = if from_b {
            (&b, own, &callers[1])
        } else {
            (&c, &known[..], &callers[2])
        };
        let closed = worker
            .0
            .as_agent(caller, "close_agent", json!({"id": key}))
            .unwrap();
        assert_eq!(closed["terminated"], true, "{closed}");
        gone(&[(&b, own), (&c, &known[..])]);
        b = b.restart();
        a = a.restart();
        writer(&a, folder, "paused");
        assert_eq!(live(&b, own), None);
        a.owner("start_declared", json!({"folder": folder, "id": "writer"}));
        writer(&a, folder, "running");
    }

    // Started since, one that ends by itself is resumed.
    let process = |agent: &Value| agent["process_key"].clone();
    let before = wait(|| "it runs on B".into(), || live(&b, own));
    b.0.agent_at(before["pid"].as_u64().unwrap() as u32).kill();
    wait(
        || "it runs again".into(),
        || live(&b, own).filter(|agent| process(agent) != process(&before)),
    );

    // A never comes back: B takes the file over, and what was closed meanwhile.
    writer(&a, folder, "running");
    a.0.stop_now().unwrap();
    let closed = b.0.as_agent(&callers[1], "close_agent", json!({"id": own}));
    assert_eq!(closed.unwrap()["terminated"], true);
    gone(&[(&b, own)]);
    coordinator.call("coordinator_remove", json!({"id": a_id}));
    writer(&b, checkouts[1].to_str().unwrap(), "paused");
    assert_eq!(live(&b, own), None);
}
