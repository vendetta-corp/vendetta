//! Agent discovery from `/proc`, placement into panes, logical projects, transcript fallback, and shared live ranking.

use crate::agents::harness::detect::{self, needs_command_line};
use crate::terminals::terminal::Pane;
use vendetta_base::harnesses as registry;
use vendetta_protocol::Runtime;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
};
use vendetta_harness::{
    status::{Background, BackgroundKind, HookRecord},
    wire::{Process, Watched},
};

pub use vendetta_protocol::State;
pub use vendetta_ui_common::process::process_start;

pub use vendetta_protocol::agent::Agent;

/// When each agent's bridge went stale, by process and conversation.
type StaleSince = HashMap<(u32, String, String), i64>;
vendetta_instance::instance_local! {
    static STALE_SINCE: std::sync::Mutex<Option<StaleSince>> = std::sync::Mutex::new(None);
}

/// When an agent's bridge last reported before it went stale: the first
/// heartbeat it was seen stale with, kept while it stays stale, so a stale
/// record whose heartbeat still moves changes nothing listed. `None` once
/// it is fresh again.
fn stale_since(pid: u32, start: &str, session: &str, heartbeat: Option<i64>) -> Option<i64> {
    let mut since = STALE_SINCE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let since = since.get_or_insert_with(HashMap::new);
    let key = (pid, start.to_owned(), session.to_owned());
    let Some(heartbeat) = heartbeat else {
        since.remove(&key);
        return None;
    };
    // Of processes long gone: bounded, never more than a pass's agents.
    if since.len() >= 4096 && !since.contains_key(&key) {
        since.clear();
    }
    Some(*since.entry(key).or_insert(heartbeat))
}

/// How long after its process started an agent whose provider has said
/// nothing yet counts as starting rather than unknown.
const STARTING_MS: i64 = 5 * 60 * 1000;

/// Whether an agent is still starting: its provider has reported nothing
/// since its process started, at most a few minutes ago.
pub fn starting(updated_ms: i64, process_start: &str) -> bool {
    updated_ms == 0
        && vendetta_protocol_rt::process::started_ms(process_start)
            .is_some_and(|started| chrono::Utc::now().timestamp_millis() - started < STARTING_MS)
}

pub struct RankedAgent<'a> {
    pub pane: &'a Pane,
    pub agent: &'a Agent,
}

/// The HUD and history share one live list, including linked-pane selection.
pub fn ranked_agents(panes: &[Pane], count: usize) -> Vec<RankedAgent<'_>> {
    let mut items: Vec<_> = panes
        .iter()
        .filter(|pane| !pane.dead)
        .flat_map(|pane| {
            pane.agents
                .iter()
                .map(move |agent| RankedAgent { pane, agent })
        })
        .collect();
    fn key<'a>(item: &'a RankedAgent<'_>) -> vendetta_ui_common::rank::Key<'a> {
        vendetta_ui_common::rank::Key {
            state: item.agent.state,
            updated_ms: item.agent.updated_ms,
            pid: item.agent.pid,
            session: &item.pane.session,
        }
    }
    items.sort_by(|a, b| vendetta_ui_common::rank::compare(&key(a), &key(b)));
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert((item.agent.provider.clone(), item.agent.pid)));
    items.truncate(count);
    items
}

/// An agent's status as its records say it.
#[derive(Clone, Debug, Default)]
pub(super) struct Signal {
    pub(super) state: State,
    pub(super) question_pending: bool,
    pub(super) detail: String,
    pub(super) updated_ms: i64,
    pub(super) limit_resets_ms: Option<i64>,
    /// When the newest of its open approvals opened, where its harness says.
    pub(super) approval_ms: Option<i64>,
    pub(super) auth_failed: Option<vendetta_protocol::AuthFailed>,
    pub(super) background: Option<vendetta_protocol::agent::BackgroundWork>,
    /// What it runs in the background now but its sub-agents.
    pub(super) running_jobs: u32,
    pub(super) permission_mode: Option<String>,
    pub(super) choice_ms: Option<i64>,
    /// When the compaction it is in began.
    pub(super) compacting_ms: Option<i64>,
    /// The harness's id of the turn its record belongs to.
    pub(super) turn: Option<String>,
    pub(super) headless: bool,
    /// Conversation title from a keeper's record, shown until the transcript has one.
    pub(super) title: Option<String>,
}

/// The detail of an agent whose usage limit resets at `resets_ms`, in this
/// host's time: the day too when not today.
pub(crate) fn limited_detail(resets_ms: Option<i64>) -> String {
    use chrono::{Local, TimeZone};
    let Some(at) = resets_ms.and_then(|ms| Local.timestamp_millis_opt(ms).single()) else {
        return LIMITED.into();
    };
    let shown = if at.date_naive() == Local::now().date_naive() {
        at.format("%H:%M").to_string()
    } else {
        at.format("%a %H:%M").to_string()
    };
    format!("{LIMITED} · resets {shown}")
}

/// What a limited agent's detail starts with.
pub const LIMITED: &str = "Usage limit reached";
/// The detail of an agent whose usage limit has reset since its turn ended on it.
pub(crate) const LIMIT_RESET: &str = "Usage limit reset";

