use crate::wire::{
    Event, Frame, Hello, MAX_FRAME, PROTOCOL, SOCKET_ENV, Subscribe, Topic, Welcome,
    read_frame_within, write_frame,
};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;
use std::{
    collections::HashMap,
    fmt,
    io::BufReader,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError},
    },
    thread::JoinHandle,
    time::Duration,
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

pub fn uncertain(error: &anyhow::Error) -> bool {
    error.downcast_ref::<Uncertain>().is_some()
}

type Reply = std::result::Result<Value, String>;

struct Shared {
    writer: Mutex<UnixStream>,
    pending: Mutex<Option<HashMap<u64, Sender<Reply>>>>,
    next: AtomicU64,
    /// Events came faster than they were taken, and some were dropped.
    overflowed: AtomicBool,
}

/// Events queued before the oldest are dropped for one `Resync`: events
/// only say what to reread. The queue holds boxes: its slots are made with it,
/// 16 KiB so, where events in place took 192 KiB of every connection.
const EVENTS: usize = 1024;

/// A blocking control-socket client. Calls may come from several threads;
/// events arrive in order on one queue.
pub struct Client {
    shared: Arc<Shared>,
    events: Mutex<Receiver<Box<Event>>>,
    reader: Option<JoinHandle<()>>,
    welcome: Welcome,
    /// The socket and label it connected with, to ask again on a fresh
    /// connection ([`Client::call_once`]); `None` over a given stream.
    pub(crate) origin: Option<(PathBuf, String)>,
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
        let stream = UnixStream::connect(path)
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
            pending: Mutex::new(Some(HashMap::new())),
            next: AtomicU64::new(1),
            overflowed: AtomicBool::new(false),
        });
        let (events_tx, events) = mpsc::sync_channel(EVENTS);
        let reader = {
            let shared = shared.clone();
            vendetta_instance::Builder::new()
                .name("vendetta-control".into())
                .spawn(move || read_loop(reader_stream, &shared, &events_tx, max_frame))?
        };
        let mut client = Self {
            shared,
            events: Mutex::new(events),
            reader: Some(reader),
            welcome: Welcome {
                protocol: 0,
                tmux_socket: PathBuf::new(),
                build: Default::default(),
            },
            origin: None,
        };
        let welcome = client.call_inner(
            "hello",
            serde_json::to_value(Hello {
                plugin: plugin.into(),
                protocol: PROTOCOL,
            })?,
            timeout,
        )?;
        client.welcome = serde_json::from_value(welcome).context("Invalid hello reply")?;
        anyhow::ensure!(
            client.welcome.protocol == PROTOCOL,
            "Control protocol mismatch"
        );
        Ok(client)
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

    /// Calls a typed worker method ([`crate::rpc`]).
    pub fn request<R: crate::rpc::Request>(&self, request: &R) -> Result<R::Reply> {
        let reply = self.call_inner(R::METHOD, request.params()?, None)?;
        Ok(serde_json::from_value(reply)?)
    }

    /// The worker's harnesses; read again on [`crate::Event::Harnesses`].
    pub fn harnesses(&self) -> Result<crate::Harnesses> {
        Ok(self
            .request(&crate::rpc::harnesses::ListHarnesses {})?
            .harnesses)
    }

    pub fn request_timeout<R: crate::rpc::Request>(
        &self,
        request: &R,
        timeout: Duration,
    ) -> Result<R::Reply> {
        let reply = self.call_inner(R::METHOD, request.params()?, Some(timeout))?;
        Ok(serde_json::from_value(reply)?)
    }

    fn call_inner(&self, method: &str, params: Value, timeout: Option<Duration>) -> Result<Value> {
        let id = self.shared.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.shared
            .pending
            .lock()
            .unwrap()
            .as_mut()
            .context("Control connection is closed")?
            .insert(id, tx);
        let frame = Frame::Request {
            id,
            method: method.into(),
            params,
        };
        let written = write_frame(&mut *self.shared.writer.lock().unwrap(), &frame);
        if let Err(error) = written {
            self.forget(id);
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
            Ok(Err(message)) => Err(anyhow!(message)),
            Err(reason) => {
                self.forget(id);
                Err(Uncertain(format!("Control request {method} {reason}")).into())
            }
        }
    }

    fn forget(&self, id: u64) {
        if let Some(pending) = self.shared.pending.lock().unwrap().as_mut() {
            pending.remove(&id);
        }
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

    /// Wait up to `timeout` for the next event. `Ok(None)` means none arrived;
    /// an error means the connection is gone.
    pub fn next_event(&self, timeout: Duration) -> Result<Option<Event>> {
        let events = self.events.lock().unwrap();
        if self.resynced(&events) {
            return Ok(Some(Event::Resync));
        }
        match events.recv_timeout(timeout) {
            Ok(event) => Ok(Some(*event)),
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
                Ok(event) => drained.push(*event),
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
    fn resynced(&self, events: &Receiver<Box<Event>>) -> bool {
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

fn read_loop(
    stream: UnixStream,
    shared: &Shared,
    events: &SyncSender<Box<Event>>,
    max_frame: usize,
) {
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
                    .and_then(|pending| pending.remove(&id));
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
                match events.try_send(Box::new(event)) {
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
    // Dropping the waiters wakes every in-flight call as uncertain.
    shared.pending.lock().unwrap().take();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{PROTOCOL, read_frame, write_frame};
    use serde_json::json;
    use std::os::unix::net::UnixListener;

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
