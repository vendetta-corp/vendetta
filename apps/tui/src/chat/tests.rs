//! The Chats view's keys and list, over a model fed fixture frames, and the
//! link against a WebSocket server of the test's own.
use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::{Value, json};
use session::{Credentials, Incoming, Settings};
use std::path::Path;

fn fixture(name: &str) -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/app")
        .join(name);
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    raw["frames"].as_array().unwrap().clone()
}

fn view(frames: &[Value]) -> ChatView {
    let mut model = Model::new(None);
    model.apply(Incoming::Link(Link::Online));
    for frame in frames {
        model.apply(Incoming::Frame(frame.clone()));
    }
    model.outbox.clear();
    let mut view = ChatView::with(
        Start::Detached,
        model,
        &crate::config::Config::default(),
        None,
    );
    view.rebuild();
    view
}

fn press(view: &mut ChatView, code: KeyCode) -> Outcome {
    view.key(KeyEvent::new(code, KeyModifiers::empty()))
}

fn typed(view: &mut ChatView, text: &str) {
    for c in text.chars() {
        press(view, KeyCode::Char(c));
    }
}

#[test]
fn the_list_shows_the_master_then_each_project_with_its_chats() {
    let view = view(&fixture("sync.json")[..1]);
    let rows: Vec<String> = view
        .rows
        .iter()
        .map(|row| match row {
            list::Row::Section { title, .. } => format!("# {title}"),
            list::Row::Chat { topic, depth } => format!("{depth} {topic}"),
        })
        .collect();
    assert_eq!(rows[0], "0 t0");
    assert_eq!(rows[1], "# vendetta");
    // Working first, as the apps order a project's chats.
    assert_eq!(rows[2], "0 t1");
    assert!(rows.contains(&"0 t2".to_owned()));
}

#[test]
fn search_filters_by_title_and_enter_opens_the_first_match() {
    let mut view = view(&fixture("sync.json")[..1]);
    press(&mut view, KeyCode::Char('/'));
    assert_eq!(view.focus, Focus::Search);
    typed(&mut view, "revi");
    let chats: Vec<&str> = view.rows.iter().filter_map(list::Row::topic).collect();
    assert_eq!(chats, ["t2"]);
    press(&mut view, KeyCode::Enter);
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.model.open.as_deref(), Some("t2"));
    // Opening it read it.
    assert!(
        view.model
            .outbox
            .iter()
            .any(|f| f["type"] == "read" && f["topic"] == "t2")
    );
}

#[test]
fn a_digit_opens_its_row_and_the_composer_sends_to_the_open_chat() {
    let mut view = view(&fixture("sync.json")[..1]);
    // 1 is the Master, 2 the first project's first chat.
    press(&mut view, KeyCode::Char('2'));
    assert_eq!(view.model.open.as_deref(), Some("t1"));
    assert_eq!(view.focus, Focus::Chat);
    // The cursor stays hidden over the idle box's hint.
    assert!(!view.shows_cursor());
    view.model.outbox.clear();
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.focus, Focus::Composer);
    assert!(view.shows_cursor());
    typed(&mut view, "go on");
    press(&mut view, KeyCode::Enter);
    let send = &view.model.outbox[0];
    assert_eq!(send["type"], "send");
    assert_eq!(send["topic"], "t1");
    assert_eq!(send["text"], "go on");
    assert!(view.composer.text().is_empty());
    // Ctrl+Enter queues it for after the turn instead.
    typed(&mut view, "later");
    view.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL));
    let queued = view.model.outbox.last().unwrap();
    assert_eq!(
        (queued["type"].as_str(), queued["action"].as_str()),
        (Some("queue"), Some("add"))
    );
}

fn drawn(view: &mut ChatView, width: u16, height: u16) -> Vec<String> {
    let icons = IconSet::detect(vendetta_protocol::Icons::Text);
    crate::test_support::rows(width, height, |frame| {
        view.draw(frame, frame.area(), &icons, false, None)
    })
}

#[test]
fn an_open_chat_outside_the_message_box_shows_only_how_to_write() {
    let mut view = view(&fixture("sync.json")[..1]);
    press(&mut view, KeyCode::Char('2'));
    let lines = drawn(&mut view, 120, 30);
    let hint = lines
        .iter()
        .find(|line| line.contains("Enter to write a message"))
        .expect("the hint");
    assert_eq!(
        hint.trim_end().rsplit("  ").next(),
        Some("Enter to write a message"),
        "{hint}"
    );
}

#[test]
fn a_reply_to_the_open_chat_is_read_while_the_owner_types() {
    let frames = fixture("sync.json");
    let mut view = view(&frames[..1]);
    press(&mut view, KeyCode::Char('2'));
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.focus, Focus::Composer);
    view.model.outbox.clear();
    let reply = frames
        .iter()
        .find(|f| f["type"] == "message" && f["message"]["topic"] == "t1")
        .unwrap();
    let mut changed = model::Changed::default();
    view.absorb(Incoming::Frame(reply.clone()), &mut changed);
    view.settle(changed);
    assert!(
        view.model
            .outbox
            .iter()
            .any(|f| f["type"] == "read" && f["topic"] == "t1"),
        "{:?}",
        view.model.outbox
    );
}

#[test]
fn drafts_stay_with_their_chat() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.open_chat("t1");
    view.focus = Focus::Composer;
    typed(&mut view, "half");
    press(&mut view, KeyCode::Esc);
    view.open_chat("t2");
    assert!(view.composer.text().is_empty());
    view.open_chat("t1");
    assert_eq!(view.composer.text(), "half");
}

#[test]
fn ctrl_x_interrupts_a_running_turn_and_asks_before_stopping_an_idle_agent() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.open_chat("t1");
    view.model.outbox.clear();
    view.key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert_eq!(view.model.outbox[0]["action"], "interrupt");
    view.open_chat("t2");
    view.model.outbox.clear();
    view.key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(view.model.outbox.is_empty());
    assert!(matches!(view.dialog, Some(Dialog::Stop { .. })));
    // The dialog is as tall as its words: no empty rows below its keys.
    let screen = drawn(&mut view, 100, 30);
    let top = screen.iter().position(|l| l.contains("╭ Stop")).unwrap();
    let bottom = screen.iter().position(|l| l.contains("╰")).unwrap();
    assert!(
        screen[bottom - 1].contains("Enter or y stop · Esc cancel"),
        "{screen:#?}"
    );
    assert_eq!(bottom - top, 4, "{screen:#?}");
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.model.outbox[0]["action"], "stop");
}

#[test]
fn rows_wrap_at_words() {
    assert_eq!(rows_wrapped("one two three", 7), 2);
    assert_eq!(rows_wrapped("a\n\nb", 10), 3);
    assert_eq!(rows_wrapped("abcdefghij", 4), 3);
}

#[test]
fn an_unanswered_interrupt_reads_stopping_and_goes_once() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.open_chat("t1");
    view.model.outbox.clear();
    view.key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
    let request = view.model.outbox[0]["request"].clone();
    let header = drawn(&mut view, 120, 30)
        .into_iter()
        .find(|line| line.contains("Stopping…"))
        .expect("the header reads Stopping");
    assert!(!header.contains("Ctrl+X stop"), "{header}");
    // Another Ctrl+X sends nothing while the first is unanswered.
    view.key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert_eq!(view.model.outbox.len(), 1);
    view.model.apply(Incoming::Frame(
        json!({"type": "agents_result", "request": request, "ok": true, "value": {}}),
    ));
    let lines = drawn(&mut view, 120, 30);
    assert!(!lines.iter().any(|line| line.contains("Stopping…")));
    assert!(lines.iter().any(|line| line.contains("Ctrl+X stop")));
}

#[test]
fn rename_and_delete_go_through_agents_requests_after_asking() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.open_chat("t2");
    view.model.outbox.clear();
    press(&mut view, KeyCode::F(2));
    view.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    typed(&mut view, "Audit");
    press(&mut view, KeyCode::Enter);
    assert_eq!(
        view.model.outbox[0]["args"],
        json!({"topic": "t2", "name": "Audit"})
    );
    press(&mut view, KeyCode::Delete);
    assert!(matches!(view.dialog, Some(Dialog::Delete { .. })));
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.model.outbox[1]["action"], "delete");
}

#[test]
fn in_the_list_rename_and_delete_act_on_the_selected_row_not_the_open_chat() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.open_chat("t2");
    press(&mut view, KeyCode::Left);
    let t1 = view
        .rows
        .iter()
        .position(|row| row.topic() == Some("t1"))
        .unwrap();
    view.selected = t1;
    press(&mut view, KeyCode::F(2));
    assert!(matches!(&view.dialog, Some(Dialog::Rename { topic, .. }) if topic == "t1"));
    press(&mut view, KeyCode::Esc);
    press(&mut view, KeyCode::Delete);
    assert!(matches!(&view.dialog, Some(Dialog::Delete { topics }) if topics == &["t1"]));
    press(&mut view, KeyCode::Esc);
    // In the chat, they act on it.
    view.focus = Focus::Chat;
    press(&mut view, KeyCode::F(2));
    assert!(matches!(&view.dialog, Some(Dialog::Rename { topic, .. }) if topic == "t2"));
}

#[test]
fn the_view_hands_the_chooser_its_screens_and_new_agent() {
    let mut view = view(&fixture("sync.json")[..1]);
    assert_eq!(press(&mut view, KeyCode::Char('t')), Outcome::Tasks);
    assert_eq!(press(&mut view, KeyCode::Char('r')), Outcome::Schedules);
    // From a project's chat, New agent starts in that project.
    press(&mut view, KeyCode::Down);
    press(&mut view, KeyCode::Down);
    assert_eq!(
        press(&mut view, KeyCode::Char('n')),
        Outcome::NewAgent {
            project: "vendetta".into(),
            cwd: String::new()
        }
    );
}