/// The detail of an unknown agent whose Mod Claude holds until it loads the
/// organization's policy: a sandbox's Claude fetches it through the proxy at
/// each start.
pub(crate) const POLICY_WAIT: &str = "Waiting for Claude's organization policy";

/// Validated conversation title from a keeper's status record.
fn hook_title(hook: &HookRecord) -> Option<String> {
    hook.title
        .as_deref()
        .map(str::trim)
        .filter(|title| {
            !title.is_empty()
                && title.chars().count() <= 200
                && !title.chars().any(char::is_control)
        })
        .map(str::to_owned)
}

/// Title before owner renames: provider transcript title, else keeper record title, else folder.
fn choose_title(conversation_title: Option<&str>, record_title: Option<&str>, cwd: &str) -> String {
    conversation_title
        .or(record_title)
        .map(str::to_owned)
        .unwrap_or_else(|| project(cwd))
}

/// What a record's agent shows as its detail: an unknown one says when it
/// waits on the policy.
fn hook_detail(hook: &vendetta_harness::status::HookRecord) -> String {
    if hook.policy_wait && hook.state == State::Unknown {
        POLICY_WAIT.into()
    } else {
        hook.detail.clone()
    }
}

/// The detail of an agent whose last turn ended on its login refused.
pub(crate) const LOGIN_REFUSED: &str = "Login expired";

/// `signal` as shown now: a limit whose reset time has passed reads idle; a
/// refused login reads so while it waits.
fn limit_shown(mut signal: Signal, now_ms: i64) -> Signal {
    if !matches!(signal.state, State::Idle | State::Input) {
        signal.auth_failed = None;
    } else if signal.auth_failed.is_some() {
        signal.detail = LOGIN_REFUSED.into();
    }
    if signal.state != State::Limited {
        signal.limit_resets_ms = None;
    } else if signal.limit_resets_ms.is_some_and(|at| at <= now_ms) {
        signal.state = State::Idle;
        signal.detail = LIMIT_RESET.into();
        signal.limit_resets_ms = None;
    } else {
        signal.detail = limited_detail(signal.limit_resets_ms);
    }
    signal
}

#[derive(Default)]
pub struct Monitor {
    /// The process table of the last discovery.
    processes: std::sync::Arc<HashMap<u32, (u32, String)>>,
    /// When that table was read from `/proc` whole.
    read_at: Option<std::time::Instant>,
    /// While set, a discovery reuses a table read whole this recently; see
    /// [`Self::reuse_table`].
    reuse_within: Option<std::time::Duration>,
    /// Runtime processes (`node`, `python`, ...) found to be no agent, by
    /// pid and the name they had: not read again while they keep both and
    /// no status record names them. A desktop runs hundreds; each cost an
    /// owner, namespace, start, and command line read every scan.
    not_agents: HashMap<u32, String>,
    /// The pids the last records named, read afresh each time.
    hooked: Vec<u32>,
    /// By pid, the dialog each agent's Mod says its command may open
    /// ([`vendetta_harness::status::HookRecord::unseen`]).
    unseen: HashMap<u32, vendetta_harness::native::Dialog>,
    /// The key of the call that asks each agent's pending question, by pid.
    asking: HashMap<u32, String>,
    /// What each agent runs in the background, by pid.
    backgrounds: HashMap<u32, Vec<Background>>,
    /// The background servers the last discovery found, which harnesses'
    /// agents share.
    servers: HashSet<u32>,
}

/// The whole reads' table, kept between them (see
/// [`vendetta_protocol_rt::process::Table`]): a process known and settled is
/// not read again each scan. One for the worker, not one per connection:
/// each connection's monitor read every process again on its first scan
/// and each [`vendetta_protocol_rt::process::WHOLE_TABLE`] after, the app's,
/// the dashboard's, and each plugin's apart.
fn kept_table() -> &'static std::sync::Mutex<vendetta_protocol_rt::process::Table> {
    vendetta_instance::instance_local! {
        static TABLE: std::sync::OnceLock<std::sync::Mutex<vendetta_protocol_rt::process::Table>> =
            std::sync::OnceLock::new();
    }
    TABLE.get_or_init(Default::default)
}

/// How old a runtime process must be for its verdict to be kept: one that
/// sets its title (`process.title`) does so as it starts.
const SETTLED: std::time::Duration = std::time::Duration::from_secs(10);

/// Parent and command name of every process, read from /proc in-process:
/// spawning `ps` for this dominated the worker's CPU.
use vendetta_protocol::INTERNAL_ENV;

/// Whether a process's environment carries [`INTERNAL_ENV`]=1, inherited by
/// its children.
fn internal(environment: &[u8]) -> bool {
    let marker = format!("{INTERNAL_ENV}=1");
    environment
        .split(|byte| *byte == 0)
        .any(|entry| entry == marker.as_bytes())
}

