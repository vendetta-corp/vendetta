//! End-to-end and unit tests for the Telegram group plugin runtime.

mod attribution;
mod media_and_service;
mod turns;

use super::{actions::prepare_prompt_with_media, outbound::*, prompts::*, *};
use crate::state::StateStore;
use crate::telegram_io::RecentMessages;
use parking_lot::Mutex;
use std::{
    io::{BufReader, Read as _, Write as _},
    net::TcpListener,
    os::unix::net::UnixListener,
};
use vendetta_protocol::{Frame, ProviderId, State, Welcome, read_frame, write_frame};

#[derive(Default)]
struct MockBotState {
    updates: Vec<Value>,
    sent_messages: Vec<Value>,
    sent_photos: Vec<String>,
    sent_documents: Vec<String>,
    reactions: Vec<Value>,
    chat_actions: Vec<Value>,
    send_scripted_errors: VecDeque<(u16, Value)>,
    fail_get_updates_remaining: usize,
}

fn start_mock_bot_api(state: Arc<Mutex<MockBotState>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let state = state.clone();
            thread::spawn(move || {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                loop {
                    let Ok(n) = stream.read(&mut tmp) else { return };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(hdr_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&buf[..hdr_end]);
                        let content_len = headers
                            .lines()
                            .find_map(|line| {
                                let (k, v) = line.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        if buf.len() >= hdr_end + 4 + content_len {
                            let path = headers
                                .lines()
                                .next()
                                .unwrap_or("")
                                .split_whitespace()
                                .nth(1)
                                .unwrap_or("")
                                .to_owned();
                            let method = path.rsplit('/').next().unwrap_or("");
                            let raw_body = &buf[hdr_end + 4..hdr_end + 4 + content_len];
                            let payload: Value =
                                serde_json::from_slice(raw_body).unwrap_or(Value::Null);
                            let (status, body_val) = {
                                let mut guard = state.lock();
                                match method {
                                    "getMe" => (
                                        200u16,
                                        json!({"ok": true, "result": {"id": 999, "is_bot": true, "username": "grp_bot"}}),
                                    ),
                                    "getUpdates" => {
                                        if guard.fail_get_updates_remaining > 0 {
                                            guard.fail_get_updates_remaining -= 1;
                                            (
                                                500u16,
                                                json!({"ok": false, "error_code": 500, "description": "Internal error"}),
                                            )
                                        } else {
                                            let offset = payload["offset"].as_i64().unwrap_or(0);
                                            let has_updates = |g: &MockBotState| {
                                                g.updates.iter().any(|u| {
                                                    u["update_id"].as_i64().unwrap_or(0) >= offset
                                                })
                                            };
                                            if !has_updates(&guard) {
                                                // Throttle empty long-polls without a busy TCP loop.
                                                let idle_wait = parking_lot::Condvar::new();
                                                let _ = idle_wait.wait_for(
                                                    &mut guard,
                                                    Duration::from_millis(25),
                                                );
                                            }
                                            let batch: Vec<Value> = guard
                                                .updates
                                                .iter()
                                                .filter(|u| {
                                                    u["update_id"].as_i64().unwrap_or(0) >= offset
                                                })
                                                .cloned()
                                                .collect();
                                            (200u16, json!({"ok": true, "result": batch}))
                                        }
                                    }
                                    "sendMessage" => {
                                        if let Some((err_status, err_body)) =
                                            guard.send_scripted_errors.pop_front()
                                        {
                                            (err_status, err_body)
                                        } else {
                                            let id = 800 + guard.sent_messages.len() as i64;
                                            guard.sent_messages.push(payload.clone());
                                            (
                                                200u16,
                                                json!({"ok": true, "result": {"message_id": id, "chat": {"id": payload["chat_id"]}}}),
                                            )
                                        }
                                    }
                                    "sendPhoto" => {
                                        let id = 900 + guard.sent_photos.len() as i64;
                                        guard
                                            .sent_photos
                                            .push(String::from_utf8_lossy(raw_body).into_owned());
                                        (
                                            200u16,
                                            json!({"ok": true, "result": {"message_id": id, "chat": {"id": 0}}}),
                                        )
                                    }
                                    "sendDocument" => {
                                        let id = 950 + guard.sent_documents.len() as i64;
                                        guard
                                            .sent_documents
                                            .push(String::from_utf8_lossy(raw_body).into_owned());
                                        (
                                            200u16,
                                            json!({"ok": true, "result": {"message_id": id, "chat": {"id": 0}}}),
                                        )
                                    }
                                    "setMessageReaction" => {
                                        guard.reactions.push(payload);
                                        (200u16, json!({"ok": true, "result": true}))
                                    }
                                    "sendChatAction" => {
                                        guard.chat_actions.push(payload);
                                        (200u16, json!({"ok": true, "result": true}))
                                    }
                                    _ => (200u16, json!({"ok": true, "result": true})),
                                }
                            };
                            let body = body_val.to_string();
                            let resp = format!(
                                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            return;
                        }
                    }
                }
            });
        }
    });
    format!("http://{addr}")
}

#[derive(Default)]
struct MockControlState {
    agents: Vec<Value>,
    scripted_agent_polls: VecDeque<Vec<Value>>,
    history: Vec<Value>,
    resume_into_agent: Option<Value>,
    resume_calls: usize,
    append_reply_on_prompt: Option<Value>,
    /// Agents listed once a read returns messages: the agent turned busy as it replied.
    agents_after_reply_read: Option<Vec<Value>>,
    /// A message the transcript gains once a read returns messages.
    append_after_reply_read: Option<Value>,
    /// Prompts and final replies `read_agent_history` shows, the plugin's prompts among
    /// them; none: the plugin's prompts and `messages`, as they came.
    transcript: Option<Vec<Value>>,
    /// Held by the next `read_agent_messages` once it has its answer: it says it holds,
    /// then waits for a release.
    hold_next_read: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
    /// `read_agent_history` calls that fail before one answers.
    history_errors: usize,
    /// The `limit` of each `read_agent_history` call.
    history_limits: Vec<Value>,
    /// When each `read_agent_history` call came.
    history_reads_at: Vec<Instant>,
    /// How far behind the host's clock the transcript times the plugin's prompts.
    transcript_clock_lag_ms: u64,
    /// The worker's `prompts` listing, the plugin's prompts among them.
    listing: Vec<Value>,
    /// Just before the plugin's prompt: the owner sends the same words and gets this reply.
    owner_copy_before_prompt: Option<String>,
    /// After the first read before the plugin's prompt: the owner sends these words and
    /// gets this reply.
    owner_copy_after_first_read: Option<(String, String)>,
    /// Just before the plugin's prompt: the owner sends these words, and the agent takes
    /// them.
    prompt_before_ours: Option<String>,
    /// Final replies, unless one says it has no `final_reference`.
    messages: Vec<Value>,
    cursor: usize,
    prompts: Vec<Value>,
    /// How many `messages` there were at each of `prompts`.
    prompted_at: Vec<usize>,
    fail_prompt_uncertain: bool,
    reject_prompt_reason: Option<String>,
    /// `reject_prompt_reason` refuses every prompt, not only the first.
    reject_every_prompt: bool,
    list_agents_calls: usize,
    feed_writer: Option<Arc<Mutex<std::os::unix::net::UnixStream>>>,
    registered_services: Option<Value>,
    pending_service_calls: HashMap<u64, Value>,
    service_replies: Vec<Value>,
    /// Each `alert` the plugin set: what it told the owner.
    alerts: Vec<Value>,
}

