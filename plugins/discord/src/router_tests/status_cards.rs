//! Status cards, the control dashboard, private views, and their durable intents.

use super::*;

fn dashboard_click(router: &Router, data: &str) -> Incoming {
    let mut update = rich_update(1, router.transport.status_root().unwrap());
    update.message_id = None;
    update.callback = Some(crate::Callback {
        id: "dashboard-callback".into(),
        data: data.into(),
        message_id: router.state.dashboard[0]
            .receipt
            .message_id
            .clone()
            .unwrap(),
    });
    update
}

#[test]
fn dashboard_views_keep_blocked_input_and_approvals_read_only() {
    let (_directory, harness, mut router) = fixture("running");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.drawing = Some(discord_drawing());
        let mut approval = project_agent("approval-project", "approval");
        approval["state"] = json!("approval");
        h.agents.push(approval);
    }
    router.tick().unwrap();
    router.state.topics[0].pending = Some(Pending::Input { sequence: 5 });
    router.state.offset = Some(6);
    router.save().unwrap();
    harness.lock().calls.clear();
    let update = dashboard_click(&router, "d:view:attention:0");
    router.handle(&update).unwrap();
    {
        let h = harness.lock();
        let text = crate::discord_components::text_content(&h.views[0].1).unwrap();
        assert!(text.contains("Worker") && text.contains("Approval"));
        assert!(text.contains("unconfirmed"));
        assert!(h.calls.iter().all(|(method, _)| method == "list_agents"));
    }
    harness.lock().fail_discovery = true;
    router
        .handle(&dashboard_click(&router, "d:view:all:0"))
        .unwrap();
    let h = harness.lock();
    let text = crate::discord_components::text_content(&h.views[1].1).unwrap();
    assert!(text.contains("Unknown") && text.contains("unavailable"));
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Input { sequence: 5 })
    ));
    assert!(h.calls.iter().all(|(method, _)| method == "list_agents"));
}

#[test]
fn dashboard_controls_require_owner_root_and_verified_receipt() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().status_enabled = true;
    harness.lock().drawing = Some(discord_drawing());
    router.tick().unwrap();
    harness.lock().calls.clear();
    for invalid in 0..5 {
        let mut update = dashboard_click(&router, "d:view:all:0");
        match invalid {
            0 => update.authorized = false,
            1 => update.destination = router.state.topics[0].destination.clone().unwrap(),
            2 => update.callback.as_mut().unwrap().message_id = "unverified-view".into(),
            3 => update.callback.as_mut().unwrap().data = "d:view:invalid:0".into(),
            _ => update.text = Some("must not become a prompt".into()),
        }
        router.handle(&update).unwrap();
    }
    assert!(harness.lock().views.is_empty());
    assert!(harness.lock().calls.is_empty());
    let mut private = dashboard_click(&router, "d:view:running:0");
    private.callback.as_mut().unwrap().message_id = "verified-private-view".into();
    harness
        .lock()
        .private_callbacks
        .insert("dashboard-callback".into());
    router.handle(&private).unwrap();
    let h = harness.lock();
    let text = crate::discord_components::text_content(&h.views[0].1).unwrap();
    assert!(text.contains("Worker"));
    assert!(h.calls.iter().all(|(method, _)| method == "list_agents"));
}

#[test]
fn crashed_private_view_never_replays_or_blocks_root_input_after_restart() {
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    harness.lock().drawing = Some(discord_drawing());
    configure_master(&harness, &mut router);
    router.tick().unwrap();
    let view = dashboard_click(&router, "d:refresh");
    {
        let mut h = harness.lock();
        h.rich_updates.push(view);
        h.fail_view = true;
        h.stop_after_view = Some(router.stop.clone());
    }
    assert!(router.tick().is_err());
    drop(router);
    {
        let mut h = harness.lock();
        h.fail_view = false;
        h.stop_after_view = None;
    }
    let mut router = open(
        directory.path().join("state.json"),
        harness.clone(),
        true,
        Arc::new(AtomicBool::new(false)),
    );
    update(
        &mut router,
        &harness,
        2,
        "new owner prompt after display crash",
        true,
    );
    router.tick().unwrap();
    router.tick().unwrap();
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "send_message");
    assert_eq!(sent[0].1["text"], "new owner prompt after display crash");
    assert_eq!(harness.lock().views.len(), 1);
}

