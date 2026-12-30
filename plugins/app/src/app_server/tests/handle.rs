//! Requests: uploads, chat pictures, refusals, and calls waiting their turn.
use super::*;

#[test]
fn uploads_round_trip_and_invalid_media_is_rejected() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let topic = app
        .create("✓ vendetta / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"send","client_id":"bad","topic":topic,
               "attachments":[{"kind":"photo","mime":"image/heic","data":STANDARD.encode(b"nope")}]}),
    );
    assert_eq!(next_of(&mut socket, "send_failed")["client_id"], "bad");
    write(
        &mut socket,
        json!({"type":"send","client_id":"doc","topic":topic,"text":"notes",
               "attachments":[{"kind":"document","mime":"text/plain","file_name":"n.txt",
                               "data":STANDARD.encode(b"file body")}]}),
    );
    next_of(&mut socket, "sent");
    let message = next_of(&mut socket, "message")["message"].clone();
    let blob = message["blobs"][0]["id"].as_str().unwrap();
    write(&mut socket, json!({"type":"fetch","blob":blob}));
    let fetched = next_of(&mut socket, "blob");
    assert_eq!(
        STANDARD.decode(fetched["data"].as_str().unwrap()).unwrap(),
        b"file body"
    );
}

#[test]
fn a_voice_note_is_as_long_as_the_server_measures_it() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let topic = app
        .create("✓ vendetta / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, _, snapshot) = pair(&fixture);
    assert_eq!(snapshot["features"]["voice_max_seconds"], 900);
    assert!(snapshot["features"].get("master_project").is_none());
    // Three seconds of 8 kHz WAV, declared as far longer.
    let samples = 8_000 * 3;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 2u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend_from_slice(&8_000u32.to_le_bytes());
    wav.extend_from_slice(&16_000u32.to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend_from_slice(&(samples * 2).to_le_bytes());
    wav.resize(wav.len() + samples as usize * 2, 0);
    write(
        &mut socket,
        json!({"type":"send","client_id":"v","topic":topic,
               "attachments":[{"kind":"voice","mime":"audio/wav","duration":999,
                               "data":STANDARD.encode(&wav)}]}),
    );
    next_of(&mut socket, "sent");
    let message = next_of(&mut socket, "message")["message"].clone();
    assert_eq!(message["blobs"][0]["duration"], 3);
}

#[test]
fn chat_pictures_are_set_shown_to_every_device_and_fetched() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let topic = app
        .create("✓ vendetta / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    let (mut other, _, _) = pair(&fixture);
    let avatar = |socket: &mut Client, request: &str, args: Value| {
        write(
            socket,
            json!({"type":"agents","request":request,"action":"avatar","args":args}),
        );
        loop {
            let reply = next(socket);
            if reply["type"] == "agents_result" || reply["type"] == "error" {
                return reply;
            }
        }
    };
    let set = avatar(&mut socket, "e", json!({"topic":topic,"emoji":" 🦀 "}));
    assert_eq!(set["ok"], true, "{set}");
    assert_eq!(set["value"], json!({}));
    let shown = next_of(&mut other, "topic");
    assert_eq!(shown["topic"]["avatar"], json!({"emoji":"🦀"}));

    // A real one-pixel PNG.
    let png = STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=")
        .unwrap();
    let set = avatar(
        &mut socket,
        "i",
        json!({"topic":topic,"image":STANDARD.encode(&png),"mime":"image/png"}),
    );
    assert_eq!(set["ok"], true, "{set}");
    let shown = next_of(&mut other, "topic");
    let id = shown["topic"]["avatar"]["image"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(id.starts_with("avatar-"), "{id}");
    write(&mut other, json!({"type":"fetch","blob":id,"request":"f"}));
    let fetched = next_of(&mut other, "blob");
    assert_eq!(fetched["mime"], "image/png");
    assert_eq!(
        STANDARD.decode(fetched["data"].as_str().unwrap()).unwrap(),
        png
    );
    // A device that connects later sees it in its snapshot.
    let (_late, _, snapshot) = pair(&fixture);
    assert_eq!(snapshot["topics"][0]["avatar"], json!({"image": id}));

    for (request, args) in [
        (
            "both",
            json!({"topic":topic,"emoji":"🦀","image":STANDARD.encode(&png),"mime":"image/png"}),
        ),
        ("spaced", json!({"topic":topic,"emoji":"a b"})),
        (
            "encoding",
            json!({"topic":topic,"image":"%%%","mime":"image/png"}),
        ),
        (
            "type",
            json!({"topic":topic,"image":STANDARD.encode(&png),"mime":"image/jpeg"}),
        ),
        (
            "text",
            json!({"topic":topic,"image":STANDARD.encode(b"plain text"),"mime":"image/png"}),
        ),
        ("root", json!({"emoji":"🦀"})),
        ("unknown", json!({"topic":"t1","emoji":"🦀"})),
    ] {
        let refused = avatar(&mut socket, request, args);
        assert_eq!(refused["type"], "error", "{request}: {refused}");
        assert_eq!(refused["id"], request);
    }
    assert_eq!(
        fixture.hub.lock().topic(&topic).unwrap().avatar,
        Some(wire::Avatar {
            emoji: None,
            image: Some(id.clone()),
            generated: None,
        })
    );

    let removed = avatar(&mut socket, "r", json!({"topic":topic}));
    assert_eq!(removed["ok"], true, "{removed}");
    let shown = next_of(&mut other, "topic");
    assert!(shown["topic"].get("avatar").is_none(), "{shown}");
    write(&mut other, json!({"type":"fetch","blob":id,"request":"g"}));
    assert_eq!(next_of(&mut other, "error")["id"], "g");
}

const DESK: &str = "00112233aabbccdd";
const VM: &str = "8899aabbccddeeff";

#[test]
fn a_coordinator_that_awaits_a_worker_has_not_said_which_are_in_reach() {
    let directory = tempfile::tempdir().unwrap();
    for (awaited, own, settling) in [
        (true, true, true),
        (true, false, false),
        (false, true, false),
    ] {
        let path = directory.path().join(format!("{awaited}-{own}.sock"));
        let _calls = fake_control(path.clone(), move |method, _| {
            (method == "list_workers").then(|| {
                Ok(json!({"workers": [
                    {"id": DESK, "name": "desk", "state": "linked"},
                    {"id": VM, "name": "vm", "state": "unreachable", "awaited": awaited},
                ]}))
            })
        });
        let client = vendetta_protocol_rt::Client::connect(&path, "messaging").unwrap();
        let fleet = crate::app_server::coordinator::fleet(&client, own).unwrap();
        assert_eq!(fleet.settling, settling, "{awaited} {own}");
    }
}

/// The control calls a fixture's app made, in order.
type Calls = Arc<Mutex<Vec<(String, Value)>>>;

/// Worker desk's own app with a chat of worker vm's agent, and that agent's
/// key; `reply` answers as desk does, but for its listing of the workers.
fn on_desk(
    vm: &'static str,
    reply: impl Fn(&str, &Value) -> Option<Result<Value, String>> + Send + Sync + 'static,
) -> (Fixture, tempfile::TempDir, Calls, String, String) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("control.sock");
    let calls = fake_control(path.clone(), move |method, params| match method {
        "list_workers" => Some(Ok(json!({"workers": [
            {"id": DESK, "name": "desk", "state": "linked"},
            {"id": VM, "name": "vm", "state": vm},
        ]}))),
        _ => reply(method, params),
    });
    let fixture = fixture_with(Some(path.to_str().unwrap()));
    let inner = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session-a");
    let key = vendetta_protocol::worker_key(VM, &inner).unwrap();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let topic = app.create("✓ checkout copy", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics": [{"conversation_key": key,
                           "destination": {"channel": "app", "thread": topic}}]})
        .to_string(),
    )
    .unwrap();
    {
        let mut state = fixture.hub.lock();
        state.set_worker_id(Some(DESK.to_owned()));
        state.set_chats(vec![crate::app::BoundChat {
            topic: topic.clone(),
            conversation_key: key.clone(),
            ..Default::default()
        }]);
        assert!(state.elsewhere(&topic));
    }
    (fixture, directory, calls, topic, key)
}