/// Agent processes found to be another worker's ([`elsewhere`]) or
/// Vendetta's own ([`internal`]), by pid, with the name and start they had:
/// what decides it is the environment they started with, so they are not
/// read again while they keep both. An owned test's fixture agents run by
/// the hundred beside the owner's worker; each cost five reads every scan,
/// on every connection's monitor. One for the worker, as [`kept_table`].
fn foreign() -> &'static std::sync::Mutex<HashMap<u32, (String, String)>> {
    vendetta_instance::instance_local! {
        static FOREIGN: std::sync::OnceLock<std::sync::Mutex<HashMap<u32, (String, String)>>> =
            std::sync::OnceLock::new();
    }
    FOREIGN.get_or_init(Default::default)
}

/// Whether `environment` defines a non-empty `key`.
fn has_env(environment: &[u8], key: &str) -> bool {
    let prefix = format!("{key}=");
    environment
        .split(|byte| *byte == 0)
        .any(|entry| entry.starts_with(prefix.as_bytes()) && entry.len() > prefix.len())
}

/// Whether `ancestor` is positively one of Vendetta's own harness plugin
/// processes (whose probe hides its own environment).
fn is_harness_plugin(
    ancestor: u32,
    processes: &HashMap<u32, (u32, String)>,
    environment: &[u8],
) -> bool {
    let comm_matches = processes
        .get(&ancestor)
        .is_some_and(|(_, name)| name.starts_with("vendetta-harnes"));
    if !comm_matches || !has_env(environment, vendetta_protocol::SOCKET_ENV) {
        return false;
    }
    vendetta_protocol_rt::process::command_line(ancestor)
        .as_deref()
        .and_then(|line| line.split(|byte| *byte == 0).next())
        .and_then(|program| std::str::from_utf8(program).ok())
        .and_then(|program| Path::new(program).file_name()?.to_str())
        .is_some_and(|name| name.starts_with("vendetta-harness-"))
}

/// `pid`'s environment, or where it hides its own (made undumpable, as
/// agy's helpers are) its nearest ancestor's in `processes`. One that hides
/// it is Vendetta's own when a Vendetta harness plugin started it (whose
/// own environment says so unseen) or it runs in Vendetta's jobs slice.
fn reported_environment(pid: u32, processes: &HashMap<u32, (u32, String)>) -> Vec<u8> {
    if let Some(environment) = vendetta_protocol_rt::process::environment(pid) {
        return environment;
    }
    let ours = format!("{INTERNAL_ENV}=1").into_bytes();
    if std::fs::read_to_string(format!("/proc/{pid}/cgroup"))
        .is_ok_and(|cgroup| cgroup.contains("/vendetta-jobs.slice/"))
    {
        return ours;
    }
    let ancestors = std::iter::successors(processes.get(&pid).map(|(parent, _)| *parent), |at| {
        processes.get(at).map(|(parent, _)| *parent)
    })
    .take_while(|parent| *parent > 1)
    .take(8);
    for ancestor in ancestors {
        if let Some(environment) = vendetta_protocol_rt::process::environment(ancestor) {
            return if is_harness_plugin(ancestor, processes, &environment) {
                ours
            } else {
                environment
            };
        }
    }
    Vec::new()
}

/// Whether a process's environment names another Vendetta state directory
/// than this one, as an owned test's does: its hooks report to another worker.
fn elsewhere(environment: &[u8], state: &Path) -> bool {
    vendetta_protocol_rt::state_directory_of(environment).is_some_and(|theirs| theirs != state)
}

pub fn processes() -> HashMap<u32, (u32, String)> {
    vendetta_protocol_rt::process::table()
}

/// An agent process found in `/proc`, before any host places it.
#[derive(Clone, Debug)]
pub struct Discovered {
    pub agent: Agent,
    /// The process and its ancestors, nearest first.
    ancestry: Vec<u32>,
    terminal: bool,
    /// Runs inside a tmux server, whether or not it is the one being placed.
    multiplexed: bool,
    conversation_title: Option<String>,
}

#[cfg(test)]
impl Discovered {
    /// An agent in a terminal of its own, outside every tmux server.
    pub(crate) fn outside_tmux(agent: Agent) -> Self {
        Self {
            ancestry: vec![agent.pid],
            agent,
            terminal: true,
            multiplexed: false,
            conversation_title: None,
        }
    }
}

fn ancestry(pid: u32, processes: &HashMap<u32, (u32, String)>) -> Vec<u32> {
    let mut chain = vec![pid];
    let mut current = pid;
    for _ in 0..128 {
        let Some((parent, _)) = processes.get(&current) else {
            break;
        };
        if *parent == current || *parent == 0 {
            break;
        }
        chain.push(*parent);
        current = *parent;
    }
    chain
}

/// `pid` and its ancestors, nearest first, read now.
pub fn lineage(pid: u32) -> Vec<u32> {
    let mut chain = vec![pid];
    while chain.len() < 128
        && let Some((parent, _)) = vendetta_protocol_rt::process::info(chain[chain.len() - 1])
        && parent != 0
        && !chain.contains(&parent)
    {
        chain.push(parent);
    }
    chain
}

pub use vendetta_protocol_rt::project;

