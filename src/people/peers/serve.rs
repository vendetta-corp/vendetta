//! The far end of other people's links: this worker's socket for each
//! caller, which answers only what this person shares with them, as the
//! socket names them, and only the calls a share allows. Each call reads the shares afresh, so
//! one ended or lowered takes effect on the next call.
//!
//! A peer's calls run on a control of their own with the owner's rights, so
//! nothing here may pass a call on that [`BY_ID`] does not list, nor
//! name anything the caller was not shown.

use super::{
    Peers,
    identity::{Directory, Person},
    shares::{Share, Shares},
};
use crate::control::methods::Control;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::BufReader,
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::Receiver,
    },
    thread::{self, JoinHandle},
};
use vendetta_protocol::{Event, Frame, Hello, PROTOCOL, Subscribe, Topic, Welcome};

/// What a peer may subscribe to.
pub(super) const TOPICS: [Topic; 8] = [
    Topic::Agents,
    Topic::History,
    Topic::Teams,
    Topic::Transcripts,
    Topic::Prompts,
    Topic::Shares,
    Topic::People,
    Topic::Ui,
];

/// How long a write to, or a connect to, another person's worker may wait:
/// one that never reads cannot hold a thread.
pub const IO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The most calls one person makes into one machine at once, and all people
/// together: a machine's link has 16 channels, and the owner keeps the rest.
const PERSON_CALLS: usize = 4;
const PEOPLE_CALLS: usize = 8;
/// The longest `wait_for_agent` across a share, as on this computer.
const WAIT_SECONDS: u64 = 30;

/// Calls in flight into each machine, by person.
#[derive(Default)]
struct Slots(Mutex<HashMap<String, HashMap<String, usize>>>);

/// One call's slot, given back when it ends.
struct Slot<'a> {
    slots: &'a Slots,
    machine: String,
    person: String,
}

impl Slots {
    fn take(&self, machine: &str, person: &str) -> Option<Slot<'_>> {
        let mut all = self.0.lock().unwrap();
        let machine_calls = all.entry(machine.to_owned()).or_default();
        let total: usize = machine_calls.values().sum();
        let theirs = machine_calls.entry(person.to_owned()).or_default();
        if *theirs >= PERSON_CALLS || total >= PEOPLE_CALLS {
            return None;
        }
        *theirs += 1;
        Some(Slot {
            slots: self,
            machine: machine.to_owned(),
            person: person.to_owned(),
        })
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut all = self.slots.0.lock().unwrap();
        if let Some(machine) = all.get_mut(&self.machine) {
            if let Some(count) = machine.get_mut(&self.person) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    machine.remove(&self.person);
                }
            }
            if machine.is_empty() {
                all.remove(&self.machine);
            }
        }
    }
}

static SLOTS: std::sync::LazyLock<Slots> = std::sync::LazyLock::new(Slots::default);

/// The longest frame a peer may send: a prompt with its images fits.
const MAX_FRAME: usize = 24 * 1024 * 1024;

/// The most peer connections served at once.
const MAX_CONNECTIONS: usize = 64;

/// What a person may call on an agent or conversation of a project shared
/// with them: everything but stopping, deleting, and the machine's own,
/// which stay with the sharer.
const BY_ID: [&str; 17] = [
    "read_agent_messages",
    "prepare_agent_messages",
    "read_agent_history",
    "read_agent_progress",
    "read_agent_todos",
    "read_agent_question",
    "read_agent_page",
    "agent_info",
    "screen",
    "wait_for_agent",
    "send_message",
    "send_image",
    "answer_agent_question",
    "interrupt_agent",
    "agent_commands",
    "read_agent_file_image",
    "resume_agent",
];

/// Whether a person may call `method` on a shared agent.
pub fn allowed(method: &str) -> bool {
    BY_ID.contains(&method)
}

/// The slash commands a person may send across a share: ones that change nothing of
/// the conversation's but its context. `/clear`, `/resume`, skills, and the
/// rest stay with its owner.
const SHARED_COMMANDS: [&str; 4] = ["/compact", "/context", "/cost", "/usage"];

/// Whether a prompt may go across a share: not a slash command, or one of
/// [`SHARED_COMMANDS`].
pub fn prompt_allowed(text: &str) -> bool {
    let trimmed = text.trim_start();
    if !trimmed.starts_with('/') {
        return true;
    }
    let command = trimmed
        .split(char::is_whitespace)
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    SHARED_COMMANDS.contains(&command.as_str())
}

