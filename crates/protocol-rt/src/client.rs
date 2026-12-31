//! Blocking control-socket client with typed requests and ordered events.

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{
    collections::HashMap,
    fmt,
    io::{BufReader, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use vendetta_protocol::{
    Event, Frame, Harnesses, Hello, LOG_BUSY, MAX_FRAME, PROTOCOL, SOCKET_ENV, Subscribe, Topic,
    WORKER_STARTING, Welcome, deadline, read_frame_within,
    rpc::{
        self,
        coordinator::{COORDINATOR_UNREACHABLE, WORKER_UNCERTAIN},
        projects::refusals::WORKER_UNREACHABLE,
    },
    starting_limit,
};

/// The connection ended or timed out after a request was written, so the core
/// may or may not have performed it. Mutations must be treated as uncertain.
#[derive(Debug)]
pub struct Uncertain(pub String);

impl fmt::Display for Uncertain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Uncertain {}

/// The core answered the request with this error: it did not lose it.
#[derive(Debug)]
pub struct Answered(pub String);

impl fmt::Display for Answered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Answered {}

pub fn uncertain(error: &anyhow::Error) -> bool {
    error.downcast_ref::<Uncertain>().is_some()
}

/// Whether a write may have run although it failed: this link was lost, or the
/// answer is that the one to the computer it was for was ([`WORKER_UNCERTAIN`]).
pub fn may_have_run(error: &anyhow::Error) -> bool {
    uncertain(error) || error.to_string().split(':').next() == Some(WORKER_UNCERTAIN)
}

/// What a refusal starts with when the place asked was not reached, or was and
/// did not answer.
const UNANSWERED: &[&str] = &[
    "coordinator_busy",
    COORDINATOR_UNREACHABLE,
    LOG_BUSY,
    "peer_unreachable",
    "sandbox_busy",
    "sandbox_stopped",
    "sandbox_unreachable",
    "sandbox_updating",
    WORKER_STARTING,
    WORKER_UNCERTAIN,
    WORKER_UNREACHABLE,
];

/// Whether a read failed for want of an answer from where it was asked: any
/// other error is that place's answer.
pub fn unanswered(error: &anyhow::Error) -> bool {
    let text = error.to_string();
    let code = text.split(':').next().unwrap_or_default();
    uncertain(error) || UNANSWERED.contains(&code)
}

/// Whether the worker answered that it only just started ([`WORKER_STARTING`]).
fn starting(error: &anyhow::Error) -> bool {
    error
        .downcast_ref()
        .is_some_and(|Answered(text)| text.split(':').next() == Some(WORKER_STARTING))
}

type Reply = std::result::Result<Value, String>;

struct Shared {
    writer: Mutex<UnixStream>,
    /// Who waits for each answer to come; none where the caller gave up.
    pending: Mutex<Option<HashMap<u64, Option<Sender<Reply>>>>>,
    next: AtomicU64,
    /// Events came faster than they were taken, and some were dropped.
    overflowed: AtomicBool,
    /// The longest request line sent: the core's [`MAX_FRAME`], less in a test.
    max_request: std::sync::atomic::AtomicUsize,
}

/// Events queued before the oldest are dropped for one `Resync`: events
/// only say what to reread. The queue holds boxes: its slots are made with it,
/// 16 KiB so, where events in place took 192 KiB of every connection.
const EVENTS: usize = 1024;

/// What the reader queues: an event, or none to end a wait for one early.
type Queued = Option<Box<Event>>;

/// Whether this process is asked to end by a signal or its stdin, which wakes its clients.
static WAKES: AtomicBool = AtomicBool::new(false);
/// The queues of the clients connected, for [`wake_all`].
static QUEUES: Mutex<Vec<Weak<SyncSender<Queued>>>> = Mutex::new(Vec::new());

/// Every client connected from now on is woken by [`wake_all`].
pub(crate) fn wakes() {
    WAKES.store(true, Ordering::Release);
}

/// Ends each client's [`Client::next_event`], or else its next one, early.
pub(crate) fn wake_all() {
    for queue in QUEUES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter_map(Weak::upgrade)
    {
        let _ = queue.try_send(None);
    }
}

/// Ends the wait of a thread in [`Client::next_event`] from another, for what no event tells.
#[derive(Clone, Default)]
pub struct Waker(Arc<Mutex<Weak<SyncSender<Queued>>>>);

impl Waker {
    /// Wakes `client`'s wait from now on, no longer another's.
    pub fn follow(&self, client: &Client) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = client.queue.clone();
    }

    /// Ends the wait under way, or else the next one, with no event.
    pub fn wake(&self) {
        if let Some(queue) = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .upgrade()
        {
            let _ = queue.try_send(None);
        }
    }
}

/// A blocking control-socket client. Calls may come from several threads;
/// events arrive in order on one queue.
pub struct Client {
    shared: Arc<Shared>,
    events: Mutex<Receiver<Queued>>,
    /// The queue's other end, which the reader holds while the connection lasts.
    queue: Weak<SyncSender<Queued>>,
    reader: Option<JoinHandle<()>>,
    welcome: Welcome,
    /// The socket and label it connected with, to ask again on a fresh
    /// connection ([`Client::call_once`]); `None` over a given stream.
    pub(crate) origin: Option<(PathBuf, String)>,
    /// `worker_starting` is answered to the caller, not asked again here.
    at_once: bool,
}

/// How long a connection waits for the core's welcome: a worker that
/// stopped accepting would otherwise hold its every client for good.
fn hello_wait() -> Duration {
    deadline("CONTROL_HELLO", Duration::from_secs(60))
}

/// How long a request may take to reach a core that stopped reading, for
/// a call with no timeout of its own.
fn write_wait() -> Duration {
    deadline("CONTROL_WRITE", Duration::from_secs(60))
}

/// What a command says when no worker of this user's runs.
pub const WORKER_STOPPED: &str =
    "The Vendetta worker is not running; start it with `vendetta notify start`";

/// A command's connection to this user's worker, as `label`. With none
/// running the error is [`WORKER_STOPPED`] alone: the socket's path and errno
/// tell the person at the terminal nothing more.
pub fn worker(label: &str) -> Result<Client> {
    Client::connect(&crate::socket_path()?, label).map_err(|error| {
        if nobody_listens(&error) {
            anyhow::Error::msg(WORKER_STOPPED)
        } else {
            error
        }
    })
}

/// Whether a connect failed because no process serves the socket.
pub fn nobody_listens(error: &anyhow::Error) -> bool {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<std::io::Error>())
        .is_some_and(|error| {
            matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            )
        })
}

