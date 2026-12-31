//! What an app has of its chats after the plugin restarted: the whole plugin against a stand-in
//! worker with its message log, and an app as its kit keeps it.

use super::plugin::*;
use super::sandbox::harnesses;
use super::*;
use std::collections::{BTreeMap, HashSet};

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
    /// How often its conversation was cleared: it has another one since.
    clears: usize,
    /// The change of the log that brought each of its turns there, of as many as the log has.
    logged: Vec<i64>,
    /// Its worker never listed it running, as what an agent runs in a turn of its own.
    nested: bool,
}

/// A message of its conversation.
#[derive(Clone, Debug, PartialEq)]
struct Turn {
    owner: bool,
    text: String,
    ts_ms: i64,
    key: u64,
    /// What an app sent it under.
    request: Option<String>,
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
        wrapped(self, self.own_conversation())
    }

    /// As its own computer names it.
    fn own_conversation(&self) -> String {
        key("conversation", &["claude", &self.session()])
    }

    fn session(&self) -> String {
        match self.clears {
            0 => format!("session-{}", self.number),
            clears => format!("session-{}-{clears}", self.number),
        }
    }

    /// Its name in the log.
    fn log_id(&self) -> String {
        self.session().replace("session", "log")
    }

    /// Its rows in the log, the newest last.
    fn rows(&self) -> Vec<Value> {
        let rows = self.turns.iter().zip(&self.logged);
        rows.map(|(turn, rev)| {
            let n = turn.key + 1;
            json!({"chat": self.log_id(), "key": n, "n": n, "rev": rev, "at_ms": turn.ts_ms,
                   "kind": if turn.owner { "message" } else { "reply" }, "text": turn.text,
                   "source": self.source(turn), "request": turn.request})
        })
        .collect()
    }

    fn source(&self, turn: &Turn) -> String {
        format!("{}-{}", self.session(), turn.key)
    }

    /// As its log's list has it; none before anything of it is there.
    fn log_chat(&self) -> Option<Value> {
        let rows = self.rows();
        let last = rows.last()?;
        Some(
            json!({"id": self.log_id(), "harness": "claude", "created_ms": 1 + self.clears,
                    "conversation": self.own_conversation(), "n": last["n"],
                    "at_ms": last["at_ms"], "read_n": 0, "said": last}),
        )
    }

    fn entry(&self) -> Value {
        json!({"id": format!("agent-{}", self.number), "provider": "claude",
               "title": format!("Chat {}", self.number), "state": "idle",
               "pid": self.pid(), "process_key": self.process(),
               "conversation_key": self.conversation(),
               "session_id": self.session(), "project": "vendetta",
               "boot": "boot-h", "server": "", "tmux_session": "", "process_start": "9", "tab": "",
               "updated_ms": self.turns.last().map_or(0, |turn| turn.ts_ms), "cwd": "/nowhere", "pane": "", "window": "",
               "tmux_session_id": "", "sessions": [], "server_key": "", "managed": true,
               "exited": !self.live, "observed": !self.nested, "resumed": false, "named": false,
               "project_id": "vendetta", "starting": false, "manager": false, "managers": [], "muted": false,
               "kept": false, "team_working": false, "ephemeral": false, "saves_messages": true})
    }

    /// Its replies from the record `cursor` names on.
    fn replies(&self, cursor: &str) -> Vec<Value> {
        let from: usize = cursor.trim_start_matches('c').parse().unwrap();
        let turns = self.turns.iter().skip(from).filter(|turn| !turn.owner);
        turns
            .map(|turn| {
                json!({"id": format!("reply-{}", turn.key), "text": turn.text,
                       "schedule_run": null,
                       "record": {"ts_ms": turn.ts_ms, "key": turn.key,
                                  "source": self.source(turn)}})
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
            request: None,
        });
    }

    fn fleet_key(&self) -> String {
        vendetta_protocol::reference::place_hash(&self.conversation(), None)
    }
}

