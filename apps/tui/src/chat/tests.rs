//! The Chats view's keys and list, over a model fed fixture frames, and the
//! link against a WebSocket server of the test's own.
use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::{Value, json};
use session::{Credentials, Incoming, Settings};
use std::path::Path;
use vendetta_kit::models::AgentState;
use vendetta_protocol::Icons;
use vendetta_ui_common::icons::{Icon, IconSet};

pub(crate) fn fixture(name: &str) -> Vec<Value> {
    let path = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../../fixtures/app")
        .join(name);
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    raw["frames"].as_array().unwrap().clone()
}

pub(crate) fn view(frames: &[Value]) -> ChatView {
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
    view.answer_guard = std::time::Duration::ZERO;
    view.here = true;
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
            list::Row::Chat { topic, depth, .. } => format!("{depth} {topic}"),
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
    // Read as it shows, not before.
    assert!(!reads(&view, "t2"));
    drawn(&mut view, 120, 30);
    assert!(reads(&view, "t2"));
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
    let rows = crate::test_support::rows(width, height, |frame| {
        view.draw(frame, frame.area(), &icons, false, None)
    });
    view.look(false);
    rows
}

/// Whether the view asked to mark `topic` read.
fn reads(view: &ChatView, topic: &str) -> bool {
    let mut sent = view.model.outbox.iter();
    sent.any(|f| f["type"] == "read" && f["topic"] == topic)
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
    drawn(&mut view, 120, 30);
    view.model.outbox.clear();
    let reply = frames
        .iter()
        .find(|f| f["type"] == "message" && f["message"]["topic"] == "t1")
        .unwrap();
    let mut changed = model::Changed::default();
    view.absorb(Incoming::Frame(reply.clone()), &mut changed);
    view.settle(changed);
    assert!(reads(&view, "t1"), "{:?}", view.model.outbox);
}

#[test]
fn a_reply_to_an_open_chat_nobody_looks_at_stays_unread_until_they_do() {
    let frames = fixture("sync.json");
    let reply = frames
        .iter()
        .find(|f| f["type"] == "message" && f["message"]["topic"] == "t1")
        .unwrap();
    // The chat is open behind another screen, or its owner is away.
    for away in [(|view| view.off_screen()) as fn(&mut ChatView), |view| {
        view.set_here(false)
    }] {
        let mut view = view(&frames[..1]);
        press(&mut view, KeyCode::Char('2'));
        drawn(&mut view, 120, 30);
        assert!(reads(&view, "t1"), "opened and seen");
        view.model.outbox.clear();
        away(&mut view);
        let mut changed = model::Changed::default();
        view.absorb(Incoming::Frame(reply.clone()), &mut changed);
        view.settle(changed);
        view.look(false);
        assert!(!reads(&view, "t1"), "{:?}", view.model.outbox);
        assert!(view.model.unread("t1") > 0);
        // Back: read at once.
        view.set_here(true);
        drawn(&mut view, 120, 30);
        assert!(reads(&view, "t1"), "{:?}", view.model.outbox);
        assert_eq!(view.model.unread("t1"), 0);
    }
}

#[test]
fn a_window_enlarged_until_all_shows_reads_the_chat() {
    let frames = fixture("sync.json");
    let mut view = view(&frames[..1]);
    press(&mut view, KeyCode::Char('2'));
    drawn(&mut view, 120, 12);
    view.model.chats.get_mut("t1").unwrap().view.scroll = 1;
    view.model.outbox.clear();
    let is_reply = |f: &&Value| f["type"] == "message" && f["message"]["topic"] == "t1";
    let reply = frames.iter().find(is_reply).unwrap();
    let mut changed = model::Changed::default();
    view.absorb(Incoming::Frame(reply.clone()), &mut changed);
    view.settle(changed);
    drawn(&mut view, 120, 12);
    assert!(!reads(&view, "t1"), "scrolled up, it stays unread");
    drawn(&mut view, 120, 200);
    assert!(reads(&view, "t1"), "{:?}", view.model.outbox);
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
    drawn(&mut view, 120, 30);
    view.model.outbox.clear();
    view.key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(view.model.outbox.is_empty());
    assert!(matches!(view.dialog, Some(Dialog::Stop { .. })));
    // The dialog is as tall as its words: no empty rows below its keys.
    let screen = drawn(&mut view, 100, 30);
    let top = screen.iter().position(|l| l.contains(" Stop ")).unwrap();
    let keys = screen
        .iter()
        .position(|l| l.contains("Enter or y stop · Esc cancel"))
        .unwrap();
    assert_eq!(keys - top, 3, "{screen:#?}");
    assert!(screen[keys + 2].trim().is_empty(), "{screen:#?}");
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
    drawn(&mut view, 120, 30);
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
    assert_eq!(view.model.outbox[1]["args"]["waits"], true);
}

#[test]
fn stop_restart_and_delete_say_when_the_agents_turn_goes_on() {
    const WHY: &str = "Its turn may go on.";
    for (action, said) in [
        ("stop", WHY.to_owned()),
        ("restart", format!("Restarted Audit. {WHY}")),
        ("delete", format!("Deleted. {WHY}")),
    ] {
        let mut view = view(&fixture("sync.json")[..1]);
        view.model.outbox.clear();
        match action {
            "stop" => view.model.stop("t2"),
            "delete" => view.model.delete("t2"),
            _ => view.model.agent_action(
                "t2",
                action,
                json!({"topic": "t2"}),
                vendetta_kit::agent_toasts::ToastSubject {
                    name: "Audit".into(),
                    ..Default::default()
                },
            ),
        }
        let request = view.model.outbox[0]["request"].clone();
        view.model.apply(Incoming::Frame(
            json!({"type": "agents_result", "request": request, "action": action, "ok": true,
                   "value": {"continues": WHY}}),
        ));
        assert_eq!(view.model.toast, Some((said, true)), "{action}");
    }
}

