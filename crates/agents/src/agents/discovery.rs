//! Agent discovery from `/proc`, placement into panes, logical projects, transcript fallback, and shared live ranking.

use crate::agents::harness::detect::{self, needs_command_line};
use crate::terminals::terminal::Pane;
use vendetta_base::harnesses as registry;
use vendetta_protocol::Runtime;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
};
use vendetta_harness::wire::Watched;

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
        && vendetta_protocol::process::started_ms(process_start)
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
    pub(super) auth_failed: Option<vendetta_protocol::AuthFailed>,
    pub(super) background: Option<vendetta_protocol::agent::BackgroundWork>,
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
}

/// The whole reads' table, kept between them (see
/// [`vendetta_protocol::process::Table`]): a process known and settled is
/// not read again each scan. One for the worker, not one per connection:
/// each connection's monitor read every process again on its first scan
/// and each [`vendetta_protocol::process::WHOLE_TABLE`] after, the app's,
/// the dashboard's, and each plugin's apart.
fn kept_table() -> &'static std::sync::Mutex<vendetta_protocol::process::Table> {
    vendetta_instance::instance_local! {
        static TABLE: std::sync::OnceLock<std::sync::Mutex<vendetta_protocol::process::Table>> =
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

/// Whether a process's environment names another Vendetta state directory
/// than this one, as an owned test's does: its hooks report to another worker.
fn elsewhere(environment: &[u8], state: &Path) -> bool {
    vendetta_protocol::state_directory_of(environment).is_some_and(|theirs| theirs != state)
}

pub fn processes() -> HashMap<u32, (u32, String)> {
    vendetta_protocol::process::table()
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

pub use vendetta_protocol::agent::project;

/// An agent started by another agent's tool, such as a one-shot run of a
/// harness from a shell call, belongs to that agent's turn: it is never an
/// agent of its own.
fn without_nested(discovered: Vec<Discovered>) -> Vec<Discovered> {
    let pids: HashSet<u32> = discovered.iter().map(|found| found.agent.pid).collect();
    discovered
        .into_iter()
        .filter(|found| !found.ancestry.iter().skip(1).any(|pid| pids.contains(pid)))
        .collect()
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
        let Some(&index) = found.ancestry.iter().find_map(|pid| by_pid.get(pid)) else {
            if found.terminal && !found.multiplexed {
                unplaced.push(found);
            }
            continue;
        };
        let pane = &mut panes[index];
        let terminal = crate::agents::titles::terminal(&pane.title);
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
        let discovered = self.discover();
        let mut unplaced = place(discovered, panes);
        crate::agents::programs::place(panes);
        for pane in panes.iter_mut() {
            // A conversation Vendetta resumed is known before its provider
            // reports it, from the launch that resumed it in this pane.
            for agent in &mut pane.agents {
                if agent.session_id.is_empty()
                    && agent.pid == pane.pid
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

    /// Every agent process of this user, wherever it runs.
    pub(super) fn discover(&mut self) -> Vec<Discovered> {
        without_nested(self.all_agents())
    }

    /// Lets discoveries reuse the last whole process table while it is
    /// younger than `within`, reading afresh only the processes status
    /// records name and their ancestors: the watcher's passes for a changed
    /// status record, between its scans of all of `/proc`. `None` reads whole.
    pub fn reuse_table(&mut self, within: Option<std::time::Duration>) {
        self.reuse_within = within;
    }

    /// The process table a discovery works from: `/proc` read whole, or
    /// the last one, completed with `wanted` and their ancestors (see
    /// [`Self::reuse_table`]). Whether it is the last one.
    /// Whether the next discovery may reuse the last table.
    fn reusable(&self) -> bool {
        matches!((self.reuse_within, self.read_at),
            (Some(within), Some(at)) if at.elapsed() < within && !self.processes.is_empty())
    }

    fn table(&mut self, wanted: impl Iterator<Item = u32>) -> (HashMap<u32, (u32, String)>, bool) {
        if self.reusable() {
            let mut table = (*self.processes).clone();
            for pid in wanted {
                let mut current = pid;
                for _ in 0..128 {
                    if current == 0 || table.contains_key(&current) {
                        break;
                    }
                    let Some(info) = vendetta_protocol::process::info(current) else {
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
    fn all_agents(&mut self) -> Vec<Discovered> {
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
        let uid = Some(vendetta_protocol::process::uid());
        let state = vendetta_protocol::state_directory();
        let mut watched: BTreeMap<String, Vec<Watched>> = BTreeMap::new();
        let mut titled = HashSet::new();
        let mut discovered = Vec::new();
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
            if uid.is_none() || vendetta_protocol::process::owner(pid) != uid {
                if runtime {
                    self.not_agents.insert(pid, name.clone());
                }
                continue;
            }
            // A container's processes are the owner's too, with their own
            // PIDs: its worker lists them, never this one.
            if !vendetta_protocol::process::same_pid_namespace(pid) {
                if runtime {
                    self.not_agents.insert(pid, name.clone());
                }
                continue;
            }
            let start = process_start(pid);
            if start.is_empty() {
                continue;
            }
            // A reused table may name a pid that since ran something else.
            if reused && vendetta_protocol::process::info(pid).is_none_or(|(_, now)| now != *name) {
                continue;
            }
            if known_foreign
                .get(&pid)
                .is_some_and(|(known, started)| known == name && *started == start)
            {
                continue;
            }
            let command_line = if needs_command_line(name) {
                vendetta_protocol::process::command_line(pid).unwrap_or_default()
            } else {
                Vec::new()
            };
            let detected = detect::harness(name, &command_line);
            if runtime
                && detected.is_none()
                && vendetta_protocol::process::started_ms(&start).is_some_and(|started| {
                    chrono::Utc::now().timestamp_millis() - started >= SETTLED.as_millis() as i64
                })
            {
                self.not_agents.insert(pid, name.clone());
            }
            // Exclude services before hook fallback: old hook records must not
            // turn a provider's explicitly non-conversational process into an agent.
            if named && detected.is_none() {
                continue;
            }
            let hook = hooks
                .get(&pid)
                .into_iter()
                .flatten()
                .filter(|hook| {
                    hook.pid == pid
                        && hook.process_start == start
                        && registry::get(&hook.provider).is_some()
                        && detected.is_none_or(|harness| hook.provider == harness.id().as_str())
                })
                .max_by_key(|hook| hook.updated_ms);
            let Some(harness) =
                detected.or_else(|| hook.and_then(|hook| registry::get(&hook.provider)))
            else {
                continue;
            };
            if detect::is_service(harness, &command_line) {
                continue;
            }
            let provider = harness.plugin.id();
            // Bounded: an environment larger than this is not ours. Read only
            // for agents: most runtimes on a host are not one.
            let environment = vendetta_protocol::process::environment(pid).unwrap_or_default();
            // Another worker's agent is that worker's, wherever it runs.
            if internal(&environment) || elsewhere(&environment, &state) {
                found_foreign.push((pid, (name.clone(), start.clone())));
                continue;
            }
            // The transcripts it holds open by its harness's prefix: its
            // harness reads its status from them.
            let transcripts: Vec<PathBuf> = harness
                .declaration
                .open_transcript_prefix
                .as_deref()
                .map(|prefix| {
                    vendetta_protocol::process::open_files(pid)
                        .into_iter()
                        .filter(|path| open_transcript(path, prefix))
                        .collect()
                })
                .unwrap_or_default();
            if harness.capabilities.transcript_status {
                watched.entry(harness.id().to_string()).or_default().extend(
                    transcripts.iter().map(|path| Watched {
                        pid,
                        start: start.clone(),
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
                signal.auth_failed = hook.auth_failed;
                signal.background = hook.background_since_ms.map(|since_ms| {
                    vendetta_protocol::agent::BackgroundWork {
                        jobs: hook.background_jobs() as u32,
                        since_ms,
                    }
                });
                source = &harness.declaration.status_source;
            } else if harness.capabilities.idle_until_recorded {
                signal.state = State::Idle;
                signal.detail = "Ready for a prompt".into();
            }
            let now = chrono::Utc::now().timestamp_millis();
            let signal = limit_shown(signal, now);
            let turn_started_ms =
                turns::started((pid, start.clone(), session_id.clone()), &signal, now);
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
            let cwd = vendetta_protocol::process::cwd(pid)
                .and_then(|path| path.to_str().map(String::from))
                .unwrap_or_default();
            let terminal = vendetta_protocol::process::terminal(pid);
            let ancestry = ancestry(pid, &processes);
            let multiplexed = ancestry
                .iter()
                // Linux names tmux's server `tmux: server`; macOS keeps `tmux`.
                .any(|pid| {
                    processes
                        .get(pid)
                        .is_some_and(|(_, name)| matches!(name.as_str(), "tmux:" | "tmux"))
                });
            // Its conversation's own title, where its pane's cannot stand for
            // it: outside tmux (omp started by hand in a terminal), or where
            // the harness's pane title may be a generic name. Read from the
            // transcripts it holds open: those its prefix names, else those
            // named for the conversation (omp's `<time>_<id>.jsonl`); the
            // harness verifies each header is that conversation's.
            let conversation_title = (harness.capabilities.conversation_titles
                && !session_id.is_empty()
                && (!multiplexed || harness.declaration.pane_title.generic.is_some()))
            .then(|| {
                titled.insert((harness.id().to_string(), session_id.clone()));
                let prefixed = harness.declaration.open_transcript_prefix.is_some();
                live::title(harness.id().as_str(), &session_id, || {
                    if prefixed {
                        return transcripts;
                    }
                    vendetta_protocol::process::open_files(pid)
                        .into_iter()
                        .filter(|path| names_conversation(path, &session_id))
                        .collect()
                })
            })
            .flatten();
            let title = conversation_title.clone().unwrap_or_else(|| project(&cwd));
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
                    turn_started_ms,
                },
                ancestry,
                terminal,
                multiplexed,
                conversation_title,
            });
        }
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

    /// The process table the last discovery read.
    pub fn processes(&self) -> std::sync::Arc<HashMap<u32, (u32, String)>> {
        self.processes.clone()
    }
}

mod live;
mod turns;

pub use live::rewatch;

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

/// Whether an open file's name holds conversation `session_id`'s id, as
/// the transcript of a harness that declares no prefix is named.
fn names_conversation(path: &Path, session_id: &str) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().contains(session_id))
}

#[cfg(test)]
mod tests;
