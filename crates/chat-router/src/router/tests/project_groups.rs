//! Project categories and grouped chats, and their receipts.

use super::*;

fn grouped_fixture() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, router) = fixture("idle");
    {
        let mut harness = harness.lock();
        harness.groups_projects = true;
        harness.group_state_path = Some(directory.path().join("state.json"));
    }
    (directory, harness, router)
}

#[test]
fn exact_projects_reuse_categories_without_merging_equal_display_names() {
    let (_directory, harness, mut router) = grouped_fixture();
    // Category display names truncate to 100 characters, not project identities.
    let prefix = "p".repeat(100);
    let first = format!("{prefix}-one");
    let second = format!("{prefix}-two");
    harness.lock().agents = vec![
        project_agent(&first, "a"),
        project_agent(&first, "b"),
        project_agent(&second, "c"),
    ];
    router.tick().unwrap();
    let destinations: Vec<_> = router
        .state
        .topics
        .iter()
        .map(|topic| topic.destination.as_ref().unwrap())
        .collect();
    assert_eq!(destinations[0].group, destinations[1].group);
    assert_ne!(destinations[0].thread, destinations[1].thread);
    assert_ne!(destinations[0].group, destinations[2].group);
    assert_eq!(harness.lock().group_creates, [first, second]);
}

#[test]
fn project_categories_and_conversation_bindings_survive_restart() {
    let (directory, harness, mut router) = grouped_fixture();
    router.tick().unwrap();
    let bound = router.state.topics[0].destination.clone().unwrap();
    router
        .record_history(&HistoryCursor {
            destination: bound.clone(),
            message_id: 42,
        })
        .unwrap();
    router.persist().unwrap();
    drop(router);
    {
        let mut harness = harness.lock();
        // The saved binding, not a changed live project, owns this conversation.
        harness.agents[0]["project"] = json!("renamed-project");
        harness.agents.push(project_agent("project", "b"));
    }
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].destination.as_ref(), Some(&bound));
    assert_eq!(
        router.state.topics[1].destination.as_ref().unwrap().group,
        bound.group
    );
    assert_eq!(router.state.history[0].destination, bound);
    assert_eq!(router.state.history[0].message_id, 42);
    assert_eq!(harness.lock().group_creates, ["project"]);
    assert_eq!(harness.lock().creates, 2);
}

#[test]
fn confirmed_category_receipt_survives_shutdown_before_channel_creation() {
    let (directory, harness, mut router) = grouped_fixture();
    harness.lock().stop_after_group = Some(router.stop.clone());
    assert!(router.tick().is_err());
    assert_eq!(harness.lock().creates, 0);
    drop(router);
    harness.lock().stop_after_group = None;
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(harness.lock().group_creates, ["project"]);
    assert_eq!(harness.lock().creates, 1);
    assert_eq!(
        router.state.topics[0]
            .destination
            .as_ref()
            .unwrap()
            .group
            .as_deref(),
        Some("group-1")
    );
}

#[test]
fn uncertain_category_never_replays_and_other_projects_keep_routing() {
    let (directory, harness, mut router) = grouped_fixture();
    {
        let mut harness = harness.lock();
        harness.fail_group = Some("project".into());
        harness.agents.push(project_agent("healthy", "b"));
    }
    // The project's chats wait on its category; messaging stays available.
    router.tick().unwrap();
    assert!(!router.troubled.is_empty());
    assert_eq!(harness.lock().group_creates, ["project", "healthy"]);
    assert_eq!(harness.lock().creates, 1);
    assert!(router.state.projects[0].id.is_none());
    let healthy = router.state.topics[0].destination.clone().unwrap();
    drop(router);
    harness.lock().fail_group = None;
    let mut router = reopen(&directory, &harness);
    harness
        .lock()
        .rich_updates
        .push(historical_update(1, healthy, 5, "healthy input"));
    // The project's chats wait on its category; messaging stays available.
    router.tick().unwrap();
    assert!(!router.troubled.is_empty());
    // The project's chats wait on its category; messaging stays available.
    router.tick().unwrap();
    assert!(!router.troubled.is_empty());
    assert_eq!(harness.lock().group_creates, ["project", "healthy"]);
    assert_eq!(harness.lock().creates, 1);
    assert_eq!(mutations(&harness).len(), 1);
}

#[test]
fn interrupted_category_intent_blocks_its_project_after_restart() {
    let (directory, harness, mut router) = grouped_fixture();
    router.state.projects.push(ProjectGroup {
        name: String::new(),
        project: "project".into(),
        id: None,
        named: true,
    });
    router.persist().unwrap();
    drop(router);
    let mut router = reopen(&directory, &harness);
    // The project's chats wait on its category; messaging stays available.
    router.tick().unwrap();
    assert!(!router.troubled.is_empty());
    assert!(harness.lock().group_creates.is_empty());
    assert_eq!(harness.lock().creates, 0);
}

