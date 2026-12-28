//! The worker's answers as wire shapes: overview, colours, references, teams, and sandboxes.
use super::*;

#[test]
fn an_overview_agent_reaches_the_app_with_a_clean_title_and_its_app_state() {
    let attention = overview_agent(
        &json!({"id":"agent-1","title":"✳ Review","provider":"claude",
        "project":"coach","state":"question","detail":"Which file?","updated_ms":4,
        "conversation_key":"conv-coach","schedule":"daily"}),
    );
    assert_eq!(attention.title, "Review");
    assert_eq!(attention.state, wire::TopicState::Question);
    assert!(!attention.ephemeral && !attention.kept);
    assert_eq!(attention.deletes_ms, None);
    assert_eq!(attention.schedule.as_deref(), Some("daily"));
    let lead = overview_agent(&json!({"id":"agent-3","title":"Lead","provider":"claude",
        "project":"coach","state":"team_working","updated_ms":5,"conversation_key":"conv-lead"}));
    assert_eq!(lead.state, wire::TopicState::TeamWorking);
    let ended = overview_agent(
        &json!({"id":"history-2","title":"","provider":"codex","project":"site",
        "state":"exited","updated_ms":3,"conversation_key":"conv-old","kept":false,"ephemeral":true,
        "deletes_ms":99}),
    );
    assert_eq!(ended.title, "Codex");
    assert_eq!(ended.state, wire::TopicState::Exited);
    assert_eq!(ended.topic, None);
    assert_eq!(ended.deletes_ms, Some(99));
    assert!(ended.ephemeral);
}

#[test]
fn a_live_manager_whose_team_works_lists_as_team_working_beside_running_agents() {
    let entry = |id: &str, state: &str, team_working: bool, updated_ms: i64| {
        json!({"id": id, "title": id, "provider": "claude", "project": "p", "state": state,
            "exited": false, "team_working": team_working, "updated_ms": updated_ms,
            "conversation_key": format!("c-{id}")})
    };
    let entries = history_entries(&json!([
        entry("idle", "idle", false, 9),
        entry("lead", "idle", true, 1),
        entry("worker", "running", false, 2),
    ]));
    let states: Vec<(&str, wire::TopicState)> = entries
        .iter()
        .map(|entry| (entry.id.as_str(), entry.state))
        .collect();
    assert_eq!(
        states,
        [
            ("worker", wire::TopicState::Running),
            ("lead", wire::TopicState::TeamWorking),
            ("idle", wire::TopicState::Idle),
        ]
    );
}

#[test]
fn a_turn_ended_in_input_lists_as_idle_and_a_question_as_one() {
    let entries = history_entries(&json!([
        {"id": "done", "title": "Done", "provider": "omp", "project": "p", "state": "input",
         "detail": "Turn complete · ready for you", "exited": false, "updated_ms": 2,
         "conversation_key": "c-done"},
        {"id": "asks", "title": "Asks", "provider": "omp", "project": "p", "state": "input",
         "detail": "Question", "exited": false, "updated_ms": 1, "conversation_key": "c-asks"},
    ]));
    let states: Vec<(&str, wire::TopicState)> = entries
        .iter()
        .map(|entry| (entry.id.as_str(), entry.state))
        .collect();
    assert_eq!(
        states,
        [
            ("done", wire::TopicState::Idle),
            ("asks", wire::TopicState::Question)
        ]
    );
}

#[test]
fn history_entries_carry_whether_the_agent_is_muted() {
    let entries = history_entries(&json!([
        {"id": "a", "title": "Lead", "provider": "claude", "project": "p", "state": "idle",
         "exited": false, "updated_ms": 2, "conversation_key": "c-a", "muted": false},
        {"id": "b", "title": "Member", "provider": "claude", "project": "p", "state": "idle",
         "exited": false, "updated_ms": 1, "conversation_key": "c-b", "muted": true},
    ]));
    let muted: Vec<(&str, bool)> = entries
        .iter()
        .map(|entry| (entry.id.as_str(), entry.muted))
        .collect();
    assert_eq!(muted, [("a", false), ("b", true)]);
}

