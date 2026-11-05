//! The host worker's links to its running machines: one `RUNTIME exec -i …
//! machine-report` each, carrying connections to the machine's worker
//! (`report.rs` is the far end). A supervisor polls the runtime, links each
//! running machine of this instance, and relinks with backoff. Everything a
//! link reads is untrusted input from that machine.

use super::{
    Machine, Settings,
    report::{Down, Hello, LINK_PROTOCOL, MAX_CHANNELS, Op, Up, read_line},
    runtime::{Runtime, Status},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use muxscope_protocol::{Event, Frame, MachineState, Topic, Uncertain};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

type Reply = std::result::Result<Value, String>;

/// One running reporter.
struct Conn {
    child: Mutex<Child>,
    stdin: Mutex<ChildStdin>,
    /// Requests and ops awaiting their answer, by channel and id (channel 0: ops).
    pending: Mutex<HashMap<(u32, u64), SyncSender<Reply>>>,
    /// Channels opened, said hello, and free for a call.
    free: Mutex<Vec<u32>>,
    next_channel: AtomicU32,
    next_id: AtomicU64,
    closed: AtomicBool,
    hello: Mutex<Option<Hello>>,
}

/// The event channel; call channels count from 1.
const EVENTS: u32 = 0;
/// Op ids live on this pseudo-channel in `pending`.
const OPS: u32 = u32::MAX;

impl Conn {
    fn write(&self, down: &Down) -> Result<()> {
        ensure!(!self.closed.load(Ordering::Acquire), "The link is down");
        let mut line = serde_json::to_vec(down)?;
        line.push(b'\n');
        let mut stdin = self.stdin.lock().unwrap();
        stdin.write_all(&line)?;
        stdin.flush()?;
        Ok(())
    }

    /// Fails every waiting call: they may have reached the machine, so
    /// their outcome is uncertain.
    fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self.child.lock().unwrap().kill();
        for (_, waiter) in self.pending.lock().unwrap().drain() {
            let _ = waiter.try_send(Err("The machine's link ended".into()));
        }
    }

    fn fail_channel(&self, c: u32, error: &str) {
        self.free.lock().unwrap().retain(|free| *free != c);
        let mut pending = self.pending.lock().unwrap();
        let keys: Vec<_> = pending
            .keys()
            .filter(|(channel, _)| *channel == c)
            .copied()
            .collect();
        for key in keys {
            if let Some(waiter) = pending.remove(&key) {
                let _ = waiter.try_send(Err(error.to_owned()));
            }
        }
    }

    fn wait(
        &self,
        key: (u32, u64),
        receiver: mpsc::Receiver<Reply>,
        timeout: Duration,
    ) -> Result<Value> {
        match receiver.recv_timeout(timeout) {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) if self.closed.load(Ordering::Acquire) => Err(Uncertain(error).into()),
            Ok(Err(error)) => Err(anyhow!(error)),
            Err(_) => {
                self.pending.lock().unwrap().remove(&key);
                Err(Uncertain("The machine did not answer in time".into()).into())
            }
        }
    }

    /// One request on channel `c`, which answers one at a time.
    fn request(&self, c: u32, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::sync_channel(1);
        self.pending.lock().unwrap().insert((c, id), sender);
        let frame = Frame::Request {
            id,
            method: method.into(),
            params,
        };
        if let Err(error) = self.write(&Down::Frame { c, frame }) {
            self.pending.lock().unwrap().remove(&(c, id));
            // Not written: certainly not done.
            return Err(error);
        }
        self.wait((c, id), receiver, timeout)
    }

    fn open(&self, c: u32) -> Result<()> {
        self.write(&Down::Open { c })?;
        self.request(
            c,
            "hello",
            json!({"plugin": "machine-link", "protocol": muxscope_protocol::PROTOCOL}),
            Duration::from_secs(10),
        )
        .map(drop)
    }

    fn lease(self: &Arc<Self>) -> Result<Lease> {
        let free = self.free.lock().unwrap().pop();
        let c = match free {
            Some(c) => c,
            None => {
                let c = self.next_channel.fetch_add(1, Ordering::Relaxed);
                ensure!(c < MAX_CHANNELS + 1024, "Too many machine channels");
                self.open(c)?;
                c
            }
        };
        Ok(Lease {
            conn: self.clone(),
            c,
            healthy: true,
        })
    }

    fn op(&self, op: Op) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::sync_channel(1);
        self.pending.lock().unwrap().insert((OPS, id), sender);
        if let Err(error) = self.write(&Down::Op { id, op }) {
            self.pending.lock().unwrap().remove(&(OPS, id));
            return Err(error);
        }
        self.wait((OPS, id), receiver, Duration::from_secs(15))
    }
}

