//! The whole plugin in process: the router on its runtime over the app's own
//! transport, the endpoint, and a stand-in worker on a control socket, as the
//! worker supervises the real plugin.

use super::*;
use std::io::{BufRead, BufReader, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};

/// What the stand-in answers a call with.
pub(super) enum Reply {
    Ok(Value),
    Err(String),
    /// The connection ends after the request arrives, unanswered.
    Cut,
}

type Writer = Arc<Mutex<UnixStream>>;

/// A worker's control socket: answers each call through `answer`, records
/// every call, and sends events to whoever subscribed.
pub(super) struct Worker {
    calls: Mutex<Vec<(String, Value)>>,
    subscribers: Mutex<Vec<(Writer, u64)>>,
    connections: Mutex<Vec<Writer>>,
}

impl Worker {
    pub(super) fn serve(
        path: PathBuf,
        answer: impl Fn(&str, &Value) -> Reply + Send + Sync + 'static,
    ) -> Arc<Self> {
        let worker = Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            subscribers: Mutex::new(Vec::new()),
            connections: Mutex::new(Vec::new()),
        });
        let listener = UnixListener::bind(&path).unwrap();
        let answer = Arc::new(answer);
        let serving = worker.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                let answer = answer.clone();
                let worker = serving.clone();
                thread::spawn(move || worker.connection(stream, &*answer));
            }
        });
        worker
    }

    fn connection(&self, stream: UnixStream, answer: &dyn Fn(&str, &Value) -> Reply) {
        let writer: Writer = Arc::new(Mutex::new(stream.try_clone().unwrap()));
        self.connections.lock().unwrap().push(writer.clone());
        self.converse(stream, &writer, answer);
        let mut subscribers = self.subscribers.lock().unwrap();
        subscribers.retain(|(held, _)| !Arc::ptr_eq(held, &writer));
    }

    fn converse(
        &self,
        stream: UnixStream,
        writer: &Writer,
        answer: &dyn Fn(&str, &Value) -> Reply,
    ) {
        let mut reads_log = false;
        for line in BufReader::new(stream).lines() {
            let Ok(line) = line else { break };
            let frame: Value = serde_json::from_str(&line).unwrap();
            let method = frame["method"].as_str().unwrap_or_default().to_owned();
            let params = frame["params"].clone();
            self.calls
                .lock()
                .unwrap()
                .push((method.clone(), params.clone()));
            let reply = match method.as_str() {
                "hello" => {
                    reads_log = params["plugin"] == "message-log";
                    Reply::Ok(json!({"protocol":vendetta_protocol::PROTOCOL,"tmux_socket":""}))
                }
                // As the coordinator answers there.
                "subscribe" if reads_log && params["topics"] != json!(["chat_log"]) => {
                    Reply::Err("Only chat_log is told here".into())
                }
                "subscribe" => {
                    self.subscribers.lock().unwrap().push((writer.clone(), 0));
                    Reply::Ok(json!({}))
                }
                _ => answer(&method, &params),
            };
            let response = match reply {
                Reply::Ok(result) => json!({"type":"response","id":frame["id"],"result":result}),
                Reply::Err(error) => json!({"type":"response","id":frame["id"],"error":error}),
                Reply::Cut => {
                    let _ = writer.lock().unwrap().shutdown(std::net::Shutdown::Both);
                    return;
                }
            };
            if writeln!(writer.lock().unwrap(), "{response}").is_err() {
                return;
            }
        }
    }

    /// An event of `kind` to every subscriber.
    pub(super) fn emit(&self, kind: &str) {
        self.event(json!({ "kind": kind }));
    }

    pub(super) fn event(&self, event: Value) {
        // One the plugin can't read ends its connection.
        let _: vendetta_protocol::Event = serde_json::from_value(event.clone()).unwrap();
        for (writer, seq) in self.subscribers.lock().unwrap().iter_mut() {
            *seq += 1;
            let frame = json!({"type":"event","seq":*seq,"event":event});
            let _ = writeln!(writer.lock().unwrap(), "{frame}");
        }
    }

    /// Every connection ends, and comes back as whoever held it opens another.
    pub(super) fn cut(&self) {
        // A plugin just restarted may have some of its last run's still.
        let subscribed = std::mem::take(&mut *self.subscribers.lock().unwrap()).len();
        let subscribed = subscribed.min(2);
        for writer in std::mem::take(&mut *self.connections.lock().unwrap()) {
            let _ = writer.lock().unwrap().shutdown(std::net::Shutdown::Both);
        }
        wait_for("nobody is back", || {
            (self.subscribers.lock().unwrap().len() >= subscribed).then_some(())
        });
    }

    /// Each call of `method`'s params, in order.
    pub(super) fn called(&self, method: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == method)
            .map(|(_, params)| params.clone())
            .collect()
    }
}

/// Polls `check` until it gives a value, within [`PATIENCE`].
pub(super) fn wait_for<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(Instant::now() < deadline, "{what}");
        thread::sleep(Duration::from_millis(20));
    }
}