/// Binds `path`, a socket only this worker serves: a stale one from an
/// earlier run is replaced; a live one means another worker holds it.
fn bind(path: &std::path::Path) -> Result<UnixListener> {
    if std::fs::symlink_metadata(path).is_ok() {
        ensure!(
            UnixStream::connect(path).is_err(),
            "Another process serves the link socket {}",
            path.display()
        );
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path).with_context(|| format!("Bind {}", path.display()))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Connects to another worker's socket for this one, within [`IO_TIMEOUT`].
pub fn connect(path: &std::path::Path) -> Result<UnixStream> {
    connect_within(path, IO_TIMEOUT)
}

fn connect_within(path: &std::path::Path, wait: std::time::Duration) -> Result<UnixStream> {
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: a zeroed sockaddr_un is a valid empty address.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    ensure!(bytes.len() < address.sun_path.len(), "Socket path too long");
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (slot, byte) in address.sun_path.iter_mut().zip(bytes) {
        *slot = *byte as libc::c_char;
    }
    let length = std::mem::size_of::<libc::sa_family_t>() + bytes.len() + 1;
    // SAFETY: socket has no preconditions; the descriptor is owned at once.
    #[cfg(target_os = "linux")]
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    #[cfg(not(target_os = "linux"))]
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    ensure!(fd >= 0, std::io::Error::last_os_error());
    // SAFETY: fd is a new descriptor nothing else owns.
    let socket = unsafe { OwnedFd::from_raw_fd(fd) };
    // No SOCK_CLOEXEC there: set at once, before anything else runs here.
    #[cfg(not(target_os = "linux"))]
    // SAFETY: fcntl on the descriptor just made.
    ensure!(
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == 0,
        std::io::Error::last_os_error()
    );
    // A listener that never accepts, its queue full, would hold connect
    // forever: Linux bounds a Unix connect's wait by the send timeout.
    let timeout = libc::timeval {
        tv_sec: wait.as_secs() as libc::time_t,
        tv_usec: wait.subsec_micros() as libc::suseconds_t,
    };
    // SAFETY: the option is a timeval of the given size, on our descriptor.
    let set = unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_SNDTIMEO,
            (&raw const timeout).cast(),
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        )
    };
    ensure!(set == 0, std::io::Error::last_os_error());
    // SAFETY: address is a sockaddr_un of at least `length` bytes.
    let connected =
        unsafe { libc::connect(fd, (&raw const address).cast(), length as libc::socklen_t) };
    ensure!(connected == 0, std::io::Error::last_os_error());
    let stream = UnixStream::from(socket);
    // Only this account's workers are peers.
    let (_, uid) = vendetta_protocol::process::peer(&stream)?;
    ensure!(
        uid == super::identity::current_uid(),
        "{} is not served by this account",
        path.display()
    );
    Ok(stream)
}

/// The sockets this worker serves, one per person it knows: the socket a
/// connection arrives on names its caller.
#[derive(Default)]
pub struct Listeners(Mutex<HashMap<String, (PathBuf, Arc<AtomicBool>)>>);

impl Listeners {
    /// Serves everyone in the directory and no one else.
    pub fn sync(&self, peers: &Arc<Peers>, live: &Arc<Mutex<Admitted>>) -> Result<()> {
        let directory = peers.directory();
        let folder = directory.serving_folder();
        vendetta_protocol::private_state_directory(&directory.links)?;
        vendetta_protocol::private_state_directory(&folder)?;
        let mut serving = self.0.lock().unwrap();
        let wanted: HashSet<&str> = directory.people.iter().map(|p| p.name.as_str()).collect();
        serving.retain(|name, (path, stop)| {
            if wanted.contains(name.as_str()) {
                return true;
            }
            stop.store(true, Ordering::Release);
            let _ = UnixStream::connect(&*path);
            let _ = std::fs::remove_file(&*path);
            false
        });
        for person in &directory.people {
            if serving.contains_key(&person.name) {
                continue;
            }
            let path = directory.serving(&person.name);
            let listener = match bind(&path) {
                Ok(listener) => listener,
                Err(error) => {
                    eprintln!("Link socket for {} unavailable: {error:#}", person.name);
                    continue;
                }
            };
            let stop = Arc::new(AtomicBool::new(false));
            serving.insert(person.name.clone(), (path, stop.clone()));
            let (peers, live, name) = (peers.clone(), live.clone(), person.name.clone());
            thread::Builder::new()
                .name("peer-accept".into())
                .spawn(move || accept(&peers, &live, listener, &name, &stop))?;
        }
        Ok(())
    }
}

fn accept(
    peers: &Arc<Peers>,
    live: &Arc<Mutex<Admitted>>,
    listener: UnixListener,
    name: &str,
    stop: &AtomicBool,
) {
    for stream in listener.incoming() {
        if stop.load(Ordering::Acquire) {
            return;
        }
        let Ok(stream) = stream else { continue };
        // This account's workers only, and the caller's slots before
        // anything is read.
        let Ok((_, uid)) = vendetta_protocol::process::peer(&stream) else {
            continue;
        };
        if uid != super::identity::current_uid() || !live.lock().unwrap().admit(name) {
            continue;
        }
        let (serving, counted, caller) = (peers.clone(), live.clone(), name.to_owned());
        let spawned = thread::Builder::new()
            .name("peer-connection".into())
            .spawn(move || {
                if let Err(error) = connection(&serving, stream, &caller) {
                    eprintln!("Link from {caller} ended: {error:#}");
                }
                counted.lock().unwrap().leave(&caller);
            });
        if spawned.is_err() {
            live.lock().unwrap().leave(name);
        }
    }
}

pub fn listen(peers: Arc<Peers>) -> Result<()> {
    let live = Arc::new(Mutex::new(Admitted::default()));
    peers.listeners.sync(&peers, &live)?;
    *peers.admitted.lock().unwrap() = Some(live);
    Ok(())
}

/// Serves anyone new in the directory, and stops serving anyone gone.
pub fn resync(peers: &Arc<Peers>) {
    let live = peers.admitted.lock().unwrap().clone();
    if let Some(live) = live
        && let Err(error) = peers.listeners.sync(peers, &live)
    {
        eprintln!("Link sockets not updated: {error:#}");
    }
}

/// The most connections one person holds: a link's events and its pool of calls.
const PER_PERSON: usize = 16;

/// Connections served, by caller.
#[derive(Default)]
pub struct Admitted(HashMap<String, usize>);

impl Admitted {
    /// Takes a slot for a connection from `name`, within its own and the
    /// total limits.
    fn admit(&mut self, name: &str) -> bool {
        let total: usize = self.0.values().sum();
        let theirs = self.0.entry(name.to_owned()).or_default();
        if *theirs >= PER_PERSON || total >= MAX_CONNECTIONS {
            if *theirs == 0 {
                self.0.remove(name);
            }
            return false;
        }
        *theirs += 1;
        true
    }

    fn leave(&mut self, name: &str) {
        if let Some(count) = self.0.get_mut(name) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.0.remove(name);
            }
        }
    }
}

type Writer = Arc<Mutex<UnixStream>>;