fn start_mock_control(sock_path: &std::path::Path, state: Arc<Mutex<MockControlState>>) {
    let listener = UnixListener::bind(sock_path).unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let state = state.clone();
            thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let writer = Arc::new(Mutex::new(stream));
                while let Ok(Some(frame)) = read_frame(&mut reader) {
                    let Frame::Request { id, method, params } = frame else {
                        continue;
                    };
                    let reply = match method.as_str() {
                        "hello" => Ok(serde_json::to_value(Welcome {
                            protocol: vendetta_protocol::PROTOCOL,
                            tmux_socket: "/tmp/tmux".into(),
                            build: Default::default(),
                        })
                        .unwrap()),
                        "subscribe" => {
                            state.lock().feed_writer = Some(writer.clone());
                            Ok(json!({}))
                        }
                        "report_health" => Ok(json!({})),
                        "set_services" => {
                            state.lock().registered_services = Some(params);
                            Ok(json!({}))
                        }
                        "service_take" => {
                            let call_id = params["call"].as_u64().unwrap_or_default();
                            let found = state.lock().pending_service_calls.remove(&call_id);
                            match found {
                                Some(call) => Ok(call),
                                None => Err(anyhow::anyhow!("unknown service call {call_id}")),
                            }
                        }
                        "service_reply" => {
                            state.lock().service_replies.push(params);
                            Ok(json!({}))
                        }
                        "list_agents" => {
                            let mut guard = state.lock();
                            guard.list_agents_calls += 1;
                            if guard.resume_calls > 0
                                && let Some(next) = guard.scripted_agent_polls.pop_front()
                            {
                                guard.agents = next;
                            }
                            Ok(json!({"agents": guard.agents.clone()}))
                        }
                        "list_history" => Ok(json!({"entries": state.lock().history.clone()})),
                        "resume_agent" => {
                            let mut guard = state.lock();
                            guard.resume_calls += 1;
                            if let Some(agent) = guard.resume_into_agent.take() {
                                guard.agents.push(agent);
                            }
                            Ok(json!({}))
                        }
                        "alert" => {
                            state.lock().alerts.push(params.clone());
                            Ok(json!({"id": 1}))
                        }
                        "read_agent" => {
                            let guard = state.lock();
                            let id = params["id"].as_str().unwrap_or("");
                            let agent = guard.agents.iter().find(|a| a["id"].as_str() == Some(id));
                            let (input_ready, blocked_reason) = match agent {
                                Some(a) if a["question_pending"] == true => {
                                    (false, json!("question_pending"))
                                }
                                Some(a) => match a["state"].as_str() {
                                    Some("idle" | "input") => (true, Value::Null),
                                    Some("running") => (false, json!("working")),
                                    Some("approval") => (false, json!("approval")),
                                    _ => (false, json!("unknown_state")),
                                },
                                None => (false, json!("unavailable")),
                            };
                            Ok(json!({
                                "id": id,
                                "text": "",
                                "truncated": false,
                                "untrusted": true,
                                "input_ready": input_ready,
                                "input_blocked_reason": blocked_reason
                            }))
                        }
                        "read_agent_messages" => {
                            let mut guard = state.lock();
                            if params["cursor"].is_null() {
                                // Baseline: skip existing historical messages!
                                guard.cursor = guard.messages.len();
                                Ok(json!({
                                    "id": params["id"],
                                    "cursor": guard.cursor.to_string(),
                                    "messages": [],
                                    "supported": true,
                                    "has_more": false,
                                    "reset": false,
                                    "untrusted": true,
                                    "local_root": null
                                }))
                            } else {
                                let start: usize = params["cursor"]
                                    .as_str()
                                    .and_then(|s| s.parse().ok())
                                    .unwrap_or(0);
                                let msgs = if start < guard.messages.len() {
                                    guard.messages[start..].iter().map(as_final).collect()
                                } else {
                                    Vec::new()
                                };
                                guard.cursor = guard.messages.len();
                                if !msgs.is_empty() {
                                    if let Some(agents) = guard.agents_after_reply_read.take() {
                                        guard.agents = agents;
                                    }
                                    if let Some(msg) = guard.append_after_reply_read.take() {
                                        guard.messages.push(msg);
                                    }
                                }
                                let answer = json!({
                                    "id": params["id"],
                                    "cursor": guard.cursor.to_string(),
                                    "messages": msgs,
                                    "supported": true,
                                    "has_more": false,
                                    "reset": false,
                                    "untrusted": true,
                                    "local_root": null
                                });
                                let hold = guard.hold_next_read.take();
                                drop(guard);
                                if let Some((held, release)) = hold {
                                    let _ = held.send(());
                                    let _ = release.recv();
                                }
                                Ok(answer)
                            }
                        }
                        "read_agent_history" => {
                            let mut guard = state.lock();
                            guard.history_limits.push(params["limit"].clone());
                            guard.history_reads_at.push(Instant::now());
                            if guard.history_errors > 0 {
                                guard.history_errors -= 1;
                                Err(anyhow::anyhow!(
                                    "Exact transcript is temporarily unavailable"
                                ))
                            } else {
                                // Entries for input with no prompt to show come only when
                                // asked for.
                                let asked = params["hidden"] == true;
                                let answer = match &guard.transcript {
                                    Some(entries) => {
                                        let entries = with_records(entries, &guard.messages);
                                        let shown: Vec<&Value> = entries
                                            .iter()
                                            .filter(|entry| asked || entry["hidden"] != true)
                                            .collect();
                                        json!({"supported": true, "messages": shown})
                                    }
                                    None => json!({"supported": true, "messages": as_came(&guard)}),
                                };
                                if let Some((words, reply)) =
                                    guard.owner_copy_after_first_read.take()
                                {
                                    owner_sends(&mut guard, &words, Some(&reply));
                                }
                                Ok(answer)
                            }
                        }
                        "prompts" => {
                            let mut guard = state.lock();
                            let answer = json!({"prompts": guard.listing.clone()});
                            if let Some((words, reply)) = guard.owner_copy_after_first_read.take() {
                                owner_sends(&mut guard, &words, Some(&reply));
                            }
                            Ok(answer)
                        }
                        "plugin_prompt" => {
                            let mut guard = state.lock();
                            guard.prompts.push(params.clone());
                            let came = guard.messages.len();
                            guard.prompted_at.push(came);
                            let key = guard.prompts.len() as u64;
                            let sent = params["text"].as_str().unwrap_or_default();
                            if let Some(reply) = guard.owner_copy_before_prompt.take() {
                                owner_sends(&mut guard, sent, Some(&reply));
                            }
                            if let Some(words) = guard.prompt_before_ours.take() {
                                owner_sends(&mut guard, &words, None);
                            }
                            // As the worker writes, lists and records it.
                            let text = vendetta_protocol::prompt_lines::written(
                                &vendetta_protocol::rpc::conversation::Origin::of(
                                    vendetta_protocol::rpc::conversation::OriginKind::Plugin,
                                    None,
                                ),
                                sent,
                            );
                            let ours = listed(&guard.listing, &text, "plugin");
                            let prompt_id = ours["prompt"].clone();
                            guard.listing.push(ours);
                            let ts_ms = vendetta_protocol::now_ms() - guard.transcript_clock_lag_ms;
                            if let Some(entries) = guard.transcript.as_mut() {
                                entries.push(json!({
                                    "owner": true,
                                    "text": text,
                                    "ts_ms": ts_ms,
                                    "key": key
                                }));
                            }
                            if guard.fail_prompt_uncertain {
                                // Drop connection immediately to simulate uncertain delivery!
                                drop(guard);
                                let _ = writer.lock().shutdown(std::net::Shutdown::Both);
                                return;
                            }
                            let refusal = if guard.reject_every_prompt {
                                guard.reject_prompt_reason.clone()
                            } else {
                                guard.reject_prompt_reason.take()
                            };
                            if let Some(reason) = refusal {
                                Ok(json!({
                                    "id": params["id"],
                                    "submitted": false,
                                    "reason": reason
                                }))
                            } else {
                                if let Some(msg) = guard.append_reply_on_prompt.take() {
                                    if let Some(entries) = guard.transcript.as_mut() {
                                        entries.push(history_reply(
                                            msg["text"].as_str().unwrap_or_default(),
                                        ));
                                    }
                                    guard.messages.push(msg);
                                }
                                Ok(
                                    json!({"id": params["id"], "submitted": true, "prompt": prompt_id}),
                                )
                            }
                        }
                        _ => Ok(json!({})),
                    };
                    let mut writer_guard = writer.lock();
                    if write_frame(&mut *writer_guard, &Frame::response(id, reply, "too_large"))
                        .is_err()
                    {
                        break;
                    }
                }
            });
        }
    });
}

