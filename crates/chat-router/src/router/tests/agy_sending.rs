//! Off-thread typed `send_message` in the chat router: a slow agy send
//! (confirm + clear_prompt, or waiting on the pane typing lock) never blocks
//! other chats on the router's thread, keeps per-chat message order, and keeps
//! confirmation and restart recovery intact.

use super::*;
use super::{outcomes::cancel as press_cancel, question_menus::last_delivery};
use std::{
    io::BufReader,
    os::unix::net::{UnixListener, UnixStream},
    sync::{Arc, Condvar, mpsc},
    time::{Duration, Instant},
};
use vendetta_protocol::{Frame, PROTOCOL, read_frame, write_frame};
use vendetta_protocol_rt::Client;

fn agy_agent(handle: &str, conversation: &str, process: &str) -> Value {
    json!({
        "id": handle,
        "provider": "agy",
        "title": "Agy",
        "pid": 1001,
        "session_id": "sess-agy",
        "conversation_key": conversation,
        "process_key": process,
        "state": "idle",
        "question_pending": false,
        "detail": "",
        "updated_ms": 1,
        "source": "hook",
        "cwd": "/tmp/project",
        "project": "project",
        "tmux_session_id": "$0",
        "window": "@0",
        "pane": "%1",
        "window_name": "agy",
        "session_name": "project",
        "server_key": "/tmp/tmux.sock,1,1,boot",
    })
}

fn claude_agent(handle: &str, conversation: &str, process: &str) -> Value {
    json!({
        "id": handle,
        "provider": "claude",
        "title": "Claude",
        "pid": 1002,
        "session_id": "sess-claude",
        "conversation_key": conversation,
        "process_key": process,
        "state": "idle",
        "question_pending": false,
        "detail": "",
        "updated_ms": 1,
        "source": "hook",
        "cwd": "/tmp/project",
        "project": "project",
        "tmux_session_id": "$0",
        "window": "@0",
        "pane": "%2",
        "window_name": "claude",
        "session_name": "project",
        "server_key": "/tmp/tmux.sock,1,1,boot",
    })
}

fn harnesses_reply() -> Value {
    let mut value = serde_json::to_value(super::harness::fixture_harnesses()).unwrap();
    for entry in value.as_array_mut().unwrap() {
        if entry["id"] == "agy" {
            entry["capabilities"] = json!(["launch", "screen_prompts"]);
        }
    }
    json!({"harnesses": value})
}

struct ServerState {
    agy_started: mpsc::Sender<String>,
    agy_gate: Arc<(std::sync::Mutex<bool>, Condvar)>,
    agy_fail: bool,
    /// The one text agy refuses.
    agy_refuses: Option<&'static str>,
    agy_state: String,
    /// How many more prompts Claude's bridge, still settling, cannot take.
    claude_settling: usize,
    delivered: Vec<(String, String)>,
    interrupted: Vec<(usize, String)>,
    closed: Vec<String>,
    /// A Stop from elsewhere is ending agy's process.
    agy_stopping: bool,
    /// agy's process exited, stopped.
    agy_gone: bool,
    /// agy's conversation was resumed since, in a new process.
    agy_resumed: bool,
    /// The resumed agy's sends wait for this gate, not for `agy_gate`.
    resumed_gate: Arc<(std::sync::Mutex<bool>, Condvar)>,
    conn_seq: usize,
}

fn agy_with_state(handle: &str, conversation: &str, process: &str, state: &str) -> Value {
    let mut v = agy_agent(handle, conversation, process);
    v["state"] = json!(state);
    v
}

