//! The model fed the server's fixture frames (`fixtures/app`), and the
//! requests it sends as the apps send them.
use super::*;
use std::path::Path;
use vendetta_kit::models::Delivery;

fn fixture(name: &str) -> Vec<Value> {
    let path = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../../fixtures/app")
        .join(name);
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    raw["frames"].as_array().unwrap().clone()
}

/// A model online, fed `frames`, with what it sent taken.
fn online(frames: &[Value]) -> Model {
    let mut model = Model::new(Some(Arc::new(Mutex::new(Resume::default()))));
    model.apply(Incoming::Link(Link::Online));
    for frame in frames {
        model.apply(Incoming::Frame(frame.clone()));
    }
    model.outbox.clear();
    model
}

/// The fixture's snapshot, of a server that says when a message may have arrived.
fn judging() -> Value {
    let mut first = fixture("sync.json")[0].clone();
    first["features"]["send_age"] = json!(true);
    first
}

fn relink(model: &mut Model) {
    model.apply(Incoming::Link(Link::Waiting(0.5)));
    model.apply(Incoming::Link(Link::Online));
}

/// The server's copy of a message, with what became of it.
fn copy(seq: u64, id: &str, client: &str, text: &str, outcome: Option<&str>) -> Incoming {
    let mut message = json!({"id": id, "topic": "t1", "from": "owner", "ts": 2, "kind": "text",
                             "format": "markdown", "text": text, "client_id": client});
    if let Some(outcome) = outcome {
        message["outcome"] = json!(outcome);
    }
    Incoming::Frame(json!({"type": "message", "seq": seq, "message": message}))
}

fn lost(seq: u64, id: &str, client: &str) -> Incoming {
    Incoming::Frame(json!({"type": "lost", "seq": seq, "sends": [
        {"client_id": client, "id": id, "topic": "t1"}]}))
}

fn sent(model: &mut Model) -> Vec<Value> {
    std::mem::take(&mut model.outbox)
}

#[test]
fn fixture_frames_reach_the_state_the_apps_reach_and_say_what_changed() {
    let frames = fixture("sync.json");
    let mut model = Model::new(None);
    model.apply(Incoming::Link(Link::Online));
    let first = model.apply(Incoming::Frame(frames[0].clone()));
    assert!(first.list && first.open);
    model.open_chat("t1");
    let mut changed = Changed::default();
    for frame in &frames[1..] {
        let applied = model.apply(Incoming::Frame(frame.clone()));
        changed.list |= applied.list;
        changed.open |= applied.open;
    }
    assert!(changed.list && changed.open);
    // The expected state of the fixture: t2 deleted, t1's queue, unread counts.
    assert!(model.topic("t2").is_none());
    assert_eq!(model.chat.state.queues["t1"].items[0].id, "q1");
    let ids: Vec<&str> = model
        .chat
        .list("t1")
        .iter()
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(ids, ["101", "102", "104"]);
    // Opening t1 read it; 104 came while it was open.
    assert_eq!(model.unread("t0"), 0);
    // A replayed event (seq 12 again) changes nothing.
    let replay = frames.last().unwrap().clone();
    assert!(!model.apply(Incoming::Frame(replay)).any());
}

#[test]
fn opening_a_chat_asks_for_its_commands_and_reading_it_marks_it() {
    let frames = fixture("sync.json");
    let mut model = online(&frames[..1]);
    assert_eq!(model.unread("t1"), 1);
    model.open_chat("t1");
    assert_eq!(model.unread("t1"), 1, "not seen yet");
    model.mark_read("t1");
    let mut out = sent(&mut model);
    out.rotate_right(1);
    assert_eq!(
        out[0],
        json!({"type": "read", "topic": "t1", "upto": "102"})
    );
    assert_eq!(out[1]["type"], "agents");
    assert_eq!(out[1]["action"], "commands");
    assert_eq!(out[1]["args"], json!({"topic": "t1"}));
    assert_eq!(model.unread("t1"), 0);
    // Asked once: the list arrives and is kept.
    model.ask_commands("t1");
    assert!(sent(&mut model).is_empty());
    let request = out[1]["request"].clone();
    model.apply(Incoming::Frame(json!({"type": "agents_result", "request": request, "ok": true,
        "value": {"commands": [{"name": "/compact", "description": "Compact"}, {"name": "bad name"}, {"name": "compact"}]}})));
    assert_eq!(
        model.commands["t1"],
        [("compact".to_owned(), "Compact".to_owned())]
    );
}

#[test]
fn a_send_shows_at_once_and_goes_at_each_connection_until_it_arrived() {
    let frames = fixture("sync.json");
    let mut model = online(&frames[..1]);
    let client = model.send("t1", "  hi there ", None, &[], &[]).unwrap();
    let out = sent(&mut model);
    assert_eq!(
        out,
        [json!({"type": "send", "client_id": client, "topic": "t1", "text": "hi there"})]
    );
    assert_eq!(
        model.chat.find_local(&client).unwrap().delivery,
        Some(Delivery::Sending)
    );
    // The link drops before Vendetta answers: it waits as sending.
    model.apply(Incoming::Link(Link::Waiting(0.5)));
    assert_eq!(
        model.chat.find_local(&client).unwrap().delivery,
        Some(Delivery::Sending)
    );
    let resume = model.resume.clone().unwrap();
    assert_eq!(resume.lock().unwrap().epoch, "a");
    model.apply(Incoming::Link(Link::Online));
    // Under its ID each time, saying how long ago it first went.
    for _ in 0..2 {
        let again = sent(&mut model);
        assert_eq!(again.len(), 1, "{again:?}");
        assert_eq!(again[0]["client_id"], out[0]["client_id"]);
        assert!(again[0]["ago_ms"].is_i64());
        relink(&mut model);
    }
    // Three connections ended on it: the owner's to send again, unless it arrived after all.
    assert_eq!(sends(&mut model), 0);
    let failed = model.chat.find_local(&client).unwrap();
    assert_eq!(failed.error.as_deref(), Some("Not confirmed"));
    model.apply(copy(40, "700", &client, "hi there", Some("accepted")));
    assert!(model.chat.find_local(&client).unwrap().error.is_none());
    relink(&mut model);
    assert_eq!(sends(&mut model), 0);
}

fn sends(model: &mut Model) -> usize {
    let frames = sent(model).into_iter();
    frames.filter(|frame| frame["type"] == "send").count()
}

