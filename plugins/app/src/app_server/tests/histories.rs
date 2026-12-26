//! What an app gets of its chats after the plugin restarted, with as many chats on record as
//! the owner has: the whole plugin against a stand-in worker, its reads and bytes counted.

use super::plugin::*;
use super::sandbox::harnesses;
use super::*;
use std::collections::{BTreeMap, HashMap};

/// A chat of the stand-in's.
#[derive(Clone)]
struct Chat {
    number: usize,
    live: bool,
    messages: usize,
    /// The coordinator's worker it is on, when not the one asked.
    worker: Option<&'static str>,
}

const WORKER: &str = "ffeeddccbbaa9988";

fn wrapped(chat: &Chat, key: String) -> String {
    match chat.worker {
        Some(worker) => vendetta_protocol::worker_key(worker, &key).unwrap(),
        None => key,
    }
}

impl Chat {
    fn process(&self) -> String {
        let pid = (1000 + self.number).to_string();
        wrapped(self, key("process", &["boot-h", "claude", &pid, "9"]))
    }

    fn conversation(&self) -> String {
        let session = format!("session-{}", self.number);
        wrapped(self, key("conversation", &["claude", &session]))
    }

    fn entry(&self) -> Value {
        json!({"id": format!("agent-{}", self.number), "provider": "claude",
               "title": format!("Chat {}", self.number), "state": "idle",
               "pid": 1000 + self.number, "process_key": self.process(),
               "conversation_key": self.conversation(),
               "session_id": format!("session-{}", self.number), "project": "vendetta",
               "updated_ms": 1_700_000_000_000_i64, "cwd": "/nowhere", "pane": "", "window": "",
               "tmux_session_id": "", "sessions": [], "server_key": "", "managed": true,
               "exited": !self.live, "resumed": false, "named": false})
    }

    /// Its transcript, the newest reply last.
    fn transcript(&self) -> Value {
        let messages: Vec<Value> = (0..self.messages)
            .map(|at| {
                json!({"owner": at % 2 == 0,
                       "text": format!("Chat {} message {at}: {}", self.number, "word ".repeat(60)),
                       "ts_ms": 1_700_000_000_000_i64 + (self.number * 1_000_000 + at * 1000) as i64,
                       "key": at})
            })
            .collect();
        json!({"supported": true, "messages": messages})
    }

    fn fleet_key(&self) -> String {
        vendetta_protocol::reference::place_hash(&self.conversation(), None)
    }

    /// The content keys an app holding all but its newest `lacks` messages lists.
    fn known(&self, lacks: usize) -> Vec<String> {
        let transcript = self.transcript();
        let held = transcript["messages"].as_array().unwrap();
        held[..held.len() - lacks]
            .iter()
            .flat_map(|entry| {
                let from = match entry["owner"] == true {
                    true => wire::Sender::Owner,
                    false => wire::Sender::Agent,
                };
                let text = entry["text"].as_str().unwrap().to_owned();
                let mut message =
                    wire::Message::new("1".into(), None, from, 0, wire::Kind::Text, text);
                crate::app_wire::derive(&mut message);
                message.same
            })
            .map(|key| vendetta_app_wire::known_key(&self.fleet_key(), &key))
            .collect()
    }

    fn newest(&self) -> String {
        format!("Chat {} message {}:", self.number, self.messages - 1)
    }
}

/// The stand-in's chats, and which of its calls fail or wait.
struct Fleet {
    chats: Vec<Chat>,
    /// Reads of these fail with this.
    fails: HashMap<usize, &'static str>,
    /// Calls that name this worker's chats never answer while it is set.
    hung: Arc<AtomicBool>,
    /// The next listing of agents ends its connection.
    cut: bool,
}