#[test]
fn an_agents_chat_is_found_by_its_conversation_hash() {
    let key = "conversation-key";
    let hash = vendetta_protocol::reference::conversation_hash(key);
    let mut frames = fixture("sync.json")[..1].to_vec();
    frames[0]["topics"][1]["conversation"] = json!(hash);
    let mut view = view(&frames);
    assert!(view.open_conversation(key));
    assert_eq!(view.model.open.as_deref(), Some("t1"));
    // One no chat names yet opens once it does.
    assert!(!view.open_conversation("other"));
    assert!(view.model.wanted.is_some());
}

#[test]
fn the_link_says_hello_inflates_frames_and_carries_requests() {
    use std::io::Write;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        let hello: Value = serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
        let snapshot = fixture("sync.json")[0].to_string();
        let mut deflated = flate2::write::DeflateEncoder::new(Vec::new(), Default::default());
        deflated.write_all(snapshot.as_bytes()).unwrap();
        socket
            .send(tungstenite::Message::binary(deflated.finish().unwrap()))
            .unwrap();
        let request = loop {
            let message = socket.read().unwrap();
            if message.is_text() {
                break serde_json::from_str::<Value>(message.to_text().unwrap()).unwrap();
            }
        };
        (hello, request)
    });
    let session = Session::start(
        Settings {
            url: format!("ws://127.0.0.1:{port}/v1"),
            local: None,
            own_worker: None,
            credentials: Credentials::Token("secret".into()),
            keep: false,
            timers: Default::default(),
        },
        None,
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut online = false;
    let mut snapshot = None;
    while snapshot.is_none() && std::time::Instant::now() < deadline {
        match session
            .incoming
            .recv_timeout(std::time::Duration::from_millis(200))
        {
            Ok(Incoming::Link(Link::Online)) => online = true,
            Ok(Incoming::Frame(frame)) => snapshot = Some(frame),
            _ => {}
        }
    }
    assert!(online);
    assert_eq!(snapshot.unwrap()["epoch"], "a");
    session.send(&json!({"type": "read", "topic": "t1", "upto": "102"}));
    let (hello, request) = server.join().unwrap();
    assert_eq!(
        hello,
        json!({"type": "hello", "token": "secret", "epoch": "", "cursor": "0"})
    );
    assert_eq!(request["type"], "read");
}

/// The next text frame a test server reads, as JSON.
fn read_json(socket: &mut tungstenite::WebSocket<std::net::TcpStream>) -> Value {
    loop {
        let message = socket.read().unwrap();
        if message.is_text() {
            return serde_json::from_str(message.to_text().unwrap()).unwrap();
        }
    }
}

/// The sync fixture's snapshot, with `extra` fields.
fn snapshot_with(extra: Value) -> String {
    let mut snapshot = fixture("sync.json")[0].clone();
    for (key, value) in extra.as_object().unwrap() {
        snapshot[key] = value.clone();
    }
    snapshot.to_string()
}

#[test]
fn a_pairing_here_stays_here_and_reads_other_workers_chats_read_only() {
    let worker = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = worker.local_addr().unwrap().port();
    let other_url = format!("ws://127.0.0.1:{}/v1", other.local_addr().unwrap().port());
    let (done, finished) = std::sync::mpsc::channel::<()>();
    let fleet = json!({
        "self_worker": "w1",
        "workers": [
            {"id": "w1", "name": "box", "os": "linux", "state": "linked"},
            {"id": "w2", "name": "pi", "os": "linux", "url": other_url, "state": "linked"},
        ],
    });
    let server = std::thread::spawn(move || {
        let (stream, _) = worker.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        let pair = read_json(&mut socket);
        socket
            .send(tungstenite::Message::text(
                json!({"type": "paired", "device": "d1", "token": "fresh"}).to_string(),
            ))
            .unwrap();
        // A worker of a coordinator: it names itself and the fleet, then drops.
        socket
            .send(tungstenite::Message::text(snapshot_with(fleet.clone())))
            .unwrap();
        drop(socket);
        let (stream, _) = worker.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        let hello = read_json(&mut socket);
        socket
            .send(tungstenite::Message::text(snapshot_with(fleet)))
            .unwrap();
        let _ = finished.recv_timeout(std::time::Duration::from_secs(20));
        (pair, hello)
    });
    let local = format!("ws://127.0.0.1:{port}/v1");
    let session = Session::start(
        Settings {
            url: local.clone(),
            local: Some(local),
            own_worker: Some("w1".into()),
            credentials: Credentials::Pair {
                code: "ABCDE".into(),
                device_name: "Terminal on test".into(),
            },
            keep: false,
            timers: vendetta_kit::connect::Timers {
                fallback_ms: 10,
                retry_ms: 10,
            },
        },
        None,
    );
    let mut model = model::Model::new(None);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut snapshots = 0;
    while snapshots < 2 && std::time::Instant::now() < deadline {
        if let Ok(incoming) = session
            .incoming
            .recv_timeout(std::time::Duration::from_millis(200))
        {
            if matches!(&incoming, Incoming::Frame(frame) if frame["type"] == "snapshot") {
                snapshots += 1;
            }
            model.apply(incoming);
        }
    }
    assert_eq!(snapshots, 2, "the worker's snapshots never came");
    let endpoints = model
        .endpoints
        .clone()
        .expect("the endpoints were reported");
    assert_eq!(endpoints.paired_worker(), Some("w1"));
    assert!(model.direct().is_none());
    let mut topic = model.topic("t1").unwrap().clone();
    topic.worker = Some(vendetta_app_wire::TopicWorker {
        id: "w2".into(),
        name: "pi".into(),
    });
    assert_eq!(
        model.unreachable(&topic),
        Some(endpoints.unreachable_note("pi"))
    );
    done.send(()).unwrap();
    let (pair, hello) = server.join().unwrap();
    drop(session);
    assert_eq!(pair["type"], "pair");
    // Back where it paired, with the token it got there, and nowhere else:
    // the kernel queues any connection the other worker was sent.
    assert_eq!(hello["token"], "fresh");
    other.set_nonblocking(true).unwrap();
    assert!(
        other.accept().is_err(),
        "a worker's pairing connected elsewhere"
    );
}

#[test]
fn a_coordinator_pairing_falls_back_to_a_worker_and_returns_once_it_answers() {
    let coordinator = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let worker = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let coordinator_port = coordinator.local_addr().unwrap().port();
    let worker_url = format!("ws://127.0.0.1:{}/v1", worker.local_addr().unwrap().port());
    let (worker_served, served) = std::sync::mpsc::channel::<()>();
    let fleet = json!({"workers": [
        {"id": "w1", "name": "box", "os": "linux", "url": worker_url, "state": "linked"},
    ]});
    let coordinator = std::thread::spawn(move || {
        let (stream, _) = coordinator.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        read_json(&mut socket);
        socket
            .send(tungstenite::Message::text(snapshot_with(fleet)))
            .unwrap();
        drop(socket);
        // Down until the worker has served: each connection closes at once.
        coordinator.set_nonblocking(true).unwrap();
        loop {
            if let Ok((stream, _)) = coordinator.accept() {
                drop(stream);
            }
            if served.try_recv().is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        coordinator.set_nonblocking(false).unwrap();
        // Back: the retry's trial, then the link itself, which reads it whole.
        let mut hellos = Vec::new();
        for _ in 0..2 {
            let (stream, _) = coordinator.accept().unwrap();
            stream.set_nonblocking(false).unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            hellos.push(read_json(&mut socket));
            socket
                .send(tungstenite::Message::text(snapshot_with(json!({}))))
                .unwrap();
            if hellos.len() == 2 {
                let _ = socket.read();
            }
        }
        hellos
    });
    let worker = std::thread::spawn(move || {
        let (stream, _) = worker.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        let hello = read_json(&mut socket);
        socket
            .send(tungstenite::Message::text(snapshot_with(
                json!({"self_worker": "w1"}),
            )))
            .unwrap();
        worker_served.send(()).unwrap();
        // Held until the link leaves for the coordinator.
        let _ = socket.read();
        hello
    });
    let session = Session::start(
        Settings {
            url: format!("ws://127.0.0.1:{coordinator_port}/v1"),
            local: None,
            own_worker: None,
            credentials: Credentials::Token("secret".into()),
            keep: false,
            timers: vendetta_kit::connect::Timers {
                fallback_ms: 100,
                retry_ms: 300,
            },
        },
        None,
    );
    let mut directs = Vec::new();
    let mut snapshots = 0;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while snapshots < 3 && std::time::Instant::now() < deadline {
        match session
            .incoming
            .recv_timeout(std::time::Duration::from_millis(200))
        {
            Ok(Incoming::Endpoint(reach)) => {
                let direct = reach.0.direct().map(|w| w.id);
                if directs.last() != Some(&direct) {
                    directs.push(direct);
                }
            }
            Ok(Incoming::Frame(frame)) if frame["type"] == "snapshot" => snapshots += 1,
            _ => {}
        }
    }
    drop(session);
    assert_eq!(snapshots, 3, "coordinator, worker, coordinator again");
    assert_eq!(directs, [None, Some("w1".to_owned()), None]);
    assert_eq!(worker.join().unwrap()["token"], "secret");
    let hellos = coordinator.join().unwrap();
    assert_eq!(hellos.len(), 2);
    // Back on the coordinator, it reads the whole state again.
    assert_eq!(hellos[1]["cursor"], "0");
}

#[test]
fn chords_act_from_the_message_box_and_plain_keys_type() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.open_chat("t1");
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.focus, Focus::Composer);
    typed(&mut view, "t1");
    assert_eq!(view.composer.text(), "t1");
    assert_eq!(
        view.key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL)),
        Outcome::Hide {
            chat: {
                let topic = view.open().unwrap();
                topic
                    .conversation
                    .iter()
                    .chain(topic.fleet_key.iter())
                    .cloned()
                    .collect()
            }
        }
    );
    assert!(matches!(
        view.key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL)),
        Outcome::Terminal { .. }
    ));
}

