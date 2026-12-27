//! Pairing, resuming, and what a device's session shows.
use super::*;

#[test]
fn unpaired_devices_see_nothing() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app
        .create_group("private-project", "private-project")
        .unwrap();
    app.create("✓ private-project / secret", Some(&group))
        .unwrap();
    let mut socket = connect(&fixture);
    write(&mut socket, json!({"type":"hello","token":"guess"}));
    let reply = next(&mut socket);
    assert_eq!(reply["code"], "unauthorized");
    assert!(!reply.to_string().contains("secret"));
    let mut socket = connect(&fixture);
    write(
        &mut socket,
        json!({"type":"pair","code":"AAAAAAAAAAAAAAAAAAAA"}),
    );
    assert_eq!(next(&mut socket)["code"], "pairing");
    // Anything else first is no request: the connection ends with nothing said.
    for frame in [
        json!({"type":"refresh"}),
        json!({"type":"history","request":"r","topic":"1"}),
        json!({"type":"send","client_id":"c","topic":"1","text":"hi"}),
        json!({"type":"request","request":"r","method":"agents","params":{}}),
    ] {
        let mut socket = connect(&fixture);
        write(&mut socket, frame.clone());
        let said = socket.ws.read();
        assert!(
            !matches!(said, Ok(Message::Text(_) | Message::Binary(_))),
            "{frame}: {said:?}"
        );
    }
    // Nor does any path hold more than the web client's files.
    for path in ["/media/guess", "/v1", "/devices.json", "/state.json"] {
        use std::io::{Read, Write};
        let mut stream = TcpStream::connect(fixture.address).unwrap();
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut said = String::new();
        let _ = stream.read_to_string(&mut said);
        assert!(!said.starts_with("HTTP/1.1 200"), "{path}: {said}");
        assert!(!said.contains("secret"), "{path}: {said}");
    }
}

#[test]
fn paired_devices_resume_send_and_receive() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let destination = app.create("✓ vendetta / tests", Some(&group)).unwrap();
    let topic = destination.thread.clone().unwrap();
    let (mut socket, token, snapshot) = pair(&fixture);
    assert_eq!(snapshot["topics"][0]["title"], "tests");
    let epoch = snapshot["epoch"].as_str().unwrap().to_owned();
    let seq = snapshot["seq"].as_u64().unwrap();

    write(
        &mut socket,
        json!({"type":"send","client_id":"c-1","topic":topic,"text":"hello agent"}),
    );
    let sent = next_of(&mut socket, "sent");
    assert_eq!(sent["client_id"], "c-1");
    let echoed = next_of(&mut socket, "message");
    assert_eq!(echoed["message"]["from"], "owner");
    assert_eq!(echoed["message"]["client_id"], "c-1");
    let update = fixture.hub.lock().incoming.front().cloned().unwrap();
    assert_eq!(update.text.as_deref(), Some("hello agent"));
    assert_eq!(update.destination, destination);
    drop(socket);

    // Missed agent output is replayed from the cursor, not resent as a snapshot.
    app.send(
        &destination,
        &crate::Rendered {
            payload: json!({"text":"while you were away","format":"markdown"}),
        },
    )
    .unwrap();
    let mut socket = connect(&fixture);
    write(
        &mut socket,
        json!({"type":"hello","token":token,"epoch":epoch,"cursor":seq.to_string()}),
    );
    assert_eq!(next(&mut socket)["type"], "welcome");
    // They arrive together, so a client catches up in one pass.
    let batch = frame(&mut socket);
    assert_eq!(batch["type"], "events", "{batch}");
    assert_eq!(batch["seq"], fixture.hub.lock().seq);
    let texts: Vec<&Value> = batch["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["type"] == "message")
        .map(|event| &event["message"]["text"])
        .collect();
    assert_eq!(
        texts,
        [&json!("hello agent"), &json!("while you were away")]
    );

    write(&mut socket, json!({"type":"ping"}));
    assert_eq!(next_of(&mut socket, "pong")["type"], "pong");
}

