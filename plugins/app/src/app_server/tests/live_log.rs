//! Chats drawn from the message log, from a stand-in worker's to a device.

use super::plugin::{Reply, Worker, key, wait_for};
use super::*;
use crate::app::{BoundChat, Hub};

/// The worker's log of one chat: its rows, oldest first.
type Rows = Arc<Mutex<Vec<Value>>>;

struct Desk {
    fixture: Fixture,
    worker: Arc<Worker>,
    rows: Rows,
    /// Whether the log can be read, and has the chat.
    works: Arc<AtomicBool>,
    topic: String,
}

fn row(key: i64, kind: &str, at_ms: i64, text: &str) -> Value {
    json!({"chat": "c", "key": key, "n": key, "rev": key, "kind": kind, "at_ms": at_ms,
        "text": text, "source": format!("s{key}")})
}

fn at(rev: i64) -> Value {
    json!({"epoch": "e", "rev": rev, "seen": rev, "before": []})
}

fn chat(rows: &[Value]) -> Value {
    let said = |row: &&Value| ["message", "reply"].contains(&row["kind"].as_str().unwrap());
    let last = rows.last().unwrap();
    json!({"id": "c", "harness": "claude", "conversation": key("conversation", &["claude", "s"]),
        "created_ms": 1, "n": last["n"], "at_ms": last["at_ms"], "read_n": 0,
        "said": rows.iter().rfind(said)})
}

fn answer(rows: &[Value], works: bool, method: &str, params: &Value) -> Value {
    let rev = rows.last().unwrap()["rev"].as_i64().unwrap();
    let newer = |after: i64| {
        rows.iter()
            .filter(move |row| row["rev"].as_i64() > Some(after))
    };
    match method {
        "chat_log" => json!({"computers": [{"worker": "", "at": at(rev), "failed": !works}]}),
        "chat_log_chats" => json!({"chats": [chat(rows)], "more": false}),
        "chat_log_changes" => {
            let after = params["after"]["rev"].as_i64().unwrap();
            let open = params["open"]
                .as_array()
                .is_some_and(|open| !open.is_empty());
            let changed: Vec<_> = newer(after).filter(|_| open).collect();
            let chats: Vec<_> = newer(after).take(1).map(|_| chat(rows)).collect();
            json!({"rows": changed, "chats": chats, "gone": [], "at": at(rev), "more": false})
        }
        "chat_log_page" => {
            let before = params["before"].as_i64().unwrap_or(i64::MAX);
            let limit = params["limit"].as_u64().unwrap_or(50) as usize;
            let rows = rows.iter().filter(|row| row["n"].as_i64() < Some(before));
            let rows: Vec<_> = rows.collect();
            let rows = &rows[rows.len().saturating_sub(limit)..];
            json!({"rows": rows, "more": false, "at": at(rev)})
        }
        "chat_log_row" => {
            let found = rows.iter().rfind(|row| match params["key"].as_i64() {
                Some(key) => row["key"] == key,
                None => row["at_ms"].as_i64() <= params["until_ms"].as_i64(),
            });
            json!({ "row": found })
        }
        _ => json!({}),
    }
}

impl Desk {
    fn new(on: bool, rows: Vec<Value>) -> Self {
        Self::with(on, rows, |_, _| None)
    }

