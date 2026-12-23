//! Off-thread typed `send_message` in the chat router: a slow agy send
//! (confirm + clear_prompt, or waiting on the pane typing lock) never blocks
//! other chats on the router's thread, keeps per-chat message order, and keeps
//! confirmation and restart recovery intact.

use super::question_menus::{last_delivery, press_cancel};
use super::*;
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
    agy_state: String,
    delivered: Vec<(String, String)>,
    interrupted: Vec<(usize, String)>,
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
                let agy_state = shared.lock().unwrap().agy_state.clone();
                Ok(json!({
                    "agents": [
                        agy_with_state(&format!("agy-{conn_id}"), "conv-agy", "proc-agy", &agy_state),
                        claude_agent(&format!("claude-{conn_id}"), "conv-claude", "proc-claude"),
                    ]
                }))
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
                "images_supported": false,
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
            "list_history" => Ok(json!({"entries": []})),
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
            "send_message" => {
                let target = params["id"].as_str().unwrap_or_default().to_owned();
                let text = params["text"].as_str().unwrap_or_default().to_owned();
                if target.starts_with("agy-") {
                    let (started, gate, fail) = {
                        let s = shared.lock().unwrap();
                        (s.agy_started.clone(), s.agy_gate.clone(), s.agy_fail)
                    };
                    let _ = started.send(text.clone());
                    let (open, cv) = &*gate;
                    let mut guard = open.lock().unwrap();
                    while !*guard {
                        guard = cv.wait(guard).unwrap();
                    }
                    if fail {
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
                    shared
                        .lock()
                        .unwrap()
                        .delivered
                        .push((target.clone(), text));
                    Ok(json!({"id": target, "submitted": true, "completed": false}))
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
        agy_state: "idle".into(),
        delivered: Vec::new(),
        interrupted: Vec::new(),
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
    held_behind_a_send(false);
}

#[test]
fn a_held_message_behind_a_send_on_its_way_is_cancelled_and_never_sent() {
    held_behind_a_send(true);
}

/// Two messages waited for the agent to exit: the first is still on its way
/// off the router's thread, so the second, behind it, still shows waiting,
/// and goes after it unless the owner cancels it.
fn held_behind_a_send(cancel: bool) {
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
    harness.lock().holds_behind_questions = true;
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
    router.configure_harnesses(
        serde_json::from_value(harnesses_reply()["harnesses"].clone()).unwrap(),
    );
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
        press_cancel(&harness, 3, destination.clone(), 2);
        // Too late for the one on its way.
        press_cancel(&harness, 4, destination, 1);
        router.tick().unwrap();
        let told = harness.lock().callbacks.last().unwrap().1.clone();
        assert_eq!(told, "It already went to the agent.");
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
    let sent: &[&str] = if cancel {
        &["first"]
    } else {
        &["first", "second"]
    };
    assert_eq!(texts, sent);
    assert_eq!(last_delivery(&harness, 1), None);
    assert_eq!(last_delivery(&harness, 2), cancelled);
    assert!(router.state.held_inputs.is_empty());
}