#[test]
fn a_device_holding_none_of_a_chat_asks_for_its_newest_messages() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let destination = app.create("✓ vendetta / tests", None).unwrap();
    let topic = destination.thread.clone().unwrap();
    for n in 0..25 {
        app.send(
            &destination,
            &crate::Rendered {
                payload: json!({"text": format!("reply {n}"), "format": "markdown"}),
            },
        )
        .unwrap();
    }
    let (mut socket, _, snapshot) = pair(&fixture);
    assert_eq!(snapshot["older"], json!([topic]));
    // Its answer, past what else the connection sends meanwhile.
    let mut ask = |request: &str| {
        write(
            &mut socket,
            json!({"type":"older","request":request,"topic":topic,"before":"","limit":3}),
        );
        (0..50)
            .map(|_| next(&mut socket))
            .find(|frame| {
                ["older_result", "error"]
                    .iter()
                    .any(|kind| frame["type"] == *kind)
            })
            .expect("an answer")
    };
    let page = ask("r-1");
    assert_eq!(page["type"], "older_result", "{page}");
    assert_eq!(
        (&page["request"], &page["topic"], &page["before"]),
        (&json!("r-1"), &json!(topic), &json!(""))
    );
    let texts: Vec<&Value> = page["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| &message["text"])
        .collect();
    assert_eq!(texts, ["reply 22", "reply 23", "reply 24"]);
    assert_eq!(page["more"], true);
    // A request with no ID of its own is refused.
    assert_eq!(ask("")["type"], "error");
}

#[test]
fn a_message_arriving_during_an_older_request_is_told_before_the_page_that_holds_it() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let destination = app.create("✓ vendetta / tests", None).unwrap();
    let topic = destination.thread.clone().unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(&mut socket, json!({"type":"ping"}));
    next_of(&mut socket, "pong");
    {
        // The session takes the request, and can answer only once the message is in too.
        let mut state = fixture.hub.lock();
        write(
            &mut socket,
            json!({"type":"older","request":"r-1","topic":topic,"before":""}),
        );
        let id = state.next_id().to_string();
        state.push_message(wire::Message::new(
            id,
            Some(topic.clone()),
            wire::Sender::Agent,
            crate::app_devices::now_ms(),
            wire::Kind::Text,
            "just in".into(),
        ));
    }
    // The other way round a device already holds it when told, and plays no sound.
    let told: Vec<Value> = (0..50)
        .map(|_| next(&mut socket))
        .filter(|frame| {
            ["message", "older_result"]
                .iter()
                .any(|kind| frame["type"] == *kind)
        })
        .take(2)
        .collect();
    assert_eq!(told[0]["type"], "message", "{told:?}");
    assert_eq!(told[0]["message"]["text"], "just in");
    assert_eq!(told[1]["type"], "older_result", "{told:?}");
    assert_eq!(told[1]["messages"][0]["text"], "just in");
}

#[test]
fn revoked_devices_are_disconnected() {
    let fixture = fixture();
    let (mut socket, token, _) = pair(&fixture);
    let store = crate::app_devices::store_for(&fixture.directory);
    let device = store
        .read()
        .unwrap()
        .authenticate(&token)
        .unwrap()
        .id
        .clone();
    store.revoke(&device).unwrap();
    let reply = next_of(&mut socket, "error");
    assert_eq!(reply["code"], "unauthorized");
    let mut socket = connect(&fixture);
    write(&mut socket, json!({"type":"hello","token":token}));
    assert_eq!(next(&mut socket)["code"], "unauthorized");
}

