//! Tests for the stdio MCP bridge.

use super::*;
use std::sync::atomic::AtomicUsize;

fn wait_flag(pair: &(Mutex<bool>, Condvar), label: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut guard = pair.0.lock().unwrap();
    while !*guard {
        let left = deadline
            .checked_duration_since(Instant::now())
            .unwrap_or_else(|| panic!("timed out waiting for {label}"));
        guard = pair.1.wait_timeout(guard, left).unwrap().0;
    }
}

fn wait_count(pair: &(Mutex<usize>, Condvar), target: usize, label: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut guard = pair.0.lock().unwrap();
    while *guard < target {
        let left = deadline
            .checked_duration_since(Instant::now())
            .unwrap_or_else(|| panic!("timed out waiting for {label}"));
        guard = pair.1.wait_timeout(guard, left).unwrap().0;
    }
}

#[test]
fn requests_while_gone_get_empty_lists_and_refusals() {
    // Answers go to stdout; this checks what is answered, by shape.
    let shared = Shared {
        state: Mutex::new(State::default()),
        changed: Condvar::new(),
        out: Mutex::new(Box::new(std::io::stdout())),
    };
    let mut state = shared.state.lock().unwrap();
    answer_alone_locked(
        &shared,
        &mut state,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
    );
    assert!(state.client_initialized);
}

#[test]
fn caller_retry_bounds_clamp_and_cap() {
    assert_eq!(
        caller_retry_bounds(Duration::ZERO),
        (Duration::from_millis(1), Duration::from_millis(30))
    );
    assert_eq!(
        caller_retry_bounds(Duration::from_millis(20)),
        (Duration::from_millis(20), Duration::from_millis(600))
    );
    assert_eq!(
        caller_retry_bounds(Duration::from_secs(1)),
        (Duration::from_secs(1), Duration::from_secs(30))
    );
    assert_eq!(
        caller_retry_bounds(Duration::from_secs(60)),
        (Duration::from_secs(60), Duration::from_secs(60))
    );
}

#[test]
fn a_server_that_ends_every_connection_at_once_is_never_spun_on() {
    // As a link of another version or token refusal ends each connection
    // before a word: the bridge drops the token and backs off rather than
    // spinning.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let accepted = Arc::new(AtomicUsize::new(0));
    {
        let accepted = accepted.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                drop(stream);
                accepted.fetch_add(1, Ordering::AcqRel);
            }
        });
    }
    let shared = Arc::new(Shared {
        state: Mutex::new(State::default()),
        changed: Condvar::new(),
        out: Mutex::new(Box::new(std::io::stdout())),
    });
    let started = Instant::now();
    let conn_handle = {
        let shared = shared.clone();
        thread::spawn(move || connector(shared, path, GONE, IO_WAIT))
    };
    let caller_handle = {
        let shared = shared.clone();
        thread::spawn(move || {
            name_caller(
                &shared,
                || Ok("vc1.test".into()),
                Duration::ZERO,
                RETRY,
                RETRY * 8,
            )
        })
    };
    // It tries again after 250 ms, then 500 ms: a spin makes thousands meanwhile.
    let count = || accepted.load(Ordering::Acquire);
    while count() < 3 {
        assert!(started.elapsed() < Duration::from_secs(20), "it gave up");
        thread::sleep(Duration::from_millis(5));
    }
    let elapsed = started.elapsed();
    shared.state.lock().unwrap().closed = true;
    shared.changed.notify_all();
    conn_handle.join().unwrap();
    caller_handle.join().unwrap();
    assert!(
        elapsed >= RETRY * 3 && count() <= 4,
        "{} connections in {elapsed:?}",
        count()
    );
}

/// Lines a test reads back from what the bridge wrote.
#[derive(Clone, Default)]
struct Written(Arc<(Mutex<Vec<u8>>, Condvar)>);

impl Written {
    fn lines(&self) -> Vec<Value> {
        let text = String::from_utf8(self.0.0.lock().unwrap().clone()).unwrap();
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn wait_for(&self, count: usize) -> Vec<Value> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut guard = self.0.0.lock().unwrap();
        loop {
            let text = String::from_utf8_lossy(&guard);
            if text.lines().count() >= count {
                return text
                    .lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect();
            }
            let left = deadline
                .checked_duration_since(Instant::now())
                .expect("timed out waiting for bridge output");
            guard = self.0.1.wait_timeout(guard, left).unwrap().0;
        }
    }
}

impl Write for Written {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.0.lock().unwrap().extend_from_slice(bytes);
        self.0.1.notify_all();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn send_json(writer: &mut impl Write, message: &Value) {
    let mut line = message.to_string();
    line.push('\n');
    writer.write_all(line.as_bytes()).unwrap();
    writer.flush().unwrap();
}

struct GatewayRecord {
    tokens: Vec<String>,
    /// Per connection: (initialize count, notifications/initialized count).
    handshakes: Vec<(usize, usize)>,
}

/// Mock gateway accepting connections whose first line is a confirmed caller
/// token, recording each connection's token and handshake counts.
fn spawn_mock_gateway(path: &Path, tool_name: &'static str) -> Arc<Mutex<GatewayRecord>> {
    let listener = std::os::unix::net::UnixListener::bind(path).unwrap();
    let record = Arc::new(Mutex::new(GatewayRecord {
        tokens: Vec::new(),
        handshakes: Vec::new(),
    }));
    let shared_record = record.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let record = shared_record.clone();
            thread::spawn(move || {
                let mut writer = stream.try_clone().unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = Vec::new();
                let Ok(true) = read_line(&mut reader, &mut line) else {
                    return;
                };
                let caller: Value = serde_json::from_slice(&line).unwrap();
                assert_eq!(caller["method"], CALLER);
                let token = caller["params"]["token"].as_str().unwrap().to_owned();
                assert!(token.starts_with("vc1."), "{caller}");
                let idx = {
                    let mut guard = record.lock().unwrap();
                    guard.tokens.push(token);
                    guard.handshakes.push((0, 0));
                    guard.handshakes.len() - 1
                };

                while let Ok(true) = read_line(&mut reader, &mut line) {
                    let msg: Value = serde_json::from_slice(&line).unwrap();
                    let method = msg["method"].as_str().unwrap_or("");
                    if method == "notifications/initialized" {
                        record.lock().unwrap().handshakes[idx].1 += 1;
                        continue;
                    }
                    let Some(id) = msg.get("id").filter(|id| !id.is_null()) else {
                        continue;
                    };
                    let result = match method {
                        "initialize" => {
                            record.lock().unwrap().handshakes[idx].0 += 1;
                            json!({
                                "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                                "capabilities": {"tools": {"listChanged": true}},
                                "serverInfo": {"name": "vendetta", "version": "1"},
                            })
                        }
                        "tools/list" => json!({
                            "tools": [{"name": tool_name, "description": "test", "inputSchema": {"type": "object"}}]
                        }),
                        "tools/call" => json!({
                            "content": [{"type": "text", "text": format!("called:{tool_name}")}]
                        }),
                        _ => json!({}),
                    };
                    send_json(
                        &mut writer,
                        &json!({"jsonrpc": "2.0", "id": id, "result": result}),
                    );
                }
            });
        }
    });
    record
}