/// The stand-in's chats and their log, and which of its calls fail or wait.
struct Fleet {
    chats: Vec<Chat>,
    /// The conversations agents left by `/clear`, which the log keeps.
    left: Vec<Chat>,
    /// The log's last change, all computers' together.
    rev: i64,
    /// What is said since is not in the log yet.
    behind: bool,
    /// The chats whose log can't be read.
    fails: HashSet<usize>,
    /// Calls that name this worker's chats have no answer while it is set, for `bound`.
    hung: Arc<AtomicBool>,
    bound: Duration,
    /// `WORKER`'s link is down: no list has its chats.
    away: bool,
    /// Chats whose conversation no worker has any more.
    gone: HashSet<usize>,
    /// The question which logs there are is answered with an error; and `WORKER`'s can't be read.
    unlisted: bool,
    unreadable: bool,
    /// The worker asked what it launches has no harness.
    harnessless: bool,
}

impl Fleet {
    /// With `chats`, all of which the log has.
    fn new(chats: Vec<Chat>) -> Arc<Mutex<Self>> {
        let mut fleet = Self {
            chats,
            left: Vec::new(),
            rev: 0,
            behind: false,
            fails: HashSet::new(),
            hung: Arc::default(),
            bound: Duration::from_secs(3600),
            away: false,
            gone: HashSet::new(),
            unlisted: false,
            unreadable: false,
            harnessless: false,
        };
        fleet.log();
        Arc::new(Mutex::new(fleet))
    }

    /// Every conversation there is.
    fn kept(&self) -> impl Iterator<Item = &Chat> {
        self.chats.iter().chain(&self.left)
    }

    /// What was said comes to the log, unless it is behind.
    fn log(&mut self) {
        if self.behind {
            return;
        }
        for chat in self.chats.iter_mut().chain(&mut self.left) {
            for _ in chat.logged.len()..chat.turns.len() {
                self.rev += 1;
                chat.logged.push(self.rev);
            }
        }
    }

    fn say(&mut self, chat: usize, owner: bool, text: &str) {
        self.chats[chat].say(owner, text);
        self.log();
    }

    fn place(&self) -> Value {
        json!({"epoch": "e", "rev": self.rev, "seen": self.rev, "before": []})
    }

    /// The log's answers; none to any other method.
    fn logged(&self, method: &str, params: &Value) -> Option<Reply> {
        let worker = params["worker"].as_str().unwrap_or_default();
        let of = |chat: &&Chat| chat.worker.unwrap_or_default() == worker;
        let named = || {
            let mut chats = self.kept().filter(of);
            chats.find(|chat| params["chat"] == chat.log_id().as_str())
        };
        let newer = |row: &Value| row["rev"].as_i64() > params["after"]["rev"].as_i64();
        Some(Reply::Ok(match method {
            "chat_log" if params["people"] == true => json!({"computers": []}),
            "chat_log" if self.unlisted => {
                return Some(Reply::Err("The message log can't be read".into()));
            }
            "chat_log" => {
                let computers = ["", WORKER].iter();
                let computers =
                    computers.map(|worker| match self.unreadable && *worker == WORKER {
                        true => json!({"worker": worker, "failed": true}),
                        false => json!({"worker": worker, "at": self.place()}),
                    });
                json!({"computers": computers.collect::<Vec<_>>()})
            }
            "chat_log_chats" => {
                let chats = self.kept().filter(of).filter_map(Chat::log_chat);
                json!({"chats": chats.collect::<Vec<_>>(), "more": false})
            }
            "chat_log_changes" => {
                let changed = self.kept().filter(of);
                let changed = changed.filter(|chat| chat.rows().iter().any(newer));
                let chats: Vec<&Chat> = changed.collect();
                let open = params["open"].as_array().cloned().unwrap_or_default();
                let read = chats
                    .iter()
                    .filter(|chat| open.contains(&json!(chat.log_id())));
                if read.clone().any(|chat| self.fails.contains(&chat.number)) {
                    return Some(Reply::Err("The message log is busy".into()));
                }
                let rows: Vec<Value> = read.flat_map(|chat| chat.rows()).filter(newer).collect();
                let chats: Vec<_> = chats.iter().filter_map(|chat| chat.log_chat()).collect();
                json!({"rows": rows, "chats": chats, "gone": [], "at": self.place(), "more": false})
            }
            "chat_log_page" => {
                let chat = named()?;
                if self.fails.contains(&chat.number) {
                    return Some(Reply::Err("The message log is busy".into()));
                }
                let before = params["before"].as_i64().unwrap_or(i64::MAX);
                let limit = params["limit"].as_u64().unwrap_or(50) as usize;
                let mut rows = chat.rows();
                rows.retain(|row| row["n"].as_i64() < Some(before));
                let from = rows.len().saturating_sub(limit);
                json!({"rows": rows[from..], "more": from > 0, "at": self.place()})
            }
            "chat_log_row" => {
                let rows = named()?.rows();
                let row = rows.iter().rfind(|row| match params["key"].as_i64() {
                    Some(key) => row["key"] == key,
                    None => row["at_ms"].as_i64() <= params["until_ms"].as_i64(),
                });
                json!({ "row": row })
            }
            _ => return None,
        }))
    }

