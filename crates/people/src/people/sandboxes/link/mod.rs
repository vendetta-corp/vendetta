//! The host worker's links to its running sandboxes: one `RUNTIME exec -i …
//! sandbox-report` each, carrying connections to the sandbox's worker
//! (`report.rs` is the far end). A supervisor polls the runtime, links each
//! running sandbox of this instance, and relinks with backoff. It also
//! carries the sandbox's connections to the admin's proxy sockets
//! (`sockets.rs`, `vendetta_link::pipes`). The host is the link's dialer.
//! Everything a link reads is untrusted input from that sandbox.

mod command;
mod conn;
mod host_calls;
#[cfg(test)]
mod scripted;
mod supervisor;
#[cfg(test)]
mod tests;
mod transport;

pub(super) use command::WAITS;
pub use command::by_chooser;
pub use conn::{Lease, certain};
#[cfg(test)]
pub(crate) use host_calls::host_caller;
pub use host_calls::take_activity;
pub use supervisor::{Links, heard_tools, links, start};

use conn::Conn;
use host_calls::{ActivityRead, accepted_notes, notes_after};
use supervisor::{HEARD_TOOLS, delivered_report, sandbox_provider, tools_target};
use transport::{read, spawn};

#[cfg(test)]
use super::report::{Down, FromSandbox, Hello, LINK_PROTOCOL, ToSandbox, Up};
#[cfg(test)]
use conn::Carrier;
#[cfg(test)]
use std::{collections::HashMap, io::BufReader, sync::mpsc};
#[cfg(test)]
use transport::{open, spawn_command};
#[cfg(test)]
use vendetta_link::{EVENTS, read_line};
#[cfg(test)]
use vendetta_protocol::Frame;

use super::{Sandbox, provisioner::Runtime, report::Op};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_link::Backoff;
use vendetta_protocol::{Event, SandboxState, rpc::ui::Note};

/// The proxy sockets a sandbox has are read again this often.
const SOCKETS: Duration = Duration::from_millis(500);
/// Each listing refresh's calls take at most this long.
const REFRESH_CALL: Duration = Duration::from_secs(10);
/// How long the host waits for the sandbox to look again for an agent its
/// copy does not name: inside the bridge's 2 s first wait, which may hold
/// two such asks (the token, then the gateway's check).
const KNOWN_CALL: Duration = Duration::from_millis(750);
/// A linked sandbox's snapshot is read again this often when nothing said it changed.
const REFRESH: Duration = Duration::from_secs(5);
/// How often the supervisor reads its sandboxes' containers.
const POLL: Duration = Duration::from_secs(2);
/// How often each reporter is asked for a sign of life, however long the
/// supervisor's passes take: well within what a reporter takes for a cut link
/// (`report::SILENCE`), and the host for a dead one (`vendetta_link::SILENCE`).
const PING: Duration = Duration::from_secs(2);
/// How often a sandbox is asked for shells whose hosts' ends are gone.
const SHELLS: Duration = Duration::from_secs(30);
/// A failed push of the global Manager updates setting waits this long.
const SYNC_RETRY: Duration = Duration::from_secs(5);
/// Refreshes, and the events they publish, are at least this far apart.
const REFRESH_GAP: Duration = Duration::from_millis(300);
/// The most entries of a sandbox's listing the host keeps.
const MAX_AGENTS: usize = 500;
const MAX_HISTORY: usize = 2000;
/// The most transcript events a sandbox passes on per refresh.
const MAX_TRANSCRIPTS: usize = 64;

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
    /// When its files may be copied in again after a copy failed.
    copy_retry: Mutex<Backoff>,
    /// Its listings as last read, which the host serves without waiting on
    /// the sandbox, and shows while its link is down.
    snapshot: Mutex<Snapshot>,
    /// What changed since the last refresh, and the signal to refresh.
    dirty: (Mutex<Dirty>, Condvar),
    /// How many times the host's global Manager updates setting changed, and
    /// when a push of it last failed, while that has not taken: one lock, so a
    /// failure is stamped only if no change came meanwhile.
    team_updates_sync: Mutex<(u64, Option<Instant>)>,
    /// What was copied into a host's sandbox (`copies::fingerprint`), as its
    /// reporter said and copies since: copied again where that differs.
    copied: Mutex<Option<BTreeMap<String, String>>>,
    /// Held while copying: a launch's copy and the supervisor's are one.
    copying: Mutex<()>,
    /// What its reports are read as (`places`), worked out once.
    own: std::sync::OnceLock<super::places::Own>,
    /// What its runtime says it runs (`describe`), and when it was last asked.
    platform: Mutex<(Option<vendetta_provision::Description>, Option<Instant>)>,
    /// The newest entry of its activity feed read, and when that feed began,
    /// once a first read took them.
    activity_seq: Mutex<Option<(i64, u64)>>,
    /// The newest note number of its worker taken (`read_notes`).
    notes_seen: Mutex<Option<u64>>,
    /// Its calls for the host being served now (`serve_host_call`).
    serving: Mutex<BTreeSet<u64>>,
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
    /// Its global Manager updates setting as last read; `None` before, and
    /// from an image that does not say.
    pub team_updates: Option<bool>,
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
    /// Its worker wrote a note for one of its chats.
    notes: bool,
    transcripts: BTreeSet<String>,
}