fn respond(writer: &Writer, id: u64, result: Result<Value>) -> Result<()> {
    let frame = Frame::response(id, result, "Response exceeds the frame limit");
    vendetta_protocol::write_frame(&mut *writer.lock().unwrap(), &frame)
}

/// The person on the other end: whom the socket serves, when the hello
/// names the same person.
fn caller(directory: &Directory, socket: &str, label: &str) -> Option<Person> {
    (label.strip_prefix("peer:") == Some(socket))
        .then(|| directory.by_name(socket).cloned())
        .flatten()
}

fn connection(peers: &Arc<Peers>, stream: UnixStream, socket: &str) -> Result<()> {
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let writer: Writer = Arc::new(Mutex::new(stream.try_clone()?));
    // Watched while a long call runs: the caller leaving stops it.
    let watched = stream.try_clone()?;
    // Whoever connects says hello at once, or holds no connection.
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    let mut reader = BufReader::new(stream);
    let Some(Frame::Request { id, method, params }) =
        vendetta_protocol::read_frame_within(&mut reader, MAX_FRAME)?
    else {
        bail!("A link must start with a request");
    };
    // A known person's connection may then wait idle in their pool.
    reader.get_ref().set_read_timeout(None)?;
    ensure!(method == "hello", "hello must come first");
    let hello: Hello = serde_json::from_value(params)?;
    let Some(person) = caller(&peers.directory(), socket, &hello.plugin) else {
        // Not who this socket serves: nothing is said, not even why.
        bail!("{socket}'s socket was called as {:?}", hello.plugin);
    };
    if hello.protocol != PROTOCOL {
        return respond(&writer, id, Err(anyhow::anyhow!("Unsupported protocol")));
    }
    respond(
        &writer,
        id,
        Ok(serde_json::to_value(Welcome {
            protocol: PROTOCOL,
            tmux_socket: PathBuf::new(),
        })?),
    )?;
    let context = &peers.context;
    let control = Control::new(crate::hosts::host::open(Some(context.tmux_socket.clone()))?)
        .owner(crate::control::owner::Owner::Always)
        .without_peers()
        .prompts(context.prompts.clone())
        .sharing_scans(context.scans.clone());
    let mut session = Session {
        peers: peers.clone(),
        person,
        control,
        allowed: HashMap::new(),
        references: HashSet::new(),
        process_keys: Arc::new(Mutex::new(HashSet::new())),
        subscription: None,
        watched,
    };
    let result = (|| -> Result<()> {
        while let Some(frame) = vendetta_protocol::read_frame_within(&mut reader, MAX_FRAME)? {
            let Frame::Request { id, method, params } = frame else {
                bail!("Links may only send requests");
            };
            let result = if method == "subscribe" {
                session.subscribe(&writer, params)
            } else {
                session.call(&method, params)
            };
            if let Err(error) = &result
                && vendetta_protocol::uncertain(error)
            {
                bail!("{method} is uncertain: {error:#}");
            }
            respond(&writer, id, result)?;
        }
        Ok(())
    })();
    if let Some((stop, thread)) = session.subscription.take() {
        stop.store(true, Ordering::Release);
        let _ = writer.lock().unwrap().shutdown(std::net::Shutdown::Both);
        let _ = thread.join();
    }
    result
}

/// What a listing showed this connection: a shared agent or conversation.
#[derive(Clone)]
struct Shown {
    keys: Vec<String>,
    /// From `list_history`, else `list_agents`.
    history: bool,
}

struct Session {
    peers: Arc<Peers>,
    person: Person,
    control: Control,
    /// Every handle a listing gave this connection, with its keys.
    allowed: HashMap<String, Shown>,
    /// Final references this connection was given, which `read_final` takes.
    references: HashSet<String>,
    /// Process keys of the shared agents last listed, whose transcript
    /// events this connection hears.
    process_keys: Arc<Mutex<HashSet<String>>>,
    subscription: Option<(Arc<AtomicBool>, JoinHandle<()>)>,
    /// The connection itself, watched for the caller leaving.
    watched: UnixStream,
}

fn keys_of(entry: &Value) -> Vec<String> {
    ["conversation_key", "process_key"]
        .iter()
        .filter_map(|field| entry[*field].as_str())
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
        .collect()
}

fn as_refs(keys: &[String]) -> Vec<&str> {
    keys.iter().map(String::as_str).collect()
}

/// A listed entry as a peer may see it: only when shared with them, with
/// the share that lets them and nothing of who else sees it.
pub fn shared_entry(shares: &Shares, person: &str, entry: &Value) -> Option<Value> {
    let keys = keys_of(entry);
    let share = shares.covering(person, &as_refs(&keys))?;
    let mut entry = entry.clone();
    let map = entry.as_object_mut()?;
    map.remove("shares");
    map.remove("cwd");
    map.remove("transcript_path");
    if let Some(managers) = map.get_mut("managers").and_then(Value::as_array_mut) {
        managers.retain(|manager| {
            manager
                .as_str()
                .is_some_and(|manager| shares.covering(person, &[manager]).is_some())
        });
    }
    if let Some(machine) = map.get_mut("machine").and_then(Value::as_object_mut) {
        machine.insert("host_pane".into(), Value::Null);
    }
    // That a project file declares it shows; where the sharer keeps it does not.
    if let Some(declared) = map.get_mut("declared").and_then(Value::as_object_mut) {
        declared.insert("folder".into(), json!(""));
    }
    map.insert("share".into(), share_json(share));
    Some(entry)
}