#[test]
fn project_colours_reach_the_app_and_drop_what_it_cannot_draw() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let _calls = fake_control(socket_path.clone(), |method, _| match method {
        "project_colors" => Some(Ok(json!({
            "colors": [{"project": "coach", "color": 5}, {"project": "theirs", "person": "ana", "color": 2},
                       {"project": "bad", "color": 12}, {"color": 1}]
        }))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"project_colors"}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    let colors: wire::ProjectColors = serde_json::from_value(reply["value"].clone()).unwrap();
    assert_eq!(
        colors.colors,
        [
            wire::ProjectColor {
                project: "coach".into(),
                person: None,
                color: 5
            },
            wire::ProjectColor {
                project: "theirs".into(),
                person: Some("ana".into()),
                color: 2
            },
        ]
    );
}

#[test]
fn mentions_add_a_references_block_for_names_still_in_the_text() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let other = app.create("✓ vendetta / ✳ Helper", Some(&group)).unwrap();
    let helper = other.thread.clone().unwrap();
    let destination = app.create("✓ vendetta / tests", Some(&group)).unwrap();
    let topic = destination.thread.clone().unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-owner.json"),
        json!({"topics":[{"provider":"claude","conversation_key":"k1",
                          "destination":{"thread":helper}}]})
        .to_string(),
    )
    .unwrap();
    fixture.hub.lock().set_chats(vec![crate::app::BoundChat {
        topic: helper.clone(),
        conversation_key: "k1".into(),
        ..Default::default()
    }]);
    let (mut socket, _token, _snapshot) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"send","client_id":"m","topic":topic,"text":"ask @Helper",
               "mentions":[{"kind":"agent","id":helper},{"kind":"agent","id":topic}]}),
    );
    next_of(&mut socket, "sent");
    let message = next_of(&mut socket, "message")["message"].clone();
    // Its line has its chat's `fleet_key`, and so does the message's ref.
    let name = fixture.hub.lock().topic_fleet_key(&helper).unwrap();
    let link = format!("vendetta://conversation/{name}");
    assert_eq!(
        message["text"],
        format!(
            "ask @Helper\n\nVendetta references:\n- @Helper: Vendetta agent in project vendetta (claude), link {link}, conversation_key k1"
        )
    );
    assert_eq!(message["refs"], json!([{"link": link, "topic": helper}]));
    write(
        &mut socket,
        json!({"type":"send","client_id":"t","topic":topic,"text":"see @task",
               "mentions":[{"kind":"task","id":"x"}]}),
    );
    assert_eq!(next_of(&mut socket, "send_failed")["client_id"], "t");
}

#[test]
fn a_mention_reaches_a_shared_chat_as_the_app_wrote_it() {
    use vendetta_protocol::{prompt_lines::written, rpc::conversation as rpc};
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let ends: String = wire::LINE_BREAKS.iter().collect();
    let group = app.create_group("shop", &format!("shop{ends}x")).unwrap();
    let other = app.create("✓ Helper", Some(&group)).unwrap();
    let helper = other.thread.clone().unwrap();
    let topic = app.create("✓ shop / tests", Some(&group)).unwrap();
    let (mut socket, _token, _snapshot) = pair(&fixture);
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";
    let asked = "Circle @Photo 1 and ask @Helper";
    write(
        &mut socket,
        json!({"type":"send","client_id":"m","topic":topic.thread,"text":asked,
               "attachments":[{"kind":"photo","mime":"image/png","data":png}],
               "mentions":[{"kind":"photo","id":"1"},{"kind":"agent","id":helper}]}),
    );
    next_of(&mut socket, "sent");
    let message = next_of(&mut socket, "message")["message"].clone();
    let text = message["text"].as_str().unwrap();
    // The words, a blank line, the block's first line, and a line each.
    assert_eq!(text.split(wire::LINE_BREAKS).count(), 5, "{text:?}");
    let person = |kind| rpc::Origin {
        via: Some(rpc::Via { kind, name: None }),
        ..rpc::Origin::of(rpc::OriginKind::Person, Some("Ana".into()))
    };
    // To the sharer's agent as a person's, and read back by both.
    let there = written(&person(rpc::ViaKind::App), text);
    assert_eq!(there, text);
    let (shown, links) = vendetta_kit::mentions::shown(&there).unwrap();
    assert_eq!(shown, asked);
    assert!(links.iter().any(|link| link.name == "Photo 1"), "{links:?}");
    // Not an agent's or a schedule's to write.
    for via in [rpc::ViaKind::Agent, rpc::ViaKind::Schedule] {
        let quoted = format!("> {}", wire::REFERENCES_START);
        assert!(written(&person(via), text).contains(&quoted));
    }
}

