//! The host's groups in a person's own app: from a stand-in of their worker, which passes on what
//! the host says, to their device.

use super::plugin::{Reply, Worker, wait_for};
use super::*;

const GROUP: &str = "00000000000000a1";
const LOG: &str = "group:00000000000000a1";
const CHAT: &str = "00000000000000a1-3";
/// The numbers here are not of a row a person is shown.
const HIDDEN: [i64; 2] = [6, 9];

struct Host {
    group: Option<Value>,
    rows: Vec<Value>,
    /// Refuses every call with this.
    refuses: Option<&'static str>,
    /// The same for the next `person_group_send` alone.
    once: Option<&'static str>,
    /// Another group comes first that can't be read.
    broken: bool,
}

const BROKEN: &str = "00000000000000b2";

struct Desk {
    fixture: Fixture,
    worker: Arc<Worker>,
    control: std::path::PathBuf,
    host: Arc<Mutex<Host>>,
}

/// Ana's group with the agent Api and with Bo. She may read it from row 5 on.
fn group() -> Value {
    json!({"id": GROUP, "title": "Trip", "you": 3,
        "members": [{"no": 1, "name": "Api", "state": "waits_for_owner"}],
        "people": [{"no": 3, "name": "Ana"}, {"no": 4, "name": "Bo"}],
        "asks": [{"row": 5, "member": 1, "state": "given"}], "first": 5})
}

fn rows() -> Vec<Value> {
    vec![
        json!({"n": 5, "at_ms": 5_000, "kind": "message", "from": 3, "name": "Ana",
            "text": "@Api look", "client_id": "hers", "re_earlier": true}),
        json!({"n": 7, "at_ms": 7_000, "kind": "reply", "from": 1, "name": "Api",
            "text": "Looked", "to_you": true, "re": 5, "linked": 2}),
        json!({"n": 8, "at_ms": 8_000, "kind": "message", "from": 0, "text": "Here",
            "files": [{"media_type": "image/png", "size": 4, "picture": true},
                {"media_type": "text/plain", "size": 9}]}),
    ]
}

fn last(host: &Host) -> i64 {
    let newest = host.rows.last().map_or(4, |row| row["n"].as_i64().unwrap());
    newest + i64::from(HIDDEN.contains(&(newest + 1)))
}

fn answer(host: &mut Host, method: &str, params: &Value) -> Reply {
    let once = (host.once.take_if(|_| method == "person_group_send")).or(host.refuses);
    if let Some(refusal) = once.filter(|_| method.starts_with("person_")) {
        return Reply::Err(refusal.to_owned());
    }
    if params["group"] == BROKEN {
        return Reply::Err("group_failed: It can't be read".into());
    }
    let last = last(host);
    Reply::Ok(match method {
        "chat_log" => json!({"computers": []}),
        "person_groups" => {
            let group = host.group.clone().map(|mut group| {
                group["last"] = json!(last);
                group
            });
            let broken = host.broken.then(|| {
                let mut group = group.clone().unwrap();
                group["id"] = json!(BROKEN);
                group
            });
            json!({"groups": broken.into_iter().chain(group).collect::<Vec<_>>()})
        }
        "person_group_read" => {
            let limit = params["limit"].as_i64().unwrap_or(100);
            let (from, to) = match params["after"].as_i64() {
                Some(after) => (after + 1, last.min(after + limit)),
                None => {
                    let before = params["before"].as_i64().unwrap_or(last + 1);
                    assert!(before > 5, "asked for what is not for her");
                    ((before - limit).max(5), before - 1)
                }
            };
            let is_in = |row: &&Value| (from..=to).contains(&row["n"].as_i64().unwrap());
            let more = match params["after"].is_i64() {
                true => to < last,
                false => from > 5,
            };
            json!({"rows": host.rows.iter().filter(is_in).collect::<Vec<_>>(),
                "first": from, "last": to, "more": more})
        }
        "person_group_file" => json!({"media_type": "image/png", "size": 4, "data": "cGljdA=="}),
        "person_group_send" => json!({"n": 9}),
        _ if method.starts_with("group_") => return Reply::Err("owner_only: no".into()),
        _ => json!({}),
    })
}