    /// One whose worker answers as `other` does, where that has an answer.
    fn with(
        on: bool,
        rows: Vec<Value>,
        other: impl Fn(&str, &Value) -> Option<Reply> + Send + Sync + 'static,
    ) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control.sock");
        let rows = Arc::new(Mutex::new(rows));
        let works = Arc::new(AtomicBool::new(true));
        let (held, working) = (rows.clone(), works.clone());
        let worker = Worker::serve(path.clone(), move |method, params| {
            other(method, params).unwrap_or_else(|| {
                let works = working.load(Ordering::Relaxed);
                Reply::Ok(answer(&held.lock().unwrap(), works, method, params))
            })
        });
        let fixture = fixture_in(Some(path.to_str().unwrap()), |options| Options {
            watch_worker: true,
            chats_from_log: on,
            ..options
        });
        let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
        let chat = app.create("✓ shop / One", None).unwrap();
        let desk = Self {
            topic: chat.thread.unwrap(),
            fixture,
            worker,
            rows,
            works,
        };
        // The worker's socket goes with the test.
        std::mem::forget(directory);
        desk.hub().lock().set_chats(vec![BoundChat {
            topic: desk.topic.clone(),
            conversation_key: key("conversation", &["claude", "s"]),
            ..Default::default()
        }]);
        desk
    }

    fn hub(&self) -> &Hub {
        &self.fixture.hub
    }

    fn add(&self, row: Value) {
        self.rows.lock().unwrap().push(row);
        self.tell();
    }

    fn tell(&self) {
        self.worker.event(json!({"kind": "chat_log", "worker": ""}));
    }

    /// The snapshot a device joining now gets, once `of` finds in it what it looks for.
    fn joined<T>(&self, what: &str, of: impl Fn(&Value) -> Option<T>) -> T {
        wait_for(what, || {
            let text =
                (self.hub().lock()).snapshot_text("d", Default::default(), &Default::default());
            of(&serde_json::from_str(&text).unwrap())
        })
    }

    fn named(&self) -> Client {
        self.joined("no log", |snapshot| {
            snapshot["topics"][0]["log"].is_object().then_some(())
        });
        pair(&self.fixture).0
    }

    fn reply(&self, text: &str, source: &str, said_ms: i64) -> String {
        say(self.hub(), &self.topic, text, source, said_ms)
    }
}

/// A final reply comes live in the chat `topic`, of the row `source` said at `said_ms`.
fn say(hub: &Hub, topic: &str, text: &str, source: &str, said_ms: i64) -> String {
    let mut state = hub.lock();
    let id = state.next_id().to_string();
    let (topic, kind) = (Some(topic.to_owned()), wire::Kind::Text);
    let from = wire::Sender::Agent;
    let mut message = wire::Message::new(id.clone(), topic, from, 1, kind, text.into());
    message.format = wire::TextFormat::Markdown;
    message.anchor = Some(vendetta_protocol::reference::reply_anchor(text));
    (message.sources, message.said) = (vec![source.into()], vec![said_ms]);
    state.push_message(message);
    drop(state);
    hub.changed.notify_all();
    id
}

fn line_where(socket: &mut Client, is_it: impl Fn(&Value) -> bool) -> Value {
    loop {
        let line = next_of(socket, "chat_line");
        if is_it(&line) {
            return line;
        }
    }
}

#[test]
fn a_device_hears_which_log_a_chat_is_drawn_from_and_reads_it_by_its_rows() {
    let rows = vec![
        row(1, "message", 1_000, "Do it"),
        row(2, "reply", 2_000, "Done **now**"),
    ];
    let desk = Desk::new(true, rows);
    let line = desk.joined("no line", |snapshot| snapshot["lines"].get(0).cloned());
    assert_eq!(line["preview"], "Done now");
    assert_eq!((&line["newest_n"], &line["read_n"]), (&json!(2), &json!(2)));
    let mut socket = desk.named();

    let message = desk.reply("More", "s4", 4_000);
    let line = line_where(&mut socket, |line| line["unread"] == 1);
    assert_eq!(
        (&line["preview"], &line["active_ms"]),
        (&json!("More"), &json!(4_000))
    );
    desk.add(row(3, "tool", 3_000, "Bash"));
    desk.add(row(4, "reply", 4_000, "More"));
    let line = line_where(&mut socket, |line| line["newest_n"] == 4);
    assert_eq!((&line["unread"], &line["read_n"]), (&json!(1), &json!(2)));

    // As "Mark as read" from a list, in a chat it never opened.
    let topic = &desk.topic;
    let read = json!({"type": "read", "topic": topic, "n": 4, "log_chat": "c"});
    write(&mut socket, read);
    let read = next_of(&mut socket, "read");
    assert_eq!((&read["upto"], &read["n"]), (&json!(message), &json!(4)));
    let line = line_where(&mut socket, |line| line["unread"] == 0);
    assert_eq!(line["read_n"], 4);

    // Its log can be read no more: the chat is drawn as before, and as from the log again after.
    for works in [false, true] {
        desk.works.store(works, Ordering::Relaxed);
        desk.worker.event(json!({"kind": "resync"}));
        loop {
            let told = next_of(&mut socket, "topic");
            if told["topic"]["log"].is_object() == works {
                break;
            }
        }
    }
}