fn sample_agent(state: &str, question_pending: bool) -> Value {
    json!({
        "id": "ag-1",
        "provider": ProviderId::new("codex").unwrap(),
        "session_id": "s1",
        "title": "backend-api",
        "state": state,
        "pid": 123,
        "process_key": "proc-1",
        "project": "vendetta",
        "project_id": "p1",
        "project_name": "Vendetta",
        "cwd": "/tmp",
        "conversation_key": "conv-1",
        "question_pending": question_pending
    })
}

#[test]
fn loopback_end_to_end_baselines_history_prompts_agent_and_delivers_reply() {
    let tmp = tempfile::tempdir().unwrap();
    let sock = tmp.path().join("ctrl.sock");
    let ctrl_state = Arc::new(Mutex::new(MockControlState {
        agents: vec![sample_agent("input", false)],
        // Historical message present BEFORE startup must NEVER be replayed.
        messages: vec![json!({"id": "old-1", "text": "historical secret", "schedule_run": null})],
        ..Default::default()
    }));
    start_mock_control(&sock, ctrl_state.clone());

    let bot_state = Arc::new(Mutex::new(MockBotState::default()));
    let api_base = start_mock_bot_api(bot_state.clone());
    let token = format!("999:{}", "x".repeat(35));
    let stop = Arc::new(AtomicBool::new(false));
    let bot = BotClient::for_test(&token, &api_base, stop.clone()).unwrap();
    let identity = bot.get_me().unwrap();

    let settings: Settings = serde_json::from_value(json!({
        "token": {"env": "UNUSED"},
        "allowed_user_ids": [42],
        "groups": [{
            "chat_id": -1001,
            "project": "vendetta",
            "title": "^backend-api$",
            "label": "tg-group"
        }]
    }))
    .unwrap();
    let store = StateStore::open_in(tmp.path().join("state")).unwrap();
    let feed = Client::connect(&sock, PLUGIN).unwrap();
    let actions = Client::connect(&sock, PLUGIN).unwrap();

    let stop_loop = stop.clone();
    let handle = thread::spawn(move || {
        run_loop(
            settings,
            store,
            RuntimeClients {
                bot,
                identity,
                feed,
                actions,
            },
            stop_loop,
            PollConfig {
                poll_timeout_secs: 0,
                event_wait: Duration::from_millis(20),
                typing_interval: Duration::from_secs(60),
                ..quick_retries()
            },
        )
    });

    // Wait for startup, then confirm no historical message replayed.
    let baseline_deadline = Instant::now() + WAIT;
    while Instant::now() < baseline_deadline && ctrl_state.lock().registered_services.is_none() {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(ctrl_state.lock().registered_services.is_some());
    assert!(bot_state.lock().sent_messages.is_empty());

    // Inject /status and a @grp_bot prompt update.
    {
        let mut b = bot_state.lock();
        b.updates.push(json!({
            "update_id": 1,
            "message": {
                "message_id": 10,
                "from": {"id": 42, "is_bot": false, "username": "alice"},
                "chat": {"id": -1001, "type": "supergroup"},
                "date": 1700000000,
                "text": "/status@grp_bot",
                "entities": [{"type": "bot_command", "offset": 0, "length": 15}]
            }
        }));
        b.updates.push(json!({
            "update_id": 2,
            "message": {
                "message_id": 11,
                "from": {"id": 42, "is_bot": false, "username": "alice"},
                "chat": {"id": -1001, "type": "supergroup"},
                "date": 1700000001,
                "text": "@grp_bot run checks",
                "entities": [{"type": "mention", "offset": 0, "length": 8}]
            }
        }));
    }

    // Wait for plugin_prompt to be received by mock control.
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && ctrl_state.lock().prompts.is_empty() {
        thread::sleep(Duration::from_millis(20));
    }
    let prompts = ctrl_state.lock().prompts.clone();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0]["text"], "[Telegram @alice]: run checks");
    assert_eq!(prompts[0]["label"], "tg-group");
    assert_eq!(prompts[0]["require_idle"], true);

    // Push a new completed agent message and Transcript event.
    {
        let mut c = ctrl_state.lock();
        c.messages
            .push(json!({"id": "m2", "text": "**All tests passed**", "schedule_run": null}));
        if let Some(writer) = c.feed_writer.clone() {
            drop(c);
            let mut guard = writer.lock();
            let _ = write_frame(
                &mut *guard,
                &Frame::Event {
                    seq: 1,
                    event: Event::Transcript {
                        process_key: "proc-1".into(),
                    },
                },
            );
        }
    }

    // Push Agents transition to question_pending = true: the owner hears of it, the group not.
    let lists_before = ctrl_state.lock().list_agents_calls;
    {
        let mut c = ctrl_state.lock();
        c.agents = vec![sample_agent("input", true)];
        if let Some(writer) = c.feed_writer.clone() {
            drop(c);
            let mut guard = writer.lock();
            let _ = write_frame(
                &mut *guard,
                &Frame::Event {
                    seq: 2,
                    event: Event::Agents,
                },
            );
        }
    }

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && ctrl_state.lock().list_agents_calls == lists_before {
        thread::sleep(Duration::from_millis(20));
    }
    // The reply and the 👍 go out one after the other: a stop between them is not this test's.
    let answered = || {
        let bot = bot_state.lock();
        bot.sent_messages
            .iter()
            .any(|m| m["text"] == "All tests passed")
            && bot
                .reactions
                .iter()
                .any(|r| r["message_id"] == 11 && r["reaction"][0]["emoji"] == "👍")
    };
    while Instant::now() < deadline && !answered() {
        thread::sleep(Duration::from_millis(20));
    }

    stop.store(true, Ordering::Release);
    handle.join().unwrap().unwrap();

    let sent = bot_state.lock().sent_messages.clone();
    assert!(sent.iter().any(|m| {
        m["text"]
            .as_str()
            .is_some_and(|t| t.contains("backend-api") && t.contains("ready"))
    }));
    let reply = sent
        .iter()
        .find(|m| m["text"] == "All tests passed")
        .expect("missing agent reply");
    assert_eq!(reply["reply_to_message_id"], 11);
    assert!(reply.get("entities").is_some());
    assert!(!sent.iter().any(|m| {
        m["text"]
            .as_str()
            .is_some_and(|t| t.contains("waiting for owner"))
    }));
    assert!(
        bot_state
            .lock()
            .reactions
            .iter()
            .any(|r| { r["message_id"] == 11 && r["reaction"][0]["emoji"] == "👍" })
    );
}