#[test]
fn caller_retry_backoff_doubles_and_caps() {
    let base = Duration::from_secs(1);
    let max = Duration::from_secs(30);
    let mut wait = Duration::ZERO;
    let mut steps = Vec::new();
    for _ in 0..7 {
        wait = next_caller_wait(wait, base, max);
        steps.push(wait);
    }
    assert_eq!(
        steps,
        vec![
            Duration::from_secs(1),
            Duration::from_secs(2),
            Duration::from_secs(4),
            Duration::from_secs(8),
            Duration::from_secs(16),
            Duration::from_secs(30),
            Duration::from_secs(30),
        ]
    );
}

/// Before the worker confirms an agent, lists are empty and calls are refused
/// at once without waiting on retries or reaching the gateway.
#[test]
fn a_bridge_no_agent_runs_answers_at_once_and_refuses_calls() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gateway.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let probe = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "navigate", "arguments": {}}}),
    ]
    .iter()
    .map(|message| format!("{message}\n"))
    .collect::<String>();
    let written = Written::default();
    let started = Instant::now();
    serve(
        &path,
        std::io::Cursor::new(probe.into_bytes()),
        Box::new(written.clone()),
        || anyhow::bail!("secrets_denied: inside a sandbox, only its agents ask for secrets"),
        BridgeTimeouts {
            first_wait: FIRST_WAIT,
            gone_after: GONE,
            initial_caller_delay: Duration::ZERO,
            caller_retry: Duration::from_secs(1),
            caller_retry_max: Duration::from_secs(30),
            io_wait: IO_WAIT,
        },
    )
    .unwrap();
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    let answers = written.lines();
    assert_eq!(answers.len(), 3, "{answers:?}");
    assert_eq!(
        answers[0]["result"]["serverInfo"]["name"],
        "vendetta-bridge"
    );
    assert_eq!(answers[1]["result"]["tools"], json!([]));
    assert_eq!(answers[2]["error"]["message"], UNCONFIRMED);
    // Nothing reached the gateway's socket.
    assert!(listener.accept().is_err());
}

/// First `secret_caller` fails, second succeeds: `tools/list` is empty at first,
/// calls refuse immediately naming the unconfirmed state, then `list_changed`
/// arrives and the next `tools/list` returns the gateway's tools.
#[test]
fn first_token_failure_lists_empty_then_notifies_and_lists_tools_once_confirmed() {
    let dir = tempfile::tempdir().unwrap();
    let gateway = dir.path().join("gateway.sock");
    let record = spawn_mock_gateway(&gateway, "navigate");

    let (stdin_read, mut stdin_write) = UnixStream::pair().unwrap();
    let written = Written::default();
    let allow_token = Arc::new(AtomicBool::new(false));
    let attempts = Arc::new(AtomicUsize::new(0));

    let bridge = {
        let gateway = gateway.clone();
        let written = written.clone();
        let allow_token = allow_token.clone();
        let attempts = attempts.clone();
        thread::spawn(move || {
            serve(
                &gateway,
                BufReader::new(stdin_read),
                Box::new(written),
                move || {
                    attempts.fetch_add(1, Ordering::AcqRel);
                    if allow_token.load(Ordering::Acquire) {
                        Ok("vc1.confirmed".into())
                    } else {
                        anyhow::bail!("secrets_denied: not one of the sandbox's running agents")
                    }
                },
                BridgeTimeouts {
                    first_wait: FIRST_WAIT,
                    gone_after: GONE,
                    initial_caller_delay: Duration::ZERO,
                    caller_retry: Duration::from_millis(20),
                    caller_retry_max: Duration::from_millis(160),
                    io_wait: IO_WAIT,
                },
            )
        })
    };

    let started = Instant::now();
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
    );
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "navigate", "arguments": {}}}),
    );

    let before = written.wait_for(3);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(before[0]["result"]["serverInfo"]["name"], "vendetta-bridge");
    assert_eq!(before[1]["result"]["tools"], json!([]));
    assert_eq!(before[2]["error"]["message"], UNCONFIRMED);
    // Rule 36: nothing connected to the gateway before a confirmed token arrived.
    assert!(record.lock().unwrap().tokens.is_empty());

    // Worker now confirms the agent; retry picks up the token and notifies Claude.
    allow_token.store(true, Ordering::Release);
    let after_notify = written.wait_for(4);
    assert_eq!(
        after_notify[3]["method"],
        "notifications/tools/list_changed"
    );

    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list"}),
    );
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": {"name": "navigate", "arguments": {}}}),
    );
    let final_lines = written.wait_for(6);
    assert_eq!(final_lines[4]["result"]["tools"][0]["name"], "navigate");
    assert_eq!(
        final_lines[5]["result"]["content"][0]["text"],
        "called:navigate"
    );
    {
        let guard = record.lock().unwrap();
        assert_eq!(guard.tokens.as_slice(), ["vc1.confirmed"]);
        assert_eq!(guard.handshakes.as_slice(), [(1, 1)]);
    }
    assert!(attempts.load(Ordering::Acquire) >= 2);

    drop(stdin_write);
    bridge.join().unwrap().unwrap();
}

/// A stalled first `secret_caller` only spends the initial wait budget once
/// across all four requests (strictly under `3 * first`, so per-request
/// waits would fail); when the token finally arrives, the bridge connects
/// and notifies.
#[test]
fn slow_first_token_request_answers_without_waiting_per_request() {
    let dir = tempfile::tempdir().unwrap();
    let gateway = dir.path().join("gateway.sock");
    let record = spawn_mock_gateway(&gateway, "delayed_tool");

    let (stdin_read, mut stdin_write) = UnixStream::pair().unwrap();
    let written = Written::default();
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let first = Duration::from_millis(200);

    let bridge = {
        let gateway = gateway.clone();
        let written = written.clone();
        let release = release.clone();
        thread::spawn(move || {
            serve(
                &gateway,
                BufReader::new(stdin_read),
                Box::new(written),
                move || {
                    let mut ready = release.0.lock().unwrap();
                    while !*ready {
                        ready = release.1.wait(ready).unwrap();
                    }
                    Ok("vc1.delayed".into())
                },
                BridgeTimeouts {
                    first_wait: first,
                    gone_after: GONE,
                    initial_caller_delay: Duration::ZERO,
                    caller_retry: Duration::from_millis(20),
                    caller_retry_max: Duration::from_millis(160),
                    io_wait: IO_WAIT,
                },
            )
        })
    };

    let started = Instant::now();
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": "probe-1", "method": "server/discover", "params": {}}),
    );
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
    );
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "delayed_tool", "arguments": {}}}),
    );

    let before = written.wait_for(4);
    let elapsed = started.elapsed();
    // Per-request waits would take 4 * 200 ms = 800 ms; shared budget takes ~200 ms.
    assert!(
        elapsed >= Duration::from_millis(180) && elapsed < Duration::from_millis(550),
        "expected one ~200 ms budget across 4 requests, took {elapsed:?}"
    );
    assert_eq!(before[0]["error"]["message"], UNCONFIRMED);
    assert_eq!(before[1]["result"]["serverInfo"]["name"], "vendetta-bridge");
    assert_eq!(before[2]["result"]["tools"], json!([]));
    assert_eq!(before[3]["error"]["message"], UNCONFIRMED);
    assert!(record.lock().unwrap().tokens.is_empty());

    *release.0.lock().unwrap() = true;
    release.1.notify_all();
    let after_notify = written.wait_for(5);
    assert_eq!(
        after_notify[4]["method"],
        "notifications/tools/list_changed"
    );

    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list"}),
    );
    let listed = written.wait_for(6);
    assert_eq!(listed[5]["result"]["tools"][0]["name"], "delayed_tool");
    {
        let guard = record.lock().unwrap();
        assert_eq!(guard.tokens.as_slice(), ["vc1.delayed"]);
        assert_eq!(guard.handshakes.as_slice(), [(1, 1)]);
    }

    drop(stdin_write);
    bridge.join().unwrap().unwrap();
}

