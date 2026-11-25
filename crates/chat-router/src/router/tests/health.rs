//! What the tick says when messaging is blocked, and what never blocks it: one conversation
//! that cannot reconcile is troubled on its own while the others go on.

use super::*;

#[test]
fn a_blocked_tick_names_its_sources_and_their_first_errors() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().fail_discovery = true;
    let said = format!("{:#}", router.tick().unwrap_err());
    // The source, the withheld control error, and its safe category and caller.
    assert!(
        said.contains("(discovery: Agent control operation failed"),
        "{said}"
    );
    assert!(said.contains(" at targets.rs:"), "{said}");
    harness.lock().fail_discovery = false;
    router.tick().unwrap();
}

#[test]
fn one_conversation_that_cannot_reconcile_is_troubled_until_it_can_and_messaging_stays_available() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().agents[0]["provider"] = json!("gemini");
    router.tick().unwrap();
    // Its snapshot changes while it is read: that chat cannot reconcile this tick.
    harness.lock().agents[0]["state"] = json!("idle");
    let mut changed = harness.lock().agents.clone();
    changed[0]["state"] = json!("approval");
    harness.lock().after_read = Some(changed);
    router.tick().unwrap();
    let key = router.state.topics[0].conversation_key.clone();
    assert!(router.troubled.contains_key(&key));
    // Once it reads steadily, it is no longer troubled.
    harness.lock().after_read = None;
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(!router.troubled.contains_key(&key), "{:?}", router.troubled);
}

/// A person's state validated as their app's router loads it, read in place and never
/// written: `VENDETTA_CHECK_STATE=PATH cargo test -p vendetta-chat-router --features testing
/// --lib -- --ignored a_person_s_state --nocapture`. Prints only the check that fails and the
/// first topic it fails at, never the state's text.
#[test]
#[ignore]
fn a_person_s_state_validates_as_the_app_loads_it() {
    let Some(path) = std::env::var_os("VENDETTA_CHECK_STATE") else {
        return;
    };
    let read = || -> State { serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap() };
    let state = read();
    match state.validate_scope("app", "native", "owner", true, true, None) {
        Ok(()) => println!("validation: ok"),
        Err(error) => {
            println!("validation: {error:#}");
            for count in 1..=state.topics.len() {
                let mut first = read();
                first.topics.truncate(count);
                if first
                    .validate_scope("app", "native", "owner", true, true, None)
                    .is_err()
                {
                    println!("fails from topic {}", count - 1);
                    break;
                }
            }
        }
    }
}

#[test]
fn a_conversation_whose_replies_cannot_be_read_stays_troubled_until_a_read_succeeds() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    router.tick().unwrap();
    let key = router.state.topics[0].conversation_key.clone();
    harness.lock().refuse_reads = Some("An assistant reply may attach at most ten images".into());
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(router.troubled.contains_key(&key), "{:?}", router.troubled);
    // A tick that syncs it without reading its replies does not clear it.
    router.trouble(&key, None);
    assert!(router.troubled.contains_key(&key));
    // A read that succeeds does.
    harness.lock().refuse_reads = None;
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(!router.troubled.contains_key(&key), "{:?}", router.troubled);
}