fn serve_connection(stream: UnixStream, shared: Arc<std::sync::Mutex<ServerState>>) {
    let conn_id = {
        let mut s = shared.lock().unwrap();
        s.conn_seq += 1;
        s.conn_seq
    };
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    while let Ok(Some(Frame::Request { id, method, params })) = read_frame(&mut reader) {
        let reply: Result<Value, String> = match method.as_str() {
            "hello" => Ok(json!({"protocol": PROTOCOL, "tmux_socket": "/tmp/tmux.sock"})),
            "harnesses" => Ok(harnesses_reply()),
            "list_agents" => {
                let s = shared.lock().unwrap();
                let mut agents = vec![claude_agent(
                    &format!("claude-{conn_id}"),
                    "conv-claude",
                    "proc-claude",
                )];
                if !s.agy_gone || s.agy_resumed {
                    let process = if s.agy_resumed {
                        "proc-agy-resumed"
                    } else {
                        "proc-agy"
                    };
                    let id = format!("agy-{conn_id}");
                    let mut agy = agy_with_state(&id, "conv-agy", process, &s.agy_state);
                    if s.agy_stopping && !s.agy_resumed {
                        agy["stopping_ms"] = json!(vendetta_protocol::now_ms_i64());
                    }
                    agents.insert(0, agy);
                }
                Ok(json!({"agents": agents}))
            }
            "read_agent_messages" | "prepare_agent_messages" => Ok(json!({
                "id": params["id"],
                "cursor": "cur",
                "supported": true,
                "has_more": false,
                "reset": false,
                "untrusted": true,
                "messages": [],
            })),
            "read_agent_progress" => Ok(json!({
                "id": params["id"],
                "supported": false,
                "cursor": "",
                "text": "",
                "turn_id": null,
                "reset": false,
            })),
            "read_agent" => Ok(json!({
                "id": params["id"],
                "text": "UNTRUSTED TERMINAL DATA",
                "untrusted": true,
                "input_ready": true,
                "input_blocked_reason": null,
            })),
            "read_agent_question" => Ok(json!({
                "id": params["id"],
                "question": null,
                "images_supported": true,
            })),
            "read_agent_dialog" => Ok(json!({"id": params["id"], "dialog": null})),
            "read_agent_approval" => Ok(json!({"id": params["id"], "approvals": []})),
            "read_agent_todos" => {
                Ok(json!({"id": params["id"], "supported": false, "todos": null}))
            }
            "prompts" => Ok(json!({"prompts": []})),
            "alerts" => Ok(json!({"alerts": []})),
            "live" => Ok(json!({"activities": []})),
            "agent_notes" => Ok(json!({"notes": []})),
            "people" => Ok(json!({"me": {"name": "ana", "display_name": "Ana"}, "people": []})),
            "secret_requests" => Ok(json!({"requests": []})),
            "secret_grants" => Ok(json!({"grants": []})),
            "deletions_list" => Ok(json!({"requests": []})),
            "services" => Ok(json!({"services": []})),
            "list_history" => {
                let s = shared.lock().unwrap();
                let exited = json!({
                    "id": "archive-agy", "provider": "agy", "conversation_key": "conv-agy",
                    "process_key": "proc-agy", "session_id": "sess-agy", "cwd": "/tmp/project",
                    "exited": true, "resumed": s.agy_resumed, "title": "Agy", "project": "project",
                });
                let entries = if s.agy_gone { vec![exited] } else { vec![] };
                Ok(json!({"entries": entries}))
            }
            "process_gone" => {
                let s = shared.lock().unwrap();
                let agy = params["process_key"] == "proc-agy";
                let mut gone = json!({"gone": agy && s.agy_gone, "project_removed": false});
                if agy && (s.agy_gone || s.agy_stopping) {
                    gone["ended"] = json!("stopped");
                }
                Ok(gone)
            }
            "resume_agent" => {
                shared.lock().unwrap().agy_resumed = true;
                Ok(json!({"target": "$0:@0.%1", "server_key": "/tmp/tmux.sock,1,1,boot"}))
            }
            "list_workers" => Err("Unknown method list_workers: this is a worker".into()),
            "interrupt_agent" => {
                let target = params["id"].as_str().unwrap_or_default().to_owned();
                shared
                    .lock()
                    .unwrap()
                    .interrupted
                    .push((conn_id, target.clone()));
                Ok(json!({"id": target, "interrupt_sent": true}))
            }
            "close_agent" => {
                let target = params["id"].as_str().unwrap_or_default().to_owned();
                let mut s = shared.lock().unwrap();
                s.closed.push(target.clone());
                s.agy_gone = true;
                Ok(json!({"id": target, "terminated": true}))
            }
            "send_image" => {
                let target = params["id"].as_str().unwrap_or_default().to_owned();
                let text = params["text"].as_str().unwrap_or_default().to_owned();
                let mut s = shared.lock().unwrap();
                s.delivered.push((target.clone(), text));
                Ok(json!({"id": target, "submitted": true, "completed": false}))
            }
            "send_message" => {
                let target = params["id"].as_str().unwrap_or_default().to_owned();
                let text = params["text"].as_str().unwrap_or_default().to_owned();
                if target.starts_with("agy-") {
                    let (started, gate, fail) = {
                        let s = shared.lock().unwrap();
                        let gate = if s.agy_resumed {
                            &s.resumed_gate
                        } else {
                            &s.agy_gate
                        };
                        (s.agy_started.clone(), gate.clone(), s.agy_fail)
                    };
                    let _ = started.send(text.clone());
                    let (open, cv) = &*gate;
                    let mut guard = open.lock().unwrap();
                    while !*guard {
                        guard = cv.wait(guard).unwrap();
                    }
                    if shared.lock().unwrap().agy_refuses == Some(text.as_str()) {
                        Ok(json!({
                            "id": target, "submitted": false, "rejected": true, "reason": "unavailable",
                        }))
                    } else if fail {
                        Err(
                            "The agent did not take the message: its screen shows no sign of it"
                                .into(),
                        )
                    } else {
                        shared
                            .lock()
                            .unwrap()
                            .delivered
                            .push((target.clone(), text));
                        Ok(json!({"id": target, "submitted": true, "completed": false}))
                    }
                } else {
                    let mut s = shared.lock().unwrap();
                    if s.claude_settling > 0 {
                        s.claude_settling -= 1;
                        Ok(json!({
                            "id": target, "submitted": false, "rejected": true,
                            "reason": "native_inspection",
                        }))
                    } else {
                        s.delivered.push((target.clone(), text));
                        Ok(json!({"id": target, "submitted": true, "completed": false}))
                    }
                }
            }
            _ => Ok(json!({})),
        };
        let frame = match reply {
            Ok(result) => Frame::Response {
                id,
                result: Some(result),
                error: None,
            },
            Err(error) => Frame::Response {
                id,
                result: None,
                error: Some(error),
            },
        };
        if write_frame(&mut writer, &frame).is_err() {
            break;
        }
    }
}