#[test]
fn an_older_row_read_is_found_by_when_it_was_said() {
    let desk = Desk::new(true, vec![row(1, "reply", 1_000, "Before")]);
    let mut socket = desk.named();
    let first = desk.reply("One", "s2", 2_000);
    desk.reply("Two", "s3", 3_000);
    desk.add(row(2, "reply", 2_000, "One"));
    desk.add(row(3, "reply", 3_000, "Two"));
    line_where(&mut socket, |line| line["newest_n"] == 3);
    let read = json!({"topic": desk.topic, "n": 2, "log_chat": "c"});
    write(&mut socket, json!({"type": "read", "reads": [read]}));
    let read = next_of(&mut socket, "read");
    assert_eq!((&read["upto"], &read["n"]), (&json!(first), &json!(2)));
    assert_eq!(
        line_where(&mut socket, |line| line["read_n"] == 2)["unread"],
        1
    );
}

#[test]
fn turned_off_no_chat_names_a_log() {
    let desk = Desk::new(false, vec![row(1, "reply", 1_000, "Before")]);
    let (mut socket, _, snapshot) = pair(&desk.fixture);
    assert!(snapshot["topics"][0].get("log").is_none() && snapshot.get("lines").is_none());
    let id = desk.reply("More", "s2", 2_000);
    assert_eq!(next_of(&mut socket, "message")["message"]["id"], id);
    desk.add(row(2, "reply", 2_000, "More"));
    let read = json!({"type": "read", "topic": desk.topic, "upto": id});
    write(&mut socket, read);
    let read = next_of(&mut socket, "read");
    assert!(read.get("n").is_none() && read.get("log_chat").is_none());
    assert!(
        desk.worker.called("chat_log").is_empty(),
        "nothing follows it"
    );
}

#[test]
fn a_reply_quotes_the_row_it_names() {
    let mut thinking = row(1, "thinking", 1_000, "Which way");
    thinking["n"] = json!(1);
    let desk = Desk::new(true, vec![thinking, row(2, "reply", 2_000, "This way")]);
    let mut socket = desk.named();
    let send = |reply_to: &str| {
        json!({"type": "send", "client_id": reply_to, "topic": desk.topic, "text": "Why?",
            "reply_to": reply_to})
    };
    for (row, quoted) in [("c.1", "Which way"), ("c.2", "This way")] {
        write(&mut socket, send(row));
        let sent = next_of(&mut socket, "message");
        assert_eq!(sent["message"]["reply_to"], row);
        let input = desk.hub().lock().incoming.pop_back().unwrap();
        assert_eq!(input.reply_text.unwrap().text, quoted);
    }
    write(&mut socket, send("c.9"));
    let refused = next_of(&mut socket, "send_failed");
    assert!(
        refused.to_string().contains("no longer available"),
        "{refused}"
    );
}