/// The sync fixture's snapshot with t1's history `failed`; `messages` false
/// drops t1's messages, as a chat whose read failed before any arrived.
fn failed_history(messages: bool) -> ChatView {
    let mut snapshot = fixture("sync.json")[0].clone();
    for topic in snapshot["topics"].as_array_mut().unwrap() {
        if topic["id"] == "t1" {
            topic["history"] = json!("failed");
        }
    }
    if !messages {
        snapshot["messages"]
            .as_array_mut()
            .unwrap()
            .retain(|m| m["topic"] != "t1");
    }
    let mut view = view(&[snapshot]);
    press(&mut view, KeyCode::Char('2'));
    assert_eq!(view.model.open.as_deref(), Some("t1"));
    view.model.outbox.clear();
    view
}

#[test]
fn a_chat_whose_history_failed_says_so_with_retry_never_empty() {
    let mut view = failed_history(false);
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(
        screen.contains("Couldn't load this chat's history  Ctrl+R Retry"),
        "{screen}"
    );
    assert!(!screen.contains("No messages"), "{screen}");
    // Above the messages it has.
    let mut view = failed_history(true);
    let lines = drawn(&mut view, 120, 30);
    let note = lines
        .iter()
        .position(|l| l.contains("Couldn't load this chat's history"))
        .expect("the note");
    let message = lines
        .iter()
        .position(|l| l.contains("Looking"))
        .expect("a message");
    assert!(note < message, "{lines:#?}");
}

#[test]
fn retry_sends_retry_history_and_retrying_reads_loading_history() {
    let mut view = failed_history(false);
    view.key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
    assert_eq!(
        view.model.outbox,
        [json!({"type": "retry_history", "topic": "t1"})]
    );
    view.model.apply(Incoming::Frame(json!({
        "type": "topic", "seq": 11,
        "topic": {"created_ms": 1700000000000u64, "ephemeral": false, "group": "g1", "id": "t1",
            "kept": false, "manager": false, "master": false, "muted": false, "read": "0",
            "reload_pending": false, "state": "running", "title": "Fix it", "history": "retrying"},
    })));
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(screen.contains("Loading history"), "{screen}");
    assert!(!screen.contains("Couldn't load"), "{screen}");
    // Only a failed chat retries.
    view.model.outbox.clear();
    view.key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
    assert!(view.model.outbox.is_empty());
}

/// The fixture's first question page, made a multi-select.
fn multi_question() -> ChatView {
    let mut frames = fixture("question.json")[..3].to_vec();
    let message = &mut frames[2]["message"];
    message["question"]["multi"] = json!(true);
    view(&frames)
}

#[test]
fn a_multi_select_press_ticks_its_option_until_the_card_changes() {
    let mut view = multi_question();
    press(&mut view, KeyCode::Char('1'));
    assert_eq!(view.model.open.as_deref(), Some("t1"));
    let ticks = |view: &mut ChatView| -> Vec<String> {
        drawn(view, 100, 30)
            .into_iter()
            .filter(|line| line.contains("[x]") || line.contains("[ ]"))
            .map(|line| line.trim().to_owned())
            .collect()
    };
    assert!(ticks(&mut view)[0].contains("[ ] Every manager"));
    view.model.outbox.clear();
    press(&mut view, KeyCode::Char('1'));
    // The router hears the press; the tick shows here, as the router only toasts it.
    assert_eq!(view.model.outbox[0]["type"], "press");
    let shown = ticks(&mut view);
    assert!(shown[0].contains("[x] Every manager"), "{shown:?}");
    assert!(shown[1].contains("[ ] One lead manager"), "{shown:?}");
    // Again, it clears.
    press(&mut view, KeyCode::Char('1'));
    assert!(ticks(&mut view)[0].contains("[ ] Every manager"));
    press(&mut view, KeyCode::Char('2'));
    assert!(ticks(&mut view)[1].contains("[x] One lead manager"));
    // A new page of the card starts from what the router says.
    let mut next = fixture("question.json")[3].clone();
    next["message"]["question"]["multi"] = json!(true);
    view.model.apply(Incoming::Frame(next));
    view.generation += 1;
    assert!(ticks(&mut view).iter().all(|line| line.contains("[ ]")));
}

#[test]
fn a_toast_goes_after_a_while_and_a_warning_stays_longer() {
    use std::time::{Duration, Instant};
    let mut view = view(&fixture("sync.json")[..1]);
    let start = Instant::now();
    view.model.toast = Some(("Deleted".into(), false));
    view.expire_toast(start);
    view.expire_toast(start + Duration::from_secs(3));
    assert!(view.model.toast.is_some());
    view.expire_toast(start + Duration::from_secs(4));
    assert!(view.model.toast.is_none());
    view.model.toast = Some(("Offline. Nothing was sent.".into(), true));
    view.expire_toast(start);
    view.expire_toast(start + Duration::from_secs(5));
    assert!(view.model.toast.is_some());
    // Another toast starts its own time.
    view.model.toast = Some(("Stopping".into(), false));
    view.expire_toast(start + Duration::from_secs(6));
    view.expire_toast(start + Duration::from_secs(9));
    assert!(view.model.toast.is_some());
    view.expire_toast(start + Duration::from_secs(10));
    assert!(view.model.toast.is_none());
}

#[test]
fn up_in_the_empty_box_recalls_this_chats_sent_messages() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.open_chat("t1");
    press(&mut view, KeyCode::Enter);
    typed(&mut view, "first");
    press(&mut view, KeyCode::Enter);
    typed(&mut view, "second");
    press(&mut view, KeyCode::Enter);
    press(&mut view, KeyCode::Up);
    assert_eq!(view.composer.text(), "second");
    press(&mut view, KeyCode::Up);
    assert_eq!(view.composer.text(), "first");
    // Another chat recalls only its own.
    view.open_chat("t2");
    view.focus = Focus::Composer;
    press(&mut view, KeyCode::Up);
    assert!(!view.composer.text().contains("first"));
}

#[test]
fn alt_shift_e_writes_the_message_in_the_editor_and_keeps_what_it_names() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.open_chat("t1");
    press(&mut view, KeyCode::Enter);
    typed(&mut view, "@");
    drawn(&mut view, 120, 30);
    press(&mut view, KeyCode::Tab);
    let named = view.composer.text().to_owned();
    assert_eq!(view.take_edit(), None);
    view.key(KeyEvent::new(
        KeyCode::Char('E'),
        KeyModifiers::ALT | KeyModifiers::SHIFT,
    ));
    assert_eq!(view.take_edit().as_deref(), Some(named.as_str()));
    assert_eq!(view.take_edit(), None);
    view.edited(Ok(Some(format!("{named}and more\non two lines"))));
    assert_eq!(
        view.composer.text(),
        format!("{named}and more\non two lines")
    );
    assert_eq!(view.composer.references().len(), 1);
    assert_eq!(view.focus, Focus::Composer);
    // An editor that failed leaves it, and says so.
    view.edited(Ok(None));
    assert!(view.composer.text().ends_with("on two lines"));
    assert!(
        view.model
            .toast
            .as_ref()
            .is_some_and(|(t, _)| t.contains("editor"))
    );
}

#[test]
fn a_draft_outlives_the_chooser_and_shows_on_its_row() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("state").join(drafts::FILE);
    {
        let mut view = view(&fixture("sync.json")[..1]);
        view.drafts = drafts::Drafts::at(path.clone());
        view.open_chat("t1");
        // A reply naming someone with @.
        drawn(&mut view, 120, 30);
        press(&mut view, KeyCode::Up);
        press(&mut view, KeyCode::Char('y'));
        assert!(view.composer.reply_to.is_some());
        typed(&mut view, "@");
        drawn(&mut view, 120, 30);
        press(&mut view, KeyCode::Tab);
        typed(&mut view, "half a thought");
        assert!(!view.composer.references().is_empty());
        // Closing the chooser keeps it.
    }
    let kept = drafts::Drafts::at(path.clone()).get("t1").cloned().unwrap();
    assert!(kept.text.ends_with("half a thought"), "{kept:?}");
    assert!(kept.reply_to.is_some(), "{kept:?}");
    assert_eq!(kept.mentions.len(), 1, "{kept:?}");
    let mut view = view(&fixture("sync.json")[..1]);
    view.drafts = drafts::Drafts::at(path.clone());
    view.rebuild();
    let screen = drawn(&mut view, 120, 20).join("\n");
    assert!(screen.contains("Draft: @"), "{screen}");
    view.open_chat("t1");
    assert_eq!(view.composer.text(), kept.text);
    // Its reply and what it named come back with it.
    assert_eq!(view.composer.reply_to, kept.reply_to);
    assert_eq!(view.composer.references().len(), 1);
    // Sent, it is no draft anywhere.
    press(&mut view, KeyCode::Enter);
    press(&mut view, KeyCode::Enter);
    assert!(drafts::Drafts::at(path).kept.is_empty());
}

fn queued(count: usize, paused: bool) -> ChatView {
    let mut frames = fixture("sync.json")[..1].to_vec();
    let items: Vec<Value> = (1..=count)
        .map(|n| json!({"id": format!("q{n}"), "text": format!("later {n}")}))
        .collect();
    frames[0]["queues"] = json!([{"topic": "t1", "items": items, "paused": paused}]);
    let mut view = view(&frames);
    view.open_chat("t1");
    view.model.outbox.clear();
    view
}