/// A channel held for a sequence of calls; it returns to the pool unless a
/// call on it timed out or failed uncertainly.
pub struct Lease {
    conn: Arc<Conn>,
    c: u32,
    healthy: bool,
}

impl Lease {
    pub fn call(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let result = self.conn.request(self.c, method, params, timeout);
        if result.as_ref().is_err_and(muxscope_protocol::uncertain) {
            self.healthy = false;
        }
        result
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if self.healthy && !self.conn.closed.load(Ordering::Acquire) {
            self.conn.free.lock().unwrap().push(self.c);
        } else {
            let _ = self.conn.write(&Down::Close { c: self.c });
            self.conn.fail_channel(self.c, "Channel closed");
        }
    }
}

/// What the host knows of one machine.
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    /// `None`: configured but no container ("absent").
    pub state: Option<MachineState>,
    pub error: Option<String>,
    pub image: String,
}

pub struct Link {
    pub machine: Machine,
    known: Mutex<Known>,
    conn: Mutex<Option<Arc<Conn>>>,
    /// When the reporter may be started again, after one ended.
    retry: Mutex<(Instant, Duration)>,
    /// Its agents as last listed, shown while its link is down.
    agents: Mutex<Vec<Value>>,
}

impl Link {
    fn new(machine: Machine) -> Self {
        Self {
            machine,
            known: Mutex::new(Known {
                state: None,
                error: None,
                image: String::new(),
            }),
            conn: Mutex::new(None),
            retry: Mutex::new((Instant::now(), Duration::from_secs(1))),
            agents: Mutex::default(),
        }
    }

    pub fn last_agents(&self) -> Vec<Value> {
        self.agents.lock().unwrap().clone()
    }

    pub fn remember_agents(&self, agents: Vec<Value>) {
        *self.agents.lock().unwrap() = agents;
    }

    pub fn known(&self) -> Known {
        self.known.lock().unwrap().clone()
    }

    /// The live connection, or the reason calls are refused.
    fn conn(&self) -> Result<Arc<Conn>> {
        let live = self.conn.lock().unwrap().clone();
        if let Some(conn) = live.filter(|conn| !conn.closed.load(Ordering::Acquire)) {
            return Ok(conn);
        }
        let known = self.known();
        let name = &self.machine.name;
        match known.state {
            Some(MachineState::Stopped) => bail!("machine_stopped: {name} is stopped"),
            None => {
                bail!("machine_stopped: {name} has no container: muxscope machine create {name}")
            }
            Some(MachineState::Unavailable) => bail!(
                "machine_unavailable: {}",
                known
                    .error
                    .unwrap_or_else(|| "the container runtime cannot be used".into())
            ),
            Some(MachineState::Running | MachineState::Unreachable) => {
                bail!("machine_unreachable: {name}'s link is down")
            }
        }
    }

    /// Waits up to `timeout` for the machine's link to say hello.
    pub fn ready(&self, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Ok(conn) = self.conn()
                && conn.hello.lock().unwrap().is_some()
            {
                return Ok(());
            }
            if Instant::now() > deadline {
                return self.conn().map(drop).and_then(|_| {
                    bail!("machine_unreachable: {} did not answer", self.machine.name)
                });
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    pub fn lease(&self) -> Result<Lease> {
        let conn = self.conn()?;
        ensure!(
            conn.hello.lock().unwrap().is_some(),
            "machine_unreachable: {}'s link is starting",
            self.machine.name
        );
        conn.lease()
    }

    pub fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        self.lease()?.call(method, params, timeout)
    }

    pub fn op(&self, op: Op) -> Result<Value> {
        self.conn()?.op(op)
    }

    pub fn providers(&self) -> Vec<String> {
        self.conn()
            .ok()
            .and_then(|conn| {
                conn.hello
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|hello| hello.providers.clone())
            })
            .unwrap_or_default()
    }