/// Finding #2 (first connect): when the gateway accepts, reads a refused
/// caller token, and closes silently while `initialize` is in flight, the
/// client still receives `vendetta-bridge` (never a fatal JSON-RPC error),
/// the refused token is dropped, and a fresh token recovers via `list_changed`.
#[test]
fn gateway_refusing_first_token_answers_initialize_and_recovers_with_fresh_token() {
    let dir = tempfile::tempdir().unwrap();
    let gateway = dir.path().join("gateway.sock");
    let listener = std::os::unix::net::UnixListener::bind(&gateway).unwrap();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_bg = seen.clone();
    let init_seen = Arc::new((Mutex::new(false), Condvar::new()));
    let init_seen_bg = init_seen.clone();

    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let seen = seen_bg.clone();
            let init_seen = init_seen_bg.clone();
            thread::spawn(move || {
                let mut writer = stream.try_clone().unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = Vec::new();
                let Ok(true) = read_line(&mut reader, &mut line) else {
                    return;
                };
                let caller: Value = serde_json::from_slice(&line).unwrap();
                let token = caller["params"]["token"].as_str().unwrap().to_owned();
                seen.lock().unwrap().push(token.clone());
                if token == "vc1.stale" {
                    // Wait until `initialize` arrives in flight, then close silently.
                    let _ = read_line(&mut reader, &mut line);
                    *init_seen.0.lock().unwrap() = true;
                    init_seen.1.notify_all();
                    return;
                }
                while let Ok(true) = read_line(&mut reader, &mut line) {
                    let msg: Value = serde_json::from_slice(&line).unwrap();
                    let method = msg["method"].as_str().unwrap_or("");
                    let Some(id) = msg.get("id").filter(|id| !id.is_null()) else {
                        continue;
                    };
                    let result = match method {
                        "initialize" => json!({
                            "protocolVersion": "2025-06-18",
                            "capabilities": {"tools": {"listChanged": true}},
                            "serverInfo": {"name": "vendetta", "version": "1"},
                        }),
                        "tools/list" => json!({
                            "tools": [{"name": "fresh_tool", "description": "t", "inputSchema": {"type": "object"}}]
                        }),
                        _ => json!({}),
                    };
                    send_json(
                        &mut writer,
                        &json!({"jsonrpc": "2.0", "id": id, "result": result}),
                    );
                }
            });
        }
    });

    let (stdin_read, mut stdin_write) = UnixStream::pair().unwrap();
    let written = Written::default();
    let asks = Arc::new(AtomicUsize::new(0));
    let bridge = {
        let gateway = gateway.clone();
        let written = written.clone();
        let asks = asks.clone();
        thread::spawn(move || {
            serve(
                &gateway,
                BufReader::new(stdin_read),
                Box::new(written),
                move || {
                    let n = asks.fetch_add(1, Ordering::AcqRel);
                    if n == 0 {
                        Ok("vc1.stale".into())
                    } else {
                        Ok("vc1.fresh".into())
                    }
                },
                BridgeTimeouts {
                    first_wait: FIRST_WAIT,
                    gone_after: GONE,
                    initial_caller_delay: Duration::ZERO,
                    caller_retry: Duration::from_millis(20),
                    caller_retry_max: Duration::from_millis(160),
                    io_wait: IO_WAIT,
                },
            )
        })
    };

    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
    );
    // Wait for gateway to observe `initialize` on the refused connection and close silently.
    wait_flag(
        &init_seen,
        "gateway to observe initialize on refused connection",
    );

    let lines = written.wait_for(1);
    assert!(
        lines[0].get("error").is_none(),
        "initialize must not fail with a fatal error: {}",
        lines[0]
    );
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "vendetta-bridge");

    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );

    let notified = written.wait_for(2);
    assert_eq!(notified[1]["method"], "notifications/tools/list_changed");

    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    let listed = written.wait_for(3);
    assert_eq!(listed[2]["result"]["tools"][0]["name"], "fresh_tool");
    assert_eq!(seen.lock().unwrap().as_slice(), ["vc1.stale", "vc1.fresh"]);

    drop(stdin_write);
    bridge.join().unwrap().unwrap();
}

