use super::*;
use crate::Transport;
use std::os::unix::fs::PermissionsExt;
use tungstenite::stream::MaybeTlsStream;

struct Client {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    /// The rest of an `events` batch, handed out one by one as clients apply them.
    pending: VecDeque<Value>,
}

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
    fixture_with(None)
}

/// `control` names a socket under the fixture directory.
fn fixture_with(control: Option<&str>) -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    fs_private(directory.path());
    let state = directory.path().to_path_buf();
    let hub = Arc::new(Hub::open(state.clone()).unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let web = state.join("web");
    std::fs::create_dir_all(&web).unwrap();
    std::fs::write(
        web.join("index.html"),
        "<!doctype html><title>Muxscope</title>",
    )
    .unwrap();
    let settings = crate::AppSettings {
        listen: ([127, 0, 0, 1], 0).into(),
        public_url: "wss://example.invalid/v1".into(),
        apns: None,
        web_push: Default::default(),
        web: Some(web),
    };
    let options = Options {
        directory: state.clone(),
        control: state.join(control.unwrap_or("missing-control.sock")),
        teams: false,
        voice_max_seconds: 900,
        rewrite: None,
        master_project: "master".into(),
        kept_project: String::new(),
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
    let (ws, _) = tungstenite::connect(format!("ws://{}{PATH}", fixture.address)).unwrap();
    if let MaybeTlsStream::Plain(stream) = ws.get_ref() {
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
    }
    Client {
        ws,
        pending: VecDeque::new(),
    }
}

fn write(socket: &mut Client, value: Value) {
    socket.ws.send(Message::text(value.to_string())).unwrap();
}

/// The next frame as the server sent it, a long one inflated.
fn frame(socket: &mut Client) -> Value {
    loop {
        match socket.ws.read().unwrap() {
            Message::Text(text) => return serde_json::from_str(text.as_str()).unwrap(),
            Message::Binary(bytes) => return serde_json::from_str(&inflate(&bytes)).unwrap(),
            Message::Close(_) => return json!({"type":"closed"}),
            _ => {}
        }
    }
}

fn inflate(bytes: &[u8]) -> String {
    let mut text = String::new();
    std::io::Read::read_to_string(&mut flate2::read::DeflateDecoder::new(bytes), &mut text)
        .unwrap();
    text
}

/// The next frame, with a batch's events one by one.
fn next(socket: &mut Client) -> Value {
    while socket.pending.is_empty() {
        let value = frame(socket);
        if value["type"] != "events" {
            return value;
        }
        socket.pending = value["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into();
    }
    socket.pending.pop_front().unwrap()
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
fn long_frames_go_deflated() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("muxscope").unwrap();
    for index in 0..30 {
        app.create(&format!("✓ muxscope / Agent {index}"), Some(&group))
            .unwrap();
    }
    let code = crate::app_devices::store_for(&fixture.directory)
        .begin_pairing()
        .unwrap();
    let mut socket = connect(&fixture);
    write(
        &mut socket,
        json!({"type":"pair","code":code,"device_name":"Test iPhone"}),
    );
    // Short frames stay text; a long one is deflated JSON in a binary frame.
    let Message::Text(paired) = socket.ws.read().unwrap() else {
        panic!("a short frame was not text");
    };
    assert!(paired.as_str().contains("paired"));
    let Message::Binary(bytes) = socket.ws.read().unwrap() else {
        panic!("a long frame was not deflated");
    };
    let text = inflate(&bytes);
    assert!(
        text.len() >= DEFLATE_FROM && bytes.len() < text.len() / 2,
        "{} -> {}",
        text.len(),
        bytes.len()
    );
    let snapshot: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(snapshot["type"], "snapshot");
    assert_eq!(snapshot["topics"].as_array().unwrap().len(), 30);
}

#[test]
fn other_paths_are_refused_before_any_message() {
    let fixture = fixture();
    assert!(tungstenite::connect(format!("ws://{}/other", fixture.address)).is_err());
}

#[test]
fn the_web_client_is_served_beside_the_endpoint() {
    use std::io::{Read, Write};
    let fixture = fixture();
    let mut page = TcpStream::connect(fixture.address).unwrap();
    page.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    let mut response = String::new();
    page.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
    assert!(response.ends_with("<title>Muxscope</title>"));
    let mut state = TcpStream::connect(fixture.address).unwrap();
    state
        .write_all(b"GET /../devices.json HTTP/1.1\r\n\r\n")
        .unwrap();
    let mut refused = String::new();
    state.read_to_string(&mut refused).unwrap();
    assert!(refused.starts_with("HTTP/1.1 404"), "{refused}");
    // The WebSocket on the same port is unaffected.
    let (mut socket, _, _) = pair(&fixture);
    write(&mut socket, json!({"type":"ping"}));
    assert_eq!(next_of(&mut socket, "pong")["type"], "pong");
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
    assert_eq!(snapshot["topics"][0]["title"], "tests");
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
    // They arrive together, so a client catches up in one pass.
    let batch = frame(&mut socket);
    assert_eq!(batch["type"], "events", "{batch}");
    assert_eq!(batch["seq"], fixture.hub.lock().seq);
    let texts: Vec<&Value> = batch["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["type"] == "message")
        .map(|event| &event["message"]["text"])
        .collect();
    assert_eq!(
        texts,
        [&json!("hello agent"), &json!("while you were away")]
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
    let blob = message["blobs"][0]["id"].as_str().unwrap();
    write(&mut socket, json!({"type":"fetch","blob":blob}));
    let fetched = next_of(&mut socket, "blob");
    assert_eq!(
        STANDARD.decode(fetched["data"].as_str().unwrap()).unwrap(),
        b"file body"
    );
}

#[test]
fn a_voice_note_is_as_long_as_the_server_measures_it() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("muxscope").unwrap();
    let topic = app
        .create("✓ muxscope / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, _, snapshot) = pair(&fixture);
    assert_eq!(snapshot["features"]["voice_max_seconds"], 900);
    // The Master's project, which the apps list as no project.
    assert_eq!(snapshot["features"]["master_project"], "master");
    // Three seconds of 8 kHz WAV, declared as far longer.
    let samples = 8_000 * 3;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 2u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend_from_slice(&8_000u32.to_le_bytes());
    wav.extend_from_slice(&16_000u32.to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend_from_slice(&(samples * 2).to_le_bytes());
    wav.resize(wav.len() + samples as usize * 2, 0);
    write(
        &mut socket,
        json!({"type":"send","client_id":"v","topic":topic,
               "attachments":[{"kind":"voice","mime":"audio/wav","duration":999,
                               "data":STANDARD.encode(&wav)}]}),
    );
    next_of(&mut socket, "sent");
    let message = next_of(&mut socket, "message")["message"].clone();
    assert_eq!(message["blobs"][0]["duration"], 3);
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

/// A core stand-in that answers `hello` and replies to other methods from
/// `reply`, recording each call. A `None` reply drops the connection after
/// the request arrives, the way a lost core leaves a call uncertain.
fn fake_control(
    path: PathBuf,
    reply: impl Fn(&str, &Value) -> Option<Result<Value, String>> + Send + 'static,
) -> Arc<Mutex<Vec<(String, Value)>>> {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    serve_control(path, move |_, method, params| {
        recorded
            .lock()
            .unwrap()
            .push((method.to_owned(), params.clone()));
        reply(method, params)
    });
    calls
}

/// A core stand-in that tells `reply` which connection, counted from 1, each
/// call arrived on.
fn serve_control(
    path: PathBuf,
    reply: impl Fn(u64, &str, &Value) -> Option<Result<Value, String>> + Send + 'static,
) {
    use std::io::{BufRead, BufReader, Write};
    // A socket named `*tasks*` stands for a worker where a plugin serves tasks.
    let tasks = path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().contains("tasks"));
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    thread::spawn(move || {
        for (connection, stream) in (1..).zip(listener.incoming()) {
            let Ok(stream) = stream else { return };
            let mut writer = stream.try_clone().unwrap();
            for line in BufReader::new(stream).lines() {
                let Ok(line) = line else { break };
                let frame: Value = serde_json::from_str(&line).unwrap();
                let method = frame["method"].as_str().unwrap().to_owned();
                let params = frame["params"].clone();
                let response = if method == "hello" {
                    Some(Ok(
                        json!({"protocol":muxscope_protocol::PROTOCOL,"tmux_socket":"/x"}),
                    ))
                } else if method == "service_call" && params["method"] == "offer" {
                    // The start's question whether the speech service narrates: no test's.
                    Some(Ok(json!({"transcription": null, "narration": false})))
                } else if method == "services" {
                    // Whether tasks are served: asked at start and every few seconds.
                    let served = if tasks {
                        json!([{"name": "tasks", "plugin": "hub"}])
                    } else {
                        json!([])
                    };
                    Some(Ok(json!({"services": served})))
                } else if method == "providers" {
                    // The providers poll: a worker without the layer, unless a test says.
                    Some(Err("Unknown method".into()))
                } else {
                    reply(connection, &method, &params)
                };
                let Some(response) = response else { break };
                let frame = match response {
                    Ok(result) => json!({"type":"response","id":frame["id"],"result":result}),
                    Err(error) => json!({"type":"response","id":frame["id"],"error":error}),
                };
                writeln!(writer, "{frame}").unwrap();
            }
        }
    });
}

#[test]
fn schedules_reach_the_scheduler_tools_once_and_lost_replies_stay_uncertain() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| match method {
        "scheduler_status" => Some(Ok(
            json!({"running":true,"schedules":[{"schedule":{"id":"daily"}}]}),
        )),
        "create_schedule" => Some(Err("Schedule ID already exists".into())),
        "run_schedule" => None,
        _ => Some(Ok(json!({"echo":params}))),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"schedule","request":"1","action":"list"}),
    );
    let listed = next_of(&mut socket, "schedule_result");
    assert_eq!(listed["request"], "1");
    assert_eq!(listed["ok"], true, "{listed}");
    assert_eq!(listed["value"]["schedules"][0]["schedule"]["id"], "daily");

    let config = json!({"id":"daily","cron":"0 9 * * *","new":true,"cwd":"/w","tmux_session":"w","prompt":"Check"});
    write(
        &mut socket,
        json!({"type":"schedule","request":"2","action":"create","args":config}),
    );
    let failed = next_of(&mut socket, "schedule_result");
    assert_eq!(failed["ok"], false);
    assert_eq!(failed["uncertain"], false);
    assert!(
        failed["message"]
            .as_str()
            .unwrap()
            .contains("already exists")
    );

    write(
        &mut socket,
        json!({"type":"schedule","request":"3","action":"run","args":{"id":"daily"}}),
    );
    let lost = next_of(&mut socket, "schedule_result");
    assert_eq!(lost["request"], "3");
    assert_eq!(lost["ok"], false);
    assert_eq!(lost["uncertain"], true, "{lost}");

    // A fresh connection serves the next call; the lost run is never resent.
    write(
        &mut socket,
        json!({"type":"schedule","request":"4","action":"enable","args":{"id":"daily","acknowledge_uncertain":true}}),
    );
    let enabled = next_of(&mut socket, "schedule_result");
    assert_eq!(enabled["ok"], true, "{enabled}");
    write(
        &mut socket,
        json!({"type":"schedule","request":"5","action":"stop"}),
    );
    let refused = next_of(&mut socket, "error");
    assert_eq!(refused["request"], "schedule");
    assert_eq!(refused["id"], "5", "a refusal names the request it settles");
    let calls = calls.lock().unwrap();
    let methods: Vec<&str> = calls.iter().map(|(method, _)| method.as_str()).collect();
    assert_eq!(
        methods,
        [
            "scheduler_status",
            "create_schedule",
            "run_schedule",
            "enable_schedule"
        ]
    );
    assert_eq!(calls[1].1, config);
    assert_eq!(
        calls[3].1,
        json!({"id":"daily","acknowledge_uncertain":true})
    );
}

#[test]
fn tasks_are_structured_with_hashes_and_edits_go_through_the_hub_mutation() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control-tasks.sock");
    let complete = Arc::new(AtomicBool::new(true));
    let vault_complete = complete.clone();
    let calls = fake_control(socket_path.clone(), move |method, params| {
        match (method, params["method"].as_str()) {
            ("service_call", Some("projection")) => Some(Ok(json!({
            "complete": vault_complete.load(Ordering::Acquire), "timezone":"Europe/Athens", "as_of":"2026-10-24T20:00:00Z",
            "pending":[{"id":"c"}], "project_names":{},
            "tasks":[{"id":"task_a","hash":"h1","title":"Renew passport","status":"open","priority":"high",
                      "deadline":{"date":"2026-10-30","zone":"Europe/Athens"},"raw_text":"private capture",
                      "capture_source":{"chat":"x"},"mutation_id":"m0"}]}))),
            ("service_call", Some("task_mutate")) => {
                Some(Err("expected_hash does not match current task".into()))
            }
            _ => Some(Err("unexpected".into())),
        }
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(&mut socket, json!({"type":"tasks"}));
    let tasks = next_of(&mut socket, "tasks");
    assert_eq!(tasks["available"], true, "{tasks}");
    assert_eq!(tasks["pending"], 1);
    let task = &tasks["tasks"][0];
    assert_eq!(task["hash"], "h1");
    assert_eq!(task["deadline"]["date"], "2026-10-30");
    for private in ["raw_text", "capture_source", "mutation_id"] {
        assert!(task.get(private).is_none(), "{private} leaked");
    }

    let change = json!({"id":"task_a","expected_hash":"stale","mutation_id":"app-1","patch":{"status":"done"}});
    write(
        &mut socket,
        json!({"type":"task","request":"t1","action":"mutate","args":change}),
    );
    let conflict = next_of(&mut socket, "task_result");
    assert_eq!(conflict["ok"], false);
    assert_eq!(conflict["uncertain"], false);
    assert!(
        conflict["message"]
            .as_str()
            .unwrap()
            .contains("expected_hash")
    );
    assert_eq!(
        calls.lock().unwrap().last().unwrap(),
        &(
            "service_call".to_owned(),
            json!({"service": "tasks", "method": "task_mutate", "args": change})
        )
    );

    complete.store(false, Ordering::Release);
    write(&mut socket, json!({"type":"tasks"}));
    let partial = next_of(&mut socket, "tasks");
    assert_eq!(
        partial["available"], false,
        "an unreadable vault is not a short list"
    );
}

#[test]
fn schedule_runs_link_to_the_chat_they_started() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    fake_control(socket_path.clone(), |_, _| {
        Some(Ok(json!({"history":[
            {"id":"daily","occurrence":"minute:1","status":"succeeded","started_ms":1,
             "receipt":{"conversation_key":"conv-a"}},
            {"id":"daily","occurrence":"minute:2","status":"succeeded","started_ms":2,
             "receipt":{"conversation_key":"conv-unknown"}}
        ]})))
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("dot").unwrap();
    let thread = app
        .create("✓ dot / health", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[
            {"conversation_key":"conv-a","destination":{"channel":"app","thread":thread}},
            {"conversation_key":"conv-gone","deleted":true,"destination":{"channel":"app","thread":"t-old"}}
        ]})
        .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"schedule","request":"h","action":"history","args":{"id":"daily"}}),
    );
    let reply = next_of(&mut socket, "schedule_result");
    let runs = reply["value"]["history"].as_array().unwrap();
    assert_eq!(runs[0]["topic"], thread);
    assert!(runs[1].get("topic").is_none());
}