impl Fleet {
    fn new(chats: Vec<Chat>) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            chats,
            fails: HashMap::new(),
            hung: Arc::default(),
            cut: false,
        }))
    }

    fn answer(fleet: &Mutex<Self>, method: &str, params: &Value) -> Reply {
        let ok = Reply::Ok;
        let mut held = fleet.lock().unwrap();
        if method == "list_agents" && std::mem::take(&mut held.cut) {
            return Reply::Cut;
        }
        let named = |key: &str| held.chats.iter().find(|chat| chat.conversation() == key);
        match method {
            "list_agents" => {
                let live = held.chats.iter().filter(|chat| chat.live);
                ok(json!({"agents": live.map(Chat::entry).collect::<Vec<_>>()}))
            }
            "list_history" => {
                let entries: Vec<Value> = match params["conversation_key"].as_str() {
                    Some(key) => {
                        let chat = named(key).cloned();
                        let hung = held.hung.clone();
                        drop(held);
                        if chat.as_ref().is_some_and(|chat| chat.worker.is_some()) {
                            while hung.load(Ordering::Acquire) {
                                thread::sleep(Duration::from_millis(10));
                            }
                        }
                        chat.iter().map(Chat::entry).collect()
                    }
                    None if params["conversation_keys"].is_array() => Vec::new(),
                    None => held.chats.iter().map(Chat::entry).collect(),
                };
                ok(json!({ "entries": entries }))
            }
            "read_agent_history" => {
                let id = params["id"].as_str().unwrap_or_default();
                let chat = held
                    .chats
                    .iter()
                    .find(|chat| id == format!("agent-{}", chat.number))
                    .unwrap();
                match held.fails.get(&chat.number) {
                    Some(error) => Reply::Err((*error).into()),
                    None => ok(chat.transcript()),
                }
            }
            "read_agent_messages" | "prepare_agent_messages" => ok(
                json!({"id": params["id"], "cursor": "c0", "supported": true, "has_more": false,
                       "reset": false, "untrusted": true, "messages": []}),
            ),
            "read_agent_progress" => ok(json!({"id": params["id"], "supported": false,
                "cursor": "", "text": "", "turn_id": null, "reset": false})),
            "read_agent_todos" => {
                ok(json!({"id": params["id"], "supported": false, "todos": null}))
            }
            "read_agent_question" => {
                ok(json!({"id": params["id"], "question": null, "images_supported": false}))
            }
            "read_agent_approval" => ok(json!({"id": params["id"], "approvals": []})),
            "prompts" | "alerts" => ok(json!({ method: [] })),
            "live" => ok(json!({"activities": []})),
            "ui_contributions" => ok(json!({"version": 1, "contributions": []})),
            "deletions_list" => ok(json!({"requests": []})),
            "teams" => ok(json!({"managers": []})),
            "harnesses" => ok(json!({ "harnesses": harnesses() })),
            "launch_options" => ok(json!({"default_provider": "claude",
                "ephemeral_after_ms": 1_800_000, "master_start": false,
                "providers": [{"provider": "claude"}]})),
            "report_health" | "report_shown" | "set_actions" | "set_services" => ok(json!({})),
            "service_call" => Reply::Err("service_unknown: no service speech".into()),
            _ => Reply::Err(format!("Unknown method {method}")),
        }
    }
}

/// The plugin with `fleet`'s chats on record from before it started, and its worker.
struct Restarted {
    plugin: Plugin,
    worker: Arc<Worker>,
    token: String,
    /// The app's topic of each chat, by the chat's number.
    topics: BTreeMap<usize, String>,
}

fn serve(state: &std::path::Path, fleet: &Arc<Mutex<Fleet>>) -> Arc<Worker> {
    let fleet = fleet.clone();
    Worker::serve(state.join("control.sock"), move |method, params| {
        Fleet::answer(&fleet, method, params)
    })
}

/// Starts the plugin over the state an earlier run with every chat of `fleet` left: one
/// chat is bound for real, and the rest are recorded as it was.
fn restarted(
    fleet: &Arc<Mutex<Fleet>>,
    unread: &[usize],
    active_ms: impl Fn(usize) -> i64,
) -> Restarted {
    let chats = fleet.lock().unwrap().chats.clone();
    let (directory, folder) = state();
    let first = Fleet::new(vec![Chat {
        live: true,
        worker: None,
        ..chats[0].clone()
    }]);
    let _worker = serve(&folder, &first);
    let plugin = Plugin::start(directory, None, None);
    let (socket, token, _) = pair(&plugin.fixture);
    drop(socket);
    wait_for("the first chat was not bound", || {
        let path = folder.join("app-topics.json");
        let topics: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        (topics["topics"].as_object()?.len() == 1).then_some(())
    });
    wait_for("the first chat's history was not read", || {
        (!plugin.fixture.hub.lock().messages.is_empty()).then_some(())
    });
    let fixture = plugin.end();
    let (next, folder) = state();
    for entry in std::fs::read_dir(&fixture.directory).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.path().is_file() && !name.contains(".sock") && !name.contains("cursors") {
            std::fs::copy(entry.path(), folder.join(name)).unwrap();
        }
    }
    drop(fixture);
    let topics = record(&folder, &chats, unread, active_ms);
    let worker = serve(&folder, fleet);
    Restarted {
        plugin: Plugin::start(next, None, None),
        worker,
        token,
        topics,
    }
}

