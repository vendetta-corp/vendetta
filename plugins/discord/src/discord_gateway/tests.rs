//! Tests for the Discord gateway WebSocket handshake and reconnects.

use super::*;
use std::net::TcpListener;
use std::sync::mpsc;
use tungstenite::protocol::CloseFrame;
use tungstenite::protocol::frame::coding::CloseCode;

type ServerSocket = WebSocket<TcpStream>;

fn listener() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    (listener, url)
}

fn accept(listener: &TcpListener) -> ServerSocket {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                return tungstenite::accept(stream).unwrap();
            }
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("synthetic Gateway accept failed: {error}"),
        }
    }
}

fn server_send(socket: &mut ServerSocket, value: Value) {
    socket.send(Message::text(value.to_string())).unwrap();
}

fn receive_op(socket: &mut ServerSocket, opcode: u64) -> Value {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        assert!(
            Instant::now() < deadline,
            "expected Gateway opcode {opcode}"
        );
        match socket.read().unwrap() {
            Message::Text(text) => {
                let event: Value = serde_json::from_str(&text).unwrap();
                if event["op"] == opcode {
                    return event;
                }
                assert_eq!(event["op"], 1, "unexpected synthetic Gateway operation");
                server_send(socket, json!({"op": 11}));
            }
            Message::Ping(_) | Message::Pong(_) => {}
            other => panic!("unexpected synthetic Gateway frame: {other:?}"),
        }
    }
}

fn hello(socket: &mut ServerSocket, interval: u64) {
    server_send(
        socket,
        json!({"op": 10, "d": {"heartbeat_interval": interval}}),
    );
}

fn ready(socket: &mut ServerSocket, url: &str, sequence: u64, session: &str) {
    server_send(
        socket,
        json!({"op": 0, "t": "READY", "s": sequence, "d": {
            "session_id": session, "resume_gateway_url": url, "application": {"id": "42"}
        }}),
    );
}

fn message_event(sequence: u64, id: &str) -> Value {
    json!({"op": 0, "t": "MESSAGE_CREATE", "s": sequence, "d": {
        "id": id, "content": "synthetic", "guild_id": "123", "channel_id": "456",
        "author": {"id": "7", "bot": false}
    }})
}

fn message(socket: &mut ServerSocket, sequence: u64, id: &str) {
    server_send(socket, message_event(sequence, id));
}

fn hold(mut socket: ServerSocket, done: mpsc::Receiver<()>) {
    socket
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    while done.try_recv().is_err() && Instant::now() < deadline {
        match socket.read() {
            Ok(Message::Text(text)) => {
                let event: Value = serde_json::from_str(&text).unwrap();
                if event["op"] == 1 {
                    server_send(&mut socket, json!({"op": 11}));
                }
            }
            Ok(Message::Close(_)) | Err(tungstenite::Error::ConnectionClosed) => return,
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return,
            _ => {}
        }
    }
}

fn test_gateway(url: &str) -> Gateway {
    Gateway::start_for_test(
        url.into(),
        "synthetic-token".into(),
        Arc::new(AtomicBool::new(false)),
        "7".into(),
        "123".into(),
        "http://127.0.0.1:1/api/v10".into(),
    )
    .unwrap()
}

fn collect(gateway: &mut Gateway, count: usize) -> Vec<Value> {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut events = Vec::new();
    while events.len() < count {
        if let Ok(batch) = gateway.drain(16) {
            events.extend(batch);
        }
        assert!(
            Instant::now() < deadline,
            "synthetic Gateway events missing"
        );
        thread::sleep(Duration::from_millis(5));
    }
    events
}