#[test]
fn the_queue_shows_how_many_wait_and_q_edits_moves_and_removes_them() {
    let mut view = queued(5, false);
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(screen.contains("Queued · later 1"), "{screen}");
    assert!(screen.contains("Queued · later 2"), "{screen}");
    assert!(!screen.contains("Queued · later 3"), "{screen}");
    assert!(
        screen.contains("+3 more queued · Q opens the queue"),
        "{screen}"
    );
    press(&mut view, KeyCode::Char('Q'));
    assert!(matches!(view.dialog, Some(Dialog::Queue(_))));
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(screen.contains("5. later 5"), "{screen}");
    let sent = |view: &mut ChatView| {
        let frame = view.model.outbox.pop().unwrap();
        view.model.outbox.clear();
        frame
    };
    press(&mut view, KeyCode::Down);
    press(&mut view, KeyCode::Char('d'));
    let frame = sent(&mut view);
    assert_eq!(
        (frame["action"].as_str(), frame["id"].as_str()),
        (Some("remove"), Some("q2"))
    );
    press(&mut view, KeyCode::Char('K'));
    let frame = sent(&mut view);
    assert_eq!(
        (frame["action"].as_str(), frame["index"].as_i64()),
        (Some("move"), Some(0))
    );
    press(&mut view, KeyCode::Char('e'));
    typed(&mut view, "!");
    // Esc leaves the edit, not the dialog.
    press(&mut view, KeyCode::Esc);
    assert!(view.model.outbox.is_empty());
    assert!(matches!(view.dialog, Some(Dialog::Queue(_))));
    press(&mut view, KeyCode::Char('e'));
    typed(&mut view, "!");
    press(&mut view, KeyCode::Enter);
    let frame = sent(&mut view);
    assert_eq!(frame["action"], "edit");
    assert_eq!(frame["text"], "later 1!");
    press(&mut view, KeyCode::Char('c'));
    assert_eq!(sent(&mut view)["action"], "clear");
    press(&mut view, KeyCode::Esc);
    assert!(view.dialog.is_none());
}

#[test]
fn a_stopped_queue_says_so_and_r_resumes_it() {
    let mut view = queued(1, true);
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(
        screen.contains("Queue stopped: a queued message was refused · Q to resume"),
        "{screen}"
    );
    press(&mut view, KeyCode::Char('Q'));
    press(&mut view, KeyCode::Char('r'));
    assert_eq!(view.model.outbox.last().unwrap()["action"], "resume");
    // What a restart dropped is queued again with a, or let go with x.
    view.model.chat.state.dropped.insert(
        "t1".into(),
        vec![vendetta_app_wire::QueueItem {
            id: "d1".into(),
            text: "lost one".into(),
        }],
    );
    view.generation += 1;
    press(&mut view, KeyCode::Esc);
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(
        screen.contains("1 lost in a restart · Q opens the queue"),
        "{screen}"
    );
    press(&mut view, KeyCode::Char('Q'));
    view.model.outbox.clear();
    press(&mut view, KeyCode::Char('a'));
    let frame = view.model.outbox.last().unwrap();
    assert_eq!(
        (frame["action"].as_str(), frame["text"].as_str()),
        (Some("add"), Some("lost one"))
    );
    assert!(!view.model.chat.state.dropped.contains_key("t1"));
}

#[test]
fn a_message_naming_an_agent_or_task_sends_its_references() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.open_chat("t1");
    press(&mut view, KeyCode::Enter);
    view.model.outbox.clear();
    typed(&mut view, "ask @");
    // The tasks are asked for once the box has an @.
    assert!(view.model.outbox.iter().any(|f| f["type"] == "tasks"));
    view.model.apply(Incoming::Frame(
        json!({"type": "tasks", "available": true, "tasks": [
            {"id": "task-1", "title": "Renew passport", "status": "pending", "project_ids": []},
            {"id": "task-2", "title": "Old one", "status": "done", "project_ids": []}
        ]}),
    ));
    let names: Vec<String> = view.mentionable().into_iter().map(|m| m.name).collect();
    assert_eq!(names[0], "Master");
    assert!(names.contains(&"Review".to_owned()), "{names:?}");
    assert!(names.contains(&"Renew passport".to_owned()));
    assert!(!names.contains(&"Old one".to_owned()));
    typed(&mut view, "revi");
    drawn(&mut view, 120, 30);
    press(&mut view, KeyCode::Enter);
    typed(&mut view, "about @renew");
    drawn(&mut view, 120, 30);
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.composer.text(), "ask @Review about @Renew passport ");
    view.model.outbox.clear();
    press(&mut view, KeyCode::Enter);
    let send = &view.model.outbox[0];
    assert_eq!(send["type"], "send");
    assert_eq!(
        send["mentions"],
        json!([{"kind": "agent", "id": "t2"}, {"kind": "task", "id": "task-1"}])
    );
}

#[test]
fn the_working_rows_time_counts_up_with_no_frame_arriving() {
    let started = 1_800_000_000_000_i64;
    let mut snapshot = fixture("sync.json").remove(0);
    let running = snapshot["topics"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|t| t["id"] == "t1")
        .unwrap();
    running["turn_started_ms"] = json!(started);
    let mut view = view(&[snapshot]);
    view.open_chat("t1");
    let icons = IconSet::detect(vendetta_protocol::Icons::Text);
    let working_at = |view: &mut ChatView, now: i64| {
        crate::test_support::rows(120, 30, |frame| {
            view.draw_chat(frame, frame.area(), &icons, now)
        })
        .into_iter()
        .find(|line| line.contains("Working ·"))
        .map(|line| line.trim().to_owned())
        .expect("the working row")
    };
    let first = working_at(&mut view, started + 5_000);
    assert!(first.ends_with("Working · 5s"), "{first}");
    let generation = view.generation;
    // The next second redraws it from the held chat, as the loop's wake does.
    let later = working_at(&mut view, started + 6_000);
    assert!(later.ends_with("Working · 6s"), "{later}");
    assert_eq!(view.generation, generation);
    // Within the second, the drawn transcript is kept.
    let kept = view.drawn.as_ref().unwrap().transcript.changes_at;
    assert_eq!(kept, Some(started + 7_000));
    working_at(&mut view, started + 6_500);
    assert_eq!(view.drawn.as_ref().unwrap().transcript.changes_at, kept);
}

#[test]
fn without_the_workers_turn_start_the_working_clock_counts_from_first_sight() {
    let started = 1_800_000_000_000_i64;
    let mut snapshot = fixture("sync.json").remove(0);
    let running = snapshot["topics"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|t| t["id"] == "t1")
        .unwrap();
    assert_eq!(running["state"], "running");
    running.as_object_mut().unwrap().remove("turn_started_ms");
    let mut view = view(&[snapshot]);
    view.open_chat("t1");
    let icons = IconSet::detect(vendetta_protocol::Icons::Text);
    let working_at = |view: &mut ChatView, now: i64| {
        crate::test_support::rows(120, 30, |frame| {
            view.draw_chat(frame, frame.area(), &icons, now)
        })
        .into_iter()
        .find(|line| line.contains("Working ·"))
        .map(|line| line.trim().to_owned())
        .expect("the working row")
    };
    working_at(&mut view, started);
    // Counted from when it was first drawn running, not from each frame.
    let later = working_at(&mut view, started + 3_000);
    assert!(later.ends_with("Working · 3s"), "{later}");
}

/// Sync's chats, with "Review" (t2) holding `count` agent notes ten minutes apart.
fn long_chat(count: usize) -> ChatView {
    let mut frames = fixture("sync.json")[..1].to_vec();
    let messages = frames[0]["messages"].as_array_mut().unwrap();
    for n in 1..=count {
        messages.push(
            json!({"format": "markdown", "from": "agent", "id": format!("{}", 5000 + n),
            "kind": "text", "text": format!("Note {n:03}"), "topic": "t2",
            "ts": 1_700_000_000_000i64 + n as i64 * 600_000}),
        );
    }
    let mut view = view(&frames);
    view.open_chat("t2");
    view
}

fn scrolled(view: &mut ChatView) -> usize {
    view.model.ui("t2").view.scroll
}

#[test]
fn selecting_after_scrolling_starts_from_what_shows() {
    let mut view = long_chat(40);
    drawn(&mut view, 80, 20);
    press(&mut view, KeyCode::PageUp);
    press(&mut view, KeyCode::PageUp);
    let screen = drawn(&mut view, 80, 20).join("\n");
    let scroll = scrolled(&mut view);
    assert!(scroll > 0);
    // Up picks the lowest message showing, where the reader is, and stays there.
    press(&mut view, KeyCode::Up);
    let selected = view.model.ui("t2").view.selected.clone().unwrap();
    let note = format!("Note {:03}", selected.parse::<usize>().unwrap() - 5000);
    assert!(screen.contains(&note), "{note} not in\n{screen}");
    assert_eq!(scrolled(&mut view), scroll);
    // Scrolled away again, Down starts from the highest showing.
    drawn(&mut view, 80, 20);
    press(&mut view, KeyCode::PageUp);
    press(&mut view, KeyCode::PageUp);
    let screen = drawn(&mut view, 80, 20).join("\n");
    press(&mut view, KeyCode::Down);
    let selected = view.model.ui("t2").view.selected.clone().unwrap();
    let note = format!("Note {:03}", selected.parse::<usize>().unwrap() - 5000);
    assert!(screen.contains(&note), "{note} not in\n{screen}");
}

#[test]
fn bound_half_page_keys_scroll_the_transcript_and_the_box_keeps_ctrl_u() {
    let mut view = long_chat(40);
    let keys: std::collections::BTreeMap<String, Vec<String>> = [
        ("halfPageUp", "Ctrl+u"),
        ("halfPageDown", "Ctrl+d"),
        ("lineUp", "Ctrl+y"),
    ]
    .into_iter()
    .map(|(id, key)| (id.to_owned(), vec![key.to_owned()]))
    .collect();
    view.keys = keymap::ChatKeys::new(&keys).unwrap();
    drawn(&mut view, 120, 20);
    assert_eq!(view.focus, Focus::Chat);
    let footer = drawn(&mut view, 200, 20).join("\n");
    assert!(footer.contains("Ctrl+U/Ctrl+D half page"), "{footer}");
    let ctrl =
        |view: &mut ChatView, c| view.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
    ctrl(&mut view, 'u');
    let half = scrolled(&mut view);
    assert!(half > 0);
    ctrl(&mut view, 'u');
    assert_eq!(scrolled(&mut view), half * 2);
    ctrl(&mut view, 'd');
    assert_eq!(scrolled(&mut view), half);
    ctrl(&mut view, 'y');
    assert_eq!(scrolled(&mut view), half + 1);
    press(&mut view, KeyCode::PageDown);
    assert_eq!(scrolled(&mut view), 0);
    // In the message box Ctrl+U deletes the line and scrolls nothing.
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.focus, Focus::Composer);
    typed(&mut view, "half a thought");
    ctrl(&mut view, 'u');
    assert!(view.composer.text().is_empty());
    assert_eq!(scrolled(&mut view), 0);
}

