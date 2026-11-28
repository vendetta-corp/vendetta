//! Topic names: status symbols, archiving, renames and their uncertain intents.

use super::*;

#[test]
fn completion_changes_title_without_input_or_readiness_notice() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    assert!(router.state.topics[0].name.starts_with("▶ "));
    let notices = harness.lock().sent.len();
    harness.lock().agents[0]["state"] = json!("input");
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.last().unwrap(), "✓ project / Worker");
    assert_eq!(harness.lock().sent.len(), notices);
    harness.lock().agents[0]["state"] = json!("idle");
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.len(), 1);
    assert_eq!(harness.lock().sent.len(), notices);
    assert!(harness.lock().updates.is_empty());
}

#[test]
fn a_starting_agent_shows_it_in_its_topic_name() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("unknown");
    harness.lock().agents[0]["starting"] = json!(true);
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.last().unwrap(), "◌ project / Worker");
    assert_eq!(
        crate::app_wire::parse_name("◌ project / Worker"),
        (crate::app_wire::TopicState::Starting, "project / Worker")
    );
}

#[test]
fn an_untitled_agent_keeps_its_topic_name() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    harness.lock().agents[0]["title"] = json!("");
    harness.lock().agents[0]["state"] = json!("idle");
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.last().unwrap(), "✓ project / Worker");
}

#[test]
fn archived_topic_replaces_stale_status_once_and_reactivates() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone();
    router.state.topics[0].name = "▶ project / Worker".into();
    router.state.topics[0].closed = true;
    harness.lock().agents.clear();
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed, ["■ project / Worker"]);
    harness.lock().agents = vec![agent("input")];
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.last().unwrap(), "✓ project / Worker");
    assert_eq!(router.state.topics[0].destination, destination);
    assert!(!router.state.topics[0].closed);
}

#[test]
fn exited_agent_archives_its_topic_silently() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let sent = harness.lock().sent.len();
    harness.lock().agents.clear();
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(router.state.topics[0].closed);
    assert!(harness.lock().renamed.is_empty());
    let after = harness.lock().sent.len();
    assert_eq!(after, sent, "{:?}", sent_text(&harness));
}

#[test]
fn exited_topic_takes_the_name_its_owner_gave_the_conversation() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let key = router.state.topics[0].conversation_key.clone();
    harness.lock().agents.clear();
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(harness.lock().renamed.is_empty());
    harness.lock().history = vec![
        json!({"conversation_key": key, "title": "Worker", "named": false}),
        json!({"conversation_key": "other", "title": "Elsewhere", "named": true}),
    ];
    router.tick().unwrap();
    assert!(harness.lock().renamed.is_empty());
    harness.lock().history =
        vec![json!({"conversation_key": key, "title": "Coach", "named": true})];
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed, ["■ project / Coach"]);
}

#[test]
fn exited_idle_agent_shows_exited_where_renames_are_silent() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().silent_renames = true;
    router.tick().unwrap();
    let sent = harness.lock().sent.len();
    harness.lock().agents.clear();
    router.tick().unwrap();
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(router.state.topics[0].closed);
    assert_eq!(harness.lock().renamed, ["■ project / Worker"]);
    assert_eq!(harness.lock().sent.len(), sent, "{:?}", sent_text(&harness));
}

#[test]
fn a_topic_seen_again_says_resumed_only_when_another_process_took_it_back() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let resumed = |harness: &Arc<Mutex<Harness>>| {
        sent_text(harness)
            .iter()
            .filter(|text| text.contains("Agent resumed in this conversation"))
            .count()
    };
    // The same process again, as after the worker restarted: nothing resumed.
    router.state.topics[0].closed = true;
    router.tick().unwrap();
    assert!(!router.state.topics[0].closed);
    assert_eq!(resumed(&harness), 0, "{:?}", sent_text(&harness));
    // A new process took the conversation back.
    router.state.topics[0].closed = true;
    router.state.topics[0].process_key = "the-exited-process".into();
    router.tick().unwrap();
    assert!(!router.state.topics[0].closed);
    assert_eq!(resumed(&harness), 1, "{:?}", sent_text(&harness));
}

#[test]
fn brief_unknown_state_keeps_the_topic_quiet() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let name = router.state.topics[0].name.clone();
    let sent = harness.lock().sent.len();
    harness.lock().agents = vec![agent("unknown")];
    let _ = router.tick();
    let _ = router.tick();
    assert_eq!(router.state.topics[0].name, name);
    let after = harness.lock().sent.len();
    assert_eq!(after, sent, "{:?}", sent_text(&harness));
    let key = router.unknown_since.keys().next().unwrap().clone();
    router
        .unknown_since
        .insert(key, Instant::now() - UNKNOWN_GRACE);
    let _ = router.tick();
    assert_eq!(router.state.topics[0].name, "○ project / Worker");
    // Its name says so; nothing is posted into the topic.
    assert_eq!(harness.lock().sent.len(), sent, "{:?}", sent_text(&harness));
}