#[test]
fn synthetic_gateway_resumes_and_deduplicates_dispatch() {
    let (listener, url) = listener();
    let server_url = url.clone();
    let (done, finished) = mpsc::channel();
    let (start, started) = mpsc::channel();
    let (offline, disconnected) = mpsc::channel();
    let (resume, resume_allowed) = mpsc::channel();
    let server = thread::spawn(move || {
        started.recv_timeout(Duration::from_secs(30)).unwrap();
        let mut first = accept(&listener);
        hello(&mut first, 10_000);
        let identify = receive_op(&mut first, 2);
        assert_eq!(identify["d"]["intents"], INTENTS);
        ready(&mut first, &server_url, 1, "first-session");
        message(&mut first, 2, "first");
        server_send(&mut first, json!({"op": 7}));
        let mut resumed = accept(&listener);
        offline.send(()).unwrap();
        resume_allowed
            .recv_timeout(Duration::from_secs(30))
            .unwrap();
        hello(&mut resumed, 10_000);
        let resume = receive_op(&mut resumed, 6);
        assert_eq!(resume["d"]["seq"], 2);
        assert_eq!(resume["d"]["session_id"], "first-session");
        message(&mut resumed, 2, "duplicate-must-not-escape");
        message(&mut resumed, 3, "second");
        server_send(
            &mut resumed,
            json!({"op": 0, "s": 4, "t": "RESUMED", "d": {}}),
        );
        hold(resumed, finished);
    });
    let mut gateway = test_gateway(&url);
    assert!(
        gateway.drain(16).is_err(),
        "unauthenticated Gateway must be unavailable"
    );
    start.send(()).unwrap();
    disconnected.recv_timeout(Duration::from_secs(30)).unwrap();
    assert!(
        gateway.drain(16).is_err(),
        "disconnected Gateway must retain, not drain, queued input"
    );
    resume.send(()).unwrap();
    let events = collect(&mut gateway, 2);
    let ids: Vec<_> = events
        .iter()
        .filter_map(|event| event["d"]["id"].as_str())
        .collect();
    assert_eq!(ids, ["first", "second"]);
    drop(gateway);
    let _ = done.send(());
    server.join().unwrap();
}

#[test]
fn synthetic_invalid_session_reidentifies_with_fresh_sequence() {
    let (listener, url) = listener();
    let server_url = url.clone();
    let (done, finished) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut first = accept(&listener);
        hello(&mut first, 10_000);
        receive_op(&mut first, 2);
        ready(&mut first, &server_url, 50, "old-session");
        message(&mut first, 51, "old");
        server_send(&mut first, json!({"op": 9, "d": false}));
        let mut new_session = accept(&listener);
        hello(&mut new_session, 10_000);
        receive_op(&mut new_session, 2);
        ready(&mut new_session, &server_url, 1, "new-session");
        message(&mut new_session, 2, "new");
        hold(new_session, finished);
    });
    let mut gateway = test_gateway(&url);
    let events = collect(&mut gateway, 2);
    let ids: Vec<_> = events
        .iter()
        .filter_map(|event| event["d"]["id"].as_str())
        .collect();
    assert_eq!(ids, ["old", "new"]);
    drop(gateway);
    let _ = done.send(());
    server.join().unwrap();
}

#[test]
fn synthetic_requested_heartbeat_and_missing_ack_resume() {
    let (listener, url) = listener();
    let server_url = url.clone();
    let (done, finished) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut first = accept(&listener);
        hello(&mut first, 200);
        receive_op(&mut first, 2);
        ready(&mut first, &server_url, 1, "heartbeat-session");
        server_send(&mut first, json!({"op": 1, "d": null}));
        while receive_op(&mut first, 1)["d"] != 1 {
            server_send(&mut first, json!({"op": 11}));
        }
        // Deliberately omit ACK: the listener must abandon this socket.
        let mut resumed = accept(&listener);
        hello(&mut resumed, 10_000);
        assert_eq!(receive_op(&mut resumed, 6)["d"]["seq"], 1);
        server_send(
            &mut resumed,
            json!({"op": 0, "s": 2, "t": "RESUMED", "d": {}}),
        );
        message(&mut resumed, 3, "heartbeat-recovered");
        hold(resumed, finished);
    });
    let mut gateway = test_gateway(&url);
    let events = collect(&mut gateway, 1);
    assert_eq!(events[0]["d"]["id"], "heartbeat-recovered");
    drop(gateway);
    let _ = done.send(());
    server.join().unwrap();
}

#[test]
fn heartbeat_ack_does_not_extend_an_unacknowledged_request() {
    let now = Instant::now();
    let interval = Duration::from_secs(10);
    let mut heartbeat = Heartbeat::new(interval, now, Duration::from_secs(3));
    assert_eq!(heartbeat.next, now + Duration::from_secs(3));
    heartbeat.sent(now, false);
    heartbeat.sent(now + Duration::from_secs(9), false);
    assert!(heartbeat.expired(now + interval));
    heartbeat.outstanding = None;
    assert!(!heartbeat.expired(now + interval));
}

