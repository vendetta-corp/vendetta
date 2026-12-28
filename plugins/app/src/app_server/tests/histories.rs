//! What an app gets of its chats after the plugin restarted, with as many chats on record as
//! the owner has: the whole plugin against a stand-in worker, its reads and bytes counted.

use super::plugin::*;
use super::sandbox::harnesses;
use super::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use vendetta_kit::log::LogBook;

/// A chat of the stand-in's.
#[derive(Clone)]
struct Chat {
    number: usize,
    live: bool,
    turns: Vec<Turn>,
    /// Its agent's processes so far.
    runs: usize,
    /// The coordinator's worker it is on, when not the one asked.
    worker: Option<&'static str>,
    /// Its worker never listed it running, as what an agent runs in a turn of its own.
    nested: bool,
}

/// A record of a transcript.
#[derive(Clone, Debug, PartialEq)]
struct Turn {
    owner: bool,
    text: String,
    ts_ms: i64,
    key: u64,
}

impl Turn {
    /// What the message log calls its row.
    fn source(&self) -> String {
        format!("s{}", self.key)
    }
}

const WORKER: &str = "ffeeddccbbaa9988";

fn wrapped(chat: &Chat, key: String) -> String {
    match chat.worker {
        Some(worker) => vendetta_protocol::worker_key(worker, &key).unwrap(),
        None => key,
    }
}

impl Chat {
    fn pid(&self) -> usize {
        1000 + self.number + 10_000 * self.runs
    }

    fn process(&self) -> String {
        let pid = self.pid().to_string();
        wrapped(self, key("process", &["boot-h", "claude", &pid, "9"]))
    }

    fn conversation(&self) -> String {
        let session = format!("session-{}", self.number);
        wrapped(self, key("conversation", &["claude", &session]))
    }

    fn entry(&self) -> Value {
        json!({"id": format!("agent-{}", self.number), "provider": "claude",
               "title": format!("Chat {}", self.number), "state": "idle",
               "pid": self.pid(), "process_key": self.process(),
               "conversation_key": self.conversation(),
               "session_id": format!("session-{}", self.number), "project": "vendetta",
               "updated_ms": self.turns.last().map_or(0, |turn| turn.ts_ms), "cwd": "/nowhere", "pane": "", "window": "",
               "tmux_session_id": "", "sessions": [], "server_key": "", "managed": true,
               "exited": !self.live, "observed": !self.nested, "resumed": false, "named": false})
    }

    /// Its transcript's newest `limit` entries up to `before`, the newest last.
    fn transcript(&self, limit: usize, before: Option<i64>) -> Vec<Value> {
        let turns = self.turns.iter();
        let turns: Vec<&Turn> = turns
            .filter(|turn| before.is_none_or(|before| turn.ts_ms <= before))
            .collect();
        turns[turns.len().saturating_sub(limit)..]
            .iter()
            .map(|turn| {
                json!({"owner": turn.owner, "text": turn.text, "ts_ms": turn.ts_ms, "key": turn.key})
            })
            .collect()
    }

    /// Its replies from the record `cursor` names on.
    fn replies(&self, cursor: &str) -> Vec<Value> {
        let from: usize = cursor.trim_start_matches('c').parse().unwrap();
        let turns = self.turns.iter().skip(from).filter(|turn| !turn.owner);
        turns
            .map(|turn| {
                json!({"id": format!("reply-{}", turn.key), "text": turn.text,
                       "schedule_run": null,
                       "record": {"ts_ms": turn.ts_ms, "key": turn.key, "source": turn.source()}})
            })
            .collect()
    }

    /// The owner or the agent says `text` now.
    fn say(&mut self, owner: bool, text: &str) {
        let last = self.turns.last().map_or(0, |turn| turn.ts_ms);
        self.turns.push(Turn {
            owner,
            text: text.into(),
            ts_ms: crate::app_devices::now_ms().max(last + 1),
            key: self.turns.len() as u64,
        });
    }

    /// Its name in the message log.
    fn log_chat(&self) -> String {
        format!("log-{}", self.number)
    }

    /// The row of its `at`th message, the `rev`th the log took.
    fn row(&self, at: usize, rev: usize) -> Value {
        let turn = &self.turns[at];
        json!({"chat": self.log_chat(), "key": at + 1, "n": at + 1, "rev": rev,
               "kind": if turn.owner { "message" } else { "reply" }, "at_ms": turn.ts_ms,
               "text": turn.text, "source": turn.source()})
    }

    fn fleet_key(&self) -> String {
        vendetta_protocol::reference::place_hash(&self.conversation(), None)
    }