/// Between a message's sending and the sight of its row: the chooser ends, the server restarts, or
/// its answer is lost. It goes again under its ID and is there once.
#[test]
fn a_message_is_there_once_whatever_ends_before_it_is_seen() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Case {
        Ended,
        Restarted,
        AnswerLost,
    }
    for case in [Case::Ended, Case::Restarted, Case::AnswerLost] {
        let folder = tempfile::tempdir().unwrap();
        let waiting = || crate::chat::waiting::Waiting::at(folder.path().join("waiting"));
        let mut model = online(&[judging()]);
        model.waiting = waiting();
        let client = model.send("t1", "hi", None, &[], &[]).unwrap();
        assert_eq!(sends(&mut model), 1);
        let taken = || copy(40, "700", &client, "hi", None);
        match case {
            Case::Ended => {
                model.apply(taken());
                drop(model);
                model = Model::new(None);
                model.waiting = waiting();
                model.apply(Incoming::Link(Link::Online));
                model.apply(Incoming::Frame(judging()));
            }
            Case::Restarted => {
                model.apply(taken());
                model.apply(lost(41, "700", &client));
            }
            Case::AnswerLost => relink(&mut model),
        }
        let again = sent(&mut model);
        let again: Vec<_> = again.iter().filter(|f| f["type"] == "send").collect();
        assert_eq!(again.len(), 1, "{case:?}: {again:?}");
        assert_eq!(again[0]["client_id"], json!(client), "{case:?}");
        // One the server says it lost never ran: it goes as new.
        let went = case != Case::Restarted;
        assert_eq!(again[0]["ago_ms"].is_i64(), went, "{case:?}");
        model.apply(Incoming::Frame(
            json!({"type": "sent", "client_id": client, "id": "701"}),
        ));
        model.apply(copy(42, "701", &client, "hi", Some("accepted")));
        let copies = model.chat.list("t1").iter();
        let copies = copies.filter(|m| m.client_id.as_deref() == Some(client.as_str()));
        assert_eq!(copies.count(), 1, "{case:?}");
        relink(&mut model);
        assert_eq!(sends(&mut model), 0, "{case:?}");
        drop(model);
        assert!(waiting().take(|_| true).0.is_empty(), "{case:?}");
    }
}

/// The server says so of one it may have forgotten: the owner's to send again, as a new one.
#[test]
fn a_message_that_may_have_arrived_waits_for_the_owner() {
    let mut model = online(&[judging()]);
    let client = model.send("t1", "hi", None, &[], &[]).unwrap();
    relink(&mut model);
    model.apply(Incoming::Frame(
        json!({"type": "send_failed", "client_id": client,
        "unsure": true, "message": "It may have arrived."}),
    ));
    relink(&mut model);
    sent(&mut model);
    relink(&mut model);
    assert_eq!(sends(&mut model), 0, "never by itself");
    let message = model.chat.find_local(&client).unwrap().clone();
    assert_eq!(message.error.as_deref(), Some("Not confirmed"));
    assert!(message.may_run_twice());
    model.send_again(&message);
    let again = sent(&mut model);
    assert_eq!(again[0]["type"], "send");
    assert!(again[0].get("ago_ms").is_none(), "{again:?}");
}

/// Its row says so: under its ID it runs no more, so it goes as a new one, with its files, and nothing
/// of the old one stays.
#[test]
fn a_message_whose_row_may_have_arrived_goes_as_a_new_one_in_its_place() {
    let folder = tempfile::tempdir().unwrap();
    let mut model = online(&[judging()]);
    model.waiting = crate::chat::waiting::Waiting::at(folder.path().join("waiting"));
    let file = file(folder.path(), "a.txt", b"words");
    let old = model.send("t1", "hi", None, &[file], &[]).unwrap();
    let first = sent(&mut model);
    model.apply(Incoming::Frame(
        json!({"type": "send_failed", "client_id": old,
        "unsure": true, "message": "It may have arrived."}),
    ));
    assert!(model.waiting.keeps(&old));
    let list = model.chat.state.messages.get_mut("t1").unwrap();
    list.last_mut().unwrap().went_to = vec!["unknown".into()];
    let message = model.chat.find_local(&old).unwrap().clone();
    assert!(message.may_run_twice() && model.can_send_again(&message));
    model.send_again(&message);
    let again = sent(&mut model);
    let send = again.iter().find(|frame| frame["type"] == "send").unwrap();
    let new = send["client_id"].as_str().unwrap();
    assert_ne!(new, old);
    assert_eq!(send["text"], "hi");
    let went = first.iter().find(|frame| frame["type"] == "send").unwrap();
    assert_eq!(send["attachments"], went["attachments"]);
    assert!(model.chat.find_send(&old).is_none() && !model.waiting.keeps(&old));
    assert!(model.waiting.keeps(new));
}

/// Until the owner discards it: also over the chooser's end.
#[test]
fn a_message_that_failed_is_kept_until_it_is_discarded() {
    for unsure in [true, false] {
        let folder = tempfile::tempdir().unwrap();
        let waiting = || crate::chat::waiting::Waiting::at(folder.path().join("waiting"));
        let mut model = online(&[judging()]);
        model.waiting = waiting();
        let client = model.send("t1", "hi", None, &[], &[]).unwrap();
        model.apply(Incoming::Frame(
            json!({"type": "send_failed", "client_id": client,
            "unsure": unsure, "message": "No room"}),
        ));
        drop(model);
        let mut model = Model::new(None);
        model.waiting = waiting();
        model.apply(Incoming::Link(Link::Online));
        model.apply(Incoming::Frame(judging()));
        assert_eq!(sends(&mut model), 0, "never by itself");
        let message = model.chat.find_local(&client).unwrap().clone();
        let why = if unsure { "Not confirmed" } else { "No room" };
        assert_eq!(message.error.as_deref(), Some(why));
        assert_eq!(message.may_run_twice(), unsure);
        model.send_again(&message);
        assert_eq!(texts(&mut model), ["hi"]);
        model.apply(Incoming::Frame(
            json!({"type": "send_failed", "client_id": client, "message": "No room"}),
        ));
        let message = model.chat.find_local(&client).unwrap().clone();
        model.discard_failed(&message);
        drop(model);
        assert!(waiting().take(|_| true).0.is_empty());
    }
}

#[test]
fn a_message_that_cannot_be_kept_says_so() {
    let folder = tempfile::tempdir().unwrap();
    let full = folder.path().join("full");
    std::fs::write(&full, b"no folder").unwrap();
    let mut model = online(&[judging()]);
    model.waiting = crate::chat::waiting::Waiting::at(full.join("waiting"));
    model.send("t1", "hi", None, &[], &[]).unwrap();
    assert_eq!(texts(&mut model), ["hi"]);
    let (said, _) = model.toast.clone().unwrap();
    assert!(said.contains("could not be kept"), "{said}");
}