#[test]
fn the_wheel_scrolls_the_transcript_and_the_marker_says_what_is_below() {
    use crossterm::event::{MouseEvent, MouseEventKind};
    let mut view = long_chat(40);
    let screen = drawn(&mut view, 120, 20).join("\n");
    assert!(!screen.contains("· End"), "{screen}");
    let wheel = |kind, column| MouseEvent {
        kind,
        column,
        row: 10,
        modifiers: KeyModifiers::empty(),
    };
    // The list is on the left, the transcript on the right.
    view.mouse(wheel(MouseEventKind::ScrollUp, 100));
    assert_eq!(scrolled(&mut view), 3);
    let screen = drawn(&mut view, 120, 20).join("\n");
    assert!(screen.contains("↓ Newest · End"), "{screen}");
    view.mouse(wheel(MouseEventKind::ScrollDown, 100));
    assert_eq!(scrolled(&mut view), 0);
    let before = view.selected;
    view.mouse(wheel(MouseEventKind::ScrollUp, 2));
    assert_ne!(view.selected, before);
    assert_eq!(scrolled(&mut view), 0);
}

#[test]
fn hints_drop_whole_words_and_keep_help_last() {
    let hints = "↑↓ select · PgUp/PgDn scroll · Enter message · ? keys";
    assert_eq!(fit_hints(hints, 80), hints);
    assert_eq!(
        fit_hints(hints, 40),
        "↑↓ select · PgUp/PgDn scroll · ? keys"
    );
    assert_eq!(fit_hints(hints, 20), "↑↓ select · ? keys");
    assert_eq!(fit_hints(hints, 8), "? keys");
    assert_eq!(fit_hints(hints, 3), "");
}

/// Sync's chats, "Review" (t2) open with a reply holding code and links.
fn chat_with_reply(text: &str) -> ChatView {
    let mut frames = fixture("sync.json")[..1].to_vec();
    frames[0]["messages"].as_array_mut().unwrap().push(json!({
        "format": "markdown", "from": "agent", "id": "6001", "kind": "text", "text": text,
        "topic": "t2", "ts": 1_700_000_900_000i64}));
    let mut view = view(&frames);
    view.open_chat("t2");
    view
}

const REPLY: &str = "Done. See [the run](https://x.io/run) and https://y.io/raw.\n\n```sh\ncargo test\n```\n\n```\nsecond\n```";

#[test]
fn a_messages_actions_copy_its_text_code_and_links_and_open_them() {
    let message = vendetta_kit::models::Message::from_json(json!({
        "id": "1", "topic": "t", "from": "agent", "ts": 1, "kind": "text", "format": "markdown", "text": REPLY,
    }))
    .unwrap();
    let labels = |opens| -> Vec<String> {
        actions::entries(&message, opens)
            .into_iter()
            .map(|e| e.label)
            .collect()
    };
    assert_eq!(
        labels(true),
        [
            "Copy text",
            "Copy code · sh · cargo test",
            "Copy code · second",
            "Open link · x.io/run",
            "Copy link · x.io/run",
            "Open link · y.io/raw",
            "Copy link · y.io/raw",
            "Read in full",
            "Reply",
        ]
    );
    // Over SSH a link would open on the host: only copied.
    assert!(!labels(false).iter().any(|l| l.starts_with("Open")));
}

#[test]
fn naming_a_person_of_a_shared_chat_writes_a_note_for_its_people() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.model.chat.state.topics.get_mut("t1").unwrap().shares = vec![vendetta_app_wire::ShareTo {
        id: "s1".into(),
        name: "Ana".into(),
    }];
    view.open_chat("t1");
    press(&mut view, KeyCode::Enter);
    view.model.outbox.clear();
    typed(&mut view, "hi @");
    // The people are asked for once the box has an @, once per open.
    let ask = view
        .model
        .outbox
        .iter()
        .find(|f| f["type"] == "notes")
        .cloned()
        .expect("people asked");
    assert_eq!(ask["action"], "people");
    typed(&mut view, "a");
    assert_eq!(
        view.model
            .outbox
            .iter()
            .filter(|f| f["type"] == "notes")
            .count(),
        1
    );
    view.model.apply(Incoming::Frame(json!({
        "type": "notes_result", "request": ask["request"], "ok": true,
        "value": {"people": [{"name": "ana", "display_name": "Ana Ray"}]}
    })));
    let first = view.mentionable().into_iter().next().unwrap();
    assert_eq!((first.kind, first.name.as_str()), ("person", "Ana Ray"));
    drawn(&mut view, 120, 30);
    press(&mut view, KeyCode::Enter);
    typed(&mut view, "look");
    assert_eq!(view.composer.text(), "hi @Ana Ray look");
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(
        screen.contains(vendetta_kit::mentions::NOTE_WARNING),
        "{screen}"
    );
    // A reply holds it back: a note is no reply.
    view.composer.reply_to = Some(("5".into(), "quoted".into()));
    view.model.outbox.clear();
    press(&mut view, KeyCode::Enter);
    assert!(view.model.outbox.is_empty());
    assert_eq!(
        view.model.toast.as_ref().map(|t| t.0.as_str()),
        Some("Cancel the reply to send it as a note.")
    );
    view.composer.reply_to = None;
    press(&mut view, KeyCode::Enter);
    let note = view.model.outbox[0].clone();
    assert_eq!(
        (note["type"].as_str(), note["action"].as_str()),
        (Some("notes"), Some("add"))
    );
    assert_eq!(note["args"]["text"], "hi @Ana Ray look");
    assert_eq!(note["args"]["mentions"], json!(["ana"]));
    assert!(view.model.outbox.iter().all(|f| f["type"] != "send"));
    // Kept until Vendetta took it, then the box empties.
    assert_eq!(view.composer.text(), "hi @Ana Ray look");
    view.model.apply(Incoming::Frame(
        json!({"type": "notes_result", "request": note["request"], "ok": true, "value": {}}),
    ));
    view.settle(Changed::default());
    assert_eq!(view.composer.text(), "");
}

#[test]
fn an_open_message_menu_follows_its_message_and_closes_once_it_is_gone() {
    use vendetta_app_wire::Receipt;
    use vendetta_kit::models::Delivery;
    let mut view = view(&fixture("sync.json")[..1]);
    view.open_chat("t1");
    view.model.apply(Incoming::Link(Link::Waiting(5.0)));
    press(&mut view, KeyCode::Enter);
    typed(&mut view, "plant the beans");
    press(&mut view, KeyCode::Enter);
    let failed = view.model.chat.list("t1").last().unwrap().clone();
    assert_eq!(failed.delivery, Some(Delivery::Failed));
    view.menu = Some(actions::Menu {
        message: failed.id.clone(),
        entries: Vec::new(),
        at: 0,
    });
    view.refresh_menu();
    let labels = |view: &ChatView| -> Vec<String> {
        view.menu
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .map(|e| e.label.clone())
            .collect()
    };
    assert!(labels(&view).ends_with(&["Send again".to_owned(), "Discard".to_owned()]));
    view.menu.as_mut().unwrap().at = labels(&view).len() - 1;
    // What arrives changes the message: the menu offers what it offers now.
    let held = view
        .model
        .chat
        .state
        .messages
        .get_mut("t1")
        .unwrap()
        .last_mut()
        .unwrap();
    held.delivery = Some(Delivery::Accepted);
    held.receipt = Some(Receipt::Waiting);
    held.cancellable = true;
    view.settle(Changed {
        open: true,
        ..Changed::default()
    });
    let now = labels(&view);
    assert!(
        now.ends_with(&["Cancel · it is never sent".to_owned()]),
        "{now:?}"
    );
    assert!(!now.contains(&"Send again".to_owned()));
    assert_eq!(view.menu.as_ref().unwrap().at, 0);
    // Gone, as a discarded one: the menu closes rather than act on nothing.
    view.model.chat.state.messages.get_mut("t1").unwrap().pop();
    view.settle(Changed {
        open: true,
        ..Changed::default()
    });
    assert!(view.menu.is_none());
}

#[test]
fn own_messages_offer_send_now_cancel_send_again_and_discard() {
    use vendetta_kit::models::{Delivery, Message};
    let own = |delivery: Delivery, extra: serde_json::Value| {
        let mut value = json!({"id": "1", "topic": "t", "from": "owner", "ts": 1, "kind": "text",
                               "text": "plant the beans", "client_id": "c1", "format": "markdown"});
        for (key, field) in extra.as_object().unwrap() {
            value[key] = field.clone();
        }
        let mut message = Message::from_json(value).unwrap();
        message.delivery = Some(delivery);
        message
    };
    let model = super::model::Model::new(None);
    let labels = |message: &Message, working| -> Vec<String> {
        actions::own_entries(message, working, model.can_send_again(message))
            .into_iter()
            .map(|e| e.label)
            .collect()
    };
    let mut waiting = own(Delivery::Accepted, json!({"receipt": "waiting"}));
    waiting.cancellable = true;
    assert_eq!(
        labels(&waiting, true),
        [
            "Send now · stops the agent's turn",
            "Cancel · it is never sent"
        ]
    );
    // Send now only while the agent works.
    assert_eq!(labels(&waiting, false), ["Cancel · it is never sent"]);
    let failed = own(Delivery::Failed, json!({}));
    assert_eq!(labels(&failed, false), ["Send again", "Discard"]);
    let refused = own(Delivery::Rejected, json!({}));
    assert_eq!(labels(&refused, false), ["Send again"]);
    // Files this run no longer holds can't go again.
    let with_file = own(
        Delivery::Failed,
        json!({"kind": "document", "blobs": [{"id": "b", "mime": "text/plain", "size": 3}]}),
    );
    assert_eq!(labels(&with_file, false), ["Discard"]);
    let agent = Message::from_json(json!({
        "id": "2", "topic": "t", "from": "agent", "ts": 1, "kind": "text", "text": "ok", "format": "markdown"}))
    .unwrap();
    assert!(labels(&agent, true).is_empty());
}