#[test]
fn photo_mentions_name_the_album_member_the_agent_gets() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let destination = app.create("✓ vendetta / tests", None).unwrap();
    let topic = destination.thread.clone().unwrap();
    let (mut socket, _token, _snapshot) = pair(&fixture);
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";
    let photo = json!({"kind":"photo","mime":"image/png","data":png});
    let file = json!({"kind":"document","mime":"text/plain","data":STANDARD.encode(b"notes"),"file_name":"a.txt"});
    write(
        &mut socket,
        json!({"type":"send","client_id":"a","topic":topic,"text":"Circle @Photo 3 like @Photo 1",
               "attachments":[photo, file, photo],
               "mentions":[{"kind":"photo","id":"1"},{"kind":"photo","id":"3"}]}),
    );
    next_of(&mut socket, "sent");
    let message = next_of(&mut socket, "message")["message"].clone();
    assert_eq!(
        message["text"],
        "Circle @Photo 3 like @Photo 1\n\nVendetta references:\n- @Photo 1: album member 1, a photo attached to this message\n- @Photo 3: album member 3, a photo attached to this message"
    );
    // The kit shows each as the message's own photo.
    let (_, links) = vendetta_kit::mentions::shown(message["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        links
            .iter()
            .map(|link| link.link.as_str())
            .collect::<Vec<_>>(),
        ["vendetta://photo/1", "vendetta://photo/3"]
    );
    write(
        &mut socket,
        json!({"type":"send","client_id":"b","topic":topic,"text":"Look at @Photo 1",
               "attachments":[photo], "mentions":[{"kind":"photo","id":"1"}]}),
    );
    next_of(&mut socket, "sent");
    let message = next_of(&mut socket, "message")["message"].clone();
    assert_eq!(
        message["text"],
        "Look at @Photo 1\n\nVendetta references:\n- @Photo 1: the photo attached to this message"
    );
    // A number that is a file, or past the attachments, is refused.
    for (client, number) in [("c", "2"), ("d", "4")] {
        write(
            &mut socket,
            json!({"type":"send","client_id":client,"topic":topic,"text":"@Photo 2 @Photo 4",
                   "attachments":[photo, file, photo], "mentions":[{"kind":"photo","id":number}]}),
        );
        assert_eq!(next_of(&mut socket, "send_failed")["client_id"], client);
    }
}

#[test]
fn overview_agents_carry_their_peek() {
    let running = overview_agent(
        &json!({"id":"a1","title":"Work","provider":"codex","project":"p",
        "state":"running","detail":"","updated_ms":1,"conversation_key":"k1",
        "peek":[{"owner":true,"response":false,"text":"Fix it","ts_ms":1},
            {"owner":false,"response":true,"text":"Reading","ts_ms":2}]}),
    );
    let ready = overview_agent(
        &json!({"id":"a2","title":"Idle","provider":"pi","project":"p",
        "state":"idle","detail":"","updated_ms":1,"conversation_key":"k2"}),
    );
    assert_eq!(
        running.peek,
        [
            wire::OverviewMessage {
                owner: true,
                response: false,
                text: "Fix it".into(),
                ts_ms: 1
            },
            wire::OverviewMessage {
                owner: false,
                response: true,
                text: "Reading".into(),
                ts_ms: 2
            }
        ]
    );
    // An agent without a transcript has none, and the wire leaves it out.
    assert!(ready.peek.is_empty());
    assert!(json!(ready).get("peek").is_none());
}