#[test]
fn a_written_message_whose_chat_is_no_longer_listed_is_said() {
    let mut frame = judging();
    for topic in frame["topics"].as_array_mut().unwrap() {
        topic["fleet_key"] = json!(format!("key-{}", topic["id"]));
    }
    let mut model = online(&[frame.clone()]);
    model.send("t1", "hi", None, &[], &[]).unwrap();
    model.apply(Incoming::Link(Link::Waiting(0.5)));
    let topics = frame["topics"].as_array_mut().unwrap();
    topics.retain(|topic| topic["id"] != "t1");
    frame["epoch"] = json!("another");
    model.apply(Incoming::Frame(frame));
    let (said, _) = model.toast.clone().unwrap();
    assert_eq!(said, "1 message waits for a chat that isn't listed.");
}

/// Its file goes up again before it does.
#[test]
fn a_message_taken_as_its_file_goes_up_again_goes_no_more_unless_a_restart_lost_it() {
    for is_lost in [false, true] {
        let folder = tempfile::tempdir().unwrap();
        let clip = [file(folder.path(), "clip.mp4", b"12345678")];
        let mut model = online(&[judging()]);
        let client = model.send("t1", "see", None, &clip, &[]).unwrap();
        let upload = sent(&mut model)[0]["upload"].as_str().unwrap().to_owned();
        model.apply(status(&upload, 8, 8, true));
        assert_eq!(sends(&mut model), 1);
        relink(&mut model);
        assert_eq!(sent(&mut model)[0]["type"], "upload_start");
        if is_lost {
            model.apply(copy(40, "700", &client, "see", None));
            model.apply(lost(41, "700", &client));
        } else {
            model.apply(copy(40, "700", &client, "see", Some("accepted")));
        }
        model.apply(status(&upload, 8, 8, true));
        assert_eq!(sends(&mut model), usize::from(is_lost));
        let message = model.chat.find_local(&client).unwrap();
        assert_ne!(message.delivery, Some(Delivery::Failed));
        assert!(model.sending.is_empty());
    }
}

/// A just-started coordinator names the chat by another ID and no key yet, which sets its messages
/// aside, and refuses the ID it had: the file's last piece is taken then, or once the chat is back.
#[test]
fn a_message_whose_chat_is_set_aside_as_its_file_goes_up_goes_once_that_is_back() {
    for (written, back_first) in [(false, true), (false, false), (true, true), (true, false)] {
        let folder = tempfile::tempdir().unwrap();
        let clip = [file(folder.path(), "clip.mp4", b"12345678")];
        let mut first = judging();
        let topics = first["topics"].as_array().unwrap();
        let at = topics.iter().position(|t| t["id"] == "t1").unwrap();
        let mut renamed = first.clone();
        first["topics"][at]["fleet_key"] = json!("conversation-a");
        renamed["epoch"] = json!("b");
        renamed["messages"] = json!([]);
        renamed["topics"][at]["id"] = json!("t9");
        let mut model = online(&[first]);
        let client = model.send("t1", "see", None, &clip, &[]).unwrap();
        let upload = sent(&mut model)[0]["upload"].as_str().unwrap().to_owned();
        if written {
            model.apply(status(&upload, 8, 8, true));
        }
        relink(&mut model);
        model.apply(Incoming::Frame(renamed.clone()));
        assert!(model.chat.find_local(&client).is_none(), "set aside");
        sent(&mut model);
        let mut topic = renamed["topics"][at].clone();
        topic["fleet_key"] = json!("conversation-a");
        let back = Incoming::Frame(json!({"type": "topic", "seq": 60, "topic": topic}));
        if back_first {
            model.apply(back);
            model.apply(status(&upload, 8, 8, true));
        } else {
            model.apply(status(&upload, 8, 8, true));
            assert_eq!(sends(&mut model), 0);
            model.apply(back);
            model.apply(status(&upload, 8, 8, true));
        }
        let went = sent(&mut model);
        let went: Vec<_> = went.iter().filter(|f| f["type"] == "send").collect();
        assert_eq!(went.len(), 1, "{written} {back_first}");
        assert_eq!(went[0]["topic"], "t9");
        assert!(model.sending.is_empty());
        let message = model.chat.find_local(&client).expect("back in its chat");
        assert_eq!(message.delivery, Some(Delivery::Sending));
    }
}

fn texts(model: &mut Model) -> Vec<String> {
    let frames = sent(model).into_iter().filter(|f| f["type"] == "send");
    frames
        .map(|f| f["text"].as_str().unwrap_or("").to_owned())
        .collect()
}

/// Over the chooser's end too, each once and in the order written; one cancelled never goes.
#[test]
fn messages_written_offline_wait_and_go_once_in_order() {
    let folder = tempfile::tempdir().unwrap();
    let waiting = || crate::chat::waiting::Waiting::at(folder.path().join("waiting"));
    let shot = folder.path().join("shot.png");
    std::fs::write(&shot, b"\x89PNG\r\n\x1a\nbytes").unwrap();
    let mut file = crate::chat::attach::Attachment::from_path(&shot).unwrap();
    file.temporary = true;
    let clip = self::file(folder.path(), "clip.mp4", b"a clip");

    let mut model = online(&fixture("sync.json")[..1]);
    model.waiting = waiting();
    model.apply(Incoming::Link(Link::Waiting(0.5)));
    model.outbox.clear();
    let photo = model.send("t1", "one", None, &[file], &[]).unwrap();
    model.send("t1", "two", None, &[clip], &[]);
    model.send("t1", "three", None, &[], &[]);
    let regretted = model.send("t1", "never", None, &[], &[]).unwrap();
    let message = model.chat.find_local(&photo).unwrap();
    assert!(message.is_held() && message.error.is_none());
    assert!(!shot.exists(), "the clipboard's copy is kept with it");
    let regretted = model.chat.find_local(&regretted).unwrap().clone();
    model.cancel_waiting(&regretted);
    assert!(texts(&mut model).is_empty());
    drop(model);

    let mut again = Model::new(None);
    again.waiting = waiting();
    again.apply(Incoming::Link(Link::Online));
    again.apply(Incoming::Frame(fixture("sync.json")[0].clone()));
    let frames = sent(&mut again);
    let sends: Vec<_> = frames.iter().filter(|f| f["type"] == "send").collect();
    assert_eq!(sends.len(), 1, "the clip goes up first");
    assert_eq!(
        (&sends[0]["text"], &sends[0]["client_id"]),
        (&json!("one"), &json!(photo))
    );
    assert!(sends[0]["attachments"][0]["data"].is_string());
    let upload = frames.iter().find(|f| f["type"] == "upload_start").unwrap();
    let id = upload["upload"].as_str().unwrap().to_owned();
    // The link drops as it goes up: it waits, and goes on.
    again.apply(Incoming::Link(Link::Waiting(0.5)));
    again.apply(Incoming::Link(Link::Online));
    let size = upload["size"].as_u64().unwrap();
    assert_eq!(texts(&mut again), ["one"], "unanswered, once more");
    again.apply(status(&id, size, size, true));
    assert_eq!(texts(&mut again), ["two", "three"]);
    drop(again);
    // None was seen to have arrived: each is kept still.
    let mut last = Model::new(None);
    last.waiting = waiting();
    last.apply(Incoming::Link(Link::Online));
    last.apply(Incoming::Frame(fixture("sync.json")[0].clone()));
    let kept = last.chat.list("t1").iter();
    let kept: Vec<_> = kept.filter(|m| m.keeps()).cloned().collect();
    let words: Vec<_> = kept.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(words, ["one", "two", "three"]);
    for (seq, message) in (40..).zip(&kept) {
        let client = message.client_id.as_deref().unwrap();
        let id = format!("7{seq}");
        last.apply(copy(seq, &id, client, &message.text, Some("accepted")));
    }
    drop(last);
    let (left, _) = waiting().take(|_| true);
    assert!(left.is_empty(), "each arrived");
}

