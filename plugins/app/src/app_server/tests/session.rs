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

/// A project another person shares is a group here before it has any agent,
/// named for its sharer, so the person sees it and can start one there.
#[test]
fn a_received_project_with_no_agents_is_a_group_named_for_its_sharer() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let _calls = fake_control(socket_path.clone(), |method, _| match method {
        "shares" => Some(Ok(json!({"given": [], "received": [
            {"id": "s-1", "project": "qa-hello", "person": "test", "by": "Test", "state": "linked"}
        ]}))),
        "people" => Some(Ok(
            json!({"me": {"name": "qa1", "display_name": "QA", "admin": false},
                                   "people": []}),
        )),
        _ => Some(Ok(json!({}))),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"shares","request":"s","action":"list"}),
    );
    let mut group = None;
    let mut listed = None;
    for _ in 0..200 {
        let value = next(&mut socket);
        if value["type"] == "group" && value["group"]["name"] == "qa-hello" {
            group = Some(value["group"].clone());
        }
        if value["type"] == "shares_result" {
            listed = Some(value["value"].clone());
        }
        if group.is_some() && listed.is_some() {
            break;
        }
    }
    let (group, listed) = (
        group.expect("no group event"),
        listed.expect("no shares reply"),
    );
    assert_eq!(group["shared_by"], "Test", "{group}");
    assert_eq!(listed["received"][0]["group"], group["id"], "{listed}");
    // Asked again, it is the same group.
    write(
        &mut socket,
        json!({"type":"shares","request":"t","action":"list"}),
    );
    let again = next_of(&mut socket, "shares_result");
    assert_eq!(again["value"]["received"][0]["group"], group["id"]);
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
        destination: destination.clone(),
        conversation_key: key.into(),
        muted: false,
        kept: false,
        ephemeral: false,
        deletes_ms: None,
        picture: None,
        sandbox: None,
        worker: None,
        local: false,
        checkout: None,
        declared: None,
        shared: None,
        shared_key: None,
        shares: Vec::new(),
        reload_pending: false,
        stale_ms: None,
        master,
        limit_resets_ms: None,
        stopping_ms: None,
        stale_build: None,
        background: None,
        turn_started_ms: None,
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