#[test]
fn agent_history_projects_create_and_resume_reach_their_tools() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, _| match method {
        "list_history" => Some(Ok(json!({"entries":[
            {"id":"history-1","exited":true,"title":"Personal coach","conversation_key":"conv-coach"}
        ]}))),
        _ => Some(Ok(json!({"ok":true}))),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("coach").unwrap();
    let thread = app
        .create("■ coach / Personal coach", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[{"conversation_key":"conv-coach","destination":{"channel":"app","thread":thread}}]})
            .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"h","action":"history"}),
    );
    let history = next_of(&mut socket, "agents_result");
    assert_eq!(history["value"]["entries"][0]["topic"], thread);
    for (request, action, args) in [
        ("p", "projects", json!(null)),
        (
            "c",
            "create",
            json!({"project":"coach","cwd":"/home/me/coach","provider":"claude"}),
        ),
        ("r", "resume", json!({"id":"history-1"})),
    ] {
        write(
            &mut socket,
            json!({"type":"agents","request":request,"action":action,"args":args}),
        );
        assert_eq!(next_of(&mut socket, "agents_result")["ok"], true);
    }
    write(
        &mut socket,
        json!({"type":"agents","request":"x","action":"close"}),
    );
    assert_eq!(next_of(&mut socket, "error")["id"], "x");
    // A chat's rename names the conversation behind it; an unknown chat has none.
    write(
        &mut socket,
        json!({"type":"agents","request":"n","action":"rename","args":{"topic":thread,"name":"Coach"}}),
    );
    assert_eq!(next_of(&mut socket, "agents_result")["ok"], true);
    write(
        &mut socket,
        json!({"type":"agents","request":"u","action":"rename","args":{"topic":"t-unknown","name":"Coach"}}),
    );
    assert_eq!(next_of(&mut socket, "error")["id"], "u");
    // A chat's info reads the conversation behind it.
    write(
        &mut socket,
        json!({"type":"agents","request":"i","action":"info","args":{"topic":thread}}),
    );
    assert_eq!(next_of(&mut socket, "agents_result")["ok"], true);
    write(
        &mut socket,
        json!({"type":"agents","request":"v","action":"info","args":{"topic":"t-unknown"}}),
    );
    assert_eq!(next_of(&mut socket, "error")["id"], "v");
    let calls = calls.lock().unwrap();
    let methods: Vec<&str> = calls.iter().map(|(method, _)| method.as_str()).collect();
    assert_eq!(
        methods,
        [
            "list_history",
            "list_tmux_sessions",
            "create_agent",
            "resume_agent",
            "rename_agent",
            "agent_info"
        ]
    );
    assert_eq!(
        calls[4].1,
        json!({"conversation_key":"conv-coach","name":"Coach"})
    );
    assert_eq!(calls[5].1, json!({"conversation_key":"conv-coach"}));
}

#[test]
fn mute_names_the_chats_conversation_to_the_worker() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| match method {
        "mute_agents" => Some(Ok(
            json!({"agents":params["agents"],"muted":params["muted"]}),
        )),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let thread = app.create("✓ omp / Worker", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[{"conversation_key":"conv-omp","destination":{"channel":"app","thread":thread}}]})
            .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"m","action":"mute","args":{"topic":thread,"muted":true}}),
    );
    // The chat's topic event comes from its router, once the worker lists the change.
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        reply["value"],
        json!({"conversation_key":"conv-omp","muted":true})
    );
    assert_eq!(
        calls.lock().unwrap().last().unwrap(),
        &(
            "mute_agents".to_owned(),
            json!({"agents":["conv-omp"],"muted":true})
        )
    );
    // A chat with no conversation behind it is refused before the worker.
    write(
        &mut socket,
        json!({"type":"agents","request":"n","action":"mute","args":{"topic":"t999","muted":true}}),
    );
    let refused = next_of(&mut socket, "error");
    assert_eq!(refused["id"], "n");
    assert_eq!(calls.lock().unwrap().len(), 1);
}