/// One on its way too; the server's refusal then says nothing over their words.
#[test]
fn messages_to_a_chat_deleted_meanwhile_are_said_with_their_words() {
    let folder = tempfile::tempdir().unwrap();
    let mut model = online(&fixture("sync.json")[..1]);
    model.waiting = crate::chat::waiting::Waiting::at(folder.path().join("waiting"));
    let went = model.send("t1", "on its way", None, &[], &[]).unwrap();
    let title = model.topic("t1").unwrap().title.clone();
    model.apply(Incoming::Link(Link::Waiting(0.5)));
    model.send("t1", "waits", None, &[], &[]);
    let seq = model.chat.state.seq + 1;
    model.apply(Incoming::Frame(json!({"type": "events", "events": [
        {"type": "topic_deleted", "seq": seq, "topic": "t1"}]})));
    model.apply(Incoming::Frame(
        json!({"type": "send_failed", "client_id": went, "message": "Unknown topic"}),
    ));
    let (said, _) = model.toast.clone().unwrap();
    assert!(said.contains(&format!("“{title}” was deleted.")), "{said}");
    assert!(
        said.contains("not confirmed: on its way") && said.contains("not sent: waits"),
        "{said}"
    );
    drop(model);
    let (left, others) =
        crate::chat::waiting::Waiting::at(folder.path().join("waiting")).take(|_| true);
    assert!(left.is_empty() && others == 0);
}

#[test]
fn a_message_waits_while_its_chats_computer_is_away() {
    use vendetta_app_wire::WorkerState::*;
    let mut frame = fixture("sync.json")[0].clone();
    for topic in frame["topics"].as_array_mut().unwrap() {
        topic["worker"] = json!({"id": "w2", "name": "pi"});
    }
    let mut model = online(&[frame]);
    let reach = |state| {
        let mut endpoints = Endpoints::new("wss://hub/v1");
        endpoints.workers(vec![vendetta_kit::connect::Worker {
            id: "w2".into(),
            name: "pi".into(),
            url: Some("wss://w2/v1".into()),
            state,
            needs_update: false,
        }]);
        Incoming::Endpoint(Box::new(endpoints))
    };
    model.apply(Incoming::Link(Link::Waiting(0.5)));
    model.send("t1", "hi", None, &[], &[]);
    model.apply(reach(Unreachable));
    model.apply(Incoming::Link(Link::Online));
    assert!(texts(&mut model).is_empty());
    model.apply(reach(Linked));
    assert_eq!(texts(&mut model), ["hi"]);
}

/// Send again names what the reply answered, as it did.
#[test]
fn a_reply_sent_again_names_the_same_message() {
    let mut model = online(&fixture("sync.json")[..1]);
    let folder = tempfile::tempdir().unwrap();
    let clip = [file(folder.path(), "clip.mp4", b"12345678")];
    let client = model.send("t1", "see", Some("102"), &clip, &[]).unwrap();
    let upload = sent(&mut model)[0]["upload"].as_str().unwrap().to_owned();
    model.apply(status(&upload, 8, 8, true));
    model.apply(Incoming::Frame(
        json!({"type": "send_failed", "client_id": client, "message": "Not sent"}),
    ));
    let message = model.chat.find_local(&client).unwrap().clone();
    let first = sent(&mut model);
    model.send_again(&message);
    model.apply(status(&upload, 8, 8, true));
    for frames in [first, sent(&mut model)] {
        let send = frames.iter().find(|f| f["type"] == "send").unwrap();
        assert_eq!(send["reply_to"], "102");
    }
}

#[test]
fn a_confirmed_send_is_not_sent_again() {
    let mut model = online(&fixture("sync.json")[..1]);
    let client = model.send("t1", "hello", Some("102"), &[], &[]).unwrap();
    let out = sent(&mut model);
    assert_eq!(out[0]["reply_to"], "102");
    model.apply(Incoming::Frame(
        json!({"type": "sent", "client_id": client, "id": "120"}),
    ));
    model.apply(Incoming::Link(Link::Waiting(1.0)));
    model.apply(Incoming::Link(Link::Online));
    assert!(sent(&mut model).iter().all(|f| f["type"] != "send"));
}

/// It waits here, unwritten, until the agent is ready, then goes under the same ID.
#[test]
fn a_send_to_a_starting_agent_goes_once_it_is_ready() {
    let frames = fixture("sync.json");
    let mut model = online(&frames[..1]);
    let mut topic = frames[0]["topics"].as_array().unwrap()[0].clone();
    let id = topic["id"].as_str().unwrap().to_owned();
    let mut starting = |start: Value, model: &mut Model| {
        topic["start"] = start;
        let seq = model.chat.state.seq + 1;
        let event = json!({"type": "topic", "seq": seq, "topic": topic});
        model.apply(Incoming::Frame(event));
        sent(model)
    };
    starting(json!({"phase": "launching", "since_ms": 1}), &mut model);
    let client = model.send(&id, "first", None, &[], &[]).unwrap();
    assert_eq!(sent(&mut model), Vec::<Value>::new());
    let out = starting(Value::Null, &mut model);
    let sends: Vec<_> = out.iter().filter(|f| f["type"] == "send").collect();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0]["client_id"], client);
}