#[test]
fn synthetic_queue_overflow_fails_closed_without_partial_drain() {
    let (listener, url) = listener();
    let server_url = url.clone();
    let server = thread::spawn(move || {
        let mut socket = accept(&listener);
        hello(&mut socket, 10_000);
        receive_op(&mut socket, 2);
        ready(&mut socket, &server_url, 1, "overflow-session");
        message(&mut socket, 2, "would-be-partial");
        message(&mut socket, 3, "overflow");
        message(&mut socket, 4, "overflow-confirmed");
        let _ = socket.read();
    });
    let mut gateway = Gateway::start_with(
        url,
        "synthetic-token".into(),
        Arc::new(AtomicBool::new(false)),
        "7".into(),
        "123".into(),
        Options {
            allow_loopback: true,
            capacity: 2,
            ..Options::default()
        },
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !gateway.thread.as_ref().unwrap().is_finished() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    for _ in 0..2 {
        let error = gateway.drain(16).unwrap_err().to_string();
        assert!(error.contains("overflow"));
        assert!(!error.contains("synthetic"));
    }
    drop(gateway);
    server.join().unwrap();
}

#[test]
fn synthetic_fatal_authentication_stops_without_reconnect() {
    let (listener, url) = listener();
    let server = thread::spawn(move || {
        let mut socket = accept(&listener);
        hello(&mut socket, 10_000);
        receive_op(&mut socket, 2);
        socket
            .close(Some(CloseFrame {
                code: CloseCode::Library(4004),
                reason: "synthetic-token must never escape".into(),
            }))
            .unwrap();
    });
    let mut gateway = test_gateway(&url);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !gateway.thread.as_ref().unwrap().is_finished() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    let error = gateway.drain(16).unwrap_err().to_string();
    assert!(!error.contains("synthetic-token"));
    assert!(error.contains("authentication"));
    drop(gateway);
    server.join().unwrap();
    for code in 4010..=4014 {
        assert!(close_action(code).is_err());
    }
}

#[test]
fn dropping_gateway_joins_idle_listener_without_stopping_other_transports() {
    let (listener, url) = listener();
    let server_url = url.clone();
    let (done, finished) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut socket = accept(&listener);
        hello(&mut socket, 10_000);
        receive_op(&mut socket, 2);
        ready(&mut socket, &server_url, 1, "idle-session");
        message(&mut socket, 2, "listener-ready");
        hold(socket, finished);
    });
    let external = Arc::new(AtomicBool::new(false));
    let mut gateway = Gateway::start_for_test(
        url,
        "synthetic-token".into(),
        external.clone(),
        "7".into(),
        "123".into(),
        "http://127.0.0.1:1".into(),
    )
    .unwrap();
    collect(&mut gateway, 1);
    let start = Instant::now();
    drop(gateway);
    // A read slice or a few, not a read that waits on the server.
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(!external.load(Ordering::Acquire));
    let _ = done.send(());
    server.join().unwrap();
}

#[test]
fn dropping_a_gateway_leaves_a_press_whose_acknowledgement_hangs() {
    let (listener, url) = listener();
    let server_url = url.clone();
    let (done, finished) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut socket = accept(&listener);
        hello(&mut socket, 10_000);
        receive_op(&mut socket, 2);
        ready(&mut socket, &server_url, 1, "pressed-session");
        let press = json!({"op": 0, "t": "INTERACTION_CREATE", "s": 2, "d": {
            "id": "99", "type": 3, "token": "synthetic-interaction", "application_id": "42",
            "guild_id": "123", "channel_id": "456", "member": {"user": {"id": "7", "bot": false}}
        }});
        server_send(&mut socket, press);
        hold(socket, finished);
    });
    // Takes the acknowledgement and never answers it.
    let callbacks = TcpListener::bind("127.0.0.1:0").unwrap();
    let gateway = Gateway::start_for_test(
        url,
        "synthetic-token".into(),
        Arc::new(AtomicBool::new(false)),
        "7".into(),
        "123".into(),
        format!("http://{}", callbacks.local_addr().unwrap()),
    )
    .unwrap();
    let held = callbacks.accept().unwrap();
    let start = Instant::now();
    drop(gateway);
    let took = start.elapsed();
    eprintln!("a press's acknowledgement: the stop took {took:?}");
    assert!(took < Duration::from_secs(1), "{took:?}");
    let _ = done.send(());
    server.join().unwrap();
    drop(held);
}