    /// The content keys an app holding all but its newest `lacks` messages lists, newest first.
    fn known(&self, lacks: usize) -> Vec<String> {
        let held = self.transcript(usize::MAX, None);
        held[..held.len() - lacks]
            .iter()
            .rev()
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

    /// As [`Self::known`], as apps list them now: each entry by its ID.
    fn listed(&self, lacks: usize) -> Vec<String> {
        let held = &self.turns[..self.turns.len() - lacks];
        let id = |turn: &Turn| turn.ts_ms as u64 * 1000 + 500 + turn.key % 500;
        let lines = held.iter().rev().map(|turn| format!("#{}", id(turn)));
        lines
            .map(|line| vendetta_app_wire::known_key(&self.fleet_key(), &line))
            .collect()
    }

    fn newest(&self) -> String {
        format!("Chat {} message {}:", self.number, self.turns.len() - 1)
    }
}

/// The stand-in's chats, and which of its calls fail or wait.
struct Fleet {
    chats: Vec<Chat>,
    /// Reads of these fail with this.
    fails: HashMap<usize, &'static str>,
    /// Calls that name this worker's chats have no answer while it is set, for `bound`.
    hung: Arc<AtomicBool>,
    bound: Duration,
    /// The chats' harness is not listed.
    unlisted: bool,
    /// It is, and keeps no transcripts.
    keeps_none: bool,
    /// `WORKER`'s link is down: no list has its chats.
    away: bool,
    log: MessageLog,
}

/// The stand-in's message log.
#[derive(Default)]
struct MessageLog {
    /// The chats it keeps; with none there is no log.
    keeps: BTreeSet<usize>,
    /// It can't be read.
    fails: bool,
    /// Its rows in the order it took them: the chat, and which of its messages.
    rows: Vec<(usize, usize)>,
    taken: BTreeMap<usize, usize>,
}

impl MessageLog {
    fn answer(&mut self, chats: &[Chat], method: &str, params: &Value) -> Value {
        for &number in &self.keeps {
            let taken = self.taken.entry(number).or_default();
            let new = *taken..chats[number].turns.len();
            *taken = new.end;
            self.rows.extend(new.map(|at| (number, at)));
        }
        let at =
            json!({"epoch": "log", "rev": self.rows.len(), "seen": self.rows.len(), "before": []});
        let listed = |number: &usize| {
            let chat = &chats[*number];
            let last = chat.turns.len().checked_sub(1)?;
            let row = chat.row(last, 0);
            Some(
                json!({"id": chat.log_chat(), "harness": "claude", "created_ms": 1,
                "conversation": chat.conversation(), "n": last + 1, "at_ms": row["at_ms"],
                "read_n": 0, "said": row}),
            )
        };
        let named = || {
            let mut chats = chats.iter();
            chats.find(|chat| params["chat"] == chat.log_chat().as_str())
        };
        match method {
            "chat_log" => {
                json!({"computers": [{"worker": "", "at": at, "failed": self.fails}]})
            }
            "chat_log_chats" => {
                let chats: Vec<Value> = self.keeps.iter().filter_map(listed).collect();
                json!({"chats": chats, "more": false})
            }
            "chat_log_changes" => {
                let after = params["after"]["rev"].as_u64().unwrap() as usize;
                let new = || self.rows.iter().enumerate().skip(after);
                let open = params["open"].as_array().cloned().unwrap_or_default();
                let rows = new().filter(|(_, (chat, _))| {
                    let name = chats[*chat].log_chat();
                    open.iter().any(|open| *open == *name)
                });
                let rows: Vec<Value> = rows
                    .map(|(rev, (chat, at))| chats[*chat].row(*at, rev + 1))
                    .collect();
                let changed: BTreeSet<usize> = new().map(|(_, (chat, _))| *chat).collect();
                let changed: Vec<Value> = changed.iter().filter_map(listed).collect();
                json!({"rows": rows, "chats": changed, "gone": [], "at": at, "more": false})
            }
            "chat_log_page" => {
                let chat = named().unwrap();
                let end = params["before"]
                    .as_u64()
                    .map_or(usize::MAX, |n| n as usize - 1);
                let end = end.min(chat.turns.len());
                let from = end.saturating_sub(params["limit"].as_u64().unwrap_or(50) as usize);
                let rows: Vec<Value> = (from..end).map(|at| chat.row(at, at + 1)).collect();
                json!({"rows": rows, "more": from > 0, "at": at})
            }
            _ => {
                let turns = &named().unwrap().turns;
                let found = turns.iter().rposition(|turn| match params["key"].as_u64() {
                    Some(key) => turn.key + 1 == key,
                    None => Some(turn.ts_ms) <= params["until_ms"].as_i64(),
                });
                json!({"row": found.map(|at| named().unwrap().row(at, at + 1))})
            }
        }
    }
}

impl Fleet {
    fn new(chats: Vec<Chat>) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            chats,
            fails: HashMap::new(),
            hung: Arc::default(),
            bound: Duration::from_secs(3600),
            unlisted: false,
            keeps_none: false,
            away: false,
            log: MessageLog::default(),
        }))
    }

    fn answer(fleet: &Mutex<Self>, method: &str, params: &Value) -> Reply {
        let ok = Reply::Ok;
        let mut held = fleet.lock().unwrap();
        let named = |key: &str| held.chats.iter().find(|chat| chat.conversation() == key);
        let away = held.away;
        let there = |chat: &&Chat| !away || chat.worker.is_none();
        match method {
            "list_agents" => {
                let live = held.chats.iter().filter(there).filter(|chat| chat.live);
                ok(json!({"agents": live.map(Chat::entry).collect::<Vec<_>>()}))
            }
            "list_history" => {
                let entries: Vec<Value> = match params["conversation_key"].as_str() {
                    Some(key) => {
                        let chat = named(key).cloned();
                        let (hung, until) = (held.hung.clone(), Instant::now() + held.bound);
                        drop(held);
                        if chat.as_ref().is_some_and(|chat| chat.worker.is_some()) {
                            while hung.load(Ordering::Acquire) {
                                if Instant::now() > until {
                                    return Reply::Err("worker_unreachable: no answer".into());
                                }
                                thread::sleep(Duration::from_millis(10));
                            }
                        }
                        chat.iter().map(Chat::entry).collect()
                    }
                    None if params["conversation_keys"].is_array() => Vec::new(),
                    None => held.chats.iter().filter(there).map(Chat::entry).collect(),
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
                let limit = params["limit"].as_u64().unwrap_or(60) as usize;
                match held.fails.get(&chat.number) {
                    Some(error) => Reply::Err((*error).into()),
                    None => ok(json!({"supported": true,
                        "messages": chat.transcript(limit, params["before_ms"].as_i64())})),
                }
            }
            "read_agent_messages" | "prepare_agent_messages" => {
                let id = params["id"].as_str().unwrap_or_default();
                let chat = held
                    .chats
                    .iter()
                    .find(|chat| id == format!("agent-{}", chat.number))
                    .unwrap();
                let mut messages = params["cursor"]
                    .as_str()
                    .map(|cursor| chat.replies(cursor))
                    .unwrap_or_default();
                // As many as one answer brings.
                let more = messages.len() > 64;
                messages.truncate(64);
                let read = match messages.last() {
                    Some(last) if more => last["record"]["key"].as_u64().unwrap() + 1,
                    _ => chat.turns.len() as u64,
                };
                ok(
                    json!({"id": id, "cursor": format!("c{read}"), "supported": true,
                       "has_more": more, "reset": false, "untrusted": true, "messages": messages}),
                )
            }
            "send_message" => {
                let id = params["id"].as_str().unwrap_or_default();
                let text = params["text"].as_str().unwrap_or_default();
                let mut chats = held.chats.iter_mut();
                let chat = chats.find(|chat| id == format!("agent-{}", chat.number));
                let chat = chat.unwrap();
                chat.say(true, text);
                let turn = chat.turns.last().unwrap();
                ok(json!({"id": id, "submitted": true, "completed": false,
                    "row": {"source": turn.source(), "ts_ms": turn.ts_ms}}))
            }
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
            "harnesses" => {
                let mut listed = harnesses();
                if held.keeps_none {
                    let mut listed = listed.as_array_mut().unwrap().iter_mut();
                    let claude = listed.find(|harness| harness["id"] == "claude").unwrap();
                    let can = claude["capabilities"].as_array_mut().unwrap();
                    can.retain(|can| can != "transcripts");
                }
                if held.unlisted {
                    let listed = listed.as_array_mut().unwrap();
                    listed.retain(|harness| harness["id"] != "claude");
                }
                ok(json!({ "harnesses": listed }))
            }
            "launch_options" => ok(json!({"default_provider": "claude",
                "ephemeral_after_ms": 1_800_000, "master_start": false,
                "providers": [{"provider": "claude"}]})),
            "report_health" | "report_shown" | "set_actions" | "set_services" => ok(json!({})),
            "chat_log" | "chat_log_chats" | "chat_log_changes" | "chat_log_page"
            | "chat_log_row"
                if !held.log.keeps.is_empty() =>
            {
                let Fleet { log, chats, .. } = &mut *held;
                ok(log.answer(chats, method, params))
            }
            "service_call" => Reply::Err("service_unknown: no service speech".into()),
            _ => Reply::Err(format!("Unknown method {method}")),
        }
    }
}

/// The plugin with `fleet`'s chats on record from before it started, and its worker.
struct Restarted<P = Plugin> {
    plugin: P,
    worker: Arc<Worker>,
    fleet: Arc<Mutex<Fleet>>,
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
    let start = |directory| Plugin::start(directory, None, None);
    restarted_as(fleet, unread, active_ms, start)
}