#[test]
fn a_lost_send_goes_again_with_the_files_and_mentions_this_run_holds() {
    use crate::chat::attach::Attachment;
    let mut model = online(&fixture("sync.json")[..1]);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("notes.txt");
    std::fs::write(&path, "kale").unwrap();
    let file = Attachment::from_path(&path).unwrap();
    let named = [("agent", "t2".to_owned())];
    let client = model
        .send(
            "t1",
            "see attached",
            None,
            std::slice::from_ref(&file),
            &named,
        )
        .unwrap();
    sent(&mut model);
    model.apply(Incoming::Frame(
        json!({"type": "sent", "client_id": client, "id": "700"}),
    ));
    model.apply(Incoming::Frame(json!({"type": "message", "seq": 40, "message": {
        "id": "700", "topic": "t1", "from": "owner", "ts": 2, "kind": "document", "format": "markdown",
        "text": "see attached", "client_id": client,
        "blobs": [{"id": "b700", "mime": "text/plain", "size": 4, "file_name": "notes.txt"}]}})));
    sent(&mut model);
    model.apply(Incoming::Frame(
        json!({"type": "lost", "seq": 41, "sends": [
        {"client_id": client, "id": "700", "topic": "t1"}]}),
    ));
    let out = sent(&mut model);
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(out[0]["client_id"], json!(client));
    assert_eq!(out[0]["text"], "see attached");
    assert_eq!(out[0]["attachments"][0]["file_name"], "notes.txt");
    assert_eq!(out[0]["mentions"], json!([{"kind": "agent", "id": "t2"}]));
    // It shows once, going again.
    let copies = model.chat.list("t1").iter();
    let copies: Vec<_> = copies
        .filter(|m| m.client_id.as_deref() == Some(client.as_str()))
        .collect();
    assert_eq!(copies.len(), 1, "{copies:?}");
    assert_eq!(copies[0].delivery, Some(Delivery::Sending));
}

#[test]
fn stop_and_interrupt_go_again_once_and_other_requests_settle_uncertain() {
    let mut model = online(&fixture("sync.json")[..1]);
    model.interrupt("t1");
    model.rename("t1", " New name ");
    let out = sent(&mut model);
    assert_eq!(out[0]["action"], "interrupt");
    assert_eq!(out[1]["args"], json!({"topic": "t1", "name": "New name"}));
    assert!(model.busy("t1").interrupting && model.busy("t1").renaming);
    model.apply(Incoming::Link(Link::Waiting(1.0)));
    // The rename's outcome is unknown: said, never sent again.
    assert!(model.toast.as_ref().is_some_and(|(_, warn)| *warn));
    model.apply(Incoming::Link(Link::Online));
    let again = sent(&mut model);
    assert_eq!(again.iter().filter(|f| f["type"] == "agents").count(), 1);
    assert_eq!(again[0]["request"], out[0]["request"]);
    model.apply(Incoming::Frame(
        json!({"type": "agents_result", "request": out[0]["request"], "ok": true, "value": {}}),
    ));
    assert_eq!(model.busy("t1"), Default::default());
}

#[test]
fn a_refused_request_says_why() {
    let mut model = online(&fixture("sync.json")[..1]);
    model.delete("t1");
    let out = sent(&mut model);
    model.apply(Incoming::Frame(
        json!({"type": "agents_result", "request": out[0]["request"],
        "ok": false, "message": "It is working"}),
    ));
    assert_eq!(model.toast, Some(("It is working".into(), true)));
    // Offline, nothing goes.
    model.apply(Incoming::Link(Link::Waiting(1.0)));
    model.delete("t1");
    assert!(sent(&mut model).is_empty());
    assert_eq!(
        model.toast,
        Some(("Offline. Nothing was sent.".into(), true))
    );
}

/// The frames the engine passes on, as `vendetta_kit::passed` reads them.
#[test]
fn passed_frames_settle_requests_and_say_what_failed() {
    let mut model = online(&fixture("sync.json")[..1]);
    model.apply(Incoming::Frame(
        json!({"type": "toast", "text": "Saved", "warning": false}),
    ));
    assert_eq!(model.toast, Some(("Saved".into(), false)));
    // Refused before it ran.
    model.delete("t1");
    let out = sent(&mut model);
    model.apply(Incoming::Frame(json!({"type": "error", "code": "request",
        "request": "agents", "id": out[0]["request"], "message": "Unknown action"})));
    assert_eq!(model.toast, Some(("Unknown action".into(), true)));
    assert_eq!(model.busy("t1"), Default::default());
    // An outcome not known says so.
    model.rename("t1", "B");
    let out = sent(&mut model);
    model.apply(Incoming::Frame(
        json!({"type": "agents_result", "request": out[0]["request"],
        "ok": false, "uncertain": true, "message": "Timed out."}),
    ));
    let (text, _) = model.toast.clone().unwrap();
    assert!(
        text.starts_with("Timed out. It may have happened"),
        "{text}"
    );
    // A queue change answers whole.
    model.queue("t1", "later");
    let out = sent(&mut model);
    model.apply(Incoming::Frame(
        json!({"type": "queue_result", "request": out[0]["request"],
        "ok": false, "message": "Queue full"}),
    ));
    assert_eq!(model.toast, Some(("Queue full".into(), true)));
    assert_eq!(model.returned, [("t1".to_owned(), "later".to_owned())]);
    // A hub that can't list tasks says nothing.
    model.toast = None;
    model.apply(Incoming::Frame(json!({"type": "error", "code": "request",
        "request": "tasks", "message": "No hub"})));
    assert_eq!(model.toast, None);
    model.apply(Incoming::Frame(json!({"type": "error", "code": "request",
        "request": "notes", "message": "Bad note"})));
    assert_eq!(model.toast, Some(("Bad note".into(), true)));
}

#[test]
fn older_messages_come_only_past_the_top_and_once_at_a_time() {
    let mut model = online(&[json!({"type": "snapshot", "epoch": "e", "seq": 1,
        "topics": [{"id": "t1", "title": "A", "state": "idle", "read": "0", "created_ms": 1,
            "group": "g1", "master": false, "manager": false, "muted": false, "kept": false,
            "ephemeral": false, "reload_pending": false}],
        "messages": [{"id": "50", "topic": "t1", "from": "agent", "ts": 5, "kind": "text",
            "text": "newest", "format": "markdown"}],
        "older": ["t1"]})]);
    assert!(model.load_older("t1"));
    let out = sent(&mut model);
    assert_eq!(out[0]["type"], "older");
    assert_eq!(out[0]["before"], "50");
    assert!(!model.load_older("t1"));
}