#[test]
fn uncertain_plugin_prompt_is_never_retried() {
    let tmp = tempfile::tempdir().unwrap();
    let sock = tmp.path().join("ctrl.sock");
    let ctrl_state = Arc::new(Mutex::new(MockControlState {
        agents: vec![sample_agent("input", false)],
        fail_prompt_uncertain: true,
        ..Default::default()
    }));
    start_mock_control(&sock, ctrl_state.clone());

    let bot_state = Arc::new(Mutex::new(MockBotState {
        updates: vec![json!({
            "update_id": 1,
            "message": {
                "message_id": 20,
                "from": {"id": 42, "is_bot": false, "username": "alice"},
                "chat": {"id": -1001, "type": "supergroup"},
                "date": 1700000000,
                "text": "@grp_bot deploy",
                "entities": [{"type": "mention", "offset": 0, "length": 8}]
            }
        })],
        ..Default::default()
    }));
    let api_base = start_mock_bot_api(bot_state.clone());
    let token = format!("999:{}", "x".repeat(35));
    let stop = Arc::new(AtomicBool::new(false));
    let bot = BotClient::for_test(&token, &api_base, stop.clone()).unwrap();
    let identity = bot.get_me().unwrap();

    let settings: Settings = serde_json::from_value(json!({
        "token": {"env": "UNUSED"},
        "allowed_user_ids": [42],
        "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
    }))
    .unwrap();
    let store = StateStore::open_in(tmp.path().join("state")).unwrap();
    let feed = Client::connect(&sock, PLUGIN).unwrap();
    let actions = Client::connect(&sock, PLUGIN).unwrap();

    let stop_loop = stop.clone();
    let handle = thread::spawn(move || {
        run_loop(
            settings,
            store,
            RuntimeClients {
                bot,
                identity,
                feed,
                actions,
            },
            stop_loop,
            PollConfig {
                poll_timeout_secs: 0,
                event_wait: Duration::from_millis(20),
                typing_interval: Duration::from_secs(60),
                ..quick_retries()
            },
        )
    });

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && ctrl_state.lock().alerts.is_empty() {
        thread::sleep(Duration::from_millis(20));
    }

    stop.store(true, Ordering::Release);
    handle.join().unwrap().unwrap();

    // Exactly 1 plugin_prompt attempt, never retried; the owner hears of it, the group not.
    assert_eq!(ctrl_state.lock().prompts.len(), 1);
    let alerts = ctrl_state.lock().alerts.clone();
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0]["agent"], "conv-1");
    assert!(
        alerts[0]["text"]
            .as_str()
            .is_some_and(|t| t.contains("may not have reached") && t.contains("not sent again"))
    );
    assert!(bot_state.lock().sent_messages.is_empty());
    assert!(
        bot_state
            .lock()
            .reactions
            .iter()
            .any(|r| r["message_id"] == 20 && r["reaction"][0]["emoji"] == "🤷")
    );
}