#[test]
fn status_names_stay_stable_and_old_rename_intents_are_untouched() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    harness.lock().drawing = Some(discord_drawing());
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].name, "project / Worker");
    router.state.topics[0].rename = Some(RenameIntent {
        name: Some("old uncertain title".into()),
    });
    harness.lock().agents[0]["state"] = json!("running");
    router.tick().unwrap();
    assert!(harness.lock().renamed.is_empty());
    assert_eq!(
        router.state.topics[0]
            .rename
            .as_ref()
            .unwrap()
            .name
            .as_deref(),
        Some("old uncertain title")
    );
    let idle: Agent = serde_json::from_value(agent("idle")).unwrap();
    let running: Agent = serde_json::from_value(agent("running")).unwrap();
    assert_eq!(
        stable_topic_name(&idle, false),
        stable_topic_name(&running, false)
    );
    assert_ne!(topic_name(&idle, false), topic_name(&running, false));
}

#[test]
fn uncertain_status_creates_survive_restart_without_blocking_input() {
    let (directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.drawing = Some(discord_drawing());
        h.fail_status_create = true;
    }
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert!(router.state.topics[0].card.as_ref().unwrap().creating);
    let attempts = harness.lock().status_creates.len();
    let destination = router.state.topics[0].destination.clone().unwrap();
    drop(router);
    let mut router = reopen(&directory, &harness);
    harness
        .lock()
        .updates
        .push((10, "normal input".into(), destination, true));
    router.tick().unwrap();
    assert_eq!(harness.lock().status_creates.len(), attempts);
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .any(|(name, args)| name == "send_message" && args["text"] == "normal input")
    );
}

#[test]
fn known_status_receipts_are_read_after_restart_and_missing_only_recreates() {
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    harness.lock().drawing = Some(discord_drawing());
    router.tick().unwrap();
    let attempts = harness.lock().status_creates.len();
    drop(router);
    let mut router = reopen(&directory, &harness);
    harness.lock().status_reads.clear();
    router.tick().unwrap();
    assert_eq!(harness.lock().status_creates.len(), attempts);
    assert_eq!(harness.lock().status_reads.len(), 2);
    router.status_cache.clear();
    harness.lock().fail_status_read = true;
    router.tick().unwrap();
    assert_eq!(harness.lock().status_creates.len(), attempts);
    router.status_cache.clear();
    {
        let mut h = harness.lock();
        h.fail_status_read = false;
        h.missing_status = true;
    }
    router.tick().unwrap();
    assert_eq!(harness.lock().status_creates.len(), attempts + 1);
}

#[test]
fn status_controls_reject_stale_unauthorized_question_pending_and_replacement() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().status_enabled = true;
    harness.lock().drawing = Some(discord_drawing());
    router.tick().unwrap();
    let valid = status_click(&router, "stop");
    let mut unauthorized = valid.clone();
    unauthorized.authorized = false;
    assert!(router.status_callback(&unauthorized).is_err());
    let mut stale = valid.clone();
    stale.callback.as_mut().unwrap().message_id = "different-card".into();
    assert!(router.status_callback(&stale).is_err());
    router.state.topics[0].pending = Some(Pending::Blocked);
    assert!(router.status_callback(&valid).is_err());
    router.state.topics[0].pending = None;
    harness.lock().agents[0]["question_pending"] = json!(true);
    assert!(router.status_callback(&valid).is_err());
    harness.lock().agents[0]["question_pending"] = json!(false);
    harness.lock().agents[0]["state"] = json!("approval");
    assert!(router.status_callback(&valid).is_err());
    harness.lock().agents[0]["state"] = json!("running");
    let mut replacement = agent("running");
    replacement["process_key"] = json!("replacement");
    replacement["id"] = json!("new-handle");
    // Replaced between the press's own check and its last one.
    let now = std::mem::replace(&mut harness.lock().agents, vec![replacement]);
    harness.lock().listings = [now].into();
    assert!(router.status_callback(&valid).is_err());
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name == "interrupt_agent" || name == "send_message")
    );
}