#[test]
fn mark_all_read_reads_every_chat_in_one_request() {
    let mut model = online(&fixture("sync.json")[..1]);
    model.mark_all_read();
    let out = sent(&mut model);
    assert_eq!(out.len(), 1);
    let reads = out[0]["reads"].as_array().unwrap();
    assert!(reads.contains(&json!({"topic": "t1", "upto": "102"})));
    assert!(reads.contains(&json!({"topic": "t2", "upto": "110"})));
}

#[test]
fn a_chat_of_another_worker_is_out_of_reach_as_the_kits_endpoints_say() {
    use vendetta_app_wire::WorkerState::*;
    let mut model = online(&fixture("sync.json")[..1]);
    let mut topic = model.topic("t1").unwrap().clone();
    topic.worker = Some(vendetta_app_wire::TopicWorker {
        id: "w2".into(),
        name: "pi".into(),
    });
    assert!(model.unreachable(&topic).is_none());
    let worker = |id: &str, state| vendetta_kit::connect::Worker {
        needs_update: false,
        id: id.into(),
        name: id.into(),
        url: Some(format!("wss://{id}/v1")),
        state,
    };
    // On the coordinator: only a worker it does not hear.
    let mut endpoints = Endpoints::new("wss://hub/v1");
    endpoints.workers(vec![worker("w1", Linked), worker("w2", Unreachable)]);
    model.apply(Incoming::Endpoint(Box::new(endpoints.clone())));
    assert!(model.unreachable(&topic).is_some());
    assert_eq!(model.state_of(&topic), None);
    // Paired with w1, a worker: w2's chat takes input through it, until w1
    // has no link to the coordinator and lists none linked.
    let mut endpoints = Endpoints::new("ws://127.0.0.1:1/v1");
    endpoints.serving(Some("w1"), None);
    endpoints.workers(vec![worker("w1", Linked), worker("w2", Linked)]);
    model.apply(Incoming::Endpoint(Box::new(endpoints.clone())));
    assert!(model.unreachable(&topic).is_none());
    endpoints.workers(vec![worker("w1", Unreachable), worker("w2", Unreachable)]);
    model.apply(Incoming::Endpoint(Box::new(endpoints.clone())));
    let note = model.unreachable(&topic).unwrap();
    assert_eq!(note, endpoints.unreachable_note("pi"));
    assert!(note.contains("isn't linked to the coordinator"), "{note}");
    topic.worker.as_mut().unwrap().id = "w1".into();
    assert!(model.unreachable(&topic).is_none());
}

#[test]
fn a_chats_worker_icon_is_the_kits_for_its_os_and_the_owners_pick() {
    let mut model = online(&fixture("sync.json")[..1]);
    let mut topic = model.topic("t1").unwrap().clone();
    assert_eq!(model.worker_icon(&model.place(&topic)), None);
    topic.worker = Some(vendetta_app_wire::TopicWorker {
        id: "w2".into(),
        name: "mac".into(),
    });
    assert_eq!(
        model.worker_icon(&model.place(&topic)).as_deref(),
        Some("linux")
    );
    model.apply(Incoming::Frame(
        json!({"type": "workers", "seq": 1000, "workers": [
            {"id": "w2", "name": "mac", "os": "macos", "state": "linked"},
            {"id": "w3", "name": "pi", "os": "linux", "icon": "🦊", "state": "linked"},
        ]}),
    ));
    assert_eq!(
        model.worker_icon(&model.place(&topic)).as_deref(),
        Some("apple")
    );
    topic.worker.as_mut().unwrap().id = "w3".into();
    assert_eq!(
        model.worker_icon(&model.place(&topic)).as_deref(),
        Some("🦊")
    );
    // An empty list keeps the one known.
    model.apply(Incoming::Frame(
        json!({"type": "workers", "seq": 1001, "workers": []}),
    ));
    assert_eq!(
        model.worker_icon(&model.place(&topic)).as_deref(),
        Some("🦊")
    );
}

fn file(dir: &Path, name: &str, bytes: &[u8]) -> crate::chat::attach::Attachment {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    crate::chat::attach::Attachment::from_path(&path).unwrap()
}

fn status(upload: &str, received: u64, size: u64, complete: bool) -> Incoming {
    Incoming::Frame(
        json!({"type": "upload_status", "upload": upload, "received": received,
                           "size": size, "chunk": 4, "complete": complete}),
    )
}

#[test]
fn a_photo_goes_inline_and_a_video_uploads_in_pieces_before_the_send() {
    use base64::Engine;
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let dir = tempfile::tempdir().unwrap();
    let png = b"\x89PNG\r\n\x1a\nphoto".to_vec();
    let video = b"\0\0\0\x18ftypisomvideo".to_vec();
    let mut photo = file(dir.path(), "shot.png", &png);
    photo.temporary = true;
    let clip = file(dir.path(), "clip.mp4", &video);
    let mut model = online(&fixture("sync.json")[..1]);
    let client = model
        .send("t1", "look", None, &[photo.clone(), clip], &[])
        .unwrap();
    // The local copy shows at once, an album of both.
    let local = model.chat.find_local(&client).unwrap().clone();
    assert_eq!(local.blobs.len(), 2);
    assert_eq!(local.blobs[0].file_name.as_deref(), Some("shot.png"));
    let upload = format!("{client}-1");
    assert_eq!(
        sent(&mut model),
        [
            json!({"type": "upload_start", "upload": upload, "kind": "video", "mime": "video/mp4",
                "size": video.len(), "file_name": "clip.mp4"})
        ]
    );
    // Each piece from what the server holds, at most its chunk.
    model.apply(status(&upload, 0, video.len() as u64, false));
    assert_eq!(
        sent(&mut model),
        [json!({"type": "upload_chunk", "upload": upload, "offset": 0, "data": b64(&video[..4])})]
    );
    model.apply(status(&upload, 4, video.len() as u64, false));
    assert_eq!(sent(&mut model)[0]["offset"], 4);
    // The link drops: it waits as sending, and asks where it stands after.
    model.apply(Incoming::Link(Link::Waiting(0.5)));
    assert_eq!(
        model.chat.find_local(&client).unwrap().delivery,
        Some(Delivery::Sending)
    );
    model.apply(Incoming::Link(Link::Online));
    assert_eq!(sent(&mut model)[0]["type"], "upload_start");
    model.apply(status(
        &upload,
        video.len() as u64,
        video.len() as u64,
        true,
    ));
    assert_eq!(
        sent(&mut model),
        [
            json!({"type": "send", "client_id": client, "topic": "t1", "text": "look", "attachments": [
            {"kind": "photo", "mime": "image/png", "file_name": "shot.png", "data": b64(&png)},
            {"kind": "video", "mime": "video/mp4", "file_name": "clip.mp4", "upload": upload}]})
        ]
    );
    // Seen to have arrived, its upload goes; the clipboard image's copy stays for Send
    // again while the chooser runs, as the worker may still refuse it.
    model.apply(Incoming::Frame(
        json!({"type": "sent", "client_id": client, "id": "130"}),
    ));
    assert!(sent(&mut model).is_empty(), "a restart may lose it yet");
    model.apply(copy(40, "130", &client, "look", Some("accepted")));
    assert_eq!(
        sent(&mut model),
        [json!({"type": "upload_cancel", "upload": upload})]
    );
    assert!(photo.path.exists());
}