/// An agent started by another agent's tool, such as a one-shot run of a
/// harness from a shell call, belongs to that agent's turn: it is never an
/// agent of its own. So does one started by a conversation that one of the
/// shared `servers` runs.
fn without_nested(discovered: Vec<Discovered>, servers: &HashSet<u32>) -> Vec<Discovered> {
    let pids: HashSet<u32> = discovered
        .iter()
        .map(|found| found.agent.pid)
        .chain(servers.iter().copied())
        .collect();
    discovered
        .into_iter()
        .filter(|found| !found.ancestry.iter().skip(1).any(|pid| pids.contains(pid)))
        .collect()
}

/// How long after a permission was asked for the pane's title may still say
/// what came before.
const ASKED: i64 = 3_000;

vendetta_instance::instance_local! {
    /// The permission each agent's title was last seen to ask for: by pid,
    /// when the agent reported it.
    static ASKING: std::sync::Mutex<Option<HashMap<u32, i64>>> = std::sync::Mutex::new(None);
}

/// A permission the owner answered reads so once `terminal`, its pane's title,
/// no longer asks for it, or says the turn goes on: a harness may report
/// nothing more until the tool it was for has ended.
fn answered(agent: &mut Agent, title: &vendetta_protocol::PaneTitle, terminal: &str) {
    if agent.state != State::Approval || title.asking.is_empty() {
        return;
    }
    let mut asking = ASKING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let asking = asking.get_or_insert_with(HashMap::new);
    let works = title.working(terminal);
    if !works && title.asks(terminal) {
        if asking.insert(agent.pid, agent.updated_ms).is_none() {
            asking.retain(|pid, _| vendetta_protocol_rt::process::alive(*pid));
        }
        return;
    }
    let since = chrono::Utc::now().timestamp_millis() - agent.updated_ms;
    if asking.get(&agent.pid) == Some(&agent.updated_ms) || since > ASKED && works {
        agent.state = State::Running;
        agent.detail = "Working".into();
    }
}

/// Attach agents to the nearest pane in their ancestry, titled from the
/// terminal. Agents outside every pane come back if they have a terminal of
/// their own; one inside another tmux server belongs to that server. One that
/// reports to another state directory never comes here: that directory's
/// worker's, in a pane or not, it is left out as it is found.
pub(super) fn place(discovered: Vec<Discovered>, panes: &mut [Pane]) -> Vec<Discovered> {
    let by_pid: HashMap<_, _> = panes.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
    let mut unplaced = Vec::new();
    for mut found in discovered {
        // Whatever its worker ran in is no place of its own.
        if found.agent.headless {
            unplaced.push(found);
            continue;
        }
        let Some(&index) = found.ancestry.iter().find_map(|pid| by_pid.get(pid)) else {
            if found.terminal && !found.multiplexed {
                unplaced.push(found);
            }
            continue;
        };
        let pane = &mut panes[index];
        let terminal = crate::agents::titles::terminal(&pane.title);
        if let Some(harness) = registry::get(found.agent.provider.as_str()) {
            answered(&mut found.agent, &harness.declaration.pane_title, terminal);
        }
        found.agent.title = registry::get(found.agent.provider.as_str()).map_or_else(
            || terminal.trim().to_owned(),
            |harness| {
                harness.declaration.pane_title.apply(
                    terminal,
                    found.conversation_title.as_deref(),
                    pane.project(),
                    &pane.cwd,
                )
            },
        );
        pane.agents.push(found.agent);
    }
    unplaced
}

impl Monitor {
    /// Place discovered agents in `panes` and return those no pane holds,
    /// each titled with the name the owner gave its conversation, if any.
    pub fn refresh(&mut self, panes: &mut [Pane]) -> Vec<Discovered> {
        let discovered = self.discover(panes);
        let mut unplaced = place(discovered, panes);
        crate::agents::programs::place(panes);
        for pane in panes.iter_mut() {
            // A conversation Vendetta resumed is known before its provider
            // reports it, from the launch that resumed it in this pane.
            for agent in &mut pane.agents {
                // One that reports it shows none has left the one resumed, and a shared server's
                // client may have: only the worker asks.
                if agent.session_id.is_empty()
                    && agent.source == "process"
                    && agent.pid == pane.pid
                    && !shared::conversation_unknown(agent.provider.as_str(), agent.pid)
                    && (vendetta_base::in_worker() || agent.detail != shared::UNSURE)
                    && let Some(id) = crate::agents::launch::resumed_session(
                        &pane.server,
                        &agent.provider,
                        pane.pid,
                        &process_start(pane.pid),
                    )
                {
                    agent.session_id = id;
                }
            }
        }
        let names = crate::agents::names::current();
        if !names.is_empty() {
            let placed = panes.iter_mut().flat_map(|pane| pane.agents.iter_mut());
            for agent in placed.chain(unplaced.iter_mut().map(|found| &mut found.agent)) {
                let key = crate::agents::names::key(&agent.provider, agent.pid, &agent.session_id);
                if let Some(name) = names.get(&key) {
                    agent.title.clone_from(name);
                }
            }
        }
        unplaced
    }