struct TestServer {
    state: Arc<std::sync::Mutex<ServerState>>,
    agy_started: mpsc::Receiver<String>,
    agy_gate: Arc<(std::sync::Mutex<bool>, Condvar)>,
}

fn spawn_server(path: &Path, agy_fail: bool) -> TestServer {
    let listener = UnixListener::bind(path).unwrap();
    let (tx, rx) = mpsc::channel();
    let gate = Arc::new((std::sync::Mutex::new(false), Condvar::new()));
    let state = Arc::new(std::sync::Mutex::new(ServerState {
        agy_started: tx,
        agy_gate: gate.clone(),
        agy_fail,
        agy_refuses: None,
        agy_state: "idle".into(),
        claude_settling: 0,
        delivered: Vec::new(),
        interrupted: Vec::new(),
        closed: Vec::new(),
        agy_stopping: false,
        agy_gone: false,
        agy_resumed: false,
        resumed_gate: Arc::new((std::sync::Mutex::new(true), Condvar::new())),
        conn_seq: 0,
    }));
    let server_state = state.clone();
    std::thread::spawn(move || {
        while let Ok((stream, _)) = listener.accept() {
            let state = server_state.clone();
            std::thread::spawn(move || serve_connection(stream, state));
        }
    });
    TestServer {
        state,
        agy_started: rx,
        agy_gate: gate,
    }
}

/// A tick that waits out a send takes as long as the send may; one that doesn't is under
/// this, on a busy host too.
const DETACHED: Duration = Duration::from_secs(5);

#[test]
fn slow_agy_send_runs_off_router_thread_without_blocking_other_chats_and_keeps_order() {
    let dir = TempDir::new().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let sock = dir.path().join("control.sock");
    let TestServer {
        state: server,
        agy_started,
        agy_gate,
    } = spawn_server(&sock, false);
    let client = Arc::new(Client::connect(&sock, "test").unwrap());
    let harness = Arc::new(Mutex::new(Harness::default()));
    let stop = Arc::new(AtomicBool::new(false));
    let state_path = dir.path().join("state.json");
    let mut router = Router::open(
        state_path.clone(),
        Backend::Client(client),
        Box::new(FakeTransport(harness.clone())),
        false,
        stop,
        None,
    )
    .unwrap();
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    router.configure_harnesses(
        serde_json::from_value(harnesses_reply()["harnesses"].clone()).unwrap(),
    );
    router.send_inline_wait = Duration::from_millis(50);

    // First tick binds both topics (agy + claude).
    router.tick().unwrap();
    let agy_dest = router
        .state
        .topics
        .iter()
        .find(|t| t.conversation_key == "conv-agy")
        .unwrap()
        .destination
        .clone()
        .unwrap();
    let claude_dest = router
        .state
        .topics
        .iter()
        .find(|t| t.conversation_key == "conv-claude")
        .unwrap()
        .destination
        .clone()
        .unwrap();

    // Send a blocked/slow message to agy AND a message to claude in the same tick.
    {
        let mut h = harness.lock();
        h.updates
            .push((1, "first agy".into(), agy_dest.clone(), true));
        h.updates
            .push((2, "for claude".into(), claude_dest.clone(), true));
    }
    let started = Instant::now();
    router.tick().unwrap();
    assert!(
        started.elapsed() < DETACHED,
        "slow agy send must detach off the router thread: {:?}",
        started.elapsed()
    );
    assert_eq!(
        agy_started.recv_timeout(Duration::from_secs(5)).unwrap(),
        "first agy"
    );
    // Claude was NOT blocked by the slow agy send!
    {
        let s = server.lock().unwrap();
        assert_eq!(s.delivered.len(), 1, "{:?}", s.delivered);
        assert_eq!(s.delivered[0].1, "for claude");
    }

    // A second prompt to agy while the first is still confirming waits in order,
    // and expire_fences does not clear the in-flight Pending::Input.
    harness
        .lock()
        .updates
        .push((3, "second agy".into(), agy_dest.clone(), true));
    let before_gen = inbox.generation();
    router.tick().unwrap();
    assert!(
        agy_started.try_recv().is_err(),
        "second agy prompt must wait behind the first"
    );
    assert!(
        router
            .state
            .topics
            .iter()
            .find(|t| t.conversation_key == "conv-agy")
            .unwrap()
            .pending
            .is_some()
    );

    // Release the agy send: background thread wakes inbox, router settles first and dispatches second.
    *agy_gate.0.lock().unwrap() = true;
    agy_gate.1.notify_all();
    assert_ne!(
        inbox.wait(before_gen, Duration::from_secs(5)),
        before_gen,
        "off-thread send must notify inbox on completion"
    );
    router.tick().unwrap();
    assert_eq!(
        agy_started.recv_timeout(Duration::from_secs(5)).unwrap(),
        "second agy"
    );
    let settle_deadline = Instant::now() + Duration::from_secs(5);
    while router
        .state
        .topics
        .iter()
        .find(|t| t.conversation_key == "conv-agy")
        .unwrap()
        .pending
        .is_some()
    {
        assert!(Instant::now() < settle_deadline, "second agy never settled");
        let seen = inbox.generation();
        inbox.wait(seen, Duration::from_millis(20));
        router.tick().unwrap();
    }
    let delivered: Vec<_> = server
        .lock()
        .unwrap()
        .delivered
        .iter()
        .map(|(target, text)| (target.clone(), text.clone()))
        .collect();
    // Claude (`!ScreenPrompts`) ran directly on conn 1 without opening a sibling
    // connection; agy (`ScreenPrompts`) used fresh sibling connections (2, 3).
    assert_eq!(
        delivered,
        [
            ("claude-1".to_owned(), "for claude".to_owned()),
            ("agy-2".to_owned(), "first agy".to_owned()),
            ("agy-3".to_owned(), "second agy".to_owned()),
        ]
    );
}