    fn answer(fleet: &Mutex<Self>, method: &str, params: &Value) -> Reply {
        let ok = Reply::Ok;
        let mut held = fleet.lock().unwrap();
        if let Some(reply) = held.logged(method, params) {
            return reply;
        }
        let named = |key: &str| held.kept().find(|chat| chat.conversation() == key);
        let away = held.away;
        let linked = |chat: &&Chat| !away || chat.worker.is_none();
        let there = |chat: &&Chat| linked(chat) && !held.gone.contains(&chat.number);
        match method {
            "list_agents" => {
                let live = held.chats.iter().filter(linked).filter(|chat| chat.live);
                ok(json!({"agents": live.map(Chat::entry).collect::<Vec<_>>()}))
            }
            "list_history" => {
                let asked: Option<Vec<String>> = match params["conversation_key"].as_str() {
                    Some(key) => Some(vec![key.into()]),
                    None => serde_json::from_value(params["conversation_keys"].clone()).ok(),
                };
                let entries: Vec<Value> = match asked {
                    Some(keys) => {
                        let chats = keys.iter().filter_map(|key| named(key));
                        let chats: Vec<Chat> = chats.filter(there).cloned().collect();
                        let (hung, until) = (held.hung.clone(), Instant::now() + held.bound);
                        drop(held);
                        if chats.iter().any(|chat| chat.worker.is_some()) {
                            while hung.load(Ordering::Acquire) {
                                if Instant::now() > until {
                                    return Reply::Err("worker_unreachable: no answer".into());
                                }
                                thread::sleep(Duration::from_millis(10));
                            }
                        }
                        chats.iter().map(Chat::entry).collect()
                    }
                    None => held.chats.iter().filter(there).map(Chat::entry).collect(),
                };
                ok(json!({ "entries": entries }))
            }
            "read_agent_history" => ok(json!({"supported": true, "messages": []})),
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
                let mut chats = held.chats.iter();
                let chat = chats.position(|chat| id == format!("agent-{}", chat.number));
                let chat = chat.unwrap();
                let request = params["request"].as_str().map(str::to_owned);
                let turns = &held.chats[chat].turns;
                if request.is_none() || turns.iter().all(|turn| turn.request != request) {
                    held.say(chat, true, text);
                    held.chats[chat].turns.last_mut().unwrap().request = request;
                }
                ok(json!({"id": id, "submitted": true, "completed": false}))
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
            "harnesses" => ok(json!({"harnesses": harnesses()})),
            "launch_options" if held.harnessless => {
                Reply::Err("harness_unavailable: no harness plugin has declared a harness".into())
            }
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
    /// The worker says that a chat's transcript grew.
    fn wrote(&self, chat: usize) {
        let process = self.fleet.lock().unwrap().chats[chat].process();
        let event = json!({"kind": "transcript", "process_key": process});
        self.worker.event(event);
    }

    /// Its worker tells that something changed: its agents, their conversations and its log.
    fn tell(&self) {
        self.worker.emit("agents");
        self.worker.emit("history");
        self.told();
    }

    /// The log has something new.
    fn told(&self) {
        for worker in ["", WORKER] {
            self.worker
                .event(json!({"kind": "chat_log", "worker": worker}));
        }
    }

    /// The chat drawn from `chat`'s log.
    fn topic_of(&self, chat: &Chat) -> Option<String> {
        let snapshot = self.plugin.fixture.hub.lock().snapshot_json();
        let mut topics = snapshot["topics"].as_array()?.iter();
        let log = json!({"worker": chat.worker.unwrap_or_default(), "chat": chat.log_id()});
        let topic = topics.find(|topic| topic["log"] == log)?;
        Some(topic["id"].as_str()?.to_owned())
    }

    /// What the chat's topic says of its history now.
    fn history(&self, chat: usize) -> Value {
        let snapshot = self.plugin.fixture.hub.lock().snapshot_json();
        let topics = snapshot["topics"].as_array().unwrap();
        let topic = topics
            .iter()
            .find(|topic| topic["id"] == self.topics[&chat].as_str());
        topic.unwrap()["lacks"].clone()
    }
}

/// The `at`th message of chat `number`'s, long ago.
fn turn(number: usize, at: usize) -> Turn {
    Turn {
        owner: at.is_multiple_of(2),
        text: format!("Chat {number} message {at}: {}", "word ".repeat(60)),
        ts_ms: 1_700_000_000_000 + (number * 1_000_000 + at * 1000) as i64,
        key: at as u64,
        request: None,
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
            clears: 0,
            logged: Vec::new(),
            nested: false,
        })
        .collect()
}

/// The plugin's router looks around often, and follows its log closely.
fn quick() {
    // SAFETY: this test's own process, before any other thread reads its environment.
    unsafe {
        std::env::set_var("VENDETTA_TEST_ROUTER_REST_MS", "50");
        std::env::set_var("VENDETTA_TEST_ROUTER_READ_MS", "100");
        std::env::set_var("VENDETTA_TEST_LIVE_LOG_LOOK_MS", "50");
        std::env::set_var("VENDETTA_TEST_LIVE_LOG_AGAIN_MS", "50");
        std::env::set_var("VENDETTA_TEST_UNSAVED_AGAIN_MS", "50");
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

/// Every frame up to its own answer.
fn settled(socket: &mut Client) -> Vec<Value> {
    let mut seen = Vec::new();
    write(socket, json!({"type": "ping"}));
    socket.until(&mut seen, "pong", |frame| frame["type"] == "pong");
    seen
}

/// An app as its kit keeps it: online over one connection at a time, asking for what the kit
/// says to ask for.
struct Phone {
    name: &'static str,
    chat: vendetta_kit::chat::Chat,
    book: vendetta_kit::log::LogBook,
    /// The log's chat that is open.
    open: Option<(String, String)>,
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
            book: vendetta_kit::log::LogBook::default(),
            open: None,
            socket: None,
            asked: 0,
            trace: Vec::new(),
        }
    }

    fn connect(&mut self, app: &Restarted) {
        let state = &self.chat.state;
        let (epoch, cursor) = (state.epoch.clone(), state.seq.to_string());
        let mut socket = connect(&app.plugin.fixture);
        write(
            &mut socket,
            json!({"type": "hello", "token": app.token, "epoch": epoch, "cursor": cursor}),
        );
        let first = next(&mut socket);
        assert!(["snapshot", "welcome"].contains(&first["type"].as_str().unwrap()));
        self.socket = Some(socket);
        self.trace.push(format!("connects: {}", first["type"]));
        self.take(&first);
        self.book.connected();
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
        let kind = frame["type"].as_str().unwrap_or_default();
        let told = match kind {
            "outcome" | "log" => frame.to_string(),
            "log_result" => frame.to_string().chars().take(400).collect(),
            "topic" => {
                let topic = &frame["topic"];
                let (log, history) = (&topic["log"], &topic["lacks"]);
                format!(
                    "{} is {} log {log} history {history}",
                    topic["id"], topic["state"]
                )
            }
            "message" | "edit" => {
                let it = &frame["message"];
                let of = (
                    &it["topic"],
                    &it["id"],
                    &it["text"],
                    &it["sources"],
                    &it["receipt"],
                );
                format!("{kind} {of:?}")
            }
            _ => return,
        };
        self.trace.push(told);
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
            Some("log_result") => {
                // Its pause is over at once.
                self.book.failed(request, frame["error"].as_str());
                self.book.again();
            }
            _ => {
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
        }
    }

    fn older(&mut self, topic: Option<String>, before: String) {
        self.asked += 1;
        let request = format!("older-{}", self.asked);
        self.send(json!({"type": "older", "request": request, "topic": topic, "before": before}));
    }

    /// Applies what has come, and asks for what the log's book wants.
    fn settle(&mut self) {
        let Some(socket) = &mut self.socket else {
            return;
        };
        for frame in settled(socket) {
            self.take(&frame);
        }
        for ask in self.book.asks() {
            let args = serde_json::to_value(&ask.args).unwrap();
            self.trace
                .push(format!("asks {} {} {args}", ask.id, ask.action));
            self.send(
                json!({"type": "log", "request": ask.id, "action": ask.action, "args": args}),
            );
        }
    }

    fn open(&mut self, topic: &str) {
        self.send(json!({"type": "presence", "foreground": true, "topic": topic}));
        self.look(topic);
    }

    /// The chat of the log `topic` is drawn from now is the one that is open.
    fn look(&mut self, topic: &str) {
        let log = self.chat.log_of(Some(topic));
        let log = log.map(|log| (log.worker.clone(), log.chat.clone()));
        if self.open == log {
            return;
        }
        if let Some((worker, chat)) = self.open.take() {
            self.book.close(&worker, &chat);
        }
        if let Some((worker, chat)) = &log {
            self.book.open(worker, chat);
        }
        self.open = log;
    }

    /// The owner writes `text` in a chat.
    fn write(&mut self, topic: &str, id: &str, text: &str) {
        let outgoing = json!({"topic": topic, "ts": crate::app_devices::now_ms(), "text": text});
        self.chat.add_outgoing(id, &outgoing);
        self.send(json!({"type": "send", "client_id": id, "topic": topic, "text": text}));
    }

    /// What a chat shows of its conversation, oldest first; not what the app itself says.
    fn shows(&mut self, topic: &str) -> Vec<(bool, String)> {
        let now = crate::app_devices::now_ms();
        self.chat.draw_logged(topic, &mut self.book, now);
        let messages = match self.chat.logged(Some(topic)) {
            Some(drawn) if !self.chat.draws_messages(topic) => &drawn.messages[..],
            _ => self.chat.list(topic),
        };
        messages
            .iter()
            .filter(|message| !message.text.starts_with("Agent resumed") && !refused(message))
            .map(|message| (message.from == wire::Sender::Owner, message.text.clone()))
            .collect()
    }

    /// Older rows of the open chat are there, and are asked for.
    fn asks_older(&mut self) -> bool {
        let Some((worker, chat)) = &self.open else {
            return false;
        };
        let more = self.book.stand(worker, chat).more;
        if more {
            self.book.older(worker, chat);
        }
        more
    }
}

fn refused(message: &vendetta_kit::models::Message) -> bool {
    use vendetta_kit::models::Delivery;
    matches!(
        message.delivery,
        Some(Delivery::Rejected | Delivery::Failed)
    )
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

/// One walk: `steps` random events, then calm, and every app shows every message once, in order.
fn walk(seed: u64, steps: usize) {
    let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut events: Vec<String> = Vec::new();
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
    let mut app = restarted(&fleet, &[2], active(&[]));
    // It ran before: of a computer never looked at, no conversation counts as missed.
    let seen = app
        .plugin
        .fixture
        .directory
        .join("messaging-app-native-owner.json.seen");
    wait_for("the computers were not looked at", || {
        seen.exists().then_some(())
    });
    let mut phones = [Phone::new("kept"), Phone::new("often away")];
    phones[0].connect(&app);
    let mut said = 0;
    for step in 0..steps {
        let chat = dice.roll(count);
        let topic = app.topics[&chat].clone();
        let event = dice.roll(16);
        events.push(format!("{step}: event {event} chat {chat}"));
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
                    fleet.say(chat, true, &text);
                    let text = match dice.roll(3) {
                        0 => "Done.".to_owned(),
                        _ => format!("Answered {said}"),
                    };
                    fleet.say(chat, false, &text);
                }
                drop(fleet);
                app.tell();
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
                    // As long as an app's own, which its agent's computer saves it under.
                    let id = format!("c{said:0>40}");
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
                        fleet.lock().unwrap().say(chat, false, "Done.");
                    }
                    app.tell();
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
            // A copy of the log is behind, or has it all again.
            8 => {
                let mut fleet = fleet.lock().unwrap();
                fleet.behind = !fleet.behind;
                fleet.log();
                drop(fleet);
                app.told();
            }
            9 => {
                let mut fleet = fleet.lock().unwrap();
                if !fleet.fails.remove(&chat) {
                    fleet.fails.insert(chat);
                }
            }
            // The other worker hangs, or answers again; its agents are gone and back with it.
            10 => {
                hung.fetch_xor(true, Ordering::AcqRel);
                app.tell();
            }
            // An agent is resumed, or ends.
            14 => {
                let mut fleet = fleet.lock().unwrap();
                let chat = &mut fleet.chats[chat];
                chat.live = !chat.live;
                chat.runs += usize::from(chat.live);
                drop(fleet);
                app.tell();
            }
            // `/clear`: its next message is the first of another conversation.
            15 => {
                let mut fleet = fleet.lock().unwrap();
                if fleet.chats[chat].live {
                    let left = Chat {
                        live: false,
                        ..fleet.chats[chat].clone()
                    };
                    fleet.left.push(left);
                    let cleared = &mut fleet.chats[chat];
                    cleared.clears += 1;
                    cleared.turns.clear();
                    cleared.logged.clear();
                    said += 1;
                    fleet.say(chat, true, &format!("Asked {said}"));
                }
                drop(fleet);
                app.tell();
            }
            // sleep-ok: a pause of the walk, after which nothing is expected
            _ => thread::sleep(Duration::from_millis(dice.roll(150) as u64)),
        }
        for phone in &mut phones {
            phone.settle();
        }
    }
    // Calm: everything answers, and each app opens each chat, and scrolls to its start.
    let mut calm = fleet.lock().unwrap();
    calm.fails.clear();
    calm.behind = false;
    calm.log();
    drop(calm);
    hung.store(false, Ordering::Release);
    app.tell();
    let mut fresh = Phone::new("new");
    fresh.connect(&app);
    for phone in &mut phones {
        if phone.socket.is_none() {
            phone.connect(&app);
        }
    }
    // After `/clear` the agent goes on in its chat, or in a new one beside the one it left.
    type Truth = Vec<(bool, String)>;
    let shown: Vec<(usize, String, Truth)> = {
        let all: Vec<Chat> = fleet.lock().unwrap().kept().cloned().collect();
        let of = |(at, chat): (usize, &Chat)| {
            let topic = match at < count {
                true => wait_for(&format!("seed {seed}: chat {at} is shown"), || {
                    app.topic_of(chat).or_else(|| {
                        (chat.turns.is_empty()).then(|| app.topics[&chat.number].clone())
                    })
                }),
                false => app.topic_of(chat)?,
            };
            let turns = chat.turns.iter();
            let truth = turns.map(|turn| (turn.owner, turn.text.clone())).collect();
            Some((chat.number, topic, truth))
        };
        all.iter().enumerate().filter_map(of).collect()
    };
    let [kept, away] = phones;
    for mut phone in [kept, away, fresh] {
        for (chat, topic, truth) in &shown {
            phone.open(topic);
            let deadline = Instant::now() + Duration::from_secs(40);
            loop {
                phone.settle();
                phone.look(topic);
                let shows = phone.shows(topic);
                let older = phone.asks_older();
                if !older && shows == *truth {
                    break;
                }
                if Instant::now() > deadline {
                    let end = |of: &[(bool, String)]| of[of.len().saturating_sub(20)..].to_vec();
                    let trace = &phone.trace[phone.trace.len().saturating_sub(150)..];
                    panic!(
                        "seed {seed}: the {} app shows {} of chat {chat}'s {} messages, topic \
                         {topic}, log {:?}, stand {:?}, history {}\nshows {:?}\nof    {:?}\n{}\n{}",
                        phone.name,
                        shows.len(),
                        truth.len(),
                        phone.open,
                        (phone.open.as_ref()).map(|(worker, id)| phone.book.stand(worker, id)),
                        app.history(*chat),
                        end(&shows),
                        end(truth),
                        events.join("\n"),
                        trace.join("\n"),
                    );
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

/// Random orders of lost links, restarts, turns, clears, opens, a log that is behind and
/// failures: at the end every app, one that was there, one often away and a new one, shows every
/// message exactly once.
/// `VENDETTA_WALKS` seeds from `VENDETTA_WALK` on.
#[test]
fn every_app_has_every_message_once_whatever_happened() {
    quick();
    let number = |name: &str, or: u64| std::env::var(name).map_or(or, |text| text.parse().unwrap());
    let first = number("VENDETTA_WALK", 1);
    for seed in first..first + number("VENDETTA_WALKS", 3) {
        walk(seed, 40);
    }
}

/// A chat from before a restart that the log has nothing of says so, and whether its messages may
/// still come; one the log has says nothing, whatever its computer does.
#[test]
fn a_chat_the_log_lacks_says_whether_its_messages_may_still_come() {
    quick();
    let mut all = chats(6, 1, 2);
    for chat in &mut all[2..4] {
        chat.worker = Some(WORKER);
    }
    let fleet = Fleet::new(all);
    let mut held = fleet.lock().unwrap();
    // Of the others the log has nothing; two of those no worker has any more.
    for chat in [0, 1, 2, 3, 4] {
        held.chats[chat].logged.clear();
    }
    held.behind = true;
    held.gone.extend([1, 3]);
    held.hung.store(true, Ordering::Release);
    held.bound = Duration::from_millis(20);
    (held.unlisted, held.unreadable) = (true, true);
    drop(held);
    let app = restarted(&fleet, &[], active(&[]));
    let says = |chat: usize, what: Value| {
        wait_for(&format!("chat {chat} says {what}"), || {
            (app.history(chat) == what).then_some(())
        });
    };
    // Whether the log has them can't be found out, of no chat and then of one computer's.
    for chat in 0..=6 {
        says(chat, json!("unreadable"));
    }
    fleet.lock().unwrap().unlisted = false;
    says(0, json!("unsaved"));
    // Its agent runs, and says as little.
    says(1, json!("missing"));
    says(2, json!("unreadable"));
    says(3, json!("unreadable"));
    fleet.lock().unwrap().unreadable = false;
    // Their computer does not answer, so it may have both.
    says(2, json!("away"));
    says(3, json!("away"));
    says(4, json!("unsaved"));
    for logged in [5, 6] {
        says(logged, Value::Null);
    }
    fleet.lock().unwrap().hung.store(false, Ordering::Release);
    says(2, json!("unsaved"));
    says(3, json!("missing"));
    // What is known of it stays while its computer is away again.
    fleet.lock().unwrap().hung.store(true, Ordering::Release);
    let asked = app.worker.called("list_history").len();
    wait_for("it is asked again", || {
        (app.worker.called("list_history").len() > asked + 4).then_some(())
    });
    assert_eq!(app.history(2), json!("unsaved"));
    assert_eq!(app.history(3), json!("missing"));

    let mut held = fleet.lock().unwrap();
    held.behind = false;
    held.log();
    drop(held);
    app.told();
    for chat in [0, 2, 4] {
        says(chat, Value::Null);
    }
}

/// A worker that can launch nothing keeps no chat away: one that begins has its chat.
#[test]
fn chats_come_though_the_worker_asked_has_no_harness() {
    quick();
    let fleet = Fleet::new(chats(0, 2, 2));
    fleet.lock().unwrap().harnessless = true;
    let app = restarted(&fleet, &[], active(&[]));
    let new = chats(0, 3, 2).pop().unwrap();
    let mut held = fleet.lock().unwrap();
    held.chats.push(new.clone());
    held.log();
    drop(held);
    app.worker.emit("agents");
    wait_for("the new conversation has its chat", || {
        let snapshot = app.plugin.fixture.hub.lock().snapshot_json();
        let mut topics = snapshot["topics"].as_array()?.iter();
        topics
            .any(|topic| topic["fleet_key"] == new.fleet_key().as_str())
            .then_some(())
    });
}

/// The conversation of `chat` has its chat, over, which is drawn from its log.
fn over(app: &Restarted, chat: &Chat) {
    wait_for("the conversation has its chat, over and logged", || {
        let snapshot = app.plugin.fixture.hub.lock().snapshot_json();
        let topics = snapshot["topics"].as_array()?;
        let topic = topics
            .iter()
            .find(|topic| topic["fleet_key"] == chat.fleet_key().as_str())?;
        (topic["state"] == "exited" && topic["log"]["chat"] == chat.log_id().as_str()).then_some(())
    });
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
    quick();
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
    wait_for("the chats are there", || {
        (0..4).all(|chat| app.history(chat).is_null()).then_some(())
    });
    let begins = |chats: &[&Chat]| {
        let mut fleet = fleet.lock().unwrap();
        fleet.chats.extend(chats.iter().copied().cloned());
        fleet.log();
    };
    let before = Chat {
        turns: vec![turn(0, 0)],
        ..ended(4, None)
    };
    begins(&[&before]);
    app.worker.emit("history");
    ticked();
    assert_eq!(count(), 4);

    // Nothing tells the router: its connection is cut first.
    let own = ended(5, None);
    let nested = Chat {
        nested: true,
        ..ended(6, None)
    };
    begins(&[&own, &nested]);
    app.worker.cut();
    over(&app, &own);

    // Another worker's link: the router goes on meanwhile.
    fleet.lock().unwrap().away = true;
    app.worker.emit("history");
    ticked();
    let theirs = ended(7, Some(WORKER));
    begins(&[&theirs]);
    fleet.lock().unwrap().away = false;
    app.worker.emit("history");
    over(&app, &theirs);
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
    begins(&[&ended(8, None)]);
    app.worker.cut();
    wait_for("what is seen is saved again", || {
        let raw = std::fs::read(file(".seen")).ok()?;
        serde_json::from_slice::<Value>(&raw).ok().map(drop)
    });
    ticked();
    assert_eq!(count(), 6);
    let next = ended(9, None);
    begins(&[&next]);
    app.worker.cut();
    over(&app, &next);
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