/// A worker's own app takes everything for a chat whose agent another worker
/// runs, as the coordinator's does: the worker it calls passes it on, naming
/// that agent.
#[test]
fn another_workers_chat_takes_input_on_a_worker() {
    let listed = |key: &str| {
        json!({"agents": [{"id": "agent-1", "conversation_key": key, "state": "idle",
                           "process_key": "process-1"}]})
    };
    let agent = Arc::new(Mutex::new(Value::Null));
    let answers = agent.clone();
    let (fixture, _directory, calls, topic, key) = on_desk("linked", move |method, params| {
        Some(Ok(match method {
            "list_agents" => answers.lock().unwrap().clone(),
            "list_history" => json!({"entries": []}),
            "close_agent" => json!({"id": params["id"], "terminated": true}),
            "kill_agent" => json!({"id": params["id"], "killed": true}),
            "restart_agent" => json!({"id": params["id"], "restarted": true, "resending": 0}),
            "interrupt_agent" => json!({"id": params["id"], "interrupt_sent": true}),
            "delete_agent" => json!({"agent": params["agent"], "deleted": true}),
            "rename_agent" | "set_managers" => json!({}),
            _ => return Some(Err("unexpected".into())),
        }))
    });
    *agent.lock().unwrap() = listed(&key);
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"send","client_id":"kept","topic":topic,"text":"hello"}),
    );
    assert_eq!(next_of(&mut socket, "sent")["client_id"], "kept");
    // The endpoint names itself: a client paired here never falls back from it.
    assert_eq!(fixture.hub.lock().snapshot_json()["self_worker"], DESK);

    for (action, more, method, named) in [
        (
            "rename",
            json!({"name": "x"}),
            "rename_agent",
            json!({"conversation_key": key, "name": "x"}),
        ),
        (
            "managers",
            json!({"managers": []}),
            "set_managers",
            json!({"agent": key, "managers": []}),
        ),
        (
            "interrupt",
            json!({}),
            "interrupt_agent",
            json!({"id": "agent-1"}),
        ),
        (
            "restart",
            json!({}),
            "restart_agent",
            json!({"id": "agent-1", "force": false}),
        ),
        (
            "force_stop",
            json!({}),
            "kill_agent",
            json!({"id": "agent-1"}),
        ),
        (
            "stop",
            json!({}),
            "close_agent",
            json!({"id": "agent-1", "guard_state": true}),
        ),
        ("delete", json!({}), "delete_agent", json!({"agent": key})),
    ] {
        let mut args = more;
        args["topic"] = json!(topic);
        write(
            &mut socket,
            json!({"type":"agents","request":action,"action":action,"args":args}),
        );
        let done = next_of(&mut socket, "agents_result");
        assert_eq!(done["request"], action, "{done}");
        assert_eq!(done["ok"], true, "{done}");
        let calls = calls.lock().unwrap();
        let sent: Vec<&Value> = calls
            .iter()
            .filter(|(called, _)| called == method)
            .map(|(_, params)| params)
            .collect();
        assert_eq!(sent, [&named], "{action}");
    }
}

