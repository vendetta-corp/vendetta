//! Exact agent control: the worker's agent, history, schedule, team, and overview methods.

use vendetta_agents::agents::discovery::{self, Agent, Discovered, Monitor, State};

use vendetta_agents::agents::history;

use vendetta_agents::agents::owner::{Owner, Refusal};

use vendetta_agents::agents::transcripts;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use vendetta_agents::terminals::terminal::{Input, LaunchDestination, Pane, Terminal, TerminalRef};

use vendetta_agents::agents::handle::SharedScan;
use vendetta_agents::agents::listed::{MASTER, Stale};
use vendetta_agents::agents::prompts::quits;
pub(crate) use vendetta_protocol::{
    InputBlockReason, conversation_key, process_identity, process_key, serialized_key,
};

#[derive(Clone, PartialEq, Eq, Hash)]
struct Identity {
    boot: String,
    /// The host that shows the agent, empty outside every host.
    server: String,
    pane: String,
    pane_pid: u32,
    pane_start: String,
    pid: u32,
    start: String,
    provider: vendetta_protocol::ProviderId,
    session_id: String,
    executable: std::path::PathBuf,
}

/// A new handle or disappearing discovery result is not proof of process exit.
/// Both keys must name the same provider, and the replacement must be live.
/// Whether the exact process `key` names is proven exited: a host process
/// from another boot, or whose pid no longer runs with its start time; a
/// sandbox's process once its project is no longer a sandbox project (its
/// container went with it). Also whether that is why. Never a peer's.
pub(super) fn process_gone(key: &str) -> Result<(bool, bool)> {
    if let Some((sandbox, _)) = vendetta_protocol::sandbox_identity(key) {
        let state = vendetta_protocol::state_directory();
        let recorded =
            vendetta_people::people::sandboxes::projects::read(&state)?.contains_key(sandbox);
        return Ok((!recorded, !recorded));
    }
    let Some((boot, _, pid, start)) = process_identity(key) else {
        return Ok((false, false));
    };
    Ok((
        boot != vendetta_ui_common::process::boot_id() || history::process_exited(pid, start),
        false,
    ))
}

pub(super) fn replaced_process_exited(previous: &str, current: &str) -> bool {
    let Some((old_boot, old_provider, old_pid, old_start)) = process_identity(previous) else {
        return false;
    };
    let Some((boot, provider, pid, start)) = process_identity(current) else {
        return false;
    };
    let valid_boot = |value: &str| {
        value.len() == 36
            && value.bytes().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
                }
            })
    };
    previous != current
        && old_provider == provider
        && valid_boot(old_boot)
        && boot == vendetta_ui_common::process::boot_id()
        && discovery::process_start(pid) == start
        && (old_boot != boot || history::process_exited(old_pid, old_start))
}

#[derive(Clone, PartialEq, Eq)]
struct SessionIdentity {
    server: String,
    session_id: String,
}

struct TmuxSession {
    id: String,
    tmux_session_id: String,
    tmux_session_name: String,
    cwd: String,
    attached_clients: u32,
    server: String,
    activity: u64,
}

impl TmuxSession {
    /// As `list_tmux_sessions` shows it.
    fn shown(self) -> vendetta_protocol::rpc::agents::TmuxSession {
        vendetta_protocol::rpc::agents::TmuxSession {
            id: self.id,
            tmux_session_id: self.tmux_session_id,
            tmux_session_name: self.tmux_session_name,
            cwd: self.cwd,
            attached_clients: self.attached_clients,
        }
    }
}

/// How long an overview peek's missing transcript goes unsearched.
const PEEK_RETRY: std::time::Duration = std::time::Duration::from_secs(30);
/// How long a stop waits for the signalled agent to exit before it reports an
/// unconfirmed exit; `VENDETTA_TEST_CLOSE_EXIT_MS` in a test.
const CLOSE_EXIT: std::time::Duration = std::time::Duration::from_secs(5);

/// A history entry's process (boot, provider, pid, start) and conversation.
type ArchiveKey = ((String, String, u32, String), String);

/// A snapshot as it was taken.
struct Scan {
    at: std::time::Instant,
    server: String,
    panes: Vec<Pane>,
    /// The agents no pane holds.
    unplaced: Vec<Discovered>,
    /// The process table it read.
    processes: std::sync::Arc<HashMap<u32, (u32, String)>>,
    /// The [`SCANS`] generation it was taken in.
    generation: u64,
    /// The [`LAUNCHES`] generation it was taken in.
    launches: u64,
}

/// How old a scan a read reuses may be: the worker's watcher scans each
/// agent scan interval while anyone listens, so its newest scan serves, and
/// a read scans only when none is current. What changes agents makes the
/// scans before it stale at once ([`invalidate_scans`]), so a just-launched
/// agent shows in the next read.
fn recent_read() -> std::time::Duration {
    crate::control::server::agent_scan() + std::time::Duration::from_millis(250)
}

vendetta_instance::instance_local! {
    /// Each launch, resume, create, or stop through the worker, and each change
    /// the watcher sees to agents' status records, names, teams, mutes, kept
    /// conversations, or project files, starts a new generation: no read reuses
    /// a scan of an earlier one.
    static SCANS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
}

vendetta_instance::instance_local! {
    /// Each launch, resume, create, or stop through the worker starts a new
    /// generation: a relayed read ([`RELAYED_READ`]) never reuses a scan from
    /// before one, so an agent the worker just started is listed.
    static LAUNCHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
}

fn scan_generation() -> u64 {
    SCANS.load(std::sync::atomic::Ordering::Acquire)
}

fn launch_generation() -> u64 {
    LAUNCHES.load(std::sync::atomic::Ordering::Acquire)
}

/// Makes every scan taken so far stale for reads.
pub(crate) fn invalidate_scans() {
    SCANS.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}

/// [`invalidate_scans`], for a launch or stop through the worker: stale for
/// relayed reads too.
pub(crate) fn agents_launched() {
    LAUNCHES.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    invalidate_scans();
}

/// How old a scan the coordinator's link reads on may be, whatever status,
/// name, or team changed since: other workers' apps read this one's agents
/// through it as each of their transcripts changes, and while agents work
/// some status changes nearly every scan. The agent read is checked freshly
/// as it is read; only a launch or stop through the worker makes it stale.
const RELAYED_READ: std::time::Duration = std::time::Duration::from_secs(1);

/// The methods that start, resume, or end agents: each makes the scans
/// before it stale once it returns.
const CHANGES_AGENTS: &[&str] = &[
    "create_agent",
    "resume_agent",
    "close_agent",
    "kill_agent",
    "restart_agent",
    "close_idle_agent",
    "delete_agent",
    "delete_selection",
    "start_declared",
    "adopt_declared",
    "start_master",
    "confirm_master_start",
    "open_project",
    "process_gone",
    "process_replaced",
];

/// The reads a connection serves on a recent scan ([`Control::read`]):
/// they change nothing, and each checks again freshly what it then reads
/// of one agent. Writes, waits for an agent to appear, and `read_agent`,
/// which says whether an agent takes input now, scan afresh.
pub(crate) fn reads_recent_scan(method: &str) -> bool {
    matches!(
        method,
        "list_agents"
            | "list_history"
            | "list_projects"
            | "list_sandboxes"
            | "agent_info"
            | "overview"
            | "teams"
            | "people_overview"
            | "idle_agent_status"
            | "project_colors"
            | "read_agent_history"
            | "read_agent_messages"
            | "read_agent_progress"
            | "read_agent_todos"
            | "read_agent_question"
            | "read_agent_approval"
            | "read_agent_dialog"
            | "read_agent_page"
    )
}

/// The worker's newest scan ([`SharedScan`]): a read on another connection
/// reuses it while it is younger than [`recent_read`], so the subscribers an
/// `agents` event wakes list the scan that published it instead of each
/// scanning again. Writes never read it.
trait Scans {
    fn offer(&self, scan: &Arc<Scan>);
    fn latest(&self) -> Option<Arc<Scan>>;
}

impl Scans for SharedScan {
    fn offer(&self, scan: &Arc<Scan>) {
        let mut latest = self.0.lock().unwrap();
        let held = latest.clone().and_then(|held| held.downcast::<Scan>().ok());
        if held.is_none_or(|held| held.at < scan.at) {
            *latest = Some(scan.clone());
        }
    }

    fn latest(&self) -> Option<Arc<Scan>> {
        self.0.lock().unwrap().clone()?.downcast::<Scan>().ok()
    }
}
pub(crate) struct Control {
    terminals: Arc<vendetta_agents::terminals::terminal::Terminals>,
    monitor: Monitor,
    /// Agents of the last snapshot that no pane holds.
    unplaced: Vec<Discovered>,
    /// The last snapshot, for [`Self::resolve_recent`].
    recent: Option<Arc<Scan>>,
    /// Where this connection's scans go for the worker's other connections.
    shared: Option<SharedScan>,
    /// Whether this connection's reads take the worker's newer scans.
    adopts: bool,
    /// When [`Self::forget_scan`] last ran: no older scan is taken.
    forgotten: Option<std::time::Instant>,
    /// Set by [`Self::one_scan`]: snapshots since then are reused.
    scope: Option<std::time::Instant>,
    agents: HashMap<String, Identity>,
    /// Each agent's handle by its identity: [`Self::agents`] the other way.
    agent_ids: HashMap<Identity, String>,
    tmux_sessions: HashMap<String, SessionIdentity>,
    archives: HashMap<String, history::Entry>,
    /// Each archive's handle by its process and conversation.
    archive_ids: HashMap<ArchiveKey, String>,
    transcript_paths: HashMap<String, PathBuf>,
    /// The overview's peeks at live agents' transcripts by agent handle, or
    /// when one was last not found.
    peeks: HashMap<String, Result<transcripts::Peek, std::time::Instant>>,
    resumed: std::collections::HashSet<String>,
    next: u64,
    namespace: String,
    supervised: Option<std::sync::Arc<dyn Fn() -> bool + std::marker::Send + Sync>>,
    /// Whether the supervised caller relays the owner's own decisions
    /// (`approves_secrets`: the app, Telegram, Discord), checked per call.
    relays_owner: Option<std::sync::Arc<dyn Fn() -> bool + std::marker::Send + Sync>>,
    /// Who the owner is on this control (`vendetta_agents::agents::owner`).
    owner: Option<Owner>,
    /// The connected process, for a socket client.
    peer: Option<u32>,
    /// The worker's manager relay, whose team updates keep a turn quiet.
    relay: bool,
    /// Where accepted prompts are tracked until read or dropped.
    prompts: Option<std::sync::Arc<std::sync::Mutex<vendetta_agents::agents::prompts::Prompts>>>,
    /// What Vendetta sends in its own name (a brief, a team change or
    /// update), while it sends it.
    sending_as: Option<vendetta_agents::agents::prompts::Origin>,
    /// The manager the worker's reconciler starts an agent for.
    creating_for: Option<String>,
    /// How what Vendetta sends in its own name names its session.
    naming: Option<vendetta_harness::native::Naming>,
    /// This connection's handles for sandbox agents and entries.
    sandbox_handles: vendetta_people::people::sandboxes::route::Handles,
    /// How deep in its own calls this control is: only a caller's own call,
    /// at depth 0, reaches sandboxes; the host's calls for it stay local.
    depth: u32,
    /// Never reach sandboxes: the worker's relay and auto-delete, whose
    /// sandboxes run their own.
    local_only: bool,
    /// See [`Self::sandbox_link`].
    sandbox_link: bool,
    /// The person another worker's link speaks for, while it sends a prompt
    /// across a share: every prompt it sends is theirs.
    person: Option<vendetta_agents::agents::prompts::Origin>,
    /// This connection's handles for what other people share.
    peer_handles: vendetta_people::people::peers::route::Handles,
    /// Handles for other workers' agents and entries, through the coordinator.
    fleet_handles: crate::worker::fleet::Handles,
    /// Never reach other people: a link's own control, which answers them.
    without_peers: bool,
    /// The coordinator's link: other workers' calls, answered with this
    /// worker's own entries only, never the fleet's it got back.
    coordinator_link: bool,
    /// Lists only sandboxes' agents and conversations, never this host's:
    /// a person's link, whose shares are sandbox projects alone, so no
    /// listing it makes needs a scan of `/proc` or the terminals.
    sandboxes_only: bool,
}

/// How one prompt names the conversation it goes to.
struct Named {
    conversation: String,
    naming: vendetta_harness::native::Naming,
    /// The manager waited for this prompt to name it.
    waited: bool,
}

/// An image as sent, checked to be the type it says.
pub(crate) fn decode_image(mime_type: &str, data: &str) -> Result<vendetta_media::Image> {
    let decoded = vendetta_media::Image::from_bytes(base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        data,
    )?)?;
    ensure!(
        decoded.mime() == mime_type,
        "Image type does not match its bytes"
    );
    Ok(decoded)
}

/// Who may say they sent a prompt in the owner's place, and what they may
/// call themselves: a schedule or dictation, a short single-line name.
fn claimed_origin(origin: &vendetta_agents::agents::prompts::Origin) -> Result<()> {
    use vendetta_agents::agents::prompts::OriginKind;
    ensure!(
        matches!(origin.kind, OriginKind::Schedule | OriginKind::Dictation)
            && origin.conversation_key.is_none()
            && origin
                .name
                .as_ref()
                .is_none_or(|name| name.len() <= 256 && !name.chars().any(char::is_control)),
        "A prompt's origin is a schedule or dictation, with a short name"
    );
    Ok(())
}

/// The most agents one team call names.
const MAX_TEAM_CALL: usize = 64;
/// How long a new manager has to take its brief.
const BRIEF_TIMEOUT: Duration = Duration::from_secs(30);
/// How long `create_agent` waits for a new agent to take its first message
/// before it holds it (`VENDETTA_TEST_FIRST_PROMPT_MS`).
const FIRST_PROMPT_WAIT: Duration = Duration::from_secs(30);
/// How often a held first message's or brief's agent is looked at.
const HELD_CHECK: Duration = Duration::from_secs(1);

/// What became of a new agent's first message, or a new manager's brief,
/// at its launch.
pub(super) enum Handoff {
    Sent,
    /// Still starting: held, and sent once it takes input.
    Held,
    NotSent(String),
}

/// Ends a hold in `held.json` when its thread ends, however it ends.
struct Ended(u64);

impl Drop for Ended {
    fn drop(&mut self) {
        vendetta_agents::agents::held::end(self.0);
    }
}

/// A new manager's brief, held until it takes input.
struct HeldBrief {
    /// Its process key, which tells whether it still runs.
    started: String,
    /// Its team's key: the process key, then the conversation's.
    key: String,
    /// Its server key and pane.
    at: (String, String),
    project: String,
    members: Vec<String>,
    task: Option<String>,
}

/// A launch's server key and pane, where its agent is listed.
/// `pid` and its ancestors up to init, as a process table holds them, read
/// now: the few reads a walk up from a caller needs, not the whole table
/// (~2,300 opens on the owner's host).
pub(crate) fn ancestors(pid: u32) -> HashMap<u32, (u32, String)> {
    let mut chain = HashMap::new();
    let mut current = pid;
    for _ in 0..128 {
        let Some((parent, name)) = vendetta_protocol::process::info(current) else {
            break;
        };
        chain.insert(current, (parent, name));
        if parent == 0 || parent == current {
            break;
        }
        current = parent;
    }
    chain
}

fn launch_pane(receipt: &vendetta_agents::terminals::terminal::LaunchReceipt) -> (String, String) {
    let location = receipt.location();
    let pane = location
        .target
        .rsplit_once('.')
        .map(|(_, pane)| pane.to_owned())
        .unwrap_or_default();
    (location.server.clone(), pane)
}

/// Every live agent and history entry in `list_agents` and `list_history` results.
fn listings<'a>(live: &'a Value, history: &'a Value) -> Vec<&'a Value> {
    live["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(history["entries"].as_array().into_iter().flatten())
        .collect()
}

/// The first of `keys` neither the live agents nor the history has. One they
/// have whose state reads `unknown` (its process restarted, its status not
/// yet heard) is known by its conversation all the same.
fn unlisted<'a>(keys: &'a [String], live: &Value, history: &Value) -> Option<&'a String> {
    let listed = listings(live, history);
    keys.iter().find(|key| {
        !listed
            .iter()
            .any(|value| value["conversation_key"] == key.as_str())
    })
}

/// Each conversation as a manager's brief lists it, from `list_agents` and
/// `list_history` results; `unknown` when neither has it.
fn known(
    keys: &[String],
    live: &Value,
    history: &Value,
) -> Vec<vendetta_agents::agents::teams::Listed> {
    let known = listings(live, history);
    keys.iter()
        .map(|key| {
            let found = known
                .iter()
                .find(|value| value["conversation_key"] == key.as_str());
            let text = |name: &str| {
                found
                    .and_then(|found| found[name].as_str())
                    .unwrap_or_default()
                    .to_owned()
            };
            vendetta_agents::agents::teams::Listed {
                key: key.clone(),
                title: text("title"),
                project: text("project"),
                provider: text("provider"),
                state: match found {
                    None => "unknown".into(),
                    Some(found) if found["exited"] == true => "exited".into(),
                    Some(_) => text("state"),
                },
                muted: found.is_some_and(|found| found["muted"] == true),
            }
        })
        .collect()
}

/// The conversation key of the one entry whose conversation or process key
/// is `key`: `None` when none is, an error when several conversations are.
fn conversation_of(key: &str, entries: &Value) -> Option<Result<String>> {
    let mut found: Vec<&str> = entries
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["conversation_key"] == key || entry["process_key"] == key)
        .filter_map(|entry| entry["conversation_key"].as_str())
        .filter(|conversation| !conversation.is_empty())
        .collect();
    found.sort_unstable();
    found.dedup();
    match found.as_slice() {
        [] => None,
        [one] => Some(Ok((*one).to_owned())),
        _ => Some(Err(anyhow::anyhow!(
            "{key} names {} conversations; name one by its conversation_key",
            found.len()
        ))),
    }
}