impl Desk {
    fn new() -> Self {
        Self::which(None)
    }

    /// Its host `refuses` from the start.
    fn which(refuses: Option<&'static str>) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control.sock");
        let host = Arc::new(Mutex::new(Host {
            group: Some(group()),
            rows: rows(),
            refuses,
            once: None,
            broken: false,
        }));
        let held = host.clone();
        let worker = Worker::serve(path.clone(), move |method, params| {
            answer(&mut held.lock().unwrap(), method, params)
        });
        let fixture = fixture_in(Some(path.to_str().unwrap()), |options| Options {
            watch_worker: true,
            person: true,
            ..options
        });
        // The worker's socket goes with the test.
        std::mem::forget(directory);
        Self {
            fixture,
            worker,
            control: path,
            host,
        }
    }

    fn change(&self, how: impl FnOnce(&mut Host)) {
        how(&mut self.host.lock().unwrap());
        self.worker.emit("groups");
    }

    /// What a device joining now gets, once `of` finds in it what it looks for.
    fn joined<T>(&self, what: &str, of: impl Fn(&Value) -> Option<T>) -> T {
        wait_for(what, || {
            let text = (self.fixture.hub.lock()).snapshot_text("d", Default::default());
            of(&serde_json::from_str(&text).unwrap())
        })
    }

    fn chat(&self, what: &str, is_it: impl Fn(&Value) -> bool) -> Value {
        self.joined(what, |snapshot| {
            let topics = snapshot["topics"].as_array()?;
            let chat = topics.iter().find(|it| it["group_chat"].is_object())?;
            is_it(chat).then(|| chat.clone())
        })
    }

    fn line(&self, what: &str, is_it: impl Fn(&Value) -> bool) -> Value {
        self.joined(what, |snapshot| {
            let line = snapshot["lines"].as_array()?.first()?.clone();
            is_it(&line).then_some(line)
        })
    }

    fn opened(&self) -> (String, Client) {
        let chat = self.chat("no log", |chat| chat["log"].is_object());
        let id = chat["id"].as_str().unwrap().to_owned();
        (id, pair(&self.fixture).0)
    }

    fn sent(&self) -> Vec<Value> {
        self.worker.called("person_group_send")
    }
}

/// Asks for one thing and gives its result.
fn ask(socket: &mut Client, kind: &str, action: &str, args: Value) -> Value {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let id = format!("r{}", NEXT.fetch_add(1, Ordering::Relaxed));
    write(
        socket,
        json!({"type": kind, "request": id, "action": action, "args": args}),
    );
    loop {
        let result = next(socket);
        if result["request"] == id || result["id"] == id {
            return result;
        }
    }
}

