//! In-process end-to-end tests for `vendetta-telegram-group`.
//!
//! Exercises the real plugin runtime (`run_loop`), config/resolution,
//! state persistence (`StateStore`), and Telegram Bot API client (`BotClient`) against:
//! - an in-memory fake worker implementing [`WorkerClient`] that validates service declarations
//!   via `vendetta_plugins::services`;
//! - an in-process loopback HTTP stub on `127.0.0.1:0` modelling Telegram Bot API JSON methods,
//!   multipart uploads, file downloads, rate limits (`429 retry_after`), `502` failures, and timeouts.

use crate::{
    PLUGIN,
    config::{Settings, validate},
    runtime::{PollConfig, RuntimeClients, WorkerClient, run_loop},
    state::StateStore,
};

struct SpawnTarget {
    worker: FakeWorker,
    bot_init: MockBotState,
    settings_val: Value,
    config: PollConfig,
    bot_timeout: Duration,
}
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::{Condvar, Mutex};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    io::{Read as _, Write as _},
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_plugin_rt::parse_plugin_table;
use vendetta_protocol::{
    AgentInfo, Caller, CallerKind, Event, ServiceCall, ServiceDeclaration, State, Topic,
};
use vendetta_telegram_bot::api::BotClient;

/// The registry of services is the process's: a harness declares its own in its turn.
static SERVICES: Mutex<()> = Mutex::new(());
static NEXT_CONN_ID: AtomicU64 = AtomicU64::new(1);

const TEST_TIMEOUT: Duration = Duration::from_secs(15);

/// A limit a test waits out.
const SOON: Duration = Duration::from_millis(250);

/// So long that a test ends before it.
const NEVER: Duration = Duration::from_secs(600);

fn fast_poll_config() -> PollConfig {
    PollConfig {
        poll_timeout_secs: 0,
        event_wait: Duration::from_millis(10),
        typing_interval: Duration::from_secs(60),
        finishing_turn_grace: Duration::from_millis(120),
        turn_reply_ttl: NEVER,
        read_retry: Duration::from_millis(20),
        poll_error_backoff: Duration::from_millis(20),
        album_quiet: Duration::from_millis(25),
        album_deadline: Duration::from_millis(150),
        resume_poll: Duration::from_millis(10),
        retry_min: Duration::from_millis(15),
        retry_max: Duration::from_millis(60),
        resume_wait: Duration::from_secs(2),
        send_grace: Duration::from_millis(100),
    }
}

fn tiny_png_bytes() -> Vec<u8> {
    vec![
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x04, 0x00, 0x00, 0x00, 0xb5,
        0x1c, 0x0c, 0x02, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0xfc,
        0xff, 0x1f, 0x00, 0x03, 0x03, 0x02, 0x00, 0xee, 0xa3, 0x45, 0x99, 0x00, 0x00, 0x00, 0x00,
        0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ]
}

fn live_agent(id: &str, key: &str, title: &str, state: &str, cwd: &Path) -> AgentInfo {
    serde_json::from_value(json!({
        "id": id,
        "provider": "claude",
        "title": title,
        "cwd": cwd.display().to_string(),
        "project": "demo",
        "started_at_ms": 1_700_000_000_000u64,
        "state": state,
        "state_since_ms": 1_700_000_000_000u64,
        "question_pending": false,
        "terminal": "",
        "conversation_key": key,
        "process_key": format!("proc-{id}"),
    }))
    .unwrap()
}

fn history_listing(id: &str, key: &str, title: &str, cwd: &Path) -> Value {
    json!({
        "id": id,
        "conversation_key": key,
        "project_id": "",
        "exited": true,
        "starting": false,
        "resumed": false,
        "named": true,
        "process_key": format!("proc-{id}"),
        "manager": false,
        "managers": [],
        "muted": false,
        "kept": false,
        "team_working": false,
        "ephemeral": false,
        "provider": "claude",
        "boot": "boot-1",
        "server": "",
        "pane": "",
        "tmux_session": "",
        "pid": 100,
        "process_start": "1000",
        "session_id": format!("sess-{id}"),
        "cwd": cwd.display().to_string(),
        "state": "input",
        "updated_ms": 1_700_000_000_000i64,
        "title": title,
        "project": "demo",
        "tab": "",
    })
}

#[derive(Clone, Debug)]
struct MultipartPart {
    name: String,
    filename: Option<String>,
    body: Vec<u8>,
}

#[derive(Clone, Debug)]
struct RecordedUpload {
    method: String,
    fields: HashMap<String, String>,
    files: Vec<(String, String, Vec<u8>)>,
}

impl RecordedUpload {
    fn chat_id(&self) -> Option<i64> {
        self.fields.get("chat_id")?.parse().ok()
    }

    fn thread_id(&self) -> Option<i64> {
        self.fields.get("message_thread_id")?.parse().ok()
    }

    fn reply_to_message_id(&self) -> Option<i64> {
        self.fields.get("reply_to_message_id")?.parse().ok()
    }

    fn caption(&self) -> Option<&str> {
        self.fields.get("caption").map(String::as_str)
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn parse_multipart(content_type: &str, body: &[u8]) -> Vec<MultipartPart> {
    let Some(boundary) = content_type
        .split(';')
        .find_map(|seg| seg.trim().strip_prefix("boundary="))
        .map(|b| b.trim_matches('"'))
    else {
        return Vec::new();
    };
    let delim = format!("--{boundary}").into_bytes();
    let mut parts = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = find_bytes(&body[pos..], &delim) {
        let start = pos + rel + delim.len();
        if body[start..].starts_with(b"--") {
            break;
        }
        let content_start = if body[start..].starts_with(b"\r\n") {
            start + 2
        } else {
            start
        };
        let Some(hdr_rel) = find_bytes(&body[content_start..], b"\r\n\r\n") else {
            break;
        };
        let hdr_bytes = &body[content_start..content_start + hdr_rel];
        let hdr_str = String::from_utf8_lossy(hdr_bytes);
        let data_start = content_start + hdr_rel + 4;
        let Some(next_rel) = find_bytes(&body[data_start..], &delim) else {
            break;
        };
        let mut data_end = data_start + next_rel;
        if data_end >= 2 && &body[data_end - 2..data_end] == b"\r\n" {
            data_end -= 2;
        }
        let mut name = String::new();
        let mut filename = None;
        for line in hdr_str.lines() {
            if let Some(rest) = line
                .strip_prefix("Content-Disposition:")
                .or_else(|| line.strip_prefix("content-disposition:"))
            {
                for param in rest.split(';') {
                    let p = param.trim();
                    if let Some(v) = p.strip_prefix("name=") {
                        name = v.trim_matches('"').to_owned();
                    } else if let Some(v) = p.strip_prefix("filename=") {
                        filename = Some(v.trim_matches('"').to_owned());
                    }
                }
            }
        }
        parts.push(MultipartPart {
            name,
            filename,
            body: body[data_start..data_end].to_vec(),
        });
        pos = data_start + next_rel;
    }
    parts
}

#[derive(Default)]
struct MockBotState {
    get_me_error: Option<(u16, Value)>,
    updates: Vec<Value>,
    fail_get_updates: VecDeque<(u16, Value)>,
    hang_get_updates: usize,
    get_updates_calls: usize,
    /// Polls being hung now, by `hang_get_updates`.
    hung_polls: usize,
    /// The id Telegram gives next.
    tail: i64,
    /// Updates sent in answers, each time.
    delivered: usize,
    /// While set, `getFile` is not answered.
    hold_get_file: bool,
    held_files: usize,
    /// Calls of this method are taken but not answered while it is named here.
    hang: Option<&'static str>,
    /// How many are hung now.
    hung: usize,
    files: HashMap<String, (String, Vec<u8>)>,
    fail_get_file: VecDeque<(u16, Value)>,
    send_scripted_errors: VecDeque<(u16, Value)>,
    /// Messages their sender deleted: Telegram refuses a reply to one, unless told to send it
    /// without.
    deleted: Vec<i64>,
    sent_messages: Vec<Value>,
    uploads: Vec<RecordedUpload>,
    reactions: Vec<Value>,
    chat_actions: Vec<Value>,
}

#[derive(Clone)]
struct MockBot {
    shared: Arc<(Mutex<MockBotState>, Condvar)>,
}

impl MockBot {
    fn new(init: MockBotState, stop: Arc<AtomicBool>) -> (Self, String) {
        let shared = Arc::new((Mutex::new(init), Condvar::new()));
        let bot = Self {
            shared: shared.clone(),
        };
        let addr = start_mock_bot_api(shared, stop);
        (bot, addr)
    }

    fn push_update(&self, update: Value) {
        let (lock, cv) = &*self.shared;
        let mut g = lock.lock();
        g.updates.push(update);
        cv.notify_all();
    }

    fn wait_until<F>(&self, label: &str, pred: F)
    where
        F: Fn(&MockBotState) -> bool,
    {
        let (lock, cv) = &*self.shared;
        let deadline = Instant::now() + TEST_TIMEOUT;
        let mut g = lock.lock();
        while !pred(&g) {
            let rem = deadline.saturating_duration_since(Instant::now());
            assert!(
                !rem.is_zero(),
                "timed out waiting for mock bot condition: {label}"
            );
            let _ = cv.wait_for(&mut g, rem);
        }
    }

    fn snapshot(&self) -> parking_lot::MutexGuard<'_, MockBotState> {
        self.shared.0.lock()
    }
}

fn start_mock_bot_api(
    shared: Arc<(Mutex<MockBotState>, Condvar)>,
    stop: Arc<AtomicBool>,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();

    thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let shared = shared.clone();
                    let stop = stop.clone();
                    thread::spawn(move || {
                        handle_http_connection(&mut stream, &shared, &stop);
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    format!("http://{addr}")
}

fn handle_http_connection(
    stream: &mut std::net::TcpStream,
    shared: &Arc<(Mutex<MockBotState>, Condvar)>,
    stop: &AtomicBool,
) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let hdr_end = loop {
        let Ok(n) = stream.read(&mut tmp) else { return };
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_bytes(&buf, b"\r\n\r\n") {
            break pos;
        }
    };
    let headers = String::from_utf8_lossy(&buf[..hdr_end]).into_owned();
    let content_len = headers
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let content_type = headers
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case("content-type")
                .then(|| v.trim().to_owned())
        })
        .unwrap_or_default();

