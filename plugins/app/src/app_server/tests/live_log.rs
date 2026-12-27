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
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control.sock");
        let rows = Arc::new(Mutex::new(rows));
        let works = Arc::new(AtomicBool::new(true));
        let (held, working) = (rows.clone(), works.clone());
        let worker = Worker::serve(path.clone(), move |method, params| {
            let works = working.load(Ordering::Relaxed);
            Reply::Ok(answer(&held.lock().unwrap(), works, method, params))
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
        let mut state = self.hub().lock();
        let id = state.next_id().to_string();
        let (topic, kind) = (Some(self.topic.clone()), wire::Kind::Text);
        let from = wire::Sender::Agent;
        let mut message = wire::Message::new(id.clone(), topic, from, 1, kind, text.into());
        message.format = wire::TextFormat::Markdown;
        message.anchor = Some(vendetta_protocol::reference::reply_anchor(text));
        (message.sources, message.said) = (vec![source.into()], vec![said_ms]);
        state.push_message(message);
        drop(state);
        self.hub().changed.notify_all();
        id
    }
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
}