#[test]
fn synthetic_unrelated_message_flood_preserves_heartbeat_resume_and_owner_queue() {
    let (listener, url) = listener();
    let server_url = url.clone();
    let (done, finished) = mpsc::channel();
    let (recovered, recovery) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut socket = accept(&listener);
        hello(&mut socket, 10_000);
        receive_op(&mut socket, 2);
        ready(&mut socket, &server_url, 1, "scoped-session");
        for sequence in 2..=601 {
            let mut event = message_event(sequence, "unrelated");
            if sequence % 2 == 0 {
                event["d"]["author"]["id"] = json!("8");
            } else {
                event["d"]["guild_id"] = json!("124");
            }
            server_send(&mut socket, event);
        }
        server_send(&mut socket, json!({"op": 1, "d": null}));
        loop {
            let heartbeat = receive_op(&mut socket, 1);
            server_send(&mut socket, json!({"op": 11}));
            if heartbeat["d"] == 601 {
                break;
            }
        }
        server_send(&mut socket, json!({"op": 7}));
        let mut resumed = accept(&listener);
        hello(&mut resumed, 10_000);
        assert_eq!(receive_op(&mut resumed, 6)["d"]["seq"], 601);
        let mut unrelated = message_event(602, "unrelated-after-resume");
        unrelated["d"]["author"]["id"] = json!("8");
        server_send(&mut resumed, unrelated);
        server_send(
            &mut resumed,
            json!({"op": 0, "s": 603, "t": "RESUMED", "d": {}}),
        );
        message(&mut resumed, 604, "owner-after-flood");
        recovered.send(()).unwrap();
        hold(resumed, finished);
    });
    let mut gateway = test_gateway(&url);
    // Do not drain during the flood: public traffic must not consume capacity.
    recovery.recv_timeout(Duration::from_secs(30)).unwrap();
    let events = collect(&mut gateway, 1);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["d"]["id"], "owner-after-flood");
    assert!(gateway.drain(16).unwrap().is_empty());
    drop(gateway);
    let _ = done.send(());
    server.join().unwrap();
}

#[test]
fn message_admission_rejects_missing_or_nonhuman_scope() {
    let identity = Identity {
        token: "synthetic-token".into(),
        owner: "7".into(),
        guild: "123".into(),
    };
    let session = Session::default();
    let valid = message_event(2, "owner");
    assert!(identity.admits(&valid, &session));
    for (path, value) in [
        ("/d/author", Value::Null),
        ("/d/author/id", json!(7)),
        ("/d/author/bot", json!(true)),
        ("/d/author/bot", json!("false")),
        ("/d/guild_id", Value::Null),
    ] {
        let mut event = valid.clone();
        *event.pointer_mut(path).unwrap() = value;
        assert!(!identity.admits(&event, &session), "{path}");
    }
    let mut webhook = valid;
    webhook["d"]["webhook_id"] = json!("99");
    assert!(!identity.admits(&webhook, &session));
}

#[test]
fn invalid_configured_scope_cannot_start_listener() {
    for invalid in ["", "0", "-1", " 7", "7 ", "owner", "18446744073709551616"] {
        for (owner, guild) in [(invalid, "123"), ("7", invalid)] {
            assert!(
                Gateway::start(
                    "wss://gateway.discord.gg".into(),
                    "synthetic-token".into(),
                    Arc::new(AtomicBool::new(false)),
                    owner.into(),
                    guild.into(),
                )
                .is_err()
            );
        }
    }
}