/// A long video's copy is made after its reply was sent: a device that has the row gets it again.
#[test]
fn a_row_goes_out_again_once_its_file_is_noted() {
    let desk = Desk::new(true, vec![row(1, "reply", 1_000, "Before")]);
    let mut socket = desk.named();
    let ask = |socket: &mut Client, rev: i64| {
        let args = json!({"worker": "", "at": {"epoch": "e", "rev": rev, "seen": rev, "before": []},
            "open": ["c"]});
        write(
            socket,
            json!({"type": "log", "request": "r", "action": "changes", "args": args}),
        );
        let answer = next_of(socket, "log_result");
        answer["value"]["rows"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    // Its first request has it followed, and told that any may have something new.
    let first = json!({"type": "log", "request": "first", "action": "computers"});
    write(&mut socket, first);
    let mut heard = HashSet::new();
    while heard.len() < 2 {
        let kind = next(&mut socket)["type"].as_str().unwrap().to_owned();
        if ["log", "log_result"].contains(&&*kind) {
            heard.insert(kind);
        }
    }
    ask(&mut socket, 1);
    desk.reply("Here it is", "s2", 2_000);
    desk.add(row(2, "reply", 2_000, "Here it is"));
    next_of(&mut socket, "log");
    let rows = ask(&mut socket, 1);
    assert_eq!((rows.len(), rows[0]["message"].get("blobs")), (1, None));
    let anchor = vendetta_protocol::reference::reply_anchor("Here it is");
    let image = vendetta_media::Image::from_bytes(plugin::png(3)).unwrap();
    let mut media = desk.hub().media();
    let topic = Some(desk.topic.as_str());
    let blob = media.pin_image(&image, None, topic, false).unwrap();
    media
        .record_export(topic, &anchor, std::path::Path::new("/work/a.png"), &blob)
        .unwrap();
    drop(media);
    // It is told that there is more, and gets it once.
    next_of(&mut socket, "log");
    let rows = ask(&mut socket, 2);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["message"]["blobs"][0]["id"], blob);
    assert!(ask(&mut socket, 2).is_empty());
    // Another device may have got it before the file too.
    assert_eq!(ask(&mut pair(&desk.fixture).0, 2).len(), 1);

    // What the owner's message carried, of a row that has its harness's name alone.
    desk.add(row(3, "message", 3_000, "Look"));
    next_of(&mut socket, "log");
    assert_eq!(ask(&mut socket, 2).len(), 1);
    let (owner, kind) = (wire::Sender::Owner, wire::Kind::Image);
    let topic = Some(desk.topic.clone());
    let mut message = wire::Message::new("9".into(), topic, owner, 3_000, kind, "Look".into());
    (message.sources, message.said) = (vec!["s3".into()], vec![3_000]);
    message.blobs = vec![desk.hub().media().blob_ref(&blob).unwrap()];
    let mut state = desk.hub().lock();
    let topic = message.topic.clone();
    state.push_message(message);
    desk.hub().note_sent(&state, &topic, "9");
    drop(state);
    desk.hub().changed.notify_all();
    next_of(&mut socket, "log");
    let rows = ask(&mut socket, 3);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["message"]["blobs"][0]["id"], blob);
}

/// An app that gets the row of a message before the message names it shows both.
#[test]
fn a_message_names_its_row_before_the_row_is_told_of() {
    // SAFETY: this test's own process, before any other thread reads its environment.
    unsafe { std::env::set_var("VENDETTA_TEST_ROW_NAMED_MS", "30000") };
    let desk = Desk::new(true, vec![row(1, "reply", 1_000, "Before")]);
    let mut socket = desk.named();
    let ask = |action: &str, args: Value| json!({"type": "log", "request": action, "action": action, "args": args});
    write(&mut socket, ask("computers", json!({})));
    next_of(&mut socket, "log");
    let args = json!({"worker": "", "at": at(1), "open": ["c"]});
    write(&mut socket, ask("changes", args));
    next_of(&mut socket, "log_result");

    let now = vendetta_protocol::now_ms().cast_signed();
    let topic = Some(desk.topic.clone());
    let (owner, kind) = (wire::Sender::Owner, wire::Kind::Text);
    let mut state = desk.hub().lock();
    let id = state.next_id().to_string();
    let message = wire::Message::new(id.clone(), topic.clone(), owner, now, kind, "Go".into());
    state.push_message(message);
    drop(state);
    desk.hub().changed.notify_all();
    desk.add(row(2, "message", now, "Go"));
    // The server itself has the row by now, and the apps hear nothing of it.
    loop {
        let frame = next(&mut socket);
        assert_ne!(frame["type"], "log");
        if frame["type"] == "chat_line" && frame["newest_n"] == 2 {
            break;
        }
    }
    let given = vendetta_protocol::rpc::conversation::GivenRow {
        source: "s2".into(),
        ts_ms: now,
    };
    desk.hub().lock().input_row(&topic, &id, Some(&given));
    desk.hub().changed.notify_all();
    let edit = loop {
        let frame = next(&mut socket);
        assert_ne!(frame["type"], "log");
        if frame["type"] == "edit" {
            break frame;
        }
    };
    assert_eq!(edit["message"]["sources"], json!(["s2"]));
    next_of(&mut socket, "log");
}

/// What a list has of the chats `names`, each of the conversation and log of that name.
fn listed(names: &[&str]) -> Value {
    let chats = names.iter().map(|name| {
        json!({"id": name, "harness": "claude", "conversation": key("conversation", &["claude", name]),
            "created_ms": 1, "n": 9, "at_ms": i64::MAX / 2, "read_n": 0})
    });
    json!({"chats": chats.collect::<Vec<_>>(), "more": false})
}

