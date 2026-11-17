//! Agent requests: create, mute, keep, stop, interrupt, delete, and commands.
use super::*;

#[test]
fn agent_history_projects_create_and_resume_reach_their_tools() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, _| match method {
        "list_history" => Some(Ok(json!({"entries":[
            {"id":"history-1","exited":true,"title":"Personal coach","conversation_key":"conv-coach"}
        ]}))),
        _ => Some(Ok(json!({"ok":true}))),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("coach").unwrap();
    let thread = app
        .create("■ coach / Personal coach", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[{"conversation_key":"conv-coach","destination":{"channel":"app","thread":thread}}]})
            .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"h","action":"history"}),
    );
    let history = next_of(&mut socket, "agents_result");
    assert_eq!(history["value"]["entries"][0]["topic"], thread);
    for (request, action, args) in [
        ("p", "projects", json!(null)),
        (
            "c",
            "create",
            json!({"project":"coach","cwd":"/home/me/coach","provider":"claude"}),
        ),
        ("r", "resume", json!({"id":"history-1"})),
    ] {
        write(
            &mut socket,
            json!({"type":"agents","request":request,"action":action,"args":args}),
        );
        assert_eq!(next_of(&mut socket, "agents_result")["ok"], true);
    }
    write(
        &mut socket,
        json!({"type":"agents","request":"x","action":"close"}),
    );
    assert_eq!(next_of(&mut socket, "error")["id"], "x");
    // A chat's rename names the conversation behind it; an unknown chat has none.
    write(
        &mut socket,
        json!({"type":"agents","request":"n","action":"rename","args":{"topic":thread,"name":"Coach"}}),
    );
    assert_eq!(next_of(&mut socket, "agents_result")["ok"], true);
    write(
        &mut socket,
        json!({"type":"agents","request":"u","action":"rename","args":{"topic":"t-unknown","name":"Coach"}}),
    );
    assert_eq!(next_of(&mut socket, "error")["id"], "u");
    // A chat's info reads the conversation behind it.
    write(
        &mut socket,
        json!({"type":"agents","request":"i","action":"info","args":{"topic":thread}}),
    );
    assert_eq!(next_of(&mut socket, "agents_result")["ok"], true);
    write(
        &mut socket,
        json!({"type":"agents","request":"v","action":"info","args":{"topic":"t-unknown"}}),
    );
    assert_eq!(next_of(&mut socket, "error")["id"], "v");
    let calls = calls.lock().unwrap();
    let methods: Vec<&str> = calls.iter().map(|(method, _)| method.as_str()).collect();
    assert_eq!(
        methods,
        [
            "list_history",
            "list_tmux_sessions",
            "create_agent",
            "resume_agent",
            "rename_agent",
            "agent_info"
        ]
    );
    assert_eq!(
        calls[4].1,
        json!({"conversation_key":"conv-coach","name":"Coach"})
    );
    assert_eq!(calls[5].1, json!({"conversation_key":"conv-coach"}));
}

#[test]
fn mute_names_the_chats_conversation_to_the_worker() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| match method {
        "mute_agents" => Some(Ok(
            json!({"agents":params["agents"],"muted":params["muted"]}),
        )),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let thread = app.create("✓ omp / Worker", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[{"conversation_key":"conv-omp","destination":{"channel":"app","thread":thread}}]})
            .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"m","action":"mute","args":{"topic":thread,"muted":true}}),
    );
    // The chat's topic event comes from its router, once the worker lists the change.
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        reply["value"],
        json!({"conversation_key":"conv-omp","muted":true})
    );
    assert_eq!(
        calls.lock().unwrap().last().unwrap(),
        &(
            "mute_agents".to_owned(),
            json!({"agents":["conv-omp"],"muted":true})
        )
    );
    // A chat with no conversation behind it is refused before the worker.
    write(
        &mut socket,
        json!({"type":"agents","request":"n","action":"mute","args":{"topic":"t999","muted":true}}),
    );
    let refused = next_of(&mut socket, "error");
    assert_eq!(refused["id"], "n");
    assert_eq!(calls.lock().unwrap().len(), 1);
}