#[test]
fn team_places_map_conversations_to_bound_chats() {
    let bindings = std::collections::HashMap::from([
        (
            "t-lead".to_owned(),
            json!({"conversation_key": "conv-lead"}),
        ),
        ("t-a".to_owned(), json!({"conversation_key": "conv-a"})),
        ("t-b".to_owned(), json!({"conversation_key": "conv-b"})),
        (
            "t-free".to_owned(),
            json!({"conversation_key": "conv-free"}),
        ),
    ]);
    let teams = json!({"teams": [
        {"manager": "conv-lead", "members": ["conv-a", "conv-unbound"]},
        // A manager without a chat still leaves its members in a team.
        {"manager": "conv-chatless", "members": ["conv-b", "conv-a"]},
    ], "managers": {"conv-a": ["conv-chatless", "conv-lead"], "conv-unbound": ["conv-lead"],
        "conv-b": ["conv-chatless"]}});
    let places = placements(&bindings, &serde_json::from_value(teams).unwrap());
    assert!(places["t-lead"].manager && places["t-lead"].managers.is_empty());
    assert_eq!(places["t-a"].managers, vec!["t-lead".to_owned()]);
    assert!(!places["t-b"].manager && places["t-b"].managers.is_empty());
    assert!(!places.contains_key("t-free"));
    assert_eq!(places.len(), 3);
}

/// A worker entry of a sandbox agent: pid 0, empty host tmux fields, and
/// `sandbox` with the sandbox's own place.
fn sandbox_entry(state: &str) -> Value {
    json!({
        "id": "h1", "provider": "claude", "title": "Groceries", "project": "groceries",
        "state": "idle", "pid": 0, "pane": "", "window": "", "tmux_session_id": "",
        "sessions": [], "updated_ms": 5,
        "conversation_key": "vendetta:machine:v1/9:groceries/4:abcd",
        "sandbox": {"name": "groceries", "state": state, "pid": 170, "pane": "%3",
                    "window": "@1", "session": "$0", "host_pane": null},
    })
}

#[test]
fn sandbox_agents_carry_their_sandbox() {
    let entries = history_entries(&json!([sandbox_entry("stopped"), {
        "id": "h2", "provider": "omp", "title": "Local", "project": "vendetta",
        "state": "idle", "updated_ms": 4, "conversation_key": "local", "pane": "%1",
    }]));
    assert_eq!(
        entries[0].sandbox,
        Some(wire::AgentSandbox {
            name: "groceries".into(),
            state: wire::SandboxState::Stopped
        })
    );
    assert_eq!(entries[1].sandbox, None);
    let value = serde_json::to_value(&entries[1]).unwrap();
    assert!(value.get("sandbox").is_none(), "absent for local agents");

    // A name no sandbox can have is not a sandbox.
    let mut bad = sandbox_entry("running");
    bad["sandbox"]["name"] = json!("Not A Name");
    assert_eq!(crate::app_wire::sandbox_from_entry(&bad), None);
    // A state this plugin does not know reads unreachable, never running.
    let mut unknown = sandbox_entry("running");
    unknown["sandbox"]["state"] = json!("rebooting");
    assert_eq!(
        crate::app_wire::sandbox_from_entry(&unknown).unwrap().state,
        wire::SandboxState::Unreachable
    );

    let ended = overview_agent(&sandbox_entry("stopped"));
    assert_eq!(
        ended.sandbox.as_ref().unwrap().state,
        wire::SandboxState::Stopped
    );
}

#[test]
fn a_send_in_command_mode_takes_the_marker_only_to_the_master() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let topic = app
        .create("✓ vendetta / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, _token, _snapshot) = pair(&fixture);
    write(&mut socket, json!({"type":"command","on":true}));
    write(
        &mut socket,
        json!({"type":"send","client_id":"m","text":"What's new?"}),
    );
    next_of(&mut socket, "sent");
    write(
        &mut socket,
        json!({"type":"send","client_id":"o","topic":topic,"text":"Go on"}),
    );
    next_of(&mut socket, "sent");
    write(
        &mut socket,
        json!({"type":"command","on":true,"looking_at":"nothex"}),
    );
    let refused = next_of(&mut socket, "error");
    assert!(
        refused.to_string().contains("conversation hash"),
        "{refused}"
    );
    let state = fixture.hub.lock();
    let texts: Vec<_> = state
        .incoming
        .iter()
        .map(|update| (update.preamble.clone(), update.text.clone()))
        .collect();
    assert_eq!(
        texts,
        [
            (
                Some("[Vendetta command mode: the owner hears your reply aloud.]".to_owned()),
                Some("What's new?".to_owned())
            ),
            (None, Some("Go on".to_owned())),
        ]
    );
    assert_eq!(state.command_devices().len(), 1);
}