/// After a start the logs may be listed before the computer's own id is known.
#[test]
fn a_quiet_chat_names_its_log_once_the_computer_s_own_id_is_known() {
    const OWN: &str = "00112233aabbccdd";
    let rows = vec![row(1, "reply", 1_000, "Before")];
    let desk = Desk::with(true, rows, |method, _| {
        let computers = json!({"computers": [{"worker": OWN, "at": at(1), "failed": false}]});
        (method == "chat_log").then_some(Reply::Ok(computers))
    });
    wait_for("its log is not listed", || {
        (desk.hub().lock().logged_workers(false).contains(OWN)).then_some(())
    });
    let named = |snapshot: &Value| {
        let log = &snapshot["topics"][0]["log"];
        log.is_object().then(|| log.clone())
    };
    desk.hub().lock().set_worker_id(Some(OWN.into()));
    // Nothing more is said in it.
    let log = desk.joined("no log", named);
    assert_eq!(log, json!({"worker": OWN, "chat": "c"}));
}

/// A lookup that fails loses no chat's read place, and a chat that is gone holds up no other's.
#[test]
fn a_failed_lookup_keeps_the_read_places_still_to_be_found() {
    // SAFETY: this test's own process, before any other thread reads its environment.
    unsafe { std::env::set_var("VENDETTA_TEST_LIVE_LOG_AGAIN_MS", "50") };
    const NAMES: [&str; 4] = ["a", "b", "c", "gone"];
    let (known, asked) = (Arc::new(AtomicBool::new(false)), AtomicUsize::new(0));
    let there = known.clone();
    let desk = Desk::with(
        true,
        vec![row(1, "reply", 1, "-")],
        move |method, params| {
            Some(match method {
                "chat_log_chats" if there.load(Ordering::Acquire) => Reply::Ok(listed(&NAMES)),
                "chat_log_chats" => Reply::Ok(listed(&[])),
                "chat_log" if !there.load(Ordering::Acquire) => Reply::Ok(json!({"computers": []})),
                "chat_log_row" => match asked.fetch_add(1, Ordering::AcqRel) {
                    0 => Reply::Err("The log cannot be read now".into()),
                    1 => Reply::Cut,
                    _ if params["chat"] == "gone" => Reply::Ok(json!({})),
                    _ => Reply::Ok(json!({"row": row(4, "reply", 1_000, "Read")})),
                },
                _ => return None,
            })
        },
    );
    let mut app = crate::app::App::with_hub(desk.fixture.hub.clone(), desk.fixture.stop.clone());
    let bound: Vec<_> = NAMES
        .iter()
        .map(|name| BoundChat {
            topic: app
                .create(&format!("✓ shop / {name}"), None)
                .unwrap()
                .thread
                .unwrap(),
            conversation_key: key("conversation", &["claude", name]),
            ..Default::default()
        })
        .collect();
    let topics: Vec<_> = bound.iter().map(|chat| chat.topic.clone()).collect();
    desk.hub().lock().set_chats(bound);
    // One message of each is read, the one after it not.
    for topic in &topics {
        let read = say(desk.hub(), topic, "First", "s1", 1_000);
        say(desk.hub(), topic, "Second", "s2", 2_000);
        let read = [(Some(topic.clone()), read.parse().unwrap())];
        desk.hub().lock().mark_reads(&read).unwrap();
    }
    known.store(true, Ordering::Release);
    desk.tell();
    desk.joined("a read place was lost", |snapshot| {
        let lines = snapshot["lines"].as_array()?;
        let read = |topic: &String| {
            let line = lines.iter().find(|line| line["topic"] == **topic);
            line.map(|line| line["read_n"].as_u64())
        };
        let read: Vec<_> = topics.iter().filter_map(read).collect();
        let last = read.last().copied()?;
        (read.len() == 4 && read[..3].iter().all(|n| *n == Some(4)) && last == Some(0))
            .then_some(())
    });
}