#[test]
fn push_tokens_attach_to_the_authenticated_device() {
    let fixture = fixture();
    let (mut socket, token, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"push_token","token":"ab".repeat(32),"sandbox":true}),
    );
    assert_eq!(
        next_of(&mut socket, "push_registered")["type"],
        "push_registered"
    );
    let devices = crate::app_devices::store_for(&fixture.directory)
        .read()
        .unwrap();
    let device = devices.authenticate(&token).unwrap();
    assert_eq!(device.push.as_ref().unwrap().token, "ab".repeat(32));
    write(&mut socket, json!({"type":"push_token","token":"not hex"}));
    assert_eq!(next_of(&mut socket, "error")["request"], "push_token");
}

/// The Master's chat is the one whose agent the worker marks the Master,
/// never one named "Master"; Chats is listed as any project, with both.
#[test]
fn the_masters_chat_is_marked_by_the_workers_flag_never_its_name() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let chats = app
        .create_group(vendetta_protocol::CHATS, vendetta_protocol::CHATS)
        .unwrap();
    let master = app.create("✓ Master", Some(&chats)).unwrap();
    let chat = app.create("✓ Master", Some(&chats)).unwrap();
    let bound = |destination: &crate::Destination, key: &str, master: bool| crate::Chat {
        early_keys: Vec::new(),
        process_key_spent: false,
        destination: destination.clone(),
        conversation_key: key.into(),
        provider: String::new(),
        muted: false,
        kept: false,
        ephemeral: false,
        deletes_ms: None,
        deletion: None,
        picture: None,
        sandbox: None,
        worker: None,
        local: false,
        checkout: None,
        declared: None,
        shared: None,
        shares: Vec::new(),
        reload_pending: false,
        stale_ms: None,
        master,
        limit_resets_ms: None,
        stopping_ms: None,
        stale_build: None,
        background: None,
        turn_started_ms: None,
        permission_mode: None,
        managers: Vec::new(),
        ended: None,
    };
    crate::Transport::set_chats(
        &mut app,
        &[
            bound(&master, "conversation-master", true),
            bound(&chat, "conversation-chat", false),
        ],
    );
    let (_socket, _, snapshot) = pair(&fixture);
    let marked: Vec<(&str, bool)> = snapshot["topics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|topic| {
            (
                topic["id"].as_str().unwrap(),
                topic["master"].as_bool().unwrap_or(false),
            )
        })
        .collect();
    let (master, chat) = (master.thread.unwrap(), chat.thread.unwrap());
    assert!(marked.contains(&(master.as_str(), true)), "{snapshot}");
    assert!(marked.contains(&(chat.as_str(), false)), "{snapshot}");
    assert_eq!(snapshot["groups"][0]["id"], chats.as_str(), "{snapshot}");
    let hub = fixture.hub.lock();
    assert!(hub.master_chat(Some(&master)));
    assert!(!hub.master_chat(Some(&chat)));
    drop(hub);
    // Without a Master, the chat that was its is an ordinary chat.
    fixture.hub.lock().has_master = false;
    let (_socket, _, snapshot) = pair(&fixture);
    assert!(
        snapshot["topics"]
            .as_array()
            .unwrap()
            .iter()
            .all(|topic| topic["master"] != true),
        "{snapshot}"
    );
}

/// A project whose only chat was deleted, as auto-delete does, stays a group
/// devices list, so the apps keep it on their projects view. A shared project
/// whose share ended does not.
#[test]
fn a_project_with_no_chats_left_is_still_listed() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let calendar = app
        .create_group("shkolo-calendar", "shkolo-calendar")
        .unwrap();
    let only = app
        .create("✓ shkolo-calendar / calendar", Some(&calendar))
        .unwrap();
    app.delete_topic(&only).unwrap();
    let ended = crate::shared_project("ana", "groceries");
    app.create_group(&ended, "").unwrap();
    let (_socket, _, snapshot) = pair(&fixture);
    let groups: Vec<(&str, &str)> = snapshot["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|group| {
            (
                group["id"].as_str().unwrap(),
                group["name"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        groups,
        [(calendar.as_str(), "shkolo-calendar")],
        "{snapshot}"
    );
    assert!(
        snapshot["topics"].as_array().unwrap().is_empty(),
        "{snapshot}"
    );
}