#[test]
fn an_upload_the_server_lost_twice_fails_its_message() {
    let dir = tempfile::tempdir().unwrap();
    let clip = file(dir.path(), "clip.mov", b"\0\0\0\x14ftypqt  movie");
    let mut model = online(&fixture("sync.json")[..1]);
    let client = model.send("t1", "", None, &[clip], &[]).unwrap();
    let upload = format!("{client}-0");
    let lost = Incoming::Frame(
        json!({"type": "upload_status", "upload": upload, "received": 0,
                                      "size": 18, "chunk": 4, "message": "Unknown upload"}),
    );
    sent(&mut model);
    model.apply(lost.clone());
    assert_eq!(sent(&mut model)[0]["type"], "upload_start");
    model.apply(lost);
    assert_eq!(
        sent(&mut model),
        [json!({"type": "upload_cancel", "upload": upload})]
    );
    assert_eq!(
        model.chat.find_local(&client).unwrap().delivery,
        Some(Delivery::Failed)
    );
    assert!(model.toast.as_ref().unwrap().0.contains("Unknown upload"));
}

#[test]
fn too_many_uploads_are_refused_before_anything_goes() {
    let dir = tempfile::tempdir().unwrap();
    let clips: Vec<_> = (0..5)
        .map(|i| file(dir.path(), &format!("{i}.mp4"), b"\0\0\0\x18ftypisomvideo"))
        .collect();
    let mut model = online(&fixture("sync.json")[..1]);
    assert!(model.send("t1", "all", None, &clips, &[]).is_none());
    assert!(sent(&mut model).is_empty());
    assert!(model.toast.is_some());
}

#[test]
fn an_attachment_opens_from_its_file_its_fetched_copy_or_its_media_url() {
    use base64::Engine;
    let dir = tempfile::tempdir().unwrap();
    let mut model = online(&fixture("sync.json")[..1]);
    model.open_folder = dir.path().join("open");
    let blob = |id: &str, mime: &str, name: &str| -> vendetta_kit::models::Blob {
        serde_json::from_value(json!({"id": id, "mime": mime, "size": 3, "file_name": name}))
            .unwrap()
    };
    // A fetched file is kept privately, then opened.
    model.open_blob(&blob("m-abc", "application/pdf", "notes.pdf"));
    let fetch = sent(&mut model).remove(0);
    assert_eq!(
        (fetch["type"].as_str(), fetch["blob"].as_str()),
        (Some("fetch"), Some("m-abc"))
    );
    let data = base64::engine::general_purpose::STANDARD.encode(b"PDF");
    model.apply(Incoming::Frame(
        json!({"type": "blob", "blob": "m-abc", "mime": "application/pdf",
                                       "data": data}),
    ));
    let Some(Arrived::Open(path)) = model.arrived.pop() else {
        panic!("{:?}", model.arrived)
    };
    assert_eq!(std::fs::read(&path).unwrap(), b"PDF");
    assert!(path.to_string_lossy().ends_with("notes.pdf"));
    // One too large to fetch opens through its media URL; a video always does.
    model.open_blob(&blob("m-big", "application/zip", "big.zip"));
    let request = sent(&mut model)[0]["request"].clone();
    model.apply(Incoming::Frame(
        json!({"type": "error", "code": "request", "request": "fetch", "id": request, "message": "Too large"}),
    ));
    let media = sent(&mut model).remove(0);
    assert_eq!(
        (media["type"].as_str(), media["blob"].as_str()),
        (Some("media"), Some("m-big"))
    );
    model.apply(Incoming::Frame(
        json!({"type": "media_result", "request": media["request"],
                                       "ok": true, "url": "/media/t/big.zip"}),
    ));
    assert_eq!(
        model.arrived.pop(),
        Some(Arrived::Media("/media/t/big.zip".into()))
    );
    model.open_blob(&blob("m-vid", "video/mp4", "a.mp4"));
    assert_eq!(sent(&mut model)[0]["type"], "media");
}

#[test]
fn send_again_reuses_a_failed_sends_id_and_discard_drops_it() {
    let mut model = online(&fixture("sync.json")[..1]);
    let named = [("agent", "t2".to_owned())];
    let client = model
        .send("t1", "plant the beans with @Errands", None, &[], &named)
        .unwrap();
    sent(&mut model);
    model.apply(Incoming::Frame(
        json!({"type": "send_failed", "client_id": client, "message": "Not sent"}),
    ));
    let failed = model.chat.find_local(&client).cloned().unwrap();
    assert_eq!(
        failed.delivery,
        Some(vendetta_kit::models::Delivery::Failed)
    );
    model.send_again(&failed);
    let out = sent(&mut model);
    assert_eq!(out.len(), 1, "{out:?}");
    // It names what it named the first time.
    assert_eq!(out[0]["mentions"], json!([{"kind": "agent", "id": "t2"}]));
    assert_eq!(
        (
            out[0]["type"].as_str(),
            out[0]["client_id"].as_str(),
            out[0]["text"].as_str()
        ),
        (
            Some("send"),
            Some(client.as_str()),
            Some("plant the beans with @Errands")
        )
    );
    // One copy, sending again.
    let copies: Vec<_> = model
        .chat
        .list("t1")
        .iter()
        .filter(|m| m.client_id.as_deref() == Some(client.as_str()))
        .cloned()
        .collect();
    assert_eq!(copies.len(), 1);
    assert_ne!(copies[0].delivery, failed.delivery);
    // Failed again, then discarded: gone, and nothing sent.
    model.apply(Incoming::Frame(
        json!({"type": "send_failed", "client_id": client, "message": "Not sent"}),
    ));
    let failed = model.chat.find_local(&client).cloned().unwrap();
    model.discard_failed(&failed);
    assert!(model.chat.find_local(&client).is_none());
    assert!(sent(&mut model).is_empty());
}