impl Dirty {
    /// Whether anything is said to have changed.
    fn any(&self) -> bool {
        let Self {
            agents,
            history,
            teams,
            prompts,
            projects,
            activity,
            notes,
            transcripts,
        } = self;
        *agents
            || *history
            || *teams
            || *prompts
            || *projects
            || *activity
            || *notes
            || !transcripts.is_empty()
    }

    fn all() -> Self {
        Self {
            agents: true,
            history: true,
            teams: true,
            prompts: true,
            projects: true,
            activity: true,
            notes: true,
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
            copy_retry: Mutex::default(),
            snapshot: Mutex::default(),
            dirty: (Mutex::new(Dirty::all()), Condvar::new()),
            team_updates_sync: Mutex::new((0, None)),
            activity_seq: Mutex::new(None),
            notes_seen: Mutex::new(None),
            serving: Mutex::default(),
            copied: Mutex::new(None),
            copying: Mutex::default(),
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
            Event::Notes => dirty.notes = true,
            Event::Resync => {
                let transcripts = std::mem::take(&mut dirty.transcripts);
                *dirty = Dirty::all();
                dirty.transcripts = transcripts;
            }
            _ => return,
        }
        self.dirty.1.notify_one();
    }

    /// The host's global Manager updates setting changed: its sandbox reads
    /// its own again and follows it, within its own bounded call.
    pub(crate) fn mark_teams(&self) {
        {
            let mut sync = self.team_updates_sync.lock().unwrap();
            *sync = (sync.0 + 1, None);
        }
        self.dirty.0.lock().unwrap().teams = true;
        self.dirty.1.notify_one();
    }

    /// Brings the sandbox's global Manager updates setting to the host's,
    /// which its own managers' replies follow unless one overrides it. Only
    /// the host that owns the sandbox does: an attached one has its own host.
    /// What the sandbox last said is compared; a failed push waits
    /// [`SYNC_RETRY`] from when it failed, unless the host's setting moved.
    pub(crate) fn sync_team_updates(&self) {
        if self.sandbox.attached {
            return;
        }
        let generation = self.team_updates_sync.lock().unwrap().0;
        let host = vendetta_agents::agents::teams::current().team_updates;
        if self
            .snapshot
            .lock()
            .unwrap()
            .team_updates
            .is_none_or(|theirs| theirs == host)
        {
            return;
        }
        if self
            .team_updates_sync
            .lock()
            .unwrap()
            .1
            .is_some_and(|at| at.elapsed() < vendetta_protocol::scaled(SYNC_RETRY))
        {
            return;
        }
        // Over this link only: the next one reads the setting again first.
        match self.call("set_team_updates", json!({"on": host}), REFRESH_CALL) {
            Ok(_) => {
                self.snapshot.lock().unwrap().team_updates = Some(host);
                self.team_updates_sync.lock().unwrap().1 = None;
                // Its own managers' settings read again.
                self.dirty.0.lock().unwrap().teams = true;
                self.dirty.1.notify_one();
            }
            Err(error) => {
                // Stamped once the call has returned, so its own time counts
                // for nothing; not over a host change that came meanwhile.
                let mut sync = self.team_updates_sync.lock().unwrap();
                if sync.0 == generation {
                    sync.1 = Some(Instant::now());
                }
                eprintln!("Sandbox {}: Manager updates: {error:#}", self.sandbox.name);
            }
        }
    }