/// Changes name no chat that only a replaced log had: how many there are says to list them again.
#[test]
fn a_replaced_log_has_its_chats_listed_again() {
    let replaced = Arc::new(AtomicBool::new(false));
    let now = replaced.clone();
    let rows = vec![row(1, "reply", 1_000, "Before")];
    let desk = Desk::with(true, rows, move |method, _| {
        let replaced = now.load(Ordering::Acquire);
        Some(Reply::Ok(match method {
            "chat_log" => json!({"computers": [{"worker": "", "at": at(1), "failed": false,
                "earlier": u32::from(replaced)}]}),
            "chat_log_changes" => json!({"rows": [], "chats": [], "gone": [], "at": at(1),
                "more": false, "earlier": u32::from(replaced)}),
            "chat_log_chats" if replaced => listed(&[]),
            _ => return None,
        }))
    });
    let drawn = |snapshot: &Value| snapshot["topics"][0]["log"].is_object();
    desk.joined("no log", |snapshot| drawn(snapshot).then_some(()));
    replaced.store(true, Ordering::Release);
    desk.tell();
    desk.joined("its chats were not listed again", |snapshot| {
        (!drawn(snapshot)).then_some(())
    });
}

#[test]
fn a_computer_whose_log_cannot_be_read_holds_up_no_other() {
    const BAD: &str = "00112233aabbccdd";
    let rows = vec![row(1, "reply", 1_000, "Before")];
    let desk = Desk::with(true, rows, |method, params| {
        Some(match method {
            "chat_log" => Reply::Ok(json!({"computers": [
                {"worker": BAD, "at": at(1), "failed": false},
                {"worker": "", "at": at(1), "failed": false}]})),
            _ if params["worker"] == BAD => Reply::Err("The log cannot be read".into()),
            _ => return None,
        })
    });
    let preview = |words: &'static str| {
        move |snapshot: &Value| (snapshot["lines"][0]["preview"] == words).then_some(())
    };
    desk.joined("no line", preview("Before"));
    desk.add(row(2, "reply", 2_000, "After"));
    desk.joined("its list stands still", preview("After"));
}

/// One chat whose row cannot be read is asked for again later, and the rest goes on meanwhile.
#[test]
fn an_unreadable_row_does_not_end_the_follower_s_connection() {
    // SAFETY: this test's own process, before any other thread reads its environment.
    unsafe { std::env::set_var("VENDETTA_TEST_LIVE_LOG_AGAIN_MS", "50") };
    let rows = vec![row(1, "reply", i64::MAX / 2, "Before")];
    let known = Arc::new(AtomicBool::new(false));
    let there = known.clone();
    let desk = Desk::with(true, rows, move |method, _| match method {
        "chat_log" if !there.load(Ordering::Acquire) => Some(Reply::Ok(json!({"computers": []}))),
        "chat_log_row" => Some(Reply::Err("The log cannot be read".into())),
        _ => None,
    });
    let read = desk.reply("First", "s1", 1_000);
    desk.reply("Second", "s2", 2_000);
    let read = [(Some(desk.topic.clone()), read.parse().unwrap())];
    desk.hub().lock().mark_reads(&read).unwrap();
    known.store(true, Ordering::Release);
    desk.tell();
    wait_for("it is not asked for again", || {
        (desk.worker.called("chat_log_row").len() > 2).then_some(())
    });
    let followed = desk.worker.called("subscribe").into_iter();
    let followed = followed.filter(|params| params.to_string().contains("chat_log"));
    // One for computers, and one for people.
    assert_eq!(followed.count(), 2);
}

/// What ana's log says of her chat, which has the ID of one here; nothing of how it is `shared`.
fn of_ana(shared: &str, method: &str, params: &Value) -> Option<Reply> {
    let conversation =
        vendetta_protocol::sandbox_key("demo", &key("conversation", &["claude", "s"]));
    let conversation = vendetta_protocol::peer_key("ana", &conversation.unwrap());
    let rows = [
        row(1, "message", 1_000, "Hers"),
        row(2, "reply", 2_000, "Theirs"),
    ];
    if method == "chat_log" {
        return (params["people"] == true).then(|| {
            Reply::Ok(match shared {
                "yes" => json!({"computers": [{"worker": "person:ana", "at": at(2)}]}),
                "away" => json!({"computers": [
                    {"worker": "person:ana", "failed": true, "as_of_ms": 5}]}),
                _ => json!({"computers": []}),
            })
        });
    }
    if params["worker"] != "person:ana" {
        return None;
    }
    if shared != "yes" {
        return Some(Reply::Err(
            "share_none: this is not shared with you, or no longer".into(),
        ));
    }
    let mut answer = match method {
        "chat_log_file" => json!({"data": "aGk="}),
        _ => answer(&rows, true, method, params),
    };
    for chat in answer["chats"].as_array_mut().into_iter().flatten() {
        chat["conversation"] = json!(conversation);
    }
    Some(Reply::Ok(answer))
}