#[test]
fn dot_picks_an_action_by_digit_and_shift_c_copies_the_message() {
    let mut view = chat_with_reply(REPLY);
    drawn(&mut view, 120, 30);
    // Nothing selected: the newest reply.
    press(&mut view, KeyCode::Char('.'));
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(screen.contains("2 Copy code · sh · cargo test"), "{screen}");
    press(&mut view, KeyCode::Char('2'));
    assert_eq!(view.copied, ["cargo test"]);
    assert!(view.menu.is_none());
    view.key(KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT));
    assert_eq!(view.copied[1], REPLY);
    // Read in full: the text as sent, over the whole view, until Esc.
    press(&mut view, KeyCode::Char('.'));
    press(&mut view, KeyCode::Up);
    press(&mut view, KeyCode::Up);
    press(&mut view, KeyCode::Down);
    for _ in 0..7 {
        press(&mut view, KeyCode::Down);
    }
    press(&mut view, KeyCode::Up);
    press(&mut view, KeyCode::Enter);
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(
        screen.contains("```sh") && screen.contains("[the run](https://x.io/run)"),
        "{screen}"
    );
    assert!(
        !screen.contains("Fix it"),
        "the list shows beside it:\n{screen}"
    );
    press(&mut view, KeyCode::Esc);
    assert!(view.reader.is_none());
}

#[test]
fn find_selects_the_newest_match_and_n_goes_older() {
    let mut view = long_chat(40);
    drawn(&mut view, 120, 20);
    press(&mut view, KeyCode::Char('f'));
    typed(&mut view, "note 01");
    let screen = drawn(&mut view, 120, 20).join("\n");
    assert!(screen.contains("Find note 01"), "{screen}");
    press(&mut view, KeyCode::Enter);
    let screen = drawn(&mut view, 120, 20).join("\n");
    assert!(screen.contains("1 of 10"), "{screen}");
    assert_eq!(view.model.ui("t2").view.selected.as_deref(), Some("5019"));
    assert!(screen.contains("Note 019"), "{screen}");
    press(&mut view, KeyCode::Char('n'));
    let screen = drawn(&mut view, 120, 20).join("\n");
    assert_eq!(view.model.ui("t2").view.selected.as_deref(), Some("5018"));
    assert!(
        screen.contains("2 of 10") && screen.contains("Note 018"),
        "{screen}"
    );
    press(&mut view, KeyCode::Char('N'));
    assert_eq!(view.model.ui("t2").view.selected.as_deref(), Some("5019"));
    press(&mut view, KeyCode::Esc);
    assert!(view.find.is_none());
    assert_eq!(view.model.open.as_deref(), Some("t2"));
}

#[test]
fn tab_opens_the_next_chat_needing_the_owner_and_says_when_none_does() {
    let mut view = view(&fixture("sync.json")[..1]);
    let state = |view: &mut ChatView, id: &str, state: AgentState| {
        view.model.chat.state.topics.get_mut(id).unwrap().state = state;
    };
    for id in ["t1", "t2"] {
        state(&mut view, id, AgentState::Idle);
    }
    view.model.chat.state.topics.get_mut("t0").unwrap().muted = true;
    state(&mut view, "t1", AgentState::Approval);
    state(&mut view, "t2", AgentState::Question);
    view.rebuild();
    // In the list's order, which puts what needs the owner first.
    let order: Vec<String> = view
        .rows
        .iter()
        .filter_map(list::Row::topic)
        .filter(|t| ["t1", "t2"].contains(t))
        .map(str::to_owned)
        .collect();
    let (first, second) = (order[0].clone(), order[1].clone());
    // A search hiding them still finds them.
    press(&mut view, KeyCode::Char('/'));
    typed(&mut view, "zzz");
    press(&mut view, KeyCode::Esc);
    view.filter.query = "zzz".into();
    view.rebuild();
    view.focus = Focus::List;
    press(&mut view, KeyCode::Tab);
    assert_eq!(view.model.open.as_deref(), Some(first.as_str()));
    assert!(view.filter.query.is_empty());
    press(&mut view, KeyCode::Tab);
    assert_eq!(view.model.open.as_deref(), Some(second.as_str()));
    view.key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
    assert_eq!(view.model.open.as_deref(), Some(first.as_str()));
    // Answered: nothing else needs the owner.
    state(&mut view, &second, AgentState::Idle);
    press(&mut view, KeyCode::Tab);
    assert_eq!(view.model.open.as_deref(), Some(first.as_str()));
    assert_eq!(
        view.model.toast.as_ref().map(|(words, _)| words.as_str()),
        Some("Nothing else needs you.")
    );
}

#[test]
fn chats_off_reads_where_to_connect_again_and_says_so_plainly() {
    let mut view = view(&fixture("sync.json")[..1]);
    let (sender, receiver) = mpsc::channel();
    view.start = Start::Planning(receiver);
    sender
        .send(Plan::Failed(
            "Could not pair with the app plugin: service_refused: owner_only: its terminal is hidden"
                .into(),
        ))
        .unwrap();
    assert!(view.poll());
    let screen = drawn(&mut view, 100, 12).join("\n");
    assert!(
        screen.contains("this chooser's window is hidden"),
        "{screen}"
    );
    assert!(screen.contains("Trying again"), "{screen}");
    assert!(!screen.contains("owner_only"), "{screen}");
    // Ctrl+R reads again at once, without waiting for the next try.
    view.key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
    let Start::Off(off) = &mut view.start else {
        panic!("Chats left Off");
    };
    assert!(off.again.is_some());
    // The next read's answer is taken as the first was.
    let (sender, receiver) = mpsc::channel();
    off.again = Some(receiver);
    sender.send(Plan::Off(session::APP_OFF.to_owned())).unwrap();
    assert!(view.poll());
    let Start::Off(off) = &view.start else {
        panic!("Chats left Off");
    };
    assert_eq!(off.why, session::APP_OFF);
    assert!(off.again.is_none());
}

#[test]
fn rows_say_a_chats_last_words_beneath_it_and_beside_it_when_crowded() {
    let mut view = view(&fixture("sync.json")[..1]);
    let tall = drawn(&mut view, 100, 30);
    let at = tall
        .iter()
        .position(|line| line.contains("Review"))
        .unwrap_or_else(|| panic!("{tall:#?}"));
    assert!(tall[at + 1].contains("Reviewed"), "{tall:#?}");
    // Short of room: on the row's own line.
    let short = drawn(&mut view, 200, 9);
    let row = short
        .iter()
        .find(|line| line.contains("Review"))
        .unwrap_or_else(|| panic!("{short:#?}"));
    assert!(row.contains("· Reviewed"), "{row}");
    // A draft left there shows on its line in their place.
    view.open_chat("t2");
    press(&mut view, KeyCode::Enter);
    typed(&mut view, "check the tests");
    press(&mut view, KeyCode::Esc);
    press(&mut view, KeyCode::Esc);
    assert!(view.model.open.is_none());
    let tall = drawn(&mut view, 100, 30);
    let at = tall
        .iter()
        .position(|line| line.contains("Review"))
        .unwrap();
    assert!(tall[at].contains("Draft: check the tests"), "{tall:#?}");
    assert!(!tall[at + 1].contains("Reviewed"), "{tall:#?}");
}

#[test]
fn an_empty_chat_and_no_chat_open_say_what_to_do() {
    let mut view = view(&fixture("sync.json")[..1]);
    let screen = drawn(&mut view, 120, 20).join("\n");
    assert!(screen.contains("No chat open"), "{screen}");
    assert!(screen.contains("Tab the next needing you"), "{screen}");
    // Resumed (t3) has no messages.
    view.model.chat.state.topics.get_mut("t3").unwrap().start = None;
    view.open_chat("t3");
    let screen = drawn(&mut view, 120, 20).join("\n");
    assert!(screen.contains("No messages yet"), "{screen}");
    assert!(screen.contains("Send a prompt to start."), "{screen}");
    // A chat with messages shows them, never the note.
    view.open_chat("t2");
    let screen = drawn(&mut view, 120, 20).join("\n");
    assert!(!screen.contains("No messages yet"), "{screen}");
}

#[test]
fn the_footer_keeps_its_help_key_and_the_title_counts_what_waits() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.model.chat.state.topics.get_mut("t2").unwrap().state = AgentState::Question;
    for width in [60, 80, 140] {
        let screen = drawn(&mut view, width, 12);
        let footer = screen.last().unwrap().trim_end();
        assert!(footer.ends_with("? keys"), "{width}: {footer:?}");
        assert!(footer.starts_with("1–9 open"), "{width}: {footer:?}");
    }
    let screen = drawn(&mut view, 140, 12);
    assert!(screen[0].contains("1 need you"), "{:?}", screen[0]);
    // t1's reply waits unread; t2's question counts as needing you instead.
    assert!(screen[0].contains("unread"), "{:?}", screen[0]);
}