/// A chat whose saved key names no computer, in the coordinator's app: the
/// worker its calls reach has a copy of the conversation, and no button may
/// name it there.
#[test]
fn no_button_of_a_chat_without_a_computer_reaches_a_worker() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("control.sock");
    let key = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session-a");
    let copy = json!({"id": "agent-1", "conversation_key": key.clone(), "state": "idle",
                      "process_key": "process-1"});
    let calls = fake_control(path.clone(), move |method, _| {
        Some(Ok(match method {
            "list_agents" => json!({"agents": [copy]}),
            _ => json!({}),
        }))
    });
    let fixture = fixture_of(Some(path.to_str().unwrap()), IDLE, true);
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let topic = app.create("✓ held", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics": [{"conversation_key": key,
                           "destination": {"channel": "app", "thread": topic}}]})
        .to_string(),
    )
    .unwrap();
    fixture.hub.lock().set_workers(vec![wire::WorkerAddress {
        id: VM.into(),
        name: "vm".into(),
        state: wire::WorkerState::Unreachable,
        needs_update: false,
        no_agents: false,
        url: None,
        os: String::new(),
        icon: None,
        run: None,
    }]);
    let (mut socket, _, _) = pair(&fixture);
    let of_chat = |mut args: Value| {
        args["topic"] = json!(topic);
        args
    };
    let mut asked = vec![
        ("notes", "people", of_chat(json!({}))),
        (
            "notes",
            "add",
            of_chat(json!({"text": "hi", "mentions": []})),
        ),
        (
            "agents",
            "assign",
            json!({"manager": topic, "members": [topic]}),
        ),
        ("agents", "release", json!({"topics": [topic]})),
        ("agents", "reorder", json!({"topics": [topic]})),
        (
            "agents",
            "create",
            json!({"placement": "terminal", "project": "p", "in_team": topic}),
        ),
    ];
    for (action, args) in [
        ("stop", json!({})),
        ("force_stop", json!({})),
        ("interrupt", json!({})),
        ("restart", json!({})),
        ("delete", json!({})),
        ("rename", json!({"name": "x"})),
        ("mute", json!({"muted": true})),
        ("pin", json!({"pinned": true})),
        ("keep", json!({"kept": true})),
        ("ephemeral", json!({"ephemeral": true})),
        ("managers", json!({"managers": []})),
        ("info", json!({})),
        ("commands", json!({})),
        ("set_choice", json!({"model": "m"})),
        ("team_choices", json!({})),
        (
            "set_team_choice",
            json!({"provider": "claude", "model": "m"}),
        ),
        ("set_team_updates", json!({"on": true})),
    ] {
        asked.push(("agents", action, of_chat(args)));
    }
    // As `history` lists one, by its key.
    for (action, args) in [
        ("delete", json!({})),
        ("rename", json!({"name": "x"})),
        ("keep", json!({"kept": true})),
        ("ephemeral", json!({"ephemeral": true})),
    ] {
        let mut args = args;
        args["conversation_key"] = json!(key);
        asked.push(("agents", action, args));
    }
    for (number, (kind, action, args)) in asked.into_iter().enumerate() {
        write(
            &mut socket,
            json!({"type": kind, "request": number.to_string(), "action": action, "args": args}),
        );
        let result = format!("{kind}_result");
        let refused = loop {
            let frame = next(&mut socket);
            if frame["type"] == "error" || frame["type"] == result.as_str() {
                break frame;
            }
        };
        assert_ne!(refused["ok"], true, "{action}: {refused}");
        let said = refused.to_string();
        let sentence = action == "reorder" || said.contains("vm can't be asked");
        assert!(sentence, "{action}: {refused}");
    }
    // Over, its Delete goes to the router, which deletes the chat alone.
    let ended = crate::app::BoundChat {
        topic: topic.clone(),
        conversation_key: key.clone(),
        ended: Some("This conversation can't continue".into()),
        ..Default::default()
    };
    fixture.hub.lock().set_chats(vec![ended]);
    write(
        &mut socket,
        json!({"type": "agents", "request": "over", "action": "delete", "args": {"topic": topic}}),
    );
    let done = next_of(&mut socket, "agents_result");
    assert_eq!(done["ok"], true, "{done}");
    let pressed = fixture.hub.lock().incoming.back().cloned().unwrap();
    assert_eq!(pressed.callback.unwrap().data, crate::DELETE_OVER);
    assert_eq!(pressed.destination.thread, Some(topic));
    let calls = calls.lock().unwrap();
    let named = calls.iter().filter(|(method, params)| {
        params.to_string().contains("session-a") || method == "close_agent"
    });
    assert_eq!(named.collect::<Vec<_>>(), Vec::<&(String, Value)>::new());
}