#[test]
fn off_thread_send_failure_settles_unconfirmed_and_restart_releases_inflight() {
    let dir = TempDir::new().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let sock = dir.path().join("control.sock");
    let TestServer {
        state: _server,
        agy_started,
        agy_gate,
    } = spawn_server(&sock, true);
    let client = Arc::new(Client::connect(&sock, "test").unwrap());
    let harness = Arc::new(Mutex::new(Harness::default()));
    let stop = Arc::new(AtomicBool::new(false));
    let state_path = dir.path().join("state.json");
    let mut router = Router::open(
        state_path.clone(),
        Backend::Client(client),
        Box::new(FakeTransport(harness.clone())),
        false,
        stop.clone(),
        None,
    )
    .unwrap();
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    router.configure_harnesses(
        serde_json::from_value(harnesses_reply()["harnesses"].clone()).unwrap(),
    );
    router.send_inline_wait = Duration::ZERO;

    router.tick().unwrap();
    let agy_dest = router
        .state
        .topics
        .iter()
        .find(|t| t.conversation_key == "conv-agy")
        .unwrap()
        .destination
        .clone()
        .unwrap();

    harness
        .lock()
        .updates
        .push((1, "lost agy".into(), agy_dest.clone(), true));
    let before_gen = inbox.generation();
    router.tick().unwrap();
    assert_eq!(
        agy_started.recv_timeout(Duration::from_secs(5)).unwrap(),
        "lost agy"
    );

    // Let the background send fail confirmation; router settles it as unconfirmed.
    *agy_gate.0.lock().unwrap() = true;
    agy_gate.1.notify_all();
    assert_ne!(inbox.wait(before_gen, Duration::from_secs(5)), before_gen);
    router.tick().unwrap();
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text == crate::router::input::UNCONFIRMED),
        "{:?}",
        sent_texts(&harness)
    );
    assert!(
        router
            .state
            .topics
            .iter()
            .find(|t| t.conversation_key == "conv-agy")
            .unwrap()
            .pending
            .is_none()
    );

    // Simulate restart while a send is parked on disk with Pending::Input:
    // the fresh router has an empty in-memory sending list and releases it.
    *agy_gate.0.lock().unwrap() = false;
    harness
        .lock()
        .updates
        .push((2, "crashed mid-send".into(), agy_dest, true));
    router.tick().unwrap();
    assert_eq!(
        agy_started.recv_timeout(Duration::from_secs(5)).unwrap(),
        "crashed mid-send"
    );
    drop(router);

    let client2 = Arc::new(Client::connect(&sock, "test").unwrap());
    let mut reopened = Router::open(
        state_path,
        Backend::Client(client2),
        Box::new(FakeTransport(harness.clone())),
        false,
        stop,
        None,
    )
    .unwrap();
    reopened.tick().unwrap();
    assert!(
        reopened
            .state
            .topics
            .iter()
            .find(|t| t.conversation_key == "conv-agy")
            .unwrap()
            .pending
            .is_none()
    );
    *agy_gate.0.lock().unwrap() = true;
    agy_gate.1.notify_all();
}