#[test]
fn invalid_category_receipts_remain_uncertain_without_creating_channels() {
    for receipt in [
        "".to_owned(),
        "x".repeat(257),
        "bad\nid".to_owned(),
        "group-1".to_owned(),
    ] {
        let (directory, harness, mut router) = grouped_fixture();
        router.tick().unwrap();
        {
            let mut harness = harness.lock();
            harness.group_receipt = Some(receipt);
            harness.agents.push(project_agent("other", "b"));
        }
        // The project's chats wait on its category; messaging stays available.
        router.tick().unwrap();
        assert!(!router.troubled.is_empty());
        assert!(router.state.projects[1].id.is_none());
        drop(router);
        harness.lock().group_receipt = None;
        let mut router = reopen(&directory, &harness);
        // The project's chats wait on its category; messaging stays available.
        router.tick().unwrap();
        assert!(!router.troubled.is_empty());
        assert_eq!(harness.lock().group_creates, ["project", "other"]);
        assert_eq!(harness.lock().creates, 1);
    }
}

#[test]
fn mismatched_channel_group_receipt_is_never_bound_or_replayed() {
    let (directory, harness, mut router) = grouped_fixture();
    harness.lock().destination_group = Some(Some("bogus".into()));
    router.tick().unwrap();
    assert!(router.state.topics[0].destination.is_none());
    drop(router);
    harness.lock().destination_group = None;
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(harness.lock().group_creates, ["project"]);
    assert_eq!(harness.lock().creates, 1);
}

#[test]
fn grouped_state_rejects_bogus_bindings_and_ungrouped_transports() {
    let (_directory, harness, mut router) = grouped_fixture();
    router.tick().unwrap();
    let valid = serde_json::to_value(&router.state).unwrap();
    let bound = router.state.topics[0].destination.clone().unwrap();
    let mut malformed = Vec::new();
    for group in [Value::Null, json!("unknown")] {
        let mut state = valid.clone();
        state["topics"][0]["destination"]["group"] = group;
        malformed.push(state);
    }
    for registry in [
        json!([{"project":"project","id":null}]),
        json!([{"project":"","id":"group-1"}]),
        json!([{"project":"bad\nproject","id":"group-1"}]),
        json!([{"project":"x".repeat(8193),"id":"group-1"}]),
        json!([{"project":"project","id":"group-1"},{"project":"project","id":"group-2"}]),
        json!([{"project":"project","id":"group-1"},{"project":"other","id":"group-1"}]),
    ] {
        let mut state = valid.clone();
        state["projects"] = registry;
        malformed.push(state);
    }
    let mut root = destination(None);
    root.group = bound.group.clone();
    let mut state = valid.clone();
    state["history"] = json!([{"destination":root,"message_id":1}]);
    malformed.push(state);
    let mut wrong_group = bound.clone();
    wrong_group.group = Some("group-2".into());
    for field in ["history", "update"] {
        let mut state = valid.clone();
        state["projects"]
            .as_array_mut()
            .unwrap()
            .push(json!({"project":"other","id":"group-2"}));
        state[field] = match field {
            "history" => json!([{"destination":wrong_group,"message_id":1}]),
            _ => {
                state["offset"] = json!(2);
                json!({"destination":wrong_group,"sequence":1})
            }
        };
        malformed.push(state);
    }
    for value in malformed {
        let state: State = serde_json::from_value(value).unwrap();
        assert!(state.validate(&*router.transport).is_err());
    }
    harness.lock().groups_projects = false;
    assert!(router.state.validate(&*router.transport).is_err());
    router.state.projects.clear();
    assert!(router.state.validate(&*router.transport).is_err());
    router.state.topics[0].destination.as_mut().unwrap().group = None;
    router.state.validate(&*router.transport).unwrap();
}

#[test]
fn incoming_conversation_without_exact_group_cannot_control_the_agent() {
    let (_directory, harness, mut router) = grouped_fixture();
    router.tick().unwrap();
    let bound = router.state.topics[0].destination.clone().unwrap();
    let mut flat = bound.clone();
    flat.group = None;
    let mut wrong = bound.clone();
    wrong.group = Some("unknown".into());
    harness.lock().updates = vec![
        (1, "do not submit flat".into(), flat, true),
        (2, "do not submit wrong".into(), wrong, true),
    ];
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    assert!(router.state.update.is_none());
    harness
        .lock()
        .updates
        .push((3, "submit exact".into(), bound, true));
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
}

#[test]
fn external_state_change_prevents_category_creation() {
    let (directory, harness, mut router) = grouped_fixture();
    let path = directory.path().join("state.json");
    fs::write(&path, b"external repair in progress").unwrap();
    assert!(router.tick().is_err());
    assert!(harness.lock().group_creates.is_empty());
    assert_eq!(harness.lock().creates, 0);
    assert_eq!(fs::read(&path).unwrap(), b"external repair in progress");
    assert!(router.tick().is_err());
    assert!(harness.lock().group_creates.is_empty());
}