#[test]
fn alt_period_lists_the_chats_actions_and_each_acts_as_in_the_apps() {
    let mut view = view(&fixture("sync.json")[..1]);
    let alt_period = KeyEvent::new(KeyCode::Char('.'), KeyModifiers::ALT);
    // A plugin's chat menu item, as the app's `ui` frame lists it.
    view.model.apply(Incoming::Frame(
        json!({"type": "ui", "version": 1, "contributions": [
            {"plugin": "dashboard", "id": "pin", "slot": "chat_menu", "label": "Pin to board",
                "on": {"action": "pin"}},
        ]}),
    ));
    view.open_chat("t2");
    view.key(alt_period);
    let labels: Vec<String> = view
        .chat_menu
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .map(|e| e.label.clone())
        .collect();
    assert_eq!(
        labels,
        [
            "Search in chat",
            "Pin",
            "Mute",
            "Keep",
            "Make Ephemeral",
            "Usage & context…",
            "View terminal",
            "Rename",
            "Change picture…",
            "Managers…",
            "Pin to board",
            "Restart",
            "Stop agent",
            "Delete agent and chat"
        ]
    );
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(screen.contains("This chat · 1–9 or ↑↓ Enter"), "{screen}");
    // 3 mutes it as the apps do.
    view.model.outbox.clear();
    press(&mut view, KeyCode::Char('3'));
    assert!(view.chat_menu.is_none());
    let sent = view.model.outbox.clone();
    assert!(
        sent.iter().any(|f| f["type"] == "agents"
            && f["action"] == "mute"
            && f["args"] == json!({"topic": "t2", "muted": true})),
        "{sent:?}"
    );
    // ↓ to the plugin's item and Enter: its ui_action, with this chat.
    view.key(alt_period);
    for _ in 0..10 {
        press(&mut view, KeyCode::Down);
    }
    press(&mut view, KeyCode::Enter);
    let sent = view.model.outbox.clone();
    assert!(
        sent.iter().any(|f| f["type"] == "ui_action"
            && f["plugin"] == "dashboard"
            && f["node"] == "pin"
            && f["context"] == json!({"topic": "t2"})),
        "{sent:?}"
    );
    // Its reply's notice shows, and a page it names opens.
    let request = sent.last().unwrap()["request"].clone();
    view.model.apply(Incoming::Frame(
        json!({"type": "ui_action_result", "request": request,
        "ok": true, "notice": "Pinned", "on": {"page": "board"}}),
    ));
    assert_eq!(
        view.model.toast.as_ref().map(|t| t.0.as_str()),
        Some("Pinned")
    );
    assert_eq!(
        view.take_follow(),
        Some(("dashboard".into(), "board".into()))
    );
    // Delete asks first; Esc closes the menu untouched.
    view.key(alt_period);
    press(&mut view, KeyCode::End);
    press(&mut view, KeyCode::Enter);
    assert!(matches!(view.dialog, Some(Dialog::Delete { .. })));
    press(&mut view, KeyCode::Esc);
    view.key(alt_period);
    press(&mut view, KeyCode::Esc);
    assert!(view.chat_menu.is_none() && view.dialog.is_none());
}

#[test]
fn the_masters_and_a_running_managers_menus_differ_as_the_apps() {
    let mut view = view(&fixture("sync.json")[..1]);
    let alt_period = KeyEvent::new(KeyCode::Char('.'), KeyModifiers::ALT);
    view.open_chat("t0");
    view.key(alt_period);
    let master: Vec<String> = view
        .chat_menu
        .take()
        .unwrap()
        .entries
        .into_iter()
        .map(|e| e.label)
        .collect();
    for never in ["Keep", "Rename", "Delete agent and chat", "Make Ephemeral"] {
        assert!(!master.iter().any(|l| l == never), "{never}: {master:?}");
    }
    // A running manager: Interrupt first, its team's model, and Stop Managing.
    view.model.chat.state.topics.get_mut("t1").unwrap().manager = true;
    view.open_chat("t1");
    view.key(alt_period);
    let menu = view.chat_menu.take().unwrap();
    let labels: Vec<String> = menu.entries.iter().map(|e| e.label.clone()).collect();
    assert_eq!(labels[1], "Interrupt", "{labels:?}");
    assert!(
        labels.iter().any(|l| l == "Team model & effort…")
            && labels.iter().any(|l| l == "Stop Managing")
    );
    // Team model & effort is the switcher's dialog, for this agent.
    view.chat_menu = Some(menu);
    let at = labels
        .iter()
        .position(|l| *l == "Team model & effort…")
        .unwrap();
    view.chat_menu.as_mut().unwrap().at = at;
    assert!(matches!(
        press(&mut view, KeyCode::Enter),
        Outcome::TeamChoices { .. }
    ));
    // Stop Managing asks, then releases the team.
    view.key(alt_period);
    let at = labels.iter().position(|l| *l == "Stop Managing").unwrap();
    view.chat_menu.as_mut().unwrap().at = at;
    press(&mut view, KeyCode::Enter);
    assert!(matches!(view.dialog, Some(Dialog::Confirm { .. })));
    view.model.outbox.clear();
    press(&mut view, KeyCode::Enter);
    let sent = view.model.outbox.clone();
    assert!(
        sent.iter()
            .any(|f| f["action"] == "release" && f["args"] == json!({"topics": ["t1"]})),
        "{sent:?}"
    );
}

#[test]
fn g_then_a_plugin_pages_letter_opens_it_and_help_lists_it() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.model.apply(Incoming::Frame(json!({"type": "ui", "version": 1, "contributions": [
        {"plugin": "dashboard", "id": "board", "slot": "nav", "label": "Board", "home": true, "on": {"page": "board"}},
        {"plugin": "resources", "id": "res", "slot": "nav", "label": "Resources", "key": "F", "letter": "f", "on": {"page": "resources"}},
    ]})));
    let navs = view.nav_letters();
    assert_eq!(navs.len(), 1, "{navs:?}");
    // The worker's letter, though `f` alone finds in the chat here.
    assert_eq!(navs[0].letter, 'f');
    assert!(matches!(
        press(&mut view, KeyCode::Char('g')),
        Outcome::Stay
    ));
    match press(&mut view, KeyCode::Char('f')) {
        Outcome::Page { plugin, page } => {
            assert_eq!((plugin.as_str(), page.as_str()), ("resources", "resources"))
        }
        other => panic!("{other:?}"),
    }
    // Alone, `f` still finds in the chat; after `g`, a letter no page has says so.
    assert!(matches!(
        press(&mut view, KeyCode::Char('g')),
        Outcome::Stay
    ));
    assert!(matches!(
        press(&mut view, KeyCode::Char('x')),
        Outcome::Stay
    ));
    assert!(
        view.model
            .toast
            .as_ref()
            .is_some_and(|(text, _)| text == "No plugin page has x."),
        "{:?}",
        view.model.toast
    );
    view.help = true;
    let screen = drawn(&mut view, 200, 120).join("\n");
    assert!(
        screen.contains("PLUGIN PAGES") && screen.contains("g f") && screen.contains("Resources"),
        "{screen}"
    );
}

/// The chat menu's entry `label` on chat `topic`, picked.
fn pick_from_menu(view: &mut ChatView, topic: &str, label: &str) -> Outcome {
    view.open_chat(topic);
    view.key(KeyEvent::new(KeyCode::Char('.'), KeyModifiers::ALT));
    let menu = view.chat_menu.as_mut().expect("the menu opens");
    menu.at = menu
        .entries
        .iter()
        .position(|e| e.label == label)
        .unwrap_or_else(|| panic!("no {label} in {:?}", menu.entries));
    press(view, KeyCode::Enter)
}

#[test]
fn restart_asks_first_and_again_with_force_when_the_agent_is_busy() {
    let mut view = view(&fixture("sync.json")[..1]);
    pick_from_menu(&mut view, "t2", "Restart");
    assert!(
        matches!(&view.dialog, Some(Dialog::Confirm { title, .. }) if title.starts_with("Restart"))
    );
    assert!(
        !view.model.outbox.iter().any(|f| f["action"] == "restart"),
        "nothing goes before the confirmation: {:?}",
        view.model.outbox
    );
    press(&mut view, KeyCode::Enter);
    let sent = view.model.outbox.last().unwrap().clone();
    assert_eq!(sent["action"], "restart");
    assert_eq!(sent["args"], json!({"topic": "t2"}));
    // Refused as busy: Force restart asks, and sends force.
    let mut changed = model::Changed::default();
    view.absorb(
        Incoming::Frame(
            json!({"type": "agents_result", "request": sent["request"], "action": "restart",
            "ok": false, "message": "busy: It is in a turn"}),
        ),
        &mut changed,
    );
    view.settle(changed);
    assert!(
        matches!(&view.dialog, Some(Dialog::Confirm { title, .. }) if title == "Force restart?")
    );
    view.model.outbox.clear();
    press(&mut view, KeyCode::Char('y'));
    assert_eq!(
        view.model.outbox[0]["args"],
        json!({"topic": "t2", "force": true})
    );
}