#[test]
fn synthetic_component_ack_precedes_queue_and_rejects_untrusted_scope() {
    let http = TcpListener::bind("127.0.0.1:0").unwrap();
    http.set_nonblocking(true).unwrap();
    let base = format!("http://{}/api/v10", http.local_addr().unwrap());
    let (acked, observed) = mpsc::channel();
    let callback =
        thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut stream = loop {
                if let Ok((stream, _)) = http.accept() {
                    stream.set_nonblocking(false).unwrap();
                    break stream;
                }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            let header_end = loop {
                let count = stream.read(&mut buffer).unwrap();
                assert!(count > 0 && request.len() < 8192);
                request.extend_from_slice(&buffer[..count]);
                if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                    break end + 4;
                }
            };
            let headers = std::str::from_utf8(&request[..header_end]).unwrap();
            let length: usize = headers
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .unwrap()
                .1
                .trim()
                .parse()
                .unwrap();
            assert!(length <= 1024);
            while request.len() < header_end + length {
                let count = stream.read(&mut buffer).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
            }
            assert_eq!(
                serde_json::from_slice::<Value>(&request[header_end..header_end + length]).unwrap(),
                json!({"type": 6})
            );
            assert!(request.starts_with(
                b"POST /api/v10/interactions/77/synthetic-interaction-token/callback "
            ));
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .unwrap();
            acked.send(()).unwrap();
        });
    let (listener, url) = listener();
    let server_url = url.clone();
    let (done, finished) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut socket = accept(&listener);
        hello(&mut socket, 10_000);
        receive_op(&mut socket, 2);
        ready(&mut socket, &server_url, 1, "ack-session");
        let component = json!({"op": 0, "t": "INTERACTION_CREATE", "s": 2, "d": {
            "type": 3, "application_id": "42", "id": "77",
            "token": "synthetic-interaction-token", "guild_id": "123",
            "member": {"user": {"id": "7", "bot": false}},
            "data": {"custom_id": "synthetic"}
        }});
        let rejected = [
            ("/d/member/user/id", json!("8")),
            ("/d/guild_id", json!("124")),
            ("/d/member/user/bot", json!(true)),
            ("/d/member/user/bot", json!("false")),
            ("/d/member", Value::Null),
            ("/d/guild_id", Value::Null),
            ("/d/application_id", json!("43")),
            ("/d/type", json!(2)),
        ];
        let mut sequence = 2;
        for (path, value) in rejected {
            let mut event = component.clone();
            event["s"] = json!(sequence);
            event["d"]["id"] = json!("78");
            *event.pointer_mut(path).unwrap() = value;
            server_send(&mut socket, event);
            sequence += 1;
        }
        let mut webhook = component.clone();
        webhook["s"] = json!(sequence);
        webhook["d"]["id"] = json!("78");
        webhook["d"]["webhook_id"] = json!("99");
        server_send(&mut socket, webhook);
        let mut owner = component;
        owner["s"] = json!(sequence + 1);
        server_send(&mut socket, owner);
        hold(socket, finished);
    });
    let mut gateway = Gateway::start_for_test(
        url,
        "synthetic-token".into(),
        Arc::new(AtomicBool::new(false)),
        "7".into(),
        "123".into(),
        base,
    )
    .unwrap();
    let events = collect(&mut gateway, 1);
    observed.recv_timeout(Duration::from_secs(30)).unwrap();
    assert_eq!(events[0]["_vendetta_ack"], true);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["d"]["id"], "77");
    drop(gateway);
    let _ = done.send(());
    server.join().unwrap();
    callback.join().unwrap();
}

#[test]
fn synthetic_metadata_is_consumed_without_filling_queue() {
    let (listener, url) = listener();
    let server_url = url.clone();
    let (done, finished) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut socket = accept(&listener);
        hello(&mut socket, 10_000);
        receive_op(&mut socket, 2);
        ready(&mut socket, &server_url, 1, "metadata-session");
        for sequence in 2..8 {
            server_send(
                &mut socket,
                json!({"op": 0, "s": sequence, "t": "GUILD_CREATE", "d": {"id": "123"}}),
            );
        }
        message(&mut socket, 8, "routed-after-metadata");
        hold(socket, finished);
    });
    let mut gateway = Gateway::start_with(
        url,
        "synthetic-token".into(),
        Arc::new(AtomicBool::new(false)),
        "7".into(),
        "123".into(),
        Options {
            allow_loopback: true,
            capacity: 1,
            ..Options::default()
        },
    )
    .unwrap();
    let events = collect(&mut gateway, 1);
    assert_eq!(events[0]["d"]["id"], "routed-after-metadata");
    drop(gateway);
    let _ = done.send(());
    server.join().unwrap();
}

#[test]
fn gateway_urls_cannot_redirect_credentials() {
    for url in [
        "ws://gateway.discord.gg",
        "wss://evil.example",
        "wss://gateway.discord.gg.evil.example",
        "wss://secret@gateway.discord.gg",
        "wss://gateway.discord.gg:444",
        "wss://gateway.discord.gg/private",
    ] {
        assert!(gateway_url(url, false).is_err());
    }
    assert_eq!(
        gateway_url("wss://gateway-us-east1-b.discord.gg/?encoding=etf", false).unwrap(),
        "wss://gateway-us-east1-b.discord.gg/?v=10&encoding=json"
    );
}