/// A chat the platform opened in a group of its own, the project list lacking it (the app's
/// peers started under another project's name), loads where the platform opens chats; a
/// platform that never does still refuses a group it never created.
#[test]
fn a_chat_in_a_group_the_platform_opened_loads_only_where_the_platform_opens_chats() {
    let (_directory, _harness, mut router) = grouped_fixture();
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.as_mut().unwrap();
    assert!(destination.thread.is_some());
    destination.group = Some("g-opened-by-the-app".into());
    let (platform, account, owner) = (
        router.state.platform.clone(),
        router.state.account.clone(),
        router.state.owner.clone(),
    );
    assert!(
        router
            .state
            .validate_scope(&platform, &account, &owner, true, true, None)
            .is_ok()
    );
    let refused = router
        .state
        .validate_scope(&platform, &account, &owner, true, false, None);
    assert_eq!(
        format!("{:#}", refused.unwrap_err()),
        "Invalid or duplicate messaging destination"
    );
}

#[test]
fn chats_goes_first_and_the_masters_conversation_first_in_it_once_a_run() {
    let (directory, harness, mut router) = grouped_fixture();
    configure_master(&harness, &mut router);
    harness
        .lock()
        .agents
        .push(project_agent(vendetta_protocol::CHATS, "chat"));
    harness.lock().agents.push(project_agent("other", "other"));
    router.tick().unwrap();
    let chats = router.state.topics[0].destination.clone().unwrap();
    assert_eq!(router.state.topics[0].name, "✓ Master");
    assert_eq!(
        router.state.topics[1].destination.as_ref().unwrap().group,
        chats.group
    );
    let other = router.state.topics[2]
        .destination
        .as_ref()
        .unwrap()
        .group
        .clone();
    assert_eq!(
        harness.lock().arranged_groups,
        [
            (chats.group.clone().unwrap(), "Chats".into(), false, true),
            (other.unwrap(), "other".into(), false, false),
        ]
    );
    assert_eq!(harness.lock().placed_first, [chats]);
    router.tick().unwrap();
    assert_eq!(harness.lock().arranged_groups.len(), 2);
    assert_eq!(harness.lock().placed_first.len(), 1);
    // A new run checks the places again, never the names.
    drop(router);
    let mut router = reopen(&directory, &harness);
    configure_master(&harness, &mut router);
    router.tick().unwrap();
    assert_eq!(harness.lock().arranged_groups.len(), 4);
    assert!(
        harness
            .lock()
            .arranged_groups
            .iter()
            .all(|(_, _, rename, _)| !rename)
    );
    assert_eq!(harness.lock().placed_first.len(), 2);
}

#[test]
fn a_renamed_project_record_renames_its_group_once() {
    let (directory, harness, mut router) = grouped_fixture();
    router.tick().unwrap();
    // As a migration leaves a record whose project was renamed.
    let mut state: Value =
        serde_json::from_slice(&fs::read(directory.path().join("state.json")).unwrap()).unwrap();
    state["projects"][0]["project"] = json!("renamed");
    state["projects"][0]
        .as_object_mut()
        .unwrap()
        .remove("named");
    drop(router);
    fs::write(directory.path().join("state.json"), state.to_string()).unwrap();
    harness.lock().arranged_groups.clear();
    harness.lock().agents.clear();
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(
        harness.lock().arranged_groups,
        [("group-1".into(), "renamed".into(), true, false)]
    );
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(
        harness.lock().arranged_groups[1],
        ("group-1".into(), "renamed".into(), false, false)
    );
}

fn record_agent(id: &str, name: &str, identity: &str) -> Value {
    let mut value = project_agent(name, identity);
    value["project_id"] = json!(id);
    value
}