/// How long a test waits for what is to come, on a machine busy with others.
const WAIT: Duration = Duration::from_secs(15);

/// The real timers, but for the retries, so a call that fails once costs a test no 2 s.
fn quick_retries() -> PollConfig {
    PollConfig {
        poll_error_backoff: Duration::from_millis(20),
        read_retry: Duration::from_millis(20),
        resume_poll: Duration::from_millis(20),
        ..Default::default()
    }
}

struct TestHarness {
    _tmp: tempfile::TempDir,
    ctrl_state: Arc<Mutex<MockControlState>>,
    bot_state: Arc<Mutex<MockBotState>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<Result<()>>>,
}

impl TestHarness {
    fn start(ctrl_init: MockControlState, bot_init: MockBotState, settings_val: Value) -> Self {
        Self::start_with_config(
            ctrl_init,
            bot_init,
            settings_val,
            PollConfig {
                poll_timeout_secs: 0,
                event_wait: Duration::from_millis(20),
                typing_interval: Duration::from_secs(60),
                finishing_turn_grace: FINISHING_TURN_GRACE,
                read_retry: Duration::from_millis(20),
                ..quick_retries()
            },
        )
    }

    fn start_with_config(
        ctrl_init: MockControlState,
        bot_init: MockBotState,
        settings_val: Value,
        config: PollConfig,
    ) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let sock = tmp.path().join("ctrl.sock");
        let ctrl_state = Arc::new(Mutex::new(ctrl_init));
        start_mock_control(&sock, ctrl_state.clone());

        let bot_state = Arc::new(Mutex::new(bot_init));
        let api_base = start_mock_bot_api(bot_state.clone());
        let token = format!("999:{}", "x".repeat(35));
        let stop = Arc::new(AtomicBool::new(false));
        let bot = BotClient::for_test(&token, &api_base, stop.clone()).unwrap();
        let identity = bot.get_me().unwrap();

        let settings: Settings = serde_json::from_value(settings_val).unwrap();
        let store = StateStore::open_in(tmp.path().join("state")).unwrap();
        let feed = Client::connect(&sock, PLUGIN).unwrap();
        let actions = Client::connect(&sock, PLUGIN).unwrap();

        let stop_loop = stop.clone();
        let handle = thread::spawn(move || {
            run_loop(
                settings,
                store,
                RuntimeClients {
                    bot,
                    identity,
                    feed,
                    actions,
                },
                stop_loop,
                config,
            )
        });

        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline && ctrl_state.lock().registered_services.is_none() {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(ctrl_state.lock().registered_services.is_some());

        Self {
            _tmp: tmp,
            ctrl_state,
            bot_state,
            stop,
            handle: Some(handle),
        }
    }