    while buf.len() < hdr_end + 4 + content_len {
        let Ok(n) = stream.read(&mut tmp) else { return };
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&tmp[..n]);
    }

    let request_line = headers.lines().next().unwrap_or("");
    let path = request_line.split_whitespace().nth(1).unwrap_or("");
    let raw_body = &buf[hdr_end + 4..hdr_end + 4 + content_len];

    // GET /file/bot<token>/<file_path>
    if let Some((_, file_rel)) = path.split_once("/file/bot")
        && let Some((_, file_path)) = file_rel.split_once('/')
    {
        let (lock, _cv) = &**shared;
        let bytes = {
            let g = lock.lock();
            g.files
                .values()
                .find(|(p, _)| p == file_path)
                .map(|(_, b)| b.clone())
        };
        if let Some(data) = bytes {
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                data.len()
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(&data);
        } else {
            let body = r#"{"ok":false,"error_code":404,"description":"file not found"}"#;
            let resp = format!(
                "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
        return;
    }

    let method = path.rsplit('/').next().unwrap_or("");
    let payload: Value = serde_json::from_slice(raw_body).unwrap_or(Value::Null);
    let (lock, cv) = &**shared;

    if method == "getUpdates" {
        let mut g = lock.lock();
        g.get_updates_calls += 1;
        cv.notify_all();
        if g.hang_get_updates > 0 {
            g.hang_get_updates -= 1;
            g.hung_polls += 1;
            let deadline = Instant::now() + TEST_TIMEOUT;
            while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
                let _ = cv.wait_for(&mut g, Duration::from_millis(25));
            }
            g.hung_polls -= 1;
            return;
        }
        if let Some((status, err_body)) = g.fail_get_updates.pop_front() {
            let body = err_body.to_string();
            let resp = format!(
                "HTTP/1.1 {status} Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            return;
        }
        let offset = payload["offset"].as_i64().unwrap_or(0);
        // As Telegram's server does: asking from an offset confirms what is below it, which it
        // forgets; one more than 10 past the newest id is ignored, and the oldest answered.
        if let Some(newest) = g.updates.last() {
            g.tail = newest["update_id"].as_i64().unwrap_or(0) + 1;
        }
        let offset = if offset > g.tail + 10 { 0 } else { offset };
        g.updates
            .retain(|u| u["update_id"].as_i64().unwrap_or(0) >= offset);
        cv.notify_all();
        let has_updates = |s: &MockBotState| {
            s.updates
                .iter()
                .any(|u| u["update_id"].as_i64().unwrap_or(0) >= offset)
        };
        if !has_updates(&g) && !stop.load(Ordering::Relaxed) {
            let _ = cv.wait_for(&mut g, Duration::from_millis(25));
        }
        let batch: Vec<Value> = g
            .updates
            .iter()
            .filter(|u| u["update_id"].as_i64().unwrap_or(0) >= offset)
            .cloned()
            .collect();
        g.delivered += batch.len();
        cv.notify_all();
        let body = json!({"ok": true, "result": batch}).to_string();
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(resp.as_bytes());
        return;
    }

    let (status, body_val) = {
        let mut g = lock.lock();
        if method == "getFile" && g.hold_get_file {
            g.held_files += 1;
            cv.notify_all();
            while g.hold_get_file && !stop.load(Ordering::Relaxed) {
                let _ = cv.wait_for(&mut g, Duration::from_millis(25));
            }
            g.held_files -= 1;
        }
        let out = match method {
            "getMe" => {
                if let Some((s, b)) = g.get_me_error.clone() {
                    (s, b)
                } else {
                    (
                        200u16,
                        json!({"ok": true, "result": {"id": 999, "is_bot": true, "username": "grp_bot"}}),
                    )
                }
            }
            "getFile" => {
                if let Some((s, b)) = g.fail_get_file.pop_front() {
                    (s, b)
                } else {
                    let fid = payload["file_id"].as_str().unwrap_or("");
                    if let Some((fpath, bytes)) = g.files.get(fid) {
                        (
                            200u16,
                            json!({
                                "ok": true,
                                "result": {
                                    "file_id": fid,
                                    "file_unique_id": format!("u-{fid}"),
                                    "file_size": bytes.len(),
                                    "file_path": fpath
                                }
                            }),
                        )
                    } else {
                        (
                            400u16,
                            json!({"ok": false, "error_code": 400, "description": "Bad Request: invalid file_id"}),
                        )
                    }
                }
            }
            "sendMessage" => {
                let to_deleted = payload["reply_to_message_id"]
                    .as_i64()
                    .is_some_and(|id| g.deleted.contains(&id))
                    && payload["allow_sending_without_reply"] != true;
                if let Some((s, b)) = g.send_scripted_errors.pop_front() {
                    (s, b)
                } else if to_deleted {
                    (
                        400u16,
                        json!({"ok": false, "error_code": 400,
                            "description": "Bad Request: message to be replied not found"}),
                    )
                } else {
                    let id = 800 + g.sent_messages.len() as i64;
                    let mut recorded = payload.clone();
                    recorded["__assigned_message_id"] = json!(id);
                    g.sent_messages.push(recorded);
                    (
                        200u16,
                        json!({"ok": true, "result": {"message_id": id, "chat": {"id": payload["chat_id"]}}}),
                    )
                }
            }
            "sendPhoto" | "sendMediaGroup" | "sendVideo" | "sendAudio" | "sendDocument" => {
                if let Some((s, b)) = g.send_scripted_errors.pop_front() {
                    (s, b)
                } else {
                    let parts = parse_multipart(&content_type, raw_body);
                    let mut fields = HashMap::new();
                    let mut files = Vec::new();
                    for part in parts {
                        if let Some(fname) = part.filename {
                            files.push((part.name, fname, part.body));
                        } else {
                            fields.insert(
                                part.name,
                                String::from_utf8_lossy(&part.body).into_owned(),
                            );
                        }
                    }
                    let chat_id = fields
                        .get("chat_id")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    let base_id = 900 + g.uploads.len() as i64;
                    let file_count = files.len().max(1);
                    g.uploads.push(RecordedUpload {
                        method: method.to_owned(),
                        fields,
                        files,
                    });
                    if method == "sendMediaGroup" {
                        let msgs: Vec<Value> = (0..file_count)
                            .map(|i| json!({"message_id": base_id + i as i64, "chat": {"id": chat_id}}))
                            .collect();
                        (200u16, json!({"ok": true, "result": msgs}))
                    } else {
                        (
                            200u16,
                            json!({"ok": true, "result": {"message_id": base_id, "chat": {"id": chat_id}}}),
                        )
                    }
                }
            }
            "setMessageReaction" => {
                g.reactions.push(payload);
                (200u16, json!({"ok": true, "result": true}))
            }
            "sendChatAction" => {
                g.chat_actions.push(payload);
                (200u16, json!({"ok": true, "result": true}))
            }
            _ => (200u16, json!({"ok": true, "result": true})),
        };
        if g.hang == Some(method) {
            g.hung += 1;
            cv.notify_all();
            while g.hang == Some(method) && !stop.load(Ordering::Relaxed) {
                let _ = cv.wait_for(&mut g, Duration::from_millis(25));
            }
            g.hung -= 1;
        }
        cv.notify_all();
        out
    };

    let body = body_val.to_string();
    let resp = format!(
        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
}

#[derive(Clone)]
struct ResumePlan {
    target_agent: AgentInfo,
    unready_polls_remaining: usize,
    blocked_on_poll: Option<String>,
    unknown_state_once: bool,
}

#[derive(Clone)]
struct PendingPromptScript {
    result: Result<Value, String>,
    on_submit: Option<(String, Option<String>)>,
}

struct FakeWorkerState {
    conn_id: u64,
    agents: Vec<AgentInfo>,
    history: Vec<Value>,
    transcripts: HashMap<String, Vec<Value>>,
    read_agent_input_ready: HashMap<String, bool>,
    resume_plan: Option<ResumePlan>,
    resume_calls: Vec<String>,
    prompts: Vec<Value>,
    scripted_prompts: VecDeque<PendingPromptScript>,
    subscriptions: Vec<Topic>,
    health_reports: Vec<Value>,
    services_registered: bool,
    agents_list_polls: usize,
    next_call_id: u64,
    pending_service_calls: HashMap<u64, ServiceCall>,
    service_replies: HashMap<u64, Value>,
    events: VecDeque<Event>,
    /// Each `alert` the plugin set: what it told the owner.
    alerts: Vec<Value>,
    /// While set, a transcript can't be read; how often it was tried.
    unreadable: bool,
    failed_reads: usize,
    /// While set, a read gives one message a page, and fails once so many pages were read.
    pages: Option<usize>,
    /// While set, a history can't be read.
    no_history: bool,
    /// The next read starts at the transcript's end, as when its cursor is no longer good.
    reset: bool,
    /// While set, the worker that has a conversation asked for by name can't be asked.
    unreachable: bool,
    /// The conversations of processes that exited were deleted.
    deleted: bool,
    /// Until when the agent's last record is held back from its reads.
    held_until_ms: Option<i64>,
    /// How often a conversation was read or asked for by name.
    asked: usize,
    /// Each conversation's history as the worker lists it.
    shown: HashMap<String, Vec<Value>>,
    /// While set, the worker takes no alert.
    refuse_alerts: bool,
    /// What `coordinator_status` answers.
    coordinator: Value,
    /// Calls of this method wait while it is named here.
    hold: Option<&'static str>,
    held: usize,
}

impl FakeWorkerState {
    fn new(conn_id: u64) -> Self {
        Self {
            conn_id,
            agents: Vec::new(),
            history: Vec::new(),
            transcripts: HashMap::new(),
            read_agent_input_ready: HashMap::new(),
            resume_plan: None,
            resume_calls: Vec::new(),
            prompts: Vec::new(),
            scripted_prompts: VecDeque::new(),
            subscriptions: Vec::new(),
            health_reports: Vec::new(),
            services_registered: false,
            agents_list_polls: 0,
            next_call_id: 1,
            pending_service_calls: HashMap::new(),
            service_replies: HashMap::new(),
            events: VecDeque::new(),
            alerts: Vec::new(),
            unreadable: false,
            failed_reads: 0,
            pages: None,
            no_history: false,
            reset: false,
            unreachable: false,
            deleted: false,
            held_until_ms: None,
            asked: 0,
            shown: HashMap::new(),
            refuse_alerts: false,
            coordinator: json!({}),
            hold: None,
            held: 0,
        }
    }
}

impl FakeWorkerState {
    /// Adds a prompt, or another entry `more` tells of, to the history of `key`.
    fn show(&mut self, key: &str, text: &str, more: Value) {
        let shown = self.shown.entry(key.to_owned()).or_default();
        let mut entry = json!({
            "owner": true, "text": text, "key": shown.len() + 1,
            "ts_ms": vendetta_protocol::now_ms()
        });
        let entry_fields = entry.as_object_mut().unwrap();
        entry_fields.extend(more.as_object().unwrap().clone());
        shown.push(entry);
    }

    /// The agent of `key` writes a final reply, as its record `id`: its reads and its history
    /// have it. `more` is what else it carries.
    fn reply(&mut self, key: &str, id: &str, text: &str, more: Value) {
        let mut message = json!({
            "id": id, "text": text, "schedule_run": null,
            "final_reference": {
                "provider": "claude", "session_id": "s", "conversation": "c", "path": "/t",
                "record_id": id, "digest": "d", "offset": 0, "device": 0, "inode": 0
            }
        });
        let message_fields = message.as_object_mut().unwrap();
        message_fields.extend(more.as_object().unwrap().clone());
        let error = message["error"] == true;
        self.transcripts
            .entry(key.to_owned())
            .or_default()
            .push(message);
        self.show(
            key,
            text,
            json!({"owner": false, "record": id, "error": error}),
        );
    }

    /// The conversation an agent's or a history entry's `id` names.
    fn key_of(&self, id: &str) -> String {
        let live = self.agents.iter().find(|agent| agent.id == id);
        live.map(|agent| agent.conversation_key.clone())
            .or_else(|| {
                let left = self.history.iter().find(|entry| entry["id"] == id)?;
                left["conversation_key"].as_str().map(str::to_owned)
            })
            .unwrap_or_default()
    }
}

#[derive(Clone)]
struct FakeWorker {
    shared: Arc<(Mutex<FakeWorkerState>, Condvar)>,
}

impl FakeWorker {
    fn new() -> Self {
        let conn_id = NEXT_CONN_ID.fetch_add(1, Ordering::Relaxed);
        Self {
            shared: Arc::new((Mutex::new(FakeWorkerState::new(conn_id)), Condvar::new())),
        }
    }

    fn client(&self, stop: Arc<AtomicBool>) -> FakeWorkerClient {
        FakeWorkerClient {
            shared: self.shared.clone(),
            stop,
        }
    }

    fn wait_until<F>(&self, label: &str, pred: F)
    where
        F: Fn(&FakeWorkerState) -> bool,
    {
        let (lock, cv) = &*self.shared;
        let deadline = Instant::now() + TEST_TIMEOUT;
        let mut g = lock.lock();
        while !pred(&g) {
            let rem = deadline.saturating_duration_since(Instant::now());
            assert!(
                !rem.is_zero(),
                "timed out waiting for fake worker condition: {label}"
            );
            let _ = cv.wait_for(&mut g, rem);
        }
    }

    fn set_agent_state(&self, agent_id: &str, state: State, question_pending: bool) {
        let (lock, cv) = &*self.shared;
        let mut g = lock.lock();
        for agent in &mut g.agents {
            if agent.id == agent_id {
                agent.state = state;
                agent.question_pending = question_pending;
            }
        }
        g.events.push_back(Event::Agents);
        cv.notify_all();
    }

    /// How often the agents had been listed when it left.
    fn move_agent_to_history(&self, agent_id: &str, cwd: &Path) -> usize {
        let (lock, cv) = &*self.shared;
        let mut g = lock.lock();
        if let Some(pos) = g.agents.iter().position(|a| a.id == agent_id) {
            let agent = g.agents.remove(pos);
            let listing = history_listing(&agent.id, &agent.conversation_key, &agent.title, cwd);
            g.history.push(listing);
        }
        g.events.push_back(Event::Agents);
        g.events.push_back(Event::History);
        cv.notify_all();
        g.agents_list_polls
    }

    /// Makes calls of `method` wait, until `None` or the loop's stop.
    fn hold(&self, method: Option<&'static str>) {
        let (lock, cv) = &*self.shared;
        lock.lock().hold = method;
        cv.notify_all();
    }

    fn append_reply(&self, conversation_key: &str, id: &str, text: &str, emit_transcript: bool) {
        let (lock, cv) = &*self.shared;
        let mut g = lock.lock();
        g.reply(conversation_key, id, text, json!({}));
        if emit_transcript {
            let process_key = g
                .agents
                .iter()
                .find(|a| a.conversation_key == conversation_key)
                .map(|a| a.process_key.clone())
                .unwrap_or_else(|| format!("proc-{conversation_key}"));
            g.events.push_back(Event::Transcript { process_key });
        }
        cv.notify_all();
    }

    fn call_post_service(&self, args: Value, caller: Caller) -> Value {
        let id = {
            let (lock, cv) = &*self.shared;
            let mut g = lock.lock();
            let id = g.next_call_id;
            g.next_call_id += 1;
            g.pending_service_calls.insert(
                id,
                ServiceCall {
                    call: id,
                    service: PLUGIN.to_owned(),
                    method: "post".to_owned(),
                    args,
                    caller,
                    deadline_ms: vendetta_protocol::now_ms() + 30_000,
                },
            );
            g.events.push_back(Event::ServiceCall {
                call: id,
                service: PLUGIN.to_owned(),
            });
            cv.notify_all();
            id
        };
        self.wait_until("service reply", |g| g.service_replies.contains_key(&id));
        self.shared.0.lock().service_replies.remove(&id).unwrap()
    }
}

struct FakeWorkerClient {
    shared: Arc<(Mutex<FakeWorkerState>, Condvar)>,
    stop: Arc<AtomicBool>,
}

impl WorkerClient for FakeWorkerClient {
    fn subscribe(&self, topics: &[Topic]) -> Result<()> {
        let (lock, cv) = &*self.shared;
        let mut g = lock.lock();
        g.subscriptions = topics.to_vec();
        cv.notify_all();
        Ok(())
    }

    fn next_event(&self, timeout: Duration) -> Result<Option<Event>> {
        let (lock, cv) = &*self.shared;
        let mut g = lock.lock();
        if let Some(ev) = g.events.pop_front() {
            return Ok(Some(ev));
        }
        if self.stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let _ = cv.wait_for(&mut g, timeout);
        Ok(g.events.pop_front())
    }

    fn drain_events(&self) -> Result<Vec<Event>> {
        let (lock, _cv) = &*self.shared;
        let mut g = lock.lock();
        Ok(g.events.drain(..).collect())
    }

    fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.call_timeout(method, params, Duration::from_secs(30))
    }

    /// The fake worker never closes the connection. Stopping the loop is not
    /// a closed connection: read as one, a stop between the loop's check of
    /// `stop` and of this failed the run with "Control connection closed".
    fn closed(&self) -> bool {
        false
    }

    fn call_timeout(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value> {
        let (lock, cv) = &*self.shared;
        {
            let mut g = lock.lock();
            if g.hold == Some(method) {
                g.held += 1;
                cv.notify_all();
                while g.hold == Some(method) && !self.stop.load(Ordering::Relaxed) {
                    let _ = cv.wait_for(&mut g, Duration::from_millis(25));
                }
                g.held -= 1;
            }
        }
        match method {
            "report_health" => {
                let mut g = lock.lock();
                g.health_reports.push(params);
                cv.notify_all();
                Ok(json!({}))
            }
            "set_services" => {
                let conn_id = lock.lock().conn_id;
                let decls: Vec<ServiceDeclaration> =
                    serde_json::from_value(params["services"].clone())?;
                {
                    let _turn = SERVICES.lock();
                    vendetta_plugins::services::set(conn_id, PLUGIN, &decls)?;
                    vendetta_plugins::services::forget(conn_id);
                }
                let mut g = lock.lock();
                g.services_registered = true;
                cv.notify_all();
                Ok(json!({}))
            }
            "service_take" => {
                let id = params["call"].as_u64().unwrap_or(0);
                let mut g = lock.lock();
                let call = g
                    .pending_service_calls
                    .remove(&id)
                    .context("missing pending service call")?;
                Ok(serde_json::to_value(call)?)
            }
            "service_reply" => {
                let id = params["call"].as_u64().unwrap_or(0);
                let mut g = lock.lock();
                g.service_replies.insert(id, params);
                cv.notify_all();
                Ok(json!({}))
            }
            "alert" => {
                let mut g = lock.lock();
                if g.refuse_alerts {
                    bail!("Control connection is closed");
                }
                g.alerts.push(params);
                cv.notify_all();
                Ok(json!({"id": 1}))
            }
            "list_agents" => {
                let mut g = lock.lock();
                g.agents_list_polls += 1;
                cv.notify_all();
                Ok(json!({ "agents": g.agents }))
            }
            "list_history" => {
                let mut g = lock.lock();
                let key_filter = params.get("conversation_key").and_then(Value::as_str);
                if key_filter.is_some() {
                    g.asked += 1;
                    cv.notify_all();
                    if g.unreachable {
                        bail!("worker_unreachable: asking worker w1 for its history");
                    }
                }
                let entries: Vec<Value> = if let Some(filter) = key_filter {
                    g.history
                        .iter()
                        .filter(|e| e["conversation_key"].as_str() == Some(filter))
                        .cloned()
                        .collect()
                } else {
                    g.history.clone()
                };
                let deleted: Vec<Value> = key_filter
                    .filter(|_| g.deleted)
                    .map(|key| json!({"conversation_key": key}))
                    .into_iter()
                    .collect();
                Ok(json!({ "entries": entries, "deleted": deleted }))
            }
            "resume_agent" => {
                let mut g = lock.lock();
                let id = params["id"].as_str().unwrap_or("").to_owned();
                g.resume_calls.push(id.clone());
                if let Some(plan) = g.resume_plan.clone() {
                    let key = plan.target_agent.conversation_key.clone();
                    let ready = plan.unready_polls_remaining == 0;
                    g.read_agent_input_ready
                        .insert(plan.target_agent.id.clone(), ready);
                    g.agents.retain(|a| a.conversation_key != key);
                    g.agents.push(plan.target_agent);
                    g.history
                        .retain(|h| h["conversation_key"].as_str() != Some(&key));
                    g.events.push_back(Event::Agents);
                    cv.notify_all();
                    Ok(json!({
                        "target": "",
                        "server_key": "test",
                        "next": "",
                    }))
                } else {
                    bail!("no resume plan configured for {id}");
                }
            }
            "read_agent" => {
                let mut g = lock.lock();
                let id = params["id"].as_str().unwrap_or("");
                let mut blocked_now: Option<String> = None;
                let mut became_ready = false;
                if let Some(plan) = g.resume_plan.as_mut()
                    && plan.target_agent.id == id
                {
                    if let Some(reason) = plan.blocked_on_poll.take() {
                        blocked_now = Some(reason);
                    } else if plan.unready_polls_remaining > 0 {
                        plan.unready_polls_remaining -= 1;
                        if plan.unready_polls_remaining == 0 {
                            became_ready = true;
                        }
                    }
                }
                if let Some(reason) = blocked_now {
                    match reason.as_str() {
                        "working" => {
                            if let Some(a) = g.agents.iter_mut().find(|a| a.id == id) {
                                a.state = State::Running;
                            }
                            return Ok(json!({
                                "id": id,
                                "untrusted": true,
                                "input_ready": false,
                                "input_blocked_reason": "working"
                            }));
                        }
                        "approval" => {
                            if let Some(a) = g.agents.iter_mut().find(|a| a.id == id) {
                                a.state = State::Approval;
                            }
                            return Ok(json!({
                                "id": id,
                                "untrusted": true,
                                "input_ready": false,
                                "input_blocked_reason": "approval"
                            }));
                        }
                        "question_pending" => {
                            if let Some(a) = g.agents.iter_mut().find(|a| a.id == id) {
                                a.question_pending = true;
                            }
                            return Ok(json!({
                                "id": id,
                                "untrusted": true,
                                "input_ready": false,
                                "input_blocked_reason": "question_pending"
                            }));
                        }
                        _ => {}
                    }
                }
                if became_ready {
                    g.read_agent_input_ready.insert(id.to_owned(), true);
                }
                let ready = g.read_agent_input_ready.get(id).copied().unwrap_or(true);
                Ok(json!({
                    "id": id,
                    "untrusted": true,
                    "input_ready": ready,
                    "input_blocked_reason": null,
                }))
            }
            "read_agent_messages" => {
                let mut g = lock.lock();
                g.asked += 1;
                cv.notify_all();
                let out_of_pages = g.pages == Some(0);
                if let Some(pages) = &mut g.pages {
                    *pages = pages.saturating_sub(1);
                }
                if g.unreadable || out_of_pages {
                    g.failed_reads += 1;
                    cv.notify_all();
                    bail!("not written yet");
                }
                let id = params["id"].as_str().unwrap_or("");
                let key = g.key_of(id);
                let reset = !params["cursor"].is_null() && std::mem::take(&mut g.reset);
                let list = g.transcripts.get(&key).map(Vec::as_slice).unwrap_or(&[]);
                let cursor: usize = params["cursor"]
                    .as_str()
                    .and_then(|c| c.parse().ok())
                    .unwrap_or(list.len());
                let slice = if params["cursor"].is_null() || cursor > list.len() {
                    &[]
                } else {
                    &list[cursor..]
                };
                let slice = if reset { &[] } else { slice };
                let more = slice.len().saturating_sub(1);
                let more = if g.pages.is_some() { more } else { 0 };
                Ok(json!({
                    "id": id,
                    "supported": true,
                    "messages": slice[..slice.len() - more],
                    "cursor": (list.len() - more).to_string(),
                    "reset": reset,
                    "has_more": more > 0,
                    "untrusted": false,
                    "local_root": null,
                    "held_until_ms": g.held_until_ms,
                }))
            }
            "plugin_prompt" => {
                let mut g = lock.lock();
                g.prompts.push(params.clone());
                let id = params["id"].as_str().unwrap_or("").to_owned();
                let key = g.key_of(&id);
                let text = params["text"].as_str().unwrap_or("").to_owned();
                if let Some(plan) = g.resume_plan.as_mut()
                    && plan.target_agent.id == id
                    && plan.unknown_state_once
                {
                    plan.unknown_state_once = false;
                    cv.notify_all();
                    return Ok(json!({
                        "id": id,
                        "submitted": false,
                        "reason": "unknown_state",
                        "message": "unknown_state",
                    }));
                }
                if let Some(script) = g.scripted_prompts.pop_front() {
                    let taken = matches!(&script.result, Ok(val) if val["submitted"] == true);
                    if taken {
                        g.show(&key, &text, json!({}));
                    }
                    if taken && let Some((new_state, opt_reply)) = script.on_submit {
                        let state_enum: State =
                            serde_json::from_value(json!(new_state)).unwrap_or(State::Running);
                        if let Some(agent) = g.agents.iter_mut().find(|a| a.id == id) {
                            agent.state = state_enum;
                        }
                        if let Some(reply) = opt_reply {
                            let msg_id = format!("auto-{}", g.prompts.len());
                            g.reply(&key, &msg_id, &reply, json!({}));
                        }
                    }
                    cv.notify_all();
                    return script.result.map_err(|msg| anyhow!("{msg}"));
                }
                let live_state = g
                    .agents
                    .iter()
                    .find(|a| a.id == id)
                    .map(|a| (a.state, a.question_pending));
                let out = match live_state {
                    Some((State::Input, false)) => {
                        g.show(&key, &text, json!({}));
                        Ok(json!({ "id": id, "submitted": true }))
                    }
                    Some((State::Approval, _)) => Ok(json!({
                        "id": id,
                        "submitted": false,
                        "reason": "approval",
                        "message": "Agent is waiting for approval.",
                    })),
                    Some((_, true)) => Ok(json!({
                        "id": id,
                        "submitted": false,
                        "reason": "question_pending",
                        "message": "Agent is waiting for an answer.",
                    })),
                    Some((State::Running, false)) => Ok(json!({
                        "id": id,
                        "submitted": false,
                        "reason": "busy",
                        "message": "Agent is busy.",
                    })),
                    _ => Ok(json!({
                        "id": id,
                        "submitted": false,
                        "reason": "gone",
                        "message": "Agent exited.",
                    })),
                };
                cv.notify_all();
                out
            }
            "process_gone" => Ok(json!({"gone": true, "project_removed": false})),
            "read_agent_history" => {
                let g = lock.lock();
                if g.no_history {
                    bail!("Exact transcript is temporarily unavailable");
                }
                let key = g.key_of(params["id"].as_str().unwrap_or(""));
                let shown = g.shown.get(&key).cloned().unwrap_or_default();
                Ok(json!({"supported": true, "messages": shown}))
            }
            "coordinator_status" => Ok(lock.lock().coordinator.clone()),
            "prompts" => Ok(json!({"prompts": []})),
            other => bail!("unexpected RPC in FakeWorker: {other}"),
        }
    }
}

struct TestHarness {
    _tmp: tempfile::TempDir,
    state_dir: PathBuf,
    worker: FakeWorker,
    bot: MockBot,
    bot_stop: Arc<AtomicBool>,
    api_base: String,
    settings: Settings,
    config: PollConfig,
    stop: Option<Arc<AtomicBool>>,
    handle: Option<thread::JoinHandle<Result<()>>>,
}

impl TestHarness {
    fn start(worker: FakeWorker, bot_init: MockBotState, settings_val: Value) -> Self {
        Self::start_with(
            worker,
            bot_init,
            settings_val,
            fast_poll_config(),
            Duration::from_secs(5),
        )
    }

    fn start_with(
        worker: FakeWorker,
        bot_init: MockBotState,
        settings_val: Value,
        config: PollConfig,
        bot_timeout: Duration,
    ) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let state_dir = tmp.path().join("state");
        Self::spawn_in(
            tmp,
            state_dir,
            SpawnTarget {
                worker,
                bot_init,
                settings_val,
                config,
                bot_timeout,
            },
        )
    }

    fn spawn_in(tmp: tempfile::TempDir, state_dir: PathBuf, target: SpawnTarget) -> Self {
        let SpawnTarget {
            worker,
            bot_init,
            settings_val,
            config,
            bot_timeout,
        } = target;
        let settings: Settings = serde_json::from_value(settings_val).unwrap();
        let bot_stop = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (bot, api_base) = MockBot::new(bot_init, bot_stop.clone());
        let handle = Self::launch_loop(
            &state_dir,
            &worker,
            &api_base,
            &settings,
            &config,
            bot_timeout,
            stop.clone(),
        );
        Self {
            _tmp: tmp,
            state_dir,
            worker,
            bot,
            bot_stop,
            api_base,
            settings,
            config,
            stop: Some(stop),
            handle: Some(handle),
        }
    }

    fn launch_loop(
        state_dir: &Path,
        worker: &FakeWorker,
        api_base: &str,
        settings: &Settings,
        config: &PollConfig,
        bot_timeout: Duration,
        stop: Arc<AtomicBool>,
    ) -> thread::JoinHandle<Result<()>> {
        let token = format!("999:{}", "x".repeat(35));
        // As in production: the plugin's stop is not the client's own.
        let mut client = BotClient::for_test(&token, api_base, Arc::default()).unwrap();
        client.set_request_timeout(bot_timeout);
        let identity = client.get_me().unwrap();
        let store = StateStore::open_in(state_dir.to_path_buf()).unwrap();
        let feed = worker.client(stop.clone());
        let actions = worker.client(stop.clone());
        let settings = settings.clone();
        let config = *config;
        thread::spawn(move || {
            run_loop(
                settings,
                store,
                RuntimeClients {
                    bot: client,
                    identity,
                    feed,
                    actions,
                },
                stop,
                config,
            )
        })
    }

    fn restart(&mut self) {
        self.stop_loop();
        let conn_id = NEXT_CONN_ID.fetch_add(1, Ordering::Relaxed);
        {
            let mut g = self.worker.shared.0.lock();
            g.conn_id = conn_id;
            g.services_registered = false;
            g.events.clear();
        }
        let stop = Arc::new(AtomicBool::new(false));
        let handle = Self::launch_loop(
            &self.state_dir,
            &self.worker,
            &self.api_base,
            &self.settings,
            &self.config,
            Duration::from_secs(5),
            stop.clone(),
        );
        self.stop = Some(stop);
        self.handle = Some(handle);
        self.wait_ready();
    }

    fn wait_ready(&self) {
        self.worker
            .wait_until("startup ready", |w| w.services_registered);
    }

    /// Waits until the loop's saved state satisfies `pred`: what the loop made of what it
    /// read, where the fake worker's counts tell only that it asked.
    fn wait_saved<F>(&self, label: &str, pred: F)
    where
        F: Fn(&Value) -> bool,
    {
        let deadline = Instant::now() + TEST_TIMEOUT;
        loop {
            let saved = std::fs::read(self.state_dir.join("state.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or(Value::Null);
            if pred(&saved) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for the loop's saved state: {label}: {saved}"
            );
            // sleep-ok: the loop's saved state is a file it writes, with no event to wait on
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn stop_loop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::Release);
            let (_, wcv) = &*self.worker.shared;
            wcv.notify_all();
            let (_, bcv) = &*self.bot.shared;
            bcv.notify_all();
        }
        if let Some(h) = self.handle.take() {
            let res = h.join();
            if !thread::panicking() {
                res.unwrap().unwrap();
            }
        }
    }
}

impl Drop for TestHarness {
    fn drop(&mut self) {
        self.stop_loop();
        self.bot_stop.store(true, Ordering::Release);
        let (_, bcv) = &*self.bot.shared;
        bcv.notify_all();
    }
}

#[test]
fn e2e_startup_validation_rejects_bad_config_and_failed_get_me() {
    let invalid_settings: Settings = serde_json::from_value(json!({
        "token": {"env": "TG_TEST_TOKEN"},
        "allowed_user_ids": [0],
        "groups": [{"chat_id": -1001, "title": "api"}]
    }))
    .unwrap();
    let err = validate(&invalid_settings).unwrap_err();
    assert!(err.to_string().contains("allowed_user_ids"));

    let bad_toml = "[plugins.telegram-group]\nenabled = true\ntoken = { env = \"T\" }\nallowed_user_ids = [1]\ngroups = [{ chat_id = 123, title = \"a\" }]\n";
    let parsed = parse_plugin_table::<Settings>(bad_toml, PLUGIN).unwrap();
    let err = validate(&parsed.settings.unwrap()).unwrap_err();
    assert!(err.to_string().contains("negative"));

    let stop = Arc::new(AtomicBool::new(false));
    let (_bot, api_base) = MockBot::new(
        MockBotState {
            get_me_error: Some((
                401,
                json!({"ok": false, "error_code": 401, "description": "Unauthorized"}),
            )),
            ..Default::default()
        },
        stop.clone(),
    );
    let client =
        BotClient::for_test(&format!("999:{}", "x".repeat(35)), &api_base, stop.clone()).unwrap();
    let me_err = client.get_me().unwrap_err();
    assert!(me_err.to_string().contains("401") || me_err.to_string().contains("Unauthorized"));
    stop.store(true, Ordering::Release);
}

#[test]
fn e2e_forum_topic_mentions_status_help_and_filtering() {
    let tmp = tempfile::tempdir().unwrap();
    let worker = FakeWorker::new();
    {
        let mut w = worker.shared.0.lock();
        w.agents.push(live_agent(
            "ag-1",
            "conv-1",
            "backend-api",
            "input",
            tmp.path(),
        ));
    }
    let harness = TestHarness::start(
        worker,
        MockBotState::default(),
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{
                "chat_id": -1001,
                "title": "^backend-api$",
                "label": "custom-lbl",
                "allowed_user_ids": [99]
            }]
        }),
    );
    harness.wait_ready();

    // 1) Unlisted user (id 123), another bot, and plain unaddressed message must all be ignored.
    harness.bot.push_update(json!({
        "update_id": 1,
        "message": {
            "message_id": 1,
            "from": {"id": 123, "is_bot": false, "username": "stranger"},
            "chat": {"id": -1001, "type": "supergroup"},
            "message_thread_id": 77,
            "date": 1700000001,
            "text": "@grp_bot steal keys",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    harness.bot.push_update(json!({
        "update_id": 2,
        "message": {
            "message_id": 2,
            "from": {"id": 99, "is_bot": true, "username": "other_bot"},
            "chat": {"id": -1001, "type": "supergroup"},
            "message_thread_id": 77,
            "date": 1700000002,
            "text": "@grp_bot from bot",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    harness.bot.push_update(json!({
        "update_id": 3,
        "message": {
            "message_id": 3,
            "from": {"id": 99, "is_bot": false, "username": "pergroup_alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "message_thread_id": 77,
            "date": 1700000003,
            "text": "just chatting with team"
        }
    }));
    // 2) /status and /help + valid mention from per-group allowed_user_id 99 in topic 77.
    harness.bot.push_update(json!({
        "update_id": 4,
        "message": {
            "message_id": 10,
            "from": {"id": 99, "is_bot": false, "username": "pergroup_alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "message_thread_id": 77,
            "date": 1700000004,
            "text": "/status@grp_bot",
            "entities": [{"type": "bot_command", "offset": 0, "length": 15}]
        }
    }));
    harness.bot.push_update(json!({
        "update_id": 5,
        "message": {
            "message_id": 11,
            "from": {"id": 99, "is_bot": false, "username": "pergroup_alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "message_thread_id": 77,
            "date": 1700000005,
            "text": "/help@grp_bot",
            "entities": [{"type": "bot_command", "offset": 0, "length": 13}]
        }
    }));
    harness.bot.push_update(json!({
        "update_id": 6,
        "message": {
            "message_id": 12,
            "from": {"id": 99, "is_bot": false, "username": "pergroup_alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "message_thread_id": 77,
            "date": 1700000006,
            "text": "@grp_bot check **Topic** status",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));

    harness
        .worker
        .wait_until("prompt submitted", |w| w.prompts.len() == 1);
    {
        let w = harness.worker.shared.0.lock();
        assert_eq!(w.prompts[0]["label"], "custom-lbl");
        assert_eq!(
            w.prompts[0]["text"],
            "[Telegram @pergroup_alice]: check **Topic** status"
        );
    }

    // Typing action + reply posted in the same forum topic as a reply to message 12.
    harness
        .worker
        .set_agent_state("ag-1", State::Running, false);
    harness
        .bot
        .wait_until("typing chat action", |b| !b.chat_actions.is_empty());

    harness
        .worker
        .append_reply("conv-1", "m-topic", "**All good** in topic 🚀", true);
    harness.worker.set_agent_state("ag-1", State::Input, false);

    harness
        .bot
        .wait_until("3 sent messages (/status, /help, reply)", |b| {
            b.sent_messages.len() >= 3
        });
    let b = harness.bot.snapshot();
    assert!(b.sent_messages.iter().any(|m| {
        m["message_thread_id"] == 77
            && m["reply_to_message_id"] == 10
            && m["text"]
                .as_str()
                .is_some_and(|t| t.contains("backend-api") && t.contains("ready"))
    }));
    assert!(b.sent_messages.iter().any(|m| {
        m["message_thread_id"] == 77
            && m["reply_to_message_id"] == 11
            && m["text"]
                .as_str()
                .is_some_and(|t| t.contains("/status") && t.contains("@grp_bot"))
    }));
    let reply = b
        .sent_messages
        .iter()
        .find(|m| m["reply_to_message_id"] == 12)
        .expect("missing topic reply");
    assert_eq!(reply["message_thread_id"], 77);
    assert_eq!(reply["text"], "All good in topic 🚀");
    assert!(reply.get("entities").is_some());
    assert!(
        b.chat_actions.iter().any(|a| a["chat_id"] == -1001
            && a["message_thread_id"] == 77
            && a["action"] == "typing")
    );
    assert!(
        b.reactions
            .iter()
            .any(|r| r["message_id"] == 12 && r["reaction"][0]["emoji"] == "👍")
    );
}

#[test]
fn e2e_reply_to_bot_without_mention_via_from_id_and_tracker() {
    let tmp = tempfile::tempdir().unwrap();
    let worker = FakeWorker::new();
    {
        let mut w = worker.shared.0.lock();
        w.agents.push(live_agent(
            "ag-1",
            "conv-1",
            "backend-api",
            "input",
            tmp.path(),
        ));
    }
    let harness = TestHarness::start(
        worker,
        MockBotState::default(),
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );
    harness.wait_ready();

    // Turn 1: reply-to-bot identified by reply_to_message.from.id == bot.id (no @mention).
    harness.bot.push_update(json!({
        "update_id": 1,
        "message": {
            "message_id": 21,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000010,
            "text": "follow up without mention",
            "reply_to_message": {
                "message_id": 500,
                "from": {"id": 999, "is_bot": true, "username": "grp_bot"},
                "chat": {"id": -1001, "type": "supergroup"},
                "date": 1700000000,
                "text": "earlier bot note"
            }
        }
    }));
    harness
        .worker
        .wait_until("turn 1 prompt", |w| w.prompts.len() == 1);
    harness
        .worker
        .append_reply("conv-1", "m1", "reply tracked for future", true);
    harness
        .bot
        .wait_until("turn 1 bot reply sent", |b| b.sent_messages.len() == 1);
    let tracked_msg_id = harness.bot.snapshot().sent_messages[0]["__assigned_message_id"]
        .as_i64()
        .unwrap();

    // Turn 2: reply to tracked_msg_id WITHOUT `from` field and WITHOUT @mention -> caught via RecentMessages!
    harness.bot.push_update(json!({
        "update_id": 2,
        "message": {
            "message_id": 22,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000020,
            "text": "tracker follow up",
            "reply_to_message": {
                "message_id": tracked_msg_id,
                "chat": {"id": -1001, "type": "supergroup"},
                "date": 1700000015,
                "text": "reply tracked for future"
            }
        }
    }));
    harness
        .worker
        .wait_until("turn 2 prompt", |w| w.prompts.len() == 2);
    let p2 = harness.worker.shared.0.lock().prompts[1]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        p2.starts_with("[Telegram @alice]: tracker follow up"),
        "p2={p2}"
    );
    assert!(
        p2.contains("[Replying to]: reply tracked for future"),
        "p2={p2}"
    );
}

#[test]
fn e2e_inbound_and_outbound_media_and_missing_or_sandboxed_notes() {
    let tmp = tempfile::tempdir().unwrap();
    let img_a = tmp.path().join("pic_a.png");
    let img_b = tmp.path().join("pic_b.png");
    let vid = tmp.path().join("clip.mp4");
    let aud = tmp.path().join("song.mp3");
    let doc = tmp.path().join("report.pdf");
    std::fs::write(&img_a, tiny_png_bytes()).unwrap();
    std::fs::write(&img_b, tiny_png_bytes()).unwrap();
    std::fs::write(&vid, b"MP4DATA").unwrap();
    std::fs::write(&aud, b"MP3DATA").unwrap();
    std::fs::write(&doc, b"%PDF-1.4 sample").unwrap();

    let worker = FakeWorker::new();
    {
        let mut w = worker.shared.0.lock();
        let mut ag1 = live_agent("ag-1", "conv-1", "backend-api", "input", tmp.path());
        ag1.sandbox = None;
        let mut ag_sand = live_agent("ag-sand", "conv-sand", "sandboxed-bot", "input", tmp.path());
        ag_sand.sandbox = Some(
            serde_json::from_value(json!({
                "name": "sbx-1",
                "state": "running",
                "pid": 1,
                "pane": "%1",
                "window": "@1",
                "session": "$1",
                "host_pane": null
            }))
            .unwrap(),
        );
        w.agents.push(ag1);
        w.agents.push(ag_sand);
    }

    let mut files_map = HashMap::new();
    files_map.insert(
        "f-photo".to_owned(),
        ("photos/single.png".to_owned(), tiny_png_bytes()),
    );
    files_map.insert(
        "f-alb-1".to_owned(),
        ("photos/alb1.png".to_owned(), tiny_png_bytes()),
    );
    files_map.insert(
        "f-alb-2".to_owned(),
        ("photos/alb2.png".to_owned(), tiny_png_bytes()),
    );
    files_map.insert(
        "f-pdf".to_owned(),
        ("docs/spec.pdf".to_owned(), b"%PDF-in".to_vec()),
    );
    files_map.insert(
        "f-voice".to_owned(),
        ("voice/msg.ogg".to_owned(), b"OggS".to_vec()),
    );

    let harness = TestHarness::start(
        worker,
        MockBotState {
            files: files_map,
            ..Default::default()
        },
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [
                {"chat_id": -1001, "title": "^backend-api$"},
                {"chat_id": -1002, "title": "^sandboxed-bot$"}
            ]
        }),
    );
    harness.wait_ready();

    // Inbound 1: photo, Inbound 2: 2-photo album, Inbound 3: PDF, Inbound 4: voice note.
    harness.bot.push_update(json!({
        "update_id": 1,
        "message": {
            "message_id": 30,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000001,
            "caption": "@grp_bot inspect single",
            "caption_entities": [{"type": "mention", "offset": 0, "length": 8}],
            "photo": [{"file_id": "f-photo", "file_unique_id": "u-f-photo", "width": 4, "height": 4, "file_size": 100}]
        }
    }));
    harness
        .worker
        .wait_until("single photo prompt", |w| w.prompts.len() == 1);
    harness
        .worker
        .append_reply("conv-1", "in-ack-1", "got single photo", true);
    harness.bot.wait_until("photo ack", |b| {
        b.sent_messages
            .iter()
            .any(|m| m["text"] == "got single photo")
    });

    harness.bot.push_update(json!({
        "update_id": 2,
        "message": {
            "message_id": 31,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "media_group_id": "alb-99",
            "date": 1700000002,
            "caption": "@grp_bot check album",
            "caption_entities": [{"type": "mention", "offset": 0, "length": 8}],
            "photo": [{"file_id": "f-alb-1", "file_unique_id": "u-f-alb-1", "width": 4, "height": 4, "file_size": 100}]
        }
    }));
    harness.bot.push_update(json!({
        "update_id": 3,
        "message": {
            "message_id": 32,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "media_group_id": "alb-99",
            "date": 1700000003,
            "photo": [{"file_id": "f-alb-2", "file_unique_id": "u-f-alb-2", "width": 4, "height": 4, "file_size": 100}]
        }
    }));
    harness
        .worker
        .wait_until("album prompt", |w| w.prompts.len() == 2);
    harness
        .worker
        .append_reply("conv-1", "in-ack-2", "got album", true);
    harness.bot.wait_until("album ack", |b| {
        b.sent_messages.iter().any(|m| m["text"] == "got album")
    });

    harness.bot.push_update(json!({
        "update_id": 4,
        "message": {
            "message_id": 33,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000004,
            "caption": "@grp_bot read pdf",
            "caption_entities": [{"type": "mention", "offset": 0, "length": 8}],
            "document": {"file_id": "f-pdf", "file_unique_id": "u-f-pdf", "file_name": "spec.pdf", "mime_type": "application/pdf", "file_size": 7}
        }
    }));
    harness
        .worker
        .wait_until("pdf prompt", |w| w.prompts.len() == 3);
    harness
        .worker
        .append_reply("conv-1", "in-ack-3", "got pdf", true);
    harness.bot.wait_until("pdf ack", |b| {
        b.sent_messages.iter().any(|m| m["text"] == "got pdf")
    });

    harness.bot.push_update(json!({
        "update_id": 5,
        "message": {
            "message_id": 34,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000005,
            "caption": "@grp_bot listen",
            "caption_entities": [{"type": "mention", "offset": 0, "length": 8}],
            "voice": {"file_id": "f-voice", "file_unique_id": "u-f-voice", "duration": 3, "mime_type": "audio/ogg", "file_size": 4}
        }
    }));
    harness
        .worker
        .wait_until("voice prompt", |w| w.prompts.len() == 4);

    // Check private permissions and saved inbound file paths in prompts.
    {
        let w = harness.worker.shared.0.lock();
        let p0 = w.prompts[0]["text"].as_str().unwrap();
        let p1 = w.prompts[1]["text"].as_str().unwrap();
        let p2 = w.prompts[2]["text"].as_str().unwrap();
        let p3 = w.prompts[3]["text"].as_str().unwrap();
        let media_root = vendetta_protocol::media_folder(&harness.state_dir.join("state.json"));
        let root_mode = std::fs::metadata(&media_root).unwrap().permissions().mode() & 0o777;
        assert_eq!(root_mode, 0o700);
        let root_str = media_root.display().to_string();
        for entry in std::fs::read_dir(&media_root).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                assert_eq!(
                    entry.metadata().unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
        }
        assert!(
            p0.contains(&root_str) && p0.contains("inspect single"),
            "p0={p0}"
        );
        assert_eq!(
            p1.matches(&root_str).count(),
            2,
            "album needs 2 files: {p1}"
        );
        assert!(p2.contains("spec.pdf") && p2.contains(&root_str), "p2={p2}");
        assert!(p3.contains(&root_str) && p3.contains("listen"), "p3={p3}");
    }

    // Outbound: single image -> sendPhoto; 2 images -> sendMediaGroup; video/audio/doc + missing file note.
    harness.worker.append_reply(
        "conv-1",
        "out-1",
        &format!("Single chart: ![one]({})", img_a.display()),
        true,
    );
    harness.bot.wait_until("sendPhoto", |b| {
        b.uploads.iter().any(|u| u.method == "sendPhoto")
    });
    {
        let b = harness.bot.snapshot();
        let photo_up = b.uploads.iter().find(|u| u.method == "sendPhoto").unwrap();
        assert_eq!(photo_up.reply_to_message_id(), Some(34));
        assert!(!photo_up.files.is_empty());
        let _ = photo_up.caption();
    }

    // Next turn for album + video + audio + doc + missing file.
    harness.bot.push_update(json!({
        "update_id": 6,
        "message": {
            "message_id": 35,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000006,
            "text": "@grp_bot export everything",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    harness
        .worker
        .wait_until("export prompt", |w| w.prompts.len() == 5);
    let reply_all = format!(
        "Outputs:\n![a]({})\n![b]({})\n[clip]({})\n[song]({})\n[report]({})\n[gone]({})\n",
        img_a.display(),
        img_b.display(),
        vid.display(),
        aud.display(),
        doc.display(),
        tmp.path().join("missing.pdf").display()
    );
    harness
        .worker
        .append_reply("conv-1", "out-all", &reply_all, true);

    harness
        .bot
        .wait_until("all outbound uploads + missing note", |b| {
            b.uploads.iter().any(|u| u.method == "sendMediaGroup")
                && b.uploads.iter().any(|u| u.method == "sendVideo")
                && b.uploads.iter().any(|u| u.method == "sendAudio")
                && b.uploads.iter().any(|u| u.method == "sendDocument")
                && b.sent_messages.iter().any(|m| {
                    m["text"]
                        .as_str()
                        .is_some_and(|t| t.contains("missing.pdf"))
                })
        });

    // Sandboxed agent cannot send host paths and reports refusal note.
    harness.bot.push_update(json!({
        "update_id": 7,
        "message": {
            "message_id": 36,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1002, "type": "supergroup"},
            "date": 1700000007,
            "text": "@grp_bot leak host file",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    harness
        .worker
        .wait_until("sandbox prompt", |w| w.prompts.len() == 6);
    harness.worker.append_reply(
        "conv-sand",
        "out-sand",
        &format!("File: [secret]({})", doc.display()),
        true,
    );
    harness.bot.wait_until("sandbox refusal note", |b| {
        b.sent_messages.iter().any(|m| {
            m["chat_id"] == -1002
                && m["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("sandbox") || t.contains("refused"))
        })
    });
}

#[test]
fn e2e_auto_resume_waits_with_typing_and_state_refusals() {
    let tmp = tempfile::tempdir().unwrap();
    let worker = FakeWorker::new();
    {
        let mut w = worker.shared.0.lock();
        w.history.push(history_listing(
            "hist-1",
            "conv-hist",
            "resumable-agent",
            tmp.path(),
        ));
        w.agents.push(live_agent(
            "ag-busy",
            "conv-busy",
            "busy-agent",
            "running",
            tmp.path(),
        ));
        w.agents.push(live_agent(
            "ag-amb1",
            "conv-a1",
            "dup-agent",
            "input",
            tmp.path(),
        ));
        w.agents.push(live_agent(
            "ag-amb2",
            "conv-a2",
            "dup-agent",
            "input",
            tmp.path(),
        ));
        w.resume_plan = Some(ResumePlan {
            target_agent: live_agent(
                "ag-resumed",
                "conv-hist",
                "resumable-agent",
                "input",
                tmp.path(),
            ),
            unready_polls_remaining: 2,
            blocked_on_poll: None,
            unknown_state_once: true,
        });
    }

    let harness = TestHarness::start(
        worker,
        MockBotState::default(),
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [
                {"chat_id": -1001, "title": "^resumable-agent$", "auto_resume": true},
                {"chat_id": -1002, "title": "^busy-agent$"},
                {"chat_id": -1003, "title": "^dup-agent$"}
            ]
        }),
    );
    harness.wait_ready();

    // 1) Exited resumable agent: read_agent returns input_ready:false twice, then plugin_prompt
    // hits one clean `unknown_state`, waits with typing, and submits + delivers reply.
    harness.bot.push_update(json!({
        "update_id": 1,
        "message": {
            "message_id": 40,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000001,
            "text": "@grp_bot wake up and answer",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    harness
        .worker
        .wait_until("resumed prompt delivered", |w| w.prompts.len() == 2);
    harness
        .worker
        .append_reply("conv-hist", "r-1", "Back online!", true);
    harness.bot.wait_until("resumed reply sent", |b| {
        b.sent_messages.iter().any(|m| m["text"] == "Back online!")
    });
    assert_eq!(harness.worker.shared.0.lock().resume_calls, vec!["hist-1"]);
    assert!(
        harness
            .bot
            .snapshot()
            .chat_actions
            .iter()
            .any(|a| a["chat_id"] == -1001 && a["action"] == "typing")
    );

    // 2) A message to the busy live agent waits, marked 👀, and the group is told nothing.
    harness.bot.push_update(json!({
        "update_id": 2,
        "message": {
            "message_id": 41,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1002, "type": "supergroup"},
            "date": 1700000002,
            "text": "@grp_bot interrupt busy",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    // 3) Ambiguous binding (2 agents matching `^dup-agent$`): 👎 in the group, the reason to the owner.
    harness.bot.push_update(json!({
        "update_id": 3,
        "message": {
            "message_id": 42,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1003, "type": "supergroup"},
            "date": 1700000003,
            "text": "@grp_bot ambiguous",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));

    harness
        .bot
        .wait_until("busy wait & ambiguous refusal", |b| {
            b.reactions
                .iter()
                .any(|r| r["message_id"] == 41 && r["reaction"][0]["emoji"] == "👀")
                && b.reactions
                    .iter()
                    .any(|r| r["message_id"] == 42 && r["reaction"][0]["emoji"] == "👎")
        });
    harness
        .worker
        .wait_until("ambiguous binding told to the owner", |w| {
            w.alerts.iter().any(|a| {
                a["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("matches 2 agents"))
                    && a["agent"].is_null()
            })
        });

    // Approval and question_pending states also hold messages, in line behind the first.
    let p_app = harness.worker.shared.0.lock().agents_list_polls;
    harness
        .worker
        .set_agent_state("ag-busy", State::Approval, false);
    harness
        .worker
        .wait_until("approval state observed", |w| w.agents_list_polls > p_app);
    harness.bot.push_update(json!({
        "update_id": 4,
        "message": {
            "message_id": 44,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1002, "type": "supergroup"},
            "date": 1700000010,
            "text": "@grp_bot prompt during approval",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    harness.bot.wait_until("approval wait reaction", |b| {
        b.reactions
            .iter()
            .any(|r| r["message_id"] == 44 && r["reaction"][0]["emoji"] == "👀")
    });

    let p_q = harness.worker.shared.0.lock().agents_list_polls;
    harness
        .worker
        .set_agent_state("ag-busy", State::Input, true);
    harness
        .worker
        .wait_until("question state observed", |w| w.agents_list_polls > p_q);
    harness.bot.push_update(json!({
        "update_id": 5,
        "message": {
            "message_id": 45,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1002, "type": "supergroup"},
            "date": 1700000011,
            "text": "@grp_bot prompt during question",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    harness.bot.wait_until("question wait reaction", |b| {
        b.reactions
            .iter()
            .any(|r| r["message_id"] == 45 && r["reaction"][0]["emoji"] == "👀")
    });
    let sent_before = harness.worker.shared.0.lock().prompts.len();

    // Free again: the oldest waiting message goes first, the rest stay in line behind its turn.
    harness
        .worker
        .set_agent_state("ag-busy", State::Input, false);
    harness
        .worker
        .wait_until("oldest waiting message sent", |w| {
            w.prompts.len() > sent_before
                && w.prompts[sent_before]["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("interrupt busy"))
        });
    assert_eq!(
        harness.worker.shared.0.lock().prompts.len(),
        sent_before + 1,
        "the next waiting message goes only once that turn ends"
    );

    // 4) Agent returns to history and becomes `working` mid-resume: refused, the message waits
    // (👀) and goes once the agent is free.
    let lists = harness
        .worker
        .move_agent_to_history("ag-resumed", tmp.path());
    harness
        .worker
        .wait_until("its exit observed", |w| w.agents_list_polls > lists);
    {
        let mut w = harness.worker.shared.0.lock();
        w.resume_plan = Some(ResumePlan {
            target_agent: live_agent(
                "ag-resumed-2",
                "conv-hist",
                "resumable-agent",
                "input",
                tmp.path(),
            ),
            unready_polls_remaining: 0,
            blocked_on_poll: Some("working".to_owned()),
            unknown_state_once: false,
        });
    }
    harness.bot.push_update(json!({
        "update_id": 6,
        "message": {
            "message_id": 43,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000004,
            "text": "@grp_bot try while busy",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    harness.bot.wait_until("mid-resume working wait", |b| {
        b.reactions
            .iter()
            .any(|r| r["message_id"] == 43 && r["reaction"][0]["emoji"] == "👀")
    });
    harness
        .worker
        .set_agent_state("ag-resumed-2", State::Input, false);
    harness
        .worker
        .wait_until("refused message sent once free", |w| {
            w.prompts.iter().any(|p| {
                p["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("try while busy"))
            })
        });
    assert!(
        !harness
            .bot
            .snapshot()
            .sent_messages
            .iter()
            .any(|m| m["chat_id"] == -1002 || m["chat_id"] == -1003),
        "the group is never told why its message waits or failed"
    );
}

#[test]
fn e2e_late_transcript_within_grace_and_owner_or_other_agent_turn_isolation() {
    let tmp = tempfile::tempdir().unwrap();
    let worker = FakeWorker::new();
    {
        let mut w = worker.shared.0.lock();
        w.agents.push(live_agent(
            "ag-1",
            "conv-1",
            "backend-api",
            "input",
            tmp.path(),
        ));
        w.agents.push(live_agent(
            "ag-other",
            "conv-other",
            "unbound-helper",
            "input",
            tmp.path(),
        ));
    }
    let harness = TestHarness::start(
        worker,
        MockBotState::default(),
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );
    harness.wait_ready();

    // Unbound agent's transcript never posts to Telegram.
    harness
        .worker
        .append_reply("conv-other", "other-1", "secret unbound work", true);

    // Group turn 1: agent goes Running -> Input, and late transcript arrives AFTER Input (within grace).
    harness.bot.push_update(json!({
        "update_id": 1,
        "message": {
            "message_id": 50,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000001,
            "text": "@grp_bot run delayed flush",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    harness
        .worker
        .wait_until("turn 1 submitted", |w| w.prompts.len() == 1);
    harness
        .worker
        .set_agent_state("ag-1", State::Running, false);
    harness
        .bot
        .wait_until("typing observed", |b| !b.chat_actions.is_empty());
    // Agent returns to Input before writing transcript.
    harness.worker.set_agent_state("ag-1", State::Input, false);
    harness
        .worker
        .append_reply("conv-1", "late-1", "Delayed flush arrived!", true);
    harness.bot.wait_until("late reply delivered", |b| {
        b.sent_messages
            .iter()
            .any(|m| m["text"] == "Delayed flush arrived!")
    });

    // Group turn 2: agent completes silently (no reply), owner immediately starts a private turn
    // during grace -> finishing group turn retires and owner's private reply NEVER leaks to group.
    harness.bot.push_update(json!({
        "update_id": 2,
        "message": {
            "message_id": 51,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000002,
            "text": "@grp_bot silent turn",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    harness
        .worker
        .wait_until("turn 2 submitted", |w| w.prompts.len() == 2);
    harness
        .worker
        .set_agent_state("ag-1", State::Running, false);
    harness.bot.wait_until("turn 2 reaction", |b| {
        b.reactions.iter().any(|r| r["message_id"] == 51)
    });
    let turn = Turn(harness);
    turn.idle();

    // Start owner's private turn quickly before grace expires.
    turn.owner_prompts();
    turn.state(State::Running);
    let harness = turn.0;
    // Also wait out grace by sending a /status probe and verifying owner's reply isn't delivered.
    harness
        .worker
        .append_reply("conv-1", "priv-1", "PRIVATE OWNER SECRET", true);
    harness.worker.set_agent_state("ag-1", State::Input, false);

    harness.bot.push_update(json!({
        "update_id": 3,
        "message": {
            "message_id": 52,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000003,
            "text": "/status@grp_bot",
            "entities": [{"type": "bot_command", "offset": 0, "length": 15}]
        }
    }));
    harness
        .bot
        .wait_until("status probe after private turn", |b| {
            b.sent_messages
                .iter()
                .any(|m| m["reply_to_message_id"] == 52)
        });
    let b = harness.bot.snapshot();
    assert!(!b.sent_messages.iter().any(|m| {
        m["text"].as_str().is_some_and(|t| {
            t.contains("PRIVATE OWNER SECRET") || t.contains("secret unbound work")
        })
    }));
}

#[test]
fn e2e_post_service_delivers_text_and_files_and_refuses_non_owner_callers() {
    let tmp = tempfile::tempdir().unwrap();
    let img = tmp.path().join("summary.png");
    let doc = tmp.path().join("log.txt");
    std::fs::write(&img, tiny_png_bytes()).unwrap();
    std::fs::write(&doc, b"build log").unwrap();

    let worker = FakeWorker::new();
    {
        let mut w = worker.shared.0.lock();
        w.agents.push(live_agent(
            "ag-1",
            "conv-1",
            "backend-api",
            "input",
            tmp.path(),
        ));
    }
    let harness = TestHarness::start(
        worker,
        MockBotState::default(),
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );
    harness.wait_ready();

    // Valid owner/local agent post with Markdown + topic + photo + document.
    let ok_reply = harness.worker.call_post_service(
        json!({
            "chat": -1001,
            "topic": 88,
            "text": "**Build green** on main",
            "files": [img.display().to_string(), doc.display().to_string()]
        }),
        Caller {
            kind: CallerKind::Any,
            plugin: None,
            on_behalf: None,
        },
    );
    assert_eq!(ok_reply["result"]["ok"], true);
    assert_eq!(ok_reply["result"]["sent"], 3);
    {
        let b = harness.bot.snapshot();
        assert!(b.sent_messages.iter().any(|m| {
            m["chat_id"] == -1001
                && m["message_thread_id"] == 88
                && m["text"] == "Build green on main"
        }));
        assert!(b.uploads.iter().any(|u| u.method == "sendPhoto"
            && u.chat_id() == Some(-1001)
            && u.thread_id() == Some(88)));
        assert!(b.uploads.iter().any(|u| u.method == "sendDocument"
            && u.chat_id() == Some(-1001)
            && u.thread_id() == Some(88)));
    }

    // Relayed / non-owner caller (`on_behalf: Some(...)`) refused by plugin defense-in-depth.
    let relayed_reply = harness.worker.call_post_service(
        json!({"chat": -1001, "text": "forged"}),
        Caller {
            kind: CallerKind::Worker,
            plugin: None,
            on_behalf: Some("alice@example".into()),
        },
    );
    assert!(relayed_reply["error"].as_str().unwrap().contains("owner"));

    // Unbound chat refused.
    let unbound_reply = harness.worker.call_post_service(
        json!({"chat": -9999, "text": "nowhere"}),
        Caller {
            kind: CallerKind::Owner,
            plugin: None,
            on_behalf: None,
        },
    );
    assert!(
        unbound_reply["error"]
            .as_str()
            .unwrap()
            .contains("not a bound Telegram group")
    );
}

#[test]
fn e2e_restart_mid_turn_delivers_once_from_live_and_history_without_duplicates() {
    let tmp = tempfile::tempdir().unwrap();
    let worker = FakeWorker::new();
    {
        let mut w = worker.shared.0.lock();
        w.agents.push(live_agent(
            "ag-1",
            "conv-1",
            "backend-api",
            "input",
            tmp.path(),
        ));
        w.transcripts.insert(
            "conv-1".to_owned(),
            vec![json!({"id": "m0", "text": "old history before turn", "schedule_run": null})],
        );
    }
    let mut harness = TestHarness::start(
        worker,
        MockBotState::default(),
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );
    harness.wait_ready();

    // Turn 1 starts, goes Running, then plugin restarts while agent finishes & returns to Input.
    harness.bot.push_update(json!({
        "update_id": 1,
        "message": {
            "message_id": 60,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "message_thread_id": 55,
            "date": 1700000001,
            "text": "@grp_bot finish while down",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    harness
        .worker
        .wait_until("turn 1 submitted", |w| w.prompts.len() == 1);
    harness
        .worker
        .set_agent_state("ag-1", State::Running, false);
    harness.bot.wait_until("turn 1 reaction", |b| {
        b.reactions.iter().any(|r| r["message_id"] == 60)
    });

    harness.stop_loop();
    // Verify persisted state saved turn metadata WITHOUT prompt/reply text.
    let raw_state = std::fs::read_to_string(harness.state_dir.join("state.json")).unwrap();
    assert!(!raw_state.contains("finish while down"));
    assert!(raw_state.contains("conv-1"));

    // Agent produces reply & becomes Input while plugin is stopped, then plugin restarts.
    harness
        .worker
        .append_reply("conv-1", "m1", "Delivered across restart 1", false);
    harness.worker.set_agent_state("ag-1", State::Input, false);
    harness.restart();

    harness.bot.wait_until("reply 1 after restart", |b| {
        b.sent_messages
            .iter()
            .any(|m| m["text"] == "Delivered across restart 1" && m["message_thread_id"] == 55)
    });

    // Turn 2: agent finishes AND exits to History while plugin is stopped -> delivered on restart.
    harness.bot.push_update(json!({
        "update_id": 2,
        "message": {
            "message_id": 61,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000002,
            "text": "@grp_bot finish and exit",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    harness
        .worker
        .wait_until("turn 2 submitted", |w| w.prompts.len() == 2);
    harness
        .worker
        .set_agent_state("ag-1", State::Running, false);
    harness.bot.wait_until("turn 2 reaction", |b| {
        b.reactions.iter().any(|r| r["message_id"] == 61)
    });

    harness.stop_loop();
    harness
        .worker
        .append_reply("conv-1", "m2", "Delivered from exited history", false);
    harness.worker.move_agent_to_history("ag-1", tmp.path());
    harness.restart();

    harness.bot.wait_until("reply 2 from history", |b| {
        b.sent_messages
            .iter()
            .any(|m| m["text"] == "Delivered from exited history")
    });

    // Third restart + private message in history -> neither old reply duplicates nor private leaks.
    harness.stop_loop();
    harness
        .worker
        .append_reply("conv-1", "m3-priv", "private after exit", false);
    harness.restart();

    let b = harness.bot.snapshot();
    assert_eq!(
        b.sent_messages
            .iter()
            .filter(|m| m["text"] == "Delivered across restart 1")
            .count(),
        1
    );
    assert_eq!(
        b.sent_messages
            .iter()
            .filter(|m| m["text"] == "Delivered from exited history")
            .count(),
        1
    );
    assert!(
        !b.sent_messages
            .iter()
            .any(|m| m["text"] == "old history before turn" || m["text"] == "private after exit")
    );
}

#[test]
fn e2e_telegram_errors_502_timeout_429_retry_and_get_file_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let worker = FakeWorker::new();
    {
        let mut w = worker.shared.0.lock();
        w.agents.push(live_agent(
            "ag-1",
            "conv-1",
            "backend-api",
            "input",
            tmp.path(),
        ));
    }
    let harness = TestHarness::start_with(
        worker,
        MockBotState {
            // First getUpdates fails 502, second hangs until client timeout, then succeeds.
            fail_get_updates: VecDeque::from([(
                502,
                json!({"ok": false, "error_code": 502, "description": "Bad Gateway"}),
            )]),
            hang_get_updates: 1,
            // Outbound 429 retry_after -> bounded backoff & retry succeeds; note that 502 on
            // sendMessage is also handled without duplicating or crashing.
            send_scripted_errors: VecDeque::from([(
                429,
                json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 1}}),
            )]),
            fail_get_file: VecDeque::from([(
                502,
                json!({"ok": false, "error_code": 502, "description": "Bad Gateway"}),
            )]),
            ..Default::default()
        },
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
        fast_poll_config(),
        Duration::from_millis(80),
    );
    harness.wait_ready();

    // Wait until getUpdates has survived the 502 + timeout error cycle, setting `bot_error` then recovering.
    harness
        .bot
        .wait_until("getUpdates recovered past 502 and timeout", |b| {
            b.get_updates_calls >= 3
        });

    // 1) Text turn whose outbound reply hits 429 retry_after -> retried & delivered once.
    harness.bot.push_update(json!({
        "update_id": 1,
        "message": {
            "message_id": 70,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000001,
            "text": "@grp_bot test 429 retry",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    harness
        .worker
        .wait_until("429 test prompt submitted", |w| w.prompts.len() == 1);
    harness
        .worker
        .append_reply("conv-1", "m-429", "Delivered after 429", true);
    harness.bot.wait_until("reply delivered after 429", |b| {
        b.sent_messages
            .iter()
            .any(|m| m["text"] == "Delivered after 429")
    });
    // 2) Photo whose getFile returns 502 -> 👎 reaction, the failure told to the owner, no prompt.
    harness.bot.push_update(json!({
        "update_id": 2,
        "message": {
            "message_id": 71,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000002,
            "caption": "@grp_bot broken photo",
            "caption_entities": [{"type": "mention", "offset": 0, "length": 8}],
            "photo": [{"file_id": "bad-502", "file_unique_id": "u-bad-502", "width": 4, "height": 4, "file_size": 100}]
        }
    }));
    harness.bot.wait_until("getFile 502 failure reaction", |b| {
        b.reactions
            .iter()
            .any(|r| r["message_id"] == 71 && r["reaction"][0]["emoji"] == "👎")
    });
    harness
        .worker
        .wait_until("getFile 502 failure told to the owner", |w| {
            w.alerts.iter().any(|a| {
                a["agent"] == "conv-1"
                    && a["text"]
                        .as_str()
                        .is_some_and(|t| t.contains("Failed to download media"))
            })
        });
    assert!(
        !harness
            .bot
            .snapshot()
            .sent_messages
            .iter()
            .any(|m| m["reply_to_message_id"] == 71)
    );
    // 3) Outbound sendMessage 502 (uncertain) is dropped without retrying/duplicating, and tail continues.
    {
        let mut b = harness.bot.shared.0.lock();
        b.send_scripted_errors.push_back((
            502,
            json!({"ok": false, "error_code": 502, "description": "Bad Gateway"}),
        ));
    }
    harness.bot.push_update(json!({
        "update_id": 3,
        "message": {
            "message_id": 72,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000003,
            "text": "@grp_bot check 502 outbound",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    harness
        .worker
        .wait_until("502 outbound prompt submitted", |w| w.prompts.len() == 2);
    harness
        .worker
        .append_reply("conv-1", "m-502", "Uncertain 502 text", true);
    harness
        .bot
        .wait_until("the reply refused with the 502", |b| {
            b.send_scripted_errors.is_empty()
        });
    harness.worker.wait_until("the owner told of it", |w| {
        w.alerts.iter().any(|a| {
            a["text"]
                .as_str()
                .is_some_and(|t| t.contains("may not have been posted"))
        })
    });
    harness.bot.push_update(json!({
        "update_id": 4,
        "message": {
            "message_id": 73,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000004,
            "text": "/status@grp_bot",
            "entities": [{"type": "bot_command", "offset": 0, "length": 15}]
        }
    }));
    harness.bot.wait_until("status after 502 outbound", |b| {
        b.sent_messages
            .iter()
            .any(|m| m["reply_to_message_id"] == 73)
    });
    assert!(
        !harness
            .bot
            .snapshot()
            .sent_messages
            .iter()
            .any(|m| m["text"] == "Uncertain 502 text")
    );
    assert_eq!(harness.worker.shared.0.lock().prompts.len(), 2);
}

const CHATS: [i64; 2] = [-1001, -1002];

/// A loop with an idle agent, `conv-1` and `conv-2`, for each of [`CHATS`].
fn two_groups(bot_init: MockBotState, config: PollConfig) -> TestHarness {
    two_groups_within(bot_init, config, Duration::from_secs(5))
}

/// [`two_groups`] whose requests to Telegram end within `bot_timeout`.
fn two_groups_within(
    bot_init: MockBotState,
    config: PollConfig,
    bot_timeout: Duration,
) -> TestHarness {
    let worker = FakeWorker::new();
    {
        let mut w = worker.shared.0.lock();
        for n in 1..=2 {
            w.agents.push(live_agent(
                &format!("ag-{n}"),
                &format!("conv-{n}"),
                &format!("agent-{n}"),
                "input",
                Path::new("/nonexistent"),
            ));
        }
    }
    let harness = TestHarness::start_with(
        worker,
        bot_init,
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [
                {"chat_id": CHATS[0], "title": "^agent-1$"},
                {"chat_id": CHATS[1], "title": "^agent-2$"}
            ]
        }),
        config,
        bot_timeout,
    );
    harness.wait_ready();
    harness
        .bot
        .wait_until("the first poll", |b| b.get_updates_calls > 0);
    harness
}

/// A message to the bot in `chat`, its photo `photo` when given.
fn message(update_id: i64, chat: i64, text: &str, photo: Option<&str>) -> Value {
    let (text_key, entities_key) = match photo {
        Some(_) => ("caption", "caption_entities"),
        None => ("text", "entities"),
    };
    let mut message = json!({
        "message_id": update_id + 100,
        "from": {"id": 42, "is_bot": false, "username": "alice"},
        "chat": {"id": chat, "type": "supergroup"},
        "date": 1700000000 + update_id,
    });
    message[text_key] = json!(format!("@grp_bot {text}"));
    message[entities_key] = json!([{"type": "mention", "offset": 0, "length": 8}]);
    if let Some(id) = photo {
        message["photo"] = json!([{"file_id": id, "file_unique_id": format!("u-{id}"),
            "width": 1, "height": 1, "file_size": tiny_png_bytes().len()}]);
    }
    json!({"update_id": update_id, "message": message})
}

/// How often each of `texts` was offered to an agent, once the loop has handled a later update
/// and so every one before it.
fn offered(harness: &TestHarness, texts: &[&str]) -> Vec<usize> {
    harness
        .bot
        .push_update(message(90, CHATS[1], "/help", None));
    harness.bot.wait_until("the later update handled", |b| {
        b.sent_messages
            .iter()
            .any(|m| m["reply_to_message_id"] == 190)
    });
    let worker = harness.worker.shared.0.lock();
    texts
        .iter()
        .map(|text| {
            worker
                .prompts
                .iter()
                .filter(|p| p["text"].as_str().is_some_and(|t| t.contains(text)))
                .count()
        })
        .collect()
}

/// How many of the bot's messages answer `update_id` with the stop's "send it again".
fn asked_again(harness: &TestHarness, update_id: i64) -> usize {
    let bot = harness.bot.snapshot();
    bot.sent_messages
        .iter()
        .filter(|m| {
            m["reply_to_message_id"] == update_id + 100
                && m["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("Please send it again"))
        })
        .count()
}

/// Has the poller get `updates` while the loop is busy with the worker.
fn polled_only(harness: &TestHarness, updates: Vec<Value>) {
    harness.worker.hold(Some("list_agents"));
    harness.worker.set_agent_state("ag-1", State::Input, false);
    harness.worker.wait_until("the loop held", |w| w.held == 1);
    let count = updates.len();
    harness.bot.snapshot().updates.extend(updates);
    harness
        .bot
        .wait_until("the updates polled", |b| b.delivered == count);
}

#[test]
fn e2e_stop_does_not_wait_for_an_open_poll() {
    let mut harness = two_groups(
        MockBotState {
            hang_get_updates: 1,
            ..Default::default()
        },
        fast_poll_config(),
    );
    harness.stop_loop();
    assert_eq!(
        harness.bot.snapshot().hung_polls,
        1,
        "the loop ended only once its poll had"
    );
}

/// Stops the loop: how long it took.
fn timed_stop(harness: &mut TestHarness, what: &str) -> Duration {
    let start = Instant::now();
    harness.stop_loop();
    let took = start.elapsed();
    eprintln!("{what}: the stop took {took:?}");
    took
}

/// Has `conv-1` take a prompt, and its first typing sign or anything later hang if `hang` names it.
fn prompted(harness: &TestHarness, hang: Option<&'static str>) {
    harness.worker.hold(Some("plugin_prompt"));
    harness
        .bot
        .push_update(message(1, CHATS[0], "a request", None));
    harness
        .worker
        .wait_until("the prompt held", |w| w.held == 1);
    harness.bot.snapshot().hang = hang;
    harness.worker.hold(None);
}

#[test]
fn e2e_stop_cuts_a_typing_sign_that_hangs() {
    let mut harness = two_groups(MockBotState::default(), fast_poll_config());
    prompted(&harness, Some("sendChatAction"));
    harness
        .bot
        .wait_until("the typing sign hung", |b| b.hung == 1);
    let took = timed_stop(&mut harness, "a typing sign");
    assert!(took < Duration::from_secs(2), "{took:?}");
}

#[test]
fn e2e_stop_waits_for_the_answer_being_sent_and_begins_no_more() {
    const ANSWERS: usize = 8;
    let timeout = Duration::from_millis(400);
    let mut harness = two_groups_within(
        MockBotState {
            hang: Some("sendMessage"),
            ..Default::default()
        },
        fast_poll_config(),
        timeout,
    );
    polled_only(
        &harness,
        (1..=ANSWERS as i64)
            .map(|id| message(id, CHATS[0], "/help", None))
            .collect(),
    );
    harness.worker.hold(None);
    harness.bot.wait_until("an answer hung", |b| b.hung == 1);
    let took = timed_stop(&mut harness, "queued answers");
    assert!(took < timeout * 4, "{took:?}");
    let sent = harness.bot.snapshot().sent_messages.len();
    assert!(sent < ANSWERS, "{sent} answers begun");
    // What was not posted is told.
    let worker = harness.worker.shared.0.lock();
    assert!(!worker.alerts.is_empty());
}

#[test]
fn e2e_stop_during_a_post_tells_its_caller_how_much_was_sent() {
    let mut harness = two_groups(
        MockBotState {
            hang: Some("sendMessage"),
            ..Default::default()
        },
        fast_poll_config(),
    );
    let worker = harness.worker.clone();
    let args = json!({"chat": CHATS[0], "text": "a long post ".repeat(500)});
    let caller = Caller {
        kind: CallerKind::Worker,
        plugin: None,
        on_behalf: None,
    };
    let posting = thread::spawn(move || worker.call_post_service(args, caller));
    harness.bot.wait_until("its start hung", |b| b.hung == 1);
    let stop = harness.stop.as_ref().unwrap();
    stop.store(true, Ordering::Release);
    // sleep-ok: past the grace, within which the stop would send the rest
    thread::sleep(fast_poll_config().send_grace * 5);
    harness.bot.snapshot().hang = None;
    let reply = posting.join().unwrap();
    harness.stop_loop();
    let error = reply["error"].as_str().unwrap();
    assert!(error.contains("only 1 of its 2 messages"), "{error}");
    assert_eq!(harness.bot.snapshot().sent_messages.len(), 1);
}

#[test]
fn e2e_post_whose_next_message_is_uncertain_says_so() {
    let harness = two_groups(
        MockBotState {
            hang: Some("sendMessage"),
            ..Default::default()
        },
        fast_poll_config(),
    );
    let worker = harness.worker.clone();
    let args = json!({"chat": CHATS[0], "text": "a long post ".repeat(500)});
    let caller = Caller {
        kind: CallerKind::Worker,
        plugin: None,
        on_behalf: None,
    };
    let posting = thread::spawn(move || worker.call_post_service(args, caller));
    harness.bot.wait_until("its start hung", |b| b.hung == 1);
    {
        let mut bot = harness.bot.snapshot();
        let error = json!({"ok": false, "error_code": 502, "description": "Bad Gateway"});
        bot.send_scripted_errors.push_back((502, error));
        bot.hang = None;
    }
    let reply = posting.join().unwrap();
    let error = reply["error"].as_str().unwrap();
    assert!(
        error.contains("1 of its 2 messages were sent, and the next may have been"),
        "{error}"
    );
}

/// Telegram answers, slowly: an answer's first part takes longer than the grace, and is posted
/// just after the stop.
#[test]
fn e2e_stop_during_a_slow_send_that_succeeds_still_posts_the_rest() {
    let grace = Duration::from_millis(800);
    let mut config = fast_poll_config();
    config.send_grace = grace;
    let mut harness = two_groups_within(MockBotState::default(), config, TEST_TIMEOUT);
    prompted(&harness, None);
    harness.wait_saved("the turn open", |s| s["active_turns"]["conv-1"].is_object());
    harness.bot.snapshot().hang = Some("sendMessage");
    let answer = "a long answer ".repeat(1200);
    harness.worker.append_reply("conv-1", "m1", &answer, true);
    harness
        .bot
        .wait_until("its first part under way", |b| b.hung == 1);
    // sleep-ok: the part outlasts the grace before the stop comes
    thread::sleep(grace + Duration::from_millis(100));
    let stop = harness.stop.as_ref().unwrap();
    stop.store(true, Ordering::Release);
    harness.bot.snapshot().hang = None;
    harness.stop_loop();
    let bot = harness.bot.snapshot();
    let sent = bot.sent_messages.iter();
    let sent: usize = sent
        .map(|m| m["text"].as_str().unwrap().matches("answer").count())
        .sum();
    assert_eq!(sent, 1200);
    let worker = harness.worker.shared.0.lock();
    assert!(worker.alerts.is_empty(), "{:?}", worker.alerts);
}

#[test]
fn e2e_stop_tells_the_owner_that_what_it_left_unsent_was_not_posted() {
    let mut harness = two_groups(MockBotState::default(), fast_poll_config());
    prompted(&harness, None);
    harness.wait_saved("the turn open", |s| s["active_turns"]["conv-1"].is_object());
    harness.bot.snapshot().hang = Some("sendMessage");
    let answer = "a long answer ".repeat(1200);
    harness.worker.append_reply("conv-1", "m1", &answer, true);
    harness
        .bot
        .wait_until("its first part under way", |b| b.hung == 1);
    let stop = harness.stop.as_ref().unwrap();
    stop.store(true, Ordering::Release);
    // sleep-ok: past the grace, within which the stop would send the rest
    thread::sleep(fast_poll_config().send_grace * 5);
    harness.bot.snapshot().hang = None;
    harness.stop_loop();
    assert_eq!(harness.bot.snapshot().sent_messages.len(), 1);
    let worker = harness.worker.shared.0.lock();
    let told: Vec<_> = worker.alerts.iter().map(|a| a["text"].clone()).collect();
    assert_eq!(
        told,
        [format!(
            "Telegram group {}: an answer to a member's message was not posted, or only in part.",
            CHATS[0]
        )]
    );
}

#[test]
fn e2e_answer_being_sent_as_the_plugin_is_killed_is_not_sent_again() {
    let mut harness = two_groups(MockBotState::default(), fast_poll_config());
    prompted(&harness, None);
    harness.wait_saved("the turn open", |s| s["active_turns"]["conv-1"].is_object());
    harness.bot.snapshot().hang = Some("sendMessage");
    harness
        .worker
        .append_reply("conv-1", "m1", "Answer cut by a kill", true);
    harness.bot.wait_until("the answer hung", |b| b.hung == 1);
    // What a kill leaves.
    let killed = harness._tmp.path().join("killed");
    std::fs::create_dir(&killed).unwrap();
    std::fs::copy(
        harness.state_dir.join("state.json"),
        killed.join("state.json"),
    )
    .unwrap();
    harness.bot.snapshot().hang = None;
    harness.stop_loop();
    harness.worker.shared.0.lock().alerts.clear();
    harness.state_dir = killed;
    harness.restart();
    harness
        .worker
        .wait_until("the owner told", |w| !w.alerts.is_empty());
    assert_eq!(offered(&harness, &["a request"]), [1]);
    let bot = harness.bot.snapshot();
    let answers = bot.sent_messages.iter();
    let sent = answers.filter(|m| m["text"] == "Answer cut by a kill");
    assert_eq!(sent.count(), 1);
}

#[test]
fn e2e_update_polled_but_not_taken_before_a_stop_is_handled_once_by_the_next_run() {
    let mut harness = two_groups(MockBotState::default(), fast_poll_config());
    polled_only(&harness, vec![message(1, CHATS[0], "polled only", None)]);
    // A poller that goes on by itself would confirm the update now, and Telegram forget it.
    {
        let mut b = harness.bot.snapshot();
        let cv = &harness.bot.shared.1;
        let until = Instant::now() + Duration::from_millis(300);
        while !b.updates.is_empty() && !cv.wait_until(&mut b, until).timed_out() {}
    }
    harness.stop_loop();
    harness.worker.hold(None);
    harness.restart();
    harness
        .worker
        .wait_until("sent by the next run", |w| !w.prompts.is_empty());
    assert_eq!(offered(&harness, &["polled only"]), [1]);
    assert_eq!(asked_again(&harness, 1), 0);
}

#[test]
fn e2e_stop_asks_again_for_what_was_not_sent_and_a_download_holds_up_nobody() {
    let mut harness = two_groups(
        MockBotState {
            hold_get_file: true,
            files: HashMap::from([("pic".into(), ("pic.png".into(), tiny_png_bytes()))]),
            ..Default::default()
        },
        PollConfig {
            album_quiet: Duration::from_secs(60),
            album_deadline: Duration::from_secs(60),
            ..fast_poll_config()
        },
    );
    let mut album = message(4, CHATS[1], "an album", Some("pic"));
    album["message"]["media_group_id"] = json!("album-1");
    for update in [
        message(1, CHATS[0], "downloading", Some("pic")),
        message(2, CHATS[1], "behind the download", None),
        message(3, CHATS[0], "waiting for its agent", None),
        album,
    ] {
        harness.bot.push_update(update);
    }
    harness
        .bot
        .wait_until("the download held", |b| b.held_files == 1);
    let texts = [
        "downloading",
        "behind the download",
        "waiting for its agent",
        "an album",
    ];
    // The other group's /help is answered meanwhile.
    assert_eq!(offered(&harness, &texts), [0; 4]);

    harness.stop_loop();
    assert_eq!(
        harness.bot.snapshot().held_files,
        1,
        "the loop ended only once the download had"
    );
    harness.bot.snapshot().hold_get_file = false;
    harness.restart();
    harness
        .bot
        .snapshot()
        .sent_messages
        .retain(|m| m["reply_to_message_id"] != 190);
    harness
        .bot
        .push_update(message(91, CHATS[1], "/help", None));
    harness.bot.wait_until("the next run at work", |b| {
        b.sent_messages
            .iter()
            .any(|m| m["reply_to_message_id"] == 191)
    });
    assert!(harness.worker.shared.0.lock().prompts.is_empty());
    assert_eq!([1, 2, 3, 4].map(|id| asked_again(&harness, id)), [1; 4]);
}

/// Stops the loop while the worker takes a prompt, which it then answers with `answer`: how often
/// the prompt was offered by the end of the next run's first updates, and asked for again.
fn stopped_as_it_is_sent(answer: Result<Value, String>) -> (TestHarness, usize, usize) {
    let mut harness = two_groups(MockBotState::default(), fast_poll_config());
    harness
        .worker
        .shared
        .0
        .lock()
        .scripted_prompts
        .push_back(PendingPromptScript {
            result: answer,
            on_submit: None,
        });
    harness.worker.hold(Some("plugin_prompt"));
    harness
        .bot
        .push_update(message(1, CHATS[0], "being sent", None));
    harness
        .worker
        .wait_until("the prompt held", |w| w.held == 1);
    harness.stop_loop();
    harness.worker.hold(None);
    harness.restart();
    let count = offered(&harness, &["being sent"])[0];
    let again = asked_again(&harness, 1);
    (harness, count, again)
}

#[test]
fn e2e_prompt_taken_as_the_loop_stops_is_not_asked_for_again_and_its_reply_is_posted() {
    let (harness, count, again) =
        stopped_as_it_is_sent(Ok(json!({"id": "ag-1", "submitted": true})));
    assert_eq!((count, again), (1, 0));
    harness
        .worker
        .append_reply("conv-1", "m1", "Answer across the stop", true);
    harness.bot.wait_until("the reply posted", |b| {
        b.sent_messages
            .iter()
            .any(|m| m["text"] == "Answer across the stop")
    });
}

#[test]
fn e2e_prompt_refused_as_the_loop_stops_is_asked_for_again() {
    let refused = json!({"id": "ag-1", "submitted": false, "reason": "busy"});
    let (_harness, count, again) = stopped_as_it_is_sent(Ok(refused));
    assert_eq!((count, again), (1, 1));
}

#[test]
fn e2e_prompt_failed_as_the_loop_stops_may_have_gone_and_is_not_asked_for_again() {
    let (_harness, count, again) = stopped_as_it_is_sent(Err("lost".into()));
    assert_eq!((count, again), (1, 0));
}

#[test]
fn e2e_stop_confirms_a_batch_its_polls_could_not_for_the_next_lease_holder() {
    let mut harness = two_groups(
        MockBotState::default(),
        PollConfig {
            poll_error_backoff: Duration::from_secs(60),
            ..fast_poll_config()
        },
    );
    polled_only(&harness, vec![message(1, CHATS[0], "confirmed", None)]);
    harness
        .bot
        .snapshot()
        .fail_get_updates
        .push_back((502, json!({"ok": false, "error_code": 502})));
    harness.worker.hold(None);
    harness.bot.wait_until("the confirming poll failed", |b| {
        b.fail_get_updates.is_empty()
    });
    harness
        .worker
        .wait_until("the prompt sent", |w| w.prompts.len() == 1);
    assert_eq!(harness.bot.snapshot().updates.len(), 1);
    harness.stop_loop();
    assert!(harness.bot.snapshot().updates.is_empty());
    // Another worker takes the lease, with a state of its own.
    harness.state_dir = harness._tmp.path().join("other");
    harness.restart();
    assert_eq!(offered(&harness, &["confirmed"]), [1]);
}

#[test]
fn e2e_update_whose_id_cannot_be_saved_is_handled_by_the_next_run() {
    let mut harness = two_groups(MockBotState::default(), fast_poll_config());
    // A folder with something in it, which no file replaces.
    let saved = harness.state_dir.join("state.json");
    std::fs::remove_file(&saved).unwrap();
    std::fs::create_dir_all(saved.join("in the way")).unwrap();
    harness
        .bot
        .push_update(message(1, CHATS[0], "not saved", None));
    let ended = harness.handle.take().unwrap().join().unwrap();
    assert!(ended.is_err());
    assert!(harness.worker.shared.0.lock().prompts.is_empty());

    std::fs::remove_dir_all(&saved).unwrap();
    harness.restart();
    harness
        .worker
        .wait_until("sent by the next run", |w| !w.prompts.is_empty());
    assert_eq!(offered(&harness, &["not saved"]), [1]);
}

#[test]
fn e2e_updates_are_handled_once_when_telegram_starts_again_lower_and_across_a_restart() {
    let mut harness = two_groups(MockBotState::default(), fast_poll_config());
    harness
        .bot
        .push_update(message(500, CHATS[0], "before", None));
    harness.wait_saved("the high id and its turn", |saved| {
        saved["last_update_id"] == 500 && saved["active_turns"]["conv-1"].is_object()
    });
    harness
        .bot
        .wait_until("it confirmed", |b| b.updates.is_empty());
    {
        let mut b = harness.bot.snapshot();
        b.tail = 0;
        b.updates.push(message(3, CHATS[1], "lower", None));
    }
    harness.wait_saved("the low id and its turn", |saved| {
        saved["last_update_id"] == 3 && saved["active_turns"]["conv-2"].is_object()
    });
    harness.restart();
    assert_eq!(offered(&harness, &["before", "lower"]), [1, 1]);
    let helps = harness.bot.snapshot().sent_messages.len();
    assert_eq!(helps, 1, "the later update answered once");
}

/// A loop with an idle agent, `conv-1`, for a group whose members 42 and 43 may prompt it.
fn one_group(config: PollConfig) -> TestHarness {
    let worker = FakeWorker::new();
    worker.shared.0.lock().agents.push(agent_1());
    group_of(worker, config)
}

fn agent_1() -> AgentInfo {
    let folder = Path::new("/nonexistent");
    live_agent("ag-1", "conv-1", "agent-1", "input", folder)
}

/// A group whose agent is `worker`'s `agent-1`, resumed for a message if it exited.
fn group_of(worker: FakeWorker, config: PollConfig) -> TestHarness {
    let harness = TestHarness::start_with(
        worker,
        MockBotState::default(),
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42, 43],
            "groups": [{"chat_id": CHATS[0], "title": "^agent-1$", "auto_resume": true}]
        }),
        config,
        Duration::from_secs(5),
    );
    harness.wait_ready();
    harness
}

/// `user`'s message without a mention, a reply to the message of `to` when given: as Telegram
/// sends it, that one comes without what it replied to in turn.
fn said(update_id: i64, user: i64, text: &str, to: Option<&Value>) -> Value {
    let mut message = json!({
        "message_id": update_id + 100,
        "from": {"id": user, "is_bot": false, "username": format!("member{user}")},
        "chat": {"id": CHATS[0], "type": "supergroup"},
        "date": 1700000000 + update_id,
        "text": text,
    });
    if let Some(to) = to {
        let mut to = to["message"].clone();
        to.as_object_mut().unwrap().remove("reply_to_message");
        message["reply_to_message"] = to;
    }
    json!({"update_id": update_id, "message": message})
}

/// The texts the agent was given, once the loop has handled a later update and so every one
/// before it.
fn given(harness: &TestHarness, probe: i64) -> Vec<String> {
    harness
        .bot
        .push_update(message(probe, CHATS[0], "/help", None));
    harness.bot.wait_until("the later update handled", |b| {
        b.sent_messages
            .iter()
            .any(|m| m["reply_to_message_id"] == probe + 100)
    });
    prompts(harness)
}

fn prompts(harness: &TestHarness) -> Vec<String> {
    let worker = harness.worker.shared.0.lock();
    worker
        .prompts
        .iter()
        .map(|p| p["text"].as_str().unwrap().to_owned())
        .collect()
}

/// The agent works on its `nth` prompt, answers `reply` and is done; the group gets it as a reply
/// to `message_id`.
fn answers(harness: &TestHarness, nth: usize, reply: &str, message_id: i64) {
    working(harness, nth);
    harness.worker.append_reply("conv-1", reply, reply, true);
    harness.worker.set_agent_state("ag-1", State::Input, false);
    posted(harness, reply, message_id);
}

fn working(harness: &TestHarness, nth: usize) {
    harness
        .worker
        .wait_until("the prompt given", |w| w.prompts.len() == nth);
    harness
        .worker
        .set_agent_state("ag-1", State::Running, false);
    harness.wait_saved("the request given", |s| {
        s["active_turns"]["conv-1"]["reply_to_message_id"].is_u64()
    });
}

fn posted(harness: &TestHarness, reply: &str, message_id: i64) {
    harness.bot.wait_until("the answer posted", |b| {
        b.sent_messages.iter().any(|m| m["text"] == reply)
    });
    let bot = harness.bot.snapshot();
    let posts: Vec<_> = bot
        .sent_messages
        .iter()
        .filter(|m| m["text"] == reply)
        .collect();
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert_eq!(posts[0]["reply_to_message_id"], message_id, "{posts:?}");
}

#[test]
fn e2e_a_reply_to_ones_own_request_while_the_agent_works_waits_and_is_answered_once() {
    let harness = one_group(fast_poll_config());
    let request = message(1, CHATS[0], "first request", None);
    harness.bot.push_update(request.clone());
    working(&harness, 1);

    let more = said(2, 42, "and a second thing", Some(&request));
    harness.bot.push_update(more);
    harness.bot.wait_until("it marked as waiting", |b| {
        b.reactions
            .iter()
            .any(|r| r["message_id"] == 102 && r["reaction"][0]["emoji"] == "👀")
    });
    assert_eq!(prompts(&harness).len(), 1, "not given mid-turn");

    answers(&harness, 1, "first answer", 101);
    answers(&harness, 2, "second answer", 102);
    assert_eq!(
        given(&harness, 90),
        [
            "[Telegram @alice]: first request",
            "[Telegram @member42]: and a second thing\n\n[Replying to]: @grp_bot first request",
        ]
    );
}

#[test]
fn e2e_a_chain_of_replies_to_ones_own_messages_reaches_the_agent_across_a_restart() {
    let mut harness = one_group(fast_poll_config());
    let first = message(1, CHATS[0], "first request", None);
    let second = said(2, 42, "second link", Some(&first));
    let third = said(3, 42, "third link", Some(&second));
    let fourth = said(4, 42, "fourth link", Some(&third));
    harness.bot.push_update(first);
    answers(&harness, 1, "answer 1", 101);
    harness.bot.push_update(second);
    answers(&harness, 2, "answer 2", 102);
    harness.bot.push_update(third);
    answers(&harness, 3, "answer 3", 103);
    harness.restart();
    harness.bot.push_update(fourth);
    answers(&harness, 4, "answer 4", 104);
    assert_eq!(given(&harness, 90).len(), 4);
    let saved = std::fs::read_to_string(harness.state_dir.join("state.json")).unwrap();
    assert!(!saved.contains("link"), "ids only: {saved}");
}

#[test]
fn e2e_a_reply_to_anothers_request_or_to_ones_own_unaddressed_message_is_left_alone() {
    let harness = one_group(fast_poll_config());
    let request = message(1, CHATS[0], "first request", None);
    let follow_up = said(2, 42, "second link", Some(&request));
    let chat = said(5, 42, "lunch?", None);
    for update in [
        request.clone(),
        follow_up.clone(),
        said(3, 43, "another's reply", Some(&request)),
        said(4, 43, "another's reply to the follow-up", Some(&follow_up)),
        chat.clone(),
        said(6, 42, "a reply to that", Some(&chat)),
        // Listed nowhere: a mention of theirs is nothing, nor a reply to it.
        said(
            7,
            77,
            "a stranger's",
            Some(&said(8, 77, "@grp_bot hi", None)),
        ),
    ] {
        harness.bot.push_update(update);
    }
    answers(&harness, 1, "answer 1", 101);
    answers(&harness, 2, "answer 2", 102);
    let given = given(&harness, 90);
    assert_eq!(given.len(), 2, "{given:?}");
    assert!(given[1].contains("second link"), "{given:?}");
}

#[test]
fn e2e_a_reply_to_any_message_of_ones_own_album_reaches_the_agent() {
    let harness = one_group(fast_poll_config());
    let file = |id: &str| (format!("photos/{id}.png"), tiny_png_bytes());
    for id in ["p1", "p2"] {
        harness.bot.snapshot().files.insert(id.into(), file(id));
    }
    let mut first = message(1, CHATS[0], "compare these", Some("p1"));
    let mut second = message(2, CHATS[0], "", Some("p2"));
    for part in [&mut first, &mut second] {
        part["message"]["media_group_id"] = json!("album-1");
    }
    for key in ["caption", "caption_entities"] {
        second["message"].as_object_mut().unwrap().remove(key);
    }
    let more = said(3, 42, "the second one", Some(&second));
    harness.bot.push_update(first);
    harness.bot.push_update(second);
    answers(&harness, 1, "album answer", 101);
    harness.bot.push_update(more);
    answers(&harness, 2, "second answer", 103);
    let given = given(&harness, 90);
    assert!(
        given[1].starts_with("[Telegram @member42]: the second one"),
        "{given:?}"
    );
    assert!(given[1].contains(".png"), "with its photo: {given:?}");
}

/// [`one_group`] after its first request, `101`, whose agent is done but wrote no answer yet.
fn answer_to_come(config: PollConfig) -> (TestHarness, Value) {
    let harness = one_group(config);
    let request = message(1, CHATS[0], "first request", None);
    harness.bot.push_update(request.clone());
    working(&harness, 1);
    let turn = Turn(harness);
    turn.idle();
    (turn.0, request)
}

#[test]
fn e2e_a_message_just_after_a_turn_waits_for_that_turns_answer() {
    let (harness, request) = answer_to_come(PollConfig {
        finishing_turn_grace: Duration::from_secs(60),
        ..fast_poll_config()
    });
    harness
        .bot
        .push_update(said(2, 42, "and a second thing", Some(&request)));
    assert_eq!(
        given(&harness, 90).len(),
        1,
        "the first is not answered yet"
    );
    harness
        .worker
        .append_reply("conv-1", "m1", "first answer", true);
    posted(&harness, "first answer", 101);
    answers(&harness, 2, "second answer", 102);
}

#[test]
fn e2e_the_answer_to_a_message_deleted_meanwhile_is_still_posted() {
    let harness = one_group(fast_poll_config());
    harness
        .bot
        .push_update(message(1, CHATS[0], "first request", None));
    working(&harness, 1);
    harness.bot.snapshot().deleted.push(101);
    answers(&harness, 1, "first answer", 101);
}

/// What keeps a member's message from its agent, or the plugin from telling whose a reply is,
/// while the agent's reply to the owner becomes readable.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Meanwhile {
    Sent,
    PhotoFetched,
    AgentResumed,
    /// The reply is held back until the agent has the message.
    HeldBack,
    HistoryUnreadable,
    /// And so for good.
    HistoryGone,
}

#[test]
fn e2e_a_group_gets_only_what_answers_its_own_request() {
    use Meanwhile::*;
    let cases = [
        Sent,
        PhotoFetched,
        AgentResumed,
        HeldBack,
        HistoryUnreadable,
        HistoryGone,
    ];
    thread::scope(|scope| {
        for case in cases {
            thread::Builder::new()
                .name(format!("{case:?}"))
                .spawn_scoped(scope, move || owners_reply_comes(case))
                .unwrap();
        }
    });
}

/// The owner's turn is over and its reply not read yet, a member's message comes, then that
/// reply, then the message reaches the agent, which answers it.
fn owners_reply_comes(meanwhile: Meanwhile) {
    use Meanwhile::*;
    let worker = FakeWorker::new();
    {
        let mut w = worker.shared.0.lock();
        w.show("conv-1", "the owner's", json!({}));
        if meanwhile == AgentResumed {
            let folder = Path::new("/nonexistent");
            w.history
                .push(history_listing("hist-1", "conv-1", "agent-1", folder));
            w.resume_plan = Some(ResumePlan {
                target_agent: agent_1(),
                unready_polls_remaining: 0,
                blocked_on_poll: None,
                unknown_state_once: false,
            });
        } else {
            w.agents.push(agent_1());
        }
    }
    let mut config = fast_poll_config();
    config.resume_wait = NEVER;
    if meanwhile == HistoryGone {
        config.turn_reply_ttl = SOON;
    }
    let harness = group_of(worker, config);
    let photo = (meanwhile == PhotoFetched).then_some("p1");
    if photo.is_some() {
        let mut bot = harness.bot.snapshot();
        bot.files
            .insert("p1".into(), ("photos/p1.png".into(), tiny_png_bytes()));
        bot.hold_get_file = true;
    } else {
        harness.worker.hold(Some(if meanwhile == AgentResumed {
            "read_agent"
        } else {
            "plugin_prompt"
        }));
    }
    harness
        .bot
        .push_update(message(1, CHATS[0], "first request", photo));
    if photo.is_some() {
        harness
            .bot
            .wait_until("its photo being fetched", |b| b.held_files == 1);
    } else {
        harness.worker.wait_until("it on its way", |w| w.held == 1);
    }

    harness.worker.append_reply("conv-1", "m1", OWNERS, true);
    let held_back = (meanwhile == HeldBack).then(|| {
        let mut w = harness.worker.shared.0.lock();
        w.transcripts.get_mut("conv-1").unwrap().pop().unwrap()
    });
    harness.worker.shared.0.lock().no_history =
        matches!(meanwhile, HistoryUnreadable | HistoryGone);
    given(&harness, 90);
    given(&harness, 91);
    assert_eq!(posts(&harness, OWNERS), 0);

    harness.bot.snapshot().hold_get_file = false;
    harness.worker.hold(None);
    working(&harness, 1);
    if let Some(reply) = held_back {
        let mut w = harness.worker.shared.0.lock();
        w.transcripts.get_mut("conv-1").unwrap().push(reply);
        let process_key = "proc-ag-1".into();
        w.events.push_back(Event::Transcript { process_key });
    }
    given(&harness, 92);
    assert_eq!(posts(&harness, OWNERS), 0);
    harness.worker.append_reply("conv-1", "m2", ANSWER, true);
    harness.worker.set_agent_state("ag-1", State::Input, false);
    if meanwhile == HistoryUnreadable {
        given(&harness, 93);
        assert_eq!(posts(&harness, ANSWER), 0, "not known to be the group's");
        harness.worker.shared.0.lock().no_history = false;
    }
    let is_gone = meanwhile == HistoryGone;
    if is_gone {
        harness
            .worker
            .wait_until("the owner alerted", |w| told_unposted(w) > 0);
    } else {
        posted(&harness, ANSWER, 101);
    }
    harness.wait_saved("the turn over", |s| {
        !s.is_null() && s["active_turns"]["conv-1"].is_null()
    });
    given(&harness, 94);
    assert_eq!(posts(&harness, OWNERS), 0);
    assert_eq!(posts(&harness, ANSWER), usize::from(!is_gone));
    let worker = harness.worker.shared.0.lock();
    assert_eq!(told_unposted(&worker), usize::from(is_gone));
}

/// Whether an alert says that an answer was not posted, or may not have been.
fn is_unposted(alert: &Value) -> bool {
    let text = alert["text"].as_str();
    text.is_some_and(|text| text.contains("an answer to a member's message"))
}

/// How often the owner was told so.
fn told_unposted(worker: &FakeWorkerState) -> usize {
    let alerts = worker.alerts.iter();
    alerts.filter(|alert| is_unposted(alert)).count()
}

fn posts(harness: &TestHarness, text: &str) -> usize {
    let bot = harness.bot.snapshot();
    let sent = bot.sent_messages.iter();
    sent.filter(|m| m["text"] == text).count()
}

/// `conv-1`'s final answer: `text`, and an image of its own.
fn answer_with_image(harness: &TestHarness, id: &str, text: &str) {
    let image = json!({
        "mime_type": "image/png",
        "data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII="
    });
    let mut worker = harness.worker.shared.0.lock();
    worker.reply("conv-1", id, text, json!({"images": [image]}));
}

#[test]
fn e2e_an_answers_images_are_posted_but_not_the_owners_nor_a_tools() {
    let harness = one_group(fast_poll_config());
    {
        let mut bot = harness.bot.snapshot();
        bot.files
            .insert("p1".into(), ("photos/p1.png".into(), tiny_png_bytes()));
        bot.hold_get_file = true;
    }
    harness
        .bot
        .push_update(message(1, CHATS[0], "look at this", Some("p1")));
    harness
        .bot
        .wait_until("its photo being fetched", |b| b.held_files == 1);
    answer_with_image(&harness, "owners", "");
    harness.bot.snapshot().hold_get_file = false;
    working(&harness, 1);
    {
        // A tool's screenshot is a message of its own, and no final reply.
        let mut worker = harness.worker.shared.0.lock();
        let mut shot = worker.transcripts["conv-1"][0].clone();
        shot["id"] = json!("shot");
        shot.as_object_mut().unwrap().remove("final_reference");
        worker.transcripts.get_mut("conv-1").unwrap().push(shot);
    }
    answers(&harness, 1, "the group's answer", 101);
    assert!(harness.bot.snapshot().uploads.is_empty());

    for (nth, text) in [(2, ""), (3, "Here it is.")] {
        let update = nth as i64;
        harness
            .bot
            .push_update(message(update, CHATS[0], "draw it", None));
        working(&harness, nth);
        answer_with_image(&harness, &format!("groups {nth}"), text);
        harness.worker.set_agent_state("ag-1", State::Input, false);
        harness.bot.wait_until("the image posted", |b| {
            b.uploads.iter().filter(|u| u.method == "sendPhoto").count() == nth - 1
        });
        harness.wait_saved("the turn over", |s| {
            !s.is_null() && s["active_turns"]["conv-1"].is_null()
        });
    }
    assert_eq!(posts(&harness, "Here it is."), 1);
    assert_eq!(harness.bot.snapshot().uploads.len(), 2);
    assert!(harness.worker.shared.0.lock().alerts.is_empty());
}

#[test]
fn e2e_a_sandboxed_agents_image_stays_out_of_the_group_as_the_note_says() {
    let harness = one_group(fast_poll_config());
    harness.worker.shared.0.lock().agents[0].sandbox = Some(
        serde_json::from_value(json!({
            "name": "sbx-1",
            "state": "running",
            "pid": 1,
            "pane": "%1",
            "window": "@1",
            "session": "$1",
            "host_pane": null
        }))
        .unwrap(),
    );
    harness
        .bot
        .push_update(message(1, CHATS[0], "chart it", None));
    working(&harness, 1);
    answer_with_image(&harness, "m1", "Here: ![chart](/work/chart.png)");
    harness.worker.set_agent_state("ag-1", State::Input, false);
    harness.bot.wait_until("the note posted", |b| {
        b.sent_messages.iter().any(|m| {
            m["text"]
                .as_str()
                .is_some_and(|t| t.contains("were not attached"))
        })
    });
    given(&harness, 90);
    assert!(harness.bot.snapshot().uploads.is_empty());
}

#[test]
fn e2e_an_answer_telegram_puts_off_past_a_stop_alerts_the_owner_then_or_at_the_next_start() {
    for (worker_gone, crash) in [(false, false), (true, false), (true, true)] {
        let mut harness = one_group(PollConfig {
            retry_max: Duration::from_secs(60),
            ..fast_poll_config()
        });
        harness.bot.snapshot().send_scripted_errors = VecDeque::from([(
            429,
            json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 30}}),
        )]);
        harness
            .bot
            .push_update(message(1, CHATS[0], "first request", None));
        working(&harness, 1);
        harness
            .worker
            .append_reply("conv-1", "m1", "first answer", true);
        harness.worker.set_agent_state("ag-1", State::Input, false);
        harness
            .bot
            .wait_until("the answer put off", |b| b.send_scripted_errors.is_empty());
        harness.wait_saved("what the owner is owed", |s| {
            s["owed_notes"]
                .as_array()
                .is_some_and(|owed| !owed.is_empty())
        });
        let file = harness.state_dir.join("state.json");
        let saved = std::fs::read(&file).unwrap();
        harness.worker.shared.0.lock().refuse_alerts = worker_gone;
        harness.stop_loop();
        if crash {
            // As it was before the stop had its say.
            std::fs::write(&file, saved).unwrap();
        }
        let told = |harness: &TestHarness| told_unposted(&harness.worker.shared.0.lock());
        assert_eq!(told(&harness), usize::from(!worker_gone));
        harness.worker.shared.0.lock().refuse_alerts = false;
        harness.restart();
        given(&harness, 90);
        assert_eq!(told(&harness), 1, "told once");
    }
}

#[test]
fn e2e_a_message_the_agent_refused_alerts_the_owner_though_the_worker_was_away() {
    const REFUSALS: usize = 3;
    let mut harness = one_group(fast_poll_config());
    {
        let mut worker = harness.worker.shared.0.lock();
        worker.refuse_alerts = true;
        for _ in 0..=REFUSALS {
            worker.scripted_prompts.push_back(PendingPromptScript {
                result: Ok(json!({"id": "ag-1", "submitted": false, "reason": "busy"})),
                on_submit: None,
            });
        }
    }
    harness
        .bot
        .push_update(message(1, CHATS[0], "first request", None));
    let reacted = |emoji: &'static str, times: usize| {
        harness.bot.wait_until("the message's reaction", |b| {
            let reactions = b.reactions.iter();
            reactions
                .filter(|r| r["reaction"][0]["emoji"] == emoji)
                .count()
                >= times
        });
    };
    for refusal in 1..=REFUSALS {
        reacted("👀", refusal);
        harness.worker.set_agent_state("ag-1", State::Input, false);
    }
    reacted("👎", 1);
    harness.stop_loop();
    assert!(harness.worker.shared.0.lock().alerts.is_empty());
    harness.worker.shared.0.lock().refuse_alerts = false;
    harness.restart();
    harness.worker.wait_until("the owner alerted", |w| {
        w.alerts.iter().any(|a| {
            a["text"]
                .as_str()
                .is_some_and(|t| t.contains("may not have reached the agent"))
        })
    });
}

/// What `conv-1`'s agent, its owner and its worker do, from the request it works on.
struct Turn(TestHarness);

impl Turn {
    fn worker<T>(&self, change: impl FnOnce(&mut FakeWorkerState) -> T) -> T {
        change(&mut self.0.worker.shared.0.lock())
    }

    /// Waits until the loop has listed the agents as they are now.
    fn seen(&self) {
        let listed = self.worker(|w| {
            w.events.push_back(Event::Agents);
            w.agents_list_polls
        });
        self.0
            .worker
            .wait_until("the agents listed", |w| w.agents_list_polls > listed);
    }

    /// Waits until the request, still open, was read again for longer than the grace.
    fn outlasts_grace(&self) {
        let start = Instant::now();
        while start.elapsed() < 2 * fast_poll_config().finishing_turn_grace {
            let asked = self.worker(|w| w.asked);
            self.0
                .worker
                .wait_until("the request read again", |w| w.asked > asked + 1);
        }
    }

    fn state(&self, state: State) {
        self.0.worker.set_agent_state("ag-1", state, false);
    }

    /// The agent stops, and that is seen before anything it wrote is.
    fn idle(&self) {
        self.state(State::Input);
        self.seen();
    }

    /// The agent writes a final reply. The worker's reads give it, and its history shows it.
    fn writes(&self, text: &str) {
        self.0.worker.append_reply("conv-1", text, text, true);
    }

    fn owner_prompts(&self) {
        self.worker(|w| w.show("conv-1", "the owner's", json!({})));
    }

    fn interrupted(&self) {
        let stopped = json!({"hidden": true, "interrupted": true});
        self.worker(|w| w.show("conv-1", "", stopped));
    }

    /// An error the worker holds back from the reads while the agent may go on after it.
    fn error_shown(&self) {
        self.worker(|w| {
            let error = json!({"owner": false, "record": "error", "error": true});
            w.show("conv-1", "API Error: 529", error);
            w.held_until_ms = Some(vendetta_protocol::now_ms() as i64 + 600_000);
        });
    }

    /// The agent goes on by itself: the error is shown no more.
    fn goes_on(&self) {
        self.worker(|w| {
            w.shown.get_mut("conv-1").unwrap().pop();
            w.held_until_ms = None;
        });
        self.state(State::Running);
    }

    /// The agent's turn ends on its harness's own words, such as a usage limit's.
    fn fails(&self) {
        self.worker(|w| w.reply("conv-1", "error", OWNERS, json!({"error": true})));
        self.idle();
    }

    /// Its conversation, listed under its process while it is not known, or known again.
    fn listed_as(&self, key: &str, state: State) {
        self.worker(|w| w.agents[0].conversation_key = key.to_owned());
        self.state(state);
        self.seen();
    }

    /// Works on, answers and is done, once what kept it is over.
    fn answers_after_all(&self) {
        self.state(State::Running);
        self.seen();
        self.writes(ANSWER);
        self.idle();
    }

    fn leaves(&self) {
        self.0
            .worker
            .move_agent_to_history("ag-1", Path::new("/nonexistent"));
    }

    /// Its agent's process ends, and after a while another goes on with the conversation.
    fn restarts_agent(&self) {
        let mut agent = self.worker(|w| w.agents[0].clone());
        self.leaves();
        self.outlasts_grace();
        agent.process_key = "proc-new".into();
        self.worker(|w| {
            w.history.clear();
            w.agents.push(agent);
        });
    }

    /// Takes the agent out of every listing.
    fn unlisted(&self) -> AgentInfo {
        self.worker(|w| {
            w.events.push_back(Event::Agents);
            w.agents.remove(0)
        })
    }
}

/// The group's own answer, and what must never reach it.
const ANSWER: &str = "the group's answer";
const OWNERS: &str = "for the owner";

/// One way a request given to its agent can end: whether the group gets the answer, and how many
/// alerts the owner does.
struct Ending {
    name: &'static str,
    answered: bool,
    alerts: usize,
    acts: fn(&mut Turn),
}

const fn ending(name: &'static str, answered: bool, alerts: usize, acts: fn(&mut Turn)) -> Ending {
    Ending {
        name,
        answered,
        alerts,
        acts,
    }
}

/// These end whether or not a later message waits for the agent, and soon if one could go to it.
const ENDINGS: &[Ending] = &[
    ending("answered", true, 0, |t| {
        t.writes(ANSWER);
        t.idle();
    }),
    ending(
        "answered, the owner prompting before it is read",
        true,
        0,
        |t| {
            t.worker(|w| w.unreadable = true);
            t.writes(ANSWER);
            t.idle();
            t.owner_prompts();
            t.state(State::Running);
            t.writes(OWNERS);
            t.worker(|w| w.unreadable = false);
            t.idle();
        },
    ),
    ending("answered as the agent exits", true, 0, |t| {
        t.worker(|w| w.unreadable = true);
        t.writes(ANSWER);
        t.leaves();
        t.worker(|w| w.unreadable = false);
    }),
    ending("answered over a restart", true, 0, |t| {
        t.0.stop_loop();
        t.writes(ANSWER);
        t.state(State::Input);
        t.0.restart();
    }),
    ending("interrupted", false, 0, |t| {
        t.interrupted();
        t.idle();
    }),
    ending("interrupted, then prompted", false, 0, |t| {
        t.interrupted();
        t.owner_prompts();
        t.writes(OWNERS);
        t.idle();
    }),
    ending("given into a turn of the owner's", false, 1, |t| {
        t.worker(|w| {
            w.shown.get_mut("conv-1").unwrap().last_mut().unwrap()["joined"] = json!(true);
        });
        t.writes(OWNERS);
        t.idle();
    }),
    ending(
        "interrupted for a prompt at once worked on",
        false,
        0,
        |t| {
            t.interrupted();
            t.owner_prompts();
            t.writes(OWNERS);
        },
    ),
    ending("steered, then interrupted", false, 0, |t| {
        t.owner_prompts();
        t.interrupted();
        t.idle();
    }),
    ending("cleared", false, 0, |t| {
        t.worker(|w| {
            w.agents[0].conversation_key = "conv-2".into();
            w.agents[0].state = State::Input;
            w.events.push_back(Event::Agents);
        });
    }),
    ending("deleted", false, 0, |t| {
        t.worker(|w| w.deleted = true);
        t.unlisted();
    }),
    ending("deleted, its transcript unreadable", false, 0, |t| {
        t.worker(|w| {
            w.unreadable = true;
            w.deleted = true;
        });
        t.writes("half");
        t.seen();
        t.unlisted();
    }),
    ending("its process gone", false, 1, |t| t.leaves()),
    ending("an error, then its process gone", false, 1, |t| {
        t.fails();
        t.leaves();
    }),
    ending("an error for an answer", false, 1, |t| t.fails()),
    ending("the same, the owner going on", false, 1, |t| {
        t.fails();
        t.owner_prompts();
        t.state(State::Running);
        t.writes(OWNERS);
        t.idle();
    }),
    ending("a usage limit, then going on when told to", false, 1, |t| {
        t.state(State::Limited);
        t.seen();
        t.owner_prompts();
        t.state(State::Running);
        t.writes(OWNERS);
        t.idle();
    }),
    ending("an error the harness does not show", false, 1, |t| t.idle()),
    ending("one answer to it and to the owner", false, 1, |t| {
        t.owner_prompts();
        t.writes(OWNERS);
        t.idle();
    }),
    ending("the same, before the owner prompts again", false, 1, |t| {
        t.worker(|w| w.unreadable = true);
        t.owner_prompts();
        t.writes(OWNERS);
        t.idle();
        t.owner_prompts();
        t.state(State::Running);
        t.seen();
        t.writes("more for the owner");
        t.worker(|w| w.unreadable = false);
        t.idle();
    }),
    ending("its answer skipped by a cursor reset", false, 1, |t| {
        t.worker(|w| w.reset = true);
        t.writes(ANSWER);
        t.idle();
    }),
    ending(
        "an error, then a prompt of the owner's stopped",
        false,
        1,
        |t| {
            t.fails();
            t.owner_prompts();
            t.interrupted();
            t.idle();
        },
    ),
    ending("a cursor reset, the owner going on", false, 1, |t| {
        t.worker(|w| w.reset = true);
        t.writes(ANSWER);
        t.idle();
        t.owner_prompts();
        t.state(State::Running);
        t.writes(OWNERS);
        t.idle();
    }),
    ending("a transcript never readable", false, 1, |t| {
        t.worker(|w| w.unreadable = true);
        t.writes(ANSWER);
        t.idle();
    }),
    ending("a history never readable", false, 1, |t| {
        t.worker(|w| w.no_history = true);
        t.writes(ANSWER);
        t.idle();
    }),
];

/// These end at the limit: a later message could not go to the agent anyway.
const UNREACHED: &[Ending] = &[
    ending("a usage limit", false, 1, |t| t.state(State::Limited)),
    ending("a state never known", false, 1, |t| t.state(State::Unknown)),
    ending("a conversation never known again", false, 1, |t| {
        t.listed_as("proc-ag-1", State::Unknown);
    }),
    ending("out of sight for good", false, 1, |t| {
        t.worker(|w| w.unreachable = true);
        t.unlisted();
    }),
    ending("listed nowhere", false, 1, |t| drop(t.unlisted())),
];

/// The agent answers after what kept it, for longer than a later message waits for a request
/// that alone is in its way.
const KEPT: &[Ending] = &[
    ending("after a usage limit", true, 0, |t| {
        t.state(State::Limited);
        t.outlasts_grace();
        t.answers_after_all();
    }),
    ending("after a while in no known state", true, 0, |t| {
        t.state(State::Unknown);
        t.outlasts_grace();
        t.answers_after_all();
    }),
    ending("after a while without its conversation", true, 0, |t| {
        t.listed_as("proc-ag-1", State::Unknown);
        t.outlasts_grace();
        t.listed_as("conv-1", State::Running);
        t.answers_after_all();
    }),
    ending("after an error it goes on from", true, 0, |t| {
        t.error_shown();
        t.idle();
        t.outlasts_grace();
        t.goes_on();
        t.answers_after_all();
    }),
];

/// These settle once something comes back, within the limit.
const LATE: &[Ending] = &[
    ending("written after the agent stops", true, 0, |t| {
        t.idle();
        t.outlasts_grace();
        t.writes(ANSWER);
    }),
    ending("after an error shown late", true, 0, |t| {
        t.idle();
        t.outlasts_grace();
        t.error_shown();
        t.outlasts_grace();
        t.goes_on();
        t.writes(ANSWER);
        t.idle();
    }),
    ending("after an error, answered with the owner's", false, 1, |t| {
        t.error_shown();
        t.idle();
        t.outlasts_grace();
        t.goes_on();
        t.seen();
        t.owner_prompts();
        t.writes(OWNERS);
        t.idle();
    }),
    ending(
        "one answer to it and to the owner, over a restart",
        false,
        1,
        |t| {
            t.worker(|w| w.unreadable = true);
            t.owner_prompts();
            t.writes(OWNERS);
            t.idle();
            t.outlasts_grace();
            t.0.stop_loop();
            t.worker(|w| w.unreadable = false);
            t.0.restart();
        },
    ),
    ending("after a failing transcript", true, 0, |t| {
        t.worker(|w| w.unreadable = true);
        t.writes(ANSWER);
        t.idle();
        t.outlasts_grace();
        t.worker(|w| w.unreadable = false);
    }),
    ending("after a page of it that can't be read", true, 0, |t| {
        t.worker(|w| {
            w.pages = Some(1);
            w.reply("conv-1", "m", "the rest", json!({}));
            let read = w.transcripts.get_mut("conv-1").unwrap();
            let mut last = read.pop().unwrap();
            last["id"] = json!("vendetta-part:bQ:18");
            let first = json!({"id": "vendetta-part:bQ:0", "text": ANSWER, "schedule_run": null});
            read.extend([first, last]);
        });
        t.idle();
        t.outlasts_grace();
        t.worker(|w| w.pages = None);
        t.0.bot.wait_until("its last piece posted", |b| {
            b.sent_messages.iter().any(|m| m["text"] == "the rest")
        });
    }),
    ending(
        "after a failing transcript, the agent then asking",
        true,
        0,
        |t| {
            t.worker(|w| w.unreadable = true);
            t.writes(ANSWER);
            t.0.worker.set_agent_state("ag-1", State::Input, true);
            t.outlasts_grace();
            t.worker(|w| w.unreadable = false);
            posted(&t.0, ANSWER, 101);
            t.idle();
        },
    ),
    ending("after a failing history", true, 0, |t| {
        t.worker(|w| w.no_history = true);
        t.writes(ANSWER);
        t.idle();
        t.outlasts_grace();
        t.worker(|w| w.no_history = false);
    }),
    ending("its prompt shown late", true, 0, |t| {
        let shown = t.worker(|w| w.shown.remove("conv-1").unwrap());
        t.idle();
        t.outlasts_grace();
        t.worker(|w| w.shown.insert("conv-1".into(), shown));
        t.writes(ANSWER);
    }),
    ending("after an error and a restart of its agent", true, 0, |t| {
        t.idle();
        t.restarts_agent();
        t.answers_after_all();
    }),
    ending("its agent back, and the owner going on", false, 1, |t| {
        t.restarts_agent();
        // What the harness fills in for the turn that broke off.
        t.fails();
        t.owner_prompts();
        t.state(State::Running);
        t.writes(OWNERS);
        t.idle();
    }),
    ending(
        "over without a word, then a prompt of the owner's stopped",
        false,
        1,
        |t| {
            t.idle();
            t.outlasts_grace();
            t.owner_prompts();
            t.state(State::Running);
            t.seen();
            t.interrupted();
            t.idle();
        },
    ),
    ending(
        "stopped with the owner's prompt while the plugin was down",
        false,
        1,
        |t| {
            t.0.stop_loop();
            t.owner_prompts();
            t.interrupted();
            t.state(State::Input);
            t.0.restart();
        },
    ),
    ending("after one of its steps was stopped", true, 0, |t| {
        t.worker(|w| {
            w.show("conv-1", "", json!({"hidden": true, "interrupted": true}));
            // Something to read: a tool's image, say.
            let step = json!({"id": "step", "text": "", "schedule_run": null});
            w.transcripts.entry("conv-1".into()).or_default().push(step);
        });
        // The second read starts once the first is dealt with.
        for _ in 0..2 {
            let asked = t.worker(|w| {
                let process_key = w.agents[0].process_key.clone();
                w.events.push_back(Event::Transcript { process_key });
                w.asked
            });
            t.0.worker
                .wait_until("the conversation read", |w| w.asked > asked);
        }
        t.worker(|w| w.shown.get_mut("conv-1").unwrap().pop());
        t.writes(ANSWER);
        t.idle();
    }),
    ending("after its worker was away", true, 0, |t| {
        t.worker(|w| w.unreachable = true);
        let agent = t.unlisted();
        t.outlasts_grace();
        t.worker(|w| {
            w.unreachable = false;
            w.agents.push(agent);
        });
        t.seen();
        t.writes(ANSWER);
        t.idle();
    }),
];

/// Runs the endings side by side. One that alerts the owner has `limit` to settle, or the grace
/// when a later message `waits`; the others have `grace`.
fn all_end(endings: &[Ending], waits: bool, limit: Duration, grace: Duration) {
    thread::scope(|scope| {
        for ending in endings {
            // Only what an ending needs is short, so a slow machine changes none.
            let mut config = fast_poll_config();
            if ending.alerts > 0 {
                config.turn_reply_ttl = limit;
            } else {
                config.finishing_turn_grace = grace;
            }
            thread::Builder::new()
                .name(format!("{}, a later message waiting: {waits}", ending.name))
                .spawn_scoped(scope, move || ends(ending, waits, config))
                .unwrap();
        }
    });
}

/// Runs an ending from an agent at work on the group's request.
fn ends(ending: &Ending, waits: bool, config: PollConfig) {
    let mut turn = Turn(one_group(config));
    turn.0
        .bot
        .push_update(message(1, CHATS[0], "first request", None));
    working(&turn.0, 1);
    if waits {
        turn.0
            .bot
            .push_update(message(2, CHATS[0], "second request", None));
        turn.0.bot.wait_until("it marked as waiting", |b| {
            b.reactions
                .iter()
                .any(|r| r["message_id"] == 102 && r["reaction"][0]["emoji"] == "👀")
        });
    }
    (ending.acts)(&mut turn);
    let harness = &turn.0;
    harness.wait_saved("the turn over", |s| {
        let first = &s["active_turns"]["conv-1"];
        !s.is_null() && (first.is_null() || first["reply_to_message_id"] == 102)
    });
    // A restart asks for it again instead, and an agent that is gone may take no more.
    if waits && turn.worker(|w| w.agents.iter().any(|a| a.state == State::Input)) {
        harness.bot.wait_until("the later message handled", |b| {
            let asked_again = b.sent_messages.iter().any(|m| {
                m["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("Please send it again"))
            });
            asked_again
                || b.reactions
                    .iter()
                    .any(|r| r["message_id"] == 102 && r["reaction"][0]["emoji"] != "👀")
        });
    }
    if ending.alerts > 0 {
        harness
            .worker
            .wait_until("the owner alerted", |w| told_unposted(w) > 0);
    }
    if ending.answered {
        posted(harness, ANSWER, 101);
    }
    given(harness, 90);
    assert_eq!(posts(harness, ANSWER), usize::from(ending.answered));
    assert_eq!(posts(harness, OWNERS), 0);
    let worker = harness.worker.shared.0.lock();
    assert_eq!(told_unposted(&worker), ending.alerts, "{:?}", worker.alerts);
    // In the chat of the agent it is about.
    let mut unposted = worker.alerts.iter().filter(|a| is_unposted(a));
    assert!(
        unposted.all(|a| a["agent"] == "conv-1"),
        "{:?}",
        worker.alerts
    );
}

#[test]
fn e2e_a_request_ends_answered_or_known_to_have_none_or_the_owner_hears_of_it_once() {
    all_end(ENDINGS, false, SOON, NEVER);
}

#[test]
fn e2e_a_later_message_waits_for_a_request_no_longer_than_its_grace() {
    all_end(ENDINGS, true, NEVER, NEVER);
}

#[test]
fn e2e_a_request_alone_in_no_ones_way_waits_for_its_answer_to_the_limit() {
    let grace = fast_poll_config().finishing_turn_grace;
    thread::scope(|scope| {
        for waits in [false, true] {
            scope.spawn(move || all_end(UNREACHED, waits, SOON, NEVER));
            scope.spawn(move || all_end(KEPT, waits, NEVER, grace));
        }
    });
}

#[test]
fn e2e_an_answer_that_comes_late_is_still_posted() {
    all_end(LATE, false, NEVER, NEVER);
}

#[test]
fn e2e_an_unreadable_transcript_does_not_rewrite_the_state_each_time_it_is_tried() {
    let harness = one_group(fast_poll_config());
    harness
        .bot
        .push_update(message(1, CHATS[0], "first request", None));
    working(&harness, 1);
    harness.worker.shared.0.lock().unreadable = true;
    harness
        .worker
        .append_reply("conv-1", "m1", "first answer", true);
    harness.worker.set_agent_state("ag-1", State::Input, false);
    harness
        .worker
        .wait_until("a read put off", |w| w.failed_reads >= 2);
    let file = harness.state_dir.join("state.json");
    // Written anew, it is another file.
    let written = || {
        use std::os::unix::fs::MetadataExt;
        let file = std::fs::metadata(&file).unwrap();
        (file.ino(), file.mtime_nsec())
    };
    let before = written();
    harness
        .worker
        .wait_until("read again", |w| w.failed_reads >= 8);
    assert_eq!(written(), before);
}

#[test]
fn e2e_only_a_request_unanswered_when_the_lease_moves_alerts_the_owner() {
    for (moved, answered) in [(true, false), (true, true), (false, false)] {
        let mut harness = one_group(fast_poll_config());
        let lease = json!({"job": PLUGIN, "holder": "here", "epoch": 1, "expires_ms": 1});
        let leases = if moved { vec![] } else { vec![lease] };
        harness.worker.shared.0.lock().coordinator = json!({"state": "linked", "leases": leases});
        harness
            .bot
            .push_update(message(1, CHATS[0], "first request", None));
        working(&harness, 1);
        if answered {
            // Its agent is still at work, as with a task in the background.
            harness
                .worker
                .append_reply("conv-1", "m1", "first answer", true);
            posted(&harness, "first answer", 101);
        }
        harness.stop_loop();
        let alerts = harness.worker.shared.0.lock().alerts.len();
        assert_eq!(alerts, usize::from(moved && !answered));
        if !moved {
            harness.restart();
            answers(&harness, 1, "first answer", 101);
        }
    }
}
