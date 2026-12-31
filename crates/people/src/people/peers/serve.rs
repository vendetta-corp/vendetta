//! The far end of other people's links: this worker's socket for each
//! caller, which answers only what this person shares with them, as the
//! socket names them, and only the calls a share allows. Each call reads the shares afresh, so
//! one ended or lowered takes effect on the next call.
//!
//! A peer's calls run on a control of their own with the owner's rights, so
//! nothing here may pass a call on that [`SHARED`] does not list, nor
//! name anything the caller was not shown.

use super::{
    Peers,
    identity::{Directory, Person},
    shares::{Share, Shares},
};
use crate::people::handle::Handle;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    io::BufReader,
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
    },
    thread::JoinHandle,
    time::Instant,
};
use vendetta_protocol::reach::SHARED;
use vendetta_protocol::rpc::{conversation::SendMessage, group_people::PERSONS, people as wire};
use vendetta_protocol::{Event, Frame, Hello, PROTOCOL, Subscribe, Topic, Welcome};

fn answer(answer: impl serde::Serialize) -> Result<Value> {
    Ok(serde_json::to_value(answer)?)
}

/// What a peer may subscribe to, and `chat_log` and `groups`, which only one that reads those asks
/// for: an older one takes their events for any change.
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

/// How long the news of group chats are gathered before a person's link looks whether they are theirs.
const GROUPS_REST: std::time::Duration = std::time::Duration::from_millis(300);

/// How long a write to, or a connect to, another person's worker may wait:
/// one that never reads cannot hold a thread.
pub(crate) const IO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The most calls one person makes into one sandbox at once, and all people
/// together: a sandbox's link has 16 channels, and the owner keeps the rest.
const PERSON_CALLS: usize = 4;
const PEOPLE_CALLS: usize = 8;
/// Of those, the ones that may wait on a reply being written: the rest stay free for what a person
/// does meanwhile.
const PERSON_LIVE: usize = 2;
const PEOPLE_LIVE: usize = 4;
/// What reading the message log counts as among them: no sandbox's name.
const LOG: &str = "message log";
/// The longest `wait_for_agent` across a share, as on this host.
const WAIT_SECONDS: u64 = 30;

/// Calls in flight into each sandbox, by person.
#[derive(Default)]
struct Slots(Mutex<HashMap<String, HashMap<String, usize>>>);

/// One call's slot, given back when it ends.
struct Slot<'a> {
    slots: &'a Slots,
    sandbox: String,
    person: String,
}

impl Slots {
    fn take(&self, sandbox: &str, person: &str) -> Option<Slot<'_>> {
        self.take_of(sandbox, person, PERSON_CALLS, PEOPLE_CALLS)
    }

    fn take_of(
        &self,
        sandbox: &str,
        person: &str,
        person_most: usize,
        people_most: usize,
    ) -> Option<Slot<'_>> {
        let mut all = self.0.lock().unwrap();
        let sandbox_calls = all.entry(sandbox.to_owned()).or_default();
        let total: usize = sandbox_calls.values().sum();
        let theirs = sandbox_calls.entry(person.to_owned()).or_default();
        if *theirs >= person_most || total >= people_most {
            return None;
        }
        *theirs += 1;
        Some(Slot {
            slots: self,
            sandbox: sandbox.to_owned(),
            person: person.to_owned(),
        })
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut all = self.slots.0.lock().unwrap();
        if let Some(sandbox) = all.get_mut(&self.sandbox) {
            if let Some(count) = sandbox.get_mut(&self.person) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    sandbox.remove(&self.person);
                }
            }
            if sandbox.is_empty() {
                all.remove(&self.sandbox);
            }
        }
    }
}

vendetta_instance::instance_local! {
    static SLOTS: std::sync::LazyLock<Slots> = std::sync::LazyLock::new(Slots::default);
}

/// The longest frame a peer may send: a prompt with its images fits.
const MAX_FRAME: usize = 24 * 1024 * 1024;

/// The most peer connections served at once.
const MAX_CONNECTIONS: usize = 64;

/// Of [`SHARED`], those that may name a conversation instead of a handle.
pub(super) const BY_CONVERSATION: [&str; 4] = [
    "agent_info",
    "agent_commands",
    "read_agent_tool",
    "read_agent_jobs",
];

/// Of [`BY_CONVERSATION`], those whose text is shown as it was.
const AS_IT_WAS: [&str; 2] = ["read_agent_tool", "read_agent_jobs"];

/// Whether a person may call `method` on a shared agent.
pub fn allowed(method: &str) -> bool {
    SHARED.contains(&method)
}

/// The slash commands a person may send across a share: ones that change nothing of
/// the conversation's but its context. `/clear`, `/resume`, skills, and the
/// rest stay with its owner.
const SHARED_COMMANDS: [&str; 4] = ["/compact", "/context", "/cost", "/usage"];