/// An agent of a worker out of reach runs on: what would stop, interrupt, or
/// restart it says that worker can't be reached, whether the listings lack
/// the agent already or its link ends as the call goes out.
#[test]
fn an_unreachable_workers_agent_is_out_of_reach_never_not_running() {
    let ask = |vm: &'static str, lists: bool, says: &'static str| {
        let agent = Arc::new(Mutex::new(Value::Null));
        let listed = agent.clone();
        let (fixture, _directory, calls, topic, key) = on_desk(vm, move |method, _| match method {
            "list_agents" => Some(Ok(listed.lock().unwrap().clone())),
            "list_history" => Some(Ok(json!({"entries": []}))),
            _ => Some(Err(says.into())),
        });
        let entry = json!({"id": "agent-1", "conversation_key": key, "state": "running",
                           "process_key": "process-1"});
        *agent.lock().unwrap() = json!({"agents": if lists { vec![entry] } else { Vec::new() }});
        let (mut socket, _, _) = pair(&fixture);
        let refused: Vec<Value> = ["stop", "force_stop", "restart", "interrupt"]
            .into_iter()
            .map(|action| {
                write(
                    &mut socket,
                    json!({"type":"agents","request":action,"action":action,"args":{"topic":topic}}),
                );
                let refused = next_of(&mut socket, "agents_result");
                assert_eq!(refused["ok"], false, "{refused}");
                refused
            })
            .collect();
        let sent = calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, _)| !method.starts_with("list_"))
            .count();
        (refused, sent)
    };
    const AWAY: &str = "worker_unreachable: vm is not linked to the coordinator now";
    for (vm, lists, says, calls) in [
        ("unreachable", false, "vm can't be reached. Nothing was ", 0),
        (
            "needs_update",
            false,
            "vm can't be reached. Nothing was ",
            0,
        ),
        (
            "linked",
            true,
            "vm is not linked to the coordinator now. Nothing was ",
            4,
        ),
    ] {
        let (refused, sent) = ask(vm, lists, AWAY);
        assert_eq!(sent, calls);
        for refused in refused {
            assert_eq!(refused["reason"], "worker_unreachable", "{refused}");
            assert_eq!(refused["uncertain"], false, "{refused}");
            let message = refused["message"].as_str().unwrap();
            assert!(message.starts_with(says), "{refused}");
        }
    }
    // Linked, and no such agent there: not running. An outcome not known stays so.
    for refused in ask("linked", false, AWAY).0 {
        let message = refused["message"].as_str().unwrap();
        assert!(message.contains("is not running"), "{refused}");
    }
    for refused in ask(
        "linked",
        true,
        "worker_uncertain: vm's link ended; it may have run",
    )
    .0
    {
        assert_eq!(refused["uncertain"], true, "{refused}");
    }
}