#[test]
fn once_the_open_chat_is_deleted_a_digit_opens_a_listed_one() {
    for drawn_since in [false, true] {
        let mut view = view(&fixture("sync.json")[..1]);
        view.open_chat("t2");
        drawn(&mut view, 120, 30);
        press(&mut view, KeyCode::Delete);
        press(&mut view, KeyCode::Enter);
        let request = view.model.outbox.last().unwrap()["request"].clone();
        view.model.apply(Incoming::Frame(
            json!({"type": "agents_result", "request": request, "ok": true, "value": {}}),
        ));
        assert_eq!(view.model.open, None);
        if drawn_since {
            drawn(&mut view, 120, 30);
        }
        press(&mut view, KeyCode::Char('2'));
        assert_eq!(view.model.open.as_deref(), Some("t1"));
    }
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

/// A project with no chats has no group: its heading's id names it.
#[test]
fn new_agent_on_an_empty_projects_heading_starts_there() {
    let mut frames = fixture("sync.json")[..1].to_vec();
    let sections = frames[0]["list"]["sections"].as_array_mut().unwrap();
    let mut empty = sections[0].clone();
    empty["id"] = json!("project:kit");
    empty["title"] = json!("kit");
    empty["rows"] = json!([]);
    *sections = vec![empty];
    let mut view = view(&frames);
    view.selected = view.rows.len() - 1;
    assert_eq!(
        view.new_agent(),
        Outcome::NewAgent {
            project: "kit".into(),
            cwd: String::new()
        }
    );
}

/// Another person's project may bear the name of one's own: its chats' New
/// agent is theirs, and its heading says whose it is once.
#[test]
fn new_agent_in_a_shared_projects_chat_is_its_sharers() {
    let mut frames = fixture("sync.json")[..1].to_vec();
    for group in frames[0]["groups"].as_array_mut().unwrap() {
        group["shared_by"] = json!("Ana");
    }
    for section in frames[0]["list"]["sections"].as_array_mut().unwrap() {
        section["title"] = json!(format!("{} · Ana", section["title"].as_str().unwrap()));
    }
    let mut view = view(&frames);
    press(&mut view, KeyCode::Down);
    press(&mut view, KeyCode::Down);
    assert_eq!(
        press(&mut view, KeyCode::Char('n')),
        Outcome::NewSharedAgent {
            project: "vendetta".into(),
            by: "Ana".into()
        }
    );
    let screen = drawn(&mut view, 120, 30);
    let heading = screen
        .iter()
        .find(|line| line.contains("vendetta"))
        .unwrap();
    assert_eq!(heading.matches("Ana").count(), 1, "{screen:#?}");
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
fn a_conversation_asked_for_opens_once_a_chat_names_it_and_enter_writes_in_it() {
    for write in [false, true] {
        let mut view = view(&fixture("sync.json")[..1]);
        view.open_chat("t1");
        view.write();
        view.composer.set_text("for t1");
        view.focus = Focus::Chat;
        if write {
            assert!(!view.write_conversation("key"));
            // No key meant for it reaches another chat meanwhile.
            assert_eq!((view.open().is_none(), view.focus), (true, Focus::List));
        } else {
            assert!(!view.open_conversation("key"));
        }
        let mut topic = fixture("sync.json")[0]["topics"][1].clone();
        topic["id"] = json!("t9");
        topic["conversation"] = json!(vendetta_protocol::reference::conversation_hash("key"));
        let frame = json!({"type": "topic", "seq": 900, "topic": topic});
        view.absorb(session::Incoming::Frame(frame), &mut Changed::default());
        assert_eq!(view.model.open.as_deref(), Some("t9"));
        assert!(view.model.wanted.is_none());
        let focus = if write { Focus::Composer } else { Focus::Chat };
        assert_eq!(view.focus, focus);
        // The box is this chat's; what was typed stays with the other.
        assert_eq!(view.composer_topic.as_deref(), Some("t9"));
        assert_eq!(view.composer.text(), "");
        assert_eq!(view.model.ui("t1").draft, "for t1");
        // Enter on a listed one ends the wait for another.
        assert!(!view.write_conversation("other"));
        assert!(view.write_conversation("key"));
        assert!(view.model.wanted.is_none());
        assert_eq!(view.focus, Focus::Composer);
    }
}

/// Connected to one computer's app, which lists its own agents' chats alone.
#[test]
fn a_chat_of_another_computers_agent_is_said_to_be_on_the_coordinator() {
    let key = |id: &str| {
        let own = vendetta_protocol::serialized_key("conversation", &["omp", "session"]);
        vendetta_protocol::worker_key(id, &own).unwrap()
    };
    let (desk, vm) = ("00112233aabbccdd", "8899aabbccddeeff");
    let mut view = view(&fixture("sync.json")[..1]);
    let mut endpoints = vendetta_kit::connect::Endpoints::new("ws://127.0.0.1:1/v1");
    view.model
        .apply(Incoming::Endpoint(Box::new(endpoints.clone())));
    assert!(!view.open_conversation(&key(vm)));
    assert_eq!(
        view.sought_elsewhere(),
        None,
        "the coordinator's app has all"
    );
    endpoints.serving(Some(desk), Some("https://web.example"));
    view.model.apply(Incoming::Endpoint(Box::new(endpoints)));
    let said = view.sought_elsewhere().unwrap();
    assert!(
        said.ends_with("are on the coordinator: https://web.example"),
        "{said}"
    );
    // One of its own is only not listed yet.
    assert!(!view.open_conversation(&key(desk)));
    assert_eq!(view.sought_elsewhere(), None);
    view.set_own_worker(desk);
    assert!(!view.open_conversation("its own, not listed yet"));
    assert_eq!(view.sought_elsewhere(), None);
}

/// One session on the host and in a sandbox has one link hash; each place's
/// agent still opens its own chat.
#[test]
fn one_session_in_two_places_opens_each_places_chat() {
    use vendetta_protocol::reference::{conversation_hash, place_hash};
    let own = vendetta_protocol::serialized_key("conversation", &["claude", "one"]);
    let boxed = vendetta_protocol::sandbox_key("shop", &own).unwrap();
    let mut frames = fixture("sync.json")[..1].to_vec();
    for (at, key) in [(1, &own), (2, &boxed)] {
        frames[0]["topics"][at]["conversation"] = json!(conversation_hash(key));
        frames[0]["topics"][at]["fleet_key"] = json!(place_hash(key, None));
    }
    let ids = [1, 2].map(|at| frames[0]["topics"][at]["id"].as_str().unwrap().to_owned());
    let mut view = view(&frames);
    // What is kept for each chat is found by its own agent alone.
    let unread = |view: &ChatView, key: &str| view.unread_by_chat().get(&view.names(key)).copied();
    let topic = |view: &ChatView, key: &str| {
        let chats = view.lifecycle_by_chat();
        chats.get(&view.names(key)).map(|chat| chat.topic.clone())
    };
    for (key, id) in [(&own, &ids[0]), (&boxed, &ids[1])] {
        assert_eq!(topic(&view, key).as_ref(), Some(id));
    }
    for (key, id, other) in [(&own, &ids[0], &boxed), (&boxed, &ids[1], &own)] {
        let before = unread(&view, other);
        assert!(view.mark_conversation_read(key));
        assert_eq!(unread(&view, key), None);
        assert_eq!(unread(&view, other), before);
        assert!(view.open_conversation(key));
        assert_eq!(view.model.open.as_ref(), Some(id));
    }
    // A third place whose chat isn't listed opens neither of them, now or
    // when one of theirs changes.
    let third = vendetta_protocol::sandbox_key("other", &own).unwrap();
    let open = view.model.open.clone();
    assert!(!view.open_conversation(&third));
    let again = json!({"type": "topic", "seq": 900, "topic": frames[0]["topics"][1]});
    view.model.apply(session::Incoming::Frame(again));
    assert_eq!(view.model.open, open);
    assert!(view.model.wanted.is_some());
    assert_eq!(unread(&view, &third), None);
    assert_eq!(topic(&view, &third), None);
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
            own_worker: None,
            credentials: Credentials::Token("secret".into()),
            device: String::new(),
            keep: false,
            live_diffs: true,
            host: None,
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
fn a_pairing_here_stays_here_and_reaches_other_workers_chats() {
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
    let session = Session::start(
        Settings {
            url: format!("ws://127.0.0.1:{port}/v1"),
            own_worker: Some("w1".into()),
            credentials: Credentials::Pair {
                code: "ABCDE".into(),
                device_name: "Terminal on test".into(),
            },
            device: String::new(),
            keep: false,
            live_diffs: true,
            host: None,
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
    let mut topic = model.topic("t1").unwrap().clone();
    topic.worker = Some(vendetta_app_wire::TopicWorker {
        id: "w2".into(),
        name: "pi".into(),
    });
    assert_eq!(model.unreachable(&topic), None);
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

/// A coordinator that is down, with a worker the app could reach.
#[test]
fn a_server_out_of_reach_is_waited_for_and_no_other_is_tried() {
    // SAFETY: nextest runs each test in a process of its own, and nothing else runs yet.
    unsafe { std::env::set_var("VENDETTA_TEST_SERVER_BACKOFF_MS", "50") };
    let coordinator = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let worker = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = coordinator.local_addr().unwrap().port();
    let worker_url = format!("ws://127.0.0.1:{}/v1", worker.local_addr().unwrap().port());
    let fleet = json!({"workers": [
        {"id": "w1", "name": "box", "os": "linux", "url": worker_url, "state": "linked"},
    ]});
    let server = std::thread::spawn(move || {
        let serve = |fleet: &Value| {
            let mut socket = tungstenite::accept(coordinator.accept().unwrap().0).unwrap();
            let hello = read_json(&mut socket);
            socket
                .send(tungstenite::Message::text(snapshot_with(fleet.clone())))
                .unwrap();
            (hello, socket)
        };
        drop(serve(&fleet));
        // Down: each connection closes at once.
        for _ in 0..3 {
            drop(coordinator.accept().unwrap());
        }
        let (hello, mut socket) = serve(&fleet);
        let _ = socket.read();
        hello
    });
    let session = Session::start(
        Settings {
            url: format!("ws://127.0.0.1:{port}/v1"),
            own_worker: None,
            credentials: Credentials::Token("secret".into()),
            device: String::new(),
            keep: false,
            live_diffs: true,
            host: None,
        },
        None,
    );
    session.resume.lock().unwrap().epoch = "a".into();
    let mut waits = Vec::new();
    let mut snapshots = 0;
    while snapshots < 2 {
        match session
            .incoming
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("the server comes back")
        {
            Incoming::Link(Link::Waiting(seconds)) => waits.push(seconds),
            Incoming::Frame(frame) if frame["type"] == "snapshot" => snapshots += 1,
            _ => {}
        }
    }
    drop(session);
    // Back, it reads on from where it was.
    assert_eq!(server.join().unwrap()["epoch"], "a");
    assert_eq!(waits.len(), 4);
    assert!(waits.iter().all(|wait| *wait <= 2.0), "{waits:?}");
    worker.set_nonblocking(true).unwrap();
    assert!(worker.accept().is_err(), "it connected to the worker");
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
            chat: view.open().map(crate::chat::ChatName::of)
        }
    );
    assert!(matches!(
        view.key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL)),
        Outcome::Terminal { .. }
    ));
}

/// The sync fixture's snapshot with t1's `lacks`, with its `messages` or none.
fn with_lacks(lacks: &str, messages: bool) -> ChatView {
    let mut snapshot = fixture("sync.json")[0].clone();
    for topic in snapshot["topics"].as_array_mut().unwrap() {
        if topic["id"] == "t1" {
            topic["lacks"] = json!(lacks);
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
fn what_a_chat_lacks_is_said_above_the_messages_it_has() {
    let lines = drawn(&mut with_lacks("unsaved", true), 120, 30);
    let at = |words: &str| lines.iter().position(|line| line.contains(words));
    let note = at("isn't saved yet").expect("the note");
    assert!(note < at("Looking").expect("a message"), "{lines:#?}");
}

#[test]
fn a_chat_without_its_agent_or_history_says_which_never_empty() {
    for (lacks, words) in [
        ("loading", "Loading history"),
        ("unsaved", "This chat's history isn't saved yet"),
        (
            "away",
            "This chat's history can't be known while its computer is away",
        ),
        ("missing", "History not found"),
        ("unreadable", "This chat's history can't be read"),
        ("unconnected", "Not connected to its agent"),
    ] {
        let screen = drawn(&mut with_lacks(lacks, false), 120, 30).join("\n");
        assert!(screen.contains(words), "{screen}");
        assert!(!screen.contains("No messages"), "{screen}");
        assert!(!screen.contains("Retry"), "{screen}");
    }
}

#[test]
fn a_chat_holding_none_of_its_messages_asks_for_them_as_it_opens() {
    let snapshot = |older: Value, state: &str| {
        let mut snapshot = fixture("sync.json")[0].clone();
        for topic in snapshot["topics"].as_array_mut().unwrap() {
            if topic["id"] == "t1" {
                topic["state"] = json!(state);
            }
        }
        snapshot["messages"]
            .as_array_mut()
            .unwrap()
            .retain(|m| m["topic"] != "t1");
        snapshot["older"] = older;
        snapshot
    };
    let asked = |view: &ChatView| -> Vec<Value> {
        let frames = view.model.outbox.iter();
        frames.filter(|f| f["type"] == "older").cloned().collect()
    };
    let mut view = view(&[snapshot(json!(["t1"]), "idle")]);
    press(&mut view, KeyCode::Char('2'));
    assert_eq!(view.model.open.as_deref(), Some("t1"));
    let asks = asked(&view);
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(
        (&asks[0]["topic"], &asks[0]["before"]),
        (&json!("t1"), &json!(""))
    );
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(screen.contains("Loading messages…"), "{screen}");
    assert!(!screen.contains("No messages"), "{screen}");
    // The link drops before the page comes: it still waits for them, and the next link asks again, once.
    view.model.outbox.clear();
    view.model.apply(Incoming::Link(Link::Waiting(3.0)));
    assert_eq!(asked(&view), [] as [Value; 0]);
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(screen.contains("Loading messages…"), "{screen}");
    view.model.apply(Incoming::Link(Link::Online));
    view.model.outbox.clear();
    view.model.apply(Incoming::Frame(
        json!({"type": "welcome", "epoch": "e1", "seq": 10, "device": "d1", "features": {}}),
    ));
    assert_eq!(asked(&view).len(), 1);
    view.model.outbox.clear();
    view.model.apply(Incoming::Frame(json!({
        "type": "older_result", "request": asks[0]["request"], "topic": "t1", "before": "", "more": true,
        "messages": [{"id": "90", "topic": "t1", "from": "agent", "ts": 1_700_000_000_000_i64,
            "kind": "text", "format": "plain", "text": "Asked for."}],
    })));
    view.generation += 1;
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(screen.contains("Asked for."), "{screen}");
    assert_eq!(asked(&view), [] as [Value; 0]);
    // Opened offline, PgUp loads nothing: it says what it waits for, above a running turn too.
    let mut view = self::view(&[snapshot(json!(["t1"]), "running")]);
    view.model.apply(Incoming::Link(Link::Waiting(3.0)));
    press(&mut view, KeyCode::Char('2'));
    assert_eq!(asked(&view), [] as [Value; 0]);
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(screen.contains("Loading messages…"), "{screen}");
    assert!(!screen.contains("PgUp for earlier"), "{screen}");
    // One with none to ask for is empty, as it was.
    let mut view = self::view(&[snapshot(json!([]), "idle")]);
    press(&mut view, KeyCode::Char('2'));
    assert_eq!(asked(&view), [] as [Value; 0]);
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(screen.contains("No messages yet"), "{screen}");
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

/// The question fixture's chat, its card an approval of `asked` instead.
fn approving(asked: Value) -> Vec<Value> {
    let mut frames = fixture("question.json")[..3].to_vec();
    let message = frames[2]["message"].as_object_mut().unwrap();
    message.remove("question");
    message.insert("approval".into(), asked);
    message.insert(
        "buttons".into(),
        json!([[{"text": "Allow once", "data": "a:y"},
            {"text": "Deny", "data": "a:n", "role": "destructive"}]]),
    );
    frames
}

/// `count` numbered lines of a command.
fn steps(count: usize) -> String {
    let steps: Vec<String> = (1..=count).map(|n| format!("step {n}.")).collect();
    steps.join("\n")
}

/// What the card's buttons sent.
fn pressed(view: &ChatView) -> Vec<Value> {
    let sent = view.model.outbox.iter().filter(|f| f["type"] == "press");
    sent.map(|f| f["data"].clone()).collect()
}

#[test]
fn a_request_its_card_folds_is_read_in_full_before_a_digit_allows_it() {
    let asked = json!({"tool": "Bash", "code": steps(40), "answerable": {"by": "now"}});
    let mut view = view(&approving(asked));
    press(&mut view, KeyCode::Char('1'));
    let shown = drawn(&mut view, 100, 30).join("\n");
    assert!(
        shown.contains("28 more lines") && shown.contains("1 [Allow once…]   2 [Deny]"),
        "{shown}"
    );
    press(&mut view, KeyCode::Char('1'));
    // Nothing is allowed before it was drawn, nor before its end was.
    press(&mut view, KeyCode::Enter);
    let shown = drawn(&mut view, 100, 30).join("\n");
    assert!(
        shown.contains("Allow Bash once?") && !shown.contains("step 40."),
        "{shown}"
    );
    press(&mut view, KeyCode::Enter);
    press(&mut view, KeyCode::Char('y'));
    assert!(view.dialog.is_some() && pressed(&view).is_empty());
    press(&mut view, KeyCode::PageDown);
    assert!(
        drawn(&mut view, 100, 30)
            .join("\n")
            .contains("Enter\u{a0}allow")
    );
    press(&mut view, KeyCode::Enter);
    assert_eq!(pressed(&view), ["a:y"]);
    // Denying needs no reading.
    press(&mut view, KeyCode::Char('2'));
    assert_eq!(pressed(&view), ["a:y", "a:n"]);
}

#[test]
fn enter_opens_a_folded_request_and_a_digit_allows_it_where_all_of_it_is_on_screen() {
    let asked = json!({"tool": "Bash", "code": steps(20), "answerable": {"by": "now"}});
    let mut view = view(&approving(asked));
    press(&mut view, KeyCode::Char('1'));
    drawn(&mut view, 100, 40);
    press(&mut view, KeyCode::Up);
    press(&mut view, KeyCode::Enter);
    let shown = drawn(&mut view, 100, 40).join("\n");
    assert!(
        shown.contains("step 20.") && shown.contains("1 [Allow once] "),
        "{shown}"
    );
    press(&mut view, KeyCode::Char('1'));
    assert!(view.dialog.is_none());
    assert_eq!(pressed(&view), ["a:y"]);
    // On a screen shorter than it, only its end shows: it is read first.
    view.model.outbox.clear();
    drawn(&mut view, 100, 20);
    press(&mut view, KeyCode::Char('1'));
    let shown = drawn(&mut view, 100, 20).join("\n");
    assert!(shown.contains("Allow Bash once?"), "{shown}");
    assert!(pressed(&view).is_empty());
}

#[test]
fn always_allow_shows_its_rules_before_confirming_and_deny_takes_words() {
    let mut frames =
        approving(json!({"tool": "Bash", "code": "cargo test", "answerable": {"by": "now"}}));
    let message = frames[2]["message"].as_object_mut().unwrap();
    message.insert(
        "always".into(),
        json!({"says": "Bash(cargo test) in this project, saved in .claude/settings.local.json", "data": "a:always"}),
    );
    message.insert("deny_words".into(), json!(true));
    let mut view = view(&frames);
    press(&mut view, KeyCode::Char('1'));
    let shown = drawn(&mut view, 100, 30).join("\n");
    assert!(
        shown.contains("1 [Allow once]   2 [Deny]   Alt+a [Always allow…]"),
        "{shown}"
    );
    // Alt+a shows the rules whole first; Esc cancels without sending.
    view.key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT));
    let shown = drawn(&mut view, 100, 30).join("\n");
    assert!(
        shown.contains("Always allow this?")
            && shown
                .contains("Bash(cargo test) in this project, saved in .claude/settings.local.json")
            && shown.contains("Enter\u{a0}always\u{a0}allow"),
        "{shown}"
    );
    // Key repeat never confirms, and the answer guard blocks an immediate press.
    view.answer_guard = std::time::Duration::from_secs(60);
    view.key(KeyEvent::new_with_kind(
        KeyCode::Enter,
        KeyModifiers::NONE,
        crossterm::event::KeyEventKind::Repeat,
    ));
    press(&mut view, KeyCode::Enter);
    assert!(view.dialog.is_some() && pressed(&view).is_empty());
    press(&mut view, KeyCode::Esc);
    assert!(view.dialog.is_none() && pressed(&view).is_empty());

    // Once the guard has elapsed, a non-repeat Enter confirms and sends always.data.
    view.answer_guard = std::time::Duration::ZERO;
    view.key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT));
    drawn(&mut view, 100, 30);
    view.key(KeyEvent::new_with_kind(
        KeyCode::Enter,
        KeyModifiers::NONE,
        crossterm::event::KeyEventKind::Repeat,
    ));
    assert!(view.dialog.is_some() && pressed(&view).is_empty());
    press(&mut view, KeyCode::Enter);
    assert_eq!(pressed(&view), ["a:always"]);

    // If the card's always rule changes while the confirmation is open, it drops without sending.
    view.model.outbox.clear();
    view.key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT));
    drawn(&mut view, 100, 30);
    assert!(view.dialog.is_some());
    let mut edited = frames[2].clone();
    edited["type"] = json!("edit");
    edited["seq"] = json!(99);
    edited["message"]["always"]["says"] = json!("Bash(*) everywhere");
    view.model.apply(Incoming::Frame(edited));
    drawn(&mut view, 100, 30);
    assert!(view.dialog.is_none() && pressed(&view).is_empty());

    // Deny opens the words prompt; in the preview panel, digits, Backspace, paste, and Esc
    // stay inside the dialog instead of triggering card/panel actions.
    view.model.outbox.clear();
    press(&mut view, KeyCode::Char('2'));
    let shown = drawn(&mut view, 100, 30).join("\n");
    assert!(shown.contains("Why? Optional."), "{shown}");
    assert_eq!(
        view.panel_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE)),
        Outcome::Stay
    );
    assert!(
        pressed(&view).is_empty(),
        "typing 1 must not trigger Allow once"
    );
    assert_eq!(
        view.panel_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE)),
        Outcome::Stay
    );
    assert!(view.dialog.is_some(), "Backspace must not close the panel");
    view.paste("Run unit");
    typed(&mut view, " tests only");
    press(&mut view, KeyCode::Enter);
    let sent: Vec<&Value> = view
        .model
        .outbox
        .iter()
        .filter(|f| f["type"] == "press")
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["data"], "a:n");
    assert_eq!(sent[0]["value"], "Run unit tests only");

    // Empty words omit value.
    view.model.outbox.clear();
    press(&mut view, KeyCode::Char('2'));
    press(&mut view, KeyCode::Enter);
    let sent: Vec<&Value> = view
        .model
        .outbox
        .iter()
        .filter(|f| f["type"] == "press")
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["data"], "a:n");
    assert!(sent[0].get("value").is_none());

    // Long words on a short terminal keep cursor and footer visible.
    press(&mut view, KeyCode::Char('2'));
    view.paste(&"word ".repeat(200));
    let shown = drawn(&mut view, 70, 12).join("\n");
    assert!(
        shown.contains('▏') && shown.contains("Enter deny"),
        "{shown}"
    );
    assert_eq!(
        view.panel_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        Outcome::Stay
    );
    assert!(view.dialog.is_none());
}