    /// The sandbox's agent `key` names, asked of its worker once
    /// (`agent_known`, a fresh scan there when its last one misses it): one
    /// that started since the copy was read. Found, the copy is read again.
    pub(crate) fn known_agent(&self, key: &str) -> Option<Value> {
        let answer = self
            .call("agent_known", json!({"key": key}), KNOWN_CALL)
            .ok()?;
        let agent = answer.get("agent").filter(|agent| {
            agent["conversation_key"].as_str() == Some(key)
                || agent["process_key"].as_str() == Some(key)
        })?;
        self.dirty.0.lock().unwrap().agents = true;
        self.dirty.1.notify_one();
        Some(agent.clone())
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
            notes: false,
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
        if dirty.teams {
            // A failed read is made again with the next full refresh, which events never starve.
            if let Ok(listing) = self.call("teams", json!({}), REFRESH_CALL) {
                let mut teams = listing["teams"].as_array().cloned().unwrap_or_default();
                teams.truncate(MAX_AGENTS);
                let mut snapshot = self.snapshot.lock().unwrap();
                snapshot.team_updates = listing["team_updates"].as_bool();
                if snapshot.teams != teams {
                    snapshot.teams = teams;
                    events.push(Event::Teams);
                }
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
        if dirty.notes && self.read_notes() {
            events.push(Event::Notes);
        }
        for key in dirty.transcripts {
            if let Some(process_key) = vendetta_protocol::sandbox_key(&self.sandbox.name, &key) {
                events.push(Event::Transcript { process_key });
            }
        }
        links.publish_all(&events);
        took
    }

    /// Takes the newest numbers of its activity and notes before anything
    /// else is read on its first link: what happened before is not news, and a
    /// turn that ends while its listings are still read is. Whether it has
    /// them.
    fn read_baselines(&self) -> bool {
        if self.activity_seq.lock().unwrap().is_none() {
            self.read_activity();
        }
        if self.notes_seen.lock().unwrap().is_none() {
            self.read_notes();
        }
        self.activity_seq.lock().unwrap().is_some() && self.notes_seen.lock().unwrap().is_some()
    }

    fn activity_after(&self, after: u64) -> Result<ActivityRead> {
        let read = self.call("activity", json!({ "after": after }), REFRESH_CALL)?;
        Ok(serde_json::from_value(read)?)
    }

    /// Queues its activity feed's new entries, keys wrapped, for the host's
    /// notifications to route as its own agents' (`take_activity`). The first
    /// read only takes the newest number. A restarted worker numbers its
    /// entries from 1 again, and all of them are news.
    fn read_activity(&self) {
        let mut seq = self.activity_seq.lock().unwrap();
        let Ok(mut read) = self.activity_after(seq.map_or(0, |(_, seq)| seq)) else {
            return;
        };
        if seq.is_some_and(|(began, after)| began != read.began_ms && after > 0) && !read.lost {
            let Ok(anew) = self.activity_after(0) else {
                return;
            };
            read = anew;
        }
        let first = seq.is_none();
        *seq = Some((read.began_ms, read.seq));
        if first {
            return;
        }
        let mut queued = host_calls::ACTIVITY.lock().unwrap();
        for mut entry in read.events {
            let (Some(conversation), Some(process)) = (
                vendetta_protocol::sandbox_key(&self.sandbox.name, &entry.conversation_key),
                vendetta_protocol::sandbox_key(&self.sandbox.name, &entry.process_key),
            ) else {
                continue;
            };
            entry.conversation_key = conversation;
            entry.process_key = process;
            if queued.len() < host_calls::MAX_ACTIVITY {
                queued.push(entry);
            }
        }
    }

    /// Files its worker's new notes for its chats under the host's keys
    /// (`accepted_notes`), and says whether any were. The first read only
    /// takes the newest number: what was written before the link is not
    /// news, and numbers that went back begin again the same way.
    fn read_notes(&self) -> bool {
        let Ok(read) = self
            .call("agent_notes", json!({}), REFRESH_CALL)
            .and_then(|read| {
                Ok(serde_json::from_value::<
                    vendetta_protocol::rpc::ui::NoteList,
                >(read)?)
            })
        else {
            return false;
        };
        let newest = read.notes.iter().map(|note| note.id).max().unwrap_or(0);
        let Some(after) = notes_after(&mut self.notes_seen.lock().unwrap(), newest) else {
            return false;
        };
        let known: BTreeSet<String> = {
            let snapshot = self.snapshot.lock().unwrap();
            snapshot
                .agents
                .iter()
                .chain(snapshot.history.iter().flatten())
                // A chat is keyed by its process until its provider names a conversation.
                .flat_map(|entry| [&entry["conversation_key"], &entry["process_key"]])
                .filter_map(|key| key.as_str().map(str::to_owned))
                .collect()
        };
        let fresh: Vec<Note> = read
            .notes
            .into_iter()
            .filter(|note| note.id > after)
            .collect();
        let accepted = accepted_notes(&self.sandbox.name, &known, &fresh);
        for (key, text) in &accepted {
            vendetta_agents::agents::annotations::note(None, key, text);
        }
        !accepted.is_empty()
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
                bail!("sandbox_unreachable: {name} is unreachable")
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

    /// Whether its link answers and is read from.
    pub fn ready(&self) -> bool {
        !self.known().paused() && self.live()
    }

    /// Whether its worker is known to be gone, as its container is.
    fn ended(&self) -> bool {
        self.read.load(Ordering::Acquire)
            && matches!(
                self.known().state,
                None | Some(SandboxState::Stopped | SandboxState::Updating)
            )
    }

    pub fn lease(&self) -> Result<Lease> {
        self.answering()?.lease()
    }

    /// Its connection once that has said hello, else why there is none.
    fn answering(&self) -> Result<Arc<Conn>> {
        let conn = self.conn()?;
        ensure!(
            conn.hello.lock().unwrap().is_some(),
            "sandbox_unreachable: {}'s link is starting",
            self.sandbox.name
        );
        Ok(conn)
    }

    pub fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        self.lease()?.call(method, params, timeout)
    }

    /// What the tools plugin reported for this sandbox's target, as its worker
    /// is told: none before a first delivery, or while the plugin's report holds
    /// it in error. A person's worker has no tools plugin: the admin's plugin
    /// serves the person's sandbox, so its folder's `state.json` is what was
    /// delivered there.
    fn tools_report(&self) -> Option<Value> {
        if vendetta_base::settings::person::is_person() {
            return delivered_report(self.sandbox.claude_dir.as_deref()?, &self.sandbox.name);
        }
        let id = format!("sandbox:{}", self.sandbox.name);
        let heard = HEARD_TOOLS.lock().unwrap().get(&id).cloned()?;
        Some(tools_target(
            &id,
            "sandbox",
            heard.revision?,
            json!(heard.skills),
            json!(heard.gateway),
        ))
    }

    pub fn op(&self, op: Op) -> Result<Value> {
        self.conn()?.op(op)
    }

    /// The harness a start naming none takes here: `preferred`, else Claude,
    /// else the first the image runs, each made for sandboxes and with a
    /// usable login here.
    pub fn sandbox_provider(&self, preferred: &str) -> Option<String> {
        sandbox_provider(self.providers(), preferred, |id| {
            vendetta_base::harnesses::get(id).is_some_and(|harness| {
                harness
                    .declaration
                    .has(vendetta_protocol::Capability::Sandboxes)
            }) && super::login_missing(&self.sandbox, id).is_none()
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
    }

    /// Whether the files the sandbox reloads from are the ones on this host:
    /// always for a mount or an attached sandbox, else once copied in.
    fn files_current(&self) -> bool {
        if self.sandbox.mounts() || self.sandbox.attached {
            return true;
        }
        *self.copied.lock().unwrap() == Some(super::copies::fingerprint(&self.sandbox))
    }

    /// A host's sandbox's copied folders, each where it does not hold what
    /// it should.
    fn copy_in(&self, runtime: &Runtime) {
        // An attached sandbox's host copies in its own.
        if self.sandbox.mounts() || self.sandbox.attached {
            return;
        }
        self.copied_by(|has| super::copies::sync(runtime, &self.sandbox, has));
    }

    /// [`Self::copy_in`] by `sync`, given what the sandbox has and returning
    /// what it has then. One that failed may be in place all the same: what
    /// the sandbox has is unknown, and all of it is copied again, after a wait
    /// that grows: one that hangs holds the supervisor up each time.
    fn copied_by(
        &self,
        sync: impl FnOnce(&BTreeMap<String, String>) -> Result<BTreeMap<String, String>>,
    ) {
        if !self.copy_retry.lock().unwrap().ready() {
            return;
        }
        let reporter = || self.conn.lock().unwrap().as_ref().map(Arc::downgrade);
        let _copying = self.copying.lock().unwrap();
        let before = reporter();
        // Not known before a reporter's hello.
        let Some(has) = self.copied.lock().unwrap().clone() else {
            return;
        };
        if has == super::copies::fingerprint(&self.sandbox) {
            return;
        }
        let synced = sync(&has);
        let mut retry = self.copy_retry.lock().unwrap();
        let now = match synced {
            Ok(now) => {
                retry.reset();
                now
            }
            Err(error) => {
                eprintln!(
                    "Sandbox {}: copying its files in: {error:#}",
                    self.sandbox.name
                );
                retry.failed();
                BTreeMap::new()
            }
        };
        drop(retry);
        let mut copied = self.copied.lock().unwrap();
        // Another reporter says itself what its container has, perhaps a new one.
        let same = match (before, reporter()) {
            (Some(before), Some(now)) => before.ptr_eq(&now),
            (before, now) => before.is_none() && now.is_none(),
        };
        if same {
            *copied = Some(now);
        }
    }

    /// A sign of life asked of its reporter, whose link is closed when it
    /// stopped reading or answering, to be made again. A paused container's
    /// is left as it is.
    fn ping(&self) {
        if self.known().paused() {
            return;
        }
        let live = self.conn.lock().unwrap().clone();
        if let Some(conn) = live.filter(|conn| !conn.closed.load(Ordering::Acquire)) {
            if conn.stalled() {
                conn.close();
            } else {
                conn.ping();
            }
        }
    }

    /// Starts the reporter when none runs and the backoff allows. Only the
    /// supervisor does, and what asks for the link meanwhile, which may take a
    /// host's runtime a while, finds it down rather than wait.
    fn ensure_conn(self: &Arc<Self>, links: &Arc<Links>, runtime: &Runtime) {
        let live = self.conn.lock().unwrap().clone();
        if live.is_some_and(|conn| !conn.closed.load(Ordering::Acquire))
            || !self.retry.lock().unwrap().ready()
        {
            return;
        }
        match spawn(runtime, &self.sandbox.container) {
            Ok((conn, stdout)) => {
                *self.conn.lock().unwrap() = Some(conn.clone());
                let (link, links) = (self.clone(), links.clone());
                vendetta_instance::spawn(move || read(link, links, conn, stdout));
            }
            Err(error) => {
                self.backoff();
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
