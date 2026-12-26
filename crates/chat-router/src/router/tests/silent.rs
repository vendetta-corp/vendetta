//! Agents of a sandbox that hangs: its reads hold up no other chat, and what
//! the owner sends them is always tried.

use super::*;

/// How many reads `agent` was asked for since `from`.
fn reads(harness: &Arc<Mutex<Harness>>, agent: &str, from: usize) -> usize {
    harness.lock().calls[from..]
        .iter()
        .filter(|(name, args)| super::super::is_observation(name) && args["id"] == agent)
        .count()
}

#[test]
fn agents_of_a_place_that_hangs_are_left_alone_and_the_others_read_on() {
    let (_directory, harness, mut router) = platform_fixture("idle", false);
    let own = harness.lock().agents[0].clone();
    let there = |pid: u32| {
        let mut agent = super::sandbox_agents::sandbox_agent("idle", pid);
        let session = format!("session-{pid}");
        let conversation =
            vendetta_protocol::conversation_key("boot", "claude", pid, "9", &session);
        agent["session_id"] = json!(session);
        agent["conversation_key"] =
            json!(vendetta_protocol::sandbox_key("groceries", &conversation).unwrap());
        agent
    };
    harness.lock().agents = vec![own.clone(), there(170), there(171), there(172)];
    router.tick().unwrap();
    router.tick().unwrap();
    let theirs = ["sandbox-170", "sandbox-171", "sandbox-172"];
    let from = harness.lock().calls.len();
    router.tick().unwrap();
    for id in theirs {
        assert!(reads(&harness, id, from) > 0, "{id}");
    }

    // No read of theirs is answered: two are tried, and then none for a while.
    router.silent.slow = Duration::ZERO;
    harness.lock().silent = theirs.map(str::to_owned).into();
    let from = harness.lock().calls.len();
    for _ in 0..5 {
        router.tick().unwrap();
    }
    let asked: usize = theirs.iter().map(|id| reads(&harness, id, from)).sum();
    assert_eq!(asked, 2);
    assert!(reads(&harness, own["id"].as_str().unwrap(), from) >= 5);

    // It works again, and the owner writes before it is tried.
    harness.lock().silent.clear();
    let from = harness.lock().calls.len();
    let destination = router
        .state
        .topics
        .iter()
        .find(|topic| topic.conversation_key.contains("session-172"))
        .and_then(|topic| topic.destination.clone())
        .unwrap();
    let mut incoming = rich_update(1, destination);
    incoming.text = Some("Are you there?".into());
    harness.lock().rich_updates.push(incoming);
    router.tick().unwrap();
    let sent = mutations(&harness);
    assert_eq!(sent.last().unwrap().1["text"], "Are you there?");
    assert_eq!(sent.last().unwrap().1["id"], "sandbox-172");
    assert!(reads(&harness, "sandbox-172", from) > 0);
}