#[test]
fn a_digit_brings_a_card_out_of_sight_back_before_it_answers_it() {
    let asked = json!({"tool": "Bash", "code": "rm -rf build", "answerable": {"by": "now"}});
    let mut frames = approving(asked);
    // It asked, then the agent said more than a screen holds.
    let mut later = frames[2].clone();
    later["seq"] = json!(13);
    later["message"] = json!({"id": "999", "topic": "t1", "from": "agent", "ts": 1700000100000u64,
        "kind": "text", "format": "markdown", "text": steps(60).replace('\n', "\n\n")});
    frames.push(later);
    let mut view = view(&frames);
    press(&mut view, KeyCode::Char('1'));
    let shown = drawn(&mut view, 100, 30).join("\n");
    assert!(
        shown.contains("step 60.") && !shown.contains("rm -rf"),
        "{shown}"
    );
    press(&mut view, KeyCode::Char('1'));
    assert!(pressed(&view).is_empty());
    let shown = drawn(&mut view, 100, 30).join("\n");
    for part in [
        "rm -rf build",
        "1 [Allow once]",
        "Read the card, then answer.",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    press(&mut view, KeyCode::Char('1'));
    assert_eq!(pressed(&view), ["a:y"]);
}

#[test]
fn a_card_that_just_came_takes_no_digit_for_a_moment() {
    let asked =
        |code: &str| approving(json!({"tool": "Bash", "code": code, "answerable": {"by": "now"}}));
    let mut view = view(&asked("ls"));
    let long = std::time::Duration::from_secs(600);
    view.answer_guard = long;
    // The key that opens a chat, pressed twice, answers nothing there.
    press(&mut view, KeyCode::Char('1'));
    press(&mut view, KeyCode::Char('1'));
    drawn(&mut view, 100, 30);
    press(&mut view, KeyCode::Char('1'));
    assert!(pressed(&view).is_empty());
    assert!(
        drawn(&mut view, 100, 30)
            .join("\n")
            .contains("Read the card, then answer.")
    );
    // It stood there long enough; then another took its place.
    let old = |view: &mut ChatView| {
        view.asked.as_mut().unwrap().1 = std::time::Instant::now().checked_sub(long);
    };
    old(&mut view);
    drawn(&mut view, 100, 30);
    press(&mut view, KeyCode::Char('1'));
    assert_eq!(pressed(&view), ["a:y"]);
    view.model.outbox.clear();
    let mut next = asked("rm -rf /")[2].clone();
    (next["type"], next["seq"]) = (json!("edit"), json!(13));
    view.absorb(Incoming::Frame(next), &mut Changed::default());
    drawn(&mut view, 100, 30);
    press(&mut view, KeyCode::Char('1'));
    assert!(pressed(&view).is_empty());
    // One the owner selects is read already.
    old(&mut view);
    view.asked.as_mut().unwrap().0.message = "another".into();
    press(&mut view, KeyCode::Up);
    drawn(&mut view, 100, 30);
    press(&mut view, KeyCode::Char('1'));
    assert_eq!(pressed(&view), ["a:y"]);
}

#[test]
fn a_request_read_in_full_shows_all_it_asks() {
    let asked = json!({"tool": "Bash", "title": "Clear up", "code": steps(16),
        "args": "cwd: /etc", "answerable": {"by": "now"}});
    let mut view = view(&approving(asked));
    press(&mut view, KeyCode::Char('1'));
    drawn(&mut view, 100, 30);
    press(&mut view, KeyCode::Up);
    press(&mut view, KeyCode::Char('.'));
    let menu = view.menu.as_mut().unwrap();
    menu.at = menu
        .entries
        .iter()
        .position(|e| e.label == "Read in full")
        .unwrap();
    press(&mut view, KeyCode::Enter);
    let shown = drawn(&mut view, 100, 30).join("\n");
    for part in ["Clear up", "step 16.", "cwd: /etc"] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
}

#[test]
fn allowing_a_request_not_all_shown_asks_first_and_denying_it_does_not() {
    let asked =
        json!({"tool": "Bash", "code": "ls…", "partial": true, "answerable": {"by": "now"}});
    let mut view = view(&approving(asked));
    press(&mut view, KeyCode::Char('1'));
    drawn(&mut view, 100, 30);
    view.model.outbox.clear();
    press(&mut view, KeyCode::Char('1'));
    let shown = drawn(&mut view, 100, 30).join("\n");
    assert!(
        shown.contains("Allow a request you can't see all of?"),
        "{shown}"
    );
    assert!(pressed(&view).is_empty());
    press(&mut view, KeyCode::Esc);
    assert!(view.dialog.is_none() && pressed(&view).is_empty());
    press(&mut view, KeyCode::Char('1'));
    drawn(&mut view, 100, 30);
    press(&mut view, KeyCode::Enter);
    assert_eq!(pressed(&view), ["a:y"]);
    press(&mut view, KeyCode::Char('2'));
    assert_eq!(pressed(&view), ["a:y", "a:n"]);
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

/// A draft is its chat's whether the worker joined a coordinator or left one
/// since: a chooser started after either has it, one sent meanwhile never comes
/// back, and the session's copy in a sandbox never shows it.
#[test]
fn a_draft_stays_with_its_chat_as_the_worker_joins_and_leaves() {
    use vendetta_protocol::reference::{conversation_hash, place_hash};
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("state").join(drafts::FILE);
    let host = vendetta_protocol::serialized_key("conversation", &["claude", "s"]);
    let boxed = vendetta_protocol::sandbox_key("shop", &host).unwrap();
    // A chooser started while the worker is `joined`, on the host's chat.
    let started = |joined: Option<&str>| {
        let mut frames = fixture("sync.json")[..1].to_vec();
        for (at, key) in [&host, &boxed].into_iter().enumerate() {
            let topic = &mut frames[0]["topics"][at];
            topic["conversation"] = json!(conversation_hash(key));
            topic["fleet_key"] = json!(place_hash(key, joined));
        }
        let ids = [0, 1].map(|at| frames[0]["topics"][at]["id"].as_str().unwrap().to_owned());
        let mut view = view(&frames);
        view.drafts = drafts::Drafts::at(path.clone());
        view.rebuild();
        view.open_chat(&ids[1]);
        assert_eq!(view.composer.text(), "", "{joined:?}: the copy's");
        view.open_chat(&ids[0]);
        view.focus = Focus::Composer;
        view
    };
    let (alone, joined) = (None, Some("00112233aabbccdd"));
    for (then, now) in [(joined, alone), (alone, joined)] {
        // Written before the change, there after it.
        typed(&mut started(then), "half a thought");
        let mut view = started(now);
        assert_eq!(view.composer.text(), "half a thought", "{then:?} {now:?}");
        // Sent after it, gone for good.
        press(&mut view, KeyCode::Enter);
        assert_eq!(view.composer.text(), "");
        drop(view);
        assert_eq!(started(then).composer.text(), "", "{then:?} {now:?}");
    }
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
    assert!(screen.contains("Queue paused · Q to resume"), "{screen}");
    press(&mut view, KeyCode::Char('Q'));
    press(&mut view, KeyCode::Char('r'));
    assert_eq!(view.model.outbox.last().unwrap()["action"], "resume");
    // One nobody knows the fate of is sent again with a, never edited.
    let mut queue = view.model.chat.state.queues["t1"].clone();
    queue.items[0].unconfirmed = Some(true);
    view.model.chat.state.queues.insert("t1".into(), queue);
    view.generation += 1;
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(screen.contains("later 1 · Not confirmed"), "{screen}");
    view.model.outbox.clear();
    press(&mut view, KeyCode::Char('e'));
    press(&mut view, KeyCode::Char('a'));
    let frame = view.model.outbox.last().unwrap();
    assert_eq!(
        (frame["action"].as_str(), frame["id"].as_str()),
        (Some("again"), Some("q1"))
    );
}

/// What the @ menu last drawn names, top to bottom.
fn named(view: &ChatView) -> Vec<composer::Mention> {
    let rows = view.composer.shown_mentions().rows.into_iter();
    rows.filter_map(|row| match row {
        composer::MentionRow::Named { mention, .. } => Some(mention),
        _ => None,
    })
    .collect()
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
    // All stands before the chat's project.
    drawn(&mut view, 120, 30);
    view.key(KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT));
    drawn(&mut view, 120, 30);
    // Older ones stand behind the row over the tasks.
    press(&mut view, KeyCode::Up);
    press(&mut view, KeyCode::Up);
    press(&mut view, KeyCode::Enter);
    drawn(&mut view, 120, 30);
    let names: Vec<String> = named(&view).into_iter().map(|m| m.name).collect();
    assert!(names.contains(&"Master".to_owned()), "{names:?}");
    assert!(names.contains(&"Review".to_owned()), "{names:?}");
    assert!(names.contains(&"Renew passport".to_owned()));
    assert!(!names.contains(&"Old one".to_owned()));
    typed(&mut view, "revi");
    drawn(&mut view, 120, 30);
    press(&mut view, KeyCode::Enter);
    // A task stands outside the chat's project: Enter goes to All, then names it.
    typed(&mut view, "about @renew");
    drawn(&mut view, 120, 30);
    press(&mut view, KeyCode::Enter);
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

/// Chats, then vendetta with a pinned chat, a team whose member runs in
/// website, and a manual order; then website, and chats in no project.
fn projects() -> Value {
    let mut s = fixture("sync.json").remove(0);
    s["groups"] = json!([
        {"id": "g0", "name": "Chats"}, {"id": "g1", "name": "vendetta"}, {"id": "g2", "name": "website"}
    ]);
    s["topics"] = json!([
        team_topic("t0", "Master", "idle", Some("g0"), json!({})),
        team_topic("t1", "Trip agent", "idle", Some("g0"), json!({})),
        team_topic(
            "t2",
            "Lead agent",
            "running",
            Some("g1"),
            json!({"manager": true})
        ),
        team_topic(
            "t3",
            "Near",
            "idle",
            Some("g1"),
            json!({"managers": ["t2"]})
        ),
        team_topic(
            "t4",
            "Far agent",
            "idle",
            Some("g2"),
            json!({"managers": ["t2"]})
        ),
        team_topic("t5", "Moved up", "idle", Some("g1"), json!({})),
        team_topic("t6", "Pinned agent", "idle", Some("g1"), json!({})),
        team_topic("t7", "Copy", "idle", Some("g2"), json!({})),
        team_topic("t8", "Loose", "idle", None, json!({})),
    ]);
    let row = |t: &str, depth: u32| json!({"band": "live", "depth": depth, "topic": t});
    s["list"] = json!({"master": "t0", "sections": [
        {"id": "g0", "title": "Chats", "rows": [row("t1", 0)]},
        {"id": "g1", "title": "vendetta", "rows": [
            {"band": "pinned", "depth": 0, "topic": "t6"}, row("t5", 0), row("t2", 0), row("t4", 1), row("t3", 1),
        ]},
        {"id": "g2", "title": "website", "rows": [row("t7", 0), row("t4", 0)]},
        {"id": "ungrouped", "title": "Other", "rows": [row("t8", 0)]},
    ]});
    s["messages"] = json!([]);
    s
}

/// `projects`, tN last active N hours ago, "Trip agent" ended and "Copy" on
/// another computer.
fn mentionable() -> ChatView {
    let mut snapshot = projects();
    let now = crate::chat::now_ms();
    for topic in snapshot["topics"].as_array_mut().unwrap() {
        let n: i64 = topic["id"].as_str().unwrap()[1..].parse().unwrap();
        topic["created_ms"] = json!(now - n * 60 * 60_000);
        if topic["id"] == "t1" {
            topic["state"] = json!("exited");
        }
        if topic["id"] == "t7" {
            topic["worker"] = json!({"id": "w2", "name": "studio"});
        }
    }
    view(&[snapshot])
}

/// The open @ menu as it shows, top to bottom.
fn menu(view: &mut ChatView, width: u16, height: u16) -> Vec<String> {
    let rows = drawn(view, width, height);
    let count = {
        let menu = view.composer.shown_mentions();
        menu.rows.len() + usize::from(view.composer.mention_bar())
    };
    let rule = rows.iter().rposition(|row| row.contains("───")).unwrap();
    // The chat stands right of the list where both fit.
    let left = rows[rule].chars().position(|c| c == '─').unwrap();
    let shown = rows[rule - count..rule].iter();
    let line = |row: &String| row.chars().skip(left).collect::<String>();
    shown
        .map(line)
        .map(|row| row.trim_end().to_owned())
        .collect()
}

/// `view` with `topic` open and `text` in its box.
fn at(view: &mut ChatView, topic: &str, text: &str) {
    view.composer.clear();
    view.focus = Focus::Chat;
    view.open_chat(topic);
    press(view, KeyCode::Enter);
    typed(view, text);
}

fn shifted(view: &mut ChatView, code: KeyCode) {
    view.key(KeyEvent::new(code, KeyModifiers::SHIFT));
}

#[test]
fn at_starts_on_the_chats_project_and_shift_tab_goes_to_every_other() {
    let mut view = mentionable();
    at(&mut view, "t3", "@");
    let bar = " All  vendetta  Chats  website  Other";
    let own = menu(&mut view, 60, 40);
    // Each row its state, name, what tells it apart, and when it was last active.
    assert_eq!(
        own,
        [
            bar,
            "▶ Lead agent                        2h",
            "○ Moved up                          5h",
            "○ Pinned agent                      6h",
        ]
    );
    shifted(&mut view, KeyCode::BackTab);
    assert_eq!(
        menu(&mut view, 60, 40)[1..],
        [
            "○ Master                           now",
            "› 1 older and ended"
        ]
    );
    // An ended one is shown once asked for, and can be named.
    press(&mut view, KeyCode::Down);
    press(&mut view, KeyCode::Enter);
    let opened = menu(&mut view, 60, 40);
    assert_eq!(opened[2], "× Trip agent                  ended 1h");
    assert_eq!(view.composer.text(), "@");
    // Another project hides its own again, and lists from its first row.
    shifted(&mut view, KeyCode::BackTab);
    assert_eq!(
        menu(&mut view, 60, 40)[1..],
        [
            "○ Far agent  under Lead agent       4h",
            "○ Copy       studio                 7h",
        ]
    );
    // Round the end to All, each with its project.
    shifted(&mut view, KeyCode::BackTab);
    shifted(&mut view, KeyCode::BackTab);
    let all = menu(&mut view, 120, 40);
    assert_eq!(all.len(), 9, "{all:#?}");
    assert!(all[3].starts_with("○ Far agent     website · under Lead agent "));
    assert_eq!(all[8], "› 1 older and ended");
    // Back a project, and to where it started.
    shifted(&mut view, KeyCode::Left);
    assert!(menu(&mut view, 60, 40)[1].starts_with("○ Loose "));
    shifted(&mut view, KeyCode::Right);
    shifted(&mut view, KeyCode::Right);
    assert_eq!(menu(&mut view, 60, 40), own);
    // One of another project is named, and the next @ starts afresh.
    shifted(&mut view, KeyCode::Left);
    menu(&mut view, 60, 40);
    shifted(&mut view, KeyCode::Left);
    shifted(&mut view, KeyCode::Left);
    menu(&mut view, 60, 40);
    press(&mut view, KeyCode::Down);
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.composer.text(), "@Copy ");
    typed(&mut view, "@");
    assert_eq!(menu(&mut view, 60, 40), own);
}

#[test]
fn what_is_typed_after_at_narrows_the_project_and_offers_the_others() {
    let mut view = mentionable();
    let mut found = |topic: &str, text: &str| {
        at(&mut view, topic, text);
        menu(&mut view, 120, 40).split_off(1)
    };
    // Nothing here is on that computer: one is elsewhere.
    assert_eq!(found("t3", "@studio web"), ["› 1 more in All"]);
    // An ended one is found without asking for it.
    assert!(found("t0", "@trip")[0].starts_with("× Trip agent "));
    found("t3", "@studio web");
    press(&mut view, KeyCode::Enter);
    let all = menu(&mut view, 120, 40);
    assert!(all[1].starts_with("○ Copy  studio · website "), "{all:#?}");
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.composer.text(), "@Copy ");
    // Nothing anywhere says so, and a sentence after it closes the menu.
    at(&mut view, "t3", "@zzz");
    let none = |view: &mut ChatView| drawn(view, 120, 40).join("\n").contains("No chat matches.");
    assert!(none(&mut view));
    typed(&mut view, " and so on");
    assert!(!none(&mut view));
    assert!(!view.composer.mention_open());
}

#[test]
fn the_at_menu_fits_a_narrow_pane() {
    let mut view = mentionable();
    at(&mut view, "t7", "@");
    let rows = drawn(&mut view, 36, 20);
    let has = |rows: &[String], text: &str| rows.iter().any(|row| row.contains(text));
    assert!(has(&rows, " All  website  Chats "), "{rows:#?}");
    assert!(has(&rows, "›"), "{rows:#?}");
    let hint = rows.last().unwrap();
    assert!(hint.starts_with("Shift+Tab project · Esc close"), "{hint}");
    // The bar moves along to the chosen project.
    shifted(&mut view, KeyCode::Left);
    shifted(&mut view, KeyCode::Left);
    let rows = drawn(&mut view, 36, 20);
    assert!(has(&rows, " Other "), "{rows:#?}");
    assert!(has(&rows, "‹"), "{rows:#?}");
    // With room for one line over the box, a row and no bar.
    let short = drawn(&mut view, 120, 6);
    assert!(has(&short, "Loose  "), "{short:#?}");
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

/// A compaction says so in the row, the header and the chat's last line, between turns too, and
/// the messages stay.
#[test]
fn a_chat_whose_agent_compacts_says_so_and_keeps_its_messages() {
    let started = 1_800_000_000_000_i64;
    let icons = IconSet::detect(vendetta_protocol::Icons::Text);
    for state in ["running", "idle"] {
        let mut snapshot = fixture("sync.json").remove(0);
        let topics = snapshot["topics"].as_array_mut().unwrap();
        let chat = topics.iter_mut().find(|t| t["id"] == "t1").unwrap();
        chat["state"] = json!(state);
        let screen = |snapshot: &Value| {
            let mut view = view(std::slice::from_ref(snapshot));
            view.open_chat("t1");
            crate::test_support::rows(120, 30, |frame| {
                view.draw_chat(frame, frame.area(), &icons, started + 5_000)
            })
        };
        let before = screen(&snapshot);
        let topics = snapshot["topics"].as_array_mut().unwrap();
        let chat = topics.iter_mut().find(|t| t["id"] == "t1").unwrap();
        chat["compacting_ms"] = json!(started);
        let shown = screen(&snapshot);
        let says = |line: &&String| line.trim().ends_with("Compacting… · 5s");
        assert_eq!(shown.iter().filter(says).count(), 1, "{shown:#?}");
        assert!(
            shown[..3].iter().any(|line| line.contains("Compacting…")),
            "{shown:#?}"
        );
        assert!(
            !shown.iter().any(|line| line.contains("Working")),
            "{shown:#?}"
        );
        let messages = view(std::slice::from_ref(&snapshot));
        for message in messages.model.chat.drawn("t1") {
            let Some(line) = message.text.lines().next().filter(|line| line.len() < 60) else {
                continue;
            };
            let holds = |screen: &[String]| screen.iter().any(|row| row.contains(line));
            assert!(!holds(&before) || holds(&shown), "{line}: {shown:#?}");
        }
    }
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
    drawn(&mut view, 120, 30);
    let first = named(&view).remove(0);
    assert_eq!((first.kind, first.name.as_str()), ("person", "Ana Ray"));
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
    let waits = view.model.chat.list("t1").last().unwrap().clone();
    let labels = |message| -> Vec<String> {
        let entries = actions::own_entries(message, true, false, false);
        entries.into_iter().map(|e| e.label).collect()
    };
    assert_eq!(labels(&waits), ["Cancel · it is never sent"]);
    let client = waits.client_id.clone().unwrap();
    view.model.chat.fail_local(&client, "Refused");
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
        let again = model.can_send_again(message);
        actions::own_entries(message, working, again, message.may_run_twice())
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
    // Unconfirmed by another server, as a version that switched left it: this one may run it twice.
    let mut elsewhere = failed.clone();
    elsewhere.error = Some(vendetta_kit::chat::UNCONFIRMED.into());
    assert_eq!(labels(&elsewhere, false), ["Send again", "Discard"]);
    elsewhere.went_to = vec!["w1".into()];
    assert_eq!(
        labels(&elsewhere, false),
        [
            "Send again · check the chat first: it may run twice",
            "Discard"
        ]
    );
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
    drawn(&mut view, 120, 30);
    assert_eq!(view.model.open.as_deref(), Some(first.as_str()));
    assert!(view.filter.query.is_empty());
    press(&mut view, KeyCode::Tab);
    drawn(&mut view, 120, 30);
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
fn a_chat_asked_for_while_the_link_is_planned_still_opens() {
    let mut view = view(&[]);
    let (sender, receiver) = mpsc::channel();
    view.start = Start::Planning(receiver);
    assert!(!view.open_conversation("conversation-key"));
    sender
        .send(Plan::Ready(Box::new(Settings {
            url: "ws://127.0.0.1:9/v1".into(),
            own_worker: None,
            credentials: Credentials::Token("secret".into()),
            device: String::new(),
            keep: false,
            live_diffs: true,
            host: None,
        })))
        .unwrap();
    assert!(view.poll());
    let wanted = view.model.wanted.as_ref().map(|(names, _)| names);
    assert_eq!(wanted, Some(&view.names("conversation-key")));
}

/// A view whose owner chose `pi`, as a plan and its link leave it.
fn on_pi() -> ChatView {
    let mut view = view(&fixture("sync.json")[..1]);
    view.chosen = Some(hosts::Chosen {
        id: "w3".into(),
        name: "pi".into(),
    });
    view.host = Some(hosts::Host {
        id: "w3".into(),
        name: "pi".into(),
        url: Some("wss://pi.example/v1".into()),
        here: false,
        linked: true,
        needs_update: false,
    });
    view
}

#[test]
fn chats_always_says_where_it_is() {
    let mut here = view(&fixture("sync.json")[..1]);
    assert!(drawn(&mut here, 100, 20)[0].starts_with("Chats  on this computer"));
    assert_eq!(here.elsewhere(), None);
    let mut view = on_pi();
    assert!(drawn(&mut view, 100, 20)[0].starts_with("Chats  on pi"));
    // An agent of the computer Chats is on has no pane here.
    view.open_chat("t1");
    let Outcome::Terminal { worker, .. } = view.terminal() else {
        panic!("no terminal");
    };
    assert_eq!(worker.as_deref(), Some("pi"));
    // Named, not found yet.
    view.host = None;
    view.start = Start::Off(Off::new("No computer is named pi.".into()));
    assert!(drawn(&mut view, 100, 20)[0].starts_with("Chats  on pi"));
}

#[test]
fn a_chosen_computer_out_of_reach_offers_the_others_once_and_stays_chosen() {
    let mut view = on_pi();
    view.model.apply(Incoming::Link(Link::Waiting(2.0)));
    view.poll();
    let top = drawn(&mut view, 100, 24).join("\n");
    assert!(
        top.contains("can't reach pi, trying again in 2s · Ctrl+T the others"),
        "{top}"
    );
    let Some(Dialog::Hosts(picker)) = &mut view.dialog else {
        panic!("nothing offered");
    };
    assert_eq!(picker.why.as_deref(), Some("Can't connect to pi."));
    // As its read answers: none is chosen for the owner.
    let (sender, receiver) = mpsc::channel();
    view.hosts_read = Some(receiver);
    let coordinator = coordinator();
    let pi = view.host.clone().unwrap();
    sender.send(Ok(vec![coordinator.clone(), pi])).unwrap();
    assert!(view.poll());
    let screen = drawn(&mut view, 100, 24).join("\n");
    assert!(screen.contains("1. the coordinator"), "{screen}");
    assert!(screen.contains("› 2. pi · chosen"), "{screen}");
    // Declined, it isn't offered again while the same one is tried.
    press(&mut view, KeyCode::Esc);
    view.model.apply(Incoming::Link(Link::Waiting(4.0)));
    view.poll();
    drawn(&mut view, 100, 24);
    assert!(view.dialog.is_none());
    assert_eq!(view.place(), "pi");
    // The owner's own pick is what moves it.
    view.dialog = Some(Dialog::Hosts(hosts::Picker {
        hosts: Some(Ok(vec![coordinator.clone()])),
        ..Default::default()
    }));
    assert_eq!(
        press(&mut view, KeyCode::Char('1')),
        Outcome::Connect(coordinator)
    );
}

/// Links `view` to a server of its own until `until` finds what it waits for
/// in the frames that server got, or a moment passes; those frames.
fn linked(view: &mut ChatView, until: impl Fn(&Value) -> bool) -> Vec<Value> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}/v1", listener.local_addr().unwrap());
    let (frames, got) = mpsc::channel();
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        read_json(&mut socket);
        let _ = socket.send(tungstenite::Message::text(snapshot_with(json!({}))));
        while let Ok(message) = socket.read() {
            if let Ok(frame) = serde_json::from_str(message.to_text().unwrap_or_default()) {
                let _ = frames.send(frame);
            }
        }
    });
    let (sender, receiver) = mpsc::channel();
    view.start = Start::Planning(receiver);
    sender
        .send(Plan::Ready(Box::new(Settings {
            url,
            own_worker: None,
            credentials: Credentials::Token("secret".into()),
            device: String::new(),
            keep: false,
            live_diffs: true,
            host: view.host.clone(),
        })))
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut heard = Vec::new();
    while std::time::Instant::now() < deadline {
        view.poll();
        if let Ok(frame) = got.recv_timeout(std::time::Duration::from_millis(5)) {
            let last = until(&frame);
            heard.push(frame);
            if last {
                return heard;
            }
        }
    }
    panic!("never came: {heard:?}");
}