#[test]
fn refresh_remains_available_during_approval_and_uncertain_operations() {
    let (_directory, harness, mut router) = fixture("approval");
    harness.lock().status_enabled = true;
    harness.lock().drawing = Some(discord_drawing());
    router.tick().unwrap();
    let refresh = status_click(&router, "refresh");
    let token = router.state.topics[0]
        .control
        .as_ref()
        .unwrap()
        .token
        .clone();
    let rendered = harness.lock().status_creates[0].1.to_string();
    assert!(rendered.contains(&format!("s:{token}:refresh")));
    let calls = harness.lock().calls.len();
    router.status_callback(&refresh).unwrap();
    assert_eq!(harness.lock().calls.len(), calls);
    router.state.topics[0].pending = Some(Pending::Interrupt { sequence: 42 });
    router.state.topics[0].question_pending = true;
    router.state.notices.push(NoticeIntent {
        destination: refresh.destination.clone(),
        chunk: 0,
    });
    router.status_callback(&refresh).unwrap();
    assert_eq!(harness.lock().calls.len(), calls);
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Interrupt { sequence: 42 })
    ));
    assert!(!router.status_cache.contains_key("card:0"));
    router.state.topics[0].process_key = "replacement-process".into();
    assert!(router.status_callback(&refresh).is_err());
    assert_eq!(harness.lock().calls.len(), calls);
}

#[test]
fn refresh_is_read_only_and_stop_uses_exact_interrupt() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().status_enabled = true;
    harness.lock().drawing = Some(discord_drawing());
    router.tick().unwrap();
    let refresh = status_click(&router, "refresh");
    router.status_callback(&refresh).unwrap();
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name == "interrupt_agent" || name == "send_message")
    );
    let stop = status_click(&router, "stop");
    router.status_callback(&stop).unwrap();
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .any(|(name, args)| name == "interrupt_agent" && args["id"] == "live-a")
    );
    assert!(router.state.topics[0].pending.is_none());
}

#[test]
fn archived_and_live_cards_use_the_bound_project_category() {
    let (directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.drawing = Some(discord_drawing());
        h.groups_projects = true;
        h.group_state_path = Some(directory.path().join("state.json"));
    }
    router.tick().unwrap();
    router.state.topics[0].project.clear();
    router.state.topics[0].title.clear();
    router.state.topics[0].closed = true;
    router.status_cache.clear();
    router.sync_status(Some(&[])).unwrap();
    assert_eq!(router.state.topics[0].project, "project");
    let mut relocated: Agent = serde_json::from_value(agent("idle")).unwrap();
    relocated.project = "different live working directory".into();
    router.status_cache.clear();
    router.sync_status(Some(&[relocated])).unwrap();
    assert_eq!(router.state.topics[0].project, "project");
    let h = harness.lock();
    let card = h
        .status_reads
        .iter()
        .rev()
        .find(|(destination, _, _)| destination.thread.is_some())
        .unwrap();
    let text = crate::discord_components::text_content(&card.2).unwrap();
    assert!(text.contains("project"));
    assert!(!text.contains("different live working directory"));
}

#[test]
fn failed_discovery_never_renders_ready_and_dashboard_receipts_survive_shrink() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    harness.lock().drawing = Some(discord_drawing());
    router.tick().unwrap();
    let root = router.transport.status_root().unwrap();
    router.state.dashboard.push(DashboardPage {
        destination: root,
        receipt: StatusReceipt {
            message_id: Some("old-page".into()),
            ..StatusReceipt::default()
        },
    });
    router.status_cache.clear();
    router.next_dashboard = 1;
    harness.lock().fail_discovery = true;
    assert!(router.tick().is_err());
    let h = harness.lock();
    let card = h
        .status_reads
        .iter()
        .rev()
        .find(|(destination, _, _)| destination.thread.is_some())
        .unwrap();
    let encoded = card.2.to_string().to_lowercase();
    assert!(encoded.contains("unknown"));
    assert!(!encoded.contains("ready"));
    assert!(h.status_reads.iter().any(|(_, id, _)| id == "old-page"));
    assert_eq!(router.state.dashboard.len(), 2);
}

