//! Exact agent control: the worker's agent, history, schedule, team, and overview methods.

pub(super) use vendetta_agents::agents::discovery::{self, Agent, Discovered, Monitor, State};
pub(super) use vendetta_agents::agents::history;
pub(super) use vendetta_agents::agents::owner::{Owner, Refusal};
pub(super) use vendetta_agents::agents::transcripts;

pub(super) use anyhow::{Context, Result, bail, ensure};
pub(super) use serde_json::{Value, json};
pub(super) use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
pub(super) use vendetta_agents::terminals::terminal::{
    Input, LaunchDestination, Pane, Terminal, TerminalRef,
};

pub(super) use vendetta_agents::agents::handle::SharedScan;
pub(super) use vendetta_agents::agents::listed::{MASTER, Stale};
pub(crate) use vendetta_protocol::{
    InputBlockReason, conversation_key, process_identity, process_key, serialized_key,
};

mod agent_ops;
mod auth;
mod deletion_ops;
mod discovery_ops;
mod dispatch;
mod handoff;
mod scan;
mod team_ops;

#[cfg(test)]
pub(in crate::control::methods) use agent_ops::idle_activity_key;
pub(in crate::control::methods) use agent_ops::{AgentProcess, CLOSE_EXIT, idle_state};
pub(in crate::control::methods) use auth::claimed_origin;
pub(crate) use auth::{CalledBy, ancestors, decode_image};
pub(crate) use conversation::inbox::{forget_moved, hand_on, save_moved, start as start_inbox};
pub(in crate::control::methods) use deletion_ops::{
    ArchiveKey, process_gone, replaced_process_exited,
};
#[cfg(test)]
pub(in crate::control::methods) use discovery_ops::conversation_target;
pub(in crate::control::methods) use discovery_ops::{SessionIdentity, TmuxSession};
#[cfg(test)]
pub(in crate::control::methods) use handoff::MAX_AGENT_NAME;
pub(in crate::control::methods) use handoff::{Handoff, name_arguments};
pub(crate) use moves::{chat_stands_local, end_outdated, last_run};
#[cfg(test)]
pub(crate) use scan::scan_generation_for_test;
pub(in crate::control::methods) use scan::{
    HISTORY_REPLY, HistoryInputs, HistoryReply, Identity, Scan, bump_state_generation, recent_read,
    scan_generation, state_generation,
};
#[cfg(test)]
pub(in crate::control::methods) use scan::{RELAYED_READ, Scans, launch_generation};
pub(crate) use scan::{agents_launched, invalidate_scans};
pub(in crate::control::methods) use team_ops::{MAX_TEAM_CALL, conversation_of, pins_view, place};
#[cfg(test)]
pub(in crate::control::methods) use team_ops::{conversations, known, pinned_conversation};
pub(crate) use vendetta_protocol::reach::{changes_nothing, reads_recent_scan};

pub(crate) struct Control {
    terminals: Arc<vendetta_agents::terminals::terminal::Terminals>,
    monitor: Monitor,
    /// Agents of the last snapshot that no pane holds.
    unplaced: Arc<Vec<Discovered>>,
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
    /// The entries its history listings named, by their handles: shared
    /// with the listing kept for other connections.
    archives: HashMap<String, Arc<history::Entry>>,
    /// Each archive's handle by its process and conversation.
    archive_ids: HashMap<ArchiveKey, String>,
    transcript_paths: HashMap<String, PathBuf>,
    /// The overview's peeks at live agents' transcripts by agent handle, or
    /// when one was last not found.
    peeks: HashMap<String, Result<transcripts::Peek, std::time::Instant>>,
    raw_reply: Option<Arc<str>>,
    /// This connection's last whole history, as sent: asked again while
    /// nothing it was read from changed, it is sent again as it was.
    history_reply: Option<HistoryReply>,
    /// Newest seen final reply timestamp per agent (`lane_key`), kept so
    /// subsequent prompts/tool steps don't lose the reply sort position.
    last_replies: HashMap<String, i64>,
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
    /// The text this control sends is as the agent gets it already
    /// (`prompt_lines::written`).
    pub(in crate::control) as_written: bool,
    /// Whether the message of the inbox this control gives was written by the
    /// owner themselves, as was decided when it was taken.
    saved_owners: Option<bool>,
    /// The schedule that sent it.
    saved_schedule: Option<String>,
    /// The manager the worker's reconciler starts an agent for.
    creating_for: Option<String>,
    /// The listed agent a create or delete no agent runs is made for, as its
    /// `caller` names it (`VENDETTA_AGENT`), while it runs.
    named_caller: Option<Value>,
    /// How what Vendetta sends in its own name names its session.
    naming: Option<vendetta_harness::native::Naming>,
    /// What the parts of the team update being sent are about.
    about: Vec<vendetta_agents::agents::relay::About>,
    /// In a sandbox, the id its host's log has the message now sent under.
    given_as: Option<String>,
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
    /// Every call is this worker's own to run: [`Self::whole_calls`].
    whole_calls: bool,
    /// See [`Self::set_own_alone`].
    own_alone: bool,
    /// Whether the linked caller is an owner worker.
    linked_owner: bool,
    /// The coordinator's link asks for one who is not the owner on the worker
    /// it comes from, so nobody is the owner here: [`Self::set_for_agent`].
    for_agent: bool,
    /// Lists only sandboxes' agents and conversations, never this host's:
    /// a person's link, whose shares are sandbox projects alone, so no
    /// listing it makes needs a scan of `/proc` or the terminals.
    sandboxes_only: bool,
}