#[test]
fn keep_names_a_chats_or_history_entrys_conversation_to_the_worker() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| match method {
        "keep_agents" => Some(Ok(json!({"agents":params["agents"],"kept":params["kept"]}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let thread = app.create("✓ omp / Worker", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[{"conversation_key":"conv-omp","destination":{"channel":"app","thread":thread}}]})
            .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"k","action":"keep","args":{"topic":thread,"kept":true}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        reply["value"],
        json!({"conversation_key":"conv-omp","kept":true})
    );
    // A history entry without a chat names its conversation.
    write(
        &mut socket,
        json!({"type":"agents","request":"h","action":"keep","args":{"conversation_key":"conv-old","kept":false}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(
        reply["value"],
        json!({"conversation_key":"conv-old","kept":false})
    );
    assert_eq!(
        *calls.lock().unwrap(),
        [
            (
                "keep_agents".to_owned(),
                json!({"agents":["conv-omp"],"kept":true})
            ),
            (
                "keep_agents".to_owned(),
                json!({"agents":["conv-old"],"kept":false})
            ),
        ]
    );
    // A chat with no conversation behind it, or no flag, is refused before the worker.
    for args in [json!({"topic":"t999","kept":true}), json!({"topic":thread})] {
        write(
            &mut socket,
            json!({"type":"agents","request":"n","action":"keep","args":args}),
        );
        let refused = next_of(&mut socket, "error");
        assert_eq!(refused["id"], "n");
    }
    assert_eq!(calls.lock().unwrap().len(), 2);
}

#[test]
fn ephemeral_names_a_chats_or_history_entrys_conversation_to_the_worker() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| match method {
        "ephemeral_agents" => Some(Ok(
            json!({"agents":params["agents"],"ephemeral":params["ephemeral"]}),
        )),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let thread = app.create("✓ omp / Worker", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[{"conversation_key":"conv-omp","destination":{"channel":"app","thread":thread}}]})
            .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"e","action":"ephemeral","args":{"topic":thread,"ephemeral":true}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(
        reply["value"],
        json!({"conversation_key":"conv-omp","ephemeral":true}),
        "{reply}"
    );
    write(
        &mut socket,
        json!({"type":"agents","request":"h","action":"ephemeral","args":{"conversation_key":"conv-old","ephemeral":false}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(
        reply["value"],
        json!({"conversation_key":"conv-old","ephemeral":false})
    );
    for args in [
        json!({"topic":"t999","ephemeral":true}),
        json!({"topic":thread}),
    ] {
        write(
            &mut socket,
            json!({"type":"agents","request":"n","action":"ephemeral","args":args}),
        );
        assert_eq!(next_of(&mut socket, "error")["id"], "n");
    }
    assert_eq!(
        *calls.lock().unwrap(),
        [
            (
                "ephemeral_agents".to_owned(),
                json!({"agents":["conv-omp"],"ephemeral":true})
            ),
            (
                "ephemeral_agents".to_owned(),
                json!({"agents":["conv-old"],"ephemeral":false})
            ),
        ]
    );
}

#[test]
fn create_with_attachments_sends_them_first_and_its_chat_shows_them() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| match method {
        "create_agent" if params["project"] == "machine" => Some(Err(
            "Documents cannot reach an agent in a project machine yet. Nothing was started.".into(),
        )),
        "create_agent" => Some(Ok(json!({"conversation_key":"conv-new","prompted":true,
            "ephemeral":params["ephemeral"] == true,"pane":"%1"}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let (mut socket, _, _) = pair(&fixture);
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";
    let photo = json!({"kind":"photo","mime":"image/png","data":png});
    let notes = json!({"kind":"document","mime":"text/plain","file_name":"notes.txt",
        "data":STANDARD.encode(b"file body")});
    // Refused before anything starts.
    for (args, why) in [
        (
            json!({"cwd":"/tmp","project":"p","attachments":[{"kind":"photo","mime":"image/heic","data":"bm9wZQ=="}]}),
            "",
        ),
        (
            json!({"cwd":"/tmp","project":"p","manager":true,"attachments":[photo]}),
            "request",
        ),
        (
            json!({"cwd":"/tmp","placement":"terminal","attachments":[photo]}),
            "terminal",
        ),
    ] {
        write(
            &mut socket,
            json!({"type":"agents","request":"n","action":"create","args":args}),
        );
        let refused = next_of(&mut socket, "error");
        assert_eq!(refused["id"], "n", "{refused}");
        assert!(refused.to_string().contains(why), "{refused}");
    }
    assert!(calls.lock().unwrap().is_empty());
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"cwd":"/tmp","project":"p",
            "ephemeral":true,"prompt":"What is in these?","attachments":[photo, notes]}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    let created: wire::CreatedAgent = serde_json::from_value(reply["value"].clone()).unwrap();
    assert_eq!(created.topic, None, "no chat yet");
    assert_eq!(created.prompted, Some(true));
    assert!(created.ephemeral);
    // The worker sends the photo with the first message; the document is a
    // private file the prompt names, as a chat's send gives it.
    let recorded = calls.lock().unwrap().clone();
    let [(method, sent)] = recorded.as_slice() else {
        panic!("{recorded:?}");
    };
    assert_eq!(method, "create_agent");
    assert_eq!(
        sent["images"],
        json!([{"mime_type":"image/png","data":png}])
    );
    // The prompt names files here, so a project machine refuses it.
    assert_eq!(sent["files"], true);
    let prompt = sent["prompt"].as_str().unwrap();
    assert!(
        prompt.starts_with("Current document:\nOriginal filename (quoted): \"notes.txt\""),
        "{prompt}"
    );
    assert!(
        prompt.ends_with("\n\nCurrent message:\nWhat is in these?"),
        "{prompt}"
    );
    let path: String = serde_json::from_str(
        prompt
            .lines()
            .find_map(|line| line.strip_prefix("Private local path (quoted): "))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"file body");
    assert!(
        fixture.hub.lock().incoming.is_empty(),
        "nothing is delivered twice"
    );
    // Once the router binds its chat, the chat shows the owner's message.
    let destination = app.create("✓ omp / New", None).unwrap();
    let thread = destination.thread.clone().unwrap();
    fixture.hub.lock().set_chats(vec![crate::app::BoundChat {
        topic: thread.clone(),
        conversation_key: "conv-new".into(),
        ..Default::default()
    }]);
    fixture.hub.show_firsts();
    let shown = next_of(&mut socket, "message")["message"].clone();
    assert_eq!(shown["topic"], thread.as_str());
    assert_eq!(shown["from"], "owner");
    assert_eq!(shown["kind"], "album");
    assert_eq!(shown["text"], "What is in these?");
    let blobs = shown["blobs"].as_array().unwrap();
    assert_eq!(blobs.len(), 2, "{shown}");
    assert_eq!(blobs[1]["file_name"], "notes.txt");
    // Its key is the transcript prompt's, so the history copy is this message.
    let mut history = wire::Message::new(
        "h".into(),
        Some(thread.clone()),
        wire::Sender::Owner,
        0,
        wire::Kind::Text,
        "What is in these?".into(),
    );
    crate::app_wire::derive(&mut history);
    let same: Vec<String> = serde_json::from_value(shown["same"].clone()).unwrap();
    assert!(
        history.same.iter().all(|key| same.contains(key)),
        "{same:?}"
    );
    // Shown once.
    fixture.hub.show_firsts();
    assert_eq!(
        fixture
            .hub
            .lock()
            .messages
            .get(&Some(thread))
            .map_or(0, |messages| messages
                .iter()
                .filter(|m| m.from == wire::Sender::Owner)
                .count()),
        1
    );
    // An uploaded video goes as a private file the prompt names.
    let video = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media/tiny.mp4"),
    )
    .unwrap();
    write(
        &mut socket,
        json!({"type":"upload_start","upload":"first","kind":"video","mime":"video/mp4",
               "size":video.len(),"file_name":"first.mp4"}),
    );
    next_of(&mut socket, "upload_status");
    write(
        &mut socket,
        json!({"type":"upload_chunk","upload":"first","offset":0,"data":STANDARD.encode(&video)}),
    );
    assert_eq!(next_of(&mut socket, "upload_status")["complete"], true);
    write(
        &mut socket,
        json!({"type":"agents","request":"v","action":"create","args":{"cwd":"/tmp","project":"p",
            "prompt":"Edit this","attachments":[{"kind":"video","mime":"video/mp4","upload":"first"}]}}),
    );
    assert_eq!(next_of(&mut socket, "agents_result")["ok"], true);
    let sent = calls.lock().unwrap().last().unwrap().1.clone();
    let prompt = sent["prompt"].as_str().unwrap();
    assert!(
        prompt.starts_with("Current video:\nOriginal filename (quoted): \"first.mp4\""),
        "{prompt}"
    );
    let path: String = serde_json::from_str(
        prompt
            .lines()
            .find_map(|line| line.strip_prefix("Private local path (quoted): "))
            .unwrap(),
    )
    .unwrap();
    assert!(path.ends_with(".mp4"), "{path}");
    assert_eq!(std::fs::read(&path).unwrap(), video);
    // A project machine refuses files on this computer, as a chat's send does;
    // the files written for it go.
    let cache = fixture.directory.join("messaging-app-native-owner.media");
    let before = std::fs::read_dir(&cache).unwrap().count();
    write(
        &mut socket,
        json!({"type":"agents","request":"m","action":"create","args":{"cwd":"/tmp",
            "project":"machine","attachments":[notes]}}),
    );
    let refused = next_of(&mut socket, "agents_result");
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .is_some_and(|text| text.starts_with("Documents cannot reach")),
        "{refused}"
    );
    assert_eq!(std::fs::read_dir(&cache).unwrap().count(), before);
}

#[test]
fn a_chats_commands_are_its_agents_and_the_routers_own() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, _| match method {
        "agent_commands" => Some(Ok(json!({
            "id": null, "conversation_key": "conv-omp", "provider": "omp", "live": true,
            "commands": [
                {"name":"compact","description":"Manually compact the session context","hint":"[soft|remote|snapcompact] [focus]","source":"builtin"},
                {"name":"new","description":"Start a new session","hint":null,"source":"builtin"},
                {"name":"session","description":"Session management commands","hint":null,"source":"builtin"},
                {"name":"todo","description":"View or modify the agent's todo list","hint":"<subcommand>","source":"builtin"},
                {"name":"skill:writer","description":"Write well","hint":null,"source":"skill"}
            ]
        }))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let thread = app.create("■ omp / Worker", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[{"conversation_key":"conv-omp","destination":{"channel":"app","thread":thread}}]})
            .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"commands","args":{"topic":thread}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["action"], "commands");
    assert_eq!(reply["value"]["live"], true);
    let commands = reply["value"]["commands"].as_array().unwrap();
    let listed: Vec<(&str, &str)> = commands
        .iter()
        .map(|command| {
            (
                command["name"].as_str().unwrap(),
                command["source"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("agents", "vendetta"),
            ("compact", "builtin"),
            ("delete", "vendetta"),
            ("help", "vendetta"),
            ("keep", "vendetta"),
            ("mute", "vendetta"),
            ("new", "vendetta"),
            ("photo", "vendetta"),
            ("progress", "vendetta"),
            ("queue", "vendetta"),
            ("read", "vendetta"),
            ("skill:writer", "skill"),
            ("status", "vendetta"),
            ("stop", "vendetta"),
            ("todo", "builtin"),
            ("unkeep", "vendetta"),
            ("unmute", "vendetta"),
        ]
    );
    let photo = commands.iter().find(|c| c["name"] == "photo").unwrap();
    assert_eq!(photo["hint"], "<path>");
    assert!(photo["description"].as_str().is_some_and(|d| !d.is_empty()));
    assert_eq!(commands[1]["hint"], "[soft|remote|snapcompact] [focus]");
    write(
        &mut socket,
        json!({"type":"agents","request":"u","action":"commands","args":{"topic":"t-unknown"}}),
    );
    assert_eq!(next_of(&mut socket, "error")["id"], "u");
    let calls = calls.lock().unwrap();
    assert_eq!(
        calls
            .iter()
            .map(|(method, _)| method.as_str())
            .collect::<Vec<_>>(),
        ["agent_commands"]
    );
    assert_eq!(calls[0].1, json!({"conversation_key":"conv-omp"}));
}

#[test]
fn interrupt_ends_a_chats_turn_and_reports_refusals_without_sending() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = Arc::new(Mutex::new(Vec::<(u64, String, Value)>::new()));
    let recorded = calls.clone();
    serve_control(socket_path.clone(), move |connection, method, params| {
        recorded
            .lock()
            .unwrap()
            .push((connection, method.to_owned(), params.clone()));
        let agent = |name: &str, state: &str| {
            json!({"id": format!("agent-{connection}-{name}"), "conversation_key": format!("conv-{name}"),
                   "process_key": format!("process-{name}"), "state": state,
                   "question_pending": name == "asking"})
        };
        match method {
            "list_agents" => Some(Ok(json!({"agents": [
                agent("ok", "running"),
                agent("idle", "idle"),
                agent("refused", "running"),
                agent("lost", "running"),
                agent("approval", "approval"),
                agent("asking", "input"),
            ]}))),
            "interrupt_agent" => {
                let id = params["id"].as_str().unwrap();
                let name = id.strip_prefix(&format!("agent-{connection}-")).unwrap();
                let refusal = |reason: &str| {
                    Some(Ok(
                        json!({"id": id, "interrupt_sent": false, "rejected": true, "reason": reason}),
                    ))
                };
                match name {
                    "ok" => Some(Ok(json!({"id": id, "interrupt_sent": true}))),
                    "idle" => refusal("not_running"),
                    "refused" => refusal("unavailable"),
                    _ => None,
                }
            }
            _ => Some(Err("unexpected".into())),
        }
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta").unwrap();
    let mut chats = std::collections::HashMap::new();
    let mut bound = Vec::new();
    for name in [
        "ok", "idle", "refused", "lost", "approval", "asking", "gone",
    ] {
        let thread = app
            .create(&format!("▶ vendetta / {name}"), Some(&group))
            .unwrap()
            .thread
            .unwrap();
        bound.push(json!({"conversation_key": format!("conv-{name}"),
                          "destination": {"channel":"app","thread":thread}}));
        chats.insert(name, thread);
    }
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({ "topics": bound }).to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    let mut interrupt = |request: &str, topic: &str| {
        write(
            &mut socket,
            json!({"type":"agents","request":request,"action":"interrupt","args":{"topic":topic}}),
        );
        loop {
            let reply = next(&mut socket);
            if reply["type"] == "agents_result" || reply["type"] == "error" {
                return reply;
            }
        }
    };
    let sent = |calls: &[(u64, String, Value)]| {
        calls
            .iter()
            .filter(|(_, method, _)| method == "interrupt_agent")
            .count()
    };

    let done = interrupt("1", &chats["ok"]);
    assert_eq!(
        (done["ok"].clone(), done["value"].clone()),
        (json!(true), json!({})),
        "{done}"
    );
    {
        let calls = calls.lock().unwrap();
        let methods: Vec<&str> = calls.iter().map(|(_, method, _)| method.as_str()).collect();
        assert_eq!(methods, ["list_agents", "interrupt_agent"]);
        assert_eq!(
            calls[1].2,
            json!({"id": format!("agent-{}-ok", calls[0].0)})
        );
        let state = fixture.hub.lock();
        assert!(state.incoming.is_empty(), "nothing is typed");
        assert!(
            state
                .messages
                .get(&Some(chats["ok"].clone()))
                .is_none_or(VecDeque::is_empty),
            "nothing is added to the chat"
        );
    }
    for (request, chat, says) in [
        ("2", "idle", "isn't working on a turn"),
        ("3", "refused", "didn't take the interrupt"),
    ] {
        let reply = interrupt(request, &chats[chat]);
        assert_eq!(
            (reply["ok"].clone(), reply["uncertain"].clone()),
            (json!(false), json!(false)),
            "{reply}"
        );
        assert!(reply["message"].as_str().unwrap().contains(says), "{reply}");
    }
    let before = sent(&calls.lock().unwrap());
    for (request, chat, says) in [
        ("4", "approval", "approval is waiting"),
        ("5", "asking", "question is waiting"),
        ("6", "gone", "not running"),
    ] {
        let reply = interrupt(request, &chats[chat]);
        assert_eq!(
            (reply["ok"].clone(), reply["uncertain"].clone()),
            (json!(false), json!(false)),
            "{reply}"
        );
        let message = reply["message"].as_str().unwrap();
        assert!(
            message.contains(says) && message.ends_with("Nothing was interrupted."),
            "{reply}"
        );
    }
    assert_eq!(
        sent(&calls.lock().unwrap()),
        before,
        "refused before sending"
    );
    assert_eq!(interrupt("7", "t-unknown")["type"], "error");
    let lost = interrupt("8", &chats["lost"]);
    assert_eq!(
        (lost["ok"].clone(), lost["uncertain"].clone()),
        (json!(false), json!(true)),
        "{lost}"
    );
    assert_eq!(sent(&calls.lock().unwrap()), before + 1, "never resent");
}

#[test]
fn stop_ends_a_chats_exact_agent_on_one_connection_and_reports_refusals() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = Arc::new(Mutex::new(Vec::<(u64, String, Value)>::new()));
    let recorded = calls.clone();
    // Agent handles belong to the connection that listed them, as in the core.
    serve_control(socket_path.clone(), move |connection, method, params| {
        recorded
            .lock()
            .unwrap()
            .push((connection, method.to_owned(), params.clone()));
        let agent = |name: &str, conversation: &str, state: &str| {
            json!({"id": format!("agent-{connection}-{name}"), "conversation_key": conversation,
                   "process_key": format!("process-{name}"), "state": state,
                   "question_pending": name == "asking"})
        };
        match method {
            "list_agents" => Some(Ok(json!({"agents": [
                agent("ok", "conv-ok", "idle"),
                agent("refused", "conv-refused", "running"),
                agent("lost", "conv-lost", "running"),
                agent("twin-1", "conv-twins", "idle"),
                agent("twin-2", "conv-twins", "idle"),
                agent("approval", "conv-approval", "approval"),
                agent("asking", "conv-asking", "input"),
            ]}))),
            "list_history" => Some(Ok(json!({"entries": []}))),
            "close_agent" => {
                let id = params["id"].as_str().unwrap();
                let Some(name) = id.strip_prefix(&format!("agent-{connection}-")) else {
                    return Some(Err("Unknown agent".into()));
                };
                match name {
                    "ok" => Some(Ok(json!({"id": id, "terminated": true}))),
                    "refused" => Some(Ok(json!({"id": id, "terminated": false, "rejected": true}))),
                    _ => None,
                }
            }
            _ => Some(Err("unexpected".into())),
        }
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta").unwrap();
    let mut chats = std::collections::HashMap::new();
    let mut bound = Vec::new();
    for name in [
        "ok", "refused", "lost", "twins", "approval", "asking", "gone", "busy",
    ] {
        let thread = app
            .create(&format!("▶ vendetta / {name}"), Some(&group))
            .unwrap()
            .thread
            .unwrap();
        let pending = if name == "busy" {
            json!({"kind":"input","sequence":1})
        } else {
            Value::Null
        };
        bound.push(
            json!({"conversation_key": format!("conv-{name}"), "pending": pending,
                          "destination": {"channel":"app","thread":thread}}),
        );
        chats.insert(name, thread);
    }
    let unbound = app
        .create("✓ vendetta / unbound", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({ "topics": bound }).to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    let mut stop = |request: &str, topic: &str| {
        write(
            &mut socket,
            json!({"type":"agents","request":request,"action":"stop","args":{"topic":topic}}),
        );
        loop {
            let reply = next(&mut socket);
            if reply["type"] == "agents_result" || reply["type"] == "error" {
                assert!(reply["request"] == request || reply["id"] == request);
                return reply;
            }
        }
    };
    let closes = |calls: &[(u64, String, Value)]| {
        calls
            .iter()
            .filter(|(_, method, _)| method == "close_agent")
            .count()
    };

    let stopped = stop("1", &chats["ok"]);
    assert_eq!(stopped["type"], "agents_result");
    assert_eq!(stopped["ok"], true, "{stopped}");
    assert_eq!(stopped["value"], json!({}));
    {
        let calls = calls.lock().unwrap();
        let methods: Vec<&str> = calls.iter().map(|(_, method, _)| method.as_str()).collect();
        assert_eq!(methods, ["list_agents", "list_history", "close_agent"]);
        assert!(
            calls
                .iter()
                .all(|(connection, ..)| *connection == calls[0].0)
        );
        assert_eq!(
            calls[2].2,
            json!({"id": format!("agent-{}-ok", calls[0].0), "guard_state": true})
        );
    }
    // Nothing is typed into the agent or added to the chat.
    {
        let state = fixture.hub.lock();
        assert!(state.incoming.is_empty());
        assert!(
            state
                .messages
                .get(&Some(chats["ok"].clone()))
                .is_none_or(VecDeque::is_empty)
        );
    }

    let refused = stop("2", &chats["refused"]);
    assert_eq!(refused["ok"], false);
    assert_eq!(refused["uncertain"], false);
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("Resolve it in the agent's terminal"),
        "{refused}"
    );
    // Refused before any signal: no agent, two agents, or an open approval or question.
    let before = closes(&calls.lock().unwrap());
    for (request, chat, says) in [
        ("3", "gone", "not running"),
        ("4", "twins", "Several agents"),
        ("5", "approval", "approval is waiting"),
        ("6", "asking", "question is waiting"),
    ] {
        let reply = stop(request, &chats[chat]);
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(reply["uncertain"], false, "{reply}");
        assert!(reply["message"].as_str().unwrap().contains(says), "{reply}");
    }
    assert_eq!(closes(&calls.lock().unwrap()), before);
    // A chat without an agent, or with a router operation in flight, is refused at once.
    for (request, chat) in [("7", &unbound), ("8", &chats["busy"])] {
        assert_eq!(stop(request, chat)["type"], "error");
    }
    assert_eq!(stop("9", "t-unknown")["type"], "error");

    // A lost reply is uncertain and never resent.
    let lost = stop("10", &chats["lost"]);
    assert_eq!(lost["ok"], false);
    assert_eq!(lost["uncertain"], true, "{lost}");
    assert_eq!(closes(&calls.lock().unwrap()), before + 1);
    // The next request opens a fresh connection and lists agents there.
    let again = stop("11", &chats["ok"]);
    assert_eq!(again["ok"], true, "{again}");
    let calls = calls.lock().unwrap();
    let last = calls.last().unwrap();
    assert_eq!(last.1, "close_agent");
    assert_eq!(last.2["id"], format!("agent-{}-ok", last.0));
    assert!(last.0 > calls[0].0);
}

#[test]
fn delete_names_a_chats_or_history_entrys_conversation_and_refusals_are_errors() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| match method {
        "delete_agent" if params["agent"] == "conv-busy" => Some(Ok(json!({
            "agent": "conv-busy", "deleted": false, "rejected": true,
            "reason": "It is working, asking, or waiting on an approval; wait for it, or interrupt it first"
        }))),
        "delete_agent" => Some(Ok(
            json!({"agent":params["agent"],"deleted":true,"topics":1}),
        )),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let thread = app.create("✓ omp / Worker", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[{"conversation_key":"conv-omp","destination":{"channel":"app","thread":thread}}]})
            .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"delete","args":{"topic":thread}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["value"], json!({"conversation_key":"conv-omp"}));
    write(
        &mut socket,
        json!({"type":"agents","request":"h","action":"delete","args":{"conversation_key":"conv-old"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(
        reply["value"],
        json!({"conversation_key":"conv-old"}),
        "{reply}"
    );
    // The worker's refusal changed nothing and reaches the app as an error.
    write(
        &mut socket,
        json!({"type":"agents","request":"b","action":"delete","args":{"conversation_key":"conv-busy"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(
        reply["message"],
        "It is working, asking, or waiting on an approval; wait for it, or interrupt it first. Nothing was deleted."
    );
    // Another person's agent, an unbound chat, and nothing named never reach the worker.
    let peer = vendetta_protocol::peer_key(
        "ana",
        &vendetta_protocol::serialized_key("conversation", &["claude", "abc"]),
    )
    .unwrap();
    for (request, args) in [
        ("p", json!({"conversation_key":peer})),
        ("u", json!({"topic":"t999"})),
        ("m", json!({})),
    ] {
        write(
            &mut socket,
            json!({"type":"agents","request":request,"action":"delete","args":args}),
        );
        let refused = loop {
            let frame = next(&mut socket);
            if matches!(frame["type"].as_str(), Some("error" | "agents_result")) {
                break frame;
            }
        };
        assert!(refused["ok"] != true, "{request}: {refused}");
    }
    let calls = calls.lock().unwrap();
    let agents: Vec<&Value> = calls.iter().map(|(_, params)| &params["agent"]).collect();
    assert_eq!(
        agents,
        [&json!("conv-omp"), &json!("conv-old"), &json!("conv-busy")]
    );
    assert!(calls.iter().all(|(method, _)| method == "delete_agent"));
}
