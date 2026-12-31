//! Agent requests: create, mute, keep, stop, interrupt, delete, and commands.
use super::*;

#[test]
fn agent_history_projects_create_and_resume_reach_their_tools() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, args| match method {
        // The etag is the app's, never the worker's.
        "list_history" if args.get("etag").is_some() => Some(Err("etag forwarded".into())),
        "list_history" => Some(Ok(json!({"entries":[
            {"id":"history-1","exited":true,"title":"Personal coach","conversation_key":"conv-coach"}
        ]}))),
        _ => Some(Ok(json!({"ok":true}))),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("coach", "coach").unwrap();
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
    // A client that keeps the answer names its etag: the same answer again is a word.
    write(
        &mut socket,
        json!({"type":"agents","request":"e","action":"history","args":{"etag":""}}),
    );
    let tagged = next_of(&mut socket, "agents_result")["value"].clone();
    assert_eq!(tagged["value"], history["value"], "{tagged}");
    let etag = tagged["etag"].as_str().unwrap().to_owned();
    write(
        &mut socket,
        json!({"type":"agents","request":"f","action":"history","args":{"etag":etag}}),
    );
    let again = next_of(&mut socket, "agents_result")["value"].clone();
    assert_eq!(again, json!({"etag":etag,"unchanged":true}));
    for (request, action, args) in [
        ("p", "projects", json!(null)),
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
            "list_history",
            "list_history",
            "list_projects",
            "resume_agent",
            "rename_agent",
            "agent_info"
        ]
    );
    assert_eq!(
        calls[5].1,
        json!({"conversation_key":"conv-coach","name":"Coach"})
    );
    assert_eq!(calls[6].1, json!({"conversation_key":"conv-coach"}));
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
fn manager_updates_are_read_globally_and_set_for_the_manager_behind_a_chat() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| match method {
        "teams" => Some(Ok(json!({"teams":[],"managers":{},"team_updates":true}))),
        "set_team_updates" => Some(Ok(match params.get("agent") {
            Some(agent) => json!({"agent":agent,"on":params["on"]}),
            None => json!({"on":params["on"]}),
        })),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let thread = app.create("✓ omp / Lead", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[{"conversation_key":"conv-lead","destination":{"channel":"app","thread":thread}}]})
            .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"r","action":"team_updates","args":{}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["value"], json!({"on":true}), "{reply}");
    write(
        &mut socket,
        json!({"type":"agents","request":"g","action":"set_team_updates","args":{"on":false}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["value"], json!({"on":false}), "{reply}");
    write(
        &mut socket,
        json!({"type":"agents","request":"m","action":"set_team_updates","args":{"topic":thread,"on":true}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["value"], json!({"on":true}), "{reply}");
    let calls = calls.lock().unwrap().clone();
    assert_eq!(
        calls.last().unwrap(),
        &(
            "set_team_updates".to_owned(),
            json!({"agent":"conv-lead","on":true})
        )
    );
    assert_eq!(calls[1].1, json!({"on":false}));
    // A chat with no conversation behind it is refused before the worker.
    write(
        &mut socket,
        json!({"type":"agents","request":"n","action":"set_team_updates","args":{"topic":"t999","on":true}}),
    );
    let refused = next_of(&mut socket, "error");
    assert_eq!(refused["id"], "n");
    assert_eq!(calls.len(), 3);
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
    seed_harnesses(&fixture);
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
            ("undelete", "vendetta"),
            ("unkeep", "vendetta"),
            ("unmute", "vendetta"),
            ("usage", "vendetta"),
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
                    "approval" if params["approval"] == true => {
                        Some(Ok(json!({"id": id, "interrupt_sent": true})))
                    }
                    "idle" => refusal("not_running"),
                    "refused" => refusal("screen_unread"),
                    _ => None,
                }
            }
            _ => Some(Err("unexpected".into())),
        }
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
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
    // The same request again, after a dropped link: its first result, sent once.
    let again = interrupt("1", &chats["ok"]);
    assert_eq!(
        (again["ok"].clone(), again["request"].clone()),
        (json!(true), json!("1")),
        "{again}"
    );
    assert_eq!(sent(&calls.lock().unwrap()), 1, "interrupted once");
    for (request, chat, says) in [
        ("2", "idle", "isn't working on a turn"),
        ("3", "refused", "or stop it in the terminal."),
    ] {
        let reply = interrupt(request, &chats[chat]);
        assert_eq!(
            (reply["ok"].clone(), reply["uncertain"].clone()),
            (json!(false), json!(false)),
            "{reply}"
        );
        assert!(reply["message"].as_str().unwrap().contains(says), "{reply}");
    }
    // Over an approval, as the owner's.
    assert_eq!(interrupt("4", &chats["approval"])["ok"], true);
    let before = sent(&calls.lock().unwrap());
    for (request, chat, says) in [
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
                agent("busy", "conv-busy", "running"),
            ]}))),
            "list_history" => Some(Ok(json!({"entries": []}))),
            "close_agent" => {
                let id = params["id"].as_str().unwrap();
                let Some(name) = id.strip_prefix(&format!("agent-{connection}-")) else {
                    return Some(Err("Unknown agent".into()));
                };
                match name {
                    "ok" | "busy" => Some(Ok(json!({"id": id, "terminated": true}))),
                    "refused" => Some(Ok(json!({"id": id, "terminated": false, "rejected": true}))),
                    _ => None,
                }
            }
            _ => Some(Err("unexpected".into())),
        }
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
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
        // The router's interrupt of this chat is still uncertain.
        let pending = if name == "busy" {
            json!({"kind":"interrupt","sequence":1})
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
    // Nothing is typed into the agent or added to the chat, which reads
    // exited before the router renames it.
    {
        let state = fixture.hub.lock();
        assert_eq!(
            state.wire_topic(state.topic(&chats["ok"]).unwrap()).state,
            crate::app::TopicState::Exited
        );
        // Each tells the router what waits no more, and nothing else.
        let mut queued = state.incoming.iter();
        assert!(queued.all(|update| {
            let callback = update.callback.as_ref();
            callback.is_some_and(|callback| callback.data == crate::STOP_WAITING)
        }));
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
            .contains("Answer it or interrupt the agent first"),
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
    // A chat without an agent is refused at once.
    assert_eq!(stop("7", &unbound)["type"], "error");
    assert_eq!(stop("9", "t-unknown")["type"], "error");
    // An interrupt the router still holds never keeps the owner from stopping.
    let busy = stop("8", &chats["busy"]);
    assert_eq!(busy["ok"], true, "{busy}");
    assert_eq!(closes(&calls.lock().unwrap()), before + 1);

    // A lost reply is uncertain and never resent.
    let lost = stop("10", &chats["lost"]);
    assert_eq!(lost["ok"], false);
    assert_eq!(lost["uncertain"], true, "{lost}");
    assert_eq!(closes(&calls.lock().unwrap()), before + 2);
    // The next request opens a fresh connection and lists agents there.
    let again = stop("11", &chats["ok"]);
    assert_eq!(again["ok"], true, "{again}");
    let calls = calls.lock().unwrap();
    let last = calls.last().unwrap();
    assert_eq!(last.1, "close_agent");
    assert_eq!(last.2["id"], format!("agent-{}-ok", last.0));
    assert!(last.0 > calls[0].0);
}

/// What starts or ends an agent has as long as its worker gives a machine for it, not the time
/// of any other call. That time is short here, the other's as it is.
#[test]
fn what_ends_or_starts_an_agent_has_a_time_of_its_own() {
    // SAFETY: each test runs in a process of its own, set before its threads.
    unsafe { std::env::set_var("VENDETTA_TEST_APP_RUN_MS", "200") };
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    serve_control(socket_path.clone(), move |connection, method, _| {
        let agent = json!({"id": format!("agent-{connection}"), "conversation_key": "conv",
            "process_key": "process", "state": "idle", "question_pending": false});
        match method {
            "list_agents" => Some(Ok(json!({"agents": [agent]}))),
            "list_history" => Some(Ok(json!({"entries": []}))),
            "close_agent" | "kill_agent" | "restart_agent" | "run_schedule" => loop {
                thread::park();
            },
            _ => Some(Err("unexpected".into())),
        }
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let chat = app.create("▶ vendetta / one", Some(&group)).unwrap();
    let chat = chat.thread.unwrap();
    let bound = json!({"conversation_key": "conv",
        "destination": {"channel": "app", "thread": chat}});
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics": [bound]}).to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    for (kind, action) in [
        ("agents", "stop"),
        ("agents", "force_stop"),
        ("agents", "restart"),
        ("schedule", "run"),
    ] {
        let asked = Instant::now();
        write(
            &mut socket,
            json!({"type": kind, "action": action, "request": action,
                   "args": {"topic": chat, "id": "schedule"}}),
        );
        let reply = next_of(&mut socket, &format!("{kind}_result"));
        assert_eq!(reply["request"], action, "{reply}");
        assert_eq!(reply["uncertain"], true, "{reply}");
        assert!(asked.elapsed() < CALL_TIMEOUT / 2, "{action}");
    }
}

#[test]
fn a_stop_the_agent_outlives_reads_stopping_and_force_stop_ends_that_run_alone() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let recorded = calls.clone();
    serve_control(socket_path.clone(), move |connection, method, params| {
        recorded
            .lock()
            .unwrap()
            .push((method.to_owned(), params.clone()));
        let id = |name: &str| format!("agent-{connection}-{name}");
        let agent = |name: &str, state: &str| {
            json!({"id": id(name), "conversation_key": format!("conv-{name}"),
                   "process_key": format!("process-{name}"), "state": state,
                   "question_pending": name == "asking"})
        };
        match method {
            "list_agents" => Some(Ok(json!({"agents": [
                agent("stuck", "running"), agent("asking", "input"), agent("fresh", "idle"),
            ]}))),
            "list_history" => Some(Ok(json!({"entries": []}))),
            "close_agent" => Some(Ok(
                json!({"id": params["id"], "terminated": false, "stopping": true}),
            )),
            "kill_agent" if params["id"] == id("fresh") => Some(Ok(json!({
                "id": params["id"], "killed": false, "rejected": true,
                "reason": "not_stopping: Force stop ends only an agent a Stop did not end; stop it first."
            }))),
            "kill_agent" => Some(Ok(json!({"id": params["id"], "killed": true}))),
            _ => Some(Err("unexpected".into())),
        }
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let mut chats = std::collections::HashMap::new();
    let mut bound = Vec::new();
    for name in ["stuck", "asking", "fresh"] {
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
    let mut act = |request: &str, action: &str, topic: &str| {
        write(
            &mut socket,
            json!({"type":"agents","request":request,"action":action,"args":{"topic":topic}}),
        );
        loop {
            let reply = next(&mut socket);
            if reply["type"] == "agents_result" {
                assert_eq!(reply["request"], request);
                return reply;
            }
        }
    };
    // The SIGTERM went, the agent runs on: stopping, not uncertain.
    let stopping = act("1", "stop", &chats["stuck"]);
    assert_eq!(stopping["ok"], true, "{stopping}");
    assert_eq!(stopping["value"], json!({"stopping": true}));
    let shown = |id: &str| {
        let state = fixture.hub.lock();
        state.wire_topic(state.topic(id).unwrap()).state
    };
    assert_ne!(shown(&chats["stuck"]), crate::app::TopicState::Exited);
    let forced = act("2", "force_stop", &chats["stuck"]);
    assert_eq!(forced["ok"], true, "{forced}");
    assert_eq!(forced["value"], json!({}));
    assert_eq!(shown(&chats["stuck"]), crate::app::TopicState::Exited);
    // A question open never holds a force stop back.
    assert_eq!(act("3", "force_stop", &chats["asking"])["ok"], true);
    // One the worker holds no Stop for is refused, in words.
    let refused = act("4", "force_stop", &chats["fresh"]);
    assert_eq!(refused["ok"], false);
    assert_eq!(refused["uncertain"], false, "{refused}");
    assert_eq!(
        refused["message"],
        "Force stop ends only an agent a Stop did not end; stop it first."
    );
    let kills: Vec<Value> = calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(method, _)| method == "kill_agent")
        .map(|(_, params)| params.clone())
        .collect();
    assert_eq!(kills.len(), 3, "{kills:?}");
    assert!(
        kills
            .iter()
            .all(|params| params.as_object().unwrap().len() == 1)
    );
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
        "delete_agent" if params["agent"] == "conv-off" => Some(Ok(json!({
            "agent": "conv-off", "deleted": false, "reason": "Its computer is off",
            "deletion": {"asked_ms": 1, "state": "waits", "computer": "mini"}
        }))),
        "take_back_deletion" if params["agent"] == "conv-off" => {
            Some(Ok(json!({"taken_back": true})))
        }
        "take_back_deletion" => Some(Ok(
            json!({"taken_back": false, "reason": "Its computer is deleting it now"}),
        )),
        "delete_agent" if params["agent"] == "conv-old" => Some(Ok(
            json!({"agent":"conv-old","deleted":true,"topics":1,"continues":"Its turn may go on."}),
        )),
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
        json!({"conversation_key":"conv-old","continues":"Its turn may go on."}),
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
    // One of a computer that is off waits, and is taken back until that computer was asked.
    for (action, key, ok, said) in [
        (
            "delete",
            "conv-off",
            true,
            json!({"conversation_key": "conv-off", "waits": true, "computer": "mini"}),
        ),
        (
            "take_back_deletion",
            "conv-off",
            true,
            json!({"conversation_key": "conv-off"}),
        ),
        (
            "take_back_deletion",
            "conv-late",
            false,
            json!("Its computer is deleting it now."),
        ),
    ] {
        write(
            &mut socket,
            json!({"type":"agents","request":format!("{action} {key}"),"action":action,"args":{"conversation_key":key,"waits":true}}),
        );
        let reply = next_of(&mut socket, "agents_result");
        assert_eq!(reply["ok"], ok, "{reply}");
        assert_eq!(reply[if ok { "value" } else { "message" }], said, "{reply}");
    }
    // An app that does not say that it shows one hears that nothing was deleted yet.
    write(
        &mut socket,
        json!({"type":"agents","request":"o","action":"delete","args":{"conversation_key":"conv-off"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["message"], "Its computer is off.");
    calls.lock().unwrap().truncate(3);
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

/// New agent offers every project record with its places, the default
/// first, a refusal as its code and words; a record renamed renames its group.
#[test]
fn projects_offer_records_with_their_places_and_name_their_groups() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, _| match method {
        "list_projects" => Some(Ok(json!({"projects": [
            {"id": "git:https://git.example.dev/o/api", "name": "api", "color": 4,
             "default_place": "lab", "created_ms": 1,
             "checkouts": [
                {"place": "host", "path": "/p/api", "seen_ms": 2, "state": "present"},
                {"place": "host", "path": "/p/wt/api-fix/", "seen_ms": 2, "state": "gone"}],
             "agents": 2,
             "places": [
                {"place": "host", "os": "linux", "tags": ["desk"], "checkout": "/p/api"},
                {"place": "mac", "os": "macos", "reason": "project_unreachable: git.example.dev does not answer from mac"},
                {"place": "lab", "os": "linux", "tags": ["gpu"], "clonable": true}]},
            {"id": "chats", "name": "Chats", "chats": true, "agents": 1,
             "places": [{"place": "host", "os": "linux"}]}
        ]}))),
        "project_set" => Some(Ok(json!({}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app
        .create_group("git:https://git.example.dev/o/api", "old-api")
        .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"p","action":"projects"}),
    );
    let reply = next_of(&mut socket, "agents_result");
    let listed: wire::ProjectChoices = serde_json::from_value(reply["value"].clone()).unwrap();
    let api = &listed.projects[0];
    assert_eq!((api.name.as_str(), api.color, api.agents), ("api", 4, 2));
    let places: Vec<&str> = api
        .places
        .iter()
        .map(|place| place.place.as_str())
        .collect();
    assert_eq!(places, ["lab", "host", "mac"]);
    assert!(api.places[0].clonable && api.places[0].tags == ["gpu"]);
    assert_eq!(api.places[1].checkout.as_deref(), Some("/p/api"));
    assert_eq!(
        api.places[2].refused,
        Some(wire::ProjectRefusal::ProjectUnreachable)
    );
    assert_eq!(
        api.places[2].reason.as_deref(),
        Some("git.example.dev does not answer from mac")
    );
    assert_eq!(api.checkouts[1].name, "api-fix");
    assert!(api.checkouts[1].gone && !api.checkouts[0].gone);
    assert!(listed.projects[1].chats);
    let named = fixture
        .hub
        .lock()
        .wire_group(&group, "git:https://git.example.dev/o/api");
    assert_eq!(named.name, "api");
    assert_eq!(
        named.project_id.as_deref(),
        Some("git:https://git.example.dev/o/api")
    );
    // The owner sets a record's fields; a colour past the 12 is refused.
    write(
        &mut socket,
        json!({"type":"agents","request":"s","action":"project_set","args":{
            "id": "git:https://git.example.dev/o/api", "name": "service",
            "default_place": "host", "color": 3, "folder": "/x"}}),
    );
    assert_eq!(next_of(&mut socket, "agents_result")["ok"], true);
    write(
        &mut socket,
        json!({"type":"agents","request":"b","action":"project_set","args":{
            "id": "chats", "color": 12}}),
    );
    assert_eq!(next_of(&mut socket, "error")["id"], "b");
    let calls = calls.lock().unwrap();
    let set = calls
        .iter()
        .find(|(method, _)| method == "project_set")
        .unwrap();
    assert_eq!(
        set.1,
        json!({"id": "git:https://git.example.dev/o/api", "name": "service",
               "default_place": "host", "color": 3})
    );
}

#[test]
fn restart_reaches_the_worker_and_a_busy_refusal_reads_in_words() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = Arc::new(Mutex::new(Vec::<Value>::new()));
    let recorded = calls.clone();
    serve_control(socket_path.clone(), move |connection, method, params| {
        let id = |name: &str| format!("agent-{connection}-{name}");
        let agent = |name: &str, state: &str| {
            json!({"id": id(name), "conversation_key": format!("conv-{name}"),
                   "process_key": format!("process-{name}"), "state": state})
        };
        match method {
            "list_agents" => Some(Ok(json!({"agents": [
                agent("idle", "idle"), agent("working", "running"),
            ]}))),
            "restart_agent" => {
                recorded.lock().unwrap().push(params.clone());
                if params["id"] == id("working") && params["force"] != true {
                    Some(Ok(
                        json!({"id": params["id"], "restarted": false, "rejected": true,
                        "reason": "busy: It is in a turn; nothing was restarted."}),
                    ))
                } else {
                    Some(Ok(
                        json!({"id": params["id"], "restarted": true, "resending": 1,
                        "continues": "Its turn may go on."}),
                    ))
                }
            }
            _ => Some(Err("unexpected".into())),
        }
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let mut chats = std::collections::HashMap::new();
    let mut bound = Vec::new();
    for name in ["idle", "working"] {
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
    let mut act = |request: &str, args: Value| {
        write(
            &mut socket,
            json!({"type":"agents","request":request,"action":"restart","args":args}),
        );
        loop {
            let reply = next(&mut socket);
            if reply["type"] == "agents_result" {
                assert_eq!(reply["request"], request);
                return reply;
            }
        }
    };
    let restarted = act("1", json!({"topic": chats["idle"]}));
    assert_eq!(restarted["ok"], true, "{restarted}");
    assert_eq!(
        restarted["value"],
        json!({"resending": 1, "continues": "Its turn may go on."})
    );
    let busy = act("2", json!({"topic": chats["working"]}));
    assert_eq!(busy["ok"], false);
    assert_eq!(busy["uncertain"], false, "{busy}");
    assert!(
        busy["message"].as_str().unwrap().starts_with("busy: "),
        "{busy}"
    );
    let forced = act("3", json!({"topic": chats["working"], "force": true}));
    assert_eq!(forced["ok"], true, "{forced}");
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0]["force"], false);
    assert!(calls[0].get("headless").is_none());
    assert_eq!(calls[2]["force"], true);
    assert!(calls[2].get("headless").is_none());
}

#[test]
fn restart_passes_what_it_changes_to_the_worker_and_omits_it_when_missing() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = Arc::new(Mutex::new(Vec::<Value>::new()));
    let recorded = calls.clone();
    serve_control(socket_path.clone(), move |connection, method, params| {
        let id = format!("agent-{connection}-idle");
        match method {
            "list_agents" => Some(Ok(json!({"agents": [{
                "id": id,
                "conversation_key": "conv-idle",
                "process_key": "process-idle",
                "state": "idle",
            }]}))),
            "restart_agent" => {
                recorded.lock().unwrap().push(params.clone());
                Some(Ok(
                    json!({"id": params["id"], "restarted": true, "resending": 0}),
                ))
            }
            _ => Some(Err("unexpected".into())),
        }
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let thread = app
        .create("▶ vendetta / idle", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({ "topics": [{"conversation_key": "conv-idle", "destination": {"channel": "app", "thread": thread}}] }).to_string(),
    )
    .unwrap();
    let (mut socket, _, snapshot) = pair(&fixture);
    assert_eq!(snapshot["features"]["restart_headless"], true);
    assert_eq!(snapshot["features"]["restart_login"], true);
    let mut act = |request: &str, args: Value| {
        write(
            &mut socket,
            json!({"type": "agents", "request": request, "action": "restart", "args": args}),
        );
        loop {
            let reply = next(&mut socket);
            if reply["type"] == "agents_result" {
                assert_eq!(reply["request"], request);
                return reply;
            }
        }
    };
    assert_eq!(act("1", json!({"topic": thread}))["ok"], true);
    assert_eq!(
        act("2", json!({"topic": thread, "headless": true}))["ok"],
        true
    );
    assert_eq!(
        act(
            "3",
            json!({"topic": thread, "force": true, "headless": false})
        )["ok"],
        true
    );
    let login = json!({"provider": "claude", "source": "coordinator"});
    assert_eq!(
        act("4", json!({"topic": thread, "login": login}))["ok"],
        true
    );
    write(
        &mut socket,
        json!({"type": "agents", "request": "5", "action": "restart", "args": {"topic": thread, "login": {"provider": "x"}}}),
    );
    next_of(&mut socket, "error");
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 4);
    assert!(calls[0].get("headless").is_none() && calls[0].get("login").is_none());
    assert_eq!(calls[3]["login"], login);
    assert_eq!(calls[1]["headless"], true);
    assert_eq!(calls[1]["force"], false);
    assert_eq!(calls[2]["headless"], false);
    assert_eq!(calls[2]["force"], true);
}

#[test]
fn restart_translates_older_worker_and_answered_refusals_without_marking_uncertain() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let step_for_server = step.clone();
    serve_control(socket_path.clone(), move |connection, method, _params| {
        let id = format!("agent-{connection}-idle");
        match method {
            "list_agents" => Some(Ok(json!({"agents": [{
                "id": id,
                "conversation_key": "conv-idle",
                "process_key": "process-idle",
                "state": "idle",
            }]}))),
            "restart_agent" => {
                let n = step_for_server.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if n == 0 {
                    Some(Err(
                        "unknown field `headless`, expected `id` or `force`".into()
                    ))
                } else {
                    Some(Err(if n == 1 {
                        "unknown field `login`, expected `id` or `force`".into()
                    } else {
                        "sandbox_unsupported: Sandboxes cannot run headless".into()
                    }))
                }
            }
            _ => Some(Err("unexpected".into())),
        }
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let thread = app
        .create("▶ vendetta / idle", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({ "topics": [{"conversation_key": "conv-idle", "destination": {"channel": "app", "thread": thread}}] }).to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    let mut act = |request: &str, args: Value| {
        write(
            &mut socket,
            json!({"type": "agents", "request": request, "action": "restart", "args": args}),
        );
        loop {
            let reply = next(&mut socket);
            if reply["type"] == "agents_result" {
                assert_eq!(reply["request"], request);
                return reply;
            }
        }
    };
    for (request, args) in [
        ("1", json!({"topic": thread, "headless": true})),
        (
            "2",
            json!({"topic": thread, "login": {"provider": "claude"}}),
        ),
    ] {
        let older = act(request, args);
        assert_eq!(older["ok"], false, "{older}");
        assert_eq!(older["uncertain"], false, "{older}");
        assert!(
            older["message"]
                .as_str()
                .unwrap()
                .contains("older Vendetta"),
            "{older}"
        );
    }
    let sandbox = act("3", json!({"topic": thread, "headless": true}));
    assert_eq!(sandbox["ok"], false, "{sandbox}");
    assert_eq!(sandbox["uncertain"], false, "{sandbox}");
    assert!(
        sandbox["message"]
            .as_str()
            .unwrap()
            .contains("Sandboxes cannot run headless"),
        "{sandbox}"
    );
}

#[test]
fn live_headless_keeps_headless_agents_in_unknown_state() {
    let listed = json!({"agents": [
        {
            "id": "a1",
            "provider": "claude",
            "pid": 42,
            "conversation_key": "conv-unknown",
            "process_key": "proc-1",
            "state": "unknown",
            "headless": true,
        },
        {
            "id": "a2",
            "provider": "claude",
            "pid": 43,
            "conversation_key": "conv-regular",
            "process_key": "proc-2",
            "state": "unknown",
            "headless": false,
        },
    ]});
    assert!(watchers::live_states(&listed).is_empty());
    let headless = watchers::live_headless(&listed);
    assert!(headless.contains("conv-unknown"));
    assert!(!headless.contains("conv-regular"));
}

#[test]
fn apps_offer_force_stop_when_the_worker_does() {
    assert_eq!(
        wire::FORCE_STOP_AFTER_MS,
        vendetta_protocol::FORCE_STOP_AFTER_MS
    );
}

#[test]
fn changes_sent_again_after_a_dropped_link_run_once_and_reads_run_again() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, _| match method {
        "create_schedule" => Some(Ok(json!({"id":"s-1"}))),
        _ => Some(Ok(json!({"ok":true}))),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, token, snapshot) = pair(&fixture);
    let device = snapshot["device"].as_str().unwrap().to_owned();
    let frames = [
        json!({"type":"schedule","request":"s","action":"create",
            "args":{"name":"nightly","cron":"0 3 * * *","prompt":"run"}}),
        json!({"type":"agents","request":"r","action":"resume","args":{"id":"history-1"}}),
        json!({"type":"agents","request":"p","action":"projects"}),
    ];
    let answer = |socket: &mut Client, frame: &Value| {
        write(socket, frame.clone());
        let kind = format!("{}_result", frame["type"].as_str().unwrap());
        next_of(socket, &kind)
    };
    let first: Vec<Value> = frames
        .iter()
        .map(|frame| answer(&mut socket, frame))
        .collect();
    // The link dropped before the replies; the device sends each again.
    drop(socket);
    let mut socket = connect(&fixture);
    write(&mut socket, json!({"type":"hello","token":token}));
    for (frame, first) in frames.iter().zip(&first) {
        assert_eq!(&answer(&mut socket, frame), first, "{frame}");
    }
    let methods: Vec<String> = calls
        .lock()
        .unwrap()
        .iter()
        .map(|(method, _)| method.clone())
        .collect();
    assert_eq!(
        methods,
        [
            "create_schedule",
            "resume_agent",
            "list_projects",
            "list_projects"
        ],
        "changes once, reads again"
    );
    // A refusal ran nothing: it is not kept, and may go again.
    write(
        &mut socket,
        json!({"type":"agents","request":"u","action":"rename","args":{"topic":"t-unknown","name":"x"}}),
    );
    assert_eq!(next_of(&mut socket, "error")["id"], "u");
    assert_eq!(fixture.hub.lock().command(&device, "u"), None);
}

#[test]
fn listed_agents_give_their_chats_state_and_unknown_ones_none() {
    let agent = |key: &str, state: &str, question: bool| {
        json!({"id":key,"provider":"omp","conversation_key":key,"process_key":key,
            "session_id":"s","project":"p","title":"T","state":state,"question_pending":question,
            "turn_started_ms": (state == "running").then_some(1_000)})
    };
    let states = watchers::live_states(&json!({"agents": [
        agent("running", "running", false),
        agent("idle", "idle", false),
        agent("asking", "running", true),
        agent("approval", "approval", false),
        agent("unknown", "unknown", false),
        {"conversation_key": "malformed"},
    ]}));
    use crate::app::TopicState;
    assert_eq!(
        states.get("running").map(|live| live.state),
        Some(TopicState::Running)
    );
    assert_eq!(
        states.get("idle").map(|live| live.state),
        Some(TopicState::Idle)
    );
    assert_eq!(
        states.get("asking").map(|live| live.state),
        Some(TopicState::Question)
    );
    assert_eq!(
        states.get("approval").map(|live| live.state),
        Some(TopicState::Approval)
    );
    assert_eq!(states.get("unknown").map(|live| live.state), None);
    assert_eq!(states["running"].turn_started_ms, Some(1_000));
    assert_eq!(states.len(), 4);
}

#[test]
fn pin_names_a_chats_conversation_or_a_project_to_the_worker() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| match method {
        "set_pin" if params.get("agent").is_some() => Some(Ok(
            json!({"agents": [params["agent"], "conv-elsewhere"], "projects": []}),
        )),
        "set_pin" if params["project"] == "garbled" => Some(Ok(json!("garbled"))),
        "set_pin" => Some(Ok(json!({"agents": [], "projects": [params["project"]]}))),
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
    fixture.hub.lock().set_chats(vec![crate::app::BoundChat {
        topic: thread.clone(),
        conversation_key: "conv-omp".into(),
        ..Default::default()
    }]);
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"p","action":"pin","args":{"topic":thread,"pinned":true}}),
    );
    // Every device hears the pins, the conversation as its chat.
    let event = next_of(&mut socket, "pinned");
    assert_eq!(event["agents"], json!([thread]), "{event}");
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["value"], json!({"agents": [thread], "projects": []}));
    write(
        &mut socket,
        json!({"type":"projects","request":"q","action":"pin","args":{"project":"web","pinned":true,"before":"ios"}}),
    );
    let reply = next_of(&mut socket, "projects_result");
    assert_eq!(
        reply["value"],
        json!({"agents": [], "projects": ["web"]}),
        "{reply}"
    );
    // A worker reply it cannot read is the request's error, never "nothing
    // pinned" on every device.
    write(
        &mut socket,
        json!({"type":"projects","request":"g","action":"pin","args":{"project":"garbled","pinned":true}}),
    );
    let reply = next_of(&mut socket, "projects_result");
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(fixture.hub.lock().topic_pins().projects, ["web"]);
    // A chat with no conversation behind it is refused before the worker.
    write(
        &mut socket,
        json!({"type":"agents","request":"n","action":"pin","args":{"topic":"t999","pinned":true}}),
    );
    assert_eq!(next_of(&mut socket, "error")["id"], "n");
    let calls = calls.lock().unwrap();
    assert_eq!(
        *calls,
        [
            (
                "set_pin".to_owned(),
                json!({"agent": "conv-omp", "pinned": true})
            ),
            (
                "set_pin".to_owned(),
                json!({"project": "web", "pinned": true, "before": "ios"})
            ),
            (
                "set_pin".to_owned(),
                json!({"project": "garbled", "pinned": true, "before": null})
            ),
        ]
    );
}

/// A reorder and a pin move the list on every device; the connection that
/// asked gets the moved list before the reply, so its own move never jumps back.
#[test]
fn the_moved_list_comes_before_the_reorder_and_pin_replies() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let _calls = fake_control(socket_path.clone(), |method, params| match method {
        "set_agent_order" => Some(Ok(json!({"order": params["agents"]}))),
        "set_pin" => Some(Ok(json!({"agents": [params["agent"]], "projects": []}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let first = app.create("✓ omp / First", None).unwrap().thread.unwrap();
    let second = app.create("✓ omp / Second", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[
            {"conversation_key":"conv-first","destination":{"channel":"app","thread":first}},
            {"conversation_key":"conv-second","destination":{"channel":"app","thread":second}},
        ]})
        .to_string(),
    )
    .unwrap();
    fixture.hub.lock().set_chats(vec![
        crate::app::BoundChat {
            topic: first.clone(),
            conversation_key: "conv-first".into(),
            ..Default::default()
        },
        crate::app::BoundChat {
            topic: second.clone(),
            conversation_key: "conv-second".into(),
            ..Default::default()
        },
    ]);
    let (mut socket, _, snapshot) = pair(&fixture);
    // Frames up to `reply`'s, and the last list among them.
    let until_reply = |socket: &mut Client, reply: &str| -> (Option<Value>, Value) {
        let mut list = None;
        for _ in 0..50 {
            let frame = next(socket);
            if frame["type"] == "list" {
                list = Some(frame);
            } else if frame["type"] == reply {
                return (list, frame);
            } else {
                assert_ne!(frame["type"], "error", "{frame}");
            }
        }
        panic!("no {reply}");
    };
    let order = |list: &Value| -> Vec<String> {
        list["sections"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|s| s["rows"].as_array().unwrap().clone())
            .map(|row| row["topic"].as_str().unwrap().to_owned())
            .collect()
    };
    // Each reorder moves them from where the snapshot shows them.
    let shown = order(&snapshot["list"]);
    let (top, next_one) = (&shown[0], &shown[1]);
    for (request, topics) in [("r1", [next_one, top]), ("r2", [top, next_one])] {
        write(
            &mut socket,
            json!({"type":"agents","request":request,"action":"reorder","args":{"topics":topics}}),
        );
        let (list, reply) = until_reply(&mut socket, "agents_result");
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["value"], json!({}));
        let list = list.expect("the moved list before the reply");
        assert_eq!(order(&list), [topics[0].as_str(), topics[1].as_str()]);
    }
    write(
        &mut socket,
        json!({"type":"agents","request":"p","action":"pin","args":{"topic":first,"pinned":true}}),
    );
    let (list, reply) = until_reply(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    let list = list.expect("the moved list before the reply");
    assert_eq!(list["sections"][1]["rows"][0]["band"], "pinned");
    assert_eq!(order(&list)[0], first);
}

#[test]
fn a_model_change_under_way_holds_no_other_call() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let (answer, held) = std::sync::mpsc::channel::<()>();
    let (asked, changing) = std::sync::mpsc::channel();
    let (held, asked) = (Mutex::new(held), Mutex::new(asked));
    serve_control(
        socket_path.clone(),
        move |connection, method, params| match method {
            "agent_info" => Some(Ok(json!({
                "provider": "agy", "supported": true,
                "model": {"id": "gemini-4", "name": "Gemini 4", "effort": "high"}
            }))),
            "list_agents" => Some(Ok(json!({
                "agents": [{
                    "id": format!("a-{connection}"),
                    "provider": "agy",
                    "conversation_key": "conv-agy",
                    "process_key": "conv-agy",
                    "state": "running",
                }]
            }))),
            "interrupt_agent" => Some(Ok(json!({
                "id": params["id"],
                "interrupt_sent": true,
            }))),
            "set_agent_choice" if params["model"] == "slow" => {
                asked.lock().unwrap().send(()).unwrap();
                let _ = held.lock().unwrap().recv();
                Some(Ok(json!({
                    "id": "a1", "changed": false, "switching": true,
                    "queued": false, "model": "slow", "effort": null, "saved": false
                })))
            }
            "set_agent_choice" => Some(Ok(json!({
                "id": "a1", "changed": true,
                "queued": false, "model": "gemini-4", "effort": "medium", "saved": true
            }))),
            _ => Some(Err("unexpected".into())),
        },
    );
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let topic = app.create("✓ project / Agy", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[{"conversation_key":"conv-agy","destination":{"channel":"app","thread":topic}}]}).to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c1","action":"set_choice","args":{"topic":topic,"effort":"medium"}}),
    );
    let choice_reply = next_of(&mut socket, "agents_result");
    assert_eq!(choice_reply["ok"], true, "{choice_reply}");
    assert!(choice_reply["value"].get("switching").is_none());
    // One the agent has not finished is its own answer, no failure.
    write(
        &mut socket,
        json!({"type":"agents","request":"c2","action":"set_choice","args":{"topic":topic,"model":"slow"}}),
    );
    changing.recv().unwrap();
    write(
        &mut socket,
        json!({"type":"agents","request":"int1","action":"interrupt","args":{"topic":topic}}),
    );
    let interrupt_reply = next_of(&mut socket, "agents_result");
    assert_eq!(interrupt_reply["ok"], true, "{interrupt_reply}");
    write(
        &mut socket,
        json!({"type":"agents","request":"i1","action":"info","args":{"topic":topic}}),
    );
    let info_reply = next_of(&mut socket, "agents_result");
    assert_eq!(info_reply["ok"], true, "{info_reply}");

    answer.send(()).unwrap();
    let slow_reply = next_of(&mut socket, "agents_result");
    assert_eq!(slow_reply["request"], "c2", "{slow_reply}");
    assert_eq!(slow_reply["ok"], true, "{slow_reply}");
    assert_eq!(slow_reply["value"]["switching"], true, "{slow_reply}");
}

/// A tool call is read on a connection of its own: the worker answers a
/// connection's calls in turn, so a read of a long transcript never holds up
/// the shared connection's other requests.
#[test]
fn a_tool_call_is_read_on_its_own_connection() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let seen = Arc::new(Mutex::new(Vec::<(u64, String)>::new()));
    let recorded = seen.clone();
    serve_control(socket_path.clone(), move |connection, method, params| {
        recorded
            .lock()
            .unwrap()
            .push((connection, method.to_owned()));
        match method {
            "read_agent_tool" => Some(Ok(json!({"detail": {"key": params["key"], "name": "Bash",
                "status": "ok", "input": [{"label": "command", "text": "ls", "style": "code"}],
                "output": "files"}}))),
            "mute_agents" => Some(Ok(
                json!({"agents":params["agents"],"muted":params["muted"]}),
            )),
            _ => None,
        }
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
    assert_eq!(next_of(&mut socket, "agents_result")["ok"], true);
    write(
        &mut socket,
        json!({"type":"tool_detail","request":"d","topic":thread,"key":"kaaaaaaaaaaaa"}),
    );
    let result = next_of(&mut socket, "tool_detail_result");
    assert_eq!(result["detail"]["output"], "files", "{result}");
    let seen = seen.lock().unwrap();
    let on = |wanted: &str| {
        seen.iter()
            .find(|(_, method)| method == wanted)
            .map(|(connection, _)| *connection)
            .unwrap()
    };
    assert_ne!(on("read_agent_tool"), on("mute_agents"), "{seen:?}");
}

/// `agent_jobs` reads the list, and the job it names, where the agent runs; a worker of a release
/// without it can't tell, and one that fails refuses in its words.
#[test]
fn background_jobs_are_read_from_the_agents_worker() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let answers = Arc::new(Mutex::new(Vec::<Value>::new()));
    let asked = answers.clone();
    serve_control(socket_path.clone(), move |_, method, params| {
        if method != "read_agent_jobs" {
            return None;
        }
        let mut asked = asked.lock().unwrap();
        asked.push(params.clone());
        Some(match asked.len() {
            1 => Ok(json!({"jobs": [{"id": "b1", "kind": "server"}], "untold": false})),
            2 => Ok(
                json!({"jobs": [{"id": "b1", "kind": "server"}], "untold": false,
                "open": {"id": "b1", "command": "serve", "command_truncated": false,
                    "output": "listening", "output_truncated": true}}),
            ),
            3 => Err("Unknown tool: read_agent_jobs".into()),
            _ => Err("The agent didn't answer".into()),
        })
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
    let mut ask = |job: Option<&str>| {
        let mut frame = json!({"type":"agent_jobs","request":"j","topic":thread});
        if let Some(job) = job {
            frame["job"] = json!(job);
        }
        write(&mut socket, frame);
        std::iter::repeat_with(|| next(&mut socket))
            .take(50)
            .find(|frame| frame["type"] == "agent_jobs_result" || frame["type"] == "error")
            .unwrap()
    };
    let listed = ask(None);
    assert_eq!(listed["jobs"]["jobs"][0]["kind"], "server", "{listed}");
    assert_eq!(listed["request"], "j");
    let opened = ask(Some("b1"));
    assert_eq!(opened["jobs"]["open"]["output"], "listening", "{opened}");
    assert_eq!(
        *answers.lock().unwrap(),
        [
            json!({"conversation_key": "conv-omp"}),
            json!({"conversation_key": "conv-omp", "job": "b1"})
        ]
    );
    let older = ask(None);
    assert_eq!(
        older["jobs"],
        json!({"jobs": [], "untold": true}),
        "{older}"
    );
    let failed = ask(None);
    assert_eq!(failed["type"], "error", "{failed}");
    assert_eq!(failed["request"], "agent_jobs", "{failed}");
}

/// `agents move` forwards to `move_agent`, checks status without `to`, and
/// turns every worker refusal into its wire `reason` and sentence.
#[test]
fn move_agent_forwards_moves_and_every_refusal() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| {
        if method != "move_agent" {
            return None;
        }
        match params["to"].as_str() {
            Some("runs") => Some(Err(
                "chat_runs: Its agent runs on desk: close it there first".into(),
            )),
            Some("lacks") => Some(Err("copy_lacks: The copy of this chat lacks 1 file".into())),
            Some("unclear") => Some(Err(
                "copy_unclear: Whether the copy of this chat is whole can't be told".into(),
            )),
            Some("project") => Some(Err(
                "project_unknown: Which project this chat is of can't be told: name it".into(),
            )),
            Some("nocheckout") => Some(Err(
                "project_no_checkout: shop has no checkout to run in".into()
            )),
            Some("moved") => Some(Err(
                "chat_moved: The chat is not moving to this computer".into()
            )),
            Some("declared") => Some(Err(
                "declared: its project's vendetta.toml says where it runs".into(),
            )),
            Some("owner") => Some(Err(
                "owner_only: The owner keeps this chat, so only they move it".into(),
            )),
            Some("away") => Some(Err("worker_unreachable: no computer is named away".into())),
            Some("cut") => Some(Err(
                "worker_uncertain: The link to mini ended; it may have run".into(),
            )),
            Some("unsup") => Some(Err(
                "unsupported: a foo chat can't go on on another computer yet".into(),
            )),
            Some("mini") => Some(Ok(json!({
                "agent": params["agent"], "computer": "mini", "state": "moving"
            }))),
            Some("wait") => Some(Ok(json!({
                "agent": params["agent"], "computer": "wait", "state": "waiting", "waiting": "turn"
            }))),
            Some("desk") => Some(Ok(json!({
                "agent": params["agent"], "computer": "desk", "state": "settled"
            }))),
            None => Some(Ok(json!({
                "agent": params["agent"], "computer": "mini", "state": "moving", "trouble": "mini is away"
            }))),
            _ => None,
        }
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let thread = app
        .create("✓ claude / Worker", None)
        .unwrap()
        .thread
        .unwrap();
    let shared_thread = app
        .create("✓ claude / Shared", None)
        .unwrap()
        .thread
        .unwrap();
    let shared_key = vendetta_protocol::peer_key(
        "ana",
        &vendetta_protocol::serialized_key("conversation", &["claude", "s2"]),
    )
    .unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[
            {"conversation_key":"worker:w1:claude:s1","destination":{"channel":"app","thread":thread}},
            {"conversation_key":shared_key,"destination":{"channel":"app","thread":shared_thread}}
        ]})
        .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);

    // Every worker refusal reaches the client with its reason code and sentence.
    for (to, reason, sentence) in [
        (
            "runs",
            "chat_runs",
            "Its agent runs on desk: close it there first",
        ),
        ("lacks", "copy_lacks", "The copy of this chat lacks 1 file"),
        (
            "unclear",
            "copy_unclear",
            "Whether the copy of this chat is whole can't be told",
        ),
        (
            "project",
            "project_unknown",
            "Which project this chat is of can't be told: name it",
        ),
        (
            "nocheckout",
            "project_no_checkout",
            "shop has no checkout to run in",
        ),
        (
            "moved",
            "chat_moved",
            "The chat is not moving to this computer",
        ),
        (
            "declared",
            "declared",
            "its project's vendetta.toml says where it runs",
        ),
        (
            "owner",
            "owner_only",
            "The owner keeps this chat, so only they move it",
        ),
        ("away", "worker_unreachable", "no computer is named away"),
        (
            "unsup",
            "unsupported",
            "a foo chat can't go on on another computer yet",
        ),
    ] {
        write(
            &mut socket,
            json!({"type":"agents","request":format!("ref-{to}"),"action":"move","args":{"topic":thread,"to":to}}),
        );
        let reply = next_of(&mut socket, "agents_result");
        assert_eq!(reply["ok"], false, "{to}: {reply}");
        assert_eq!(reply["reason"], reason, "{to}: {reply}");
        assert_eq!(reply["message"], sentence, "{to}: {reply}");
    }

    // A link that ended meanwhile is no refusal: the move may have begun.
    write(
        &mut socket,
        json!({"type":"agents","request":"cut","action":"move","args":{"topic":thread,"to":"cut"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["uncertain"], true, "{reply}");
    assert_eq!(reply["message"], "The link to mini ended; it may have run");

    // Another person's chat is refused before reaching the worker.
    write(
        &mut socket,
        json!({"type":"agents","request":"shared","action":"move","args":{"topic":shared_thread,"to":"mini"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["reason"], "sharer_only", "{reply}");

    // Moving with knowing, project, and stop forwards them, waiting returns state/waiting,
    // polling without `to` reads trouble, then moving back settles.
    write(
        &mut socket,
        json!({"type":"agents","request":"wait","action":"move","args":{"topic":thread,"to":"wait"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["value"]["state"], "waiting");
    assert_eq!(reply["value"]["waiting"], "turn");

    write(
        &mut socket,
        json!({"type":"agents","request":"go","action":"move","args":{"topic":thread,"to":"mini","knowing":"copy_lacks","project":"p1","stop":"now"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["value"]["computer"], "mini");
    assert_eq!(reply["value"]["state"], "moving");

    write(
        &mut socket,
        json!({"type":"agents","request":"poll","action":"move","args":{"topic":thread}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["value"]["trouble"], "mini is away");

    write(
        &mut socket,
        json!({"type":"agents","request":"stay","action":"move","args":{"topic":thread,"to":"desk","only_moving":true}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["value"]["state"], "settled");

    let recorded = calls.lock().unwrap();
    let go = recorded
        .iter()
        .find(|(m, p)| m == "move_agent" && p["to"] == "mini")
        .unwrap();
    assert_eq!(
        go.1,
        json!({"agent":"worker:w1:claude:s1","to":"mini","knowing":"copy_lacks","project":"p1","stop":"now"})
    );
    let stay = recorded
        .iter()
        .find(|(m, p)| m == "move_agent" && p["to"] == "desk")
        .unwrap();
    assert_eq!(
        stay.1,
        json!({"agent":"worker:w1:claude:s1","to":"desk","only_moving":true})
    );
}

/// The worker of the chat's agent has the queue; an edit sent again after a dropped link runs once.
#[test]
fn a_queue_edit_goes_to_the_worker_once_and_a_refusal_says_why() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| match method {
        "list_agents" => Some(Ok(json!({"agents": [
            {"id": "a", "conversation_key": "conv", "process_key": "p", "state": "running"},
        ]}))),
        "send_message" if params["text"] == "full" => Some(Err("The queue is full".into())),
        "send_message" => Some(Ok(json!({"id": "a", "submitted": true}))),
        "queue_prompt" => Some(Ok(json!({"prompt": params["prompt"], "edited": true}))),
        "cancel_prompt" => Some(Ok(json!({"prompt": params["prompt"], "cancelled": false}))),
        _ => Some(Err("unexpected".into())),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let mut chat = |name: &str| app.create(name, Some(&group)).unwrap().thread.unwrap();
    let topic = chat("▶ vendetta / tests");
    let starting = chat("▶ vendetta / new");
    let bound = json!([{"conversation_key": "conv",
                        "destination": {"channel": "app", "thread": topic}}]);
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics": bound}).to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    let mut act = |request: &str, topic: &str, more: Value, kind: &str| {
        let mut frame = json!({"type": "queue", "request": request, "topic": topic});
        let fields = more.as_object().unwrap().clone();
        frame.as_object_mut().unwrap().extend(fields);
        write(&mut socket, frame);
        next_of(&mut socket, kind)
    };
    let add = |text: &str| json!({"action": "add", "text": text});
    let added = act("1", &topic, add("next"), "queue_result");
    assert_eq!(act("1", &topic, add("next"), "queue_result"), added);
    let id = added["id"].as_str().unwrap();
    let to = json!({"action": "move", "id": id, "index": 2});
    assert_eq!(act("2", &topic, to, "queue_result")["ok"], true);
    let gone = act("3", &topic, json!({"action": "remove", "id": id}), "error");
    assert!(gone["message"].as_str().unwrap().contains("already sent"));
    assert_eq!(act("4", &topic, add("full"), "error")["id"], "4");
    let early = act("5", &starting, add("early"), "error");
    assert!(early["message"].as_str().unwrap().contains("starting"));
    let calls = calls.lock().unwrap();
    let calls = calls.iter().filter(|(method, _)| method != "list_agents");
    let calls: Vec<_> = calls
        .map(|(method, args)| (method.as_str(), args))
        .collect();
    let sent = json!({"id": "a", "text": "next", "request": id, "after_turn": true});
    assert_eq!(calls[0], ("send_message", &sent));
    let moved = json!({"prompt": id, "action": "move", "to": 2});
    assert_eq!(calls[1], ("queue_prompt", &moved));
    let methods: Vec<_> = calls.iter().map(|(method, _)| *method).collect();
    let once = [
        "send_message",
        "queue_prompt",
        "cancel_prompt",
        "send_message",
    ];
    assert_eq!(methods, once);
}