/// Whether a prompt may go across a share: not a slash command, or one of
/// [`SHARED_COMMANDS`].
pub(crate) fn prompt_allowed(text: &str) -> bool {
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

/// The ids a person gives their messages, here under a mark made of their name: each sender has
/// ids of their own. The person reads theirs as they gave them.
struct Requests(String);

impl Requests {
    fn of(person: &str) -> Self {
        Self(format!("p{}_", &Self::digest(person)[..10]))
    }

    /// Of one length and in the letters an id has, whatever the name.
    fn digest(text: &str) -> String {
        let digest = Sha256::digest(text.as_bytes());
        digest.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn name(&self, params: &mut Value) -> Result<()> {
        let Some(request) = params["request"].as_str() else {
            return Ok(());
        };
        ensure!(
            SendMessage::is_request(request),
            "A request is 1 to 64 letters, digits, \"-\" or \"_\""
        );
        let mut named = format!("{}{request}", self.0);
        if !SendMessage::is_request(&named) {
            // Too long with it: the same for every try, though the person reads another.
            named = format!("{}{}", self.0, &Self::digest(request)[..40]);
        }
        params["request"] = named.into();
        Ok(())
    }

    fn restore(&self, answer: &mut Value) {
        match answer {
            Value::Array(items) => items.iter_mut().for_each(|item| self.restore(item)),
            Value::Object(fields) => {
                for (name, value) in fields {
                    match value {
                        Value::String(id)
                            if ["prompt", "request", "source"].contains(&name.as_str()) =>
                        {
                            if let Some(own) = id.strip_prefix(&self.0) {
                                *id = own.to_owned();
                            }
                        }
                        value => self.restore(value),
                    }
                }
            }
            _ => {}
        }
    }
}

/// Binds `path`, a socket only this worker serves: a stale one from an
/// earlier run is replaced; a live one means another worker holds it.
fn bind(path: &std::path::Path) -> Result<UnixListener> {
    vendetta_protocol_rt::bind_private_socket(path, "Another worker's link")
}

/// Connects to another worker's socket for this one, within [`IO_TIMEOUT`].
pub fn connect(path: &std::path::Path) -> Result<UnixStream> {
    connect_within(path, IO_TIMEOUT)
}

fn connect_within(path: &std::path::Path, wait: std::time::Duration) -> Result<UnixStream> {
    // A listener that never accepts, its queue full, would hold a connect forever.
    let stream = vendetta_protocol_rt::bounded::connect(
        path,
        Instant::now() + vendetta_protocol_rt::deadline::within(wait),
    )?;
    // Only this account's workers are peers.
    let (_, uid) = vendetta_protocol_rt::process::peer(&stream)?;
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
        vendetta_protocol_rt::private_state_directory(&directory.links)?;
        vendetta_protocol_rt::private_state_directory(&folder)?;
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
            vendetta_instance::Builder::new()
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
        if stop.load(Ordering::Acquire) || vendetta_instance::ended() {
            return;
        }
        let Ok(stream) = stream else { continue };
        // This account's workers only, and the caller's slots before
        // anything is read.
        let Ok((_, uid)) = vendetta_protocol_rt::process::peer(&stream) else {
            continue;
        };
        if uid != super::identity::current_uid() || !live.lock().unwrap().admit(name) {
            continue;
        }
        let (serving, counted, caller) = (peers.clone(), live.clone(), name.to_owned());
        let spawned = vendetta_instance::Builder::new()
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
    write_within(writer, &frame)
}

/// One frame to the caller, whole within [`IO_TIMEOUT`] however slowly it
/// reads; past it the connection is shut, as a frame cut short frames
/// nothing after it.
fn write_within(writer: &Writer, frame: &Frame) -> Result<()> {
    let stream = writer.lock().unwrap();
    let written = vendetta_protocol::write_frame(
        &mut vendetta_protocol_rt::bounded::Within::new(&*stream, Instant::now() + IO_TIMEOUT),
        frame,
    );
    if written.is_err() {
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
    written
}

/// The person on the other end: whom the socket serves, when the hello
/// names the same person.
fn caller(directory: &Directory, socket: &str, label: &str) -> Option<Person> {
    (label.strip_prefix("peer:") == Some(socket))
        .then(|| directory.by_name(socket).cloned())
        .flatten()
}

/// A connection's first frame, whole within `wait` however its caller
/// trickles it; past it the connection is shut.
fn first_frame(
    stream: UnixStream,
    wait: std::time::Duration,
) -> Result<(BufReader<UnixStream>, Option<Frame>)> {
    let shut = stream.try_clone()?;
    let cut = vendetta_protocol_rt::bounded::CutOff::after(wait, move || {
        let _ = shut.shutdown(std::net::Shutdown::Both);
    })?;
    let mut reader = BufReader::new(stream);
    let first = vendetta_protocol::read_frame_within(&mut reader, MAX_FRAME);
    ensure!(!cut.done(), "A link's hello took past {wait:?}");
    Ok((reader, first?))
}

fn connection(peers: &Arc<Peers>, stream: UnixStream, socket: &str) -> Result<()> {
    let writer: Writer = Arc::new(Mutex::new(stream.try_clone()?));
    // Watched while a long call runs: the caller leaving stops it.
    let watched = stream.try_clone()?;
    // Whoever connects says hello at once, or holds no connection.
    let (mut reader, first) = first_frame(stream, IO_TIMEOUT)?;
    let Some(Frame::Request { id, method, params }) = first else {
        bail!("A link must start with a request");
    };
    // A known person's connection may then wait idle in their pool.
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
            build: crate::people::sharing::build_info(),
        })?),
    )?;
    let context = &peers.context;
    let control = crate::people::handle::open(
        vendetta_agents::terminals::terminal::open(Some(context.tmux_socket.clone()))?,
        vendetta_agents::agents::handle::Open {
            owner: Some(vendetta_agents::agents::owner::Owner::Always),
            without_peers: true,
            // Shares are sandbox projects: nothing of this host's own is theirs.
            sandboxes_only: true,
            prompts: Some(context.prompts.clone()),
            scans: Some(context.scans.clone()),
            ..Default::default()
        },
    );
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
            ensure!(!vendetta_instance::ended(), "The worker ended");
            let result = if method == "subscribe" {
                session.subscribe(&writer, params)
            } else {
                session.call(&method, params)
            };
            if let Err(error) = &result
                && vendetta_protocol_rt::uncertain(error)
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
    control: Box<dyn Handle>,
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
pub(crate) fn shared_entry(shares: &Shares, person: &str, entry: &Value) -> Option<Value> {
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
    // Its text names the member.
    if !map
        .get("team_member")
        .and_then(|member| member["conversation_key"].as_str())
        .is_some_and(|member| shares.covering(person, &[member]).is_some())
    {
        map.remove("team_member");
    }
    if let Some(sandbox) = map.get_mut("sandbox").and_then(Value::as_object_mut) {
        sandbox.insert("host_pane".into(), Value::Null);
    }
    // That a project file declares it shows; where the sharer keeps it does not.
    if let Some(declared) = map.get_mut("declared").and_then(Value::as_object_mut) {
        declared.insert("folder".into(), json!(""));
        declared.remove("worker");
    }
    // That its turn is a group's is the owner's to know, as in `without_quiet`.
    if map.remove("quiet_group").is_some() {
        map.insert("quiet".into(), json!(false));
    }
    map.insert("share".into(), share_json(share));
    super::log::keep_notices(&mut entry);
    Some(entry)
}