#[test]
fn switched_conversation_loses_old_running_marker_without_rebinding() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone();
    let mut replacement = agent("input");
    replacement["id"] = json!("replacement");
    replacement["conversation_key"] = json!("different-conversation");
    replacement["session_id"] = json!("different-session");
    replacement["title"] = json!("Different task");
    harness.lock().agents = vec![replacement];
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].name, "○ project / Worker");
    assert_eq!(router.state.topics[0].destination, destination);
    assert!(!router.state.topics[0].closed);
    update(
        &mut router,
        &harness,
        1,
        "must not reach the new conversation",
        false,
    );
    let _ = router.tick();
    assert!(mutations(&harness).is_empty());
    harness.lock().agents = vec![agent("input")];
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].name, "✓ project / Worker");
}

#[test]
fn leading_status_preserves_unicode_title_limit() {
    let mut value = agent("running");
    value["project"] = json!("p");
    value["title"] = json!("🚀".repeat(100));
    let agent: Agent = serde_json::from_value(value).unwrap();
    let name = topic_name(&agent, false);
    assert!(name.starts_with("▶ p / "));
    assert_eq!(name.encode_utf16().count(), 128);
    assert!(name.ends_with('🚀'));
}

#[test]
fn topic_rename_compares_visible_name_and_survives_restart() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().agents[0]["title"] = json!("Worker \t\n");
    router.tick().unwrap();
    assert!(harness.lock().renamed.is_empty());
    harness.lock().agents[0]["title"] = json!("New title");
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.len(), 1);
    drop(router);
    let mut router = reopen(&directory, &harness);
    harness.lock().agents[0]["title"] = json!("New title ");
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.len(), 1);
}

#[test]
fn uncertain_rename_routes_input_and_final_replies_once_across_restart() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let confirmed = router.state.topics[0].name.clone();
    {
        let mut harness = harness.lock();
        harness.agents[0]["title"] = json!("New title");
        harness.rename_outcomes.push_back(RenameOutcome::Uncertain);
        harness.batches.insert(
            Some("baseline".into()),
            batch("finished", &[("reply", "final reply")], false),
        );
    }
    update(&mut router, &harness, 1, "private prompt", false);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(replies(&harness), ["final reply"]);
    assert_eq!(router.state.topics[0].name, confirmed);
    assert!(router.state.topics[0].pending.is_none());
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    resumed.tick().unwrap();
    resumed.state.topics[0].rename_after_ms = Some(0);
    resumed.tick().unwrap();
    resumed.tick().unwrap();
    assert_eq!(harness.lock().renamed, ["✓ project / New title"]);
    assert_eq!(harness.lock().confirmed_names, ["✓ project / New title"]);
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(replies(&harness), ["final reply"]);
    update(&mut resumed, &harness, 2, "/agents", false);
    resumed.tick().unwrap();
    assert!(harness.lock().sent.iter().any(|message| {
        message["text"].as_str().is_some_and(|text| {
            text.contains("topic title uncertain") && !text.contains("private prompt")
        })
    }));
}

#[test]
fn unknown_rename_target_never_reads_or_replays_and_lifecycle_continues() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    router.state.topics[0].rename = Some(RenameIntent { name: None });
    router.save().unwrap();
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    {
        let mut harness = harness.lock();
        harness.agents[0]["id"] = json!("replacement");
        harness.agents[0]["process_key"] = json!("replacement-process");
        harness.agents[0]["title"] = json!("Changed title");
    }
    update(&mut resumed, &harness, 1, "new owner input", false);
    resumed.tick().unwrap();
    assert_eq!(mutations(&harness)[0].1["id"], "replacement");
    assert_eq!(resumed.state.topics[0].process_key, "replacement-process");
    harness.lock().agents.clear();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("reply", "last reply")], false),
    );
    resumed.tick().unwrap();
    resumed.tick().unwrap();
    assert!(resumed.state.topics[0].closed);
    assert_eq!(replies(&harness), ["last reply"]);
    harness.lock().agents.push(agent("idle"));
    resumed.tick().unwrap();
    assert!(!resumed.state.topics[0].closed);
    assert!(harness.lock().renamed.is_empty());
    assert!(harness.lock().confirmed_names.is_empty());
    let persisted: Value =
        serde_json::from_slice(&fs::read(directory.path().join("state.json")).unwrap()).unwrap();
    assert_eq!(persisted["topics"][0]["rename"], json!({"name":null}));
    assert!(persisted["topics"][0]["pending"].is_null());
}