#[test]
fn the_coordinators_app_names_every_place_by_its_worker() {
    let mut projects = super::projections::projects(&json!({"projects": [
        {"id": "chats", "name": "Chats", "color": 0, "default_place": "host", "chats": true, "auto": true,
         "agents": 0, "checkouts": [], "places": [
            {"place": "host", "os": "linux", "tags": [], "clonable": false},
            {"place": "vm", "os": "linux", "tags": [], "clonable": false}]},
        {"id": "git:x", "name": "proj", "color": 1, "default_place": "box", "chats": false,
         "agents": 0, "checkouts": [], "places": [
            {"place": "box", "os": "linux", "tags": [], "clonable": true},
            {"place": "host", "os": "linux", "tags": [], "checkout": "/p", "clonable": false},
            {"place": "vm", "os": "linux", "tags": [], "clonable": true},
            {"place": "vm/gpu", "os": "linux", "tags": [], "clonable": true},
            {"place": "svc", "kind": "run", "os": "", "tags": [], "clonable": true}]},
    ]}));
    assert_eq!(projects.projects.len(), 2, "{projects:?}");
    super::projections::name_places(&mut projects, "desk", &["desk".into(), "vm".into()]);
    let named = |at: usize| -> Vec<String> {
        projects.projects[at]
            .places
            .iter()
            .map(|p| p.place.clone())
            .collect()
    };
    assert_eq!(projects.projects[0].default_place, "desk");
    // An app that knows no Auto goes on with that computer.
    let auto = projects.projects[0].auto.as_ref().unwrap();
    assert_eq!(auto.place, "auto");
    assert!(
        projects.projects[0]
            .places
            .iter()
            .all(|place| place.place != "auto")
    );
    assert!(projects.projects[1].auto.is_none());
    assert_eq!(named(0), ["desk", "vm"]);
    assert_eq!(projects.projects[1].default_place, "desk/box");
    assert_eq!(named(1), ["desk/box", "desk", "vm", "vm/gpu", "desk/svc"]);
    // The worker that makes a run, as a sandbox's.
    assert_eq!(projects.projects[1].places[4].on.as_deref(), Some("desk"));
}