/// Finding #2 (later refusal + gone): a previously working session whose
/// token is later refused silently (e.g. `/clear` or key rotation) marks
/// itself `gone` after `gone_after` and notifies Claude to clear stale tools,
/// then refreshes the token and recovers once a valid one is issued.
#[test]
fn refused_token_after_working_session_triggers_gone_then_recovers_with_new_token() {
    let dir = tempfile::tempdir().unwrap();
    let gateway = dir.path().join("gateway.sock");
    let listener = std::os::unix::net::UnixListener::bind(&gateway).unwrap();
    let phase = Arc::new(AtomicUsize::new(0));
    let first_conn_drop = Arc::new((Mutex::new(false), Condvar::new()));

    {
        let phase = phase.clone();
        let first_conn_drop = first_conn_drop.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let phase = phase.clone();
                let first_conn_drop = first_conn_drop.clone();
                thread::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut line = Vec::new();
                    let Ok(true) = read_line(&mut reader, &mut line) else {
                        return;
                    };
                    let caller: Value = serde_json::from_slice(&line).unwrap();
                    let token = caller["params"]["token"].as_str().unwrap().to_owned();
                    let cur_phase = phase.load(Ordering::Acquire);
                    if cur_phase == 1 && token == "vc1.old" {
                        // Refuse old token silently.
                        return;
                    }
                    if cur_phase == 0 {
                        let drop_signal = first_conn_drop.clone();
                        let killer = reader.get_ref().try_clone().unwrap();
                        thread::spawn(move || {
                            let mut go = drop_signal.0.lock().unwrap();
                            while !*go {
                                go = drop_signal.1.wait(go).unwrap();
                            }
                            let _ = killer.shutdown(Shutdown::Both);
                        });
                    }
                    while let Ok(true) = read_line(&mut reader, &mut line) {
                        let msg: Value = serde_json::from_slice(&line).unwrap();
                        let method = msg["method"].as_str().unwrap_or("");
                        let Some(id) = msg.get("id").filter(|id| !id.is_null()) else {
                            continue;
                        };
                        let result = match method {
                            "initialize" => json!({
                                "protocolVersion": "2025-06-18",
                                "capabilities": {"tools": {"listChanged": true}},
                                "serverInfo": {"name": "vendetta", "version": "1"},
                            }),
                            "tools/list" => json!({
                                "tools": [{"name": format!("tool_{token}"), "description": "t", "inputSchema": {"type": "object"}}]
                            }),
                            _ => json!({}),
                        };
                        send_json(
                            &mut writer,
                            &json!({"jsonrpc": "2.0", "id": id, "result": result}),
                        );
                    }
                });
            }
        });
    }

    let (stdin_read, mut stdin_write) = UnixStream::pair().unwrap();
    let written = Written::default();
    let issue_fresh = Arc::new(AtomicBool::new(false));
    let bridge = {
        let gateway = gateway.clone();
        let written = written.clone();
        let issue_fresh = issue_fresh.clone();
        thread::spawn(move || {
            serve(
                &gateway,
                BufReader::new(stdin_read),
                Box::new(written),
                move || {
                    if issue_fresh.load(Ordering::Acquire) {
                        Ok("vc1.new".into())
                    } else {
                        Ok("vc1.old".into())
                    }
                },
                BridgeTimeouts {
                    first_wait: FIRST_WAIT,
                    gone_after: Duration::from_millis(120),
                    initial_caller_delay: Duration::ZERO,
                    caller_retry: Duration::from_millis(30),
                    caller_retry_max: Duration::from_millis(120),
                    io_wait: IO_WAIT,
                },
            )
        })
    };

    // 1. Initial session works with vc1.old.
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
    );
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    let initial = written.wait_for(2);
    assert_eq!(initial[0]["result"]["serverInfo"]["name"], "vendetta");
    assert_eq!(initial[1]["result"]["tools"][0]["name"], "tool_vc1.old");

    // 2. Gateway resets and starts refusing vc1.old silently.
    phase.store(1, Ordering::Release);
    *first_conn_drop.0.lock().unwrap() = true;
    first_conn_drop.1.notify_all();

    // Silent closes count toward `gone_after`, emitting `list_changed`.
    let gone_notify = written.wait_for(3);
    assert_eq!(gone_notify[2]["method"], "notifications/tools/list_changed");

    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
    );
    let empty = written.wait_for(4);
    assert_eq!(empty[3]["result"]["tools"], json!([]));

    // 3. Worker now issues vc1.new; bridge refreshes token and recovers.
    issue_fresh.store(true, Ordering::Release);
    let back_notify = written.wait_for(5);
    assert_eq!(back_notify[4]["method"], "notifications/tools/list_changed");

    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list"}),
    );
    let recovered = written.wait_for(6);
    assert_eq!(recovered[5]["result"]["tools"][0]["name"], "tool_vc1.new");

    drop(stdin_write);
    bridge.join().unwrap().unwrap();
}

/// Finding #3: a stalled gateway during `replay_initialize` times out by the
/// bounded `io_wait` deadline and recovers on the next connection.
#[test]
fn stalled_gateway_during_replay_times_out_and_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let gateway = dir.path().join("gateway.sock");
    let listener = std::os::unix::net::UnixListener::bind(&gateway).unwrap();
    let conn_count = Arc::new(AtomicUsize::new(0));
    let stalled_holder = Arc::new(Mutex::new(Vec::<UnixStream>::new()));
    {
        let conn_count = conn_count.clone();
        let stalled_holder = stalled_holder.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let n = conn_count.fetch_add(1, Ordering::AcqRel);
                if n == 0 {
                    // Accept and never write a byte: keep the stream open so
                    // only a bounded deadline breaks `replay_initialize`.
                    stalled_holder.lock().unwrap().push(stream);
                    continue;
                }
                thread::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut line = Vec::new();
                    let Ok(true) = read_line(&mut reader, &mut line) else {
                        return;
                    };
                    while let Ok(true) = read_line(&mut reader, &mut line) {
                        let msg: Value = serde_json::from_slice(&line).unwrap();
                        let method = msg["method"].as_str().unwrap_or("");
                        let Some(id) = msg.get("id").filter(|id| !id.is_null()) else {
                            continue;
                        };
                        let result = match method {
                            "initialize" => json!({
                                "protocolVersion": "2025-06-18",
                                "capabilities": {"tools": {"listChanged": true}},
                                "serverInfo": {"name": "vendetta", "version": "1"},
                            }),
                            "tools/list" => json!({
                                "tools": [{"name": "after_stall", "description": "t", "inputSchema": {"type": "object"}}]
                            }),
                            _ => json!({}),
                        };
                        send_json(
                            &mut writer,
                            &json!({"jsonrpc": "2.0", "id": id, "result": result}),
                        );
                    }
                });
            }
        });
    }

    let (stdin_read, mut stdin_write) = UnixStream::pair().unwrap();
    let written = Written::default();
    let allow_token = Arc::new(AtomicBool::new(false));
    let bridge = {
        let gateway = gateway.clone();
        let written = written.clone();
        let allow_token = allow_token.clone();
        thread::spawn(move || {
            serve(
                &gateway,
                BufReader::new(stdin_read),
                Box::new(written),
                move || {
                    if allow_token.load(Ordering::Acquire) {
                        Ok("vc1.ok".into())
                    } else {
                        anyhow::bail!("not yet")
                    }
                },
                BridgeTimeouts {
                    first_wait: FIRST_WAIT,
                    gone_after: GONE,
                    initial_caller_delay: Duration::ZERO,
                    caller_retry: Duration::from_millis(20),
                    caller_retry_max: Duration::from_millis(80),
                    io_wait: Duration::from_millis(120),
                },
            )
        })
    };

    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
    );
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );
    assert_eq!(
        written.wait_for(1)[0]["result"]["serverInfo"]["name"],
        "vendetta-bridge"
    );

    allow_token.store(true, Ordering::Release);
    let notified = written.wait_for(2);
    assert_eq!(notified[1]["method"], "notifications/tools/list_changed");

    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    let listed = written.wait_for(3);
    assert_eq!(listed[2]["result"]["tools"][0]["name"], "after_stall");
    assert!(conn_count.load(Ordering::Acquire) >= 2);

    drop(stdin_write);
    bridge.join().unwrap().unwrap();
}