#[test]
fn a_persons_app_shows_what_the_host_tells_them_and_no_more() {
    let desk = Desk::new();
    let (topic, mut socket) = desk.opened();
    let chat = desk.chat("away", |chat| chat["group_chat"]["away"].is_null());
    assert_eq!(
        chat["group_chat"],
        json!({"you": 3,
            "members": [{"no": 1, "name": "Api", "busy": true, "waits_for": "owner"}],
            "people": [{"no": 3, "name": "Ana"}, {"no": 4, "name": "Bo"}],
            "asks": [{"row": 5, "from": 3, "member": 1, "state": "given"}]})
    );
    assert_eq!(
        (&chat["title"], &chat["state"]),
        (&json!("Trip"), &json!("running"))
    );
    assert_eq!(chat["log"], json!({"worker": LOG, "chat": CHAT}));
    let line = desk.line("no line", |_| true);
    assert_eq!(line["preview"], "The owner: Here");
    assert_eq!((&line["newest_n"], &line["unread"]), (&json!(8), &json!(0)));

    let logs = ask(&mut socket, "log", "computers", json!({}));
    let at = json!({"epoch": CHAT, "rev": 9, "seen": 9});
    assert_eq!(
        logs["value"]["computers"],
        json!([{"worker": LOG, "at": at, "earlier": 0}])
    );
    let page = json!({"worker": LOG, "chat": CHAT, "limit": 50});
    let page = ask(&mut socket, "log", "page", page);
    let message = |n: u64, more: Value| {
        let mut message = json!({"id": format!("{CHAT}.{n}"), "topic": CHAT, "ts": n * 1_000,
            "history": true, "kind": "text"});
        for (name, value) in more.as_object().unwrap() {
            message[name] = value.clone();
        }
        message
    };
    let said: Vec<&Value> = (page["value"]["rows"].as_array().unwrap().iter())
        .map(|row| &row["message"])
        .collect();
    let origin = json!({"kind": "person", "name": "The owner"});
    let expected = [
        message(
            5,
            json!({"from": "owner", "format": "plain", "text": "@Api look", "client_id": "hers",
            "in_group": {"n": 5, "by": 3, "name": "Ana", "re_earlier": true}}),
        ),
        message(
            7,
            json!({"from": "agent", "text": "Looked", "format": "markdown",
            "reply_to": format!("{CHAT}.5"),
            "in_group": {"n": 7, "by": 1, "to": [3], "name": "Api", "linked": 2}}),
        ),
        message(
            8,
            json!({"from": "owner", "format": "markdown", "text": "Here", "origin": origin,
            "in_group": {"n": 8, "by": 0,
                "withheld": [{"mime": "text/plain", "size": 9}]}}),
        ),
    ];
    for (said, expected) in said.iter().zip(&expected) {
        let mut said = (*said).clone();
        // How it is told from others, as any message is.
        for name in ["anchor", "same"] {
            said.as_object_mut().unwrap().remove(name);
        }
        assert_eq!(said, *expected);
    }
    let files = &page["value"]["rows"][2]["files"];
    assert_eq!(
        files,
        &json!([{"hash": "8-0", "size": 4, "mime": "image/png"}])
    );
    let file = json!({"worker": LOG, "chat": CHAT, "hash": "8-0"});
    let file = ask(&mut socket, "log", "file", file);
    assert_eq!(file["value"]["data"], "cGljdA==");
    assert_eq!(
        desk.worker.called("person_group_file"),
        [json!({"group": GROUP, "n": 8, "file": 0, "offset": 0})]
    );

    // Neither makes she any group, nor changes who is in one.
    let features = desk
        .fixture
        .hub
        .lock()
        .snapshot_text("d", Default::default());
    assert!(!features.contains(r#""groups":true"#));
    for action in [
        "delete",
        "rename",
        "group_add",
        "group_add_person",
        "group_remove",
    ] {
        let args = json!({"topic": topic, "no": 1, "name": "x", "person": "bo"});
        let refused = ask(&mut socket, "agents", action, args);
        assert_eq!(
            refused["message"], "Only the host can do that in a group",
            "{action}"
        );
    }
    assert!(desk.worker.called("group_list").is_empty());
}

#[test]
fn what_comes_to_a_person_is_read_on_told_and_unread() {
    let desk = Desk::new();
    let (topic, mut socket) = desk.opened();
    let (push, pushed) = std::sync::mpsc::sync_channel(8);
    desk.fixture.hub.lock().push = vec![push];
    desk.line("not read", |line| line["newest_n"] == 8);
    let at = json!({"epoch": CHAT, "rev": 9, "seen": 9});
    let changes = |socket: &mut Client, open: Value| {
        let args = json!({"worker": LOG, "at": at, "open": open});
        ask(socket, "log", "changes", args)["value"].clone()
    };
    assert_eq!(changes(&mut socket, json!([CHAT]))["rows"], Value::Null);

    desk.change(|host| {
        let more = [
            json!({"n": 10, "at_ms": 10_000, "kind": "message", "from": 4, "name": "Bo",
                "text": "Hi"}),
            json!({"n": 11, "at_ms": 11_000, "kind": "message", "from": 3, "name": "Ana",
                "text": "Hers", "client_id": "b"}),
            json!({"n": 12, "at_ms": 12_000, "kind": "joined", "from": 5, "name": "Cy"}),
            json!({"n": 13, "at_ms": 13_000, "kind": "reply", "from": 1, "name": "Api",
                "text": "Secret words", "to_you": true}),
        ];
        host.rows.extend(more);
    });
    let line = desk.line("not counted", |line| line["unread"] == 2);
    assert_eq!(line["preview"], "Api: Secret words");
    let news = |socket: &mut Client| loop {
        if next_of(socket, "log")["worker"] == LOG {
            break;
        }
    };
    news(&mut socket);
    let new = changes(&mut socket, json!([CHAT]));
    let numbers: Vec<_> = (new["rows"].as_array().unwrap().iter())
        .map(|row| row["n"].as_u64().unwrap())
        .collect();
    assert_eq!(numbers, [10, 11, 12, 13]);
    assert_eq!(new["rows"][2]["line"], "Cy joined");
    assert_eq!(new["at"]["rev"], 13);
    assert_eq!(new["chats"][0]["n"], 13);
    // Closed, its rows wait for who opens it.
    let new = changes(&mut socket, json!([]));
    assert_eq!(
        (&new["rows"], &new["at"]["rev"]),
        (&Value::Null, &json!(13))
    );

    let notice = wait_for("no alert", || pushed.try_recv().ok());
    assert_eq!(
        (&*notice.title, &*notice.body),
        ("Trip", "Api replied to you.")
    );
    assert!(pushed.try_recv().is_err(), "one for all that came");
    let read = json!({"type": "read", "topic": topic, "n": 10, "log_chat": CHAT});
    write(&mut socket, read);
    desk.line("still unread", |line| line["unread"] == 1);
}

#[test]
fn a_persons_message_goes_once_and_waits_while_the_host_is_away() {
    unsafe { std::env::set_var("VENDETTA_TEST_GROUP_TOO_FAST_MS", "50") };
    let desk = Desk::new();
    let (topic, mut socket) = desk.opened();
    desk.chat("away", |chat| chat["group_chat"]["away"].is_null());
    let data = STANDARD.encode(b"plan");
    let mut send = json!({"type": "send", "client_id": "one", "topic": topic, "text": "And?",
        "reply_to": format!("{CHAT}.7"), "attachments": [
            {"kind": "document", "mime": "text/plain", "file_name": "plan.txt", "data": data}]});
    write(&mut socket, send.clone());
    next_of(&mut socket, "sent");
    write(&mut socket, send.clone());
    next_of(&mut socket, "sent");
    let one = json!({"group": GROUP, "client_id": "one", "text": "And?", "re": 7,
        "files": [{"extension": "txt", "data": data}]});
    assert_eq!(desk.sent(), [one]);

    let big = STANDARD.encode(vec![b'a'; 8 * 1024 * 1024 + 1]);
    send["client_id"] = json!("big");
    send["attachments"][0]["data"] = json!(big);
    write(&mut socket, send);
    let failed = next_of(&mut socket, "send_failed");
    assert_eq!(failed["reason"], Value::Null);
    assert_eq!(
        failed["message"],
        "The files of a message are 8 MiB together at most"
    );

    let hi = |id: &str| json!({"type": "send", "client_id": id, "topic": topic, "text": "Hi"});
    let away = "group_away: The group can't be reached now. Try again later";
    desk.change(|host| host.refuses = Some(away));
    desk.chat("not away", |chat| chat["group_chat"]["away"] == true);
    write(&mut socket, hi("two"));
    assert_eq!(next_of(&mut socket, "send_failed")["reason"], "starting");
    let logs = ask(&mut socket, "log", "computers", json!({}));
    let log = &logs["value"]["computers"][0];
    assert_eq!((&log["failed"], &log["at"]), (&json!(true), &Value::Null));

    // The link says it is back, and what is written too fast goes after a rest.
    desk.change(|host| {
        host.refuses = None;
        host.once = Some("group_too_fast: You can write 10 messages a minute. Try again shortly");
    });
    desk.chat("still away", |chat| chat["group_chat"]["away"].is_null());
    write(&mut socket, hi("two"));
    assert_eq!(next_of(&mut socket, "send_failed")["reason"], "starting");
    wait_for("not taken", || {
        write(&mut socket, hi("two"));
        loop {
            match next(&mut socket)["type"].as_str() {
                Some("sent") => return Some(()),
                Some("send_failed") => return None,
                _ => {}
            }
        }
    });
    assert_eq!(desk.sent().last().unwrap()["client_id"], "two");
}

#[test]
fn a_host_that_is_away_is_asked_ever_less() {
    let desk = Desk::new();
    desk.opened();
    unsafe { std::env::set_var("VENDETTA_TEST_GROUPS_AGAIN_MS", "20") };
    let away = "group_away: The group can't be reached now. Try again later";
    let lists = || desk.worker.called("person_groups").len();
    desk.change(|host| host.refuses = Some(away));
    desk.chat("not away", |chat| chat["group_chat"]["away"] == true);
    let before = lists();
    wait_for("not asked again", || (lists() >= before + 5).then_some(()));
    // The sixth rest is 640 ms: news ends it.
    let since = std::time::Instant::now();
    desk.change(|host| host.refuses = None);
    desk.chat("still away", |chat| chat["group_chat"]["away"].is_null());
    assert!(since.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_person_stops_asks_again_and_leaves() {
    let desk = Desk::new();
    let (topic, mut socket) = desk.opened();
    let of = |more: Value| {
        let mut args = json!({"topic": topic});
        args.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        args
    };
    for (action, args, method, asked) in [
        (
            "interrupt",
            json!({}),
            "person_group_stop",
            json!({"group": GROUP}),
        ),
        (
            "interrupt",
            json!({"no": 1}),
            "person_group_stop",
            json!({"group": GROUP, "no": 1}),
        ),
        (
            "group_cancel_ask",
            json!({"row": 5, "no": 1}),
            "person_group_stop",
            json!({"group": GROUP, "no": 1, "row": 5}),
        ),
        (
            "group_ask_again",
            json!({"row": 5, "no": 1}),
            "person_group_send",
            json!({"group": GROUP, "again": {"row": 5, "no": 1}}),
        ),
        (
            "group_leave",
            json!({}),
            "person_group_leave",
            json!({"group": GROUP}),
        ),
    ] {
        let result = ask(&mut socket, "agents", action, of(args));
        assert_eq!(result["ok"], true, "{action}: {result}");
        assert_eq!(desk.worker.called(method).pop().unwrap(), asked, "{action}");
    }
    let none = |snapshot: &Value| snapshot["topics"].as_array().unwrap().is_empty();
    desk.joined("still there", |snapshot| none(snapshot).then_some(()));

    // Added again they are another there, and it is another chat.
    desk.change(|host| {
        let mut group = group();
        group["you"] = json!(6);
        host.group = Some(group);
    });
    let log = json!({"worker": LOG, "chat": "00000000000000a1-6"});
    desk.chat("not back", |chat| chat["log"] == log);
    // Taken out by the owner, and with the switch off.
    desk.change(|host| host.group = None);
    desk.joined("still in", |snapshot| none(snapshot).then_some(()));
    desk.change(|host| host.group = Some(group()));
    desk.chat("not in", |_| true);
    desk.change(|host| host.refuses = Some("group_off: Group chats are switched off"));
    desk.joined("still shown", |snapshot| none(snapshot).then_some(()));
}

/// Their worker is joined to a coordinator of their own, which has no host to ask.
#[test]
fn a_person_whose_worker_reaches_no_host_sees_nothing_of_groups() {
    let desk = Desk::which(Some("owner_only: Only the owner's own apps may ask that"));
    let asked = || desk.worker.called("person_groups").len();
    wait_for("not asked", || (asked() > 0).then_some(()));
    let away = || desk.fixture.hub.lock().groups_away();
    wait_for("told as away", || (!away()).then_some(()));
    let mut socket = pair(&desk.fixture).0;
    let shown = desk
        .fixture
        .hub
        .lock()
        .snapshot_text("d", Default::default());
    assert!(!shown.contains("group_chat"), "{shown}");
    let logs = ask(&mut socket, "log", "computers", json!({}));
    assert_eq!(logs["value"]["computers"], json!([]));
    assert_eq!(asked(), 1, "it is no host that is away");
}

#[test]
fn a_persons_restarted_app_sends_once_it_heard_of_the_group() {
    let desk = Desk::new();
    let (topic, _) = desk.opened();
    let control = desk.control.to_str().unwrap();
    let hi = |id: &str| json!({"type": "send", "client_id": id, "topic": topic, "text": "Hi"});

    // Its first run hears of nobody, as before the host's first answer.
    let person = |options| Options {
        person: true,
        ..options
    };
    let fixture = restarted_in(desk.fixture, Some(control), person);
    let mut socket = pair(&fixture).0;
    write(&mut socket, hi("a"));
    assert_eq!(next_of(&mut socket, "send_failed")["reason"], "starting");
    assert!(desk.worker.called("person_group_send").is_empty());

    let fixture = restarted_in(fixture, Some(control), |options| Options {
        watch_worker: true,
        person: true,
        ..options
    });
    let mut socket = pair(&fixture).0;
    wait_for("still away", || {
        (!fixture.hub.lock().groups_away()).then_some(())
    });
    for _ in 0..2 {
        write(&mut socket, hi("a"));
        next_of(&mut socket, "sent");
    }
    let sent = desk.worker.called("person_group_send");
    assert_eq!(
        sent,
        [json!({"group": GROUP, "client_id": "a", "text": "Hi"})]
    );
}

#[test]
fn a_device_here_before_the_first_list_hears_that_there_is_one() {
    let desk = Desk::which(Some("group_away: The group can't be reached now"));
    let mut socket = pair(&desk.fixture).0;
    ask(&mut socket, "log", "computers", json!({}));
    // She was taken out while her app was down: nothing here ever had the group.
    desk.change(|host| (host.refuses, host.group) = (None, None));
    let told = next_of(&mut socket, "log");
    assert!(told["worker"].is_null(), "{told}");
    let logs = ask(&mut socket, "log", "computers", json!({}));
    assert_eq!(logs["value"]["computers"], json!([]));
}

#[test]
fn a_group_that_cannot_be_read_holds_up_none_after_it() {
    let desk = Desk::new();
    desk.opened();
    desk.change(|host| {
        host.broken = true;
        host.rows.push(
            json!({"n": 10, "at_ms": 10_000, "kind": "message", "from": 4, "name": "Bo",
                "text": "Later"}),
        );
    });
    desk.line("not read on", |line| line["preview"] == "Bo: Later");
}

#[test]
fn a_reply_in_a_group_waits_for_its_row_as_long_as_any_call() {
    use super::super::live_log::quoted_within;
    use crate::app::LogOf;
    assert_eq!(quoted_within(LogOf::Host), super::super::CALL_TIMEOUT);
    // The device's other words wait for this one.
    assert!(quoted_within(LogOf::Person) < super::super::CALL_TIMEOUT);
}