    fn set(&self, links: &Links, known: Known) {
        let changed = {
            let mut current = self.known.lock().unwrap();
            let changed = current.state != known.state || current.error != known.error;
            *current = known;
            changed
        };
        if changed {
            links.publish_all(&[Event::Machines, Event::Agents, Event::History]);
        }
    }

    fn drop_conn(&self) {
        if let Some(conn) = self.conn.lock().unwrap().take() {
            conn.close();
        }
    }

    /// Starts the reporter when none runs and the backoff allows.
    fn ensure_conn(self: &Arc<Self>, links: &Arc<Links>, runtime: &Runtime) {
        let mut slot = self.conn.lock().unwrap();
        if slot
            .as_ref()
            .is_some_and(|conn| !conn.closed.load(Ordering::Acquire))
        {
            return;
        }
        {
            let retry = self.retry.lock().unwrap();
            if Instant::now() < retry.0 {
                return;
            }
        }
        match spawn(runtime, &self.machine.container) {
            Ok((conn, stdout)) => {
                *slot = Some(conn.clone());
                let (link, links) = (self.clone(), links.clone());
                thread::spawn(move || read(link, links, conn, stdout));
            }
            Err(error) => {
                self.backoff();
                drop(slot);
                self.set(
                    links,
                    Known {
                        state: Some(MachineState::Unreachable),
                        error: Some(format!("{error:#}")),
                        image: self.known().image,
                    },
                );
            }
        }
    }

    fn backoff(&self) {
        let mut retry = self.retry.lock().unwrap();
        retry.0 = Instant::now() + retry.1;
        retry.1 = (retry.1 * 2).min(Duration::from_secs(30));
    }
}

fn spawn(runtime: &Runtime, container: &str) -> Result<(Arc<Conn>, std::process::ChildStdout)> {
    let mut child = runtime
        .command(&runtime.reporter_arguments(container))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Starting the machine's reporter")?;
    let stdin = child.stdin.take().context("No reporter stdin")?;
    let stdout = child.stdout.take().context("No reporter stdout")?;
    Ok((
        Arc::new(Conn {
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            pending: Mutex::default(),
            free: Mutex::default(),
            next_channel: AtomicU32::new(1),
            next_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            hello: Mutex::new(None),
        }),
        stdout,
    ))
}