/// A project is its record: worktrees of one repository share its group, two
/// repositories of one name keep their own, and Chats is one group by id or
/// name. A record renamed renames its group once.
#[test]
fn groups_are_keyed_by_project_record_and_renamed_with_it() {
    let (_directory, harness, mut router) = grouped_fixture();
    harness.lock().agents = vec![
        record_agent("git:https://git.example.dev/a/api", "api", "a"),
        record_agent("git:https://git.example.dev/a/api", "api", "b"),
        record_agent("git:https://git.example.dev/b/api", "b/api", "c"),
        record_agent("chats", vendetta_protocol::CHATS, "d"),
        project_agent(vendetta_protocol::CHATS, "e"),
    ];
    router.tick().unwrap();
    let groups: Vec<Option<String>> = router
        .state
        .topics
        .iter()
        .map(|topic| topic.destination.as_ref().unwrap().group.clone())
        .collect();
    assert_eq!(groups[0], groups[1]);
    assert_ne!(groups[0], groups[2]);
    assert_eq!(groups[3], groups[4]);
    assert_eq!(
        harness.lock().group_creates,
        [
            "git:https://git.example.dev/a/api",
            "git:https://git.example.dev/b/api",
            vendetta_protocol::CHATS
        ]
    );
    assert_eq!(router.state.projects[0].shown(), "api");
    assert_eq!(router.state.projects[1].shown(), "b/api");
    harness.lock().arranged_groups.clear();
    for agent in &mut harness.lock().agents[..2] {
        agent["project"] = json!("service");
    }
    router.tick().unwrap();
    router.tick().unwrap();
    let renamed: Vec<_> = harness
        .lock()
        .arranged_groups
        .iter()
        .filter(|(_, _, rename, _)| *rename)
        .cloned()
        .collect();
    assert_eq!(
        renamed,
        [(groups[0].clone().unwrap(), "service".into(), true, false)]
    );
    assert_eq!(router.state.projects[0].shown(), "service");
}

/// A chat in a session of another name stays in Chats, named Chats; a name a
/// chat's session once gave the group goes.
#[test]
fn chats_keeps_its_name_whatever_session_a_chat_runs_in() {
    let (_directory, harness, mut router) = grouped_fixture();
    harness.lock().agents = vec![record_agent("chats", "misc", "a")];
    router.tick().unwrap();
    router.tick().unwrap();
    let chats = |router: &Router| {
        router
            .state
            .projects
            .iter()
            .find(|group| group.project == vendetta_protocol::CHATS)
            .unwrap()
            .shown()
            .to_owned()
    };
    assert_eq!(harness.lock().group_creates, [vendetta_protocol::CHATS]);
    assert_eq!(chats(&router), vendetta_protocol::CHATS);
    assert!(
        harness
            .lock()
            .arranged_groups
            .iter()
            .all(|(_, name, _, _)| name == vendetta_protocol::CHATS)
    );
    // As this bug left it: Chats named after a chat's session.
    let index = router
        .state
        .projects
        .iter()
        .position(|group| group.project == vendetta_protocol::CHATS)
        .unwrap();
    router.state.projects[index].name = "misc".into();
    harness.lock().arranged_groups.clear();
    router.tick().unwrap();
    assert_eq!(chats(&router), vendetta_protocol::CHATS);
    assert_eq!(
        harness.lock().arranged_groups.last().unwrap().1,
        vendetta_protocol::CHATS
    );
}

fn named_agent(id: &str, session: &str, name: &str, identity: &str) -> Value {
    let mut value = record_agent(id, session, identity);
    value["project_name"] = json!(name);
    value
}

/// A group and its chats are titled with the record's name, never a terminal
/// session's: two sessions of one project leave the group's name alone. A
/// record renamed retitles its group, its live chats, and its ended ones.
#[test]
fn groups_and_chats_take_the_records_name_not_a_sessions() {
    let (_directory, harness, mut router) = grouped_fixture();
    let api = "git:https://git.example.dev/a/api";
    harness.lock().agents = vec![
        named_agent(api, "api", "api", "a"),
        named_agent(api, "api-2", "api", "b"),
        named_agent(api, "api", "api", "c"),
    ];
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(router.state.projects[0].shown(), "api");
    assert!(
        harness
            .lock()
            .arranged_groups
            .iter()
            .all(|(_, name, _, _)| name == "api"),
        "{:?}",
        harness.lock().arranged_groups
    );
    let names = |router: &Router| -> Vec<String> {
        router
            .state
            .topics
            .iter()
            .map(|topic| topic.name.split_once(' ').unwrap().1.to_owned())
            .collect()
    };
    assert!(
        names(&router).iter().all(|name| name.starts_with("api / ")),
        "{:?}",
        names(&router)
    );
    // c ends; then the record is renamed.
    harness.lock().agents.pop();
    router.tick().unwrap();
    for agent in &mut harness.lock().agents {
        agent["project_name"] = json!("service");
    }
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(router.state.projects[0].shown(), "service");
    assert!(
        names(&router)
            .iter()
            .all(|name| name.starts_with("service / ")),
        "{:?}",
        names(&router)
    );
}

fn groups_of(router: &Router) -> Vec<Option<String>> {
    router
        .state
        .topics
        .iter()
        .map(|topic| topic.destination.as_ref().unwrap().group.clone())
        .collect()
}