#[test]
fn rejected_status_create_persists_full_deadline_and_recovers_after_it() {
    let (directory, harness, mut router) = fixture("idle");
    let delay = Duration::from_secs(8 * 60 * 60) + Duration::from_nanos(1);
    let earliest = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .saturating_add(delay)
        .as_nanos()
        .div_ceil(1_000_000);
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.drawing = Some(discord_drawing());
        h.defer_status_create = Some(delay);
    }
    router.tick().unwrap();
    let receipt = router.state.topics[0].card.as_ref().unwrap();
    assert!(!receipt.creating && receipt.message_id.is_none());
    assert!(receipt.retry_after_ms.unwrap() as u128 >= earliest);
    let deadline = receipt.retry_after_ms;
    let calls = harness.lock().status_creates.len();
    drop(router);
    harness.lock().defer_status_create = None;
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(harness.lock().status_creates.len(), calls);
    assert_eq!(
        router.state.topics[0].card.as_ref().unwrap().retry_after_ms,
        deadline
    );
    // Advance only the persisted test deadline, not the wall clock.
    router.state.topics[0].card.as_mut().unwrap().retry_after_ms = Some(0);
    for page in &mut router.state.dashboard {
        page.receipt.retry_after_ms = Some(0);
    }
    router.save().unwrap();
    router.status_cache.clear();
    router.tick().unwrap();
    assert!(
        router.state.topics[0]
            .card
            .as_ref()
            .unwrap()
            .message_id
            .is_some()
    );
    assert!(
        router.state.topics[0]
            .card
            .as_ref()
            .unwrap()
            .retry_after_ms
            .is_none()
    );
    assert_eq!(harness.lock().status_creates.len(), calls + 2);
}

#[test]
fn undispatched_status_error_clears_intent_and_is_safely_retryable() {
    let (_directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.drawing = Some(discord_drawing());
        h.fail_status_before_dispatch = true;
    }
    router.tick().unwrap();
    let receipt = router.state.topics[0].card.as_ref().unwrap();
    assert!(!receipt.creating && receipt.message_id.is_none());
    assert!(receipt.retry_after_ms.is_some());
    let attempts = harness.lock().status_creates.len();
    router.status_cache.clear();
    router.tick().unwrap();
    assert_eq!(harness.lock().status_creates.len(), attempts);
    harness.lock().fail_status_before_dispatch = false;
    router.state.topics[0].card.as_mut().unwrap().retry_after_ms = Some(0);
    router.status_cache.clear();
    router.tick().unwrap();
    assert!(
        router.state.topics[0]
            .card
            .as_ref()
            .unwrap()
            .message_id
            .is_some()
    );
    assert!(router.state.topics[0].pending.is_none());
}

#[test]
fn overflowing_status_retry_deadline_freezes_without_replaying_after_restart() {
    let (directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.drawing = Some(discord_drawing());
        h.defer_status_create = Some(Duration::MAX);
    }
    router.tick().unwrap();
    assert_eq!(
        router.state.topics[0].card.as_ref().unwrap().retry_after_ms,
        Some(i64::MAX)
    );
    let attempts = harness.lock().status_creates.len();
    drop(router);
    harness.lock().defer_status_create = None;
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(harness.lock().status_creates.len(), attempts);
    assert!(!router.state.topics[0].card.as_ref().unwrap().creating);
}