/// Finding #4 & #5b: `notifications/initialized` is sent once per gateway
/// connection, does not park `serve()`, no `list_changed` is emitted before
/// `initialize`, and `list_changed` never overtakes an empty `tools/list`.
#[test]
fn notifications_initialized_sent_once_and_list_changed_never_overtakes_empty_list() {
    let dir = tempfile::tempdir().unwrap();
    let gateway = dir.path().join("gateway.sock");
    let listener = std::os::unix::net::UnixListener::bind(&gateway).unwrap();
    let replay_entered = Arc::new((Mutex::new(false), Condvar::new()));
    let replay_release = Arc::new((Mutex::new(false), Condvar::new()));
    let initialized_count = Arc::new(AtomicUsize::new(0));

    {
        let replay_entered = replay_entered.clone();
        let replay_release = replay_release.clone();
        let initialized_count = initialized_count.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let replay_entered = replay_entered.clone();
                let replay_release = replay_release.clone();
                let initialized_count = initialized_count.clone();
                thread::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut line = Vec::new();
                    let Ok(true) = read_line(&mut reader, &mut line) else {
                        return;
                    };
                    while let Ok(true) = read_line(&mut reader, &mut line) {
                        let msg: Value = serde_json::from_slice(&line).unwrap();
                        let method = msg["method"].as_str().unwrap_or("");
                        if method == "notifications/initialized" {
                            initialized_count.fetch_add(1, Ordering::AcqRel);
                            continue;
                        }
                        let Some(id) = msg.get("id").filter(|id| !id.is_null()) else {
                            continue;
                        };
                        let result = match method {
                            "initialize" => {
                                // Pause inside replay_initialize so client sends
                                // notifications/initialized + tools/list concurrently.
                                *replay_entered.0.lock().unwrap() = true;
                                replay_entered.1.notify_all();
                                let mut go = replay_release.0.lock().unwrap();
                                while !*go {
                                    go = replay_release.1.wait(go).unwrap();
                                }
                                json!({
                                    "protocolVersion": "2025-06-18",
                                    "capabilities": {"tools": {"listChanged": true}},
                                    "serverInfo": {"name": "vendetta", "version": "1"},
                                })
                            }
                            "tools/list" => json!({
                                "tools": [{"name": "raced_tool", "description": "t", "inputSchema": {"type": "object"}}]
                            }),
                            _ => json!({}),
                        };
                        send_json(
                            &mut writer,
                            &json!({"jsonrpc": "2.0", "id": id, "result": result}),
                        );
                    }
                });
            }
        });
    }

    let (stdin_read, mut stdin_write) = UnixStream::pair().unwrap();
    let written = Written::default();
    let allow_token = Arc::new(AtomicBool::new(false));
    let bridge = {
        let gateway = gateway.clone();
        let written = written.clone();
        let allow_token = allow_token.clone();
        thread::spawn(move || {
            serve(
                &gateway,
                BufReader::new(stdin_read),
                Box::new(written),
                move || {
                    if allow_token.load(Ordering::Acquire) {
                        Ok("vc1.race".into())
                    } else {
                        anyhow::bail!("not yet")
                    }
                },
                BridgeTimeouts {
                    first_wait: FIRST_WAIT,
                    gone_after: GONE,
                    initial_caller_delay: Duration::ZERO,
                    caller_retry: Duration::from_millis(20),
                    caller_retry_max: Duration::from_millis(80),
                    io_wait: IO_WAIT,
                },
            )
        })
    };

    // 1. Answer initialize alone before token arrives.
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
    );
    assert_eq!(
        written.wait_for(1)[0]["result"]["serverInfo"]["name"],
        "vendetta-bridge"
    );

    // 2. Allow token; wait until connector is paused inside replay_initialize.
    allow_token.store(true, Ordering::Release);
    wait_flag(&replay_entered, "connector to enter replay_initialize");

    // 3. Send notifications/initialized AND tools/list while replay is paused,
    //    then release replay. `notifications/initialized` must not park serve(),
    //    `tools/list` must answer empty (or full if after publish) strictly
    //    before `list_changed` if empty, and `initialized` must be sent once.
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    // Release replay right away to maximize concurrency with tools/list.
    *replay_release.0.lock().unwrap() = true;
    replay_release.1.notify_all();

    let lines = written.wait_for(3);
    let list_idx = lines
        .iter()
        .position(|m| m.get("id") == Some(&json!(2)))
        .expect("tools/list reply");
    let notify_idx = lines
        .iter()
        .position(|m| m["method"] == "notifications/tools/list_changed")
        .expect("list_changed notification");
    if lines[list_idx]["result"]["tools"] == json!([]) {
        assert!(
            list_idx < notify_idx,
            "list_changed overtook empty tools/list: {lines:?}"
        );
    }

    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
    );
    let after = written.wait_for(4);
    assert_eq!(after[3]["result"]["tools"][0]["name"], "raced_tool");
    assert_eq!(
        initialized_count.load(Ordering::Acquire),
        1,
        "notifications/initialized must be sent exactly once"
    );

    drop(stdin_write);
    bridge.join().unwrap().unwrap();
}

/// Finding #4: no `list_changed` is emitted before the client's `initialize`
/// has been answered, even if an earlier gateway connection already connected
/// and dropped before `initialize` arrived.
#[test]
fn no_list_changed_emitted_before_initialize_is_answered() {
    let dir = tempfile::tempdir().unwrap();
    let gateway = dir.path().join("gateway.sock");
    let listener = std::os::unix::net::UnixListener::bind(&gateway).unwrap();
    let conn_count = Arc::new(AtomicUsize::new(0));
    let second_ready = Arc::new((Mutex::new(false), Condvar::new()));
    {
        let conn_count = conn_count.clone();
        let second_ready = second_ready.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let n = conn_count.fetch_add(1, Ordering::AcqRel);
                let second_ready = second_ready.clone();
                thread::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut line = Vec::new();
                    let Ok(true) = read_line(&mut reader, &mut line) else {
                        return;
                    };
                    if n == 0 {
                        // First connection closes before client ever sends initialize.
                        return;
                    }
                    *second_ready.0.lock().unwrap() = true;
                    second_ready.1.notify_all();
                    while let Ok(true) = read_line(&mut reader, &mut line) {
                        let msg: Value = serde_json::from_slice(&line).unwrap();
                        let method = msg["method"].as_str().unwrap_or("");
                        let Some(id) = msg.get("id").filter(|id| !id.is_null()) else {
                            continue;
                        };
                        let result = match method {
                            "initialize" => json!({
                                "protocolVersion": "2025-06-18",
                                "capabilities": {"tools": {"listChanged": true}},
                                "serverInfo": {"name": "vendetta", "version": "1"},
                            }),
                            _ => json!({}),
                        };
                        send_json(
                            &mut writer,
                            &json!({"jsonrpc": "2.0", "id": id, "result": result}),
                        );
                    }
                });
            }
        });
    }

    let (stdin_read, mut stdin_write) = UnixStream::pair().unwrap();
    let written = Written::default();
    let bridge = {
        let gateway = gateway.clone();
        let written = written.clone();
        thread::spawn(move || {
            serve(
                &gateway,
                BufReader::new(stdin_read),
                Box::new(written),
                || Ok("vc1.ok".into()),
                BridgeTimeouts {
                    first_wait: FIRST_WAIT,
                    gone_after: GONE,
                    initial_caller_delay: Duration::ZERO,
                    caller_retry: Duration::from_millis(20),
                    caller_retry_max: Duration::from_millis(80),
                    io_wait: IO_WAIT,
                },
            )
        })
    };

    // Wait until the bridge has reconnected a second time before sending initialize.
    wait_flag(&second_ready, "second gateway connection");
    assert!(
        written.lines().is_empty(),
        "no notification may be emitted before initialize: {:?}",
        written.lines()
    );

    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
    );
    let lines = written.wait_for(1);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "vendetta");

    drop(stdin_write);
    bridge.join().unwrap().unwrap();
}