/// A group keyed by a terminal session's name, from before project records,
/// merges into its record's group once its live agents report that record:
/// its ended chats move too, and the group goes.
#[test]
fn a_sessions_group_merges_into_its_records() {
    let (_directory, harness, mut router) = grouped_fixture();
    harness.lock().agents = vec![
        project_agent("api-cron", "a"),
        project_agent("api-cron", "b"),
    ];
    router.tick().unwrap();
    assert_eq!(
        groups_of(&router),
        [Some("group-1".into()), Some("group-1".into())]
    );
    // b ends; a's worker now keeps records.
    let api = "git:https://git.example.dev/a/api";
    harness.lock().agents = vec![named_agent(api, "api-cron", "api", "a")];
    router.tick().unwrap();
    assert_eq!(
        groups_of(&router),
        [Some("group-2".into()), Some("group-2".into())]
    );
    assert_eq!(
        harness.lock().moved_chats,
        [("group-1".into(), "group-2".into(), None)]
    );
    assert_eq!(harness.lock().group_creates, ["api-cron", api]);
    assert!(
        router
            .state
            .projects
            .iter()
            .all(|group| group.id.as_deref() != Some("group-1"))
    );
    // Settled: nothing moves again.
    router.tick().unwrap();
    assert_eq!(harness.lock().moved_chats.len(), 1);
}

/// The fixture's chat with a waiting message in it, once its group changed:
/// `before` sends it. Its new destination.
fn regrouped(
    harness: &Arc<Mutex<Harness>>,
    router: &mut Router,
    before: impl Fn(&Arc<Mutex<Harness>>, &mut Router),
) -> Destination {
    harness.lock().holds_behind_questions = true;
    harness.lock().agents = vec![project_agent("api-cron", "a")];
    router.tick().unwrap();
    before(harness, router);
    let mut agent = harness.lock().agents[0].clone();
    agent["project_id"] = json!("git:https://git.example.dev/a/api");
    agent["project_name"] = json!("api");
    harness.lock().agents = vec![agent];
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    assert_eq!(destination.group.as_deref(), Some("group-2"));
    destination
}

/// A chat's waiting messages follow it to its project's other group: read,
/// each says so, Cancel reaches the worker, and a restart follows them there.
#[test]
fn a_chat_that_changes_group_keeps_its_waiting_messages() {
    use crate::app_wire::Receipt;
    let (_directory, harness, mut router) = grouped_fixture();
    let waiting = |id: &str| json!({"prompt":id,"delivery":"waiting","cancellable":true});
    let destination = regrouped(&harness, &mut router, |harness, router| {
        for (sequence, id) in [(42, "p1"), (43, "p2")] {
            harness.lock().input_receipt =
                Some(json!({"id":"live-a","submitted":true,"prompt":id,"delivery":"waiting"}));
            harness.lock().prompts.push(waiting(id));
            update(router, harness, sequence, "waits", false);
            router.tick().unwrap();
        }
    });
    harness.lock().prompts = vec![waiting("p1"), json!({"prompt":"p2","delivery":"read"})];
    router.receipts.due = true;
    router.tick().unwrap();
    assert_eq!(
        harness.lock().input_deliveries.last(),
        Some(&("owner-message-43".into(), Some(Receipt::Read)))
    );
    assert_eq!(harness.lock().delivered_to, Some(destination.clone()));
    let saved = serde_json::to_value(&router.state.waiting).unwrap();
    assert_eq!(saved.as_array().unwrap().len(), 1);
    assert_eq!(saved[0]["destination"]["group"], "group-2");
    super::outcomes::cancel(&harness, 44, destination, "owner-message-42");
    router.tick().unwrap();
    let harness = harness.lock();
    let asked = harness
        .calls
        .iter()
        .any(|(to, args)| to == "cancel_prompt" && args["prompt"] == "p1");
    assert!(asked, "the worker withdraws it");
    let last = harness.input_deliveries.last();
    assert_eq!(
        last,
        Some(&("owner-message-42".into(), Some(Receipt::Cancelled)))
    );
}

/// So do those held here, behind an approval: Cancel takes one back, and the
/// other goes once the approval is over.
#[test]
fn a_chat_that_changes_group_keeps_what_is_held_for_its_agent() {
    use crate::app_wire::Receipt;
    let (_directory, harness, mut router) = grouped_fixture();
    let destination = regrouped(&harness, &mut router, |harness, router| {
        harness.lock().agents[0]["state"] = json!("approval");
        for (sequence, text) in [(42, "one"), (43, "two")] {
            update(router, harness, sequence, text, false);
            router.tick().unwrap();
        }
        assert_eq!(router.held_prompts["conversation-a"].len(), 2);
    });
    super::outcomes::cancel(&harness, 44, destination, "owner-message-42");
    router.tick().unwrap();
    assert_eq!(
        harness.lock().input_deliveries.last(),
        Some(&("owner-message-42".into(), Some(Receipt::Cancelled)))
    );
    harness.lock().agents[0]["state"] = json!("idle");
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(super::question_menus::sent_prompts(&harness), ["two"]);
    assert_eq!(super::question_menus::last_delivery(&harness, 43), None);
}