/// The coordinator, as the worker lists it.
fn coordinator() -> hosts::Host {
    hosts::Host {
        id: hosts::COORDINATOR.into(),
        name: "Coordinator".into(),
        url: Some("wss://hub.example/v1".into()),
        here: false,
        linked: true,
        needs_update: false,
    }
}

#[test]
fn the_coordinator_nobody_chose_is_named_and_offers_the_others_when_out_of_reach() {
    let mut view = view(&fixture("sync.json")[..1]);
    // Where nothing chosen leads isn't read yet: no place is claimed.
    view.start = Start::Off(Off::new(hosts::NO_WORKER.into()));
    view.poll();
    let top = drawn(&mut view, 100, 24)[0].clone();
    assert!(!top.contains(" on "), "{top}");
    assert!(view.dialog.is_none(), "there is nothing to offer");
    view.start = Start::Detached;
    view.host = Some(coordinator());
    assert!(drawn(&mut view, 100, 24)[0].starts_with("Chats  on the coordinator"));
    // It shows this computer's chats too: what opens here needs no word on it.
    assert_eq!(view.on_another_computer(), None);
    view.model.apply(Incoming::Link(Link::Waiting(2.0)));
    view.poll();
    let screen = drawn(&mut view, 100, 24).join("\n");
    assert!(
        screen.contains("Can't connect to the coordinator."),
        "{screen}"
    );
    assert_eq!(view.place(), "the coordinator");
}

#[test]
fn leaving_a_computer_holds_its_messages_until_it_is_chosen_again() {
    use crate::chat::attach::Attachment;
    use vendetta_kit::models::Delivery;
    let folder = tempfile::tempdir().unwrap();
    let file = |name: &str| {
        let path = folder.path().join(name);
        std::fs::write(&path, "kale").unwrap();
        Attachment::from_path(&path).unwrap()
    };
    let mut view = on_pi();
    let pi = view.host.clone().unwrap();
    view.open_chat("t1");
    // One written and not answered, one whose file is still going, one
    // refused, and a file in the box.
    let asked = view.model.send("t1", "hi", None, &[], &[]).unwrap();
    let files = [file("clip.mp4")];
    let going = view.model.send("t1", "see", None, &files, &[]).unwrap();
    let refused = view.model.send("t1", "no", None, &[], &[]).unwrap();
    view.model.apply(Incoming::Frame(
        json!({"type": "send_failed", "client_id": refused, "message": "No."}),
    ));
    view.model.stop("t1");
    view.composer.attach(vec![file("next.txt")]).unwrap();
    assert_eq!(view.leave(), Some(Some("w3".into())));
    // Left again before it linked, it holds them still.
    view.come_back(hosts::Chosen::from(&pi));
    assert_eq!(view.leave(), Some(Some("w3".into())));
    view.come_back(hosts::Chosen::from(&pi));

    let is = |frame: &Value, kind: &str| frame["type"] == kind;
    let heard = linked(&mut view, |frame| is(frame, "upload_start"));
    let sends: Vec<_> = heard.iter().filter(|frame| is(frame, "send")).collect();
    assert_eq!(sends.len(), 1, "{heard:?}");
    assert_eq!(sends[0]["client_id"], json!(asked));
    assert!(
        heard.iter().all(|frame| frame["action"] != "stop"),
        "a stop comes too late: {heard:?}"
    );
    let delivery = |view: &ChatView, id: &str| view.model.chat.find_local(id).unwrap().delivery;
    assert_eq!(delivery(&view, &going), Some(Delivery::Sending));
    assert_eq!(delivery(&view, &refused), Some(Delivery::Failed));
    assert_eq!(view.composer.attachments().len(), 1);

    // Left once more without an answer: it goes again, under its ID.
    assert!(view.leave().is_some());
    view.come_back(hosts::Chosen::from(&pi));
    let heard = linked(&mut view, |frame| is(frame, "upload_start"));
    let sends: Vec<_> = heard.iter().filter(|frame| is(frame, "send")).collect();
    assert_eq!(sends.len(), 1, "{heard:?}");
    assert_eq!(sends[0]["client_id"], json!(asked));
    assert_eq!(delivery(&view, &asked), Some(Delivery::Sending));
}

#[test]
fn an_offer_waits_while_text_is_typed() {
    let mut view = on_pi();
    view.focus = Focus::Search;
    view.model.apply(Incoming::Link(Link::Waiting(2.0)));
    view.poll();
    drawn(&mut view, 100, 24);
    assert!(view.dialog.is_none(), "its keys would pick a computer");
    view.focus = Focus::List;
    drawn(&mut view, 100, 24);
    assert!(view.dialog.is_some());
}