#[test]
fn send_again_takes_the_files_it_kept_and_names_what_a_refused_one_named() {
    use crate::chat::attach::Attachment;
    let mut model = online(&fixture("sync.json")[..1]);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("notes.txt");
    std::fs::write(&path, "kale").unwrap();
    let file = Attachment::from_path(&path).unwrap();
    let client = model
        .send("t1", "see attached", None, std::slice::from_ref(&file), &[])
        .unwrap();
    sent(&mut model);
    model.apply(Incoming::Frame(
        json!({"type": "send_failed", "client_id": client, "message": "Not sent"}),
    ));
    let failed = model.chat.find_local(&client).cloned().unwrap();
    assert!(model.can_send_again(&failed));
    model.send_again(&failed);
    let out = sent(&mut model);
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(out[0]["client_id"], json!(client));
    assert_eq!(out[0]["attachments"][0]["file_name"], "notes.txt");
    // Discarded, its files go: another failed copy of it can't go again.
    model.apply(Incoming::Frame(
        json!({"type": "send_failed", "client_id": client, "message": "Not sent"}),
    ));
    let failed = model.chat.find_local(&client).cloned().unwrap();
    model.discard_failed(&failed);
    assert!(!model.can_send_again(&failed));

    // A refused message from before a restart: what its references block
    // names goes again, the agent by its chat here.
    let key = "boot|omp|42|9|session-t2";
    let block = format!(
        "ask @Errands\n\nVendetta references:\n- @Errands: Vendetta agent, conversation_key {key}"
    );
    let (_, links) = vendetta_kit::mentions::shown(&block).unwrap();
    let hash = links[0].link.rsplit('/').next().unwrap().to_owned();
    model.chat.state.topics.get_mut("t2").unwrap().conversation = Some(hash);
    let mut refused = vendetta_kit::models::Message::from_json(json!({
        "id": "900", "topic": "t1", "from": "owner", "ts": 1, "kind": "text", "format": "markdown",
        "text": block, "client_id": "gone"}))
    .unwrap();
    refused.delivery = Some(vendetta_kit::models::Delivery::Rejected);
    assert!(model.can_send_again(&refused));
    model.send_again(&refused);
    let out = sent(&mut model);
    assert_eq!(out[0]["text"], "ask @Errands");
    assert_eq!(out[0]["mentions"], json!([{"kind": "agent", "id": "t2"}]));
    assert_ne!(out[0]["client_id"], "gone");
    // Never a copy of that agent's session in another place.
    let copy = model.chat.state.topics.get_mut("t2").unwrap();
    copy.fleet_key = Some(vendetta_protocol::reference::key_hash("elsewhere"));
    model.send_again(&refused);
    assert!(sent(&mut model)[0].get("mentions").is_none());
}

/// Issue 879: the server restarted while messages waited. What nobody follows is no longer
/// queued, what still waits keeps Cancel, and nothing goes again by itself.
#[test]
fn a_restart_leaves_queued_only_what_still_waits() {
    let mut model = online(&fixture("receipts-restart.json"));
    let queued = model.chat.queued(Some("t1"), true, true);
    let ids: Vec<&str> = queued.cards.iter().map(|card| card.id.as_str()).collect();
    assert_eq!(ids, ["401", "402"]);
    let offers = |model: &Model, id: &str| {
        let message = model.chat.find(Some("t1"), id).unwrap().clone();
        (message.receipt, message.cancellable)
    };
    use vendetta_app_wire::Receipt;
    assert_eq!(offers(&model, "401"), (Some(Receipt::Waiting), true));
    assert_eq!(offers(&model, "403"), (None, false));
    assert!(sent(&mut model).is_empty());
}

#[test]
fn a_picture_someone_shares_is_shown_and_never_opened_from_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut model = online(&fixture("sync.json")[..1]);
    model.open_folder = dir.path().join("open");
    let id = "log:c:person:ana:ab12:image/png";
    let blob = json!({"id": id, "mime": "image/png", "size": 3});
    model.open_blob(&serde_json::from_value(blob).unwrap());
    assert!(sent(&mut model).is_empty());
    assert!(model.toast.is_some());
    // Its preview asks for it by its chat, which its sharer goes by.
    assert!(model.fetch_logged(id));
    let asked = sent(&mut model).remove(0);
    assert_eq!(
        asked["args"],
        json!({"worker": "person:ana", "chat": "c", "hash": "ab12", "offset": 0})
    );
    assert!(!model.open_folder.exists());
}

/// Whether its group was never heard to be away, or was away and back before the refusal came.
#[test]
fn a_message_its_group_refused_goes_again_after_a_rest() {
    for looks in [&[][..], &[true, false][..]] {
        let mut model = online(&[judging()]);
        let mut seq = 1_000;
        let mut group = |model: &mut Model, away: bool| {
            let topics = judging()["topics"].clone();
            let mut topics = topics.as_array().unwrap().iter();
            let mut topic = topics.find(|topic| topic["id"] == "t1").unwrap().clone();
            topic["group_chat"] = json!({"away": away});
            seq += 1;
            let frame = json!({"type": "topic", "seq": seq, "topic": topic});
            model.apply(Incoming::Frame(frame));
            let group = model.topic("t1").unwrap().group_chat.as_ref();
            assert_eq!(group.map(|group| group.away), Some(away));
        };
        group(&mut model, false);
        let one = model.send("t1", "one", None, &[], &[]).unwrap();
        let two = model.send("t1", "two", None, &[], &[]).unwrap();
        assert_eq!(texts(&mut model), ["one", "two"]);
        for away in looks {
            group(&mut model, *away);
        }
        for id in [&one, &two] {
            let refused = json!({"type": "send_failed", "client_id": id, "reason": "starting",
                "message": "The group can't be reached"});
            model.apply(Incoming::Frame(refused));
            assert!(model.chat.find_local(id).unwrap().is_held());
        }
        group(&mut model, false);
        model.send_rested();
        assert!(texts(&mut model).is_empty(), "it rests");
        *model.resting.get_mut("t1").expect("a rest") = Instant::now();
        assert!(model.send_rested().any());
        assert_eq!(texts(&mut model), ["one", "two"]);
        model.send_rested();
        assert!(texts(&mut model).is_empty(), "once");
    }
}
