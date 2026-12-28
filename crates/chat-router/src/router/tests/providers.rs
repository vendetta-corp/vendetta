//! Each provider's exact routing, transcripts versus terminal snapshots, and running input.

use super::*;

#[test]
fn every_provider_routes_to_its_exact_topic_and_survives_restart() {
    let (directory, harness, mut router) = fixture("idle");
    let providers = ["omp", "codex", "claude", "opencode", "agy"];
    harness.lock().agents = providers
        .iter()
        .map(|provider| {
            let mut value = agent("idle");
            value["provider"] = json!(provider);
            value["id"] = json!(format!("{provider}-handle"));
            value["process_key"] = json!(format!("{provider}-process"));
            value["conversation_key"] = json!(format!("{provider}-conversation"));
            if *provider == "agy" {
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
    let provider = "agy";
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
        harness.lock().agents[0]["provider"] = json!("agy");
        router.tick().unwrap();
        update(&mut router, &harness, 1, "must not send", false);
        router.tick().unwrap();
        assert!(mutations(&harness).is_empty());
    }
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().agents[0]["provider"] = json!("agy");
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

/// OpenCode's start screen shows no conversation: the first message begins one, whose reply may be
/// written before its chat is known to be that conversation's.
#[test]
fn a_chat_with_no_conversation_yet_takes_the_message_that_starts_one_and_misses_no_reply() {
    let (_directory, harness, mut router) = fixture("idle");
    let mut unnamed = agent("idle");
    unnamed["provider"] = json!("opencode");
    unnamed["session_id"] = json!("");
    unnamed["conversation_key"] = json!("process-a");
    harness.lock().agents = vec![unnamed.clone()];
    router.tick().unwrap();
    update(&mut router, &harness, 1, "the first", false);
    router.tick().unwrap();
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].1["text"], "the first");
    unnamed["session_id"] = json!("session-a");
    unnamed["conversation_key"] = json!("conversation-a");
    harness.lock().agents = vec![unnamed];
    router.tick().unwrap();
    // It is read from the start of its agent, not from where its transcript ends now.
    assert_eq!(
        router.state.topics[0].cursor.as_deref(),
        Some("since-start")
    );
}

#[test]
fn a_chat_whose_terminal_runs_without_the_plugin_says_so_once() {
    let (directory, harness, mut router) = fixture("unknown");
    let told = |harness: &Arc<Mutex<Harness>>| {
        let sent = &harness.lock().sent;
        let texts = sent.iter().filter_map(|message| message["text"].as_str());
        texts
            .filter(|text| text.contains("Run `vendetta install opencode`"))
            .count()
    };
    {
        let mut harness = harness.lock();
        harness.agents[0]["provider"] = json!("opencode");
        harness.agents[0]["session_id"] = json!("");
        harness.agents[0]["conversation_key"] = json!("process-a");
    }
    router.tick().unwrap();
    // One that just started may still load it.
    assert_eq!((told(&harness), router.state.topics.len()), (0, 1));
    let lasts = |router: &mut Router| {
        for since in router.unknown_since.values_mut() {
            *since = Instant::now() - UNKNOWN_GRACE;
        }
    };
    lasts(&mut router);
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(told(&harness), 1);
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    lasts(&mut router);
    router.tick().unwrap();
    assert_eq!(told(&harness), 1, "a restart says it no second time");
}

#[test]
fn a_chat_whose_terminal_has_an_older_plugin_says_so_once_a_turn_left_no_transcript() {
    let told = |harness: &Arc<Mutex<Harness>>| {
        let sent = &harness.lock().sent;
        let texts = sent.iter().filter_map(|message| message["text"].as_str());
        texts
            .filter(|text| text.contains("Run `vendetta install opencode`"))
            .count()
    };
    let lasts = |router: &mut Router| {
        for since in router.unwritten_since.values_mut().flatten() {
            *since = Instant::now() - UNKNOWN_GRACE;
        }
    };
    for unwritten in [true, false] {
        let (_directory, harness, mut router) = fixture("idle");
        harness.lock().agents[0]["provider"] = json!("opencode");
        harness.lock().unwritten = unwritten;
        router.tick().unwrap();
        // One saved as unsupported before was told nothing.
        router.state.topics[0].supported = Some(false);
        // Nothing was said in it yet, so it has none.
        assert!(router.unwritten_since.is_empty());
        harness.lock().agents[0]["state"] = json!("running");
        router.tick().unwrap();
        assert_eq!(told(&harness), 0);
        for _ in 0..2 {
            lasts(&mut router);
            router.tick().unwrap();
        }
        assert_eq!(told(&harness), usize::from(unwritten));
    }
}