/// The plugin: its endpoint and hub, and the router on its runtime.
pub(super) struct Plugin {
    /// Dropped first: the router stops before the endpoint.
    _runtime: crate::Runtime,
    pub(super) fixture: Fixture,
}

impl Plugin {
    /// Ends the router; what it left is in the fixture's folder.
    pub(super) fn end(self) -> Fixture {
        self.fixture
    }
}

/// The plugin's state folder; the worker's socket goes in it as `control.sock`.
pub(super) fn state() -> (tempfile::TempDir, PathBuf) {
    // A Mac's temporary folder is reached through a link, which the router refuses.
    let root = std::env::temp_dir().canonicalize().unwrap();
    let directory = tempfile::tempdir_in(root).unwrap();
    fs_private(directory.path());
    let state = directory.path().to_path_buf();
    (directory, state)
}

impl Plugin {
    /// Starts the endpoint and the router against the worker at `state/control.sock`.
    pub(super) fn start(
        directory: tempfile::TempDir,
        apns: Option<crate::apns::ApnsSettings>,
        voice_calls: Option<crate::voice::Calls>,
    ) -> Self {
        Self::start_in(directory.path().into(), directory, apns, voice_calls)
    }

    /// As [`Self::start`], over the folder `state`; `directory` goes with it.
    pub(super) fn start_in(
        state: PathBuf,
        directory: tempfile::TempDir,
        apns: Option<crate::apns::ApnsSettings>,
        voice_calls: Option<crate::voice::Calls>,
    ) -> Self {
        let control = state.join("control.sock");
        let pages = state.join("pages");
        std::fs::create_dir_all(&pages).unwrap();
        fs_private(&pages);
        let hub = Arc::new(Hub::open(state.clone()).unwrap());
        hub.lock().pages = pages.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let public_url = "wss://example.invalid/v1".to_owned();
        let settings = crate::AppSettings {
            listen: ([127, 0, 0, 1], 0).into(),
            public_url: public_url.clone(),
            apns,
            web_push: Default::default(),
            web_address: None,
        };
        let options = Options {
            directory: state.clone(),
            control: control.clone(),
            teams: true,
            voice_max_seconds: 900,
            settle_after_ms: None,
            voice_calls,
            rewrite: None,
            has_master: false,
            idle: IDLE,
            watch_worker: true,
            coordinator: false,
            person: false,
        };
        let address = start(&settings, &options, hub.clone(), stop.clone()).unwrap();
        // Chats of every worker, as the coordinator's app has.
        hub.lock().own_alone = false;
        let transport_hub = hub.clone();
        let url = public_url.clone();
        let runtime = crate::Runtime::start(
            &vendetta_chat_router::plugin::Serving {
                control: control.clone(),
                directory: state.clone(),
                status: Default::default(),
            },
            vendetta_chat_router::run::Platform {
                name: crate::PLUGIN,
                secret_approvals: true,
                progress: crate::progress(Default::default()),
                connect: Box::new(move |stop| {
                    Ok(Box::new(
                        crate::app::App::with_hub(transport_hub.clone(), stop)
                            .with_web(&url, None)
                            .with_pages(pages.clone()),
                    ) as Box<dyn Transport>)
                }),
            },
            vendetta_protocol::Master::default(),
            Default::default(),
            Default::default(),
            vendetta_protocol::WebClient::new(&public_url, None),
        )
        .unwrap();
        Self {
            _runtime: runtime,
            fixture: Fixture {
                _directory: directory,
                directory: state,
                hub,
                address,
                stop,
            },
        }
    }
}

impl Plugin {
    /// The plugin stopped and started again on what it saved, its worker running on.
    pub(super) fn restarted(mut self) -> Self {
        let directory =
            std::mem::replace(&mut self.fixture._directory, tempfile::tempdir().unwrap());
        drop(self);
        Self::start(directory, None, None)
    }
}

impl Client {
    /// The next frame `matches` takes, the frames before it kept in `seen`.
    pub(super) fn until(
        &mut self,
        seen: &mut Vec<Value>,
        what: &str,
        matches: impl Fn(&Value) -> bool,
    ) -> Value {
        if let Some(index) = seen.iter().position(&matches) {
            return seen.remove(index);
        }
        let deadline = Instant::now() + PATIENCE;
        loop {
            assert!(Instant::now() < deadline, "no {what}");
            let frame = next(self);
            assert_ne!(frame["type"], "closed", "closed waiting for {what}");
            if matches(&frame) {
                return frame;
            }
            seen.push(frame);
        }
    }
}

/// `vendetta:KIND:v1/<len>:<part>/…`, as vendetta-protocol writes keys.
pub(super) fn key(kind: &str, parts: &[&str]) -> String {
    let mut key = format!("vendetta:{kind}:v1");
    for part in parts {
        key.push_str(&format!("/{}:{part}", part.len()));
    }
    key
}

/// A square PNG of one colour.
pub(super) fn png(side: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, side, side);
        encoder.set_color(png::ColorType::Rgb);
        let mut writer = encoder.write_header().unwrap();
        writer
            .write_image_data(&[200, 80, 40].repeat((side * side) as usize))
            .unwrap();
    }
    bytes
}