impl Control {
    pub(crate) fn new(terminals: Arc<vendetta_agents::terminals::terminal::Terminals>) -> Self {
        discovery::look_through(terminals.clone());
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
            unplaced: Arc::default(),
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
            raw_reply: None,
            history_reply: None,
            last_replies: HashMap::new(),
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
            as_written: false,
            saved_owners: None,
            saved_schedule: None,
            creating_for: None,
            named_caller: None,
            naming: None,
            about: Vec::new(),
            given_as: None,
            sandbox_handles: Default::default(),
            depth: 0,
            local_only: false,
            sandbox_link: false,
            person: None,
            peer_handles: Default::default(),
            fleet_handles: Default::default(),
            without_peers: false,
            coordinator_link: false,
            whole_calls: false,
            own_alone: false,
            linked_owner: false,
            for_agent: false,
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
    /// decided it; anyone else may only claim a schedule or dictation. The
    /// owner's only when it is their own (`owners_own`), as the receiver takes
    /// this worker's word for it.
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
        use vendetta_agents::agents::prompts::{Origin, OriginKind};
        let mut origin = self.prompt_origin(claimed.clone())?;
        // Unknown while this worker starts, the message still goes, unconfirmed.
        if origin.kind == OriginKind::Owner
            && !conversation::prompts::owners_own(self, "send_message", claimed.as_ref())
                .unwrap_or(false)
        {
            origin = Origin::of(OriginKind::Unconfirmed, None);
        }
        Ok(serde_json::to_value(origin)?)
    }

    /// Whether the text this control sends is as the agent gets it already: a
    /// sandbox's host wrote all it relays, but what this worker says itself.
    pub(super) fn already_written(&self) -> bool {
        self.as_written || self.sandbox_link && self.sending_as.is_none()
    }

    /// Runs `send` with its prompts the worker's own `own`.
    pub(super) fn as_own<T>(
        &mut self,
        own: vendetta_protocol::prompt_lines::Own,
        send: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let sending_as = self.sending_as.replace(own.origin());
        let as_written = std::mem::replace(&mut self.as_written, false);
        let sent = send(self);
        (self.sending_as, self.as_written) = (sending_as, as_written);
        sent
    }

    /// Whether this connection is a sandbox's link from its host, which
    /// decided the origin of each prompt it sends.
    pub(crate) fn is_sandbox_link(&self) -> bool {
        self.sandbox_link
    }

    /// Whether the caller decided the origin of each prompt it relays: a
    /// sandbox's host over its link, or another worker over the coordinator's.
    pub(crate) fn relays_decided_origins(&self) -> bool {
        self.sandbox_link || self.coordinator_link
    }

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

    /// Lists the people who share with this worker though the call comes over the
    /// coordinator's link: for what this worker tells the owner's app there.
    pub(super) fn with_people(mut self, people: bool) -> Self {
        self.without_peers &= !people;
        self
    }

    /// Whether it lists here what this worker tells the owner's app at the coordinator.
    pub(crate) fn tells_coordinator(&self) -> bool {
        self.coordinator_link && !self.without_peers
    }

    /// Holds this connection's calls to what this worker runs itself: the
    /// coordinator read whose each is, and asks the others itself.
    pub(super) fn whole_calls(mut self, whole: bool) -> Self {
        self.whole_calls = whole;
        self
    }