#[test]
fn off_thread_send_timeout_settles_unconfirmed_and_stop_bypasses_sending_queue() {
    let dir = TempDir::new().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let sock = dir.path().join("control.sock");
    let TestServer {
        state: server,
        agy_started,
        agy_gate,
    } = spawn_server(&sock, false);
    let client = Arc::new(Client::connect(&sock, "test").unwrap());
    let harness = Arc::new(Mutex::new(Harness::default()));
    let stop = Arc::new(AtomicBool::new(false));
    let state_path = dir.path().join("state.json");
    let mut router = Router::open(
        state_path,
        Backend::Client(client),
        Box::new(FakeTransport(harness.clone())),
        false,
        stop,
        None,
    )
    .unwrap();
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    router.configure_harnesses(
        serde_json::from_value(harnesses_reply()["harnesses"].clone()).unwrap(),
    );
    router.send_inline_wait = Duration::ZERO;
    router.send_timeout = Duration::from_millis(80);

    router.tick().unwrap();
    let agy_dest = router
        .state
        .topics
        .iter()
        .find(|t| t.conversation_key == "conv-agy")
        .unwrap()
        .destination
        .clone()
        .unwrap();

    // Hung worker: off-thread send times out on call_timeout, settles unconfirmed,
    // and frees the chat for the next message.
    harness
        .lock()
        .updates
        .push((1, "hung agy".into(), agy_dest.clone(), true));
    let before_gen = inbox.generation();
    router.tick().unwrap();
    assert_eq!(
        agy_started.recv_timeout(Duration::from_secs(5)).unwrap(),
        "hung agy"
    );
    assert_ne!(inbox.wait(before_gen, Duration::from_secs(5)), before_gen);
    router.tick().unwrap();
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text == crate::router::input::UNCONFIRMED),
        "{:?}",
        sent_texts(&harness)
    );
    assert!(
        router
            .state
            .topics
            .iter()
            .find(|t| t.conversation_key == "conv-agy")
            .unwrap()
            .pending
            .is_none()
    );
    *agy_gate.0.lock().unwrap() = true;
    agy_gate.1.notify_all();

    // Re-close the gate while running, start a slow send, and send /stop as chat
    // text: /stop must run interrupt_agent immediately instead of queuing behind the send.
    router.send_timeout = Duration::from_secs(5);
    *agy_gate.0.lock().unwrap() = false;
    server.lock().unwrap().agy_state = "running".into();
    harness
        .lock()
        .updates
        .push((2, "slow turn msg".into(), agy_dest.clone(), true));
    router.tick().unwrap();
    assert_eq!(
        agy_started.recv_timeout(Duration::from_secs(5)).unwrap(),
        "slow turn msg"
    );

    harness
        .lock()
        .updates
        .push((3, "/stop".into(), agy_dest, true));
    let stop_started = Instant::now();
    let before_stop = inbox.generation();
    router.tick().unwrap();
    assert!(stop_started.elapsed() < DETACHED);
    assert_eq!(
        server.lock().unwrap().interrupted,
        [(1, "agy-1".to_owned())],
        "chat /stop must dispatch immediately without queuing behind the send"
    );
    assert!(matches!(
        router
            .state
            .topics
            .iter()
            .find(|t| t.conversation_key == "conv-agy")
            .unwrap()
            .pending,
        Some(Pending::Input { sequence: 2 })
    ));

    // Release the slow send and verify it settles cleanly afterward.
    *agy_gate.0.lock().unwrap() = true;
    agy_gate.1.notify_all();
    assert_ne!(inbox.wait(before_stop, Duration::from_secs(5)), before_stop);
    router.tick().unwrap();
    assert!(
        router
            .state
            .topics
            .iter()
            .find(|t| t.conversation_key == "conv-agy")
            .unwrap()
            .pending
            .is_none()
    );
}

#[test]
fn a_held_message_behind_a_send_on_its_way_still_waits() {
    held_behind_a_send(Second::Goes);
}

#[test]
fn a_held_message_behind_a_send_on_its_way_is_cancelled_and_never_sent() {
    held_behind_a_send(Second::Cancelled);
}

#[test]
fn a_held_message_behind_a_send_stops_waiting_once_the_agent_refused_it() {
    held_behind_a_send(Second::Refused);
}

#[test]
fn a_held_photo_behind_a_send_stops_waiting_once_it_went() {
    held_behind_a_send(Second::Photo);
}

/// What becomes of the message behind the one on its way.
#[derive(Clone, Copy, PartialEq)]
enum Second {
    Goes,
    Cancelled,
    Refused,
    Photo,
}