/// Records each of `chats` in the app's and the router's files as the one there.
fn record(
    folder: &std::path::Path,
    chats: &[Chat],
    unread: &[usize],
    active_ms: impl Fn(usize) -> i64,
) -> BTreeMap<usize, String> {
    let read = |path: &std::path::Path| -> Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    };
    let app = folder.join("app-topics.json");
    let mut hub = read(&app);
    let (old, meta) = {
        let (id, meta) = hub["topics"].as_object().unwrap().iter().next().unwrap();
        (id.clone(), meta.clone())
    };
    let router = std::fs::read_dir(folder)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            name.starts_with("messaging-app-") && name.ends_with(".json")
        })
        .unwrap();
    let mut state = read(&router);
    let bound = state["topics"][0].clone();
    assert_eq!(bound["destination"]["thread"], old.as_str());
    let mut ids = BTreeMap::new();
    let mut metas = serde_json::Map::new();
    let mut topics = Vec::new();
    for chat in chats {
        let id = format!("{old}{:05}", chat.number);
        let mut meta = meta.clone();
        meta["id"] = json!(id);
        meta["created_ms"] = json!(1_700_000_000_000_i64 + chat.number as i64);
        meta["last_active_ms"] = json!(active_ms(chat.number));
        meta["fleet_key"] = json!(chat.fleet_key());
        if unread.contains(&chat.number) {
            meta["unread"] = json!([1_700_000_000_000_000_u64 + chat.number as u64]);
        }
        let mark = if chat.live { "✓" } else { "■" };
        let name = format!("{mark} vendetta / Chat {}", chat.number);
        meta["name"] = json!(name);
        metas.insert(id.clone(), meta);
        let mut topic = bound.clone();
        topic["conversation_key"] = json!(chat.conversation());
        topic["process_key"] = json!(chat.process());
        topic["destination"]["thread"] = json!(id);
        topic["name"] = json!(name);
        topic["title"] = json!(format!("Chat {}", chat.number));
        topic["closed"] = json!(!chat.live);
        topic["cursor"] = json!("c0");
        topics.push(topic);
        ids.insert(chat.number, id);
    }
    hub["topics"] = Value::Object(metas);
    state["topics"] = Value::Array(topics);
    std::fs::write(&app, hub.to_string()).unwrap();
    std::fs::write(&router, state.to_string()).unwrap();
    ids
}

impl Restarted {
    fn resume(&self, known: Vec<String>) -> Client {
        let mut socket = connect(&self.plugin.fixture);
        write(
            &mut socket,
            json!({"type": "hello", "token": self.token, "epoch": "before", "cursor": "1",
                   "known": known}),
        );
        socket
    }

    fn open(&self, socket: &mut Client, chat: usize) {
        write(
            socket,
            json!({"type": "presence", "foreground": true, "topic": self.topics[&chat]}),
        );
    }

    /// The chats whose transcript the plugin read, in order.
    fn read(&self) -> Vec<usize> {
        self.worker
            .called("read_agent_history")
            .iter()
            .filter(|params| params["limit"].is_null())
            .map(|params| {
                let id = params["id"].as_str().unwrap();
                id.trim_start_matches("agent-").parse().unwrap()
            })
            .collect()
    }

    /// What the chat's topic says of its history now.
    fn history(&self, chat: usize) -> Value {
        let snapshot = self.plugin.fixture.hub.lock().snapshot_json();
        let topics = snapshot["topics"].as_array().unwrap();
        let topic = topics
            .iter()
            .find(|topic| topic["id"] == self.topics[&chat].as_str());
        topic.unwrap()["history"].clone()
    }
}