    /// The loop's saved state; null before its first save.
    fn persisted_state(&self) -> Value {
        std::fs::read(self._tmp.path().join("state/state.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(Value::Null)
    }

    /// Group turns in the loop's saved state: a turn leaves it when the loop retires it.
    fn persisted_turns(&self) -> usize {
        let state = self.persisted_state();
        if state.is_null() {
            return usize::MAX;
        }
        state["active_turns"]
            .as_object()
            .map_or(0, |turns| turns.len())
    }

    fn emit_event(&self, seq: u64, event: Event) {
        let writer = self.ctrl_state.lock().feed_writer.clone();
        if let Some(writer) = writer {
            let mut guard = writer.lock();
            let _ = write_frame(&mut *guard, &Frame::Event { seq, event });
        }
    }

    fn finish(mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            handle.join().unwrap().unwrap();
        }
    }
}

#[test]
fn owner_prompted_turn_does_not_leak_to_group_while_group_turn_posts() {
    let harness = TestHarness::start(
        MockControlState {
            agents: vec![sample_agent("input", false)],
            messages: vec![json!({"id": "m0", "text": "preexisting", "schedule_run": null})],
            ..Default::default()
        },
        MockBotState::default(),
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );

    // Owner prompts the agent directly: Transcript grows without any active group turn.
    {
        let mut c = harness.ctrl_state.lock();
        c.messages.push(json!({
            "id": "m-owner",
            "text": "owner-only secret reply",
            "schedule_run": null
        }));
    }
    harness.emit_event(
        1,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );

    // Wait for cursor to advance past m-owner (cursor == 2).
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.ctrl_state.lock().cursor < 2 {
        thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(harness.ctrl_state.lock().cursor, 2);
    assert!(harness.bot_state.lock().sent_messages.is_empty());

    // Now a group user sends a prompt and receives a group reply.
    harness.bot_state.lock().updates.push(json!({
        "update_id": 1,
        "message": {
            "message_id": 15,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000001,
            "text": "@grp_bot summarize",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && !harness
            .bot_state
            .lock()
            .reactions
            .iter()
            .any(|r| r["message_id"] == 15 && r["reaction"][0]["emoji"] == "👍")
    {
        thread::sleep(Duration::from_millis(15));
    }
    {
        let mut c = harness.ctrl_state.lock();
        c.messages.push(json!({
            "id": "m-group",
            "text": "group-visible reply",
            "schedule_run": null
        }));
    }
    harness.emit_event(
        2,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.bot_state.lock().sent_messages.is_empty() {
        thread::sleep(Duration::from_millis(15));
    }
    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();

    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["text"], "group-visible reply");
    assert!(!sent.iter().any(|m| {
        m["text"]
            .as_str()
            .is_some_and(|t| t.contains("owner-only") || t.contains("preexisting"))
    }));
}

#[test]
fn forum_thread_id_preserved_across_multiple_replies_in_one_turn() {
    let harness = TestHarness::start(
        MockControlState {
            agents: vec![sample_agent("input", false)],
            ..Default::default()
        },
        MockBotState {
            updates: vec![json!({
                "update_id": 1,
                "message": {
                    "message_id": 11,
                    "message_thread_id": 77,
                    "from": {"id": 42, "is_bot": false, "username": "alice"},
                    "chat": {"id": -1001, "type": "supergroup"},
                    "date": 1700000001,
                    "text": "@grp_bot multi",
                    "entities": [{"type": "mention", "offset": 0, "length": 8}]
                }
            })],
            ..Default::default()
        },
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && !harness
            .bot_state
            .lock()
            .reactions
            .iter()
            .any(|r| r["message_id"] == 11 && r["reaction"][0]["emoji"] == "👍")
    {
        thread::sleep(Duration::from_millis(15));
    }

    // First reply while agent is State::Running.
    {
        let mut c = harness.ctrl_state.lock();
        c.agents = vec![sample_agent("running", false)];
        c.messages
            .push(json!({"id": "m1", "text": "part one", "schedule_run": null}));
    }
    harness.emit_event(1, Event::Agents);
    harness.emit_event(
        2,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.bot_state.lock().sent_messages.is_empty() {
        thread::sleep(Duration::from_millis(15));
    }

    // Second reply in the same turn, finishing into State::Input.
    {
        let mut c = harness.ctrl_state.lock();
        c.agents = vec![sample_agent("input", false)];
        c.messages
            .push(json!({"id": "m2", "text": "part two", "schedule_run": null}));
    }
    harness.emit_event(3, Event::Agents);
    harness.emit_event(
        4,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.bot_state.lock().sent_messages.len() < 2 {
        thread::sleep(Duration::from_millis(15));
    }
    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();

    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["text"], "part one");
    assert_eq!(sent[0]["message_thread_id"], 77);
    assert_eq!(sent[0]["reply_to_message_id"], 11);

    assert_eq!(sent[1]["text"], "part two");
    assert_eq!(sent[1]["message_thread_id"], 77);
    assert!(sent[1].get("reply_to_message_id").is_none());
}

#[test]
fn conflicted_groups_refuse_prompt_and_reply_delivery() {
    let harness = TestHarness::start(
        MockControlState {
            agents: vec![sample_agent("input", false)],
            ..Default::default()
        },
        MockBotState {
            updates: vec![json!({
                "update_id": 1,
                "message": {
                    "message_id": 30,
                    "from": {"id": 42, "is_bot": false, "username": "alice"},
                    "chat": {"id": -1001, "type": "supergroup"},
                    "date": 1700000001,
                    "text": "@grp_bot run",
                    "entities": [{"type": "mention", "offset": 0, "length": 8}]
                }
            })],
            ..Default::default()
        },
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [
                {"chat_id": -1001, "title": "^backend-api$"},
                {"chat_id": -1002, "project": "vendetta", "title": "^backend-"}
            ]
        }),
    );

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.ctrl_state.lock().alerts.is_empty() {
        thread::sleep(Duration::from_millis(15));
    }

    // Also emit a transcript message while conflicted: cursor advances, no reply posted.
    {
        let mut c = harness.ctrl_state.lock();
        c.messages
            .push(json!({"id": "m-conf", "text": "must not deliver", "schedule_run": null}));
    }
    harness.emit_event(
        1,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.ctrl_state.lock().cursor < 1 {
        thread::sleep(Duration::from_millis(15));
    }

    let sent = harness.bot_state.lock().sent_messages.clone();
    let prompts = harness.ctrl_state.lock().prompts.clone();
    let reactions = harness.bot_state.lock().reactions.clone();
    let alerts = harness.ctrl_state.lock().alerts.clone();
    harness.finish();

    assert!(
        prompts.is_empty(),
        "conflicted group must not submit prompts"
    );
    assert!(
        reactions
            .iter()
            .any(|r| r["message_id"] == 30 && r["reaction"][0]["emoji"] == "👎")
    );
    assert!(
        alerts
            .iter()
            .any(|a| a["text"].as_str().is_some_and(|t| t.contains("conflicts")))
    );
    assert!(sent.is_empty(), "the group is told nothing: {sent:?}");
}

#[test]
fn outbound_queue_retries_429_without_losing_tail_chunks_and_drops_uncertain() {
    let bot_state = Arc::new(Mutex::new(MockBotState {
        // Two consecutive 429s cause BotClient::request to return Refused { retry_after: Some(1s) }.
        send_scripted_errors: VecDeque::from([
            (
                429,
                json!({
                    "ok": false,
                    "error_code": 429,
                    "description": "Too Many Requests",
                    "parameters": {"retry_after": 1}
                }),
            ),
            (
                429,
                json!({
                    "ok": false,
                    "error_code": 429,
                    "description": "Too Many Requests",
                    "parameters": {"retry_after": 1}
                }),
            ),
        ]),
        ..Default::default()
    }));
    let api_base = start_mock_bot_api(bot_state.clone());
    let token = format!("999:{}", "x".repeat(35));
    let stop = Arc::new(AtomicBool::new(false));
    let bot = BotClient::for_test(&token, &api_base, stop.clone()).unwrap();
    let mut tracker = RecentMessages::default();
    let heartbeat = Heartbeat::new("tg-group-test", Duration::from_secs(60));
    let mut queue: VecDeque<PendingSend> = VecDeque::new();

    // Two chunks: head + tail.
    let long_text = format!("{}\n\n{}", "A".repeat(3500), "B".repeat(1200));
    enqueue_plain(&mut queue, -1001, Some(55), Some(12), &long_text);
    assert_eq!(queue.len(), 2);

    let t0 = queue.front().unwrap().next_attempt_at;
    // First drain hits 429 -> chunk 1 stays at front with next_attempt_at > t0, chunk 2 preserved.
    drain_outbound_queue_at(&bot, &mut tracker, &mut queue, &heartbeat, t0);
    assert_eq!(queue.len(), 2);
    assert!(queue.front().unwrap().next_attempt_at >= t0 + Duration::from_secs(1));
    assert!(bot_state.lock().sent_messages.is_empty());

    // Before retry_after elapses, drain skips without calling Telegram again.
    drain_outbound_queue_at(
        &bot,
        &mut tracker,
        &mut queue,
        &heartbeat,
        t0 + Duration::from_millis(500),
    );
    assert_eq!(queue.len(), 2);
    assert!(bot_state.lock().sent_messages.is_empty());

    // After retry_after elapses, both chunks deliver in order.
    drain_outbound_queue_at(
        &bot,
        &mut tracker,
        &mut queue,
        &heartbeat,
        t0 + Duration::from_millis(1100),
    );
    assert!(queue.is_empty());
    let sent = bot_state.lock().sent_messages.clone();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["reply_to_message_id"], 12);
    assert_eq!(sent[0]["message_thread_id"], 55);
    assert!(sent[1].get("reply_to_message_id").is_none());
    assert_eq!(sent[1]["message_thread_id"], 55);

    // Permanent 400 and uncertain 500 errors are dropped immediately, never replayed.
    bot_state.lock().send_scripted_errors.push_back((
        400,
        json!({"ok": false, "error_code": 400, "description": "Bad Request: chat not found"}),
    ));
    bot_state.lock().send_scripted_errors.push_back((
        500,
        json!({"ok": false, "error_code": 500, "description": "Internal server error"}),
    ));
    enqueue_plain(&mut queue, -1001, None, None, "permanent fail");
    enqueue_plain(&mut queue, -1001, None, None, "uncertain fail");
    drain_outbound_queue(&bot, &mut tracker, &mut queue, &heartbeat);
    assert!(queue.is_empty());
    assert_eq!(bot_state.lock().sent_messages.len(), 2);
}

fn sample_history_entry() -> Value {
    serde_json::to_value(HistoryListing {
        saves_messages: false,
        saves_voice: false,
        takes_given: false,
        early_keys: Vec::new(),
        closed: false,
        log_chat: None,
        process_key_spent: false,
        entry: vendetta_protocol::history::Entry {
            boot: "b".into(),
            server: String::new(),
            managed: true,
            pane: String::new(),
            tmux_session: String::new(),
            provider: "codex".into(),
            pid: 10,
            process_start: "9".into(),
            session_id: "s1".into(),
            cwd: "/tmp".into(),
            session_file: String::new(),
            session_profile_id: None,
            exited: true,
            state: State::Idle,
            activity: None,
            detail: String::new(),
            background: Vec::new(),
            turn: None,
            updated_ms: 100,
            title: "backend-api".into(),
            project: "vendetta".into(),
            tab: String::new(),
        },
        id: "ag-1".into(),
        project_id: "p1".into(),
        project_name: Some("Vendetta".into()),
        checkout: None,
        branch: None,
        exited: true,
        observed: true,
        starting: false,
        resumed: false,
        named: true,
        conversation_key: "conv-1".into(),
        process_key: "proc-1".into(),
        master: false,
        manager: false,
        managers: Vec::new(),
        muted: false,
        kept: false,
        team_working: false,
        team_member: None,
        owner_only: false,
        team_updates: None,
        ephemeral: false,
        deletes_ms: None,
        deletion: None,
        created_ms: None,
        declared: None,
        annotations: Default::default(),
        picture: None,
        sandbox: None,
        worker: None,
        shared: None,
    })
    .unwrap()
}

#[test]
fn immediate_read_after_submitted_delivers_fast_post_resume_reply() {
    let history_entry = sample_history_entry();
    let harness = TestHarness::start(
        MockControlState {
            agents: Vec::new(),
            history: vec![history_entry],
            resume_into_agent: Some(sample_agent("input", false)),
            // Appends reply immediately inside plugin_prompt WITHOUT emitting Event::Transcript!
            append_reply_on_prompt: Some(
                json!({"id": "m-fast", "text": "fast post-resume reply", "schedule_run": null}),
            ),
            messages: vec![json!({"id": "old-0", "text": "old", "schedule_run": null})],
            ..Default::default()
        },
        MockBotState {
            updates: vec![json!({
                "update_id": 1,
                "message": {
                    "message_id": 44,
                    "from": {"id": 42, "is_bot": false, "username": "alice"},
                    "chat": {"id": -1001, "type": "supergroup"},
                    "date": 1700000001,
                    "text": "@grp_bot wake up",
                    "entities": [{"type": "mention", "offset": 0, "length": 8}]
                }
            })],
            ..Default::default()
        },
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );

    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline && harness.bot_state.lock().sent_messages.is_empty() {
        thread::sleep(Duration::from_millis(20));
    }
    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();

    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["text"], "fast post-resume reply");
    assert_eq!(sent[0]["reply_to_message_id"], 44);
}

#[test]
fn a_reply_read_before_the_agent_lists_busy_keeps_the_turn_for_its_later_replies() {
    let harness = TestHarness::start(
        MockControlState {
            agents: vec![sample_agent("input", false)],
            // The first reply is in the transcript while the agent still lists idle.
            append_reply_on_prompt: Some(
                json!({"id": "m1", "text": "part one", "schedule_run": null}),
            ),
            agents_after_reply_read: Some(vec![sample_agent("running", false)]),
            ..Default::default()
        },
        MockBotState {
            updates: vec![json!({
                "update_id": 1,
                "message": {
                    "message_id": 12,
                    "from": {"id": 42, "is_bot": false, "username": "alice"},
                    "chat": {"id": -1001, "type": "supergroup"},
                    "date": 1700000001,
                    "text": "@grp_bot two parts",
                    "entities": [{"type": "mention", "offset": 0, "length": 8}]
                }
            })],
            ..Default::default()
        },
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.bot_state.lock().sent_messages.is_empty() {
        thread::sleep(Duration::from_millis(15));
    }

    {
        let mut c = harness.ctrl_state.lock();
        c.agents = vec![sample_agent("input", false)];
        c.messages
            .push(json!({"id": "m2", "text": "part two", "schedule_run": null}));
    }
    harness.emit_event(1, Event::Agents);
    harness.emit_event(
        2,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.bot_state.lock().sent_messages.len() < 2 {
        thread::sleep(Duration::from_millis(15));
    }
    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();

    let texts: Vec<_> = sent.iter().map(|m| m["text"].clone()).collect();
    assert_eq!(texts, vec![json!("part one"), json!("part two")]);
}

/// Lists the agent as `state`, and waits until the loop has seen it.
fn seen_as(harness: &TestHarness, seq: u64, state: &str) {
    let listed = {
        let mut control = harness.ctrl_state.lock();
        control.agents = vec![sample_agent(state, false)];
        control.list_agents_calls
    };
    harness.emit_event(seq, Event::Agents);
    let deadline = Instant::now() + WAIT;
    while harness.ctrl_state.lock().list_agents_calls == listed {
        assert!(Instant::now() < deadline, "the agents must be listed again");
        thread::sleep(Duration::from_millis(5));
    }
}

/// A group turn that ran and went idle without a reply, within its finishing grace.
fn quiet_group_turn_in_grace(transcript: Vec<Value>) -> TestHarness {
    quiet_group_turn_in_grace_with(
        MockControlState {
            transcript: Some(transcript),
            ..Default::default()
        },
        "@grp_bot quiet task",
        Duration::from_millis(20),
    )
}

fn quiet_group_turn_in_grace_with(
    control: MockControlState,
    text: &str,
    read_retry: Duration,
) -> TestHarness {
    let harness = TestHarness::start_with_config(
        MockControlState {
            agents: vec![sample_agent("input", false)],
            ..control
        },
        MockBotState {
            updates: vec![json!({
                "update_id": 1,
                "message": {
                    "message_id": 70,
                    "from": {"id": 42, "is_bot": false, "username": "alice"},
                    "chat": {"id": -1001, "type": "supergroup"},
                    "date": 1700000001,
                    "text": text,
                    "entities": [{"type": "mention", "offset": 0, "length": 8}]
                }
            })],
            ..Default::default()
        },
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
        PollConfig {
            poll_timeout_secs: 0,
            event_wait: Duration::from_millis(20),
            typing_interval: Duration::from_secs(60),
            finishing_turn_grace: FINISHING_TURN_GRACE,
            read_retry,
            ..quick_retries()
        },
    );
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && !harness
            .bot_state
            .lock()
            .reactions
            .iter()
            .any(|r| r["message_id"] == 70 && r["reaction"][0]["emoji"] == "👍")
    {
        thread::sleep(Duration::from_millis(15));
    }
    seen_as(&harness, 1, "running");
    seen_as(&harness, 2, "input");
    harness
}

/// The owner sends `words`, the agent takes them, and its reply, if any, is read.
fn owner_sends(control: &mut MockControlState, words: &str, reply: Option<&str>) {
    let entry = listed(&control.listing, words, "owner");
    control.listing.push(entry);
    if let Some(entries) = control.transcript.as_mut() {
        entries.push(json!({
            "owner": true,
            "text": words,
            "ts_ms": vendetta_protocol::now_ms(),
            "key": NEXT_KEY.fetch_add(1, Ordering::Relaxed)
        }));
        if let Some(reply) = reply {
            entries.push(history_reply(reply));
        }
    }
    if let Some(reply) = reply {
        control
            .messages
            .push(json!({"id": "m-copy", "text": reply, "schedule_run": null}));
    }
}

/// A final reply as `read_agent_history` lists it.
static NEXT_KEY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1000);

/// The next `prompts` listing entry: a prompt the agent took, by `kind`.
fn listed(listing: &[Value], text: &str, kind: &str) -> Value {
    json!({
        "prompt": format!("1-{}", listing.len() + 1),
        "conversation_key": "conv-1",
        "delivery": "read",
        "changed_ms": vendetta_protocol::now_ms(),
        "origin": {"kind": kind},
        "text_hash": vendetta_protocol::reference::prompt_hash(text)
    })
}

/// A `read_agent_messages` reference marking a message as the final reply of `record`.
fn final_reference(record: &str) -> Value {
    json!({
        "provider": "claude", "session_id": "s", "conversation": "c", "path": "/t",
        "record_id": record, "digest": "d", "offset": 0, "device": 0, "inode": 0
    })
}

/// A message as the worker gives it: a final reply of its own record, unless it says otherwise.
fn as_final(message: &Value) -> Value {
    let mut message = message.clone();
    if message.get("final_reference").is_none() {
        message["final_reference"] = final_reference(message["id"].as_str().unwrap());
    }
    message
}

/// `entries` with each reply's record: that of the first of `messages` with its text, each once.
fn with_records(entries: &[Value], messages: &[Value]) -> Vec<Value> {
    let mut left: Vec<Value> = messages.iter().map(as_final).collect();
    let mut entries = entries.to_vec();
    for entry in &mut entries {
        if entry["owner"] == false
            && entry["record"].is_null()
            && let Some(at) = left.iter().position(|m| m["text"] == entry["text"])
        {
            entry["record"] = left.remove(at)["final_reference"]["record_id"].clone();
        }
    }
    entries
}

/// The plugin's prompts and the replies between them, as a transcript shows them.
fn as_came(control: &MockControlState) -> Vec<Value> {
    let mut shown = Vec::new();
    let mut from = 0;
    let replies = |shown: &mut Vec<Value>, from: usize, to: usize| {
        for (at, message) in control.messages[from..to].iter().enumerate() {
            let mut entry = history_reply(message["text"].as_str().unwrap());
            entry["key"] = json!(500 + from + at);
            entry["record"] = as_final(message)["final_reference"]["record_id"].clone();
            shown.push(entry);
        }
    };
    for (at, prompt) in control.prompts.iter().enumerate() {
        let to = control.prompted_at[at];
        replies(&mut shown, from, to);
        shown.push(json!({"owner": true, "text": prompt["text"], "ts_ms": 0, "key": at + 1}));
        from = to;
    }
    replies(&mut shown, from, control.messages.len());
    shown
}

fn history_reply(text: &str) -> Value {
    json!({
        "owner": false,
        "text": text,
        "ts_ms": vendetta_protocol::now_ms(),
        "key": NEXT_KEY.fetch_add(1, Ordering::Relaxed),
        "anchor": vendetta_protocol::reference::reply_anchor(text)
    })
}

/// Adds a late reply to the group's prompt to the transcript, tells the loop, and waits
/// until the turn has ended; what the group was sent.
fn late_reply_sent(harness: TestHarness) -> Vec<Value> {
    {
        let mut c = harness.ctrl_state.lock();
        c.transcript
            .as_mut()
            .unwrap()
            .push(history_reply("late group reply"));
        c.messages
            .push(json!({"id": "m1", "text": "late group reply", "schedule_run": null}));
    }
    harness.emit_event(
        3,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.persisted_turns() != 0 {
        thread::sleep(Duration::from_millis(15));
    }
    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();
    sent.iter().map(|m| m["text"].clone()).collect()
}
