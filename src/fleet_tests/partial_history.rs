//! `list_history` of a worker's own keys says when a worker that may hold one
//! under the same key did not give all it has.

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