    /// Every agent process of this user, wherever it runs; `panes` say what
    /// those in one title it.
    pub(super) fn discover(&mut self, panes: &[Pane]) -> Vec<Discovered> {
        let agents = self.all_agents(panes);
        without_nested(agents, &self.servers)
    }

    /// Lets discoveries reuse the last whole process table while it is
    /// younger than `within`, reading afresh only the processes status
    /// records name and their ancestors: the watcher's passes for a changed
    /// status record, between its scans of all of `/proc`. `None` reads whole.
    pub fn reuse_table(&mut self, within: Option<std::time::Duration>) {
        self.reuse_within = within;
    }

    /// Whether the next discovery may reuse the last table.
    fn reusable(&self) -> bool {
        matches!((self.reuse_within, self.read_at),
            (Some(within), Some(at)) if at.elapsed() < within && !self.processes.is_empty())
    }

    /// The process table a discovery works from: `/proc` read whole, or
    /// the last one, with `wanted` read again and their ancestors (see
    /// [`Self::reuse_table`]). Whether it is the last one.
    fn table(&mut self, wanted: impl Iterator<Item = u32>) -> (HashMap<u32, (u32, String)>, bool) {
        if self.reusable() {
            let mut table = (*self.processes).clone();
            for pid in wanted {
                // Read again though known: a pane's shell the last read found
                // is the agent it since ran in its place.
                table.remove(&pid);
                let mut current = pid;
                for _ in 0..128 {
                    if current == 0 || table.contains_key(&current) {
                        break;
                    }
                    let Some(info) = vendetta_protocol_rt::process::info(current) else {
                        break;
                    };
                    let parent = info.0;
                    table.insert(current, info);
                    current = parent;
                }
            }
            return (table, true);
        }
        self.read_at = Some(std::time::Instant::now());
        (
            kept_table()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .read(&self.hooked),
            false,
        )
    }