impl Client {
    /// Connect to the socket named by `VENDETTA_CONTROL_SOCKET`.
    pub fn from_env(plugin: &str) -> Result<Self> {
        let path = vendetta_instance::var_os(SOCKET_ENV)
            .map(PathBuf::from)
            .with_context(|| format!("{SOCKET_ENV} is not set"))?;
        Self::connect(&path, plugin)
    }

    pub fn connect(path: &Path, plugin: &str) -> Result<Self> {
        let stream =
            crate::bounded::connect(path, Instant::now() + crate::deadline::within(hello_wait()))
                .with_context(|| format!("Control socket {} is unavailable", path.display()))?;
        let mut client = Self::over(stream, plugin)?;
        client.origin = Some((path.to_owned(), plugin.to_owned()));
        Ok(client)
    }

    /// Speak the protocol over a connected stream, such as another person's
    /// worker's link socket, whose peer the caller has already checked.
    pub fn over(stream: UnixStream, plugin: &str) -> Result<Self> {
        Self::over_within(stream, plugin, None, MAX_FRAME)
    }

    /// As [`Client::over`] to a peer that is not trusted: the hello answered
    /// within `timeout`, and no frame from it longer than `max_frame`.
    pub fn over_bounded(
        stream: UnixStream,
        plugin: &str,
        timeout: Duration,
        max_frame: usize,
    ) -> Result<Self> {
        Self::over_within(stream, plugin, Some(timeout), max_frame)
    }