/// Two messages waited for the agent to exit: the first is still on its way
/// off the router's thread, so the second, behind it, still shows waiting,
/// and goes after it unless the owner cancels it.
fn held_behind_a_send(second: Second) {
    let cancel = second == Second::Cancelled;
    let dir = TempDir::new().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let sock = dir.path().join("control.sock");
    let TestServer {
        state: server,
        agy_started,
        agy_gate,
    } = spawn_server(&sock, false);
    let client = Arc::new(Client::connect(&sock, "test").unwrap());
    let harness = Arc::new(Mutex::new(Harness::default()));
    {
        let mut harness = harness.lock();
        harness.telegram = true;
        harness.holds_behind_questions = true;
        harness.photos.insert("image".into(), image_bytes());
    }
    if second == Second::Refused {
        server.lock().unwrap().agy_refuses = Some("second");
    }
    let mut router = Router::open(
        dir.path().join("state.json"),
        Backend::Client(client),
        Box::new(FakeTransport(harness.clone())),
        false,
        Arc::new(AtomicBool::new(false)),
        None,
    )
    .unwrap();
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    let mut harnesses = harnesses_reply()["harnesses"].take();
    if second == Second::Photo {
        for agy in harnesses.as_array_mut().unwrap() {
            if agy["id"] == "agy" {
                agy["capabilities"] = json!([
                    "launch",
                    "screen_prompts",
                    "native_interaction",
                    "native_images"
                ]);
            }
        }
    }
    router.configure_harnesses(serde_json::from_value(harnesses).unwrap());
    router.send_inline_wait = Duration::ZERO;
    router.tick().unwrap();
    let index = router
        .state
        .topics
        .iter()
        .position(|t| t.conversation_key == "conv-agy")
        .unwrap();
    let topic = &router.state.topics[index];
    let (destination, process) = (
        topic.destination.clone().unwrap(),
        topic.process_key.clone(),
    );
    for (sequence, text) in [(1, "first"), (2, "second")] {
        let mut message = rich_update(sequence, destination.clone());
        message.text = Some(text.into());
        if second == Second::Photo && sequence == 2 {
            message.photo = Some(vendetta_media::RemotePhoto {
                id: "image".into(),
                unique_id: "unique".into(),
                size: Some(image_bytes().len() as u64),
            });
        }
        assert!(
            router
                .hold_input(&message, "conv-agy", &process, "full")
                .unwrap()
        );
        assert!(router.show_held(&message).unwrap());
    }

    router.send_held(index).unwrap();
    let wait = Duration::from_secs(5);
    assert_eq!(agy_started.recv_timeout(wait).unwrap(), "first");
    let waiting = Some(crate::app_wire::Receipt::Waiting);
    assert_eq!(last_delivery(&harness, 1), waiting);
    assert_eq!(last_delivery(&harness, 2), waiting);

    let cancelled = cancel.then_some(crate::app_wire::Receipt::Cancelled);
    if cancel {
        press_cancel(&harness, 3, destination.clone(), "owner-message-2");
        // Too late for the one on its way.
        press_cancel(&harness, 4, destination, "owner-message-1");
        router.tick().unwrap();
        let told = harness.lock().callbacks.last().unwrap().1.clone();
        assert!(told.starts_with("It is on its way to the agent"), "{told}");
        assert_eq!(last_delivery(&harness, 1), waiting);
        assert_eq!(last_delivery(&harness, 2), cancelled);
    }

    // Each stops waiting with its own receipt.
    *agy_gate.0.lock().unwrap() = true;
    agy_gate.1.notify_all();
    let deadline = Instant::now() + wait;
    while !router.sending.is_empty() {
        assert!(Instant::now() < deadline, "the sends never settled");
        let seen = inbox.generation();
        router.tick().unwrap();
        inbox.wait(seen, Duration::from_millis(20));
    }
    let delivered = server.lock().unwrap().delivered.clone();
    let texts: Vec<_> = delivered.iter().map(|(_, text)| text.as_str()).collect();
    let sent: &[&str] = match second {
        Second::Cancelled | Second::Refused => &["first"],
        Second::Goes | Second::Photo => &["first", "second"],
    };
    assert_eq!(texts, sent);
    assert_eq!(last_delivery(&harness, 1), None);
    assert_eq!(last_delivery(&harness, 2), cancelled);
    assert!(router.state.held_inputs.is_empty());
}