#[test]
fn transcribe_returns_the_words_alone_and_command_mode_ends_with_off_or_the_link() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("speech.sock");
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "service_call" if params["method"] == "transcribe" => Some(Ok(
            json!({"text":" Ship the release ","seconds":1,"cut":false}),
        )),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, token, _) = pair(&fixture);
    write(&mut socket, json!({"type":"command","on":true}));
    // One second of 8 kHz WAV.
    let samples = 8_000u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend_from_slice(&8_000u32.to_le_bytes());
    wav.extend_from_slice(&16_000u32.to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend_from_slice(&(samples * 2).to_le_bytes());
    wav.resize(wav.len() + samples as usize * 2, 0);
    write(
        &mut socket,
        json!({"type":"transcribe","request":"t1",
            "voice":{"mime":"audio/wav","data":STANDARD.encode(&wav)}}),
    );
    assert_eq!(
        next_of(&mut socket, "transcribe_result"),
        json!({"type":"transcribe_result","request":"t1","ok":true,"text":"Ship the release"})
    );
    // A long one is refused unheard.
    let mut long = wav.clone();
    long.resize(2 * 1024 * 1024, 0);
    write(
        &mut socket,
        json!({"type":"transcribe","request":"t2",
            "voice":{"mime":"audio/wav","data":STANDARD.encode(&long)}}),
    );
    let refused = next_of(&mut socket, "transcribe_result");
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .is_some_and(|message| message.contains("few words")),
        "{refused}"
    );
    let heard = calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(method, _)| method == "service_call")
        .count();
    assert_eq!(heard, 1, "the long recording was transcribed");
    // The words went nowhere else.
    {
        let state = fixture.hub.lock();
        assert!(state.incoming.is_empty());
        assert!(
            state
                .messages
                .values()
                .flatten()
                .all(|message| !message.text.contains("Ship the release"))
        );
        assert_eq!(state.command_devices().len(), 1);
    }
    write(&mut socket, json!({"type":"command","on":false}));
    let deadline = Instant::now() + PATIENCE;
    while !fixture.hub.lock().command_devices().is_empty() {
        assert!(Instant::now() < deadline, "on: false kept command mode");
        thread::sleep(Duration::from_millis(10));
    }
    // A dropped link ends it too.
    drop(socket);
    let mut socket = connect(&fixture);
    write(&mut socket, json!({"type":"hello","token":token}));
    next_of(&mut socket, "snapshot");
    write(&mut socket, json!({"type":"command","on":true}));
    let deadline = Instant::now() + PATIENCE;
    while fixture.hub.lock().command_devices().is_empty() {
        assert!(Instant::now() < deadline, "command mode did not begin");
        thread::sleep(Duration::from_millis(10));
    }
    drop(socket);
    while !fixture.hub.lock().command_devices().is_empty() {
        assert!(
            Instant::now() < deadline,
            "a dropped link kept command mode"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_history_entry_carries_the_avatar_set_on_it() {
    let drawn = format!("gen-{}", "d4".repeat(32));
    let entries = history_entries(&json!([
        {"id": "a", "title": "A", "provider": "claude", "project": "p", "state": "idle",
            "exited": true, "updated_ms": 2, "conversation_key": "a",
            "avatar": {"image": drawn, "generated": true}},
        {"id": "b", "title": "B", "provider": "claude", "project": "p", "state": "idle",
            "exited": true, "updated_ms": 1, "conversation_key": "b"},
    ]));
    assert_eq!(
        entries[0].avatar,
        Some(wire::Avatar {
            emoji: None,
            image: Some(drawn),
            generated: Some(true),
        })
    );
    assert_eq!(entries[1].avatar, None);
}

/// Until the router reports its chats, its file names them: a link opens the
/// same one of a session's copies each time, and none of a removed worker's.
#[test]
fn a_link_opens_one_of_the_files_copies_the_same_each_time() {
    use vendetta_protocol::reference::conversation_hash;
    let own = vendetta_protocol::serialized_key("conversation", &["claude", "session"]);
    let away = vendetta_protocol::worker_key("00112233aabbccdd", &own).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let _calls = fake_control(socket_path.clone(), |method, _| {
        (method == "list_history").then(|| Ok(json!({"entries": []})))
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    fixture.hub.lock().own_alone = false;
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let mut keys = vec![own.clone(), away.clone()];
    keys.extend((0..6).map(|at| vendetta_protocol::sandbox_key(&format!("s{at}"), &own).unwrap()));
    let chats: Vec<(String, String)> = keys
        .into_iter()
        .map(|key| {
            (
                key,
                app.create("✓ shop / CTO", None).unwrap().thread.unwrap(),
            )
        })
        .collect();
    let (mut socket, _, _) = pair(&fixture);
    let mut asked = 0;
    let mut linked = |chats: &[(String, String)]| {
        let topics: Vec<Value> = chats
            .iter()
            .map(|(key, chat)| json!({"conversation_key": key, "destination": {"thread": chat}}))
            .collect();
        // Longer each time, so the app reads it again.
        asked += 1;
        std::fs::write(
            fixture.directory.join("messaging-app-owner.json"),
            json!({"topics": topics, "asked": "x".repeat(asked)}).to_string(),
        )
        .unwrap();
        write(
            &mut socket,
            json!({"type":"agents","request":asked.to_string(),"action":"conversation",
                "args":{"hash":conversation_hash(&own)}}),
        );
        let reply = next_of(&mut socket, "agents_result");
        assert_eq!(reply["ok"], true, "{reply}");
        serde_json::from_value::<wire::LinkedChat>(reply["value"].clone()).unwrap()
    };
    // The nearest copy, whatever order the file has them in.
    let mut turned = chats.clone();
    for _ in 0..chats.len() {
        turned.rotate_left(1);
        assert_eq!(linked(&turned).topic.as_ref(), Some(&chats[0].1));
    }
    // Only a removed worker's left: the reason, not a chat no app shows.
    assert_eq!(linked(&chats[1..2]).topic.as_ref(), Some(&chats[1].1));
    let other = "57d7de7dc0f986f4".to_owned();
    fixture
        .hub
        .lock()
        .set_worker_names(vec![other.clone()], vec![other]);
    let gone = linked(&chats[1..2]);
    assert_eq!(gone.topic, None);
    assert_eq!(
        gone.reason.as_deref(),
        Some("Vendetta can't find that conversation")
    );
}

/// A link no chat of the app's is known by: the server finds its chat, says
/// a deleted one was deleted, and never says so of one it only does not list.
#[test]
fn a_links_chat_is_found_or_said_why_not() {
    use vendetta_protocol::reference::{conversation_hash, key_hash};
    let key =
        |session: &str| vendetta_protocol::serialized_key("conversation", &["claude", session]);
    let boxed = |session: &str| vendetta_protocol::sandbox_key("shop", &key(session)).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let listed = boxed("listed");
    let early = |pid: u32| vendetta_protocol::process_key("boot", "claude", pid, "11");
    let early_listed = early(2);
    let _calls = fake_control(socket_path.clone(), move |method, _| match method {
        "list_history" => Some(Ok(
            json!({"entries": [{"id": "h1", "conversation_key": listed, "early_keys": [early_listed]}]}),
        )),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let chat = app.create("✓ shop / CTO", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-owner.json"),
        json!({"topics": [
            {"conversation_key": boxed("live"), "early_keys": [early(1)], "destination": {"thread": chat}},
            {"conversation_key": boxed("deleted"), "early_keys": [early(3)], "deleted": true, "destination": {"thread": "t-gone"}},
            {"conversation_key": boxed("reset"), "deleted": true, "superseded": true},
        ]})
        .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    let mut ask = |hash: String| {
        write(
            &mut socket,
            json!({"type":"agents","request":hash,"action":"conversation","args":{"hash":hash}}),
        );
        let reply = next_of(&mut socket, "agents_result");
        assert_eq!(reply["ok"], true, "{reply}");
        serde_json::from_value::<wire::LinkedChat>(reply["value"].clone()).unwrap()
    };
    // As its sandbox writes it, and as the host did before.
    // And as either did before it had a session.
    for hash in [
        conversation_hash(&key("live")),
        key_hash(&boxed("live")),
        conversation_hash(&early(1)),
    ] {
        assert_eq!(ask(hash).topic.as_ref(), Some(&chat));
    }
    for (pid, reason) in [
        (2, "That conversation has no chat in the app"),
        (3, "That conversation was deleted"),
        (4, "Vendetta can't find that conversation"),
    ] {
        let found = ask(conversation_hash(&early(pid)));
        assert_eq!((found.topic, found.reason.as_deref()), (None, Some(reason)));
    }
    for (session, reason) in [
        ("listed", "That conversation has no chat in the app"),
        ("deleted", "That conversation was deleted"),
        ("reset", "Vendetta can't find that conversation"),
        // Another person's private one reads as one that never was.
        ("private", "Vendetta can't find that conversation"),
    ] {
        let found = ask(conversation_hash(&key(session)));
        assert_eq!(
            (found.topic, found.reason.as_deref()),
            (None, Some(reason)),
            "{session}"
        );
    }
}

#[test]
fn what_another_shares_names_its_sharer_and_is_no_project_of_ones_own() {
    let ended = |id: &str, project: &str, updated_ms: i64| {
        json!({"id": id, "title": id, "provider": "claude", "project": project, "exited": true,
            "updated_ms": updated_ms, "conversation_key": format!("c-{id}")})
    };
    let mut shared = ended("theirs", "atlas", 9);
    shared["shared"] = json!({"by": "Ana", "person": "ana", "key": "k", "state": "linked"});
    let entries = json!([ended("old", "garden", 1), shared, ended("new", "demo", 5)]);
    let listed = history_entries(&entries);
    let by = |id: &str| {
        let entry = listed.iter().find(|entry| entry.id == id).unwrap();
        entry.shared.as_ref().map(|shared| shared.by.clone())
    };
    assert_eq!(by("theirs").as_deref(), Some("Ana"));
    assert_eq!(by("new"), None);
    // Ended there, it makes no second project of that name here.
    assert_eq!(
        super::watchers::ended_projects(&entries),
        ["demo", "garden"]
    );
    let card = overview_agent(&entries[1]);
    assert_eq!(card.shared.map(|shared| shared.by).as_deref(), Some("Ana"));
}