    fn over_within(
        stream: UnixStream,
        plugin: &str,
        timeout: Option<Duration>,
        max_frame: usize,
    ) -> Result<Self> {
        let reader_stream = stream.try_clone()?;
        let shared = Arc::new(Shared {
            writer: Mutex::new(stream),
            max_request: std::sync::atomic::AtomicUsize::new(MAX_FRAME),
            pending: Mutex::new(Some(HashMap::new())),
            next: AtomicU64::new(1),
            overflowed: AtomicBool::new(false),
        });
        let (events_tx, events) = mpsc::sync_channel(EVENTS);
        let events_tx = Arc::new(events_tx);
        let queue = Arc::downgrade(&events_tx);
        if WAKES.load(Ordering::Acquire) {
            let mut queues = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
            queues.retain(|queue| queue.strong_count() > 0);
            queues.push(queue.clone());
        }
        let reader = {
            let shared = shared.clone();
            vendetta_instance::Builder::new()
                .name("vendetta-control".into())
                .spawn(move || read_loop(reader_stream, &shared, &events_tx, max_frame))?
        };
        let mut client = Self {
            shared,
            events: Mutex::new(events),
            queue,
            reader: Some(reader),
            welcome: Welcome {
                protocol: 0,
                tmux_socket: PathBuf::new(),
                build: Default::default(),
            },
            origin: None,
            at_once: false,
        };
        let welcome = client.call_inner(
            "hello",
            serde_json::to_value(Hello {
                plugin: plugin.into(),
                protocol: PROTOCOL,
            })?,
            Some(timeout.unwrap_or_else(hello_wait)),
        )?;
        client.welcome = serde_json::from_value(welcome).context("Invalid hello reply")?;
        anyhow::ensure!(
            client.welcome.protocol == PROTOCOL,
            "Control protocol mismatch"
        );
        Ok(client)
    }

    /// For a caller that asks again itself after `worker_starting`.
    pub fn at_once(mut self) -> Self {
        self.at_once = true;
        self
    }

    pub fn welcome(&self) -> &Welcome {
        &self.welcome
    }

    /// The connection ended; every later call fails without being written.
    pub fn closed(&self) -> bool {
        self.shared.pending.lock().unwrap().is_none()
    }

    /// End the connection now: calls in flight return as uncertain, and the
    /// core sees the caller leave, so work it does for them can stop.
    pub fn close(&self) {
        let _ = self
            .shared
            .writer
            .lock()
            .unwrap()
            .shutdown(std::net::Shutdown::Both);
    }