/// So does an open delete confirmation: its Yes deletes the chat.
#[test]
fn a_chat_that_changes_group_keeps_its_delete_confirmation() {
    let (_directory, harness, mut router) = grouped_fixture();
    let destination = regrouped(&harness, &mut router, |harness, router| {
        update(router, harness, 42, "/delete", false);
        router.tick().unwrap();
        assert_eq!(router.delete_confirmations.len(), 1);
    });
    let token = button(&harness, "Yes, delete");
    click(&harness, 43, destination, &token);
    router.tick().unwrap();
    let said = harness.lock().callbacks.last().unwrap().1.clone();
    assert!(said.starts_with("Deletion accepted"), "{said}");
}

/// So does a failed voice note's Retry.
#[test]
fn a_chat_that_changes_group_keeps_its_voice_retry() {
    let (_directory, harness, mut router) = grouped_fixture();
    harness.lock().voices.insert(
        "private-voice-file".into(),
        super::super::harness::tagged_wav(1),
    );
    router.transcriber = Some(Arc::new(FakeTranscriber {
        harness: harness.clone(),
        text: "heard on retry".into(),
    }));
    let destination = regrouped(&harness, &mut router, |harness, router| {
        // Where a failed voice note offers Retry.
        harness.lock().telegram = true;
        harness.lock().fail_transcription = true;
        queue_voice(router, harness, 42);
        tick_voice(router).unwrap();
        harness.lock().fail_transcription = false;
    });
    let token = retry_button(&harness).expect("a Retry button");
    click(&harness, 43, destination, &token);
    tick_voice(&mut router).unwrap();
    assert_eq!(
        super::question_menus::sent_prompts(&harness),
        ["heard on retry"]
    );
}

/// So does an album whose first members came before the move, with what was
/// sent behind it: all go once, and nothing is told as lost.
#[test]
fn a_chat_that_changes_group_keeps_its_split_album() {
    let (_directory, harness, mut router) = grouped_fixture();
    for id in ["file-42", "file-44"] {
        let mut harness = harness.lock();
        harness.documents.insert(id.into(), b"file".to_vec());
    }
    let destination = regrouped(&harness, &mut router, |harness, router| {
        let destination = router.state.topics[0].destination.clone().unwrap();
        let member = super::albums::album_member(42, destination);
        harness.lock().rich_updates.push(member);
        update(router, harness, 43, "behind", false);
        router.tick().unwrap();
        assert_eq!(router.deferred_inputs.len(), 1);
    });
    let member = super::albums::album_member(44, destination.clone());
    harness.lock().rich_updates.push(member);
    router.tick().unwrap();
    assert_eq!(router.albums.len(), 1);
    assert_eq!(router.state.albums.len(), 1);
    super::albums::quiet_album(&mut router);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let sent = super::question_menus::sent_prompts(&harness);
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(
        sent[0].contains("caption-42") && sent[0].contains("caption-44"),
        "{sent:?}"
    );
    assert_eq!(sent[1], "behind");
}

/// A sandbox is its own project (owner, 2026-12-04). Its agents' chats that
/// sat with a checkout of the same repository, once both carried that
/// repository's id, move to the sandbox project's group once: the live ones,
/// and the sandbox's ended ones with them. The host checkout's own chats stay,
/// and its group's name-keyed one, from before records, merges whole.
#[test]
fn a_sandbox_projects_chats_leave_a_checkout_of_its_repository() {
    let (_directory, harness, mut router) = grouped_fixture();
    let sandboxed = |identity: &str, id: &str, name: &str| {
        let mut agent = named_agent(id, "company", name, identity);
        let inner = vendetta_protocol::conversation_key("", "claude", 0, "", identity);
        agent["conversation_key"] =
            json!(vendetta_protocol::sandbox_key("company", &inner).unwrap());
        agent["sandbox"] = json!({"name": "company", "state": "running", "pid": 7,
            "pane": "%1", "window": "@1", "session": "$0", "host_pane": null});
        agent
    };
    let repo = "git:https://git.example.dev/a/company";
    let own = "local:company:00ff";
    // Before: a name-keyed group from before records, then the sandbox's
    // agents and the host checkout's sharing the repository's group.
    harness.lock().agents = vec![project_agent("company", "old")];
    router.tick().unwrap();
    harness.lock().agents = vec![
        project_agent("company", "old"),
        named_agent(repo, "web", "web", "host"),
        sandboxed("ended", repo, "web"),
        sandboxed("live", repo, "web"),
    ];
    router.tick().unwrap();
    assert_eq!(
        groups_of(&router),
        [
            Some("group-1".into()),
            Some("group-2".into()),
            Some("group-2".into()),
            Some("group-2".into())
        ]
    );
    // The sandbox's agents now carry its own project; one of them ended.
    harness.lock().agents = vec![
        sandboxed("old", own, "company"),
        named_agent(repo, "web", "web", "host"),
        sandboxed("live", own, "company"),
    ];
    // The old one's chat is a sandbox's too, as the host wrapped it.
    router.state.topics[0].conversation_key = harness.lock().agents[0]["conversation_key"]
        .as_str()
        .unwrap()
        .to_owned();
    router.tick().unwrap();
    let groups = groups_of(&router);
    let company = groups[0].clone();
    assert_ne!(company, Some("group-1".into()));
    assert_ne!(company, Some("group-2".into()));
    assert_eq!(
        groups,
        [
            company.clone(),
            Some("group-2".into()),
            company.clone(),
            company.clone()
        ]
    );
    assert!(
        router
            .state
            .projects
            .iter()
            .all(|group| group.id.as_deref() != Some("group-1"))
    );
    assert!(
        router
            .state
            .projects
            .iter()
            .any(|group| group.project == own && group.id == company)
    );
    // Settled: nothing moves again.
    let moves = harness.lock().moved_chats.len();
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(harness.lock().moved_chats.len(), moves);
}