#[test]
fn an_offer_goes_once_the_chosen_computer_answers() {
    let mut view = on_pi();
    view.model.apply(Incoming::Link(Link::Waiting(2.0)));
    view.poll();
    drawn(&mut view, 100, 24);
    assert!(view.dialog.is_some());
    view.model.apply(Incoming::Link(Link::Online));
    assert!(view.poll());
    assert!(view.dialog.is_none(), "Enter would leave pi");
    // A later drop says so without taking the keys.
    view.model.apply(Incoming::Link(Link::Waiting(1.0)));
    view.poll();
    let screen = drawn(&mut view, 100, 24).join("\n");
    assert!(screen.contains("can't reach pi"), "{screen}");
    assert!(view.dialog.is_none());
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
    drawn(&mut view, 120, 30);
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
    // Cut so the row's age still shows.
    assert!(
        tall[at].contains("Draft: check the") && tall[at].contains("…"),
        "{tall:#?}"
    );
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
    drawn(&mut view, 120, 30);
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
            "Make ephemeral",
            "Usage & context",
            "View terminal",
            "Rename…",
            "Change picture…",
            "Snooze…",
            "Settle",
            "Managers…",
            "Pin to board",
            "Restart",
            "Stop agent",
            "Delete agent…"
        ]
    );
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(screen.contains("This chat · 1–9 or ↑↓ Enter"), "{screen}");
    // 2 pins it, 3 mutes it, as the apps do.
    view.model.outbox.clear();
    press(&mut view, KeyCode::Char('2'));
    assert!(view.chat_menu.is_none());
    let sent = view.model.outbox.clone();
    assert!(
        sent.iter().any(|f| f["type"] == "agents"
            && f["action"] == "pin"
            && f["args"] == json!({"topic": "t2", "pinned": true})),
        "{sent:?}"
    );
    view.key(alt_period);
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
    for _ in 0..12 {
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
    for never in ["Keep", "Rename…", "Delete agent…", "Make ephemeral"] {
        assert!(!master.iter().any(|l| l == never), "{never}: {master:?}");
    }
    // A running manager: Interrupt first, its team's model, and Stop managing.
    view.model.chat.state.topics.get_mut("t1").unwrap().manager = true;
    view.open_chat("t1");
    view.key(alt_period);
    let menu = view.chat_menu.take().unwrap();
    let labels: Vec<String> = menu.entries.iter().map(|e| e.label.clone()).collect();
    assert_eq!(labels[1], "Interrupt", "{labels:?}");
    assert!(
        labels.iter().any(|l| l == "Team model & effort…")
            && labels.iter().any(|l| l == "Stop managing…")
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
    // Stop managing asks, then releases the team.
    view.key(alt_period);
    let at = labels.iter().position(|l| *l == "Stop managing…").unwrap();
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
fn another_login_restarts_the_agent_and_asks_again_when_it_is_busy() {
    crate::harnesses::tests::defaults();
    crate::launch_options::tests::placed(json!({
        "providers": [{"provider": "claude", "logins": [
            {"provider": "claude", "source": "own", "label": "Claude"},
            {"provider": "claude", "source": "coordinator", "label": "Claude"},
        ]}],
    }));
    let mut frames = fixture("sync.json")[..1].to_vec();
    frames[0]["features"]["restart_login"] = json!(true);
    let mut view = view(&frames);
    let own = json!({"provider": "claude", "source": "own"});
    let read = json!({"provider": "claude", "login": own, "logins": [own]});
    view.model.infos.entry("t2".into()).or_default().read =
        Some((usage::parse(&read).unwrap(), now_ms()));
    view.dialog = Some(Dialog::Usage(usage::UsageDialog::new("t2", false)));
    // It opens on the login it runs on, which changes nothing.
    press(&mut view, KeyCode::Char('l'));
    press(&mut view, KeyCode::Enter);
    assert!(matches!(&view.dialog, Some(Dialog::Usage(_))));
    press(&mut view, KeyCode::Char('l'));
    press(&mut view, KeyCode::Down);
    press(&mut view, KeyCode::Enter);
    let asks = |view: &ChatView, said: &str| {
        matches!(&view.dialog, Some(Dialog::Confirm { title, body, .. })
            if title.starts_with("Restart ") && title.contains(" with ") && body.contains(said))
    };
    assert!(asks(&view, "The conversation goes on."));
    let restarts = |view: &ChatView| {
        let sent = view.model.outbox.iter();
        sent.filter(|f| f["action"] == "restart").count()
    };
    assert_eq!(restarts(&view), 0, "nothing goes before the confirmation");
    press(&mut view, KeyCode::Enter);
    let sent = view.model.outbox.last().unwrap().clone();
    let login = json!({"provider": "claude", "source": "coordinator"});
    assert_eq!(sent["args"], json!({"topic": "t2", "login": login}));
    let answer = |view: &mut ChatView, sent: &Value, ok: bool, message: &str| {
        let mut changed = model::Changed::default();
        let frame = json!({"type": "agents_result", "request": sent["request"],
            "action": "restart", "ok": ok, "message": message, "result": {"restarted": ok}});
        view.absorb(Incoming::Frame(frame), &mut changed);
        view.settle(changed);
    };
    answer(&mut view, &sent, false, "busy: It is in a turn");
    assert!(asks(&view, "current turn stops"));
    press(&mut view, KeyCode::Char('y'));
    let forced = view.model.outbox.last().unwrap().clone();
    assert_eq!(
        forced["args"],
        json!({"topic": "t2", "force": true, "login": login})
    );
    answer(&mut view, &forced, true, "");
    let (said, failed) = view.model.toast.clone().unwrap();
    assert!(said.contains(" goes on with ") && !failed, "{said}");
}

#[test]
fn switch_headless_from_chat_menu_sends_headless_and_forces_when_busy() {
    crate::harnesses::tests::defaults();
    crate::launch_options::tests::placed(json!({"headless": {"host": {"claude": false}}}));
    let mut frames = fixture("sync.json")[..1].to_vec();
    frames[0]["features"]["restart_headless"] = json!(true);
    for topic in frames[0]["topics"].as_array_mut().unwrap() {
        if topic["id"] == "t2" {
            topic["provider"] = json!("claude");
        }
    }
    let mut view = view(&frames);
    pick_from_menu(&mut view, "t2", "Go on headless");
    assert!(
        matches!(&view.dialog, Some(Dialog::Confirm { title, body, .. })
            if title == "Go on headless?" && body.contains("without a terminal"))
    );
    press(&mut view, KeyCode::Enter);
    let sent = view.model.outbox.last().unwrap().clone();
    assert_eq!(sent["action"], "restart");
    assert_eq!(sent["args"], json!({"topic": "t2", "headless": true}));
    // Refused as busy: asks again with the switch wording and sends force + headless.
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
        matches!(&view.dialog, Some(Dialog::Confirm { title, body, .. })
            if title == "Go on headless?" && body.contains("current turn stops"))
    );
    view.model.outbox.clear();
    press(&mut view, KeyCode::Char('y'));
    let forced = view.model.outbox[0].clone();
    assert_eq!(
        forced["args"],
        json!({"topic": "t2", "force": true, "headless": true})
    );
    // A forced restart that still gets busy: shows the refusal toast instead of looping.
    let mut changed = model::Changed::default();
    view.absorb(
        Incoming::Frame(
            json!({"type": "agents_result", "request": forced["request"], "action": "restart",
            "ok": false, "message": "busy: Still in a turn"}),
        ),
        &mut changed,
    );
    view.settle(changed);
    assert!(view.dialog.is_none());
    assert_eq!(
        view.model
            .toast
            .as_ref()
            .map(|(text, err)| (text.as_str(), *err)),
        Some(("Still in a turn", true))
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
    // Shift+Up moves the chat up, in the server's list.
    let rows = ["t1", "t2", "t3"].map(|topic| json!({"topic": topic, "depth": 0, "band": "live"}));
    view.model.chat.state.list =
        serde_json::from_value(json!({"sections": [{"id": "g", "title": "g", "rows": rows}]}))
            .unwrap();
    view.rebuild();
    view.focus = Focus::List;
    view.selected = view
        .rows
        .iter()
        .position(|r| r.topic() == Some("t2"))
        .unwrap();
    view.model.outbox.clear();
    view.key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
    assert_eq!(first_chat(&view).as_deref(), Some("t2"), "{:?}", view.rows);
    assert_eq!(view.model.outbox[0]["action"], "reorder");
    assert_eq!(
        view.model.outbox[0]["args"],
        json!({"topics": ["t2", "t1", "t3"]})
    );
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

/// The message box's rule says what the agent runs on and how full its context is: read as the
/// chat shows and again as a turn ends or the server says so, never built into the messages.
#[test]
fn the_message_box_says_the_model_and_how_full_the_context_is() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.model.open = Some("t2".into());
    let asked = |view: &ChatView| -> Vec<Value> {
        let asked = view.model.outbox.iter().filter(|f| f["action"] == "info");
        asked.cloned().collect()
    };
    let answer = |view: &mut ChatView, context: Value| {
        let request = asked(view).last().unwrap()["request"].clone();
        // What the chat being looked at changed is told with the next frame, whichever it is.
        view.absorb(
            Incoming::Frame(json!({"type": "pong"})),
            &mut model::Changed::default(),
        );
        let before = view.generation;
        let mut changed = model::Changed::default();
        view.absorb(
            Incoming::Frame(json!({"type": "agents_result", "request": request, "action": "info",
                "ok": true, "value": {"provider": "claude", "supported": true,
                    "model": {"id": "opus", "name": "Opus 5.6", "effort": "high"}, "context": context}})),
            &mut changed,
        );
        assert!(changed.any());
        assert_eq!(
            view.generation, before,
            "the messages stay as they were built"
        );
    };
    view.poll();
    view.poll();
    assert_eq!(asked(&view).len(), 1, "once");
    answer(&mut view, json!({"used": 420_000, "window": 1_000_000}));
    let wide = drawn(&mut view, 120, 40).join("\n");
    assert!(wide.contains("─ Opus 5.6 · high · 42% ─"), "{wide}");
    view.poll();
    assert_eq!(asked(&view).len(), 1);

    // Its context compacted: none is said until the next response counts it.
    let mut topic = view.model.topic("t2").unwrap().clone();
    topic.choice_ms = Some(1_700_000_000_000);
    view.model.chat.state.topics.insert("t2".into(), topic);
    view.poll();
    assert_eq!(asked(&view).len(), 2);
    answer(&mut view, Value::Null);
    let wide = drawn(&mut view, 120, 40).join("\n");
    assert!(wide.contains("─ Opus 5.6 · high ─"), "{wide}");
}

/// Read again as a chat is opened again, whatever ran meanwhile, and while its turn runs on
/// screen: a compaction in the middle of one leaves no figure until the next response.
#[test]
fn the_figure_is_read_again_on_coming_back_and_while_a_turn_runs_on_screen() {
    let mut view = view(&fixture("sync.json")[..1]);
    let asked = |view: &ChatView, topic: &str| {
        let asked = view.model.outbox.iter();
        asked
            .filter(|f| f["action"] == "info" && f["args"]["topic"] == topic)
            .count()
    };
    let answer = |view: &mut ChatView, context: Value| {
        let last = view.model.outbox.iter().rfind(|f| f["action"] == "info");
        let request = last.unwrap()["request"].clone();
        view.absorb(
            Incoming::Frame(json!({"type": "agents_result", "request": request, "action": "info",
                "ok": true, "value": {"provider": "claude", "supported": true, "context": context}})),
            &mut model::Changed::default(),
        );
    };
    let known = || json!({"used": 5, "window": 100});
    for topic in ["t1", "t2", "t1"] {
        view.model.open_chat(topic);
        view.poll();
        answer(&mut view, known());
    }
    assert_eq!(asked(&view, "t1"), 2, "a whole turn may have run meanwhile");
    view.model.open_chat("t1");
    view.poll();
    assert_eq!(asked(&view, "t1"), 2, "it was open all along");

    let run = |view: &mut ChatView, state| {
        let topic = view.model.chat.state.topics.get_mut("t1").unwrap();
        topic.state = state;
    };
    let later = |view: &mut ChatView| {
        view.model.infos.get_mut("t1").unwrap().asked_ms -= usage::FIGURE_MS;
        view.poll();
    };
    run(&mut view, AgentState::Running);
    view.model.infos.get_mut("t1").unwrap().moment = None;
    view.poll();
    answer(&mut view, Value::Null);
    drawn(&mut view, 120, 40);
    view.poll();
    assert_eq!(asked(&view, "t1"), 3, "not yet");
    later(&mut view);
    assert_eq!(asked(&view, "t1"), 4);
    answer(&mut view, known());
    view.set_in_front(false);
    later(&mut view);
    assert_eq!(asked(&view, "t1"), 4, "another window is in front");
    view.set_in_front(true);
    view.poll();
    assert_eq!(asked(&view, "t1"), 5);
    // One that never names a window isn't asked for it.
    answer(&mut view, json!({"used": 5}));
    later(&mut view);
    assert_eq!(asked(&view, "t1"), 5);
    answer(&mut view, known());
    run(&mut view, AgentState::Idle);
    view.poll();
    answer(&mut view, known());
    later(&mut view);
    assert_eq!(asked(&view, "t1"), 6, "its turn's end alone");
}

#[test]
fn in_a_narrow_box_the_figure_stays_and_the_effort_goes_first() {
    let info = |used: u64, window: Option<u64>| usage::Info {
        model: Some(usage::Model {
            name: "Opus 5.6".into(),
            effort: Some("high".into()),
            ..usage::Model::default()
        }),
        context: Some((used, window)),
        ..usage::Info::default()
    };
    let words = |info: &usage::Info, room| {
        usage::facts(info, room).map(|line| line.to_string().trim().to_owned())
    };
    let some = info(42, Some(100));
    assert_eq!(words(&some, 23).as_deref(), Some("Opus 5.6 · high · 42%"));
    assert_eq!(words(&some, 22).as_deref(), Some("Opus 5.6 · 42%"));
    assert_eq!(words(&some, 15).as_deref(), Some("42%"));
    assert_eq!(words(&some, 4), None);
    // A harness that tells no window: no figure.
    assert_eq!(
        words(&info(42, None), 40).as_deref(),
        Some("Opus 5.6 · high")
    );
    let tone = |used| {
        let line = usage::facts(&info(used, Some(100)), 40).unwrap();
        let figure = line.spans.iter().find(|span| span.content.ends_with('%'));
        figure.unwrap().style.fg.unwrap()
    };
    assert_eq!(
        [tone(79), tone(80), tone(95)],
        [
            crate::dialog::MUTED,
            crate::dialog::YELLOW,
            crate::dialog::RED
        ]
    );
}

#[test]
fn usage_reads_the_agent_and_switches_its_model_and_effort_as_the_apps() {
    let mut view = view(&fixture("sync.json")[..1]);
    pick_from_menu(&mut view, "t2", "Usage & context");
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
                "limits": [{"name": "Weekly", "used_percent": 41.6},
                    {"name": "5-hour", "used_percent": 7.0, "as_of_ms": now_ms() - 3 * 3_600_000}]}}),
        ),
        &mut changed,
    );
    let screen = drawn(&mut view, 120, 50).join("\n");
    for shown in [
        "Opus (latest)",
        "high effort",
        "713k of 1M tokens · 71%",
        "Weekly",
        "42% used · age unknown",
        "7% used · as of 3 hours ago",
        "m switch model",
    ] {
        assert!(screen.contains(shown), "{shown} in {screen}");
    }
    // A model switched elsewhere, which only its topic tells: read again at once, once.
    let reads = |view: &ChatView| {
        let asked = view.model.outbox.iter().filter(|f| f["action"] == "info");
        asked.count()
    };
    assert!(view.model.online());
    view.poll();
    assert_eq!(reads(&view), 1, "read just now");
    let listed = fixture("sync.json")[0]["topics"].take();
    let mut topics = listed.as_array().unwrap().iter();
    let mut topic = topics.find(|t| t["id"] == "t2").unwrap().clone();
    topic["choice_ms"] = json!(1_700_000_000_000_i64);
    let told = json!({"type": "topic", "seq": 900, "topic": topic});
    view.absorb(Incoming::Frame(told), &mut changed);
    view.poll();
    view.poll();
    assert_eq!(reads(&view), 2);
    let again = view.model.outbox.last().unwrap()["request"].clone();
    let answer = json!({"type": "agents_result", "request": again, "action": "info", "ok": true,
        "value": {"provider": "claude", "supported": true,
            "model": {"id": "opus", "name": "Opus (latest)", "effort": "low"},
            "plan": "max 20x", "limits": []}});
    view.absorb(Incoming::Frame(answer), &mut changed);
    let screen = drawn(&mut view, 120, 50).join("\n");
    assert!(screen.contains("low effort"), "{screen}");
    let why = "Not known yet: they come with the next answer";
    assert!(screen.contains(why), "a plan never stands alone: {screen}");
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
    // A chat whose band changed (its agent exited) is still the same chat: held in place.
    let index = shown.iter().position(|row| row.topic().is_some()).unwrap();
    let mut banded = shown.clone();
    if let list::Row::Chat { band, .. } = &mut banded[index] {
        *band = Some(vendetta_app_wire::ListBand::Exited);
    }
    view.rows = banded.clone();
    view.relist();
    assert_eq!(view.rows.len(), banded.len());
    assert!(view.rows.iter().zip(&banded).all(|(a, b)| a.same_place(b)));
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
fn a_managers_menu_sets_whether_its_team_updates_alert_the_owner() {
    let mut view = view(&fixture("sync.json")[..1]);
    {
        let topic = view.model.chat.state.topics.get_mut("t1").unwrap();
        topic.manager = true;
        topic.team_updates = Some(false);
    }
    view.open_chat("t1");
    let alt_period = KeyEvent::new(KeyCode::Char('.'), KeyModifiers::ALT);
    view.key(alt_period);
    let menu = view.chat_menu.take().unwrap();
    let at = menu
        .entries
        .iter()
        .position(|e| e.label == "Notify on team updates")
        .unwrap_or_else(|| panic!("{:?}", menu.entries));
    view.chat_menu = Some(menu);
    view.model.outbox.clear();
    for _ in 0..at {
        press(&mut view, KeyCode::Down);
    }
    press(&mut view, KeyCode::Enter);
    let sent = view.model.outbox.clone();
    assert!(
        sent.iter().any(|f| f["type"] == "agents"
            && f["action"] == "set_team_updates"
            && f["args"] == json!({"topic": "t1", "on": true})),
        "{sent:?}"
    );
    // The chat's own setting changes it back once the server says so.
    view.model
        .chat
        .state
        .topics
        .get_mut("t1")
        .unwrap()
        .team_updates = Some(true);
    view.key(alt_period);
    let labels: Vec<_> = view
        .chat_menu
        .take()
        .unwrap()
        .entries
        .into_iter()
        .map(|e| e.label)
        .collect();
    assert!(
        labels.contains(&"Quiet team updates".to_owned()),
        "{labels:?}"
    );
}

#[test]
fn a_chat_of_a_worker_out_of_reach_is_read_only() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.model.apply(Incoming::Frame(
        json!({"type": "ui", "version": 1, "contributions": [
            {"plugin": "dashboard", "id": "pin", "slot": "chat_menu", "label": "Pin to board",
                "on": {"action": "pin"}},
        ]}),
    ));
    let mut endpoints = vendetta_kit::connect::Endpoints::new("ws://127.0.0.1:1/v1");
    endpoints.serving(Some("w1"), None);
    let listed = |id: &str, name: &str, state| vendetta_kit::connect::Worker {
        needs_update: false,
        id: id.into(),
        name: name.into(),
        url: None,
        state,
    };
    endpoints.workers(vec![
        listed("w1", "box", vendetta_app_wire::WorkerState::Linked),
        listed("w2", "pi", vendetta_app_wire::WorkerState::Unreachable),
    ]);
    view.model
        .apply(Incoming::Endpoint(Box::new(endpoints.clone())));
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
            Act::Find
                | Act::Mute(_)
                | Act::Read
                | Act::Usage
                | Act::Snooze(_)
                | Act::Settle(_)
                | Act::Delete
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

#[test]
fn a_deletion_waits_for_its_computer_is_taken_back_and_says_why_it_was_refused() {
    use chat_actions::Act;
    let mut view = view(&fixture("sync.json")[..1]);
    view.open_chat("t2");
    view.model.outbox.clear();
    view.model.delete("t2");
    let request = view.model.outbox[0]["request"].clone();
    view.model.apply(Incoming::Frame(
        json!({"type": "agents_result", "request": request, "ok": true,
               "value": {"waits": true, "computer": "mini"}}),
    ));
    // Nothing is deleted yet: the chat stays open.
    let (said, _) = view.model.toast.take().unwrap();
    assert!(
        said.ends_with(" will be deleted when mini is back"),
        "{said}"
    );
    assert_eq!(view.model.open.as_deref(), Some("t2"));

    let now = |view: &mut ChatView, state, reason: Option<&str>| {
        view.model.chat.state.topics.get_mut("t2").unwrap().deletion =
            Some(vendetta_app_wire::TopicDeletion {
                state,
                computer: Some("mini".into()),
                reason: reason.map(str::to_owned),
            });
        view.model.outbox.clear();
        let lines = drawn(view, 120, 30).join("\n");
        view.open_chat_menu();
        let menu = view.chat_menu.take().unwrap();
        let acts: Vec<_> = menu.entries.into_iter().map(|entry| entry.act).collect();
        (lines, acts)
    };
    let (lines, acts) = now(&mut view, vendetta_app_wire::DeletionState::Waits, None);
    assert!(
        lines.contains("Will be deleted when mini is back. "),
        "{lines}"
    );
    assert!(lines.contains("takes it back."), "{lines}");
    assert!(acts.contains(&Act::TakeBack { refused: false }), "{acts:?}");
    assert!(!acts.contains(&Act::Delete), "{acts:?}");
    // Nothing goes to it meanwhile: anything said there would keep it.
    typed(&mut view, "hello");
    press(&mut view, KeyCode::Enter);
    let read = |frame: &serde_json::Value| frame["type"] == "read";
    assert!(
        view.model.outbox.iter().all(read),
        "{:?}",
        view.model.outbox
    );
    view.run_chat_act("t2", Act::TakeBack { refused: false });
    let asked = view.model.outbox.last().unwrap();
    assert_eq!(asked["action"], "take_back_deletion");
    assert_eq!(asked["args"], json!({"topic": "t2"}));

    let why = Some("It is kept; stop keeping it first");
    let (lines, acts) = now(&mut view, vendetta_app_wire::DeletionState::Refused, why);
    assert!(
        lines.contains("Not deleted: it is kept; stop keeping it first"),
        "{lines}"
    );
    assert!(acts.contains(&Act::TakeBack { refused: true }), "{acts:?}");
    assert!(acts.contains(&Act::Delete), "{acts:?}");
}

