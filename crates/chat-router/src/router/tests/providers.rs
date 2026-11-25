//! Each provider's exact routing, transcripts versus terminal snapshots, and running input.

use super::*;

#[test]
fn every_provider_routes_to_its_exact_topic_and_survives_restart() {
    let (directory, harness, mut router) = fixture("idle");
    let providers = ["omp", "codex", "claude", "opencode", "gemini", "aider"];
    harness.lock().agents = providers
        .iter()
        .map(|provider| {
            let mut value = agent("idle");
            value["provider"] = json!(provider);
            value["id"] = json!(format!("{provider}-handle"));
            value["process_key"] = json!(format!("{provider}-process"));
            value["conversation_key"] = json!(format!("{provider}-conversation"));
            if matches!(*provider, "gemini" | "aider") {
                value["session_id"] = json!("");
                value["conversation_key"] = value["process_key"].clone();
            }
            value
        })
        .collect();
    router.tick().unwrap();
    let bindings: Vec<_> = router
        .state
        .topics
        .iter()
        .map(|topic| (topic.provider.clone(), topic.destination.clone().unwrap()))
        .collect();
    for (sequence, (provider, destination)) in bindings.iter().enumerate() {
        harness.lock().updates.push((
            sequence as i64,
            format!("prompt for {provider}"),
            destination.clone(),
            true,
        ));
    }
    router.tick().unwrap();
    let calls = mutations(&harness);
    assert_eq!(calls.len(), providers.len());
    for provider in providers {
        assert!(calls.iter().any(|(name, args)| name == "send_message"
            && args["id"] == format!("{provider}-handle")
            && args["text"] == format!("prompt for {provider}")));
    }
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), providers.len());
    assert_eq!(harness.lock().creates, providers.len());
    assert_eq!(
        router
            .state
            .topics
            .iter()
            .map(|topic| (topic.provider.clone(), topic.destination.clone().unwrap()))
            .collect::<Vec<_>>(),
        bindings
    );
}

#[test]
fn codex_uses_completed_replies_not_terminal_snapshots() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().agents[0]["provider"] = json!("codex");
    router.tick().unwrap();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch(
            "done",
            &[("codex-final", "**Codex completed reply**")],
            false,
        ),
    );
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["**Codex completed reply**"]);
    assert!(!harness.lock().sent.iter().any(|message| {
        message["text"]
            .as_str()
            .unwrap()
            .contains("UNTRUSTED TERMINAL DATA")
    }));
}

#[test]
fn terminal_providers_deliver_observed_completion_once_without_startup_replay() {
    for provider in ["opencode", "gemini", "aider"] {
        let (directory, harness, mut router) = fixture("unknown");
        harness.lock().agents[0]["provider"] = json!(provider);
        router.tick().unwrap();
        harness.lock().agents[0]["state"] = json!("idle");
        harness.lock().agents[0]["updated_ms"] = json!(1);
        router.tick().unwrap();
        assert!(!harness.lock().sent.iter().any(|message| {
            message["text"]
                .as_str()
                .unwrap()
                .contains("UNTRUSTED TERMINAL DATA")
        }));
        // A quick turn can finish between scans without a visible running state.
        harness.lock().agents[0]["updated_ms"] = json!(2);
        router.tick().unwrap();
        let snapshots = |harness: &Arc<Mutex<Harness>>| {
            harness
                .lock()
                .sent
                .iter()
                .filter(|message| {
                    message["text"]
                        .as_str()
                        .unwrap()
                        .contains("UNTRUSTED TERMINAL DATA")
                })
                .cloned()
                .collect::<Vec<_>>()
        };
        let delivered = snapshots(&harness);
        assert_eq!(delivered.len(), 1, "{provider}");
        assert_eq!(delivered[0]["markdown"], false);
        assert!(
            delivered[0]["text"]
                .as_str()
                .unwrap()
                .contains("not a parsed assistant reply")
        );
        drop(router);
        let mut router = reopen(&directory, &harness);
        router.tick().unwrap();
        assert_eq!(snapshots(&harness), delivered);
        // A resumed process establishes its own baseline, not a completion.
        {
            let mut fixture = harness.lock();
            fixture.agents[0]["id"] = json!("resumed-agent");
            fixture.agents[0]["process_key"] = json!("resumed-process");
            fixture.agents[0]["updated_ms"] = json!(3);
        }
        router.tick().unwrap();
        assert_eq!(snapshots(&harness), delivered);
        harness.lock().agents[0]["updated_ms"] = json!(4);
        router.tick().unwrap();
        assert_eq!(snapshots(&harness).len(), 2, "{provider}");
    }
}

#[test]
fn running_text_is_submitted_once_without_interrupting() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    router.state.topics[0].cursor = None;
    update(
        &mut router,
        &harness,
        1,
        "Continue with this additional instruction.",
        false,
    );
    router.tick().unwrap();
    router.tick().unwrap();
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "send_message");
    assert_eq!(
        sent[0].1["text"],
        "Continue with this additional instruction."
    );
}

#[test]
fn terminal_snapshot_races_and_unknown_states_do_not_authorize_input() {
    for state in ["approval", "unknown"] {
        let (_directory, harness, mut router) = fixture(state);
        harness.lock().agents[0]["provider"] = json!("gemini");
        router.tick().unwrap();
        update(&mut router, &harness, 1, "must not send", false);
        router.tick().unwrap();
        assert!(mutations(&harness).is_empty());
    }
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().agents[0]["provider"] = json!("gemini");
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("idle");
    let mut changed = harness.lock().agents.clone();
    changed[0]["state"] = json!("approval");
    harness.lock().after_read = Some(changed);
    // That conversation is troubled; messaging stays available.
    router.tick().unwrap();
    assert!(!router.troubled.is_empty());
    assert!(!harness.lock().sent.iter().any(|message| {
        message["text"]
            .as_str()
            .unwrap()
            .contains("UNTRUSTED TERMINAL DATA")
    }));
}