#[test]
fn status_intents_are_durable_before_io_and_uncertain_interrupt_is_not_repeated() {
    let (directory, harness, mut router) = fixture("running");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.drawing = Some(discord_drawing());
        h.status_state_path = Some(directory.path().join("state.json"));
    }
    router.tick().unwrap();
    let update = status_click(&router, "stop");
    harness.lock().fail_interrupt = true;
    assert!(router.status_callback(&update).is_err());
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Interrupt { sequence: 500 })
    ));
    assert!(router.status_callback(&update).is_err());
    assert_eq!(
        harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "interrupt_agent")
            .count(),
        1
    );
    drop(router);
    let mut router = reopen(&directory, &harness);
    assert!(router.status_callback(&update).is_err());
    assert_eq!(
        harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "interrupt_agent")
            .count(),
        1
    );
    // The owner's new press supersedes it and is sent.
    harness.lock().fail_interrupt = false;
    harness.lock().status_state_path = None;
    let mut again = update.clone();
    again.sequence = 501;
    router.status_callback(&again).unwrap();
    assert_eq!(
        harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "interrupt_agent")
            .count(),
        2
    );
    assert!(router.state.topics[0].pending.is_none());
}

#[test]
fn a_refused_interrupt_settles_and_claims_nothing_was_sent() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().status_enabled = true;
    harness.lock().drawing = Some(discord_drawing());
    router.tick().unwrap();
    let update = status_click(&router, "stop");
    harness.lock().refuse_interrupt = Some("not_running");
    router.status_callback(&update).unwrap();
    let said = format!("{:?}", harness.lock().callbacks);
    assert!(
        said.contains("Not interrupted: The agent isn't working on a turn."),
        "{said}"
    );
    assert!(router.state.topics[0].pending.is_none());
    harness.lock().refuse_interrupt = None;
    router.status_callback(&update).unwrap();
    let interrupts = harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "interrupt_agent")
        .count();
    assert_eq!(interrupts, 2, "a refusal leaves no fence");
}

#[test]
fn stop_with_only_background_work_left_says_where_to_end_it() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().status_enabled = true;
    harness.lock().drawing = Some(discord_drawing());
    router.tick().unwrap();
    harness.lock().refuse_interrupt = Some("background_only");
    let update = status_click(&router, "stop");
    router.handle(&update).unwrap();
    let said = format!("{:?}", harness.lock().callbacks);
    assert!(
        said.contains("stop the agent from the app or the chooser"),
        "{said}"
    );
}

#[test]
fn failed_status_delivery_does_not_block_final_receipts_or_replay_them() {
    let (_directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.drawing = Some(discord_drawing());
        h.fail_status_create = true;
    }
    router.tick().unwrap();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("reply", "confirmed final")], false),
    );
    router.tick().unwrap();
    let final_id = router.state.topics[0].latest_reply.clone().unwrap();
    assert_eq!(router.state.topics[0].cursor.as_deref(), Some("finished"));
    assert!(router.state.topics[0].pending.is_none());
    let tracked = harness.lock().tracked.len();
    router.tick().unwrap();
    assert_eq!(harness.lock().tracked.len(), tracked);
    assert_eq!(
        router.state.topics[0].latest_reply.as_deref(),
        Some(final_id.as_str())
    );
}

#[test]
fn image_only_final_clears_the_previous_text_link() {
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    harness.lock().drawing = Some(discord_drawing());
    router.tick().unwrap();
    router.state.topics[0].latest_reply = Some("older-text-final".into());
    let mut value = batch("image-finished", &[("image-final", "")], false);
    value["messages"][0]["images"] =
        json!([{"mime_type":"image/png","data":STANDARD.encode(image_bytes())}]);
    value["messages"][0]["final_reference"] =
        json!(final_reference(directory.path(), "image-final"));
    harness
        .lock()
        .batches
        .insert(Some("baseline".into()), value);
    router.tick().unwrap();
    assert_eq!(harness.lock().sent_images.len(), 1);
    assert!(router.state.topics[0].latest_reply.is_none());
}