fn ask(socket: &mut Client, action: &str, args: Value) -> Value {
    write(
        socket,
        json!({"type": "log", "request": action, "action": action, "args": args}),
    );
    loop {
        let answer = next_of(socket, "log_result");
        if answer["request"] == action {
            return answer;
        }
    }
}

/// A person's chat is drawn from their log while they share it: told from the owner's of the same ID,
/// and named apart, for an app to keep nothing of it.
#[test]
fn a_shared_chat_is_read_from_its_sharers_log_and_never_taken_for_an_own_one() {
    let shared = Arc::new(Mutex::new("yes"));
    let is = shared.clone();
    let rows = vec![
        row(1, "message", 1_000, "Mine"),
        row(2, "reply", 2_000, "Own"),
    ];
    let desk = Desk::with(true, rows, move |method, params| {
        of_ana(*is.lock().unwrap(), method, params)
    });
    let mut app = crate::app::App::with_hub(desk.fixture.hub.clone(), desk.fixture.stop.clone());
    let theirs = app.create("✓ demo / Two", None).unwrap().thread.unwrap();
    let inner = vendetta_protocol::sandbox_key("demo", &key("conversation", &["claude", "s"]));
    let bound = |topic: &str, conversation_key: String| BoundChat {
        topic: topic.to_owned(),
        conversation_key,
        ..Default::default()
    };
    {
        let mut state = desk.hub().lock();
        state.set_worker_id(None);
        state.set_chats(vec![
            bound(&desk.topic, key("conversation", &["claude", "s"])),
            bound(
                &theirs,
                vendetta_protocol::peer_key("ana", &inner.unwrap()).unwrap(),
            ),
        ]);
    }
    let topic = |snapshot: &Value, id: &str| {
        let topics = snapshot["topics"].as_array().unwrap().iter();
        topics
            .clone()
            .find(|topic| topic["id"] == id)
            .cloned()
            .unwrap()
    };
    let hers = json!({"worker": "person:ana", "chat": "c"});
    let own = json!({"worker": "", "chat": "c"});
    let fleet_key = desk.joined("no shared log", |snapshot| {
        let (mine, two) = (topic(snapshot, &desk.topic), topic(snapshot, &theirs));
        let named = two["shared_log"] == hers && mine["log"] == own;
        named.then(|| {
            assert!(two.get("log").is_none() && mine.get("shared_log").is_none());
            two["fleet_key"].clone()
        })
    });
    let mut socket = pair(&desk.fixture).0;

    // Only an app that says it knows of people is told of them, also of what is new there.
    let listed = ask(&mut socket, "computers", json!({}));
    assert_eq!(listed["value"]["computers"].as_array().unwrap().len(), 1);
    let listed = ask(&mut socket, "computers", json!({"people": true}));
    let person = &listed["value"]["computers"][1];
    assert_eq!(
        (&person["worker"], &person["name"]),
        (&json!("person:ana"), &json!("ana"))
    );
    let of = |worker: &str| json!({"worker": worker, "chat": "c"});
    let chats = ask(&mut socket, "chats", of("person:ana"));
    let chat = &chats["value"]["chats"][0];
    assert!(fleet_key.is_string());
    assert_eq!(chat["fleet_key"], fleet_key);
    for (worker, said) in [("person:ana", "Hers"), ("", "Mine")] {
        let page = ask(&mut socket, "page", of(worker));
        assert_eq!(page["value"]["rows"][0]["message"]["text"], said);
    }
    let file = json!({"worker": "person:ana", "chat": "c", "hash": "h"});
    assert_eq!(ask(&mut socket, "file", file)["value"]["data"], "aGk=");
    assert_eq!(desk.worker.called("chat_log_file")[0]["chat"], "c");
    let refused = ask(&mut socket, "delete", of("person:ana"));
    assert_eq!(refused["ok"], false);
    assert!(desk.worker.called("delete_agent").is_empty());

    // Each reply quotes the row of its own chat.
    for (topic, quoted) in [(&theirs, "Theirs"), (&desk.topic, "Own")] {
        write(
            &mut socket,
            json!({"type": "send", "client_id": quoted, "topic": topic, "text": "Why?",
                "reply_to": "c.2"}),
        );
        next_of(&mut socket, "message");
        let input = desk.hub().lock().incoming.pop_back().unwrap();
        assert_eq!(input.reply_text.unwrap().text, quoted);
    }

    // What is new there is told of as theirs.
    ask(&mut socket, "computers", json!({"people": true}));
    let news = json!({"kind": "chat_log", "worker": "person:ana"});
    desk.worker.event(news.clone());
    while next_of(&mut socket, "log")["worker"] != "person:ana" {}

    // Away, or shared no more, it is drawn as before; and the owner's own chat stays as it was.
    for (now, from_log) in [("away", false), ("yes", true), ("no", false)] {
        *shared.lock().unwrap() = now;
        desk.worker.event(json!({"kind": "resync"}));
        desk.joined(now, |snapshot| {
            assert_eq!(topic(snapshot, &desk.topic)["log"], own);
            let is_so = topic(snapshot, &theirs)["shared_log"].is_object() == from_log;
            is_so.then_some(())
        });
    }
}