/// The texts of the messages of a frame.
fn texts(frame: &Value) -> Vec<String> {
    let text = |message: &Value| message["text"].as_str().unwrap_or_default().to_owned();
    match frame["type"].as_str() {
        Some("messages" | "snapshot") => frame["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(text)
            .collect(),
        Some("message") => vec![text(&frame["message"])],
        _ => Vec::new(),
    }
}

fn chats(exited: usize, live: usize, messages: usize) -> Vec<Chat> {
    (0..exited + live)
        .map(|number| Chat {
            number,
            live: number >= exited,
            messages,
            worker: None,
        })
        .collect()
}

const DAY: i64 = 86_400_000;

/// Last active long ago, but for `recent`.
fn active(recent: &'static [usize]) -> impl Fn(usize) -> i64 {
    let now = crate::app_devices::now_ms();
    move |number| {
        if recent.contains(&number) {
            now - 60_000
        } else {
            now - 30 * DAY
        }
    }
}

/// An idle agent's chat far down the record says its history is not read yet, and has it
/// before the chats whose agents exited.
#[test]
fn a_running_agents_chat_is_read_first_and_says_it_was_not_read() {
    let fleet = Fleet::new(chats(120, 1, 4));
    let app = restarted(&fleet, &[], active(&[]));
    let mut socket = app.resume(Vec::new());
    let snapshot = next(&mut socket);
    let topics = snapshot["topics"].as_array().unwrap();
    assert_eq!(topics.len(), 121);
    let unread = |chat: usize| {
        let topic = topics
            .iter()
            .find(|topic| topic["id"] == app.topics[&chat].as_str());
        topic.unwrap()["history"] == "retrying"
    };
    assert!(unread(0), "an exited chat says its history is not read yet");
    let newest = fleet.lock().unwrap().chats[120].newest();
    let mut seen = Vec::new();
    if !texts(&snapshot)
        .iter()
        .any(|text| text.starts_with(&newest))
    {
        assert!(unread(120), "a chat without its messages says so");
        socket.until(&mut seen, "the running agent's chat", |frame| {
            texts(frame).iter().any(|text| text.starts_with(&newest))
        });
    }
    let read = app.read();
    assert_eq!(read.first(), Some(&120), "{read:?}");
}

/// An app that holds everything gets no message again, and only the chats an app may lack are
/// read: the running agents', those unread, and those active lately.
#[test]
fn an_app_that_is_up_to_date_gets_nothing_extra() {
    let all = chats(60, 3, 30);
    let fleet = Fleet::new(all.clone());
    let app = restarted(&fleet, &[7], active(&[9]));
    let mut socket = app.resume(all.iter().flat_map(|chat| chat.known(0)).collect());
    let snapshot = next(&mut socket);
    assert_eq!(snapshot["type"], "snapshot");
    assert!(texts(&snapshot).is_empty(), "{:?}", texts(&snapshot));
    let expected = [7, 9, 60, 61, 62];
    wait_for("the chats that may have changed are read", || {
        expected
            .iter()
            .all(|chat| app.history(*chat).is_null())
            .then_some(())
    });
    app.open(&mut socket, 60);
    // Every frame until its own answer, their bytes as sent before any deflating.
    let (mut seen, mut bytes) = (Vec::new(), 0);
    write(&mut socket, json!({"type": "ping"}));
    socket.until(&mut seen, "pong", |frame| frame["type"] == "pong");
    for frame in &seen {
        assert!(texts(frame).is_empty(), "sent again: {frame}");
        bytes += frame.to_string().len();
    }
    assert!(bytes < 32 * 1024, "{bytes} bytes to an app that has it all");
    let mut read = app.read();
    read.sort_unstable();
    assert_eq!(read, expected);
}

/// An app behind in an exited chat it opens gets the messages it lacks there, and no others.
#[test]
fn an_app_that_is_behind_gets_what_it_lacks_of_the_chat_it_opens() {
    let all = chats(40, 1, 30);
    let fleet = Fleet::new(all.clone());
    let app = restarted(&fleet, &[], active(&[]));
    let lacks = |chat: &Chat| if chat.number == 5 { 2 } else { 0 };
    let known = all.iter().flat_map(|chat| chat.known(lacks(chat)));
    let mut socket = app.resume(known.collect());
    let snapshot = next(&mut socket);
    assert!(texts(&snapshot).is_empty());
    assert_eq!(app.history(5), "retrying");
    app.open(&mut socket, 5);
    let mut seen = Vec::new();
    let frame = socket.until(&mut seen, "what it lacks", |frame| !texts(frame).is_empty());
    let got = texts(&frame);
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got[1].starts_with(&all[5].newest()), "{got:?}");
    socket.until(&mut seen, "the chat is read", |frame| {
        frame["type"] == "topic"
            && frame["topic"]["id"] == app.topics[&5].as_str()
            && frame["topic"].get("history").is_none()
    });
    let mut read = app.read();
    read.sort_unstable();
    assert_eq!(read, [5, 40]);
}