/// The teams a peer may see: of each team whose manager is shared with them,
/// the members shared with them; of each member shared with them, its
/// shared managers. Team choices stay the sharer's.
pub fn shared_teams(shares: &Shares, person: &str, teams: &Value) -> Value {
    let shared = |key: &Value| {
        key.as_str()
            .is_some_and(|key| shares.covering(person, &[key]).is_some())
    };
    let shared_keys = |keys: &Value| -> Vec<Value> {
        keys.as_array()
            .into_iter()
            .flatten()
            .filter(|key| shared(key))
            .cloned()
            .collect()
    };
    let listed: Vec<Value> = teams["teams"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|team| shared(&team["manager"]))
        .map(|team| json!({"manager": team["manager"], "members": shared_keys(&team["members"])}))
        .collect();
    let managers: serde_json::Map<String, Value> = teams["managers"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(member, _)| shares.covering(person, &[member.as_str()]).is_some())
        .map(|(member, managers)| (member.clone(), json!(shared_keys(managers))))
        .filter(|(_, managers)| managers.as_array().is_some_and(|list| !list.is_empty()))
        .collect();
    json!({"teams": listed, "managers": managers})
}

fn share_json(share: &Share) -> Value {
    json!({"id": share.id})
}

/// A person's `via`: what of theirs sent a prompt, said by their worker,
/// shown and never trusted. Anything malformed is left out.
fn via(value: Option<Value>) -> Option<crate::agents::prompts::Via> {
    let via: crate::agents::prompts::Via = serde_json::from_value(value?).ok()?;
    let name_ok = via
        .name
        .as_ref()
        .is_none_or(|name| name.chars().count() <= 60 && !name.chars().any(char::is_control));
    name_ok.then_some(via)
}

impl Session {
    fn shares(&self) -> Arc<Shares> {
        super::shares::current()
    }

    fn directory(&self) -> Directory {
        self.peers.directory()
    }

