//! The far end of other people's links: this worker's abstract socket, which
//! answers only what this person shares with the caller, as the caller's uid
//! names them, within the share's role. Each call reads the shares afresh, so
//! one ended or lowered takes effect on the next call.
//!
//! A peer's calls run on a control of their own with the owner's rights, so
//! nothing here may pass a call on that the role table does not list, nor
//! name anything the caller was not shown.

use super::{
    Peers,
    identity::{Directory, Person},
    shares::{Share, Shares},
};
use crate::mcp_control::Control;
use anyhow::{Context, Result, bail, ensure};
use muxscope_protocol::{
    Event, Frame, Hello, PROTOCOL, ShareKind, ShareRole, Subscribe, Topic, Welcome,
};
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

/// What a peer may subscribe to.
const TOPICS: [Topic; 6] = [
    Topic::Agents,
    Topic::History,
    Topic::Transcripts,
    Topic::Prompts,
    Topic::Shares,
    Topic::People,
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

/// Reads a role allows, on a shared agent or conversation.
const VIEWER_BY_ID: [&str; 10] = [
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
];

/// What a collaborator may also do.
const COLLABORATOR_BY_ID: [&str; 7] = [
    "send_message",
    "send_image",
    "answer_agent_question",
    "interrupt_agent",
    "agent_commands",
    "read_agent_file_image",
    "resume_agent",
];

/// The slash commands a collaborator may send: ones that change nothing of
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

/// Whether `role` may call `method` on a shared agent; `None` for a method
/// no peer may call on one.
pub fn allowed(method: &str, role: ShareRole) -> Option<bool> {
    if VIEWER_BY_ID.contains(&method) {
        Some(true)
    } else if COLLABORATOR_BY_ID.contains(&method) {
        Some(role == ShareRole::Collaborator)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn bind(name: &str) -> Result<UnixListener> {
    use std::os::linux::net::SocketAddrExt;
    let address = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes())?;
    UnixListener::bind_addr(&address)
        .with_context(|| format!("Another process holds the instance link socket @{name}"))
}

#[cfg(not(target_os = "linux"))]
fn bind(_name: &str) -> Result<UnixListener> {
    bail!("Instance links need Linux")
}

#[cfg(target_os = "linux")]
pub fn connect(name: &str) -> Result<UnixStream> {
    connect_within(name, IO_TIMEOUT)
}

#[cfg(target_os = "linux")]
fn connect_within(name: &str, wait: std::time::Duration) -> Result<UnixStream> {
    use std::os::fd::{FromRawFd, OwnedFd};
    let bytes = name.as_bytes();
    // SAFETY: a zeroed sockaddr_un is a valid empty address.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    ensure!(bytes.len() < address.sun_path.len(), "Socket name too long");
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    // The leading NUL makes the name abstract.
    for (slot, byte) in address.sun_path[1..].iter_mut().zip(bytes) {
        *slot = *byte as libc::c_char;
    }
    let length = std::mem::size_of::<libc::sa_family_t>() + 1 + bytes.len();
    // SAFETY: socket has no preconditions; the descriptor is owned at once.
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    ensure!(fd >= 0, std::io::Error::last_os_error());
    // SAFETY: fd is a new descriptor nothing else owns.
    let socket = unsafe { OwnedFd::from_raw_fd(fd) };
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
    Ok(UnixStream::from(socket))
}

#[cfg(not(target_os = "linux"))]
pub fn connect(_name: &str) -> Result<UnixStream> {
    bail!("Instance links need Linux")
}

pub fn listen(peers: Arc<Peers>) -> Result<()> {
    let listener = bind(&peers.directory().me.socket)?;
    let live = Arc::new(Mutex::new(Admitted::default()));
    thread::Builder::new()
        .name("peer-accept".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                // Whose it is, before anything is read: nobody this worker
                // knows holds no slot, and nobody holds another's.
                let Ok((_, uid)) = muxscope_protocol::process::peer(&stream) else {
                    continue;
                };
                if !live.lock().unwrap().admit(&peers.directory(), uid) {
                    continue;
                }
                let (serving, counted) = (peers.clone(), live.clone());
                let spawned =
                    thread::Builder::new()
                        .name("peer-connection".into())
                        .spawn(move || {
                            if let Err(error) = connection(&serving, stream) {
                                eprintln!("Instance link ended: {error:#}");
                            }
                            counted.lock().unwrap().leave(uid);
                        });
                if spawned.is_err() {
                    live.lock().unwrap().leave(uid);
                }
            }
        })?;
    Ok(())
}