/// In the owner's Telegram or app, `/stop` ends the agent past a send that is
/// still confirming: what waited behind it is dropped, and the send's own
/// outcome still shows on its message.
#[test]
fn a_stop_ends_the_agent_past_a_send_still_confirming() {
    for fails in [false, true] {
        let dir = TempDir::new().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let sock = dir.path().join("control.sock");
        let TestServer {
            state: server,
            agy_started,
            agy_gate,
        } = spawn_server(&sock, fails);
        let harness = Arc::new(Mutex::new(Harness {
            telegram: true,
            ..Harness::default()
        }));
        let mut router = Router::open(
            dir.path().join("state.json"),
            Backend::Client(Arc::new(Client::connect(&sock, "test").unwrap())),
            Box::new(FakeTransport(harness.clone())),
            false,
            Arc::new(AtomicBool::new(false)),
            None,
        )
        .unwrap();
        let inbox = Arc::new(crate::inbox::Inbox::default());
        router.set_inbox(inbox.clone());
        router.configure_harnesses(
            serde_json::from_value(harnesses_reply()["harnesses"].clone()).unwrap(),
        );
        router.send_inline_wait = Duration::from_millis(50);
        router.tick().unwrap();
        let topic = |router: &Router| {
            let mut topics = router.state.topics.iter();
            topics
                .position(|topic| topic.conversation_key == "conv-agy")
                .unwrap()
        };
        let index = topic(&router);
        let chat = router.state.topics[index].destination.clone().unwrap();
        let send = |sequence: i64, text: &str| {
            let update = (sequence, text.into(), chat.clone(), true);
            harness.lock().updates.push(update);
        };
        send(1, "slow");
        router.tick().unwrap();
        assert_eq!(agy_started.recv_timeout(DETACHED).unwrap(), "slow");
        send(2, "behind it");
        router.tick().unwrap();
        send(3, "/stop");
        let before = inbox.generation();
        router.tick().unwrap();
        assert_eq!(server.lock().unwrap().closed.len(), 1, "fails={fails}");
        let said = sent_text(&harness);
        assert!(
            said.iter()
                .any(|text| text == "The message that waited for the agent was dropped."),
            "{said:?}"
        );
        *agy_gate.0.lock().unwrap() = true;
        agy_gate.1.notify_all();
        assert_ne!(inbox.wait(before, DETACHED), before);
        router.tick().unwrap();
        router.tick().unwrap();
        let sent = server.lock().unwrap().delivered.clone();
        assert_eq!(sent.len(), usize::from(!fails), "{sent:?}");
        let unconfirmed = sent_text(&harness)
            .iter()
            .filter(|text| text.contains("couldn't confirm this reached the agent"))
            .count();
        assert_eq!(unconfirmed, usize::from(fails));
        assert!(router.sending.is_empty() && router.state.held_inputs.is_empty());
        assert!(router.state.topics[index].pending.is_none());
    }
}

/// A message sent after a stop, while an earlier one is still confirming, is
/// not for the stopped agent: it restores the conversation.
#[test]
fn a_message_after_a_stop_does_not_wait_behind_a_send_still_confirming() {
    for typed in [true, false] {
        let dir = TempDir::new().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let sock = dir.path().join("control.sock");
        let TestServer {
            state: server,
            agy_started,
            agy_gate,
        } = spawn_server(&sock, false);
        let harness = Arc::new(Mutex::new(Harness {
            telegram: true,
            ..Harness::default()
        }));
        let mut router = Router::open(
            dir.path().join("state.json"),
            Backend::Client(Arc::new(Client::connect(&sock, "test").unwrap())),
            Box::new(FakeTransport(harness.clone())),
            false,
            Arc::new(AtomicBool::new(false)),
            None,
        )
        .unwrap();
        let inbox = Arc::new(crate::inbox::Inbox::default());
        router.set_inbox(inbox.clone());
        router.configure_harnesses(
            serde_json::from_value(harnesses_reply()["harnesses"].clone()).unwrap(),
        );
        router.send_inline_wait = Duration::from_millis(50);
        router.tick().unwrap();
        let chat = router
            .state
            .topics
            .iter()
            .find(|topic| topic.conversation_key == "conv-agy")
            .and_then(|topic| topic.destination.clone())
            .unwrap();
        let send = |sequence: i64, text: &str| {
            let update = (sequence, text.into(), chat.clone(), true);
            harness.lock().updates.push(update);
        };
        send(1, "slow");
        router.tick().unwrap();
        assert_eq!(agy_started.recv_timeout(DETACHED).unwrap(), "slow");
        if typed {
            send(2, "/stop");
            router.tick().unwrap();
        } else {
            server.lock().unwrap().agy_stopping = true;
        }
        let resumed_gate = server.lock().unwrap().resumed_gate.clone();
        *resumed_gate.0.lock().unwrap() = false;
        send(3, "after");
        router.tick().unwrap();
        if !typed {
            assert_eq!(router.held_prompts["conv-agy"].len(), 1);
            server.lock().unwrap().agy_gone = true;
            router.tick().unwrap();
            router.tick().unwrap();
        }
        // The first is still confirming.
        assert_eq!(
            agy_started.recv_timeout(DETACHED).unwrap(),
            "after",
            "typed={typed} {:?}",
            sent_text(&harness)
        );
        // What waits behind the new send stays behind it, not the stopped one.
        for (sequence, text) in [(4, "two"), (5, "three"), (6, "four")] {
            send(sequence, text);
        }
        router.tick().unwrap();
        let settle = |router: &mut Router, left: usize| {
            let deadline = Instant::now() + DETACHED;
            while router.sending.len() > left && Instant::now() < deadline {
                let seen = inbox.generation();
                router.tick().unwrap();
                if router.sending.len() > left {
                    inbox.wait(seen, Duration::from_millis(100));
                }
            }
            assert_eq!(router.sending.len(), left);
        };
        *resumed_gate.0.lock().unwrap() = true;
        resumed_gate.1.notify_all();
        settle(&mut router, 1);
        *agy_gate.0.lock().unwrap() = true;
        agy_gate.1.notify_all();
        settle(&mut router, 0);
        assert!(router.held_prompts.is_empty());
        let delivered = server.lock().unwrap().delivered.clone();
        let delivered: Vec<_> = delivered.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(
            delivered,
            ["after", "two", "three", "four", "slow"],
            "typed={typed}"
        );
        let said = sent_text(&harness);
        assert!(
            !said.iter().any(|text| text.contains("dropped")),
            "{said:?}"
        );
    }
}