    /// Every agent process, including those another agent started.
    fn all_agents(&mut self, panes: &[Pane]) -> Vec<Discovered> {
        // A whole read takes the table before the records, as a process
        // reports only once it runs; a reused table is completed from them.
        let (processes, hooks, reused) = if self.reusable() {
            let hooks = crate::agents::hooks::load();
            let (processes, reused) = self.table(hooks.keys().copied());
            (processes, hooks, reused)
        } else {
            let (processes, reused) = self.table(std::iter::empty());
            (processes, crate::agents::hooks::load(), reused)
        };
        self.hooked = hooks.keys().copied().collect();
        self.unseen.clear();
        self.asking.clear();
        self.backgrounds.clear();
        let uid = Some(vendetta_protocol_rt::process::uid());
        let state = vendetta_protocol_rt::state_directory();
        let mut watched: BTreeMap<String, Vec<Watched>> = BTreeMap::new();
        let mut titled = HashSet::new();
        let mut discovered = Vec::new();
        let mut scans: BTreeMap<String, shared::Scanned> = BTreeMap::new();
        let panes: HashMap<u32, &Pane> = panes.iter().map(|pane| (pane.pid, pane)).collect();
        // Servers' records that their clients show, by session.
        let mut adopted: HashMap<(Process, String), HookRecord> = HashMap::new();
        // Agents, by place in `discovered`, that may be a server's clients.
        let mut unasked: Vec<usize> = Vec::new();
        let known_foreign = foreign()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let mut found_foreign = Vec::new();
        for (&pid, (_, name)) in &processes {
            let named = detect::named(name).is_some();
            let hooked = hooks.contains_key(&pid);
            // A version names Claude's native install's executable: its
            // command line says which harness it is, as a runtime's does.
            if !named
                && Runtime::of(name).is_none()
                && !vendetta_harness::detect::versioned(name)
                && !hooked
            {
                continue;
            }
            // A runtime process already found to be no agent.
            let runtime = !named && !hooked;
            if runtime && self.not_agents.get(&pid).is_some_and(|known| known == name) {
                continue;
            }
            if uid.is_none() || vendetta_protocol_rt::process::owner(pid) != uid {
                if runtime {
                    self.not_agents.insert(pid, name.clone());
                }
                continue;
            }
            // A container's processes are the owner's too, with their own
            // PIDs: its worker lists them, never this one.
            if !vendetta_protocol_rt::process::same_pid_namespace(pid) {
                if runtime {
                    self.not_agents.insert(pid, name.clone());
                }
                continue;
            }
            let (start, has_terminal) = vendetta_protocol_rt::process::start_and_terminal(pid);
            if start.is_empty() {
                continue;
            }
            // A reused table may name a pid that since ran something else.
            if reused
                && vendetta_protocol_rt::process::info(pid).is_none_or(|(_, now)| now != *name)
            {
                continue;
            }
            if known_foreign
                .get(&pid)
                .is_some_and(|(known, started)| known == name && *started == start)
            {
                continue;
            }
            let command_line = if needs_command_line(name) {
                vendetta_protocol_rt::process::command_line(pid).unwrap_or_default()
            } else {
                Vec::new()
            };
            let detected = detect::agent(name, &command_line, pid);
            if runtime
                && detected.is_none()
                && vendetta_protocol_rt::process::started_ms(&start).is_some_and(|started| {
                    chrono::Utc::now().timestamp_millis() - started >= SETTLED.as_millis() as i64
                })
            {
                self.not_agents.insert(pid, name.clone());
            }
            // Exclude services before hook fallback: old hook records must not
            // turn a provider's explicitly non-conversational process into an agent.
            if named && detected.is_none() {
                if let Some(harness) = detect::shared_server(name, &command_line)
                    && !elsewhere(&reported_environment(pid, &processes), &state)
                {
                    let scanned = scans.entry(harness.id().to_string()).or_default();
                    scanned.servers.push(Process { pid, start });
                }
                continue;
            }
            let process = Process {
                pid,
                start: start.clone(),
            };
            let tie = match detected {
                Some(harness) if shared::asks(harness) => {
                    shared::tie(harness.id().as_str(), &process)
                }
                _ => shared::Tie::Own,
            };
            // Its own records, or while its server runs its conversation, the
            // server's of that one.
            let runs = match &tie {
                shared::Tie::Shows(server, _) => server,
                _ => &process,
            };
            let hook = hooks
                .get(&runs.pid)
                .into_iter()
                .flatten()
                .filter(|hook| {
                    hook.process_start == runs.start
                        && match &tie {
                            // Its end was another terminal's: this one shows it.
                            shared::Tie::Shows(_, shown) => {
                                hook.shared
                                    && hook.session_id == shown.session_id
                                    && hook.activity
                                        != Some(crate::agents::history::Activity::Stopped)
                            }
                            shared::Tie::Unsure => false,
                            shared::Tie::Own | shared::Tie::Unasked => !hook.shared,
                        }
                        && registry::get(&hook.provider).is_some()
                        && detected.is_none_or(|harness| hook.provider == harness.id().as_str())
                })
                .max_by_key(|hook| hook.updated_ms);
            if let Some(hook) = hook.filter(|hook| hook.shared) {
                let mine = HookRecord {
                    pid,
                    process_start: start.clone(),
                    shared: false,
                    ..hook.clone()
                };
                adopted.insert((process.clone(), hook.session_id.clone()), mine);
            }
            let Some(harness) =
                detected.or_else(|| hook.and_then(|hook| registry::get(&hook.provider)))
            else {
                continue;
            };
            // One a keeper holds is an agent, though its harness's command for that is a service.
            let kept = detect::kept(name, pid).is_some();
            if !kept && detect::is_service(harness, &command_line) {
                continue;
            }
            let provider = harness.plugin.id();
            // Bounded: an environment larger than this is not ours. Read only
            // for agents: most runtimes on a host are not one.
            let environment = reported_environment(pid, &processes);
            // Another worker's agent is that worker's, wherever it runs.
            if internal(&environment) || elsewhere(&environment, &state) {
                found_foreign.push((pid, (name.clone(), start.clone())));
                continue;
            }
            // The transcripts it holds open by its harness's prefix: its
            // harness reads its status from them. A server's client holds
            // none: the server does.
            let mut transcripts: Vec<PathBuf> = harness
                .declaration
                .open_transcript_prefix
                .as_deref()
                .map(|prefix| {
                    vendetta_protocol_rt::process::open_files(pid)
                        .into_iter()
                        .filter(|path| open_transcript(path, prefix))
                        .collect()
                })
                .unwrap_or_default();
            // The conversation it holds now, which it may have moved to with no
            // record of it yet (`/clear`): the newest record is then another's.
            let held = (harness.capabilities.idle_until_recorded && !kept)
                .then_some(harness.declaration.open_transcript_prefix.as_deref())
                .flatten()
                .and_then(|prefix| held_conversation(&transcripts, prefix));
            let hook = match &held {
                Some(held) if hook.is_some_and(|hook| hook.session_id != *held) => hooks
                    .get(&pid)
                    .into_iter()
                    .flatten()
                    .filter(|hook| {
                        hook.process_start == start && !hook.shared && hook.session_id == *held
                    })
                    .max_by_key(|hook| hook.updated_ms),
                _ => hook,
            };
            if let shared::Tie::Shows(_, shown) = &tie {
                transcripts.extend(shown.transcript.clone());
            }
            let ancestry = ancestry(pid, &processes);
            if shared::asks(harness) {
                let pane = ancestry.iter().find_map(|pid| panes.get(pid));
                let pane = pane.map(|pane| Pane::clone(pane));
                let scanned = scans.entry(harness.id().to_string()).or_default();
                scanned.agents.push((process.clone(), pane));
                if tie == shared::Tie::Unasked && hook.is_none() && transcripts.is_empty() {
                    unasked.push(discovered.len());
                }
            }
            if harness.capabilities.transcript_status && !kept {
                watched.entry(harness.id().to_string()).or_default().extend(
                    transcripts.iter().map(|path| Watched {
                        pid: runs.pid,
                        start: runs.start.clone(),
                        shared: runs.pid != pid,
                        path: path.clone(),
                    }),
                );
            }
            let mut session_id = String::new();
            let mut signal = Signal::default();
            let mut source = "process";
            if let Some(hook) = hook.filter(|hook| {
                hook.provider == provider
                    && (session_id.is_empty() || session_id == hook.session_id)
            }) && hook.updated_ms > signal.updated_ms
            {
                session_id = hook.session_id.clone();
                signal.state = hook.state;
                signal.question_pending = hook.state == State::Input
                    && hook
                        .question_pending
                        .unwrap_or(hook.activity == Some(crate::agents::history::Activity::Input));
                signal.detail = hook_detail(hook);
                signal.updated_ms = hook.updated_ms;
                signal.limit_resets_ms = hook.limit_resets_ms;
                signal.permission_mode = hook.permission_mode.clone();
                signal.choice_ms = hook.choice_ms;
                signal.compacting_ms = hook.compacting_ms;
                signal.turn = hook.turn.clone().filter(|id| turns::token(id));
                signal.approval_ms = hook.approval_ms;
                signal.headless = hook.headless;
                signal.title = hook_title(hook);
                signal.auth_failed = hook.auth_failed;
                signal.background = hook.background_since_ms.map(|since_ms| {
                    vendetta_protocol::agent::BackgroundWork {
                        jobs: hook.background_jobs() as u32,
                        since_ms,
                    }
                });
                signal.running_jobs = hook
                    .background
                    .iter()
                    .filter(|work| work.kind != BackgroundKind::Subagent)
                    .count() as u32;
                source = &harness.declaration.status_source;
                if !hook.background.is_empty() {
                    self.backgrounds.insert(pid, hook.background.clone());
                }
                if let Some(call) = hook
                    .question_call
                    .as_ref()
                    .filter(|_| signal.question_pending)
                {
                    self.asking.insert(pid, call.clone());
                }
                if let Some(unseen) = &hook.unseen {
                    self.unseen.insert(pid, unseen.clone());
                }
                if let Some(moved) = &hook.model_moved {
                    crate::agents::model_moves::tell(
                        &vendetta_protocol::conversation_key(
                            vendetta_ui_common::process::boot_id(),
                            provider,
                            pid,
                            &start,
                            &session_id,
                        ),
                        moved,
                        chrono::Utc::now().timestamp_millis(),
                    );
                }
            } else if tie == shared::Tie::Unsure {
                signal.detail = shared::UNSURE.into();
            } else if kept {
                // Its record is gone. One that is noted nowhere is only being started.
                let Some(noted) = vendetta_harness::native::Kept::of(pid, &start) else {
                    continue;
                };
                session_id = noted.session;
            } else if harness.capabilities.idle_until_recorded {
                signal.state = State::Idle;
                signal.detail = "Ready for a prompt".into();
                if let shared::Tie::Shows(_, shown) = &tie
                    && shown.transcript.is_some()
                {
                    session_id = shown.session_id.clone();
                } else if let Some(held) = held {
                    session_id = held;
                }
            }
            let now = chrono::Utc::now().timestamp_millis();
            let signal = limit_shown(signal, now);
            let turn_started_ms =
                turns::started((pid, start.clone(), session_id.clone()), &signal, now);
            turns::note_failed(pid, &start, &signal);
            turns::note_approval(pid, &start, &signal);
            // Its Mod's records went stale: shown, and its last known state
            // may let an idle stop through (`idle_target`).
            let bridge_stale_ms = hook
                .filter(|hook| {
                    hook.stale
                        && hook.provider == provider
                        && hook.session_id == session_id
                        && hook.heartbeat_ms > 0
                })
                .map(|hook| hook.heartbeat_ms);
            let bridge_stale_ms = stale_since(pid, &start, &session_id, bridge_stale_ms);
            let cwd = vendetta_protocol_rt::process::cwd(pid)
                .and_then(|path| path.to_str().map(String::from))
                .unwrap_or_default();
            let terminal = has_terminal;
            // Listed, and stopped, also with its record gone.
            let headless = signal.headless || kept && !terminal;
            let multiplexed = ancestry
                .iter()
                // Linux names tmux's server `tmux: server`; macOS keeps `tmux`.
                .any(|pid| {
                    processes
                        .get(pid)
                        .is_some_and(|(_, name)| matches!(name.as_str(), "tmux:" | "tmux"))
                });
            // Its conversation's own title, where its pane's cannot stand for
            // it: outside tmux (one started by hand in a terminal), or where
            // the harness's pane title may be a generic name. Read from the
            // transcripts it holds open: those its prefix names, else those
            // named for the conversation (omp's `<time>_<id>.jsonl`); the
            // harness verifies each header is that conversation's, and finds
            // it by its id where none is (Claude holds none open).
            let conversation_title = (harness.capabilities.conversation_titles
                && !session_id.is_empty()
                && (headless || !multiplexed || harness.declaration.pane_title.generic.is_some()))
            .then(|| {
                titled.insert((harness.id().to_string(), session_id.clone()));
                let prefixed = harness.declaration.open_transcript_prefix.is_some();
                live::title(
                    harness.id().as_str(),
                    &session_id,
                    signal.updated_ms,
                    || {
                        if prefixed {
                            return transcripts;
                        }
                        vendetta_protocol_rt::process::open_files(pid)
                            .into_iter()
                            .filter(|path| names_conversation(path, &session_id))
                            .collect()
                    },
                )
            })
            .flatten();
            let title = choose_title(conversation_title.as_deref(), signal.title.as_deref(), &cwd);
            discovered.push(Discovered {
                agent: Agent {
                    provider: harness.id().clone(),
                    title,
                    pid,
                    session_id,
                    state: signal.state,
                    question_pending: signal.question_pending,
                    detail: signal.detail,
                    updated_ms: signal.updated_ms,
                    source: source.into(),
                    cwd,
                    bridge_stale_ms,
                    limit_resets_ms: signal.limit_resets_ms,
                    auth_failed: signal.auth_failed,
                    background: signal.background,
                    running_jobs: signal.running_jobs,
                    turn_started_ms,
                    permission_mode: signal.permission_mode,
                    choice_ms: signal.choice_ms,
                    compacting_ms: signal.compacting_ms,
                    headless,
                },
                ancestry,
                terminal,
                multiplexed,
                conversation_title,
            });
        }
        // Where a server runs, one not asked about may be its client.
        for index in unasked {
            let agent = &mut discovered[index].agent;
            let shares = |scanned: &shared::Scanned| !scanned.servers.is_empty();
            if scans.get(agent.provider.as_str()).is_some_and(shares) {
                agent.state = State::Unknown;
                agent.detail = shared::UNSURE.into();
            }
        }
        self.servers = scans
            .values()
            .flat_map(|scanned| scanned.servers.iter().map(|server| server.pid))
            .collect();
        for scanned in scans.values_mut() {
            scanned.agents.retain(|(agent, _)| {
                !ancestry(agent.pid, &processes)[1..]
                    .iter()
                    .any(|above| self.servers.contains(above))
            });
        }
        crate::agents::hooks::shown(&hooks, adopted.into_values().collect());
        shared::ask(scans, &hooks);
        live::watch(watched);
        live::keep_titles(&titled);
        // A pid gone, or running something else, is read afresh.
        self.not_agents
            .retain(|pid, known| processes.get(pid).is_some_and(|(_, name)| name == known));
        {
            let mut foreign = foreign()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            foreign.extend(found_foreign);
            foreign.retain(|pid, (known, _)| {
                processes.get(pid).is_some_and(|(_, name)| name == known)
            });
        }
        self.processes = std::sync::Arc::new(processes);
        discovered
    }