/// Reads one reporter until it ends.
fn read(link: Arc<Link>, links: Arc<Links>, conn: Arc<Conn>, stdout: std::process::ChildStdout) {
    let name = link.machine.name.clone();
    let mut reader = BufReader::new(stdout);
    let result = (|| -> Result<()> {
        let first = read_line(&mut reader)?.context("The reporter ended before saying hello")?;
        let Up::Hello(hello) = serde_json::from_slice(&first).context("Invalid reporter hello")?
        else {
            bail!("The reporter did not say hello first");
        };
        ensure!(
            hello.protocol == LINK_PROTOCOL,
            "The machine speaks link protocol {}; rebuild the image",
            hello.protocol
        );
        ensure!(hello.machine == name, "The reporter names another machine");
        *conn.hello.lock().unwrap() = Some(hello);
        // The event channel, then every topic a machine has.
        let events = {
            let conn = conn.clone();
            thread::spawn(move || -> Result<()> {
                conn.open(EVENTS)?;
                conn.request(
                    EVENTS,
                    "subscribe",
                    json!({"topics": [Topic::Agents, Topic::Transcripts, Topic::History,
                        Topic::Prompts, Topic::Alerts, Topic::Teams, Topic::Canvas]}),
                    Duration::from_secs(10),
                )?;
                Ok(())
            })
        };
        *link.retry.lock().unwrap() = (Instant::now(), Duration::from_secs(1));
        link.set(
            &links,
            Known {
                state: Some(MachineState::Running),
                error: None,
                image: link.known().image,
            },
        );
        let mut events = Some(events);
        while let Some(line) = read_line(&mut reader)? {
            match serde_json::from_slice::<Up>(&line).context("Invalid link line")? {
                Up::Hello(_) => bail!("The reporter said hello twice"),
                Up::Frame { c, frame } => match frame {
                    Frame::Response { id, result, error } => {
                        if let Some(waiter) = conn.pending.lock().unwrap().remove(&(c, id)) {
                            let reply = match (result, error) {
                                (_, Some(error)) => Err(error),
                                (Some(result), None) => Ok(result),
                                (None, None) => Ok(Value::Null),
                            };
                            let _ = waiter.try_send(reply);
                        }
                    }
                    Frame::Event { event, .. } if c == EVENTS => links.machine_event(&name, event),
                    _ => {}
                },
                Up::Closed { c, error } => {
                    conn.fail_channel(c, error.as_deref().unwrap_or("Channel closed"));
                    if c == EVENTS {
                        bail!("The machine's event channel closed");
                    }
                }
                Up::Result { id, ok, error } => {
                    if let Some(waiter) = conn.pending.lock().unwrap().remove(&(OPS, id)) {
                        let _ = waiter.try_send(match error {
                            Some(error) => Err(error),
                            None => Ok(ok.unwrap_or(Value::Null)),
                        });
                    }
                }
            }
            if let Some(handle) = events.take_if(|handle| handle.is_finished())
                && let Ok(Err(error)) = handle.join()
            {
                bail!("Subscribing to the machine's events: {error:#}");
            }
        }
        Ok(())
    })();
    conn.close();
    let _ = conn.child.lock().unwrap().wait();
    link.backoff();
    if let Err(error) = &result {
        eprintln!("Machine {name}: link ended: {error:#}");
    }
    // The supervisor decides whether the container still runs.
    link.set(
        &links,
        Known {
            state: Some(MachineState::Unreachable),
            error: Some(
                result
                    .err()
                    .map(|error| format!("{error:#}"))
                    .unwrap_or_else(|| "The link ended".into()),
            ),
            image: link.known().image,
        },
    );
    links.publish_all(&[Event::Resync]);
}

type Publish = Box<dyn Fn(&Event) + Send + Sync>;

pub struct Links {
    links: Mutex<HashMap<String, Arc<Link>>>,
    publish: Publish,
    config: Option<PathBuf>,
}

static LINKS: OnceLock<Arc<Links>> = OnceLock::new();

/// The worker's links, in the worker only.
pub fn links() -> Option<Arc<Links>> {
    LINKS.get().cloned()
}

/// Starts linking machines; the worker calls this once.
pub fn start(config: Option<PathBuf>, publish: Publish) -> Arc<Links> {
    let links = Arc::new(Links {
        links: Mutex::default(),
        publish,
        config,
    });
    if LINKS.set(links.clone()).is_err() {
        return LINKS.get().cloned().unwrap();
    }
    let supervisor = links.clone();
    thread::Builder::new()
        .name("machines".into())
        .spawn(move || supervisor.supervise())
        .expect("machine supervisor thread");
    links
}

impl Links {
    fn publish_all(&self, events: &[Event]) {
        for event in events {
            (self.publish)(event);
        }
    }

    /// A machine's own event, as the host's: keys wrapped, unknown ones dropped.
    fn machine_event(&self, name: &str, event: Event) {
        let event = match event {
            Event::Transcript { process_key } => {
                match muxscope_protocol::machine_key(name, &process_key) {
                    Some(process_key) => Event::Transcript { process_key },
                    None => return,
                }
            }
            Event::Agents
            | Event::History
            | Event::Prompts
            | Event::Alerts
            | Event::Teams
            | Event::Canvas
            | Event::Resync => event,
            _ => return,
        };
        (self.publish)(&event);
    }

    pub fn get(&self, name: &str) -> Option<Arc<Link>> {
        self.links.lock().unwrap().get(name).cloned()
    }

    pub fn all(&self) -> Vec<Arc<Link>> {
        let mut links: Vec<_> = self.links.lock().unwrap().values().cloned().collect();
        links.sort_by(|a, b| a.machine.name.cmp(&b.machine.name));
        links
    }

