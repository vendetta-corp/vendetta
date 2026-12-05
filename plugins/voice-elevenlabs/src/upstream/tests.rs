use super::*;
use crate::call::{
    HUB,
    tests::{Fake, KEY, new_call},
};
use tungstenite::client::IntoClientRequest;

type Socket = WebSocket<TcpStream>;

/// A listener with one call minted for `conv_1`.
fn listening(liveness: Liveness) -> (std::net::SocketAddr, Arc<Fake>, Arc<Calls>, Arc<AtomicBool>) {
    let fake = Fake::new();
    let calls = Arc::new(Calls::new());
    calls
        .add(Arc::new(Call::new(
            new_call(&"a".repeat(32), "conv_1", Duration::from_secs(120)),
            fake.clone(),
        )))
        .unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let address = start_with(
        "127.0.0.1:0".parse().unwrap(),
        calls.clone(),
        stop.clone(),
        liveness,
    )
    .unwrap();
    (address, fake, calls, stop)
}

/// ElevenLabs' side: a WebSocket to `path`, signed with `key` when given.
fn connect(
    address: std::net::SocketAddr,
    path: &str,
    key: Option<[u8; 32]>,
    conversation: Option<&str>,
) -> Result<Socket, tungstenite::Error> {
    let mut request = format!("ws://{address}{path}")
        .into_client_request()
        .unwrap();
    if let Some(key) = key {
        let mut claims = jwt::claims(now_seconds());
        if let Some(conversation) = conversation {
            claims["conversation_id"] = conversation.into();
        }
        request
            .headers_mut()
            .insert(jwt::HEADER, jwt::sign(&key, &claims).parse().unwrap());
    }
    let stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    tungstenite::client(request, stream)
        .map(|(socket, _)| socket)
        .map_err(|error| match error {
            tungstenite::HandshakeError::Failure(error) => error,
            tungstenite::HandshakeError::Interrupted(_) => tungstenite::Error::ConnectionClosed,
        })
}

fn send(socket: &mut Socket, value: Value) {
    socket.send(Message::text(value.to_string())).unwrap();
}

/// The next JSON message, answering pings as a client does.
fn next(socket: &mut Socket) -> Value {
    loop {
        match socket.read().unwrap() {
            Message::Text(text) => return serde_json::from_str(text.as_str()).unwrap(),
            Message::Close(_) => return json!("closed"),
            _ => {}
        }
    }
}

fn wait_for(fake: &Fake, method: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let posted = fake.posted.lock().unwrap().clone();
        if let Some((_, _, args)) = posted.iter().find(|(_, m, _)| m == method) {
            return args.clone();
        }
        assert!(Instant::now() < deadline, "no {method}: {posted:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn status(error: tungstenite::Error) -> u16 {
    match error {
        tungstenite::Error::Http(response) => response.status().as_u16(),
        other => panic!("{other}"),
    }
}

#[test]
fn only_signed_calls_for_a_conversation_minted_here_connect() {
    let (address, fake, _, stop) = listening(LIVENESS);
    assert_eq!(status(connect(address, PATH, None, None).unwrap_err()), 403);
    assert_eq!(
        status(connect(address, PATH, Some([8; 32]), None).unwrap_err()),
        403
    );
    assert_eq!(
        status(connect(address, "/other", Some(KEY), None).unwrap_err()),
        404
    );
    // Signed, but for a conversation not minted here.
    let mut stranger = connect(address, PATH, Some(KEY), None).unwrap();
    send(
        &mut stranger,
        json!({"type": "init", "conversation_id": "conv_9"}),
    );
    assert_eq!(next(&mut stranger), json!("closed"));
    // A token naming another conversation than its init.
    let mut mismatched = connect(address, PATH, Some(KEY), Some("conv_2")).unwrap();
    send(
        &mut mismatched,
        json!({"type": "init", "conversation_id": "conv_1"}),
    );
    assert_eq!(next(&mut mismatched), json!("closed"));
    assert!(fake.posted.lock().unwrap().is_empty());

    let mut upstream = connect(address, PATH, Some(KEY), Some("conv_1")).unwrap();
    send(
        &mut upstream,
        json!({"type": "init", "conversation_id": "conv_1"}),
    );
    assert_eq!(wait_for(&fake, "live"), json!({"call": "a".repeat(32)}));
    // Once only.
    assert_eq!(
        status(connect(address, PATH, Some(KEY), None).unwrap_err()),
        403
    );
    send(&mut upstream, json!({"type": "ping", "event_id": 4}));
    assert_eq!(next(&mut upstream), json!({"type": "pong", "event_id": 4}));
    stop.store(true, Ordering::Release);
}

#[test]
fn turns_go_to_the_brain_and_words_come_back_under_their_event_id() {
    let (address, fake, calls, stop) = listening(LIVENESS);
    let mut upstream = connect(address, PATH, Some(KEY), None).unwrap();
    send(
        &mut upstream,
        json!({"type": "init", "conversation_id": "conv_1"}),
    );
    wait_for(&fake, "live");
    send(
        &mut upstream,
        json!({"type": "user_transcript", "event_id": 3, "user_transcript": [
            {"role": "user", "content": "earlier"}, {"role": "agent", "content": "ok"},
            {"role": "user", "content": "what is it doing"}]}),
    );
    let turn = wait_for(&fake, "turn");
    assert_eq!(turn["text"], "what is it doing");
    assert_eq!(
        (turn["turn"].clone(), turn["kind"].clone()),
        (json!(3), json!("owner"))
    );
    let call = calls.get(&"a".repeat(32)).unwrap();
    call.say(3, "Running tests.", true);
    assert_eq!(
        next(&mut upstream),
        json!({"type": "agent_response", "content": "Running tests.", "event_id": 3, "is_final": false})
    );
    assert_eq!(next(&mut upstream)["is_final"], true);
    send(&mut upstream, json!({"type": "close"}));
    let ended = wait_for(&fake, "ended");
    assert_eq!(ended["reason"], "upstream");
    assert!(calls.get(&"a".repeat(32)).is_err());
    stop.store(true, Ordering::Release);
}

#[test]
fn the_server_pings_and_a_quiet_call_ends() {
    let liveness = Liveness {
        ping: Duration::from_millis(100),
        idle: Duration::from_millis(600),
    };
    let (address, fake, _, stop) = listening(liveness);
    let mut upstream = connect(address, PATH, Some(KEY), None).unwrap();
    send(
        &mut upstream,
        json!({"type": "init", "conversation_id": "conv_1"}),
    );
    wait_for(&fake, "live");
    // Reading answers the server's pings, so the call stays.
    let until = Instant::now() + Duration::from_millis(900);
    let mut pinged = 0;
    upstream
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    while Instant::now() < until {
        if let Ok(Message::Ping(_)) = upstream.read() {
            pinged += 1;
        }
        let _ = upstream.flush();
    }
    assert!(pinged >= 3, "{pinged} pings");
    assert!(
        !fake
            .posted
            .lock()
            .unwrap()
            .iter()
            .any(|(_, m, _)| m == "ended"),
        "a call that answers pings stays"
    );
    // Silent now: no pongs go back.
    thread::sleep(Duration::from_millis(900));
    let ended = wait_for(&fake, "ended");
    assert_eq!(ended["reason"], "upstream");
    assert!(
        fake.posted
            .lock()
            .unwrap()
            .iter()
            .all(|(service, _, _)| service == HUB)
    );
    stop.store(true, Ordering::Release);
}