#[test]
fn a_pinned_chat_lists_first_with_its_mark_and_reorders_only_among_its_group() {
    let mut view = view(&fixture("sync.json")[..1]);
    let chats = |view: &ChatView| -> Vec<String> {
        view.rows
            .iter()
            .filter_map(list::Row::topic)
            .filter(|t| *t != "t0")
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(chats(&view), ["t1", "t2", "t3"]);
    view.model.chat.state.pinned.agents = vec!["t3".into()];
    // The server's list, with the pinned one first in its band; a reorder
    // moves it at once.
    let rows = [("t3", "pinned"), ("t1", "live"), ("t2", "live")]
        .map(|(topic, band)| json!({"topic": topic, "depth": 0, "band": band}));
    view.model.chat.state.list =
        serde_json::from_value(json!({"sections": [{"id": "g", "title": "g", "rows": rows}]}))
            .unwrap();
    view.rebuild();
    assert_eq!(chats(&view), ["t3", "t1", "t2"]);
    let pin = IconSet::detect(vendetta_protocol::Icons::Text)
        .get(Icon::Pinned)
        .to_owned();
    let lines = drawn(&mut view, 120, 30);
    let line = |title: &str| lines.iter().find(|line| line.contains(title)).unwrap();
    assert!(line("Resumed").contains(&pin), "{lines:?}");
    assert!(!line("Fix it").contains(&pin), "{lines:?}");
    // The first live chat goes no higher: the pinned one is another group.
    view.focus = Focus::List;
    let select = |view: &mut ChatView, topic: &str| {
        view.selected = view
            .rows
            .iter()
            .position(|r| r.topic() == Some(topic))
            .unwrap();
    };
    select(&mut view, "t1");
    view.model.outbox.clear();
    view.key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
    assert!(view.model.outbox.is_empty(), "{:?}", view.model.outbox);
    assert_eq!(chats(&view), ["t3", "t1", "t2"]);
    // Among the live ones it moves, and sends only them.
    select(&mut view, "t2");
    view.key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
    assert_eq!(view.model.outbox[0]["action"], "reorder");
    assert_eq!(
        view.model.outbox[0]["args"],
        json!({"topics": ["t2", "t1"]})
    );
    assert_eq!(chats(&view), ["t3", "t2", "t1"]);
}

#[test]
fn the_list_shows_the_servers_order_as_given() {
    let mut view = view(&fixture("sync.json")[..1]);
    // No client sort makes this: Chats after a project, an older chat above
    // newer ones, a member beneath a chat that manages nobody here.
    let row = |topic: &str, depth: u32| json!({"topic": topic, "depth": depth, "band": "live"});
    view.model.chat.state.list = serde_json::from_value(json!({
        "master": "t0",
        "sections": [
            {"id": "g1", "title": "vendetta", "rows": [row("t2", 0), row("t1", 1)]},
            {"id": "chats", "title": "Chats", "rows": [row("t3", 0)]},
        ],
    }))
    .unwrap();
    view.rebuild();
    let shown: Vec<String> = view
        .rows
        .iter()
        .map(|row| match row {
            list::Row::Section { title, .. } => format!("# {title}"),
            list::Row::Chat { topic, depth, .. } => format!("{depth} {topic}"),
        })
        .collect();
    assert_eq!(
        shown,
        ["0 t0", "# vendetta", "0 t2", "1 t1", "# Chats", "0 t3"]
    );
    // A search keeps the server's order and a match's manager.
    view.filter.query = "Fix".into();
    view.rebuild();
    let topics: Vec<&str> = view.rows.iter().filter_map(list::Row::topic).collect();
    assert_eq!(topics, ["t2", "t1"]);
}

fn team_topic(id: &str, title: &str, state: &str, group: Option<&str>, extra: Value) -> Value {
    let mut t = json!({"created_ms": 1700000000000i64, "ephemeral": false, "id": id, "kept": false,
        "manager": false, "master": id == "t0", "muted": false, "read": "0", "reload_pending": false,
        "state": state, "title": title});
    if let Some(group) = group {
        t["group"] = json!(group);
    }
    for (k, v) in extra.as_object().unwrap() {
        t[k] = v.clone();
    }
    t
}

/// A running manager, Lead, in vendetta, with one member, Member, whose
/// own row is in website, and unread there; Failing, a declared agent whose
/// start failed; and Loose, in no project.
fn teams() -> Value {
    let mut s = fixture("sync.json")[0].clone();
    s["groups"] = json!([{"id": "g1", "name": "vendetta"}, {"id": "g2", "name": "website"}]);
    s["topics"] = json!([
        team_topic("t0", "Master", "idle", None, json!({})),
        team_topic(
            "t1",
            "Lead",
            "running",
            Some("g1"),
            json!({"manager": true})
        ),
        team_topic(
            "t2",
            "Member",
            "idle",
            Some("g2"),
            json!({"managers": ["t1"]})
        ),
        team_topic("t3", "Loose", "idle", None, json!({})),
        team_topic(
            "t4",
            "Failing",
            "exited",
            Some("g1"),
            json!({"declared": {"folder": "/p", "worker": "lab", "id": "failing", "paused": false, "idle_stopped": false, "failed": "crash_loop"}})
        ),
    ]);
    let row = |t: &str, depth: u32| json!({"band": "live", "depth": depth, "topic": t});
    s["list"] = json!({"master": "t0", "sections": [
        {"id": "g1", "title": "vendetta", "rows": [row("t1", 0), row("t2", 1), row("t4", 0)]},
        {"id": "g2", "title": "website", "rows": [row("t2", 0)]},
        {"id": "Other", "title": "Other", "rows": [row("t3", 0)]},
    ]});
    s["messages"] = json!([
        {"format": "markdown", "from": "agent", "id": "150", "kind": "text", "text": "Member's news", "topic": "t2", "ts": 1700000000150i64},
    ]);
    s
}

/// Opens a listed chat by its row's key.
fn open_row(view: &mut ChatView, topic: &str) {
    let at = view
        .rows
        .iter()
        .filter_map(list::Row::topic)
        .position(|t| t == topic)
        .unwrap();
    typed(view, &list::row_key(at).unwrap());
    assert_eq!(view.model.open.as_deref(), Some(topic));
}

#[test]
fn a_member_lists_once_under_its_manager_and_chats_with_no_project_are_other() {
    let mut view = view(&[teams()]);
    let shown = drawn(&mut view, 100, 24);
    let members: Vec<&String> = shown.iter().filter(|r| r.contains("Member ")).collect();
    assert_eq!(members.len(), 1, "{shown:#?}");
    assert!(members[0].starts_with(" 3   ○ Member"), "{shown:#?}");
    // website's only row went under Lead: its project stays listed, empty.
    assert!(shown.iter().any(|r| r.starts_with("website ")));
    // Searching "other" finds the chat in no project.
    press(&mut view, KeyCode::Char('/'));
    typed(&mut view, "other");
    let found = drawn(&mut view, 100, 24);
    assert!(found.iter().any(|r| r.contains("○ Loose")), "{found:#?}");
}

/// Opens the open chat's Alt+. menu at `label` and picks it.
fn pick(view: &mut ChatView, label: &str) {
    view.key(KeyEvent::new(KeyCode::Char('.'), KeyModifiers::ALT));
    let menu = view.chat_menu.as_mut().unwrap();
    menu.at = menu
        .entries
        .iter()
        .position(|e| e.label == label)
        .unwrap_or_else(|| panic!("{label}: {:?}", menu.entries));
    press(view, KeyCode::Enter);
}

#[test]
fn a_declared_chat_starts_on_the_worker_that_runs_its_file() {
    let mut view = view(&[teams()]);
    open_row(&mut view, "t4");
    view.model.outbox.clear();
    pick(&mut view, "Start");
    let sent = &view.model.outbox[0];
    assert_eq!(sent["action"], "start_declared");
    assert_eq!(
        sent["args"],
        json!({"folder": "/p", "at": "lab", "id": "failing"})
    );
}

#[test]
fn snooze_offers_the_kits_choices_and_settle_acts_at_once() {
    let mut view = view(&[teams()]);
    open_row(&mut view, "t3");
    view.model.outbox.clear();
    pick(&mut view, "Snooze…");
    let shown = drawn(&mut view, 100, 24).join("\n");
    assert!(
        shown.contains("In 1 hour") && shown.contains("Tomorrow morning"),
        "{shown}"
    );
    assert!(shown.contains("Pick a time…"), "{shown}");
    press(&mut view, KeyCode::Char('1'));
    assert!(view.dialog.is_none());
    let sent = view.model.outbox.clone();
    let snooze = sent
        .iter()
        .find(|f| f["type"] == "agents" && f["action"] == "snooze")
        .unwrap_or_else(|| panic!("{sent:?}"));
    assert_eq!(snooze["args"]["topic"], "t3");
    assert!(snooze["args"]["until_ms"].as_i64().unwrap() > now_ms());
    answer(&mut view, json!({"ok": true, "value": {}}));
    // Settle goes with no question, and the menu then offers the way back.
    view.model.outbox.clear();
    pick(&mut view, "Settle");
    let sent = view.model.outbox.clone();
    assert!(
        sent.iter()
            .any(|f| f["action"] == "settle" && f["args"] == json!({"topic": "t3"})),
        "{sent:?}"
    );
    // A time typed that is not one is refused and nothing goes.
    pick(&mut view, "Snooze…");
    press(&mut view, KeyCode::End);
    press(&mut view, KeyCode::Enter);
    assert!(matches!(&view.dialog, Some(Dialog::Snooze(p)) if p.typed.is_some()));
    typed(&mut view, "soon");
    view.model.outbox.clear();
    press(&mut view, KeyCode::Enter);
    assert!(matches!(view.dialog, Some(Dialog::Snooze(_))));
    assert!(view.model.outbox.iter().all(|f| f["action"] != "snooze"));
}

/// Answers the last `agents` request sent.
fn answer(view: &mut ChatView, reply: Value) -> Value {
    let sent = view
        .model
        .outbox
        .iter()
        .rev()
        .find(|f| f["type"] == "agents")
        .unwrap()
        .clone();
    let mut frame = json!({"type": "agents_result", "request": sent["request"]});
    for (key, value) in reply.as_object().unwrap() {
        frame[key] = value.clone();
    }
    view.model.apply(Incoming::Frame(frame));
    sent
}

fn shows(view: &mut ChatView, text: &str) -> bool {
    drawn(view, 100, 24).iter().any(|row| row.contains(text))
}

#[test]
fn agent_actions_toast_in_the_kits_words() {
    let mut view = view(&[teams()]);
    open_row(&mut view, "t3");
    pick(&mut view, "Make ephemeral");
    answer(&mut view, json!({"ok": true, "value": {}}));
    assert!(shows(&mut view, "Loose deletes after 30 min idle"));
    // A restart's refusal loses its code.
    pick(&mut view, "Restart");
    press(&mut view, KeyCode::Char('y'));
    answer(
        &mut view,
        json!({"ok": false, "message": "worker_unreachable: Its worker is away"}),
    );
    assert!(shows(&mut view, "Its worker is away"));
    assert!(!shows(&mut view, "worker_unreachable"));
    // A member leaves its one manager's team, named.
    open_row(&mut view, "t2");
    pick(&mut view, "Remove from Lead's team");
    let sent = answer(&mut view, json!({"ok": true, "value": {}}));
    assert_eq!(sent["args"], json!({"topics": ["t2"], "manager": "t1"}));
    assert!(shows(&mut view, "Removed from Lead's team"));
}

/// The colour a menu entry's label is drawn in.
fn label_colour(view: &mut ChatView, label: &str) -> ratatui::style::Color {
    let icons = IconSet::detect(vendetta_protocol::Icons::Text);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 40)).unwrap();
    terminal
        .draw(|frame| view.draw(frame, frame.area(), &icons, false, None))
        .unwrap();
    let buffer = terminal.backend().buffer();
    for y in 0..40 {
        let row: String = (0..100).map(|x| buffer[(x, y)].symbol()).collect();
        if let Some(at) = row.find(&format!(" {label} ")) {
            let x = row[..at + 1].chars().count() as u16;
            return buffer[(x, y)].fg;
        }
    }
    panic!("{label} not drawn");
}

#[test]
fn the_chat_menu_dims_what_the_kit_disables_and_runs_none_of_it() {
    let mut view = view(&[teams()]);
    open_row(&mut view, "t1");
    pick(&mut view, "Stop agent");
    assert!(matches!(view.dialog, Some(Dialog::Stop { .. })));
    press(&mut view, KeyCode::Char('y'));
    // The stop is on its way, and has reached the agent, which runs on:
    // Stop and Restart are dimmed, the rest are not.
    view.model
        .chat
        .state
        .topics
        .get_mut("t1")
        .unwrap()
        .stopping_ms = Some(super::now_ms());
    view.key(KeyEvent::new(KeyCode::Char('.'), KeyModifiers::ALT));
    let shown = drawn(&mut view, 100, 40);
    assert!(shown.iter().any(|r| r.contains(" Restart ")), "{shown:#?}");
    assert_eq!(label_colour(&mut view, "Restart"), crate::dialog::MUTED);
    assert_eq!(label_colour(&mut view, "Stop agent"), crate::dialog::MUTED);
    assert_eq!(label_colour(&mut view, "Mute"), crate::dialog::FG);
    // Picked, it does nothing and the menu stays.
    view.chat_menu = None;
    view.model.outbox.clear();
    pick(&mut view, "Restart");
    assert!(view.dialog.is_none() && view.chat_menu.is_some());
    assert!(view.model.outbox.is_empty());
}

#[test]
fn a_manager_with_only_a_members_unread_offers_mark_as_read_for_its_team() {
    let mut view = view(&[teams()]);
    open_row(&mut view, "t1");
    assert_eq!(view.model.unread("t1"), 0);
    view.key(KeyEvent::new(KeyCode::Char('.'), KeyModifiers::ALT));
    assert!(
        drawn(&mut view, 100, 40)
            .iter()
            .any(|r| r.contains(" Mark as read "))
    );
    view.chat_menu = None;
    view.model.outbox.clear();
    pick(&mut view, "Mark as read");
    let read = view
        .model
        .outbox
        .iter()
        .find(|f| f["type"] == "read")
        .unwrap();
    assert_eq!(read["reads"][0]["topic"], "t2");
    assert_eq!(view.model.unread("t2"), 0);
    // Nothing unread left: the menu no longer offers it.
    view.key(KeyEvent::new(KeyCode::Char('.'), KeyModifiers::ALT));
    assert!(
        !drawn(&mut view, 100, 40)
            .iter()
            .any(|r| r.contains(" Mark as read "))
    );
}

#[test]
fn rows_show_the_kits_mark_a_failed_start_and_what_is_on_its_way() {
    let mut view = view(&[teams()]);
    // The list's row, left of the open chat.
    let row = |view: &mut ChatView, title: &str| {
        drawn(view, 100, 24)
            .into_iter()
            .map(|r| r.chars().take(36).collect::<String>())
            .find(|r| r.contains(&format!(" {title} ")))
            .unwrap()
    };
    let failing = row(&mut view, "Failing");
    assert!(
        failing.contains("Failing  Failed to start") && failing.contains("…"),
        "{failing}"
    );
    open_row(&mut view, "t3");
    pick(&mut view, "Mute");
    let loose = row(&mut view, "Loose");
    assert!(loose.contains("Loose  Muting…"), "{loose}");
    answer(&mut view, json!({"ok": true, "value": {}}));
    assert!(!row(&mut view, "Loose").contains("Muting"));
    view.model.rename("t3", "Loose");
    assert!(row(&mut view, "Loose").contains("Loose  Renaming…"));
    view.model.delete("t3");
    assert!(row(&mut view, "Loose").contains("Loose  Deleting…"));
}

#[test]
fn a_long_mark_is_cut_so_the_rows_age_shows_in_a_narrow_list() {
    let mut view = view(&[teams()]);
    let failing = view.model.topic("t4").unwrap().clone();
    let age = vendetta_kit::words::ago(view.model.chat.activity(&failing), super::now_ms());
    for width in [60, 100] {
        let row = drawn(&mut view, width, 24)
            .into_iter()
            .map(|r| r.chars().take(36).collect::<String>())
            .find(|r| r.contains(" Failing "))
            .unwrap();
        assert!(row.contains("Failing  F"), "{row}");
        assert!(row.contains("…"), "{row}");
        assert!(row.trim_end().ends_with(&format!(" {age}")), "{row}");
    }
}

#[test]
fn rows_read_a_force_stop_as_stopping_and_never_say_interrupting() {
    let mut view = view(&[teams()]);
    let row = |view: &mut ChatView| {
        drawn(view, 100, 24)
            .into_iter()
            .map(|r| r.chars().take(36).collect::<String>())
            .find(|r| r.contains(" Lead "))
            .unwrap()
    };
    view.model.interrupt("t1");
    let lead = row(&mut view);
    assert!(!lead.contains("Interrupting"), "{lead}");
    assert!(lead.contains("Lead  Working"), "{lead}");
    // A stop the agent ran on past: forcing it reads as stopping.
    view.model
        .chat
        .state
        .topics
        .get_mut("t1")
        .unwrap()
        .stopping_ms = Some(0);
    view.model.stop("t1");
    assert!(view.model.busy("t1").force_stopping);
    let lead = row(&mut view);
    assert!(lead.contains("Lead  Stopping…"), "{lead}");
    assert!(!lead.contains("Force"), "{lead}");
}

fn live_edits_snapshot(case_index: usize) -> Value {
    let path = std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../../fixtures/kit/live_edits.json");
    let live: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut messages = live["cases"][case_index]["messages"]
        .as_array()
        .unwrap()
        .clone();
    for message in &mut messages {
        message["topic"] = json!("t1");
    }
    let mut snap = fixture("sync.json")[0].clone();
    snap["groups"] = json!([{"id": "g1", "name": "vendetta"}]);
    snap["topics"] = json!([team_topic(
        "t1",
        "Parser",
        "running",
        Some("g1"),
        json!({"turn_started_ms": 1_700_000_000_000_i64}),
    )]);
    snap["messages"] = Value::Array(messages);
    snap
}

#[test]
fn enter_expands_and_collapses_focused_live_edit_card_and_opens_edits_link() {
    let mut view = view(&[live_edits_snapshot(0)]);
    open_row(&mut view, "t1");
    let before = drawn(&mut view, 100, 24);
    assert!(
        before.iter().any(|l| l.contains("▸ src/parse.rs")),
        "{before:#?}"
    );
    assert!(
        before
            .iter()
            .any(|l| l.contains("vendetta://page/diff/work-9")),
        "{before:#?}"
    );
    assert!(
        !before.iter().any(|l| l.contains("let n = 2;")),
        "{before:#?}"
    );

    // Select the first edit card and press Enter: expands in place without leaving Focus::Chat.
    view.model.ui("t1").view.selected = Some(transcript::edit_card_id("t1~0", "ka1"));
    assert!(matches!(
        view.key(KeyEvent::from(KeyCode::Enter)),
        Outcome::Stay
    ));
    assert_eq!(view.focus, Focus::Chat);
    let expanded = drawn(&mut view, 100, 24);
    assert!(
        expanded.iter().any(|l| l.contains("▾ src/parse.rs")),
        "{expanded:#?}"
    );
    assert!(
        expanded.iter().any(|l| l.contains("let n = 2;")),
        "{expanded:#?}"
    );

    // Enter again collapses it.
    assert!(matches!(
        view.key(KeyEvent::from(KeyCode::Enter)),
        Outcome::Stay
    ));
    let collapsed = drawn(&mut view, 100, 24);
    assert!(
        collapsed.iter().any(|l| l.contains("▸ src/parse.rs")),
        "{collapsed:#?}"
    );
    assert!(
        !collapsed.iter().any(|l| l.contains("let n = 2;")),
        "{collapsed:#?}"
    );

    // Selecting the Uncommitted diff link and pressing Enter opens the diff plugin page.
    view.model.ui("t1").view.selected = Some(format!(
        "{}vendetta://page/diff/work-9",
        transcript::EDIT_LINK_PREFIX
    ));
    match view.key(KeyEvent::from(KeyCode::Enter)) {
        Outcome::Page { plugin, page } => {
            assert_eq!(plugin, "diff");
            assert_eq!(page, "work-9");
        }
        other => panic!("expected Outcome::Page, got {other:?}"),
    }
}