    pub fn settings(&self) -> Result<Settings> {
        super::settings(self.config.clone())
    }

    pub fn runtime(&self) -> Result<Runtime> {
        Runtime::new(&self.settings()?)
    }

    fn supervise(self: Arc<Self>) {
        let heartbeat =
            muxscope_protocol::Heartbeat::new("Machine supervisor", Duration::from_secs(300));
        let mut settings: Option<Settings> = None;
        loop {
            heartbeat.beat();
            if let Ok(current) = self.settings() {
                settings = Some(current);
            }
            if let Some(settings) = &settings {
                self.poll(settings);
            }
            thread::sleep(Duration::from_secs(2));
        }
    }

    /// Starts or starts the machine named `name` now, for a launch or resume,
    /// and waits for its link.
    pub fn start_machine(self: &Arc<Self>, name: &str) -> Result<Arc<Link>> {
        let settings = self.settings()?;
        let runtime =
            Runtime::new(&settings).map_err(|error| anyhow!("machine_unavailable: {error:#}"))?;
        let link = self
            .get(name)
            .with_context(|| format!("No machine {name}"))?;
        if link.known().state != Some(MachineState::Running) {
            let context = super::cli::Machines {
                instance: super::instance(&muxscope_protocol::state_directory()),
                state: muxscope_protocol::state_directory(),
                runtime: runtime.clone(),
                settings: settings.clone(),
            };
            super::cli::start(&context, &link.machine)?;
            self.poll(&settings);
        }
        link.ready(Duration::from_secs(20))?;
        Ok(link)
    }

    fn poll(self: &Arc<Self>, settings: &Settings) {
        let state = muxscope_protocol::state_directory();
        let instance = super::instance(&state);
        let configured = super::configured(settings, &state);
        {
            let mut links = self.links.lock().unwrap();
            links.retain(|name, link| {
                let keep = configured
                    .iter()
                    .any(|machine| machine.name == *name && *machine == link.machine);
                if !keep {
                    link.drop_conn();
                }
                keep
            });
            for machine in &configured {
                links
                    .entry(machine.name.clone())
                    .or_insert_with(|| Arc::new(Link::new(machine.clone())));
            }
        }
        if configured.is_empty() {
            return;
        }
        let runtime = match Runtime::new(settings) {
            Ok(runtime) => runtime,
            Err(error) => {
                self.mark_unavailable(format!("{error:#}"));
                return;
            }
        };
        for link in self.all() {
            let known = match runtime.inspect(&link.machine.container) {
                Ok(None) => Known {
                    state: None,
                    error: None,
                    image: String::new(),
                },
                Ok(Some(container))
                    if container.instance != instance || container.machine != link.machine.name =>
                {
                    Known {
                        state: Some(MachineState::Unavailable),
                        error: Some(format!(
                            "{} belongs to another Muxscope",
                            link.machine.container
                        )),
                        image: container.image,
                    }
                }
                Ok(Some(container)) => match container.status {
                    Status::Running => {
                        link.ensure_conn(self, &runtime);
                        let conn = link.conn.lock().unwrap().clone();
                        let up = conn.is_some_and(|conn| {
                            !conn.closed.load(Ordering::Acquire)
                                && conn.hello.lock().unwrap().is_some()
                        });
                        let current = link.known();
                        Known {
                            state: Some(if up {
                                MachineState::Running
                            } else {
                                MachineState::Unreachable
                            }),
                            error: if up { None } else { current.error },
                            image: container.image,
                        }
                    }
                    Status::Stopped | Status::Busy => {
                        link.drop_conn();
                        Known {
                            state: Some(MachineState::Stopped),
                            error: None,
                            image: container.image,
                        }
                    }
                },
                Err(error) => Known {
                    state: Some(MachineState::Unavailable),
                    error: Some(format!("{error:#}")),
                    image: String::new(),
                },
            };
            link.set(self, known);
        }
    }

    fn mark_unavailable(&self, error: String) {
        for link in self.all() {
            link.drop_conn();
            link.set(
                self,
                Known {
                    state: Some(MachineState::Unavailable),
                    error: Some(error.clone()),
                    image: String::new(),
                },
            );
        }
    }
}