/// Another person's sandbox's chats, keyed by its project's name and that
/// person, follow its name once it is the sandbox's own: the live ones and
/// the sandbox's ended ones there, and the group they leave goes. Another
/// shared project's chats stay.
#[test]
fn a_shared_sandboxs_chats_follow_its_own_projects_name() {
    let (_directory, harness, mut router) = grouped_fixture();
    let shared = |identity: &str, project: &str, sandbox: Option<&str>| {
        let mut agent = project_agent(project, identity);
        let inner = vendetta_protocol::conversation_key("", "claude", 0, "", identity);
        let own = match sandbox {
            Some(sandbox) => vendetta_protocol::sandbox_key(sandbox, &inner).unwrap(),
            None => inner,
        };
        agent["conversation_key"] = json!(vendetta_protocol::peer_key("ana", &own).unwrap());
        let pid = 100 + u32::from(identity.as_bytes()[0]);
        let process = vendetta_protocol::process_key("boot", "claude", pid, "7");
        let process = match sandbox {
            Some(sandbox) => vendetta_protocol::sandbox_key(sandbox, &process).unwrap(),
            None => process,
        };
        agent["process_key"] = json!(vendetta_protocol::peer_key("ana", &process).unwrap());
        agent["shared"] = json!({"by": "Ana", "person": "ana", "key": own, "state": "linked"});
        agent
    };
    harness.lock().agents = vec![
        shared("ended", "web", Some("company")),
        shared("live", "web", Some("company")),
        shared("host", "recipes", None),
    ];
    router.tick().unwrap();
    let before = groups_of(&router);
    assert_eq!(before[0], before[1]);
    assert_ne!(before[0], before[2]);
    harness.lock().agents = vec![
        shared("live", "company", Some("company")),
        shared("host", "recipes", None),
    ];
    router.tick().unwrap();
    let groups = groups_of(&router);
    assert_eq!(groups[0], groups[1]);
    assert_ne!(groups[0], before[0]);
    assert_eq!(groups[2], before[2]);
    assert!(
        router
            .state
            .projects
            .iter()
            .all(|group| group.id != before[0])
    );
    assert!(router.state.projects.iter().any(|group| {
        group.id == groups[0] && group.project == crate::shared_project("ana", "company")
    }));
    // A shared project's other agents never move for a name.
    harness.lock().agents = vec![shared("host", "recipes-2", None)];
    let moves = harness.lock().moved_chats.len();
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(harness.lock().moved_chats.len(), moves);
}

/// A project run in a sandbox of its own (#161) is a new record under the
/// old one's name: the old record's group, ended chats too, goes with its
/// live chats into the new one's.
#[test]
fn a_project_moved_into_its_sandbox_takes_its_groups_chats() {
    let (_directory, harness, mut router) = grouped_fixture();
    let api = "git:https://git.example.dev/a/api";
    let own = "local:api:00ff";
    harness.lock().agents = vec![
        named_agent(api, "api", "api", "ended"),
        named_agent(api, "api", "api", "live"),
    ];
    router.tick().unwrap();
    let before = groups_of(&router);
    assert_eq!(before[0], before[1]);
    harness.lock().agents = vec![named_agent(own, "api", "api", "live")];
    router.tick().unwrap();
    let groups = groups_of(&router);
    assert_eq!(groups[0], groups[1]);
    assert_ne!(groups[0], before[0]);
    assert!(
        router
            .state
            .projects
            .iter()
            .all(|group| group.id != before[0])
    );
    // A record's group whose record a live agent still reports stays, though
    // another's chat leaving it reports its name, as a name read late.
    let web = "git:https://git.example.dev/a/web";
    harness.lock().agents = vec![
        named_agent(web, "web", "web", "w-stays"),
        named_agent(web, "web", "web", "w-leaves"),
    ];
    router.tick().unwrap();
    let start = groups_of(&router).len() - 2;
    harness.lock().agents = vec![
        named_agent(web, "web", "web", "w-stays"),
        named_agent(own, "web", "web", "w-leaves"),
    ];
    router.tick().unwrap();
    let groups = groups_of(&router);
    assert_ne!(groups[start], groups[start + 1]);
    // Another project's group of another name keeps its ended chats.
    let site = "git:https://git.example.dev/a/site";
    harness.lock().agents = vec![
        named_agent(site, "site", "site", "s-ended"),
        named_agent(site, "site", "site", "s-live"),
    ];
    router.tick().unwrap();
    harness.lock().agents = vec![named_agent(own, "site", "api", "s-live")];
    router.tick().unwrap();
    let groups = groups_of(&router);
    assert_ne!(groups[groups.len() - 2], groups[groups.len() - 1]);
}