#[test]
fn show_live_diffs_false_hides_cards_and_tells_server_in_hello() {
    let config = crate::config::Config {
        show_live_diffs: false,
        ..Default::default()
    };
    let mut model = Model::new(None);
    model.apply(Incoming::Frame(live_edits_snapshot(1)));
    let mut view = ChatView::with(Start::Detached, model, &config, None);
    view.rebuild();
    open_row(&mut view, "t1");
    let lines = drawn(&mut view, 100, 24);
    assert!(
        !lines.iter().any(|l| l.contains("Uncommitted diff")),
        "{lines:#?}"
    );
    assert!(
        !lines.iter().any(|l| l.contains("▸ src/parse.rs")),
        "{lines:#?}"
    );

    // Session sends live_diffs: false in hello when configured off.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        let hello: Value = serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
        socket
            .send(tungstenite::Message::text(
                live_edits_snapshot(1).to_string(),
            ))
            .unwrap();
        hello
    });
    let session = Session::start(
        Settings {
            url: format!("ws://127.0.0.1:{port}/v1"),
            own_worker: None,
            credentials: Credentials::Token("secret".into()),
            device: String::new(),
            keep: false,
            live_diffs: false,
            host: None,
        },
        None,
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut online = false;
    while !online && std::time::Instant::now() < deadline {
        if let Ok(Incoming::Link(session::Link::Online)) = session
            .incoming
            .recv_timeout(std::time::Duration::from_millis(50))
        {
            online = true;
        }
    }
    assert!(online);
    drop(session);
    let hello = server.join().unwrap();
    assert_eq!(hello["live_diffs"], json!(false));
}

fn tool_parts_snapshot(case_index: usize) -> Value {
    let path = std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../../fixtures/kit/tool_parts.json");
    let parts: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut messages = parts["cases"][case_index]["messages"]
        .as_array()
        .unwrap()
        .clone();
    for message in &mut messages {
        message["topic"] = json!("t1");
    }
    let mut snap = fixture("sync.json")[0].clone();
    snap["groups"] = json!([{"id": "g1", "name": "vendetta"}]);
    snap["topics"] = json!([team_topic(
        "t1",
        "Parser",
        "running",
        Some("g1"),
        json!({"turn_started_ms": 1_700_000_000_000_i64}),
    )]);
    snap["messages"] = Value::Array(messages);
    snap
}

#[test]
fn enter_on_tool_row_fetches_detail_caches_in_memory_refreshes_running_and_handles_absent() {
    let mut view = view(&[tool_parts_snapshot(0)]);
    open_row(&mut view, "t1");
    // Unfold the in-between responses run so its inline parts are visible.
    view.model
        .ui("t1")
        .view
        .unfolded
        .insert("responses-t1~0".into());
    view.generation += 1;
    let before = drawn(&mut view, 100, 30);
    assert!(
        before.iter().any(|l| l.contains("▸ ⏺ Bash(cargo test)")),
        "{before:#?}"
    );

    // Focus the Bash tool row and press Enter: expands, shows Loading…, sends tool_detail.
    view.model.outbox.clear();
    view.model.ui("t1").view.selected = Some(transcript::tool_part_id("t1~0", "kb2"));
    assert!(matches!(
        view.key(KeyEvent::from(KeyCode::Enter)),
        Outcome::Stay
    ));
    assert_eq!(view.focus, Focus::Chat);
    assert_eq!(view.model.outbox.len(), 1, "{:?}", view.model.outbox);
    let req = view.model.outbox[0].clone();
    assert_eq!(req["type"], "tool_detail");
    assert_eq!(req["topic"], "t1");
    assert_eq!(req["key"], "kb2");
    let req_id = req["request"].as_str().unwrap().to_owned();

    let loading = drawn(&mut view, 100, 30);
    assert!(
        loading.iter().any(|l| l.contains("▾ ⏺ Bash(cargo test)")),
        "{loading:#?}"
    );
    assert!(
        loading.iter().any(|l| l.contains("Loading…")),
        "{loading:#?}"
    );

    // Reply with a running tool call.
    let mut changed = Changed::default();
    view.absorb(
        Incoming::Frame(json!({
            "type": "tool_detail_result",
            "request": req_id,
            "topic": "t1",
            "key": "kb2",
            "detail": {
                "key": "kb2",
                "name": "Bash",
                "status": "running",
                "input": [{"label": "command", "text": "cargo test -p vendetta-tui", "style": "code"}]
            }
        })),
        &mut changed,
    );
    assert!(changed.open);
    let running = drawn(&mut view, 100, 30);
    assert!(
        running
            .iter()
            .any(|l| l.contains("▾ ⏺ Bash(cargo test)") && l.contains("running")),
        "{running:#?}"
    );
    assert!(
        running
            .iter()
            .any(|l| l.contains("cargo test -p vendetta-tui")),
        "{running:#?}"
    );

    // Collapse with Enter: no request sent.
    view.model.outbox.clear();
    assert!(matches!(
        view.key(KeyEvent::from(KeyCode::Enter)),
        Outcome::Stay
    ));
    assert!(view.model.outbox.is_empty());

    // Re-expand a running tool call: refreshes with a new tool_detail request.
    assert!(matches!(
        view.key(KeyEvent::from(KeyCode::Enter)),
        Outcome::Stay
    ));
    assert_eq!(view.model.outbox.len(), 1, "{:?}", view.model.outbox);
    let req2_id = view.model.outbox[0]["request"].as_str().unwrap().to_owned();

    // Reply with completed ok status and truncated output.
    let mut changed = Changed::default();
    view.absorb(
        Incoming::Frame(json!({
            "type": "tool_detail_result",
            "request": req2_id,
            "topic": "t1",
            "key": "kb2",
            "detail": {
                "key": "kb2",
                "name": "Bash",
                "status": "ok",
                "input": [{"label": "command", "text": "cargo test -p vendetta-tui", "style": "code"}],
                "output": "test result: ok. 42 passed",
                "output_truncated": true
            }
        })),
        &mut changed,
    );
    let done = drawn(&mut view, 100, 30);
    assert!(
        done.iter()
            .any(|l| l.contains("▾ ⏺ Bash(cargo test)") && l.contains('✓')),
        "{done:#?}"
    );
    assert!(done.iter().any(|l| l.contains("… truncated")), "{done:#?}");
    assert!(
        done.iter()
            .any(|l| l.contains("test result: ok. 42 passed")),
        "{done:#?}"
    );

    // Collapse and re-expand a completed tool call: served from in-memory cache, no new request.
    view.model.outbox.clear();
    view.key(KeyEvent::from(KeyCode::Enter));
    view.key(KeyEvent::from(KeyCode::Enter));
    assert!(view.model.outbox.is_empty(), "{:?}", view.model.outbox);
    let cached = drawn(&mut view, 100, 30);
    assert!(
        cached
            .iter()
            .any(|l| l.contains("test result: ok. 42 passed")),
        "{cached:#?}"
    );

    // Absent detail keeps the tool line and shows quiet "details unavailable".
    view.model.ui("t1").view.selected = Some(transcript::tool_part_id("t1~0", "kr1"));
    view.key(KeyEvent::from(KeyCode::Enter));
    assert_eq!(view.model.outbox.len(), 1);
    let req3_id = view.model.outbox[0]["request"].as_str().unwrap().to_owned();
    let mut changed = Changed::default();
    view.absorb(
        Incoming::Frame(json!({
            "type": "tool_detail_result",
            "request": req3_id,
            "topic": "t1",
            "key": "kr1"
        })),
        &mut changed,
    );
    let unavailable = drawn(&mut view, 100, 30);
    assert!(
        unavailable.iter().any(|l| l.contains("▾ ⏺ Read(src/a.rs)")),
        "{unavailable:#?}"
    );
    assert!(
        unavailable
            .iter()
            .any(|l| l.contains("details unavailable")),
        "{unavailable:#?}"
    );

    // Closing the chat drops the in-memory tool details cache.
    view.close_chat();
    assert!(view.model.ui("t1").view.tool_details.is_empty());
}

#[test]
fn a_tool_detail_refused_busy_is_asked_again_and_any_other_refusal_leaves_it_unavailable() {
    let mut view = view(&[tool_parts_snapshot(0)]);
    open_row(&mut view, "t1");
    view.model
        .ui("t1")
        .view
        .unfolded
        .insert("responses-t1~0".into());
    view.generation += 1;
    view.model.outbox.clear();
    view.model.ui("t1").view.selected = Some(transcript::tool_part_id("t1~0", "kb2"));
    view.key(KeyEvent::from(KeyCode::Enter));
    let request = view.model.outbox[0]["request"].as_str().unwrap().to_owned();
    let busy = |request: &str| {
        json!({"type": "error", "code": "busy", "id": request,
            "message": "Too many requests at once; try again shortly"})
    };

    // Busy ran nothing: still loading, and the same request goes again once the pause is over.
    let mut changed = Changed::default();
    view.absorb(Incoming::Frame(busy(&request)), &mut changed);
    assert!(
        drawn(&mut view, 100, 30)
            .iter()
            .any(|l| l.contains("Loading…"))
    );
    view.model.outbox.clear();
    view.model.ask_busy_tool_details_again();
    assert!(view.model.outbox.is_empty(), "asked before its pause");
    view.model.tool_detail_pauses_over();
    view.model.ask_busy_tool_details_again();
    assert_eq!(view.model.outbox.len(), 1, "{:?}", view.model.outbox);
    assert_eq!(view.model.outbox[0]["type"], "tool_detail");
    assert_eq!(view.model.outbox[0]["request"], request.as_str());
    assert_eq!(view.model.outbox[0]["key"], "kb2");

    // Busy for good, once the kit's pauses are spent: unavailable, not loading.
    for _ in 0..vendetta_kit::requests::BUSY_PAUSES_MS.len() {
        view.absorb(Incoming::Frame(busy(&request)), &mut changed);
        view.model.tool_detail_pauses_over();
        view.model.ask_busy_tool_details_again();
    }
    view.absorb(Incoming::Frame(busy(&request)), &mut changed);
    let spent = drawn(&mut view, 100, 30);
    assert!(
        spent.iter().any(|l| l.contains("details unavailable")),
        "{spent:#?}"
    );
    assert!(!spent.iter().any(|l| l.contains("Loading…")), "{spent:#?}");

    // Any other refusal settles it too.
    view.model.ui("t1").view.selected = Some(transcript::tool_part_id("t1~0", "kr1"));
    view.model.outbox.clear();
    view.key(KeyEvent::from(KeyCode::Enter));
    let second = view.model.outbox[0]["request"].as_str().unwrap().to_owned();
    view.absorb(
        Incoming::Frame(json!({"type": "error", "code": "request", "id": second,
            "message": "Could not read it"})),
        &mut changed,
    );
    let refused = drawn(&mut view, 100, 30);
    assert!(
        !refused.iter().any(|l| l.contains("Loading…")),
        "{refused:#?}"
    );
}

#[test]
fn the_message_box_shows_it_has_the_keys_by_a_lighter_fill_and_a_running_marker() {
    let mut view = view(&fixture("sync.json")[..1]);
    view.open_chat("t1");
    let icons = IconSet::detect(vendetta_protocol::Icons::Text);
    let marker = |view: &mut ChatView| {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        terminal
            .draw(|frame| view.draw(frame, frame.area(), &icons, false, None))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..24)
            .flat_map(|y| (0..100).map(move |x| (x, y)))
            .map(|(x, y)| buffer[(x, y)].clone())
            .find(|cell| cell.symbol() == "›")
    };
    // Idle, the box shows only how to write.
    assert!(marker(&mut view).is_none_or(|cell| cell.fg != crate::dialog::GREEN));
    view.focus = Focus::Composer;
    let typing = marker(&mut view).expect("the box's marker");
    assert_eq!(typing.fg, crate::dialog::GREEN);
    assert_eq!(typing.bg, crate::dialog::SURFACE);
}

#[test]
fn a_menu_opened_without_the_chat_starts_on_what_it_can_do_and_disables_what_it_cannot() {
    let mut view = view(&[teams()]);
    // The Lead is a manager: its team's choices need the open chat too.
    assert!(view.open_menu_for("t1"));
    let menu = view.chat_menu.as_ref().unwrap();
    let state = |act: Act| {
        menu.entries
            .iter()
            .find(|e| e.act == act)
            .map(|e| e.enabled)
    };
    use chat_actions::Act;
    assert_eq!(state(Act::Find), Some(false));
    assert_eq!(state(Act::Terminal), Some(false));
    assert_eq!(state(Act::TeamChoices), Some(false));
    assert!(menu.entries[menu.at].enabled, "{:?}", menu.entries[menu.at]);
    assert_ne!(menu.at, 0);
    // The open chat's own menu still starts at its first entry.
    view.chat_menu = None;
    open_row(&mut view, "t1");
    view.key(KeyEvent::new(KeyCode::Char('.'), KeyModifiers::ALT));
    assert_eq!(view.chat_menu.as_ref().unwrap().at, 0);
}

/// The kit's fixture of a start on a new run, named `scenario`: its frames, with
/// the run's glyph one fonts have.
fn run_start(scenario: &str) -> Vec<Value> {
    let path = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../../fixtures/kit/fast_create.json");
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let scenarios = raw["scenarios"].as_array().unwrap();
    let found = scenarios.iter().find(|s| s["name"] == scenario).unwrap();
    let mut frames = found["frames"].as_array().unwrap().clone();
    for frame in &mut frames {
        if frame["topic"]["start"]["run"].is_object() {
            frame["topic"]["start"]["run"]["glyph"] = json!("\u{f09b}");
        }
    }
    frames
}

fn drawn_with(view: &mut ChatView, icons: Icons, width: u16) -> String {
    let icons = IconSet::detect(icons);
    crate::test_support::rows(width, 24, |frame| {
        view.draw(frame, frame.area(), &icons, false, None)
    })
    .join("\n")
}

#[test]
fn a_chat_whose_run_is_being_made_shows_its_step_and_the_runs_mark() {
    let frames = run_start("run");
    // Up to the second step.
    let mut view = view(&frames[..5]);
    view.open_chat("t7");
    for width in [70, 140] {
        let screen = drawn_with(&mut view, Icons::Nerd, width);
        assert!(
            screen.contains("Waiting for acme-vendetta…") && screen.contains("Step 2 of 3"),
            "{screen}"
        );
        assert!(!screen.contains("Retry"), "{screen}");
        // The header has no room for it where it is narrow.
        assert_eq!(screen.contains("\u{f09b} acme-vendetta"), width == 140);
        // Without the glyph, its name alone.
        let screen = drawn_with(&mut view, Icons::Text, width);
        assert!(
            screen.contains("acme-vendetta") && !screen.contains('\u{f09b}'),
            "{screen}"
        );
    }
    // Once started the strip goes.
    for frame in &frames[5..] {
        view.model.apply(Incoming::Frame(frame.clone()));
    }
    let screen = drawn_with(&mut view, Icons::Nerd, 140);
    assert!(!screen.contains("Waiting for"), "{screen}");
}

#[test]
fn a_run_that_failed_says_why_and_its_key_and_its_menu_retry_it() {
    let mut view = view(&run_start("run_failed"));
    view.open_chat("t7");
    for width in [70, 140] {
        let screen = drawn_with(&mut view, Icons::Nerd, width);
        assert!(
            screen.contains("The agent didn't start  Ctrl+R Retry")
                && screen.contains("Starting acme-vendetta failed"),
            "{screen}"
        );
    }
    view.model.outbox.clear();
    let asked = |view: &ChatView| -> Vec<Value> {
        let retries = view.model.outbox.iter();
        retries
            .filter(|frame| frame["action"] == "retry")
            .cloned()
            .collect()
    };
    let retry = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL);
    view.key(retry);
    let sent = asked(&view);
    assert_eq!(sent.len(), 1, "{:?}", view.model.outbox);
    assert_eq!(
        (&sent[0]["type"], &sent[0]["args"]["topic"]),
        (&json!("agents"), &json!("t7"))
    );
    // Asked once while it is on its way.
    view.key(retry);
    assert_eq!(asked(&view).len(), 1);
    let mut view = super::tests::view(&run_start("run_failed"));
    pick_from_menu(&mut view, "t7", "Retry start");
    assert_eq!(asked(&view).len(), 1);
}

/// A run going has its mark from the worker list, in the list and the header.
#[test]
fn a_chat_on_a_run_that_is_going_has_its_mark() {
    let mut snapshot = fixture("sync.json")[0].clone();
    snapshot["workers"] = json!([
        {"id": "w9", "name": "github-login", "os": "linux", "state": "linked", "run": {
            "kind": "github", "name": "GitHub run", "glyph": "\u{f09b}", "svg": "", "png": ""}},
    ]);
    for topic in snapshot["topics"].as_array_mut().unwrap() {
        if topic["id"] == "t1" {
            topic["worker"] = json!({"id": "w9", "name": "github-login"});
        }
    }
    let mut view = view(&[snapshot]);
    let topic = view.model.topic("t1").unwrap().clone();
    let tag = |view: &ChatView, icons| {
        list::worker_tag(&view.model, &topic, &IconSet::detect(icons)).unwrap()
    };
    assert_eq!(tag(&view, Icons::Nerd), "\u{f09b}");
    assert!(tag(&view, Icons::Text).starts_with("git"));
    view.open_chat("t1");
    let screen = drawn_with(&mut view, Icons::Nerd, 140);
    assert!(screen.contains("\u{f09b} github-login"), "{screen}");
}