    fn subscribe(&mut self, writer: &Writer, params: Value) -> Result<Value> {
        ensure!(self.subscription.is_none(), "Already subscribed");
        let subscribe: Subscribe = serde_json::from_value(params)?;
        ensure!(
            subscribe.topics.iter().all(|topic| TOPICS.contains(topic)),
            "peer_unsupported: a link subscribes to agents, history, teams, transcripts, prompts, shares, people, and providers only"
        );
        let (events, overflowed) = (self.peers.context.subscribe)(subscribe.topics);
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (writer, stop, keys) = (writer.clone(), stop.clone(), self.process_keys.clone());
            let person = self.person.name.clone();
            thread::Builder::new()
                .name("peer-events".into())
                .spawn(move || write_events(&events, &overflowed, &writer, &stop, &keys, &person))?
        };
        self.subscription = Some((stop, thread));
        Ok(json!({}))
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        match method {
            "peer_hello" => {
                let me = self.directory().me;
                Ok(json!({"name": me.name, "display_name": me.display_name,
                    "admin": me.admin, "version": env!("CARGO_PKG_VERSION"),
                    "build": crate::people::sharing::build()}))
            }
            "list_agents" => self.listing("list_agents", "agents", params, false),
            "list_history" => self.listing("list_history", "entries", params, true),
            "overview" => self.overview(),
            "teams" => self.teams(),
            "prompts" => Ok(self.prompts()),
            "shares_with_me" => Ok(self.shares_with_me()),
            "leave_share" => self.leave(params),
            "read_final" => self.read_final(params),
            "create_agent" => self.create(params),
            "directory" => self.take_directory(params),
            "projects" => self.projects(),
            // The admin sees which of this person's own providers are connected,
            // and as whom; never a flow, an offer, or a credential.
            "provider_summaries" => {
                ensure!(
                    self.person.admin,
                    "admin_only: only the admin sees a person's providers"
                );
                Ok(json!({"providers": crate::people::connections::summaries()}))
            }
            "proxy_target" => self.proxy_target(params),
            // What the admin gives this person, for their own People screen.
            "sharing_for" => {
                ensure!(
                    self.directory().me.admin && !self.person.admin,
                    "admin_only: only the admin says what it gives a person"
                );
                crate::people::sharing::overview::sharing_for(&self.person.name)
            }
            // Notes between the people of a shared chat, written as the
            // person this socket names.
            "chat_people" | "person_notes" | "add_person_note" => {
                let key = params["conversation_key"]
                    .as_str()
                    .context("Missing conversation_key")?;
                ensure!(
                    self.shares().covering(&self.person.name, &[key]).is_some(),
                    "share_none: this is not shared with you, or no longer"
                );
                match method {
                    "chat_people" => super::notes::people(key),
                    "person_notes" => super::notes::list(key),
                    _ => super::notes::add(key, &self.person.name, &params),
                }
            }
            // The admin's shared skills and servers: this person's sessions
            // reload for them once idle, and which names are their own.
            "reload_sessions" => {
                ensure!(
                    self.person.admin,
                    "admin_only: only the admin reloads a person's sessions for what they share"
                );
                // The admin's name as the directory has it now: the link's
                // record is from when it connected, before the admin's
                // directory may have named them.
                let from = self
                    .directory()
                    .people
                    .into_iter()
                    .find(|person| person.admin && person.name == self.person.name)
                    .map_or_else(
                        || self.person.display_name.clone(),
                        |person| person.display_name,
                    );
                crate::claude_proxy::shared_reload::request(Some(&from))
            }
            "shared_status" => {
                ensure!(
                    self.person.admin,
                    "admin_only: only the admin asks what is shared with a person"
                );
                let mut status = crate::claude_proxy::shared_reload::status();
                status["clashes"] = crate::claude_proxy::shared_reload::clashes(&params["names"]);
                status["machines"] =
                    crate::claude_proxy::shared_reload::machine_clashes(&params["names"]);
                Ok(status)
            }
            "admin_services" | "admin_service_call" => {
                ensure!(
                    self.directory().me.admin,
                    "admin_only: only the admin shares its services"
                );
                let (person, watched) = (&self.person, &self.watched);
                crate::control::server::while_connected(watched, &AtomicBool::new(false), |stop| {
                    crate::people::shared_services::serve(person, method, params, stop)
                })
                .expect("a method for people's services")
            }
            // The admin's call of a service that takes it, run here on its behalf.
            crate::people::remote_services::METHOD => {
                ensure!(
                    self.person.admin && !self.directory().me.admin,
                    "admin_only: only the admin calls a person's services"
                );
                crate::control::server::while_connected(
                    &self.watched,
                    &AtomicBool::new(false),
                    |stop| {
                        crate::people::remote_services::serve(
                            vendetta_protocol::Remote::Admin,
                            params,
                            stop,
                        )
                    },
                )
            }
            // A person's agents on vaults the admin shares with them.
            method if crate::people::secrets::METHODS.contains(&method) => {
                ensure!(
                    self.directory().me.admin,
                    "admin_only: only the admin shares its vaults"
                );
                let (person, watched) = (&self.person, &self.watched);
                crate::control::server::while_connected(watched, &AtomicBool::new(false), |stop| {
                    crate::people::secrets::admin::serve(person, method, params, stop)
                })
                .expect("a method for people's secrets")
            }
            "pair" => {
                ensure!(
                    self.person.admin,
                    "admin_only: only the admin pairs another person's devices"
                );
                crate::people::admin::pair_here()
            }
            "jobs"
            | "container_projects"
            | "container_project_create"
            | "container_project_remove_plan"
            | "container_project_remove"
            | "machine_start"
            | "machine_stop"
            | "machine_recreate"
            | "machine_fetch"
            | "machine_update" => self.admin_call(method, params),
            _ if allowed(method) => self.by_id(method, params),
            _ => bail!("peer_unsupported: {method} is not offered across a share"),
        }
    }

    fn listing(&mut self, method: &str, list: &str, params: Value, history: bool) -> Result<Value> {
        let params = if history {
            json!({"limit": params["limit"].as_u64().unwrap_or(2000).min(2000)})
        } else {
            json!({})
        };
        let listed = self.control.read(|control| control.call(method, params))?;
        let shares = self.shares();
        let mut entries = Vec::new();
        let mut process_keys = HashSet::new();
        // A listing names its kind's handles afresh: one it no longer shows
        // is no longer this connection's.
        self.allowed.retain(|_, shown| shown.history != history);
        for entry in listed[list].as_array().into_iter().flatten() {
            let Some(entry) = shared_entry(&shares, &self.person.name, entry) else {
                continue;
            };
            if let Some(id) = entry["id"].as_str() {
                self.allowed.insert(
                    id.to_owned(),
                    Shown {
                        keys: keys_of(&entry),
                        history,
                    },
                );
            }
            if !history && let Some(key) = entry["process_key"].as_str() {
                process_keys.insert(key.to_owned());
            }
            entries.push(entry);
        }
        if !history {
            *self.process_keys.lock().unwrap() = process_keys;
        }
        // A bounded number of handles: listing again names them afresh.
        if self.allowed.len() > 16384 {
            self.allowed.clear();
        }
        Ok(json!({ list: entries }))
    }

    fn overview(&mut self) -> Result<Value> {
        let overview = self
            .control
            .read(|control| control.call("overview", json!({})))?;
        let shares = self.shares();
        let person = &self.person.name;
        let mut result = json!({"as_of_ms": overview["as_of_ms"]});
        for list in ["attention", "running", "ready", "ended"] {
            let entries: Vec<Value> = overview[list]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|entry| shared_entry(&shares, person, entry))
                .collect();
            result[list] = json!(entries);
        }
        Ok(result)
    }

    fn teams(&mut self) -> Result<Value> {
        let teams = self
            .control
            .read(|control| control.call("teams", json!({})))?;
        Ok(shared_teams(&self.shares(), &self.person.name, &teams))
    }

    fn prompts(&self) -> Value {
        let shares = self.shares();
        let mut listed: Vec<Value> = self
            .peers
            .context
            .prompts
            .lock()
            .unwrap()
            .list()
            .into_iter()
            .filter_map(|prompt| serde_json::to_value(prompt).ok())
            .collect();
        listed.extend(crate::people::machines::route::machine_prompts());
        let prompts: Vec<Value> = listed
            .into_iter()
            .filter(|prompt| {
                prompt["conversation_key"]
                    .as_str()
                    .is_some_and(|key| shares.covering(&self.person.name, &[key]).is_some())
            })
            .map(|mut prompt| {
                if let Some(origin) = prompt.get_mut("origin").and_then(Value::as_object_mut) {
                    origin.remove("conversation_key");
                }
                prompt
            })
            .collect();
        json!({ "prompts": prompts })
    }

    fn shares_with_me(&self) -> Value {
        let me = self.directory().me;
        let shares: Vec<Value> = self
            .shares()
            .shares
            .iter()
            .filter(|share| share.person == self.person.name)
            .map(|share| {
                json!({"id": share.id, "project": share.project,
                    "created_ms": share.created_ms})
            })
            .collect();
        json!({"by": me.display_name, "person": me.name, "shares": shares})
    }

    fn leave(&self, params: Value) -> Result<Value> {
        let id = params["id"].as_str().context("leave_share takes an id")?;
        let person = self.person.name.clone();
        let removed = super::shares::update(|shares| {
            Ok(shares.retain(|share| !(share.id == id && share.person == person)))
        })?;
        ensure!(removed, "share_none: no such share with you");
        (self.peers.context.publish)(&Event::Shares);
        (self.peers.context.publish)(&Event::Agents);
        (self.peers.context.publish)(&Event::History);
        Ok(json!({"left": id}))
    }

    /// The current share for what a handle names: revoked when none is.
    fn current(&self, shown: &Shown) -> Result<Share> {
        self.shares()
            .covering(&self.person.name, &as_refs(&shown.keys))
            .cloned()
            .context("share_revoked: this is no longer shared with you")
    }

    /// What a handle names now: a live agent's process may have moved to
    /// another conversation since it was listed, which its share need not
    /// cover. A handle no current listing shows is dropped.
    fn now(&mut self, id: &str, shown: &Shown) -> Result<Shown> {
        let (method, list, params) = if shown.history {
            ("list_history", "entries", json!({"limit": 2000}))
        } else {
            ("list_agents", "agents", json!({}))
        };
        let listed = self.control.read(|control| control.call(method, params))?;
        let current = listed[list]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["id"].as_str() == Some(id));
        match current {
            Some(entry) => Ok(Shown {
                keys: keys_of(entry),
                history: shown.history,
            }),
            None => {
                self.allowed.remove(id);
                bail!("share_none: that is no longer listed; list again")
            }
        }
    }

    fn by_id(&mut self, method: &str, mut params: Value) -> Result<Value> {
        let shown = match params["id"].as_str() {
            Some(id) => {
                let shown = self
                    .allowed
                    .get(id)
                    .cloned()
                    .context("share_none: list first; this handle is not one you were given")?;
                self.now(id, &shown)?
            }
            // agent_info and agent_commands may name a conversation.
            None => {
                let key = params["conversation_key"]
                    .as_str()
                    .filter(|_| matches!(method, "agent_info" | "agent_commands"))
                    .context("share_none: name a shared agent by its handle")?;
                Shown {
                    keys: vec![key.to_owned()],
                    history: true,
                }
            }
        };
        self.current(&shown)?;
        let via = via(params.as_object_mut().and_then(|map| map.remove("via")));
        if method == "wait_for_agent" {
            let seconds = params["timeout_seconds"].as_u64().unwrap_or(10);
            params["timeout_seconds"] = json!(seconds.min(WAIT_SECONDS));
        }
        let machine = shown
            .keys
            .iter()
            .find_map(|key| {
                vendetta_protocol::machine_identity(key).map(|(name, _)| name.to_owned())
            })
            .context("share_none: not a machine's")?;
        let _slot = SLOTS.take(&machine, &self.person.name).context(
            "machine_busy: you have as many calls into this machine as one person may at once; try again",
        )?;
        // A project file's agent is started and resumed by its sharer's file
        // and the sharer alone.
        ensure!(
            method != "resume_agent"
                || !shown
                    .keys
                    .iter()
                    .any(|key| crate::projects::file::is_declared(key, "")),
            "sharer_only: its project's vendetta.toml runs it; only the person who shares it starts it"
        );
        if matches!(method, "send_message" | "send_image") {
            let text = params["text"].as_str().unwrap_or_default();
            ensure!(
                !crate::control::methods::quits(text),
                "sharer_only: only the person who shares it stops an agent"
            );
            ensure!(
                prompt_allowed(text),
                "sharer_only: across a share, only /compact, /context, /cost, and /usage are sent; other slash commands are the sharer's"
            );
            let origin = crate::agents::prompts::Origin {
                kind: crate::agents::prompts::OriginKind::Person,
                conversation_key: None,
                name: Some(self.person.display_name.clone()),
                via,
            };
            self.control.speak_for(Some(origin));
        }
        let result = self.control.call(method, params);
        self.control.speak_for(None);
        let result = result?;
        if method == "read_agent_messages" {
            self.remember_references(&result);
        }
        Ok(result)
    }

    fn remember_references(&mut self, result: &Value) {
        for message in result["messages"].as_array().into_iter().flatten() {
            if let Some(reference) = message.get("final_reference").filter(|r| !r.is_null()) {
                if self.references.len() >= 4096 {
                    self.references.clear();
                }
                self.references.insert(reference.to_string());
            }
        }
    }

    fn read_final(&mut self, params: Value) -> Result<Value> {
        let reference = params
            .get("reference")
            .context("read_final takes a reference")?;
        ensure!(
            self.references.contains(&reference.to_string()),
            "share_none: a reply you were not shown"
        );
        self.control.call("read_final", params)
    }

    fn create(&mut self, params: Value) -> Result<Value> {
        let project = params["project"]
            .as_str()
            .context("create_agent across a share names its project")?;
        let shares = self.shares();
        ensure!(
            shares
                .shares
                .iter()
                .any(|share| share.person == self.person.name && share.project == project),
            "share_none: {project} is not shared with you"
        );
        let mut args = json!({"project": project, "cwd": ""});
        for field in ["provider", "name", "model", "effort"] {
            if let Some(value) = params.get(field).filter(|value| value.is_string()) {
                args[field] = value.clone();
            }
        }
        let mut receipt = self.control.call("create_agent", args)?;
        if let Some(map) = receipt.as_object_mut() {
            for field in [
                "target",
                "server_key",
                "pane",
                "window",
                "tmux_session_id",
                "cwd",
            ] {
                map.remove(field);
            }
        }
        (self.peers.context.publish)(&Event::Agents);
        Ok(receipt)
    }

    fn take_directory(&self, params: Value) -> Result<Value> {
        let directory = self.directory();
        ensure!(
            self.person.admin && !directory.me.admin,
            "peer_unsupported: only the admin sends people"
        );
        let people: Vec<Person> = serde_json::from_value(params["people"].clone())?;
        ensure!(people.len() <= 256, "Too many people");
        self.peers.take_directory(people);
        Ok(json!({}))
    }

    /// An instance's machine needs its proxy folders before its container
    /// exists: the admin adds its targets, the Claude proxy's and the git
    /// proxy's, each served only to what that person takes.
    fn proxy_target(&mut self, params: Value) -> Result<Value> {
        ensure!(
            self.directory().me.admin && !self.person.admin,
            "admin_only: only the admin's proxies serve an instance's machines"
        );
        let machine = params["machine"].as_str().unwrap_or_default();
        let changed = crate::proxies::request_instance_machine(&self.person.name, machine)?;
        if changed {
            (self.peers.context.publish)(&Event::ProxyTargets);
        }
        // Without the admin's git proxy serving, no git folder comes: the machine needs not wait for one.
        let git_served = self
            .control
            .call("git_login", json!({}))
            .is_ok_and(|status| crate::git_proxy::serving(&status));
        // Whether this machine's container takes the admin's Claude login,
        // as the resolver says now: asked at each create and recreate.
        let claude_login = crate::people::sharing::gets(
            &crate::people::sharing::To::Project {
                owner: Some(self.person.name.clone()),
                name: machine.to_owned(),
            },
            &crate::people::sharing::What::Claude,
        );
        crate::people::sharing::overview::record_claude(&self.person.name, machine, claude_login);
        Ok(json!({
            "claude": crate::claude_proxy::person_machine_dir(&self.person.name, machine),
            "git": crate::git_proxy::person_machine_dir(&self.person.name, machine),
            "git_served": git_served,
            "claude_login": claude_login,
        }))
    }

    /// The admin's container project and machine calls, carried out here as
    /// this person: names, URLs, and choices only, an existing folder in
    /// this home.
    fn admin_call(&mut self, method: &str, mut params: Value) -> Result<Value> {
        ensure!(
            self.person.admin,
            "admin_only: only the admin manages another person's container projects"
        );
        if let Some(map) = params.as_object_mut() {
            map.remove("person");
            if method == "container_project_create" {
                map.insert("remote".into(), json!(true));
            }
            // The admin manages the machine kept for a Master that is off.
            if method == "container_projects" {
                map.insert("with_kept".into(), json!(true));
            }
        }
        self.control.call(method, params)
    }

    /// The admin's view of this person's projects: names and machine states,
    /// never their chats.
    fn projects(&mut self) -> Result<Value> {
        ensure!(
            self.person.admin,
            "admin_only: only the admin lists another person's projects"
        );
        let sessions = self
            .control
            .call("list_tmux_sessions", json!({}))
            .unwrap_or_default();
        let machines = self
            .control
            .call("list_machines", json!({}))
            .unwrap_or_default();
        let mut projects: Vec<Value> = Vec::new();
        let mut seen = HashSet::new();
        for machine in machines["machines"].as_array().into_iter().flatten() {
            if let Some(name) = machine["name"].as_str()
                && seen.insert(name.to_owned())
            {
                let mut project = json!({"name": name,
                    "machine": {"name": name, "state": machine["state"]}});
                // On an image an earlier install built: it needs a recreate.
                if machine["image_current"] == false
                    && matches!(machine["state"].as_str(), Some("running" | "stopped"))
                {
                    project["old_image"] = json!(true);
                }
                projects.push(project);
            }
        }
        for session in sessions["sessions"].as_array().into_iter().flatten() {
            if let Some(name) = session["tmux_session_name"].as_str()
                && seen.insert(name.to_owned())
            {
                projects.push(json!({"name": name}));
            }
        }
        Ok(json!({ "projects": projects }))
    }
}