/// As [`restarted`], `start` starting the plugin over its folder.
fn restarted_as<P>(
    fleet: &Arc<Mutex<Fleet>>,
    unread: &[usize],
    active_ms: impl Fn(usize) -> i64,
    start: impl FnOnce(tempfile::TempDir) -> P,
) -> Restarted<P> {
    let chats = fleet.lock().unwrap().chats.clone();
    let (directory, folder) = state();
    let first = Fleet::new(vec![Chat {
        live: true,
        worker: None,
        turns: vec![turn(chats[0].number, 0)],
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
        plugin: start(next),
        worker,
        fleet: fleet.clone(),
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
        topic["cursor"] = json!(format!("c{}", chat.turns.len()));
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

    /// The worker says that a chat's transcript grew.
    fn wrote(&self, chat: usize) {
        let process = self.fleet.lock().unwrap().chats[chat].process();
        let event = json!({"kind": "transcript", "process_key": process});
        self.worker.event(event);
    }

    /// The worker says that its message log has something new.
    fn logged(&self) {
        self.worker.event(json!({"kind": "chat_log", "worker": ""}));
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

/// The `at`th message of chat `number`'s, long ago.
fn turn(number: usize, at: usize) -> Turn {
    Turn {
        owner: at.is_multiple_of(2),
        text: format!("Chat {number} message {at}: {}", "word ".repeat(60)),
        ts_ms: 1_700_000_000_000 + (number * 1_000_000 + at * 1000) as i64,
        key: at as u64,
    }
}

fn chats(exited: usize, live: usize, messages: usize) -> Vec<Chat> {
    (0..exited + live)
        .map(|number| Chat {
            number,
            live: number >= exited,
            turns: (0..messages).map(|at| turn(number, at)).collect(),
            runs: 0,
            worker: None,
            nested: false,
        })
        .collect()
}

/// How long the plugin waits before each read of a chat nobody asked for; its router looks
/// around often.
fn rest(wait: Duration) {
    let wait = wait.as_millis().to_string();
    // SAFETY: this test's own process, before any other thread reads its environment.
    unsafe {
        std::env::set_var("VENDETTA_TEST_HISTORY_REST_MS", wait);
        std::env::set_var("VENDETTA_TEST_ROUTER_REST_MS", "50");
    }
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
    nothing_extra(|chat| chat.listed(0));
}

/// The same for an app of 0.3.0, which lists texts alone.
#[test]
fn an_older_app_that_is_up_to_date_gets_nothing_extra() {
    nothing_extra(|chat| chat.known(0));
}

fn nothing_extra(known: impl Fn(&Chat) -> Vec<String>) {
    rest(Duration::from_secs(3600));
    let all = chats(60, 3, 30);
    let fleet = Fleet::new(all.clone());
    let app = restarted(&fleet, &[7], active(&[9]));
    let mut socket = app.resume(all.iter().flat_map(known).collect());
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
    rest(Duration::from_secs(3600));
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
    let failing = |text: &String| text.starts_with("Chat 1") || text.starts_with("Chat 3");
    assert!(!texts(&snapshot).iter().any(failing));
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
    let snapshot = next(&mut socket);
    wait_for("the chats are read", || {
        [4, 6, 7]
            .iter()
            .all(|chat| app.history(*chat).is_null())
            .then_some(())
    });
    // A pong may overtake them: only their arrival says that they were sent.
    let mut seen = Vec::new();
    for chat in [4, 6, 7] {
        let newest = fleet.lock().unwrap().chats[chat].newest();
        let there = |frame: &Value| texts(frame).iter().any(|text| text.starts_with(&newest));
        if !there(&snapshot) {
            socket.until(&mut seen, "its messages", there);
        }
    }
    let read = app.read();
    for _ in 0..2 {
        app.worker.cut();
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

/// A chat last said to have no history, or to be gone, is read once the worker's connection is
/// back: an owner's Retry that met the end of a read, and a conversation nothing listed for a
/// moment, leave no chat empty for good.
#[test]
fn a_chat_without_a_history_is_read_again_after_a_lost_connection() {
    rest(Duration::from_millis(30));
    let fleet = Fleet::new(chats(3, 1, 0));
    let app = restarted(&fleet, &[], active(&[0, 1]));
    let ticked = || {
        let listed = app.worker.called("list_agents").len();
        wait_for("the router goes on", || {
            app.worker.emit("agents");
            (app.worker.called("list_agents").len() > listed + 2).then_some(())
        });
    };
    wait_for("the chats are read", || {
        [0, 1]
            .iter()
            .all(|chat| app.history(*chat).is_null())
            .then_some(())
    });
    {
        let mut hub = app.plugin.fixture.hub.lock();
        let (retried, gone) = (&app.topics[&0], &app.topics[&1]);
        hub.set_history_failed(retried, true);
        assert!(hub.retry_history(retried));
        hub.set_history_read(retried);
        hub.set_history_missing(gone);
    }
    ticked();
    // Nothing tells the router: its connection is cut first.
    for chat in [0, 1] {
        let mut fleet = fleet.lock().unwrap();
        fleet.chats[chat].say(false, &format!("Chat {chat} went on"));
    }
    app.worker.cut();
    for chat in [0, 1] {
        wait_for("the chat shows what it said", || {
            let hub = app.plugin.fixture.hub.lock();
            let messages = hub.messages.get(&Some(app.topics[&chat].clone()))?;
            messages
                .iter()
                .any(|message| message.text.ends_with("went on"))
                .then_some(())
        });
    }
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

/// An answer that never came says its worker is away: none of its other chats is tried as well.
#[test]
fn a_worker_that_leaves_a_read_unanswered_is_away_for_all_its_chats() {
    let mut all = chats(12, 1, 4);
    for chat in &mut all[..6] {
        chat.worker = Some(WORKER);
    }
    let fleet = Fleet::new(all);
    let cut = "worker_uncertain: the link ended; it may have run";
    fleet.lock().unwrap().fails = (0..6).map(|chat| (chat, cut)).collect();
    let app = restarted(&fleet, &[], active(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]));
    wait_for("the other chats are read", || {
        (6..13)
            .all(|chat| app.history(chat).is_null())
            .then_some(())
    });
    let tried = app.read().into_iter().filter(|chat| *chat < 6).count();
    assert_eq!(tried, 1);
}

/// Counts of `texts` that begin with `chat`'s name.
fn of(chat: usize, texts: &[String]) -> usize {
    let begins = format!("Chat {chat} ");
    texts
        .iter()
        .filter(|text| text.starts_with(&begins))
        .count()
}

/// Every frame up to its own answer.
fn settled(socket: &mut Client) -> Vec<Value> {
    let mut seen = Vec::new();
    write(socket, json!({"type": "ping"}));
    socket.until(&mut seen, "pong", |frame| frame["type"] == "pong");
    seen
}

/// Whatever names a chat opens it: an app that shows one beside a page, or in the chooser,
/// says no more than that it read it, or asks for its commands.
#[test]
fn any_frame_that_names_a_chat_reads_it() {
    rest(Duration::from_secs(3600));
    let frames: [fn(&str) -> Value; 4] = [
        |topic| json!({"type": "read", "topic": topic, "upto": "1"}),
        |topic| {
            json!({"type": "agents", "request": "r1", "action": "commands",
                   "args": {"topic": topic}})
        },
        |topic| json!({"type": "older", "request": "r2", "topic": topic, "before": ""}),
        |topic| json!({"type": "retry_history", "topic": topic}),
    ];
    let fleet = Fleet::new(chats(6, 1, 30));
    let app = restarted(&fleet, &[], active(&[]));
    let mut socket = app.resume(Vec::new());
    next(&mut socket);
    for (chat, frame) in frames.iter().enumerate() {
        write(&mut socket, frame(&app.topics[&chat]));
        let mut seen = Vec::new();
        let shown = socket.until(&mut seen, "the chat it names", |frame| {
            of(chat, &texts(frame)) > 0
        });
        assert_eq!(texts(&shown).len(), 30, "of chat {chat}");
    }
    assert!(!app.read().contains(&5));
}

/// The chats nobody opens are read one at a time, after all others; an app gets the newest
/// message of each it lacks, and the rest once it opens the chat.
/// Chats said to be gone while nothing listed them: the one an app opens is read before the rest.
#[test]
fn an_opened_chat_that_was_said_to_be_gone_is_read_first() {
    rest(Duration::from_millis(20));
    // SAFETY: nextest runs each test in its own process.
    unsafe { std::env::set_var("VENDETTA_TEST_HISTORY_AWAY_MS", "50") };
    let mut all = chats(8, 0, 1);
    // One computer's, which are read one by one.
    for chat in &mut all {
        chat.worker = Some(WORKER);
    }
    let fleet = Fleet::new(all);
    let app = restarted(&fleet, &[], active(&[]));
    wait_for("the chats are read", || {
        (0..8).all(|chat| app.history(chat).is_null()).then_some(())
    });
    let mut socket = app.resume(Vec::new());
    for topic in app.topics.values() {
        let mut hub = app.plugin.fixture.hub.lock();
        hub.drop_messages(topic);
        hub.set_history_missing(topic);
    }
    let before = app.read().len();
    let asked = || {
        let calls = app.worker.called("list_history").into_iter();
        let keys =
            calls.filter_map(|params| params["conversation_key"].as_str().map(str::to_owned));
        keys.collect::<Vec<_>>()
    };
    let asked_before = asked().len();
    let hung = fleet.lock().unwrap().hung.clone();
    hung.store(true, Ordering::Release);
    app.worker.cut();
    let key = wait_for("the new router reads one", || {
        asked().get(asked_before).cloned()
    });
    let chats = fleet.lock().unwrap().chats.clone();
    let first = chats.iter().position(|chat| chat.conversation() == key);
    let first = first.unwrap();
    // They are read from one end to the other.
    let opened = if first == 0 { 7 } else { 0 };
    assert_eq!(app.history(opened), "missing");
    app.open(&mut socket, opened);
    wait_for("the opened one says that it is read", || {
        (app.history(opened) == "retrying").then_some(())
    });
    hung.store(false, Ordering::Release);
    wait_for("all are read again", || {
        (app.read().len() >= before + 8).then_some(())
    });
    assert_eq!(app.read()[before..before + 2], [first, opened]);
}

#[test]
fn chats_nobody_opens_are_read_last_and_send_their_newest_message() {
    rest(Duration::from_millis(50));
    let all = chats(8, 1, 30);
    let fleet = Fleet::new(all.clone());
    let app = restarted(&fleet, &[], active(&[5]));
    let mut socket = app.resume(all[..4].iter().flat_map(|chat| chat.known(0)).collect());
    let mut seen = vec![next(&mut socket)];
    wait_for("every chat is read", || {
        (0..9).all(|chat| app.history(chat).is_null()).then_some(())
    });
    assert!([[5, 8], [8, 5]].contains(&[app.read()[0], app.read()[1]]));
    seen.extend(settled(&mut socket));
    let got: Vec<String> = seen.iter().flat_map(texts).collect();
    let counts: Vec<usize> = (0..9).map(|chat| of(chat, &got)).collect();
    // Of the running one's too: it did nothing lately.
    assert_eq!(
        [&counts[..5], &counts[6..]],
        [&[0, 0, 0, 0, 1][..], &[1, 1, 1]]
    );
    // As a snapshot carries it, or as it is read.
    assert!(counts[5] >= 20);
    assert!(got.iter().any(|text| text.starts_with(&all[4].newest())));
    app.open(&mut socket, 4);
    let mut seen = Vec::new();
    let whole = socket.until(&mut seen, "the whole chat", |frame| {
        of(4, &texts(frame)) > 1
    });
    assert_eq!(texts(&whole).len(), 29);
    // Read whole once, it is not read again.
    app.open(&mut socket, 4);
    settled(&mut socket);
    assert_eq!(app.read().iter().filter(|chat| **chat == 4).count(), 2);
}

/// A chat whose agent was resumed, given a turn and left while the plugin, or another worker,
/// was out of reach is read again once it is back.
#[test]
fn an_exited_chat_with_a_turn_during_an_outage_is_read_again() {
    rest(Duration::from_secs(3600));
    let mut all = chats(4, 1, 4);
    all[1].worker = Some(WORKER);
    let fleet = Fleet::new(all);
    let app = restarted(&fleet, &[], active(&[0, 1, 2]));
    let mut socket = app.resume(Vec::new());
    next(&mut socket);
    wait_for("the chats are read", || {
        [0, 1, 2, 4]
            .iter()
            .all(|chat| app.history(*chat).is_null())
            .then_some(())
    });
    settled(&mut socket);
    let read = app.read().len();
    // The plugin's own link: the turn is there as it is back.
    {
        let mut fleet = fleet.lock().unwrap();
        fleet.chats[0].say(true, "Chat 0 asked meanwhile");
        fleet.chats[0].say(false, "Chat 0 answered meanwhile");
    }
    app.worker.cut();
    let mut seen = Vec::new();
    let told = |frame: &Value| texts(frame).iter().any(|text| text.contains("answered"));
    let frame = socket.until(&mut seen, "the turn", told);
    assert_eq!(
        texts(&frame),
        ["Chat 0 asked meanwhile", "Chat 0 answered meanwhile"]
    );
    // Another worker's: this plugin's own connection goes on.
    fleet.lock().unwrap().chats[1].say(false, "Chat 1 answered meanwhile");
    app.worker.emit("history");
    app.worker.emit("agents");
    let frame = socket.until(&mut seen, "the other's turn", told);
    assert_eq!(texts(&frame), ["Chat 1 answered meanwhile"]);
    assert_eq!(app.read().len(), read + 2, "{:?}", app.read());
}

/// A Retry while the chat is read changes nothing: it stays unread until it was read.
#[test]
fn a_retry_during_a_read_never_makes_a_chat_look_empty() {
    rest(Duration::from_secs(3600));
    let mut all = chats(1, 1, 4);
    all[0].worker = Some(WORKER);
    let fleet = Fleet::new(all);
    let hung = fleet.lock().unwrap().hung.clone();
    hung.store(true, Ordering::Release);
    let app = restarted(&fleet, &[], active(&[]));
    let mut socket = app.resume(Vec::new());
    next(&mut socket);
    let retry = json!({"type": "retry_history", "topic": app.topics[&0]});
    app.open(&mut socket, 0);
    let listed = || {
        let listed = app.worker.called("list_history");
        let of = |params: &&Value| !params["conversation_key"].is_null();
        listed.iter().filter(of).count()
    };
    wait_for("the chat is being read", || (listed() > 0).then_some(()));
    // As the owner's Retry on one that failed just before it was read again.
    app.plugin
        .fixture
        .hub
        .lock()
        .set_history_failed(&app.topics[&0], true);
    write(&mut socket, retry);
    let mut seen = settled(&mut socket);
    for _ in 0..3 {
        app.worker.emit("agents");
        // sleep-ok: a window in which the chat may not change
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(app.history(0), "retrying");
    hung.store(false, Ordering::Release);
    let shown = socket.until(&mut seen, "its messages", |frame| of(0, &texts(frame)) > 0);
    assert_eq!(texts(&shown).len(), 4);
}

/// A chat whose harness is not listed yet, as its worker is not there, is unread, not empty.
#[test]
fn a_chat_whose_harness_is_not_listed_yet_stays_unread() {
    rest(Duration::from_millis(20));
    let fleet = Fleet::new(chats(2, 0, 4));
    fleet.lock().unwrap().unlisted = true;
    let app = restarted(&fleet, &[], active(&[0, 1]));
    let mut socket = app.resume(Vec::new());
    next(&mut socket);
    app.open(&mut socket, 0);
    wait_for("the router goes on", || {
        app.worker.emit("agents");
        (app.worker.called("list_agents").len() > 4).then_some(())
    });
    assert_eq!([app.history(0), app.history(1)], ["retrying", "retrying"]);
    fleet.lock().unwrap().unlisted = false;
    app.worker.emit("harnesses");
    wait_for("both are read", || {
        [0, 1]
            .iter()
            .all(|chat| app.history(*chat).is_null())
            .then_some(())
    });
}

/// One whose harness, listed only later, keeps no transcripts has none to load.
#[test]
fn a_chat_whose_harness_turns_out_to_keep_no_transcripts_is_not_loading() {
    rest(Duration::from_millis(20));
    let fleet = Fleet::new(chats(3, 0, 0));
    fleet.lock().unwrap().unlisted = true;
    // One is waited for with the recent ones, the others with the rest.
    let app = restarted(&fleet, &[], active(&[0]));
    wait_for("the router goes on", || {
        app.worker.emit("agents");
        (app.worker.called("list_agents").len() > 4).then_some(())
    });
    assert!((0..3).all(|chat| app.history(chat) == "retrying"));
    {
        let mut fleet = fleet.lock().unwrap();
        (fleet.unlisted, fleet.keeps_none) = (false, true);
    }
    app.worker.emit("harnesses");
    wait_for("none says it is loading", || {
        (0..3).all(|chat| app.history(chat).is_null()).then_some(())
    });
}

/// The same words typed again in a terminal reach an app that holds them already, each time.
#[test]
fn a_prompt_typed_again_reaches_the_apps_each_time() {
    rest(Duration::from_secs(3600));
    let mut all = chats(0, 1, 2);
    all[0].say(true, "continue");
    let fleet = Fleet::new(all.clone());
    for known in [all[0].listed(0), all[0].known(0)] {
        let app = restarted(&fleet, &[], active(&[]));
        let mut socket = app.resume(known);
        next(&mut socket);
        wait_for("the chat is read", || {
            app.history(0).is_null().then_some(())
        });
        for _ in 0..2 {
            {
                let chat = &mut fleet.lock().unwrap().chats[0];
                chat.say(true, "continue");
                chat.say(false, "Done.");
            }
            app.worker.emit("agents");
            app.wrote(0);
            let again = |frame: &Value| texts(frame) == ["continue"];
            socket.until(&mut Vec::new(), "the prompt", again);
        }
    }
}

/// A prompt that could not be read as its reply came is read later, though its agent ended and
/// the connection was lost since.
#[test]
fn a_prompt_that_could_not_be_read_is_read_later() {
    rest(Duration::from_secs(3600));
    let fleet = Fleet::new(chats(0, 1, 2));
    let app = restarted(&fleet, &[], active(&[]));
    let mut socket = app.resume(Vec::new());
    wait_for("the chat is read", || {
        app.history(0).is_null().then_some(())
    });
    {
        let mut fleet = fleet.lock().unwrap();
        fleet.fails.insert(0, "Transcript is busy");
        fleet.chats[0].say(true, "Typed");
        fleet.chats[0].say(false, "Answered");
    }
    app.wrote(0);
    let mut seen = Vec::new();
    let says =
        |text: &'static str| move |frame: &Value| texts(frame).iter().any(|said| said == text);
    socket.until(&mut seen, "the reply", says("Answered"));
    {
        let mut fleet = fleet.lock().unwrap();
        fleet.fails.clear();
        fleet.chats[0].live = false;
    }
    app.worker.cut();
    socket.until(&mut seen, "the prompt", says("Typed"));
}

/// An app that misses more than one read, or a snapshot, brings gets all of it: what a chat
/// holds comes at once, and what is before that in pages down to what the app holds.
#[test]
fn an_app_far_behind_gets_every_message() {
    rest(Duration::from_secs(3600));
    let fleet = Fleet::new(chats(1, 1, 10));
    let mut app = restarted(&fleet, &[], active(&[]));
    let mut phone = Phone::new("behind");
    phone.connect(&app);
    for chat in [0, 1] {
        phone.open(&app.topics[&chat]);
        wait_for("the chats are read", || {
            phone.settle();
            (phone.shows(&app.topics[&chat]).len() == 10).then_some(())
        });
    }
    phone.leave();
    for chat in &mut fleet.lock().unwrap().chats {
        for at in 0..500 {
            chat.say(at % 2 == 0, &format!("Meanwhile {at}"));
        }
    }
    app.plugin = app.plugin.restarted();
    phone.connect(&app);
    for chat in [0, 1] {
        phone.open(&app.topics[&chat]);
        // Without the owner scrolling.
        wait_for("everything is there", || {
            phone.settle();
            (phone.shows(&app.topics[&chat]).len() == 510).then_some(())
        });
    }
}

/// An app as its kit keeps it: online over one connection at a time, asking for what the kit
/// says to ask for.
struct Phone {
    name: &'static str,
    chat: vendetta_kit::chat::Chat,
    /// What it has of the message log.
    book: LogBook,
    socket: Option<Client>,
    asked: usize,
    /// What it was told and asked, for a walk that fails.
    trace: Vec<String>,
}

impl Phone {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            chat: vendetta_kit::chat::Chat::new(),
            book: LogBook::default(),
            socket: None,
            asked: 0,
            trace: Vec::new(),
        }
    }

    fn connect(&mut self, app: &Restarted) {
        let state = &self.chat.state;
        let (epoch, cursor) = (state.epoch.clone(), state.seq.to_string());
        let known = self.chat.known_keys(vendetta_kit::chat::KNOWN_KEYS);
        let mut socket = connect(&app.plugin.fixture);
        write(
            &mut socket,
            json!({"type": "hello", "token": app.token, "epoch": epoch, "cursor": cursor,
                   "known": known}),
        );
        let first = next(&mut socket);
        assert!(["snapshot", "welcome"].contains(&first["type"].as_str().unwrap()));
        self.socket = Some(socket);
        self.book.connected();
        for chat in app.topics.values() {
            self.trace.push(format!("{chat} connects"));
        }
        self.take(&first);
    }

    fn leave(&mut self) {
        self.socket = None;
        self.book.disconnected();
    }

    fn send(&mut self, frame: Value) {
        if let Some(socket) = &mut self.socket {
            write(socket, frame);
        }
    }

    fn note(&mut self, frame: &Value) {
        if frame["type"] == "outcome" {
            let chat = frame["topic"].as_str().unwrap_or_default();
            self.trace.push(format!("{chat} {frame}"));
        }
        if frame["type"] == "topic" {
            let (topic, history) = (&frame["topic"], &frame["topic"]["history"]);
            let chat = topic["id"].as_str().unwrap_or_default();
            self.trace
                .push(format!("{chat} is {} history {history}", topic["state"]));
        }
        let mut chats: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        let lone = [frame["message"].clone()];
        let messages = frame["messages"]
            .as_array()
            .map_or(&lone[..], Vec::as_slice);
        for message in messages.iter().filter(|message| message.is_object()) {
            let told = chats.entry(message["topic"].as_str().unwrap_or_default());
            told.or_default()
                .push(message["text"].as_str().unwrap_or_default());
            if message["from"] == "owner" && message["history"].is_null() {
                let chat = message["topic"].as_str().unwrap_or_default();
                let told = format!(
                    "{chat} live {} {} {}",
                    message["id"], message["text"], message["outcome"]
                );
                self.trace.push(told);
            }
        }
        let flags = ["catch_up", "between", "older", "joined", "more", "before"];
        let flags: Vec<String> = flags
            .iter()
            .filter(|flag| !frame[*flag].is_null())
            .map(|flag| format!("{flag}={}", frame[*flag]))
            .collect();
        for (chat, told) in chats {
            self.trace.push(format!(
                "{chat} {} {} of {}, {:?} to {:?}",
                frame["type"],
                flags.join(" "),
                told.len(),
                told.first(),
                told.last()
            ));
        }
    }

    fn take(&mut self, frame: &Value) {
        use vendetta_kit::chat::Effect;
        self.note(frame);
        let request = frame["request"].as_str().unwrap_or_default();
        match frame["type"].as_str() {
            Some("log") => self.book.told(frame["worker"].as_str()),
            Some("log_result") if frame["ok"] == true => {
                self.book.answered(request, &frame["value"].to_string());
            }
            Some("log_result") => drop(self.book.failed(request, None)),
            _ => {}
        }
        for effect in self.chat.apply(frame) {
            match effect {
                Effect::Older { topic, before } => self.older(topic, before),
                Effect::GetMessage { topic, id } => {
                    self.send(json!({"type": "get_message", "topic": topic, "id": id}));
                }
                _ => {}
            }
        }
    }

    fn older(&mut self, topic: Option<String>, before: String) {
        self.asked += 1;
        let request = format!("older-{}", self.asked);
        let chat = topic.as_deref().unwrap_or_default();
        self.trace.push(format!("{chat} asks before {before}"));
        self.send(json!({"type": "older", "request": request, "topic": topic, "before": before}));
    }

    /// Applies what has come.
    fn settle(&mut self) {
        let Some(socket) = &mut self.socket else {
            return;
        };
        for frame in settled(socket) {
            self.take(&frame);
        }
        for ask in self.book.asks() {
            self.send(
                json!({"type": "log", "request": ask.id, "action": ask.action,
                "args": ask.args}),
            );
        }
    }

    /// What a chat of the log draws of its conversation, up to its start; none while it is read.
    fn draws(&mut self, topic: &str) -> Option<Vec<(bool, String)>> {
        let log = self.chat.log_of(Some(topic))?.clone();
        self.book.open(&log.worker, &log.chat);
        let now = crate::app_devices::now_ms();
        self.chat.draw_logged(topic, &mut self.book, now);
        let stand = self.book.stand(&log.worker, &log.chat);
        if stand.more {
            self.book.older(&log.worker, &log.chat);
        }
        let drawn = self.chat.drawn(topic).iter();
        let drawn = drawn.filter(|message| !message.is_status() && !refused(message));
        (stand.read && !stand.more).then(|| {
            drawn
                .filter(|message| !message.text.starts_with("Agent resumed"))
                .map(|message| (message.from == wire::Sender::Owner, message.text.clone()))
                .collect()
        })
    }

    fn open(&mut self, topic: &str) {
        self.send(json!({"type": "presence", "foreground": true, "topic": topic}));
    }

    /// The owner writes `text` in a chat.
    fn write(&mut self, topic: &str, id: &str, text: &str) {
        let outgoing = json!({"topic": topic, "ts": crate::app_devices::now_ms(), "text": text});
        self.chat.add_outgoing(id, &outgoing);
        self.send(json!({"type": "send", "client_id": id, "topic": topic, "text": text}));
    }

    /// What a chat shows of its conversation, oldest first; not what the app itself says.
    fn shows(&self, topic: &str) -> Vec<(bool, String)> {
        let messages = self.chat.list(topic).iter();
        messages
            .filter(|message| !message.text.starts_with("Agent resumed") && !refused(message))
            .map(|message| (message.from == wire::Sender::Owner, message.text.clone()))
            .collect()
    }
}

fn refused(message: &vendetta_kit::models::Message) -> bool {
    use vendetta_kit::models::Delivery;
    matches!(
        message.delivery,
        Some(Delivery::Rejected | Delivery::Failed)
    )
}

impl Restarted {
    /// What the server holds of a chat, for a walk that fails.
    fn held(&self, chat: usize) -> String {
        let mut state = self.plugin.fixture.hub.lock();
        let pages = state.wanted_pages().len();
        let messages = state.messages.get(&Some(self.topics[&chat].clone()));
        let messages = messages.into_iter().flatten().map(|message| {
            let kind = if message.history { "entry" } else { "live" };
            let of = message.copy_of.as_deref().unwrap_or_default();
            format!("{kind} {} {:?} {of}", message.id, message.text)
        });
        let messages = messages.collect::<Vec<_>>().join("; ");

        let read = self.worker.called("read_agent_history");
        let read = &read[read.len().saturating_sub(4)..];
        format!("{pages} pages wanted, last read {read:?}: {messages}")
    }
}

/// Numbers that look random, the same for a seed.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % sides as u64) as usize
    }

    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.roll(of.len())]
    }
}

/// Texts sorted, to compare how often each is there.
fn counted(mut texts: Vec<(bool, String)>) -> Vec<(bool, String)> {
    texts.sort();
    texts
}

/// One walk: `steps` random events, then calm, and every app has every message exactly once. In
/// most, some chats are in the message log, which others join, and which can't be read at times.
fn walk(seed: u64, steps: usize) {
    let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut log: Vec<String> = Vec::new();
    let mut all = chats(4, 3, 0);
    for chat in &mut all {
        // Some longer than a page, some than what a chat keeps in memory; much of it repeats.
        let length = dice.pick(&[0, 3, 25, 70, 130]);
        for at in 0..length {
            let mut turn = turn(chat.number, at);
            turn.text = match dice.roll(3) {
                0 => dice.pick(&["continue", "yes", "Done."]).into(),
                _ => format!("Chat {} message {at}", chat.number),
            };
            chat.turns.push(turn);
        }
    }
    all[1].worker = Some(WORKER);
    all[5].worker = Some(WORKER);
    let count = all.len();
    let fleet = Fleet::new(all);
    fleet.lock().unwrap().bound = Duration::from_millis(200);
    let hung = fleet.lock().unwrap().hung.clone();
    let has_log = !seed.is_multiple_of(3);
    if has_log {
        fleet.lock().unwrap().log.keeps = [0, 4].into();
    }
    let now = crate::app_devices::now_ms();
    let recent = dice.roll(2) == 0;
    let mut app = restarted(&fleet, &[2], |chat| {
        if recent && chat < 2 {
            now - 60_000
        } else {
            now - 30 * DAY
        }
    });
    let mut phones = [Phone::new("kept"), Phone::new("often away")];
    phones[0].connect(&app);
    let mut said = 0;
    for step in 0..steps {
        let chat = dice.roll(count);
        let topic = app.topics[&chat].clone();
        let event = dice.roll(if has_log { 18 } else { 15 });
        log.push(format!("{step}: event {event} chat {chat}"));
        match event {
            // A turn typed in the terminal, of an agent running or resumed and left.
            0..=2 => {
                let mut fleet = fleet.lock().unwrap();
                // Once in a while more than one page brings.
                let turns = [1, 2, 1, 2, 1, 2, 45][dice.roll(7)];
                for _ in 0..turns {
                    said += 1;
                    let text = match dice.roll(3) {
                        0 => "continue".to_owned(),
                        _ => format!("Asked {said}"),
                    };
                    fleet.chats[chat].say(true, &text);
                    let text = match dice.roll(3) {
                        0 => "Done.".to_owned(),
                        _ => format!("Answered {said}"),
                    };
                    fleet.chats[chat].say(false, &text);
                }
                drop(fleet);
                app.worker.emit("agents");
                app.worker.emit("history");
                app.logged();
                app.wrote(chat);
            }
            // One written in an app.
            3 => {
                let live = fleet.lock().unwrap().chats[chat].live;
                let phone = &mut phones[0];
                phone.settle();
                if live && phone.socket.is_some() && !hung.load(Ordering::Acquire) {
                    said += 1;
                    let text = match dice.roll(2) {
                        0 => "continue".to_owned(),
                        _ => format!("Asked {said}"),
                    };
                    let turns = || fleet.lock().unwrap().chats[chat].turns.len();
                    let before = turns();
                    let id = format!("c{said}");
                    phone.write(&topic, &id, &text);
                    // Refused, as the agent just ended or is another now, it is no message.
                    let taken = wait_for("the agent has the prompt", || {
                        phone.settle();
                        let refused = phone.chat.find_local(&id).is_some_and(refused);
                        (turns() > before)
                            .then_some(true)
                            .or(refused.then_some(false))
                    });
                    if taken {
                        fleet.lock().unwrap().chats[chat].say(false, "Done.");
                    }
                    app.logged();
                    app.worker.emit("agents");
                    app.worker.emit("history");
                }
            }
            4 | 12 => app.worker.cut(),
            5 => {
                for phone in &mut phones {
                    phone.leave();
                }
                app.plugin = app.plugin.restarted();
                if dice.roll(3) > 0 {
                    phones[0].connect(&app);
                }
            }
            6 | 13 => {
                let phone = &mut phones[usize::from(event == 6)];
                match phone.socket.is_some() {
                    true => phone.leave(),
                    false => phone.connect(&app),
                }
            }
            7 => phones[dice.roll(2)].open(&topic),
            8 => phones[0].send(json!({"type": "retry_history", "topic": topic})),
            9 => {
                let mut fleet = fleet.lock().unwrap();
                if fleet.fails.remove(&chat).is_none() {
                    fleet.fails.insert(chat, "Transcript is busy");
                }
            }
            // The other worker hangs, or answers again; its agents are gone and back with it.
            10 => {
                hung.fetch_xor(true, Ordering::AcqRel);
                app.worker.emit("agents");
                app.worker.emit("history");
            }
            // An agent is resumed, or ends.
            14 => {
                let mut fleet = fleet.lock().unwrap();
                let chat = &mut fleet.chats[chat];
                chat.live = !chat.live;
                chat.runs += usize::from(chat.live);
                drop(fleet);
                app.worker.emit("agents");
                app.worker.emit("history");
            }
            15 => {
                let failed = &mut fleet.lock().unwrap().log.fails;
                *failed = !*failed;
                app.worker.emit("resync");
            }
            // The log has another chat; the other worker's are never in it.
            16 if ![1, 5].contains(&chat) => {
                fleet.lock().unwrap().log.keeps.insert(chat);
                app.worker.emit("resync");
            }
            // sleep-ok: a pause of the walk, after which nothing is expected
            _ => thread::sleep(Duration::from_millis(dice.roll(150) as u64)),
        }
        for phone in &mut phones {
            phone.settle();
            // As an app that shows the chat draws it, each time something came.
            if has_log {
                phone.draws(&topic);
            }
        }
    }
    // Calm: everything answers, and each app opens each chat, and scrolls to its start.
    {
        let mut fleet = fleet.lock().unwrap();
        fleet.fails.clear();
        fleet.log.fails = false;
    }
    hung.store(false, Ordering::Release);
    app.worker.emit("agents");
    app.worker.emit("history");
    app.worker.emit("resync");
    let mut fresh = Phone::new("new");
    fresh.connect(&app);
    for phone in &mut phones {
        if phone.socket.is_none() {
            phone.connect(&app);
        }
    }
    let [kept, away] = phones;
    let mut phones = [kept, away, fresh];
    let keeps = fleet.lock().unwrap().log.keeps.clone();
    for phone in &mut phones {
        for &chat in &keeps {
            draws_all(
                &app,
                phone,
                chat,
                &format!("seed {seed}\n{}", log.join("\n")),
            );
        }
    }
    // Each chat is drawn from its messages from now on.
    if has_log {
        fleet.lock().unwrap().log.fails = true;
        app.worker.emit("resync");
        wait_for("no chat names a log", || {
            let snapshot = app.plugin.fixture.hub.lock().snapshot_json();
            let mut topics = snapshot["topics"].as_array().unwrap().iter();
            topics.all(|topic| topic.get("log").is_none()).then_some(())
        });
    }
    for mut phone in phones {
        for chat in 0..count {
            let topic = app.topics[&chat].clone();
            let truth: Vec<(bool, String)> = {
                let fleet = fleet.lock().unwrap();
                let turns = fleet.chats[chat].turns.iter();
                turns.map(|turn| (turn.owner, turn.text.clone())).collect()
            };
            phone.open(&topic);
            let deadline = Instant::now() + Duration::from_secs(40);
            loop {
                phone.settle();
                let shows = counted(phone.shows(&topic));
                let loading = phone.chat.loading_older(Some(&topic));
                if !loading && shows == counted(truth.clone()) {
                    break;
                }
                // Up to the chat's start: a hole on the way there is never filled.
                if !loading && let Some(before) = phone.chat.load_older(Some(&topic)) {
                    phone.older(Some(topic.clone()), before);
                }
                if Instant::now() > deadline {
                    // Which of the chat's messages it lacks, and what it shows too often.
                    let mut extra = shows.clone();
                    let mut lacks = Vec::new();
                    for (at, text) in truth.iter().enumerate().rev() {
                        match extra.iter().position(|other| other == text) {
                            Some(found) => drop(extra.remove(found)),
                            None => lacks.push((at, text)),
                        }
                    }
                    lacks.reverse();
                    let tail = &truth[truth.len().saturating_sub(20)..];
                    let shown = phone.shows(&topic);
                    let shown = &shown[shown.len().saturating_sub(20)..];
                    panic!(
                        "HUB {}\nseed {seed}: the {} app shows {} of chat {chat}'s {} messages, \
                         loading {loading}, older {}, gap {:?}, history {}; lacks {lacks:?}, extra {extra:?}\n\
                         shows {shown:?}\nof    {tail:?}\n{}\n{}",
                        app.held(chat),
                        phone.name,
                        shows.len(),
                        truth.len(),
                        phone.chat.has_older(Some(&topic)),
                        phone.chat.state.gaps.get(&topic),
                        app.history(chat),
                        log.join("\n"),
                        phone
                            .trace
                            .iter()
                            .filter(|line| line.starts_with(&topic))
                            .cloned()
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

/// Waits until `phone` draws every message of a chat of the log exactly once.
fn draws_all(app: &Restarted, phone: &mut Phone, chat: usize, walked: &str) {
    let topic = app.topics[&chat].clone();
    let truth = app.fleet.lock().unwrap().chats[chat].turns.clone();
    if truth.is_empty() {
        return;
    }
    let truth: Vec<(bool, String)> = (truth.into_iter())
        .map(|turn| (turn.owner, turn.text))
        .collect();
    phone.open(&topic);
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        phone.settle();
        let draws = phone.draws(&topic);
        if draws.as_ref() == Some(&truth) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the {} app draws of chat {chat}, log {:?}:\n{draws:?}\nof {truth:?}\nholds {:?}\n{walked}",
            phone.name,
            phone.chat.log_of(Some(&topic)),
            phone.chat.list(&topic),
        );
        thread::sleep(Duration::from_millis(10));
    }
}

/// Random orders of lost links, restarts, turns, opens, retries and failures: at the end every
/// app, one that was there, one often away and a new one, has every message exactly once.
/// `VENDETTA_WALKS` seeds from `VENDETTA_WALK` on.
#[test]
fn every_app_has_every_message_once_whatever_happened() {
    rest(Duration::from_millis(30));
    // SAFETY: this test's own process, before any other thread reads its environment.
    unsafe {
        std::env::set_var("VENDETTA_TEST_HISTORY_RETRY_MS", "20");
        std::env::set_var("VENDETTA_TEST_ROUTER_READ_MS", "100");
        std::env::set_var("VENDETTA_TEST_HISTORY_FOLLOWED_MS", "200");
        std::env::set_var("VENDETTA_TEST_LIVE_LOG_AGAIN_MS", "50");
    }
    let number = |name: &str, or: u64| std::env::var(name).map_or(or, |text| text.parse().unwrap());
    let first = number("VENDETTA_WALK", 1);
    for seed in first..first + number("VENDETTA_WALKS", 3) {
        walk(seed, 40);
    }
}

/// The time to a usable list and to an open chat's newest message, the bytes sent and what
/// the plugin, in a process of its own, took, for the owner's number of chats: of an app that is
/// up to date, one a message behind in each chat, and a new one; and once the chats nobody opens
/// are read as well, which takes the better part of an hour at their real pace. With every chat in
/// the message log, for an app that lists what it holds and one that lists none of it; also of a
/// server that read every chat before the app came.
/// `VENDETTA_MEASURE_S` seconds are watched.
/// An app that holds all of `all`, which the log has, `live` of a hundred as they came live.
fn holding(
    all: &[Chat],
    topics: &BTreeMap<usize, String>,
    live: usize,
) -> vendetta_kit::chat::Chat {
    let mut app = vendetta_kit::chat::Chat::new();
    let named = all.iter().map(|chat| {
        json!({"id": topics[&chat.number], "title": "", "state": "idle", "read": "0",
               "master": false, "manager": false, "muted": false, "kept": false,
               "ephemeral": false, "reload_pending": false, "created_ms": 1,
               "fleet_key": chat.fleet_key(),
               "log": {"worker": WORKER, "chat": chat.log_chat()}})
    });
    let messages = all.iter().flat_map(|chat| {
        chat.turns.iter().map(move |turn| {
            let entry = (turn.ts_ms as u64 * 1000 + 500 + turn.key % 500).to_string();
            let from = [wire::Sender::Agent, wire::Sender::Owner][usize::from(turn.owner)];
            let of = Some(topics[&chat.number].clone());
            let (kind, text) = (wire::Kind::Text, turn.text.clone());
            let mut message = wire::Message::new(entry.clone(), of, from, turn.ts_ms, kind, text);
            crate::app_wire::derive(&mut message);
            if chat.number * 37 % 100 < live {
                message.id = (turn.ts_ms as u64 * 1000).to_string();
                message.copy_of = Some(entry);
            } else {
                message.history = true;
            }
            message
        })
    });
    app.apply(&json!({"type": "snapshot", "epoch": "before", "seq": 1,
        "topics": named.collect::<Vec<_>>(), "messages": messages.collect::<Vec<_>>()}));
    let logged = |chat: &Chat| app.log_of(Some(&topics[&chat.number])).is_some();
    assert!(all.iter().all(logged));
    let held = all.iter().map(|chat| app.list(&topics[&chat.number]).len());
    assert_eq!(
        held.sum::<usize>(),
        all.iter().map(|chat| chat.turns.len()).sum::<usize>()
    );
    app
}

#[test]
#[ignore = "a measurement"]
fn measures_a_restart() {
    let window = std::env::var("VENDETTA_MEASURE_S").map_or(45, |text| text.parse().unwrap());
    type Known = fn(&Chat) -> Vec<String>;
    type Case = (String, Known, u64, Option<(usize, bool)>, bool);
    let (all, none): (Known, Known) = (|chat| chat.listed(0), |_| Vec::new());
    let mut apps: Vec<Case> = vec![
        ("up to date".into(), all, 2000, None, false),
        (
            "one behind".into(),
            |chat| chat.listed(1),
            2000,
            None,
            false,
        ),
        ("new".into(), none, 2000, None, false),
        ("up to date, the rest at once".into(), all, 1, None, false),
    ];
    // Chats the log has, some of them held live, all listed or as the kit lists them.
    for read in [false, true] {
        for live in [0, 2, 10, 25] {
            for whole in [true, false] {
                let (how, by) = (["as the kit lists", "all listed"], ["anew", "all read"]);
                let (how, by) = (how[usize::from(whole)], by[usize::from(read)]);
                let name = format!("in the log, {live}% live, {how}, {by}");
                apps.push((
                    name,
                    none,
                    if read { 1 } else { 2000 },
                    Some((live, whole)),
                    read,
                ));
            }
        }
    }
    let only = std::env::var("VENDETTA_MEASURE").unwrap_or_default();
    let apps = apps.into_iter().filter(|(name, ..)| name.contains(&only));
    for (name, known, pace, in_log, all_read) in apps {
        let mut all = chats(1360, 40, 40);
        for chat in all.iter_mut().filter(|chat| chat.number % 200 == 199) {
            chat.turns = (0..400).map(|at| turn(chat.number, at)).collect();
        }
        // Words that deflate about as prose does, 700 characters a message.
        let mut dice = Dice(7);
        for turn in all.iter_mut().flat_map(|chat| &mut chat.turns) {
            let words = (0..120).map(|_| {
                let word = dice.roll(60) * dice.roll(60);
                format!(
                    "{}{}",
                    ["re", "in", "the", "o"][word % 4],
                    word * 7919 % 9973
                )
            });
            let begins = turn.text.split_once(':').unwrap().0;
            turn.text = format!("{begins}: {}", words.collect::<Vec<_>>().join(" "));
        }
        let fleet = Fleet::new(all.clone());
        if in_log.is_some() {
            fleet.lock().unwrap().log.keeps = (0..all.len()).collect();
        }
        let unread: Vec<usize> = (1330..1340).collect();
        let recent = active(&[1340, 1341, 1342, 1343, 1344]);
        let app = restarted_as(&fleet, &unread, recent, |folder| Alone::start(folder, pace));
        let (mut alone, worker) = (app.plugin, app.worker);
        let reads = || {
            let read = worker.called("read_agent_history");
            read.iter().filter(|read| read["limit"].is_null()).count()
        };
        if all_read {
            while reads() < all.len() {
                thread::sleep(Duration::from_millis(200));
            }
            // sleep-ok: a measurement, once the last read is taken
            thread::sleep(Duration::from_secs(2));
        }
        let mut phone = in_log.map(|(live, _)| holding(&all, &app.topics, live));
        // As an app lists them: each chat's newest, then the rest, as many as a `hello` takes.
        let known: Vec<String> = match (&phone, in_log) {
            (Some(phone), Some((_, whole))) => {
                let mut state = phone.state.clone();
                for topic in state.topics.values_mut().filter(|_| whole) {
                    topic.log = None;
                }
                let mut lists = vendetta_kit::chat::Chat::new();
                lists.state = state;
                lists.known_keys(vendetta_kit::chat::KNOWN_KEYS)
            }
            _ => {
                let held: Vec<Vec<String>> = all.iter().rev().map(known).collect();
                let newest = held.iter().filter_map(|lines| lines.first());
                let rest = held.iter().flat_map(|lines| lines.iter().skip(1));
                let known = newest.chain(rest).take(vendetta_kit::chat::KNOWN_KEYS);
                known.cloned().collect()
            }
        };
        let began = Instant::now();
        let hello = json!({"type": "hello", "token": app.token, "epoch": "before", "cursor": "1",
            "known": known});
        let (ws, _) = tungstenite::connect(format!("ws://{}{PATH}", alone.address)).unwrap();
        if let MaybeTlsStream::Plain(stream) = ws.get_ref() {
            let wait = Some(Duration::from_millis(200));
            stream.set_read_timeout(wait).unwrap();
        }
        let pending = VecDeque::new();
        let mut socket = Client { ws, pending };
        let sent = hello.to_string().len();
        write(&mut socket, hello);
        let (mut first, mut newest, mut list) = (0, None, Duration::ZERO);
        let (mut frames, mut bytes, mut messages) = (0, 0, 0);
        let (mut pages, mut paged) = (0, 0);
        let open = &all[1399];
        while began.elapsed() < Duration::from_secs(window) {
            let (size, frame): (usize, Value) = match socket.ws.read() {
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
                first += size;
                write(
                    &mut socket,
                    json!({"type": "presence", "foreground": true, "topic": app.topics[&1399]}),
                );
            } else if frame["type"] == "older_result" {
                pages += 1;
                paged += size;
            } else {
                frames += 1;
                bytes += size;
            }
            for effect in phone.iter_mut().flat_map(|phone| phone.apply(&frame)) {
                if let vendetta_kit::chat::Effect::Older { topic, before } = effect {
                    let ask = json!({"type": "older", "request": format!("{topic:?}"),
                        "topic": topic, "before": before});
                    write(&mut socket, ask);
                }
            }
            for part in &parts {
                let said = texts(part);
                messages += said.len();
                if newest.is_none() && said.iter().any(|text| text.starts_with(&open.newest())) {
                    newest = Some(began.elapsed());
                }
            }
        }
        let read = reads();
        let took = alone.took();
        println!(
            "{name}: hello {sent} B; list {list:?}; newest message {newest:?}; snapshot {first} B; then {frames} frames, {bytes} B, {messages} messages; {pages} pages, {paged} B; {read} reads; {took}"
        );
    }
}

/// The plugin in a process of its own, for what it takes itself.
struct Alone {
    child: std::process::Child,
    said: std::io::Lines<std::io::BufReader<std::process::ChildStdout>>,
    address: String,
    _folder: tempfile::TempDir,
}

impl Alone {
    fn start(folder: tempfile::TempDir, pace_ms: u64) -> Self {
        let name = "app_server::tests::histories::a_plugin_alone";
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--ignored", "--nocapture"])
            .env("VENDETTA_MEASURE_FOLDER", folder.path())
            .env("VENDETTA_TEST_HISTORY_REST_MS", pace_ms.to_string())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let said = std::io::BufRead::lines(std::io::BufReader::new(child.stdout.take().unwrap()));
        let mut alone = Self {
            child,
            said,
            address: String::new(),
            _folder: folder,
        };
        alone.address = alone.hear("address ");
        alone
    }

    fn hear(&mut self, what: &str) -> String {
        let mut said = self.said.by_ref().map(Result::unwrap);
        said.find_map(|line| Some(line.split_once(what)?.1.to_owned()))
            .unwrap()
    }

    /// What it took until now; it ends.
    fn took(&mut self) -> String {
        drop(self.child.stdin.take());
        let took = self.hear("took ");
        self.child.wait().unwrap();
        took
    }
}

/// The process of [`Alone`]: serves the folder it is given until its input ends.
#[test]
#[ignore = "the plugin `measures_a_restart` starts"]
fn a_plugin_alone() {
    let Some(folder) = std::env::var_os("VENDETTA_MEASURE_FOLDER") else {
        return;
    };
    let plugin = Plugin::start_in(folder.into(), state().0, None, None);
    println!("\naddress {}", plugin.fixture.address);
    let _ = std::io::read_to_string(std::io::stdin());
    println!("\ntook cpu {:.0} ms, peak {} MB", cpu_ms(), peak_mb());
}

fn usage() -> libc::rusage {
    // SAFETY: getrusage fills the zeroed struct it is given.
    unsafe {
        let mut usage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &raw mut usage);
        usage
    }
}

fn cpu_ms() -> f64 {
    let usage = usage();
    let ms = |time: libc::timeval| time.tv_sec as f64 * 1e3 + time.tv_usec as f64 / 1e3;
    ms(usage.ru_utime) + ms(usage.ru_stime)
}

fn peak_mb() -> i64 {
    let unit = if cfg!(target_os = "macos") {
        1 << 20
    } else {
        1 << 10
    };
    usage().ru_maxrss / unit
}

/// The messages of the chat of `chat`, once the app lists it over.
fn over(app: &Restarted, chat: &Chat) -> Vec<String> {
    let topic = wait_for("the conversation has its chat, over and read", || {
        let snapshot = app.plugin.fixture.hub.lock().snapshot_json();
        let topics = snapshot["topics"].as_array()?;
        let topic = topics
            .iter()
            .find(|topic| topic["fleet_key"] == chat.fleet_key().as_str())?;
        (topic["state"] == "exited" && topic.get("history").is_none())
            .then(|| topic["id"].as_str().unwrap().to_owned())
    });
    let hub = app.plugin.fixture.hub.lock();
    let messages = hub.messages.get(&Some(topic)).into_iter().flatten();
    messages.map(|message| message.text.clone()).collect()
}

/// A conversation of two messages that ran and ended just now.
fn ended(number: usize, worker: Option<&'static str>) -> Chat {
    let mut chat = Chat {
        worker,
        ..chats(number + 1, 0, 0).pop().unwrap()
    };
    chat.say(true, &format!("Chat {number} asked"));
    chat.say(false, &format!("Chat {number} answered"));
    chat
}

/// Conversations that began and ended while the plugin had no link to their computer have their
/// chats once it is back: its own worker's connection, or another worker's link. One no worker
/// listed running gets none, nor one that was over before.
#[test]
fn a_conversation_that_began_and_ended_while_the_link_was_down_has_its_chat() {
    rest(Duration::from_millis(30));
    let mut all = chats(2, 2, 2);
    all[3].worker = Some(WORKER);
    let fleet = Fleet::new(all.clone());
    let app = restarted(&fleet, &[], active(&[0, 1]));
    let count = || {
        let snapshot = app.plugin.fixture.hub.lock().snapshot_json();
        snapshot["topics"].as_array().unwrap().len()
    };
    // One from before anything of that worker was seen: its chat was never this app's.
    let ticked = || {
        let listed = app.worker.called("list_agents").len();
        wait_for("the router goes on", || {
            app.worker.emit("agents");
            (app.worker.called("list_agents").len() > listed + 2).then_some(())
        });
    };
    wait_for("the chats are read", || {
        (0..4).all(|chat| app.history(chat).is_null()).then_some(())
    });
    let before = Chat {
        turns: vec![turn(0, 0)],
        ..ended(4, None)
    };
    fleet.lock().unwrap().chats.push(before);
    app.worker.emit("history");
    ticked();
    assert_eq!(count(), 4);

    // Nothing tells the router: its connection is cut first.
    let own = ended(5, None);
    let nested = Chat {
        nested: true,
        ..ended(6, None)
    };
    fleet.lock().unwrap().chats.extend([own.clone(), nested]);
    app.worker.cut();
    assert_eq!(over(&app, &own), ["Chat 5 asked", "Chat 5 answered"]);

    // Another worker's link: the router goes on meanwhile.
    fleet.lock().unwrap().away = true;
    app.worker.emit("history");
    ticked();
    let theirs = ended(7, Some(WORKER));
    fleet.lock().unwrap().chats.push(theirs.clone());
    fleet.lock().unwrap().away = false;
    app.worker.emit("history");
    assert_eq!(over(&app, &theirs), ["Chat 7 asked", "Chat 7 answered"]);
    ticked();
    assert_eq!(count(), 6, "each once, and no other");
    app.worker.cut();
    ticked();
    assert_eq!(count(), 6);

    // An older build reads the state, and does not look at the file beside it.
    let folder = &app.plugin.fixture.directory;
    let file = |end: &str| folder.join(format!("messaging-app-native-owner.json{end}"));
    let read = |end| serde_json::from_slice::<Value>(&std::fs::read(file(end)).unwrap()).unwrap();
    let saved = read("");
    assert_eq!(unknown_to_older(&saved, OLDER_STATE), [""; 0]);
    for topic in saved["topics"].as_array().unwrap() {
        assert_eq!(unknown_to_older(topic, OLDER_TOPIC), [""; 0]);
    }
    assert_eq!(read(".seen").as_object().unwrap().len(), 2);

    // Without it only what ended before the next look is missed.
    std::fs::write(file(".seen"), "{").unwrap();
    fleet.lock().unwrap().chats.push(ended(8, None));
    app.worker.cut();
    wait_for("what is seen is saved again", || {
        let raw = std::fs::read(file(".seen")).ok()?;
        serde_json::from_slice::<Value>(&raw).ok().map(drop)
    });
    ticked();
    assert_eq!(count(), 6);
    let next = ended(9, None);
    fleet.lock().unwrap().chats.push(next.clone());
    app.worker.cut();
    assert_eq!(over(&app, &next), ["Chat 9 asked", "Chat 9 answered"]);
    assert_eq!(count(), 7);
}

/// The fields of `value` that a build which knows only `fields` refuses the whole state for.
fn unknown_to_older<'a>(value: &'a Value, fields: &str) -> Vec<&'a str> {
    let known: Vec<&str> = fields.split_whitespace().collect();
    let saved = value.as_object().unwrap().keys().map(String::as_str);
    saved.filter(|field| !known.contains(field)).collect()
}

/// What 61424b3d8, to which a deploy may go back, reads of the router's state.
const OLDER_STATE: &str = "account albums dashboard generation held_inputs history \
    idle_observations idle_stops notices offset owed owner platform projects secret_cards \
    session_draft session_launches session_receipts spoken topics update version waiting";
/// The same of each of its chats.
const OLDER_TOPIC: &str = "_approval _speech_intent approvals card closed closing control \
    conversation_key cursor deleted destination dialog early_keys final_reference latest_reply \
    name observed_ms pending process_key process_key_spent progress project provider question_id \
    question_menus question_pending rename rename_after_ms replies retired_input \
    retired_operations running session_known state superseded supported title worker";
