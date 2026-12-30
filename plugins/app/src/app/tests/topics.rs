//! Topics, groups, teams, and what each chat's binding shows.
use super::*;

#[test]
fn names_split_into_state_and_display_text() {
    assert_eq!(parse_name("⚠ p / t"), (TopicState::Approval, "p / t"));
    assert_eq!(parse_name("? Master"), (TopicState::Question, "Master"));
    assert_eq!(parse_name("■ p / t"), (TopicState::Exited, "p / t"));
    assert_eq!(
        parse_name("plain name"),
        (TopicState::Unknown, "plain name")
    );
}

#[test]
fn topics_persist_metadata_but_not_messages() {
    let (directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    app.send(
        &destination,
        &rendered(json!({"text":"secret reply","format":"markdown"})),
    )
    .unwrap();
    let raw = fs::read_to_string(directory.path().join(TOPICS_FILE)).unwrap();
    assert!(raw.contains("vendetta / tests") && !raw.contains("secret reply"));
    let reopened = Hub::open(directory.path().to_path_buf()).unwrap();
    let snapshot = reopened.lock().snapshot_json();
    assert_eq!(snapshot["topics"][0]["state"], "running");
    assert!(snapshot["messages"].as_array().unwrap().is_empty());
    assert_ne!(snapshot["epoch"], hub.lock().snapshot_json()["epoch"]);
}

#[test]
fn a_managers_team_updates_setting_shows_on_its_topic_and_a_change_reemits_it() {
    let (_directory, hub, mut app) = hub();
    let manager = topic(&mut app).thread.unwrap();
    let mut state = hub.lock();
    let place = |on| {
        HashMap::from([(
            manager.clone(),
            Placement {
                manager: true,
                team_updates: Some(on),
                ..Default::default()
            },
        )])
    };
    let (epoch, seq) = (state.epoch.clone(), state.seq);
    state.set_teams(place(false));
    state.set_teams(place(true));
    let shown: Vec<Value> = state
        .events_after(&epoch, seq)
        .unwrap()
        .iter()
        .map(|event| serde_json::from_str::<Value>(event).unwrap())
        .filter(|event| event["type"] == "topic")
        .map(|event| event["topic"].clone())
        .collect();
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert_eq!(shown[0]["team_updates"], false);
    assert_eq!(shown[1]["team_updates"], true);
    // Released from managing, the topic carries none.
    state.set_teams(HashMap::new());
    let snapshot = state.snapshot_json();
    let topic = snapshot["topics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|topic| topic["id"] == manager.as_str())
        .unwrap();
    assert!(topic.get("team_updates").is_none(), "{topic}");
}

#[test]
fn a_chats_team_place_shows_on_its_topic_and_changes_reemit_it() {
    let (_directory, hub, mut app) = hub();
    let manager = topic(&mut app).thread.unwrap();
    let group = hub.lock().topic(&manager).unwrap().group.clone();
    let member = app
        .create("▶ vendetta / member", group.as_deref())
        .unwrap()
        .thread
        .unwrap();
    let mut state = hub.lock();
    let (epoch, seq) = (state.epoch.clone(), state.seq);
    state.set_teams(HashMap::from([
        (
            manager.clone(),
            Placement {
                manager: true,
                managers: Vec::new(),
                ..Default::default()
            },
        ),
        (
            member.clone(),
            Placement {
                manager: false,
                managers: vec![manager.clone(), "t-missing".into()],
                ..Default::default()
            },
        ),
        // A chat this hub does not have is never named as a manager.
        (
            "t-elsewhere".into(),
            Placement {
                manager: false,
                managers: vec!["t-missing".into()],
                ..Default::default()
            },
        ),
    ]));
    let shown: Vec<Value> = state
        .events_after(&epoch, seq)
        .unwrap()
        .iter()
        .map(|event| serde_json::from_str::<Value>(event).unwrap())
        .filter(|event| event["type"] == "topic")
        .map(|event| event["topic"].clone())
        .collect();
    assert_eq!(shown.len(), 2, "{shown:?}");
    let by_id = |id: &str| {
        shown
            .iter()
            .find(|topic| topic["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(by_id(&manager)["manager"], true);
    assert!(by_id(&manager).get("managers").is_none());
    assert_eq!(by_id(&member)["manager"], false);
    assert_eq!(by_id(&member)["managers"], json!([manager]));
    let snapshot = state.snapshot_json();
    assert!(
        snapshot["topics"].as_array().unwrap().iter().any(|topic| {
            topic["id"] == member.as_str() && topic["managers"] == json!([manager])
        })
    );
    // The same places again tell no one; a release re-emits only the member.
    let seq = state.seq;
    let teams = state.teams.clone();
    state.set_teams(teams);
    assert_eq!(state.seq, seq);
    state.set_teams(HashMap::from([(
        manager.clone(),
        Placement {
            manager: true,
            managers: Vec::new(),
            ..Default::default()
        },
    )]));
    let released: Vec<Value> = state
        .events_after(&epoch, seq)
        .unwrap()
        .iter()
        .map(|event| serde_json::from_str::<Value>(event).unwrap())
        .filter(|event| event["type"] == "topic")
        .map(|event| event["topic"].clone())
        .collect();
    assert_eq!(released.len(), 1);
    assert_eq!(released[0]["id"], member.as_str());
    assert!(released[0].get("managers").is_none());
}

#[test]
fn a_chat_is_muted_as_its_router_reports_and_devices_hear_each_change() {
    let (_directory, hub, mut app) = hub();
    let chat = topic(&mut app).thread.unwrap();
    let mut state = hub.lock();
    let muted_events = |state: &State, from: u64| -> Vec<bool> {
        state
            .events_after(&state.epoch, from)
            .unwrap()
            .iter()
            .map(|event| serde_json::from_str::<Value>(event).unwrap())
            .filter(|event| event["type"] == "topic")
            .map(|event| event["topic"]["muted"].as_bool().unwrap())
            .collect()
    };
    let report = |muted| {
        vec![crate::app::BoundChat {
            topic: chat.clone(),
            conversation_key: "conversation-a".to_owned(),
            muted,
            ..Default::default()
        }]
    };
    let start = state.seq;
    assert_eq!(
        state.wire_topic(state.topic(&chat).unwrap()).conversation,
        None
    );
    // Bound, the chat names its conversation's hash.
    state.set_chats(report(false));
    assert_eq!(muted_events(&state, start), [false]);
    assert_eq!(
        state.wire_topic(state.topic(&chat).unwrap()).conversation,
        Some(vendetta_protocol::reference::conversation_hash(
            "conversation-a"
        ))
    );
    state.set_chats(report(false));
    assert_eq!(muted_events(&state, start), [false], "nothing changed");
    state.set_chats(report(true));
    state.set_chats(report(true));
    assert_eq!(muted_events(&state, start), [false, true]);
    assert!(state.wire_topic(state.topic(&chat).unwrap()).muted);
    state.set_chats(report(false));
    assert_eq!(muted_events(&state, start), [false, true, false]);
    // A chat the router no longer reports is not muted, and names no conversation.
    state.set_chats(report(true));
    state.set_chats(Vec::new());
    assert_eq!(
        muted_events(&state, start),
        [false, true, false, true, false]
    );
    assert_eq!(
        state.wire_topic(state.topic(&chat).unwrap()).conversation,
        None
    );
}

/// A chat carries the checkout its agent works in, by which apps group a
/// project's chats; devices hear when it moves to another.
#[test]
fn a_chat_carries_its_checkout_and_devices_hear_it_change() {
    let (_directory, hub, mut app) = hub();
    let chat = topic(&mut app).thread.unwrap();
    let mut state = hub.lock();
    let report = |path: &str, branch: &str| {
        vec![crate::app::BoundChat {
            topic: chat.clone(),
            conversation_key: "conv".to_owned(),
            checkout: Some(wire::TopicCheckout {
                place: "host".into(),
                path: path.into(),
                name: crate::app_wire::folder_name(path),
                branch: Some(branch.into()),
                cwd: Some(format!("~{path}")),
            }),
            ..Default::default()
        }]
    };
    let start = state.seq;
    state.set_chats(report("/p/wt/fix", "fix"));
    state.set_chats(report("/p/wt/fix", "fix"));
    // A branch switched in the same checkout reaches devices too.
    state.set_chats(report("/p/wt/fix", "fix-2"));
    state.set_chats(report("/p/api", "main"));
    let checkouts: Vec<Value> = state
        .events_after(&state.epoch, start)
        .unwrap()
        .iter()
        .map(|event| serde_json::from_str::<Value>(event).unwrap())
        .filter(|event| event["type"] == "topic")
        .map(|event| {
            let checkout = &event["topic"]["checkout"];
            json!([checkout["name"], checkout["branch"], checkout["cwd"]])
        })
        .collect();
    assert_eq!(
        checkouts,
        [
            json!(["fix", "fix", "~/p/wt/fix"]),
            json!(["fix", "fix-2", "~/p/wt/fix"]),
            json!(["api", "main", "~/p/api"])
        ]
    );
}

#[test]
fn a_sandbox_agents_chat_shows_its_sandbox_and_devices_hear_its_state_change() {
    let (_directory, hub, mut app) = hub();
    let chat = topic(&mut app).thread.unwrap();
    let mut state = hub.lock();
    let sandboxes = |state: &State, from: u64| -> Vec<Value> {
        state
            .events_after(&state.epoch, from)
            .unwrap()
            .iter()
            .map(|event| serde_json::from_str::<Value>(event).unwrap())
            .filter(|event| event["type"] == "topic")
            .map(|event| event["topic"]["sandbox"].clone())
            .collect()
    };
    let report = |sandbox: Option<wire::SandboxState>| {
        vec![crate::app::BoundChat {
            topic: chat.clone(),
            conversation_key: "vendetta:machine:v1/9:groceries/4:abcd".to_owned(),
            sandbox: sandbox.map(|state| wire::AgentSandbox {
                name: "groceries".into(),
                state,
            }),
            ..Default::default()
        }]
    };
    let start = state.seq;
    state.set_chats(report(Some(wire::SandboxState::Running)));
    state.set_chats(report(Some(wire::SandboxState::Running)));
    state.set_chats(report(Some(wire::SandboxState::Unreachable)));
    assert_eq!(
        sandboxes(&state, start),
        [
            json!({"name": "groceries", "state": "running"}),
            json!({"name": "groceries", "state": "unreachable"}),
        ]
    );
    state.set_chats(report(None));
    assert_eq!(sandboxes(&state, start).last(), Some(&Value::Null));
    assert_eq!(state.wire_topic(state.topic(&chat).unwrap()).sandbox, None);
}

#[test]
fn a_shared_project_is_its_own_group_with_its_sharer_and_its_chats_say_who_shares_them() {
    let (_directory, hub, mut app) = hub();
    let project = crate::shared_project("georgi", "groceries");
    let group = app.create_group(&project, &project).unwrap();
    let own = app.create_group("groceries", "groceries").unwrap();
    let chat = app
        .create(
            &format!("✓ {} / Pantry", crate::project_label(&project)),
            Some(&group),
        )
        .unwrap()
        .thread
        .unwrap();
    let mine = app
        .create("✓ groceries / Shopping", Some(&own))
        .unwrap()
        .thread
        .unwrap();
    let mut state = hub.lock();
    let start = state.seq;
    let shared = wire::SharedFrom {
        by: "Georgi".into(),
        state: wire::PeerState::Linked,
    };
    let sandbox = wire::AgentSandbox {
        name: "groceries".into(),
        state: wire::SandboxState::Running,
    };
    let given = wire::ShareTo {
        id: "s-1".into(),
        name: "Ana".into(),
    };
    state.set_chats(vec![
        crate::app::BoundChat {
            topic: chat.clone(),
            conversation_key: "peer-key".into(),
            sandbox: Some(sandbox.clone()),
            shared: Some(shared.clone()),
            ..Default::default()
        },
        crate::app::BoundChat {
            topic: mine.clone(),
            conversation_key: "own-key".into(),
            sandbox: Some(sandbox.clone()),
            shares: vec![given.clone()],
            ..Default::default()
        },
    ]);
    let topic = state.wire_topic(state.topic(&chat).unwrap());
    assert_eq!(topic.shared, Some(shared));
    assert_eq!(topic.title, "Pantry");
    // A notice and a mention name it as every list does.
    assert_eq!(
        state.group_title(&group).as_deref(),
        Some("groceries · Georgi")
    );
    assert_eq!(state.group_title(&own).as_deref(), Some("groceries"));
    assert_eq!(
        state.wire_topic(state.topic(&mine).unwrap()).shares,
        [given]
    );
    let groups: Vec<Value> = state
        .events_after(&state.epoch, start)
        .unwrap()
        .iter()
        .map(|event| serde_json::from_str::<Value>(event).unwrap())
        .filter(|event| event["type"] == "group")
        .map(|event| event["group"].clone())
        .collect();
    assert!(
        groups.contains(
            &json!({"id": group, "name": "groceries", "shared_by": "Georgi", "shared_state": "linked",
        "sandbox": {"name": "groceries", "state": "running"}})
        ),
        "{groups:?}"
    );
    assert!(
        groups.contains(&json!({"id": own, "name": "groceries",
        "sandbox": {"name": "groceries", "state": "running"}})),
        "{groups:?}"
    );
    // Each is pinned by its own title.
    for pinned in ["groceries · Georgi", "groceries"] {
        state.set_owner_pins(vendetta_protocol::rpc::teams::Pins {
            agents: Vec::new(),
            projects: vec![pinned.to_owned()],
        });
        state.flush_list();
        let list = state.snapshot_json()["list"].clone();
        assert_eq!(list["sections"][1]["title"], pinned, "{list}");
    }
}

/// A record's group titles its chats and notices by the record's name, never
/// its id.
#[test]
fn a_records_chats_are_titled_by_its_name() {
    let (_directory, hub, mut app) = hub();
    let group = app
        .create_group("local:host:abcd", "delete-project")
        .unwrap();
    let chat = app
        .create("✓ delete-project / Smoke name", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let state = hub.lock();
    assert_eq!(
        state.wire_topic(state.topic(&chat).unwrap()).title,
        "Smoke name"
    );
    assert_eq!(state.group_label(&group).as_deref(), Some("delete-project"));
}

/// Chats is keyed by its name and keeps no other: a chat's tmux session never
/// names it, and a name kept from before reads Chats. A record's group named
/// its own key again drops the name it had.
#[test]
fn chats_keeps_no_other_name_and_a_group_named_its_own_again_drops_one() {
    let (_directory, hub, mut app) = hub();
    let chats = app.create_group(vendetta_protocol::CHATS, "misc").unwrap();
    assert_eq!(
        hub.lock().group_label(&chats).as_deref(),
        Some(vendetta_protocol::CHATS)
    );
    // One kept from before reads Chats, and the router's arranging drops it.
    hub.lock()
        .persisted
        .group_names
        .insert(chats.clone(), "misc".into());
    assert_eq!(
        hub.lock().group_label(&chats).as_deref(),
        Some(vendetta_protocol::CHATS)
    );
    assert_eq!(
        hub.lock().wire_group(&chats, vendetta_protocol::CHATS).name,
        vendetta_protocol::CHATS
    );
    app.arrange_group(&chats, vendetta_protocol::CHATS, true, true)
        .unwrap();
    assert!(!hub.lock().persisted.group_names.contains_key(&chats));
    // A record's group, named after it, then its own key again.
    let record = app.create_group("local:host:abcd", "repo").unwrap();
    assert_eq!(hub.lock().group_label(&record).as_deref(), Some("repo"));
    app.arrange_group(&record, "local:host:abcd", true, false)
        .unwrap();
    assert!(!hub.lock().persisted.group_names.contains_key(&record));
}

/// A session's group merged into its record's: its chats move with it, each
/// device told, and the group goes; moving only some chats keeps it.
#[test]
fn chats_move_between_groups_and_a_merged_group_goes() {
    let (_directory, hub, mut app) = hub();
    let session = app.create_group("api-cron", "").unwrap();
    let record = app
        .create_group("git:https://git.example.dev/a/api", "api")
        .unwrap();
    let first = app.create("a", Some(&session)).unwrap();
    let second = app.create("b", Some(&session)).unwrap();
    let one = vec![first.thread.clone().unwrap()];
    app.move_chats(&session, &record, Some(&one)).unwrap();
    {
        let state = hub.lock();
        assert_eq!(
            state.persisted.topics[&one[0]].group.as_deref(),
            Some(record.as_str())
        );
        assert!(state.persisted.groups.contains_key(&session));
    }
    app.move_chats(&session, &record, None).unwrap();
    let state = hub.lock();
    let second = second.thread.unwrap();
    assert_eq!(
        state.persisted.topics[&second].group.as_deref(),
        Some(record.as_str())
    );
    assert!(!state.persisted.groups.contains_key(&session));
    assert!(state.wire_groups().iter().all(|group| group.id != session));
    let events: Vec<Value> = state
        .recorded()
        .into_iter()
        .map(|(_, event)| serde_json::from_str(&event).unwrap())
        .collect();
    let last = events.last().unwrap();
    assert_eq!(
        (&last["type"], &last["id"]),
        (&json!("group_removed"), &json!(session))
    );
    assert!(events.iter().any(|event| event["type"] == "topic"
        && event["topic"]["id"] == second.as_str()
        && event["topic"]["group"] == record.as_str()));
    drop(state);
    // Again: nothing left to move.
    app.move_chats(&session, &record, None).unwrap();
}

#[test]
fn the_workers_state_shows_at_once_and_only_changes_reemit() {
    let (_directory, hub, mut app) = hub();
    let chat = topic(&mut app).thread.unwrap();
    let mut state = hub.lock();
    state
        .conversation_keys
        .insert(chat.clone(), "vendetta:conversation:v1/k".into());
    let emitted = |state: &mut State, states: &[(&str, TopicState)]| {
        let (epoch, seq) = (state.epoch.clone(), state.seq);
        state.set_live_states(
            &states
                .iter()
                .map(|(key, state)| {
                    (
                        (*key).to_owned(),
                        crate::app::Live {
                            state: *state,
                            turn_started_ms: None,
                            permission_mode: None,
                            choice_ms: None,
                            compacting_ms: None,
                            headless: false,
                            running_jobs: 0,
                            team_member: None,
                        },
                    )
                })
                .collect(),
        );
        state
            .events_after(&epoch, seq)
            .unwrap()
            .iter()
            .map(|event| serde_json::from_str::<Value>(event).unwrap()["topic"]["state"].clone())
            .collect::<Vec<_>>()
    };
    // The saved name says running; the worker says idle: shown idle, once.
    assert_eq!(
        emitted(
            &mut state,
            &[("vendetta:conversation:v1/k", TopicState::Idle)]
        ),
        vec![json!("idle")]
    );
    assert!(
        emitted(
            &mut state,
            &[("vendetta:conversation:v1/k", TopicState::Idle)]
        )
        .is_empty()
    );
    // Another conversation's state changes nothing here.
    assert!(
        emitted(
            &mut state,
            &[
                ("vendetta:conversation:v1/k", TopicState::Idle),
                ("vendetta:conversation:v1/other", TopicState::Running),
            ]
        )
        .is_empty()
    );
    // Unlisted, or its state unknown: the saved name shows again.
    assert_eq!(emitted(&mut state, &[]), vec![json!("running")]);
}

#[test]
fn a_stopped_chat_reads_exited_until_another_process_runs_its_conversation() {
    let (_directory, hub, mut app) = hub();
    let chat = topic(&mut app).thread.unwrap();
    let mut state = hub.lock();
    let key = "vendetta:conversation:v1/k";
    state.conversation_keys.insert(chat.clone(), key.into());
    let list = |state: &mut State, process: Option<&str>| {
        let idle = crate::app::Live {
            state: TopicState::Idle,
            turn_started_ms: None,
            permission_mode: None,
            choice_ms: None,
            compacting_ms: None,
            headless: false,
            running_jobs: 0,
            team_member: None,
        };
        state.set_live_states(
            &process
                .map(|_| (key.to_owned(), idle))
                .into_iter()
                .collect(),
        );
        state.set_processes(
            process
                .map(|process| (key.to_owned(), process.to_owned()))
                .into_iter()
                .collect(),
        );
    };
    let shown = |state: &State| state.wire_topic(state.topic(&chat).unwrap()).state;
    list(&mut state, Some("first"));
    // The Stop is confirmed while the router's name still says idle.
    let (epoch, seq) = (state.epoch.clone(), state.seq);
    state.mark_stopped(&chat, "first");
    let events = state.events_after(&epoch, seq).unwrap();
    let event: Value = serde_json::from_str(&events[0]).unwrap();
    assert_eq!(event["topic"]["state"], "exited");
    // A listing read before the exit, then one after it, change nothing.
    list(&mut state, Some("first"));
    assert_eq!(shown(&state), TopicState::Exited);
    list(&mut state, None);
    assert_eq!(shown(&state), TopicState::Exited);
    list(&mut state, Some("second"));
    assert_eq!(shown(&state), TopicState::Idle);

    // The listing without the agent came before the Stop's reply, and the
    // first one after it already has the resumed agent.
    list(&mut state, None);
    state.mark_stopped(&chat, "second");
    assert_eq!(shown(&state), TopicState::Exited);
    list(&mut state, Some("third"));
    assert_eq!(shown(&state), TopicState::Idle);
    list(&mut state, Some("third"));
    assert_eq!(shown(&state), TopicState::Idle);

    // Resumed before the Stop's reply.
    state.mark_stopped(&chat, "second");
    assert_eq!(shown(&state), TopicState::Idle);
}

#[test]
fn a_chat_counts_the_jobs_of_a_running_turn_and_its_servers() {
    let (_directory, hub, mut app) = hub();
    let chat = topic(&mut app).thread.unwrap();
    let mut state = hub.lock();
    let key = "vendetta:conversation:v1/k";
    state.conversation_keys.insert(chat.clone(), key.into());
    let mut told = |live: TopicState, running_jobs: u32| {
        let (epoch, seq) = (state.epoch.clone(), state.seq);
        let live = crate::app::Live {
            state: live,
            turn_started_ms: None,
            permission_mode: None,
            choice_ms: None,
            compacting_ms: None,
            headless: false,
            running_jobs,
            team_member: None,
        };
        state.set_live_states(&[(key.to_owned(), live)].into());
        let events = state.events_after(&epoch, seq).unwrap();
        (events.iter())
            .map(|event| serde_json::from_str::<Value>(event).unwrap()["topic"].clone())
            .map(|topic| (topic["state"].clone(), topic["running_jobs"].as_u64()))
            .collect::<Vec<_>>()
    };
    told(TopicState::Running, 0);
    assert_eq!(told(TopicState::Running, 2), [(json!("running"), Some(2))]);
    assert!(told(TopicState::Running, 2).is_empty());
    // A server its turn left: ready all the same.
    assert_eq!(told(TopicState::Idle, 1), [(json!("idle"), Some(1))]);
    state.mark_stopped(&chat, "first");
    assert_eq!(
        state.wire_topic(state.topic(&chat).unwrap()).running_jobs,
        0
    );
}

/// An idle manager's chat names the member its team waits for, with the chat a tap opens; one
/// whose chat is not listed is only named, and a turn of its own says nothing of the team.
#[test]
fn an_idle_managers_chat_names_the_member_that_waits() {
    let (_directory, hub, mut app) = hub();
    let chat = topic(&mut app).thread.unwrap();
    let member = topic(&mut app).thread.unwrap();
    let mut state = hub.lock();
    let key = "vendetta:conversation:v1/k";
    state.conversation_keys.insert(chat.clone(), key.into());
    state.chats.insert("member".into(), member.clone());
    let mut told = |live: TopicState, waits: Option<&str>| {
        let live = crate::app::Live {
            state: live,
            turn_started_ms: None,
            permission_mode: None,
            choice_ms: None,
            compacting_ms: None,
            headless: false,
            running_jobs: 0,
            team_member: waits.map(|key| vendetta_protocol::agent::TeamMember {
                conversation_key: Some(key.into()),
                state: vendetta_protocol::State::Approval,
                text: "Spawn check codex needs a sign-in".into(),
            }),
        };
        let (epoch, seq) = (state.epoch.clone(), state.seq);
        state.set_live_states(&[(key.to_owned(), live)].into());
        let events = state.events_after(&epoch, seq).unwrap();
        let last = events.last().expect("the change is told");
        serde_json::from_str::<Value>(last).unwrap()["topic"]["team_member"].clone()
    };
    let text = "Spawn check codex needs a sign-in";
    assert_eq!(
        told(TopicState::Idle, Some("member")),
        json!({"topic": member, "state": "approval", "text": text})
    );
    assert_eq!(
        told(TopicState::Idle, Some("unlisted")),
        json!({"state": "approval", "text": text})
    );
    assert_eq!(told(TopicState::Running, Some("member")), json!(null));
    assert!(told(TopicState::Idle, Some("member")).is_object());
    assert_eq!(told(TopicState::Idle, None), json!(null));
}

/// A member's chat bound after the listing that names it is told with its manager's, and one gone.
#[test]
fn a_managers_chat_is_told_again_as_its_members_chat_comes_and_goes() {
    let (_directory, hub, mut app) = hub();
    let chat = topic(&mut app).thread.unwrap();
    let member = topic(&mut app).thread.unwrap();
    let mut state = hub.lock();
    let bound = |key: &str, topic: &str| BoundChat {
        conversation_key: key.into(),
        topic: topic.into(),
        ..BoundChat::default()
    };
    let key = "vendetta:conversation:v1/k";
    let manager = bound(key, &chat);
    state.set_chats(vec![manager.clone()]);
    let live = crate::app::Live {
        state: TopicState::Idle,
        turn_started_ms: None,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
        running_jobs: 0,
        team_member: Some(vendetta_protocol::agent::TeamMember {
            conversation_key: Some("member".into()),
            state: vendetta_protocol::State::Approval,
            text: "Spawn check needs a sign-in".into(),
        }),
    };
    state.set_live_states(&[(key.to_owned(), live)].into());
    let mut told = |chats: Vec<BoundChat>| {
        let (epoch, seq) = (state.epoch.clone(), state.seq);
        state.set_chats(chats);
        let events = state.events_after(&epoch, seq).unwrap();
        let events = events
            .iter()
            .map(|event| serde_json::from_str::<Value>(event).unwrap());
        events
            .filter(|event| event["topic"]["id"] == json!(chat))
            .map(|event| event["topic"]["team_member"]["topic"].clone())
            .collect::<Vec<_>>()
    };
    let both = vec![manager.clone(), bound("member", &member)];
    assert_eq!(told(both.clone()), [json!(member)]);
    assert!(told(both).is_empty(), "nothing changed");
    assert_eq!(told(vec![manager]), [json!(null)]);
}

/// A compaction reaches the apps as it begins and as it ends, the chat's state as it was; one of
/// an agent that is gone does not.
#[test]
fn a_chat_says_since_when_its_agent_compacts() {
    let (_directory, hub, mut app) = hub();
    let chat = topic(&mut app).thread.unwrap();
    let mut state = hub.lock();
    let key = "vendetta:conversation:v1/k";
    state.conversation_keys.insert(chat.clone(), key.into());
    let mut told = |live: TopicState, compacting_ms: Option<i64>| {
        let (epoch, seq) = (state.epoch.clone(), state.seq);
        let live = crate::app::Live {
            state: live,
            turn_started_ms: None,
            permission_mode: None,
            choice_ms: None,
            compacting_ms,
            headless: false,
            running_jobs: 0,
            team_member: None,
        };
        state.set_live_states(&[(key.to_owned(), live)].into());
        let events = state.events_after(&epoch, seq).unwrap();
        let topics = events
            .iter()
            .map(|event| serde_json::from_str::<Value>(event).unwrap()["topic"].clone());
        topics
            .map(|topic| (topic["state"].clone(), topic["compacting_ms"].as_i64()))
            .collect::<Vec<_>>()
    };
    told(TopicState::Idle, None);
    assert_eq!(told(TopicState::Idle, Some(7)), [(json!("idle"), Some(7))]);
    assert!(told(TopicState::Idle, Some(7)).is_empty());
    assert_eq!(told(TopicState::Idle, None), [(json!("idle"), None)]);
    told(TopicState::Running, Some(9));
    // Stopped as it compacts, before a listing without it.
    state.mark_stopped(&chat, "first");
    let topic = state.wire_topic(state.topic(&chat).unwrap());
    assert_eq!(
        (topic.state, topic.compacting_ms),
        (TopicState::Exited, None)
    );
}

#[test]
fn a_chat_the_worker_lists_running_says_since_when_at_once() {
    let (_directory, hub, mut app) = hub();
    let chat = topic(&mut app).thread.unwrap();
    let mut state = hub.lock();
    let key = "vendetta:conversation:v1/k";
    state.conversation_keys.insert(chat.clone(), key.into());
    let emitted = |state: &mut State, live: crate::app::Live| {
        let (epoch, seq) = (state.epoch.clone(), state.seq);
        state.set_live_states(&[(key.to_owned(), live)].into_iter().collect());
        state
            .events_after(&epoch, seq)
            .unwrap()
            .iter()
            .map(|event| serde_json::from_str::<Value>(event).unwrap()["topic"].clone())
            .collect::<Vec<_>>()
    };
    let idle = crate::app::Live {
        state: TopicState::Idle,
        turn_started_ms: None,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
        running_jobs: 0,
        team_member: None,
    };
    emitted(&mut state, idle);
    // Running before the router's bindings bring the turn start: the
    // listing's comes with it.
    let running = crate::app::Live {
        state: TopicState::Running,
        turn_started_ms: Some(1_000),
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
        running_jobs: 0,
        team_member: None,
    };
    let topics = emitted(&mut state, running.clone());
    assert_eq!(topics.len(), 1);
    assert_eq!(topics[0]["state"], "running");
    assert_eq!(topics[0]["turn_started_ms"], 1_000);
    // The same state with a new turn's start is a change too.
    let topics = emitted(
        &mut state,
        crate::app::Live {
            turn_started_ms: Some(2_000),
            permission_mode: None,
            choice_ms: None,
            compacting_ms: None,
            headless: false,
            running_jobs: 0,
            team_member: None,
            ..running
        },
    );
    assert_eq!(topics[0]["turn_started_ms"], 2_000);
    assert!(
        emitted(
            &mut state,
            crate::app::Live {
                turn_started_ms: Some(2_000),
                permission_mode: None,
                choice_ms: None,
                compacting_ms: None,
                ..running
            }
        )
        .is_empty()
    );
    // So are a model or effort switch and a permission mode, while nothing else changes.
    let switched = crate::app::Live {
        state: TopicState::Idle,
        turn_started_ms: None,
        permission_mode: None,
        choice_ms: Some(3_000),
        compacting_ms: None,
        headless: false,
        running_jobs: 0,
        team_member: None,
    };
    let topics = emitted(&mut state, switched.clone());
    assert_eq!(topics[0]["choice_ms"], 3_000);
    let again = crate::app::Live {
        choice_ms: Some(4_000),
        ..switched
    };
    let topics = emitted(&mut state, again.clone());
    assert_eq!(topics.len(), 1);
    assert_eq!(topics[0]["choice_ms"], 4_000);
    let topics = emitted(
        &mut state,
        crate::app::Live {
            permission_mode: Some("plan".into()),
            ..again.clone()
        },
    );
    assert_eq!(topics[0]["permission_mode"], "plan");
    let topics = emitted(
        &mut state,
        crate::app::Live {
            headless: true,
            running_jobs: 0,
            team_member: None,
            ..again
        },
    );
    assert_eq!(topics[0]["headless"], true);
}

#[test]
fn headless_stays_true_when_agent_state_is_unknown() {
    let (_directory, hub, mut app) = hub();
    let thread = app
        .create("vendetta / headless", None)
        .unwrap()
        .thread
        .unwrap();
    let key = "conv-headless-unknown";
    let mut state = hub.lock();
    state.conversation_keys.insert(thread.clone(), key.into());
    let (epoch, seq) = (state.epoch.clone(), state.seq);
    state.set_live_states(&HashMap::new());
    state.set_live_headless(&HashSet::from([key.to_owned()]));
    let topics: Vec<Value> = state
        .events_after(&epoch, seq)
        .unwrap()
        .iter()
        .map(|event| serde_json::from_str::<Value>(event).unwrap())
        .filter(|e| e["type"] == "topic")
        .map(|e| e["topic"].clone())
        .collect();
    assert_eq!(topics.len(), 1, "{topics:?}");
    assert_eq!(topics[0]["state"], "unknown");
    assert_eq!(topics[0]["headless"], true);
    // Dropping out of live_headless clears it again.
    let (epoch, seq) = (state.epoch.clone(), state.seq);
    state.set_live_headless(&HashSet::new());
    let cleared: Vec<Value> = state
        .events_after(&epoch, seq)
        .unwrap()
        .iter()
        .map(|event| serde_json::from_str::<Value>(event).unwrap())
        .filter(|e| e["type"] == "topic")
        .map(|e| e["topic"].clone())
        .collect();
    assert_eq!(cleared.len(), 1, "{cleared:?}");
    assert!(cleared[0].get("headless").is_none(), "{:?}", cleared[0]);
}

/// A chat the router opens for an agent a manager started shows under that
/// manager, muted, from its first `topic` event, before the teams watcher
/// places it; once released, the listing's empty managers take it out.
#[test]
fn a_router_opened_chat_shows_under_its_listed_manager_from_its_first_frame() {
    let (_directory, hub, mut app) = hub();
    let lead = topic(&mut app).thread.unwrap();
    let group = hub.lock().topic(&lead).unwrap().group.clone();
    let lead_chat = || crate::app::BoundChat {
        topic: lead.clone(),
        conversation_key: "conv-lead".into(),
        ..Default::default()
    };
    hub.lock().set_chats(vec![lead_chat()]);
    let (epoch, seq) = {
        let state = hub.lock();
        (state.epoch.clone(), state.seq)
    };
    let agent: crate::router::Agent = serde_json::from_value(json!({
        "id":"m","provider":"omp","conversation_key":"conv-member","process_key":"proc-m",
        "session_id":"s","project":"p","title":"Member","state":"idle",
        "muted":true,"managers":["conv-lead"]}))
    .unwrap();
    let member = crate::Transport::create_for(&mut app, "member", group.as_deref(), &agent)
        .unwrap()
        .thread
        .unwrap();
    let topics: Vec<Value> = hub
        .lock()
        .events_after(&epoch, seq)
        .unwrap()
        .iter()
        .map(|event| serde_json::from_str::<Value>(event).unwrap())
        .filter(|event| event["type"] == "topic")
        .map(|event| event["topic"].clone())
        .collect();
    assert_eq!(topics.len(), 1, "{topics:?}");
    assert_eq!(topics[0]["id"], member.as_str());
    assert_eq!(topics[0]["managers"], json!([lead]));
    assert_eq!(topics[0]["muted"], true);
    let mut state = hub.lock();
    let bound = |managers: Vec<String>| {
        vec![
            lead_chat(),
            crate::app::BoundChat {
                topic: member.clone(),
                conversation_key: "conv-member".into(),
                muted: true,
                managers,
                ..Default::default()
            },
        ]
    };
    state.set_chats(bound(vec!["conv-lead".into()]));
    assert_eq!(
        state.wire_topic(state.topic(&member).unwrap()).managers,
        vec![lead.clone()]
    );
    // The teams' placement wins once it has the chat.
    state.set_teams(HashMap::from([(
        member.clone(),
        Placement {
            manager: false,
            managers: vec![lead.clone()],
            ..Default::default()
        },
    )]));
    state.set_teams(HashMap::new());
    let seq = state.seq;
    state.set_chats(bound(Vec::new()));
    assert!(
        state
            .wire_topic(state.topic(&member).unwrap())
            .managers
            .is_empty()
    );
    assert!(state.seq > seq, "devices hear it leave the team");
    drop(state);
    // Without an agent, a new chat is anyone's.
    let plain = app
        .create("plain", group.as_deref())
        .unwrap()
        .thread
        .unwrap();
    let state = hub.lock();
    assert!(
        state
            .wire_topic(state.topic(&plain).unwrap())
            .managers
            .is_empty()
    );
}

/// The owner's pins reach devices as chats: a pinned conversation shows once
/// its chat is bound, in the order pinned, and the snapshot carries them.
#[test]
fn pins_map_conversations_to_chats_and_emit_only_on_change() {
    let (_directory, hub, mut app) = hub();
    let first = topic(&mut app).thread.unwrap();
    let second = topic(&mut app).thread.unwrap();
    let mut state = hub.lock();
    let pinned_events = |state: &State, from: u64| -> Vec<Value> {
        state
            .events_after(&state.epoch, from)
            .unwrap()
            .iter()
            .map(|event| serde_json::from_str::<Value>(event).unwrap())
            .filter(|event| event["type"] == "pinned")
            .map(|mut event| {
                event.as_object_mut().unwrap().remove("seq");
                event
            })
            .collect()
    };
    let start = state.seq;
    let pins = |agents: &[&str], projects: &[&str]| vendetta_protocol::rpc::teams::Pins {
        agents: agents.iter().map(|key| (*key).to_owned()).collect(),
        projects: projects.iter().map(|name| (*name).to_owned()).collect(),
    };
    state.set_owner_pins(pins(&["conv-b", "conv-a", "conv-elsewhere"], &["web"]));
    // No chat is bound yet: only the project shows.
    assert_eq!(
        pinned_events(&state, start),
        [json!({"type": "pinned", "agents": [], "projects": ["web"]})]
    );
    state.set_chats(vec![
        crate::app::BoundChat {
            topic: first.clone(),
            conversation_key: "conv-a".into(),
            ..Default::default()
        },
        crate::app::BoundChat {
            topic: second.clone(),
            conversation_key: "conv-b".into(),
            ..Default::default()
        },
    ]);
    let expected = json!({"type": "pinned", "agents": [second, first], "projects": ["web"]});
    assert_eq!(pinned_events(&state, start).last().unwrap(), &expected);
    let count = pinned_events(&state, start).len();
    state.set_owner_pins(pins(&["conv-b", "conv-a", "conv-elsewhere"], &["web"]));
    assert_eq!(pinned_events(&state, start).len(), count, "nothing changed");
    let snapshot = state.snapshot_json();
    assert_eq!(snapshot["pinned"]["agents"], expected["agents"]);
    assert_eq!(snapshot["pinned"]["projects"], json!(["web"]));
    state.set_owner_pins(pins(&[], &[]));
    assert_eq!(
        pinned_events(&state, start).last().unwrap(),
        &json!({"type": "pinned", "agents": [], "projects": []})
    );
    assert!(state.snapshot_json().get("pinned").is_none());
}

/// A chat the router opens for an agent is created when its conversation was,
/// as the worker lists it, so the app and the chooser order it alike; one
/// whose listing has no time is created now.
#[test]
fn a_router_opened_chat_takes_its_conversations_creation_time() {
    let (_directory, hub, mut app) = hub();
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let agent = |created: Option<i64>| -> crate::router::Agent {
        let mut listed = json!({
            "id":"a","provider":"omp","conversation_key":"conv-a","process_key":"proc-a",
            "session_id":"s","project":"p","title":"A","state":"idle"});
        if let Some(created) = created {
            listed["created_ms"] = json!(created);
        }
        serde_json::from_value(listed).unwrap()
    };
    let before = crate::app_devices::now_ms();
    let dated = crate::Transport::create_for(&mut app, "a", Some(&group), &agent(Some(1234)))
        .unwrap()
        .thread
        .unwrap();
    let undated = crate::Transport::create_for(&mut app, "b", Some(&group), &agent(None))
        .unwrap()
        .thread
        .unwrap();
    let state = hub.lock();
    assert_eq!(state.topic(&dated).unwrap().created_ms, 1234);
    assert!(state.topic(&undated).unwrap().created_ms >= before);
}

#[test]
fn startup_keeps_fleet_key_and_skips_unchanged_topic_reannouncement() {
    let (directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let chat = destination.thread.clone().unwrap();
    let conversation_key = vendetta_protocol::serialized_key("conversation", &["omp", "session-a"]);
    let fleet_key = {
        let mut state = hub.lock();
        state.set_worker_id(Some("55e5406ca6170074".into()));
        state.set_chats(vec![crate::app::BoundChat {
            topic: chat.clone(),
            conversation_key: conversation_key.clone(),
            ..Default::default()
        }]);
        state.topic_fleet_key(&chat).unwrap()
    };
    drop(app);
    drop(hub);

    let reopened = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    let mut state = reopened.lock();
    state.set_chats(vec![crate::app::BoundChat {
        topic: chat.clone(),
        conversation_key,
        ..Default::default()
    }]);
    let snapshot = state.snapshot("d", wire::Features::default());
    assert_eq!(
        snapshot.topics[0].fleet_key.as_deref(),
        Some(fleet_key.as_str())
    );
    let (epoch, seq) = (state.epoch.clone(), state.seq);
    state.set_worker_id(Some("55e5406ca6170074".into()));
    let reannounced: Vec<Value> = state
        .events_after(&epoch, seq)
        .unwrap()
        .iter()
        .map(|event| serde_json::from_str::<Value>(event).unwrap())
        .filter(|event| event["type"] == "topic")
        .collect();
    assert!(
        reannounced.is_empty(),
        "unchanged fleet_key must not re-announce topics: {reannounced:?}"
    );
}

const HERE: &str = "00112233aabbccdd";
const AWAY: &str = "ffeeddccbbaa9988";

/// A worker's own app with a team across this host and another: `(lead,
/// member)` chats, and the router's report of them, listed or not.
struct Fleet {
    lead: String,
    member: String,
    /// Whether the lead and the member run on the other host.
    remote: (bool, bool),
    /// The lead exited long ago: once offline, unlisted even on this host.
    exited: bool,
}

impl Fleet {
    fn new(hub: &Hub, app: &mut App, remote: (bool, bool)) -> Self {
        let lead = topic(app).thread.unwrap();
        let group = hub.lock().topic(&lead).unwrap().group.clone();
        let member = app
            .create("▶ vendetta / member", group.as_deref())
            .unwrap()
            .thread
            .unwrap();
        Self {
            lead,
            member,
            remote,
            exited: false,
        }
    }

    /// The listings: every chat, or all but the other host's.
    fn chats(&self, state: &mut State, online: bool) {
        state.set_worker_id(Some(HERE.into()));
        state.set_self_worker(Some(wire::TopicWorker {
            id: HERE.into(),
            name: "mac".into(),
        }));
        state.set_workers(workers(online));
        let chats = [
            (&self.lead, "lead", self.remote.0),
            (&self.member, "member", self.remote.1),
        ]
        .map(|(topic, name, remote)| {
            let inner = vendetta_protocol::serialized_key("conversation", &["omp", name]);
            let listed = online || !(remote || (self.exited && name == "lead"));
            crate::app::BoundChat {
                topic: topic.clone(),
                conversation_key: if remote {
                    vendetta_protocol::worker_key(AWAY, &inner).unwrap()
                } else {
                    inner
                },
                worker: (listed && remote).then(|| wire::TopicWorker {
                    id: AWAY.into(),
                    name: "arch".into(),
                }),
                local: listed && !remote,
                ..Default::default()
            }
        });
        state.set_chats(chats.into());
    }

    fn team(&self) -> HashMap<String, Placement> {
        HashMap::from([
            (
                self.lead.clone(),
                Placement {
                    manager: true,
                    team_updates: Some(true),
                    ..Default::default()
                },
            ),
            (
                self.member.clone(),
                Placement {
                    managers: vec![self.lead.clone()],
                    ..Default::default()
                },
            ),
        ])
    }

    #[track_caller]
    fn nested(&self, state: &mut State) {
        let lead = state.wire_topic(state.topic(&self.lead).unwrap());
        assert!(lead.manager, "the lead is a manager");
        assert_eq!(lead.team_updates, Some(true));
        let member = state.wire_topic(state.topic(&self.member).unwrap());
        assert_eq!(member.managers, std::slice::from_ref(&self.lead));
        assert_eq!(
            self.rows(state),
            [(self.lead.clone(), 0), (self.member.clone(), 1)]
        );
    }

    #[track_caller]
    fn flat(&self, state: &mut State) {
        let member = state.wire_topic(state.topic(&self.member).unwrap());
        assert!(member.managers.is_empty(), "{:?}", member.managers);
        assert!(self.rows(state).iter().all(|(_, depth)| *depth == 0));
    }

    fn rows(&self, state: &mut State) -> Vec<(String, u32)> {
        state.flush_list();
        state
            .chat_list()
            .sections
            .iter()
            .flat_map(|section| &section.rows)
            .map(|row| (row.topic.clone(), row.depth))
            .collect()
    }
}

/// This worker, its own link down, and the other, linked or not.
fn workers(other_linked: bool) -> Vec<wire::WorkerAddress> {
    [(HERE, "mac", false), (AWAY, "arch", other_linked)]
        .map(|(id, name, linked)| wire::WorkerAddress {
            needs_update: false,
            no_agents: false,
            id: id.into(),
            name: name.into(),
            state: if linked {
                wire::WorkerState::Linked
            } else {
                wire::WorkerState::Unreachable
            },
            url: None,
            os: String::new(),
            icon: None,
            run: None,
        })
        .into()
}

fn reopened(directory: &tempfile::TempDir) -> Arc<Hub> {
    Arc::new(Hub::open(directory.path().to_path_buf()).unwrap())
}

/// An offline host's chats keep their team (#915): both of it there, only
/// the manager, or only the member; also over a restart of the plugin, before
/// the teams are read and when they no longer match its chats, as while the
/// relay moves.
#[test]
fn a_team_stays_nested_while_a_host_of_it_is_offline() {
    for remote in [(true, true), (true, false), (false, true)] {
        let (directory, hub, mut app) = hub();
        let fleet = Fleet::new(&hub, &mut app, remote);
        {
            let mut state = hub.lock();
            fleet.chats(&mut state, true);
            state.set_teams(fleet.team());
            fleet.nested(&mut state);
            fleet.chats(&mut state, false);
            fleet.nested(&mut state);
        }
        let hub = reopened(&directory);
        let mut state = hub.lock();
        fleet.nested(&mut state);
        fleet.chats(&mut state, false);
        fleet.nested(&mut state);
        state.set_teams(fleet.team());
        fleet.nested(&mut state);
        // The view matches none of them: an offline manager's team is kept.
        if remote.0 {
            state.set_teams(HashMap::new());
            fleet.nested(&mut state);
        }
    }
}

/// The view's word on a release holds: a reachable manager's team, or one an
/// offline member left, and no restart brings it back.
#[test]
fn a_released_member_stays_released_over_a_restart() {
    for (remote, dismissed) in [
        ((false, false), true),
        ((true, true), false),
        ((false, true), false),
        ((false, true), true),
    ] {
        let (directory, hub, mut app) = hub();
        let fleet = Fleet::new(&hub, &mut app, remote);
        // Both listed, or the member alone offline.
        let online = remote != (false, true);
        {
            let mut state = hub.lock();
            fleet.chats(&mut state, true);
            state.set_teams(fleet.team());
            fleet.chats(&mut state, online);
            let mut released = fleet.team();
            released.remove(&fleet.member);
            if dismissed {
                released.clear();
            }
            state.set_teams(released);
            fleet.flat(&mut state);
        }
        let hub = reopened(&directory);
        let mut state = hub.lock();
        fleet.flat(&mut state);
        fleet.chats(&mut state, false);
        fleet.flat(&mut state);
    }
}

/// The listings lack an agent long exited too: a team dismissed where its
/// manager's host is in reach, this one or a linked one, is gone, also when
/// the teams are read before the hosts are known again.
#[test]
fn a_dismissed_team_of_an_exited_manager_on_a_reachable_host_stays_gone() {
    for remote in [false, true] {
        let (directory, hub, mut app) = hub();
        let mut fleet = Fleet::new(&hub, &mut app, (remote, false));
        fleet.exited = true;
        // The lead left every listing, its host in reach.
        let unlisted = |state: &mut State| {
            fleet.chats(state, false);
            state.set_workers(workers(true));
        };
        {
            let mut state = hub.lock();
            fleet.chats(&mut state, true);
            state.set_teams(fleet.team());
        }
        {
            let hub = reopened(&directory);
            let mut state = hub.lock();
            state.set_teams(HashMap::new());
            unlisted(&mut state);
            fleet.flat(&mut state);
            assert!(!state.wire_topic(state.topic(&fleet.lead).unwrap()).manager);
        }
        let hub = reopened(&directory);
        let mut state = hub.lock();
        fleet.flat(&mut state);
        assert!(!state.wire_topic(state.topic(&fleet.lead).unwrap()).manager);
    }
}

/// An offline manager's team that the teams still name no longer holds a
/// member that left it.
#[test]
fn a_member_released_from_an_offline_managers_team_leaves_it() {
    let (directory, hub, mut app) = hub();
    let fleet = Fleet::new(&hub, &mut app, (true, false));
    {
        let mut state = hub.lock();
        fleet.chats(&mut state, true);
        state.set_teams(fleet.team());
        fleet.chats(&mut state, false);
        let mut released = fleet.team();
        released.remove(&fleet.member);
        state.set_teams(released);
        fleet.flat(&mut state);
        assert!(state.wire_topic(state.topic(&fleet.lead).unwrap()).manager);
    }
    let hub = reopened(&directory);
    fleet.flat(&mut hub.lock());
}

/// A team only the listings name is kept too.
#[test]
fn a_team_the_listings_name_is_kept_over_a_restart() {
    let (directory, hub, mut app) = hub();
    let fleet = Fleet::new(&hub, &mut app, (false, false));
    {
        let mut state = hub.lock();
        state.set_teams(HashMap::new());
        let bound = |topic: &str, key: &str, managers: &[&str]| crate::app::BoundChat {
            topic: topic.to_owned(),
            conversation_key: key.into(),
            local: true,
            managers: managers.iter().map(|key| (*key).to_owned()).collect(),
            ..Default::default()
        };
        state.set_chats(vec![
            bound(&fleet.lead, "conv-lead", &[]),
            bound(&fleet.member, "conv-member", &["conv-lead"]),
        ]);
    }
    let hub = reopened(&directory);
    let state = hub.lock();
    let member = state.wire_topic(state.topic(&fleet.member).unwrap());
    assert_eq!(member.managers, std::slice::from_ref(&fleet.lead));
}

/// A worker that left its coordinator has no other host: its own long-exited
/// chats keep no dismissed team, also when the teams are read before that is.
#[test]
fn a_dismissed_team_stays_gone_after_the_worker_left_its_coordinator() {
    let (directory, hub, mut app) = hub();
    let mut fleet = Fleet::new(&hub, &mut app, (false, false));
    fleet.exited = true;
    {
        let mut state = hub.lock();
        fleet.chats(&mut state, true);
        state.set_teams(fleet.team());
    }
    let hub = reopened(&directory);
    let mut state = hub.lock();
    state.set_teams(HashMap::new());
    state.set_worker_id(None);
    fleet.flat(&mut state);
    assert!(!state.wire_topic(state.topic(&fleet.lead).unwrap()).manager);
}