#[test]
fn keep_names_a_chats_or_history_entrys_conversation_to_the_worker() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| match method {
        "keep_agents" => Some(Ok(json!({"agents":params["agents"],"kept":params["kept"]}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let thread = app.create("✓ omp / Worker", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[{"conversation_key":"conv-omp","destination":{"channel":"app","thread":thread}}]})
            .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"k","action":"keep","args":{"topic":thread,"kept":true}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        reply["value"],
        json!({"conversation_key":"conv-omp","kept":true})
    );
    // A history entry without a chat names its conversation.
    write(
        &mut socket,
        json!({"type":"agents","request":"h","action":"keep","args":{"conversation_key":"conv-old","kept":false}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(
        reply["value"],
        json!({"conversation_key":"conv-old","kept":false})
    );
    assert_eq!(
        *calls.lock().unwrap(),
        [
            (
                "keep_agents".to_owned(),
                json!({"agents":["conv-omp"],"kept":true})
            ),
            (
                "keep_agents".to_owned(),
                json!({"agents":["conv-old"],"kept":false})
            ),
        ]
    );
    // A chat with no conversation behind it, or no flag, is refused before the worker.
    for args in [json!({"topic":"t999","kept":true}), json!({"topic":thread})] {
        write(
            &mut socket,
            json!({"type":"agents","request":"n","action":"keep","args":args}),
        );
        let refused = next_of(&mut socket, "error");
        assert_eq!(refused["id"], "n");
    }
    assert_eq!(calls.lock().unwrap().len(), 2);
}

#[test]
fn ephemeral_names_a_chats_or_history_entrys_conversation_to_the_worker() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| match method {
        "ephemeral_agents" => Some(Ok(
            json!({"agents":params["agents"],"ephemeral":params["ephemeral"]}),
        )),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let thread = app.create("✓ omp / Worker", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[{"conversation_key":"conv-omp","destination":{"channel":"app","thread":thread}}]})
            .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"e","action":"ephemeral","args":{"topic":thread,"ephemeral":true}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(
        reply["value"],
        json!({"conversation_key":"conv-omp","ephemeral":true}),
        "{reply}"
    );
    write(
        &mut socket,
        json!({"type":"agents","request":"h","action":"ephemeral","args":{"conversation_key":"conv-old","ephemeral":false}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(
        reply["value"],
        json!({"conversation_key":"conv-old","ephemeral":false})
    );
    for args in [
        json!({"topic":"t999","ephemeral":true}),
        json!({"topic":thread}),
    ] {
        write(
            &mut socket,
            json!({"type":"agents","request":"n","action":"ephemeral","args":args}),
        );
        assert_eq!(next_of(&mut socket, "error")["id"], "n");
    }
    assert_eq!(
        *calls.lock().unwrap(),
        [
            (
                "ephemeral_agents".to_owned(),
                json!({"agents":["conv-omp"],"ephemeral":true})
            ),
            (
                "ephemeral_agents".to_owned(),
                json!({"agents":["conv-old"],"ephemeral":false})
            ),
        ]
    );
}

#[test]
fn create_with_attachments_sends_them_first_and_its_chat_shows_them() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| match method {
        "create_agent" if params["project"] == "machine" => Some(Err(
            "Documents cannot reach an agent in a project machine yet. Nothing was started.".into(),
        )),
        "create_agent" => Some(Ok(json!({"conversation_key":"conv-new","prompted":true,
            "ephemeral":params["ephemeral"] == true,"pane":"%1"}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let (mut socket, _, _) = pair(&fixture);
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";
    let photo = json!({"kind":"photo","mime":"image/png","data":png});
    let notes = json!({"kind":"document","mime":"text/plain","file_name":"notes.txt",
        "data":STANDARD.encode(b"file body")});
    // Refused before anything starts.
    for (args, why) in [
        (
            json!({"cwd":"/tmp","project":"p","attachments":[{"kind":"photo","mime":"image/heic","data":"bm9wZQ=="}]}),
            "",
        ),
        (
            json!({"cwd":"/tmp","project":"p","manager":true,"attachments":[photo]}),
            "request",
        ),
        (
            json!({"cwd":"/tmp","placement":"terminal","attachments":[photo]}),
            "terminal",
        ),
    ] {
        write(
            &mut socket,
            json!({"type":"agents","request":"n","action":"create","args":args}),
        );
        let refused = next_of(&mut socket, "error");
        assert_eq!(refused["id"], "n", "{refused}");
        assert!(refused.to_string().contains(why), "{refused}");
    }
    assert!(calls.lock().unwrap().is_empty());
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"cwd":"/tmp","project":"p",
            "ephemeral":true,"prompt":"What is in these?","attachments":[photo, notes]}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    let created: wire::CreatedAgent = serde_json::from_value(reply["value"].clone()).unwrap();
    assert_eq!(created.topic, None, "no chat yet");
    assert_eq!(created.prompted, Some(true));
    assert!(created.ephemeral);
    // The worker sends the photo with the first message; the document is a
    // private file the prompt names, as a chat's send gives it.
    let recorded = calls.lock().unwrap().clone();
    let [(method, sent)] = recorded.as_slice() else {
        panic!("{recorded:?}");
    };
    assert_eq!(method, "create_agent");
    assert_eq!(
        sent["images"],
        json!([{"mime_type":"image/png","data":png}])
    );
    // The prompt names files here, so a project machine refuses it.
    assert_eq!(sent["files"], true);
    let prompt = sent["prompt"].as_str().unwrap();
    assert!(
        prompt.starts_with("Current document:\nOriginal filename (quoted): \"notes.txt\""),
        "{prompt}"
    );
    assert!(
        prompt.ends_with("\n\nCurrent message:\nWhat is in these?"),
        "{prompt}"
    );
    let path: String = serde_json::from_str(
        prompt
            .lines()
            .find_map(|line| line.strip_prefix("Private local path (quoted): "))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"file body");
    assert!(
        fixture.hub.lock().incoming.is_empty(),
        "nothing is delivered twice"
    );
    // Once the router binds its chat, the chat shows the owner's message.
    let destination = app.create("✓ omp / New", None).unwrap();
    let thread = destination.thread.clone().unwrap();
    fixture.hub.lock().set_chats(vec![crate::app::BoundChat {
        topic: thread.clone(),
        conversation_key: "conv-new".into(),
        ..Default::default()
    }]);
    fixture.hub.show_firsts();
    let shown = next_of(&mut socket, "message")["message"].clone();
    assert_eq!(shown["topic"], thread.as_str());
    assert_eq!(shown["from"], "owner");
    assert_eq!(shown["kind"], "album");
    assert_eq!(shown["text"], "What is in these?");
    let blobs = shown["blobs"].as_array().unwrap();
    assert_eq!(blobs.len(), 2, "{shown}");
    assert_eq!(blobs[1]["file_name"], "notes.txt");
    // Its key is the transcript prompt's, so the history copy is this message.
    let mut history = wire::Message::new(
        "h".into(),
        Some(thread.clone()),
        wire::Sender::Owner,
        0,
        wire::Kind::Text,
        "What is in these?".into(),
    );
    crate::app_wire::derive(&mut history);
    let same: Vec<String> = serde_json::from_value(shown["same"].clone()).unwrap();
    assert!(
        history.same.iter().all(|key| same.contains(key)),
        "{same:?}"
    );
    // Shown once.
    fixture.hub.show_firsts();
    assert_eq!(
        fixture
            .hub
            .lock()
            .messages
            .get(&Some(thread))
            .map_or(0, |messages| messages
                .iter()
                .filter(|m| m.from == wire::Sender::Owner)
                .count()),
        1
    );
    // An uploaded video goes as a private file the prompt names.
    let video = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media/tiny.mp4"),
    )
    .unwrap();
    write(
        &mut socket,
        json!({"type":"upload_start","upload":"first","kind":"video","mime":"video/mp4",
               "size":video.len(),"file_name":"first.mp4"}),
    );
    next_of(&mut socket, "upload_status");
    write(
        &mut socket,
        json!({"type":"upload_chunk","upload":"first","offset":0,"data":STANDARD.encode(&video)}),
    );
    assert_eq!(next_of(&mut socket, "upload_status")["complete"], true);
    write(
        &mut socket,
        json!({"type":"agents","request":"v","action":"create","args":{"cwd":"/tmp","project":"p",
            "prompt":"Edit this","attachments":[{"kind":"video","mime":"video/mp4","upload":"first"}]}}),
    );
    assert_eq!(next_of(&mut socket, "agents_result")["ok"], true);
    let sent = calls.lock().unwrap().last().unwrap().1.clone();
    let prompt = sent["prompt"].as_str().unwrap();
    assert!(
        prompt.starts_with("Current video:\nOriginal filename (quoted): \"first.mp4\""),
        "{prompt}"
    );
    let path: String = serde_json::from_str(
        prompt
            .lines()
            .find_map(|line| line.strip_prefix("Private local path (quoted): "))
            .unwrap(),
    )
    .unwrap();
    assert!(path.ends_with(".mp4"), "{path}");
    assert_eq!(std::fs::read(&path).unwrap(), video);
    // A project machine refuses files on this computer, as a chat's send does;
    // the files written for it go.
    let cache = fixture.directory.join("messaging-app-native-owner.media");
    let before = std::fs::read_dir(&cache).unwrap().count();
    write(
        &mut socket,
        json!({"type":"agents","request":"m","action":"create","args":{"cwd":"/tmp",
            "project":"machine","attachments":[notes]}}),
    );
    let refused = next_of(&mut socket, "agents_result");
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .is_some_and(|text| text.starts_with("Documents cannot reach")),
        "{refused}"
    );
    assert_eq!(std::fs::read_dir(&cache).unwrap().count(), before);
}

#[test]
fn a_chats_commands_are_its_agents_and_the_routers_own() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, _| match method {
        "agent_commands" => Some(Ok(json!({
            "id": null, "conversation_key": "conv-omp", "provider": "omp", "live": true,
            "commands": [
                {"name":"compact","description":"Manually compact the session context","hint":"[soft|remote|snapcompact] [focus]","source":"builtin"},
                {"name":"new","description":"Start a new session","hint":null,"source":"builtin"},
                {"name":"session","description":"Session management commands","hint":null,"source":"builtin"},
                {"name":"todo","description":"View or modify the agent's todo list","hint":"<subcommand>","source":"builtin"},
                {"name":"skill:writer","description":"Write well","hint":null,"source":"skill"}
            ]
        }))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let thread = app.create("■ omp / Worker", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[{"conversation_key":"conv-omp","destination":{"channel":"app","thread":thread}}]})
            .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"commands","args":{"topic":thread}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["action"], "commands");
    assert_eq!(reply["value"]["live"], true);
    let commands = reply["value"]["commands"].as_array().unwrap();
    let listed: Vec<(&str, &str)> = commands
        .iter()
        .map(|command| {
            (
                command["name"].as_str().unwrap(),
                command["source"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("agents", "muxscope"),
            ("compact", "builtin"),
            ("delete", "muxscope"),
            ("help", "muxscope"),
            ("keep", "muxscope"),
            ("mute", "muxscope"),
            ("new", "muxscope"),
            ("photo", "muxscope"),
            ("queue", "muxscope"),
            ("read", "muxscope"),
            ("skill:writer", "skill"),
            ("status", "muxscope"),
            ("stop", "muxscope"),
            ("todo", "muxscope"),
            ("unkeep", "muxscope"),
            ("unmute", "muxscope"),
        ]
    );
    let photo = commands.iter().find(|c| c["name"] == "photo").unwrap();
    assert_eq!(photo["hint"], "<path>");
    assert!(photo["description"].as_str().is_some_and(|d| !d.is_empty()));
    assert_eq!(commands[1]["hint"], "[soft|remote|snapcompact] [focus]");
    write(
        &mut socket,
        json!({"type":"agents","request":"u","action":"commands","args":{"topic":"t-unknown"}}),
    );
    assert_eq!(next_of(&mut socket, "error")["id"], "u");
    let calls = calls.lock().unwrap();
    assert_eq!(
        calls
            .iter()
            .map(|(method, _)| method.as_str())
            .collect::<Vec<_>>(),
        ["agent_commands"]
    );
    assert_eq!(calls[0].1, json!({"conversation_key":"conv-omp"}));
}

#[test]
fn interrupt_ends_a_chats_turn_and_reports_refusals_without_sending() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = Arc::new(Mutex::new(Vec::<(u64, String, Value)>::new()));
    let recorded = calls.clone();
    serve_control(socket_path.clone(), move |connection, method, params| {
        recorded
            .lock()
            .unwrap()
            .push((connection, method.to_owned(), params.clone()));
        let agent = |name: &str, state: &str| {
            json!({"id": format!("agent-{connection}-{name}"), "conversation_key": format!("conv-{name}"),
                   "process_key": format!("process-{name}"), "state": state,
                   "question_pending": name == "asking"})
        };
        match method {
            "list_agents" => Some(Ok(json!({"agents": [
                agent("ok", "running"),
                agent("idle", "idle"),
                agent("refused", "running"),
                agent("lost", "running"),
                agent("approval", "approval"),
                agent("asking", "input"),
            ]}))),
            "interrupt_agent" => {
                let id = params["id"].as_str().unwrap();
                let name = id.strip_prefix(&format!("agent-{connection}-")).unwrap();
                let refusal = |reason: &str| {
                    Some(Ok(
                        json!({"id": id, "interrupt_sent": false, "rejected": true, "reason": reason}),
                    ))
                };
                match name {
                    "ok" => Some(Ok(json!({"id": id, "interrupt_sent": true}))),
                    "idle" => refusal("not_running"),
                    "refused" => refusal("unavailable"),
                    _ => None,
                }
            }
            _ => Some(Err("unexpected".into())),
        }
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("muxscope").unwrap();
    let mut chats = std::collections::HashMap::new();
    let mut bound = Vec::new();
    for name in [
        "ok", "idle", "refused", "lost", "approval", "asking", "gone",
    ] {
        let thread = app
            .create(&format!("▶ muxscope / {name}"), Some(&group))
            .unwrap()
            .thread
            .unwrap();
        bound.push(json!({"conversation_key": format!("conv-{name}"),
                          "destination": {"channel":"app","thread":thread}}));
        chats.insert(name, thread);
    }
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({ "topics": bound }).to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    let mut interrupt = |request: &str, topic: &str| {
        write(
            &mut socket,
            json!({"type":"agents","request":request,"action":"interrupt","args":{"topic":topic}}),
        );
        loop {
            let reply = next(&mut socket);
            if reply["type"] == "agents_result" || reply["type"] == "error" {
                return reply;
            }
        }
    };
    let sent = |calls: &[(u64, String, Value)]| {
        calls
            .iter()
            .filter(|(_, method, _)| method == "interrupt_agent")
            .count()
    };

    let done = interrupt("1", &chats["ok"]);
    assert_eq!(
        (done["ok"].clone(), done["value"].clone()),
        (json!(true), json!({})),
        "{done}"
    );
    {
        let calls = calls.lock().unwrap();
        let methods: Vec<&str> = calls.iter().map(|(_, method, _)| method.as_str()).collect();
        assert_eq!(methods, ["list_agents", "interrupt_agent"]);
        assert_eq!(
            calls[1].2,
            json!({"id": format!("agent-{}-ok", calls[0].0)})
        );
        let state = fixture.hub.lock();
        assert!(state.incoming.is_empty(), "nothing is typed");
        assert!(
            state
                .messages
                .get(&Some(chats["ok"].clone()))
                .is_none_or(VecDeque::is_empty),
            "nothing is added to the chat"
        );
    }
    for (request, chat, says) in [
        ("2", "idle", "isn't working on a turn"),
        ("3", "refused", "didn't take the interrupt"),
    ] {
        let reply = interrupt(request, &chats[chat]);
        assert_eq!(
            (reply["ok"].clone(), reply["uncertain"].clone()),
            (json!(false), json!(false)),
            "{reply}"
        );
        assert!(reply["message"].as_str().unwrap().contains(says), "{reply}");
    }
    let before = sent(&calls.lock().unwrap());
    for (request, chat, says) in [
        ("4", "approval", "approval is waiting"),
        ("5", "asking", "question is waiting"),
        ("6", "gone", "not running"),
    ] {
        let reply = interrupt(request, &chats[chat]);
        assert_eq!(
            (reply["ok"].clone(), reply["uncertain"].clone()),
            (json!(false), json!(false)),
            "{reply}"
        );
        let message = reply["message"].as_str().unwrap();
        assert!(
            message.contains(says) && message.ends_with("Nothing was interrupted."),
            "{reply}"
        );
    }
    assert_eq!(
        sent(&calls.lock().unwrap()),
        before,
        "refused before sending"
    );
    assert_eq!(interrupt("7", "t-unknown")["type"], "error");
    let lost = interrupt("8", &chats["lost"]);
    assert_eq!(
        (lost["ok"].clone(), lost["uncertain"].clone()),
        (json!(false), json!(true)),
        "{lost}"
    );
    assert_eq!(sent(&calls.lock().unwrap()), before + 1, "never resent");
}

#[test]
fn stop_ends_a_chats_exact_agent_on_one_connection_and_reports_refusals() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = Arc::new(Mutex::new(Vec::<(u64, String, Value)>::new()));
    let recorded = calls.clone();
    // Agent handles belong to the connection that listed them, as in the core.
    serve_control(socket_path.clone(), move |connection, method, params| {
        recorded
            .lock()
            .unwrap()
            .push((connection, method.to_owned(), params.clone()));
        let agent = |name: &str, conversation: &str, state: &str| {
            json!({"id": format!("agent-{connection}-{name}"), "conversation_key": conversation,
                   "process_key": format!("process-{name}"), "state": state,
                   "question_pending": name == "asking"})
        };
        match method {
            "list_agents" => Some(Ok(json!({"agents": [
                agent("ok", "conv-ok", "idle"),
                agent("refused", "conv-refused", "running"),
                agent("lost", "conv-lost", "running"),
                agent("twin-1", "conv-twins", "idle"),
                agent("twin-2", "conv-twins", "idle"),
                agent("approval", "conv-approval", "approval"),
                agent("asking", "conv-asking", "input"),
            ]}))),
            "list_history" => Some(Ok(json!({"entries": []}))),
            "close_agent" => {
                let id = params["id"].as_str().unwrap();
                let Some(name) = id.strip_prefix(&format!("agent-{connection}-")) else {
                    return Some(Err("Unknown agent".into()));
                };
                match name {
                    "ok" => Some(Ok(json!({"id": id, "terminated": true}))),
                    "refused" => Some(Ok(json!({"id": id, "terminated": false, "rejected": true}))),
                    _ => None,
                }
            }
            _ => Some(Err("unexpected".into())),
        }
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("muxscope").unwrap();
    let mut chats = std::collections::HashMap::new();
    let mut bound = Vec::new();
    for name in [
        "ok", "refused", "lost", "twins", "approval", "asking", "gone", "busy",
    ] {
        let thread = app
            .create(&format!("▶ muxscope / {name}"), Some(&group))
            .unwrap()
            .thread
            .unwrap();
        let pending = if name == "busy" {
            json!({"kind":"input","sequence":1})
        } else {
            Value::Null
        };
        bound.push(
            json!({"conversation_key": format!("conv-{name}"), "pending": pending,
                          "destination": {"channel":"app","thread":thread}}),
        );
        chats.insert(name, thread);
    }
    let unbound = app
        .create("✓ muxscope / unbound", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({ "topics": bound }).to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    let mut stop = |request: &str, topic: &str| {
        write(
            &mut socket,
            json!({"type":"agents","request":request,"action":"stop","args":{"topic":topic}}),
        );
        loop {
            let reply = next(&mut socket);
            if reply["type"] == "agents_result" || reply["type"] == "error" {
                assert!(reply["request"] == request || reply["id"] == request);
                return reply;
            }
        }
    };
    let closes = |calls: &[(u64, String, Value)]| {
        calls
            .iter()
            .filter(|(_, method, _)| method == "close_agent")
            .count()
    };

    let stopped = stop("1", &chats["ok"]);
    assert_eq!(stopped["type"], "agents_result");
    assert_eq!(stopped["ok"], true, "{stopped}");
    assert_eq!(stopped["value"], json!({}));
    {
        let calls = calls.lock().unwrap();
        let methods: Vec<&str> = calls.iter().map(|(_, method, _)| method.as_str()).collect();
        assert_eq!(methods, ["list_agents", "list_history", "close_agent"]);
        assert!(
            calls
                .iter()
                .all(|(connection, ..)| *connection == calls[0].0)
        );
        assert_eq!(
            calls[2].2,
            json!({"id": format!("agent-{}-ok", calls[0].0), "guard_state": true})
        );
    }
    // Nothing is typed into the agent or added to the chat.
    {
        let state = fixture.hub.lock();
        assert!(state.incoming.is_empty());
        assert!(
            state
                .messages
                .get(&Some(chats["ok"].clone()))
                .is_none_or(VecDeque::is_empty)
        );
    }

    let refused = stop("2", &chats["refused"]);
    assert_eq!(refused["ok"], false);
    assert_eq!(refused["uncertain"], false);
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("Resolve it in the agent's terminal"),
        "{refused}"
    );
    // Refused before any signal: no agent, two agents, or an open approval or question.
    let before = closes(&calls.lock().unwrap());
    for (request, chat, says) in [
        ("3", "gone", "not running"),
        ("4", "twins", "Several agents"),
        ("5", "approval", "approval is waiting"),
        ("6", "asking", "question is waiting"),
    ] {
        let reply = stop(request, &chats[chat]);
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(reply["uncertain"], false, "{reply}");
        assert!(reply["message"].as_str().unwrap().contains(says), "{reply}");
    }
    assert_eq!(closes(&calls.lock().unwrap()), before);
    // A chat without an agent, or with a router operation in flight, is refused at once.
    for (request, chat) in [("7", &unbound), ("8", &chats["busy"])] {
        assert_eq!(stop(request, chat)["type"], "error");
    }
    assert_eq!(stop("9", "t-unknown")["type"], "error");

    // A lost reply is uncertain and never resent.
    let lost = stop("10", &chats["lost"]);
    assert_eq!(lost["ok"], false);
    assert_eq!(lost["uncertain"], true, "{lost}");
    assert_eq!(closes(&calls.lock().unwrap()), before + 1);
    // The next request opens a fresh connection and lists agents there.
    let again = stop("11", &chats["ok"]);
    assert_eq!(again["ok"], true, "{again}");
    let calls = calls.lock().unwrap();
    let last = calls.last().unwrap();
    assert_eq!(last.1, "close_agent");
    assert_eq!(last.2["id"], format!("agent-{}-ok", last.0));
    assert!(last.0 > calls[0].0);
}

#[test]
fn chat_pictures_are_set_shown_to_every_device_and_fetched() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("muxscope").unwrap();
    let topic = app
        .create("✓ muxscope / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    let (mut other, _, _) = pair(&fixture);
    let avatar = |socket: &mut Client, request: &str, args: Value| {
        write(
            socket,
            json!({"type":"agents","request":request,"action":"avatar","args":args}),
        );
        loop {
            let reply = next(socket);
            if reply["type"] == "agents_result" || reply["type"] == "error" {
                return reply;
            }
        }
    };
    let set = avatar(&mut socket, "e", json!({"topic":topic,"emoji":" 🦀 "}));
    assert_eq!(set["ok"], true, "{set}");
    assert_eq!(set["value"], json!({}));
    let shown = next_of(&mut other, "topic");
    assert_eq!(shown["topic"]["avatar"], json!({"emoji":"🦀"}));

    // A real one-pixel PNG.
    let png = STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=")
        .unwrap();
    let set = avatar(
        &mut socket,
        "i",
        json!({"topic":topic,"image":STANDARD.encode(&png),"mime":"image/png"}),
    );
    assert_eq!(set["ok"], true, "{set}");
    let shown = next_of(&mut other, "topic");
    let id = shown["topic"]["avatar"]["image"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(id.starts_with("avatar-"), "{id}");
    write(&mut other, json!({"type":"fetch","blob":id,"request":"f"}));
    let fetched = next_of(&mut other, "blob");
    assert_eq!(fetched["mime"], "image/png");
    assert_eq!(
        STANDARD.decode(fetched["data"].as_str().unwrap()).unwrap(),
        png
    );
    // A device that connects later sees it in its snapshot.
    let (_late, _, snapshot) = pair(&fixture);
    assert_eq!(snapshot["topics"][0]["avatar"], json!({"image": id}));

    for (request, args) in [
        (
            "both",
            json!({"topic":topic,"emoji":"🦀","image":STANDARD.encode(&png),"mime":"image/png"}),
        ),
        ("spaced", json!({"topic":topic,"emoji":"a b"})),
        (
            "encoding",
            json!({"topic":topic,"image":"%%%","mime":"image/png"}),
        ),
        (
            "type",
            json!({"topic":topic,"image":STANDARD.encode(&png),"mime":"image/jpeg"}),
        ),
        (
            "text",
            json!({"topic":topic,"image":STANDARD.encode(b"plain text"),"mime":"image/png"}),
        ),
        ("root", json!({"emoji":"🦀"})),
        ("unknown", json!({"topic":"t1","emoji":"🦀"})),
    ] {
        let refused = avatar(&mut socket, request, args);
        assert_eq!(refused["type"], "error", "{request}: {refused}");
        assert_eq!(refused["id"], request);
    }
    assert_eq!(
        fixture.hub.lock().topic(&topic).unwrap().avatar,
        Some(wire::Avatar {
            emoji: None,
            image: Some(id.clone())
        })
    );

    let removed = avatar(&mut socket, "r", json!({"topic":topic}));
    assert_eq!(removed["ok"], true, "{removed}");
    let shown = next_of(&mut other, "topic");
    assert!(shown["topic"].get("avatar").is_none(), "{shown}");
    write(&mut other, json!({"type":"fetch","blob":id,"request":"g"}));
    assert_eq!(next_of(&mut other, "error")["id"], "g");
}

#[test]
fn delete_names_a_chats_or_history_entrys_conversation_and_refusals_are_errors() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| match method {
        "delete_agent" if params["agent"] == "conv-busy" => Some(Ok(json!({
            "agent": "conv-busy", "deleted": false, "rejected": true,
            "reason": "It is working, asking, or waiting on an approval; wait for it, or interrupt it first"
        }))),
        "delete_agent" => Some(Ok(
            json!({"agent":params["agent"],"deleted":true,"topics":1}),
        )),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let thread = app.create("✓ omp / Worker", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[{"conversation_key":"conv-omp","destination":{"channel":"app","thread":thread}}]})
            .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"delete","args":{"topic":thread}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["value"], json!({"conversation_key":"conv-omp"}));
    write(
        &mut socket,
        json!({"type":"agents","request":"h","action":"delete","args":{"conversation_key":"conv-old"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(
        reply["value"],
        json!({"conversation_key":"conv-old"}),
        "{reply}"
    );
    // The worker's refusal changed nothing and reaches the app as an error.
    write(
        &mut socket,
        json!({"type":"agents","request":"b","action":"delete","args":{"conversation_key":"conv-busy"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(
        reply["message"],
        "It is working, asking, or waiting on an approval; wait for it, or interrupt it first. Nothing was deleted."
    );
    // Another person's agent, an unbound chat, and nothing named never reach the worker.
    let peer = muxscope_protocol::peer_key(
        "ana",
        &muxscope_protocol::serialized_key("conversation", &["claude", "abc"]),
    )
    .unwrap();
    for (request, args) in [
        ("p", json!({"conversation_key":peer})),
        ("u", json!({"topic":"t999"})),
        ("m", json!({})),
    ] {
        write(
            &mut socket,
            json!({"type":"agents","request":request,"action":"delete","args":args}),
        );
        let refused = loop {
            let frame = next(&mut socket);
            if matches!(frame["type"].as_str(), Some("error" | "agents_result")) {
                break frame;
            }
        };
        assert!(refused["ok"] != true, "{request}: {refused}");
    }
    let calls = calls.lock().unwrap();
    let agents: Vec<&Value> = calls.iter().map(|(_, params)| &params["agent"]).collect();
    assert_eq!(
        agents,
        [&json!("conv-omp"), &json!("conv-old"), &json!("conv-busy")]
    );
    assert!(calls.iter().all(|(method, _)| method == "delete_agent"));
}

#[test]
fn the_overview_reaches_the_app_with_clean_titles_and_chats() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let _calls = fake_control(socket_path.clone(), |method, _| match method {
        "overview" => Some(Ok(json!({
            "as_of_ms": 5,
            "attention": [{"id":"agent-1","title":"✳ Review","provider":"claude","project":"coach",
                "state":"question","detail":"Which file?","updated_ms":4,"conversation_key":"conv-coach"}],
            "running": [], "ready": [],
            "ended": [{"id":"history-2","title":"","provider":"codex","project":"site","state":"exited",
                "updated_ms":3,"conversation_key":"conv-old","kept":false,"ephemeral":true,"deletes_ms":99}],
            "projects": [{"name":"coach","attention":1,"running":0,"ready":0}],
            "schedules": {"available":true,"worker_running":false,"paused":2,
                "next":[{"id":"daily","provider":"codex","project":"site","prompt":"Report","reminder":false,"next_ms":9}],
                "problems":[{"id":"broken","provider":"codex","project":"site","prompt":"Fix","reminder":false,"status":"uncertain","at_ms":2}]},
            "tasks": {"available":true,"timezone":"Europe/Athens","pending":1,"message":null,
                "items":[{"id":"t1","title":"Pay","project":null,"due_ms":1,"all_day":true,"deadline":true,"overdue":true}]}
        }))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("coach").unwrap();
    let thread = app
        .create("? coach / Review", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[{"conversation_key":"conv-coach","destination":{"channel":"app","thread":thread}}]})
            .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"o","action":"overview"}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    let overview: wire::Overview = serde_json::from_value(reply["value"].clone()).unwrap();
    assert_eq!(overview.attention[0].title, "Review");
    assert_eq!(overview.attention[0].state, wire::TopicState::Question);
    assert_eq!(
        overview.attention[0].topic.as_deref(),
        Some(thread.as_str())
    );
    assert_eq!(overview.ended[0].title, "Codex");
    assert_eq!(overview.ended[0].state, wire::TopicState::Exited);
    assert_eq!(overview.ended[0].topic, None);
    assert_eq!(overview.ended[0].deletes_ms, Some(99));
    assert!(overview.ended[0].ephemeral);
    assert!(!overview.attention[0].ephemeral);
    assert!(!overview.attention[0].kept);
    assert_eq!(overview.attention[0].deletes_ms, None);
    assert_eq!(overview.schedules.next[0].next_ms, Some(9));
    assert_eq!(overview.schedules.paused, 2);
    assert_eq!(
        overview.schedules.problems[0].problem,
        Some(wire::ScheduleProblem::Uncertain)
    );
    assert_eq!(overview.tasks.items[0].project, None);
    assert!(overview.tasks.items[0].overdue);
    assert_eq!(overview.projects[0].attention, 1);
}

#[test]
fn the_canvas_and_its_screens_reach_the_app_without_terminal_handles() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| match method {
        "canvas" => Some(Ok(json!({
            "as_of_ms": 5,
            "windows": [
                {"key":"conv-lead","id":"agent-1","title":"✳ Lead","provider":"claude","project":"coach",
                 "state":"running","detail":"","updated_ms":4,"conversation_key":"conv-lead",
                 "pane":"%3","pid":7,"process_key":"p1","x":2,"y":3,"w":80,"h":24,"kept":true},
                {"key":"conv-out","id":"agent-2","title":"","provider":"omp","project":"coach",
                 "state":"idle","detail":"","updated_ms":3,"conversation_key":"conv-out","parent":"conv-lead",
                 "pane":"","pid":8,"process_key":"p2","x":86,"y":3,"w":80,"h":24,
                 "peek":[{"owner":true,"response":false,"text":"Go","ts_ms":1}]}
            ],
            "frames": [{"project":"coach","state":"running","x":0,"y":0,"w":168,"h":28}]
        }))),
        "canvas_move" | "canvas_tidy" => Some(Ok(json!({}))),
        "list_agents" => Some(Ok(json!({"agents": [
            {"id":"agent-1","conversation_key":"conv-lead","pane":"%3"},
            {"id":"agent-2","conversation_key":"conv-out","pane":""}
        ]}))),
        "screen" => {
            assert_eq!(params["id"], "agent-1");
            Some(Ok(json!({"id":"agent-1","cols":100,"rows":30,"hash":"h2",
                "lines":[[{"t":"$ ls","fg":"2","b":true}],[]]})))
        }
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("coach").unwrap();
    let mut chat = |name: &str| app.create(name, Some(&group)).unwrap().thread.unwrap();
    let (lead, out, gone) = (
        chat("▶ coach / Lead"),
        chat("✓ coach / Out"),
        chat("■ coach / Gone"),
    );
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[
            {"conversation_key":"conv-lead","destination":{"channel":"app","thread":lead}},
            {"conversation_key":"conv-out","destination":{"channel":"app","thread":out}},
            {"conversation_key":"conv-gone","destination":{"channel":"app","thread":gone}}
        ]})
        .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"canvas"}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    let canvas: wire::Canvas = serde_json::from_value(reply["value"].clone()).unwrap();
    assert_eq!(canvas.windows[0].title, "Lead");
    assert!(canvas.windows[0].kept);
    assert!(!canvas.windows[1].kept);
    assert_eq!(canvas.windows[0].topic.as_deref(), Some(lead.as_str()));
    assert!(canvas.windows[0].terminal);
    assert_eq!(canvas.windows[1].title, "Omp");
    assert_eq!(canvas.windows[1].parent.as_deref(), Some("conv-lead"));
    assert!(!canvas.windows[1].terminal);
    assert_eq!(canvas.windows[1].peek[0].text, "Go");
    assert_eq!(canvas.frames[0].state, wire::FrameState::Running);
    for field in ["pane", "pid", "process_key", "id"] {
        assert!(
            reply["value"]["windows"][0].get(field).is_none(),
            "{field} leaked"
        );
    }

    write(
        &mut socket,
        json!({"type":"agents","request":"m","action":"canvas_move",
               "args":{"moves":[{"key":"conv-lead","x":-40,"y":12,"extra":1}],
                       "sizes":[{"key":"conv-lead","h":40}]}}),
    );
    assert_eq!(next_of(&mut socket, "agents_result")["ok"], true);
    write(
        &mut socket,
        json!({"type":"agents","request":"t","action":"canvas_tidy"}),
    );
    assert_eq!(next_of(&mut socket, "agents_result")["ok"], true);

    write(
        &mut socket,
        json!({"type":"agents","request":"s1","action":"screens","args":{"topics":[
            {"topic":lead},{"topic":out},{"topic":gone},{"topic":"unknown"}]}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        reply["value"]["screens"],
        json!([
            {"topic":lead,"hash":"h2","cols":100,"rows":30,"lines":[[{"t":"$ ls","fg":"2","b":true}],[]]},
            {"topic":out,"unavailable":"no_terminal"},
            {"topic":gone,"unavailable":"not_live"},
            {"topic":"unknown","unavailable":"not_live"}
        ])
    );
    write(
        &mut socket,
        json!({"type":"agents","request":"s2","action":"screens","args":{"topics":[{"topic":lead,"hash":"h2"}]}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(
        reply["value"]["screens"],
        json!([{"topic":lead,"hash":"h2"}])
    );
    let too_many: Vec<Value> = (0..25).map(|_| json!({"topic": lead})).collect();
    write(
        &mut socket,
        json!({"type":"agents","request":"s3","action":"screens","args":{"topics":too_many}}),
    );
    assert_eq!(next_of(&mut socket, "error")["id"], "s3");

    let calls = calls.lock().unwrap();
    let moved = calls
        .iter()
        .find(|(method, _)| method == "canvas_move")
        .unwrap();
    assert_eq!(
        moved.1,
        json!({"moves":[{"key":"conv-lead","x":-40,"y":12}],"sizes":[{"key":"conv-lead","h":40}],"exited":false})
    );
    assert!(calls.iter().any(|(method, _)| method == "canvas_tidy"));
}

#[test]
fn mentions_add_a_references_block_for_names_still_in_the_text() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("muxscope").unwrap();
    let other = app.create("✓ muxscope / ✳ Helper", Some(&group)).unwrap();
    let helper = other.thread.clone().unwrap();
    let destination = app.create("✓ muxscope / tests", Some(&group)).unwrap();
    let topic = destination.thread.clone().unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-owner.json"),
        json!({"topics":[{"provider":"claude","conversation_key":"k1",
                          "destination":{"thread":helper}}]})
        .to_string(),
    )
    .unwrap();
    let (mut socket, _token, _snapshot) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"send","client_id":"m","topic":topic,"text":"ask @Helper",
               "mentions":[{"kind":"agent","id":helper},{"kind":"agent","id":topic}]}),
    );
    next_of(&mut socket, "sent");
    let message = next_of(&mut socket, "message")["message"].clone();
    assert_eq!(
        message["text"],
        "ask @Helper\n\nMuxscope references:\n- @Helper: Muxscope agent in project muxscope (claude), conversation_key k1"
    );
    write(
        &mut socket,
        json!({"type":"send","client_id":"t","topic":topic,"text":"see @task",
               "mentions":[{"kind":"task","id":"x"}]}),
    );
    assert_eq!(next_of(&mut socket, "send_failed")["client_id"], "t");
}

#[test]
fn overview_agents_carry_their_peek() {
    let shown = overview(&json!({
        "attention": [],
        "running": [{"id":"a1","title":"Work","provider":"codex","project":"p","state":"running",
            "detail":"","updated_ms":1,"conversation_key":"k1",
            "peek":[{"owner":true,"response":false,"text":"Fix it","ts_ms":1},
                {"owner":false,"response":true,"text":"Reading","ts_ms":2}]}],
        "ready": [{"id":"a2","title":"Idle","provider":"pi","project":"p","state":"idle",
            "detail":"","updated_ms":1,"conversation_key":"k2"}],
        "ended": [], "projects": [], "schedules": {}, "tasks": {},
    }));
    assert_eq!(
        shown.running[0].peek,
        [
            wire::OverviewMessage {
                owner: true,
                response: false,
                text: "Fix it".into(),
                ts_ms: 1
            },
            wire::OverviewMessage {
                owner: false,
                response: true,
                text: "Reading".into(),
                ts_ms: 2
            }
        ]
    );
    // An agent without a transcript has none, and the wire leaves it out.
    assert!(shown.ready[0].peek.is_empty());
    assert!(json!(shown.ready[0]).get("peek").is_none());
}

#[test]
fn team_places_map_conversations_to_bound_chats() {
    let bindings = std::collections::HashMap::from([
        (
            "t-lead".to_owned(),
            json!({"conversation_key": "conv-lead"}),
        ),
        ("t-a".to_owned(), json!({"conversation_key": "conv-a"})),
        ("t-b".to_owned(), json!({"conversation_key": "conv-b"})),
        (
            "t-free".to_owned(),
            json!({"conversation_key": "conv-free"}),
        ),
    ]);
    let teams = json!({"teams": [
        {"manager": "conv-lead", "members": ["conv-a", "conv-unbound"]},
        // A manager without a chat still leaves its members in a team.
        {"manager": "conv-chatless", "members": ["conv-b", "conv-a"]},
    ], "managers": {"conv-a": ["conv-chatless", "conv-lead"], "conv-unbound": ["conv-lead"],
        "conv-b": ["conv-chatless"]}});
    let places = placements(&bindings, &teams);
    assert!(places["t-lead"].manager && places["t-lead"].managers.is_empty());
    assert_eq!(places["t-a"].managers, vec!["t-lead".to_owned()]);
    assert!(!places["t-b"].manager && places["t-b"].managers.is_empty());
    assert!(!places.contains_key("t-free"));
    assert_eq!(places.len(), 3);
}

/// A worker entry of a machine agent: pid 0, empty host tmux fields, and
/// `machine` with the machine's own place.
fn machine_entry(state: &str) -> Value {
    json!({
        "id": "h1", "provider": "claude", "title": "Groceries", "project": "groceries",
        "state": "idle", "pid": 0, "pane": "", "window": "", "tmux_session_id": "",
        "sessions": [], "updated_ms": 5,
        "conversation_key": "muxscope:machine:v1/9:groceries/4:abcd",
        "machine": {"name": "groceries", "state": state, "pid": 170, "pane": "%3",
                    "window": "@1", "session": "$0", "host_pane": null},
    })
}

#[test]
fn machine_agents_carry_their_machine_and_their_screen() {
    let entries = history_entries(&json!([machine_entry("stopped"), {
        "id": "h2", "provider": "omp", "title": "Local", "project": "muxscope",
        "state": "idle", "updated_ms": 4, "conversation_key": "local", "pane": "%1",
    }]));
    assert_eq!(
        entries[0].machine,
        Some(wire::AgentMachine {
            name: "groceries".into(),
            state: wire::MachineState::Stopped
        })
    );
    assert_eq!(entries[1].machine, None);
    let value = serde_json::to_value(&entries[1]).unwrap();
    assert!(value.get("machine").is_none(), "absent for local agents");

    // A running machine's agent has a screen though its host pane is empty;
    // a stopped or unreachable one has none.
    assert!(has_terminal(&machine_entry("running")));
    assert!(!has_terminal(&machine_entry("unreachable")));
    assert!(!has_terminal(&json!({"pane": ""})));
    assert!(has_terminal(&json!({"pane": "%1"})));
    // A name no machine can have is not a machine.
    let mut bad = machine_entry("running");
    bad["machine"]["name"] = json!("Not A Name");
    assert_eq!(crate::app_wire::machine_from_entry(&bad), None);
    // A state this plugin does not know reads unreachable, never running.
    let mut unknown = machine_entry("running");
    unknown["machine"]["state"] = json!("rebooting");
    assert_eq!(
        crate::app_wire::machine_from_entry(&unknown).unwrap().state,
        wire::MachineState::Unreachable
    );

    let canvas = canvas(&json!({"windows": [machine_entry("running")],
        "colors": [{"project": "ended", "color": 5}, {"project": "theirs", "person": "ana", "color": 2},
                   {"project": "bad", "color": 12}, {"color": 1}]}));
    assert_eq!(
        canvas.colors,
        [
            wire::CanvasColor {
                project: "ended".into(),
                person: None,
                color: 5
            },
            wire::CanvasColor {
                project: "theirs".into(),
                person: Some("ana".into()),
                color: 2
            },
        ]
    );
    assert!(canvas.windows[0].terminal);
    assert_eq!(
        canvas.windows[0].machine.as_ref().unwrap().name,
        "groceries"
    );
    let overview = overview(&json!({"ended": [machine_entry("stopped")]}));
    assert_eq!(
        overview.ended[0].machine.as_ref().unwrap().state,
        wire::MachineState::Stopped
    );
}

#[test]
fn the_admin_flag_is_read_again_before_refusing_admin_only() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, _| match method {
        "people" => Some(Ok(
            json!({"me": {"name": "georgi", "display_name": "Georgi", "admin": true}, "people": []}),
        )),
        "instances" => Some(Ok(json!({"instances": []}))),
        _ => Some(Err("unexpected".into())),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    // The plugin started believing it is not the admin; the worker now says it is.
    write(
        &mut socket,
        json!({"type":"people","request":"a","action":"instances"}),
    );
    let reply = next_of(&mut socket, "people_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["value"], json!({"instances": []}));
    // Once read, the flag holds: no second `people` call.
    write(
        &mut socket,
        json!({"type":"people","request":"b","action":"instances"}),
    );
    assert_eq!(next_of(&mut socket, "people_result")["ok"], true);
    let methods = |calls: &Mutex<Vec<(String, Value)>>| -> Vec<String> {
        calls
            .lock()
            .unwrap()
            .iter()
            .map(|(method, _)| method.clone())
            .collect()
    };
    assert_eq!(methods(&calls), ["people", "instances", "instances"]);
    // A person who is not the admin is still refused, sending nothing else.
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, _| match method {
        "people" => Some(Ok(
            json!({"me": {"name": "ana", "display_name": "Ana", "admin": false}, "people": []}),
        )),
        _ => Some(Ok(json!({}))),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"people","request":"c","action":"instances"}),
    );
    let reply = next_of(&mut socket, "people_result");
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["reason"], "admin_only");
    assert_eq!(methods(&calls), ["people"]);
}

#[test]
fn machine_refusals_reach_devices_as_a_reason_and_a_sentence() {
    let mut payload = json!({});
    explain(
        &mut payload,
        &anyhow::anyhow!("machine_stopped: The machine groceries is stopped."),
    );
    assert_eq!(payload["reason"], "machine_stopped");
    assert_eq!(payload["message"], "The machine groceries is stopped.");
    for (code, reason) in [
        ("machine_unreachable", wire::Refusal::Unreachable),
        ("machine_unavailable", wire::Refusal::Unavailable),
        ("machine_unsupported", wire::Refusal::Unsupported),
    ] {
        let text = format!("{code}: Why.");
        assert_eq!(wire::Refusal::parse(&text), Some((reason, "Why.")));
        // Without a sentence, the plugin's own.
        let bare = format!("{code}: ");
        assert_eq!(
            wire::Refusal::parse(&bare),
            Some((reason, reason.sentence()))
        );
    }
    let mut payload = json!({});
    explain(&mut payload, &anyhow::anyhow!("No live agent"));
    assert_eq!(payload["message"], "No live agent");
    assert!(payload.get("reason").is_none());
    assert_eq!(wire::Refusal::parse("machine_rebooting: x"), None);
    assert_eq!(wire::Refusal::parse("The machine_stopped: x"), None);
}

#[test]
fn media_urls_say_gone_only_for_removed_copies_and_end_on_revocation() {
    use std::io::{Read, Write};
    let fixture = fixture();
    let (mut socket, token, _) = pair(&fixture);
    // A valid video with a long tail, so its response outlasts the socket buffers.
    let source = fixture.directory.join("long.mp4");
    let mut bytes = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media/tiny.mp4"),
    )
    .unwrap();
    let tail = 64 * 1024 * 1024;
    bytes.resize(bytes.len() + tail, 0);
    std::fs::write(&source, &bytes).unwrap();
    let (video, removed) = {
        let mut media = fixture.hub.media();
        let staged = crate::media_store::Store::stage_media(
            media.directory(),
            &source,
            muxscope_media::video::Linked::Video,
        )
        .unwrap();
        let video = media.commit(staged, None).unwrap();
        let mut png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png, 1, 1);
            encoder.set_color(png::ColorType::Grayscale);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[1]).unwrap();
        }
        let image = muxscope_media::Image::from_bytes(png).unwrap();
        let removed = media.pin_image(&image, None, None, false).unwrap();
        media.remove(&removed);
        (video, removed)
    };
    let ask = |socket: &mut Client, blob: &str| {
        write(socket, json!({"type":"media","request":"r","blob":blob}));
        next_of(socket, "media_result")
    };
    let unknown = ask(&mut socket, "m-00000000000000000000000000000000");
    assert_eq!(unknown["ok"], false, "{unknown}");
    assert!(unknown.get("gone").is_none(), "{unknown}");
    assert_eq!(unknown["message"], "Unknown media");
    let gone = ask(&mut socket, &removed);
    assert_eq!(
        (gone["ok"].clone(), gone["gone"].clone()),
        (json!(false), json!(true)),
        "{gone}"
    );
    let granted = ask(&mut socket, &video);
    let url = granted["url"].as_str().unwrap().to_owned();

    let mut stream = TcpStream::connect(fixture.address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(stream, "GET {url} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let mut first = vec![0; 64 * 1024];
    stream.read_exact(&mut first).unwrap();
    assert!(first.starts_with(b"HTTP/1.1 200 OK"));
    let store = crate::app_devices::store_for(&fixture.directory);
    let device = store
        .read()
        .unwrap()
        .authenticate(&token)
        .unwrap()
        .id
        .clone();
    store.revoke(&device).unwrap();
    let mut rest = Vec::new();
    let _ = stream.read_to_end(&mut rest);
    assert!(
        first.len() + rest.len() < bytes.len(),
        "the whole response went after the device was revoked"
    );
}

#[test]
fn a_session_s_end_is_logged_as_a_fixed_phrase() {
    let io = |kind| -> Result<()> {
        Err(tungstenite::Error::Io(std::io::Error::new(kind, "private detail")).into())
    };
    assert_eq!(ending(&Ok(())), "closed");
    assert_eq!(
        ending(&Err(anyhow::anyhow!("Idle app connection"))),
        "no frame from the app for 70s"
    );
    assert_eq!(ending(&io(ErrorKind::WouldBlock)), "a write timed out");
    assert_eq!(
        ending(&io(ErrorKind::ConnectionReset)),
        "the connection failed"
    );
    assert_eq!(
        ending(&Err(tungstenite::Error::ConnectionClosed.into())),
        "closed"
    );
    assert_eq!(
        ending(&Err(anyhow::anyhow!("text a user wrote"))),
        "an error"
    );
}

/// A device's burst of reads on connect: more than run at once wait their
/// turn and all are answered; only past a connection's queue is one refused
/// `busy`, having run nothing.
#[test]
fn a_burst_of_calls_waits_its_turn_and_every_one_is_answered() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, _| match method {
        "scheduler_status" => {
            thread::sleep(Duration::from_millis(20));
            Some(Ok(json!({"running":true,"schedules":[]})))
        }
        _ => Some(Ok(json!({}))),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    let answered = |socket: &mut Client, count: usize| {
        let mut ok = std::collections::HashSet::new();
        let mut busy = std::collections::HashSet::new();
        while ok.len() + busy.len() < count {
            let value = next(socket);
            match value["type"].as_str() {
                Some("schedule_result") => {
                    assert_eq!(value["ok"], true, "{value}");
                    ok.insert(value["request"].as_str().unwrap().to_owned());
                }
                Some("error") => {
                    assert_eq!(value["code"], "busy", "{value}");
                    busy.insert(value["id"].as_str().unwrap().to_owned());
                }
                _ => {}
            }
        }
        (ok, busy)
    };
    for request in 0..20 {
        write(
            &mut socket,
            json!({"type":"schedule","request":format!("a{request}"),"action":"list"}),
        );
    }
    let (ok, busy) = answered(&mut socket, 20);
    assert_eq!((ok.len(), busy.len()), (20, 0));

    // Past what one connection may have waiting, the rest are refused busy and never run.
    let before = calls.lock().unwrap().len();
    let sent = MAX_CALLS + MAX_WAITING_PER_CONNECTION + 10;
    for request in 0..sent {
        write(
            &mut socket,
            json!({"type":"schedule","request":format!("b{request}"),"action":"list"}),
        );
    }
    let (ok, busy) = answered(&mut socket, sent);
    assert!(!busy.is_empty(), "nothing was refused");
    assert!(
        ok.len() >= MAX_CALLS + MAX_WAITING_PER_CONNECTION,
        "{}",
        ok.len()
    );
    assert!(ok.is_disjoint(&busy));
    thread::sleep(Duration::from_millis(100));
    assert_eq!(
        calls.lock().unwrap().len() - before,
        ok.len(),
        "a refused call ran"
    );
}

/// A project another person shares is a group here before it has any agent,
/// named for its sharer, so the person sees it and can start one there.
#[test]
fn a_received_project_with_no_agents_is_a_group_named_for_its_sharer() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let _calls = fake_control(socket_path.clone(), |method, _| match method {
        "shares" => Some(Ok(json!({"given": [], "received": [
            {"id": "s-1", "project": "qa-hello", "person": "test", "by": "Test", "state": "linked"}
        ]}))),
        "people" => Some(Ok(
            json!({"me": {"name": "qa1", "display_name": "QA", "admin": false},
                                   "people": []}),
        )),
        _ => Some(Ok(json!({}))),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"shares","request":"s","action":"list"}),
    );
    let mut group = None;
    let mut listed = None;
    for _ in 0..200 {
        let value = next(&mut socket);
        if value["type"] == "group" && value["group"]["name"] == "qa-hello" {
            group = Some(value["group"].clone());
        }
        if value["type"] == "shares_result" {
            listed = Some(value["value"].clone());
        }
        if group.is_some() && listed.is_some() {
            break;
        }
    }
    let (group, listed) = (
        group.expect("no group event"),
        listed.expect("no shares reply"),
    );
    assert_eq!(group["shared_by"], "Test", "{group}");
    assert_eq!(listed["received"][0]["group"], group["id"], "{listed}");
    // Asked again, it is the same group.
    write(
        &mut socket,
        json!({"type":"shares","request":"t","action":"list"}),
    );
    let again = next_of(&mut socket, "shares_result");
    assert_eq!(again["value"]["received"][0]["group"], group["id"]);
}

#[test]
fn an_app_that_drops_its_socket_unclosed_is_not_a_protocol_error() {
    let left: Result<()> = Err(tungstenite::Error::Protocol(
        tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
    )
    .into());
    assert_eq!(ending(&left), "the app left without closing");
    let broken: Result<()> = Err(tungstenite::Error::Protocol(
        tungstenite::error::ProtocolError::NonZeroReservedBits,
    )
    .into());
    assert_eq!(ending(&broken), "a protocol error");
}

/// With a person's Master off, the chats of the project kept for it reach no
/// device: not in a snapshot, never as a topic event, and their history
/// rows link no chat.
#[test]
fn chats_of_the_project_kept_for_a_master_that_is_off_reach_no_device() {
    let fixture = fixture();
    {
        let mut state = fixture.hub.lock();
        state.has_master = false;
        state.kept_master = "master".into();
    }
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let kept = app.create_group("master").unwrap();
    let old = app.create("✓ Master", Some(&kept)).unwrap().thread.unwrap();
    let group = app.create_group("pinebox").unwrap();
    let shown = app
        .create("✓ pinebox / plan", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (_socket, _, snapshot) = pair(&fixture);
    let topics: Vec<&str> = snapshot["topics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|topic| topic["id"].as_str().unwrap())
        .collect();
    assert_eq!(topics, [shown.as_str()], "{snapshot}");
    let hub = fixture.hub.lock();
    assert!(hub.hidden(hub.topic(&old).unwrap()));
    assert!(!hub.hidden(hub.topic(&shown).unwrap()));
}

#[test]
fn videos_and_large_documents_upload_in_pieces_and_send_as_kept_files() {
    use std::io::{Read, Write};
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("muxscope").unwrap();
    let topic = app
        .create("✓ muxscope / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    let video = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media/tiny.mp4"),
    )
    .unwrap();
    let large: Vec<u8> = (0..21 * 1024 * 1024).map(|i| (i % 253) as u8).collect();
    let upload =
        |socket: &mut Client, id: &str, kind: &str, mime: &str, name: &str, bytes: &[u8]| {
            write(
                socket,
                json!({"type":"upload_start","upload":id,"kind":kind,"mime":mime,
                   "size":bytes.len(),"file_name":name}),
            );
            let mut status = next_of(socket, "upload_status");
            assert_eq!(status["received"], 0, "{status}");
            let chunk = status["chunk"].as_u64().unwrap() as usize;
            let mut offset = 0;
            while status["complete"] != true {
                let piece = &bytes[offset..(offset + chunk).min(bytes.len())];
                write(
                    socket,
                    json!({"type":"upload_chunk","upload":id,"offset":offset,
                       "data":STANDARD.encode(piece)}),
                );
                status = next_of(socket, "upload_status");
                assert!(status.get("message").is_none(), "{status}");
                offset = status["received"].as_u64().unwrap() as usize;
                // A dropped connection resumes where the server is.
                if offset > 0 && offset < bytes.len() && kind == "document" && offset == chunk {
                    write(
                        socket,
                        json!({"type":"upload_start","upload":id,"kind":kind,"mime":mime,
                           "size":bytes.len(),"file_name":name}),
                    );
                    let resumed = next_of(socket, "upload_status");
                    assert_eq!(resumed["received"], offset, "{resumed}");
                }
            }
            assert_eq!(offset, bytes.len());
        };
    // A piece of an upload the server does not hold says so.
    write(
        &mut socket,
        json!({"type":"upload_chunk","upload":"nope","offset":0,"data":"AA=="}),
    );
    let unknown = next_of(&mut socket, "upload_status");
    assert!(
        unknown["message"]
            .as_str()
            .unwrap()
            .contains("no longer held"),
        "{unknown}"
    );
    // An unfinished upload cannot be sent.
    write(
        &mut socket,
        json!({"type":"upload_start","upload":"half","kind":"video","mime":"video/mp4","size":video.len()}),
    );
    next_of(&mut socket, "upload_status");
    write(
        &mut socket,
        json!({"type":"send","client_id":"early","topic":topic,
               "attachments":[{"kind":"video","mime":"video/mp4","upload":"half"}]}),
    );
    let early = next_of(&mut socket, "send_failed");
    assert!(
        early["message"].as_str().unwrap().contains("not finished"),
        "{early}"
    );

    upload(&mut socket, "v", "video", "video/mp4", "clip.mp4", &video);
    upload(
        &mut socket,
        "d",
        "document",
        "text/html",
        "page.html",
        &large,
    );
    // A video's upload is not a document.
    write(
        &mut socket,
        json!({"type":"send","client_id":"wrong","topic":topic,
               "attachments":[{"kind":"document","mime":"video/mp4","upload":"v"}]}),
    );
    next_of(&mut socket, "send_failed");
    for (client, kind, id, mime) in [
        ("cv", "video", "v", "video/mp4"),
        ("cd", "document", "d", "text/html"),
    ] {
        write(
            &mut socket,
            json!({"type":"send","client_id":client,"topic":topic,
                   "attachments":[{"kind":kind,"mime":mime,"upload":id}]}),
        );
        next_of(&mut socket, "sent");
        let message = next_of(&mut socket, "message")["message"].clone();
        assert_eq!(message["kind"], kind, "{message}");
        let blob = message["blobs"][0].clone();
        let blob_id = blob["id"].as_str().unwrap().to_owned();
        assert!(crate::media_store::is_pinned(&blob_id), "{blob}");
        write(&mut socket, json!({"type":"upload_cancel","upload":id}));
        write(
            &mut socket,
            json!({"type":"media","request":"r","blob":blob_id}),
        );
        let granted = next_of(&mut socket, "media_result");
        let url = granted["url"].as_str().unwrap().to_owned();
        let mut stream = TcpStream::connect(fixture.address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        write!(
            stream,
            "HEAD {url} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut head = String::new();
        stream.read_to_string(&mut head).unwrap();
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
        if kind == "video" {
            assert_eq!(blob["file_name"], "clip.mp4");
            assert!(blob["duration_ms"].as_u64().unwrap() > 0, "{blob}");
            assert!(head.contains("Content-Type: video/mp4"), "{head}");
            assert!(!head.contains("attachment"), "{head}");
        } else {
            assert_eq!(blob["size"], large.len());
            // An owner's page is never served as one on this origin.
            assert!(
                head.contains("Content-Type: application/octet-stream"),
                "{head}"
            );
            assert!(head.contains("Content-Disposition: attachment"), "{head}");
            assert!(head.contains("X-Content-Type-Options: nosniff"), "{head}");
        }
    }
    // Cancelled once sent: the kept copies stay, the uploads go.
    write(
        &mut socket,
        json!({"type":"send","client_id":"again","topic":topic,
               "attachments":[{"kind":"video","mime":"video/mp4","upload":"v"}]}),
    );
    next_of(&mut socket, "send_failed");
}