    /// Whether the caller is this worker's own app, which shows this worker's
    /// own alone, its sandboxes and people included; the coordinator's app
    /// shows every worker's.
    pub(crate) fn set_own_alone(&mut self, own: bool) {
        self.own_alone = own;
    }

    pub(crate) fn own_alone(&self) -> bool {
        self.own_alone
    }

    pub(crate) fn is_linked_owner(&self) -> bool {
        self.linked_owner
    }

    pub(super) fn linked_owner(mut self, owner: bool) -> Self {
        self.linked_owner = owner;
        self
    }

    /// Holds this link's calls from now on to what an agent of this worker's
    /// may, or to the owner's rights again.
    pub(crate) fn set_for_agent(&mut self, for_agent: bool) {
        self.for_agent = for_agent;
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
        let namespace = self.namespace.clone();
        self.fleet_handles.handle(&namespace, target)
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
    pub(crate) fn host_panes(&mut self) -> Result<Arc<Vec<Pane>>> {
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
    /// its process table, the panes kept with it, and the history listing's
    /// text, once the connection has been idle past every window that reuses
    /// them.
    pub(crate) fn release_idle(&mut self) {
        if self.scope.is_none() {
            self.recent = None;
        }
        self.history_reply = None;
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
        vendetta_agents::agents::deletion::carry_out(plan, &self.terminals, self.caller(), false)
            .map(drop)
    }

    pub(crate) fn terminals(&self) -> &vendetta_agents::terminals::terminal::Terminals {
        &self.terminals
    }
}

pub(super) fn empty(value: &Value) -> Result<()> {
    ensure!(
        value.as_object().is_some_and(|object| object.is_empty()),
        "Expected an empty arguments object"
    );
    Ok(())
}

pub(crate) mod agents;
mod chat_log;
mod conversation;
mod coordinator;
mod credentials;
mod deletions;
mod desktop;
mod group_chats;
mod groups;
mod handles;
pub(crate) use handles::install_handles;
mod hosts;
pub(crate) mod launch;
mod links;
mod overview;
mod projects;
mod resources;
mod restart;
mod schedules;
mod teams;
pub(crate) use teams::{ListPart, ListReading, list_order_of};
mod library;
mod moves;
mod uploads;
#[cfg(test)]
pub(crate) use vendetta_agents::agents::staged::folder as media_folder;
mod workflows;

/// One worker method: its handler gets the method's name and arguments.
type Method = (&'static str, fn(&mut Control, &str, Value) -> Result<Value>);

/// Every method `call_host` serves, by area.
/// Whether [`Control::call`] dispatches `name`: its own table, or the
/// people administration's and sharing's.
pub(crate) fn dispatches(name: &str) -> bool {
    METHODS
        .iter()
        .flat_map(|methods| methods.iter())
        .any(|(method, _)| *method == name)
        || vendetta_people::people::admin::serves(name)
        || vendetta_people::people::sharing::serves(name)
}

const METHODS: &[&[Method]] = &[
    agents::METHODS,
    chat_log::METHODS,
    conversation::METHODS,
    coordinator::METHODS,
    credentials::METHODS,
    deletions::METHODS,
    desktop::METHODS,
    group_chats::METHODS,
    groups::METHODS,
    hosts::METHODS,
    launch::METHODS,
    library::METHODS,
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
pub(super) fn mark_pictures(name: &str, listing: &mut Value) {
    let entries = match name {
        "list_agents" => listing.get_mut("agents"),
        "list_history" => listing.get_mut("entries"),
        _ => None,
    };
    if let Some(Value::Array(entries)) = entries {
        vendetta_agents::agents::pictures::mark(entries);
    }
}

/// Whether a listed agent may be asked if it takes input: named by its
/// conversation, or of a harness that names its conversation only with its
/// first prompt (agy), which takes that prompt before it is named, or whose
/// own integration says it shows none (OpenCode on its start screen).
fn may_take_input(agent: &Value) -> bool {
    agent["session_id"]
        .as_str()
        .is_some_and(|session| !session.is_empty())
        || agent["source"]
            .as_str()
            .is_some_and(|source| source != "process")
        || agent["provider"]
            .as_str()
            .and_then(vendetta_base::harnesses::id_of)
            .is_some_and(|provider| {
                vendetta_agents::agents::harness::capabilities(provider).idle_until_recorded
            })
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
            email: None,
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