/// A session's group holding agents of two records moves only their live
/// chats, each to its record's group; an agent with no record stays.
#[test]
fn a_mixed_sessions_group_moves_only_live_chats() {
    let (_directory, harness, mut router) = grouped_fixture();
    harness.lock().agents = vec![
        project_agent("work", "a"),
        project_agent("work", "b"),
        project_agent("work", "c"),
    ];
    router.tick().unwrap();
    let api = "git:https://git.example.dev/a/api";
    let site = "git:https://git.example.dev/a/site";
    harness.lock().agents = vec![
        named_agent(api, "work", "api", "a"),
        named_agent(site, "work", "site", "b"),
        project_agent("work", "c"),
    ];
    router.tick().unwrap();
    let threads: Vec<String> = router
        .state
        .topics
        .iter()
        .map(|topic| topic.destination.as_ref().unwrap().thread.clone().unwrap())
        .collect();
    let groups = groups_of(&router);
    assert_eq!(groups[2].as_deref(), Some("group-1"));
    assert_ne!(groups[0], groups[1]);
    assert!(
        groups[..2]
            .iter()
            .all(|group| group.as_deref() != Some("group-1"))
    );
    let moved = harness.lock().moved_chats.clone();
    assert_eq!(moved.len(), 2);
    assert_eq!(moved[0].2, Some(vec![threads[0].clone()]));
    assert_eq!(moved[1].2, Some(vec![threads[1].clone()]));
    assert!(
        router
            .state
            .projects
            .iter()
            .any(|group| group.id.as_deref() == Some("group-1"))
    );
}

/// A record's group made for an agent misfiled there, as one whose folder
/// was removed and read as the repository above it, goes once the agent
/// reports its own record again: nothing else was ever in it. One that
/// holds another chat stays, and only the live chat moves.
#[test]
fn a_group_holding_only_misfiled_chats_goes_with_them() {
    let (_directory, harness, mut router) = grouped_fixture();
    let vendetta = "git:https://git.example.dev/a/vendetta";
    let parent = "git:https://git.example.dev/a/projects";
    harness.lock().agents = vec![
        record_agent(vendetta, "vendetta", "a"),
        record_agent(vendetta, "vendetta", "c"),
    ];
    router.tick().unwrap();
    harness.lock().agents = vec![
        record_agent(parent, "projects", "a"),
        record_agent(vendetta, "vendetta", "c"),
    ];
    router.tick().unwrap();
    assert_eq!(
        groups_of(&router),
        [Some("group-2".into()), Some("group-1".into())]
    );
    harness.lock().agents = vec![
        record_agent(vendetta, "vendetta", "a"),
        record_agent(vendetta, "vendetta", "c"),
    ];
    router.tick().unwrap();
    assert_eq!(
        groups_of(&router),
        [Some("group-1".into()), Some("group-1".into())]
    );
    assert_eq!(
        harness.lock().moved_chats.last().cloned(),
        Some(("group-2".into(), "group-1".into(), None))
    );
    assert!(
        router
            .state
            .projects
            .iter()
            .all(|group| group.project != parent)
    );
    // Settled: nothing moves again.
    let moves = harness.lock().moved_chats.len();
    router.tick().unwrap();
    assert_eq!(harness.lock().moved_chats.len(), moves);

    // The parent's own chat in its group: the misfiled one moves alone.
    harness.lock().agents = vec![
        record_agent(parent, "projects", "b"),
        record_agent(parent, "projects", "a"),
        record_agent(vendetta, "vendetta", "c"),
    ];
    router.tick().unwrap();
    harness.lock().agents = vec![
        record_agent(parent, "projects", "b"),
        record_agent(vendetta, "vendetta", "a"),
        record_agent(vendetta, "vendetta", "c"),
    ];
    router.tick().unwrap();
    let (from, into, threads) = harness.lock().moved_chats.last().cloned().unwrap();
    assert_eq!(into, "group-1");
    assert_eq!(threads.map(|threads| threads.len()), Some(1));
    assert!(
        router
            .state
            .projects
            .iter()
            .any(|group| group.id.as_deref() == Some(from.as_str()))
    );
}