fn write_events(
    events: &Receiver<Event>,
    overflowed: &AtomicBool,
    writer: &Writer,
    stop: &AtomicBool,
    process_keys: &Mutex<HashSet<String>>,
    person: &str,
) {
    let mut seq = 0;
    while let Ok(mut event) = events.recv() {
        if stop.load(Ordering::Acquire) {
            break;
        }
        if overflowed.swap(false, Ordering::AcqRel) {
            while events.try_recv().is_ok() {}
            event = Event::Resync;
        }
        if let Event::Transcript { process_key } = &event
            && !process_keys.lock().unwrap().contains(process_key)
        {
            continue;
        }
        // Notes are heard only by the people of their chat.
        if let Event::PersonNotes { conversation_key } = &event
            && super::shares::current()
                .covering(person, &[conversation_key])
                .is_none()
        {
            continue;
        }
        seq += 1;
        let frame = Frame::Event { seq, event };
        if vendetta_protocol::write_frame(&mut *writer.lock().unwrap(), &frame).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::people::peers::shares::Share;

    fn conversation(machine: &str, session: &str) -> String {
        let inner = vendetta_protocol::serialized_key("conversation", &["claude", session]);
        vendetta_protocol::machine_key(machine, &inner).unwrap()
    }

    #[test]
    fn a_listener_that_never_accepts_holds_no_connect() {
        let folder = std::env::temp_dir().join(format!("vendetta-peer-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("bob.sock");
        let _listener = bind(&path).unwrap();
        assert!(bind(&path).is_err(), "a live socket is never taken over");
        let mut held = Vec::new();
        let started = std::time::Instant::now();
        // Its queue fills; the next connect gives up instead of waiting.
        let refused = loop {
            match connect_within(&path, std::time::Duration::from_millis(200)) {
                Ok(stream) => held.push(stream),
                Err(error) => break error,
            }
            assert!(held.len() < 100_000, "the queue never filled");
        };
        assert!(started.elapsed() < std::time::Duration::from_secs(30));
        assert!(!held.is_empty(), "{refused:#}");
        assert!(connect_within(&folder.join("nobody.sock"), IO_TIMEOUT).is_err());
        drop(held);
        let _ = std::fs::remove_dir_all(&folder);
    }

    fn person(name: &str) -> Person {
        Person {
            name: name.into(),
            display_name: name.into(),
            admin: false,
            socket: PathBuf::new(),
        }
    }

    #[test]
    fn each_caller_holds_a_few_slots() {
        let mut admitted = Admitted::default();
        for _ in 0..PER_PERSON {
            assert!(admitted.admit("ana"));
        }
        assert!(!admitted.admit("ana"), "ana past her slots");
        assert!(admitted.admit("bob"), "bob is not held up by ana");
        admitted.leave("ana");
        assert!(admitted.admit("ana"));
    }

    #[test]
    fn a_person_holds_a_few_of_a_machines_channels() {
        let slots = Slots::default();
        let ana: Vec<_> = (0..PERSON_CALLS)
            .map(|_| slots.take("groceries", "ana").unwrap())
            .collect();
        assert!(slots.take("groceries", "ana").is_none());
        // Another machine is apart; everyone together keeps the owner's share.
        assert!(slots.take("site", "ana").is_some());
        let bob: Vec<_> = (0..PEOPLE_CALLS - PERSON_CALLS)
            .map(|_| slots.take("groceries", "bob").unwrap())
            .collect();
        assert!(slots.take("groceries", "carol").is_none());
        drop(ana);
        assert!(slots.take("groceries", "carol").is_some());
        drop(bob);
        assert!(slots.0.lock().unwrap().is_empty());
    }

    #[test]
    fn only_a_few_slash_commands_cross_a_share() {
        for text in [
            "Buy milk",
            "  a /clear inside",
            "/compact keep the list",
            "/COST",
        ] {
            assert!(prompt_allowed(text), "{text}");
        }
        for text in [
            "/clear",
            " /new",
            "/resume abc",
            "/model opus",
            "/groceries-skill x",
            "/",
        ] {
            assert!(!prompt_allowed(text), "{text}");
        }
    }

    #[test]
    fn what_a_share_allows() {
        for method in BY_ID {
            assert!(allowed(method), "{method}");
        }
        for method in [
            "close_agent",
            "close_idle_agent",
            "delete_history",
            "plan_history_deletion",
            "delete_agent",
            "rename_agent",
            "keep_agents",
            "mute_agents",
            "assign_agents",
            "release_agents",
            "set_managers",
            "team",
            "set_team_choice",
            "set_agent_choice",
            "answer_agent_approval",
            "read_agent_approval",
            "answer_agent_dialog",
            "read_agent_dialog",
            "create_schedule",
            "trust_project",
            "focus_machine_agent",
            "delete_selection",
            "read_agent",
            "bind_session_profile",
        ] {
            assert!(!allowed(method), "{method}");
        }
    }

    #[test]
    fn a_peer_sees_only_what_is_shared_and_not_with_whom() {
        let a = conversation("groceries", "a");
        let host = vendetta_protocol::serialized_key("conversation", &["claude", "m"]);
        let mut shares = Shares::default();
        shares
            .add(Share {
                id: "s1".into(),
                project: "groceries".into(),
                person: "ana".into(),
                created_ms: 1,
            })
            .unwrap();
        let entry = json!({"id": "x", "conversation_key": a, "process_key": "",
            "managers": [host], "cwd": "/secret", "shares": [{"person": "bob"}],
            "machine": {"name": "groceries", "host_pane": "%4"},
            "declared": {"folder": "/secret/clone", "id": "lead", "paused": true}});
        let seen = shared_entry(&shares, "ana", &entry).unwrap();
        assert_eq!(seen["share"], json!({"id": "s1"}));
        assert_eq!(
            seen["declared"],
            json!({"folder": "", "id": "lead", "paused": true}),
            "declared shows, not where the sharer keeps it"
        );
        assert!(seen.get("shares").is_none());
        assert!(seen.get("cwd").is_none());
        assert_eq!(seen["managers"], json!([]), "its manager is not shared");
        assert!(seen["machine"]["host_pane"].is_null());
        assert!(shared_entry(&shares, "bob", &entry).is_none());
        let other = json!({"id": "y", "conversation_key": conversation("site", "b")});
        assert!(shared_entry(&shares, "ana", &other).is_none());
    }

    #[test]
    fn a_peer_sees_only_the_teams_of_what_is_shared() {
        let (lead, member) = (
            conversation("groceries", "a"),
            conversation("groceries", "b"),
        );
        let other = conversation("site", "c");
        let host = vendetta_protocol::serialized_key("conversation", &["claude", "m"]);
        let mut shares = Shares::default();
        shares
            .add(Share {
                id: "s1".into(),
                project: "groceries".into(),
                person: "ana".into(),
                created_ms: 1,
            })
            .unwrap();
        let teams = json!({
            "teams": [
                {"manager": lead, "members": [member, other], "choices": {"claude": {}}},
                {"manager": other, "members": [lead]},
                {"manager": host, "members": [lead]},
            ],
            "managers": {member.clone(): [lead, host], lead.clone(): [other, host],
                other.clone(): [lead]},
        });
        assert_eq!(
            shared_teams(&shares, "ana", &teams),
            json!({"teams": [{"manager": lead, "members": [member]}],
                "managers": {member: [lead]}})
        );
        assert_eq!(
            shared_teams(&shares, "bob", &teams),
            json!({"teams": [], "managers": {}})
        );
    }

    #[test]
    fn via_is_bounded_plain_text() {
        assert!(via(Some(json!({"kind": "agent", "name": "Shopper"}))).is_some());
        assert!(via(Some(json!({"kind": "agent", "name": "a\nb"}))).is_none());
        assert!(via(Some(json!({"kind": "owner"}))).is_none());
        assert!(via(Some(json!({"kind": "app", "extra": 1}))).is_none());
    }

    #[test]
    fn the_socket_names_the_caller() {
        let directory = Directory {
            me: Person {
                admin: true,
                ..person("georgi")
            },
            people: vec![person("ana"), person("bob")],
            links: PathBuf::from("/run/links"),
        };
        assert_eq!(caller(&directory, "ana", "peer:ana"), Some(person("ana")));
        assert_eq!(caller(&directory, "ana", "peer:bob"), None, "not by label");
        assert_eq!(caller(&directory, "eve", "peer:eve"), None);
        assert_eq!(
            directory.serving("ana"),
            PathBuf::from("/run/links/georgi/ana.sock")
        );
    }
}
