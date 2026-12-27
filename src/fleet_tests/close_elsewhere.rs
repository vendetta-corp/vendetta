//! A project file's agent placed on another worker is stopped, named and deleted
//! alike from each computer: A runs the file, B its agent, and C neither. A stop
//! lasts until someone starts the agent again, and while A cannot be told of it
//! nothing is stopped.

use super::reopen_elsewhere::{gone, live, writer};
use super::*;
use vendetta_agents::agents::{bindings, stopping};
use vendetta_protocol::rpc::agents::EndedBy;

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
    let forge = Forge::new();
    let url = forge.repo("team/shop", &[("vendetta.toml", FILE)]);
    let coordinator = Coordinator::start("");
    let [a, b] = ["a", "b"].map(|name| Worker::with_tmux(name, Some(&forge), |_| String::new()));
    let c = Worker::start("c", "");
    let checkouts = [&a, &b].map(|worker| worker.0.dir.join("shop"));
    a.join(&coordinator, "a");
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
        // A has seen it gone, and leaves it.
        writer(&a, folder, "paused");
        assert_eq!(running(), None);
        ask("resume_agent", json!({"id": key})).unwrap();
        writer(&a, folder, "running");
    }

    // One B's worker stopped without telling A, as on a host another made.
    let stopped = live(&b, own).unwrap();
    b.0.run(|| {
        stopping::set_ended(
            stopped["process_key"].as_str().unwrap(),
            Some(EndedBy::Stopped),
        );
    });
    b.0.agent_at(stopped["pid"].as_u64().unwrap() as u32).kill();
    writer(&a, folder, "paused");
    a.owner("start_declared", json!({"folder": folder, "id": "writer"}));
    writer(&a, folder, "running");

    // A off, it can't be told: B and C say so, and stop nothing.
    let before = wait(|| "it runs on B".into(), running);
    drop(a);
    for ((worker, key), caller) in [(&b, own), (&c, &known[..])].into_iter().zip(&callers[1..]) {
        let closed = worker
            .0
            .as_agent(caller, "close_agent", json!({"id": key}))
            .unwrap_err();
        let said = format!("{closed:#}");
        assert!(
            said.contains("declared: a runs") && said.contains("nothing was stopped"),
            "{said}"
        );
        assert_eq!(running(), Some(before.clone()));
    }
}