#[test]
fn confirmed_rename_uses_only_read_and_clears_exact_target() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut harness = harness.lock();
        harness.agents[0]["title"] = json!("New title");
        harness.rename_outcomes.push_back(RenameOutcome::Uncertain);
    }
    router.tick().unwrap();
    router.state.topics[0].rename_after_ms = Some(0);
    harness.lock().remote_name = Some("✓ project / New title".into());
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.len(), 1);
    assert_eq!(harness.lock().confirmed_names, ["✓ project / New title"]);
    assert_eq!(router.state.topics[0].name, "✓ project / New title");
    assert!(router.state.topics[0].rename.is_none());
}

#[test]
fn failed_rename_confirmation_is_throttled_without_blocking_delivery() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    router.state.topics[0].rename = Some(RenameIntent {
        name: Some("✓ project / Earlier title".into()),
    });
    harness.lock().fail_confirm = true;
    update(&mut router, &harness, 1, "first input", false);
    router.tick().unwrap();
    router.tick().unwrap();
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    update(&mut resumed, &harness, 2, "second input", false);
    resumed.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 2);
    assert_eq!(
        harness.lock().confirmed_names,
        ["✓ project / Earlier title"]
    );
    assert!(harness.lock().renamed.is_empty());
    assert!(resumed.state.topics[0].rename.is_some());
}

#[test]
fn deferred_rename_routes_and_uses_latest_name_after_durable_cooldown() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut harness = harness.lock();
        harness.agents[0]["title"] = json!("Rejected title");
        harness
            .rename_outcomes
            .push_back(RenameOutcome::Deferred(Duration::from_secs(60)));
        harness.batches.insert(
            Some("baseline".into()),
            batch("finished", &[("reply", "rate limited final")], false),
        );
    }
    update(&mut router, &harness, 1, "input while rate limited", false);
    router.tick().unwrap();
    assert!(router.state.topics[0].rename.is_none());
    assert_eq!(replies(&harness), ["rate limited final"]);
    assert_eq!(mutations(&harness).len(), 1);
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    harness.lock().agents[0]["title"] = json!("Latest title");
    resumed.tick().unwrap();
    assert_eq!(harness.lock().renamed, ["✓ project / Rejected title"]);
    resumed.state.topics[0].rename_after_ms = Some(0);
    resumed.tick().unwrap();
    assert_eq!(
        harness.lock().renamed,
        ["✓ project / Rejected title", "✓ project / Latest title"]
    );
    assert!(harness.lock().confirmed_names.is_empty());
    assert_eq!(resumed.state.topics[0].name, "✓ project / Latest title");
}

#[test]
fn rename_read_failure_before_dispatch_does_not_poison_routing() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut harness = harness.lock();
        harness.agents[0]["title"] = json!("New title");
        harness.fail_rename_read = true;
    }
    update(
        &mut router,
        &harness,
        1,
        "input despite read failure",
        false,
    );
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(harness.lock().rename_reads, 1);
    assert!(harness.lock().renamed.is_empty());
    assert!(router.state.topics[0].pending.is_none());
    assert!(router.state.topics[0].rename.is_none());
    harness.lock().fail_rename_read = false;
    router.state.topics[0].rename_after_ms = Some(0);
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed, ["✓ project / New title"]);
}

#[test]
fn rename_persistence_failure_prevents_further_side_effects() {
    for after_dispatch in [false, true] {
        let (directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        let attempts = harness.lock().send_attempts;
        let path = directory.path().join("state.json");
        harness.lock().agents[0]["title"] = json!("New title");
        if after_dispatch {
            harness.lock().break_store_on_rename = Some(path);
        } else {
            fs::write(path, b"external repair in progress").unwrap();
        }
        harness.lock().batches.insert(
            Some("baseline".into()),
            batch("finished", &[("reply", "must not send")], false),
        );
        update(&mut router, &harness, 1, "must not submit", false);
        assert!(router.tick().is_err());
        assert!(router.tick().is_err());
        assert!(router.store.broken);
        assert_eq!(harness.lock().renamed.len(), usize::from(after_dispatch));
        assert_eq!(harness.lock().send_attempts, attempts);
        assert!(harness.lock().confirmed_names.is_empty());
        assert!(mutations(&harness).is_empty());
    }
}

#[test]
fn stop_after_rename_prevents_delivery_and_input() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().agents[0]["title"] = json!("New title");
    harness.lock().stop_after_rename = Some(router.stop.clone());
    update(&mut router, &harness, 1, "must not submit", false);
    let attempts = harness.lock().send_attempts;
    assert!(router.tick().is_err());
    assert_eq!(harness.lock().renamed.len(), 1);
    assert_eq!(harness.lock().send_attempts, attempts);
    assert!(mutations(&harness).is_empty());
}