/// The chat menu offers "Move to another computer…" when the harness supports
/// `moves` and another linked computer exists (including mid-turn),
/// confirms what stays behind (with "Move now" mid-turn), shows waiting and
/// moving banners with trouble and "Stay on NAME" (sending `only_moving: true`).
#[test]
fn move_to_another_computer_renders_in_menu_and_moves_through_dialog() {
    let mut snapshot = fixture("sync.json")[0].clone();
    snapshot["workers"] = json!([
        {"id": "w1", "name": "desk", "os": "linux", "state": "linked"},
        {"id": "w2", "name": "mini", "os": "macos", "state": "linked"}
    ]);
    for topic in snapshot["topics"].as_array_mut().unwrap() {
        topic["worker"] = json!({"id": "w1", "name": "desk"});
        topic["provider"] = json!("claude");
    }
    let mut view = view(&[snapshot]);
    // Ensure claude declares moves in the test harness table.
    crate::harnesses::with(|_| ());
    // Mid-turn chat (t1 is running in sync.json): menu offers enabled "Move to another computer…".
    view.open_chat("t1");
    view.open_chat_menu();
    let rendered = drawn(&mut view, 120, 40).join("\n");
    assert!(
        rendered.contains("Move to another computer…"),
        "expected mid-turn move entry in rendered menu:\n{rendered}"
    );
    let at = view
        .chat_menu
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .position(|e| e.label == "Move to another computer…")
        .unwrap();
    view.chat_menu.as_mut().unwrap().at = at;
    view.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    // Picking mini shows confirmation with Move when done / Move now.
    view.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let confirm_mid = drawn(&mut view, 120, 40).join("\n");
    assert!(
        confirm_mid.contains("Moves to mini when this turn ends."),
        "{confirm_mid}"
    );
    assert!(confirm_mid.contains("Move now"), "{confirm_mid}");
    view.model.outbox.clear();
    // Pressing 'y' sends move (when_done); server returns waiting -> banner shows "Moves to mini when this turn ends".
    view.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    let wait_req = view
        .model
        .outbox
        .drain(..)
        .find(|f| f["action"] == "move")
        .expect("waiting move sent");
    assert_eq!(wait_req["args"]["to"], "mini");
    let wait_id = wait_req["request"].as_str().unwrap().to_owned();
    view.model.apply(session::Incoming::Frame(json!({
        "type": "agents_result", "request": wait_id, "action": "move", "ok": true,
        "value": {"agent": "a", "computer": "mini", "state": "waiting", "waiting": "turn"}
    })));
    view.poll();
    let waiting_screen = drawn(&mut view, 120, 40).join("\n");
    assert!(
        waiting_screen.contains("Moves to mini when this turn ends"),
        "{waiting_screen}"
    );
    assert!(waiting_screen.contains("Stay on desk"), "{waiting_screen}");

    // Idle chat (t2 is idle in sync.json): menu renders "Move to another computer…".
    view.open_chat("t2");
    view.open_chat_menu();
    let rendered = drawn(&mut view, 120, 40).join("\n");
    assert!(
        rendered.contains("Move to another computer…"),
        "expected move entry in rendered menu:\n{rendered}"
    );
    let at = view
        .chat_menu
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .position(|e| e.label == "Move to another computer…")
        .unwrap();
    view.chat_menu.as_mut().unwrap().at = at;
    view.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(view.dialog, Some(Dialog::Move(_))));
    let dialog_screen = drawn(&mut view, 120, 40).join("\n");
    assert!(dialog_screen.contains("mini"), "{dialog_screen}");
    assert!(!dialog_screen.contains("1  desk"), "{dialog_screen}");

    // Picking mini shows confirmation of what stays behind, then 'y' sends agents move in one step.
    view.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let confirm_screen = drawn(&mut view, 120, 40).join("\n");
    assert!(
        confirm_screen.contains("Work that was not pushed"),
        "{confirm_screen}"
    );
    assert!(
        confirm_screen.contains("y/Enter Move · n/Esc Cancel"),
        "{confirm_screen}"
    );
    view.model.outbox.clear();
    view.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    let move_req = view
        .model
        .outbox
        .drain(..)
        .find(|f| f["action"] == "move")
        .expect("move sent");
    assert_eq!(move_req["args"]["to"], "mini");
    let move_id = move_req["request"].as_str().unwrap().to_owned();

    // Server answers moving with trouble: dialog closes and banner shows Moving to mini… + trouble + Stay on desk.
    view.model.apply(session::Incoming::Frame(json!({
        "type": "agents_result", "request": move_id, "action": "move", "ok": true,
        "value": {"agent": "a", "computer": "mini", "state": "moving", "trouble": "mini is away"}
    })));
    view.poll();
    assert!(view.dialog.is_none());
    let moving_screen = drawn(&mut view, 120, 40).join("\n");
    assert!(moving_screen.contains("Moving to mini…"), "{moving_screen}");
    assert!(moving_screen.contains("mini is away"), "{moving_screen}");
    assert!(moving_screen.contains("Stay on desk"), "{moving_screen}");

    // "Stay on desk" in the menu sends only_moving: true.
    view.open_chat_menu();
    let stay_at = view
        .chat_menu
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .position(|e| e.label == "Stay on desk")
        .unwrap();
    view.chat_menu.as_mut().unwrap().at = stay_at;
    view.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let stay_req = view
        .model
        .outbox
        .drain(..)
        .find(|f| f["action"] == "move")
        .expect("stay move sent");
    assert_eq!(stay_req["args"]["to"], "desk");
    assert_eq!(stay_req["args"]["only_moving"], true);
}

/// Review cases: Move now mid-turn sends `stop: "now"`, stale replies from a closed dialog
/// are ignored by another dialog, and `topic_deleted` clears moving state.
#[test]
fn move_dialog_guards_mid_turn_race_stale_replies_deletion_and_uncertain_outcomes() {
    let mut snapshot = fixture("sync.json")[0].clone();
    snapshot["workers"] = json!([
        {"id": "w1", "name": "desk", "os": "linux", "state": "linked"},
        {"id": "w2", "name": "mini", "os": "macos", "state": "linked"}
    ]);
    for topic in snapshot["topics"].as_array_mut().unwrap() {
        topic["worker"] = json!({"id": "w1", "name": "desk"});
        topic["provider"] = json!("claude");
    }
    let mut view = view(&[snapshot]);
    crate::harnesses::with(|_| ());

    // Mid-turn on t1: pressing 'n' at confirmation sends stop: "now".
    view.open_chat("t1");
    view.open_chat_menu();
    let at = view
        .chat_menu
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .position(|e| e.label == "Move to another computer…")
        .unwrap();
    view.chat_menu.as_mut().unwrap().at = at;
    view.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    view.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    view.model.outbox.clear();
    // Pressing n closes the confirmation dialog without sending a move.
    view.key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
    assert!(view.dialog.is_none(), "n should cancel, not move now");
    assert!(
        !view
            .model
            .outbox
            .iter()
            .any(|f| f["type"] == "agents" && f["action"] == "move")
    );

    // Open again and press m for Move now: sends stop: "now".
    view.open_chat_menu();
    let idx = view
        .chat_menu
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .position(|e| e.label == "Move to another computer…")
        .expect("Move offered");
    view.chat_menu.as_mut().unwrap().at = idx;
    view.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    view.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    view.key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
    let now_req = view
        .model
        .outbox
        .drain(..)
        .find(|f| f["action"] == "move")
        .expect("move now sent");
    assert_eq!(now_req["args"]["to"], "mini");
    assert_eq!(now_req["args"]["stop"], "now");
    view.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

    // Stale reply from t2's closed dialog does not affect another dialog.
    view.open_chat("t2");
    view.open_chat_menu();
    let at = view
        .chat_menu
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .position(|e| e.label == "Move to another computer…")
        .unwrap();
    view.chat_menu.as_mut().unwrap().at = at;
    view.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    view.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    view.model.outbox.clear();
    view.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    let stale_id = view
        .model
        .outbox
        .drain(..)
        .find(|f| f["action"] == "move")
        .unwrap()["request"]
        .as_str()
        .unwrap()
        .to_owned();
    // Esc and reopen a fresh dialog on t2 (attempt 1 in new dialog vs stale reply).
    view.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    view.open_chat_menu();
    view.chat_menu.as_mut().unwrap().at = at;
    view.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    // Stale answer arrives while new dialog is on Step::Pick: ignored, dialog stays open on Pick.
    view.model.apply(session::Incoming::Frame(json!({
        "type": "agents_result", "request": stale_id, "action": "move", "ok": true,
        "value": {"agent": "a", "computer": "mini", "state": "moving"}
    })));
    view.poll();
    assert!(matches!(view.dialog, Some(Dialog::Move(_))));

    // topic_deleted clears moving state.
    assert!(view.model.moving.contains_key("t2"));
    view.model.apply(session::Incoming::Frame(json!({
        "type": "events", "events": [{"type": "topic_deleted", "seq": 99, "topic": "t2"}]
    })));
    assert!(!view.model.moving.contains_key("t2"));
}

/// A chat whose agent runs a turn and two background jobs beside it.
fn jobs_view(more: Value) -> ChatView {
    let mut topic = team_topic("t1", "Parser", "running", Some("g1"), more);
    topic["provider"] = json!("claude");
    let mut snap = tool_parts_snapshot(0);
    snap["topics"] = json!([topic]);
    let mut view = view(&[snap]);
    view.open_chat("t1");
    view.model.outbox.clear();
    view
}

/// The jobs reads that went and wait for an answer.
fn jobs_asked(view: &mut ChatView) -> Vec<Value> {
    view.poll();
    let out = std::mem::take(&mut view.model.outbox);
    out.into_iter()
        .filter(|frame| frame["type"] == "agent_jobs")
        .collect()
}

fn jobs_told(view: &mut ChatView, asked: &Value, jobs: Value) {
    let frame = json!({"type": "agent_jobs_result", "request": asked["request"], "topic": "t1",
        "jobs": jobs});
    view.absorb(Incoming::Frame(frame), &mut Changed::default());
}

#[test]
fn background_jobs_are_listed_and_one_opened_until_it_ends() {
    let started = now_ms() - 5 * 60_000;
    let mut view = jobs_view(json!({"running_jobs": 2, "subagents": [{"id": "s1",
        "description": "Read the grammar", "status": "running", "activity": "Reading files"}]}));
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(screen.contains("2 background jobs · B"), "{screen}");
    assert!(jobs_asked(&mut view).is_empty(), "nothing is read unasked");

    press(&mut view, KeyCode::Char('B'));
    let asked = jobs_asked(&mut view);
    assert_eq!(asked.len(), 1);
    assert_eq!(
        (&asked[0]["topic"], &asked[0]["job"]),
        (&json!("t1"), &Value::Null)
    );
    assert!(jobs_asked(&mut view).is_empty(), "one read at once");
    let jobs = json!([
        {"id": "a", "kind": "command", "title": "Run the checks", "started_ms": started},
        {"id": "b", "kind": "server", "title": "Serve the site"},
        {"id": "s1", "kind": "subagent"}]);
    jobs_told(&mut view, &asked[0], json!({"jobs": jobs}));
    let screen = drawn(&mut view, 120, 30).join("\n");
    for shown in [
        "› Run the checks · Command · 5m",
        "Serve the site · Server",
        "Read the grammar",
        "Reading files",
        "Enter open",
    ] {
        assert!(screen.contains(shown), "{shown} in {screen}");
    }
    assert!(!screen.contains("Subagent ·"), "listed once: {screen}");
    assert!(jobs_asked(&mut view).is_empty(), "rests between reads");

    press(&mut view, KeyCode::Enter);
    let first = jobs_asked(&mut view).remove(0);
    assert_eq!(first["job"], "a");
    let output: String = (1..=80).map(|n| format!("**check** {n} ok\n")).collect();
    let open = json!({"id": "a", "command": "make check\n  --all", "output": output,
        "output_truncated": true});
    jobs_told(&mut view, &first, json!({"jobs": jobs, "open": open}));
    // The end of the output, as written; up from it, its start and the whole command.
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(screen.contains("**check** 80 ok"), "{screen}");
    assert!(!screen.contains("make check"), "{screen}");
    press(&mut view, KeyCode::Home);
    let screen = drawn(&mut view, 120, 30).join("\n");
    for shown in ["make check", "  --all", "Earlier output is not shown"] {
        assert!(screen.contains(shown), "{shown} in {screen}");
    }

    // It ends: what it showed stays, and it is read no more.
    let Some(Dialog::Jobs(dialog)) = &mut view.dialog else {
        panic!("open")
    };
    dialog.now_due();
    let again = jobs_asked(&mut view).remove(0);
    jobs_told(
        &mut view,
        &again,
        json!({"jobs": [], "open": {"id": "a", "ended": true}}),
    );
    let screen = drawn(&mut view, 120, 30).join("\n");
    assert!(
        screen.contains("This job ended.") && screen.contains("make check"),
        "{screen}"
    );
    let Some(Dialog::Jobs(dialog)) = &mut view.dialog else {
        panic!("open")
    };
    dialog.now_due();
    assert!(jobs_asked(&mut view).is_empty());

    // Back to the list, which reads at once; closed, its answer is dropped.
    press(&mut view, KeyCode::Esc);
    let late = jobs_asked(&mut view).remove(0);
    assert_eq!(late["job"], Value::Null);
    press(&mut view, KeyCode::Esc);
    assert!(view.dialog.is_none());
    jobs_told(&mut view, &late, json!({"jobs": jobs}));
    assert!(view.dialog.is_none() && view.model.toast.is_none());
    assert!(jobs_asked(&mut view).is_empty());
}

#[test]
fn an_open_jobs_output_stays_where_it_is_read_and_follows_only_at_its_end() {
    let mut view = jobs_view(json!({"running_jobs": 1}));
    press(&mut view, KeyCode::Char('B'));
    let asked = jobs_asked(&mut view).remove(0);
    let jobs = json!([{"id": "a", "kind": "command", "title": "Run the checks"}]);
    jobs_told(&mut view, &asked, json!({"jobs": jobs}));
    press(&mut view, KeyCode::Enter);
    // Lines `from..=to`, the last still being written over.
    let read = |view: &mut ChatView, from: usize, to: usize| {
        let Some(Dialog::Jobs(dialog)) = &mut view.dialog else {
            panic!("open")
        };
        dialog.now_due();
        let asked = jobs_asked(view).remove(0);
        let lines = (from..=to).map(|n| format!("line {n:03} {}\n", "word ".repeat(12)));
        let output = lines.collect::<String>() + &format!("at {to}%");
        jobs_told(
            view,
            &asked,
            json!({"jobs": jobs, "open": {"id": "a", "command": "make check",
                "output": output, "output_truncated": from > 1}}),
        );
    };
    // The first and the last line of the output on the screen.
    let shown = |view: &mut ChatView, width: u16| {
        let screen = drawn(view, width, 30).join("\n");
        let lines: Vec<usize> = (screen.match_indices("line "))
            .map(|(at, _)| screen[at + 5..at + 8].parse().unwrap())
            .collect();
        (lines[0], *lines.last().unwrap())
    };
    read(&mut view, 1, 80);
    assert_eq!(shown(&mut view, 120).1, 80);
    read(&mut view, 1, 90);
    assert_eq!(shown(&mut view, 120).1, 90, "it follows at its end");

    for _ in 0..3 {
        press(&mut view, KeyCode::PageUp);
    }
    let place = shown(&mut view, 120);
    read(&mut view, 1, 120);
    assert_eq!(shown(&mut view, 120), place, "it grew");
    read(&mut view, 31, 230);
    assert_eq!(shown(&mut view, 120), place, "its start was cut");
    // Narrower, each line takes two rows, and the same one is on top; as before once wide again.
    assert_eq!(shown(&mut view, 50).0, place.0);
    read(&mut view, 32, 231);
    assert_eq!(shown(&mut view, 50).0, place.0);
    assert_eq!(shown(&mut view, 120), place);
    // What was read is gone: the start of what is left.
    read(&mut view, 101, 300);
    assert_eq!(shown(&mut view, 120).0, 101);

    // Scrolled back to the end, it follows again.
    for _ in 0..30 {
        press(&mut view, KeyCode::PageDown);
    }
    assert_eq!(shown(&mut view, 120).1, 300);
    read(&mut view, 110, 310);
    assert_eq!(shown(&mut view, 120).1, 310);
}

#[test]
fn background_jobs_nobody_can_tell_of_say_so() {
    let mut view = jobs_view(json!({"running_jobs": 1}));
    press(&mut view, KeyCode::Char('B'));
    let asked = jobs_asked(&mut view).remove(0);
    let bare = json!({"untold": true, "jobs": [{"id": "a", "kind": "command"}]});
    jobs_told(&mut view, &asked, bare);
    let screen = drawn(&mut view, 100, 30).join("\n");
    assert!(screen.contains("doesn't say what they are."), "{screen}");
    press(&mut view, KeyCode::Enter);
    assert!(jobs_asked(&mut view).is_empty(), "a bare row opens nothing");

    // An app server of a release without the read refuses its frame: no toast.
    let mut view = jobs_view(json!({"running_jobs": 1}));
    press(&mut view, KeyCode::Char('B'));
    let asked = jobs_asked(&mut view).remove(0);
    let refused = json!({"type": "error", "code": "request", "request": "agent_jobs",
        "id": asked["request"], "message": "Unsupported request"});
    view.absorb(Incoming::Frame(refused), &mut Changed::default());
    let screen = drawn(&mut view, 100, 30).join("\n");
    assert!(screen.contains("too old to say what they are."), "{screen}");
    assert!(view.model.toast.is_none());
}