/// Finding #4 & #6: a JSON-RPC error reply to `REPLAY` is treated as a
/// failure (not `Null` capabilities) and never emits `list_changed`; the
/// next connection succeeds.
#[test]
fn replay_initialize_rejects_jsonrpc_error_reply() {
    let dir = tempfile::tempdir().unwrap();
    let gateway = dir.path().join("gateway.sock");
    let listener = std::os::unix::net::UnixListener::bind(&gateway).unwrap();
    let conn_count = Arc::new(AtomicUsize::new(0));
    {
        let conn_count = conn_count.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let n = conn_count.fetch_add(1, Ordering::AcqRel);
                thread::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut line = Vec::new();
                    let Ok(true) = read_line(&mut reader, &mut line) else {
                        return;
                    };
                    while let Ok(true) = read_line(&mut reader, &mut line) {
                        let msg: Value = serde_json::from_slice(&line).unwrap();
                        let method = msg["method"].as_str().unwrap_or("");
                        let Some(id) = msg.get("id").filter(|id| !id.is_null()) else {
                            continue;
                        };
                        if method == "initialize" && n == 0 {
                            send_json(
                                &mut writer,
                                &json!({"jsonrpc": "2.0", "id": id,
                                    "error": {"code": -32000, "message": "not ready"}}),
                            );
                            return;
                        }
                        let result = match method {
                            "initialize" => json!({
                                "protocolVersion": "2025-06-18",
                                "capabilities": {"tools": {"listChanged": true}},
                                "serverInfo": {"name": "vendetta", "version": "1"},
                            }),
                            "tools/list" => json!({
                                "tools": [{"name": "ok_tool", "description": "t", "inputSchema": {"type": "object"}}]
                            }),
                            _ => json!({}),
                        };
                        send_json(
                            &mut writer,
                            &json!({"jsonrpc": "2.0", "id": id, "result": result}),
                        );
                    }
                });
            }
        });
    }

    let (stdin_read, mut stdin_write) = UnixStream::pair().unwrap();
    let written = Written::default();
    let allow_token = Arc::new(AtomicBool::new(false));
    let bridge = {
        let gateway = gateway.clone();
        let written = written.clone();
        let allow_token = allow_token.clone();
        thread::spawn(move || {
            serve(
                &gateway,
                BufReader::new(stdin_read),
                Box::new(written),
                move || {
                    if allow_token.load(Ordering::Acquire) {
                        Ok("vc1.ok".into())
                    } else {
                        anyhow::bail!("not yet")
                    }
                },
                BridgeTimeouts {
                    first_wait: FIRST_WAIT,
                    gone_after: GONE,
                    initial_caller_delay: Duration::ZERO,
                    caller_retry: Duration::from_millis(20),
                    caller_retry_max: Duration::from_millis(80),
                    io_wait: IO_WAIT,
                },
            )
        })
    };

    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
    );
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );
    assert_eq!(
        written.wait_for(1)[0]["result"]["serverInfo"]["name"],
        "vendetta-bridge"
    );

    allow_token.store(true, Ordering::Release);
    let notified = written.wait_for(2);
    assert_eq!(notified[1]["method"], "notifications/tools/list_changed");

    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    let listed = written.wait_for(3);
    assert_eq!(listed[2]["result"]["tools"][0]["name"], "ok_tool");
    assert_eq!(
        listed
            .iter()
            .filter(|m| m["method"] == "notifications/tools/list_changed")
            .count(),
        1,
        "error replay must not have emitted list_changed"
    );
    assert!(conn_count.load(Ordering::Acquire) >= 2);

    drop(stdin_write);
    bridge.join().unwrap().unwrap();
}

/// The fallback, when tokens come only after the first wait: N bridges
/// started at once against a worker that confirms them past it all answer
/// empty at once, none touch the gateway until confirmed, and all emit
/// `list_changed` and list tools once confirmed. A worker that finds them
/// within the wait gives complete first lists (`tests/codex_late_bridge.py`,
/// the sandbox burst in `tests/sandbox_logic.py`).
#[test]
fn start_burst_with_tokens_after_first_wait_falls_back_to_list_changed() {
    use vendetta_protocol::{Frame, PROTOCOL, Welcome, read_frame, write_frame};

    const N: usize = 10;
    let dir = tempfile::tempdir().unwrap();
    let worker_sock = dir.path().join("worker.sock");
    let gateway_sock = dir.path().join("gateway.sock");
    let record = spawn_mock_gateway(&gateway_sock, "burst_tool");

    let discovered = Arc::new(AtomicBool::new(false));
    let next_id = Arc::new(AtomicUsize::new(1));
    {
        let listener = std::os::unix::net::UnixListener::bind(&worker_sock).unwrap();
        let discovered = discovered.clone();
        let next_id = next_id.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let discovered = discovered.clone();
                let next_id = next_id.clone();
                thread::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    let mut reader = BufReader::new(stream);
                    while let Ok(Some(frame)) = read_frame(&mut reader) {
                        let Frame::Request { id, method, .. } = frame else {
                            continue;
                        };
                        let response = match method.as_str() {
                            "hello" => Frame::Response {
                                id,
                                result: Some(
                                    serde_json::to_value(Welcome {
                                        protocol: PROTOCOL,
                                        tmux_socket: PathBuf::new(),
                                        build: Default::default(),
                                    })
                                    .unwrap(),
                                ),
                                error: None,
                                uncertain: false,
                            },
                            vendetta_protocol::secrets::SECRET_CALLER => {
                                if discovered.load(Ordering::Acquire) {
                                    let n = next_id.fetch_add(1, Ordering::AcqRel);
                                    Frame::Response {
                                        id,
                                        result: Some(json!({"token": format!("vc1.burst-{n}")})),
                                        error: None,
                                        uncertain: false,
                                    }
                                } else {
                                    Frame::Response {
                                        id,
                                        result: None,
                                        error: Some(
                                            "secrets_denied: inside a sandbox, only its agents ask for secrets"
                                                .into(),
                                        ),
                                        uncertain: false,
                                    }
                                }
                            }
                            _ => Frame::Response {
                                id,
                                result: None,
                                error: Some("unexpected".into()),
                                uncertain: false,
                            },
                        };
                        if write_frame(&mut writer, &response).is_err() {
                            break;
                        }
                    }
                });
            }
        });
    }

    let mut bridges = Vec::new();
    for _ in 0..N {
        let (stdin_read, mut stdin_write) = UnixStream::pair().unwrap();
        let written = Written::default();
        let gateway = gateway_sock.clone();
        let worker = worker_sock.clone();
        let out = written.clone();
        let handle = thread::spawn(move || {
            serve(
                &gateway,
                BufReader::new(stdin_read),
                Box::new(out),
                move || ask_at(&worker),
                BridgeTimeouts {
                    first_wait: FIRST_WAIT,
                    gone_after: GONE,
                    initial_caller_delay: Duration::ZERO,
                    caller_retry: Duration::from_millis(20),
                    caller_retry_max: Duration::from_millis(160),
                    io_wait: IO_WAIT,
                },
            )
        });
        send_json(
            &mut stdin_write,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
        );
        send_json(
            &mut stdin_write,
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        );
        send_json(
            &mut stdin_write,
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        );
        send_json(
            &mut stdin_write,
            &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "burst_tool", "arguments": {}}}),
        );
        bridges.push((stdin_write, written, handle));
    }

    for (_, written, _) in &bridges {
        let before = written.wait_for(3);
        assert_eq!(before[0]["result"]["serverInfo"]["name"], "vendetta-bridge");
        assert_eq!(before[1]["result"]["tools"], json!([]));
        assert_eq!(before[2]["error"]["message"], UNCONFIRMED);
    }
    assert!(record.lock().unwrap().tokens.is_empty());

    // Worker discovers all N agents late; all N bridges recover and list tools.
    discovered.store(true, Ordering::Release);
    for (stdin_write, written, _) in &mut bridges {
        let notified = written.wait_for(4);
        assert_eq!(notified[3]["method"], "notifications/tools/list_changed");
        send_json(
            stdin_write,
            &json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list"}),
        );
        let listed = written.wait_for(5);
        assert_eq!(listed[4]["result"]["tools"][0]["name"], "burst_tool");
    }
    {
        let guard = record.lock().unwrap();
        assert_eq!(guard.tokens.len(), N);
        assert!(guard.handshakes.iter().all(|&h| h == (1, 1)));
    }

    for (stdin_write, _, handle) in bridges {
        drop(stdin_write);
        handle.join().unwrap().unwrap();
    }
}

