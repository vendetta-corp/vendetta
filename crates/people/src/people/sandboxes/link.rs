//! The host worker's links to its running sandboxes: one `RUNTIME exec -i …
//! sandbox-report` each, carrying connections to the sandbox's worker
//! (`report.rs` is the far end). A supervisor polls the runtime, links each
//! running sandbox of this instance, and relinks with backoff. It also
//! carries the sandbox's connections to the admin's proxy sockets
//! (`sockets.rs`, `vendetta_link::pipes`). The host is the link's dialer.
//! Everything a link reads is untrusted input from that sandbox.

use super::{
    Sandbox, Settings,
    provisioner::{Runtime, Status},
    report::{Down, FromSandbox, Hello, LINK_PROTOCOL, Op, ToSandbox, Up},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io::BufReader,
    path::PathBuf,
    process::{Child, Stdio},
    sync::{
        Arc, Condvar, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_link::{
    Backoff, Channels, EVENTS, Pipe, Pipes, SILENCE, Side, WRITE_DEADLINE, Writer, read_line,
};
use vendetta_protocol::{Event, Frame, SandboxState, Topic, Uncertain};
/// The proxy sockets a sandbox has are read again this often.
const SOCKETS: Duration = Duration::from_millis(500);
/// Each listing refresh's calls take at most this long.
const REFRESH_CALL: Duration = Duration::from_secs(10);
/// A linked sandbox's snapshot is read again this often when nothing said it changed.
const REFRESH: Duration = Duration::from_secs(5);
/// How often the supervisor reads its sandboxes' containers.
const POLL: Duration = Duration::from_secs(2);
/// Refreshes, and the events they publish, are at least this far apart.
const REFRESH_GAP: Duration = Duration::from_millis(300);
/// The most entries of a sandbox's listing the host keeps.
const MAX_AGENTS: usize = 500;
const MAX_HISTORY: usize = 2000;
/// The most transcript events a sandbox passes on per refresh.
const MAX_TRANSCRIPTS: usize = 64;

/// A call's answer: a result, the sandbox's error (certain), or an end of
/// the link or channel after the call was written (uncertain).
enum Reply {
    Done(Value),
    Refused(String),
    Uncertain(String),
}

/// One running reporter.
/// What carries a link: the runtime's exec stream, or a process whose
/// stdio is the pipe.
enum Carrier {
    Process(Child),
    Stream(std::os::unix::net::UnixStream),
}

impl Carrier {
    /// Ends the pipe: the reporter inside reads the end of its input.
    fn end(&mut self) {
        match self {
            Self::Process(child) => {
                let _ = child.kill();
            }
            Self::Stream(stream) => {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        }
    }

    /// Reaps a process carrier; a stream has nothing to reap.
    fn reap(&mut self) {
        if let Self::Process(child) = self {
            let _ = child.wait();
        }
    }
}

/// What the link reads its reporter from.
type Reading = Box<dyn std::io::Read + Send>;

struct Conn {
    carrier: Mutex<Carrier>,
    /// Lines for the writer thread, the only one that touches stdin, so no
    /// caller ever blocks on a reporter that stopped reading.
    writer: Writer,
    /// Requests and ops awaiting their answer, by channel and id (channel 0: ops).
    pending: Mutex<HashMap<(u32, u64), SyncSender<Reply>>>,
    /// Channels opened, said hello, and free for a call.
    free: Mutex<Vec<u32>>,
    /// The numbers of the channels it opens.
    numbers: Channels,
    next_id: AtomicU64,
    closed: AtomicBool,
    hello: Mutex<Option<Hello>>,
    /// Its agents read since it said hello: until then the snapshot is the
    /// last link's, whose agents may have died with the sandbox, so it does
    /// not read running.
    fresh: AtomicBool,
    /// Connections to the proxy sockets, from inside the sandbox.
    pipes: Arc<Pipes>,
    /// The sockets the reporter serves, by name, as last told.
    served: Mutex<BTreeMap<String, PathBuf>>,
}

/// Op ids live on this pseudo-channel in `pending`.
const OPS: u32 = u32::MAX;

impl Conn {
    /// Queues one line. A reporter that stops reading backs the queue up,
    /// which closes the link rather than block the caller.
    fn write(&self, down: &Down) -> Result<()> {
        self.send(down.to_vec()?)
    }

    fn send(&self, line: Vec<u8>) -> Result<()> {
        ensure!(!self.closed.load(Ordering::Acquire), "The link is down");
        if self.writer.send(line).is_err() {
            self.close();
            bail!("sandbox_unreachable: the sandbox stopped reading its link");
        }
        Ok(())
    }

    fn send_frame(&self, c: u32, frame: &Frame) -> Result<()> {
        self.send(vendetta_link::frame_line(c, &serde_json::to_vec(frame)?))
    }

    /// Whether the reporter stopped reading or answering.
    fn stalled(&self) -> bool {
        self.writer.stalled(
            WRITE_DEADLINE,
            vendetta_protocol::deadline("LINK_SILENCE", SILENCE),
        )
    }

    /// Asks the reporter for a sign of life; its answer counts as reading.
    fn ping(&self) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.write(&Down::Other(ToSandbox::Op { id, op: Op::Ping }));
    }

    /// Fails every waiting call: they may have reached the sandbox, so
    /// their outcome is uncertain.
    fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.carrier.lock().unwrap().end();
        self.pipes.shut_all();
        for (_, waiter) in self.pending.lock().unwrap().drain() {
            let _ = waiter.try_send(Reply::Uncertain("The sandbox's link ended".into()));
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
                // Written, then the channel ended: it may have run.
                let _ = waiter.try_send(Reply::Uncertain(error.to_owned()));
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
            Ok(Reply::Done(value)) => Ok(value),
            Ok(Reply::Refused(error)) => Err(anyhow!(error)),
            Ok(Reply::Uncertain(error)) => Err(Uncertain(error).into()),
            Err(_) => {
                self.pending.lock().unwrap().remove(&key);
                Err(Uncertain("The sandbox did not answer in time".into()).into())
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
        if let Err(error) = self.send_frame(c, &frame) {
            self.pending.lock().unwrap().remove(&(c, id));
            // Not written: certainly not done.
            return Err(error);
        }
        self.wait((c, id), receiver, timeout)
    }

    /// Opens channel `c` and says hello on it. Nothing the caller asked for
    /// has been sent yet, so a failure here is certain.
    fn open(&self, c: u32) -> Result<()> {
        self.write(&Down::Open { c })?;
        self.request(
            c,
            "hello",
            json!({"plugin": "sandbox-link", "protocol": vendetta_protocol::PROTOCOL}),
            Duration::from_secs(10),
        )
        .map(drop)
        .map_err(|error| {
            let _ = self.write(&Down::Close { c });
            certain(error)
        })
    }

    fn lease(self: &Arc<Self>) -> Result<Lease> {
        let free = self.free.lock().unwrap().pop();
        let c = match free {
            Some(c) => c,
            None => {
                // Every channel is busy: each call holds one for at most its
                // deadline, so this one waits for none of them, and the calls
                // in flight go on.
                let c = self.numbers.allocate().context(
                    "sandbox_busy: every channel of the sandbox's link is in use; try again",
                )?;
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

    /// The reporter closed channel `c`: its number may be opened again.
    fn closed_channel(&self, c: u32) {
        let free = self.free.lock().unwrap();
        if !free.contains(&c) {
            self.numbers.reuse(c);
        }
    }

    /// Tells the reporter the sockets `folders` hold now, when they changed.
    fn serve(&self, folders: &super::sockets::Folders) {
        let found = super::sockets::scan(folders);
        let mut served = self.served.lock().unwrap();
        if *served == found {
            return;
        }
        let sockets = found.keys().cloned().collect();
        *served = found;
        let _ = self.write(&Down::Other(ToSandbox::Serve { sockets }));
    }

    /// A process inside connected to served socket `socket`: joined to the
    /// host's socket of that name, or refused.
    fn connect(&self, s: u32, socket: &str) {
        let path = self.served.lock().unwrap().get(socket).cloned();
        let refuse = |error: &str| {
            let _ = self.write(&Down::Pipe(Pipe::Shut {
                s,
                error: Some(error.into()),
            }));
        };
        let Some(path) = path else {
            return refuse("No such socket");
        };
        if let Err(error) = self.pipes.accept(s) {
            return refuse(&format!("{error:#}"));
        }
        let pipes = self.pipes.clone();
        let spawned = vendetta_instance::Builder::new()
            .name("pipe connect".into())
            .spawn(
                move || match std::os::unix::net::UnixStream::connect(&path) {
                    Ok(stream) => pipes.start(s, stream),
                    Err(error) => pipes.shut(s, Some(error.to_string()), true),
                },
            );
        if spawned.is_err() {
            self.pipes.shut(s, Some("Could not connect".into()), true);
        }
    }

    fn op(&self, op: Op) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::sync_channel(1);
        self.pending.lock().unwrap().insert((OPS, id), sender);
        if let Err(error) = self.write(&Down::Other(ToSandbox::Op { id, op })) {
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
        if result.as_ref().is_err_and(vendetta_protocol::uncertain) {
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

/// What the host knows of one sandbox.
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    /// `None`: configured but no container ("absent").
    pub state: Option<SandboxState>,
    pub error: Option<String>,
    pub image: String,
}

impl Known {
    /// Whether the container is paused, restarting, or being removed: its
    /// link may still be open, but nothing it is sent is read.
    fn paused(&self) -> bool {
        self.state == Some(SandboxState::Unreachable)
            && self
                .error
                .as_deref()
                .is_some_and(|error| error.contains("paused"))
    }
}

pub struct Link {
    pub sandbox: Sandbox,
    known: Mutex<Known>,
    /// Whether the host has read its state once: before that, `known` is
    /// only where it starts.
    read: AtomicBool,
    conn: Mutex<Option<Arc<Conn>>>,
    /// When the reporter may be started again, after one ended.
    retry: Mutex<Backoff>,
    /// Its listings as last read, which the host serves without waiting on
    /// the sandbox, and shows while its link is down.
    snapshot: Mutex<Snapshot>,
    /// What changed since the last refresh, and the signal to refresh.
    dirty: (Mutex<Dirty>, Condvar),
    /// A host's sandbox: the fingerprint of the folders last copied in on
    /// this link, copied again when they change or it relinks.
    copied: Mutex<Option<String>>,
    /// What its reports are read as (`places`), worked out once.
    own: std::sync::OnceLock<super::places::Own>,
    /// What its runtime says it runs (`describe`), and when it was last asked.
    platform: Mutex<(Option<vendetta_provision::Description>, Option<Instant>)>,
    /// The newest entry of its activity feed read, once a first read took it.
    activity_seq: Mutex<Option<u64>>,
}

/// A sandbox's listings, as its own worker returned them (keys unwrapped).
#[derive(Clone, Default)]
pub struct Snapshot {
    pub agents: Vec<Value>,
    pub history: Option<Vec<Value>>,
    pub teams: Vec<Value>,
    pub prompts: Vec<Value>,
    pub overview: Option<Value>,
    /// Its projects as its own worker keeps them, its checkouts this
    /// sandbox's (`places`).
    pub projects: Vec<vendetta_protocol::rpc::projects::ProjectRecord>,
}

#[derive(Default)]
struct Dirty {
    agents: bool,
    history: bool,
    teams: bool,
    prompts: bool,
    projects: bool,
    /// Its activity feed grew: its agents' turns, questions, and exits.
    activity: bool,
    transcripts: BTreeSet<String>,
}

impl Dirty {
    fn all() -> Self {
        Self {
            agents: true,
            history: true,
            teams: true,
            prompts: true,
            projects: true,
            activity: true,
            transcripts: BTreeSet::new(),
        }
    }
}

impl Link {
    fn new(sandbox: Sandbox) -> Self {
        Self {
            sandbox,
            known: Mutex::new(Known {
                state: None,
                error: None,
                image: String::new(),
            }),
            read: AtomicBool::new(false),
            conn: Mutex::new(None),
            retry: Mutex::default(),
            snapshot: Mutex::default(),
            dirty: (Mutex::new(Dirty::all()), Condvar::new()),
            activity_seq: Mutex::new(None),
            copied: Mutex::new(None),
            platform: Mutex::new((None, None)),
            own: std::sync::OnceLock::new(),
        }
    }

    /// The sandbox as its reports are read: its clone, of its repository's project.
    pub fn own(&self) -> &super::places::Own {
        self.own
            .get_or_init(|| super::places::Own::of(&self.sandbox))
    }

    /// Its OS and architecture, once its runtime has said.
    pub fn platform(&self) -> Option<vendetta_provision::Description> {
        self.platform.lock().unwrap().0.clone()
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snapshot.lock().unwrap().clone()
    }

    /// Its agents and teams as last read, without the rest of its snapshot.
    pub fn agents_and_teams(&self) -> (Vec<Value>, Vec<Value>) {
        let snapshot = self.snapshot.lock().unwrap();
        (snapshot.agents.clone(), snapshot.teams.clone())
    }

    /// Whether its history has been read since the host started.
    pub fn history_read(&self) -> bool {
        self.snapshot.lock().unwrap().history.is_some()
    }

    /// A sandbox's event: what to refresh, never passed on as it came.
    fn sandbox_event(&self, event: Event) {
        let mut dirty = self.dirty.0.lock().unwrap();
        match event {
            Event::Transcript { process_key } => {
                if dirty.transcripts.len() < MAX_TRANSCRIPTS {
                    dirty.transcripts.insert(process_key);
                }
            }
            Event::Agents => dirty.agents = true,
            Event::History => dirty.history = true,
            Event::Teams => dirty.teams = true,
            Event::Prompts => dirty.prompts = true,
            Event::Projects => dirty.projects = true,
            Event::Activity { .. } => dirty.activity = true,
            Event::Resync => {
                let transcripts = std::mem::take(&mut dirty.transcripts);
                *dirty = Dirty::all();
                dirty.transcripts = transcripts;
            }
            _ => return,
        }
        self.dirty.1.notify_one();
    }

    /// Rereads agents and history right now, and publishes what differs.
    pub(crate) fn refresh_now(&self, links: &Links) {
        let dirty = Dirty {
            agents: true,
            history: true,
            teams: false,
            prompts: false,
            projects: false,
            activity: false,
            transcripts: BTreeSet::new(),
        };
        let _ = self.refresh(links, dirty);
    }

    /// Returns whether its agents were read and taken.
    fn refresh(&self, links: &Links, dirty: Dirty) -> bool {
        let read = |method: &str, params: Value, field: &str, cap: usize| -> Option<Vec<Value>> {
            let listing = self.call(method, params, REFRESH_CALL).ok()?;
            let mut entries = listing[field].as_array().cloned().unwrap_or_default();
            entries.truncate(cap);
            Some(entries)
        };
        let mut events = Vec::new();
        // History follows agents: an agent's exit is in both or neither, so a
        // listing never drops an agent whose history still reads live. Agents
        // are read first: an exit between the reads reads exited early, never
        // live late.
        let agents = if dirty.agents {
            read("list_agents", json!({}), "agents", MAX_AGENTS)
        } else {
            None
        };
        let history = if dirty.history || agents.is_some() {
            read(
                "list_history",
                json!({"limit": MAX_HISTORY}),
                "entries",
                MAX_HISTORY,
            )
        } else {
            None
        };
        let took = agents.is_some() && history.is_some();
        // An agents listing whose history could not be read waits for both.
        if !(dirty.agents && history.is_none()) {
            let mut snapshot = self.snapshot.lock().unwrap();
            if let Some(agents) = agents
                && snapshot.agents != agents
            {
                snapshot.agents = agents;
                events.push(Event::Agents);
            }
            if let Some(history) = history
                && snapshot.history.as_ref() != Some(&history)
            {
                super::route::save_history(&self.sandbox, &history);
                snapshot.history = Some(history);
                events.push(Event::History);
            }
        }
        if (dirty.agents || dirty.history)
            && let Ok(overview) = self.call("overview", json!({}), REFRESH_CALL)
        {
            self.snapshot.lock().unwrap().overview = Some(overview);
        }
        if dirty.teams
            && let Some(teams) = read("teams", json!({}), "teams", MAX_AGENTS)
        {
            let mut snapshot = self.snapshot.lock().unwrap();
            if snapshot.teams != teams {
                snapshot.teams = teams;
                events.push(Event::Teams);
            }
        }
        if dirty.prompts
            && let Some(prompts) = read("prompts", json!({}), "prompts", 256)
        {
            let mut snapshot = self.snapshot.lock().unwrap();
            if snapshot.prompts != prompts {
                snapshot.prompts = prompts;
                events.push(Event::Prompts);
            }
        }
        if dirty.projects
            && let Ok(listed) = self.call("list_projects", json!({}), REFRESH_CALL)
        {
            let records = super::places::records(self.own(), &listed);
            self.snapshot.lock().unwrap().projects = records.clone();
            // The host's records keep its checkouts, as this sandbox's place: filed
            // on each read, since the host's sweep may have dropped them meanwhile;
            // written only when they differ.
            // The folder here it was made from is its own project's too.
            let repo = (!self.sandbox.attached)
                .then(|| self.sandbox.repo.canonicalize().ok())
                .flatten();
            if let Err(error) = crate::people::above::above().merge_place(
                &self.sandbox.name,
                &records,
                repo.as_deref().and_then(std::path::Path::to_str),
            ) {
                eprintln!("Sandbox {}: its projects: {error:#}", self.sandbox.name);
            }
        }
        if dirty.activity {
            self.read_activity();
        }
        for key in dirty.transcripts {
            if let Some(process_key) = vendetta_protocol::sandbox_key(&self.sandbox.name, &key) {
                events.push(Event::Transcript { process_key });
            }
        }
        links.publish_all(&events);
        took
    }

    /// Queues its activity feed's new entries, keys wrapped, for the host's
    /// notifications to route as its own agents' (`take_activity`). The first
    /// read only takes the newest number: what happened before is not news.
    fn read_activity(&self) {
        let mut seq = self.activity_seq.lock().unwrap();
        let read = self.call("activity", json!({"after": seq.unwrap_or(0)}), REFRESH_CALL);
        let Ok(read) = read.and_then(|read| Ok(serde_json::from_value::<ActivityRead>(read)?))
        else {
            return;
        };
        let first = seq.is_none();
        *seq = Some(read.seq);
        if first {
            return;
        }
        let mut queued = ACTIVITY.lock().unwrap();
        for mut entry in read.events {
            let (Some(conversation), Some(process)) = (
                vendetta_protocol::sandbox_key(&self.sandbox.name, &entry.conversation_key),
                vendetta_protocol::sandbox_key(&self.sandbox.name, &entry.process_key),
            ) else {
                continue;
            };
            entry.conversation_key = conversation;
            entry.process_key = process;
            if queued.len() < MAX_ACTIVITY {
                queued.push(entry);
            }
        }
    }

    pub fn known(&self) -> Known {
        self.known.lock().unwrap().clone()
    }

    /// Whether its link is up and has read its agents: it runs.
    fn live(&self) -> bool {
        self.conn.lock().unwrap().as_ref().is_some_and(|conn| {
            !conn.closed.load(Ordering::Acquire)
                && conn.hello.lock().unwrap().is_some()
                && conn.fresh.load(Ordering::Acquire)
        })
    }

    /// While its container is made again (`cli::updating`), it reads
    /// updating, whatever the runtime says meanwhile, and its link is let go.
    fn mark_updating(&self, links: &Links) -> bool {
        if !super::cli::updating(&self.sandbox) {
            return false;
        }
        self.drop_conn();
        let image = self.known().image;
        self.set(
            links,
            Known {
                state: Some(SandboxState::Updating),
                error: None,
                image,
            },
        );
        true
    }

    /// The live connection, or the reason calls are refused.
    fn conn(&self) -> Result<Arc<Conn>> {
        let known = self.known();
        // A paused container keeps its link open but reads nothing: refuse
        // before writing, so the call is certain and never waits.
        if known.paused() {
            bail!("sandbox_unreachable: {}", known.error.unwrap_or_default());
        }
        let live = self.conn.lock().unwrap().clone();
        if let Some(conn) = live.filter(|conn| !conn.closed.load(Ordering::Acquire)) {
            return Ok(conn);
        }
        let name = &self.sandbox.name;
        match known.state {
            Some(SandboxState::Stopped) => bail!("sandbox_stopped: {name} is stopped"),
            None if !self.read.load(Ordering::Acquire) => {
                bail!("sandbox_unreachable: {name}'s state is not read yet")
            }
            None => {
                bail!(
                    "sandbox_stopped: {name} was never finished: finish creating it, or remove it"
                )
            }
            Some(SandboxState::Unavailable) => bail!(
                "sandbox_unavailable: {}",
                known
                    .error
                    .unwrap_or_else(|| "the container runtime cannot be used".into())
            ),
            Some(SandboxState::Running | SandboxState::Unreachable) => {
                bail!("sandbox_unreachable: {name}'s link is down")
            }
            Some(SandboxState::Updating) => bail!(
                "sandbox_updating: {name} is being updated onto Vendetta's new image; \
                 try again once it runs"
            ),
        }
    }

    /// Its state as listed: `starting` until the host has read it once.
    pub(crate) fn listed_state(&self) -> vendetta_protocol::rpc::people::SandboxProjectState {
        if self.read.load(Ordering::Acquire) {
            self.known().state.into()
        } else {
            vendetta_protocol::rpc::people::SandboxProjectState::Starting
        }
    }

    /// Whether the host has read its state since it started.
    pub fn read(&self) -> bool {
        self.read.load(Ordering::Acquire)
    }

    /// Whether its state is still being learned: the host has not read it
    /// yet, or its new link has not said hello.
    fn settling(&self) -> bool {
        !self.read.load(Ordering::Acquire)
            || self.conn.lock().unwrap().as_ref().is_some_and(|conn| {
                !conn.closed.load(Ordering::Acquire) && conn.hello.lock().unwrap().is_none()
            })
    }

    /// Waits up to `timeout` while its state is still being learned, as
    /// right after the worker starts, so a call then meets the sandbox as it
    /// is rather than as nothing read yet.
    pub fn settle(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while self.settling() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Waits up to `timeout` for the sandbox's link to say hello.
    pub fn ready(&self, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Ok(conn) = self.conn()
                && conn.hello.lock().unwrap().is_some()
                && conn.fresh.load(Ordering::Acquire)
            {
                return Ok(());
            }
            if Instant::now() > deadline {
                return self.conn().map(drop).and_then(|_| {
                    bail!("sandbox_unreachable: {} did not answer", self.sandbox.name)
                });
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    pub fn lease(&self) -> Result<Lease> {
        let conn = self.conn()?;
        ensure!(
            conn.hello.lock().unwrap().is_some(),
            "sandbox_unreachable: {}'s link is starting",
            self.sandbox.name
        );
        conn.lease()
    }

    pub fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        self.lease()?.call(method, params, timeout)
    }

    pub fn op(&self, op: Op) -> Result<Value> {
        self.conn()?.op(op)
    }

    /// The harness a launch naming none takes here: `preferred` when the image
    /// has it and it is made for sandboxes, else Claude, else the image's first
    /// that is.
    pub fn sandbox_provider(&self, preferred: &str) -> Option<String> {
        sandbox_provider(self.providers(), preferred, |id| {
            vendetta_base::harnesses::get(id).is_some_and(|harness| {
                harness
                    .declaration
                    .has(vendetta_protocol::Capability::Sandboxes)
            })
        })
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
        self.read.store(true, Ordering::Release);
        if changed {
            links.publish_all(&[Event::Sandboxes, Event::Agents, Event::History]);
        }
    }

    fn drop_conn(&self) {
        if let Some(conn) = self.conn.lock().unwrap().take() {
            conn.close();
        }
        *self.copied.lock().unwrap() = None;
    }

    /// A host's sandbox's copied folders, again when they changed.
    fn copy_in(&self, runtime: &Runtime) {
        // An attached sandbox's host copies in its own.
        if self.sandbox.mounts() || self.sandbox.attached {
            return;
        }
        let now = super::ssh_hosts::fingerprint(&self.sandbox);
        if self.copied.lock().unwrap().as_deref() == Some(now.as_str()) {
            return;
        }
        match super::ssh_hosts::sync(runtime, &self.sandbox) {
            Ok(()) => *self.copied.lock().unwrap() = Some(now),
            Err(error) => eprintln!(
                "Sandbox {}: copying its files in: {error:#}",
                self.sandbox.name
            ),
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
        if !self.retry.lock().unwrap().ready() {
            return;
        }
        match spawn(runtime, &self.sandbox.container) {
            Ok((conn, stdout)) => {
                *slot = Some(conn.clone());
                let (link, links) = (self.clone(), links.clone());
                vendetta_instance::spawn(move || read(link, links, conn, stdout));
            }
            Err(error) => {
                self.backoff();
                drop(slot);
                self.set(
                    links,
                    Known {
                        state: Some(SandboxState::Unreachable),
                        error: Some(format!("{error:#}")),
                        image: self.known().image,
                    },
                );
            }
        }
    }

    fn backoff(&self) {
        self.retry.lock().unwrap().failed();
    }
}

/// The reporter, through the runtime's Engine API socket when it serves
/// one (no CLI process per sandbox), else its `exec_command`.
fn spawn(runtime: &Runtime, container: &str) -> Result<(Arc<Conn>, Reading)> {
    #[cfg(feature = "test-hooks")]
    if let Some(stream) = runtime.reporter_stream(container) {
        let stream = stream?;
        let (reading, writing) = (stream.try_clone()?, stream.try_clone()?);
        return Ok(open(Carrier::Stream(stream), writing, Box::new(reading)));
    }
    if let Some(socket) = runtime.engine_socket() {
        match super::engine::exec(
            &socket,
            container,
            &[super::provisioner::VENDETTA, "sandbox-report"],
        ) {
            Ok(stream) => {
                let reading = super::engine::Output::new(stream.try_clone()?);
                let writing = stream.try_clone()?;
                return Ok(open(Carrier::Stream(stream), writing, Box::new(reading)));
            }
            Err(error) => eprintln!(
                "Sandbox {container}: the runtime's socket did not run the reporter, so its CLI does: {error:#}"
            ),
        }
    }
    spawn_command(runtime.reporter_command(container)?)
}

fn spawn_command(mut command: std::process::Command) -> Result<(Arc<Conn>, Reading)> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Starting the sandbox's reporter")?;
    let stdin = child.stdin.take().context("No reporter stdin")?;
    let stdout = child.stdout.take().context("No reporter stdout")?;
    Ok(open(Carrier::Process(child), stdin, Box::new(stdout)))
}

fn open(
    carrier: Carrier,
    stdin: impl std::io::Write + Send + 'static,
    reading: Reading,
) -> (Arc<Conn>, Reading) {
    let conn = Arc::new_cyclic(|conn: &Weak<Conn>| Conn {
        carrier: Mutex::new(carrier),
        writer: {
            let conn = conn.clone();
            Writer::spawn(stdin, move || {
                if let Some(conn) = conn.upgrade() {
                    conn.close();
                }
            })
        },
        pending: Mutex::default(),
        free: Mutex::default(),
        numbers: Channels::new(Side::Dialer),
        next_id: AtomicU64::new(1),
        closed: AtomicBool::new(false),
        hello: Mutex::new(None),
        fresh: AtomicBool::new(false),
        pipes: {
            let conn = conn.clone();
            Pipes::new(
                Side::Dialer,
                Box::new(move |pipe| {
                    conn.upgrade()
                        .is_some_and(|conn| conn.write(&Down::Pipe(pipe)).is_ok())
                }),
            )
        },
        served: Mutex::default(),
    });
    (conn, reading)
}

/// Reads one reporter until it ends.
fn read(link: Arc<Link>, links: Arc<Links>, conn: Arc<Conn>, stdout: Reading) {
    let name = link.sandbox.name.clone();
    let mut reader = BufReader::new(stdout);
    let mismatched = AtomicBool::new(false);
    let result = (|| -> Result<()> {
        let first = read_line(&mut reader)?.context("The reporter ended before saying hello")?;
        conn.writer.heard();
        let Up::Other(FromSandbox::Hello(hello)) =
            Up::parse(&first).context("Invalid reporter hello")?
        else {
            bail!("The reporter did not say hello first");
        };
        if hello.protocol != LINK_PROTOCOL {
            mismatched.store(true, Ordering::Release);
            bail!(
                "{}",
                mismatch(&name, &format!("link protocol {}", hello.protocol))
            );
        }
        ensure!(hello.sandbox == name, "The reporter names another sandbox");
        *conn.hello.lock().unwrap() = Some(hello);
        // Its proxy sockets, before anything it is asked can need them, then
        // as they come and go. An attached sandbox has its host's: none here.
        let folders = if link.sandbox.attached {
            super::sockets::Folders {
                claude: None,
                git: None,
                providers: None,
            }
        } else {
            super::sockets::Folders {
                claude: link.sandbox.claude_dir.clone(),
                git: link.sandbox.git_dir.clone(),
                providers: Some(link.sandbox.directory.join("providers")),
            }
        };
        conn.serve(&folders);
        {
            let conn = conn.clone();
            vendetta_instance::Builder::new()
                .name("link sockets".into())
                .spawn(move || {
                    while !conn.closed.load(Ordering::Acquire) {
                        thread::sleep(vendetta_protocol::timer("LINK_SOCKETS", SOCKETS));
                        conn.serve(&folders);
                    }
                })
                .context("Start the link's socket thread")?;
        }
        // The event channel, then every topic a sandbox has.
        let events = {
            let conn = conn.clone();
            vendetta_instance::spawn(move || -> Result<()> {
                conn.open(EVENTS)?;
                conn.request(
                    EVENTS,
                    "subscribe",
                    json!({"topics": [Topic::Agents, Topic::Transcripts, Topic::History,
                        Topic::Prompts, Topic::Alerts, Topic::Teams, Topic::Canvas, Topic::HostCalls,
                        Topic::Activity]}),
                    Duration::from_secs(10),
                )?;
                Ok(())
            })
        };
        {
            let (link, links, conn) = (link.clone(), links.clone(), conn.clone());
            vendetta_instance::spawn(move || refresh_loop(&link, &links, &conn));
        }
        let mut events = Some(events);
        while let Some(line) = read_line(&mut reader)? {
            conn.writer.heard();
            match Up::parse(&line).context("Invalid link line")? {
                Up::Other(FromSandbox::Hello(_)) => bail!("The reporter said hello twice"),
                Up::Frame { c, frame } => {
                    match serde_json::from_str::<Frame>(frame.get()).context("Invalid link line")? {
                        Frame::Response { id, result, error } => {
                            if let Some(waiter) = conn.pending.lock().unwrap().remove(&(c, id)) {
                                let reply = match (result, error) {
                                    (_, Some(error)) => Reply::Refused(error),
                                    (Some(result), None) => Reply::Done(result),
                                    (None, None) => Reply::Done(Value::Null),
                                };
                                let _ = waiter.try_send(reply);
                            }
                        }
                        // A plugin command of one of its agents: the host's plugin answers.
                        Frame::Event {
                            event: Event::HostCall { call },
                            ..
                        } if c == EVENTS => {
                            let (link, links) = (link.clone(), links.clone());
                            let _ = vendetta_instance::Builder::new()
                                .name("host-call".into())
                                .spawn(move || serve_host_call(&link, &links, call));
                        }
                        // Events were dropped, perhaps a host call's: the held ones are taken.
                        Frame::Event {
                            event: Event::Resync,
                            ..
                        } if c == EVENTS => {
                            link.sandbox_event(Event::Resync);
                            take_held(&link, &links);
                        }
                        Frame::Event { event, .. } if c == EVENTS => link.sandbox_event(event),
                        _ => {}
                    }
                }
                Up::Closed { c, error } => {
                    conn.fail_channel(c, error.as_deref().unwrap_or("Channel closed"));
                    conn.closed_channel(c);
                    if c == EVENTS {
                        bail!("The sandbox's event channel closed");
                    }
                }
                // The host serves no channels of a sandbox's.
                Up::Open { c } => {
                    let _ = conn.write(&Down::Closed {
                        c,
                        error: Some("The host serves no channels".into()),
                    });
                }
                Up::Close { .. } => {}
                // A reporter numbering its pipes in the host's range speaks the
                // wire before crates/link, whatever protocol it said.
                Up::Other(FromSandbox::Connect { s, .. }) if Side::Dialer.owns(s) => {
                    mismatched.store(true, Ordering::Release);
                    bail!("{}", mismatch(&name, "an older link"));
                }
                Up::Other(FromSandbox::Connect { s, socket }) => conn.connect(s, &socket),
                Up::Pipe(pipe) => conn.pipes.receive(pipe),
                Up::Other(FromSandbox::Result { id, ok, error }) => {
                    if let Some(waiter) = conn.pending.lock().unwrap().remove(&(OPS, id)) {
                        let _ = waiter.try_send(match error {
                            Some(error) => Reply::Refused(error),
                            None => Reply::Done(ok.unwrap_or(Value::Null)),
                        });
                    }
                }
            }
            if let Some(handle) = events.take_if(|handle| handle.is_finished()) {
                if let Ok(Err(error)) = handle.join() {
                    bail!("Subscribing to the sandbox's events: {error:#}");
                }
                // Subscribed: the link works, so the next failure relinks soon again.
                link.retry.lock().unwrap().reset();
                // The calls held while no link heard them, as across a relink;
                // any later one is announced.
                take_held(&link, &links);
            }
        }
        Ok(())
    })();
    conn.close();
    conn.carrier.lock().unwrap().reap();
    if mismatched.load(Ordering::Acquire) {
        // Nothing changes until its image does: tried again only now and then.
        link.retry.lock().unwrap().hold();
    } else {
        link.backoff();
    }
    if let Err(error) = &result {
        eprintln!("Sandbox {name}: link ended: {error:#}");
    }
    // The supervisor decides whether the container still runs.
    link.set(
        &links,
        Known {
            state: Some(SandboxState::Unreachable),
            error: Some(
                result
                    .err()
                    .map(|error| format!("{error:#}"))
                    .unwrap_or_else(|| "The link ended".into()),
            ),
            image: link.known().image,
        },
    );
}

/// Why a reporter of another wire is refused, and what moves it onto this one.
fn mismatch(name: &str, speaks: &str) -> String {
    format!(
        "protocol mismatch: sandbox {name} runs an older Vendetta image ({speaks}, this Vendetta \
         link protocol {LINK_PROTOCOL}); run vendetta sandbox update-all, or refresh the image \
         (vendetta sandbox image refresh) and recreate it"
    )
}

/// Keeps a linked sandbox's snapshot current: what its events said changed,
/// and everything every few seconds, at most once per [`REFRESH_GAP`].
fn refresh_loop(link: &Link, links: &Links, conn: &Arc<Conn>) {
    let gap = vendetta_protocol::scaled(REFRESH_GAP);
    let mut last = Instant::now() - gap;
    let mut tried = false;
    while !conn.closed.load(Ordering::Acquire) {
        let dirty = {
            let (lock, signal) = &link.dirty;
            let mut dirty = lock.lock().unwrap();
            let idle = !(dirty.agents
                || dirty.history
                || dirty.teams
                || dirty.prompts
                || !dirty.transcripts.is_empty());
            // A new link reads everything at once, whatever was said before;
            // a failed first read is tried again only every REFRESH.
            if idle && tried {
                dirty = signal
                    .wait_timeout(dirty, vendetta_protocol::timer("LINK_REFRESH", REFRESH))
                    .unwrap()
                    .0;
            }
            let mut taken = std::mem::take(&mut *dirty);
            if idle && !taken.agents && !taken.history && taken.transcripts.is_empty() {
                // Nothing said it changed: reread all now and then anyway.
                taken = Dirty::all();
            }
            taken
        };
        thread::sleep(gap.saturating_sub(last.elapsed()));
        last = Instant::now();
        if conn.closed.load(Ordering::Acquire) {
            break;
        }
        tried = true;
        let first = !conn.fresh.load(Ordering::Acquire);
        let dirty = if first { Dirty::all() } else { dirty };
        if link.refresh(links, dirty) && first {
            // Its agents are this link's now: it runs.
            conn.fresh.store(true, Ordering::Release);
            link.set(
                links,
                Known {
                    state: Some(SandboxState::Running),
                    error: None,
                    image: link.known().image,
                },
            );
        }
    }
}

/// A failure before anything was written: certain, whatever it says.
pub fn certain(error: anyhow::Error) -> anyhow::Error {
    if vendetta_protocol::uncertain(&error) {
        anyhow!("{error:#}")
    } else {
        error
    }
}

type Publish = Box<dyn Fn(&Event) + Send + Sync>;

pub struct Links {
    links: Mutex<HashMap<String, Arc<Link>>>,
    publish: Publish,
    config: Option<PathBuf>,
}

vendetta_instance::instance_local! {
    static LINKS: OnceLock<Arc<Links>> = OnceLock::new();
}

/// The worker's links, in the worker only.
/// A branch name a sandbox may claim: plain, as git allows.
fn plain_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= 200
        && !branch.starts_with(['-', '.', '/'])
        && !branch.contains("..")
        && branch
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_.-".contains(&b))
}

/// What the host's plugin is told of a sandbox agent's call: its key wrapped
/// with this sandbox's name, and paths only inside this sandbox's clone. The
/// sandbox's claims of its work tree and branch are checked, never trusted
/// further: the plugin reads the clone only by fetching from it.
pub(crate) fn host_caller(sandbox: &Sandbox, caller: &Value) -> Result<Value> {
    let key = caller["conversation_key"]
        .as_str()
        .context("Inside a sandbox, only its agents run plugin commands")?;
    let wrapped =
        vendetta_protocol::sandbox_key(&sandbox.name, key).context("Not an agent's key")?;
    let inside = |field: &str| -> Result<Option<String>> {
        let Some(path) = caller[field].as_str() else {
            return Ok(None);
        };
        let path_ref = std::path::Path::new(path);
        ensure!(
            path_ref.is_absolute()
                && path_ref.starts_with(&sandbox.clone)
                && !path_ref
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir)),
            "sandbox_unsupported: run it inside the project's clone"
        );
        Ok(Some(path.to_owned()))
    };
    let cwd = inside("cwd")?.context("sandbox_unsupported: run it inside the project's clone")?;
    let top = inside("top")?;
    let branch = caller["branch"].as_str().filter(|b| plain_branch(b));
    Ok(
        json!({"conversation_key": wrapped, "cwd": cwd, "owner": false,
        "sandbox": sandbox.name, "top": top, "branch": branch}),
    )
}

/// Serves every plugin command the sandbox holds that no host took.
fn take_held(link: &Arc<Link>, links: &Arc<Links>) {
    let (link, links) = (link.clone(), links.clone());
    let _ = vendetta_instance::Builder::new()
        .name("host-calls".into())
        .spawn(move || {
            let Ok(held) = link.call("host_calls", json!({}), Duration::from_secs(10)) else {
                return;
            };
            for call in held["calls"].as_array().into_iter().flatten() {
                if let Some(call) = call.as_u64() {
                    let (link, links) = (link.clone(), links.clone());
                    let _ = vendetta_instance::Builder::new()
                        .name("host-call".into())
                        .spawn(move || serve_host_call(&link, &links, call));
                }
            }
        });
}

/// Takes one of a sandbox's plugin commands, asks the host's plugin, and answers.
fn serve_host_call(link: &Link, links: &Links, call: u64) {
    let Ok(payload) = link.call("host_take", json!({"call": call}), Duration::from_secs(10)) else {
        return;
    };
    let result = (|| -> Result<Value> {
        if super::secrets::is_secret(&payload) {
            return super::secrets::serve(&link.sandbox.name, &payload, &AtomicBool::new(false));
        }
        if let Some(answer) = crate::people::above::above().serve_workflows(link, &payload) {
            return answer;
        }
        let caller = host_caller(&link.sandbox, &payload["caller"])?;
        let params = json!({"plugin": payload["plugin"], "action": payload["action"], "args": payload["args"]});
        let (inner, plugin, answer) = vendetta_plugins::ui::begin_command(&params, caller)?;
        (links.publish)(&Event::UiCall {
            call: inner,
            plugin,
        });
        vendetta_plugins::ui::wait(inner, &answer, vendetta_plugins::ui::COMMAND_TIME)
    })();
    let reply = match result {
        Ok(result) => json!({"call": call, "result": result}),
        Err(error) => json!({"call": call, "error": format!("{error:#}")}),
    };
    if let Err(error) = link.call("host_reply", reply, Duration::from_secs(10)) {
        eprintln!(
            "Sandbox {}: answering a plugin command: {error:#}",
            link.sandbox.name
        );
    }
}

type ActivityRead = vendetta_protocol::rpc::activity::Activity;

/// The most sandbox activity entries waiting for the host's notifications.
const MAX_ACTIVITY: usize = 256;

vendetta_instance::instance_local! {
    /// Sandboxes' activity entries, keys wrapped, waiting to be routed.
    static ACTIVITY: Mutex<Vec<vendetta_protocol::rpc::activity::ActivityEntry>> =
        Mutex::new(Vec::new());
}

/// The sandboxes' activity entries read since the last call, oldest first:
/// what their agents did, for the host to route as it routes its own.
pub fn take_activity() -> Vec<vendetta_protocol::rpc::activity::ActivityEntry> {
    std::mem::take(&mut *ACTIVITY.lock().unwrap())
}

pub fn links() -> Option<Arc<Links>> {
    LINKS.get().cloned()
}

/// Starts linking sandboxes; the worker calls this once.
pub fn start(config: Option<PathBuf>, publish: Publish) -> Arc<Links> {
    let links = Arc::new(Links {
        links: Mutex::default(),
        publish,
        config,
    });
    if LINKS.set(links.clone()).is_err() {
        return LINKS.get().cloned().unwrap();
    }
    // Linked before plugins start, so a call to every sandbox finds each.
    if let Ok(settings) = links.settings() {
        links.table(&settings);
    }
    let supervisor = links.clone();
    vendetta_instance::Builder::new()
        .name("sandboxes".into())
        .spawn(move || supervisor.supervise())
        .expect("sandbox supervisor thread");
    links
}

impl Links {
    fn publish_all(&self, events: &[Event]) {
        for event in events {
            (self.publish)(event);
        }
    }

    pub fn get(&self, name: &str) -> Option<Arc<Link>> {
        self.links.lock().unwrap().get(name).cloned()
    }

    /// The link of `name`, reading the projects again first when it has
    /// none yet: a project just added is linked before its first launch.
    pub(crate) fn get_fresh(self: &Arc<Self>, name: &str) -> Option<Arc<Link>> {
        if let Some(link) = self.get(name) {
            return Some(link);
        }
        if let Ok(settings) = self.settings()
            && settings.projects.contains_key(name)
        {
            self.poll(&settings);
        }
        self.get(name)
    }

    pub fn all(&self) -> Vec<Arc<Link>> {
        let mut links: Vec<_> = self.links.lock().unwrap().values().cloned().collect();
        links.sort_by(|a, b| a.sandbox.name.cmp(&b.sandbox.name));
        links
    }

    pub fn settings(&self) -> Result<Settings> {
        super::settings(self.config.clone())
    }

    /// Links each configured sandbox, and lets go of the rest: the
    /// configured sandboxes.
    fn table(&self, settings: &Settings) -> Vec<Sandbox> {
        let configured = super::configured(settings, &vendetta_protocol::state_directory());
        let mut links = self.links.lock().unwrap();
        links.retain(|name, link| {
            let keep = configured
                .iter()
                .any(|sandbox| sandbox.name == *name && *sandbox == link.sandbox);
            if !keep {
                link.drop_conn();
            }
            keep
        });
        for sandbox in &configured {
            links
                .entry(sandbox.name.clone())
                .or_insert_with(|| Arc::new(Link::new(sandbox.clone())));
        }
        configured
    }

    fn supervise(self: Arc<Self>) {
        let heartbeat =
            vendetta_protocol::Heartbeat::new("Sandbox supervisor", Duration::from_secs(300));
        let mut settings: Option<Settings> = None;
        loop {
            heartbeat.beat();
            if let Ok(current) = self.settings() {
                settings = Some(current);
            }
            if let Some(settings) = &settings {
                self.poll(settings);
            }
            thread::sleep(vendetta_protocol::timer("SANDBOX_POLL", POLL));
        }
    }

    /// Starts or starts the sandbox named `name` now, for a launch or resume,
    /// and waits for its link.
    pub(crate) fn start_sandbox(self: &Arc<Self>, name: &str) -> Result<Arc<Link>> {
        let settings = self.settings()?;
        let link = self
            .get(name)
            .with_context(|| format!("No sandbox {name}"))?;
        Runtime::for_sandbox(&settings, &link.sandbox)
            .map_err(|error| anyhow!("sandbox_unavailable: {error:#}"))?;
        let runtime = Runtime::new(&settings).unwrap_or_else(|_| Runtime::absent(&settings));
        let known = link.known();
        if known.paused() {
            bail!("sandbox_unreachable: {}", known.error.unwrap_or_default());
        }
        if known.state == Some(SandboxState::Updating) || super::cli::updating(&link.sandbox) {
            bail!(
                "sandbox_updating: {name} is being updated onto Vendetta's new image; \
                 try again once it runs"
            );
        }
        // Nothing starts a sandbox whose runtime cannot be used.
        if known.state == Some(SandboxState::Unavailable) {
            bail!(
                "sandbox_unavailable: {}",
                known
                    .error
                    .unwrap_or_else(|| "The container runtime cannot be used.".into())
            );
        }
        // Relink at once, whatever the backoff says.
        link.retry.lock().unwrap().reset();
        if known.state != Some(SandboxState::Running) {
            let state = vendetta_protocol::state_directory();
            let context = super::cli::Sandboxes {
                instance: super::instance(&state),
                built: super::cli::built_file_for(&state, &settings.runtime),
                state,
                runtime: runtime.clone(),
                settings: settings.clone(),
            };
            super::cli::start(&context, &link.sandbox)?;
            self.poll(&settings);
        }
        link.ready(Duration::from_secs(20))?;
        // A host's sandbox has its files before anything starts in it.
        if let Ok(runtime) = Runtime::for_sandbox(&settings, &link.sandbox) {
            link.copy_in(&runtime);
        }
        Ok(link)
    }

    fn poll(self: &Arc<Self>, settings: &Settings) {
        let configured = self.table(settings);
        if configured.is_empty() {
            return;
        }
        let instance = super::instance(&vendetta_protocol::state_directory());
        // Instructions changed in the config reach each made sandbox's next sessions.
        for sandbox in configured
            .iter()
            .filter(|sandbox| sandbox.directory.is_dir())
        {
            if let Err(error) = sandbox.write_instructions(&settings.instructions) {
                eprintln!("Sandbox {}: instructions: {error:#}", sandbox.name);
            }
        }
        // Sandboxes by the runtime they run on: this host's, or each host's.
        let mut groups: Vec<(Runtime, Vec<Arc<Link>>)> = Vec::new();
        for link in self.all() {
            match Runtime::for_sandbox(settings, &link.sandbox) {
                Ok(runtime) => match groups.iter_mut().find(|(known, _)| known.same(&runtime)) {
                    Some((_, links)) => links.push(link),
                    None => groups.push((runtime, vec![link])),
                },
                Err(error) => self.mark_unavailable(&[link], format!("{error:#}")),
            }
        }
        for (runtime, links) in groups {
            self.poll_on(&runtime, &links, &instance);
        }
    }

    /// One runtime call for every sandbox on `runtime`, so a slow runtime
    /// costs one deadline.
    fn poll_on(self: &Arc<Self>, runtime: &Runtime, links: &[Arc<Link>], instance: &str) {
        describe(runtime, links);
        let names: Vec<String> = links
            .iter()
            .map(|link| link.sandbox.container.clone())
            .collect();
        let containers = match runtime.inspect_all(&names) {
            Ok(containers) => containers,
            Err(error) => {
                self.mark_unavailable(links, format!("{error:#}"));
                return;
            }
        };
        for link in links {
            if link.mark_updating(self) {
                continue;
            }
            let known = match containers.get(&link.sandbox.container) {
                None => {
                    // No container to link: the one made next links at once.
                    link.retry.lock().unwrap().reset();
                    Known {
                        state: None,
                        error: None,
                        image: String::new(),
                    }
                }
                // An attached sandbox's host answers for its own only.
                Some(container)
                    if !link.sandbox.attached
                        && (container.instance != instance
                            || container.sandbox != link.sandbox.name) =>
                {
                    Known {
                        state: Some(SandboxState::Unavailable),
                        error: Some(format!(
                            "{} belongs to another Vendetta",
                            link.sandbox.container
                        )),
                        image: container.image.clone(),
                    }
                }
                Some(container) => match container.status {
                    Status::Running => {
                        let live = link.conn.lock().unwrap().clone();
                        if let Some(conn) = &live {
                            if conn.stalled() {
                                // It stopped reading or answering: relink.
                                conn.close();
                            } else {
                                conn.ping();
                            }
                        }
                        link.ensure_conn(self, runtime);
                        let conn = link.conn.lock().unwrap().clone();
                        let up = conn.is_some_and(|conn| {
                            !conn.closed.load(Ordering::Acquire)
                                && conn.hello.lock().unwrap().is_some()
                                && conn.fresh.load(Ordering::Acquire)
                        });
                        if up {
                            link.copy_in(runtime);
                        }
                        let current = link.known();
                        Known {
                            state: Some(if up {
                                SandboxState::Running
                            } else {
                                SandboxState::Unreachable
                            }),
                            error: if up { None } else { current.error },
                            image: container.image.clone(),
                        }
                    }
                    Status::Stopped => {
                        link.drop_conn();
                        // A link that ended with its container is no failure:
                        // it links at once when the container runs again.
                        link.retry.lock().unwrap().reset();
                        Known {
                            state: Some(SandboxState::Stopped),
                            error: None,
                            image: container.image.clone(),
                        }
                    }
                    Status::Busy => Known {
                        state: Some(SandboxState::Unreachable),
                        error: Some(format!(
                            "{} is paused, restarting, or being removed",
                            link.sandbox.container
                        )),
                        image: container.image.clone(),
                    },
                },
            };
            link.set(self, known);
        }
    }

    /// The runtime's status call failed. A sandbox whose link answers runs,
    /// whatever the call said; while another sandbox of this runtime is
    /// being made again (a host's Podman busy with it), the rest keep their
    /// last state. Only then is the runtime called unavailable.
    fn mark_unavailable(&self, links: &[Arc<Link>], error: String) {
        let busy = links.iter().any(|link| super::cli::updating(&link.sandbox));
        for link in links {
            if link.mark_updating(self) || link.live() {
                continue;
            }
            if busy && link.known().state.is_some() {
                continue;
            }
            link.drop_conn();
            link.set(
                self,
                Known {
                    state: Some(SandboxState::Unavailable),
                    error: Some(error.clone()),
                    image: String::new(),
                },
            );
        }
    }
}

/// Asks `runtime` once what its sandboxes run, for those that do not know
/// yet: again after a minute when it could not say.
fn describe(runtime: &Runtime, links: &[Arc<Link>]) {
    let unknown: Vec<&Arc<Link>> = links
        .iter()
        .filter(|link| {
            let platform = link.platform.lock().unwrap();
            platform.0.is_none()
                && platform
                    .1
                    .is_none_or(|asked| asked.elapsed() > Duration::from_secs(60))
        })
        .collect();
    if unknown.is_empty() {
        return;
    }
    let described = runtime.describe().ok();
    for link in unknown {
        *link.platform.lock().unwrap() = (described.clone(), Some(Instant::now()));
    }
}

/// Of `providers`, `preferred` when `sandboxed` says it is made for
/// sandboxes, else Claude, the image's own (its Mod, its socket mode), else
/// the first that is.
fn sandbox_provider(
    providers: Vec<String>,
    preferred: &str,
    sandboxed: impl Fn(&str) -> bool,
) -> Option<String> {
    let made: Vec<String> = providers.into_iter().filter(|id| sandboxed(id)).collect();
    made.iter()
        .find(|id| *id == preferred)
        .or_else(|| made.iter().find(|id| *id == "claude"))
        .or(made.first())
        .cloned()
}

#[cfg(test)]
mod scripted;

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn sandbox(name: &str) -> Sandbox {
        Sandbox {
            name: name.into(),
            container: "c".into(),
            claude_volume: String::new(),
            state_volume: String::new(),
            tools_volume: String::new(),
            clone_volume: String::new(),
            repo: "/home/u/groceries".into(),
            clone: "/state/sandboxes/groceries/groceries".into(),
            inbox: "/state/sandboxes/groceries/inbox".into(),
            directory: "/state/sandboxes/groceries".into(),
            memory: String::new(),
            claude_dir: None,
            git_dir: None,
            own_claude: false,
            cpus: None,
            pids: None,
            on_host: None,
            attached: false,
            runtime: "podman".into(),
            no_binds: false,
            disk: None,
        }
    }

    #[test]
    fn a_sandboxes_plugin_command_names_only_its_own_agent_and_clone() {
        let sandbox = sandbox("groceries");
        let inner = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
        let caller = json!({"conversation_key": inner, "cwd": "/state/sandboxes/groceries/groceries/src",
            "top": "/state/sandboxes/groceries/groceries", "branch": "fix/login", "owner": false});
        let host = host_caller(&sandbox, &caller).unwrap();
        assert_eq!(
            vendetta_protocol::sandbox_identity(host["conversation_key"].as_str().unwrap()),
            Some(("groceries", inner.as_str()))
        );
        assert_eq!(
            (
                host["sandbox"].clone(),
                host["branch"].clone(),
                host["owner"].clone()
            ),
            (json!("groceries"), json!("fix/login"), json!(false))
        );
        // Outside its clone, through `..`, with no agent, or a branch that is no name: refused or dropped.
        for cwd in [
            "/home/u/groceries",
            "/state/sandboxes/groceries/groceries/../inbox",
            "src",
        ] {
            let mut bad = caller.clone();
            bad["cwd"] = json!(cwd);
            assert!(host_caller(&sandbox, &bad).is_err(), "{cwd}");
        }
        let mut owner = caller.clone();
        owner["conversation_key"] = Value::Null;
        assert!(host_caller(&sandbox, &owner).is_err());
        let mut odd = caller.clone();
        odd["branch"] = json!("a b; rm");
        assert!(host_caller(&sandbox, &odd).unwrap()["branch"].is_null());
    }

    /// A stand-in for a reporter of the image before crates/link: it says
    /// hello with `protocol`, connects pipe 1 of its old numbering, and
    /// connects the next each time the host shuts one, as a bridge inside
    /// reconnects at once, until a thousand, so a spin fails rather than
    /// hangs. It writes how many lines it read to `count`.
    fn old_reporter(protocol: u32, count: &std::path::Path) -> std::process::Command {
        let script = r#"
import json, sys
protocol, count = int(sys.argv[1]), sys.argv[2]
def up(line):
    sys.stdout.write(json.dumps(line) + "\n"); sys.stdout.flush()
up({"hello": {"protocol": protocol, "version": "0.1.0", "sandbox": "m", "providers": []}})
s, read = 1, 0
up({"connect": {"s": s, "socket": "git/git.sock"}})
for line in sys.stdin:
    read += 1
    open(count, "w").write(str(read))
    if "shut" in json.loads(line).get("pipe", {}):
        s += 1
        if s > 1000:
            break
        up({"connect": {"s": s, "socket": "git/git.sock"}})
"#;
        let mut command = vendetta_instance::command("python3");
        command
            .args(["-I", "-c", script])
            .arg(protocol.to_string())
            .arg(count);
        command
    }

    #[test]
    fn an_old_reporter_is_refused_at_once_and_never_spins() {
        let links = Links {
            links: Mutex::default(),
            publish: Box::new(|_| {}),
            config: None,
        };
        let links = Arc::new(links);
        for protocol in [2, LINK_PROTOCOL] {
            let dir = tempfile::tempdir().unwrap();
            let count = dir.path().join("count");
            let link = Arc::new(Link::new(sandbox("m")));
            let (conn, stdout) = spawn_command(old_reporter(protocol, &count)).unwrap();
            let started = Instant::now();
            read(link.clone(), links.clone(), conn.clone(), stdout);
            // Refused at its hello, or at its first pipe: at once, never after
            // a run of connections.
            assert!(started.elapsed() < Duration::from_secs(5), "{protocol}");
            let read_lines: u32 = std::fs::read_to_string(&count)
                .ok()
                .and_then(|text| text.parse().ok())
                .unwrap_or(0);
            assert!(read_lines <= 2, "protocol {protocol}: {read_lines} lines");
            let error = link.known().error.unwrap_or_default();
            assert!(
                error.contains("protocol mismatch")
                    && error.contains("vendetta sandbox update-all")
                    && error.contains("vendetta sandbox image refresh"),
                "{error}"
            );
            assert!(conn.closed.load(Ordering::Acquire));
            // Its reporter ended, and none is started again for the longest wait.
            let Carrier::Process(child) = &mut *conn.carrier.lock().unwrap() else {
                panic!("a test's reporter is a process");
            };
            assert!(child.try_wait().unwrap().is_some());
            let retry = link.retry.lock().unwrap();
            assert!(!retry.ready() && retry.wait() == vendetta_link::BACKOFF_MOST);
        }
    }

    #[test]
    fn a_reporter_that_ends_after_its_hello_backs_off_ever_longer() {
        let links = Arc::new(Links {
            links: Mutex::default(),
            publish: Box::new(|_| {}),
            config: None,
        });
        let link = Arc::new(Link::new(sandbox("m")));
        let mut waits = Vec::new();
        for _ in 0..3 {
            let mut command = vendetta_instance::command("sh");
            command.args([
                "-c",
                &format!(
                    r#"echo '{{"hello":{{"protocol":{LINK_PROTOCOL},"version":"1","sandbox":"m","providers":[]}}}}'"#
                ),
            ]);
            let (conn, stdout) = spawn_command(command).unwrap();
            read(link.clone(), links.clone(), conn, stdout);
            waits.push(link.retry.lock().unwrap().wait().as_secs());
        }
        // A hello alone is no working link: the wait keeps doubling.
        assert_eq!(waits, [2, 4, 8]);
    }

    #[test]
    fn a_sandbox_not_read_yet_is_waited_for_and_never_called_unfinished() {
        let links = Arc::new(Links {
            links: Mutex::default(),
            publish: Box::new(|_| {}),
            config: None,
        });
        let link = Arc::new(Link::new(sandbox("m")));
        // Listed as starting, never absent, until the worker's first look.
        assert_eq!(
            link.listed_state(),
            vendetta_protocol::rpc::people::SandboxProjectState::Starting
        );
        let error = link
            .call("x", json!({}), Duration::from_secs(1))
            .unwrap_err();
        assert!(
            format!("{error:#}").contains("sandbox_unreachable: m's state is not read yet"),
            "{error:#}"
        );
        // The worker's first look comes while a call waits: the call meets it.
        let (reader, writer) = (link.clone(), link.clone());
        let looked = vendetta_instance::spawn(move || {
            // sleep-ok: lets the reader start waiting first; it meets the look either way.
            thread::sleep(Duration::from_millis(50));
            writer.set(
                &links,
                Known {
                    state: Some(SandboxState::Stopped),
                    error: None,
                    image: String::new(),
                },
            );
        });
        let started = Instant::now();
        reader.settle(Duration::from_secs(5));
        assert!(started.elapsed() < Duration::from_secs(4));
        looked.join().unwrap();
        let error = link
            .call("x", json!({}), Duration::from_secs(1))
            .unwrap_err();
        assert!(format!("{error:#}").contains("m is stopped"), "{error:#}");
        assert_eq!(
            link.listed_state(),
            vendetta_protocol::rpc::people::SandboxProjectState::Stopped
        );
        // Once read, an absent container is unfinished, and nothing waits.
        let made = Arc::new(Link::new(sandbox("n")));
        made.read.store(true, Ordering::Release);
        let started = Instant::now();
        made.settle(Duration::from_secs(5));
        assert!(started.elapsed() < Duration::from_secs(1));
        let error = made
            .call("x", json!({}), Duration::from_secs(1))
            .unwrap_err();
        assert!(format!("{error:#}").contains("never finished"), "{error:#}");
        assert_eq!(
            made.listed_state(),
            vendetta_protocol::rpc::people::SandboxProjectState::Absent
        );
    }

    /// A reporter that never reads or writes.
    fn deaf() -> Arc<Conn> {
        let mut command = vendetta_instance::command("sleep");
        command.arg("30");
        spawn_command(command).unwrap().0
    }

    #[test]
    fn a_reporter_that_stops_reading_or_answering_reads_as_stalled() {
        let conn = deaf();
        assert!(
            !conn
                .writer
                .stalled(Duration::from_secs(60), Duration::from_secs(60))
        );
        // More than the pipe holds (64 KiB on Linux and macOS): the writer
        // blocks, callers do not.
        let started = Instant::now();
        for id in 0..4 {
            conn.send_frame(
                1,
                &Frame::Request {
                    id,
                    method: "x".repeat(256 << 10),
                    params: Value::Null,
                },
            )
            .unwrap();
        }
        // A blocked caller would wait for the reporter's 30 s; serializing
        // takes a second or more on a loaded runner.
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "a write blocked its caller"
        );
        // The blocked write reads stalled once it has taken longer than asked.
        let deadline = Instant::now() + Duration::from_secs(10);
        let writing = || {
            conn.writer
                .stalled(Duration::from_millis(100), Duration::from_secs(60))
        };
        while !writing() {
            assert!(
                Instant::now() < deadline,
                "a blocked write never read stalled"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            conn.writer
                .stalled(Duration::from_secs(60), Duration::from_millis(100))
        );
        conn.close();
    }

    #[test]
    fn a_call_written_before_its_channel_ended_is_uncertain() {
        let conn = deaf();
        let (sender, receiver) = mpsc::sync_channel(1);
        conn.pending.lock().unwrap().insert((3, 1), sender);
        conn.fail_channel(3, "Channel closed");
        let error = conn
            .wait((3, 1), receiver, Duration::from_secs(1))
            .unwrap_err();
        assert!(vendetta_protocol::uncertain(&error));
        // The sandbox's own refusal is certain.
        let (sender, receiver) = mpsc::sync_channel(1);
        sender
            .try_send(Reply::Refused("sandbox says no".into()))
            .ok();
        let error = conn
            .wait((3, 2), receiver, Duration::from_secs(1))
            .unwrap_err();
        assert!(!vendetta_protocol::uncertain(&error));
        assert!(!vendetta_protocol::uncertain(&certain(
            Uncertain("x".into()).into()
        )));
        conn.close();
    }

    #[test]
    fn a_sandbox_reaches_only_the_sockets_it_was_served() {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join("git");
        std::fs::create_dir_all(&git).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(git.join("git.sock")).unwrap();
        let other = std::os::unix::net::UnixListener::bind(dir.path().join("other.sock")).unwrap();
        other.set_nonblocking(true).unwrap();
        let conn = deaf();
        conn.serve(&super::super::sockets::Folders {
            git: Some(git.clone()),
            ..Default::default()
        });
        assert_eq!(
            conn.served.lock().unwrap().keys().collect::<Vec<_>>(),
            ["git/git.sock"]
        );
        // A name it was not served, or a path, joins nothing.
        let theirs = |n| Side::Listener.number(n);
        for name in ["claude/claude.sock", "git/../other.sock", "/tmp/x.sock"] {
            conn.connect(theirs(1), name);
            assert_eq!(conn.pipes.len(), 0, "{name}");
        }
        assert!(other.accept().is_err());
        // Nor does a number of the host's own.
        conn.connect(1, "git/git.sock");
        assert_eq!(conn.pipes.len(), 0);
        // The served one is joined to the host's socket.
        conn.connect(theirs(2), "git/git.sock");
        assert_eq!(conn.pipes.len(), 1);
        listener.accept().unwrap();
        conn.close();
        assert_eq!(conn.pipes.len(), 0);
    }

    #[test]
    fn a_link_out_of_channels_refuses_and_keeps_its_calls() {
        let conn = deaf();
        while conn.numbers.allocate().is_some() {}
        let error = conn.lease().err().unwrap();
        assert!(error.to_string().starts_with("sandbox_busy"), "{error}");
        assert!(!conn.closed.load(Ordering::Acquire));
        conn.close();
        // Numbers the reporter closed are opened again before new ones,
        // unless free for a call already.
        let conn = deaf();
        let (five, six) = (
            conn.numbers.allocate().unwrap(),
            conn.numbers.allocate().unwrap(),
        );
        conn.free.lock().unwrap().push(six);
        conn.closed_channel(five);
        conn.closed_channel(five);
        conn.closed_channel(six);
        assert_eq!(conn.numbers.allocate(), Some(five));
        assert_eq!(conn.numbers.allocate(), Some(six + 1));
        conn.close();
    }

    #[test]
    fn a_launch_naming_no_harness_takes_the_default_when_sandboxes_run_it() {
        let image = || vec!["codex".to_owned(), "omp".to_owned(), "claude".to_owned()];
        let sandboxed = |id: &str| id != "codex";
        assert_eq!(
            super::sandbox_provider(image(), "claude", sandboxed).as_deref(),
            Some("claude")
        );
        // A default sandboxes do not run takes Claude, wherever the image lists it.
        assert_eq!(
            super::sandbox_provider(image(), "codex", sandboxed).as_deref(),
            Some("claude")
        );
        assert_eq!(
            super::sandbox_provider(vec!["omp".to_owned()], "codex", sandboxed).as_deref(),
            Some("omp")
        );
        assert_eq!(
            super::sandbox_provider(Vec::new(), "claude", sandboxed),
            None
        );
    }
}