#[test]
fn pin_puts_the_chat_first_and_picture_and_managers_send_as_the_apps() {
    let mut view = view(&fixture("sync.json")[..1]);
    let first_chat = |view: &ChatView| {
        view.rows
            .iter()
            .filter_map(list::Row::topic)
            .find(|t| *t != "t0")
            .map(str::to_owned)
    };
    pick_from_menu(&mut view, "t3", "Pin");
    assert_eq!(view.model.pins, ["t3"]);
    assert_eq!(first_chat(&view).as_deref(), Some("t3"), "{:?}", view.rows);
    pick_from_menu(&mut view, "t3", "Unpin");
    assert!(view.model.pins.is_empty());
    // An emoji sets the picture; an empty field removes it.
    pick_from_menu(&mut view, "t2", "Change picture…");
    assert!(matches!(view.dialog, Some(Dialog::Picture { .. })));
    view.model.outbox.clear();
    typed(&mut view, "🦊");
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.model.outbox[0]["action"], "avatar");
    assert_eq!(
        view.model.outbox[0]["args"],
        json!({"topic": "t2", "emoji": "🦊"})
    );
    pick_from_menu(&mut view, "t2", "Change picture…");
    view.model.outbox.clear();
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.model.outbox[0]["args"], json!({"topic": "t2"}));
    // Managers: never the Master or itself; Space checks, Enter saves.
    pick_from_menu(&mut view, "t2", "Managers…");
    let Some(Dialog::Managers(managers)) = &view.dialog else {
        panic!("{:?}", view.dialog)
    };
    let rows = managers.rows(&view.model);
    assert!(
        !rows.contains(&"t0".to_owned()) && !rows.contains(&"t2".to_owned()),
        "{rows:?}"
    );
    typed(&mut view, "fix");
    press(&mut view, KeyCode::Char(' '));
    view.model.outbox.clear();
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.model.outbox[0]["action"], "managers");
    assert_eq!(
        view.model.outbox[0]["args"],
        json!({"topic": "t2", "managers": ["t1"]})
    );
    assert!(view.dialog.is_none());
}

#[test]
fn a_picture_file_goes_as_it_is_within_the_servers_limits() {
    let dir = std::env::temp_dir().join(format!("vt-picture-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let small = dir.join("small.png");
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 4, 4);
        encoder.set_color(png::ColorType::Rgb);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&[0; 48])
            .unwrap();
    }
    std::fs::write(&small, &png).unwrap();
    let args = chat_actions::picture_args("t2", small.to_str().unwrap()).unwrap();
    assert_eq!(args["mime"], "image/png");
    assert!(args["image"].as_str().is_some_and(|i| !i.is_empty()));
    let big = dir.join("big.png");
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 2000, 1);
        encoder.set_color(png::ColorType::Grayscale);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&[0; 2000])
            .unwrap();
    }
    std::fs::write(&big, &png).unwrap();
    let refused = chat_actions::picture_args("t2", big.to_str().unwrap()).unwrap_err();
    assert!(refused.contains("2000×1"), "{refused}");
    assert!(chat_actions::picture_args("t2", "no such thing").is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn usage_reads_the_agent_and_switches_its_model_and_effort_as_the_apps() {
    let mut view = view(&fixture("sync.json")[..1]);
    pick_from_menu(&mut view, "t2", "Usage & context…");
    assert!(matches!(&view.dialog, Some(Dialog::Usage(_))));
    let asked = view.model.outbox.last().unwrap().clone();
    assert_eq!(asked["action"], "info");
    assert_eq!(asked["args"], json!({"topic": "t2"}));
    let mut changed = model::Changed::default();
    view.absorb(
        Incoming::Frame(
            json!({"type": "agents_result", "request": asked["request"], "action": "info",
            "ok": true, "value": {"provider": "claude", "supported": true,
                "model": {"id": "opus", "name": "Opus (latest)", "effort": "high"},
                "context": {"used": 713_000, "window": 1_000_000},
                "session": {"input": 1200, "output": 3400, "responses": 7},
                "limits": [{"name": "Weekly", "used_percent": 41.6}]}}),
        ),
        &mut changed,
    );
    let screen = drawn(&mut view, 120, 50).join("\n");
    for shown in [
        "Opus (latest)",
        "high effort",
        "713k of 1M tokens · 71%",
        "Weekly",
        "42% used",
        "m switch model",
    ] {
        assert!(screen.contains(shown), "{shown} in {screen}");
    }
    // m, the second model, Enter: only the model goes.
    press(&mut view, KeyCode::Char('m'));
    press(&mut view, KeyCode::Down);
    press(&mut view, KeyCode::Enter);
    let sent = view.model.outbox.last().unwrap().clone();
    assert_eq!(sent["action"], "set_choice");
    assert_eq!(sent["args"], json!({"topic": "t2", "model": "sonnet"}));
    view.absorb(
        Incoming::Frame(
            json!({"type": "agents_result", "request": sent["request"], "action": "set_choice",
            "ok": true, "value": {"model": "sonnet", "queued": true, "saved": true}}),
        ),
        &mut changed,
    );
    assert_eq!(
        view.model.toast.as_ref().map(|(t, _)| t.as_str()),
        Some("Switches to Sonnet (latest) when this turn ends")
    );
    // The figures are read again once it took.
    assert_eq!(view.model.outbox.last().unwrap()["action"], "info");
    // e picks an effort.
    press(&mut view, KeyCode::Char('e'));
    press(&mut view, KeyCode::Enter);
    let sent = view.model.outbox.last().unwrap().clone();
    assert_eq!(sent["args"], json!({"topic": "t2", "effort": "low"}));
    press(&mut view, KeyCode::Esc);
    assert!(view.dialog.is_none());
}

#[test]
fn back_flips_between_the_last_two_chats() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.open_chat("t1");
    view.open_chat("t2");
    press(&mut view, KeyCode::Backspace);
    assert_eq!(view.model.open.as_deref(), Some("t1"));
    view.key(KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
    assert_eq!(view.model.open.as_deref(), Some("t2"));
    // Closed, a chat is the one Back opens again.
    view.close_chat();
    press(&mut view, KeyCode::Backspace);
    assert_eq!(view.model.open.as_deref(), Some("t2"));
}

#[test]
fn the_lists_order_holds_still_just_after_a_key_in_it() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.focus = Focus::List;
    let listed = view.rows.clone();
    assert!(listed.len() > 1, "{listed:?}");
    // As if a send moved the chats while the owner was choosing a digit.
    let mut shown = listed.clone();
    shown.reverse();
    view.rows = shown.clone();
    press(&mut view, KeyCode::Char('j'));
    view.relist();
    assert_eq!(view.rows, shown);
    assert!(view.held);
    // After the pause, the next poll lists them as they are.
    view.list_key_at = Some(std::time::Instant::now() - hold());
    assert!(view.poll());
    assert_eq!(view.rows, listed);
    assert!(!view.held);
}

#[test]
fn esc_drops_a_reply_first_then_leaves_the_box() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.open_chat("t1");
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.focus, Focus::Composer);
    typed(&mut view, "sure");
    view.composer.reply_to = Some(("m1".into(), "The plan has three parts".into()));
    let screen = drawn(&mut view, 120, 30).join("\n");
    // The quote shows once, with its way out.
    assert_eq!(
        screen.matches("The plan has three parts").count(),
        1,
        "{screen}"
    );
    assert!(
        screen.contains("↩ Replying to The plan has three parts · Esc cancels"),
        "{screen}"
    );
    press(&mut view, KeyCode::Esc);
    assert_eq!(view.composer.reply_to, None);
    assert_eq!(view.focus, Focus::Composer);
    assert_eq!(view.composer.text(), "sure");
    press(&mut view, KeyCode::Esc);
    assert_eq!(view.focus, Focus::Chat);
}

#[test]
fn a_cards_answer_in_words_quotes_the_question_and_gives_the_card_back_the_keys() {
    let mut view = view(&fixture("question.json")[..3]);
    press(&mut view, KeyCode::Char('1'));
    assert_eq!(view.model.open.as_deref(), Some("t1"));
    drawn(&mut view, 100, 30);
    // Other / custom is the card's third button.
    press(&mut view, KeyCode::Char('3'));
    assert_eq!(view.focus, Focus::Composer);
    assert_eq!(
        view.composer.reply_to,
        Some(("201".to_owned(), "Who hears about it?".to_owned()))
    );
    let screen = drawn(&mut view, 100, 30).join("\n");
    assert!(screen.contains("› Your answer"), "{screen}");
    typed(&mut view, "Only me");
    press(&mut view, KeyCode::Enter);
    // The card's next step takes digits again.
    assert_eq!(view.focus, Focus::Chat);
    assert!(!view.composer.answering);
}

#[test]
fn ctrl_c_with_text_in_the_box_clears_it_first() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.open_chat("t1");
    press(&mut view, KeyCode::Enter);
    typed(&mut view, "half a thought");
    assert!(view.clear_box());
    assert_eq!(view.composer.text(), "");
    // Ctrl+Z brings it back; with the box empty, Ctrl+C is the chooser's quit.
    view.key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
    assert_eq!(view.composer.text(), "half a thought");
    view.composer.set_text("");
    assert!(!view.clear_box());
}

#[test]
fn another_workers_chat_on_a_worker_is_read_only() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.model.apply(Incoming::Frame(
        json!({"type": "ui", "version": 1, "contributions": [
            {"plugin": "dashboard", "id": "pin", "slot": "chat_menu", "label": "Pin to board",
                "on": {"action": "pin"}},
        ]}),
    ));
    let mut endpoints =
        vendetta_kit::connect::Endpoints::new("ws://127.0.0.1:1/v1", Default::default());
    endpoints.serving(Some("w1"));
    view.model
        .apply(Incoming::Endpoint(session::Reach(endpoints.clone())));
    view.model.chat.state.topics.get_mut("t1").unwrap().worker =
        Some(vendetta_app_wire::TopicWorker {
            id: "w2".into(),
            name: "pi".into(),
        });
    view.open_chat("t1");
    view.open_chat_menu();
    let acts: Vec<_> = view
        .chat_menu
        .take()
        .unwrap()
        .entries
        .into_iter()
        .map(|e| e.act)
        .collect();
    use chat_actions::Act;
    assert!(
        acts.iter().all(|act| matches!(
            act,
            Act::Find | Act::Pin(_) | Act::Mute(_) | Act::Read | Act::Usage
        )),
        "{acts:?}"
    );
    // Ctrl+X says why, and nothing goes.
    view.model.outbox.clear();
    view.stop("t1");
    assert_eq!(
        view.model.toast.take().map(|t| t.0),
        Some(endpoints.unreachable_note("pi"))
    );
    assert!(view.dialog.is_none());
    assert!(view.model.outbox.is_empty());
}
