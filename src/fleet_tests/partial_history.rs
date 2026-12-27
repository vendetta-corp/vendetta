//! `list_history` of a worker's own keys says when a worker that may hold one
//! under the same key did not give all it has; and what ran on a worker while its link was down is
//! in it once the link is back.

use super::*;

#[test]
fn own_keys_no_worker_lists_are_incomplete_while_one_may_hold_them() {
    timers(&[("COORDINATOR_POLL", "200")]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let other = StandIn::join(&coordinator, "other");
    // Each ask names another key, so none is served a kept answer.
    let asks = std::cell::Cell::new(0);
    let says = |what: &str, incomplete: bool| {
        wait(
            || format!("{what}: incomplete is not {incomplete}"),
            || {
                asks.set(asks.get() + 1);
                let key = vendetta_protocol::serialized_key(
                    "conversation",
                    &["omp", &format!("session-{}", asks.get())],
                );
                let listing = a.call("list_history", json!({"conversation_keys": [key]}));
                ((listing["incomplete"] == true) == incomplete).then_some(())
            },
        );
    };
    let answering = |history: fn() -> Result<Value>| -> Answer {
        Arc::new(move |method, _| match method {
            "list_agents" => Ok(json!({"agents": []})),
            "list_history" => history(),
            _ => bail!("The stand-in serves no {method}"),
        })
    };
    let whole = other.link(&coordinator, answering(|| Ok(json!({"entries": []}))));
    whole
        .call("projects_sync", json!({"places": [{"place": "host"}]}))
        .unwrap();
    says("with every worker answering", false);
    whole.close();
    says("with one not linked", true);
    let failing = other.link(&coordinator, answering(|| bail!("Still starting")));
    says("with one failing to list", true);
    failing.close();
    let _unread = other.link(
        &coordinator,
        answering(|| Ok(json!({"entries": [], "incomplete": true}))),
    );
    says("with one that could not read all it has", true);
}

/// An app opens the chat of a conversation it never saw running by this entry
/// (`crates/chat-router/src/missed.rs`): nobody asked its worker for anything meanwhile.
#[test]
fn a_conversation_that_ran_while_its_workers_link_was_down_is_listed_as_seen_there() {
    timers(&[("COORDINATOR_POLL", "200")]);
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    // B dials through the relay the test cuts; A past it.
    let id = b.join(&coordinator, "b");
    a.0.enroll(
        &coordinator.direct,
        &coordinator.invite("a"),
        Some("a"),
        &[],
    )
    .unwrap();
    a.0.linked_to(&coordinator.world, "a");
    coordinator.cut();
    let agent = b.0.start_agent(&b.0.dir, "meanwhile");
    b.0.reply(&agent, "Done.");
    b.0.status(&agent, json!({"state": "idle"}));
    let own = vendetta_protocol::conversation_key("", "fixture", 0, "", "meanwhile");
    wait(
        || "b's worker lists it".into(),
        || {
            let created = b.0.run(vendetta_agents::agents::created::current);
            created.contains_key(&own).then_some(())
        },
    );
    agent.kill();
    coordinator.restore();
    b.0.linked_to(&coordinator.world, "b");
    let key = vendetta_protocol::worker_key(&id, &own).unwrap();
    let entry = wait(
        || format!("{} has {key}, ended", a.call("list_history", json!({}))),
        || {
            let listed = a.call("list_history", json!({}));
            let mut entries = listed["entries"].as_array()?.iter();
            let ended = |entry: &&Value| entry["exited"] == true;
            let entry = entries.find(|entry| entry["conversation_key"] == key.as_str());
            entry.filter(ended).cloned()
        },
    );
    assert_eq!(entry["observed"], true, "{entry}");
}