/// The most connections one uid holds: a link's events and its pool of calls.
const PER_UID: usize = 16;

/// Connections served, by uid.
#[derive(Default)]
struct Admitted(HashMap<u32, usize>);

impl Admitted {
    /// Takes a slot for a connection from `uid`: a person in the directory
    /// (under the test seam, this user, whose people all run as it), within
    /// its own and the total limits.
    fn admit(&mut self, directory: &Directory, uid: u32) -> bool {
        let known = if directory.claimed {
            uid == super::identity::current_uid()
        } else {
            directory.by_uid(uid).is_some()
        };
        let limit = if directory.claimed {
            MAX_CONNECTIONS
        } else {
            PER_UID
        };
        let total: usize = self.0.values().sum();
        let theirs = self.0.entry(uid).or_default();
        if !known || *theirs >= limit || total >= MAX_CONNECTIONS {
            if *theirs == 0 {
                self.0.remove(&uid);
            }
            return false;
        }
        *theirs += 1;
        true
    }

    fn leave(&mut self, uid: u32) {
        if let Some(count) = self.0.get_mut(&uid) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.0.remove(&uid);
            }
        }
    }
}

type Writer = Arc<Mutex<UnixStream>>;

fn respond(writer: &Writer, id: u64, result: Result<Value>) -> Result<()> {
    let mut frame = match result {
        Ok(result) => Frame::Response {
            id,
            result: Some(result),
            error: None,
        },
        Err(error) => Frame::Response {
            id,
            result: None,
            error: Some(format!("{error:#}")),
        },
    };
    if serde_json::to_vec(&frame).map_or(true, |line| line.len() >= muxscope_protocol::MAX_FRAME) {
        frame = Frame::Response {
            id,
            result: None,
            error: Some("Response exceeds the frame limit".into()),
        };
    }
    muxscope_protocol::write_frame(&mut *writer.lock().unwrap(), &frame)
}

/// The person on the other end: by the kernel's uid; under the test seam,
/// by the name the hello's label gives, from this same user only.
fn caller(directory: &Directory, uid: u32, label: &str) -> Option<Person> {
    if directory.claimed {
        let name = label.strip_prefix("peer:")?;
        (uid == super::identity::current_uid())
            .then(|| directory.by_name(name).cloned())
            .flatten()
    } else {
        directory.by_uid(uid).cloned()
    }
}