/// A history that cannot be read after a restart says so, never an empty chat, and is read
/// again until it can be.
#[test]
fn a_history_that_fails_at_first_is_read_again_until_it_is_there() {
    // SAFETY: this test's own process, before any other thread reads its environment.
    unsafe { std::env::set_var("VENDETTA_TEST_HISTORY_RETRY_MS", "50") };
    let fleet = Fleet::new(chats(3, 1, 4));
    fleet.lock().unwrap().fails = HashMap::from([(1, "Transcript is busy"), (3, "No transcript")]);
    let app = restarted(&fleet, &[], active(&[1]));
    let mut socket = app.resume(Vec::new());
    let snapshot = next(&mut socket);
    assert!(texts(&snapshot).is_empty());
    let tries = |chat: usize| app.read().iter().filter(|read| **read == chat).count();
    wait_for("both are tried again", || {
        (tries(1) > 1 && tries(3) > 1).then_some(())
    });
    for chat in [1, 3] {
        assert!(
            ["failed", "retrying"].contains(&app.history(chat).as_str().unwrap()),
            "an unread chat never passes for empty"
        );
    }
    fleet.lock().unwrap().fails.clear();
    let mut seen = Vec::new();
    for chat in [1, 3] {
        let newest = fleet.lock().unwrap().chats[chat].newest();
        let there = |frame: &Value| texts(frame).iter().any(|text| text.starts_with(&newest));
        if !seen.iter().any(there) {
            socket.until(&mut seen, "its messages", there);
        }
        wait_for("it no longer says so", || {
            app.history(chat).is_null().then_some(())
        });
    }
}

/// The worker's connection lost with the plugin going on: nothing it holds is read or sent again.
#[test]
fn a_lost_connection_reads_no_history_again() {
    let fleet = Fleet::new(chats(6, 2, 4));
    let app = restarted(&fleet, &[], active(&[4]));
    let mut socket = app.resume(Vec::new());
    next(&mut socket);
    wait_for("the chats are read", || {
        [4, 6, 7]
            .iter()
            .all(|chat| app.history(*chat).is_null())
            .then_some(())
    });
    let mut seen = Vec::new();
    write(&mut socket, json!({"type": "ping"}));
    socket.until(&mut seen, "pong", |frame| frame["type"] == "pong");
    let read = app.read();
    for _ in 0..2 {
        fleet.lock().unwrap().cut = true;
        wait_for("the connection is lost", || {
            app.worker.emit("agents");
            (!fleet.lock().unwrap().cut).then_some(())
        });
        let listed = app.worker.called("list_agents").len();
        wait_for("the router goes on over another", || {
            app.worker.emit("agents");
            (app.worker.called("list_agents").len() > listed + 2).then_some(())
        });
    }
    assert_eq!(app.read(), read);
    seen.clear();
    write(&mut socket, json!({"type": "ping"}));
    socket.until(&mut seen, "pong", |frame| frame["type"] == "pong");
    assert!(seen.iter().all(|frame| texts(frame).is_empty()), "{seen:?}");
}