#[test]
fn sandbox_refusals_reach_devices_as_a_reason_and_a_sentence() {
    let (reason, message) = explain(&anyhow::anyhow!(
        "sandbox_stopped: The sandbox groceries is stopped."
    ));
    assert_eq!(json!(reason), "sandbox_stopped");
    assert_eq!(message, "The sandbox groceries is stopped.");
    for (code, reason) in [
        ("sandbox_unreachable", wire::Refusal::Unreachable),
        ("sandbox_unavailable", wire::Refusal::Unavailable),
        ("sandbox_unsupported", wire::Refusal::Unsupported),
    ] {
        let text = format!("{code}: Why.");
        assert_eq!(wire::Refusal::parse(&text), Some((reason, "Why.")));
        // Without a sentence, the plugin's own.
        let bare = format!("{code}: ");
        assert_eq!(
            wire::Refusal::parse(&bare),
            Some((reason, reason.sentence()))
        );
    }
    let (reason, message) = explain(&anyhow::anyhow!("No live agent"));
    assert_eq!(message, "No live agent");
    assert!(reason.is_none());
    assert_eq!(wire::Refusal::parse("sandbox_rebooting: x"), None);
    assert_eq!(wire::Refusal::parse("The sandbox_stopped: x"), None);
}

/// A device's burst of reads on connect: more than run at once wait their
/// turn and all are answered; only past a connection's queue is one refused
/// `busy`, having run nothing.
#[test]
fn a_burst_of_calls_waits_its_turn_and_every_one_is_answered() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, _| match method {
        "scheduler_status" => {
            // sleep-ok: the stand-in worker's call takes a while, so calls queue
            thread::sleep(Duration::from_millis(20));
            Some(Ok(json!({"running":true,"schedules":[]})))
        }
        _ => Some(Ok(json!({}))),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    let answered = |socket: &mut Client, count: usize| {
        let mut ok = std::collections::HashSet::new();
        let mut busy = std::collections::HashSet::new();
        while ok.len() + busy.len() < count {
            let value = next(socket);
            match value["type"].as_str() {
                Some("schedule_result") => {
                    assert_eq!(value["ok"], true, "{value}");
                    ok.insert(value["request"].as_str().unwrap().to_owned());
                }
                Some("error") => {
                    assert_eq!(value["code"], "busy", "{value}");
                    busy.insert(value["id"].as_str().unwrap().to_owned());
                }
                _ => {}
            }
        }
        (ok, busy)
    };
    for request in 0..20 {
        write(
            &mut socket,
            json!({"type":"schedule","request":format!("a{request}"),"action":"list"}),
        );
    }
    let (ok, busy) = answered(&mut socket, 20);
    assert_eq!((ok.len(), busy.len()), (20, 0));

    // Past what one connection may have waiting, the rest are refused busy and never run.
    let before = calls.lock().unwrap().len();
    let sent = MAX_CALLS + MAX_WAITING_PER_CONNECTION + 10;
    for request in 0..sent {
        write(
            &mut socket,
            json!({"type":"schedule","request":format!("b{request}"),"action":"list"}),
        );
    }
    let (ok, busy) = answered(&mut socket, sent);
    assert!(!busy.is_empty(), "nothing was refused");
    assert!(
        ok.len() >= MAX_CALLS + MAX_WAITING_PER_CONNECTION,
        "{}",
        ok.len()
    );
    assert!(ok.is_disjoint(&busy));
    // sleep-ok: a window in which a refused call must not run
    thread::sleep(Duration::from_millis(100));
    assert_eq!(
        calls.lock().unwrap().len() - before,
        ok.len(),
        "a refused call ran"
    );
}