    /// Drops the last process table, which only a discovery within
    /// [`Self::reuse_table`]'s window reuses: an idle connection's copy.
    pub fn forget_table(&mut self) {
        self.processes = std::sync::Arc::default();
        self.read_at = None;
    }

    /// The dialogs the last discovery's records say a command may open, by pid.
    pub fn unseen(&self) -> &HashMap<u32, vendetta_harness::native::Dialog> {
        &self.unseen
    }

    /// The key of the call that asks the question agent `pid` waits on, as the last discovery's
    /// records say.
    pub fn asking(&self, pid: u32) -> Option<&str> {
        self.asking.get(&pid).map(String::as_str)
    }

    /// What each agent runs in the background, by pid, as the last discovery's records say:
    /// sub-agents and servers too.
    pub fn backgrounds(&self) -> &HashMap<u32, Vec<Background>> {
        &self.backgrounds
    }

    /// The process table the last discovery read.
    pub fn processes(&self) -> std::sync::Arc<HashMap<u32, (u32, String)>> {
        self.processes.clone()
    }
}

mod live;
mod shared;
mod turns;

pub use live::rewatch;
pub(crate) use shared::end_conversations;
pub use shared::{
    Ended, Looks, Runs, above_server, conversation_unknown, end_turn, look_through, prompt,
    still_shows, switching,
};
pub use turns::{approval_opened, failed as failed_turn};

