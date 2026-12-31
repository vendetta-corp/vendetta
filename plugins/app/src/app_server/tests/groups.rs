//! Group chats, from a stand-in worker's keeper and log to a device.

use super::plugin::{Reply, Worker, key, wait_for};
use super::*;
use crate::app::{App, BoundChat};

const GROUP: &str = "00000000000000a1";

/// What the stand-in keeps: how it answers for its groups, and one group's rows, oldest first.
struct Kept {
    groups: Vec<Value>,
    /// Whether the coordinator's are missing among them.
    partial: bool,
    rows: Vec<Value>,
    /// Refuses every call for a group with this, or cuts it for an empty one.
    refuses: Option<String>,
    /// The same for the next call of this method alone.
    once: Option<(&'static str, String)>,
    /// How many calls go well before `once`.
    first: usize,
    /// Whose log has the groups, and whether it can't be read now.
    log: (&'static str, bool),
}

type Keeper = Arc<Mutex<Kept>>;

struct Desk {
    fixture: Fixture,
    worker: Arc<Worker>,
    keeper: Keeper,
    /// While it is held no list arrives, as it was when it was asked for.
    lists: Arc<Mutex<()>>,
    control: std::path::PathBuf,
    /// The chat of the agent who can join.
    agent: String,
}

fn agent_key() -> String {
    key("conversation", &["claude", "s"])
}

fn member(no: u32, name: &str, busy: bool) -> Value {
    let agent = if no == 1 {
        agent_key()
    } else {
        key("conversation", &["codex", name])
    };
    json!({"no": no, "name": name, "agent": agent, "harness": "claude", "left": false,
        "busy": busy})
}

fn group(title: &str) -> Value {
    json!({"id": GROUP, "title": title, "created_ms": 1,
        "members": [member(1, "Ada", true), member(2, "Bo", false)],
        "asks": [{"row": 1, "from": 0, "member": 2, "state": "held", "again": true}]})
}

fn row(n: i64, kind: &str, text: &str, data: Value) -> Value {
    json!({"chat": "g", "key": n + 100, "n": n, "rev": n, "kind": kind, "at_ms": n * 1_000,
        "text": text, "source": format!("s{n}"), "data": data})
}

fn from(no: u32, to: &[u32]) -> Value {
    json!({"from": no, "to": to})
}

fn answer(kept: &mut Kept, method: &str, params: &Value) -> Reply {
    let is_next = kept.once.as_ref().is_some_and(|(of, _)| *of == method);
    let once = match is_next && kept.first > 0 {
        true => {
            kept.first -= 1;
            None
        }
        false => kept.once.take_if(|_| is_next),
    };
    let refusal = once.map(|(_, refusal)| refusal);
    let all = kept
        .refuses
        .clone()
        .filter(|_| method.starts_with("group_"));
    if let Some(refusal) = refusal.or(all) {
        return match refusal.as_str() {
            "" => Reply::Cut,
            _ => Reply::Err(refusal),
        };
    }
    let rev = kept
        .rows
        .last()
        .map_or(0, |row| row["rev"].as_i64().unwrap());
    let at = json!({"epoch": "e", "rev": rev, "seen": rev, "before": []});
    let said = |row: &&Value| ["message", "reply"].contains(&row["kind"].as_str().unwrap());
    let chats: Vec<Value> = (kept.rows.last().iter())
        .map(|last| {
            json!({"id": "g", "harness": "group", "created_ms": 1, "n": last["n"],
                "conversation": vendetta_protocol::logged_key("group", GROUP),
                "at_ms": last["at_ms"], "read_n": 0, "said": kept.rows.iter().rfind(said)})
        })
        .collect();
    Reply::Ok(match method {
        "chat_log" => {
            let (worker, failed) = kept.log;
            let mut computers = vec![json!({"worker": worker, "at": at, "failed": failed})];
            if failed {
                computers[0]["at"] = Value::Null;
            }
            if !worker.is_empty() {
                let at = json!({"epoch": "own", "rev": 0, "seen": 0, "before": []});
                computers.push(json!({"worker": "", "at": at, "failed": false}));
            }
            json!({"computers": computers})
        }
        "chat_log_chats" if params["worker"].as_str().unwrap_or_default() != kept.log.0 => {
            json!({"chats": [], "more": false})
        }
        "chat_log_changes" if params["worker"].as_str().unwrap_or_default() != kept.log.0 => {
            json!({"rows": [], "chats": [], "gone": [], "at": params["after"], "more": false})
        }
        "chat_log_chats" => json!({"chats": chats, "more": false}),
        "chat_log_changes" => {
            json!({"rows": [], "chats": chats, "gone": [], "at": at, "more": false})
        }
        "chat_log_page" => {
            let before = params["before"].as_i64().unwrap_or(i64::MAX);
            let rows = kept
                .rows
                .iter()
                .filter(|row| row["n"].as_i64() < Some(before));
            let limit = params["limit"].as_u64().unwrap_or(50) as usize;
            let rows: Vec<_> = rows.collect();
            let rows = &rows[rows.len().saturating_sub(limit)..];
            json!({"rows": rows, "more": false, "at": at})
        }
        "chat_log_row" => {
            json!({"row": kept.rows.iter().find(|row| row["key"] == params["key"])})
        }
        "group_list" if kept.partial => json!({"groups": kept.groups, "partial": true}),
        "group_list" => json!({"groups": kept.groups}),
        "group_create" => {
            let mut made = group(params["title"].as_str().unwrap());
            made["id"] = params["group"].clone();
            kept.groups.push(made.clone());
            made
        }
        "group_delete" => {
            kept.groups.retain(|group| group["id"] != params["group"]);
            json!({})
        }
        "group_attach" => {
            let file = &params["file"];
            let piece = STANDARD.decode(file["data"].as_str().unwrap()).unwrap();
            let whole = file["offset"].as_u64().unwrap() + piece.len() as u64 == file["size"];
            let path = format!("/staged/{}", file["extension"].as_str().unwrap());
            json!({"id": "", "upload": "u", "path": whole.then_some(path)})
        }
        "group_mute" => {
            let mut groups = kept.groups.iter_mut();
            let group = groups.find(|group| group["id"] == params["group"]);
            let group = group.unwrap();
            group["muted"] = params["muted"].clone();
            group.clone()
        }
        "group_send" => json!({"n": 9}),
        _ if method.starts_with("group_") => group("Any"),
        _ => json!({}),
    })
}

impl Desk {
    fn new(groups: Vec<Value>, rows: Vec<Value>) -> Self {
        unsafe {
            std::env::set_var("VENDETTA_TEST_GROUPS_AGAIN_MS", "100");
            std::env::set_var("VENDETTA_TEST_GROUP_REST_MS", "300");
            std::env::set_var("VENDETTA_TEST_LIVE_LOG_AGAIN_MS", "200");
        }
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control.sock");
        let keeper = Arc::new(Mutex::new(Kept {
            groups,
            partial: false,
            rows,
            refuses: None,
            once: None,
            first: 0,
            log: ("", false),
        }));
        let lists = Arc::new(Mutex::new(()));
        let (held, waits) = (keeper.clone(), lists.clone());
        let worker = Worker::serve(path.clone(), move |method, params| {
            let reply = answer(&mut held.lock().unwrap(), method, params);
            if method == "group_list" {
                drop(waits.lock().unwrap());
            }
            reply
        });
        let fixture = fixture_in(Some(path.to_str().unwrap()), |options| Options {
            watch_worker: true,
            ..options
        });
        // The worker's socket goes with the test.
        std::mem::forget(directory);
        let mut app = App::with_hub(fixture.hub.clone(), fixture.stop.clone());
        let agent = app.create("✓ shop / One", None).unwrap().thread.unwrap();
        std::fs::write(
            fixture.directory.join("messaging-app-native-owner.json"),
            json!({"topics": [{"conversation_key": agent_key(),
                "destination": {"channel": "app", "thread": agent}}]})
            .to_string(),
        )
        .unwrap();
        fixture.hub.lock().set_chats(vec![BoundChat {
            topic: agent.clone(),
            conversation_key: agent_key(),
            ..Default::default()
        }]);
        Self {
            fixture,
            worker,
            keeper,
            lists,
            control: path,
            agent,
        }
    }

    /// The keeper changes, and says so.
    fn change(&self, how: impl FnOnce(&mut Kept)) {
        how(&mut self.keeper.lock().unwrap());
        self.worker.emit("groups");
        let worker = self.keeper.lock().unwrap().log.0;
        self.worker
            .event(json!({"kind": "chat_log", "worker": worker}));
    }

    /// What a device joining now gets, once `of` finds in it what it looks for.
    fn joined<T>(&self, what: &str, of: impl Fn(&Value) -> Option<T>) -> T {
        wait_for(what, || {
            let text = (self.fixture.hub.lock()).snapshot_text("d", Default::default());
            of(&serde_json::from_str(&text).unwrap())
        })
    }

    /// The group's chat, once `is_it`.
    fn chat(&self, what: &str, is_it: impl Fn(&Value) -> bool) -> Value {
        self.joined(what, |snapshot| {
            let topics = snapshot["topics"].as_array()?;
            let chat = topics.iter().find(|it| it["group_chat"].is_object())?;
            is_it(chat).then(|| chat.clone())
        })
    }

    fn line(&self, topic: &str, is_it: impl Fn(&Value) -> bool) -> Value {
        self.joined("no such line", |snapshot| {
            let lines = snapshot["lines"].as_array()?;
            let line = lines.iter().find(|it| it["topic"] == topic)?;
            is_it(line).then(|| line.clone())
        })
    }

    /// The group's chat with its log known, and a device that has it.
    fn opened(&self) -> (String, Client) {
        let chat = self.chat("no log", |chat| chat["log"].is_object());
        (
            chat["id"].as_str().unwrap().to_owned(),
            pair(&self.fixture).0,
        )
    }

    /// The messages the keeper was asked to take, by their ids.
    fn taken(&self) -> Vec<String> {
        let sends = self.worker.called("group_send").into_iter();
        sends
            .map(|send| send["client_id"].as_str().unwrap().to_owned())
            .collect()
    }

    fn away(&self, away: bool) {
        let is = json!(away.then_some(true));
        self.chat("not so", |chat| chat["group_chat"]["away"] == is);
    }

    fn last(&self, method: &str) -> Value {
        self.worker.called(method).pop().unwrap()
    }
}

/// Does `action` and gives its result.
fn act(socket: &mut Client, action: &str, args: Value) -> Value {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let request = format!("r{}", NEXT.fetch_add(1, Ordering::Relaxed));
    write(
        socket,
        json!({"type": "agents", "request": request, "action": action, "args": args}),
    );
    loop {
        let result = next(socket);
        if result["request"] == request || result["id"] == request {
            return result;
        }
    }
}

fn rows() -> Vec<Value> {
    vec![
        row(1, "message", "@Ada look", from(0, &[1])),
        row(2, "reply", "Looked", json!({"from": 1, "to": [], "re": 1})),
    ]
}

#[test]
fn a_group_is_a_chat_with_who_is_in_it_and_how_each_ask_stands() {
    let desk = Desk::new(vec![group("Shop")], rows());
    let chat = desk.chat("no log", |chat| chat["log"].is_object());
    assert_eq!(
        (&chat["title"], &chat["state"]),
        (&json!("Shop"), &json!("running"))
    );
    let shown = &chat["group_chat"];
    assert_eq!(shown["members"][0]["topic"], desk.agent);
    assert_eq!(
        shown["members"][1]["topic"],
        Value::Null,
        "no chat of its own here"
    );
    assert_eq!(shown["asks"][0]["state"], "held");
    assert!(
        shown.to_string().find(&agent_key()).is_none(),
        "no key goes to a device"
    );
    let topic = chat["id"].as_str().unwrap();
    assert_eq!(desk.line(topic, |_| true)["preview"], "Ada: Looked");

    desk.change(|kept| kept.groups[0]["title"] = json!("Store"));
    desk.chat("not renamed", |chat| chat["title"] == "Store");
    desk.change(|kept| kept.groups.clear());
    desk.joined("still there", |snapshot| {
        let topics = snapshot["topics"].as_array().unwrap();
        (topics.len() == 1).then_some(())
    });
}

/// The log's list comes before the groups', and nothing of the log after them.
#[test]
fn a_group_listed_after_its_log_says_who_wrote_its_newest_message() {
    let desk = Desk::new(Vec::new(), rows());
    let known = || {
        desk.fixture
            .hub
            .lock()
            .logged_workers(crate::app::LogOf::Computer)
            .contains("")
    };
    wait_for("no log", || known().then_some(()));
    desk.keeper.lock().unwrap().groups = vec![group("Shop")];
    desk.worker.emit("groups");
    let (topic, _socket) = desk.opened();
    assert_eq!(desk.line(&topic, |_| true)["preview"], "Ada: Looked");
}

#[test]
fn switched_off_no_device_sees_a_group_or_makes_one() {
    let desk = Desk::new(vec![group("Shop")], rows());
    let (_, mut socket) = desk.opened();
    desk.change(|kept| kept.refuses = Some("group_off: Group chats are off".into()));
    desk.joined("still shown", |snapshot| {
        let none = !snapshot.to_string().contains("group_chat");
        (none && snapshot["features"]["groups"] != true).then_some(())
    });
    let made = act(
        &mut socket,
        "group_create",
        json!({"group": GROUP, "title": "New", "agents": [{"topic": desk.agent}]}),
    );
    assert!(made["message"].as_str().unwrap().contains("off"), "{made}");
    // Off hides it: on, it is back.
    desk.change(|kept| kept.refuses = None);
    desk.chat("not back", |chat| chat["title"] == "Shop");
}

#[test]
fn the_owner_makes_changes_and_deletes_a_group() {
    let desk = Desk::new(vec![group("Other")], Vec::new());
    desk.chat("no groups", |_| true);
    let mut socket = pair(&desk.fixture).0;
    let id = "00000000000000b2";
    let made = act(
        &mut socket,
        "group_create",
        json!({"group": id, "title": "Shop", "agents": [{"topic": desk.agent, "name": "Ada"}]}),
    );
    let topic = made["value"]["topic"].as_str().unwrap().to_owned();
    assert_eq!(
        desk.last("group_create")["agents"],
        json!([{"agent": agent_key(), "name": "Ada"}])
    );
    for (action, args, method, asked) in [
        (
            "rename",
            json!({"name": "Store"}),
            "group_rename",
            json!({"name": "Store"}),
        ),
        (
            "mute",
            json!({"muted": true}),
            "group_mute",
            json!({"muted": true}),
        ),
        (
            "group_rename_member",
            json!({"no": 1, "name": "Eve"}),
            "group_rename",
            json!({"no": 1, "name": "Eve"}),
        ),
        (
            "group_add",
            json!({"agent": desk.agent}),
            "group_add",
            json!({"agent": agent_key()}),
        ),
        (
            "group_add_person",
            json!({"person": "ana", "name": " ", "all": true}),
            "group_add_person",
            json!({"person": "ana", "all": true}),
        ),
        (
            "group_remove",
            json!({"no": 2}),
            "group_remove",
            json!({"no": 2}),
        ),
        ("interrupt", json!({}), "group_interrupt", json!({})),
        (
            "interrupt",
            json!({"no": 1}),
            "group_interrupt",
            json!({"no": 1}),
        ),
        (
            "group_ask_again",
            json!({"row": 1, "no": 2}),
            "group_ask_again",
            json!({"row": 1, "no": 2}),
        ),
        (
            "group_cancel_ask",
            json!({"row": 1, "no": 2}),
            "group_cancel_ask",
            json!({"row": 1, "no": 2}),
        ),
    ] {
        let mut args = args;
        args["topic"] = json!(topic);
        let result = act(&mut socket, action, args);
        assert!(result["ok"] == true, "{action}: {result}");
        let mut asked = asked;
        asked["group"] = json!(id);
        assert_eq!(desk.last(method), asked, "{action}");
    }
    let refused = act(&mut socket, "stop", json!({"topic": topic}));
    assert_eq!(refused["message"], "That doesn't work in a group");

    let refusal = format!(
        "group_no_member: {}: shared: Another person shares it",
        agent_key()
    );
    desk.keeper.lock().unwrap().refuses = Some(refusal);
    let refused = act(
        &mut socket,
        "group_add",
        json!({"topic": topic, "agent": desk.agent}),
    );
    assert_eq!(
        refused["message"],
        "shop / One can't join: another person shares it"
    );
    desk.keeper.lock().unwrap().refuses = None;

    act(&mut socket, "delete", json!({"topic": topic}));
    assert_eq!(desk.last("group_delete"), json!({"group": id}));
    assert!(desk.fixture.hub.lock().group_chat_of(&topic).is_none());
}

#[test]
fn what_the_owner_writes_goes_to_the_group_once() {
    let desk = Desk::new(vec![group("Shop")], rows());
    let (topic, mut socket) = desk.opened();
    let data = STANDARD.encode(b"plan");
    let send = json!({"type": "send", "client_id": "one", "topic": topic, "text": "@Bo and you?",
        "reply_to": "g.102", "attachments": [
            {"kind": "document", "mime": "text/plain", "file_name": "plan.txt", "data": data}]});
    write(&mut socket, send.clone());
    assert_eq!(next_of(&mut socket, "sent")["outcome"], "accepted");
    let sent = desk.last("group_send");
    assert_eq!(
        (&sent["client_id"], &sent["text"], &sent["re"]),
        (&json!("one"), &json!("@Bo and you?"), &json!(2))
    );
    assert_eq!(sent["files"], json!(["/staged/txt"]));
    let file = &desk.last("group_attach")["file"];
    assert_eq!(
        (&file["data"], &file["size"], &file["offset"]),
        (&json!(data), &json!(4), &json!(0))
    );
    // The same again, as after a dropped link.
    write(&mut socket, send);
    next_of(&mut socket, "sent");
    assert_eq!(desk.worker.called("group_send").len(), 1);
}

/// Row 48: nobody keeps the groups, so the device keeps what the owner wrote.
#[test]
fn with_its_keeper_away_a_group_stays_and_takes_nothing() {
    let desk = Desk::new(vec![group("Shop")], rows());
    let (topic, mut socket) = desk.opened();
    let send = |id: &str| json!({"type": "send", "client_id": id, "topic": topic, "text": "Hi"});
    desk.keeper.lock().unwrap().refuses = Some(String::new());
    write(&mut socket, send("one"));
    let failed = next_of(&mut socket, "send_failed");
    assert_eq!(
        (&failed["reason"], &failed["unsure"]),
        (&json!("starting"), &Value::Null)
    );
    desk.chat("not away", |chat| chat["group_chat"]["away"] == true);

    desk.keeper.lock().unwrap().refuses = None;
    desk.chat("still away", |chat| chat["group_chat"]["away"].is_null());
    write(&mut socket, send("one"));
    next_of(&mut socket, "sent");

    // What the group itself refuses is not sent again.
    desk.keeper.lock().unwrap().refuses = Some("group_files: Those files are too large".into());
    write(&mut socket, send("two"));
    let failed = next_of(&mut socket, "send_failed");
    assert_eq!(failed["reason"], Value::Null);
    assert_eq!(failed["message"], "Those files are too large");
}

fn hi(topic: &str, id: &str) -> Value {
    json!({"type": "send", "client_id": id, "topic": topic, "text": "Hi"})
}

/// The device keeps `id`, to send it again.
fn is_kept(socket: &mut Client, id: &str) {
    let failed = next_of(socket, "send_failed");
    let failed = (&failed["client_id"], &failed["reason"]);
    assert_eq!(failed, (&json!(id), &json!("starting")));
}

/// Sends both: the first is refused, and the second does not go before it. The groups can't be back
/// between the two, as no list arrives.
fn are_kept(desk: &Desk, socket: &mut Client, sends: [&Value; 2]) {
    let _held = desk.lists.lock().unwrap();
    for send in sends {
        write(socket, send.clone());
    }
    for send in sends {
        is_kept(socket, send["client_id"].as_str().unwrap());
    }
}

/// The worker restarts under the first and is back before the second.
#[test]
fn a_message_behind_one_that_got_no_answer_is_not_saved_before_it() {
    let desk = Desk::new(vec![group("Shop")], rows());
    let (topic, mut socket) = desk.opened();
    desk.keeper.lock().unwrap().once = Some(("group_send", String::new()));
    are_kept(&desk, &mut socket, [&hi(&topic, "a"), &hi(&topic, "b")]);
    assert_eq!(desk.taken(), ["a"], "only its first went");
    desk.away(false);
    for id in ["a", "b"] {
        write(&mut socket, hi(&topic, id));
        assert_eq!(next_of(&mut socket, "sent")["client_id"], id);
    }
    assert_eq!(desk.taken(), ["a", "a", "b"]);
}

/// The list was asked for before the send, and comes after it.
#[test]
fn a_list_from_before_a_send_found_nobody_does_not_say_the_groups_are_back() {
    let desk = Desk::new(vec![group("Shop")], rows());
    let (topic, mut socket) = desk.opened();
    desk.away(false);
    let held = desk.lists.lock().unwrap();
    let lists = || desk.worker.called("group_list").len();
    let before = lists();
    desk.worker.emit("groups");
    wait_for("no list", || (lists() > before).then_some(()));
    desk.keeper.lock().unwrap().once = Some(("group_send", String::new()));
    write(&mut socket, hi(&topic, "a"));
    is_kept(&mut socket, "a");
    desk.away(true);
    drop(held);
    desk.away(false);
    assert!(lists() > before + 1, "it was taken from the old list");
}

/// Its keeper is there and the log is not, for a moment.
#[test]
fn a_message_the_group_could_not_save_goes_again_before_the_next() {
    for trouble in ["group_unusable", "group_failed"] {
        let desk = Desk::new(vec![group("Shop")], rows());
        let (topic, mut socket) = desk.opened();
        desk.away(false);
        let refusal = format!("{trouble}: The group can't be used now");
        desk.keeper.lock().unwrap().once = Some(("group_send", refusal.clone()));
        are_kept(&desk, &mut socket, [&hi(&topic, "a"), &hi(&topic, "b")]);
        assert_eq!(desk.taken(), ["a"], "{trouble}");
        desk.away(false);
        // As the device does, after its rest.
        wait_for("not taken", || {
            write(&mut socket, hi(&topic, "a"));
            loop {
                match next(&mut socket)["type"].as_str() {
                    Some("sent") => return Some(()),
                    Some("send_failed") => return None,
                    _ => {}
                }
            }
        });
        write(&mut socket, hi(&topic, "b"));
        next_of(&mut socket, "sent");
        assert_eq!(desk.taken(), ["a", "a", "b"], "{trouble}");

        // One that never gets over it says so, and the message goes back to the owner.
        desk.change(|kept| kept.groups[0]["out_of_use"] = json!("damaged"));
        desk.chat("in use", |chat| {
            chat["group_chat"]["out_of_use"].is_string()
        });
        desk.keeper.lock().unwrap().once = Some(("group_send", refusal));
        write(&mut socket, hi(&topic, "c"));
        let failed = next_of(&mut socket, "send_failed");
        assert_eq!(failed["reason"], Value::Null, "{trouble}: {failed}");
    }
}

/// Has `id` sent until the group takes it, as the device does after each rest.
fn goes(socket: &mut Client, send: &Value) {
    wait_for("not taken", || {
        write(socket, send.clone());
        loop {
            let said = next(socket);
            match said["type"].as_str() {
                Some("sent") => return Some(()),
                Some("send_failed") => {
                    assert_eq!(said["reason"], "starting", "{said}");
                    return None;
                }
                _ => {}
            }
        }
    });
}

/// What a joined worker answers while its coordinator restarts, or is out of reach.
#[test]
fn a_message_waits_until_the_coordinator_answers_again() {
    for refusal in [
        "group_away: The coordinator keeps the group chats, and is out of reach",
        "group_failed: The coordinator is still starting. Try again",
        "coordinator_busy: every channel of the link is in use; try again",
    ] {
        let desk = Desk::new(vec![group("Shop")], rows());
        let (topic, mut socket) = desk.opened();
        desk.away(false);
        desk.keeper.lock().unwrap().once = Some(("group_send", refusal.into()));
        are_kept(&desk, &mut socket, [&hi(&topic, "a"), &hi(&topic, "b")]);
        assert_eq!(desk.taken(), ["a"], "{refusal}");
        goes(&mut socket, &hi(&topic, "a"));
        goes(&mut socket, &hi(&topic, "b"));
        assert_eq!(desk.taken(), ["a", "a", "b"], "{refusal}");

        // The list says the same for longer: the group stays, and takes nothing.
        desk.change(|kept| kept.refuses = Some(refusal.into()));
        desk.away(true);
        write(&mut socket, hi(&topic, "c"));
        is_kept(&mut socket, "c");
        desk.keeper.lock().unwrap().refuses = None;
        desk.away(false);
        goes(&mut socket, &hi(&topic, "c"));
    }
}

/// Neither gets better by waiting: the words go back to the owner, and the groups from the list.
#[test]
fn a_coordinator_without_groups_gives_the_message_back() {
    for (code, why) in [
        (
            "group_off",
            "Group chats are switched off on the coordinator",
        ),
        (
            "group_off",
            "The coordinator needs an update to keep group chats",
        ),
        ("provisioned_host", "This is a host another worker made"),
    ] {
        let desk = Desk::new(vec![group("Shop")], rows());
        let (topic, mut socket) = desk.opened();
        desk.away(false);
        let refusal = format!("{code}: {why}");
        desk.keeper.lock().unwrap().once = Some(("group_send", refusal.clone()));
        write(&mut socket, hi(&topic, "a"));
        let failed = next_of(&mut socket, "send_failed");
        let failed = (&failed["reason"], &failed["message"]);
        assert_eq!(failed, (&Value::Null, &json!(why)));
        desk.change(|kept| kept.refuses = Some(refusal));
        desk.joined("still shown", |snapshot| {
            (!snapshot.to_string().contains("group_chat")).then_some(())
        });
        // Its next link tells of the groups again.
        desk.change(|kept| kept.refuses = None);
        desk.chat("not back", |chat| chat["title"] == "Shop");
    }
}

/// Its computer still brings it to the coordinator.
#[test]
fn what_is_written_while_a_group_goes_to_the_coordinator_waits_and_goes_once() {
    let desk = Desk::new(vec![group("Shop")], rows());
    let (topic, mut socket) = desk.opened();
    desk.away(false);
    desk.change(|kept| kept.groups[0]["out_of_use"] = json!("joining"));
    desk.away(true);
    let shown = desk.chat("gone", |_| true);
    assert_eq!(shown["group_chat"]["out_of_use"], Value::Null, "{shown}");
    assert_eq!(shown["group_chat"]["rests"], Value::Null, "{shown}");
    let why = "It can't go to the coordinator: it needs an update.";
    desk.change(|kept| kept.groups[0]["rests"] = json!(why));
    let shown = desk.chat("not why", |chat| chat["group_chat"]["rests"] == why);
    assert_eq!(shown["group_chat"]["away"], true, "{shown}");
    write(&mut socket, hi(&topic, "a"));
    is_kept(&mut socket, "a");
    assert!(desk.taken().is_empty());
    desk.change(|kept| kept.groups = vec![group("Shop")]);
    desk.away(false);
    goes(&mut socket, &hi(&topic, "a"));
    assert_eq!(desk.taken(), ["a"]);
}

/// A group of this computer's rests here while the coordinator can't list its own.
#[test]
fn a_list_without_the_coordinators_groups_drops_none_of_them() {
    let coordinator = vendetta_protocol::rpc::chat_log::COORDINATOR;
    assert_eq!(coordinator, vendetta_app_wire::LOG_OF_GROUPS);
    let desk = Desk::new(vec![group("Shop")], rows());
    desk.change(|kept| kept.log = (coordinator, false));
    let log = json!({"worker": coordinator, "chat": "g"});
    let id = desk.chat("no log", |chat| chat["log"] == log)["id"].clone();
    let (topic, mut socket) = desk.opened();
    let titled = |title: &'static str, away: bool| {
        desk.joined("not so", |snapshot| {
            let mut topics = snapshot["topics"].as_array()?.iter();
            let chat = topics.find(|it| it["title"] == title)?;
            (chat["group_chat"]["away"] == json!(away.then_some(true))).then(|| chat.clone())
        })
    };
    titled("Shop", false);
    let mut own = group("Own");
    own["id"] = json!("00000000000000a2");
    own["out_of_use"] = json!("joining");
    let muted = || {
        let mut shop = group("Shop");
        shop["muted"] = json!(true);
        shop
    };
    desk.change(|kept| kept.groups = vec![muted()]);
    desk.chat("not muted", |chat| chat["muted"] == true);
    let lists = || desk.worker.called("chat_log").len();
    let before = lists();
    desk.change(|kept| {
        kept.partial = true;
        kept.groups = vec![own];
        kept.log = ("", false);
        kept.rows.clear();
    });
    let chat = titled("Shop", true);
    titled("Own", true);
    assert_eq!(chat["id"], id);
    wait_for("not listed", || (lists() > before + 1).then_some(()));
    assert_eq!(
        titled("Shop", true)["log"],
        log,
        "its messages are still there"
    );
    write(&mut socket, hi(&topic, "a"));
    is_kept(&mut socket, "a");
    assert!(desk.taken().is_empty());

    desk.change(|kept| {
        kept.partial = false;
        kept.groups = vec![muted()];
        kept.log = (coordinator, false);
        kept.rows = rows();
    });
    let chat = titled("Shop", false);
    assert_eq!((&chat["id"], &chat["muted"]), (&id, &json!(true)));
    goes(&mut socket, &hi(&topic, "a"));
    assert_eq!(desk.taken(), ["a"]);
    // A whole list that lacks one says that it is gone.
    desk.change(|kept| kept.groups.clear());
    desk.joined("still there", |snapshot| {
        (!snapshot.to_string().contains("group_chat")).then_some(())
    });
}

#[test]
fn files_go_ahead_of_their_message_once() {
    let desk = Desk::new(vec![group("Shop")], rows());
    let (topic, mut socket) = desk.opened();
    desk.away(false);
    let attached = |id: &str| {
        let mut send = hi(&topic, id);
        let data = STANDARD.encode(b"plan");
        send["attachments"] = json!([
            {"kind": "document", "mime": "text/plain", "file_name": "plan.txt", "data": data}]);
        send
    };
    let went = || desk.worker.called("group_attach").len();
    let starting = "group_failed: The coordinator is still starting. Try again";
    let refuses = |method, with: &str| {
        desk.keeper.lock().unwrap().once = Some((method, with.to_owned()));
    };

    // The coordinator goes before it has the file.
    refuses("group_attach", "group_away: Out of reach");
    write(&mut socket, attached("a"));
    is_kept(&mut socket, "a");
    assert!(desk.taken().is_empty());
    goes(&mut socket, &attached("a"));
    assert_eq!(went(), 2);

    // It has the file, and not the message.
    refuses("group_send", starting);
    write(&mut socket, attached("b"));
    is_kept(&mut socket, "b");
    goes(&mut socket, &attached("b"));
    assert_eq!(went(), 3, "it went twice");

    // By the time the message goes again the file is gone.
    refuses("group_send", starting);
    write(&mut socket, attached("c"));
    is_kept(&mut socket, "c");
    refuses("group_send", "group_files: A file is not there any more");
    goes(&mut socket, &attached("c"));
    assert_eq!(went(), 5);
    assert_eq!(desk.last("group_send")["files"], json!(["/staged/txt"]));

    // A file that is refused is refused for good.
    refuses("group_attach", "A file is 1 byte to 256 MiB");
    write(&mut socket, attached("d"));
    let failed = next_of(&mut socket, "send_failed");
    assert_eq!(failed["reason"], Value::Null);
    assert_eq!(failed["message"], "A file is 1 byte to 256 MiB");
}

/// What went before the coordinator was gone doesn't go again, and each piece passes a slow link.
#[test]
fn a_message_goes_on_with_its_files_where_it_stopped() {
    let desk = Desk::new(vec![group("Shop")], rows());
    let (topic, mut socket) = desk.opened();
    desk.away(false);
    const LONG: usize = 600 * 1024;
    let file = |name: &str, bytes: &[u8]| {
        json!({"kind": "document", "mime": "text/plain", "file_name": name,
            "data": STANDARD.encode(bytes)})
    };
    let mut send = hi(&topic, "a");
    send["attachments"] = json!([file("a.txt", b"plan"), file("b.csv", &vec![b'a'; LONG])]);
    {
        let mut kept = desk.keeper.lock().unwrap();
        kept.once = Some(("group_attach", "group_away: Out of reach".into()));
        kept.first = 1;
    }
    write(&mut socket, send.clone());
    is_kept(&mut socket, "a");
    goes(&mut socket, &send);
    let files = json!(["/staged/txt", "/staged/csv"]);
    assert_eq!(desk.last("group_send")["files"], files);

    let went = desk.worker.called("group_attach").into_iter();
    let of = |file: &Value| file["extension"].as_str().unwrap().to_owned();
    let pieces: Vec<_> = went
        .map(|it| (of(&it["file"]), it["file"].clone()))
        .collect();
    let txt = pieces.iter().filter(|(of, _)| of == "txt").count();
    assert_eq!(txt, 1, "it went twice");
    for (_, piece) in &pieces {
        let bits = 8 * piece["data"].as_str().unwrap().len() as u64;
        assert!(
            bits / 256_000 < CALL_TIMEOUT.as_secs() / 2,
            "too long for a slow link"
        );
    }
    let last = &pieces.last().unwrap().1;
    let end = last["offset"].as_u64().unwrap() as usize
        + STANDARD
            .decode(last["data"].as_str().unwrap())
            .unwrap()
            .len();
    assert_eq!(end, LONG);
}

/// The first file went longer ago than such are remembered, and the link breaks after the second.
#[test]
fn a_message_that_waited_long_has_each_file_once_and_in_order() {
    unsafe { std::env::set_var("VENDETTA_TEST_GROUP_FILES_MS", "0") };
    let desk = Desk::new(vec![group("Shop")], rows());
    let (topic, mut socket) = desk.opened();
    desk.away(false);
    let file = |name: &str| {
        json!({"kind": "document", "mime": "text/plain", "file_name": name,
            "data": STANDARD.encode("plan")})
    };
    let mut send = hi(&topic, "a");
    send["attachments"] = json!([file("a.txt"), file("b.csv"), file("c.md")]);
    {
        let mut kept = desk.keeper.lock().unwrap();
        kept.once = Some(("group_attach", "group_away: Out of reach".into()));
        kept.first = 2;
    }
    write(&mut socket, send.clone());
    is_kept(&mut socket, "a");
    goes(&mut socket, &send);
    let files = json!(["/staged/txt", "/staged/csv", "/staged/md"]);
    assert_eq!(desk.last("group_send")["files"], files);
    // The three, and the third's try that broke.
    assert_eq!(desk.worker.called("group_attach").len(), 4);
}

#[test]
fn a_reply_waits_while_the_log_is_busy() {
    let desk = Desk::new(vec![group("Shop")], rows());
    let (topic, mut socket) = desk.opened();
    desk.away(false);
    let mut reply = hi(&topic, "a");
    reply["reply_to"] = json!("g.102");
    let busy = "log_busy: The message log is busy; try again in a moment";
    desk.keeper.lock().unwrap().once = Some(("chat_log_row", busy.into()));
    are_kept(&desk, &mut socket, [&reply, &hi(&topic, "b")]);
    goes(&mut socket, &reply);
    goes(&mut socket, &hi(&topic, "b"));
    assert_eq!(desk.taken(), ["a", "b"]);
}

#[test]
fn a_group_the_coordinator_keeps_has_its_messages_from_there() {
    let desk = Desk::new(vec![group("Shop")], Vec::new());
    desk.change(|kept| {
        kept.log = (vendetta_protocol::rpc::chat_log::COORDINATOR, false);
        kept.rows = rows();
    });
    let log = json!({"worker": "coordinator", "chat": "g"});
    desk.chat("no log", |chat| chat["log"] == log);
    let (topic, mut socket) = desk.opened();
    assert_eq!(desk.line(&topic, |_| true)["preview"], "Ada: Looked");
    desk.away(false);

    // Its log can't be read while it is out of reach: the chat still has its messages.
    let lists = || desk.worker.called("chat_log").len();
    let before = lists();
    desk.change(|kept| kept.log.1 = true);
    desk.worker
        .event(json!({"kind": "chat_log", "worker": "another"}));
    wait_for("not listed", || (lists() > before).then_some(()));
    let computers = json!({"type": "log", "request": "l", "action": "computers", "args": {}});
    write(&mut socket, computers);
    let listed = next_of(&mut socket, "log_result");
    let named = &listed["value"]["computers"][0];
    assert_eq!(
        (&named["name"], &named["failed"]),
        (&json!("the coordinator"), &json!(true))
    );
    for refusal in [
        "group_away: Out of reach",
        "group_failed: The coordinator is still starting. Try again",
    ] {
        let mut reply = hi(&topic, "a");
        reply["reply_to"] = json!("g.102");
        desk.keeper.lock().unwrap().once = Some(("chat_log_row", refusal.into()));
        wait_for("not asked for the row", || {
            write(&mut socket, reply.clone());
            is_kept(&mut socket, "a");
            desk.keeper.lock().unwrap().once.is_none().then_some(())
        });
    }
    assert!(desk.taken().is_empty());
    let chat = desk.chat("gone", |_| true);
    assert_eq!(chat["log"], log);

    desk.change(|kept| {
        kept.log.1 = false;
        kept.rows.push(row(3, "reply", "Back", from(1, &[])));
    });
    desk.line(&topic, |line| line["preview"] == "Ada: Back");
}

/// The groups don't look away yet, and the worker's socket is gone already.
#[test]
fn a_reply_waits_as_any_message_does_when_nobody_can_be_asked_for_what_it_answers() {
    let desk = Desk::new(vec![group("Shop")], rows());
    let (topic, mut socket) = desk.opened();
    desk.away(false);
    std::fs::rename(&desk.control, desk.control.with_extension("gone")).unwrap();
    // The connection the rows are read on ends; the one with the news stays.
    desk.keeper.lock().unwrap().once = Some(("chat_log_page", String::new()));
    let page = json!({"type": "log", "request": "p", "action": "page",
        "args": {"chat": "g", "limit": 9}});
    write(&mut socket, page);
    next_of(&mut socket, "log_result");
    let mut reply = hi(&topic, "a");
    reply["reply_to"] = json!("g.102");
    write(&mut socket, reply);
    is_kept(&mut socket, "a");
}

#[test]
fn a_restarted_app_takes_nothing_for_a_group_before_it_heard_of_the_groups() {
    let desk = Desk::new(vec![group("Shop")], rows());
    let (topic, _) = desk.opened();
    let control = desk.control.to_str().unwrap();
    // It follows no worker, as before the first answer.
    let fixture = restarted(desk.fixture, Some(control));
    let mut socket = pair(&fixture).0;
    let group = fixture.hub.lock().snapshot_text("d", Default::default());
    assert!(group.contains(r#""away":true"#), "{group}");
    write(&mut socket, hi(&topic, "a"));
    is_kept(&mut socket, "a");
    assert!(desk.worker.called("group_send").is_empty());
}

#[test]
fn news_of_the_groups_that_comes_at_once_reads_the_list_once() {
    let desk = Desk::new(vec![group("Shop")], rows());
    desk.away(false);
    let lists = || desk.worker.called("group_list").len();
    let held = desk.lists.lock().unwrap();
    let before = lists();
    desk.worker.emit("groups");
    wait_for("no list", || (lists() > before).then_some(()));
    for _ in 0..30 {
        desk.worker.emit("groups");
    }
    drop(held);
    desk.change(|kept| kept.groups[0]["title"] = json!("Store"));
    desk.chat("not renamed", |chat| chat["title"] == "Store");
    let read = lists() - before;
    assert!(read < 10, "{read} lists");
}

#[test]
fn replies_in_a_group_are_unread_and_its_other_rows_are_not() {
    let desk = Desk::new(vec![group("Shop")], rows());
    let (topic, mut socket) = desk.opened();
    desk.line(&topic, |line| line["unread"] == 0);
    let who = json!({"what": "joined", "who": {"no": 2, "name": "Bo"}});
    desk.change(|kept| {
        kept.rows.push(row(3, "notice", "", who));
        kept.rows.push(row(4, "reply", "One", from(1, &[2])));
        kept.rows.push(row(5, "reply", "Two", from(2, &[])));
    });
    desk.line(&topic, |line| line["unread"] == 2);
    let read = json!({"type": "read", "topic": topic, "n": 4, "log_chat": "g"});
    write(&mut socket, read);
    desk.line(&topic, |line| line["unread"] == 1);

    act(&mut socket, "mute", json!({"topic": topic, "muted": true}));
    desk.change(|kept| kept.rows.push(row(6, "reply", "Three", from(1, &[]))));
    desk.line(&topic, |line| line["newest_n"] == 6 && line["unread"] == 0);
    act(&mut socket, "mute", json!({"topic": topic, "muted": false}));
    // What came while it was muted is not unread after.
    desk.line(&topic, |line| line["unread"] == 1);

    let page = json!({"chat": "g", "limit": 9});
    write(
        &mut socket,
        json!({"type": "log", "request": "p", "action": "page", "args": page}),
    );
    let page = next_of(&mut socket, "log_result");
    let rows = page["value"]["rows"].as_array().unwrap();
    assert_eq!(rows[2]["line"], "Bo joined");
    let said = &rows[3]["message"]["in_group"];
    assert_eq!(
        (&said["n"], &said["by"], &said["to"]),
        (&json!(4), &json!(1), &json!([2]))
    );
}

/// Row 50: two devices write, stop and read at once.
#[test]
fn two_devices_in_a_group_see_one_order_and_what_the_other_read() {
    let desk = Desk::new(vec![group("Shop")], rows());
    let (topic, mut one) = desk.opened();
    let mut two = pair(&desk.fixture).0;
    let send = |id: &str| json!({"type": "send", "client_id": id, "topic": topic, "text": id});
    write(&mut one, send("one"));
    write(&mut two, send("two"));
    for socket in [&mut one, &mut two] {
        assert_eq!(next_of(socket, "sent")["outcome"], "accepted");
    }
    let sent = desk.worker.called("group_send");
    let mut sent: Vec<_> = sent.iter().map(|it| it["client_id"].clone()).collect();
    sent.sort_by_key(Value::to_string);
    assert_eq!(sent, ["one", "two"]);

    desk.change(|kept| {
        kept.rows.push(row(3, "message", "two", from(0, &[])));
        kept.rows.push(row(4, "message", "one", from(0, &[])));
        kept.rows.push(row(5, "reply", "Both", from(1, &[])));
    });
    let page = json!({"type": "log", "request": "p", "action": "page",
        "args": {"chat": "g", "limit": 9}});
    let mut pages = Vec::new();
    for socket in [&mut one, &mut two] {
        while next_of(socket, "chat_line")["unread"] != 1 {}
        write(socket, page.clone());
        pages.push(next_of(socket, "log_result")["value"]["rows"].clone());
    }
    assert_eq!(pages[0], pages[1]);
    let order: Vec<_> = pages[0].as_array().unwrap().iter().collect();
    let order: Vec<_> = order.iter().map(|row| row["n"].as_i64()).collect();
    assert_eq!(order, [1, 2, 3, 4, 5].map(Some));

    assert_eq!(
        act(&mut one, "interrupt", json!({"topic": topic}))["ok"],
        true
    );
    let read = json!({"type": "read", "topic": topic, "n": 5, "log_chat": "g"});
    write(&mut one, read);
    for socket in [&mut one, &mut two] {
        while next_of(socket, "chat_line")["unread"] != 0 {}
    }
}

/// One who is in it and one who left, as the owner's devices get them.
#[test]
fn what_people_write_in_a_group_is_theirs_and_unread() {
    let mut shop = group("Shop");
    shop["people"] = json!([{"no": 3, "name": "Ana", "person": "ana"},
        {"no": 4, "name": "Bo", "person": "bo", "left": true}]);
    shop["asks"] =
        json!([{"row": 3, "from": 3, "member": 1, "state": "cancelled", "why": "author"}]);
    let desk = Desk::new(vec![shop], rows());
    let (topic, mut socket) = desk.opened();
    let shown = &desk.chat("no group", |_| true)["group_chat"];
    let people = json!([{"no": 3, "name": "Ana", "person": "ana"},
        {"no": 4, "name": "Bo", "person": "bo", "left": true}]);
    assert_eq!((&shown["people"], &shown["you"]), (&people, &Value::Null));
    assert_eq!(shown["asks"][0]["why"], "author");

    desk.line(&topic, |line| line["unread"] == 0);
    desk.change(|kept| {
        let mut said = row(3, "message", "@Ada and mine?", from(3, &[1]));
        said["source"] = json!("send:3:hers");
        kept.rows.push(said);
    });
    let line = desk.line(&topic, |line| line["unread"] == 1);
    assert_eq!(line["preview"], "Ana: @Ada and mine?");
    let page = json!({"type": "log", "request": "p", "action": "page",
        "args": {"chat": "g", "limit": 9}});
    write(&mut socket, page);
    let rows = next_of(&mut socket, "log_result")["value"]["rows"].clone();
    let origin = |at: usize| rows[at]["message"]["origin"].clone();
    assert_eq!(origin(2), json!({"kind": "person", "name": "Ana"}));
    assert_eq!((origin(0), origin(1)), (Value::Null, Value::Null));
}

/// The project of its agents is shared, or no longer: the group's own chat hears of it at once.
#[test]
fn a_group_says_who_else_reads_its_agents_chats_while_they_do() {
    let desk = Desk::new(vec![group("Shop")], rows());
    let read_by = |is: Value| {
        desk.chat("others", |chat| chat["group_chat"]["read_by"] == is);
    };
    read_by(Value::Null);
    let shared = |names: &[&str]| {
        let shares = names.iter().map(|name| vendetta_app_wire::ShareTo {
            id: format!("s-{name}"),
            name: (*name).into(),
        });
        desk.fixture.hub.lock().set_chats(vec![BoundChat {
            topic: desk.agent.clone(),
            conversation_key: agent_key(),
            shares: shares.collect(),
            ..Default::default()
        }]);
    };
    let (topic, mut socket) = desk.opened();
    shared(&["Cleo", "Ana"]);
    let told = loop {
        let event = next(&mut socket);
        if event["type"] == "topic" && event["topic"]["id"] == topic {
            break event["topic"]["group_chat"]["read_by"].clone();
        }
    };
    assert_eq!(told, json!(["Ana", "Cleo"]));
    read_by(told);
    // One that left the group is asked nothing more there.
    desk.change(|kept| kept.groups[0]["members"][0]["left"] = json!(true));
    read_by(Value::Null);
    desk.change(|kept| kept.groups = vec![group("Shop")]);
    read_by(json!(["Ana", "Cleo"]));
    shared(&[]);
    read_by(Value::Null);
}