#[test]
fn retained_dashboard_pages_reconcile_independently_after_restart() {
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    harness.lock().drawing = Some(discord_drawing());
    let agents: Vec<Agent> = (0..3)
        .map(|index| {
            let value = project_agent("project", &index.to_string());
            serde_json::from_value(value).unwrap()
        })
        .collect();
    for agent in &agents {
        router.adopt(agent, false).unwrap();
    }
    router.sync_status(Some(&agents)).unwrap();
    let root = router.transport.status_root().unwrap();
    router
        .state
        .dashboard
        .extend((0..2).map(|index| DashboardPage {
            destination: root.clone(),
            receipt: StatusReceipt {
                message_id: Some(format!("retained-page-{index}")),
                ..StatusReceipt::default()
            },
        }));
    router.save().unwrap();
    let pages = router.state.dashboard.len();
    for _ in 1..pages {
        router.sync_status(Some(&agents)).unwrap();
    }
    let ids: Vec<_> = router
        .state
        .dashboard
        .iter()
        .map(|page| page.receipt.message_id.clone().unwrap())
        .collect();
    drop(router);
    let mut router = reopen(&directory, &harness);
    for _ in 0..pages {
        router.sync_status(Some(&agents)).unwrap();
    }
    assert_eq!(
        router
            .state
            .dashboard
            .iter()
            .map(|page| page.receipt.message_id.clone().unwrap())
            .collect::<Vec<_>>(),
        ids
    );
    for id in &ids {
        assert!(
            harness
                .lock()
                .status_reads
                .iter()
                .any(|(_, read_id, _)| read_id == id)
        );
    }
}

#[test]
fn status_shutdown_and_persistence_failure_prevent_remote_mutation() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().status_enabled = true;
    harness.lock().drawing = Some(discord_drawing());
    router.tick().unwrap();
    let update = status_click(&router, "stop");
    router.stop.store(true, Ordering::Release);
    assert!(router.status_callback(&update).is_err());
    router.stop.store(false, Ordering::Release);
    router.store.broken = true;
    assert!(router.status_callback(&update).is_err());
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name == "interrupt_agent")
    );
}

#[test]
fn an_idle_manager_whose_team_works_has_a_team_working_card() {
    let (_directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.drawing = Some(discord_drawing());
        h.agents[0]["manager"] = json!(true);
        h.agents[0]["team_working"] = json!(true);
    }
    router.tick().unwrap();
    let h = harness.lock();
    let card = h
        .status_creates
        .iter()
        .find(|(destination, _)| destination.thread.is_some())
        .unwrap();
    let encoded = card.1.to_string();
    assert!(encoded.contains("Team working"), "{encoded}");
    assert!(!encoded.contains("Ready"), "{encoded}");
}

#[test]
fn member_in_another_project_than_its_managers_is_marked_with_the_oldest() {
    let (_directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.drawing = Some(discord_drawing());
        let mut lead = project_agent("other-project", "lead");
        lead["title"] = json!("Lead");
        lead["manager"] = json!(true);
        let mut second = project_agent("third-project", "second");
        second["title"] = json!("Second");
        second["manager"] = json!(true);
        h.agents[0]["managers"] = json!(["conversation-lead", "conversation-second"]);
        h.agents.push(lead);
        h.agents.push(second);
    }
    router.tick().unwrap();
    let lead = router
        .state
        .topics
        .iter()
        .find(|topic| topic.conversation_key == "conversation-lead")
        .unwrap();
    let thread = lead.destination.as_ref().unwrap().thread.clone().unwrap();
    router
        .handle(&dashboard_click(&router, "d:view:all:0"))
        .unwrap();
    let text = crate::discord_components::text_content(&harness.lock().views[0].1).unwrap();
    assert!(text.contains(&format!(
        "Managed by [Lead](https://discord.com/channels/1/{thread})"
    )));
    assert_eq!(text.matches("Managed by").count(), 1);

    // A manager in its own project: no mark.
    {
        let mut h = harness.lock();
        let mut peer = project_agent("project", "peer");
        peer["manager"] = json!(true);
        h.agents[0]["managers"] = json!(["conversation-lead", "conversation-peer"]);
        h.agents.push(peer);
    }
    router.tick().unwrap();
    router
        .handle(&dashboard_click(&router, "d:view:all:0"))
        .unwrap();
    let text = crate::discord_components::text_content(&harness.lock().views[1].1).unwrap();
    assert!(!text.contains("Managed by"));
}