/// Whether open file `path` is a live transcript named by `prefix`: the
/// start of its name, or with a `/`, of its folder's name and its own
/// (`conversations/`: any file in a folder `conversations`).
fn open_transcript(path: &Path, prefix: &str) -> bool {
    let name = |path: &Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
    };
    match prefix.split_once('/') {
        Some((folder, start)) => {
            path.parent().and_then(name).as_deref() == Some(folder)
                && name(path).is_some_and(|name| name.starts_with(start))
        }
        None => name(path).is_some_and(|name| name.starts_with(prefix)),
    }
}

/// The one conversation `open` files name, each in the folder `prefix` names
/// after its conversation (`FOLDER/START`); none by a `prefix` without one.
fn held_conversation(open: &[PathBuf], prefix: &str) -> Option<String> {
    let (_, start) = prefix.split_once('/')?;
    let mut named = open.iter().map(|path| {
        let stem = path.file_stem()?.to_str()?;
        stem.strip_prefix(start).filter(|id| !id.is_empty())
    });
    let first = named.next()??;
    named
        .all(|name| name == Some(first))
        .then(|| first.to_owned())
}

/// Whether an open file's name holds conversation `session_id`'s id, as
/// the transcript of a harness that declares no prefix is named.
fn names_conversation(path: &Path, session_id: &str) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().contains(session_id))
}

#[cfg(test)]
pub(super) mod tests;
