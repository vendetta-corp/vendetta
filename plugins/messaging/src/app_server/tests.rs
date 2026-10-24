use super::*;
use crate::Transport;
use std::os::unix::fs::PermissionsExt;
use tungstenite::stream::MaybeTlsStream;

type Client = WebSocket<MaybeTlsStream<TcpStream>>;

struct Fixture {
    _directory: tempfile::TempDir,
    directory: PathBuf,
    hub: Arc<Hub>,
    address: std::net::SocketAddr,
    stop: Arc<AtomicBool>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    fs_private(directory.path());
    let state = directory.path().to_path_buf();
    let hub = Arc::new(Hub::open(state.clone()).unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let settings = crate::AppSettings {
        listen: ([127, 0, 0, 1], 0).into(),
        public_url: "wss://example.invalid/v1".into(),
        apns: None,
    };
    let options = Options {
        directory: state.clone(),
        control: state.join("missing-control.sock"),
        personal_hub: false,
    };
    let address = start(&settings, &options, hub.clone(), stop.clone()).unwrap();
    Fixture {
        _directory: directory,
        directory: state,
        hub,
        address,
        stop,
    }
}

fn fs_private(path: &std::path::Path) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

fn connect(fixture: &Fixture) -> Client {
    let (socket, _) = tungstenite::connect(format!("ws://{}{PATH}", fixture.address)).unwrap();
    if let MaybeTlsStream::Plain(stream) = socket.get_ref() {
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
    }
    socket
}

fn write(socket: &mut Client, value: Value) {
    socket.send(Message::text(value.to_string())).unwrap();
}

fn next(socket: &mut Client) -> Value {
    loop {
        match socket.read().unwrap() {
            Message::Text(text) => return serde_json::from_str(text.as_str()).unwrap(),
            Message::Close(_) => return json!({"type":"closed"}),
            _ => {}
        }
    }
}

fn next_of(socket: &mut Client, kind: &str) -> Value {
    for _ in 0..50 {
        let value = next(socket);
        if value["type"] == kind {
            return value;
        }
        assert_ne!(value["type"], "closed", "waiting for {kind}");
    }
    panic!("no {kind}");
}

fn pair(fixture: &Fixture) -> (Client, String, Value) {
    let code = crate::app_devices::store_for(&fixture.directory)
        .begin_pairing()
        .unwrap();
    let mut socket = connect(fixture);
    write(
        &mut socket,
        json!({"type":"pair","code":code,"device_name":"Test iPhone"}),
    );
    let paired = next(&mut socket);
    assert_eq!(paired["type"], "paired", "{paired}");
    let snapshot = next(&mut socket);
    assert_eq!(snapshot["type"], "snapshot", "{snapshot}");
    (
        socket,
        paired["token"].as_str().unwrap().to_owned(),
        snapshot,
    )
}

#[test]
fn other_paths_are_refused_before_any_message() {
    let fixture = fixture();
    assert!(tungstenite::connect(format!("ws://{}/other", fixture.address)).is_err());
}

#[test]
fn unpaired_devices_see_nothing() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("private-project").unwrap();
    app.create("✓ private-project / secret", Some(&group))
        .unwrap();
    let mut socket = connect(&fixture);
    write(&mut socket, json!({"type":"hello","token":"guess"}));
    let reply = next(&mut socket);
    assert_eq!(reply["code"], "unauthorized");
    assert!(!reply.to_string().contains("secret"));
    let mut socket = connect(&fixture);
    write(
        &mut socket,
        json!({"type":"pair","code":"AAAAAAAAAAAAAAAAAAAA"}),
    );
    assert_eq!(next(&mut socket)["code"], "pairing");
}