/// Who shares a chat may take their time: the device's own words go on meanwhile, and one that knows
/// of no people hears nothing of theirs.
#[test]
fn a_slow_sharer_holds_up_nobodys_words_and_an_older_app_hears_nothing_of_theirs() {
    let (hold, held) = std::sync::mpsc::channel::<()>();
    let held = Mutex::new(held);
    let rows = vec![
        row(1, "message", 1_000, "Mine"),
        row(2, "reply", 2_000, "Own"),
    ];
    let desk = Desk::with(true, rows, move |method, params| {
        let is_hers = params["worker"] == "person:ana";
        // They answer nothing about a row or a page until the test ends.
        if is_hers && ["chat_log_row", "chat_log_page"].contains(&method) {
            let _ = held.lock().unwrap().recv();
        }
        of_ana("yes", method, params)
    });
    let mut app = crate::app::App::with_hub(desk.fixture.hub.clone(), desk.fixture.stop.clone());
    let theirs = app.create("✓ demo / Two", None).unwrap().thread.unwrap();
    let inner = vendetta_protocol::sandbox_key("demo", &key("conversation", &["claude", "s"]));
    desk.hub().lock().set_chats(vec![BoundChat {
        topic: theirs.clone(),
        conversation_key: vendetta_protocol::peer_key("ana", &inner.unwrap()).unwrap(),
        ..Default::default()
    }]);
    desk.joined("no shared log", |snapshot| {
        let mut topics = snapshot["topics"].as_array().unwrap().iter();
        let topic = topics.find(|topic| topic["id"] == *theirs);
        topic?["shared_log"].is_object().then_some(())
    });
    let mut older = pair(&desk.fixture).0;
    ask(&mut older, "computers", json!({}));
    let mut socket = pair(&desk.fixture).0;
    ask(&mut socket, "computers", json!({"people": true}));

    let began = std::time::Instant::now();
    let read = json!({"topic": theirs, "n": 1, "log_chat": "c"});
    write(&mut socket, json!({"type": "read", "reads": [read]}));
    let send = |socket: &mut Client, id: &str, reply_to: Option<&str>| {
        let mut send = json!({"type": "send", "client_id": id, "topic": theirs, "text": "Why?"});
        if let Some(reply_to) = reply_to {
            send["reply_to"] = json!(reply_to);
        }
        write(socket, send);
    };
    send(&mut socket, "next", None);
    next_of(&mut socket, "message");
    let asked = desk.worker.called("chat_log_page");
    assert!(asked.iter().all(|asked| asked["worker"] != "person:ana"));
    // Only one that quotes a row of theirs waits, and not for long.
    send(&mut socket, "quoting", Some("c.2"));
    assert_eq!(next_of(&mut socket, "send_failed")["client_id"], "quoting");
    assert!(began.elapsed() < super::super::CALL_TIMEOUT);

    // Of what is new, the older one hears of its own computer's alone.
    ask(&mut older, "computers", json!({}));
    desk.worker
        .event(json!({"kind": "chat_log", "worker": "person:ana"}));
    while next_of(&mut socket, "log")["worker"] != "person:ana" {}
    desk.tell();
    loop {
        let told = next_of(&mut older, "log");
        assert_ne!(told["worker"], "person:ana");
        if told.get("worker").is_none_or(Value::is_null) {
            break;
        }
    }
    drop(hold);
}