#[test]
fn videos_and_large_documents_upload_in_pieces_and_send_as_kept_files() {
    use std::io::{Read, Write};
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let topic = app
        .create("✓ vendetta / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    let video = std::fs::read(
        std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../fixtures/media/tiny.mp4"),
    )
    .unwrap();
    let large: Vec<u8> = (0..21 * 1024 * 1024).map(|i| (i % 253) as u8).collect();
    let upload =
        |socket: &mut Client, id: &str, kind: &str, mime: &str, name: &str, bytes: &[u8]| {
            write(
                socket,
                json!({"type":"upload_start","upload":id,"kind":kind,"mime":mime,
                   "size":bytes.len(),"file_name":name}),
            );
            let mut status = next_of(socket, "upload_status");
            assert_eq!(status["received"], 0, "{status}");
            let chunk = status["chunk"].as_u64().unwrap() as usize;
            let mut offset = 0;
            while status["complete"] != true {
                let piece = &bytes[offset..(offset + chunk).min(bytes.len())];
                write(
                    socket,
                    json!({"type":"upload_chunk","upload":id,"offset":offset,
                       "data":STANDARD.encode(piece)}),
                );
                status = next_of(socket, "upload_status");
                assert!(status.get("message").is_none(), "{status}");
                offset = status["received"].as_u64().unwrap() as usize;
                // A dropped connection resumes where the server is.
                if offset > 0 && offset < bytes.len() && kind == "document" && offset == chunk {
                    write(
                        socket,
                        json!({"type":"upload_start","upload":id,"kind":kind,"mime":mime,
                           "size":bytes.len(),"file_name":name}),
                    );
                    let resumed = next_of(socket, "upload_status");
                    assert_eq!(resumed["received"], offset, "{resumed}");
                }
            }
            assert_eq!(offset, bytes.len());
        };
    // A piece of an upload the server does not hold says so.
    write(
        &mut socket,
        json!({"type":"upload_chunk","upload":"nope","offset":0,"data":"AA=="}),
    );
    let unknown = next_of(&mut socket, "upload_status");
    assert!(
        unknown["message"]
            .as_str()
            .unwrap()
            .contains("no longer held"),
        "{unknown}"
    );
    // An unfinished upload cannot be sent.
    write(
        &mut socket,
        json!({"type":"upload_start","upload":"half","kind":"video","mime":"video/mp4","size":video.len()}),
    );
    next_of(&mut socket, "upload_status");
    write(
        &mut socket,
        json!({"type":"send","client_id":"early","topic":topic,
               "attachments":[{"kind":"video","mime":"video/mp4","upload":"half"}]}),
    );
    let early = next_of(&mut socket, "send_failed");
    assert!(
        early["message"].as_str().unwrap().contains("not finished"),
        "{early}"
    );

    upload(&mut socket, "v", "video", "video/mp4", "clip.mp4", &video);
    upload(
        &mut socket,
        "d",
        "document",
        "text/html",
        "page.html",
        &large,
    );
    // A video's upload is not a document.
    write(
        &mut socket,
        json!({"type":"send","client_id":"wrong","topic":topic,
               "attachments":[{"kind":"document","mime":"video/mp4","upload":"v"}]}),
    );
    next_of(&mut socket, "send_failed");
    for (client, kind, id, mime) in [
        ("cv", "video", "v", "video/mp4"),
        ("cd", "document", "d", "text/html"),
    ] {
        write(
            &mut socket,
            json!({"type":"send","client_id":client,"topic":topic,
                   "attachments":[{"kind":kind,"mime":mime,"upload":id}]}),
        );
        next_of(&mut socket, "sent");
        let message = next_of(&mut socket, "message")["message"].clone();
        assert_eq!(message["kind"], kind, "{message}");
        let blob = message["blobs"][0].clone();
        let blob_id = blob["id"].as_str().unwrap().to_owned();
        assert!(crate::media_store::is_pinned(&blob_id), "{blob}");
        write(&mut socket, json!({"type":"upload_cancel","upload":id}));
        write(
            &mut socket,
            json!({"type":"media","request":"r","blob":blob_id}),
        );
        let granted = next_of(&mut socket, "media_result");
        let url = granted["url"].as_str().unwrap().to_owned();
        let mut stream = TcpStream::connect(fixture.address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        write!(
            stream,
            "HEAD {url} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut head = String::new();
        stream.read_to_string(&mut head).unwrap();
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
        if kind == "video" {
            assert_eq!(blob["file_name"], "clip.mp4");
            assert!(blob["duration_ms"].as_u64().unwrap() > 0, "{blob}");
            assert!(head.contains("Content-Type: video/mp4"), "{head}");
            assert!(!head.contains("attachment"), "{head}");
        } else {
            assert_eq!(blob["size"], large.len());
            // An owner's page is never served as one on this origin.
            assert!(
                head.contains("Content-Type: application/octet-stream"),
                "{head}"
            );
            assert!(head.contains("Content-Disposition: attachment"), "{head}");
            assert!(head.contains("X-Content-Type-Options: nosniff"), "{head}");
        }
    }
    // Cancelled once sent: the kept copies stay, the uploads go.
    write(
        &mut socket,
        json!({"type":"send","client_id":"again","topic":topic,
               "attachments":[{"kind":"video","mime":"video/mp4","upload":"v"}]}),
    );
    next_of(&mut socket, "send_failed");
}

#[test]
fn a_message_carries_seven_uploaded_videos() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let topic = app
        .create("✓ vendetta / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    let video = std::fs::read(
        std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../fixtures/media/tiny.mp4"),
    )
    .unwrap();
    let ids: Vec<String> = (0..7).map(|index| format!("m-u{index}")).collect();
    for id in &ids {
        write(
            &mut socket,
            json!({"type":"upload_start","upload":id,"kind":"video","mime":"video/mp4",
                   "size":video.len(),"file_name":"clip.mp4"}),
        );
        next_of(&mut socket, "upload_status");
        write(
            &mut socket,
            json!({"type":"upload_chunk","upload":id,"offset":0,"data":STANDARD.encode(&video)}),
        );
        let status = next_of(&mut socket, "upload_status");
        assert_eq!(status["complete"], true, "{status}");
    }
    let attachments: Vec<_> = ids
        .iter()
        .map(|id| json!({"kind":"video","mime":"video/mp4","upload":id}))
        .collect();
    write(
        &mut socket,
        json!({"type":"send","client_id":"seven","topic":topic,"attachments":attachments}),
    );
    next_of(&mut socket, "sent");
    let message = next_of(&mut socket, "message")["message"].clone();
    assert_eq!(message["kind"], "album", "{message}");
    assert_eq!(message["blobs"].as_array().unwrap().len(), 7, "{message}");
}

#[test]
fn a_send_again_after_a_dropped_link_is_answered_with_its_first_result() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let topic = app
        .create("✓ vendetta / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, token, _) = pair(&fixture);
    let send = json!({"type":"send","client_id":"retry-1","topic":topic,"text":"run the tests"});
    write(&mut socket, send.clone());
    let first = next_of(&mut socket, "sent");
    // The link dropped before the reply; the device sends it again on a new one.
    drop(socket);
    let mut socket = connect(&fixture);
    write(&mut socket, json!({"type":"hello","token":token}));
    next_of(&mut socket, "snapshot");
    write(&mut socket, send);
    let again = next_of(&mut socket, "sent");
    assert_eq!(again["id"], first["id"], "{again}");
    let state = fixture.hub.lock();
    let messages = state.messages.get(&Some(topic.clone())).unwrap();
    assert_eq!(
        messages
            .iter()
            .filter(|message| message.client_id.as_deref() == Some("retry-1"))
            .count(),
        1
    );
    assert_eq!(state.incoming.len(), 1, "the agent gets it once");
    drop(state);
    // Another device's same ID is its own send.
    let (mut other, _, _) = pair(&fixture);
    write(
        &mut other,
        json!({"type":"send","client_id":"retry-1","topic":topic,"text":"another"}),
    );
    assert_ne!(next_of(&mut other, "sent")["id"], first["id"]);
}

/// Each try of a message lost in a restart has an ID of its own; a device may still name an
/// earlier one in a reply.
#[test]
fn a_reply_to_an_earlier_try_of_a_lost_photo_names_the_last_one() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let topic = app.create("✓ vendetta / tests", None).unwrap().thread;
    let (mut socket, _, _) = pair(&fixture);
    let photo = json!({"type":"send","client_id":"photo","topic":topic,"attachments":[
        {"kind":"photo","mime":"image/png","data":STANDARD.encode(plugin::png(3))}]});
    let mut tries = Vec::new();
    for _ in 0..3 {
        let id = sent_as(&mut socket, photo.clone());
        assert!(!tries.contains(&id));
        let mut state = fixture.hub.lock();
        // As a restart leaves it: the words are gone, the ID is told as lost.
        if tries.len() < 2 {
            state.messages.clear();
            state.incoming.clear();
            assert!(state.send_lost("photo", &id, &topic));
        }
        tries.push(id);
    }
    for (index, id) in tries.iter().enumerate() {
        let client = format!("reply-{index}");
        let reply =
            json!({"type":"send","client_id":client,"topic":topic,"text":"this one","reply_to":id});
        let own = sent_as(&mut socket, reply);
        let state = fixture.hub.lock();
        let own = state.message(&topic, &own).unwrap();
        assert_eq!(own.reply_to.as_ref(), tries.last());
        let photo = &state.message(&topic, &tries[2]).unwrap().blobs[0].id;
        let update = state.incoming.back().unwrap();
        assert_eq!(&update.reply_photo.as_ref().unwrap().photo.id, photo);
    }
}