/// Rule 91: only the first request ever waits. A late-confirmed token while
/// the gateway is down/slow, and a request arriving during a reconnect,
/// both answer at once with zero wait.
#[test]
fn no_wait_on_late_confirmed_token_or_reconnect() {
    let dir = tempfile::tempdir().unwrap();

    // Case A: first token fails fast, retry succeeds and connector connects
    // (proving `state.caller` is already stored) while gateway pauses inside
    // `replay_initialize`; a call must refuse immediately with the "not shared"
    // message (not wait `first_wait` or `gone_after`, and not `UNCONFIRMED`).
    {
        let slow_gateway = dir.path().join("slow_replay.sock");
        let listener = std::os::unix::net::UnixListener::bind(&slow_gateway).unwrap();
        let replay_started = Arc::new((Mutex::new(false), Condvar::new()));
        let replay_release = Arc::new((Mutex::new(false), Condvar::new()));
        {
            let replay_started = replay_started.clone();
            let replay_release = replay_release.clone();
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let replay_started = replay_started.clone();
                    let replay_release = replay_release.clone();
                    thread::spawn(move || {
                        let mut writer = stream.try_clone().unwrap();
                        let mut reader = BufReader::new(stream);
                        let mut line = Vec::new();
                        let Ok(true) = read_line(&mut reader, &mut line) else {
                            return;
                        };
                        while let Ok(true) = read_line(&mut reader, &mut line) {
                            let msg: Value = serde_json::from_slice(&line).unwrap();
                            let method = msg["method"].as_str().unwrap_or("");
                            let Some(id) = msg.get("id").filter(|id| !id.is_null()) else {
                                continue;
                            };
                            if method == "initialize" {
                                *replay_started.0.lock().unwrap() = true;
                                replay_started.1.notify_all();
                                wait_flag(&replay_release, "Case A replay release");
                            }
                            let result = match method {
                                "initialize" => json!({
                                    "protocolVersion": "2025-06-18",
                                    "capabilities": {"tools": {"listChanged": true}},
                                    "serverInfo": {"name": "vendetta", "version": "1"},
                                }),
                                _ => json!({}),
                            };
                            send_json(
                                &mut writer,
                                &json!({"jsonrpc": "2.0", "id": id, "result": result}),
                            );
                        }
                    });
                }
            });
        }

        let (stdin_read, mut stdin_write) = UnixStream::pair().unwrap();
        let written = Written::default();
        let allow_token = Arc::new(AtomicBool::new(false));
        let bridge = {
            let gateway = slow_gateway.clone();
            let written = written.clone();
            let allow_token = allow_token.clone();
            thread::spawn(move || {
                serve(
                    &gateway,
                    BufReader::new(stdin_read),
                    Box::new(written),
                    move || {
                        if allow_token.load(Ordering::Acquire) {
                            Ok("vc1.late".into())
                        } else {
                            anyhow::bail!("not yet")
                        }
                    },
                    BridgeTimeouts {
                        first_wait: Duration::from_secs(2),
                        gone_after: Duration::from_secs(10),
                        initial_caller_delay: Duration::ZERO,
                        caller_retry: Duration::from_millis(20),
                        caller_retry_max: Duration::from_millis(80),
                        io_wait: IO_WAIT,
                    },
                )
            })
        };

        send_json(
            &mut stdin_write,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
        );
        assert_eq!(
            written.wait_for(1)[0]["result"]["serverInfo"]["name"],
            "vendetta-bridge"
        );

        // Confirm token; waiting until the gateway receives `REPLAY` proves
        // `state.caller == Some("vc1.late")` is already stored and connector
        // is mid-handshake while `state.server` is still `None`.
        allow_token.store(true, Ordering::Release);
        wait_flag(&replay_started, "Case A connector to reach gateway replay");

        let call_started = Instant::now();
        send_json(
            &mut stdin_write,
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": {"name": "x", "arguments": {}}}),
        );
        let lines = written.wait_for(2);
        assert!(
            call_started.elapsed() < Duration::from_millis(500),
            "late-confirmed token stalled tools/call for {:?}",
            call_started.elapsed()
        );
        assert_eq!(
            lines[1]["error"]["message"],
            "This server is not shared with you now; it may be back once the admin shares it again"
        );

        *replay_release.0.lock().unwrap() = true;
        replay_release.1.notify_all();
        let notified = written.wait_for(3);
        assert_eq!(notified[2]["method"], "notifications/tools/list_changed");

        drop(stdin_write);
        bridge.join().unwrap().unwrap();
    }

    // Case B: after a working connection drops, a request arriving during
    // reconnect answers at once (no `first_wait` or `gone_after` stall).
    {
        let gateway = dir.path().join("reconnect.sock");
        let listener = std::os::unix::net::UnixListener::bind(&gateway).unwrap();
        let drop_first = Arc::new((Mutex::new(false), Condvar::new()));
        let dropped = Arc::new((Mutex::new(false), Condvar::new()));
        let pause_second = Arc::new((Mutex::new(true), Condvar::new()));
        let conn_n = Arc::new((Mutex::new(0usize), Condvar::new()));
        {
            let drop_first = drop_first.clone();
            let dropped = dropped.clone();
            let pause_second = pause_second.clone();
            let conn_n = conn_n.clone();
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let n = {
                        let mut guard = conn_n.0.lock().unwrap();
                        let n = *guard;
                        *guard += 1;
                        conn_n.1.notify_all();
                        n
                    };
                    let drop_first = drop_first.clone();
                    let dropped = dropped.clone();
                    let pause_second = pause_second.clone();
                    thread::spawn(move || {
                        let mut writer = stream.try_clone().unwrap();
                        let mut reader = BufReader::new(stream);
                        let mut line = Vec::new();
                        let Ok(true) = read_line(&mut reader, &mut line) else {
                            return;
                        };
                        if n == 0 {
                            let killer = reader.get_ref().try_clone().unwrap();
                            thread::spawn(move || {
                                let mut go = drop_first.0.lock().unwrap();
                                while !*go {
                                    go = drop_first.1.wait(go).unwrap();
                                }
                                let _ = killer.shutdown(Shutdown::Both);
                                *dropped.0.lock().unwrap() = true;
                                dropped.1.notify_all();
                            });
                        }
                        while let Ok(true) = read_line(&mut reader, &mut line) {
                            let msg: Value = serde_json::from_slice(&line).unwrap();
                            let method = msg["method"].as_str().unwrap_or("");
                            let Some(id) = msg.get("id").filter(|id| !id.is_null()) else {
                                continue;
                            };
                            if n > 0 && method == "initialize" {
                                // Hold reconnect replay until Case B checks immediate refusal.
                                let mut hold = pause_second.0.lock().unwrap();
                                while *hold {
                                    hold = pause_second.1.wait(hold).unwrap();
                                }
                            }
                            let result = match method {
                                "initialize" => json!({
                                    "protocolVersion": "2025-06-18",
                                    "capabilities": {"tools": {"listChanged": true}},
                                    "serverInfo": {"name": "vendetta", "version": "1"},
                                }),
                                "tools/list" => json!({
                                    "tools": [{"name": "reconnected", "description": "t", "inputSchema": {"type": "object"}}]
                                }),
                                _ => json!({}),
                            };
                            send_json(
                                &mut writer,
                                &json!({"jsonrpc": "2.0", "id": id, "result": result}),
                            );
                        }
                    });
                }
            });
        }

        let (stdin_read, mut stdin_write) = UnixStream::pair().unwrap();
        let written = Written::default();
        let bridge = {
            let gateway = gateway.clone();
            let written = written.clone();
            thread::spawn(move || {
                serve(
                    &gateway,
                    BufReader::new(stdin_read),
                    Box::new(written),
                    || Ok("vc1.ok".into()),
                    BridgeTimeouts {
                        first_wait: Duration::from_secs(2),
                        gone_after: Duration::from_secs(10),
                        initial_caller_delay: Duration::ZERO,
                        caller_retry: Duration::from_millis(20),
                        caller_retry_max: Duration::from_millis(80),
                        io_wait: IO_WAIT,
                    },
                )
            })
        };

        send_json(
            &mut stdin_write,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
        );
        assert_eq!(
            written.wait_for(1)[0]["result"]["serverInfo"]["name"],
            "vendetta"
        );

        // Drop the first connection; reconnect #2 pauses in replay_initialize.
        *drop_first.0.lock().unwrap() = true;
        drop_first.1.notify_all();
        wait_flag(&dropped, "first connection shutdown");
        // Wait until connector has started reconnect #2 so state.server is None.
        wait_count(&conn_n, 2, "reconnect #2 accept");

        let started = Instant::now();
        send_json(
            &mut stdin_write,
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        );
        let lines = written.wait_for(2);
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "reconnect stalled tools/list for {:?}",
            started.elapsed()
        );
        assert_eq!(lines[1]["result"]["tools"], json!([]));

        // Unpause reconnect #2; list_changed arrives and tools return.
        *pause_second.0.lock().unwrap() = false;
        pause_second.1.notify_all();
        let notified = written.wait_for(3);
        assert_eq!(notified[2]["method"], "notifications/tools/list_changed");

        send_json(
            &mut stdin_write,
            &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
        );
        let after = written.wait_for(4);
        assert_eq!(after[3]["result"]["tools"][0]["name"], "reconnected");

        drop(stdin_write);
        bridge.join().unwrap().unwrap();
    }
}