    /// Call a core method. Server errors are ordinary errors; a lost
    /// connection after the request was written is [`Uncertain`].
    pub fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.call_inner(method, params, None)
    }

    pub fn call_timeout(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        self.call_inner(method, params, Some(timeout))
    }

    /// The web link of a page in this worker's pages folder; see [`Self::page_web`].
    pub fn page_link(&self, page: &str) -> Option<String> {
        let (web, page) = self.page_web(page)?;
        Some(web.page(&page))
    }

    /// Where a page in this worker's pages folder is linked, and its name there: in the
    /// coordinator's app when it has one, which knows the page by this
    /// worker's name too, else in the worker's own app; none without either.
    pub fn page_web(&self, page: &str) -> Option<(vendetta_protocol::WebClient, String)> {
        let ask = |method| {
            self.call_timeout(method, serde_json::json!({}), Duration::from_secs(5))
                .unwrap_or_default()
        };
        let fleet = ask("coordinator_status");
        let web = |url: &Value, web_address: &Value| {
            vendetta_protocol::WebClient::new(url.as_str()?, web_address.as_str())
        };
        if let Some(worker) = fleet["worker_name"].as_str()
            && let Some(web) = web(&fleet["app_url"], &fleet["web_address"])
        {
            return Some((web, vendetta_protocol::fleet_page(worker, page)));
        }
        let own = ask("app_address");
        Some((web(&own["url"], &own["web_address"])?, page.to_owned()))
    }

    /// Calls a typed worker method ([`vendetta_protocol::rpc`]).
    pub fn request<R: rpc::Request>(&self, request: &R) -> Result<R::Reply> {
        let reply = self.call_inner(R::METHOD, request.params()?, None)?;
        Ok(serde_json::from_value(reply)?)
    }

    /// The worker's harnesses; read again on [`Event::Harnesses`].
    pub fn harnesses(&self) -> Result<Harnesses> {
        Ok(self
            .request(&rpc::harnesses::ListHarnesses::default())?
            .harnesses)
    }

    pub fn request_timeout<R: rpc::Request>(
        &self,
        request: &R,
        timeout: Duration,
    ) -> Result<R::Reply> {
        let reply = self.call_inner(R::METHOD, request.params()?, Some(timeout))?;
        Ok(serde_json::from_value(reply)?)
    }

    fn call_inner(&self, method: &str, params: Value, timeout: Option<Duration>) -> Result<Value> {
        let timeout = timeout
            .map(crate::deadline::within)
            .or_else(crate::deadline::left);
        let id = self.shared.next.fetch_add(1, Ordering::Relaxed);
        let frame = Frame::Request {
            id,
            method: method.into(),
            params,
        };
        // A request that cannot be sent is refused alone, before anything is
        // written: the connection and other calls on it go on.
        let line = serde_json::to_vec(&frame)
            .map_err(anyhow::Error::from)
            .and_then(|mut line| {
                anyhow::ensure!(
                    line.len() < self.shared.max_request.load(Ordering::Relaxed),
                    "Control frame is too large"
                );
                line.push(b'\n');
                Ok(line)
            })
            .with_context(|| format!("Control request {method} was not sent"))?;
        // A worker just started did nothing yet: asked again a little past its limit.
        let limit = starting_limit() + Duration::from_secs(2);
        let (began, step) = (Instant::now(), Duration::from_millis(100));
        loop {
            let left = timeout.map(|timeout| timeout.saturating_sub(began.elapsed()));
            match self.ask(id, method, &line, left) {
                Err(error)
                    if !self.at_once
                        && starting(&error)
                        && began.elapsed() + step < timeout.unwrap_or(limit).min(limit) =>
                {
                    std::thread::sleep(step);
                }
                answer => return answer,
            }
        }
    }

    fn ask(&self, id: u64, method: &str, line: &[u8], timeout: Option<Duration>) -> Result<Value> {
        let (tx, rx) = mpsc::channel();
        self.shared
            .pending
            .lock()
            .unwrap()
            .as_mut()
            .context("Control connection is closed")?
            .insert(id, Some(tx));
        let written = {
            let stream = self.shared.writer.lock().unwrap();
            let deadline = Instant::now() + timeout.unwrap_or_else(write_wait);
            let written = crate::bounded::Within::new(&*stream, deadline).write_all(line);
            if written.is_err() {
                // A frame cut short frames nothing after it.
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
            written
        };
        if let Err(error) = written {
            self.give_up(id);
            // A partial write may still reach the core as a complete frame.
            return Err(Uncertain(format!("Control request {method} failed: {error}")).into());
        }
        let reply = match timeout {
            Some(timeout) => rx.recv_timeout(timeout).map_err(|error| match error {
                RecvTimeoutError::Timeout => "timed out",
                RecvTimeoutError::Disconnected => "lost its connection",
            }),
            None => rx.recv().map_err(|_| "lost its connection"),
        };
        match reply {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(message)) => Err(Answered(message).into()),
            Err(reason) => {
                self.give_up(id);
                Err(Uncertain(format!("Control request {method} {reason}")).into())
            }
        }
    }

    fn give_up(&self, id: u64) {
        if let Some(pending) = self.shared.pending.lock().unwrap().as_mut()
            && let Some(waiter) = pending.get_mut(&id)
        {
            *waiter = None;
        }
    }

    /// The core still owes the answer to a call given up on, and answers a
    /// connection's calls in turn: the next would wait behind it.
    pub fn behind(&self) -> bool {
        let pending = self.shared.pending.lock().unwrap();
        pending
            .as_ref()
            .is_some_and(|pending| pending.values().any(Option::is_none))
    }

    pub fn subscribe(&self, topics: &[Topic]) -> Result<()> {
        self.call(
            "subscribe",
            serde_json::to_value(Subscribe {
                topics: topics.to_vec(),
            })?,
        )?;
        Ok(())
    }

    /// Wait up to `timeout` for the next event. `Ok(None)` means none arrived, or that
    /// [`Waker::wake`] or this process being asked to end cut the wait short; an error
    /// means the connection is gone.
    pub fn next_event(&self, timeout: Duration) -> Result<Option<Event>> {
        let events = self.events.lock().unwrap();
        if self.resynced(&events) {
            return Ok(Some(Event::Resync));
        }
        match events.recv_timeout(timeout) {
            Ok(event) => Ok(event.map(|event| *event)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => bail!("Control connection is closed"),
        }
    }

    /// Every event already received, without waiting.
    pub fn drain_events(&self) -> Result<Vec<Event>> {
        let events = self.events.lock().unwrap();
        let mut drained = Vec::new();
        if self.resynced(&events) {
            drained.push(Event::Resync);
        }
        loop {
            match events.try_recv() {
                Ok(event) => drained.extend(event.map(|event| *event)),
                Err(mpsc::TryRecvError::Empty) => return Ok(drained),
                Err(mpsc::TryRecvError::Disconnected) if drained.is_empty() => {
                    bail!("Control connection is closed")
                }
                Err(mpsc::TryRecvError::Disconnected) => return Ok(drained),
            }
        }
    }
}

