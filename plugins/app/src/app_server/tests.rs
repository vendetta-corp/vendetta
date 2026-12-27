//! Integration tests for the app WebSocket server and page RPCs.

use super::*;
use crate::Transport;
use std::os::unix::fs::PermissionsExt;
use tungstenite::stream::MaybeTlsStream;

/// How long a test waits for what it expects before it fails: long enough
/// that a loaded host only slows a test down, never fails it.
const PATIENCE: Duration = Duration::from_secs(120);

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

/// The hub's harnesses as the worker lists them: OMP queues prompts and
/// resets from chat.
fn seed_harnesses(fixture: &Fixture) {
    fixture.hub.lock().harnesses = serde_json::from_value(json!([{
        "id": "omp", "name": "OMP", "efforts": [], "launchable": true, "running": true,
        "capabilities": ["launch", "transcripts", "queues_prompts", "resets_from_chat"],
    }]))
    .unwrap();
}

/// `control` names a socket under the fixture directory.
fn fixture_with(control: Option<&str>) -> Fixture {
    fixture_idle(control, IDLE)
}

/// A connection closes after `idle` with nothing from its device.
fn fixture_idle(control: Option<&str>, idle: Duration) -> Fixture {
    fixture_of(control, idle, false)
}

/// `coordinator`, the coordinator's own app.
fn fixture_of(control: Option<&str>, idle: Duration, coordinator: bool) -> Fixture {
    fixture_in(control, |options| Options {
        idle,
        coordinator,
        ..options
    })
}

fn fixture_in(control: Option<&str>, with: impl FnOnce(Options) -> Options) -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    fs_private(directory.path());
    fixture_at(directory, control, with)
}

/// The app's next process, over what `fixture` left.
fn restarted(mut fixture: Fixture, control: Option<&str>) -> Fixture {
    fixture.stop.store(true, Ordering::Release);
    let directory = std::mem::replace(&mut fixture._directory, tempfile::tempdir().unwrap());
    fixture_at(directory, control, |options| options)
}

fn fixture_at(
    directory: tempfile::TempDir,
    control: Option<&str>,
    with: impl FnOnce(Options) -> Options,
) -> Fixture {
    let state = directory.path().to_path_buf();
    let hub = Arc::new(Hub::open(state.clone()).unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let web = state.join("web");
    std::fs::create_dir_all(&web).unwrap();
    std::fs::write(
        web.join("index.html"),
        "<!doctype html><title>Vendetta</title>",
    )
    .unwrap();
    let settings = crate::AppSettings {
        listen: ([127, 0, 0, 1], 0).into(),
        public_url: "wss://example.invalid/v1".into(),
        apns: None,
        web_push: Default::default(),
        web: Some(web),
        web_address: Some("https://web.example.invalid".into()),
    };
    let options = Options {
        directory: state.clone(),
        control: state.join(control.unwrap_or("missing-control.sock")),
        teams: false,
        voice_max_seconds: 900,
        voice_calls: None,
        rewrite: None,
        has_master: true,
        idle: IDLE,
        settle_after_ms: None,
        watch_worker: false,
        chats_from_log: true,
        coordinator: false,
    };
    let options = with(options);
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

/// The next frame as the server sent it, a long one inflated; waited for
/// across read timeouts, up to [`PATIENCE`].
fn frame(socket: &mut Client) -> Value {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let read = match socket.ws.read() {
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) && Instant::now() < deadline =>
            {
                continue;
            }
            read => read.unwrap(),
        };
        match read {
            Message::Text(text) => return serde_json::from_str(text.as_str()).unwrap(),
            Message::Binary(bytes) => return serde_json::from_str(&inflate(&bytes)).unwrap(),
            Message::Close(_) => return json!({"type":"closed"}),
            // Pings alone never outlast the patience.
            _ => assert!(Instant::now() < deadline, "no frame"),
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

/// Sends `frame` and gives the ID it got; one refused fails at once, with why.
fn sent_as(socket: &mut Client, frame: Value) -> String {
    write(socket, frame.clone());
    let answer = std::iter::repeat_with(|| next(socket))
        .find(|answer| {
            answer["client_id"] == frame["client_id"]
                && (answer["type"] == "sent" || answer["type"] == "send_failed")
        })
        .unwrap();
    assert_eq!(answer["type"], "sent", "{answer}");
    answer["id"].as_str().unwrap().to_owned()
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

/// A core stand-in that answers `hello` and replies to other methods from
/// `reply`, recording each call. A `None` reply drops the connection after
/// the request arrives, the way a lost core leaves a call uncertain.
fn fake_control(
    path: PathBuf,
    reply: impl Fn(&str, &Value) -> Option<Result<Value, String>> + Send + Sync + 'static,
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
/// call arrived on. Each connection is served on its own, as the worker
/// serves them: a reply that takes a while holds up no other.
fn serve_control(
    path: PathBuf,
    reply: impl Fn(u64, &str, &Value) -> Option<Result<Value, String>> + Send + Sync + 'static,
) {
    use std::io::{BufRead, BufReader, Write};
    // A socket named `*tasks*` stands for a worker where a plugin serves tasks,
    // one named `*speech*` for one where speech is transcribed.
    let tasks = path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().contains("tasks"));
    let speech = path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().contains("speech"));
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let reply = Arc::new(reply);
    thread::spawn(move || {
        for (connection, stream) in (1..).zip(listener.incoming()) {
            let Ok(stream) = stream else { return };
            let reply = reply.clone();
            thread::spawn(move || {
                let mut writer = stream.try_clone().unwrap();
                for line in BufReader::new(stream).lines() {
                    let Ok(line) = line else { break };
                    let frame: Value = serde_json::from_str(&line).unwrap();
                    let method = frame["method"].as_str().unwrap().to_owned();
                    let params = frame["params"].clone();
                    let response = if method == "hello" {
                        Some(Ok(
                            json!({"protocol":vendetta_protocol::PROTOCOL,"tmux_socket":"/x"}),
                        ))
                    } else if method == "service_call" && params["method"] == "offer" {
                        // The speech service's offer: transcription only on a `*speech*` socket.
                        Some(Ok(if speech {
                            json!({"transcription": "stand-in", "max_seconds": 900, "narration": false})
                        } else {
                            json!({"transcription": null, "narration": false})
                        }))
                    } else if method == "services" {
                        // Whether tasks are served: asked at start and every few seconds.
                        let served = if tasks {
                            json!([{"name": "tasks", "plugin": "hub"}])
                        } else {
                            json!([])
                        };
                        Some(Ok(json!({"services": served})))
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
            });
        }
    });
}

mod agents;
mod connections;
mod handle;
mod histories;
mod live_activity;
mod live_log;
mod log;
mod media_link;
mod page_state;
mod people;
mod person_notes;
mod plugin;
mod projections;
mod sandbox;
mod schedule;
mod serve;
mod session;
mod starting;
mod transport;
mod unreadable;
mod voice_call;
mod waiting;