fn connection(peers: &Arc<Peers>, stream: UnixStream) -> Result<()> {
    let (_, uid) = muxscope_protocol::process::peer(&stream)?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let writer: Writer = Arc::new(Mutex::new(stream.try_clone()?));
    // Whoever connects says hello at once, or holds no connection.
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    let mut reader = BufReader::new(stream);
    let Some(Frame::Request { id, method, params }) =
        muxscope_protocol::read_frame_within(&mut reader, MAX_FRAME)?
    else {
        bail!("A link must start with a request");
    };
    // A known person's connection may then wait idle in their pool.
    reader.get_ref().set_read_timeout(None)?;
    ensure!(method == "hello", "hello must come first");
    let hello: Hello = serde_json::from_value(params)?;
    let Some(person) = caller(&peers.directory(), uid, &hello.plugin) else {
        // Nobody this worker knows: nothing is said, not even why.
        bail!("uid {uid} is nobody this worker knows");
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
    let control = Control::new(crate::host::open(Some(context.tmux_socket.clone()))?)
        .owner(|| true)
        .without_peers()
        .prompts(context.prompts.clone())
        .sharing_scans(context.scans.clone());
    let mut session = Session {
        peers: peers.clone(),
        person,
        control,
        allowed: HashMap::new(),
        references: HashSet::new(),
        pages: HashSet::new(),
        process_keys: Arc::new(Mutex::new(HashSet::new())),
        subscription: None,
    };
    let result = (|| -> Result<()> {
        while let Some(frame) = muxscope_protocol::read_frame_within(&mut reader, MAX_FRAME)? {
            let Frame::Request { id, method, params } = frame else {
                bail!("Links may only send requests");
            };
            let result = if method == "subscribe" {
                session.subscribe(&writer, params)
            } else {
                session.call(&method, params)
            };
            if let Err(error) = &result
                && muxscope_protocol::uncertain(error)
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
    /// Pages the text this connection was shown links, which
    /// `read_agent_page` takes: a machine's pages are all its chats'.
    pages: HashSet<String>,
    /// Process keys of the shared agents last listed, whose transcript
    /// events this connection hears.
    process_keys: Arc<Mutex<HashSet<String>>>,
    subscription: Option<(Arc<AtomicBool>, JoinHandle<()>)>,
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
    if let Some(manager) = map.get("managed_by").and_then(Value::as_str)
        && shares.covering(person, &[manager]).is_none()
    {
        map.insert("managed_by".into(), Value::Null);
    }
    if let Some(machine) = map.get_mut("machine").and_then(Value::as_object_mut) {
        machine.insert("host_pane".into(), Value::Null);
    }
    map.insert("share".into(), share_json(share));
    Some(entry)
}

fn share_json(share: &Share) -> Value {
    json!({"id": share.id, "role": share.role, "kind": share.kind})
}

/// A person's `via`: what of theirs sent a prompt, said by their worker,
/// shown and never trusted. Anything malformed is left out.
fn via(value: Option<Value>) -> Option<crate::prompts::Via> {
    let via: crate::prompts::Via = serde_json::from_value(value?).ok()?;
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
            "peer_unsupported: a link subscribes to agents, history, transcripts, prompts, shares, and people only"
        );
        let (events, overflowed) = (self.peers.context.subscribe)(subscribe.topics);
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (writer, stop, keys) = (writer.clone(), stop.clone(), self.process_keys.clone());
            thread::Builder::new()
                .name("peer-events".into())
                .spawn(move || write_events(&events, &overflowed, &writer, &stop, &keys))?
        };
        self.subscription = Some((stop, thread));
        Ok(json!({}))
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        match method {
            "peer_hello" => {
                let me = self.directory().me;
                Ok(json!({"name": me.name, "display_name": me.display_name,
                    "admin": me.admin, "version": env!("CARGO_PKG_VERSION")}))
            }
            "list_agents" => self.listing("list_agents", "agents", params, false),
            "list_history" => self.listing("list_history", "entries", params, true),
            "overview" => self.overview(),
            "prompts" => Ok(self.prompts()),
            "shares_with_me" => Ok(self.shares_with_me()),
            "leave_share" => self.leave(params),
            "read_final" => self.read_final(params),
            "create_agent" => self.create(params),
            "directory" => self.take_directory(params),
            "projects" => self.projects(),
            _ => match allowed(method, ShareRole::Viewer) {
                Some(_) => self.by_id(method, params),
                None => bail!("peer_unsupported: {method} is not offered across a share"),
            },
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
        listed.extend(crate::machines::route::machine_prompts());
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
                json!({"id": share.id, "kind": share.kind, "project": share.project,
                    "conversation_key": share.conversation_key, "role": share.role,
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
        let share = self.current(&shown)?;
        ensure!(
            allowed(method, share.role) == Some(true),
            "share_role: a viewer cannot {method}"
        );
        let via = via(params.as_object_mut().and_then(|map| map.remove("via")));
        if method == "read_agent_page" {
            ensure!(
                params["page"]
                    .as_str()
                    .is_some_and(|page| self.pages.contains(page)),
                "share_none: a page you were not shown"
            );
        }
        if method == "wait_for_agent" {
            let seconds = params["timeout_seconds"].as_u64().unwrap_or(10);
            params["timeout_seconds"] = json!(seconds.min(WAIT_SECONDS));
        }
        let machine = shown
            .keys
            .iter()
            .find_map(|key| {
                muxscope_protocol::machine_identity(key).map(|(name, _)| name.to_owned())
            })
            .context("share_none: not a machine's")?;
        let _slot = SLOTS.take(&machine, &self.person.name).context(
            "machine_busy: you have as many calls into this machine as one person may at once; try again",
        )?;
        if matches!(method, "send_message" | "send_image") {
            let text = params["text"].as_str().unwrap_or_default();
            ensure!(
                !crate::mcp_control::quits(text),
                "share_role: only its owner stops an agent"
            );
            ensure!(
                prompt_allowed(text),
                "share_role: across a share, only /compact, /context, /cost, and /usage are sent; other slash commands are its owner's"
            );
            let origin = crate::prompts::Origin {
                kind: crate::prompts::OriginKind::Person,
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
        if matches!(method, "read_agent_messages" | "read_agent_history") {
            self.remember_pages(&result);
        }
        Ok(result)
    }

    fn remember_pages(&mut self, result: &Value) {
        let mut texts = Vec::new();
        texts_of(result, &mut texts);
        for page in texts.into_iter().flat_map(pages_in) {
            if self.pages.len() >= 4096 {
                self.pages.clear();
            }
            self.pages.insert(page);
        }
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
        let result = self.control.call("read_final", params)?;
        self.remember_pages(&result);
        Ok(result)
    }

    fn create(&mut self, params: Value) -> Result<Value> {
        let project = params["project"]
            .as_str()
            .context("create_agent across a share names its project")?;
        let shares = self.shares();
        let share = shares
            .shares
            .iter()
            .filter(|share| {
                share.person == self.person.name
                    && share.project == project
                    && share.kind == ShareKind::Project
            })
            .max_by_key(|share| share.role)
            .context("share_none: no project share of that project with you")?;
        ensure!(
            share.role == ShareRole::Collaborator,
            "share_role: a viewer cannot start agents"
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
                projects.push(json!({"name": name,
                    "machine": {"name": name, "state": machine["state"]}}));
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

/// Every string under a `text` key, at any depth.
fn texts_of<'a>(value: &'a Value, texts: &mut Vec<&'a str>) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                match value {
                    Value::String(text) if key == "text" => texts.push(text),
                    _ => texts_of(value, texts),
                }
            }
        }
        Value::Array(list) => list.iter().for_each(|value| texts_of(value, texts)),
        _ => {}
    }
}

/// The pages a text links, as a machine's page links name them: a web
/// client's `?page=NAME`, or a `NAME.html` file. Anything it names counts:
/// it only lets a person read what they were shown a link to.
fn pages_in(text: &str) -> Vec<String> {
    let ends = |c: char| c.is_whitespace() || "<>()[]\"'`&#".contains(c);
    let mut pages = Vec::new();
    for (at, _) in text.match_indices("?page=") {
        let tail = &text[at + "?page=".len()..];
        let name = &tail[..tail.find(ends).unwrap_or(tail.len())];
        pages.extend(page_name(
            name.trim_end_matches(['.', ',', ';', ':', '!', '?']),
        ));
    }
    for (at, _) in text.match_indices(".html") {
        let head = &text[..at];
        let start = head
            .rfind(|c: char| ends(c) || c == '/')
            .map_or(0, |start| {
                start + head[start..].chars().next().map_or(1, char::len_utf8)
            });
        pages.extend(page_name(&head[start..]));
    }
    pages
}

fn page_name(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = std::str::from_utf8(bytes.get(index + 1..index + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    let name = String::from_utf8(out).ok()?;
    (!name.is_empty()
        && name.len() <= 150
        && !name.starts_with('.')
        && !name.chars().any(|c| c == '/' || c.is_control()))
    .then_some(name)
}

fn write_events(
    events: &Receiver<Event>,
    overflowed: &AtomicBool,
    writer: &Writer,
    stop: &AtomicBool,
    process_keys: &Mutex<HashSet<String>>,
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
        seq += 1;
        let frame = Frame::Event { seq, event };
        if muxscope_protocol::write_frame(&mut *writer.lock().unwrap(), &frame).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peers::shares::Share;

    fn conversation(machine: &str, session: &str) -> String {
        let inner = muxscope_protocol::serialized_key("conversation", &["claude", session]);
        muxscope_protocol::machine_key(machine, &inner).unwrap()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_listener_that_never_accepts_holds_no_connect() {
        let name = format!("muxscope-test-peer-{}", std::process::id());
        let _listener = bind(&name).unwrap();
        let mut held = Vec::new();
        let started = std::time::Instant::now();
        // Its queue fills; the next connect gives up instead of waiting.
        let refused = loop {
            match connect_within(&name, std::time::Duration::from_millis(200)) {
                Ok(stream) => held.push(stream),
                Err(error) => break error,
            }
            assert!(held.len() < 100_000, "the queue never filled");
        };
        assert!(started.elapsed() < std::time::Duration::from_secs(30));
        assert!(!held.is_empty(), "{refused:#}");
        assert!(connect_within("muxscope-test-peer-nobody", IO_TIMEOUT).is_err());
    }

    fn person(name: &str, uid: u32) -> Person {
        Person {
            name: name.into(),
            display_name: name.into(),
            uid,
            admin: false,
            socket: format!("s-{uid}"),
        }
    }

    #[test]
    fn only_known_uids_hold_slots_and_each_a_few() {
        let directory = Directory {
            me: person("georgi", 1000),
            people: vec![person("ana", 1001), person("bob", 1002)],
            claimed: false,
        };
        let mut admitted = Admitted::default();
        assert!(!admitted.admit(&directory, 4242), "a stranger");
        assert!(admitted.0.is_empty());
        for _ in 0..PER_UID {
            assert!(admitted.admit(&directory, 1001));
        }
        assert!(!admitted.admit(&directory, 1001), "ana past her slots");
        assert!(
            admitted.admit(&directory, 1002),
            "bob is not held up by ana"
        );
        admitted.leave(1001);
        assert!(admitted.admit(&directory, 1001));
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
    fn a_page_is_one_a_shown_text_links() {
        let shown = json!({"messages": [
            {"text": "[The plan](file:///home/agent/.local/state/muxscope/pages/plan.html)"},
            {"text": "See https://host.ts.net/?page=my%20board&x=1, or (list.html)."},
            {"text": "nothing here", "final_reference": {"text": "not.html"}},
        ]});
        let mut texts = Vec::new();
        texts_of(&shown, &mut texts);
        let pages: HashSet<String> = texts.into_iter().flat_map(pages_in).collect();
        let expected: HashSet<String> = ["plan", "my board", "list", "not"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert_eq!(pages, expected);
        assert_eq!(pages_in("../secret.html"), ["secret"]);
        assert!(pages_in(".hidden.html").is_empty());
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
    fn the_role_table() {
        for method in VIEWER_BY_ID {
            assert_eq!(allowed(method, ShareRole::Viewer), Some(true), "{method}");
        }
        for method in COLLABORATOR_BY_ID {
            assert_eq!(allowed(method, ShareRole::Viewer), Some(false), "{method}");
            assert_eq!(
                allowed(method, ShareRole::Collaborator),
                Some(true),
                "{method}"
            );
        }
        for method in [
            "close_agent",
            "close_idle_agent",
            "delete_history",
            "plan_history_deletion",
            "delete_member",
            "rename_agent",
            "keep_agents",
            "mute_agents",
            "assign_agents",
            "release_agents",
            "team",
            "set_team_choice",
            "answer_agent_approval",
            "read_agent_approval",
            "create_schedule",
            "trust_project",
            "focus_machine_agent",
            "delete_selection",
            "read_agent",
            "bind_session_profile",
        ] {
            assert_eq!(allowed(method, ShareRole::Collaborator), None, "{method}");
        }
    }

    #[test]
    fn a_peer_sees_only_what_is_shared_and_not_with_whom() {
        let a = conversation("groceries", "a");
        let b = conversation("groceries", "b");
        let mut shares = Shares::default();
        shares
            .add(Share {
                id: "s1".into(),
                kind: ShareKind::Chat,
                project: "groceries".into(),
                conversation_key: Some(a.clone()),
                person: "ana".into(),
                role: ShareRole::Viewer,
                created_ms: 1,
            })
            .unwrap();
        let entry = json!({"id": "x", "conversation_key": a, "process_key": "",
            "managed_by": b, "cwd": "/secret", "shares": [{"person": "bob"}],
            "machine": {"name": "groceries", "host_pane": "%4"}});
        let seen = shared_entry(&shares, "ana", &entry).unwrap();
        assert_eq!(seen["share"]["id"], "s1");
        assert!(seen.get("shares").is_none());
        assert!(seen.get("cwd").is_none());
        assert!(seen["managed_by"].is_null(), "its manager is not shared");
        assert!(seen["machine"]["host_pane"].is_null());
        assert!(shared_entry(&shares, "bob", &entry).is_none());
        let other = json!({"id": "y", "conversation_key": b});
        assert!(shared_entry(&shares, "ana", &other).is_none());
    }

    #[test]
    fn via_is_bounded_plain_text() {
        assert!(via(Some(json!({"kind": "agent", "name": "Shopper"}))).is_some());
        assert!(via(Some(json!({"kind": "agent", "name": "a\nb"}))).is_none());
        assert!(via(Some(json!({"kind": "owner"}))).is_none());
        assert!(via(Some(json!({"kind": "app", "extra": 1}))).is_none());
    }

    #[test]
    fn only_known_uids_are_callers() {
        let me = Person {
            name: "georgi".into(),
            display_name: "Georgi".into(),
            uid: 1000,
            admin: true,
            socket: "s".into(),
        };
        let ana = Person {
            name: "ana".into(),
            uid: 1001,
            admin: false,
            ..me.clone()
        };
        let directory = Directory {
            me: me.clone(),
            people: vec![ana.clone()],
            claimed: false,
        };
        assert_eq!(caller(&directory, 1001, "peer:georgi"), Some(ana));
        assert_eq!(caller(&directory, 1000, "peer:ana"), None, "not by label");
        assert_eq!(caller(&directory, 1002, ""), None);
    }
}