/// The state folder, the worker, the transport, what wakes the router, and the router.
type Settling = (
    TempDir,
    Arc<std::sync::Mutex<ServerState>>,
    Arc<Mutex<Harness>>,
    Arc<crate::inbox::Inbox>,
    Router,
);

/// A router with a chat of Claude's and one of agy's, whose sends go at once.
fn settling_claude() -> Settling {
    let dir = TempDir::new().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let sock = dir.path().join("control.sock");
    let TestServer {
        state: server,
        agy_gate,
        ..
    } = spawn_server(&sock, false);
    *agy_gate.0.lock().unwrap() = true;
    let harness = Arc::new(Mutex::new(Harness::default()));
    let mut router = Router::open(
        dir.path().join("state.json"),
        Backend::Client(Arc::new(Client::connect(&sock, "test").unwrap())),
        Box::new(FakeTransport(harness.clone())),
        false,
        Arc::new(AtomicBool::new(false)),
        None,
    )
    .unwrap();
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    router.configure_harnesses(
        serde_json::from_value(harnesses_reply()["harnesses"].clone()).unwrap(),
    );
    router.tick().unwrap();
    (dir, server, harness, inbox, router)
}

fn chat(router: &Router, conversation: &str) -> Destination {
    let mut topics = router.state.topics.iter();
    let topic = topics.find(|topic| topic.conversation_key == conversation);
    topic.unwrap().destination.clone().unwrap()
}

/// Ticks until no send is on its way.
fn settle(router: &mut Router, inbox: &crate::inbox::Inbox) {
    let until = Instant::now() + Duration::from_secs(20);
    while !router.sending.is_empty() {
        assert!(Instant::now() < until, "a send never settled");
        let seen = inbox.generation();
        inbox.wait(seen, Duration::from_millis(20));
        router.tick().unwrap();
    }
}

#[test]
fn a_prompt_to_an_agent_still_settling_goes_once_it_can_and_holds_up_its_chat_alone() {
    let (_dir, server, harness, inbox, mut router) = settling_claude();
    let (claude, agy) = (chat(&router, "conv-claude"), chat(&router, "conv-agy"));
    // Never settled until this says so, however slow the host.
    server.lock().unwrap().claude_settling = usize::MAX;
    harness.lock().updates.extend([
        (1, "first claude".into(), claude.clone(), true),
        (2, "second claude".into(), claude.clone(), true),
        (3, "for agy".into(), agy, true),
    ]);
    router.tick().unwrap();
    // The first is on its way, the second behind it, and agy's went.
    assert_eq!(router.sending.len(), 1);
    assert_eq!(router.sending[0].held.len(), 1);
    let texts = |server: &std::sync::Mutex<ServerState>| -> Vec<String> {
        let server = server.lock().unwrap();
        server.delivered.iter().map(|sent| sent.1.clone()).collect()
    };
    assert_eq!(texts(&server), ["for agy"]);
    // Its /stop waits for neither.
    harness
        .lock()
        .updates
        .push((4, "/stop".into(), claude, true));
    router.tick().unwrap();
    assert_eq!(server.lock().unwrap().interrupted.len(), 0, "idle");
    assert_eq!(router.sending[0].held.len(), 1, "/stop is not held");
    server.lock().unwrap().claude_settling = 0;
    settle(&mut router, &inbox);
    assert_eq!(texts(&server), ["for agy", "first claude", "second claude"]);
}

#[test]
fn a_prompt_to_an_agent_that_never_settles_is_refused_and_leaves_its_chat_open() {
    let instance = vendetta_instance::Instance::new("never-settles");
    instance.set_var("VENDETTA_TEST_NATIVE_READY_MS", "50");
    instance.set_var("VENDETTA_TEST_NATIVE_AGAIN_MS", "10");
    let _entered = instance.enter();
    let (_dir, server, harness, inbox, mut router) = settling_claude();
    let claude = chat(&router, "conv-claude");
    server.lock().unwrap().claude_settling = usize::MAX;
    harness
        .lock()
        .updates
        .push((1, "refused".into(), claude.clone(), true));
    router.tick().unwrap();
    settle(&mut router, &inbox);
    let why = vendetta_protocol::InputBlockReason::NativeInspection.message();
    let told = sent_texts(&harness);
    let told = told.iter().filter(|text| text.contains(why));
    assert_eq!(told.count(), 1);
    server.lock().unwrap().claude_settling = 0;
    harness
        .lock()
        .updates
        .push((2, "next".into(), claude, true));
    router.tick().unwrap();
    let delivered = server.lock().unwrap().delivered.clone();
    assert_eq!(delivered, [("claude-1".to_owned(), "next".to_owned())]);
}