#[test]
fn paired_devices_resume_send_and_receive() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("muxscope").unwrap();
    let destination = app.create("✓ muxscope / tests", Some(&group)).unwrap();
    let topic = destination.thread.clone().unwrap();
    let (mut socket, token, snapshot) = pair(&fixture);
    assert_eq!(snapshot["topics"][0]["name"], "muxscope / tests");
    let epoch = snapshot["epoch"].as_str().unwrap().to_owned();
    let seq = snapshot["seq"].as_u64().unwrap();

    write(
        &mut socket,
        json!({"type":"send","client_id":"c-1","topic":topic,"text":"hello agent"}),
    );
    let sent = next_of(&mut socket, "sent");
    assert_eq!(sent["client_id"], "c-1");
    let echoed = next_of(&mut socket, "message");
    assert_eq!(echoed["message"]["from"], "owner");
    assert_eq!(echoed["message"]["client_id"], "c-1");
    let update = fixture.hub.lock().incoming.front().cloned().unwrap();
    assert_eq!(update.text.as_deref(), Some("hello agent"));
    assert_eq!(update.destination, destination);
    drop(socket);

    // Missed agent output is replayed from the cursor, not resent as a snapshot.
    app.send(
        &destination,
        &crate::Rendered {
            payload: json!({"text":"while you were away","format":"markdown"}),
        },
    )
    .unwrap();
    let mut socket = connect(&fixture);
    write(
        &mut socket,
        json!({"type":"hello","token":token,"epoch":epoch,"cursor":seq.to_string()}),
    );
    assert_eq!(next(&mut socket)["type"], "welcome");
    let mut texts = Vec::new();
    for _ in 0..2 {
        texts.push(next_of(&mut socket, "message")["message"]["text"].clone());
    }
    assert_eq!(
        texts,
        vec![json!("hello agent"), json!("while you were away")]
    );

    write(&mut socket, json!({"type":"ping"}));
    assert_eq!(next_of(&mut socket, "pong")["type"], "pong");
}

#[test]
fn uploads_round_trip_and_invalid_media_is_rejected() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("muxscope").unwrap();
    let topic = app
        .create("✓ muxscope / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"send","client_id":"bad","topic":topic,
               "attachments":[{"kind":"photo","mime":"image/heic","data":STANDARD.encode(b"nope")}]}),
    );
    assert_eq!(next_of(&mut socket, "send_failed")["client_id"], "bad");
    write(
        &mut socket,
        json!({"type":"send","client_id":"doc","topic":topic,"text":"notes",
               "attachments":[{"kind":"document","mime":"text/plain","file_name":"n.txt",
                               "data":STANDARD.encode(b"file body")}]}),
    );
    next_of(&mut socket, "sent");
    let message = next_of(&mut socket, "message")["message"].clone();
    let blob = message["blob"]["id"].as_str().unwrap();
    write(&mut socket, json!({"type":"fetch","blob":blob}));
    let fetched = next_of(&mut socket, "blob");
    assert_eq!(
        STANDARD.decode(fetched["data"].as_str().unwrap()).unwrap(),
        b"file body"
    );
}

#[test]
fn revoked_devices_are_disconnected() {
    let fixture = fixture();
    let (mut socket, token, _) = pair(&fixture);
    let store = crate::app_devices::store_for(&fixture.directory);
    let device = store
        .read()
        .unwrap()
        .authenticate(&token)
        .unwrap()
        .id
        .clone();
    store.revoke(&device).unwrap();
    let reply = next_of(&mut socket, "error");
    assert_eq!(reply["code"], "unauthorized");
    let mut socket = connect(&fixture);
    write(&mut socket, json!({"type":"hello","token":token}));
    assert_eq!(next(&mut socket)["code"], "unauthorized");
}

#[test]
fn repeated_failures_throttle_new_attempts() {
    let fixture = fixture();
    for _ in 0..FAILURES {
        let mut socket = connect(&fixture);
        write(&mut socket, json!({"type":"hello","token":"guess"}));
        assert_eq!(next(&mut socket)["code"], "unauthorized");
    }
    let code = crate::app_devices::store_for(&fixture.directory)
        .begin_pairing()
        .unwrap();
    let mut socket = connect(&fixture);
    write(&mut socket, json!({"type":"pair","code":code}));
    assert_eq!(next(&mut socket)["code"], "busy");
}

#[test]
fn push_tokens_attach_to_the_authenticated_device() {
    let fixture = fixture();
    let (mut socket, token, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"push_token","token":"ab".repeat(32),"sandbox":true}),
    );
    assert_eq!(
        next_of(&mut socket, "push_registered")["type"],
        "push_registered"
    );
    let devices = crate::app_devices::store_for(&fixture.directory)
        .read()
        .unwrap();
    let device = devices.authenticate(&token).unwrap();
    assert_eq!(device.push.as_ref().unwrap().token, "ab".repeat(32));
    write(&mut socket, json!({"type":"push_token","token":"not hex"}));
    assert_eq!(next_of(&mut socket, "error")["request"], "push_token");
}