/// The teams a peer may see: of each team whose manager is shared with them,
/// the members shared with them; of each member shared with them, its
/// shared managers. Team choices stay the sharer's.
pub(crate) fn shared_teams(shares: &Shares, person: &str, teams: &Value) -> Value {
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
        .map(|team| {
            json!({"manager": team["manager"], "members": shared_keys(&team["members"]),
            "team_updates": team["team_updates"] == true})
        })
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

/// `agent_info` as another person reads it: the login's plan and limits are its owner's.
fn without_account(info: &mut Value) {
    if let Some(info) = info.as_object_mut() {
        for (field, none) in [
            ("plan", Value::Null),
            ("limits", json!([])),
            ("credits", Value::Null),
        ] {
            info.insert(field.into(), none);
        }
    }
}

/// Which of its replies are to a group is the owner's to know.
fn without_quiet(read: &mut Value) {
    for message in read["messages"].as_array_mut().into_iter().flatten() {
        if let Some(message) = message.as_object_mut() {
            message.remove("quiet");
        }
    }
}

/// A person's `via`: what of theirs sent a prompt, said by their worker,
/// shown and never trusted. Anything malformed is left out.
fn via(value: Option<Value>) -> Option<vendetta_agents::agents::prompts::Via> {
    let via: vendetta_agents::agents::prompts::Via = serde_json::from_value(value?).ok()?;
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
        let Subscribe { topics } = serde_json::from_value(params)?;
        let news = [Topic::ChatLog, Topic::Groups];
        let offered = |topic: &Topic| news.contains(topic) || TOPICS.contains(topic);
        ensure!(
            topics.iter().all(offered),
            "peer_unsupported: a link subscribes to agents, history, teams, transcripts, prompts, shares, people, providers, chat_log, and groups only"
        );
        let follows_groups = topics.contains(&Topic::Groups);
        let (events, overflowed) = (self.peers.context.subscribe)(topics);
        let mut groups_stood = None;
        if follows_groups {
            // Before the answer: what they read after it is no older than this.
            super::groups::is_news(&self.directory(), &self.person, &mut groups_stood);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (writer, stop, keys) = (writer.clone(), stop.clone(), self.process_keys.clone());
            let (person, peers) = (self.person.clone(), self.peers.clone());
            vendetta_instance::Builder::new()
                .name("peer-events".into())
                .spawn(move || {
                    let news =
                        || super::groups::is_news(&peers.directory(), &person, &mut groups_stood);
                    write_events(
                        &events,
                        &overflowed,
                        &writer,
                        &stop,
                        &keys,
                        &person.name,
                        news,
                    )
                })?
        };
        self.subscription = Some((stop, thread));
        Ok(json!({}))
    }

    fn call(&mut self, method: &str, mut params: Value) -> Result<Value> {
        let theirs = Requests::of(&self.person.name);
        if matches!(method, "send_message" | "send_image" | "deliver_first") {
            theirs.name(&mut params)?;
        }
        let mut answer = self.answer(method, params)?;
        // A tool call and a job are shown as they were.
        if matches!(method, "deliver_first" | "prompts")
            || super::log::METHODS.contains(&method)
            || allowed(method) && !AS_IT_WAS.contains(&method)
        {
            theirs.restore(&mut answer);
        }
        Ok(answer)
    }

    fn answer(&mut self, method: &str, params: Value) -> Result<Value> {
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
            "deliver_first" => self.deliver_first(params),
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
            // What the admin gives this person, for their own `people_overview`.
            "sharing_for" => {
                ensure!(
                    self.directory().me.admin && !self.person.admin,
                    "admin_only: only the admin says what it gives a person"
                );
                answer(crate::people::sharing::overview::sharing_for(
                    &self.person.name,
                )?)
            }
            // Notes between the people of a shared chat, read and written as the
            // person this socket names.
            "chat_people" | "person_notes" | "add_person_note" => {
                let ask = super::notes::Ask::read(method, &params)?;
                ensure!(
                    self.shares()
                        .covering(&self.person.name, &[ask.key()])
                        .is_some(),
                    "share_none: this is not shared with you, or no longer"
                );
                ask.answer(&self.person.name)
            }
            method if PERSONS.contains(&method) => {
                super::groups::serve(&self.directory(), &self.person, method, params)
            }
            "admin_services" | "admin_service_call" => {
                ensure!(
                    self.directory().me.admin,
                    "admin_only: only the admin shares its services"
                );
                let (person, watched) = (&self.person, &self.watched);
                vendetta_base::peer::while_connected(watched, &AtomicBool::new(false), |stop| {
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
                vendetta_base::peer::while_connected(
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
                vendetta_base::peer::while_connected(watched, &AtomicBool::new(false), |stop| {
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
            | "sandbox_projects"
            | "sandbox_project_create"
            | "sandbox_project_remove_plan"
            | "sandbox_project_remove"
            | "sandbox_start"
            | "sandbox_stop"
            | "sandbox_recreate"
            | "sandbox_fetch"
            | "sandbox_update" => self.admin_call(method, params),
            method if super::log::METHODS.contains(&method) => {
                let _slot = SLOTS.take(LOG, &self.person.name).context(
                    "log_busy: you read as much of this log as one person may at once; try again",
                )?;
                super::log::serve(&self.person.name, method, params)
            }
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
        let listed = vendetta_agents::agents::handle::read(&mut *self.control, |control| {
            control.call(method, params)
        })?;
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
        let overview = vendetta_agents::agents::handle::read(&mut *self.control, |control| {
            control.call("overview", json!({}))
        })?;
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
        let teams = vendetta_agents::agents::handle::read(&mut *self.control, |control| {
            control.call("teams", json!({}))
        })?;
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
        listed.extend(
            crate::people::sandboxes::route::sandbox_prompts()
                .into_iter()
                .filter_map(|prompt| serde_json::to_value(prompt).ok()),
        );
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
        let wire::LeaveShare { id } = serde_json::from_value(params)?;
        let id = id.as_str();
        let person = self.person.name.clone();
        let removed = super::shares::update(|shares| {
            Ok(shares.retain(|share| !(share.id == id && share.person == person)))
        })?;
        ensure!(removed, "share_none: no such share with you");
        (self.peers.context.publish)(&Event::Shares);
        (self.peers.context.publish)(&Event::Agents);
        (self.peers.context.publish)(&Event::History);
        answer(wire::Left { left: id.into() })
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
        let listed = vendetta_agents::agents::handle::read(&mut *self.control, |control| {
            control.call(method, params)
        })?;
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
        ensure!(
            method != "resume_agent" || params["cwd"].is_null(),
            "sharer_only: only the person who shares it has it go on in another folder"
        );
        ensure!(
            method != "interrupt_agent" || params["approval"] != true,
            "sharer_only: only the person who shares it decides its approvals"
        );
        let shown = match params["id"].as_str() {
            Some(id) => {
                let shown = self
                    .allowed
                    .get(id)
                    .cloned()
                    .context("share_none: list first; this handle is not one you were given")?;
                self.now(id, &shown)?
            }
            // those of BY_CONVERSATION may name a conversation.
            None => {
                let key = params["conversation_key"]
                    .as_str()
                    .filter(|_| BY_CONVERSATION.contains(&method))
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
        let sandbox = shown
            .keys
            .iter()
            .find_map(|key| {
                vendetta_protocol::sandbox_identity(key).map(|(name, _)| name.to_owned())
            })
            .context("share_none: not a sandbox's")?;
        let _live = match method {
            // No sandbox's name.
            "read_agent_live" => {
                let live = format!("{sandbox} live");
                let slot = SLOTS.take_of(&live, &self.person.name, PERSON_LIVE, PEOPLE_LIVE);
                Some(slot.context(
                    "sandbox_busy: you read along in as many of this sandbox's chats as one person may at once",
                )?)
            }
            _ => None,
        };
        let _slot = SLOTS.take(&sandbox, &self.person.name).context(
            "sandbox_busy: you have as many calls into this sandbox as one person may at once; try again",
        )?;
        // A project file's agent is started and resumed by its sharer's file
        // and the sharer alone.
        ensure!(
            method != "resume_agent"
                || !shown
                    .keys
                    .iter()
                    .any(|key| vendetta_agents::agents::bindings::is_declared(key, "")),
            "sharer_only: its project's vendetta.toml runs it; only the person who shares it starts it"
        );
        if matches!(method, "send_message" | "send_image") {
            let text = params["text"].as_str().unwrap_or_default();
            ensure!(
                !vendetta_agents::agents::prompts::quits(text),
                "sharer_only: only the person who shares it stops an agent"
            );
            ensure!(
                prompt_allowed(text),
                "sharer_only: across a share, only /compact, /context, /cost, and /usage are sent; other slash commands are the sharer's"
            );
            let origin = vendetta_agents::agents::prompts::Origin {
                kind: vendetta_agents::agents::prompts::OriginKind::Person,
                conversation_key: None,
                name: Some(self.person.display_name.clone()),
                via,
            };
            self.control.speak_for(Some(origin));
        }
        let mut call = |params| self.control.call(method, params);
        let result = match method {
            "read_agent_history" => super::log::history(params, &mut call),
            _ => call(params),
        };
        self.control.speak_for(None);
        let mut result = result?;
        // A tool call and a job are shown as they were.
        if !AS_IT_WAS.contains(&method) {
            super::log::keep_notices(&mut result);
        }
        if method == "read_agent_messages" {
            self.remember_references(&result);
            without_quiet(&mut result);
        }
        if method == "agent_info" {
            without_account(&mut result);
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

    /// A new agent's first message from the person who started it in a
    /// project shared with them: sent once it takes input, as `send_message`
    /// is across a share (`deliver_first`).
    fn deliver_first(&mut self, mut params: Value) -> Result<Value> {
        let key = params["agent"]
            .as_str()
            .context("deliver_first names its agent")?
            .to_owned();
        ensure!(
            self.shares().covering(&self.person.name, &[&key]).is_some(),
            "share_none: this is not shared with you, or no longer"
        );
        let text = params["prompt"].as_str().unwrap_or_default();
        ensure!(
            !vendetta_agents::agents::prompts::quits(text),
            "sharer_only: only the person who shares it stops an agent"
        );
        ensure!(
            prompt_allowed(text),
            "sharer_only: across a share, only /compact, /context, /cost, and /usage are sent; other slash commands are the sharer's"
        );
        // Its terminal is the sharer's: the person's own pane names nothing here.
        if let Some(map) = params.as_object_mut() {
            map.remove("server_key");
            map.remove("pane");
        }
        let via = via(params.as_object_mut().and_then(|map| map.remove("via")));
        self.control
            .speak_for(Some(vendetta_agents::agents::prompts::Origin {
                kind: vendetta_agents::agents::prompts::OriginKind::Person,
                conversation_key: None,
                name: Some(self.person.display_name.clone()),
                via,
            }));
        let result = self.control.call("deliver_first", params);
        self.control.speak_for(None);
        result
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
        let args = super::route::shared_create(&params, json!({"project": project, "cwd": ""}));
        let check = args["check_only"] == true;
        let mut receipt = self.control.call("create_agent", args)?;
        if check {
            return Ok(receipt);
        }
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

    /// An instance's sandbox needs its proxy folders before its container
    /// exists: the admin adds its targets, the Claude proxy's and the git
    /// proxy's, each served only to what that person takes.
    fn proxy_target(&mut self, params: Value) -> Result<Value> {
        ensure!(
            self.directory().me.admin && !self.person.admin,
            "admin_only: only the admin's proxies serve an instance's sandboxes"
        );
        let wire::ProxyTarget { sandbox } = serde_json::from_value(params)?;
        let sandbox = sandbox.as_str();
        let changed = crate::proxies::request_instance_sandbox(&self.person.name, sandbox)?;
        if changed {
            (self.peers.context.publish)(&Event::ProxyTargets);
        }
        // Without the admin's git proxy serving, no git folder comes: the sandbox needs not wait for one.
        let git_served = crate::git_proxy::serving(&crate::git_proxy::status());
        // Whether this sandbox's container takes the admin's Claude login,
        // as the resolver says now: asked at each create and recreate.
        let claude_login = crate::people::sharing::gets(
            &crate::people::sharing::To::Project {
                owner: Some(self.person.name.clone()),
                name: sandbox.to_owned(),
            },
            &crate::people::sharing::What::Claude(None),
        );
        crate::people::sharing::overview::record_claude(&self.person.name, sandbox, claude_login);
        answer(wire::ProxyFolders {
            claude: crate::proxies::Proxy::Claude
                .person_sandbox_dir(&self.person.name, sandbox)
                .to_string_lossy()
                .into_owned(),
            git: crate::proxies::Proxy::Git
                .person_sandbox_dir(&self.person.name, sandbox)
                .to_string_lossy()
                .into_owned(),
            git_served,
            claude_login,
        })
    }

    /// The admin's sandbox project and sandbox calls, carried out here as
    /// this person: names, URLs, and choices only, an existing folder in
    /// this home.
    fn admin_call(&mut self, method: &str, mut params: Value) -> Result<Value> {
        ensure!(
            self.person.admin,
            "admin_only: only the admin manages another person's sandbox projects"
        );
        if let Some(map) = params.as_object_mut() {
            map.remove("person");
            if method == "sandbox_project_create" {
                map.insert("remote".into(), json!(true));
            }
        }
        self.control.call(method, params)
    }

    /// The admin's view of this person's projects: names and sandbox states,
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
        let sandboxes = self
            .control
            .call("list_sandboxes", json!({}))
            .unwrap_or_default();
        let mut projects: Vec<Value> = Vec::new();
        let mut seen = HashSet::new();
        for sandbox in sandboxes["sandboxes"].as_array().into_iter().flatten() {
            if let Some(name) = sandbox["name"].as_str()
                && seen.insert(name.to_owned())
            {
                let mut project = json!({"name": name,
                    "sandbox": {"name": name, "state": sandbox["state"]}});
                // On an image an earlier install built: it needs a recreate.
                if sandbox["image_current"] == false
                    && matches!(sandbox["state"].as_str(), Some("running" | "stopped"))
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
    mut group_news: impl FnMut() -> bool,
) {
    let mut seq = 0;
    let mut log_stood = None;
    // When to look what the groups' last news are to this person: once for all that come together.
    let mut groups_due: Option<Instant> = None;
    loop {
        let came = match groups_due {
            Some(due) => events.recv_timeout(due.saturating_duration_since(Instant::now())),
            None => events.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        if stop.load(Ordering::Acquire) {
            break;
        }
        let mut event = match came {
            Ok(Event::Groups) => {
                groups_due.get_or_insert_with(|| Instant::now() + GROUPS_REST);
                continue;
            }
            Ok(event) => event,
            Err(RecvTimeoutError::Timeout) => {
                groups_due = None;
                if !group_news() {
                    continue;
                }
                Event::Groups
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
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
        if let Event::ChatLog { worker } = &mut event {
            // Another person's is theirs to tell of.
            let of_another = vendetta_protocol::rpc::chat_log::log_person(worker).is_some();
            worker.clear();
            if of_another || !super::log::is_news(person, &mut log_stood) {
                continue;
            }
        }
        seq += 1;
        let frame = Frame::Event { seq, event };
        if write_within(writer, &frame).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::people::peers::shares::Share;

    fn conversation(sandbox: &str, session: &str) -> String {
        let inner = vendetta_protocol::serialized_key("conversation", &["claude", session]);
        vendetta_protocol::sandbox_key(sandbox, &inner).unwrap()
    }

    #[test]
    fn a_caller_trickling_its_hello_is_cut_off() {
        use std::io::Write;
        let (near, far) = UnixStream::pair().unwrap();
        let trickle = std::thread::spawn(move || {
            // sleep-ok: the caller's pace is what is under test.
            while (&far).write_all(b" ").is_ok() {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        });
        let wait = std::time::Duration::from_millis(300);
        let started = Instant::now();
        let error = first_frame(near, wait).err().unwrap();
        assert!(
            format!("{error:#}").contains("hello took past"),
            "{error:#}"
        );
        assert!(started.elapsed() < wait + std::time::Duration::from_secs(3));
        trickle.join().unwrap();
    }

    #[test]
    fn a_listener_that_never_accepts_holds_no_connect() {
        let folder = std::env::temp_dir().join(format!("vendetta-peer-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("bob.sock");
        let _listener = bind(&path).unwrap();
        assert!(bind(&path).is_err(), "a live socket is never taken over");
        let mut held = Vec::new();
        let started = Instant::now();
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
    fn a_person_holds_a_few_of_a_sandboxes_channels() {
        let slots = Slots::default();
        let ana: Vec<_> = (0..PERSON_CALLS)
            .map(|_| slots.take("groceries", "ana").unwrap())
            .collect();
        assert!(slots.take("groceries", "ana").is_none());
        // Another sandbox is apart; everyone together keeps the owner's share.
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
    fn a_persons_ids_are_their_own_and_read_as_they_gave_them() {
        let named = |person: &str, id: &str| {
            let mut params = json!({"request": id});
            Requests::of(person).name(&mut params).unwrap();
            let named = params["request"].as_str().unwrap().to_owned();
            assert!(SendMessage::is_request(&named), "{named}");
            named
        };
        let id = "0b9c3f0e-6c1d-4a55-9f0e-2f4f5a1d7c11";
        let ana = named("ana", id);
        assert_ne!(ana, id);
        assert_eq!(ana, named("ana", id), "a retry is the same message");
        assert_ne!(ana, named("bob", id));
        let long = "x".repeat(64);
        assert_eq!(named("ana", &long), named("ana", &long));
        assert_ne!(named("ana", &long), named("ana", &"y".repeat(64)));

        let bob = named("bob", id);
        let mut answer = json!({"prompt": ana, "row": {"source": ana},
            "prompts": [{"prompt": bob}, {"prompt": id}], "text": ana});
        Requests::of("ana").restore(&mut answer);
        assert_eq!(
            answer,
            json!({"prompt": id, "row": {"source": id},
                "prompts": [{"prompt": bob}, {"prompt": id}], "text": ana})
        );
        let mut none = json!({"text": "words"});
        Requests::of("ana").name(&mut none).unwrap();
        assert_eq!(none, json!({"text": "words"}));
        for bad in ["", "a b"] {
            let mut params = json!({"request": bad});
            assert!(Requests::of("ana").name(&mut params).is_err());
        }
    }

    #[test]
    fn reading_along_leaves_a_person_calls_for_the_rest() {
        let slots = Slots::default();
        let along = |person| slots.take_of("box live", person, PERSON_LIVE, PEOPLE_LIVE);
        let (_one, two) = (along("ana").unwrap(), along("ana").unwrap());
        assert!(along("ana").is_none());
        let _others = (along("bob").unwrap(), along("bob").unwrap());
        assert!(along("eve").is_none());
        drop(two);
        assert!(along("eve").is_some());
        assert!(slots.take("box", "ana").is_some());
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
    fn a_tool_call_of_a_shared_chat_is_read_by_its_conversation() {
        assert!(allowed("read_agent_tool"));
        for method in BY_CONVERSATION {
            assert!(allowed(method), "{method}");
        }
    }

    /// An app reads a chat by its history entry, running or not: a shared one's too, or it shows
    /// nothing the sharer writes there.
    #[test]
    fn a_shared_chat_is_read_by_its_history_entry() {
        use crate::people::remote::takes_history;
        for method in SHARED.iter().filter(|method| method.starts_with("read_")) {
            // What only a running agent has now.
            let live = [
                "read_agent_live",
                "read_agent_progress",
                "read_agent_tool",
                "read_agent_jobs",
                "read_agent_todos",
                "read_agent_question",
            ];
            assert_eq!(takes_history(method), !live.contains(method), "{method}");
        }
        assert!(!takes_history("send_message") && !takes_history("interrupt_agent"));
    }

    #[test]
    fn what_a_share_allows() {
        for method in SHARED.iter().copied() {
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
            "set_team_updates",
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
            "focus_sandbox_agent",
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
            "team_member": {"conversation_key": host, "state": "input", "text": "m has a question"},
            "sandbox": {"name": "groceries", "host_pane": "%4"},
            "declared": {"folder": "/secret/clone", "worker": "lab", "id": "lead", "paused": true}});
        let seen = shared_entry(&shares, "ana", &entry).unwrap();
        assert_eq!(seen["share"], json!({"id": "s1"}));
        assert_eq!(
            seen["declared"],
            json!({"folder": "", "id": "lead", "paused": true}),
            "declared shows, not where the sharer keeps it"
        );
        assert!(seen.get("shares").is_none());
        assert!(seen.get("cwd").is_none());
        assert!(
            seen.get("team_member").is_none(),
            "its member is not shared, so neither is its name"
        );
        assert_eq!(seen["managers"], json!([]), "its manager is not shared");
        assert!(seen["sandbox"]["host_pane"].is_null());
        assert!(shared_entry(&shares, "bob", &entry).is_none());
        let other = json!({"id": "y", "conversation_key": conversation("site", "b")});
        assert!(shared_entry(&shares, "ana", &other).is_none());
    }

    /// Its worker goes by the listing where a reply says nothing.
    #[test]
    fn a_peer_reads_nothing_of_a_groups_turn_and_a_schedules_stays_quiet() {
        let a = conversation("groceries", "a");
        let mut shares = Shares::default();
        shares
            .add(Share {
                id: "s1".into(),
                project: "groceries".into(),
                person: "ana".into(),
                created_ms: 1,
            })
            .unwrap();
        let alerts = |mark: Value, reply: Value| {
            let mut entry = json!({"id": "x", "conversation_key": a, "process_key": ""});
            let mut read = json!({"messages": [{"id": "1", "text": "Done."}]});
            for (at, more) in [(&mut entry, mark), (&mut read["messages"][0], reply)] {
                at.as_object_mut()
                    .unwrap()
                    .extend(more.as_object().unwrap().clone());
            }
            let seen = shared_entry(&shares, "ana", &entry).unwrap();
            without_quiet(&mut read);
            assert!(!format!("{seen}{read}").contains("group"));
            assert!(read["messages"][0].get("quiet").is_none());
            seen["quiet"] == false
        };
        let group = json!({"quiet": true, "quiet_group": true});
        assert!(alerts(group.clone(), json!({"quiet": false})));
        assert!(alerts(group, json!({"quiet": true})));
        assert!(alerts(json!({"quiet": false}), json!({"quiet": true})));
        let schedule = json!({"quiet": true, "quiet_schedule": true});
        assert!(!alerts(schedule, json!({})));
        assert!(!alerts(json!({"quiet": true}), json!({})));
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
                {"manager": lead, "members": [member, other], "choices": {"claude": {}},
                    "team_updates": true},
                {"manager": other, "members": [lead]},
                {"manager": host, "members": [lead]},
            ],
            "managers": {member.clone(): [lead, host], lead.clone(): [other, host],
                other.clone(): [lead]},
        });
        assert_eq!(
            shared_teams(&shares, "ana", &teams),
            json!({"teams": [{"manager": lead, "members": [member], "team_updates": true}],
                "managers": {member: [lead]}})
        );
        assert_eq!(
            shared_teams(&shares, "bob", &teams),
            json!({"teams": [], "managers": {}})
        );
    }

    /// A reader takes a short page for the transcript's beginning, and asks for no older ones.
    #[test]
    fn a_page_without_its_notice_is_as_long_as_with_it() {
        let notice = format!("{} WORDS", vendetta_protocol::prompt_lines::SECRETS);
        let read = |entries: usize, notices: &[usize], params: Value| {
            let transcript: Vec<Value> = (0..entries)
                .map(|at| match notices.contains(&at) {
                    true => json!({"owner": true, "text": notice, "ts_ms": at, "key": at}),
                    false => json!({"owner": false, "text": "Done", "ts_ms": at, "key": at}),
                })
                .collect();
            let mut asked = 0;
            let mut ask = |params: Value| {
                asked += 1;
                let until = params["before_ms"].as_u64().unwrap_or(u64::MAX);
                let of = |entry: &&Value| entry["ts_ms"].as_u64() <= Some(until);
                let page: Vec<_> = transcript.iter().filter(of).collect();
                let limit = params["limit"].as_u64().unwrap_or(60) as usize;
                let page = &page[page.len().saturating_sub(limit)..];
                Ok(json!({"supported": true, "messages": page}))
            };
            let answer = super::super::log::history(params, &mut ask).unwrap();
            assert_eq!(answer["supported"], true);
            let read = answer["messages"].as_array().unwrap().iter();
            let read = read.map(|entry| entry["key"].as_u64().unwrap() as usize);
            (read.collect::<Vec<_>>(), asked)
        };
        let without = |from: usize, to: usize, notices: &[usize]| -> Vec<usize> {
            (from..to).filter(|at| !notices.contains(at)).collect()
        };
        // Sixty of the agent's and one notice: the page is the sixty.
        assert_eq!(read(61, &[30], json!({})), (without(0, 61, &[30]), 2));
        let two = [150, 199];
        assert_eq!(read(200, &two, json!({})), (without(138, 200, &two), 2));
        let before = json!({"before_ms": 160});
        assert_eq!(read(200, &[150], before), (without(100, 161, &[150]), 2));
        // Nothing but notices for more than a page.
        let many: Vec<usize> = (20..180).collect();
        assert_eq!(read(200, &many, json!({})).0, without(0, 200, &many));
        // No more is read where none is lacking, nor before the beginning.
        assert_eq!(read(200, &[3], json!({})), (without(140, 200, &[]), 1));
        assert_eq!(read(10, &[3], json!({})), (without(0, 10, &[3]), 1));
        assert_eq!(read(60, &[3], json!({})), (without(0, 60, &[3]), 2));
        let five = json!({"limit": 5});
        assert_eq!(read(20, &[18], five), (vec![14, 15, 16, 17, 19], 2));
    }

    #[test]
    fn notices_stay_with_their_owner() {
        let notice = format!("{} WORDS", vendetta_protocol::prompt_lines::SECRETS);
        let mut read = json!({"supported": true, "messages": [
            {"owner": true, "text": notice, "key": 1},
            {"owner": true, "text": vendetta_protocol::prompt_lines::TEAM_UPDATE, "key": 4},
            {"owner": true, "text": "Vendetta team change: WORDS", "key": 5},
            {"owner": true, "text": "Go", "key": 2},
            {"owner": false, "text": "Done", "key": 3}]});
        super::super::log::keep_notices(&mut read);
        let texts: Vec<_> = (read["messages"].as_array().unwrap().iter())
            .map(|message| message["text"].as_str().unwrap())
            .collect();
        assert_eq!(texts, ["Go", "Done"]);
        let mut listed = json!({"title": notice, "detail": notice, "project": "groceries"});
        super::super::log::keep_notices(&mut listed);
        assert_eq!(
            listed,
            json!({"title": "", "detail": "", "project": "groceries"})
        );
    }

    #[test]
    fn a_logins_account_stays_with_its_owner() {
        let mut info = json!({"model": {"name": "m"}, "plan": "max 20x", "credits": "5",
            "limits": [{"name": "weekly", "used_percent": 7.0}]});
        without_account(&mut info);
        assert_eq!(
            info,
            json!({"model": {"name": "m"}, "plan": null, "credits": null, "limits": []})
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