impl Client {
    /// After an overflow, the queue's events are dropped for one `Resync`.
    fn resynced(&self, events: &Receiver<Queued>) -> bool {
        if !self.shared.overflowed.swap(false, Ordering::AcqRel) {
            return false;
        }
        while events.try_recv().is_ok() {}
        true
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self
            .shared
            .writer
            .lock()
            .unwrap()
            .shutdown(std::net::Shutdown::Both);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn read_loop(stream: UnixStream, shared: &Shared, events: &SyncSender<Queued>, max_frame: usize) {
    let mut reader = BufReader::new(stream);
    let mut last_seq = 0;
    while let Ok(Some(frame)) = read_frame_within(&mut reader, max_frame) {
        match frame {
            Frame::Response { id, result, error } => {
                let reply = match (result, error) {
                    (_, Some(error)) => Err(error),
                    (Some(result), None) => Ok(result),
                    (None, None) => Ok(Value::Null),
                };
                let waiter = shared
                    .pending
                    .lock()
                    .unwrap()
                    .as_mut()
                    .and_then(|pending| pending.remove(&id).flatten());
                if let Some(waiter) = waiter {
                    let _ = waiter.send(reply);
                }
            }
            Frame::Event { seq, event } => {
                // A gap means hints were lost; the subscriber must reread.
                let event = if seq != last_seq + 1 {
                    Event::Resync
                } else {
                    event
                };
                last_seq = seq;
                match events.try_send(Some(Box::new(event))) {
                    Ok(()) => {}
                    Err(TrySendError::Full(_)) => {
                        shared.overflowed.store(true, Ordering::Release);
                    }
                    Err(TrySendError::Disconnected(_)) => break,
                }
            }
            Frame::Request { .. } => break,
        }
    }
    // Ended by a frame it can't read, no one reads what the core still writes.
    let _ = reader.get_ref().shutdown(std::net::Shutdown::Both);
    // Dropping the waiters wakes every in-flight call as uncertain.
    shared.pending.lock().unwrap().take();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::net::UnixListener;
    use vendetta_protocol::{PROTOCOL, read_frame, write_frame};

    fn serve(
        script: impl FnOnce(&mut BufReader<UnixStream>, &mut UnixStream) + Send + 'static,
    ) -> (tempfile::TempDir, PathBuf, JoinHandle<()>) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = vendetta_instance::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let Some(Frame::Request { id, method, .. }) = read_frame(&mut reader).unwrap() else {
                panic!("expected hello");
            };
            assert_eq!(method, "hello");
            write_frame(
                &mut writer,
                &Frame::Response {
                    id,
                    result: Some(json!({"protocol":PROTOCOL,"tmux_socket":"/tmp/tmux"})),
                    error: None,
                },
            )
            .unwrap();
            script(&mut reader, &mut writer);
        });
        (directory, path, server)
    }

    fn request(reader: &mut BufReader<UnixStream>) -> (u64, String) {
        match read_frame(reader).unwrap() {
            Some(Frame::Request { id, method, .. }) => (id, method),
            other => panic!("unexpected {other:?}"),
        }
    }

    /// The core would write to it until the socket is full, and wait there.
    #[test]
    fn a_connection_with_a_frame_it_cannot_read_is_closed() {
        let (_directory, path, server) = serve(|reader, writer| {
            writeln!(
                writer,
                r#"{{"type":"event","seq":1,"event":{{"kind":"unheard of"}}}}"#
            )
            .unwrap();
            let wait = Some(Duration::from_secs(5));
            reader.get_ref().set_read_timeout(wait).unwrap();
            assert!(read_frame(reader).unwrap().is_none());
        });
        let client = Client::connect(&path, "test").unwrap();
        server.join().unwrap();
        assert!(client.closed());
    }

    #[test]
    fn a_page_is_linked_in_the_coordinators_app_else_in_the_workers_own() {
        let own = json!({"url": "wss://desk.ts.net:8743/v1", "port": 8743});
        let hub = "wss://hub.ts.net/v1";
        for (fleet, address, link) in [
            (
                json!({"state": "linked", "app_url": hub, "worker_name": "desk"}),
                own.clone(),
                Some("https://hub.ts.net/?page=desk~plan%20b"),
            ),
            // Joined while the coordinator runs no app, or before it said the name.
            (
                json!({"state": "linked", "worker_name": "desk"}),
                own.clone(),
                Some("https://desk.ts.net:8743/?page=plan%20b"),
            ),
            (
                json!({"state": "linked", "app_url": hub}),
                own.clone(),
                Some("https://desk.ts.net:8743/?page=plan%20b"),
            ),
            (
                json!({"state": "off"}),
                own,
                Some("https://desk.ts.net:8743/?page=plan%20b"),
            ),
            (json!({"state": "off"}), json!({}), None),
            // In the web app at an address of its own, once that is set.
            (
                json!({"state": "linked", "app_url": hub, "worker_name": "desk", "web_address": "https://web.ts.net"}),
                json!({}),
                Some("https://web.ts.net/#/at/hub.ts.net/view/desk~plan%20b"),
            ),
            (
                json!({"state": "off"}),
                json!({"url": "wss://desk.ts.net:8743/v1", "port": 8743, "web_address": "https://web.ts.net"}),
                Some("https://web.ts.net/#/at/desk.ts.net:8743/view/plan%20b"),
            ),
        ] {
            let said = fleet.to_string();
            let (_directory, path, server) = serve(move |reader, writer| {
                while let Ok(Some(Frame::Request { id, method, .. })) = read_frame(reader) {
                    let result = match method.as_str() {
                        "coordinator_status" => fleet.clone(),
                        "app_address" => address.clone(),
                        other => panic!("unexpected {other}"),
                    };
                    let (result, error) = (Some(result), None);
                    write_frame(writer, &Frame::Response { id, result, error }).unwrap();
                }
            });
            let client = Client::connect(&path, "test").unwrap();
            assert_eq!(client.page_link("plan b").as_deref(), link, "{said}");
            client.close();
            drop(client);
            server.join().unwrap();
        }
    }

    #[test]
    fn a_worker_just_started_is_asked_again_unless_the_caller_does() {
        let answers = |error: Option<&'static str>| {
            move |reader: &mut BufReader<UnixStream>, writer: &mut UnixStream| {
                for error in [Some("worker_starting: x"), error] {
                    let (id, method) = request(reader);
                    assert_eq!(method, "secret_policy");
                    let result = error.is_none().then(|| json!({"asked": "again"}));
                    let error = error.map(str::to_owned);
                    write_frame(writer, &Frame::Response { id, result, error }).unwrap();
                }
            }
        };
        let (_directory, path, server) = serve(answers(None));
        let client = Client::connect(&path, "test").unwrap();
        let answer = client.call("secret_policy", json!({})).unwrap();
        assert_eq!(answer, json!({"asked": "again"}));
        server.join().unwrap();
        let (_directory, path, server) = serve(answers(Some("owner_only: x")));
        let client = Client::connect(&path, "test").unwrap().at_once();
        for code in ["worker_starting: x", "owner_only: x"] {
            let error = client.call("secret_policy", json!({})).unwrap_err();
            assert_eq!(error.to_string(), code);
        }
        server.join().unwrap();
    }

    #[test]
    fn a_call_asked_again_ends_at_its_own_timeout() {
        // The steps between them are what a timeout begun again would add.
        const ASKED: u32 = 7;
        let timeout = Duration::from_millis(1800);
        let (_directory, path, server) = serve(|reader, writer| {
            let error = Some("worker_starting: x".to_owned());
            for _ in 0..ASKED {
                let (id, _) = request(reader);
                let (result, error) = (None, error.clone());
                write_frame(writer, &Frame::Response { id, result, error }).unwrap();
            }
            // Then it answers nothing until the client leaves.
            let _ = std::io::copy(reader, &mut std::io::sink());
        });
        let client = Client::connect(&path, "test").unwrap();
        let began = Instant::now();
        let error = client
            .call_timeout("secret_policy", json!({}), timeout)
            .unwrap_err();
        assert!(uncertain(&error), "{error:#}");
        assert!(began.elapsed() < timeout + Duration::from_millis(100) * ASKED);
        drop(client);
        server.join().unwrap();
    }

    #[test]
    fn events_not_taken_collapse_to_one_resync() {
        let (_directory, path, server) = serve(|reader, writer| {
            for seq in 1..=(EVENTS as u64 * 4) {
                write_frame(
                    writer,
                    &Frame::Event {
                        seq,
                        event: Event::Agents,
                    },
                )
                .unwrap();
            }
            let (id, _) = request(reader);
            write_frame(
                writer,
                &Frame::Response {
                    id,
                    result: Some(json!({})),
                    error: None,
                },
            )
            .unwrap();
        });
        let client = Client::connect(&path, "test").unwrap();
        // The reply follows every event: they have all been read by now.
        client.call("ping", json!({})).unwrap();
        server.join().unwrap();
        let events = client.drain_events().unwrap();
        assert_eq!(events, [Event::Resync]);
    }

    #[test]
    fn a_worker_that_never_welcomes_ends_the_connect_by_its_deadline() {
        let instance = vendetta_instance::Instance::new("no welcome");
        instance.set_var("VENDETTA_TEST_CONTROL_HELLO_MS", "300");
        let _entered = instance.enter();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control.sock");
        // Bound, accepting, and silent.
        let listener = UnixListener::bind(&path).unwrap();
        let held = vendetta_instance::spawn(move || listener.accept().map(|(stream, _)| stream));
        let started = Instant::now();
        let error = Client::connect(&path, "test").err().unwrap();
        assert!(uncertain(&error), "{error:#}");
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(300) && took < Duration::from_secs(3),
            "{took:?}"
        );
        drop(held.join());
    }

    #[test]
    fn a_request_to_a_core_that_stops_reading_ends_by_its_deadline() {
        let instance = vendetta_instance::Instance::new("unread request");
        instance.set_var("VENDETTA_TEST_CONTROL_WRITE_MS", "300");
        let _entered = instance.enter();
        // Holds the connection unread until the test is done.
        let (done, finished) = mpsc::channel::<()>();
        let (_directory, path, server) = serve(move |_reader, _writer| {
            let _ = finished.recv();
        });
        let client = Client::connect(&path, "test").unwrap();
        let started = Instant::now();
        let error = client
            .call("list_agents", json!({"big": "x".repeat(16 * 1024 * 1024)}))
            .unwrap_err();
        assert!(uncertain(&error), "{error:#}");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "{:?}",
            started.elapsed()
        );
        drop(done);
        drop(client);
        server.join().unwrap();
    }

    #[test]
    fn a_request_over_the_frame_limit_is_refused_alone() {
        let (_directory, path, server) = serve(|reader, writer| {
            let (id, method) = request(reader);
            assert_eq!(method, "list_agents");
            write_frame(
                writer,
                &Frame::Response {
                    id,
                    result: Some(json!({"agents": []})),
                    error: None,
                },
            )
            .unwrap();
        });
        let client = Client::connect(&path, "test").unwrap();
        client.shared.max_request.store(1024, Ordering::Relaxed);
        let error = client
            .call("send_message", json!({"text": "x".repeat(2048)}))
            .unwrap_err();
        assert!(!uncertain(&error), "nothing was written: {error:#}");
        assert!(format!("{error:#}").contains("too large"), "{error:#}");
        // The connection goes on.
        assert!(!client.closed());
        assert_eq!(
            client.call("list_agents", json!({})).unwrap(),
            json!({"agents": []})
        );
        server.join().unwrap();
    }

    #[test]
    fn a_bounded_client_refuses_a_frame_over_its_limit() {
        let (_directory, path, server) = serve(|reader, writer| {
            let (id, _) = request(reader);
            write_frame(
                writer,
                &Frame::Response {
                    id,
                    result: Some(json!({"big": "x".repeat(4096)})),
                    error: None,
                },
            )
            .unwrap();
        });
        let stream = UnixStream::connect(&path).unwrap();
        let client = Client::over_bounded(stream, "test", Duration::from_secs(5), 1024).unwrap();
        let error = client.call("list_agents", json!({})).unwrap_err();
        assert!(uncertain(&error), "{error}");
        server.join().unwrap();
    }

    #[test]
    fn replies_errors_and_events_reach_the_caller() {
        let (_directory, path, server) = serve(|reader, writer| {
            let (id, method) = request(reader);
            assert_eq!(method, "list_agents");
            write_frame(
                writer,
                &Frame::Event {
                    seq: 1,
                    event: Event::Agents,
                },
            )
            .unwrap();
            write_frame(
                writer,
                &Frame::Response {
                    id,
                    result: Some(json!({"agents":[]})),
                    error: None,
                },
            )
            .unwrap();
            let (id, _) = request(reader);
            write_frame(
                writer,
                &Frame::Response {
                    id,
                    result: None,
                    error: Some("Unknown agent".into()),
                },
            )
            .unwrap();
            // seq 2 is missing: the client must ask for a full reread.
            write_frame(
                writer,
                &Frame::Event {
                    seq: 3,
                    event: Event::History,
                },
            )
            .unwrap();
            write_frame(
                writer,
                &Frame::Event {
                    seq: 4,
                    event: Event::Deletions,
                },
            )
            .unwrap();
        });
        let client = Client::connect(&path, "test").unwrap();
        assert_eq!(client.welcome().tmux_socket, PathBuf::from("/tmp/tmux"));
        assert_eq!(
            client.call("list_agents", json!({})).unwrap(),
            json!({"agents":[]})
        );
        let error = client.call("read_agent", json!({"id":"x"})).unwrap_err();
        assert!(!uncertain(&error));
        assert_eq!(error.to_string(), "Unknown agent");
        server.join().unwrap();
        let mut events = Vec::new();
        while let Some(event) = client.next_event(Duration::from_secs(2)).unwrap() {
            events.push(event);
            if events.len() == 3 {
                break;
            }
        }
        assert_eq!(events, [Event::Agents, Event::Resync, Event::Deletions]);
    }

    #[test]
    fn lost_connection_after_writing_is_uncertain() {
        let (_directory, path, server) = serve(|reader, _writer| {
            request(reader);
        });
        let client = Client::connect(&path, "test").unwrap();
        let error = client
            .call("send_message", json!({"id":"a","text":"hi"}))
            .unwrap_err();
        server.join().unwrap();
        assert!(uncertain(&error), "{error}");
        assert!(client.closed());
        let error = client.call("list_agents", json!({})).unwrap_err();
        assert!(
            !uncertain(&error),
            "a closed connection never writes the request"
        );
        assert!(client.next_event(Duration::from_millis(10)).is_err());
    }

    #[test]
    fn timeouts_are_uncertain() {
        let (_directory, path, server) = serve(|reader, _writer| {
            request(reader);
            // Never answered: held open until the client hangs up.
            let _ = read_frame(reader);
        });
        let client = Client::connect(&path, "test").unwrap();
        let error = client
            .call_timeout("create_agent", json!({}), Duration::from_millis(50))
            .unwrap_err();
        assert!(uncertain(&error));
        drop(client);
        server.join().unwrap();
    }
}