/// A worker that hangs keeps only its own chats waiting, with one read of them at a time.
#[test]
fn a_worker_that_hangs_holds_up_only_its_own_chats() {
    let mut all = chats(12, 2, 4);
    for chat in &mut all[..6] {
        chat.worker = Some(WORKER);
    }
    let fleet = Fleet::new(all.clone());
    let hung = fleet.lock().unwrap().hung.clone();
    hung.store(true, Ordering::Release);
    let app = restarted(&fleet, &[], active(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]));
    let mut socket = app.resume(Vec::new());
    next(&mut socket);
    app.open(&mut socket, 0);
    wait_for("the other chats are read", || {
        (6..14)
            .all(|chat| app.history(chat).is_null())
            .then_some(())
    });
    assert!((0..6).all(|chat| app.history(chat) == "retrying"));
    let asked = |calls: Vec<Value>| {
        let hung = all[..6].iter().map(Chat::conversation).collect::<Vec<_>>();
        let named = |params: &&Value| hung.iter().any(|key| params["conversation_key"] == **key);
        calls.iter().filter(named).count()
    };
    assert_eq!(asked(app.worker.called("list_history")), 1);
    hung.store(false, Ordering::Release);
    wait_for("its chats are read once it answers", || {
        (0..6).all(|chat| app.history(chat).is_null()).then_some(())
    });
}

/// The time to a usable list and to an open chat's newest message, the bytes sent and what
/// the plugin took, for the owner's number of chats. `VENDETTA_MEASURE_S` seconds are watched.
#[test]
#[ignore = "a measurement"]
fn measures_a_restart() {
    let window = std::env::var("VENDETTA_MEASURE_S").map_or(25, |text| text.parse().unwrap());
    for behind in [false, true] {
        let mut all = chats(1360, 40, 40);
        for chat in all.iter_mut().filter(|chat| chat.number % 200 == 199) {
            chat.messages = 400;
        }
        let fleet = Fleet::new(all.clone());
        let app = restarted(&fleet, &[], active(&[1340, 1341, 1342, 1343, 1344]));
        let (cpu, began) = (cpu_ms(), Instant::now());
        // As much as an app keeps of a `hello`: the newest chats' keys.
        let known: Vec<String> = all
            .iter()
            .rev()
            .flat_map(|chat| chat.known(usize::from(behind)))
            .take(8000)
            .collect();
        let mut socket = connect(&app.plugin.fixture);
        write(
            &mut socket,
            json!({"type": "hello", "token": app.token, "epoch": "before", "cursor": "1",
                   "known": known}),
        );
        let (mut first, mut newest, mut list) = (0, None, Duration::ZERO);
        let (mut frames, mut bytes, mut messages) = (0, 0, 0);
        let open = &all[1399];
        while began.elapsed() < Duration::from_secs(window) {
            let read = socket.ws.read();
            let (size, frame): (usize, Value) = match read {
                Ok(Message::Text(text)) => (text.len(), serde_json::from_str(&text).unwrap()),
                Ok(Message::Binary(data)) => {
                    (data.len(), serde_json::from_str(&inflate(&data)).unwrap())
                }
                _ => continue,
            };
            let parts = match frame["type"] == "events" {
                true => frame["events"].as_array().unwrap().clone(),
                false => vec![frame.clone()],
            };
            if frame["type"] == "snapshot" {
                list = began.elapsed();
                first = size;
                app.open(&mut socket, 1399);
            } else {
                frames += 1;
                bytes += size;
            }
            for part in &parts {
                let said = texts(part);
                messages += said.len();
                if newest.is_none() && said.iter().any(|text| text.starts_with(&open.newest())) {
                    newest = Some(began.elapsed());
                }
            }
        }
        println!(
            "behind={behind}: list {list:?}; newest message {newest:?}; snapshot {first} B; then {frames} frames, {bytes} B, {messages} messages; {} transcripts read; cpu {} ms; peak {} MB",
            app.read().len(),
            cpu_ms() - cpu,
            peak_mb(),
        );
    }
}

fn usage() -> libc::rusage {
    // SAFETY: getrusage fills the zeroed struct it is given.
    unsafe {
        let mut usage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &raw mut usage);
        usage
    }
}

fn cpu_ms() -> i64 {
    let usage = usage();
    let ms = |time: libc::timeval| time.tv_sec as i64 * 1000 + time.tv_usec as i64 / 1000;
    ms(usage.ru_utime) + ms(usage.ru_stime)
}

fn peak_mb() -> i64 {
    let unit = if cfg!(target_os = "macos") {
        1 << 20
    } else {
        1 << 10
    };
    usage().ru_maxrss as i64 / unit
}