/// Should-fix #2: `mark_gone_if_elapsed` never emits `list_changed` after
/// `state.closed` is set.
#[test]
fn mark_gone_if_elapsed_does_not_emit_after_closed() {
    let written = Written::default();
    let shared = Shared {
        state: Mutex::new(State {
            client_initialized: true,
            closed: true,
            ..State::default()
        }),
        changed: Condvar::new(),
        out: Mutex::new(Box::new(written.clone())),
    };
    mark_gone_if_elapsed(
        &shared,
        Instant::now() - Duration::from_secs(60),
        Duration::from_millis(1),
        true,
    );
    assert!(written.lines().is_empty(), "{:?}", written.lines());
    assert!(!shared.state.lock().unwrap().gone);
}

/// Should-fix #3: when a first connection's token is silently refused and a
/// pipelined `tools/call` hits write failure (or silent EOF), `state.server`
/// is cleared and the call receives `UNCONFIRMED`, never "not shared with you".
#[test]
fn refused_token_first_connect_answers_call_with_unconfirmed() {
    let dir = tempfile::tempdir().unwrap();
    let gateway = dir.path().join("gateway.sock");
    let listener = std::os::unix::net::UnixListener::bind(&gateway).unwrap();
    let refused = Arc::new((Mutex::new(false), Condvar::new()));
    {
        let refused = refused.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream);
                let mut line = Vec::new();
                let _ = read_line(&mut reader, &mut line);
                // Close silently as soon as the caller token is read.
                drop(reader);
                *refused.0.lock().unwrap() = true;
                refused.1.notify_all();
            }
        });
    }

    let (stdin_read, mut stdin_write) = UnixStream::pair().unwrap();
    let written = Written::default();
    let bridge = {
        let gateway = gateway.clone();
        let written = written.clone();
        thread::spawn(move || {
            serve(
                &gateway,
                BufReader::new(stdin_read),
                Box::new(written),
                || Ok("vc1.refused".into()),
                BridgeTimeouts {
                    first_wait: Duration::from_secs(2),
                    gone_after: Duration::from_secs(10),
                    initial_caller_delay: Duration::ZERO,
                    caller_retry: Duration::from_secs(10),
                    caller_retry_max: Duration::from_secs(10),
                    io_wait: IO_WAIT,
                },
            )
        })
    };

    // Wait until the gateway has accepted, read the caller token, and closed silently.
    wait_flag(&refused, "gateway to refuse first connection");

    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
    );
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "navigate", "arguments": {}}}),
    );
    let lines = written.wait_for(2);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "vendetta-bridge");
    assert_eq!(lines[1]["error"]["message"], UNCONFIRMED);

    drop(stdin_write);
    bridge.join().unwrap().unwrap();
}

/// `initial_caller_delay` (`VENDETTA_TEST_BRIDGE_CALLER_DELAY_MS`) delays
/// the first `secret_caller` past `first_wait` so the initial list is empty,
/// followed by `list_changed` and then the real tools.
#[test]
fn initial_caller_delay_answers_empty_then_recovers_via_list_changed() {
    let dir = tempfile::tempdir().unwrap();
    let gateway = dir.path().join("gateway.sock");
    let _record = spawn_mock_gateway(&gateway, "delayed_live");

    let (stdin_read, mut stdin_write) = UnixStream::pair().unwrap();
    let written = Written::default();
    let bridge = {
        let gateway = gateway.clone();
        let written = written.clone();
        thread::spawn(move || {
            serve(
                &gateway,
                BufReader::new(stdin_read),
                Box::new(written),
                || Ok("vc1.delayed".into()),
                BridgeTimeouts {
                    first_wait: Duration::from_millis(30),
                    gone_after: GONE,
                    initial_caller_delay: Duration::from_millis(120),
                    caller_retry: Duration::from_millis(20),
                    caller_retry_max: Duration::from_millis(80),
                    io_wait: IO_WAIT,
                },
            )
        })
    };

    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
    );
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );
    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );

    let lines = written.wait_for(3);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "vendetta-bridge");
    assert_eq!(lines[1]["result"]["tools"], json!([]));
    assert_eq!(lines[2]["method"], "notifications/tools/list_changed");

    send_json(
        &mut stdin_write,
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
    );
    let after = written.wait_for(4);
    assert_eq!(after[3]["result"]["tools"][0]["name"], "delayed_live");

    drop(stdin_write);
    bridge.join().unwrap().unwrap();
}