#[test]
fn cosmetic_intent_never_overwrites_uncertain_input_or_reply() {
    for pending in [
        Pending::Input { sequence: 1 },
        Pending::Reply {
            message_id: "reply".into(),
            chunk: 0,
            started_ms: Some(chrono::Utc::now().timestamp_millis()),
        },
    ] {
        let (_directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        let expected = serde_json::to_value(&pending).unwrap();
        router.state.topics[0].pending = Some(pending);
        router.state.topics[0].rename = Some(RenameIntent {
            name: Some("✓ project / Previous title".into()),
        });
        router.save().unwrap();
        harness.lock().agents[0]["title"] = json!("New title");
        update(&mut router, &harness, 2, "must not submit", false);
        assert_eq!(
            router.tick().is_err(),
            matches!(expected["kind"].as_str(), Some("input"))
        );
        assert!(
            router
                .rename_topic(0, "✓ project / New title".into())
                .is_err()
        );
        assert_eq!(
            serde_json::to_value(&router.state.topics[0].pending).unwrap(),
            expected
        );
        assert!(harness.lock().renamed.is_empty());
        assert!(harness.lock().confirmed_names.is_empty());
        assert!(mutations(&harness).is_empty());
        assert!(replies(&harness).is_empty());
    }
}

#[test]
fn uncertain_title_keeps_native_question_controls_working() {
    let (_directory, harness, mut router) = fixture("input");
    router.tick().unwrap();
    router.state.topics[0].rename = Some(RenameIntent { name: None });
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let data = button(&harness, "2");
    click(&harness, 1, destination.clone(), &data);
    router.tick().unwrap();
    click(&harness, 2, destination, &data);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    assert_eq!(
        native_answers(&harness)[0]["answers"][0]["selected_options"],
        json!(["Choice B sentinel"])
    );
    assert!(harness.lock().renamed.is_empty());
    assert!(mutations(&harness).is_empty());
    assert!(router.state.topics[0].pending.is_none());
    assert!(router.state.topics[0].rename.is_some());
}

#[test]
fn unrepresentable_rename_deferral_never_retries_early() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().agents[0]["title"] = json!("Rate limited title");
    harness
        .lock()
        .rename_outcomes
        .push_back(RenameOutcome::Deferred(Duration::MAX));
    router.tick().unwrap();
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    harness.lock().agents[0]["title"] = json!("Latest title");
    update(
        &mut resumed,
        &harness,
        1,
        "input during long deferral",
        false,
    );
    resumed.tick().unwrap();
    assert_eq!(harness.lock().renamed, ["✓ project / Rate limited title"]);
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(resumed.state.topics[0].rename_after_ms, Some(i64::MAX));
    assert!(resumed.state.topics[0].rename.is_none());
}

#[test]
fn an_idle_manager_whose_team_works_shows_it_and_still_takes_messages() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    let notices = harness.lock().sent.len();
    {
        let mut h = harness.lock();
        h.agents[0]["state"] = json!("idle");
        h.agents[0]["manager"] = json!(true);
        h.agents[0]["team_working"] = json!(true);
    }
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.last().unwrap(), "▷ project / Worker");
    // The state's change is the name's, never a notice.
    assert_eq!(harness.lock().sent.len(), notices);
    update(&mut router, &harness, 1, "/agents", true);
    update(&mut router, &harness, 2, "/status", false);
    router.tick().unwrap();
    let sent = sent_text(&harness);
    assert!(
        sent.iter()
            .any(|text| text.contains("Worker [omp] — team working")),
        "{sent:?}"
    );
    assert!(
        sent.iter()
            .any(|text| text.starts_with("Team working: its team is still at work.")),
        "{sent:?}"
    );
    // Delivery reads its own state: idle.
    update(&mut router, &harness, 3, "next step", false);
    router.tick().unwrap();
    assert!(
        mutations(&harness)
            .iter()
            .any(|(name, _)| name == "send_message"),
        "{:?}",
        mutations(&harness)
    );
    harness.lock().agents[0]["team_working"] = json!(false);
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.last().unwrap(), "✓ project / Worker");
}

#[test]
fn a_running_manager_shows_running_whatever_its_team_does() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().agents[0]["team_working"] = json!(true);
    router.tick().unwrap();
    assert!(router.state.topics[0].name.starts_with("▶ "));
}

#[test]
fn an_archived_team_working_topic_loses_its_marker() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    router.state.topics[0].name = "▷ project / Worker".into();
    router.state.topics[0].closed = true;
    harness.lock().agents.clear();
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed, ["■ project / Worker"]);
}