/// An agent's or a history entry's place in a team, by its conversation,
/// and whether it is muted or kept.
fn place(
    teams: &vendetta_agents::agents::teams::Teams,
    mutes: &vendetta_agents::agents::mutes::Mutes,
    kept: &vendetta_agents::agents::kept::Kept,
    value: &mut Value,
) {
    let key = value["conversation_key"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let process = value["process_key"].as_str().unwrap_or_default().to_owned();
    let muted = vendetta_agents::agents::mutes::muted(mutes, &key, &process);
    value["manager"] = json!(teams.is_manager(&key));
    value["managers"] = json!(teams.managers_of(&key));
    value["muted"] = json!(muted);
    value["kept"] = json!(vendetta_agents::agents::kept::is_kept(kept, &key, &process));
}

/// The longest display name `create_agent` passes to a harness at launch.
const MAX_AGENT_NAME: usize = 80;

/// Launch arguments that give a new conversation its display name up front,
/// from a harness that takes one at launch; one that takes none is named in
/// the names store once it starts (`create_agent`).
fn name_arguments(provider: &str, name: Option<&str>) -> Result<Vec<String>> {
    let Some(name) = name else {
        return Ok(Vec::new());
    };
    ensure!(
        !name.trim().is_empty()
            && name.trim() == name
            && name.chars().count() <= MAX_AGENT_NAME
            && !name.chars().any(char::is_control),
        "name must be 1 to {MAX_AGENT_NAME} characters on one line"
    );
    if !vendetta_agents::agents::harness::capabilities(provider).names_at_launch {
        return Ok(Vec::new());
    }
    vendetta_agents::agents::harnesses::name_arguments(provider, name)
}

impl Control {
    pub(crate) fn new(terminals: Arc<vendetta_agents::terminals::terminal::Terminals>) -> Self {
        let namespace = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        Self {
            terminals,
            monitor: Monitor::default(),
            unplaced: Vec::new(),
            recent: None,
            shared: None,
            adopts: false,
            forgotten: None,
            scope: None,
            agents: HashMap::new(),
            agent_ids: HashMap::new(),
            tmux_sessions: HashMap::new(),
            archives: HashMap::new(),
            archive_ids: HashMap::new(),
            transcript_paths: HashMap::new(),
            peeks: HashMap::new(),
            resumed: std::collections::HashSet::new(),
            next: 0,
            namespace,
            supervised: None,
            relays_owner: None,
            owner: None,
            peer: None,
            relay: false,
            prompts: vendetta_agents::agents::prompts::installed(),
            sending_as: None,
            creating_for: None,
            naming: None,
            sandbox_handles: Default::default(),
            depth: 0,
            local_only: false,
            sandbox_link: false,
            person: None,
            peer_handles: Default::default(),
            fleet_handles: Default::default(),
            without_peers: false,
            coordinator_link: false,
            sandboxes_only: false,
        }
    }

    /// Offer this connection's scans to the worker's other connections, and
    /// let its reads reuse theirs.
    pub(crate) fn sharing_scans(mut self, shared: SharedScan) -> Self {
        self.shared = Some(shared);
        self.adopts = true;
        self
    }

    /// Offer this control's scans without reusing others': the watcher,
    /// whose every scan must see the moment it runs.
    pub(super) fn publishing_scans(mut self, shared: SharedScan) -> Self {
        self.shared = Some(shared);
        self
    }

    /// Runs a read on the newest current scan of the last [`recent_read`],
    /// this connection's or the worker's, or on one fresh scan. Never for a
    /// write.
    pub(crate) fn read<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> T {
        self.one_scan(recent_read(), read)
    }

    /// Keeps this control to the host's own agents.
    pub(crate) fn local_only(mut self) -> Self {
        self.local_only = true;
        self
    }

    /// The origin a prompt this caller sends a sandbox's agent has: checked
    /// and decided here, as for the host's own agents (`send_message`): a
    /// worker relaying over the coordinator's link, or a sandbox's host,
    /// decided it; anyone else may only claim a schedule or dictation.
    pub(crate) fn origin_for_sandbox(&mut self, claimed: Option<Value>) -> Result<Value> {
        let claimed = match claimed.filter(|claim| !claim.is_null()) {
            Some(claim) => {
                let origin: vendetta_agents::agents::prompts::Origin =
                    serde_json::from_value(claim)?;
                if !self.relays_decided_origins() {
                    claimed_origin(&origin)?;
                }
                Some(origin)
            }
            None => None,
        };
        Ok(serde_json::to_value(self.prompt_origin(claimed))?)
    }

    /// Whether the caller decided the origin of each prompt it relays: a
    /// sandbox's host over its link, or another worker over the coordinator's.
    pub(crate) fn relays_decided_origins(&self) -> bool {
        self.sandbox_link || self.coordinator_link
    }

    /// This connection is a sandbox's link from its host, which decided
    /// the origin of each prompt it sends.
    /// Whether this connection is the coordinator's link into this worker.
    pub(crate) fn is_coordinator_link(&self) -> bool {
        self.coordinator_link
    }

    pub(super) fn coordinator_link(mut self, link: bool) -> Self {
        // A worker that relays a prompt here decided its origin, as a
        // sandbox's host does; nothing else of a sandbox's link is this one's.
        self.coordinator_link = link;
        self.without_peers |= link;
        self
    }

    pub(super) fn sandbox_link(mut self, link: bool) -> Self {
        self.sandbox_link = link;
        self
    }

    /// Who the prompts this control sends from now on come from: a person
    /// across a share, as the link's uid names them; `None` again after.
    pub(crate) fn speak_for(&mut self, person: Option<vendetta_agents::agents::prompts::Origin>) {
        self.person = person;
    }

    /// The owner, or the worker itself on an in-process control: what a
    /// change the worker also makes on its own needs from a socket peer.
    pub(crate) fn require_owner_or_worker(&self, name: &str) -> Result<()> {
        if self.peer.is_none() {
            return Ok(());
        }
        self.require_owner(name)
    }

    /// The worker's own control, in process: no socket peer calls through it.
    pub(crate) fn worker_caller(&self) -> bool {
        self.peer.is_none()
    }

    pub(crate) fn supervised_caller(&self) -> bool {
        self.supervised.as_ref().is_some_and(|check| check())
    }

    /// Whether an agent makes this call: a socket peer no supervised plugin
    /// is, that a listed agent runs. Refused as the owner does not make one.
    pub(crate) fn agent_caller(&mut self) -> bool {
        self.peer.is_some() && !self.supervised_caller() && self.launcher().is_some()
    }

    pub(crate) fn sandbox_handles(&self) -> &vendetta_people::people::sandboxes::route::Handles {
        &self.sandbox_handles
    }

    pub(crate) fn sandbox_handle(
        &mut self,
        target: vendetta_people::people::sandboxes::route::Target,
    ) -> String {
        let namespace = self.namespace.clone();
        self.sandbox_handles.handle(&namespace, target)
    }

    pub(crate) fn peer_handle(
        &mut self,
        target: vendetta_people::people::peers::route::Target,
    ) -> String {
        let namespace = self.namespace.clone();
        self.peer_handles.handle(&namespace, target)
    }

    pub(crate) fn fleet_handle(&mut self, target: crate::worker::fleet::Target) -> String {
        self.fleet_handles.handle("fleet", target)
    }

    pub(crate) fn fleet_target(&self, id: &str) -> Option<crate::worker::fleet::Target> {
        self.fleet_handles.get(id).cloned()
    }

    pub(crate) fn peer_handles(&self) -> &vendetta_people::people::peers::route::Handles {
        &self.peer_handles
    }

    /// Keeps this control to this person's own agents and sandboxes: a link's
    /// control, which answers other people and never reaches them.
    pub(crate) fn without_peers(mut self) -> Self {
        self.without_peers = true;
        self
    }

    /// See [`Self::sandboxes_only`]'s field: listings leave out this host's
    /// own agents, conversations, and panes.
    pub(crate) fn sandboxes_only(mut self) -> Self {
        self.sandboxes_only = true;
        self
    }

    /// Whether listings leave out this host's own agents and panes.
    pub(crate) fn is_sandboxes_only(&self) -> bool {
        self.sandboxes_only
    }

    /// The host's panes, from this call's scan.
    pub(crate) fn host_panes(&mut self) -> Result<Vec<Pane>> {
        Ok(self.snapshot()?.1)
    }

    /// The process table of this control's newest scan: pid to parent and name.
    pub(crate) fn scanned_processes(&self) -> Option<std::sync::Arc<HashMap<u32, (u32, String)>>> {
        self.recent.as_ref().map(|scan| scan.processes.clone())
    }

    /// See [`vendetta_agents::agents::discovery::Monitor::reuse_table`]: for the
    /// watcher's passes that a changed status record alone asked for.
    pub(crate) fn reuse_process_table(&mut self, within: Option<std::time::Duration>) {
        self.monitor.reuse_table(within);
    }

    /// Lets go of what only serves reads in the next moments, the last scan,
    /// its process table, and the panes kept with it, once the connection
    /// has been idle past every window that reuses them.
    pub(crate) fn release_idle(&mut self) {
        if self.scope.is_none() {
            self.recent = None;
        }
        self.monitor.forget_table();
        self.terminals.forget_old_panes();
    }

    /// The next scan reads the host afresh.
    pub(crate) fn forget_scan(&mut self) {
        self.recent = None;
        self.scope = None;
        self.forgotten = Some(std::time::Instant::now());
    }

    pub(crate) fn server_key(&self) -> Result<String> {
        self.terminals.server_key()
    }

    /// Opens a pane in `project`'s Agents window running `command`: a
    /// sandbox's attach pane, which runs no agent of the host's.
    pub(crate) fn place_attach(&self, cwd: &str, project: &str, command: &[&str]) -> Result<()> {
        self.terminals
            .place(
                cwd,
                vendetta_agents::terminals::terminal::LaunchDestination::New { name: project },
                command,
            )
            .map(drop)
    }

    pub(crate) fn carry_out_deletion(
        &self,
        plan: &vendetta_agents::agents::deletion::Deletion,
    ) -> Result<()> {
        vendetta_agents::agents::deletion::carry_out(plan, &self.terminals, self.caller())
    }

    /// Let plugin processes supervised by this worker use the plugin-only
    /// methods. The control server supplies a check of the kernel-verified peer
    /// that runs on every call, so a recycled pid is never trusted.
    pub(crate) fn supervised(
        mut self,
        check: impl Fn() -> bool + std::marker::Send + Sync + 'static,
    ) -> Self {
        self.supervised = Some(std::sync::Arc::new(check));
        self
    }

    /// Which supervised callers relay the owner's own decisions, checked
    /// on every call as `supervised` is.
    pub(crate) fn relays_owner(
        mut self,
        check: impl Fn() -> bool + std::marker::Send + Sync + 'static,
    ) -> Self {
        self.relays_owner = Some(std::sync::Arc::new(check));
        self
    }

    /// Who the owner is on this control: always (a link that checked
    /// already), or as its connection's gate decides.
    pub(crate) fn owner(mut self, owner: Owner) -> Self {
        self.owner = Some(owner);
        self
    }

    /// The worker's manager relay: its prompts leave a quiet turn quiet.
    pub(crate) fn for_relay(mut self) -> Self {
        self.relay = true;
        self
    }

    /// Someone other than the relay prompted this agent: its turn is not quiet.
    fn prompted(&self, id: &str) {
        if !self.relay
            && let Ok((_, _, conversation, _)) = self.message_target(id)
        {
            vendetta_agents::agents::relay::end_quiet(&conversation);
        }
    }

    /// The process on the other end of a socket connection.
    pub(crate) fn peer(mut self, pid: u32) -> Self {
        self.peer = Some(pid);
        self
    }

    /// Track what becomes of the prompts `send_message` accepts.
    pub(crate) fn prompts(
        mut self,
        prompts: std::sync::Arc<std::sync::Mutex<vendetta_agents::agents::prompts::Prompts>>,
    ) -> Self {
        self.prompts = Some(prompts);
        self
    }

    /// The agent an accepted prompt went to.
    fn prompt_target(&self, id: &str) -> Option<vendetta_agents::agents::prompts::Target> {
        let identity = self.agents.get(id)?;
        Some(vendetta_agents::agents::prompts::Target {
            boot: identity.boot.clone(),
            provider: identity.provider.clone(),
            pid: identity.pid,
            start: identity.start.clone(),
            session_id: identity.session_id.clone(),
            conversation_key: conversation_key(
                &identity.boot,
                &identity.provider,
                identity.pid,
                &identity.start,
                &identity.session_id,
            ),
        })
    }

    /// Records an accepted prompt and who sent it; one whose delivery is
    /// followed adds its id and delivery to its receipt. A control with no
    /// prompts of its own (the scheduler's) tells the worker who sent it.
    fn track_prompt(
        &self,
        receipt: &mut vendetta_protocol::rpc::conversation::Sent,
        sent: Option<(
            vendetta_agents::agents::prompts::Target,
            vendetta_agents::agents::prompts::Origin,
        )>,
        text: &str,
        delivery: vendetta_agents::agents::prompts::Delivery,
        watch: Option<vendetta_agents::agents::prompts::Watch>,
    ) {
        let Some((target, origin)) = sent else {
            return;
        };
        let Some(prompts) = &self.prompts else {
            if origin.kind != vendetta_agents::agents::prompts::OriginKind::Owner {
                vendetta_agents::agents::prompts::record_elsewhere(
                    &target.conversation_key,
                    text,
                    &origin,
                );
            }
            return;
        };
        let followed =
            delivery != vendetta_agents::agents::prompts::Delivery::Waiting || watch.is_some();
        let id = prompts.lock().unwrap().track(
            target,
            followed.then_some(delivery),
            watch,
            origin,
            text,
            chrono::Utc::now().timestamp_millis(),
        );
        if followed {
            receipt.prompt = Some(id);
            receipt.delivery = Some(delivery);
        }
    }

    /// Who is sending a prompt: Vendetta in its own name, else an agent
    /// asking for itself, else the schedule or dictation the caller says it
    /// is, else the owner.
    fn prompt_origin(
        &mut self,
        claimed: Option<vendetta_agents::agents::prompts::Origin>,
    ) -> vendetta_agents::agents::prompts::Origin {
        use vendetta_agents::agents::prompts::{Origin, OriginKind};
        if let Some(origin) = &self.person {
            return origin.clone();
        }
        if let Some(origin) = &self.sending_as {
            return origin.clone();
        }
        // An in-process control's caller is the worker itself.
        if self.peer.is_some()
            && !self.supervised_caller()
            && let Some(key) = self.launcher()
        {
            let name = self
                .call("list_agents", json!({}))
                .ok()
                .and_then(|listing| {
                    listing["agents"]
                        .as_array()?
                        .iter()
                        .find(|agent| agent["conversation_key"] == key.as_str())
                        .and_then(|agent| agent["title"].as_str().map(str::to_owned))
                })
                .filter(|title| !title.is_empty());
            return Origin {
                kind: OriginKind::Agent,
                conversation_key: Some(key),
                name,
                via: None,
            };
        }
        claimed.unwrap_or_else(Origin::owner)
    }

    /// The process asking: the socket peer, or this process when in-process.
    /// Guards against an agent controlling itself walk its ancestors.
    fn caller(&self) -> u32 {
        self.peer.unwrap_or_else(std::process::id)
    }

    /// Supervised plugins and the owner (rules 1 and 2), or why not.
    pub(crate) fn owner_check(&self) -> Result<(), Refusal> {
        if self.supervised_caller() {
            return Ok(());
        }
        match &self.owner {
            Some(Owner::Always) => Ok(()),
            Some(Owner::Gate(gate)) => gate.owner(&self.terminals),
            None => Err(Refusal::Worker),
        }
    }

    /// The owner's terminal alone (rules 1 and 2), no plugin let through:
    /// what reads every vault needs (docs/protocol.md, "Secrets").
    pub(crate) fn terminal_owner_check(&self) -> Result<(), Refusal> {
        match &self.owner {
            Some(Owner::Always) => Ok(()),
            Some(Owner::Gate(gate)) => gate.owner(&self.terminals),
            None => Err(Refusal::Worker),
        }
    }

    /// Supervised plugins and callers no agent of this worker's runs (rule 1
    /// alone), or why not: what reads and desktop focus need.
    pub(crate) fn not_agent_check(&self) -> Result<(), Refusal> {
        if self.supervised_caller() {
            return Ok(());
        }
        match &self.owner {
            Some(Owner::Always) => Ok(()),
            Some(Owner::Gate(gate)) => gate.not_agent(),
            None => Err(Refusal::Worker),
        }
    }

    /// The schedule worker of this state directory, as its own record says,
    /// run by no agent: it records who sent the prompts it submits.
    pub(crate) fn scheduler_caller(&self) -> bool {
        matches!(&self.owner, Some(Owner::Gate(gate)) if gate.not_agent().is_ok() && gate.scheduler())
    }

    fn is_owner(&self) -> bool {
        self.owner_check().is_ok()
    }

    pub(crate) fn require_owner(&self, name: &str) -> Result<()> {
        self.owner_check().map_err(|why| {
            anyhow::anyhow!(
                "owner_only: {name} is only for the owner and plugins this worker supervises: {why}"
            )
        })
    }

    /// The owner deciding: at their terminal, or through a plugin that relays
    /// their decisions (the app, Telegram, Discord); any other supervised
    /// plugin is refused, so one an agent adds can't decide for them.
    pub(crate) fn require_owner_decision(&self, name: &str) -> Result<()> {
        if self.supervised_caller() {
            ensure!(
                self.relays_owner.as_ref().is_some_and(|check| check()),
                "owner_only: {name} is the owner's: decide it in the Vendetta app or at your terminal"
            );
            return Ok(());
        }
        self.require_owner(name)
    }

    /// The owner deciding, as [`Self::require_owner_decision`], or an agent
    /// of this worker's calling `name` in their place, as `[owner]
    /// agents_may` lets it once confirmed: told in the log and its chat.
    pub(crate) fn require_owner_or_delegated(&mut self, name: &str) -> Result<()> {
        let refused = match self.require_owner_decision(name) {
            Ok(()) => return Ok(()),
            Err(refused) => refused,
        };
        if self.delegated(name) {
            return Ok(());
        }
        Err(refused)
    }

    /// Whether the caller is an agent the owner lets call `name` in their
    /// place; when it is, the call is logged and noted in its chat.
    pub(crate) fn delegated(&mut self, name: &str) -> bool {
        if self.supervised_caller() || !super::delegated::allows(name) {
            return false;
        }
        let Some(agent) = self.calling_agent() else {
            return false;
        };
        let key = agent["conversation_key"].as_str().unwrap_or_default();
        if key.is_empty() {
            return false;
        }
        let title = agent["title"]
            .as_str()
            .filter(|t| !t.is_empty())
            .unwrap_or("an agent");
        eprintln!(
            "Owner: {title} ({key}) called {name} in the owner's place, as [owner] agents_may lets it"
        );
        vendetta_agents::agents::annotations::worker_note(
            key,
            &format!("Called {name} in your place, as [owner] agents_may lets agents"),
        );
        true
    }

    pub(crate) fn require_not_agent(&self, name: &str) -> Result<()> {
        self.not_agent_check()
            .map_err(|why| anyhow::anyhow!("{name} is not for agents: {why}"))
    }

    /// A kept conversation is deleted only by the owner: at their terminal,
    /// or through a plugin that relays their decisions (the app, Telegram,
    /// Discord). Any other supervised plugin is refused.
    fn require_kept_deletion(
        &self,
        name: &str,
        plan: &vendetta_agents::agents::deletion::Deletion,
    ) -> Result<()> {
        if !self.supervised_caller() || self.relays_owner.as_ref().is_some_and(|check| check()) {
            return Ok(());
        }
        ensure!(
            !vendetta_agents::agents::deletion::holds_kept(plan)?,
            "owner_only: {name}: the owner keeps this conversation; only they delete it, \
             from the chooser or the Vendetta app, Telegram, or Discord"
        );
        Ok(())
    }

    fn require_supervised(&self, name: &str) -> Result<()> {
        ensure!(
            self.supervised.as_ref().is_some_and(|check| check()),
            "{name} is only available to plugins supervised by this worker"
        );
        Ok(())
    }

    fn snapshot(&mut self) -> Result<(String, Vec<Pane>)> {
        // Within one read that opened a scope, every listing it composes is
        // of the same moment.
        if let (Some(since), Some(scan)) = (self.scope, &self.recent)
            && scan.at >= since
        {
            self.unplaced = scan.unplaced.clone();
            return Ok((scan.server.clone(), scan.panes.clone()));
        }
        // Of the generation it starts in: a change while it runs makes it stale.
        let (generation, launches) = (scan_generation(), launch_generation());
        let server = self.terminals.server_key()?;
        let mut panes = self.terminals.panes()?;
        self.unplaced = self.monitor.refresh(&mut panes);
        self.terminals.observe_master_start(&server, &panes);
        let master = self.master_project();
        for pane in &mut panes {
            vendetta_agents::agents::screen_prompts::apply(pane, &*self.terminals);
            let project = pane.project().to_owned();
            for agent in &mut pane.agents {
                if vendetta_agents::agents::master_start::is_master(master, &project, &agent.cwd) {
                    agent.title = MASTER.into();
                }
            }
        }
        let scan = Arc::new(Scan {
            at: std::time::Instant::now(),
            server: server.clone(),
            panes: panes.clone(),
            unplaced: self.unplaced.clone(),
            processes: self.monitor.processes(),
            generation,
            launches,
        });
        if let Some(shared) = &self.shared {
            shared.offer(&scan);
        }
        self.recent = Some(scan);
        Ok((server, panes))
    }

    /// The project that holds the Master on this tmux server, if one does.
    pub(crate) fn master_project(&self) -> Option<&'static str> {
        vendetta_agents::agents::master_start::project(self.terminals.socket())
            .ok()
            .flatten()
    }

    /// Whether a conversation key names the Master or one of its past
    /// conversations.
    fn master_conversation(&mut self, key: &str) -> Result<bool> {
        let Some(project) = self.master_project() else {
            return Ok(false);
        };
        let (_, panes) = self.snapshot()?;
        let master = Some(project);
        let live = panes
            .iter()
            .filter(|pane| pane.project() == project)
            .flat_map(|pane| &pane.agents)
            .any(|agent| {
                vendetta_protocol::is_master_directory(&agent.cwd)
                    && vendetta_agents::agents::names::key(
                        &agent.provider,
                        agent.pid,
                        &agent.session_id,
                    ) == key
            });
        let of_master = |entry: &history::Entry| {
            vendetta_agents::agents::master_start::is_master(master, &entry.project, &entry.cwd)
        };
        Ok(live
            || history::refresh(&panes, &self.unplaced, 2000)
                .iter()
                .any(|entry| {
                    of_master(entry)
                        && vendetta_agents::agents::lifecycle::conversation(entry) == key
                })
            || history::recorded(key).iter().any(of_master))
    }

    /// Each conversation as a manager's brief lists it, from the live agents
    /// and the history; refuses one Vendetta does not know.
    fn listed(&mut self, keys: &[String]) -> Result<Vec<vendetta_agents::agents::teams::Listed>> {
        // The live agents and the history of one moment: one scan for both.
        let (live, history) = self.one_moment(|control| -> Result<_> {
            Ok((
                control.listed_with_fleet("list_agents", json!({}))?,
                control.listed_with_fleet("list_history", json!({"limit": 2000}))?,
            ))
        })?;
        if let Some(unknown) = unlisted(keys, &live, &history) {
            bail!("Unknown agent conversation {unknown}");
        }
        Ok(known(keys, &live, &history))
    }

    /// [`Self::check_team_call`] then [`Self::listed`], on one scan.
    fn checked_listed(
        &mut self,
        keys: &[String],
    ) -> Result<Vec<vendetta_agents::agents::teams::Listed>> {
        self.one_moment(|control| {
            control.check_team_call(keys)?;
            control.listed(keys)
        })
    }

    /// Each conversation as a manager's brief lists it; `unknown` when
    /// neither the live agents nor the history has it, or they cannot be read.
    fn known(&mut self, keys: &[String]) -> Vec<vendetta_agents::agents::teams::Listed> {
        let (live, history) = self.one_moment(|control| {
            (
                control
                    .listed_with_fleet("list_agents", json!({}))
                    .unwrap_or_default(),
                control
                    .listed_with_fleet("list_history", json!({"limit": 2000}))
                    .unwrap_or_default(),
            )
        });
        known(keys, &live, &history)
    }

    /// The managers whose teams `key` is in, as a brief names them, and
    /// whether `key` is muted: then its replies reach them, not the owner.
    fn above(&mut self, key: &str) -> Option<(Vec<vendetta_agents::agents::teams::Listed>, bool)> {
        let managers: Vec<String> = vendetta_agents::agents::teams::current()
            .managers_of(key)
            .into_iter()
            .map(str::to_owned)
            .collect();
        if managers.is_empty() {
            return None;
        }
        let muted = vendetta_agents::agents::mutes::current().contains(key);
        Some((self.known(&managers), muted))
    }

    /// Refuses a team call that names too many agents, the same one twice,
    /// or the Master.
    fn check_team_call(&mut self, keys: &[String]) -> Result<()> {
        ensure!(
            keys.len() <= MAX_TEAM_CALL,
            "At most {MAX_TEAM_CALL} agents at once"
        );
        let mut seen = HashSet::new();
        // Every key against one scan, not one each.
        self.one_moment(|control| {
            for key in keys {
                ensure!(seen.insert(key), "An agent is named twice");
                ensure!(
                    !control.master_conversation(key)?,
                    "The Master leads every agent already; it neither manages a team nor joins one"
                );
            }
            Ok(())
        })
    }

    /// Sends a manager `text` as a prompt through the usual guards. `None`
    /// when it took it; else why not. Never retried.
    pub(super) fn tell_manager(&mut self, manager: &str, text: &str) -> Option<String> {
        self.tell(manager, text, false, "Team change", None)
    }

    /// [`tell_manager`] with a new manager's brief, which names the manager
    /// only from the owner's request, if it came with one.
    fn brief(&mut self, manager: &str, text: &str, request: Option<&str>) -> Option<String> {
        let text = &workflows::with_preamble(self, manager, text);
        self.tell(manager, text, false, "Manager brief", request)
    }

    /// Who a `create_agent` starts the agent for: the manager the worker's own
    /// reconciler names, else the calling agent.
    pub(crate) fn creator(&mut self) -> Option<String> {
        self.creating_for.clone().or_else(|| self.launcher())
    }

    /// `method`'s listing with the other workers' entries while linked to a
    /// coordinator, as a client's own call has them, from within another call.
    fn listed_with_fleet(&mut self, method: &str, args: Value) -> Result<Value> {
        match crate::worker::fleet::route(self, method, &args)? {
            Some(listing) => Ok(listing),
            None => self.call(method, args),
        }
    }

    /// The manager this call creates an agent for: the worker's own creation
    /// for it, else the calling agent, which becomes a manager if it was not
    /// one; never the Master, which neither manages nor joins a team.
    pub(crate) fn team_creator(&mut self) -> Option<String> {
        let creator = self.creator();
        self.team_creator_of(creator)
    }

    /// [`Self::team_creator`] of a creator already found.
    pub(crate) fn team_creator_of(&mut self, creator: Option<String>) -> Option<String> {
        let creator = creator?;
        (!self.master_conversation(&creator).unwrap_or(true)).then_some(creator)
    }

    /// The manager `create_agent`'s `managed_by` names, checked: an agent
    /// that may lead a team, which becomes a manager if it was not one, and
    /// a launch shown in its project's Agents tab. Another worker's key
    /// comes from its own route, already checked there.
    pub(crate) fn named_manager(
        &mut self,
        manager: &str,
        placement: vendetta_protocol::rpc::launch::Placement,
    ) -> Result<String> {
        ensure!(
            !manager.is_empty() && !manager.chars().any(char::is_control),
            "managed_by names an agent"
        );
        ensure!(
            placement != vendetta_protocol::rpc::launch::Placement::Terminal,
            "An agent of a team starts in its project's Agents tab, not a terminal window"
        );
        let manager = [manager.to_owned()];
        if self.is_coordinator_link() {
            self.check_team_call(&manager)?;
        } else {
            self.checked_listed(&manager)?;
        }
        let [manager] = manager;
        Ok(manager)
    }

    /// The manager a `create_agent`'s raw `args` starts its agent for: the
    /// one `managed_by` names, checked, else the calling agent's team.
    pub(crate) fn create_manager(&mut self, args: &Value) -> Result<Option<String>> {
        match args.get("managed_by") {
            None | Some(Value::Null) => Ok(self.team_creator()),
            Some(Value::String(named)) => {
                let placement =
                    serde_json::from_value(args["placement"].clone()).unwrap_or_default();
                self.named_manager(named, placement).map(Some)
            }
            Some(_) => bail!("managed_by names an agent"),
        }
    }

    /// Tells `manager`, unless it is `caller`, that `key` joined its team
    /// at its start, on a worker or in a sandbox whose create held the team
    /// change.
    pub(crate) fn tell_new_member(&mut self, manager: &str, key: &str, caller: Option<&str>) {
        if caller == Some(manager) {
            return;
        }
        let change = vendetta_agents::agents::teams::Change::started(manager, key);
        let listed = self.known(&[manager.to_owned(), key.to_owned()]);
        let _ = self.joined(manager, listed, &change, caller);
    }

    /// The worker's own `create_agent` for an agent of `manager`'s team: it
    /// joins that team, muted, as an agent the manager starts does, and a new
    /// manager's brief names it. Only the worker's code reaches this.
    pub(crate) fn create_for(&mut self, manager: &str, arguments: Value) -> Result<Value> {
        self.creating_for = Some(manager.to_owned());
        let result = self.call("create_agent", arguments);
        self.creating_for = None;
        result
    }

    /// Sends `text` to the listed agent `id` as the worker, named `name`,
    /// through `send_message`'s guards: a project file agent's brief.
    pub(crate) fn send_as_worker(&mut self, id: &str, text: &str, name: &str) -> Result<Value> {
        self.sending_as = Some(vendetta_agents::agents::prompts::Origin::of(
            vendetta_agents::agents::prompts::OriginKind::Worker,
            Some(name.to_owned()),
        ));
        let sent = self.call(
            "send_message",
            json!({"id": id, "text": text, "require_idle": false}),
        );
        self.sending_as = None;
        sent
    }

    /// Sends `text` to the listed agent `id` as the supervised plugin whose
    /// label is `label`, through `send_message`'s guards (`plugin_prompt`).
    pub(super) fn send_as_plugin(
        &mut self,
        id: &str,
        text: &str,
        label: &str,
        require_idle: bool,
    ) -> Result<Value> {
        self.sending_as = Some(vendetta_agents::agents::prompts::Origin::of(
            vendetta_agents::agents::prompts::OriginKind::Plugin,
            Some(label.to_owned()),
        ));
        let sent = self.call(
            "send_message",
            json!({"id": id, "text": text, "require_idle": require_idle}),
        );
        self.sending_as = None;
        sent
    }

    /// Sends the running Master `text` as the worker, under `name`, through
    /// `send_message`'s guards: the reason it was not taken, or `None`.
    pub(crate) fn tell_master(&mut self, text: &str, name: &str) -> Option<String> {
        // Another worker runs the Master: the prompt goes there.
        if let vendetta_base::enrollment::MasterPlace::Elsewhere(_) =
            vendetta_base::enrollment::master_place()
        {
            return match crate::worker::fleet::master_call(
                "master_feed",
                json!({"text": text, "name": name}),
            ) {
                Ok(answer) => answer["refused"].as_str().map(str::to_owned),
                Err(error) => Some(format!("{error:#}")),
            };
        }
        let result = (|| -> Result<Option<String>> {
            let Some(project) = self.master_project() else {
                return Ok(Some("There is no Master: [master.start] is not set".into()));
            };
            let Some(id) = self.master_handle(project)? else {
                return Ok(Some("The Master is not running".into()));
            };
            let sent = self.send_as_worker(&id, text, name)?;
            Ok((sent["submitted"] != true).then(|| {
                sent["reason"]
                    .as_str()
                    .unwrap_or("The Master did not take the prompt")
                    .to_owned()
            }))
        })();
        result.unwrap_or_else(|error| Some(format!("{error:#}")))
    }

    /// [`tell_manager`] with a team update: a turn it starts, the manager
    /// not running, is quiet.
    pub(crate) fn tell_team_update(&mut self, manager: &str, text: &str) -> Option<String> {
        self.tell(manager, text, true, "Team update", None)
    }

    /// What Vendetta sends a manager never names it, but for the owner's
    /// request in its brief.
    fn tell(
        &mut self,
        manager: &str,
        text: &str,
        update: bool,
        name: &str,
        request: Option<&str>,
    ) -> Option<String> {
        // A manager on another worker: that worker tells it, as its own.
        if vendetta_protocol::worker_identity(manager).is_some() {
            return match vendetta_base::link::ask_coordinator(
                "fleet_call",
                json!({"key": manager, "history": false, "method": "team_update",
                       "params": {"manager": manager, "text": text, "update": update,
                                  "name": name, "request": request}}),
                std::time::Duration::from_secs(120),
            ) {
                Ok(answer) => answer["refused"].as_str().map(str::to_owned),
                Err(error) => Some(format!("{error:#}")),
            };
        }
        let mut quiet = false;
        self.naming = Some(
            request
                .map(str::trim)
                .filter(|request| !request.is_empty())
                .map_or(vendetta_harness::native::Naming::None, |request| {
                    vendetta_harness::native::Naming::From(request.to_owned())
                }),
        );
        self.sending_as = Some(vendetta_agents::agents::prompts::Origin::of(
            vendetta_agents::agents::prompts::OriginKind::Worker,
            Some(name.to_owned()),
        ));
        let result = (|| -> Result<Option<String>> {
            let listing = self.call("list_agents", json!({}))?;
            let Some(agent) = listing["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|agent| agent["conversation_key"] == manager)
            else {
                // An idle-stopped declared manager starts again for its
                // team's update, and gets it once it takes input.
                if update && vendetta_agents::agents::bindings::hold_for_wake(manager, text)? {
                    return Ok(None);
                }
                return Ok(Some("The manager is not running".into()));
            };
            let id = agent["id"].as_str().unwrap_or_default().to_owned();
            // Marked before sending, so the turn it starts cannot outrun it.
            if update && agent["state"] != "running" {
                quiet = true;
                vendetta_agents::agents::relay::begin_quiet(
                    manager,
                    chrono::Utc::now().timestamp_millis(),
                );
            }
            let sent = self.call(
                "send_message",
                json!({"id": id, "text": text, "require_idle": false}),
            )?;
            Ok((sent["submitted"] != true).then(|| {
                sent["reason"]
                    .as_str()
                    .unwrap_or("The manager did not take the prompt")
                    .to_owned()
            }))
        })();
        self.sending_as = None;
        self.naming = None;
        let refused = result.unwrap_or_else(|error| Some(format!("{error:#}")));
        if quiet && refused.is_some() {
            vendetta_agents::agents::relay::end_quiet(manager);
        }
        refused
    }

    /// How a prompt to `id` names its session: as Vendetta's own send says,
    /// or, for a manager that started with no request, from this first
    /// prompt anyone else sends it. Never over the owner's name.
    fn naming_for(&self, id: &str, text: &str) -> Option<Named> {
        use vendetta_harness::native::Naming;
        let conversation = self.message_target(id).ok()?.2;
        let waited = self.naming.is_none();
        if waited && !vendetta_agents::agents::teams::current().is_unnamed(&conversation) {
            return None;
        }
        let naming = match self.naming.clone() {
            _ if vendetta_agents::agents::names::owner().contains_key(&conversation) => {
                Naming::None
            }
            Some(naming) => naming,
            None => Naming::From(text.to_owned()),
        };
        Some(Named {
            conversation,
            naming,
            waited,
        })
    }

    /// After a prompt was taken: a waiting manager is named, by its Mod for a
    /// harness with one, else by Vendetta from the request.
    fn named(&mut self, named: Option<Named>, provider: &str) {
        let Some(named) = named else {
            return;
        };
        if named.waited {
            let _ = vendetta_agents::agents::teams::update(|teams| {
                teams.set_unnamed(&named.conversation, false);
                Ok(())
            });
        }
        if !vendetta_agents::agents::harness::capabilities(provider).has_mod
            && let vendetta_harness::native::Naming::From(text) = &named.naming
        {
            let text = vendetta_protocol::sharing::without_sender(text);
            let _ = vendetta_agents::agents::names::request(
                &named.conversation,
                &vendetta_agents::agents::names::from_request(text),
            );
        }
    }

    /// Notes final replies of a muted member one of its managers read, so
    /// the relay does not tell that manager of them again.
    fn read_by_manager(&mut self, member: &str, anchors: impl Iterator<Item = String>) {
        if !vendetta_agents::agents::mutes::current().contains(member) {
            return;
        }
        let Some(caller) = self.launcher() else {
            return;
        };
        if vendetta_agents::agents::teams::current().manages(&caller, member) {
            vendetta_agents::agents::relay::read(&caller, member, anchors);
        }
    }

    /// [`Self::read_by_manager`] for a sandbox agent's replies read through its
    /// link: `member` finds its wrapped conversation key in the host's listing,
    /// the one the caller is found in.
    pub(crate) fn read_by_manager_routed(
        &mut self,
        member: impl FnOnce(&[Value]) -> Option<String>,
        anchors: Vec<String>,
    ) {
        let caller = self.caller();
        let Ok(listing) = self.call("list_agents", json!({})) else {
            return;
        };
        let Some(agents) = listing["agents"].as_array() else {
            return;
        };
        let Some(member) = member(agents) else {
            return;
        };
        if !vendetta_agents::agents::mutes::current().contains(&member) {
            return;
        }
        let Some(launcher) = crate::worker::alerts::caller(
            caller,
            &ancestors(caller),
            agents,
            discovery::process_start,
        ) else {
            return;
        };
        if vendetta_agents::agents::teams::current().manages(&launcher, &member) {
            vendetta_agents::agents::relay::read(&launcher, &member, anchors);
        }
    }

    /// Waits for an agent it just launched to take input. Its listed id and
    /// conversation key once it does, the key following the agent the pane
    /// shows (a team kept by the started key follows it, renamed); else the
    /// last key and why not, after `wait`. `who` names it in reasons.
    fn await_input(
        &mut self,
        (server, pane): (&str, &str),
        started: &str,
        who: &str,
        wait: Duration,
    ) -> (String, std::result::Result<String, String>) {
        let deadline = Instant::now() + wait;
        let mut key = started.to_owned();
        let mut reason = format!("The {who} did not start in time");
        loop {
            let found = self
                .call("list_agents", json!({}))
                .ok()
                .and_then(|listing| {
                    listing["agents"]
                        .as_array()?
                        .iter()
                        .find(|agent| agent["pane"] == pane && agent["server_key"] == server)
                        .cloned()
                });
            if let Some(agent) = found {
                let conversation = agent["conversation_key"].as_str().unwrap_or_default();
                if !conversation.is_empty() && conversation != key {
                    let pair = [(key.clone(), conversation.to_owned())];
                    if vendetta_agents::agents::teams::update(|teams| Ok(teams.rename(&pair)))
                        .is_ok()
                    {
                        key = conversation.to_owned();
                    }
                }
                let id = agent["id"].as_str().unwrap_or_default().to_owned();
                let ready = agent["session_id"]
                    .as_str()
                    .is_some_and(|session| !session.is_empty())
                    && !id.is_empty()
                    && self
                        .call(
                            "read_agent",
                            json!({"id": id, "lines": 1, "check_input": true}),
                        )
                        .is_ok_and(|status| {
                            if status["input_ready"] != true {
                                reason = format!(
                                    "The {who} is not taking input ({})",
                                    status["input_blocked_reason"]
                                        .as_str()
                                        .unwrap_or("starting")
                                );
                            }
                            status["input_ready"] == true
                        });
                if ready {
                    return (key, Ok(id));
                }
            }
            if Instant::now() >= deadline {
                return (key, Err(reason));
            }
            thread::sleep(vendetta_protocol::scaled(Duration::from_millis(200)));
        }
    }

    /// Waits for a manager it just launched to take input, then sends its
    /// brief once. One still starting when the wait ends, its process
    /// running, has it held and sent once it takes input (`hold_brief`).
    /// Its conversation key, and what became of the brief; the team follows
    /// the agent the pane shows.
    fn brief_manager(
        &mut self,
        receipt: &vendetta_agents::terminals::terminal::LaunchReceipt,
        started: &str,
        project: &str,
        members: &[String],
        task: Option<&str>,
    ) -> (String, Handoff) {
        let (server, pane) = launch_pane(receipt);
        let wait = vendetta_protocol::deadline("BRIEF", BRIEF_TIMEOUT);
        let (key, ready) = self.await_input((&server, &pane), started, "manager", wait);
        if let Err(reason) = ready {
            if process_gone(started).is_ok_and(|(gone, _)| !gone) {
                let brief = HeldBrief {
                    started: started.to_owned(),
                    key: key.clone(),
                    at: (server, pane),
                    project: project.to_owned(),
                    members: members.to_vec(),
                    task: task.map(str::to_owned),
                };
                self.hold_brief(brief);
                return (key, Handoff::Held);
            }
            return (
                key,
                Handoff::NotSent(format!("{reason}; no brief was sent")),
            );
        }
        match self.send_brief(&key, project, members, task) {
            Ok(()) => (key, Handoff::Sent),
            Err(why) => (key, Handoff::NotSent(why)),
        }
    }

    /// A new manager's brief as its team stands now, sent once; marked
    /// briefed once it went.
    fn send_brief(
        &mut self,
        key: &str,
        project: &str,
        members: &[String],
        task: Option<&str>,
    ) -> std::result::Result<(), String> {
        let above = self.above(key);
        let brief = self.listed(members).map(|listed| {
            vendetta_agents::agents::teams::brief(
                project,
                &listed,
                task,
                above
                    .as_ref()
                    .map(|(listed, muted)| (listed.as_slice(), *muted)),
            )
        });
        let told = brief
            .map_err(|error| format!("{error:#}"))
            .and_then(|brief| self.brief(key, &brief, task).map_or(Ok(()), Err));
        if told.is_ok() {
            // With no request, the owner's first prompt names it.
            let unnamed = task.is_none_or(|task| task.trim().is_empty());
            let _ = vendetta_agents::agents::teams::update(|teams| {
                teams.mark_briefed(key);
                teams.set_unnamed(key, unnamed);
                Ok(())
            });
        }
        told
    }

    /// Sends a new manager its brief once it takes input, on a thread of its
    /// own, as `create_agent` returns: held in memory while its process
    /// runs, the team followed to the conversation the pane shows, the brief
    /// written as the team stands when it goes. One that exits first, or
    /// refuses it, gets a note saying it was not sent.
    fn hold_brief(&mut self, mut brief: HeldBrief) {
        let terminals = self.terminals.clone();
        let hold = vendetta_agents::agents::held::begin(
            vendetta_agents::agents::held::Kind::Brief,
            &brief.key,
        );
        let spawned = vendetta_instance::Builder::new()
            .name("held-brief".into())
            .spawn(move || {
                let _ended = Ended(hold);
                let mut control = Control::new(terminals);
                let why = loop {
                    if process_gone(&brief.started).is_ok_and(|(gone, _)| gone) {
                        break "The manager exited before it took input".to_owned();
                    }
                    let at = (brief.at.0.as_str(), brief.at.1.as_str());
                    let (key, ready) =
                        control.await_input(at, &brief.key, "manager", Duration::ZERO);
                    vendetta_agents::agents::held::rekey(hold, &key);
                    brief.key = key;
                    if ready.is_err() {
                        thread::sleep(HELD_CHECK);
                        continue;
                    }
                    match control.send_brief(
                        &brief.key,
                        &brief.project,
                        &brief.members,
                        brief.task.as_deref(),
                    ) {
                        Ok(()) => return,
                        Err(why) => break why,
                    }
                };
                eprintln!("A new manager's brief was not sent: {why}");
                vendetta_agents::agents::annotations::worker_note(
                    &brief.key,
                    &format!("Its brief was not sent: {why}"),
                );
            });
        if let Err(error) = spawned {
            vendetta_agents::agents::held::end(hold);
            eprintln!("A new manager's brief was not held: {error}");
        }
    }

    /// Waits for an agent it just launched to take input, then sends it the
    /// caller's first prompt once, through `send_message`'s guards, as the
    /// caller would. One still starting when the wait ends, its process
    /// running, has it held and sent once it takes input (`hold_first`).
    /// Its conversation key, and what became of the prompt. Never sent twice.
    fn first_prompt(
        &mut self,
        receipt: &vendetta_agents::terminals::terminal::LaunchReceipt,
        started: &str,
        prompt: &str,
        provider: &str,
        images: Vec<vendetta_media::Image>,
    ) -> (String, Handoff) {
        let wait = vendetta_protocol::deadline("FIRST_PROMPT", FIRST_PROMPT_WAIT);
        let (server, pane) = launch_pane(receipt);
        let (key, ready) = self.await_input((&server, &pane), started, "agent", wait);
        let id = match ready {
            Ok(id) => id,
            Err(reason) => {
                if process_gone(started).is_ok_and(|(gone, _)| !gone) {
                    self.hold_first(started, Some((server, pane)), prompt, images);
                    return (key, Handoff::Held);
                }
                return (
                    key,
                    Handoff::NotSent(format!("{reason}; the first message was not sent")),
                );
            }
        };
        match self.send_first(&id, prompt, provider, &images) {
            Ok(()) => (key, Handoff::Sent),
            Err(reason) => (key, Handoff::NotSent(reason)),
        }
    }

    /// Sends a new agent's first message, as this caller would, once the
    /// agent takes input, on a thread of its own, as `create_agent` returns:
    /// held in memory while its process runs, through dialogs the owner
    /// answers in its terminal, never sent twice. One that exits first, or
    /// refuses it, gets a note saying it was not sent.
    fn hold_first(
        &mut self,
        started: &str,
        pane: Option<(String, String)>,
        prompt: &str,
        images: Vec<vendetta_media::Image>,
    ) {
        use vendetta_protocol::rpc::launch::FirstOutcome;
        let origin = self.prompt_origin(None);
        let terminals = self.terminals.clone();
        let key = started.to_owned();
        let prompt = prompt.to_owned();
        let hold =
            vendetta_agents::agents::held::begin(vendetta_agents::agents::held::Kind::Prompt, &key);
        let spawned = vendetta_instance::Builder::new()
            .name("first-prompt".into())
            .spawn(move || {
                let _ended = Ended(hold);
                let mut control = Control::new(terminals).local_only();
                control.sending_as = Some(origin);
                let pane = pane
                    .as_ref()
                    .map(|(server, pane)| (server.as_str(), pane.as_str()));
                loop {
                    let delivered =
                        control.deliver_first(&key, pane, Some(&prompt), &images, Duration::ZERO);
                    if let Some(conversation) = &delivered.conversation_key {
                        vendetta_agents::agents::held::rekey(hold, conversation);
                    }
                    let why = match delivered.outcome {
                        FirstOutcome::Sent | FirstOutcome::Ready => return,
                        FirstOutcome::Waiting | FirstOutcome::NeedsYou => {
                            thread::sleep(HELD_CHECK);
                            continue;
                        }
                        FirstOutcome::Refused | FirstOutcome::Gone => delivered
                            .reason
                            .unwrap_or_else(|| "it did not take it".into()),
                    };
                    let conversation = delivered.conversation_key.unwrap_or(key);
                    eprintln!("A new agent's first message was not sent: {why}");
                    vendetta_agents::agents::annotations::worker_note(
                        &conversation,
                        &format!("Its first message was not sent: {why}"),
                    );
                    return;
                }
            });
        if let Err(error) = spawned {
            vendetta_agents::agents::held::end(hold);
            eprintln!("A new agent's first message was not held: {error}");
        }
    }

    /// Sends a new agent its first message once, through `send_message`'s
    /// guards: photos natively where the provider takes images, else as
    /// private files the prompt names.
    fn send_first(
        &mut self,
        id: &str,
        prompt: &str,
        provider: &str,
        images: &[vendetta_media::Image],
    ) -> std::result::Result<(), String> {
        let prompt = &workflows::with_preamble(self, id, prompt);
        let sent = if images.is_empty()
            || vendetta_agents::agents::harness::capabilities(provider).native_images
        {
            if images.is_empty() {
                self.call(
                    "send_message",
                    json!({"id": id, "text": prompt, "require_idle": false}),
                )
            } else {
                self.send_image(id, images, prompt)
            }
        } else {
            vendetta_people::people::sandboxes::inside::photo_prompt(images, prompt).and_then(
                |prompt| {
                    self.call(
                        "send_message",
                        json!({"id": id, "text": prompt, "require_idle": false}),
                    )
                },
            )
        };
        sent.map_err(|error| format!("{error:#}")).and_then(|sent| {
            if sent["submitted"] == true {
                Ok(())
            } else {
                Err(sent["reason"]
                    .as_str()
                    .unwrap_or("The agent did not take the first message")
                    .to_owned())
            }
        })
    }

    /// One bounded wait for an agent `create_agent {defer_prompt}` started
    /// to take input, found by its process or conversation key, or by its
    /// pane, then its first message sent once. A provider dialog waiting on
    /// the owner ends the wait at once; nothing is sent then.
    pub(super) fn deliver_first(
        &mut self,
        key: &str,
        pane: Option<(&str, &str)>,
        prompt: Option<&str>,
        images: &[vendetta_media::Image],
        wait: Duration,
    ) -> vendetta_protocol::rpc::launch::Delivered {
        use vendetta_protocol::rpc::launch::{Delivered, FirstOutcome};
        let deadline = Instant::now() + wait;
        let mut conversation = None;
        let mut reason = "The agent has not started yet".to_owned();
        let done = |outcome, reason: Option<String>, conversation: Option<String>| Delivered {
            outcome,
            reason,
            conversation_key: conversation,
        };
        loop {
            let found = self
                .call("list_agents", json!({}))
                .ok()
                .and_then(|listing| {
                    listing["agents"]
                        .as_array()?
                        .iter()
                        .find(|agent| {
                            agent["process_key"] == key
                                || agent["conversation_key"] == key
                                || pane.is_some_and(|(server, pane)| {
                                    agent["server_key"] == server && agent["pane"] == pane
                                })
                        })
                        .cloned()
                });
            match found {
                None => {
                    if process_gone(key).is_ok_and(|(gone, _)| gone) {
                        return done(
                            FirstOutcome::Gone,
                            Some("The agent exited before it took input".into()),
                            conversation,
                        );
                    }
                }
                Some(agent) => {
                    if let Some(key) = agent["conversation_key"]
                        .as_str()
                        .filter(|key| !key.is_empty())
                    {
                        conversation = Some(key.to_owned());
                    }
                    let id = agent["id"].as_str().unwrap_or_default().to_owned();
                    // A harness that names its conversation only with its
                    // first prompt (agy) takes that prompt before it is named.
                    let named = agent["session_id"]
                        .as_str()
                        .is_some_and(|session| !session.is_empty())
                        || agent["provider"]
                            .as_str()
                            .and_then(vendetta_base::harnesses::id_of)
                            .is_some_and(|provider| {
                                vendetta_agents::agents::harness::capabilities(provider)
                                    .idle_until_recorded
                            });
                    let status = (named && !id.is_empty())
                        .then(|| {
                            self.call(
                                "read_agent",
                                json!({"id": id, "lines": 1, "check_input": true}),
                            )
                            .ok()
                        })
                        .flatten();
                    if let Some(status) = status {
                        if status["input_ready"] == true {
                            let default;
                            let provider = match agent["provider"]
                                .as_str()
                                .and_then(vendetta_base::harnesses::id_of)
                            {
                                Some(provider) => provider,
                                None => {
                                    match vendetta_agents::agents::harnesses::default_provider() {
                                        Ok(provider) => {
                                            default = provider;
                                            &default
                                        }
                                        Err(why) => {
                                            let why = format!("{why:#}");
                                            return done(
                                                FirstOutcome::Refused,
                                                Some(why),
                                                conversation,
                                            );
                                        }
                                    }
                                }
                            };
                            let text = prompt.unwrap_or_default();
                            if text.is_empty() && images.is_empty() {
                                return done(FirstOutcome::Ready, None, conversation);
                            }
                            return match self.send_first(&id, text, provider, images) {
                                Ok(()) => done(FirstOutcome::Sent, None, conversation),
                                Err(why) => done(FirstOutcome::Refused, Some(why), conversation),
                            };
                        }
                        match status["input_blocked_reason"].as_str() {
                            Some("approval") => {
                                return done(
                                    FirstOutcome::NeedsYou,
                                    Some(
                                        "A dialog in its terminal waits for you, such as trusting this folder."
                                            .into(),
                                    ),
                                    conversation,
                                );
                            }
                            Some("question_pending") => {
                                return done(
                                    FirstOutcome::NeedsYou,
                                    Some(
                                        "A question in its terminal waits for your answer.".into(),
                                    ),
                                    conversation,
                                );
                            }
                            other => {
                                reason = format!(
                                    "The agent is not taking input yet ({})",
                                    other.unwrap_or("starting")
                                );
                            }
                        }
                    }
                }
            }
            if Instant::now() >= deadline {
                return done(FirstOutcome::Waiting, Some(reason), conversation);
            }
            thread::sleep(vendetta_protocol::scaled(Duration::from_millis(200)));
        }
    }

    /// A manager's team as `vendetta agent team` shows it.
    fn team(&mut self, manager: &str) -> Result<vendetta_protocol::rpc::teams::TeamView> {
        let teams = vendetta_agents::agents::teams::current();
        // A process key its team moved on from, once the provider named the
        // conversation, still names the same manager.
        let current = (!teams.is_manager(manager))
            .then(|| self.conversation_of_process(manager, |key| teams.is_manager(key)))
            .flatten();
        let manager = current.as_deref().unwrap_or(manager);
        ensure!(teams.is_manager(manager), "That agent manages no team");
        let members = teams.members(manager).to_vec();
        // Members on other workers are in the fleet's listings.
        let live = self.listed_with_fleet("list_agents", json!({}))?;
        let history = self.listed_with_fleet("list_history", json!({"limit": 2000}))?;
        let find = |key: &str| {
            live["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|agent| agent["conversation_key"] == key)
                .or_else(|| {
                    history["entries"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|entry| entry["conversation_key"] == key)
                })
                .cloned()
                .unwrap_or_else(|| {
                    json!({"conversation_key": key, "state": "unknown",
                        "manager": teams.is_manager(key),
                        "managers": teams.managers_of(key),
                        "muted": vendetta_agents::agents::mutes::current().contains(key),
                        "kept": vendetta_agents::agents::kept::current().contains(key),
                        "ephemeral": vendetta_agents::agents::kept::EPHEMERAL.current().contains(key)})
                })
        };
        Ok(vendetta_protocol::rpc::teams::TeamView {
            manager: find(manager),
            members: members.iter().map(|key| find(key)).collect(),
            choices: teams::choices(&teams.managers[manager].choices),
        })
    }

    /// Adds `manager` to each of `members`' managers, making it a manager if
    /// it is not one, and tells it unless it asked itself.
    fn assign(&mut self, manager: &str, members: &[String], caller: Option<&str>) -> Result<Value> {
        ensure!(!members.is_empty(), "Name at least one agent to manage");
        ensure!(
            !members.iter().any(|member| member == manager),
            "An agent cannot manage itself"
        );
        let mut everyone = vec![manager.to_owned()];
        everyone.extend(members.iter().cloned());
        let listed = self.checked_listed(&everyone)?;
        let change =
            vendetta_agents::agents::teams::update(|teams| teams.assign(manager, members))?;
        self.joined(manager, listed, &change, caller)
    }

    /// Tells of `change`, `manager`'s team gaining members: each briefed
    /// member that joined, and the manager, unless it asked itself.
    /// `listed` is the manager then the members, as `listed` lists them.
    fn joined(
        &mut self,
        manager: &str,
        mut listed: Vec<vendetta_agents::agents::teams::Listed>,
        change: &vendetta_agents::agents::teams::Change,
        caller: Option<&str>,
    ) -> Result<Value> {
        let lead = listed.remove(0);
        let joined: Vec<vendetta_agents::agents::teams::Listed> = listed
            .into_iter()
            .filter(|member| change.joined.contains(&member.key))
            .collect();
        let mut result = json!({
            "manager": manager,
            "members": joined.iter().map(|member| &member.key).collect::<Vec<_>>(),
            "notified": false,
        });
        // A briefed manager that joined is told who leads it now.
        let keys: Vec<String> = joined.iter().map(|member| member.key.clone()).collect();
        let teams = vendetta_agents::agents::teams::current();
        self.tell_members(&mut result, &keys, caller, |key, muted| {
            vendetta_agents::agents::teams::joined(&lead, muted, teams.managers_of(key).len() > 1)
        });
        if caller == Some(manager) || joined.is_empty() {
            return Ok(result);
        }
        // A manager that never took its brief gets it now, with its whole team.
        let text = if change.briefed {
            vendetta_agents::agents::teams::notice(&joined, &[])?
        } else {
            let team = vendetta_agents::agents::teams::current()
                .members(manager)
                .to_vec();
            let project = self.known(&[manager.to_owned()]).remove(0).project;
            let above = self.above(manager);
            vendetta_agents::agents::teams::brief(
                &project,
                &self.known(&team),
                None,
                above
                    .as_ref()
                    .map(|(listed, muted)| (listed.as_slice(), *muted)),
            )
        };
        let told = if change.briefed {
            self.tell_manager(manager, &text)
        } else {
            self.brief(manager, &text, None)
        };
        match told {
            None => {
                result["notified"] = json!(true);
                if !change.briefed {
                    let _ = vendetta_agents::agents::teams::update(|teams| {
                        teams.mark_briefed(manager);
                        Ok(())
                    });
                }
            }
            Some(reason) => result["notice_error"] = json!(reason),
        }
        Ok(result)
    }

    /// Tells each of `keys` that manages a team and took its brief, but the
    /// caller, of its own team change: `text` given its key and whether it
    /// is muted. Once each, through `send_message`'s guards; a refusal is
    /// reported in `result`, never retried, and never undoes the change.
    fn tell_members(
        &mut self,
        result: &mut Value,
        keys: &[String],
        caller: Option<&str>,
        text: impl Fn(&str, bool) -> String,
    ) {
        let teams = vendetta_agents::agents::teams::current();
        let mutes = vendetta_agents::agents::mutes::current();
        let mut told = Vec::new();
        let mut errors = Vec::new();
        for key in keys {
            let briefed = teams.managers.get(key).is_some_and(|team| team.briefed);
            if !briefed || caller == Some(key.as_str()) {
                continue;
            }
            match self.tell_manager(key, &text(key, mutes.contains(key))) {
                None => told.push(key.clone()),
                Some(reason) => errors.push(format!("{key}: {reason}")),
            }
        }
        result["members_notified"] = json!(told);
        if !errors.is_empty() {
            result["member_notice_error"] = json!(errors.join("; "));
        }
    }

    /// Takes agents out of `manager`'s team: an agent's own, unless the
    /// owner names one. The owner naming none takes them out of every team
    /// and dismisses managers among them in none. Tells each manager that
    /// did not ask itself.
    fn release(
        &mut self,
        keys: &[String],
        manager: Option<&str>,
        caller: Option<&str>,
    ) -> Result<Value> {
        ensure!(!keys.is_empty(), "Name at least one agent");
        ensure!(
            keys.len() <= MAX_TEAM_CALL,
            "At most {MAX_TEAM_CALL} agents at once"
        );
        let owner = caller.is_none();
        if owner {
            self.require_owner_or_worker("release_agents")?;
        }
        let manager = match (manager, caller) {
            (Some(manager), Some(caller)) if !owner => {
                ensure!(
                    manager == caller,
                    "An agent releases agents only from its own team"
                );
                Some(manager)
            }
            (None, Some(caller)) if !owner => Some(caller),
            (manager, _) => manager,
        };
        let change = vendetta_agents::agents::teams::update(|teams| {
            if !owner && let Some(manager) = manager {
                for key in keys {
                    ensure!(
                        teams.manages(manager, key),
                        "An agent releases only members of its own team"
                    );
                }
            }
            Ok(teams.release(keys, manager))
        })?;
        let mut released: Vec<&String> = Vec::new();
        for (key, _) in &change.left {
            if !released.contains(&key) {
                released.push(key);
            }
        }
        let mut result = json!({
            "released": released,
            "dismissed": change.dismissed,
            "notified": false,
        });
        self.left(&mut result, &change, caller)?;
        Ok(result)
    }

    /// Tells of `change`, members leaving teams: each briefed member that
    /// left, and each manager that did not ask itself, into `result`.
    fn left(
        &mut self,
        result: &mut Value,
        change: &vendetta_agents::agents::teams::Change,
        caller: Option<&str>,
    ) -> Result<()> {
        // A briefed manager that left a team is told where it reports now.
        let teams = vendetta_agents::agents::teams::current();
        let mut formers: HashMap<String, vendetta_agents::agents::teams::Listed> = HashMap::new();
        for (key, former) in &change.left {
            if !teams.managers.get(key).is_some_and(|team| team.briefed) {
                continue;
            }
            if !formers.contains_key(former) {
                let listed = self.known(std::slice::from_ref(former)).remove(0);
                formers.insert(former.clone(), listed);
            }
            let former = formers[former].clone();
            let others = !teams.managers_of(key).is_empty();
            let mut told = json!({});
            self.tell_members(&mut told, std::slice::from_ref(key), caller, |_, muted| {
                vendetta_agents::agents::teams::left(&former, muted, others)
            });
            for field in ["members_notified", "member_notice_error"] {
                match (&mut result[field], told[field].take()) {
                    (_, Value::Null) => {}
                    (Value::Array(all), Value::Array(more)) => all.extend(more),
                    (Value::String(all), Value::String(more)) => {
                        all.push_str("; ");
                        all.push_str(&more);
                    }
                    (slot, value) => *slot = value,
                }
            }
        }
        if result["members_notified"].is_null() {
            result["members_notified"] = json!([]);
        }
        let mut managers: Vec<&str> = Vec::new();
        for (_, manager) in &change.left {
            if !change.dismissed.contains(manager)
                && caller != Some(manager.as_str())
                && !managers.contains(&manager.as_str())
            {
                managers.push(manager);
            }
        }
        let mut errors = Vec::new();
        let mut told = false;
        for manager in managers {
            let left: Vec<String> = change
                .left
                .iter()
                .filter(|(_, of)| of == manager)
                .map(|(key, _)| key.clone())
                .collect();
            let left = self.known(&left);
            match self.tell_manager(
                manager,
                &vendetta_agents::agents::teams::notice(&[], &left)?,
            ) {
                None => told = true,
                Some(reason) => errors.push(reason),
            }
        }
        result["notified"] = json!(told && errors.is_empty());
        if !errors.is_empty() {
            result["notice_error"] = json!(errors.join("; "));
        }
        Ok(())
    }

    /// The owner sets `agent`'s managers to exactly `managers`: those added
    /// join in this order, those gone leave, and each is told as
    /// `assign_agents` and `release_agents` tell them. All or nothing.
    fn set_managers(&mut self, agent: &str, managers: &[String]) -> Result<Value> {
        ensure!(
            self.launcher().is_none(),
            "Only the owner sets an agent's managers; a manager adopts or releases"
        );
        self.require_owner_or_worker("set_managers")?;
        ensure!(
            !managers.iter().any(|manager| manager == agent),
            "An agent cannot manage itself"
        );
        let mut everyone = vec![agent.to_owned()];
        everyone.extend(managers.iter().cloned());
        let mut listed = self.checked_listed(&everyone)?;
        let member = listed.remove(0);
        let agent = vec![agent.to_owned()];
        let (added, removed, changes) = vendetta_agents::agents::teams::update(|teams| {
            let had: Vec<String> = teams
                .managers_of(&agent[0])
                .into_iter()
                .map(str::to_owned)
                .collect();
            let removed: Vec<String> = had
                .iter()
                .filter(|manager| !managers.contains(manager))
                .cloned()
                .collect();
            let added: Vec<String> = managers
                .iter()
                .filter(|manager| !had.contains(manager))
                .cloned()
                .collect();
            let mut left = vendetta_agents::agents::teams::Change::default();
            for manager in &removed {
                left.left.extend(teams.release(&agent, Some(manager)).left);
            }
            let mut changes = Vec::new();
            for manager in &added {
                changes.push((manager.clone(), teams.assign(manager, &agent)?));
            }
            Ok((added, removed, (left, changes)))
        })?;
        let (left, joined) = changes;
        let mut result = json!({
            "agent": agent[0],
            "managers": vendetta_agents::agents::teams::current().managers_of(&agent[0]),
            "added": added,
            "removed": removed,
            "notified": true,
            "members_notified": [],
        });
        let mut errors = Vec::new();
        let mut collect = |result: &mut Value, told: &Value| {
            if told["notified"] == false && !told["notice_error"].is_null() {
                result["notified"] = json!(false);
                errors.push(told["notice_error"].as_str().unwrap_or_default().to_owned());
            }
            if let (Some(all), Some(more)) = (
                result["members_notified"].as_array_mut(),
                told["members_notified"].as_array(),
            ) {
                all.extend(more.iter().cloned());
            }
        };
        if !left.left.is_empty() {
            let mut told = json!({});
            self.left(&mut told, &left, None)?;
            collect(&mut result, &told);
        }
        for (manager, change) in &joined {
            let lead = listed
                .iter()
                .find(|listed| &listed.key == manager)
                .cloned()
                .context("A manager went missing")?;
            let told = self.joined(manager, vec![lead, member.clone()], change, None)?;
            collect(&mut result, &told);
        }
        if !errors.is_empty() {
            result["notice_error"] = json!(errors.join("; "));
        }
        Ok(result)
    }

    /// Mutes or unmutes agents named by conversation or process key. The
    /// owner and plugins, may name any
    /// agent; an agent only members of its own team. Refuses, changing
    /// nothing, a key no live agent or recorded conversation has.
    fn mute(&mut self, keys: &[String], muted: bool) -> Result<Value> {
        ensure!(!keys.is_empty(), "Name at least one agent");
        ensure!(
            keys.len() <= MAX_TEAM_CALL,
            "At most {MAX_TEAM_CALL} agents at once"
        );
        let live = self.listed_with_fleet("list_agents", json!({}))?;
        let history = self.listed_with_fleet("list_history", json!({"limit": 2000}))?;
        let mut conversations: Vec<String> = Vec::new();
        for key in keys {
            let conversation = conversation_of(key, &live["agents"])
                .or_else(|| conversation_of(key, &history["entries"]))
                .transpose()?
                .with_context(|| format!("Unknown agent {key}"))?;
            if !conversations.contains(&conversation) {
                conversations.push(conversation);
            }
        }
        if let Some(caller) = self.launcher().filter(|_| !self.supervised_caller()) {
            let teams = vendetta_agents::agents::teams::current();
            for key in &conversations {
                ensure!(
                    teams.manages(&caller, key),
                    "An agent may mute or unmute only members of its own team"
                );
            }
        } else {
            self.require_owner_or_worker("mute_agents")?;
        }
        vendetta_agents::agents::mutes::update(|mutes| {
            vendetta_agents::agents::mutes::set(mutes, &conversations, muted)
        })?;
        Ok(serde_json::to_value(
            vendetta_protocol::rpc::teams::Muted {
                agents: conversations,
                muted,
            },
        )?)
    }

    /// Deletes an agent: the owner any but the Master, a manager a member of
    /// its own team it no longer needs. Stops it, if live, with one SIGTERM
    /// once confirmed idle, then deletes the exited conversation, its chats
    /// and topics, as the owner's deletion does. Its conversation files stay.
    /// Refuses, changing nothing, a kept one, a live one not idle, a manager
    /// whose team still has members, and, for a manager, any other agent.
    fn delete_agent(&mut self, key: &str) -> Result<vendetta_protocol::rpc::teams::AgentDeleted> {
        let rejected = |reason: &str| vendetta_protocol::rpc::teams::AgentDeleted {
            agent: key.to_owned(),
            deleted: false,
            rejected: true,
            reason: Some(reason.to_owned()),
            topics: None,
        };
        let caller = match self.owner_check() {
            Ok(()) => None,
            Err(why) => {
                let Some(caller) = self.launcher() else {
                    return Ok(rejected(&format!(
                        "owner_only: only the owner or an agent's manager deletes it: {why}"
                    )));
                };
                Some(caller)
            }
        };
        let teams = vendetta_agents::agents::teams::current();
        // Another worker's agent: that worker deletes it, as it deletes its
        // own, once this one checked a manager's rights on the shared teams.
        if vendetta_protocol::worker_identity(key).is_some() {
            if let Some(caller) = &caller {
                if !teams.manages(caller, key) {
                    return Ok(rejected("A manager deletes only members of its own team"));
                }
                if teams.managers_of(key).len() > 1 {
                    return Ok(rejected(
                        "Another manager leads it too; release it from your team instead",
                    ));
                }
            }
            let mut deleted: vendetta_protocol::rpc::teams::AgentDeleted = serde_json::from_value(
                crate::worker::fleet::agent_call(key, "delete_agent", json!({"agent": key}))?,
            )?;
            // Its conversation as this worker names it.
            if let Some((worker, _)) = vendetta_protocol::worker_identity(key)
                && vendetta_protocol::worker_identity(&deleted.agent).is_none()
                && let Some(wrapped) = vendetta_protocol::worker_key(worker, &deleted.agent)
            {
                deleted.agent = wrapped;
            }
            // Its chats on this worker's own plugins are this worker's to
            // delete once that worker deleted it.
            if deleted.deleted
                && let Some(topics) = self.delete_orphaned_chats(&deleted.agent)?
            {
                deleted.topics = Some(deleted.topics.unwrap_or(0) + topics);
            }
            return Ok(deleted);
        }
        let live = self.call("list_agents", json!({}))?;
        let history = self.call("list_history", json!({"limit": 2000}))?;
        // A conversation that never took a prompt is in no listing once it
        // ended, only in its team; one whose history entry is gone, only in
        // its chats.
        let conversation = conversation_of(key, &live["agents"])
            .or_else(|| conversation_of(key, &history["entries"]))
            .transpose()?
            .or_else(|| {
                (teams.is_manager(key) || !teams.managers_of(key).is_empty())
                    .then(|| key.to_owned())
            });
        let conversation = match conversation {
            Some(conversation) => conversation,
            None if !vendetta_agents::agents::lifecycle::orphaned(key)?.is_empty() => {
                key.to_owned()
            }
            None => bail!("Unknown agent {key}"),
        };
        if let Some(caller) = &caller {
            if !teams.manages(caller, &conversation) {
                return Ok(rejected("A manager deletes only members of its own team"));
            }
            if teams.managers_of(&conversation).len() > 1 {
                return Ok(rejected(
                    "Another manager leads it too; release it from your team instead",
                ));
            }
            if vendetta_agents::agents::bindings::is_declared(&conversation, "") {
                return Ok(rejected(
                    "Its project's vendetta.toml declares it; only the owner deletes it",
                ));
            }
        } else if self.master_conversation(&conversation)? {
            return Ok(rejected("The Master is never deleted; stop it instead"));
        }
        if !teams.members(&conversation).is_empty() {
            return Ok(rejected(if caller.is_some() {
                "It manages a team that still has members; it deletes or releases them first"
            } else {
                "It manages a team that still has members; delete or release them first"
            }));
        }
        let kept = vendetta_agents::agents::kept::checked().map_err(anyhow::Error::msg)?;
        let mut processes = live["agents"]
            .as_array()
            .into_iter()
            .chain(history["entries"].as_array())
            .flatten()
            .filter(|entry| entry["conversation_key"] == conversation.as_str())
            .filter_map(|entry| entry["process_key"].as_str());
        if vendetta_agents::agents::kept::is_kept(&kept, &conversation, "")
            || processes.any(|process| kept.contains(process))
        {
            return Ok(rejected(if caller.is_some() {
                "The owner keeps this conversation"
            } else {
                "It is kept; stop keeping it first"
            }));
        }
        let running: Vec<Value> = live["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|agent| agent["conversation_key"] == conversation.as_str())
            .cloned()
            .collect();
        let topics = match self.stop_and_delete(&conversation, &running, true)? {
            Ok(topics) => topics,
            Err(reason) => return Ok(rejected(reason)),
        };
        Ok(vendetta_protocol::rpc::teams::AgentDeleted {
            agent: conversation,
            deleted: true,
            topics: Some(topics),
            ..Default::default()
        })
    }

    /// Stops a conversation's `running` agents, each with one SIGTERM once
    /// confirmed idle with no question open, waits for its confirmed exit,
    /// then deletes the exited conversation, its chats and topics, as the
    /// owner's deletion does. Its files stay. `settled`: an agent listed
    /// idle or Unknown with no question open, which the guarded stop
    /// refuses, is closed regardless. One that never took a prompt, which
    /// the history never records, leaves only Vendetta's own state, its
    /// teams and mutes among it, to forget; one whose history entry is gone
    /// leaves that and its chats. The number of chats and topics;
    /// why, when it left the conversation alone.
    pub(crate) fn stop_and_delete(
        &mut self,
        conversation: &str,
        running: &[Value],
        settled: bool,
    ) -> Result<std::result::Result<usize, &'static str>> {
        for agent in running {
            let state = agent["state"].as_str();
            let idle = matches!(state, Some("idle" | "input" | "limited"));
            let stuck = settled && (idle || state == Some("unknown"));
            if !(idle || stuck) || agent["question_pending"] == true {
                return Ok(Err(
                    "It is working, asking, or waiting on an approval; wait for it, or interrupt it first",
                ));
            }
            let id = agent["id"].as_str().context("Invalid agent listing")?;
            let mut closed = self.close_agent(id, true)?;
            if !closed.terminated && stuck {
                closed = self.close_agent(id, false)?;
            }
            if closed.stopping {
                return Ok(Err(
                    "It did not exit after Stop; force stop it, then delete it",
                ));
            }
            if !closed.terminated {
                return Ok(Err(
                    "It changed while being stopped and was left running; inspect it before trying again",
                ));
            }
        }
        // Its exit reaches the history with the next scan.
        let deadline = Instant::now() + Duration::from_secs(5);
        let entry = loop {
            let (entries, _, _) = self.auto_delete_view()?;
            let live = entries.iter().any(|entry| {
                !entry.exited
                    && vendetta_agents::agents::lifecycle::conversation(entry) == conversation
            });
            let exited = entries.into_iter().find(|entry| {
                entry.exited
                    && vendetta_agents::agents::lifecycle::conversation(entry) == conversation
            });
            let mut found = exited.filter(|_| !live);
            if found.is_none() && !live {
                // A listing reads only the newest journals: look in them all.
                // One that never took a prompt wrote no transcript, so none
                // keeps it once stopped: only its place in teams and the rest
                // of Vendetta's own state remain.
                let (_, panes) = self.snapshot()?;
                let recorded =
                    history::refresh_conversations(&panes, &self.unplaced, &[conversation]);
                if recorded.is_empty() {
                    // Its history entry is gone, aged out or deleted, but
                    // chats are still bound to it: they go as an exited
                    // conversation's do.
                    if let Some(topics) = self.delete_orphaned_chats(conversation)? {
                        return Ok(Ok(topics));
                    }
                    let processes: Vec<String> = running
                        .iter()
                        .filter_map(|agent| agent["process_key"].as_str())
                        .map(str::to_owned)
                        .collect();
                    vendetta_agents::agents::deletion::forget(
                        &[conversation.to_owned()],
                        &processes,
                    );
                    return Ok(Ok(0));
                }
                if recorded.iter().all(|entry| entry.exited) {
                    found = recorded.into_iter().next();
                }
            }
            if let Some(entry) = found {
                break entry;
            }
            if Instant::now() >= deadline {
                bail!(
                    "It stopped, but its conversation was not seen exited in time; it was not deleted. Inspect it before trying again"
                )
            }
            std::thread::sleep(vendetta_protocol::scaled(Duration::from_millis(250)));
        };
        let plan = vendetta_agents::agents::deletion::exited(&self.terminals.server_key()?, entry)?;
        let topics = plan.entries[0].1.len();
        vendetta_agents::agents::deletion::carry_out(&plan, &self.terminals, self.caller())?;
        Ok(Ok(topics))
    }

    /// Deletes the chats still bound to `conversation`, which no live agent
    /// or history entry here knows, as an exited conversation's: the number
    /// of chats and topics, or `None` when none are.
    fn delete_orphaned_chats(&mut self, conversation: &str) -> Result<Option<usize>> {
        let orphaned = vendetta_agents::agents::lifecycle::orphaned(conversation)?;
        if orphaned.is_empty() {
            return Ok(None);
        }
        let plan = vendetta_agents::agents::deletion::planned(
            &self.terminals.server_key()?,
            Vec::new(),
            &[],
            orphaned,
        )?;
        let topics = plan.entries.iter().map(|(_, bound)| bound.len()).sum();
        vendetta_agents::agents::deletion::carry_out(&plan, &self.terminals, self.caller())?;
        Ok(Some(topics))
    }

    /// Keeps or stops keeping conversations named by conversation or process
    /// key, so auto-delete never deletes them. The owner's alone: the chooser,
    /// supervised plugins, and callers no agent runs. Refuses, changing
    /// nothing, a key to keep that no live agent or recorded conversation
    /// has; one to stop keeping may be any kept key. Keeping one ends its
    /// being ephemeral.
    fn keep(&mut self, keys: &[String], kept: bool) -> Result<Value> {
        let conversations = self.mark_owned(
            &vendetta_agents::agents::kept::KEPT,
            &vendetta_agents::agents::kept::EPHEMERAL,
            keys,
            kept,
            "keeps conversations",
            false,
        )?;
        Ok(serde_json::to_value(vendetta_protocol::rpc::teams::Kept {
            agents: conversations,
            kept,
        })?)
    }

    /// Makes conversations ephemeral, so they go once idle, or no longer;
    /// as `keep`, and making one ephemeral stops keeping it. Refuses the Master.
    fn ephemeral(&mut self, keys: &[String], ephemeral: bool) -> Result<Value> {
        let conversations = self.mark_owned(
            &vendetta_agents::agents::kept::EPHEMERAL,
            &vendetta_agents::agents::kept::KEPT,
            keys,
            ephemeral,
            "makes conversations ephemeral",
            true,
        )?;
        Ok(serde_json::to_value(
            vendetta_protocol::rpc::teams::Ephemeral {
                agents: conversations,
                ephemeral,
            },
        )?)
    }

    /// Puts conversations named by conversation or process key in the
    /// owner's `store`, taking them out of `other`, or takes them out of it;
    /// their conversation keys.
    fn mark_owned(
        &mut self,
        store: &vendetta_agents::agents::kept::Store,
        other: &vendetta_agents::agents::kept::Store,
        keys: &[String],
        on: bool,
        what: &str,
        refuse_master: bool,
    ) -> Result<Vec<String>> {
        ensure!(!keys.is_empty(), "Name at least one agent");
        ensure!(
            keys.len() <= MAX_TEAM_CALL,
            "At most {MAX_TEAM_CALL} agents at once"
        );
        ensure!(
            self.launcher().is_none(),
            "Only the owner {what}; an agent may not"
        );
        if self.peer.is_some() {
            self.owner_check()
                .map_err(|why| anyhow::anyhow!("owner_only: only the owner {what}: {why}"))?;
        }
        let live = self.call("list_agents", json!({}))?;
        let history = self.call("list_history", json!({"limit": 2000}))?;
        let stored = store.current();
        let master = self.master_project();
        let mut conversations: Vec<String> = Vec::new();
        for key in keys {
            let conversation = match conversation_of(key, &live["agents"])
                .or_else(|| conversation_of(key, &history["entries"]))
                .transpose()?
            {
                Some(conversation) => conversation,
                None if !on && stored.contains(key) => key.clone(),
                None => bail!("Unknown agent {key}"),
            };
            if on && refuse_master {
                let is_master = live["agents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .chain(history["entries"].as_array().into_iter().flatten())
                    .any(|entry| {
                        entry["conversation_key"] == conversation.as_str()
                            && vendetta_agents::agents::master_start::is_master(
                                master,
                                entry["project"].as_str().unwrap_or_default(),
                                entry["cwd"].as_str().unwrap_or_default(),
                            )
                    });
                ensure!(!is_master, "The Master is never ephemeral");
            }
            if !conversations.contains(&conversation) {
                conversations.push(conversation);
            }
        }
        // A process key set before its provider named the conversation is
        // the same conversation.
        let processes: Vec<String> = live["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(history["entries"].as_array().into_iter().flatten())
            .filter(|value| {
                value["conversation_key"]
                    .as_str()
                    .is_some_and(|key| conversations.iter().any(|named| named == key))
            })
            .filter_map(|value| value["process_key"].as_str().map(str::to_owned))
            .collect();
        store.update(|keys| {
            vendetta_agents::agents::kept::set(keys, &conversations, on)?;
            if !on {
                vendetta_agents::agents::kept::set(keys, &processes, false)?;
            }
            Ok(())
        })?;
        if on {
            other.update(|keys| {
                vendetta_agents::agents::kept::set(keys, &conversations, false)?;
                vendetta_agents::agents::kept::set(keys, &processes, false)
            })?;
        }
        Ok(conversations)
    }

    /// The history as auto-delete judges it, the Master's project, and the
    /// host's server key.
    pub(crate) fn auto_delete_view(
        &mut self,
    ) -> Result<(Vec<history::Entry>, Option<&'static str>, String)> {
        let (server, panes) = self.snapshot()?;
        Ok((
            history::refresh(&panes, &self.unplaced, 2000),
            self.master_project(),
            server,
        ))
    }

    pub(crate) fn terminals(&self) -> &vendetta_agents::terminals::terminal::Terminals {
        &self.terminals
    }

    /// The history's current record of `listed`'s exact process and
    /// conversation, which must have exited.
    fn exited_history(&mut self, listed: &history::Entry) -> Result<history::Entry> {
        let (_, panes) = self.snapshot()?;
        let current = history::refresh(&panes, &self.unplaced, 2000)
            .into_iter()
            .find(|current| {
                current.agent_key() == listed.agent_key() && current.session_id == listed.session_id
            })
            .context("This conversation is no longer in the history")?;
        ensure!(
            current.exited,
            "This agent is still running; stop it, or delete it from its chat"
        );
        Ok(current)
    }

    fn identity(pane: Option<&Pane>, agent: &Agent) -> Identity {
        Identity {
            boot: vendetta_ui_common::process::boot_id().to_owned(),
            server: pane.map(|pane| pane.server.clone()).unwrap_or_default(),
            pane: pane.map(|pane| pane.id.clone()).unwrap_or_default(),
            pane_pid: pane.map_or(0, |pane| pane.pid),
            pane_start: pane
                .map(|pane| discovery::process_start(pane.pid))
                .unwrap_or_default(),
            pid: agent.pid,
            start: discovery::process_start(agent.pid),
            provider: agent.provider.clone(),
            session_id: agent.session_id.clone(),
            executable: vendetta_protocol::process::executable(agent.pid).unwrap_or_default(),
        }
    }

    fn handle(&mut self, identity: Identity) -> String {
        if let Some(id) = self.agent_ids.get(&identity) {
            return id.clone();
        }
        self.next += 1;
        let id = format!("agent-{}-{}", self.namespace, self.next);
        self.agents.insert(id.clone(), identity.clone());
        self.agent_ids.insert(identity, id.clone());
        id
    }

    fn describe(
        id: &str,
        pane: Option<&Pane>,
        agent: &Agent,
        identity: &Identity,
    ) -> vendetta_protocol::rpc::agents::Described {
        let process_key = process_key(
            &identity.boot,
            &identity.provider,
            identity.pid,
            &identity.start,
        );
        let conversation_key = conversation_key(
            &identity.boot,
            &identity.provider,
            identity.pid,
            &identity.start,
            &identity.session_id,
        );
        let located = vendetta_projects::projects::registry::locate(&agent.cwd);
        let project_name = vendetta_projects::projects::registry::name_of(&located.id);
        let mut project = discovery::project(&agent.cwd);
        // Its folder removed, it stays in the project it was in.
        if let Some(name) = &project_name
            && located.id != vendetta_protocol::rpc::projects::CHATS_ID
            && vendetta_projects::projects::registry::gone(&agent.cwd)
        {
            project = name.clone();
        }
        let mut described = vendetta_protocol::rpc::agents::Described {
            id: id.to_owned(),
            provider: agent.provider.to_string(),
            title: agent.title.clone(),
            state: agent.state,
            pid: agent.pid,
            session_id: agent.session_id.clone(),
            stopping_ms: vendetta_agents::agents::stopping::since(&process_key),
            conversation_key,
            process_key,
            project,
            project_id: located.id,
            project_name,
            checkout: located.checkout,
            branch: located.branch,
            cwd: agent.cwd.clone(),
            pane: String::new(),
            window: String::new(),
            updated_ms: agent.updated_ms,
            detail: agent.detail.clone(),
            tmux_session_id: String::new(),
            tmux_session_name: String::new(),
            managed: false,
            launch_token: vendetta_agents::agents::session_profiles::process_marker(
                agent.pid,
                &identity.start,
            ),
            server_key: identity.server.clone(),
            source: agent.source.clone(),
            question_pending: agent.question_pending,
            pane_index: 0,
            window_index: 0,
            window_name: String::new(),
            starting: discovery::starting(agent.updated_ms, &identity.start),
            bridge_stale_ms: agent.bridge_stale_ms,
            limit_resets_ms: agent.limit_resets_ms,
            auth_failed: agent.auth_failed,
            stale_build: vendetta_agents::agents::builds::stale(
                agent.provider.as_str(),
                &agent.cwd,
                &identity.executable,
            ),
            background: agent.background,
            turn_started_ms: agent.turn_started_ms,
        };
        if let Some(pane) = pane {
            described.project = pane.project().to_owned();
            described.cwd.clone_from(&pane.cwd);
            described.pane.clone_from(&pane.id);
            described.window.clone_from(&pane.window);
            described.tmux_session_id.clone_from(&pane.session);
            described.tmux_session_name.clone_from(&pane.session_name);
            described.managed = pane.managed_project.is_some();
            described.pane_index = pane.index;
            described.window_index = pane.window_index;
            described.window_name.clone_from(&pane.window_name);
        }
        described
    }

    fn message_target(&self, id: &str) -> Result<(String, String, String, Option<PathBuf>)> {
        if let Some(identity) = self.agents.get(id) {
            let conversation = conversation_key(
                &identity.boot,
                &identity.provider,
                identity.pid,
                &identity.start,
                &identity.session_id,
            );
            return Ok((
                identity.provider.to_string(),
                identity.session_id.clone(),
                conversation,
                self.transcript_paths.get(id).cloned().or_else(|| {
                    history::session_file(
                        &identity.boot,
                        &identity.provider,
                        identity.pid,
                        &identity.start,
                        &identity.session_id,
                    )
                }),
            ));
        }
        if let Some(entry) = self.archives.get(id) {
            let conversation = conversation_key(
                &entry.boot,
                &entry.provider,
                entry.pid,
                &entry.process_start,
                &entry.session_id,
            );
            let hint = self.transcript_paths.get(id).cloned().or_else(|| {
                (!entry.session_file.is_empty()).then(|| entry.session_file.clone().into())
            });
            return Ok((
                entry.provider.clone(),
                entry.session_id.clone(),
                conversation,
                hint,
            ));
        }
        bail!("Unknown agent handle; call list_agents or list_history first")
    }

    /// Whether a conversation key names a live agent or a recorded conversation.
    fn known_conversation(&mut self, key: &str) -> Result<bool> {
        let (_, panes) = self.snapshot()?;
        let mut live = panes
            .iter()
            .flat_map(|pane| &pane.agents)
            .chain(self.unplaced.iter().map(|found| &found.agent));
        if live.any(|agent| {
            vendetta_agents::agents::names::key(&agent.provider, agent.pid, &agent.session_id)
                == key
        }) {
            return Ok(true);
        }
        Ok(history::refresh(&panes, &self.unplaced, 2000)
            .iter()
            .any(|entry| vendetta_agents::agents::lifecycle::conversation(entry) == key)
            || !history::recorded(key).is_empty())
    }

    /// The provider, session, and transcript hint of the live agent or
    /// recorded conversation a conversation key names.
    fn conversation(&mut self, key: &str) -> Result<(String, String, Option<PathBuf>)> {
        let (_, panes) = self.snapshot()?;
        let live = panes
            .iter()
            .filter(|pane| !pane.dead)
            .flat_map(|pane| &pane.agents)
            .chain(self.unplaced.iter().map(|found| &found.agent));
        let unplaced = &self.unplaced;
        conversation_target(
            key,
            live,
            |agent| {
                history::session_file(
                    vendetta_ui_common::process::boot_id(),
                    agent.provider.as_str(),
                    agent.pid,
                    &discovery::process_start(agent.pid),
                    &agent.session_id,
                )
            },
            || history::refresh(&panes, unplaced, 2000),
        )
        .context("Unknown conversation")
    }

    /// The slash commands a message can run in the live agent or recorded
    /// conversation a conversation key names, a live agent first. A live
    /// agent whose bridge reports them is asked through it; a recorded
    /// conversation resumes into a terminal.
    fn commands(
        &mut self,
        key: &str,
        recorded: Option<history::Entry>,
    ) -> Result<vendetta_agents::agents::harness::commands::Commands> {
        use vendetta_agents::agents::harness::commands;
        let (_, panes) = self.snapshot()?;
        let placed = panes
            .iter()
            .filter(|pane| !pane.dead)
            .flat_map(|pane| pane.agents.iter().map(move |agent| (agent, Some(pane))));
        let live = placed
            .chain(self.unplaced.iter().map(|found| (&found.agent, None)))
            .find(|(agent, _)| {
                vendetta_agents::agents::names::key(&agent.provider, agent.pid, &agent.session_id)
                    == key
            });
        if let Some((agent, pane)) = live {
            let start = discovery::process_start(agent.pid);
            // A bridge that cannot answer leaves the vendored list.
            let reported = vendetta_agents::agents::interactive::read_commands(agent, &start)
                .ok()
                .flatten();
            let cwd = if agent.cwd.is_empty() {
                pane.map_or("", |pane| pane.cwd.as_str())
            } else {
                &agent.cwd
            };
            return Ok(commands::list(commands::Agent {
                provider: &agent.provider,
                reported,
                terminal: pane.is_some(),
                cwd,
            }));
        }
        let entry = match recorded {
            Some(entry) => entry,
            None => history::refresh(&panes, &self.unplaced, 2000)
                .into_iter()
                .find(|entry| vendetta_agents::agents::lifecycle::conversation(entry) == key)
                .context("Unknown conversation")?,
        };
        let provider =
            vendetta_base::harnesses::id_of(&entry.provider).context("Unknown provider")?;
        Ok(commands::list(commands::Agent {
            provider,
            reported: None,
            terminal: true,
            cwd: &entry.cwd,
        }))
    }

    /// The agent and the pane that shows it, if any.
    /// A live bridged session's own cost, and its account's limits from every
    /// reading there is: its harness's cache on disk, which it refreshes only now
    /// and then, and each of the account's live sessions' Mod, which reads them
    /// from every response. Best effort.
    fn live_usage(&mut self, id: &str, info: &mut vendetta_agents::agents::harness::info::Info) {
        let Ok((_, agent)) = self.resolve(id) else {
            return;
        };
        let Some(start) = self.agents.get(id).map(|identity| identity.start.clone()) else {
            return;
        };
        let Ok(Some((own, config))) =
            vendetta_agents::agents::interactive::read_usage(&agent, &start)
        else {
            return;
        };
        if let (Some(session), Some(cost)) = (info.session.as_mut(), own.cost_usd) {
            session.cost_usd = Some(cost);
        }
        let mut readings = vec![own];
        // A conversation with no response yet has no transcript to find the
        // account's cache by; the helper names its configuration.
        if let Some(config) = &config {
            readings.extend(self.account_readings(config, Some(agent.pid)));
        }
        merge_live_limits(&agent.provider, info, config, readings);
    }

    /// What every live bridged session of the account `config` names, but
    /// `except`, read of its limits as of its last response.
    fn account_readings(
        &mut self,
        config: &Path,
        except: Option<u32>,
    ) -> Vec<vendetta_harness::native::Usage> {
        let Ok((_, panes)) = self.snapshot() else {
            return Vec::new();
        };
        let same = |theirs: &Path| {
            theirs == config
                || fs::canonicalize(theirs).ok().is_some_and(|theirs| {
                    fs::canonicalize(config).is_ok_and(|config| config == theirs)
                })
        };
        let mut readings = Vec::new();
        let others = panes
            .iter()
            .filter(|pane| !pane.dead)
            .flat_map(|pane| pane.agents.iter().map(move |other| (Some(pane), other)))
            .chain(self.unplaced.iter().map(|found| (None, &found.agent)))
            .filter(|(_, other)| {
                vendetta_agents::agents::harness::capabilities(other.provider.as_str()).has_mod
                    && Some(other.pid) != except
            });
        for (pane, other) in others {
            let start = Self::identity(pane, other).start;
            if let Ok(Some((usage, Some(theirs)))) =
                vendetta_agents::agents::interactive::read_usage(other, &start)
                && same(&theirs)
            {
                readings.push(usage);
            }
        }
        readings
    }

    /// This connection's handle for the live agent of a conversation, if one runs.
    fn live_handle(&mut self, conversation: &str) -> Option<String> {
        let listing = self.call("list_agents", json!({})).ok()?;
        listing["agents"]
            .as_array()?
            .iter()
            .find(|agent| agent["conversation_key"] == conversation)
            .and_then(|agent| agent["id"].as_str())
            .map(str::to_owned)
    }

    /// The process of a conversation's live agent, if one runs.
    fn live_pid(&mut self, conversation: &str) -> Option<u32> {
        let listing = self.call("list_agents", json!({})).ok()?;
        listing["agents"]
            .as_array()?
            .iter()
            .find(|agent| agent["conversation_key"] == conversation)
            .and_then(|agent| agent["pid"].as_u64())
            .and_then(|pid| u32::try_from(pid).ok())
    }

    fn resolve(&mut self, id: &str) -> Result<(Option<Pane>, Agent)> {
        self.resolve_scan(id).map(|(pane, agent, _)| (pane, agent))
    }

    /// Runs a read that composes several listings (the overview)
    /// on one scan of /proc and the terminals instead of one per listing: the
    /// newest no older than `age`, or a fresh one. Never for a write: its
    /// guards scan freshly.
    /// Runs `read` on one scan of this moment, or the open scope's: a
    /// listing and what it adds, such as its sandboxes' attach panes, take
    /// one snapshot between them, not one each.
    pub(crate) fn one_moment<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> T {
        if self.scope.is_some() {
            return read(self);
        }
        self.one_scan(std::time::Duration::ZERO, read)
    }

    fn one_scan<T>(&mut self, age: std::time::Duration, read: impl FnOnce(&mut Self) -> T) -> T {
        let since = self
            .recent_scan(age)
            .map_or_else(std::time::Instant::now, |scan| scan.at);
        let outer = self.scope.replace(since);
        let result = read(self);
        self.scope = outer;
        result
    }

    /// [`Self::resolve`] for a read that checks the agent again with
    /// [`Self::still`] once it has read: the scan before it only picks the
    /// exact process to read, so one this connection took in the last
    /// [`RECENT_SCAN`] serves.
    fn resolve_recent(&mut self, id: &str) -> Result<(Option<Pane>, Agent)> {
        let expected = self
            .agents
            .get(id)
            .context("Unknown agent handle; call list_agents first")?
            .clone();
        if let Some(scan) = self.recent_scan(recent_read())
            && let Some((pane, agent)) = Self::find(&expected, &scan.panes, &scan.unplaced)?
        {
            return Ok((pane, agent));
        }
        self.resolve(id)
    }

    /// The newest scan no older than `age` a read may reuse: this
    /// connection's, or the worker's when newer. Within a read's scope it
    /// stays the scope's, so every listing it composes is of one moment.
    /// On the coordinator's link, one younger than [`RELAYED_READ`] serves
    /// whatever but a launch changed since.
    fn recent_scan(&mut self, age: std::time::Duration) -> Option<Arc<Scan>> {
        if self.adopts
            && self.scope.is_none()
            && let Some(scan) = self.shared.as_ref().and_then(SharedScan::latest)
            && self.recent.as_ref().is_none_or(|own| own.at < scan.at)
            && self.forgotten.is_none_or(|at| at < scan.at)
        {
            self.recent = Some(scan);
        }
        let relayed = self.coordinator_link;
        self.recent.clone().filter(|scan| {
            let age_of = scan.at.elapsed();
            (age_of < age && scan.generation == scan_generation())
                || (relayed
                    && age_of < age.min(RELAYED_READ)
                    && scan.launches == launch_generation())
        })
    }

    /// That the processes a read reached are still the agent's: its own and
    /// its pane's, by pid and start time, running the same executable. What
    /// a read returns is the owner's to see, never permission to write, so
    /// this stands in for a fresh scan after it; writes resolve freshly.
    fn still(&self, id: &str) -> Result<()> {
        let identity = self
            .agents
            .get(id)
            .context("Unknown agent handle; call list_agents first")?;
        let same = !identity.start.is_empty()
            && discovery::process_start(identity.pid) == identity.start
            && (identity.pane.is_empty()
                || (!identity.pane_start.is_empty()
                    && discovery::process_start(identity.pane_pid) == identity.pane_start))
            && vendetta_protocol::process::executable(identity.pid).unwrap_or_default()
                == identity.executable;
        if !same {
            return Err(Stale.into());
        }
        Ok(())
    }

    /// The live agent of `expected` in a scan, if it shows it.
    fn find(
        expected: &Identity,
        panes: &[Pane],
        unplaced: &[Discovered],
    ) -> Result<Option<(Option<Pane>, Agent)>> {
        let found = panes.iter().filter(|pane| !pane.dead).find_map(|pane| {
            pane.agents
                .iter()
                .find(|agent| Self::identity(Some(pane), agent) == *expected)
                .map(|agent| (pane.clone(), agent.clone()))
        });
        if let Some((pane, agent)) = found {
            ensure!(
                !expected.start.is_empty() && !expected.pane_start.is_empty(),
                "Agent process identity unavailable"
            );
            return Ok(Some((Some(pane), agent)));
        }
        if let Some(found) = unplaced
            .iter()
            .find(|found| Self::identity(None, &found.agent) == *expected)
        {
            ensure!(
                !expected.start.is_empty(),
                "Agent process identity unavailable"
            );
            return Ok(Some((None, found.agent.clone())));
        }
        Ok(None)
    }

    /// [`Self::resolve`], with the panes of the scan that found the agent.
    fn resolve_scan(&mut self, id: &str) -> Result<(Option<Pane>, Agent, Vec<Pane>)> {
        let expected = self
            .agents
            .get(id)
            .context("Unknown agent handle; call list_agents first")?
            .clone();
        let (_, panes) = self.snapshot()?;
        match Self::find(&expected, &panes, &self.unplaced)? {
            Some((pane, agent)) => Ok((pane, agent, panes)),
            None => Err(Stale.into()),
        }
    }

    fn controllable(&mut self, id: &str) -> Result<(Option<Pane>, Agent)> {
        self.controllable_scan(id)
            .map(|(pane, agent, _)| (pane, agent))
    }

    /// [`Self::controllable`], with the panes of the scan that found the agent.
    fn controllable_scan(&mut self, id: &str) -> Result<(Option<Pane>, Agent, Vec<Pane>)> {
        self.controllable_from(id, false)
    }

    /// [`Self::controllable_scan`], from the newest scan of the last
    /// [`recent_read`] and the process table it read when `recent`: only for
    /// a status that every action then checks again freshly.
    fn controllable_from(
        &mut self,
        id: &str,
        recent: bool,
    ) -> Result<(Option<Pane>, Agent, Vec<Pane>)> {
        let scan = if recent {
            self.recent_scan(recent_read())
        } else {
            None
        };
        let reused = match scan {
            Some(scan) => {
                let expected = self
                    .agents
                    .get(id)
                    .context("Unknown agent handle; call list_agents first")?;
                Self::find(expected, &scan.panes, &scan.unplaced)?
                    .map(|(pane, agent)| (pane, agent, scan.panes.clone(), scan.processes.clone()))
            }
            _ => None,
        };
        let (pane, agent, panes, processes) = match reused {
            Some(found) => found,
            None => {
                let (pane, agent, panes) = self.resolve_scan(id)?;
                // Of the table, only the agent and the caller's ancestry are read.
                let mut processes = ancestors(self.caller());
                if let Some(info) = vendetta_protocol::process::info(agent.pid) {
                    processes.insert(agent.pid, info);
                }
                (pane, agent, panes, std::sync::Arc::new(processes))
            }
        };
        ensure!(
            pane.as_ref().is_none_or(|pane| pane.agents.len() == 1),
            InputBlockReason::AmbiguousPane
        );
        ensure!(
            processes
                .get(&agent.pid)
                .is_some_and(|(_, name)| !vendetta_agents::terminals::terminal::is_shell(name)),
            "Agent has exited into a shell"
        );
        let mut parent = self.caller();
        let mut ancestry_complete = false;
        for _ in 0..128 {
            ensure!(
                parent != agent.pid && pane.as_ref().is_none_or(|pane| parent != pane.pid),
                InputBlockReason::OwnTerminal
            );
            if parent == 0 {
                ancestry_complete = true;
                break;
            }
            parent = processes
                .get(&parent)
                .context("Cannot establish control process ancestry")?
                .0;
        }
        ensure!(
            ancestry_complete,
            "Cannot establish control process ancestry"
        );
        ensure!(
            vendetta_protocol::process::foreground(agent.pid)
                .context("The agent's process is gone")?,
            InputBlockReason::NotForeground
        );
        Ok((pane, agent, panes))
    }

    fn writable(&mut self, id: &str, allow_running: bool) -> Result<(Option<Pane>, Agent)> {
        let (pane, agent) = self.controllable(id)?;
        ensure!(
            matches!(agent.state, State::Idle | State::Input | State::Limited)
                || (allow_running && agent.state == State::Running),
            if agent.state == State::Approval {
                InputBlockReason::Approval
            } else {
                InputBlockReason::UnknownState
            }
        );
        Ok((pane, agent))
    }

    /// Where a prompt goes: `None` through the native bridge, else the pinned
    /// terminal. Slash commands belong to the provider's own input box.
    fn prompt_preflight(
        &mut self,
        id: &str,
        allow_running: bool,
        command: bool,
    ) -> Result<Option<Box<dyn Input>>, InputBlockReason> {
        let (pane, agent) = self
            .writable(id, allow_running)
            .map_err(InputBlockReason::from_error)?;
        if agent.question_pending {
            return Err(InputBlockReason::QuestionPending);
        }
        let start = &self
            .agents
            .get(id)
            .ok_or(InputBlockReason::Unavailable)?
            .start;
        let inspection = vendetta_agents::agents::interactive::inspect(&agent, start)
            .map_err(|_| InputBlockReason::NativeInspection)?;
        if inspection
            .as_ref()
            .is_some_and(|inspection| inspection.question.is_some())
        {
            return Err(InputBlockReason::QuestionPending);
        }
        if inspection.as_ref().is_some_and(|inspection| {
            inspection.terminal_prompt.is_some() || inspection.dialog.is_some()
        }) {
            return Err(InputBlockReason::TerminalPrompt);
        }
        if vendetta_agents::agents::harness::capabilities(agent.provider.as_str()).has_mod
            && !inspection
                .as_ref()
                .is_some_and(|inspection| inspection.can_submit == Some(true))
        {
            return Err(InputBlockReason::NativeInspection);
        }
        // Pin the terminal, then repeat identity, foreground and state guards.
        // Native bridges queue text themselves; other agents need a terminal.
        let native = vendetta_agents::agents::harness::capabilities(agent.provider.as_str())
            .has_mod
            || (!command
                && inspection
                    .as_ref()
                    .is_some_and(|inspection| inspection.text_supported));
        // Typed input with a picker or dialog on screen would go to it, the
        // Enter picking (Codex's model picker, omp's /tree); native input goes.
        if !native
            && vendetta_agents::agents::dialogs::pane_blocker(
                &agent,
                pane.as_ref(),
                &*self.terminals,
            )
            .is_some()
        {
            return Err(InputBlockReason::TerminalPrompt);
        }
        let target = match &pane {
            _ if native => None,
            Some(pane) => Some(
                self.terminals
                    .pin(pane)
                    .map_err(|_| InputBlockReason::Unavailable)?,
            ),
            None => return Err(InputBlockReason::NoTerminal),
        };
        let (_, agent) = self
            .writable(id, allow_running)
            .map_err(InputBlockReason::from_error)?;
        if agent.question_pending {
            return Err(InputBlockReason::QuestionPending);
        }
        Ok(target)
    }

    fn shutdown_target(&mut self, id: &str, guard_state: bool) -> Result<(Option<Pane>, Agent)> {
        if !guard_state {
            return self.controllable(id);
        }
        let (_, agent) = self.writable(id, true)?;
        ensure!(!agent.question_pending, InputBlockReason::QuestionPending);
        let start = &self
            .agents
            .get(id)
            .context("Agent identity unavailable")?
            .start;
        let inspection = vendetta_agents::agents::interactive::inspect(&agent, start)?;
        ensure!(
            !inspection.is_some_and(|inspection| inspection.question.is_some()),
            InputBlockReason::QuestionPending
        );
        let (current_pane, current) = self.writable(id, true)?;
        ensure!(!current.question_pending, InputBlockReason::QuestionPending);
        // Inspection can involve provider IPC. Recheck state and exact identity
        // afterward, immediately before returning the shutdown target.
        Ok((current_pane, current))
    }

    fn close_agent(
        &mut self,
        id: &str,
        guard_state: bool,
    ) -> Result<vendetta_protocol::rpc::agents::Closed> {
        use vendetta_protocol::rpc::agents::Closed;
        let closed = |terminated: bool| Closed {
            id: id.to_owned(),
            terminated,
            ..Closed::default()
        };
        let rejected = || Closed {
            rejected: true,
            ..closed(false)
        };
        let (_, agent) = match self.shutdown_target(id, guard_state) {
            Ok(target) => target,
            Err(_) => return Ok(rejected()),
        };
        let identity = self.agents.get(id).context("Agent identity unavailable")?;
        if identity.executable.as_os_str().is_empty() {
            return Ok(rejected());
        }
        let key = process_key(
            &identity.boot,
            &identity.provider,
            identity.pid,
            &identity.start,
        );
        let (pid, start) = (identity.pid, identity.start.clone());
        let process = match AgentProcess::pin(agent.pid) {
            Ok(process) => process,
            Err(_) => return Ok(rejected()),
        };
        // The pidfd pins a process, not its session or terminal. Refresh all
        // identity, ambiguity, ancestor and foreground checks after opening it.
        if self.shutdown_target(id, guard_state).is_err() {
            return Ok(rejected());
        }
        // A declared agent the owner stops is paused; nobody else stops one.
        let keys = self.identity_keys(id)?;
        if vendetta_agents::agents::bindings::is_declared(&keys.0, &keys.1) {
            // A schedule or a shell is no owner either.
            if !self.is_owner() {
                return Ok(Closed {
                    reason: Some(
                        "declared: its project's vendetta.toml keeps it running; only the owner stops it"
                            .into(),
                    ),
                    ..rejected()
                });
            }
            let paused = vendetta_agents::agents::bindings::pause(&[&keys.0, &keys.1])?;
            // Not stopped after all: not paused either.
            if let Err(error) = process.terminate() {
                let _ = vendetta_agents::agents::bindings::unpause(
                    &paused,
                    &[keys.0.clone(), keys.1.clone()],
                );
                return Err(error);
            }
        } else {
            process.terminate()?;
        }
        vendetta_agents::agents::stopping::record(&key, pid, &start);
        // Still running past the wait: it is stopping, and may be force stopped.
        if !process.exited(vendetta_protocol::deadline("CLOSE_EXIT", CLOSE_EXIT))? {
            return Ok(Closed {
                stopping: true,
                ..closed(false)
            });
        }
        vendetta_agents::agents::stopping::forget(&key);
        Ok(closed(true))
    }

    /// Force stop: SIGKILL to the exact process a Stop did not end. Any other
    /// process, a new run of the conversation included, is refused.
    fn kill_agent(&mut self, id: &str) -> Result<vendetta_protocol::rpc::agents::Killed> {
        use vendetta_protocol::rpc::agents::Killed;
        let rejected = |reason: &str| Killed {
            id: id.to_owned(),
            killed: false,
            rejected: true,
            reason: Some(reason.to_owned()),
        };
        let Ok((_, agent)) = self.controllable(id) else {
            return Ok(rejected(
                "It is no longer running; nothing was force stopped.",
            ));
        };
        let identity = self.agents.get(id).context("Agent identity unavailable")?;
        let key = process_key(
            &identity.boot,
            &identity.provider,
            identity.pid,
            &identity.start,
        );
        if identity.executable.as_os_str().is_empty()
            || agent.pid != identity.pid
            || vendetta_agents::agents::stopping::since(&key).is_none()
        {
            return Ok(rejected(
                "not_stopping: Force stop ends only an agent a Stop did not end; stop it first.",
            ));
        }
        let Ok(process) = AgentProcess::pin(agent.pid) else {
            return Ok(rejected(
                "It is no longer running; nothing was force stopped.",
            ));
        };
        // The pidfd pins a process: check that it is still the stopped one.
        if self.controllable(id).is_err()
            || vendetta_agents::agents::stopping::since(&key).is_none()
        {
            return Ok(rejected(
                "It is no longer running; nothing was force stopped.",
            ));
        }
        process.kill()?;
        process.wait_for_exit(vendetta_protocol::deadline("CLOSE_EXIT", CLOSE_EXIT))?;
        vendetta_agents::agents::stopping::forget(&key);
        Ok(Killed {
            id: id.to_owned(),
            killed: true,
            ..Killed::default()
        })
    }

    /// Whether the agent may be stopped for inactivity, and its activity key.
    /// `recent` reuses the newest recent scan, for the status only:
    /// a stop checks again freshly, twice.
    fn idle_target(&mut self, id: &str, recent: bool) -> Result<(history::Entry, String)> {
        let (pane, agent, panes) = self.controllable_from(id, recent)?;
        let pane = pane.context(InputBlockReason::NoTerminal)?;
        ensure!(pane.managed_project.is_some(), "unmanaged agent");
        ensure!(
            !vendetta_agents::agents::master_start::is_master(
                vendetta_agents::agents::master_start::project(self.terminals.socket())?,
                pane.project(),
                &agent.cwd,
            ),
            "protected master"
        );
        ensure!(
            vendetta_agents::agents::harness::capabilities(agent.provider.as_str()).transcripts,
            "unsupported provider"
        );
        let identity = self
            .agents
            .get(id)
            .context("missing process identity")?
            .clone();
        let (state, question, stale) = idle_state(&agent, &identity.start);
        ensure!(
            matches!(state, State::Idle | State::Input),
            "agent is not safely idle"
        );
        ensure!(!question, "native question pending");
        ensure!(
            !identity.executable.as_os_str().is_empty(),
            "missing executable identity"
        );
        // The scan that found the agent also shows any other live process
        // of its conversation.
        ensure!(
            !panes
                .iter()
                .flat_map(|other| &other.agents)
                .chain(self.unplaced.iter().map(|found| &found.agent))
                .any(|other| other.pid != agent.pid
                    && other.provider == agent.provider
                    && other.session_id == agent.session_id),
            "conversation has multiple live processes"
        );
        let inspection =
            match vendetta_agents::agents::interactive::inspect(&agent, &identity.start) {
                Ok(inspection) => inspection,
                // A stale Mod's helper may be gone or hung: what it last knew stands in.
                Err(_) if stale => None,
                Err(error) => return Err(error),
            };
        ensure!(
            !inspection
                .as_ref()
                .is_some_and(|inspection| inspection.question.is_some()),
            "native question pending"
        );
        ensure!(
            !vendetta_agents::agents::harness::capabilities(agent.provider.as_str()).has_mod
                || stale
                || inspection
                    .as_ref()
                    .is_some_and(|inspection| inspection.can_submit == Some(true)),
            "native bridge is not ready"
        );
        self.composer_empty(&agent, &pane, stale)?;
        let mut entry = history::live_entries(std::slice::from_ref(&pane), &[])
            .into_iter()
            .find(|entry| entry.pid == agent.pid)
            .context("missing exact history identity")?;
        let hint = history::session_file(
            &identity.boot,
            &identity.provider,
            identity.pid,
            &identity.start,
            &identity.session_id,
        );
        let file = vendetta_agents::agents::harness::resolve_session_file(
            &agent.provider,
            &agent.session_id,
            hint.as_deref(),
        )?
        .context("missing durable transcript")?;
        entry.session_file = file.to_str().context("non-UTF8 transcript")?.into();
        self.terminals.validate_idle_restore(
            &entry,
            identity.pane_pid,
            &identity.pane_start,
            false,
        )?;
        let key = self.idle_activity_key(&identity, &pane, &file)?;
        Ok((entry, key))
    }

    /// A bridged agent's composer shows no unsent text, which is activity;
    /// with its bridge stale, nothing else vouches that it shows at all.
    fn composer_empty(&self, agent: &Agent, pane: &Pane, stale: bool) -> Result<()> {
        if !vendetta_agents::agents::harness::capabilities(agent.provider.as_str()).has_mod {
            return Ok(());
        }
        let composer = self.terminals.screen(pane).ok().and_then(|screen| {
            vendetta_agents::agents::harness_link::link(agent.provider.as_str())
                .ok()?
                .get()
                .composer(&screen.text)
                .ok()
                .flatten()
        });
        ensure!(composer != Some(true), "unsent text in its prompt");
        ensure!(!stale || composer == Some(false), "its prompt is not shown");
        Ok(())
    }

    fn idle_activity_key(&self, identity: &Identity, pane: &Pane, path: &Path) -> Result<String> {
        let revision = self
            .terminals
            .input_revision(&identity.server, &identity.pane)?;
        // Visibility is window/pane-local: an attached project shell must not
        // hold its hidden background agents, and a forgotten terminal showing
        // an agent must not hold it forever.
        let viewers = self.terminals.pane_viewers(pane)?;
        Ok(serialized_key(
            "idle-input",
            &[&idle_activity_key(identity, path)?, &revision, &viewers],
        ))
    }

    fn idle_agent_status(&mut self, id: &str) -> vendetta_protocol::rpc::agents::IdleStatus {
        let (eligible, reason, activity_key) = match self.idle_target(id, true) {
            Ok((_, key)) => (true, "safely idle".to_owned(), key),
            Err(error) => (false, error.to_string(), String::new()),
        };
        vendetta_protocol::rpc::agents::IdleStatus {
            id: id.to_owned(),
            eligible,
            reason,
            activity_key,
        }
    }

    /// An agent's conversation and process keys, from its identity.
    /// A conversation key the agent whose process key is `key` has had, as
    /// `wanted` takes it: an identity listed before its provider named the
    /// conversation stays beside the one listed after.
    fn conversation_of_process(&self, key: &str, wanted: impl Fn(&str) -> bool) -> Option<String> {
        self.agents.keys().find_map(|id| {
            let (conversation, process) = self.identity_keys(id).ok()?;
            (process == key && wanted(&conversation)).then_some(conversation)
        })
    }

    fn identity_keys(&self, id: &str) -> Result<(String, String)> {
        let identity = self.agents.get(id).context("Agent identity unavailable")?;
        let provider = identity.provider.clone();
        Ok((
            vendetta_protocol::conversation_key(
                &identity.boot,
                &provider,
                identity.pid,
                &identity.start,
                &identity.session_id,
            ),
            process_key(&identity.boot, &provider, identity.pid, &identity.start),
        ))
    }

    fn close_idle_agent(
        &mut self,
        args: vendetta_protocol::rpc::agents::CloseIdleAgent,
    ) -> Result<vendetta_protocol::rpc::agents::ClosedIdle> {
        self.close_idle(args, false)
    }

    /// The project files' reconciler stops a declared agent its file lets
    /// stop while idle, behind every check `close_idle_agent` makes; it is
    /// marked idle-stopped before the signal, so it is not restarted.
    pub(crate) fn close_idle_declared(
        &mut self,
        id: &str,
        activity_key: &str,
    ) -> Result<vendetta_protocol::rpc::agents::ClosedIdle> {
        self.close_idle(
            vendetta_protocol::rpc::agents::CloseIdleAgent {
                id: id.to_owned(),
                activity_key: activity_key.to_owned(),
            },
            true,
        )
    }

    fn close_idle(
        &mut self,
        args: vendetta_protocol::rpc::agents::CloseIdleAgent,
        declared_stop: bool,
    ) -> Result<vendetta_protocol::rpc::agents::ClosedIdle> {
        let id = &args.id;
        let closed = |terminated: bool| vendetta_protocol::rpc::agents::ClosedIdle {
            id: id.clone(),
            terminated,
            rejected: !terminated,
        };
        let rejected = || closed(false);
        // Its project file keeps it running: stopping it idle would only
        // restart it, unless the file lets it stop and the reconciler does.
        let declared = self
            .identity_keys(id)
            .ok()
            .filter(|(conversation, process)| {
                vendetta_agents::agents::bindings::is_declared(conversation, process)
            });
        if declared.is_some() != declared_stop {
            return Ok(rejected());
        }
        let Ok((entry, key)) = self.idle_target(id, false) else {
            return Ok(rejected());
        };
        if key != args.activity_key {
            return Ok(rejected());
        }
        let Ok(process) = AgentProcess::pin(entry.pid) else {
            return Ok(rejected());
        };
        let identity = self.agents.get(id).context("missing identity")?;
        if self
            .terminals
            .validate_idle_restore(&entry, identity.pane_pid, &identity.pane_start, true)
            .is_err()
        {
            return Ok(rejected());
        }
        // A persistence failure is a definite rejection, never a stop attempt.
        if history::save_before_idle_stop(&entry).is_err() {
            return Ok(rejected());
        }
        let Ok((current, key)) = self.idle_target(id, false) else {
            return Ok(rejected());
        };
        if key != args.activity_key || current.agent_key() != entry.agent_key() {
            return Ok(rejected());
        }
        let Ok((_, inspected)) = self.controllable(id) else {
            return Ok(rejected());
        };
        let start = &self.agents.get(id).context("missing identity")?.start;
        let (_, _, stale) = idle_state(&inspected, start);
        match vendetta_agents::agents::interactive::inspect(&inspected, start) {
            Ok(Some(inspection))
                if inspection.question.is_some()
                    || (vendetta_agents::agents::harness::capabilities(
                        inspected.provider.as_str(),
                    )
                    .has_mod
                        && !stale
                        && inspection.can_submit != Some(true)) =>
            {
                return Ok(rejected());
            }
            Ok(None)
                if vendetta_agents::agents::harness::capabilities(inspected.provider.as_str())
                    .has_mod
                    && !stale =>
            {
                return Ok(rejected());
            }
            Err(_) if !stale => return Ok(rejected()),
            _ => {}
        }
        // Refresh after native IPC and transcript/profile I/O, then check the
        // revision one final time immediately before the exact pidfd signal.
        let Ok((Some(pane), agent)) = self.controllable(id) else {
            return Ok(rejected());
        };
        let (state, question, stale) = idle_state(
            &agent,
            &self.agents.get(id).context("missing identity")?.start,
        );
        if pane.managed_project.is_none()
            || !matches!(state, State::Idle | State::Input)
            || question
            || self.composer_empty(&agent, &pane, stale).is_err()
            || self
                .idle_activity_key(
                    self.agents.get(id).context("missing identity")?,
                    &pane,
                    Path::new(&current.session_file),
                )
                .ok()
                .as_deref()
                != Some(args.activity_key.as_str())
        {
            return Ok(rejected());
        }
        let marked = match &declared {
            Some((conversation, process)) => {
                let marked =
                    vendetta_agents::agents::bindings::idle_stopping(&[conversation, process])?;
                if marked.is_empty() {
                    return Ok(rejected());
                }
                marked
            }
            None => Vec::new(),
        };
        if let Err(error) = process.terminate() {
            let _ = vendetta_agents::agents::bindings::idle_unstop(&marked);
            return Err(error);
        }
        process.wait_for_exit(vendetta_protocol::deadline("CLOSE_EXIT", CLOSE_EXIT))?;
        Ok(closed(true))
    }

    pub(super) fn send_image(
        &mut self,
        id: &str,
        images: &[vendetta_media::Image],
        text: &str,
    ) -> Result<Value> {
        let receipt = |submitted: bool| {
            serde_json::to_value(vendetta_protocol::rpc::plugins::Receipt {
                id: id.to_owned(),
                submitted,
                completed: submitted.then_some(false),
                rejected: !submitted,
                ..Default::default()
            })
        };
        let (_, agent) = match self.writable(id, true) {
            Ok(target) => target,
            Err(_) => return Ok(receipt(false)?),
        };
        if agent.question_pending || text.len() > 64 * 1024 {
            return Ok(receipt(false)?);
        }
        // A provider with no native images gets them as files written here,
        // as a messaging plugin on this machine writes them: whoever sent the
        // bytes (a sandbox's host, another worker, the coordinator's app) has
        // no path on this disk.
        if !vendetta_agents::agents::harness::capabilities(agent.provider.as_str()).native_images {
            let prompt = vendetta_people::people::sandboxes::inside::photo_prompt(images, text)?;
            return self.call("send_message", json!({"id": id, "text": prompt}));
        }
        let start = &self
            .agents
            .get(id)
            .context("Agent identity unavailable")?
            .start;
        match vendetta_agents::agents::interactive::send_image(&agent, start, images, text) {
            Ok(()) => {
                self.prompted(id);
                Ok(receipt(true)?)
            }
            Err(error) if vendetta_agents::agents::interactive::rejected(&error) => {
                Ok(receipt(false)?)
            }
            Err(error) => Err(error),
        }
    }

    fn discover_sessions(&mut self) -> Result<Vec<TmuxSession>> {
        let (current, found) = self.terminals.sessions()?;
        if found.is_empty() {
            return Ok(Vec::new());
        }
        let (server, panes) = self.snapshot()?;
        ensure!(
            current == server,
            "Tmux server changed during session discovery"
        );
        // Match a newly opened chooser's history, grouping each project at its
        // highest-ranked agent. Terminal activity alone misses use from chats and the apps.
        let mut ranks = HashMap::new();
        for (rank, entry) in history::refresh(&panes, &self.unplaced, usize::MAX)
            .into_iter()
            .enumerate()
        {
            ranks.entry(entry.project).or_insert(rank);
        }
        let mut sessions = Vec::new();
        for session in found {
            let server = if session.server.is_empty() {
                server.clone()
            } else {
                session.server.clone()
            };
            let identity = SessionIdentity {
                server: server.clone(),
                session_id: session.id.clone(),
            };
            let id = if let Some((id, _)) = self
                .tmux_sessions
                .iter()
                .find(|(_, existing)| **existing == identity)
            {
                id.clone()
            } else {
                self.next += 1;
                let id = format!("tmux-session-{}-{}", self.namespace, self.next);
                self.tmux_sessions.insert(id.clone(), identity);
                id
            };
            sessions.push(TmuxSession {
                id,
                tmux_session_id: session.id,
                tmux_session_name: session.name,
                cwd: session.cwd,
                attached_clients: session.attached_clients,
                server,
                activity: session.activity,
            });
        }
        // Chats first, the Master's and the chats' project; then by use.
        sessions.sort_unstable_by(|a, b| {
            let chats =
                |session: &TmuxSession| session.tmux_session_name != vendetta_protocol::CHATS;
            chats(a)
                .cmp(&chats(b))
                .then_with(|| {
                    ranks
                        .get(&a.tmux_session_name)
                        .unwrap_or(&usize::MAX)
                        .cmp(ranks.get(&b.tmux_session_name).unwrap_or(&usize::MAX))
                })
                .then_with(|| b.activity.cmp(&a.activity))
                .then_with(|| a.tmux_session_name.cmp(&b.tmux_session_name))
                .then_with(|| a.tmux_session_id.cmp(&b.tmux_session_id))
        });
        Ok(sessions)
    }

    /// Projects a new agent can start in beyond the open sessions: history's
    /// and project files' folders, and those kept from before, as
    /// [`agents::offered`] picks them. Every folder seen, the open sessions'
    /// too, is kept by its project's name. A sandbox's folder is left to its
    /// sandbox.
    pub(crate) fn known_projects(
        &mut self,
        open: &[(String, String)],
    ) -> Vec<vendetta_protocol::rpc::agents::KnownProject> {
        let state = vendetta_protocol::state_directory();
        let mut found: Vec<(String, String)> = match self.snapshot() {
            Ok((_, panes)) => history::refresh(&panes, &self.unplaced, usize::MAX)
                .into_iter()
                .map(|entry| (entry.project, entry.cwd))
                .collect(),
            Err(_) => Vec::new(),
        };
        found.extend(vendetta_projects::projects::file::folders());
        found.retain(|(name, folder)| !name.is_empty() && !Path::new(folder).starts_with(&state));
        let seen: Vec<(String, String)> = open.iter().chain(&found).cloned().collect();
        let now = chrono::Utc::now().timestamp_millis();
        if let Err(error) = vendetta_projects::projects::colors::remember(&seen, now) {
            eprintln!("vendetta: project folders not kept: {error:#}");
        }
        let kept = vendetta_projects::projects::colors::folders().unwrap_or_default();
        agents::offered(open, &found, &kept, |folder| Path::new(folder).is_dir())
    }

    /// Scheduling must distinguish an empty discovery result from unavailable
    /// process discovery before deciding that it is safe to start another agent.
    pub(crate) fn schedule_agents(&mut self) -> Result<Value> {
        self.schedule_agents_launching(None)
    }

    /// [`Self::schedule_agents`] while a run waits for the agent it just
    /// launched in `launched` (server, pane): that pane's harness process is
    /// not yet listed until its harness reports, and only it is let be.
    pub(crate) fn schedule_agents_launching(
        &mut self,
        launched: Option<(&str, &str)>,
    ) -> Result<Value> {
        let panes = self.terminals.panes()?;
        // This worker's agents alone: a run for another worker's goes there, and
        // another worker's agents carry fleet handles no prompt here resolves.
        let mut listed = self.call("list_agents", json!({"local": true}))?;
        let processes = discovery::processes();
        ensure!(
            processes.contains_key(&std::process::id()),
            "Scheduling process discovery is unavailable"
        );
        let agents = listed["agents"]
            .as_array()
            .context("Invalid agent discovery result")?;
        for pane in panes.iter().filter(|pane| {
            !pane.dead
                && launched.is_none_or(|(server, id)| !(pane.server == server && pane.id == id))
        }) {
            ensure!(
                processes.contains_key(&pane.pid),
                "Pane {} changed during scheduling discovery; refusing to launch",
                pane.id
            );
            for (&pid, (_, name)) in &processes {
                let mut parent = pid;
                let mut belongs = false;
                for _ in 0..128 {
                    if parent == pane.pid {
                        belongs = true;
                        break;
                    }
                    let Some((next, _)) = processes.get(&parent) else {
                        break;
                    };
                    if *next == parent {
                        break;
                    }
                    parent = *next;
                }
                if !belongs {
                    continue;
                }
                // Agents constantly start short-lived children. One that exited
                // since the process listing cannot be an untracked live agent.
                let command = match vendetta_protocol::process::command_line(pid) {
                    Some(command) => command,
                    None if !vendetta_protocol::process::alive(pid) => continue,
                    None => bail!("A pane process is unreadable during scheduling discovery"),
                };
                if let Some(harness) =
                    vendetta_agents::agents::harness::detect::harness(name, &command)
                {
                    ensure!(
                        agents.iter().any(|agent| {
                            agent["pid"].as_u64() == Some(u64::from(pid))
                                && agent["provider"].as_str() == Some(harness.id().as_str())
                                && agent["pane"].as_str() == Some(pane.id.as_str())
                                && agent["server_key"].as_str() == Some(pane.server.as_str())
                        }),
                        "Agent process {pid} in pane {} lacks a stable scheduling identity",
                        pane.id
                    );
                }
            }
        }
        // Private scheduling discovery retains profile-specific transcript locations.
        // Generic session-root discovery cannot safely find isolated Master profiles.
        // Sandboxes' and people's agents, listed with this worker's, carry
        // handles only their route resolves: a schedule's run reaches them
        // through the worker's client, never this listing.
        let agents = listed["agents"]
            .as_array_mut()
            .context("Invalid agent discovery result")?;
        let mut own = Vec::with_capacity(agents.len());
        for mut agent in agents.drain(..) {
            let id = agent["id"].as_str().context("Agent lacks handle")?;
            let Ok((_, _, _, hint)) = self.message_target(id) else {
                continue;
            };
            agent["session_file"] = json!(hint);
            own.push(agent);
        }
        *agents = own;
        Ok(listed)
    }
    /// Gives each live overview agent with an exact transcript its newest
    /// messages as `peek`, oldest first, each one plain paragraph. A transcript
    /// that cannot be read leaves the agent without one.
    fn peek<'a>(
        &mut self,
        lists: impl IntoIterator<Item = &'a mut Vec<vendetta_protocol::rpc::overview::OverviewAgent>>,
    ) {
        let mut peeks = HashMap::new();
        for agents in lists {
            for agent in agents.iter_mut() {
                let id = agent.id.clone();
                let cached = self.peeks.remove(&id);
                // A transcript not found is searched for again only after a while.
                if let Some(Err(missed)) = cached
                    && missed.elapsed() < PEEK_RETRY
                {
                    peeks.insert(id, Err(missed));
                    continue;
                }
                let found = self
                    .message_target(&id)
                    .and_then(|(provider, session_id, _, hint)| {
                        transcripts::peek(
                            &provider,
                            &session_id,
                            hint.as_deref(),
                            cached.as_ref().and_then(|cached| cached.as_ref().ok()),
                        )
                    });
                let Ok(Some(peek)) = found else {
                    peeks.insert(id, Err(std::time::Instant::now()));
                    continue;
                };
                agent.peek = Some(
                    peek.messages
                        .iter()
                        .map(|message| vendetta_protocol::rpc::overview::PeekMessage {
                            owner: message.owner,
                            response: message.response,
                            text: crate::worker::notifications::excerpt(&message.text),
                            ts_ms: message.ts_ms,
                        })
                        .collect(),
                );
                peeks.insert(id, Ok(peek));
            }
        }
        // Only agents still listed keep a cached peek.
        self.peeks = peeks;
    }

    /// The conversation of the agent calling, as the nearest agent among
    /// the caller's ancestors: the agent whose command asks.
    fn launcher(&mut self) -> Option<String> {
        let caller = self.caller();
        let listing = self.call("list_agents", json!({})).ok()?;
        crate::worker::alerts::caller(
            caller,
            &ancestors(caller),
            listing["agents"].as_array()?,
            discovery::process_start,
        )
    }

    /// The calling agent's `list_agents` entry, as [`Self::launcher`] finds it.
    pub(crate) fn calling_agent(&mut self) -> Option<Value> {
        let caller = self.caller();
        let listing = self.call("list_agents", json!({})).ok()?;
        crate::worker::alerts::caller_entry(
            caller,
            &ancestors(caller),
            listing["agents"].as_array()?,
            discovery::process_start,
        )
        .cloned()
    }

    /// The real project session and the Master's folder, never title inference.
    fn master_handle(&mut self, project: &str) -> Result<Option<String>> {
        let (_, panes) = self.snapshot()?;
        let mut candidates = panes
            .iter()
            .filter(|pane| !pane.dead && pane.project() == project)
            .flat_map(|pane| pane.agents.iter().map(move |agent| (pane, agent)))
            .filter(|(_, agent)| vendetta_protocol::is_master_directory(&agent.cwd));
        let Some((pane, agent)) = candidates.next() else {
            return Ok(None);
        };
        ensure!(
            candidates.next().is_none() && pane.agents.len() == 1,
            "Master project has ambiguous live agents"
        );
        let processes = discovery::processes();
        ensure!(
            processes.contains_key(&std::process::id()),
            "Master process discovery unavailable"
        );
        vendetta_agents::agents::launch::ensure_master_panes_absent(
            project,
            panes
                .iter()
                .filter(|other| other.server != pane.server || other.id != pane.id),
            &processes,
        )?;
        let identity = Self::identity(Some(pane), agent);
        ensure!(
            !identity.start.is_empty() && !identity.pane_start.is_empty(),
            "Master process identity unavailable"
        );
        Ok(Some(self.handle(identity)))
    }

    /// Whether the caller is the exact Master of `project` or runs under it.
    /// Terminal-control guards reject a Master ancestor and so do not apply
    /// here; this authorizes the exact Master, not every pane's descendants.
    pub(super) fn caller_is_master(&mut self, project: &str) -> Result<bool> {
        ensure!(
            !project.is_empty(),
            "There is no Master here: [master.start] is not set"
        );
        let id = self
            .master_handle(project)?
            .context("No exact configured master is running")?;
        let (_, master) = self.resolve(&id)?;
        ensure!(
            !master.session_id.is_empty(),
            "Master lacks durable conversation identity"
        );
        let mut pid = self.caller();
        let processes = ancestors(pid);
        for _ in 0..128 {
            if pid == master.pid {
                return Ok(true);
            }
            let Some((parent, _)) = processes.get(&pid) else {
                break;
            };
            if *parent == pid {
                break;
            }
            pid = *parent;
        }
        Ok(false)
    }

    fn master_candidate(&mut self, project: &str) -> Result<Option<(String, Pane)>> {
        let Some(id) = self.master_handle(project)? else {
            return Ok(None);
        };
        let (pane, _) = self.controllable(&id)?;
        Ok(Some((id, pane.context("Master has no terminal")?)))
    }

    fn master_receipt(
        &mut self,
        location: &TerminalRef,
    ) -> Result<vendetta_agents::agents::master_start::Receipt> {
        self.terminals.master_receipt(location)
    }

    fn master_result(
        project: &str,
        pane: &Pane,
        created: bool,
    ) -> Result<vendetta_protocol::rpc::people::MasterStarted> {
        Ok(vendetta_protocol::rpc::people::MasterStarted {
            target: format!("{}:{}.{}", pane.session, pane.window, pane.id),
            tmux_session_id: pane.session.clone(),
            window: pane.window.clone(),
            pane: pane.id.clone(),
            server_key: pane.server.clone(),
            project: Some(project.to_owned()),
            created,
            receipt: Default::default(),
        })
    }

    pub(crate) fn call(&mut self, name: &str, arguments: Value) -> Result<Value> {
        // Only a caller's own call: one the worker makes while serving another stays here.
        if self.depth == 0 && !self.local_only && !self.coordinator_link {
            match crate::worker::fleet::route(self, name, &arguments) {
                Ok(Some(mut result)) => {
                    // Other workers' entries come without pictures: this worker's own.
                    mark_pictures(name, &mut result);
                    return Ok(result);
                }
                Ok(None) => {}
                Err(error) => return Err(error),
            }
        }
        self.call_inner(name, arguments)
    }

    /// [`Self::call`] without other workers: this worker's own answer with
    /// its people's and sandboxes', what the fleet route builds on.
    pub(crate) fn call_inner(&mut self, name: &str, arguments: Value) -> Result<Value> {
        self.depth += 1;
        let result = if self.depth == 1 && !self.local_only && !self.without_peers {
            match vendetta_people::people::peers::route::route(self, name, &arguments) {
                Ok(Some(result)) => Ok(result),
                Ok(None) => self.call_local(name, arguments),
                Err(error) => Err(error),
            }
        } else if self.depth == 1 && !self.local_only {
            self.call_local(name, arguments)
        } else {
            self.call_host(name, arguments)
        };
        self.depth -= 1;
        if CHANGES_AGENTS.contains(&name) {
            agents_launched();
        }
        // Drawn pictures, on this worker's and its sandboxes' and people's entries alike.
        let mut result = result;
        if let Ok(listing) = &mut result {
            mark_pictures(name, listing);
        }
        result
    }

    /// This person's own answer, sandboxes merged, without other people's:
    /// what the peers route builds on.
    pub(crate) fn call_local(&mut self, name: &str, arguments: Value) -> Result<Value> {
        if !self.local_only {
            match vendetta_people::people::admin::route(self, name, &arguments) {
                Ok(Some(result)) => return Ok(result),
                Ok(None) => {}
                Err(error) => return Err(error),
            }
            match vendetta_people::people::sharing::route(self, name, &arguments) {
                Ok(Some(result)) => return Ok(result),
                Ok(None) => {}
                Err(error) => return Err(error),
            }
            // A launch by project and place names its checkout before it is routed.
            if name == "create_agent"
                && (arguments.get("project_id").is_some() || arguments.get("place").is_some())
            {
                let (arguments, extra) =
                    match vendetta_projects::projects::placing::place_launch(arguments)? {
                        vendetta_projects::projects::placing::Placed::Answer(answer) => {
                            return Ok(answer);
                        }
                        vendetta_projects::projects::placing::Placed::Launch { args, extra } => {
                            (args, extra)
                        }
                    };
                // Placed in a checkout here: this host's, never a sandbox
                // that shares the project's name.
                let here = extra["place"] == vendetta_protocol::rpc::projects::HOST
                    && extra.get("checkout").is_some();
                let mut result = if here {
                    self.call_host(name, arguments)?
                } else {
                    self.call_local(name, arguments)?
                };
                if result["checked"] == true
                    && let (Some(result), Some(extra)) = (result.as_object_mut(), extra.as_object())
                {
                    result.extend(extra.clone());
                }
                return Ok(result);
            }
            match vendetta_people::people::sandboxes::route::route(self, name, &arguments) {
                Ok(Some(result)) => {
                    // A manager's act on a sandbox member settles its reminder too.
                    if ACTS.contains(&name) && !self.relay {
                        self.acted(&arguments, &result);
                    }
                    return Ok(result);
                }
                Ok(None) => {}
                Err(error) => return Err(error),
            }
        }
        self.call_host(name, arguments)
    }

    fn call_host(&mut self, name: &str, arguments: Value) -> Result<Value> {
        if self.sandboxes_only
            && let Some(empty) = Self::host_listing_left_out(name)
        {
            return Ok(empty);
        }
        let (_, handler) = METHODS
            .iter()
            .flat_map(|methods| methods.iter())
            .find(|(method, _)| *method == name)
            .with_context(|| format!("Unknown tool: {name}"))?;
        if !ACTS.contains(&name) || self.relay {
            return handler(self, name, arguments);
        }
        let result = handler(self, name, arguments.clone());
        if let Ok(value) = &result {
            self.acted(&arguments, value);
        }
        result
    }

    /// This host's own part of a listing, empty, for a control that lists
    /// only sandboxes; `None` for any other call.
    fn host_listing_left_out(name: &str) -> Option<Value> {
        Some(match name {
            "list_agents" => json!({"agents": []}),
            "list_history" => json!({"entries": []}),
            "overview" => {
                let mut board = json!({"as_of_ms": chrono::Utc::now().timestamp_millis()});
                for section in vendetta_people::people::remote::SECTIONS {
                    board[section] = json!([]);
                }
                board
            }
            _ => return None,
        })
    }

    /// A manager acted on members, or the owner did: their reminders, the
    /// manager's or every one's, are settled. A refused act settles nothing.
    fn acted(&mut self, arguments: &Value, value: &Value) {
        if value["rejected"] == true || value["submitted"] == false {
            return;
        }
        let mut members: Vec<String> = Vec::new();
        if let Some(id) = arguments["id"].as_str() {
            if let Ok((conversation, process)) = self.identity_keys(id) {
                members.extend([conversation, process]);
            } else if let Some(target) = self.sandbox_handles().get(id)
                && let Some(key) = vendetta_protocol::sandbox_key(&target.sandbox, &target.key)
            {
                members.push(key);
            }
        }
        for key in ["conversation_key", "agent"] {
            if let Some(key) = arguments[key].as_str() {
                members.push(key.to_owned());
            }
        }
        if let Some(agents) = arguments["agents"].as_array() {
            members.extend(agents.iter().filter_map(Value::as_str).map(str::to_owned));
        }
        if members.is_empty() {
            return;
        }
        if let Some(caller) = self.launcher().filter(|_| !self.supervised_caller()) {
            vendetta_agents::agents::relay::acted(Some(&caller), &members);
        } else if self.is_owner() {
            vendetta_agents::agents::relay::acted(None, &members);
        }
    }
}

/// What a manager does to a member that settles a reminder of its last
/// event: a prompt, an answer, an interrupt, closing, renaming, releasing,
/// or deleting it; the owner's too.
const ACTS: &[&str] = &[
    "send_message",
    "answer_agent_question",
    "answer_agent_approval",
    "answer_agent_dialog",
    "interrupt_agent",
    "close_agent",
    "kill_agent",
    "restart_agent",
    "rename_agent",
    "release_agents",
    "delete_agent",
];

/// What a conversation key names, a live agent before a recorded
/// conversation: its provider, session, and transcript hint. The history is
/// read only when no live agent matches.
fn conversation_target<'a>(
    key: &str,
    mut live: impl Iterator<Item = &'a Agent>,
    live_hint: impl Fn(&Agent) -> Option<PathBuf>,
    recorded: impl FnOnce() -> Vec<history::Entry>,
) -> Option<(String, String, Option<PathBuf>)> {
    if let Some(agent) = live.find(|agent| {
        vendetta_agents::agents::names::key(&agent.provider, agent.pid, &agent.session_id) == key
    }) {
        return Some((
            agent.provider.to_string(),
            agent.session_id.clone(),
            live_hint(agent),
        ));
    }
    recorded()
        .into_iter()
        .find(|entry| vendetta_agents::agents::lifecycle::conversation(entry) == key)
        .map(|entry| {
            let hint = (!entry.session_file.is_empty()).then(|| entry.session_file.into());
            (entry.provider, entry.session_id, hint)
        })
}

fn idle_activity_key(identity: &Identity, path: &Path) -> Result<String> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::metadata(path)?;
    ensure!(metadata.is_file(), "transcript is not a regular file");
    // Provider transcripts record actual turns/tool transitions by appending.
    // Status polling and hook heartbeats do not write them, and an idle
    // harness may re-stamp its transcript's mtime, so only identity and length count.
    Ok(serialized_key(
        "idle-activity",
        &[
            &process_key(
                &identity.boot,
                &identity.provider,
                identity.pid,
                &identity.start,
            ),
            &identity.session_id,
            path.to_str().context("non-UTF8 transcript")?,
            &format!(
                "{}:{}:{}",
                metadata.dev(),
                metadata.ino(),
                activity_len_cached(
                    &identity.provider,
                    path,
                    (metadata.dev(), metadata.ino()),
                    metadata.len()
                )?
            ),
        ],
    ))
}

/// [`activity_len`], read once per transcript length: a transcript only
/// grows, so the same file at the same length gives the same answer.
fn activity_len_cached(provider: &str, path: &Path, file: (u64, u64), len: u64) -> Result<u64> {
    if !idle_bookkeeping(provider) {
        return activity_len(provider, path, len);
    }
    type Read = std::collections::HashMap<PathBuf, ((u64, u64), u64, u64)>;
    vendetta_instance::instance_local! {
        static READ: std::sync::Mutex<Option<Read>> = std::sync::Mutex::new(None);
    }
    if let Some(&(known, at, through)) = READ
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .and_then(|read| read.get(path))
        && known == file
        && at == len
    {
        return Ok(through);
    }
    let through = activity_len(provider, path, len)?;
    let mut read = READ.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let read = read.get_or_insert_with(std::collections::HashMap::new);
    // Bounded: transcripts no longer asked about are forgotten all at once.
    if read.len() >= 1024 {
        read.clear();
    }
    read.insert(path.to_path_buf(), (file, len, through));
    Ok(through)
}

/// The state an idle stop judges `agent` by, whether it asks, and whether its
/// native bridge went stale: an unknown agent whose bridge stopped reporting
/// is judged by the state it last knew.
fn idle_state(agent: &Agent, start: &str) -> (State, bool, bool) {
    if vendetta_agents::agents::harness::capabilities(agent.provider.as_str()).has_mod
        && agent.state == State::Unknown
        && agent.bridge_stale_ms.is_some()
        && let Some(stale) =
            vendetta_agents::agents::native::stale(&agent.provider, agent.pid, start)
        && stale.session_id == agent.session_id
    {
        return (stale.state, stale.question, true);
    }
    (agent.state, agent.question_pending, false)
}

fn idle_bookkeeping(provider: &str) -> bool {
    vendetta_agents::agents::harness::capabilities(provider).idle_bookkeeping
}

/// The transcript length through its last turn record. Idle, some providers
/// append untimed bookkeeping (artifact ledgers, titles, latches) that is not
/// activity.
fn activity_len(provider: &str, path: &Path, len: u64) -> Result<u64> {
    use std::io::{Read, Seek, SeekFrom};
    const SCAN: u64 = 1 << 20;
    if !idle_bookkeeping(provider) {
        return Ok(len);
    }
    let start = len.saturating_sub(SCAN);
    let mut tail = Vec::new();
    let mut file = fs::File::open(path)?;
    file.seek(SeekFrom::Start(start))?;
    file.take(len - start).read_to_end(&mut tail)?;
    // A partly written record may be a turn.
    if !tail.ends_with(b"\n") {
        return Ok(len);
    }
    let mut end = tail.len();
    for line in tail[..end - 1].rsplit(|byte| *byte == b'\n') {
        let first = end - line.len() - 1 == 0 && start > 0;
        let untimed = !first
            && serde_json::from_slice::<Value>(line)
                .is_ok_and(|record| record.is_object() && record.get("timestamp").is_none());
        if !untimed {
            return Ok(start + end as u64);
        }
        end -= line.len() + 1;
    }
    Ok(start + end as u64)
}

struct AgentProcess(vendetta_protocol::process::Pinned);

impl AgentProcess {
    fn pin(pid: u32) -> io::Result<Self> {
        vendetta_protocol::process::Pinned::pin(pid).map(Self)
    }

    fn terminate(&self) -> Result<()> {
        // SIGTERM targets only the pinned process, never the terminal's
        // process group. Do not retry even if the call reports an interruption.
        self.0
            .terminate()
            .context("Agent termination failed; outcome is uncertain, do not retry")
    }

    fn kill(&self) -> Result<()> {
        // Only the pinned process; never retried.
        self.0
            .kill()
            .context("Agent force stop failed; outcome is uncertain, do not retry")
    }

    /// Whether it exited within `timeout`.
    fn exited(&self, timeout: Duration) -> Result<bool> {
        self.0
            .wait(timeout)
            .context("Agent exit could not be observed; outcome is uncertain, do not retry")
    }

    fn wait_for_exit(&self, timeout: Duration) -> Result<()> {
        let exited = self
            .0
            .wait(timeout)
            .context("Agent exit could not be observed; outcome is uncertain, do not retry")?;
        ensure!(
            exited,
            "Agent exit was not confirmed before the deadline; outcome is uncertain, do not retry"
        );
        Ok(())
    }
}

fn empty(value: &Value) -> Result<()> {
    ensure!(
        value.as_object().is_some_and(|object| object.is_empty()),
        "Expected an empty arguments object"
    );
    Ok(())
}

pub(crate) mod agents;
mod conversation;
mod coordinator;
mod credentials;
mod deletions;
mod desktop;
mod handles;
pub(crate) use handles::install_handles;
mod hosts;
mod launch;
mod links;
mod overview;
mod projects;
mod resources;
mod restart;
mod schedules;
mod teams;
mod uploads;
mod workflows;

/// One worker method: its handler gets the method's name and arguments.
type Method = (&'static str, fn(&mut Control, &str, Value) -> Result<Value>);

/// Every method `call_host` serves, by area.
const METHODS: &[&[Method]] = &[
    agents::METHODS,
    conversation::METHODS,
    coordinator::METHODS,
    credentials::METHODS,
    deletions::METHODS,
    desktop::METHODS,
    hosts::METHODS,
    launch::METHODS,
    links::METHODS,
    overview::METHODS,
    projects::METHODS,
    restart::METHODS,
    resources::METHODS,
    schedules::METHODS,
    teams::METHODS,
    uploads::METHODS,
    workflows::METHODS,
];

/// Marks a listing's entries with their drawn pictures (`agents::pictures`).
fn mark_pictures(name: &str, listing: &mut Value) {
    let entries = match name {
        "list_agents" => listing.get_mut("agents"),
        "list_history" => listing.get_mut("entries"),
        _ => None,
    };
    if let Some(Value::Array(entries)) = entries {
        vendetta_agents::agents::pictures::mark(entries);
    }
}

#[cfg(test)]
mod schema_tests;
#[cfg(test)]
mod tests;

/// `info`'s plan and limits, with what harness `provider` merges in of its
/// account's cache in `config` and the live `readings` of the account's
/// sessions; unchanged when the harness cannot.
pub(crate) fn merge_live_limits(
    provider: &str,
    info: &mut vendetta_agents::agents::harness::info::Info,
    config: Option<std::path::PathBuf>,
    readings: Vec<vendetta_harness::native::Usage>,
) {
    use vendetta_harness::wire::{AccountLimits, LiveLimits};
    let live = LiveLimits {
        current: AccountLimits {
            plan: info.plan.clone(),
            limits: info.limits.clone(),
        },
        config,
        readings,
    };
    let merged = vendetta_agents::agents::harness_link::link(provider)
        .and_then(|link| link.get().live_limits(&live));
    if let Ok(merged) = merged {
        info.plan = merged.plan;
        info.limits = merged.limits;
    }
}
