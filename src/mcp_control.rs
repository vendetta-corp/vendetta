use crate::{
    codex::{self, Agent, Discovered, Monitor, State},
    history,
    host::{Host, Input, LaunchDestination, Pane, TerminalRef},
    mcp_messages,
};
use anyhow::{Context, Result, bail, ensure};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use muxscope_protocol::Provider;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

pub(crate) use muxscope_protocol::{
    InputBlockReason, conversation_key, process_identity, process_key, serialized_key,
};

#[derive(Clone, PartialEq, Eq)]
struct Identity {
    boot: String,
    /// The host that shows the agent, empty outside every host.
    server: String,
    pane: String,
    pane_pid: u32,
    pane_start: String,
    pid: u32,
    start: String,
    provider: Provider,
    session_id: String,
    executable: std::path::PathBuf,
}

/// A handle's agent is gone, or its pid runs another program now (a wrapper
/// that exec'd its provider): nothing reached it, and a new listing names it
/// again if it still runs.
#[derive(Debug)]
pub(crate) struct Stale;

impl std::fmt::Display for Stale {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Agent closed or restarted; refresh list_agents")
    }
}

impl std::error::Error for Stale {}

/// A new handle or disappearing discovery result is not proof of process exit.
/// Both keys must name the same provider, and the replacement must be live.
/// Whether the exact process `key` names is proven exited: a host process
/// from another boot, or whose pid no longer runs with its start time; a
/// machine's process once its project is no longer a container project (its
/// container went with it). Also whether that is why. Never a peer's.
pub(crate) fn process_gone(key: &str) -> Result<(bool, bool)> {
    if let Some((machine, _)) = muxscope_protocol::machine_identity(key) {
        let state = muxscope_protocol::state_directory();
        let recorded = crate::machines::projects::read(&state)?.contains_key(machine);
        return Ok((!recorded, !recorded));
    }
    let Some((boot, _, pid, start)) = process_identity(key) else {
        return Ok((false, false));
    };
    Ok((
        boot != muxscope_ui_common::process::boot_id() || history::process_exited(pid, start),
        false,
    ))
}

pub(crate) fn replaced_process_exited(previous: &str, current: &str) -> bool {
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
        && boot == muxscope_ui_common::process::boot_id()
        && codex::process_start(pid) == start
        && (old_boot != boot || history::process_exited(old_pid, old_start))
}

#[derive(Clone, PartialEq, Eq)]
struct SessionIdentity {
    server: String,
    session_id: String,
}

#[derive(Serialize)]
struct TmuxSession {
    id: String,
    tmux_session_id: String,
    tmux_session_name: String,
    cwd: String,
    attached_clients: u32,
    #[serde(skip)]
    server: String,
    #[serde(skip)]
    activity: u64,
}

/// How long an overview peek's missing transcript goes unsearched.
const PEEK_RETRY: std::time::Duration = std::time::Duration::from_secs(30);

/// The Master's name wherever Muxscope shows it, whatever its conversation's.
pub(crate) const MASTER: &str = "Master";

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
}

/// How old a scan a listing reuses may be.
const RECENT_SCAN: std::time::Duration = std::time::Duration::from_millis(250);
/// How old a scan may be that only finds the process a read then checks again
/// by its exact identity ([`Control::resolve_recent`], an idle status): the
/// worker's watcher scans each second while anyone listens, so its newest
/// scan serves, and a read never scans just to find its agent.
const RECENT_READ: std::time::Duration = std::time::Duration::from_millis(1250);
/// How old a scan the overview and the canvas may draw: the owner's clients
/// reread them a moment after an `agents` event, so the watcher's scan that
/// published it serves, and whatever changed since brings another event.
const BOARD_SCAN: std::time::Duration = RECENT_READ;

/// The newest scan any of one worker's connections took. A read on another
/// connection reuses it while it is younger than [`RECENT_SCAN`], so the
/// subscribers an `agents` event wakes list the scan that published it
/// instead of each scanning again. Writes never read it.
#[derive(Clone, Default)]
pub(crate) struct SharedScan(Arc<std::sync::Mutex<Option<Arc<Scan>>>>);

impl SharedScan {
    fn offer(&self, scan: &Arc<Scan>) {
        let mut latest = self.0.lock().unwrap();
        if latest.as_ref().is_none_or(|held| held.at < scan.at) {
            *latest = Some(scan.clone());
        }
    }

    fn latest(&self) -> Option<Arc<Scan>> {
        self.0.lock().unwrap().clone()
    }
}
/// How much history the canvas looks through for ended agents, how many
/// ended ones it adds when asked, and the most windows it shows.
const CANVAS_HISTORY: usize = 500;
const CANVAS_ENDED: usize = 100;
const CANVAS_WINDOWS: usize = 500;

/// What the canvas is built from.
struct CanvasParts {
    windows: Value,
    notes: Vec<Value>,
    members: Vec<crate::canvas::Member>,
    master: String,
}

pub struct Control {
    host: Arc<crate::host::Hosts>,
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
    tmux_sessions: HashMap<String, SessionIdentity>,
    archives: HashMap<String, history::Entry>,
    /// Each archive's handle by its process and conversation.
    archive_ids: HashMap<ArchiveKey, String>,
    transcript_paths: HashMap<String, PathBuf>,
    /// The overview's peeks at live agents' transcripts by agent handle, or
    /// when one was last not found.
    peeks: HashMap<String, Result<mcp_messages::Peek, std::time::Instant>>,
    resumed: std::collections::HashSet<String>,
    next: u64,
    namespace: String,
    supervised: Option<std::sync::Arc<dyn Fn() -> bool + std::marker::Send + Sync>>,
    owner: Option<std::sync::Arc<dyn Fn() -> bool + std::marker::Send + Sync>>,
    /// The connected process, for a socket client.
    peer: Option<u32>,
    /// The worker's manager relay, whose team updates keep a turn quiet.
    relay: bool,
    /// Where accepted prompts are tracked until read or dropped.
    prompts: Option<std::sync::Arc<std::sync::Mutex<crate::prompts::Prompts>>>,
    /// What Muxscope sends in its own name (a brief, a team change or
    /// update), while it sends it.
    sending_as: Option<crate::prompts::Origin>,
    /// The manager the worker's reconciler starts an agent for.
    creating_for: Option<String>,
    /// How what Muxscope sends in its own name names its session.
    naming: Option<crate::claude_bridge::Naming>,
    /// This connection's handles for machine agents and entries.
    machine_handles: crate::machines::route::Handles,
    /// How deep in its own calls this control is: only a caller's own call,
    /// at depth 0, reaches machines; the host's calls for it stay local.
    depth: u32,
    /// Never reach machines: the worker's relay and auto-delete, whose
    /// machines run their own.
    local_only: bool,
    /// See [`Self::machine_link`].
    machine_link: bool,
    /// The person another worker's link speaks for, while it sends a prompt
    /// across a share: every prompt it sends is theirs.
    person: Option<crate::prompts::Origin>,
    /// This connection's handles for what other people share.
    peer_handles: crate::peers::route::Handles,
    /// Never reach other people: a link's own control, which answers them.
    without_peers: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CanvasMoves {
    moves: Vec<crate::canvas::Move>,
    #[serde(default)]
    sizes: Vec<crate::canvas::Size>,
    #[serde(default)]
    exited: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CanvasArgs {
    #[serde(default)]
    sizes: Vec<crate::canvas::Size>,
    #[serde(default)]
    exited: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CanvasTidy {
    #[serde(default)]
    exited: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CanvasColor {
    project: String,
    color: u32,
    /// Whose shared project, for a frame another person's project draws.
    #[serde(default)]
    person: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    id: Option<String>,
    conversation_key: Option<String>,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentInfo {
    id: Option<String>,
    conversation_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Close {
    id: String,
    #[serde(default)]
    guard_state: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseIdle {
    id: String,
    activity_key: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    id: String,
    lines: Option<u32>,
    #[serde(default)]
    check_input: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadMessages {
    id: String,
    cursor: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadProgress {
    id: String,
    cursor: Option<String>,
    #[serde(default)]
    from_turn_start: bool,
    #[serde(default)]
    content: mcp_messages::ProgressContent,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Send {
    id: String,
    text: String,
    #[serde(default)]
    require_idle: bool,
    /// A schedule or dictation sending for the owner; an agent's own sends
    /// are always the agent's.
    #[serde(default)]
    origin: Option<crate::prompts::Origin>,
}

/// How one prompt names the conversation it goes to.
struct Named {
    conversation: String,
    naming: crate::claude_bridge::Naming,
    /// The manager waited for this prompt to name it.
    waited: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordPrompt {
    conversation_key: String,
    text_hash: String,
    origin: crate::prompts::Origin,
}

/// Who may say they sent a prompt in the owner's place, and what they may
/// call themselves: a schedule or dictation, a short single-line name.
/// A provider command that ends the session: `/exit` and `/quit` (Claude
/// Code, Codex, omp), and their short forms.
/// Whether a prompt would end its agent's session, which only its owner may.
pub(crate) fn quits(text: &str) -> bool {
    quit_command(text)
}

fn quit_command(text: &str) -> bool {
    let command = text.split_whitespace().next().unwrap_or_default();
    matches!(
        command.to_ascii_lowercase().as_str(),
        "/exit" | "/quit" | "/q" | "/bye"
    )
}

fn claimed_origin(origin: &crate::prompts::Origin) -> Result<()> {
    use crate::prompts::OriginKind;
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
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerQuestion {
    id: String,
    question_id: String,
    #[serde(default)]
    answers: Vec<muxscope_protocol::Answer>,
    #[serde(default)]
    cancel: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    provider: Option<String>,
    cwd: String,
    #[serde(default)]
    project: String,
    session_profile: Option<crate::session_profiles::Profile>,
    #[serde(default)]
    placement: Placement,
    /// The terminal host, when not `[launch] host`.
    host: Option<String>,
    name: Option<String>,
    /// The provider's model; its default when absent, or for an agent a
    /// manager creates, `[harnesses.PROVIDER] team`'s.
    model: Option<String>,
    /// The provider's effort, as `model`.
    effort: Option<String>,
    /// Start a manager, briefed with its team and `task` once it takes input.
    #[serde(default)]
    manager: bool,
    /// The conversations the new manager manages.
    #[serde(default)]
    members: Vec<String>,
    /// The owner's request for the new manager.
    task: Option<String>,
    /// What the new manager's agents run with, by provider.
    #[serde(default)]
    team: BTreeMap<String, crate::harnesses::Choice>,
    /// A first prompt for a new agent (not a manager, whose is `task`): sent
    /// once it takes input, through `send_message`'s guards, never replayed.
    prompt: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetTeamChoice {
    /// The manager's conversation; the calling agent when omitted.
    manager: Option<String>,
    /// The configured default when omitted.
    provider: Option<String>,
    model: Option<String>,
    effort: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerApproval {
    id: String,
    approval_id: String,
    allow: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TeamOf {
    /// The manager's conversation; the calling agent when omitted.
    manager: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assign {
    /// The manager's conversation; the calling agent when omitted.
    manager: Option<String>,
    members: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    agents: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteMember {
    /// The member's conversation_key or process_key.
    agent: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mute {
    agents: Vec<String>,
    muted: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectCall {
    folder: String,
    trusted: Option<bool>,
    /// The file's hash as `project_files` showed it, for trusting and approving.
    hash: Option<String>,
    /// `agent` or `schedule`, for `approve_project_item`.
    kind: Option<String>,
    id: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Keep {
    agents: Vec<String>,
    kept: bool,
}

/// The longest request a new manager's brief carries.
const MAX_TASK: usize = 32 * 1024;
/// The most agents one team call names.
const MAX_TEAM_CALL: usize = 64;
/// How long a new manager has to take its brief.
const BRIEF_TIMEOUT: Duration = Duration::from_secs(30);

/// Each listed agent's place in a team: `manager` when it manages one, and
/// `managed_by`, its manager's conversation; and whether it is `muted`. A
/// process key in a team or muted follows its process to the conversation its
/// provider since named, and one whose process ended unnamed leaves.
fn place_in_teams(agents: &mut [Value]) {
    let teams = crate::teams::current();
    let named: Vec<(String, String)> = agents
        .iter()
        .filter_map(|agent| {
            let process = agent["process_key"].as_str()?;
            let conversation = agent["conversation_key"].as_str()?;
            (process != conversation).then(|| (process.to_owned(), conversation.to_owned()))
        })
        .collect();
    let stored = || {
        teams
            .managers
            .iter()
            .flat_map(|(manager, team)| std::iter::once(manager).chain(&team.members))
    };
    let renamed = named
        .iter()
        .any(|(process, _)| stored().any(|key| key == process));
    let ended = |key: &str| {
        muxscope_protocol::process_identity(key).is_some_and(|(boot, _, pid, start)| {
            boot != muxscope_ui_common::process::boot_id() || codex::process_start(pid) != start
        })
    };
    let teams = if renamed || stored().any(|key| ended(key)) {
        let _ = crate::teams::update(|teams| {
            teams.rename(&named);
            teams.forget(ended);
            Ok(())
        });
        crate::teams::current()
    } else {
        teams
    };
    let mutes = crate::mutes::current();
    let mutes = if named.iter().any(|(process, _)| mutes.contains(process))
        || mutes.iter().any(|key| ended(key))
    {
        let _ = crate::mutes::update(|mutes| {
            crate::mutes::rename(mutes, &named);
            crate::mutes::forget(mutes, ended);
            Ok(())
        });
        crate::mutes::current()
    } else {
        mutes
    };
    // A kept process key follows its conversation, but an ended one stays:
    // it still keeps that exited conversation.
    if named
        .iter()
        .any(|(process, _)| crate::kept::current().contains(process))
    {
        let _ = crate::kept::update(|kept| Ok(crate::kept::rename(kept, &named)));
    }
    let kept = crate::kept::current();
    if !named.is_empty() {
        let _ = crate::names::rename(&named);
    }
    for agent in agents {
        place(&teams, &mutes, &kept, agent);
    }
}

/// Each conversation as a manager's brief lists it, from `list_agents` and
/// `list_history` results; `unknown` when neither has it.
fn known(keys: &[String], live: &Value, history: &Value) -> Vec<crate::teams::Listed> {
    let known: Vec<&Value> = live["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(history["entries"].as_array().into_iter().flatten())
        .collect();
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
            crate::teams::Listed {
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
    teams: &crate::teams::Teams,
    mutes: &crate::mutes::Mutes,
    kept: &crate::kept::Kept,
    value: &mut Value,
) {
    let key = value["conversation_key"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let process = value["process_key"].as_str().unwrap_or_default().to_owned();
    let muted = crate::mutes::muted(mutes, &key, &process);
    value["manager"] = json!(teams.is_manager(&key));
    value["managed_by"] = json!(teams.manager_of(&key));
    value["muted"] = json!(muted);
    value["kept"] = json!(crate::kept::is_kept(kept, &key, &process));
}

/// The longest display name `create_agent` passes to Claude's `--name`.
const MAX_AGENT_NAME: usize = 80;

/// Launch arguments that give a new Claude session its display name up front.
fn name_arguments(provider: Provider, name: Option<&str>) -> Result<Vec<&str>> {
    let Some(name) = name else {
        return Ok(Vec::new());
    };
    ensure!(
        provider == Provider::Claude,
        "Only Claude sessions take a name at launch"
    );
    ensure!(
        !name.trim().is_empty()
            && name.trim() == name
            && name.chars().count() <= MAX_AGENT_NAME
            && !name.chars().any(char::is_control),
        "name must be 1 to {MAX_AGENT_NAME} characters on one line"
    );
    Ok(vec!["--name", name])
}

/// Where a new agent starts: a tmux Agents window, or a new terminal window.
#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Placement {
    #[default]
    Tmux,
    Terminal,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BindSessionProfile {
    id: String,
    session_profile: crate::session_profiles::Profile,
    expected_launch_token: String,
    expected_server_key: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wait {
    id: String,
    state: Option<State>,
    timeout_seconds: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadFinal {
    reference: muxscope_protocol::FinalReference,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadHistory {
    id: String,
    #[serde(default = "default_history_limit")]
    limit: usize,
    /// Also the agent's responses between steps, not only its final answers.
    #[serde(default)]
    responses: bool,
    /// Also the agent's readable thinking, each block an entry of its own.
    #[serde(default)]
    reasoning: bool,
}

fn default_history_limit() -> usize {
    mcp_messages::MAX_HISTORY_ENTRIES
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProcessReplaced {
    previous: String,
    current: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeletionTransition {
    id: String,
    expected: muxscope_protocol::DeletionState,
    next: muxscope_protocol::DeletionState,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReminderStatus {
    provider: String,
    session_id: String,
    key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReminderKey {
    key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MarkReminders {
    keys: Vec<String>,
    status: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScheduleConfig {
    id: String,
    cron: Option<String>,
    at: Option<String>,
    #[serde(default)]
    on_demand: bool,
    timezone: Option<String>,
    provider: Option<String>,
    session_id: Option<String>,
    #[serde(default)]
    new: bool,
    #[serde(default)]
    reuse: bool,
    reuse_from: Option<String>,
    session_file: Option<String>,
    cwd: PathBuf,
    tmux_session: String,
    prompt: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListHistory {
    limit: Option<usize>,
    /// Only this conversation, from every journal of the history's seven days.
    conversation_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteSelection {
    plan: crate::deletion::Deletion,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteHistory {
    plan: crate::deletion::Deletion,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TriggerSchedule {
    id: String,
    hook: String,
    run: String,
    data: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnableSchedule {
    id: String,
    #[serde(default)]
    acknowledge_uncertain: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScheduleHistory {
    id: Option<String>,
}

impl Control {
    pub(crate) fn new(host: Arc<crate::host::Hosts>) -> Self {
        let namespace = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        Self {
            host,
            monitor: Monitor::default(),
            unplaced: Vec::new(),
            recent: None,
            shared: None,
            adopts: false,
            forgotten: None,
            scope: None,
            agents: HashMap::new(),
            tmux_sessions: HashMap::new(),
            archives: HashMap::new(),
            archive_ids: HashMap::new(),
            transcript_paths: HashMap::new(),
            peeks: HashMap::new(),
            resumed: std::collections::HashSet::new(),
            next: 0,
            namespace,
            supervised: None,
            owner: None,
            peer: None,
            relay: false,
            prompts: crate::prompts::installed(),
            sending_as: None,
            creating_for: None,
            naming: None,
            machine_handles: Default::default(),
            depth: 0,
            local_only: false,
            machine_link: false,
            person: None,
            peer_handles: Default::default(),
            without_peers: false,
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
    pub(crate) fn publishing_scans(mut self, shared: SharedScan) -> Self {
        self.shared = Some(shared);
        self
    }

    /// Runs a read on the newest scan of the last [`RECENT_SCAN`], this
    /// connection's or the worker's, or on one fresh scan. Never for a write.
    pub(crate) fn read<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> T {
        self.one_scan(RECENT_SCAN, read)
    }

    /// Keeps this control to the host's own agents.
    pub(crate) fn local_only(mut self) -> Self {
        self.local_only = true;
        self
    }

    /// The origin a prompt this caller sends a machine's agent has: checked
    /// and decided here, as for the host's own agents.
    pub(crate) fn origin_for_machine(&mut self, claimed: Option<Value>) -> Result<Value> {
        let claimed = match claimed.filter(|claim| !claim.is_null()) {
            Some(claim) => {
                let origin: crate::prompts::Origin = serde_json::from_value(claim)?;
                claimed_origin(&origin)?;
                Some(origin)
            }
            None => None,
        };
        Ok(serde_json::to_value(self.prompt_origin(claimed))?)
    }

    /// This connection is a machine's link from its host, which decided
    /// the origin of each prompt it sends.
    pub(crate) fn machine_link(mut self, link: bool) -> Self {
        self.machine_link = link;
        self
    }

    /// Who the prompts this control sends from now on come from: a person
    /// across a share, as the link's uid names them; `None` again after.
    pub(crate) fn speak_for(&mut self, person: Option<crate::prompts::Origin>) {
        self.person = person;
    }

    pub(crate) fn owner_caller(&self) -> bool {
        self.is_owner()
    }

    pub(crate) fn supervised_caller(&self) -> bool {
        self.supervised.as_ref().is_some_and(|check| check())
    }

    /// Whether an agent makes this call: a socket peer that is not the owner
    /// and that an agent runs.
    pub(crate) fn agent_caller(&mut self) -> bool {
        self.peer.is_some() && !self.is_owner() && self.launcher().is_some()
    }

    pub(crate) fn machine_handles(&self) -> &crate::machines::route::Handles {
        &self.machine_handles
    }

    pub(crate) fn machine_handle(&mut self, target: crate::machines::route::Target) -> String {
        let namespace = self.namespace.clone();
        self.machine_handles.handle(&namespace, target)
    }

    pub(crate) fn peer_handle(&mut self, target: crate::peers::route::Target) -> String {
        let namespace = self.namespace.clone();
        self.peer_handles.handle(&namespace, target)
    }

    pub(crate) fn peer_handles(&self) -> &crate::peers::route::Handles {
        &self.peer_handles
    }

    /// Keeps this control to this person's own agents and machines: a link's
    /// control, which answers other people and never reaches them.
    pub(crate) fn without_peers(mut self) -> Self {
        self.without_peers = true;
        self
    }

    /// The host's panes, from this call's scan.
    pub(crate) fn host_panes(&mut self) -> Result<Vec<Pane>> {
        Ok(self.snapshot()?.1)
    }

    /// The next scan reads the host afresh.
    pub(crate) fn forget_scan(&mut self) {
        self.recent = None;
        self.scope = None;
        self.forgotten = Some(std::time::Instant::now());
    }

    pub(crate) fn server_key(&self) -> Result<String> {
        self.host.server_key()
    }

    /// Opens a pane in `project`'s Agents window running `command`: a
    /// machine's attach pane, which runs no agent of the host's.
    pub(crate) fn place_attach(&self, cwd: &str, project: &str, command: &[&str]) -> Result<()> {
        self.host
            .place(
                cwd,
                crate::host::LaunchDestination::New { name: project },
                command,
            )
            .map(drop)
    }

    pub(crate) fn carry_out_deletion(&self, plan: &crate::deletion::Deletion) -> Result<()> {
        crate::deletion::Deletion::carry_out(plan, &self.host, self.caller())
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

    /// Let the owner's chooser use owner methods: tasks, deletions, and hub
    /// schedule reconciliation, as the owner's own UI.
    pub(crate) fn owner(
        mut self,
        check: impl Fn() -> bool + std::marker::Send + Sync + 'static,
    ) -> Self {
        self.owner = Some(std::sync::Arc::new(check));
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
            crate::relay::end_quiet(&conversation);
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
        prompts: std::sync::Arc<std::sync::Mutex<crate::prompts::Prompts>>,
    ) -> Self {
        self.prompts = Some(prompts);
        self
    }

    /// The agent an accepted prompt went to.
    fn prompt_target(&self, id: &str) -> Option<crate::prompts::Target> {
        let identity = self.agents.get(id)?;
        Some(crate::prompts::Target {
            boot: identity.boot.clone(),
            provider: identity.provider,
            pid: identity.pid,
            start: identity.start.clone(),
            session_id: identity.session_id.clone(),
            conversation_key: conversation_key(
                &identity.boot,
                identity.provider.as_str(),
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
        receipt: &mut Value,
        sent: Option<(crate::prompts::Target, crate::prompts::Origin)>,
        text: &str,
        delivery: crate::prompts::Delivery,
        watch: Option<crate::prompts::Watch>,
    ) {
        let Some((target, origin)) = sent else {
            return;
        };
        let Some(prompts) = &self.prompts else {
            if origin.kind != crate::prompts::OriginKind::Owner {
                crate::prompts::record_elsewhere(&target.conversation_key, text, &origin);
            }
            return;
        };
        let followed = delivery != crate::prompts::Delivery::Waiting || watch.is_some();
        let id = prompts.lock().unwrap().track(
            target,
            followed.then_some(delivery),
            watch,
            origin,
            text,
            chrono::Utc::now().timestamp_millis(),
        );
        if followed {
            receipt["prompt"] = json!(id);
            receipt["delivery"] = json!(delivery);
        }
    }

    /// Who is sending a prompt: Muxscope in its own name, else an agent
    /// asking for itself, else the schedule or dictation the caller says it
    /// is, else the owner.
    fn prompt_origin(&mut self, claimed: Option<crate::prompts::Origin>) -> crate::prompts::Origin {
        use crate::prompts::{Origin, OriginKind};
        if let Some(origin) = &self.person {
            return origin.clone();
        }
        if let Some(origin) = &self.sending_as {
            return origin.clone();
        }
        // An in-process control's caller is the worker itself.
        if self.peer.is_some()
            && !self.is_owner()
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

    /// Supervised plugins and the owner's chooser.
    fn is_owner(&self) -> bool {
        self.supervised.as_ref().is_some_and(|check| check())
            || self.owner.as_ref().is_some_and(|check| check())
    }

    fn require_owner(&self, name: &str) -> Result<()> {
        ensure!(
            self.is_owner(),
            "{name} is only available to the chooser and plugins supervised by this worker"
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

    /// The configured hub, scoped to this control's tmux server.
    fn plugin_hub(&self, name: &str) -> Result<crate::config::Config> {
        if matches!(name, "hub_projection" | "hub_task_mutate") {
            self.require_owner(name)?;
        } else {
            self.require_supervised(name)?;
        }
        let config = crate::personal_hub::load_config()?;
        ensure!(
            crate::personal_hub::configured(&config),
            "Personal hub is disabled"
        );
        crate::personal_hub::ensure_socket(&config, self.host.socket())?;
        Ok(config)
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
        let server = self.host.server_key()?;
        let mut panes = self.host.panes()?;
        self.unplaced = self.monitor.refresh(&mut panes);
        self.host.observe_master_start(&server, &panes);
        if let Some(project) = self.master_project() {
            for pane in panes.iter_mut().filter(|pane| pane.project() == project) {
                for agent in &mut pane.agents {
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
        });
        if let Some(shared) = &self.shared {
            shared.offer(&scan);
        }
        self.recent = Some(scan);
        Ok((server, panes))
    }

    /// The project that holds the Master on this tmux server, if one does.
    fn master_project(&self) -> Option<&'static str> {
        crate::master_start::project(self.host.socket())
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
        let live = panes
            .iter()
            .filter(|pane| pane.project() == project)
            .flat_map(|pane| &pane.agents)
            .any(|agent| crate::names::key(agent.provider, agent.pid, &agent.session_id) == key);
        Ok(live
            || history::refresh(&panes, &self.unplaced, 2000)
                .iter()
                .any(|entry| {
                    entry.project == project && crate::lifecycle::conversation(entry) == key
                })
            || history::recorded(key)
                .iter()
                .any(|entry| entry.project == project))
    }

    /// Each conversation as a manager's brief lists it, from the live agents
    /// and the history; refuses one Muxscope does not know.
    fn listed(&mut self, keys: &[String]) -> Result<Vec<crate::teams::Listed>> {
        let live = self.call("list_agents", json!({}))?;
        let history = self.call("list_history", json!({"limit": 2000}))?;
        let listed = known(keys, &live, &history);
        if let Some(unknown) = listed.iter().find(|listed| listed.state == "unknown") {
            bail!("Unknown agent conversation {}", unknown.key);
        }
        Ok(listed)
    }

    /// Each conversation as a manager's brief lists it; `unknown` when
    /// neither the live agents nor the history has it, or they cannot be read.
    fn known(&mut self, keys: &[String]) -> Vec<crate::teams::Listed> {
        let live = self.call("list_agents", json!({})).unwrap_or_default();
        let history = self
            .call("list_history", json!({"limit": 2000}))
            .unwrap_or_default();
        known(keys, &live, &history)
    }

    /// The manager whose team `key` is in, as a brief names it, and whether
    /// `key` is muted: then its replies reach that manager, not the owner.
    fn above(&mut self, key: &str) -> Option<(crate::teams::Listed, bool)> {
        let manager = crate::teams::current().manager_of(key)?.to_owned();
        let muted = crate::mutes::current().contains(key);
        Some((self.known(&[manager]).pop()?, muted))
    }

    /// Refuses a team call that names too many agents, the same one twice,
    /// or the Master.
    fn check_team_call(&mut self, keys: &[String]) -> Result<()> {
        ensure!(
            keys.len() <= MAX_TEAM_CALL,
            "At most {MAX_TEAM_CALL} agents at once"
        );
        let mut seen = HashSet::new();
        for key in keys {
            ensure!(seen.insert(key), "An agent is named twice");
            ensure!(
                !self.master_conversation(key)?,
                "The Master leads every agent already; it neither manages a team nor joins one"
            );
        }
        Ok(())
    }

    /// Sends a manager `text` as a prompt through the usual guards. `None`
    /// when it took it; else why not. Never retried.
    pub(crate) fn tell_manager(&mut self, manager: &str, text: &str) -> Option<String> {
        self.tell(manager, text, false, "Team change", None)
    }

    /// [`tell_manager`] with a new manager's brief, which names the manager
    /// only from the owner's request, if it came with one.
    fn brief(&mut self, manager: &str, text: &str, request: Option<&str>) -> Option<String> {
        self.tell(manager, text, false, "Manager brief", request)
    }

    /// Who a `create_agent` starts the agent for: the manager the worker's own
    /// reconciler names, else the calling agent.
    fn creator(&mut self) -> Option<String> {
        self.creating_for.clone().or_else(|| self.launcher())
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
        self.sending_as = Some(crate::prompts::Origin::of(
            crate::prompts::OriginKind::Worker,
            Some(name.to_owned()),
        ));
        let sent = self.call(
            "send_message",
            json!({"id": id, "text": text, "require_idle": false}),
        );
        self.sending_as = None;
        sent
    }

    /// [`tell_manager`] with a team update: a turn it starts, the manager
    /// not running, is quiet.
    pub(crate) fn tell_team_update(&mut self, manager: &str, text: &str) -> Option<String> {
        self.tell(manager, text, true, "Team update", None)
    }

    /// What Muxscope sends a manager never names it, but for the owner's
    /// request in its brief.
    fn tell(
        &mut self,
        manager: &str,
        text: &str,
        update: bool,
        name: &str,
        request: Option<&str>,
    ) -> Option<String> {
        let mut quiet = false;
        self.naming = Some(
            request
                .map(str::trim)
                .filter(|request| !request.is_empty())
                .map_or(crate::claude_bridge::Naming::None, |request| {
                    crate::claude_bridge::Naming::From(request.to_owned())
                }),
        );
        self.sending_as = Some(crate::prompts::Origin::of(
            crate::prompts::OriginKind::Worker,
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
                return Ok(Some("The manager is not running".into()));
            };
            let id = agent["id"].as_str().unwrap_or_default().to_owned();
            // Marked before sending, so the turn it starts cannot outrun it.
            if update && agent["state"] != "running" {
                quiet = true;
                crate::relay::begin_quiet(manager, chrono::Utc::now().timestamp_millis());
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
            crate::relay::end_quiet(manager);
        }
        refused
    }

    /// How a prompt to `id` names its session: as Muxscope's own send says,
    /// or, for a manager that started with no request, from this first
    /// prompt anyone else sends it. Never over the owner's name.
    fn naming_for(&self, id: &str, text: &str) -> Option<Named> {
        use crate::claude_bridge::Naming;
        let conversation = self.message_target(id).ok()?.2;
        let waited = self.naming.is_none();
        if waited && !crate::teams::current().is_unnamed(&conversation) {
            return None;
        }
        let naming = match self.naming.clone() {
            _ if crate::names::owner().contains_key(&conversation) => Naming::None,
            Some(naming) => naming,
            None => Naming::From(text.to_owned()),
        };
        Some(Named {
            conversation,
            naming,
            waited,
        })
    }

    /// After a prompt was taken: a waiting manager is named, by its Mod for
    /// Claude, else by Muxscope from the request.
    fn named(&mut self, named: Option<Named>, provider: Provider) {
        let Some(named) = named else {
            return;
        };
        if named.waited {
            let _ = crate::teams::update(|teams| {
                teams.set_unnamed(&named.conversation, false);
                Ok(())
            });
        }
        if provider != Provider::Claude
            && let crate::claude_bridge::Naming::From(text) = &named.naming
        {
            let text = muxscope_protocol::sharing::without_sender(text);
            let _ = crate::names::request(&named.conversation, &crate::names::from_request(text));
        }
    }

    /// Notes final replies of a muted member its manager read, so the
    /// relay does not tell the manager of them again.
    fn read_by_manager(&mut self, member: &str, anchors: impl Iterator<Item = String>) {
        let teams = crate::teams::current();
        let Some(manager) = teams.manager_of(member) else {
            return;
        };
        if self.is_owner() || !crate::mutes::current().contains(member) {
            return;
        }
        if self.launcher().as_deref() == Some(manager) {
            crate::relay::read(manager, member, anchors);
        }
    }

    /// Waits for an agent it just launched to take input. Its listed id and
    /// conversation key once it does, the key following the agent the pane
    /// shows (a team kept by the started key follows it, renamed); else the
    /// last key and why not, after `BRIEF_TIMEOUT`. `who` names it in reasons.
    fn await_input(
        &mut self,
        receipt: &crate::host::LaunchReceipt,
        started: &str,
        who: &str,
    ) -> (String, std::result::Result<String, String>) {
        let location = receipt.location();
        let pane = location
            .target
            .rsplit_once('.')
            .map(|(_, pane)| pane.to_owned())
            .unwrap_or_default();
        let deadline = Instant::now() + BRIEF_TIMEOUT;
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
                        .find(|agent| {
                            agent["pane"] == pane.as_str()
                                && agent["server_key"] == location.server.as_str()
                        })
                        .cloned()
                });
            if let Some(agent) = found {
                let conversation = agent["conversation_key"].as_str().unwrap_or_default();
                if !conversation.is_empty() && conversation != key {
                    let pair = [(key.clone(), conversation.to_owned())];
                    if crate::teams::update(|teams| Ok(teams.rename(&pair))).is_ok() {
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
            thread::sleep(Duration::from_millis(200));
        }
    }

    /// Waits for a manager it just launched to take input, then sends its
    /// brief once. Its conversation key, and whether it took the brief or
    /// why not; the team follows the agent the pane shows.
    fn brief_manager(
        &mut self,
        receipt: &crate::host::LaunchReceipt,
        started: &str,
        project: &str,
        members: &[String],
        task: Option<&str>,
    ) -> (String, std::result::Result<(), String>) {
        let (key, ready) = self.await_input(receipt, started, "manager");
        if let Err(reason) = ready {
            return (key, Err(format!("{reason}; no brief was sent")));
        }
        let above = self.above(&key);
        let brief = self.listed(members).map(|listed| {
            crate::teams::brief(
                project,
                &listed,
                task,
                above.as_ref().map(|(listed, muted)| (listed, *muted)),
            )
        });
        let told = brief
            .map_err(|error| format!("{error:#}"))
            .and_then(|brief| self.brief(&key, &brief, task).map_or(Ok(()), Err));
        if told.is_ok() {
            // With no request, the owner's first prompt names it.
            let unnamed = task.is_none_or(|task| task.trim().is_empty());
            let _ = crate::teams::update(|teams| {
                teams.mark_briefed(&key);
                teams.set_unnamed(&key, unnamed);
                Ok(())
            });
        }
        (key, told)
    }

    /// Waits for an agent it just launched to take input, then sends it the
    /// caller's first prompt once, through `send_message`'s guards, as the
    /// caller would. Its conversation key, and whether it took the prompt or
    /// why not. Never retried.
    fn first_prompt(
        &mut self,
        receipt: &crate::host::LaunchReceipt,
        started: &str,
        prompt: &str,
    ) -> (String, std::result::Result<(), String>) {
        let (key, ready) = self.await_input(receipt, started, "agent");
        let id = match ready {
            Ok(id) => id,
            Err(reason) => {
                return (
                    key,
                    Err(format!("{reason}; the first message was not sent")),
                );
            }
        };
        let sent = self
            .call(
                "send_message",
                json!({"id": id, "text": prompt, "require_idle": false}),
            )
            .map_err(|error| format!("{error:#}"))
            .and_then(|sent| {
                if sent["submitted"] == true {
                    Ok(())
                } else {
                    Err(sent["reason"]
                        .as_str()
                        .unwrap_or("The agent did not take the first message")
                        .to_owned())
                }
            });
        (key, sent)
    }

    /// A manager's team as `muxscope agent team` shows it.
    fn team(&mut self, manager: &str) -> Result<Value> {
        let teams = crate::teams::current();
        // A process key its team moved on from, once the provider named the
        // conversation, still names the same manager.
        let current = (!teams.is_manager(manager))
            .then(|| self.conversation_of_process(manager, |key| teams.is_manager(key)))
            .flatten();
        let manager = current.as_deref().unwrap_or(manager);
        ensure!(teams.is_manager(manager), "That agent manages no team");
        let members = teams.members(manager).to_vec();
        let live = self.call("list_agents", json!({}))?;
        let history = self.call("list_history", json!({"limit": 2000}))?;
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
                        "managed_by": teams.manager_of(key),
                        "muted": crate::mutes::current().contains(key),
                        "kept": crate::kept::current().contains(key)})
                })
        };
        Ok(json!({
            "manager": find(manager),
            "members": members.iter().map(|key| find(key)).collect::<Vec<_>>(),
            "choices": teams.managers[manager].choices,
        }))
    }

    /// Puts `members` under `manager`, making it a manager if it is not one,
    /// and tells it unless it asked itself.
    fn assign(&mut self, manager: &str, members: &[String], caller: Option<&str>) -> Result<Value> {
        ensure!(!members.is_empty(), "Name at least one agent to manage");
        ensure!(
            !members.iter().any(|member| member == manager),
            "An agent cannot manage itself"
        );
        let mut everyone = vec![manager.to_owned()];
        everyone.extend(members.iter().cloned());
        self.check_team_call(&everyone)?;
        let mut listed = self.listed(&everyone)?;
        let change = crate::teams::update(|teams| teams.assign(manager, members))?;
        let lead = listed.remove(0);
        let joined: Vec<crate::teams::Listed> = listed
            .into_iter()
            .filter(|member| change.joined.iter().any(|(key, _)| *key == member.key))
            .collect();
        let mut result = json!({
            "manager": manager,
            "members": joined.iter().map(|member| &member.key).collect::<Vec<_>>(),
            "notified": false,
        });
        // A briefed manager that joined is told who leads it now.
        let keys: Vec<String> = joined.iter().map(|member| member.key.clone()).collect();
        self.tell_members(&mut result, &keys, caller, |muted| {
            crate::teams::joined(&lead, muted)
        });
        if caller == Some(manager) || joined.is_empty() {
            return Ok(result);
        }
        // A manager that never took its brief gets it now, with its whole team.
        let text = if change.briefed {
            crate::teams::notice(&joined, &[])?
        } else {
            let team = crate::teams::current().members(manager).to_vec();
            let project = self.known(&[manager.to_owned()]).remove(0).project;
            let above = self.above(manager);
            crate::teams::brief(
                &project,
                &self.known(&team),
                None,
                above.as_ref().map(|(listed, muted)| (listed, *muted)),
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
                    let _ = crate::teams::update(|teams| {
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
    /// caller, of its own team change: `text` given whether it is muted.
    /// Once each, through `send_message`'s guards; a refusal is reported in
    /// `result`, never retried, and never undoes the change.
    fn tell_members(
        &mut self,
        result: &mut Value,
        keys: &[String],
        caller: Option<&str>,
        text: impl Fn(bool) -> String,
    ) {
        let teams = crate::teams::current();
        let mutes = crate::mutes::current();
        let mut told = Vec::new();
        let mut errors = Vec::new();
        for key in keys {
            let briefed = teams.managers.get(key).is_some_and(|team| team.briefed);
            if !briefed || caller == Some(key.as_str()) {
                continue;
            }
            match self.tell_manager(key, &text(mutes.contains(key))) {
                None => told.push(key.clone()),
                Some(reason) => errors.push(format!("{key}: {reason}")),
            }
        }
        result["members_notified"] = json!(told);
        if !errors.is_empty() {
            result["member_notice_error"] = json!(errors.join("; "));
        }
    }

    /// Takes agents out of their teams and dismisses managers among them,
    /// telling each manager that did not ask itself.
    fn release(&mut self, keys: &[String], caller: Option<&str>) -> Result<Value> {
        ensure!(!keys.is_empty(), "Name at least one agent");
        ensure!(
            keys.len() <= MAX_TEAM_CALL,
            "At most {MAX_TEAM_CALL} agents at once"
        );
        let change = crate::teams::update(|teams| Ok(teams.release(keys)))?;
        let mut result = json!({
            "released": change.left.iter().map(|(key, _)| key).collect::<Vec<_>>(),
            "dismissed": change.dismissed,
            "notified": false,
        });
        // A briefed manager that left a team is told it reports to the owner again.
        let teams = crate::teams::current();
        let mut formers: HashMap<String, crate::teams::Listed> = HashMap::new();
        for (key, former) in &change.left {
            if !teams.managers.get(key).is_some_and(|team| team.briefed) {
                continue;
            }
            if !formers.contains_key(former) {
                let listed = self.known(std::slice::from_ref(former)).remove(0);
                formers.insert(former.clone(), listed);
            }
            let former = formers[former].clone();
            let mut told = json!({});
            self.tell_members(&mut told, std::slice::from_ref(key), caller, |muted| {
                crate::teams::left(&former, muted)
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
        let mut managers: Vec<&str> = change
            .left
            .iter()
            .map(|(_, manager)| manager.as_str())
            .filter(|manager| !change.dismissed.iter().any(|gone| gone == manager))
            .filter(|manager| caller != Some(*manager))
            .collect();
        managers.dedup();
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
            match self.tell_manager(manager, &crate::teams::notice(&[], &left)?) {
                None => told = true,
                Some(reason) => errors.push(reason),
            }
        }
        result["notified"] = json!(told && errors.is_empty());
        if !errors.is_empty() {
            result["notice_error"] = json!(errors.join("; "));
        }
        Ok(result)
    }

    /// Mutes or unmutes agents named by conversation or process key. The
    /// owner's chooser and plugins, and callers no agent runs, may name any
    /// agent; an agent only members of its own team. Refuses, changing
    /// nothing, a key no live agent or recorded conversation has.
    fn mute(&mut self, keys: &[String], muted: bool) -> Result<Value> {
        ensure!(!keys.is_empty(), "Name at least one agent");
        ensure!(
            keys.len() <= MAX_TEAM_CALL,
            "At most {MAX_TEAM_CALL} agents at once"
        );
        let live = self.call("list_agents", json!({}))?;
        let history = self.call("list_history", json!({"limit": 2000}))?;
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
        if !self.is_owner()
            && let Some(caller) = self.launcher()
        {
            let teams = crate::teams::current();
            for key in &conversations {
                ensure!(
                    teams.manager_of(key) == Some(caller.as_str()),
                    "An agent may mute or unmute only members of its own team"
                );
            }
        }
        crate::mutes::update(|mutes| crate::mutes::set(mutes, &conversations, muted))?;
        Ok(json!({"agents": conversations, "muted": muted}))
    }

    /// A manager deletes a member of its own team it no longer needs: stops
    /// it, if live, with one SIGTERM once confirmed idle, then deletes the
    /// exited conversation, its chats and topics, as the owner's deletion
    /// does. Its conversation files stay. Refuses, changing nothing, any
    /// other agent, a kept one, or a live one not idle.
    fn delete_member(&mut self, key: &str) -> Result<Value> {
        let rejected = |reason: &str| json!({"agent": key, "deleted": false, "rejected": true, "reason": reason});
        let Some(caller) = self.launcher() else {
            return Ok(rejected(
                "Only an agent's manager deletes it this way; the owner deletes from a chooser or app",
            ));
        };
        let live = self.call("list_agents", json!({}))?;
        let history = self.call("list_history", json!({"limit": 2000}))?;
        let conversation = conversation_of(key, &live["agents"])
            .or_else(|| conversation_of(key, &history["entries"]))
            .transpose()?
            .with_context(|| format!("Unknown agent {key}"))?;
        let teams = crate::teams::current();
        if teams.manager_of(&conversation) != Some(caller.as_str()) {
            return Ok(rejected("A manager deletes only members of its own team"));
        }
        if !teams.members(&conversation).is_empty() {
            return Ok(rejected(
                "It manages a team that still has members; it deletes or releases them first",
            ));
        }
        if crate::project_file::declared(&conversation).is_some() {
            return Ok(rejected(
                "Its project's muxscope.toml declares it; only the owner deletes it",
            ));
        }
        let kept = crate::kept::checked().map_err(anyhow::Error::msg)?;
        let mut processes = live["agents"]
            .as_array()
            .into_iter()
            .chain(history["entries"].as_array())
            .flatten()
            .filter(|entry| entry["conversation_key"] == conversation.as_str())
            .filter_map(|entry| entry["process_key"].as_str());
        if crate::kept::is_kept(&kept, &conversation, "")
            || processes.any(|process| kept.contains(process))
        {
            return Ok(rejected("The owner keeps this conversation"));
        }
        let running: Vec<&Value> = live["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|agent| agent["conversation_key"] == conversation.as_str())
            .collect();
        for agent in running {
            if !matches!(agent["state"].as_str(), Some("idle" | "input"))
                || agent["question_pending"] == true
            {
                return Ok(rejected(
                    "It is working, asking, or waiting on an approval; wait for it, or interrupt it first",
                ));
            }
            let id = agent["id"].as_str().context("Invalid agent listing")?;
            let closed = self.close_agent(id, true)?;
            if closed["terminated"] != true {
                return Ok(rejected(
                    "It changed while being stopped and was left running; inspect it before trying again",
                ));
            }
        }
        // Its exit reaches the history with the next scan.
        let deadline = Instant::now() + Duration::from_secs(5);
        let entry = loop {
            let (entries, _, _) = self.auto_delete_view()?;
            let live = entries.iter().any(|entry| {
                !entry.exited && crate::lifecycle::conversation(entry) == conversation
            });
            let exited = entries.into_iter().find(|entry| {
                entry.exited && crate::lifecycle::conversation(entry) == conversation
            });
            match exited {
                Some(entry) if !live => break entry,
                _ if Instant::now() >= deadline => {
                    bail!(
                        "It stopped, but its conversation was not seen exited in time; it was not deleted. Inspect it before trying again"
                    )
                }
                _ => std::thread::sleep(Duration::from_millis(250)),
            }
        };
        let plan = crate::deletion::Deletion::exited(&self.host.server_key()?, entry)?;
        let topics = plan.entries[0].1.len();
        crate::deletion::Deletion::carry_out(&plan, &self.host, self.caller())?;
        Ok(json!({"agent": conversation, "deleted": true, "topics": topics}))
    }

    /// Keeps or stops keeping conversations named by conversation or process
    /// key, so auto-delete never deletes them. The owner's alone: the chooser,
    /// supervised plugins, and callers no agent runs. Refuses, changing
    /// nothing, a key to keep that no live agent or recorded conversation
    /// has; one to stop keeping may be any kept key.
    fn keep(&mut self, keys: &[String], kept: bool) -> Result<Value> {
        ensure!(!keys.is_empty(), "Name at least one agent");
        ensure!(
            keys.len() <= MAX_TEAM_CALL,
            "At most {MAX_TEAM_CALL} agents at once"
        );
        ensure!(
            self.is_owner() || self.launcher().is_none(),
            "Only the owner keeps conversations; an agent may not"
        );
        let live = self.call("list_agents", json!({}))?;
        let history = self.call("list_history", json!({"limit": 2000}))?;
        let stored = crate::kept::current();
        let mut conversations: Vec<String> = Vec::new();
        for key in keys {
            let conversation = match conversation_of(key, &live["agents"])
                .or_else(|| conversation_of(key, &history["entries"]))
                .transpose()?
            {
                Some(conversation) => conversation,
                None if !kept && stored.contains(key) => key.clone(),
                None => bail!("Unknown agent {key}"),
            };
            if !conversations.contains(&conversation) {
                conversations.push(conversation);
            }
        }
        crate::kept::update(|store| {
            crate::kept::set(store, &conversations, kept)?;
            if !kept {
                // A process key kept before its provider named the
                // conversation is the same conversation.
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
                crate::kept::set(store, &processes, false)?;
            }
            Ok(())
        })?;
        Ok(json!({"agents": conversations, "kept": kept}))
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

    pub(crate) fn hosts(&self) -> &crate::host::Hosts {
        &self.host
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
            boot: muxscope_ui_common::process::boot_id().to_owned(),
            server: pane.map(|pane| pane.server.clone()).unwrap_or_default(),
            pane: pane.map(|pane| pane.id.clone()).unwrap_or_default(),
            pane_pid: pane.map_or(0, |pane| pane.pid),
            pane_start: pane
                .map(|pane| codex::process_start(pane.pid))
                .unwrap_or_default(),
            pid: agent.pid,
            start: codex::process_start(agent.pid),
            provider: agent.provider,
            session_id: agent.session_id.clone(),
            executable: muxscope_protocol::process::executable(agent.pid).unwrap_or_default(),
        }
    }

    fn handle(&mut self, identity: Identity) -> String {
        if let Some((id, _)) = self
            .agents
            .iter()
            .find(|(_, existing)| **existing == identity)
        {
            return id.clone();
        }
        self.next += 1;
        let id = format!("agent-{}-{}", self.namespace, self.next);
        self.agents.insert(id.clone(), identity);
        id
    }

    fn describe(id: &str, pane: Option<&Pane>, agent: &Agent, identity: &Identity) -> Value {
        let process_key = process_key(
            &identity.boot,
            identity.provider.as_str(),
            identity.pid,
            &identity.start,
        );
        let conversation_key = conversation_key(
            &identity.boot,
            identity.provider.as_str(),
            identity.pid,
            &identity.start,
            &identity.session_id,
        );
        let launch_token = crate::session_profiles::process_marker(agent.pid, &identity.start);
        let mut described = json!({"id":id,"provider":agent.provider,"title":agent.title,
            "state":agent.state,"pid":agent.pid,"session_id":agent.session_id,
            "conversation_key":conversation_key,"process_key":process_key,
            "project":codex::project(&agent.cwd),"cwd":agent.cwd,"pane":"","window":"",
            "updated_ms":agent.updated_ms,"detail":agent.detail,"tmux_session_id":"",
            "tmux_session_name":"","managed":false,"launch_token":launch_token,
            "server_key":identity.server,"source":agent.source,
            "question_pending":agent.question_pending,"pane_index":0,"window_index":0,
            "window_name":"","starting":codex::starting(agent.updated_ms, &identity.start),
            "reload_pending":crate::shared_reload::pending(&process_key)});
        if let Some(pane) = pane {
            for (key, value) in [
                ("project", json!(pane.project())),
                ("cwd", json!(pane.cwd)),
                ("pane", json!(pane.id)),
                ("window", json!(pane.window)),
                ("tmux_session_id", json!(pane.session)),
                ("tmux_session_name", json!(pane.session_name)),
                ("managed", json!(pane.managed_project.is_some())),
                ("pane_index", json!(pane.index)),
                ("window_index", json!(pane.window_index)),
                ("window_name", json!(pane.window_name)),
            ] {
                described[key] = value;
            }
        }
        described
    }

    fn message_target(&self, id: &str) -> Result<(String, String, String, Option<PathBuf>)> {
        if let Some(identity) = self.agents.get(id) {
            let conversation = conversation_key(
                &identity.boot,
                identity.provider.as_str(),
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
                        identity.provider.as_str(),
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
        if live.any(|agent| crate::names::key(agent.provider, agent.pid, &agent.session_id) == key)
        {
            return Ok(true);
        }
        Ok(history::refresh(&panes, &self.unplaced, 2000)
            .iter()
            .any(|entry| crate::lifecycle::conversation(entry) == key)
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
                    muxscope_ui_common::process::boot_id(),
                    agent.provider.as_str(),
                    agent.pid,
                    &codex::process_start(agent.pid),
                    &agent.session_id,
                )
            },
            || history::refresh(&panes, unplaced, 2000),
        )
        .context("Unknown conversation")
    }

    /// The slash commands a message can run in the live agent or recorded
    /// conversation a conversation key names, a live agent first. A live
    /// Claude or OMP agent is asked through its bridge; a recorded
    /// conversation resumes into a terminal.
    fn commands(
        &mut self,
        key: &str,
        recorded: Option<history::Entry>,
    ) -> Result<crate::providers::commands::Commands> {
        use crate::providers::commands;
        let (_, panes) = self.snapshot()?;
        let placed = panes
            .iter()
            .filter(|pane| !pane.dead)
            .flat_map(|pane| pane.agents.iter().map(move |agent| (agent, Some(pane))));
        let live = placed
            .chain(self.unplaced.iter().map(|found| (&found.agent, None)))
            .find(|(agent, _)| {
                crate::names::key(agent.provider, agent.pid, &agent.session_id) == key
            });
        if let Some((agent, pane)) = live {
            let start = codex::process_start(agent.pid);
            // A bridge that cannot answer leaves the vendored list.
            let reported = crate::interactive::read_commands(agent, &start)
                .ok()
                .flatten();
            let cwd = if agent.cwd.is_empty() {
                pane.map_or("", |pane| pane.cwd.as_str())
            } else {
                &agent.cwd
            };
            return Ok(commands::list(commands::Agent {
                provider: agent.provider,
                reported,
                terminal: pane.is_some(),
                cwd,
            }));
        }
        let entry = match recorded {
            Some(entry) => entry,
            None => history::refresh(&panes, &self.unplaced, 2000)
                .into_iter()
                .find(|entry| crate::lifecycle::conversation(entry) == key)
                .context("Unknown conversation")?,
        };
        let provider = Provider::parse(&entry.provider).context("Unknown provider")?;
        Ok(commands::list(commands::Agent {
            provider,
            reported: None,
            terminal: true,
            cwd: &entry.cwd,
        }))
    }

    /// The agent and the pane that shows it, if any.
    /// A live Claude session's own cost, and its account's limits from every
    /// reading there is: Claude Code's cache on disk, which it refreshes only now
    /// and then, and each of the account's live sessions' Mod, which reads them
    /// from every response. Best effort.
    fn live_usage(&mut self, id: &str, info: &mut crate::providers::info::Info) {
        let Ok((_, agent)) = self.resolve(id) else {
            return;
        };
        let Some(start) = self.agents.get(id).map(|identity| identity.start.clone()) else {
            return;
        };
        let Ok(Some((own, config))) = crate::interactive::read_usage(&agent, &start) else {
            return;
        };
        if let (Some(session), Some(cost)) = (info.session.as_mut(), own.cost_usd) {
            session.cost_usd = Some(cost);
        }
        let mut readings = vec![own];
        // A conversation with no response yet has no transcript to find the
        // account's cache by; the helper names its configuration.
        if let Some((plan, cached)) = config
            .as_deref()
            .and_then(crate::providers::claude::cached_account)
        {
            info.plan = info.plan.take().or(plan);
            crate::providers::claude::merge_limits(&mut info.limits, cached);
        }
        if let Some(config) = config {
            readings.extend(self.account_readings(&config, Some(agent.pid)));
        }
        for reading in &readings {
            crate::providers::claude::merge_limits(
                &mut info.limits,
                crate::providers::claude::live_limits(reading),
            );
        }
    }

    /// What every live Claude session of the account `config` names, but
    /// `except`, read of its limits as of its last response.
    fn account_readings(
        &mut self,
        config: &Path,
        except: Option<u32>,
    ) -> Vec<crate::claude_bridge::Usage> {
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
            .filter(|(_, other)| other.provider == Provider::Claude && Some(other.pid) != except);
        for (pane, other) in others {
            let start = Self::identity(pane, other).start;
            if let Ok(Some((usage, Some(theirs)))) = crate::interactive::read_usage(other, &start)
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

    fn resolve(&mut self, id: &str) -> Result<(Option<Pane>, Agent)> {
        self.resolve_scan(id).map(|(pane, agent, _)| (pane, agent))
    }

    /// Runs a read that composes several listings (the overview, the canvas)
    /// on one scan of /proc and the hosts instead of one per listing: the
    /// newest no older than `age`, or a fresh one. Never for a write: its
    /// guards scan freshly.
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
        if let Some(scan) = self.recent_scan(RECENT_READ)
            && let Some((pane, agent)) = Self::find(&expected, &scan.panes, &scan.unplaced)?
        {
            return Ok((pane, agent));
        }
        self.resolve(id)
    }

    /// The newest scan no older than `age` a read may reuse: this
    /// connection's, or the worker's when newer. Within a read's scope it
    /// stays the scope's, so every listing it composes is of one moment.
    fn recent_scan(&mut self, age: std::time::Duration) -> Option<Arc<Scan>> {
        if self.adopts
            && self.scope.is_none()
            && let Some(scan) = self.shared.as_ref().and_then(SharedScan::latest)
            && self.recent.as_ref().is_none_or(|own| own.at < scan.at)
            && self.forgotten.is_none_or(|at| at < scan.at)
        {
            self.recent = Some(scan);
        }
        self.recent.clone().filter(|scan| scan.at.elapsed() < age)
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
            && codex::process_start(identity.pid) == identity.start
            && (identity.pane.is_empty()
                || (!identity.pane_start.is_empty()
                    && codex::process_start(identity.pane_pid) == identity.pane_start))
            && muxscope_protocol::process::executable(identity.pid).unwrap_or_default()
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
    /// [`RECENT_READ`] and the process table it read when `recent`: only for
    /// a status that every action then checks again freshly.
    fn controllable_from(
        &mut self,
        id: &str,
        recent: bool,
    ) -> Result<(Option<Pane>, Agent, Vec<Pane>)> {
        let scan = if recent {
            self.recent_scan(RECENT_READ)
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
                (pane, agent, panes, std::sync::Arc::new(codex::processes()))
            }
        };
        ensure!(
            pane.as_ref().is_none_or(|pane| pane.agents.len() == 1),
            InputBlockReason::AmbiguousPane
        );
        ensure!(
            processes
                .get(&agent.pid)
                .is_some_and(|(_, name)| !crate::host::is_shell(name)),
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
            muxscope_protocol::process::foreground(agent.pid)
                .context("The agent's process is gone")?,
            InputBlockReason::NotForeground
        );
        Ok((pane, agent, panes))
    }

    fn writable(&mut self, id: &str, allow_running: bool) -> Result<(Option<Pane>, Agent)> {
        let (pane, agent) = self.controllable(id)?;
        ensure!(
            matches!(agent.state, State::Idle | State::Input)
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
        let inspection = crate::interactive::inspect(&agent, start)
            .map_err(|_| InputBlockReason::NativeInspection)?;
        if inspection
            .as_ref()
            .is_some_and(|inspection| inspection.question.is_some())
        {
            return Err(InputBlockReason::QuestionPending);
        }
        if agent.provider == Provider::Claude
            && !inspection
                .as_ref()
                .is_some_and(|inspection| inspection.can_submit == Some(true))
        {
            return Err(InputBlockReason::NativeInspection);
        }
        // Pin the terminal, then repeat identity, foreground and state guards.
        // Native bridges queue text themselves; other agents need a terminal.
        let native = agent.provider == Provider::Claude
            || (!command
                && inspection
                    .as_ref()
                    .is_some_and(|inspection| inspection.text_supported));
        let target = match &pane {
            _ if native => None,
            Some(pane) => Some(
                self.host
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
        let inspection = crate::interactive::inspect(&agent, start)?;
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

    fn close_agent(&mut self, id: &str, guard_state: bool) -> Result<Value> {
        let rejected = || json!({"id":id,"terminated":false,"rejected":true});
        let (_, agent) = match self.shutdown_target(id, guard_state) {
            Ok(target) => target,
            Err(_) => return Ok(rejected()),
        };
        let identity = self.agents.get(id).context("Agent identity unavailable")?;
        if identity.executable.as_os_str().is_empty() {
            return Ok(rejected());
        }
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
        if crate::project_file::is_declared(&keys.0, &keys.1) {
            // A schedule or a shell is no owner either.
            if !self.is_owner() {
                return Ok(json!({"id":id,"terminated":false,"rejected":true,
                    "reason":"declared: its project's muxscope.toml keeps it running; only the owner stops it"}));
            }
            let paused = crate::project_file::pause(&[&keys.0, &keys.1])?;
            // Not stopped after all: not paused either.
            if let Err(error) = process.terminate() {
                let _ = crate::project_file::unpause(&paused, &[keys.0.clone(), keys.1.clone()]);
                return Err(error);
            }
        } else {
            process.terminate()?;
        }
        process.wait_for_exit(Duration::from_secs(5))?;
        Ok(json!({"id":id,"terminated":true}))
    }

    /// Whether the agent may be stopped for inactivity, and its activity key.
    /// `recent` reuses the newest recent scan, for the status only:
    /// a stop checks again freshly, twice.
    fn idle_target(&mut self, id: &str, recent: bool) -> Result<(history::Entry, String)> {
        let (pane, agent, panes) = self.controllable_from(id, recent)?;
        let pane = pane.context(InputBlockReason::NoTerminal)?;
        ensure!(pane.managed_project.is_some(), "unmanaged agent");
        ensure!(
            crate::master_start::project(self.host.socket())? != Some(pane.project()),
            "protected master"
        );
        ensure!(
            matches!(
                agent.provider,
                Provider::Omp | Provider::Codex | Provider::Claude
            ),
            "unsupported provider"
        );
        ensure!(
            matches!(agent.state, State::Idle | State::Input),
            "agent is not safely idle"
        );
        ensure!(!agent.question_pending, "native question pending");
        let identity = self
            .agents
            .get(id)
            .context("missing process identity")?
            .clone();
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
        let inspection = crate::interactive::inspect(&agent, &identity.start)?;
        ensure!(
            !inspection
                .as_ref()
                .is_some_and(|inspection| inspection.question.is_some()),
            "native question pending"
        );
        ensure!(
            agent.provider != Provider::Claude
                || inspection
                    .as_ref()
                    .is_some_and(|inspection| inspection.can_submit == Some(true)),
            "Claude native bridge is not ready"
        );
        let mut entry = history::live_entries(std::slice::from_ref(&pane), &[])
            .into_iter()
            .find(|entry| entry.pid == agent.pid)
            .context("missing exact history identity")?;
        let hint = history::session_file(
            &identity.boot,
            identity.provider.as_str(),
            identity.pid,
            &identity.start,
            &identity.session_id,
        );
        let file = crate::providers::resolve_session_file(
            agent.provider,
            &agent.session_id,
            hint.as_deref(),
        )?
        .context("missing durable transcript")?;
        entry.session_file = file.to_str().context("non-UTF8 transcript")?.into();
        self.host
            .validate_idle_restore(&entry, identity.pane_pid, &identity.pane_start, false)?;
        let key = self.idle_activity_key(&identity, &pane, &file)?;
        Ok((entry, key))
    }

    fn idle_activity_key(&self, identity: &Identity, pane: &Pane, path: &Path) -> Result<String> {
        let revision = self.host.input_revision(&identity.server, &identity.pane)?;
        // Visibility is window/pane-local: an attached project shell must not
        // hold its hidden background agents, and a forgotten terminal showing
        // an agent must not hold it forever.
        let viewers = self.host.pane_viewers(pane)?;
        Ok(serialized_key(
            "idle-input",
            &[&idle_activity_key(identity, path)?, &revision, &viewers],
        ))
    }

    fn idle_agent_status(&mut self, id: &str) -> Value {
        match self.idle_target(id, true) {
            Ok((_, key)) => {
                json!({"id":id,"eligible":true,"reason":"safely idle","activity_key":key})
            }
            Err(error) => {
                json!({"id":id,"eligible":false,"reason":error.to_string(),"activity_key":""})
            }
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
        let provider = identity.provider.as_str();
        Ok((
            muxscope_protocol::conversation_key(
                &identity.boot,
                provider,
                identity.pid,
                &identity.start,
                &identity.session_id,
            ),
            process_key(&identity.boot, provider, identity.pid, &identity.start),
        ))
    }

    fn close_idle_agent(&mut self, args: CloseIdle) -> Result<Value> {
        let id = &args.id;
        let rejected = || json!({"id":id,"terminated":false,"rejected":true});
        // Its project file keeps it running: stopping it idle would only restart it.
        if let Ok((conversation, process)) = self.identity_keys(id)
            && crate::project_file::is_declared(&conversation, &process)
        {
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
            .host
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
        match crate::interactive::inspect(&inspected, start) {
            Ok(Some(inspection))
                if inspection.question.is_some()
                    || (inspected.provider == Provider::Claude
                        && inspection.can_submit != Some(true)) =>
            {
                return Ok(rejected());
            }
            Ok(None) if inspected.provider == Provider::Claude => return Ok(rejected()),
            Err(_) => return Ok(rejected()),
            _ => {}
        }
        // Refresh after native IPC and transcript/profile I/O, then check the
        // revision one final time immediately before the exact pidfd signal.
        let Ok((Some(pane), agent)) = self.controllable(id) else {
            return Ok(rejected());
        };
        if pane.managed_project.is_none()
            || !matches!(agent.state, State::Idle | State::Input)
            || agent.question_pending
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
        process.terminate()?;
        process.wait_for_exit(Duration::from_secs(5))?;
        Ok(json!({"id":id,"terminated":true,"rejected":false}))
    }

    pub(crate) fn send_image(
        &mut self,
        id: &str,
        images: &[crate::media::Image],
        text: &str,
    ) -> Result<Value> {
        let (_, agent) = match self.writable(id, true) {
            Ok(target) => target,
            Err(_) => return Ok(json!({"id":id,"submitted":false,"rejected":true})),
        };
        if agent.question_pending || text.len() > 64 * 1024 {
            return Ok(json!({"id":id,"submitted":false,"rejected":true}));
        }
        // In a machine, a provider with no native images gets them as files
        // here, as messaging gives a local agent: the host has no path in it.
        if crate::machines::inside::inside() && !agent.provider.has_native_images() {
            let prompt = crate::machines::inside::photo_prompt(images, text)?;
            return self.call("send_message", json!({"id": id, "text": prompt}));
        }
        let start = &self
            .agents
            .get(id)
            .context("Agent identity unavailable")?
            .start;
        match crate::interactive::send_image(&agent, start, images, text) {
            Ok(()) => {
                self.prompted(id);
                Ok(json!({"id":id,"submitted":true,"completed":false}))
            }
            Err(error) if crate::interactive::rejected(&error) => {
                Ok(json!({"id":id,"submitted":false,"rejected":true}))
            }
            Err(error) => Err(error),
        }
    }

    fn discover_sessions(&mut self) -> Result<Vec<TmuxSession>> {
        let (current, found) = self.host.sessions()?;
        if found.is_empty() {
            return Ok(Vec::new());
        }
        let (server, panes) = self.snapshot()?;
        ensure!(
            current == server,
            "Tmux server changed during session discovery"
        );
        // Match a newly opened chooser's history, grouping each project at its
        // highest-ranked agent. Terminal activity alone misses messaging use.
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
        sessions.sort_unstable_by(|a, b| {
            ranks
                .get(&a.tmux_session_name)
                .unwrap_or(&usize::MAX)
                .cmp(ranks.get(&b.tmux_session_name).unwrap_or(&usize::MAX))
                .then_with(|| b.activity.cmp(&a.activity))
                .then_with(|| a.tmux_session_name.cmp(&b.tmux_session_name))
                .then_with(|| a.tmux_session_id.cmp(&b.tmux_session_id))
        });
        Ok(sessions)
    }

    /// Scheduling must distinguish an empty discovery result from unavailable
    /// process discovery before deciding that it is safe to start another agent.
    pub(crate) fn schedule_agents(&mut self) -> Result<Value> {
        let panes = self.host.panes()?;
        let mut listed = self.call("list_agents", json!({}))?;
        let processes = codex::processes();
        ensure!(
            processes.contains_key(&std::process::id()),
            "Scheduling process discovery is unavailable"
        );
        let agents = listed["agents"]
            .as_array()
            .context("Invalid agent discovery result")?;
        for pane in panes.iter().filter(|pane| !pane.dead) {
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
                let command = match muxscope_protocol::process::command_line(pid) {
                    Some(command) => command,
                    None if !muxscope_protocol::process::alive(pid) => continue,
                    None => bail!("A pane process is unreadable during scheduling discovery"),
                };
                if let Some(provider) = crate::providers::detect::process_provider(name, &command) {
                    ensure!(
                        agents.iter().any(|agent| {
                            agent["pid"].as_u64() == Some(u64::from(pid))
                                && agent["provider"].as_str() == Some(provider.as_str())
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
        for agent in listed["agents"]
            .as_array_mut()
            .context("Invalid agent discovery result")?
        {
            let id = agent["id"].as_str().context("Agent lacks handle")?;
            let (_, _, _, hint) = self.message_target(id)?;
            agent["session_file"] = json!(hint);
        }
        Ok(listed)
    }
    /// Gives each live overview agent with an exact transcript its newest
    /// messages as `peek`, oldest first, each one plain paragraph. A transcript
    /// that cannot be read leaves the agent without one.
    fn peek<'a>(&mut self, lists: impl IntoIterator<Item = &'a mut Value>) {
        let mut peeks = HashMap::new();
        for list in lists {
            let Some(agents) = list.as_array_mut() else {
                continue;
            };
            for agent in agents {
                let Some(id) = agent["id"].as_str().map(str::to_owned) else {
                    continue;
                };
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
                        mcp_messages::peek(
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
                agent["peek"] = peek
                    .messages
                    .iter()
                    .map(|message| {
                        json!({"owner":message.owner,"response":message.response,
                            "text":crate::notifications::excerpt(&message.text),
                            "ts_ms":message.ts_ms})
                    })
                    .collect();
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
        crate::alerts::caller(
            caller,
            &codex::processes(),
            listing["agents"].as_array()?,
            codex::process_start,
        )
    }

    /// The canvas's windows: every live agent as `overview` describes it,
    /// with its `key` and the `parent` that launched it; the ended agents
    /// that started them, all the way up, and the newest ended ones when
    /// `ended`; the notes for the schedules that started any; the layout's
    /// view of each; and the Master's project.
    fn canvas_windows(&mut self, ended: bool) -> Result<CanvasParts> {
        self.one_scan(BOARD_SCAN, |this| this.canvas_windows_in(ended))
    }

    fn canvas_windows_in(&mut self, ended: bool) -> Result<CanvasParts> {
        // Agents in project machines are on the board, as they are in the
        // overview: a nested call skips the machines' route, so ask it here.
        let machines = if self.local_only {
            None
        } else {
            crate::machines::route::route(self, "list_agents", &json!({}))?
        };
        let mut listing = match machines {
            Some(listing) => listing,
            None => self.call("list_agents", json!({}))?,
        };
        // Agents other people share with the owner are on the board too.
        if !self.local_only && !self.without_peers {
            let shared = crate::peers::route::shared_entries(self, false);
            if let Some(entries) = listing["agents"].as_array_mut() {
                entries.extend(shared);
            }
        }
        let master = crate::personal_hub::load_config()
            .map(|config| config.master.project)
            .unwrap_or_default();
        let entries = listing["agents"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        // The table the listing's scan read.
        let processes = match &self.recent {
            Some(scan) if self.scope.is_some_and(|since| scan.at >= since) => {
                scan.processes.clone()
            }
            _ => std::sync::Arc::new(codex::processes()),
        };
        // A conversation names its window once its provider reports it.
        let mut keys: HashMap<String, String> = HashMap::new();
        let mut windows: Vec<(Value, crate::launch::Origin)> = Vec::new();
        for entry in entries {
            let mut window = crate::overview::agent(entry);
            // A person's shared project is a frame of its own.
            if let Some(person) = entry["shared"]["person"].as_str() {
                window["shared"] = entry["shared"].clone();
                window["project"] = json!(crate::canvas::shared_project(
                    person,
                    &text(&entry["project"])
                ));
            }
            let process_key = text(&entry["process_key"]);
            let key = if text(&entry["session_id"]).is_empty() {
                process_key.clone()
            } else {
                text(&entry["conversation_key"])
            };
            let origin = muxscope_protocol::process_identity(&process_key)
                .map(|(_, _, pid, start)| {
                    let origin = crate::launch::origin(&text(&entry["server_key"]), pid, start);
                    if origin.is_known() {
                        return origin;
                    }
                    // Or else the agent its process runs under.
                    let agent = processes.get(&pid).and_then(|(parent, _)| {
                        crate::alerts::caller(*parent, &processes, entries, codex::process_start)
                    });
                    crate::launch::Origin {
                        agent,
                        schedule: None,
                    }
                })
                .unwrap_or_default();
            keys.insert(text(&entry["conversation_key"]), key.clone());
            window["key"] = json!(key);
            windows.push((window, origin));
        }
        // The ended agents that started those on the board, then the newest
        // ended ones when asked for.
        let (_, panes) = self.snapshot()?;
        let refreshed = history::refresh(&panes, &self.unplaced, CANVAS_HISTORY);
        let judge = crate::auto_delete::Judge::now(
            self.master_project(),
            refreshed
                .iter()
                .filter(|entry| !entry.exited)
                .map(crate::lifecycle::conversation)
                .collect(),
        )
        .ok()
        .flatten();
        let mut history: Vec<history::Entry> =
            refreshed.into_iter().filter(|entry| entry.exited).collect();
        history.sort_by_key(|entry| std::cmp::Reverse(entry.updated_ms));
        let conversation = |entry: &history::Entry| {
            conversation_key(
                &entry.boot,
                &entry.provider,
                entry.pid,
                &entry.process_start,
                &entry.session_id,
            )
        };
        let ended_by: HashMap<String, &history::Entry> = history
            .iter()
            .map(|entry| (conversation(entry), entry))
            .collect();
        let mut wanted: Vec<String> = Vec::new();
        if ended {
            wanted.extend(history.iter().take(CANVAS_ENDED).map(conversation).rev());
        }
        wanted.extend(
            windows
                .iter()
                .filter_map(|(_, origin)| origin.agent.clone()),
        );
        while let Some(wanted_key) = wanted.pop() {
            if keys.contains_key(&wanted_key) || windows.len() >= CANVAS_WINDOWS {
                continue;
            }
            let Some(entry) = ended_by.get(&wanted_key) else {
                continue;
            };
            let key = if entry.session_id.is_empty() {
                process_key(
                    &entry.boot,
                    &entry.provider,
                    entry.pid,
                    &entry.process_start,
                )
            } else {
                wanted_key.clone()
            };
            let origin = crate::launch::origin(&entry.server, entry.pid, &entry.process_start);
            wanted.extend(origin.agent.clone());
            keys.insert(wanted_key.clone(), key.clone());
            let process = process_key(
                &entry.boot,
                &entry.provider,
                entry.pid,
                &entry.process_start,
            );
            let mut window = json!({"key": key, "title": entry.shown_title(),
                "provider": entry.provider, "project": entry.project, "state": "exited",
                "detail": "", "updated_ms": entry.updated_ms, "pane": "",
                "conversation_key": wanted_key, "exited": true,
                "muted": crate::mutes::current().contains(&wanted_key),
                "kept": crate::kept::is_kept(&crate::kept::current(), &wanted_key, &process)});
            if let Some(Ok(at)) = judge.as_ref().map(|judge| {
                judge.verdict(&crate::auto_delete::Candidate::of(
                    entry,
                    &wanted_key,
                    &process,
                ))
            }) {
                window["deletes_ms"] = json!(at);
            }
            windows.push((window, origin));
        }
        // A note for each schedule that started windows, in each of their projects.
        let schedules: HashMap<String, String> = crate::scheduling::snapshot()
            .map(|snapshot| {
                snapshot
                    .records
                    .into_iter()
                    .map(|record| (record.schedule.id, record.schedule.prompt))
                    .collect()
            })
            .unwrap_or_default();
        let mut notes: Vec<Value> = Vec::new();
        let mut members = Vec::new();
        for (window, origin) in &mut windows {
            if !master.is_empty() && window["project"] == master.as_str() {
                window["title"] = json!(MASTER);
            }
            let key = text(&window["key"]);
            let project = text(&window["project"]);
            let parent = if let Some(schedule) = &origin.schedule {
                let note = format!("schedule:{schedule}:{project}");
                if !notes.iter().any(|known| known["key"] == note.as_str()) {
                    let detail = schedules.get(schedule).map_or_else(
                        || "Removed schedule".to_owned(),
                        |prompt| {
                            crate::notifications::excerpt(prompt.lines().next().unwrap_or_default())
                        },
                    );
                    notes.push(json!({"key": note, "kind": "schedule", "id": schedule,
                        "title": schedule, "detail": detail, "project": project}));
                    members.push(crate::canvas::Member {
                        key: note.clone(),
                        process_key: note.clone(),
                        project: project.clone(),
                        title: schedule.clone(),
                        parent: None,
                        note: true,
                    });
                }
                Some(note)
            } else {
                origin
                    .agent
                    .as_ref()
                    .and_then(|launcher| keys.get(launcher).cloned())
                    .filter(|parent| *parent != key)
            };
            if let Some(parent) = &parent {
                window["parent"] = json!(parent);
            }
            members.push(crate::canvas::Member {
                key,
                process_key: text(&window["process_key"]),
                project,
                title: text(&window["title"]),
                parent,
                note: false,
            });
        }
        Ok(CanvasParts {
            windows: Value::Array(windows.into_iter().map(|(window, _)| window).collect()),
            notes,
            members,
            master,
        })
    }

    /// Use the real project session name, never cwd or title inference.
    fn master_handle(&mut self, project: &str) -> Result<Option<String>> {
        let (_, panes) = self.snapshot()?;
        let mut candidates = panes
            .iter()
            .filter(|pane| !pane.dead && pane.project() == project)
            .flat_map(|pane| pane.agents.iter().map(move |agent| (pane, agent)));
        let Some((pane, agent)) = candidates.next() else {
            return Ok(None);
        };
        ensure!(
            candidates.next().is_none() && pane.agents.len() == 1,
            "Master project has ambiguous live agents"
        );
        let processes = codex::processes();
        ensure!(
            processes.contains_key(&std::process::id()),
            "Master process discovery unavailable"
        );
        crate::launch::ensure_master_panes_absent(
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

    fn master_candidate(&mut self, project: &str) -> Result<Option<(String, Pane)>> {
        let Some(id) = self.master_handle(project)? else {
            return Ok(None);
        };
        let (pane, _) = self.controllable(&id)?;
        Ok(Some((id, pane.context("Master has no terminal")?)))
    }

    fn master_receipt(&mut self, location: &TerminalRef) -> Result<crate::master_start::Receipt> {
        self.host.master_receipt(location)
    }

    fn master_result(project: &str, pane: &Pane, created: bool) -> Value {
        json!({"target":format!("{}:{}.{}", pane.session, pane.window, pane.id),
            "tmux_session_id":pane.session, "window":pane.window, "pane":pane.id,
            "server_key":pane.server, "project":project, "created":created})
    }

    pub fn call(&mut self, name: &str, arguments: Value) -> Result<Value> {
        self.depth += 1;
        let result = if self.depth == 1 && !self.local_only && !self.without_peers {
            match crate::peers::route::route(self, name, &arguments) {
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
        result
    }

    /// This person's own answer, machines merged, without other people's:
    /// what the peers route builds on.
    pub(crate) fn call_local(&mut self, name: &str, arguments: Value) -> Result<Value> {
        if !self.local_only {
            match crate::admin::route(self, name, &arguments) {
                Ok(Some(result)) => return Ok(result),
                Ok(None) => {}
                Err(error) => return Err(error),
            }
            match crate::machines::route::route(self, name, &arguments) {
                Ok(Some(result)) => return Ok(result),
                Ok(None) => {}
                Err(error) => return Err(error),
            }
        }
        self.call_host(name, arguments)
    }

    fn call_host(&mut self, name: &str, arguments: Value) -> Result<Value> {
        match name {
            "hub_snapshot"
            | "hub_mutate"
            | "hub_resolve"
            | "hub_context"
            | "hub_record_change"
            | "hub_validate_reminder" => {
                let config = crate::personal_hub::load_config()?;
                ensure!(
                    crate::personal_hub::configured(&config),
                    "Personal hub is disabled"
                );
                if !matches!(name, "hub_context" | "hub_record_change") {
                    crate::personal_hub::ensure_socket(&config, self.host.socket())?;
                    // Authorize the exact Master, not every transient descendant
                    // of every pane. Terminal-control guards reject our own
                    // Master ancestor and therefore do not apply to Hub access.
                    let id = self
                        .master_handle(&config.master.project)?
                        .context("No exact configured master is running")?;
                    let (_, master) = self.resolve(&id)?;
                    ensure!(
                        !master.session_id.is_empty(),
                        "Master lacks durable conversation identity"
                    );
                    let master_pid = master.pid;
                    let processes = codex::processes();
                    let mut pid = self.caller();
                    let mut authorized = false;
                    for _ in 0..128 {
                        if pid == master_pid {
                            authorized = true;
                            break;
                        }
                        let Some((parent, _)) = processes.get(&pid) else {
                            break;
                        };
                        if *parent == pid {
                            break;
                        }
                        pid = *parent;
                    }
                    ensure!(
                        authorized,
                        "Personal task tools require the configured master process ancestry; same-user processes are not a security boundary"
                    );
                }
                let operation = match name {
                    "hub_snapshot" => "snapshot",
                    "hub_mutate" => "mutate",
                    "hub_resolve" => "resolve",
                    "hub_context" => "context",
                    "hub_record_change" => "record-change",
                    _ => "validate-reminder",
                };
                crate::personal_hub::call(&config, operation, &arguments)
            }
            // What messaging and the apps read beside the agent calls.
            "read_final" => {
                let args: ReadFinal = serde_json::from_value(arguments)?;
                Ok(json!({"text":mcp_messages::read_final(&args.reference)?}))
            }
            "read_agent_history" => {
                let args: ReadHistory = serde_json::from_value(arguments)?;
                let (provider, session_id, _, hint) = self.message_target(&args.id)?;
                let entries = mcp_messages::history_of(
                    &provider,
                    &session_id,
                    hint.as_deref(),
                    args.limit,
                    mcp_messages::HistoryContent {
                        responses: args.responses,
                        reasoning: args.reasoning,
                    },
                )?;
                let (_, _, conversation, _) = self.message_target(&args.id)?;
                self.read_by_manager(
                    &conversation,
                    entries
                        .iter()
                        .flatten()
                        .filter_map(|entry| entry.anchor.clone()),
                );
                Ok(json!({"supported":entries.is_some(),"messages":entries.unwrap_or_default()}))
            }
            "process_replaced" => {
                let args: ProcessReplaced = serde_json::from_value(arguments)?;
                Ok(json!({"replaced":replaced_process_exited(&args.previous, &args.current)}))
            }
            // Whether an exact process is proven gone, for a chat whose agent
            // and history are: never inferred from its absence from listings.
            "process_gone" => {
                let process_key = arguments["process_key"]
                    .as_str()
                    .context("Missing process_key")?;
                let (gone, project_removed) = process_gone(process_key)?;
                Ok(json!({"gone": gone, "project_removed": project_removed}))
            }
            "deletions_list" => {
                self.require_supervised(name)?;
                empty(&arguments)?;
                let requests = crate::lifecycle::list(&crate::lifecycle::directory())?
                    .into_iter()
                    .map(|request| muxscope_protocol::Deletion {
                        process_exited: request.entry.process_exited(),
                        provider: request.entry.provider,
                        id: request.id,
                        conversation_key: request.conversation_key,
                        process_key: request.process_key,
                        topics: request.topics,
                        state: request.state,
                    })
                    .collect::<Vec<_>>();
                Ok(json!({"requests":requests}))
            }
            "deletions_transition" => {
                self.require_supervised(name)?;
                let args: DeletionTransition = serde_json::from_value(arguments)?;
                crate::lifecycle::transition(
                    &crate::lifecycle::directory(),
                    &args.id,
                    args.expected,
                    args.next,
                )?;
                Ok(json!({}))
            }
            // The request is looked up by ID in the core's own journal, never
            // taken from the caller.
            "deletions_recover_prepared" => {
                self.require_supervised(name)?;
                let args: Id = serde_json::from_value(arguments)?;
                let directory = crate::lifecycle::directory();
                let request = crate::lifecycle::list(&directory)?
                    .into_iter()
                    .find(|request| request.id == args.id)
                    .context("Unknown deletion request")?;
                Ok(json!({"recovered":crate::lifecycle::recover_prepared(&directory, &request)?}))
            }
            "hub_projection" => {
                let config = self.plugin_hub(name)?;
                empty(&arguments)?;
                crate::personal_hub::snapshot(&config)
            }
            "hub_task_mutate" => {
                let config = self.plugin_hub(name)?;
                let mutation = crate::personal_hub::plugin_mutation(&arguments)?;
                crate::personal_hub::call(&config, "mutate", &mutation)
            }
            "hub_reminder_status" => {
                let config = self.plugin_hub(name)?;
                let args: ReminderStatus = serde_json::from_value(arguments)?;
                let status = crate::personal_hub::reminder_status(
                    &config,
                    self.host.socket(),
                    &args.provider,
                    &args.session_id,
                    &args.key,
                )?;
                Ok(json!({"status":status}))
            }
            "hub_validate_reminder_eligibility" => {
                let config = self.plugin_hub(name)?;
                let args: ReminderKey = serde_json::from_value(arguments)?;
                crate::personal_hub::call(&config, "validate-reminder", &json!({"key":args.key}))
            }
            "hub_mark_reminders" => {
                self.plugin_hub(name)?;
                let args: MarkReminders = serde_json::from_value(arguments)?;
                crate::personal_hub::mark_reminders(self.host.socket(), &args.keys, &args.status)?;
                Ok(json!({}))
            }
            "start_master" => {
                let request: crate::master_start::Request = serde_json::from_value(arguments)?;
                let (project, settings) = request.settings()?;
                let guard = crate::master_start::Guard::acquire(self.host.socket(), &project)?;
                if let Some((_, pane)) = self.master_candidate(&project)? {
                    return Ok(Self::master_result(&project, &pane, false));
                }
                let sessions = self.discover_sessions()?;
                let mut matching = sessions
                    .iter()
                    .filter(|session| session.tmux_session_name == project);
                let selected = matching.next();
                ensure!(matching.next().is_none(), "Ambiguous Master tmux sessions");
                // Recheck after discovery, while the shared launch lock is held.
                if let Some((_, pane)) = self.master_candidate(&project)? {
                    return Ok(Self::master_result(&project, &pane, false));
                }
                let destination = match selected {
                    Some(session) => LaunchDestination::Existing {
                        server: &session.server,
                        session_id: &session.tmux_session_id,
                    },
                    None => LaunchDestination::New { name: &project },
                };
                let cwd = settings.cwd.to_str().context("Invalid Master cwd")?;
                let cwd_env = format!("MUXSCOPE_MASTER_CWD={cwd}");
                let mut command = Vec::with_capacity(settings.command.len() + 1);
                command.push(cwd_env.as_str());
                command.extend(settings.command.iter().map(String::as_str));
                let receipt = self.host.launch_master_command(
                    &guard,
                    &project,
                    cwd,
                    destination,
                    &command,
                )?;
                let target = receipt.target;
                let (session, rest) = target.split_once(':').context("Invalid launch target")?;
                let (window, pane) = rest.split_once('.').context("Invalid launch target")?;
                Ok(
                    json!({"target":target, "tmux_session_id":session, "window":window,
                    "pane":pane, "server_key":receipt.server_key, "project":project, "created":true}),
                )
            }
            "confirm_master_start" => {
                let args: crate::master_start::Confirmation = serde_json::from_value(arguments)?;
                let guard = crate::master_start::Guard::acquire(self.host.socket(), &args.project)?;
                let (id, pane) = self
                    .master_candidate(&args.project)?
                    .context("Master disappeared before startup confirmation")?;
                ensure!(
                    id == args.id
                        && pane.server == args.server_key
                        && pane.location().target == args.target,
                    "Master identity changed before startup confirmation"
                );
                let (_, agent) = self.resolve(&id)?;
                ensure!(
                    !crate::providers::supports_transcripts(agent.provider)
                        || !agent.session_id.is_empty(),
                    "Master conversation is unknown"
                );
                self.prompt_preflight(&id, true, false)?;
                let (current, _) = self
                    .master_candidate(&args.project)?
                    .context("Master disappeared before startup confirmation")?;
                ensure!(current == id, "Master changed before startup confirmation");
                guard.confirm(&self.master_receipt(&pane.location())?)?;
                Ok(json!({"confirmed":true}))
            }
            "preview_schedule" => {
                let text = |key: &str| arguments[key].as_str();
                crate::scheduling::preview(text("cron"), text("at"), text("timezone"))
            }
            // A deletion the owner confirmed in the chooser: rebuilt from the
            // current state and carried out only if unchanged. The chooser
            // and its ancestors are never closed.
            "delete_selection" => {
                self.require_owner(name)?;
                let args: DeleteSelection = serde_json::from_value(arguments)?;
                crate::deletion::Deletion::carry_out(&args.plan, &self.host, self.caller())?;
                Ok(json!({}))
            }
            // What deleting one exited history entry deletes, for the owner to
            // confirm: the conversation and every topic and chat bound to it.
            "plan_history_deletion" => {
                self.require_owner(name)?;
                let args: Id = serde_json::from_value(arguments)?;
                let listed = self
                    .archives
                    .get(&args.id)
                    .context("Unknown history handle; call list_history first")?
                    .clone();
                let entry = self.exited_history(&listed)?;
                let plan =
                    crate::deletion::Deletion::exited(&self.host.server_key()?, entry.clone())?;
                let topics: Vec<_> = plan.entries[0]
                    .1
                    .iter()
                    .filter_map(|topic| plan.place(topic))
                    .collect();
                let title = if self.master_project() == Some(entry.project.as_str()) {
                    MASTER.into()
                } else {
                    entry.shown_title()
                };
                Ok(
                    json!({"plan":plan, "title":title, "provider":entry.provider,
                    "project":entry.project, "conversation_key":crate::lifecycle::conversation(&entry),
                    "topics":topics}),
                )
            }
            // A confirmed history deletion: carried out only while the entry is
            // still exited and its plan, topics and chats included, is unchanged.
            "delete_history" => {
                self.require_owner(name)?;
                let args: DeleteHistory = serde_json::from_value(arguments)?;
                ensure!(
                    args.plan.only_one_conversation(),
                    "A history deletion deletes one exited conversation"
                );
                let entry = self.exited_history(&args.plan.entries[0].0)?;
                let fresh = crate::deletion::Deletion::exited(&self.host.server_key()?, entry)?;
                ensure!(
                    serde_json::to_value(&fresh)? == serde_json::to_value(&args.plan)?,
                    "This conversation or its chats changed; review the deletion again"
                );
                crate::deletion::Deletion::carry_out(&fresh, &self.host, self.caller())?;
                Ok(json!({}))
            }
            // The owner's dashboard: agents by what they need, recent ends,
            // the next scheduled runs, and today's personal tasks.
            "overview" => {
                self.require_owner(name)?;
                empty(&arguments)?;
                let (agents, history) = self.one_scan(BOARD_SCAN, |this| {
                    anyhow::Ok((
                        this.call("list_agents", json!({}))?,
                        this.call("list_history", json!({}))?,
                    ))
                })?;
                let schedules = crate::scheduling::snapshot().ok();
                let now = chrono::Utc::now();
                let config = crate::personal_hub::load_config().ok();
                let master = config
                    .as_ref()
                    .map(|config| config.master.project.clone())
                    .unwrap_or_default();
                let tasks = match config {
                    Some(config) if crate::personal_hub::configured(&config) => {
                        crate::personal_hub::ensure_socket(&config, self.host.socket())
                            .and_then(|()| crate::personal_hub::snapshot(&config))
                            .map_err(|error| error.to_string())
                            .and_then(|snapshot| crate::tasks_ui::TaskList::parse(&snapshot))
                            .map_or_else(
                                |error| crate::overview::no_tasks(Some(error)),
                                |list| list.today(now),
                            )
                    }
                    _ => crate::overview::no_tasks(None),
                };
                let mut overview = crate::overview::build(
                    &agents,
                    &history,
                    &master,
                    schedules.as_ref(),
                    tasks,
                    now,
                );
                let lists = overview
                    .as_object_mut()
                    .into_iter()
                    .flat_map(|fields| fields.iter_mut())
                    .filter(|(key, _)| matches!(key.as_str(), "attention" | "running" | "ready"))
                    .map(|(_, list)| list);
                self.peek(lists);
                overview["project_files"] = json!(crate::project_file::overview());
                Ok(overview)
            }
            // The board the desktop clients draw: every live agent as a
            // window in its project's frame, where the owner left it.
            "canvas" => {
                self.require_owner(name)?;
                let args: CanvasArgs = serde_json::from_value(arguments)?;
                let heights = crate::canvas::heights(&args.sizes)?;
                let mut parts = self.canvas_windows(args.exited)?;
                self.peek([&mut parts.windows]);
                let Value::Array(windows) = parts.windows else {
                    unreachable!("canvas windows are a list");
                };
                crate::canvas::build(
                    windows,
                    parts.notes,
                    &parts.members,
                    &parts.master,
                    &heights,
                    chrono::Utc::now().timestamp_millis(),
                )
            }
            "canvas_move" => {
                self.require_owner(name)?;
                let args: CanvasMoves = serde_json::from_value(arguments)?;
                let heights = crate::canvas::heights(&args.sizes)?;
                let parts = self.canvas_windows(args.exited)?;
                crate::canvas::r#move(
                    &args.moves,
                    &parts.members,
                    &parts.master,
                    &heights,
                    chrono::Utc::now().timestamp_millis(),
                )?;
                Ok(json!({}))
            }
            "canvas_tidy" => {
                self.require_owner(name)?;
                let args: CanvasTidy = serde_json::from_value(arguments)?;
                let parts = self.canvas_windows(args.exited)?;
                crate::canvas::tidy(&parts.members, chrono::Utc::now().timestamp_millis())?;
                Ok(json!({}))
            }
            "canvas_color" => {
                self.require_owner(name)?;
                let args: CanvasColor = serde_json::from_value(arguments)?;
                let parts = self.canvas_windows(false)?;
                let project = match &args.person {
                    Some(person) => {
                        ensure!(
                            muxscope_protocol::valid_person_name(person),
                            "Invalid person name"
                        );
                        crate::canvas::shared_project(person, &args.project)
                    }
                    None => args.project.clone(),
                };
                crate::canvas::recolor(
                    &project,
                    args.color,
                    &parts.members,
                    chrono::Utc::now().timestamp_millis(),
                )?;
                Ok(json!({}))
            }
            // Untrusted terminal output, for clients that draw it themselves.
            "screen" => {
                self.require_owner(name)?;
                let args: Id = serde_json::from_value(arguments)?;
                let (pane, _) = self.resolve_recent(&args.id)?;
                let pane = pane.context(InputBlockReason::NoTerminal)?;
                let screen = self.host.screen(&pane)?;
                self.still(&args.id)?;
                let mut value = crate::screen::runs(&screen);
                value["id"] = json!(args.id);
                Ok(value)
            }
            // The owner's view: every schedule, including personal hub
            // reminders, whether the worker runs, and the newest runs.
            // A webhook's run of one enabled schedule, with its request body
            // passed on as untrusted data when the hook says so.
            "trigger_schedule" => {
                self.require_supervised(name)?;
                let args: TriggerSchedule = serde_json::from_value(arguments)?;
                let trigger = crate::scheduling::Trigger {
                    hook: args.hook,
                    run: args.run,
                    data: args.data,
                };
                Ok(json!({"outcomes":
                    crate::scheduling::trigger(self.host.socket(), &args.id, &trigger)?}))
            }
            "schedule_snapshot" => {
                self.require_owner(name)?;
                empty(&arguments)?;
                let snapshot = crate::scheduling::snapshot()?;
                Ok(
                    json!({"records":snapshot.records,"running":snapshot.running,
                    "runs":snapshot.runs}),
                )
            }
            "list_schedules" | "create_schedule" | "update_schedule" | "delete_schedule"
            | "enable_schedule" | "disable_schedule" | "run_schedule" | "schedule_history"
            | "scheduler_status" | "start_scheduler" | "stop_scheduler" => {
                use crate::scheduling::{self, Command};
                let owner = self.is_owner();
                let mut arguments = arguments;
                // The configuration a person confirmed; the change applies only
                // while it is still current.
                let expected: Option<scheduling::Schedule> = arguments
                    .as_object_mut()
                    .and_then(|args| args.remove("expected"))
                    .map(serde_json::from_value)
                    .transpose()?;
                let hub_owned: std::collections::HashSet<String> = scheduling::snapshot()?
                    .records
                    .into_iter()
                    .filter(|record| record.schedule.hub.is_some())
                    .map(|record| record.schedule.id)
                    .collect();
                // The owner may acknowledge a hub reminder's uncertain run, as
                // the local CLI can; nothing else edits hub schedules here.
                ensure!(
                    !arguments["id"]
                        .as_str()
                        .is_some_and(|id| hub_owned.contains(id))
                        || (owner
                            && name == "enable_schedule"
                            && arguments["acknowledge_uncertain"] == true),
                    "Managed personal hub schedules require task tools; owner uncertainty reconciliation is local CLI only"
                );
                ensure!(
                    arguments
                        .as_object()
                        .is_some_and(|args| args.values().all(|value| !value.is_null())),
                    "Schedule arguments must be an object; omit optional fields instead of null"
                );
                let command = match name {
                    "create_schedule" | "update_schedule" => {
                        let args: ScheduleConfig = serde_json::from_value(arguments)?;
                        if name == "create_schedule" {
                            Command::Add {
                                id: args.id,
                                cron: args.cron,
                                at: args.at,
                                on_demand: args.on_demand,
                                timezone: args.timezone,
                                provider: args.provider,
                                session_id: args.session_id,
                                new: args.new,
                                reuse: args.reuse,
                                reuse_from: args.reuse_from,
                                session_file: args.session_file,
                                cwd: args.cwd,
                                tmux_session: args.tmux_session,
                                prompt: args.prompt,
                            }
                        } else {
                            Command::Update {
                                id: args.id,
                                cron: args.cron,
                                at: args.at,
                                on_demand: args.on_demand,
                                timezone: args.timezone,
                                provider: args.provider,
                                session_id: args.session_id,
                                new: args.new,
                                reuse: args.reuse,
                                reuse_from: args.reuse_from,
                                session_file: args.session_file,
                                cwd: args.cwd,
                                tmux_session: args.tmux_session,
                                prompt: args.prompt,
                            }
                        }
                    }
                    "enable_schedule" => {
                        let args: EnableSchedule = serde_json::from_value(arguments)?;
                        Command::Enable {
                            id: args.id,
                            acknowledge_uncertain: args.acknowledge_uncertain,
                        }
                    }
                    "schedule_history" => {
                        let args: ScheduleHistory = serde_json::from_value(arguments)?;
                        Command::History { id: args.id }
                    }
                    "delete_schedule" | "disable_schedule" | "run_schedule" => {
                        let args: Id = serde_json::from_value(arguments)?;
                        match name {
                            "delete_schedule" => Command::Remove { id: args.id },
                            "disable_schedule" => Command::Disable { id: args.id },
                            _ => Command::RunNow { id: args.id },
                        }
                    }
                    _ => {
                        empty(&arguments)?;
                        match name {
                            "list_schedules" => Command::List,
                            "scheduler_status" => Command::Status,
                            "start_scheduler" => Command::Start,
                            "stop_scheduler" => Command::Stop,
                            _ => unreachable!(),
                        }
                    }
                };
                let mut value = match &expected {
                    Some(expected) => {
                        scheduling::request_confirmed(self.host.socket(), command, expected)?
                    }
                    None => scheduling::request(self.host.socket(), command)?,
                };
                // Personal task prompts never escape through generic worker schedule tools.
                match name {
                    _ if owner => (),
                    "list_schedules" => {
                        if let Some(records) = value.as_array_mut() {
                            records.retain(|record| record["schedule"]["hub"].is_null());
                        }
                    }
                    "scheduler_status" => {
                        if let Some(records) = value["schedules"].as_array_mut() {
                            records.retain(|record| record["schedule"]["hub"].is_null());
                        }
                    }
                    "schedule_history" => {
                        if let Some(records) = value.as_array_mut() {
                            records.retain(|record| {
                                !record["id"]
                                    .as_str()
                                    .is_some_and(|id| hub_owned.contains(id))
                            });
                        }
                    }
                    _ => (),
                }
                // Replies are objects, unlike `muxscope schedule`'s arrays.
                Ok(match name {
                    "list_schedules" => json!({"schedules": value}),
                    "schedule_history" => json!({"history": value}),
                    "run_schedule" => json!({"outcomes": value}),
                    _ => value,
                })
            }
            // What creating an agent offers: providers, models, and efforts.
            "launch_options" => {
                empty(&arguments)?;
                Ok(crate::harnesses::options())
            }
            "list_tmux_sessions" => {
                empty(&arguments)?;
                Ok(json!({"sessions": self.discover_sessions()?}))
            }
            "list_agents" => {
                empty(&arguments)?;
                let (_, panes) = self.snapshot()?;
                let mut agents = Vec::new();
                let mut seen = std::collections::HashSet::new();
                // A linked window shows one pane in several sessions.
                let mut placements = std::collections::HashMap::<_, Vec<Value>>::new();
                for pane in panes.iter().filter(|pane| !pane.dead) {
                    for agent in &pane.agents {
                        placements
                            .entry((pane.server.as_str(), pane.id.as_str(), agent.pid))
                            .or_default()
                            .push(json!({"tmux_session_id":pane.session,
                                "project":pane.project(),"window_index":pane.window_index,
                                "window_name":pane.window_name}));
                    }
                }
                for pane in &panes {
                    if pane.dead {
                        continue;
                    }
                    for agent in &pane.agents {
                        if !seen.insert((pane.server.clone(), pane.id.clone(), agent.pid)) {
                            continue;
                        }
                        let identity = Self::identity(Some(pane), agent);
                        if identity.start.is_empty() || identity.pane_start.is_empty() {
                            continue;
                        }
                        let id = self.handle(identity.clone());
                        let mut described = Self::describe(&id, Some(pane), agent, &identity);
                        let mut sessions = placements
                            .remove(&(pane.server.as_str(), pane.id.as_str(), agent.pid))
                            .unwrap_or_default();
                        sessions.sort_by_key(|placement| {
                            placement["tmux_session_id"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned()
                        });
                        described["sessions"] = Value::Array(sessions);
                        agents.push(described);
                    }
                }
                for found in std::mem::take(&mut self.unplaced) {
                    let identity = Self::identity(None, &found.agent);
                    if identity.start.is_empty() {
                        continue;
                    }
                    let id = self.handle(identity.clone());
                    let mut described = Self::describe(&id, None, &found.agent, &identity);
                    described["sessions"] = json!([]);
                    agents.push(described);
                }
                place_in_teams(&mut agents);
                crate::project_file::mark(&mut agents);
                crate::relay::observe_quiet(&mut agents, chrono::Utc::now().timestamp_millis());
                Ok(json!({"agents":agents}))
            }
            "read_agent" => {
                let args: Read = serde_json::from_value(arguments)?;
                let lines = args.lines.unwrap_or(200);
                ensure!(
                    (1..=2000).contains(&lines),
                    "lines must be between 1 and 2000"
                );
                let (pane, _) = self.resolve_recent(&args.id)?;
                // An agent outside tmux has no terminal to read, but its
                // readiness is still known from its native state.
                let text = match pane {
                    Some(pane) => {
                        let text = self.host.capture(&pane, lines)?;
                        self.still(&args.id)?;
                        text
                    }
                    None if args.check_input => String::new(),
                    None => bail!(InputBlockReason::NoTerminal),
                };
                // Limit both history lines and unusually wide terminal output.
                let mut text = text.lines().rev().take(lines as usize).collect::<Vec<_>>();
                text.reverse();
                let text = text.join("\n");
                let mut start = text.len().saturating_sub(256 * 1024);
                while !text.is_char_boundary(start) {
                    start += 1;
                }
                let mut result = json!({"id":args.id,"text":&text[start..],"truncated":start > 0,"untrusted":true});
                if args.check_input {
                    let reason = self.prompt_preflight(&args.id, true, false).err();
                    result["input_ready"] = json!(reason.is_none());
                    result["input_blocked_reason"] = json!(reason);
                }
                Ok(result)
            }
            "prepare_agent_messages" => {
                let args: Id = serde_json::from_value(arguments)?;
                self.prompt_preflight(&args.id, true, false)?;
                let (provider, session_id, conversation, hint) = self.message_target(&args.id)?;
                let cursor = mcp_messages::prepare_input(
                    &provider,
                    &session_id,
                    &conversation,
                    hint.as_deref(),
                )?;
                self.resolve(&args.id)?;
                Ok(json!({"id": args.id, "cursor": cursor}))
            }
            "read_agent_messages" => {
                let args: ReadMessages = serde_json::from_value(arguments)?;
                let (provider, session_id, conversation, hint) = self.message_target(&args.id)?;
                let result = mcp_messages::read(
                    &provider,
                    &session_id,
                    &conversation,
                    hint.as_deref(),
                    args.cursor.as_deref(),
                )?;
                if let Some(path) = &result.path {
                    self.transcript_paths.insert(args.id.clone(), path.clone());
                }
                self.read_by_manager(
                    &conversation,
                    result
                        .messages
                        .iter()
                        .map(|message| muxscope_protocol::reference::reply_anchor(&message.text)),
                );
                let messages: Vec<_> = result
                    .messages
                    .iter()
                    .map(|message| {
                        let mut value = json!({"id":message.id,"text":message.text,"reminder_key":message.reminder_key});
                        if !message.images.is_empty() {
                            value["images"] = json!(message.images);
                        }
                        if !message.image_refs.is_empty() {
                            value["image_refs"] = json!(message.image_refs);
                        }
                        if let Some(reference) = &message.final_reference {
                            value["final_reference"] = json!(reference);
                        }
                        value
                    })
                    .collect();
                let local_root = Provider::parse(&provider)
                    .zip(result.path.as_deref())
                    .and_then(|(provider, path)| crate::providers::local_root(provider, path));
                let mut messages = messages;
                if crate::machines::inside::inside() {
                    // In a machine, its own images go out as bytes: the host
                    // never opens a path of the machine's.
                    let cwd = self
                        .resolve_recent(&args.id)
                        .map(|(_, agent)| agent.cwd)
                        .unwrap_or_default();
                    for (value, message) in messages.iter_mut().zip(&result.messages) {
                        if message.image_refs.is_empty() {
                            continue;
                        }
                        if let Some(map) = value.as_object_mut() {
                            map.remove("image_refs");
                        }
                        match crate::machines::inside::load_references(
                            &message.image_refs,
                            &message.images,
                            &cwd,
                            local_root.as_deref(),
                        ) {
                            Ok(loaded) => {
                                let mut images = message.images.clone();
                                images.extend(loaded);
                                value["images"] = json!(images);
                            }
                            Err(error) => value["images_error"] = json!(format!("{error:#}")),
                        }
                    }
                }
                Ok(json!({
                    "id": args.id,
                    "cursor": result.cursor,
                    "messages": messages,
                    "supported": result.supported,
                    "has_more": result.has_more,
                    "reset": result.reset,
                    "untrusted": true,
                    "local_root": local_root,
                }))
            }
            "read_agent_file_image" | "read_agent_page" => {
                ensure!(
                    crate::machines::inside::inside(),
                    "{name} is for a machine agent"
                );
                let id = arguments["id"]
                    .as_str()
                    .context("Name the agent by its id")?
                    .to_owned();
                self.resolve_recent(&id)?;
                self.still(&id)?;
                if name == "read_agent_file_image" {
                    let path = arguments["path"]
                        .as_str()
                        .context("Name the image's path")?;
                    let image = crate::machines::inside::file_image(path)?;
                    Ok(json!({"id": id, "image": image}))
                } else {
                    let page = arguments["page"].as_str().context("Name the page")?;
                    Ok(
                        json!({"id": id, "page": page, "data": crate::machines::inside::page(page)?}),
                    )
                }
            }
            "read_agent_progress" => {
                let args: ReadProgress = serde_json::from_value(arguments)?;
                let (provider, session_id, conversation, hint) = self.message_target(&args.id)?;
                let result = mcp_messages::read_progress(
                    &provider,
                    &session_id,
                    &conversation,
                    hint.as_deref(),
                    args.cursor.as_deref(),
                    args.from_turn_start,
                    args.content,
                )?;
                if let Some(path) = result.path {
                    self.transcript_paths.insert(args.id.clone(), path);
                }
                let mut tools = result.tools;
                // A Claude session's subagents run apart from its transcript; its
                // Mod tells their calls. Progress never waits on them.
                if Provider::parse(&provider) == Some(Provider::Claude)
                    && let Ok((_, agent)) = self.resolve(&args.id)
                    && let Some(identity) = self.agents.get(&args.id)
                {
                    let subagents = crate::interactive::read_tools(&agent, &identity.start);
                    tools = mcp_messages::with_subagent_tools(tools, subagents.unwrap_or_default());
                }
                Ok(json!({
                    "id": args.id,
                    "supported": result.supported,
                    "cursor": result.cursor,
                    "text": result.text,
                    "tools": tools,
                    "turn_id": result.turn_id,
                    "reminder_key": result.reminder_key,
                    "reset": result.reset,
                }))
            }
            "read_agent_todos" => {
                let args: Id = serde_json::from_value(arguments)?;
                let (_, agent) = self.resolve_recent(&args.id)?;
                let start = &self
                    .agents
                    .get(&args.id)
                    .context("Agent identity unavailable")?
                    .start;
                let (supported, todos) = crate::interactive::read_todos(&agent, start)?;
                self.still(&args.id)?;
                Ok(json!({"id":args.id,"supported":supported,"todos":todos}))
            }
            "read_agent_question" => {
                let args: Id = serde_json::from_value(arguments)?;
                let (_, agent) = self.resolve_recent(&args.id)?;
                let start = &self
                    .agents
                    .get(&args.id)
                    .context("Agent identity unavailable")?
                    .start;
                let inspection = crate::interactive::inspect(&agent, start)?;
                self.still(&args.id)?;
                Ok(json!({
                    "id":args.id,
                    "question_pending":agent.question_pending,
                    "question":inspection.as_ref().and_then(|inspection| inspection.question.as_ref()),
                    "images_supported":inspection.as_ref().is_some_and(|inspection| inspection.images_supported),
                }))
            }
            // The main loop's permission dialog a Claude agent has open, which
            // the owner can answer from the app.
            "read_agent_approval" => {
                let args: Id = serde_json::from_value(arguments)?;
                let (_, agent) = self.resolve(&args.id)?;
                let start = self
                    .agents
                    .get(&args.id)
                    .context("Agent identity unavailable")?
                    .start
                    .clone();
                let approval = if agent.state == State::Approval {
                    crate::interactive::read_approval(&agent, &start)?
                } else {
                    None
                };
                Ok(json!({"id": args.id, "approval": approval}))
            }
            // The owner's answer to that dialog, from an app the messaging
            // plugin serves: never an agent's, the Master's, or a schedule's.
            "answer_agent_approval" => {
                self.require_supervised(name)?;
                let args: AnswerApproval = serde_json::from_value(arguments)?;
                let refused = json!({"id": args.id, "answered": false, "rejected": true});
                let Ok((_, agent)) = self.resolve(&args.id) else {
                    return Ok(refused);
                };
                if agent.state != State::Approval {
                    return Ok(refused);
                }
                let start = self
                    .agents
                    .get(&args.id)
                    .context("Agent identity unavailable")?
                    .start
                    .clone();
                match crate::interactive::approve(&agent, &start, &args.approval_id, args.allow) {
                    Ok(()) => Ok(json!({"id": args.id, "answered": true, "allow": args.allow})),
                    Err(error) if crate::interactive::rejected(&error) => Ok(refused),
                    Err(error) => Err(error),
                }
            }
            "answer_agent_question" => {
                let args: AnswerQuestion = serde_json::from_value(arguments)?;
                let (_, agent) = match self.writable(&args.id, false) {
                    Ok(target) => target,
                    Err(_) => return Ok(json!({"id":args.id,"submitted":false,"rejected":true})),
                };
                let start = &self
                    .agents
                    .get(&args.id)
                    .context("Agent identity unavailable")?
                    .start;
                match crate::interactive::answer(
                    &agent,
                    start,
                    &args.question_id,
                    &args.answers,
                    args.cancel,
                ) {
                    Ok(()) => Ok(json!({"id":args.id,"submitted":true})),
                    Err(error) if crate::interactive::rejected(&error) => {
                        Ok(json!({"id":args.id,"submitted":false,"rejected":true}))
                    }
                    Err(error) => Err(error),
                }
            }
            "send_message" => {
                let args: Send = serde_json::from_value(arguments)?;
                if let Some(origin) = &args.origin
                    && !self.machine_link
                {
                    claimed_origin(origin)?;
                }
                // An agent quitting a declared agent would only have it resumed,
                // and five quits read as a crash loop: only the owner stops one.
                // From every source but the owner's own clients, schedules included.
                if quit_command(&args.text)
                    && !self.is_owner()
                    && let Ok((conversation, process)) = self.identity_keys(&args.id)
                    && crate::project_file::is_declared(&conversation, &process)
                {
                    return Ok(json!({"id":args.id,"submitted":false,"rejected":true,
                        "reason":"declared: its project's muxscope.toml keeps it running; only the owner stops it"}));
                }
                let valid_text = !args.text.trim().is_empty()
                    && args.text.len() <= 64 * 1024
                    && !args
                        .text
                        .chars()
                        .any(|c| c.is_control() && c != '\n' && c != '\t');
                let ready = if valid_text {
                    self.prompt_preflight(
                        &args.id,
                        !args.require_idle,
                        args.text.trim_start().starts_with('/'),
                    )
                } else {
                    Err(InputBlockReason::Unavailable)
                };
                // All checks above are read-only. Unlike a failure after submit
                // starts, their rejection cannot leave uncertain terminal input.
                let target = match ready {
                    Ok(target) => target,
                    Err(reason) => {
                        return Ok(
                            json!({"id":args.id,"submitted":false,"rejected":true,"reason":reason}),
                        );
                    }
                };
                let (_, agent) = self.resolve(&args.id)?;
                let named = (!args.text.trim_start().starts_with('/'))
                    .then(|| self.naming_for(&args.id, &args.text))
                    .flatten();
                // Slash commands run as typed and have no read to wait for. A
                // transcript watch starts before the prompt can reach it.
                let tracked = (!args.text.trim_start().starts_with('/'))
                    .then(|| self.prompt_target(&args.id))
                    .flatten();
                let watch = tracked
                    .as_ref()
                    .filter(|_| self.prompts.is_some())
                    .and_then(|target| crate::prompts::Watch::transcript(target, &args.text));
                // Only a prompt someone records needs its sender found.
                let tracked = match tracked {
                    Some(target) if self.prompts.is_some() || args.origin.is_some() => {
                        Some((target, self.prompt_origin(args.origin.clone())))
                    }
                    _ => None,
                };
                let Some(target) = target else {
                    let start = &self
                        .agents
                        .get(&args.id)
                        .context("Agent identity unavailable")?
                        .start;
                    return match crate::interactive::send_text(
                        &agent,
                        start,
                        &args.text,
                        args.require_idle,
                        named.as_ref().map(|named| &named.naming),
                    ) {
                        Ok(claude) => {
                            self.prompted(&args.id);
                            self.named(named, agent.provider);
                            let mut receipt =
                                json!({"id":args.id,"submitted":true,"completed":false});
                            match claude {
                                Some((command, delivery)) => self.track_prompt(
                                    &mut receipt,
                                    tracked,
                                    &args.text,
                                    delivery,
                                    Some(crate::prompts::Watch::Claude { command }),
                                ),
                                None => self.track_prompt(
                                    &mut receipt,
                                    tracked,
                                    &args.text,
                                    crate::prompts::Delivery::Waiting,
                                    watch,
                                ),
                            }
                            Ok(receipt)
                        }
                        Err(error) if crate::interactive::rejected(&error) => {
                            // Escape in its terminal: Claude itself dropped the prompt.
                            let stopped = crate::interactive::inspect(&agent, start)
                                .ok()
                                .flatten()
                                .is_some_and(|inspection| inspection.stopped);
                            let mut receipt =
                                json!({"id":args.id,"submitted":false,"rejected":true});
                            if stopped {
                                receipt["reason"] = json!(InputBlockReason::Stopped);
                            }
                            Ok(receipt)
                        }
                        Err(error) => Err(error),
                    };
                };
                target.submit(&args.text)?;
                self.prompted(&args.id);
                self.named(named, agent.provider);
                let mut receipt = json!({"id":args.id,"submitted":true,"completed":false});
                self.track_prompt(
                    &mut receipt,
                    tracked,
                    &args.text,
                    crate::prompts::Delivery::Waiting,
                    watch,
                );
                Ok(receipt)
            }
            "interrupt_agent" => {
                let args: Id = serde_json::from_value(arguments)?;
                let reject = |reason: InputBlockReason| {
                    Ok(json!({"id":args.id,"interrupt_sent":false,"rejected":true,"reason":reason}))
                };
                // Checks before sending are read-only; their rejection sends nothing.
                let (pane, agent) = match self.writable(&args.id, true) {
                    Ok(target) => target,
                    Err(error) => return reject(InputBlockReason::from_error(error)),
                };
                if agent.state != State::Running {
                    return reject(InputBlockReason::NotRunning);
                }
                if agent.question_pending {
                    return reject(InputBlockReason::QuestionPending);
                }
                // A native bridge ends the turn as Escape does, with or without
                // a terminal; others take Ctrl+C in their pinned pane.
                if crate::providers::supports_native_interaction(agent.provider) {
                    let start = &self
                        .agents
                        .get(&args.id)
                        .context("Agent identity unavailable")?
                        .start;
                    match crate::interactive::interrupt(&agent, start) {
                        Ok(()) => {}
                        Err(error) if crate::interactive::rejected(&error) => {
                            return reject(InputBlockReason::Unavailable);
                        }
                        Err(error) => return Err(error),
                    }
                } else {
                    let Some(pane) = pane else {
                        return reject(InputBlockReason::NoTerminal);
                    };
                    self.host
                        .pin(&pane)?
                        .key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))?;
                }
                Ok(json!({"id":args.id,"interrupt_sent":true}))
            }
            "rename_agent" => {
                let args: Rename = serde_json::from_value(arguments)?;
                let conversation = match (args.id, args.conversation_key) {
                    (Some(id), None) => self.message_target(&id)?.2,
                    (None, Some(key)) => {
                        ensure!(self.known_conversation(&key)?, "Unknown conversation");
                        key
                    }
                    _ => bail!("Give either id or conversation_key"),
                };
                ensure!(
                    !self.master_conversation(&conversation)?,
                    "The Master is always called {MASTER}"
                );
                ensure!(
                    crate::project_file::declared(&conversation).is_none(),
                    "named_in_file: its project's muxscope.toml names it; rename it there"
                );
                let name = crate::names::set(&conversation, &args.name)?;
                // The owner named it: no prompt of theirs names it after this.
                if crate::teams::current().is_unnamed(&conversation) {
                    let _ = crate::teams::update(|teams| {
                        teams.set_unnamed(&conversation, false);
                        Ok(())
                    });
                }
                Ok(json!({"conversation_key":conversation,"name":name}))
            }
            "agent_info" => {
                let args: AgentInfo = serde_json::from_value(arguments)?;
                let (provider, session_id, conversation, hint) =
                    match (&args.id, args.conversation_key) {
                        (Some(id), None) => self.message_target(id)?,
                        (None, Some(key)) => {
                            let (provider, session_id, hint) = self.conversation(&key)?;
                            (provider, session_id, key, hint)
                        }
                        _ => bail!("Give either id or conversation_key"),
                    };
                let (mut info, path) =
                    crate::providers::info::read(&provider, &session_id, hint.as_deref())?;
                // A Claude account's limits are as current as its live sessions'
                // newest reading, however the conversation is named.
                if Provider::parse(&provider) == Some(Provider::Claude) {
                    match args.id.clone().or_else(|| self.live_handle(&conversation)) {
                        Some(id) => self.live_usage(&id, &mut info),
                        None => {
                            if let Some(config) = path
                                .as_deref()
                                .and_then(crate::providers::claude::config_root)
                            {
                                for reading in self.account_readings(&config, None) {
                                    crate::providers::claude::merge_limits(
                                        &mut info.limits,
                                        crate::providers::claude::live_limits(&reading),
                                    );
                                }
                            }
                        }
                    }
                }
                if let (Some(id), Some(path)) = (&args.id, path) {
                    self.transcript_paths.insert(id.clone(), path);
                }
                let mut value = serde_json::to_value(info)?;
                value["id"] = json!(args.id);
                value["conversation_key"] = json!(conversation);
                Ok(value)
            }
            "agent_commands" => {
                let args: AgentInfo = serde_json::from_value(arguments)?;
                let (conversation, recorded) = match (&args.id, args.conversation_key) {
                    (Some(id), None) => {
                        (self.message_target(id)?.2, self.archives.get(id).cloned())
                    }
                    (None, Some(key)) => (key, None),
                    _ => bail!("Give either id or conversation_key"),
                };
                let mut value = serde_json::to_value(self.commands(&conversation, recorded)?)?;
                value["id"] = json!(args.id);
                value["conversation_key"] = json!(conversation);
                Ok(value)
            }
            "idle_agent_status" => {
                let args: Id = serde_json::from_value(arguments)?;
                Ok(self.idle_agent_status(&args.id))
            }
            "close_idle_agent" => {
                let args: CloseIdle = serde_json::from_value(arguments)?;
                self.close_idle_agent(args)
            }
            "close_agent" => {
                let args: Close = serde_json::from_value(arguments)?;
                self.close_agent(&args.id, args.guard_state)
            }
            "create_agent" => {
                let mut args: Create = serde_json::from_value(arguments)?;
                crate::person::refuse_host("an agent")?;
                crate::machines::refuse_clone(&args.cwd)?;
                let provider = args.provider.take().unwrap_or_else(|| {
                    args.session_profile.as_ref().map_or_else(
                        || crate::harnesses::default_provider().to_string(),
                        |profile| profile.provider.as_str().to_owned(),
                    )
                });
                let Some(provider) =
                    Provider::parse(&provider).filter(|p| crate::providers::LAUNCHABLE.contains(p))
                else {
                    bail!("Unsupported provider");
                };
                ensure!(
                    args.session_profile
                        .as_ref()
                        .is_none_or(|p| provider == p.provider.as_str()),
                    "Session capability profile provider does not match launch provider"
                );
                if let Some(profile) = &args.session_profile {
                    profile.validate()?;
                }
                let named = name_arguments(provider, args.name.as_deref())?;
                if args.manager {
                    ensure!(
                        args.placement != Placement::Terminal,
                        "A manager starts in its project's Agents tab, not a terminal window"
                    );
                    ensure!(
                        args.task.as_ref().is_none_or(|task| task.len() <= MAX_TASK
                            && !task
                                .chars()
                                .any(|c| c.is_control() && c != '\n' && c != '\t')),
                        "A manager's request is at most {MAX_TASK} bytes of text"
                    );
                    self.check_team_call(&args.members)?;
                    self.listed(&args.members)?;
                    // Refuses the members a team cannot take before anything
                    // starts: a manager's new manager joins its team.
                    let mut trial = crate::teams::current().as_ref().clone();
                    if let Some(launcher) = self.creator().filter(|key| trial.is_manager(key)) {
                        trial.assign(&launcher, &["\0new manager".to_owned()])?;
                    }
                    trial.assign("\0new manager", &args.members)?;
                } else {
                    ensure!(
                        args.members.is_empty() && args.task.is_none() && args.team.is_empty(),
                        "Only a manager takes members, a request, and its team's model and effort"
                    );
                }
                ensure!(
                    !args.manager || args.prompt.is_none(),
                    "A manager's first message is its request (task)"
                );
                ensure!(
                    args.prompt
                        .as_ref()
                        .is_none_or(|prompt| !prompt.trim().is_empty()
                            && prompt.len() <= MAX_TASK
                            && !prompt
                                .chars()
                                .any(|c| c.is_control() && c != '\n' && c != '\t')),
                    "A first message is 1 to {MAX_TASK} bytes of text"
                );
                ensure!(
                    args.prompt.is_none() || args.placement != Placement::Terminal,
                    "A first message needs the project's Agents tab, not a terminal window"
                );
                for (name, choice) in &args.team {
                    let team_provider = crate::harnesses::launchable(Some(name))?;
                    crate::harnesses::arguments(team_provider, choice)?;
                }
                let cwd = Path::new(&args.cwd);
                ensure!(
                    cwd.is_absolute() && cwd.is_dir() && !args.cwd.chars().any(char::is_control),
                    "cwd must be an existing absolute directory"
                );
                let launcher = self.creator();
                let chosen = crate::harnesses::Choice {
                    model: args.model.take(),
                    effort: args.effort.take(),
                };
                // An agent its manager starts runs as the owner configured for
                // teams, but for what its profile names.
                let choice = match &launcher {
                    Some(launcher) if crate::teams::current().is_manager(launcher) => {
                        let teams = crate::teams::current();
                        let mut choice = crate::harnesses::team_choice(
                            provider,
                            chosen.clone(),
                            teams.choice(launcher, provider.as_str()),
                        );
                        if args
                            .session_profile
                            .as_ref()
                            .is_some_and(|p| p.model.is_some())
                        {
                            choice.model = chosen.model;
                        }
                        choice
                    }
                    _ => chosen,
                };
                crate::harnesses::arguments(provider, &choice)?;
                if args.placement == Placement::Terminal {
                    // Outside tmux, the project is the directory's git root.
                    ensure!(
                        args.project.is_empty(),
                        "Terminal placement takes its project from cwd; omit project"
                    );
                    let launch_token = crate::terminal::launch(
                        provider,
                        &args.cwd,
                        args.session_profile.as_ref(),
                        &choice,
                        &named,
                    )?;
                    return Ok(json!({
                        "placement":"terminal",
                        "project":codex::project(&args.cwd),
                        "cwd":args.cwd,
                        "provider":provider,
                        "launch_token":launch_token,
                        "next":"Call list_agents after startup; human trust/setup prompts may require intervention",
                    }));
                }
                ensure!(
                    !args.project.is_empty() && !args.project.chars().any(char::is_control),
                    "Invalid project label"
                );
                let destination = LaunchDestination::New {
                    name: &args.project,
                };
                let hosts = self.host.preferring(args.host.clone());
                let receipt = if let Some(profile) = &args.session_profile {
                    hosts.launch_profile(
                        provider,
                        &args.cwd,
                        destination,
                        profile,
                        &choice,
                        &named,
                    )?
                } else {
                    hosts.launch_agent(provider, &args.cwd, destination, &choice, &named)?
                };
                // The canvas's line to its launcher is not worth failing a launch.
                if let Some(launcher) = &launcher {
                    let origin = crate::launch::Origin {
                        agent: Some(launcher.clone()),
                        schedule: None,
                    };
                    let _ = crate::launch::record_origin(&*self.host, &receipt, &origin);
                }
                // The agent is the pane's process until discovery says otherwise.
                let started = self.host.master_receipt(&receipt.location()).map(|root| {
                    process_key(
                        muxscope_ui_common::process::boot_id(),
                        provider.as_str(),
                        root.pane_pid,
                        &root.pane_start,
                    )
                });
                let mut briefing = None;
                let mut muted = false;
                if args.manager {
                    let key = started.as_ref().map_err(|error| {
                        anyhow::anyhow!(
                            "The manager started in {}, but its process is unknown, so it has no team; inspect it before trying again: {error:#}",
                            receipt.target
                        )
                    })?;
                    // A manager's new manager joins its team, muted, as members do.
                    let above = launcher
                        .as_ref()
                        .filter(|launcher| crate::teams::current().is_manager(launcher));
                    crate::teams::update(|teams| {
                        teams.assign(key, &args.members)?;
                        for (name, choice) in &args.team {
                            teams.set_choice(key, name, choice.clone())?;
                        }
                        if let Some(above) = above {
                            teams.assign(above, std::slice::from_ref(key))?;
                        }
                        Ok(())
                    })
                    .map_err(
                        |error| {
                            anyhow::anyhow!(
                                "The manager started in {}, but its team was not saved; inspect it before trying again: {error:#}",
                                receipt.target
                            )
                        },
                    )?;
                    if above.is_some() {
                        muted = crate::mutes::update(|mutes| {
                            crate::mutes::set(mutes, std::slice::from_ref(key), true)
                        })
                        .is_ok();
                    }
                    briefing = Some(self.brief_manager(
                        &receipt,
                        key,
                        &args.project,
                        &args.members,
                        args.task.as_deref(),
                    ));
                }
                let mut prompted = None;
                if !args.manager
                    && let (Some(launcher), Ok(key)) = (&launcher, &started)
                    && crate::teams::current().is_manager(launcher)
                {
                    // An agent its manager starts joins the team, muted: the
                    // manager relays what matters. Not worth failing the launch.
                    let key = std::slice::from_ref(key);
                    if crate::teams::update(|teams| teams.assign(launcher, key)).is_ok() {
                        muted = crate::mutes::update(|mutes| crate::mutes::set(mutes, key, true))
                            .is_ok();
                    }
                }
                // The caller's first message, once the agent takes input.
                if let Some(prompt) = args.prompt.as_deref() {
                    prompted = Some(match &started {
                        Ok(key) => self.first_prompt(&receipt, key, prompt),
                        Err(error) => (
                            String::new(),
                            Err(format!(
                                "The agent's process is unknown, so the first message was not sent: {error:#}"
                            )),
                        ),
                    });
                }
                let target = receipt.target.clone();
                let (session, rest) = target.split_once(':').context("Invalid launch target")?;
                let (window, pane) = rest.split_once('.').context("Invalid launch target")?;
                let mut receipt = json!({
                    "target":target,
                    "tmux_session_id":session,
                    "window":window,
                    "pane":pane,
                    "project":args.project,
                    "provider":provider,
                    "launch_token":receipt.launch_token,
                    "server_key":receipt.server_key,
                    "placement":"managed",
                    "muted":muted,
                    "next":"Call list_agents after startup; human trust/setup prompts may require intervention",
                });
                if let Some((conversation, sent)) = prompted {
                    if !conversation.is_empty() {
                        receipt["conversation_key"] = json!(conversation);
                    }
                    match sent {
                        Ok(()) => receipt["prompted"] = json!(true),
                        Err(reason) => {
                            receipt["prompted"] = json!(false);
                            receipt["prompt_error"] = json!(reason);
                        }
                    }
                }
                if let Some((conversation, briefed)) = briefing {
                    receipt["manager"] = json!(true);
                    receipt["conversation_key"] = json!(conversation);
                    match briefed {
                        Ok(()) => receipt["briefed"] = json!(true),
                        Err(reason) => {
                            receipt["briefed"] = json!(false);
                            receipt["brief_error"] = json!(reason);
                        }
                    }
                }
                Ok(receipt)
            }
            "bind_session_profile" => {
                let args: BindSessionProfile = serde_json::from_value(arguments)?;
                args.session_profile.validate()?;
                let (_, agent) = self.resolve(&args.id)?;
                ensure!(
                    agent.provider == args.session_profile.provider.as_str()
                        && !agent.session_id.is_empty(),
                    "Binding requires an exact known conversation with the profile provider"
                );
                let identity = self
                    .agents
                    .get(&args.id)
                    .context("Unknown exact agent handle")?;
                let token = crate::session_profiles::process_marker(agent.pid, &identity.start)
                    .context("Agent was not launched with a capability profile")?;
                crate::session_profiles::verify_launch(
                    &identity.server,
                    &token,
                    &args.expected_server_key,
                    &args.expected_launch_token,
                )?;
                ensure!(
                    codex::process_start(agent.pid) == identity.start,
                    "Agent process changed during profile binding"
                );
                crate::session_profiles::bind(
                    agent.provider.as_str(),
                    &agent.session_id,
                    &token,
                    Some(&args.session_profile),
                )?;
                Ok(json!({"id":args.id,"bound":true}))
            }
            "list_history" => {
                let args: ListHistory = serde_json::from_value(arguments)?;
                let limit = args.limit.unwrap_or(256);
                ensure!((1..=2000).contains(&limit), "limit must be 1 to 2000");
                let (_, panes) = self.snapshot()?;
                let names = crate::names::owner();
                let mut entries = Vec::new();
                let master = self.master_project();
                let listed = match &args.conversation_key {
                    Some(key) => {
                        ensure!(
                            !key.is_empty() && key.len() <= 8192,
                            "conversation_key must be 1 to 8192 bytes"
                        );
                        let mut listed = history::refresh_conversation(&panes, &self.unplaced, key);
                        listed.truncate(limit);
                        listed
                    }
                    None => history::refresh(&panes, &self.unplaced, limit),
                };
                for mut entry in listed {
                    if master == Some(entry.project.as_str()) {
                        entry.title = MASTER.into();
                    }
                    let key = (entry.agent_key(), entry.session_id.clone());
                    let id = if let Some(id) = self.archive_ids.get(&key) {
                        id.clone()
                    } else {
                        self.next += 1;
                        let id = format!("history-{}-{}", self.namespace, self.next);
                        self.archive_ids.insert(key, id.clone());
                        id
                    };
                    let mut value = serde_json::to_value(&entry)?;
                    value["id"] = json!(id);
                    value["exited"] = json!(entry.exited);
                    value["starting"] = json!(
                        !entry.exited && codex::starting(entry.updated_ms, &entry.process_start)
                    );
                    value["resumed"] = json!(self.resumed.contains(&id));
                    let conversation = conversation_key(
                        &entry.boot,
                        &entry.provider,
                        entry.pid,
                        &entry.process_start,
                        &entry.session_id,
                    );
                    // The title is a name the owner gave the conversation.
                    value["named"] = json!(names.contains_key(&conversation));
                    value["conversation_key"] = json!(conversation);
                    value["process_key"] = json!(process_key(
                        &entry.boot,
                        &entry.provider,
                        entry.pid,
                        &entry.process_start,
                    ));
                    self.archives.insert(id, entry);
                    entries.push(value);
                }
                let teams = crate::teams::current();
                let mutes = crate::mutes::current();
                let kept = crate::kept::current();
                for value in &mut entries {
                    place(&teams, &mutes, &kept, value);
                }
                crate::auto_delete::mark(&mut entries, master);
                crate::project_file::mark(&mut entries);
                Ok(json!({"entries":entries}))
            }
            "teams" => {
                empty(&arguments)?;
                // Listing first names each new conversation in its team.
                self.call("list_agents", json!({}))?;
                let teams = crate::teams::current();
                Ok(
                    json!({"teams": teams.managers.iter().map(|(manager, team)| {
                    json!({"manager": manager, "members": team.members, "choices": team.choices})
                }).collect::<Vec<_>>()}),
                )
            }
            "team" => {
                let args: TeamOf = serde_json::from_value(arguments)?;
                let manager = match args.manager {
                    Some(key) => key,
                    None => self
                        .launcher()
                        .context("Name a manager; the caller is not an agent")?,
                };
                self.team(&manager)
            }
            // What a manager's agents run with: the owner's for any manager,
            // an agent's for its own team only.
            "set_team_choice" => {
                let args: SetTeamChoice = serde_json::from_value(arguments)?;
                let caller = self.launcher();
                let manager = match (args.manager, caller) {
                    (Some(manager), Some(caller)) => {
                        ensure!(
                            manager == caller,
                            "An agent sets only its own team's model and effort"
                        );
                        manager
                    }
                    (Some(manager), None) => manager,
                    (None, caller) => {
                        caller.context("Name a manager; the caller is not an agent")?
                    }
                };
                let provider = crate::harnesses::launchable(args.provider.as_deref())?;
                let choice = crate::harnesses::Choice {
                    model: args.model,
                    effort: args.effort,
                };
                crate::harnesses::arguments(provider, &choice)?;
                let choices = crate::teams::update(|teams| {
                    teams.set_choice(&manager, provider.as_str(), choice)?;
                    Ok(teams.managers[&manager].choices.clone())
                })?;
                Ok(json!({"manager": manager, "choices": choices}))
            }
            "assign_agents" => {
                let args: Assign = serde_json::from_value(arguments)?;
                let caller = self.launcher();
                let manager = match args.manager {
                    Some(key) => key,
                    None => caller
                        .clone()
                        .context("Name a manager; the caller is not an agent")?,
                };
                self.assign(&manager, &args.members, caller.as_deref())
            }
            "release_agents" => {
                let args: Release = serde_json::from_value(arguments)?;
                let caller = self.launcher();
                self.release(&args.agents, caller.as_deref())
            }
            "mute_agents" => {
                let args: Mute = serde_json::from_value(arguments)?;
                self.mute(&args.agents, args.muted)
            }
            // Who sent a prompt the scheduler submitted from its own process.
            "record_prompt" => {
                let args: RecordPrompt = serde_json::from_value(arguments)?;
                claimed_origin(&args.origin)?;
                ensure!(
                    args.text_hash.len() == 64
                        && args
                            .text_hash
                            .bytes()
                            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                        && !args.conversation_key.is_empty()
                        && args.conversation_key.len() <= 512,
                    "Invalid prompt record"
                );
                ensure!(
                    self.is_owner() || self.launcher().is_none(),
                    "An agent's prompts are its own"
                );
                let prompts = self
                    .prompts
                    .as_ref()
                    .context("Prompts are not tracked here")?;
                let id = prompts.lock().unwrap().record(
                    args.conversation_key,
                    args.text_hash,
                    args.origin,
                    chrono::Utc::now().timestamp_millis(),
                );
                Ok(json!({ "prompt": id }))
            }
            "delete_member" => {
                let args: DeleteMember = serde_json::from_value(arguments)?;
                self.delete_member(&args.agent)
            }
            "keep_agents" => {
                let args: Keep = serde_json::from_value(arguments)?;
                self.keep(&args.agents, args.kept)
            }
            "project_files" => {
                empty(&arguments)?;
                Ok(crate::project_file::listing())
            }
            "trust_project" | "start_declared" | "approve_project_item" => {
                // Not "no agent among the caller's ancestors": an agent escapes
                // its ancestry with a detached tmux window, setsid, or a timer.
                ensure!(
                    self.is_owner(),
                    "owner_only: only the owner trusts a project folder, approves what its file adds, or starts its agents, from the chooser or the Muxscope app"
                );
                let args: ProjectCall = serde_json::from_value(arguments)?;
                if name == "approve_project_item" {
                    let (Some(kind), Some(id)) = (args.kind.as_deref(), args.id.as_deref()) else {
                        bail!("approve_project_item takes {{folder, kind, id}}");
                    };
                    let shown = args.hash.as_deref().context(
                        "approve_project_item takes the hash of the file you were shown",
                    )?;
                    return crate::project_file::approve(
                        &args.folder,
                        kind,
                        id,
                        shown,
                        self.master_project(),
                    );
                }
                ensure!(args.kind.is_none(), "Only approve_project_item takes kind");
                match (name, args.trusted, args.id) {
                    ("trust_project", Some(trusted), None) => crate::project_file::set_trust(
                        &args.folder,
                        trusted,
                        args.hash.as_deref(),
                        self.master_project(),
                    ),
                    ("start_declared", None, Some(id)) => {
                        crate::project_file::start(&args.folder, &id)
                    }
                    _ => bail!(
                        "trust_project takes {{folder, trusted}}; start_declared {{folder, id}}"
                    ),
                }
            }
            // What the next auto-delete pass would delete, and why the rest
            // stay; deletes nothing.
            "auto_delete_plan" => {
                empty(&arguments)?;
                let (entries, master, _) = self.auto_delete_view()?;
                crate::auto_delete::plan(&entries, master, chrono::Utc::now().timestamp_millis())
            }
            // A manager's quiet turn, the calling agent's, needs the owner after all.
            "notify_reply" => {
                empty(&arguments)?;
                let caller = self
                    .launcher()
                    .context("Only an agent flags its own reply; the caller is not one")?;
                Ok(if crate::relay::flag(&caller) {
                    json!({"conversation_key": caller, "flagged": true})
                } else {
                    json!({"conversation_key": caller, "flagged": false, "rejected": true,
                        "reason": "No quiet turn of yours is running: replies to the owner's prompts reach them anyway"})
                })
            }
            "resume_agent" => {
                let args: Id = serde_json::from_value(arguments)?;
                ensure!(
                    !self.resumed.contains(&args.id),
                    "This history entry has already been resumed by this connection"
                );
                let entry = self
                    .archives
                    .get(&args.id)
                    .context("Unknown history handle; call list_history first")?
                    .clone();
                let (_, panes) = self.snapshot()?;
                // Every journal of the conversation's seven days, not only the
                // newest a listing reads, as its handle may have come from a
                // `conversation_key` listing.
                let key = crate::lifecycle::conversation(&entry);
                let current = history::refresh_conversation(&panes, &self.unplaced, &key)
                    .into_iter()
                    .find(|current| {
                        current.agent_key() == entry.agent_key()
                            && current.session_id == entry.session_id
                    })
                    .context("History entry no longer exists")?;
                ensure!(current.exited, "Conversation is already running");
                ensure!(
                    !panes
                        .iter()
                        .flat_map(|p| &p.agents)
                        .chain(self.unplaced.iter().map(|found| &found.agent))
                        .any(|agent| agent.provider == current.provider
                            && !current.session_id.is_empty()
                            && agent.session_id == current.session_id),
                    "Conversation is already running"
                );
                // A declared conversation is the owner's to start, as start_declared.
                let conversation = conversation_key(
                    &current.boot,
                    &current.provider,
                    current.pid,
                    &current.process_start,
                    &current.session_id,
                );
                let process = process_key(
                    &current.boot,
                    &current.provider,
                    current.pid,
                    &current.process_start,
                );
                let declared = if crate::project_file::is_declared(&conversation, &process) {
                    ensure!(
                        self.is_owner(),
                        "declared: its project's muxscope.toml runs it; the owner starts it from the chooser or the app (start_declared)"
                    );
                    crate::project_file::claim_owner_resume(&[&conversation, &process])?
                } else {
                    None
                };
                // Claim before dispatch, including errors whose launch outcome is unknown.
                self.resumed.insert(args.id);
                let receipt = self.host.restore(&current);
                if let Some(claim) = &declared {
                    let failed = receipt
                        .as_ref()
                        .err()
                        .map(|error| format!("the owner's resume may have started it ({error:#})"));
                    let _ = crate::project_file::settle_owner_resume(claim, failed);
                }
                let receipt = receipt?;
                Ok(
                    json!({"target":receipt.target,"server_key":receipt.server_key,
                    "launch_token":receipt.launch_token,"next":"Call list_agents after startup"}),
                )
            }
            "wait_for_agent" => {
                let args: Wait = serde_json::from_value(arguments)?;
                let seconds = args.timeout_seconds.unwrap_or(10);
                ensure!(seconds <= 30, "timeout_seconds must be between 0 and 30");
                let expected = self
                    .agents
                    .get(&args.id)
                    .context("Unknown agent handle; call list_agents first")?
                    .clone();
                let (_, initial) = self.resolve(&args.id)?;
                let deadline = Instant::now() + Duration::from_secs(seconds);
                loop {
                    let (pane, agent) = match self.resolve(&args.id) {
                        Ok(value) => value,
                        Err(error) => {
                            return Ok(
                                json!({"id":args.id,"unavailable":true,"changed":true,"timed_out":false,"detail":error.to_string()}),
                            );
                        }
                    };
                    let changed = agent.state != initial.state
                        || agent.updated_ms != initial.updated_ms
                        || agent.session_id != initial.session_id;
                    let reached = args.state.map_or(changed, |state| agent.state == state);
                    if reached || Instant::now() >= deadline {
                        return Ok(
                            json!({"agent":Self::describe(&args.id, pane.as_ref(), &agent, &expected),"changed":changed,"timed_out":!reached}),
                        );
                    }
                    thread::sleep(
                        Duration::from_millis(200)
                            .min(deadline.saturating_duration_since(Instant::now())),
                    );
                }
            }
            _ => bail!("Unknown tool: {name}"),
        }
    }
}

/// What a conversation key names, a live agent before a recorded
/// conversation: its provider, session, and transcript hint. The history is
/// read only when no live agent matches.
fn conversation_target<'a>(
    key: &str,
    mut live: impl Iterator<Item = &'a Agent>,
    live_hint: impl Fn(&Agent) -> Option<PathBuf>,
    recorded: impl FnOnce() -> Vec<history::Entry>,
) -> Option<(String, String, Option<PathBuf>)> {
    if let Some(agent) =
        live.find(|agent| crate::names::key(agent.provider, agent.pid, &agent.session_id) == key)
    {
        return Some((
            agent.provider.to_string(),
            agent.session_id.clone(),
            live_hint(agent),
        ));
    }
    recorded()
        .into_iter()
        .find(|entry| crate::lifecycle::conversation(entry) == key)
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
    // Status polling and hook heartbeats do not write them, and idle Claude
    // re-stamps its transcript's mtime, so only identity and length count.
    Ok(serialized_key(
        "idle-activity",
        &[
            &process_key(
                &identity.boot,
                identity.provider.as_str(),
                identity.pid,
                &identity.start,
            ),
            &identity.session_id,
            path.to_str().context("non-UTF8 transcript")?,
            &format!(
                "{}:{}:{}",
                metadata.dev(),
                metadata.ino(),
                activity_len(identity.provider, path, metadata.len())?
            ),
        ],
    ))
}

/// The transcript length through its last turn record. Idle Claude appends
/// untimed bookkeeping (artifact ledgers, titles, latches) that is not activity.
fn activity_len(provider: Provider, path: &Path, len: u64) -> Result<u64> {
    use std::io::{Read, Seek, SeekFrom};
    const SCAN: u64 = 1 << 20;
    if provider != Provider::Claude {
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

struct AgentProcess(muxscope_protocol::process::Pinned);

impl AgentProcess {
    fn pin(pid: u32) -> io::Result<Self> {
        muxscope_protocol::process::Pinned::pin(pid).map(Self)
    }

    fn terminate(&self) -> Result<()> {
        // SIGTERM targets only the pinned process, never the terminal's
        // process group. Do not retry even if the call reports an interruption.
        self.0
            .terminate()
            .context("Agent termination failed; outcome is uncertain, do not retry")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_commands_are_recognized_and_nothing_else() {
        for text in ["/exit", " /quit ", "/Q", "/exit now"] {
            assert!(quit_command(text), "{text}");
        }
        for text in ["exit", "/exits", "please /exit", "/compact"] {
            assert!(!quit_command(text), "{text}");
        }
    }

    #[test]
    fn a_key_names_one_conversation_and_listings_say_whether_it_is_muted() {
        let entries = json!([
            {"process_key": "p1", "conversation_key": "c1"},
            {"process_key": "p2", "conversation_key": "c2"},
            {"process_key": "p2", "conversation_key": "c3"},
        ]);
        assert_eq!(conversation_of("p1", &entries).unwrap().unwrap(), "c1");
        assert_eq!(conversation_of("c3", &entries).unwrap().unwrap(), "c3");
        assert!(
            conversation_of("p2", &entries).unwrap().is_err(),
            "two conversations"
        );
        assert!(conversation_of("absent", &entries).is_none());
        let mut teams = crate::teams::Teams::default();
        teams.assign("c1", &["c2".to_owned()]).unwrap();
        let mutes = crate::mutes::Mutes::from(["p2".to_owned()]);
        let kept = crate::kept::Kept::from(["c1".to_owned()]);
        let mut member = json!({"process_key": "p2", "conversation_key": "c2"});
        place(&teams, &mutes, &kept, &mut member);
        assert_eq!(member["muted"], true);
        assert_eq!(member["kept"], false);
        assert_eq!(member["managed_by"], "c1");
        let mut manager = json!({"process_key": "p1", "conversation_key": "c1"});
        place(&teams, &mutes, &kept, &mut manager);
        assert_eq!(manager["muted"], false);
        assert_eq!(manager["kept"], true);
        assert_eq!(manager["manager"], true);
    }

    #[test]
    fn only_claude_takes_a_one_line_launch_name() {
        assert!(name_arguments(Provider::Codex, None).unwrap().is_empty());
        assert_eq!(
            name_arguments(Provider::Claude, Some("Gym refund")).unwrap(),
            ["--name", "Gym refund"]
        );
        assert!(name_arguments(Provider::Omp, Some("Gym refund")).is_err());
        let long = "x".repeat(MAX_AGENT_NAME + 1);
        for bad in ["", " padded", "two\nlines", long.as_str()] {
            assert!(
                name_arguments(Provider::Claude, Some(bad)).is_err(),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn idle_activity_revision_tracks_transcript_and_exact_conversation() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join("transcript.jsonl");
        fs::write(&path, b"session\n").unwrap();
        let mut identity = Identity {
            boot: "boot".into(),
            server: "/tmp/socket,1,2,boot".into(),
            pane: "%1".into(),
            pane_pid: 1,
            pane_start: "2".into(),
            pid: 3,
            start: "4".into(),
            provider: Provider::Omp,
            session_id: "conversation".into(),
            executable: "/bin/omp".into(),
        };
        let first = idle_activity_key(&identity, &path).unwrap();
        // Reading/polling the transcript must not extend grace.
        fs::read(&path).unwrap();
        assert_eq!(first, idle_activity_key(&identity, &path).unwrap());
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() + Duration::from_secs(60))
            .unwrap();
        assert_eq!(first, idle_activity_key(&identity, &path).unwrap());
        fs::write(&path, b"session\nuser turn\n").unwrap();
        let activity = idle_activity_key(&identity, &path).unwrap();
        assert_ne!(first, activity);
        identity.start = "5".into();
        assert_ne!(activity, idle_activity_key(&identity, &path).unwrap());
        identity.start = "4".into();
        identity.session_id = "another".into();
        assert_ne!(activity, idle_activity_key(&identity, &path).unwrap());
        assert!(idle_activity_key(&identity, dir.path()).is_err());
        assert!(idle_activity_key(&identity, &dir.path().join("missing")).is_err());
    }

    #[test]
    fn idle_claude_bookkeeping_records_are_not_activity() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join("transcript.jsonl");
        let turn = "{\"type\":\"assistant\",\"timestamp\":\"2026-10-22T08:06:13Z\"}\n";
        fs::write(&path, turn).unwrap();
        let identity = Identity {
            boot: "boot".into(),
            server: String::new(),
            pane: "%1".into(),
            pane_pid: 1,
            pane_start: "2".into(),
            pid: 3,
            start: "4".into(),
            provider: Provider::Claude,
            session_id: "conversation".into(),
            executable: "/bin/claude".into(),
        };
        let idle = idle_activity_key(&identity, &path).unwrap();
        // Idle Claude appends untimed ledgers, titles, and latches.
        let ledger = "{\"type\":\"artifact-autoreact-ledger\",\"v\":1}\n";
        fs::write(&path, format!("{turn}{ledger}{ledger}")).unwrap();
        assert_eq!(idle, idle_activity_key(&identity, &path).unwrap());
        // A partly written record may be a turn.
        fs::write(&path, format!("{turn}{ledger}{{\"type\"")).unwrap();
        assert_ne!(idle, idle_activity_key(&identity, &path).unwrap());
        let next = "{\"type\":\"user\",\"timestamp\":\"2026-10-23T08:00:00Z\"}\n";
        fs::write(&path, format!("{turn}{ledger}{next}")).unwrap();
        assert_ne!(idle, idle_activity_key(&identity, &path).unwrap());
    }

    fn scan_at(at: std::time::Instant, server: &str) -> Arc<Scan> {
        Arc::new(Scan {
            at,
            server: server.into(),
            panes: Vec::new(),
            unplaced: Vec::new(),
            processes: Arc::new(HashMap::new()),
        })
    }

    #[test]
    fn reads_reuse_the_workers_newest_scan_while_it_is_recent() {
        let dir = crate::test_support::tempdir().unwrap();
        let host = crate::host::open(Some(dir.path().join("no-tmux"))).unwrap();
        let shared = SharedScan::default();
        let mut reader = Control::new(host.clone()).sharing_scans(shared.clone());
        let mut watcher = Control::new(host).publishing_scans(shared.clone());
        let now = std::time::Instant::now() - std::time::Duration::from_millis(100);
        // An older scan never replaces a newer one.
        shared.offer(&scan_at(now, "new"));
        shared.offer(&scan_at(now - std::time::Duration::from_millis(50), "old"));
        assert_eq!(reader.recent_scan(RECENT_SCAN).unwrap().server, "new");
        // The watcher offers its scans but always scans afresh.
        assert!(watcher.recent_scan(RECENT_SCAN).is_none());
        // Inside a read's scope the scope's scan stays.
        reader.scope = Some(now);
        shared.offer(&scan_at(now + std::time::Duration::from_millis(1), "newer"));
        assert_eq!(reader.recent_scan(RECENT_SCAN).unwrap().server, "new");
        reader.scope = None;
        assert_eq!(reader.recent_scan(RECENT_SCAN).unwrap().server, "newer");
        // Forgetting refuses every scan taken before it.
        reader.forget_scan();
        assert!(reader.recent_scan(RECENT_SCAN).is_none());
        // Too old to reuse.
        let old = now - RECENT_SCAN - std::time::Duration::from_millis(10);
        let mut late = Control::new(crate::host::open(Some(dir.path().join("no-tmux"))).unwrap())
            .sharing_scans(SharedScan::default());
        late.shared.as_ref().unwrap().offer(&scan_at(old, "stale"));
        assert!(late.recent_scan(RECENT_SCAN).is_none());
    }

    fn plugin_control(supervised: bool) -> (tempfile::TempDir, Control) {
        let dir = crate::test_support::tempdir().unwrap();
        let host = crate::host::open(Some(dir.path().join("no-tmux"))).unwrap();
        (dir, Control::new(host).supervised(move || supervised))
    }

    #[test]
    fn a_prompt_to_a_machine_carries_the_origin_the_host_decided() {
        let (_dir, mut control) = plugin_control(false);
        for claim in [
            json!({"kind": "agent", "conversation_key": "someone"}),
            json!({"kind": "owner"}),
            json!({"kind": "worker"}),
        ] {
            assert!(
                control.origin_for_machine(Some(claim.clone())).is_err(),
                "{claim}"
            );
        }
        let schedule = control
            .origin_for_machine(Some(json!({"kind": "schedule", "name": "daily"})))
            .unwrap();
        assert_eq!(schedule["kind"], "schedule");
        assert_eq!(control.origin_for_machine(None).unwrap()["kind"], "owner");
    }

    #[test]
    fn only_a_schedule_or_dictation_says_it_sent_a_prompt_for_the_owner() {
        use crate::prompts::{Origin, OriginKind};
        assert!(claimed_origin(&Origin::of(OriginKind::Schedule, Some("daily".into()))).is_ok());
        assert!(claimed_origin(&Origin::of(OriginKind::Dictation, None)).is_ok());
        for kind in [OriginKind::Owner, OriginKind::Agent, OriginKind::Worker] {
            assert!(claimed_origin(&Origin::of(kind, None)).is_err(), "{kind:?}");
        }
        let mut posing = Origin::of(OriginKind::Schedule, None);
        posing.conversation_key = Some("someone".into());
        assert!(claimed_origin(&posing).is_err());
        assert!(claimed_origin(&Origin::of(OriginKind::Schedule, Some("a\nb".into()))).is_err());
        // send_message refuses a false claim before anything is sent.
        let (_dir, mut control) = plugin_control(true);
        let error = control
            .call(
                "send_message",
                json!({"id":"agent-1","text":"hi","origin":{"kind":"worker"}}),
            )
            .unwrap_err();
        assert!(error.to_string().contains("origin"), "{error:#}");
    }

    #[test]
    fn a_prompt_record_names_its_conversation_hash_and_origin() {
        let (_dir, control) = plugin_control(true);
        let prompts =
            std::sync::Arc::new(std::sync::Mutex::new(crate::prompts::Prompts::default()));
        let mut control = control.prompts(prompts.clone());
        let hash = muxscope_protocol::reference::prompt_hash("Daily run");
        let origin = json!({"kind":"schedule","name":"daily"});
        control
            .call(
                "record_prompt",
                json!({"conversation_key":"conversation","text_hash":hash,"origin":origin}),
            )
            .unwrap();
        let list = prompts.lock().unwrap().list();
        assert_eq!(list[0]["origin"], origin);
        assert_eq!(list[0]["text_hash"], hash);
        for wrong in [
            json!({"conversation_key":"conversation","text_hash":"abc","origin":origin}),
            json!({"conversation_key":"","text_hash":hash,"origin":origin}),
            json!({"conversation_key":"conversation","text_hash":hash,"origin":{"kind":"agent"}}),
        ] {
            assert!(control.call("record_prompt", wrong).is_err());
        }
        assert_eq!(prompts.lock().unwrap().list().len(), 1);
    }

    #[test]
    fn plugin_state_methods_require_a_supervised_caller() {
        let (_dir, mut control) = plugin_control(false);
        for (name, arguments) in [
            ("deletions_list", json!({})),
            (
                "deletions_transition",
                json!({"id":"1-2-3","expected":"prepared","next":"ready"}),
            ),
            ("deletions_recover_prepared", json!({"id":"1-2-3"})),
            ("hub_projection", json!({})),
            (
                "hub_task_mutate",
                json!({"mutation_id":"m","patch":{"title":"x","scheduled":null,"deadline":null}}),
            ),
            (
                "hub_reminder_status",
                json!({"provider":"omp","session_id":"s","key":"k"}),
            ),
            ("hub_validate_reminder_eligibility", json!({"key":"k"})),
            (
                "hub_mark_reminders",
                json!({"keys":["k"],"status":"delivered"}),
            ),
        ] {
            let error = control.call(name, arguments).unwrap_err().to_string();
            assert!(error.contains("supervised"), "{name}: {error}");
        }
    }

    #[test]
    fn history_deletion_is_for_owners_and_one_exited_conversation() {
        let dir = crate::test_support::tempdir().unwrap();
        let host = crate::host::open(Some(dir.path().join("no-tmux"))).unwrap();
        let mut stranger = Control::new(host);
        let empty = crate::deletion::Deletion {
            targets: Vec::new(),
            panes: Vec::new(),
            entries: Vec::new(),
            server: String::new(),
            scopes: Vec::new(),
            scoped_members: Vec::new(),
            places: Vec::new(),
        };
        for (name, arguments) in [
            ("plan_history_deletion", json!({"id":"history-1"})),
            ("delete_history", json!({"plan":empty})),
        ] {
            let error = stranger.call(name, arguments).unwrap_err().to_string();
            assert!(error.contains("only available"), "{name}: {error}");
        }
        let (_dir, mut control) = plugin_control(true);
        let error = control
            .call("plan_history_deletion", json!({"id":"history-1"}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("call list_history first"), "{error}");
        // Nothing but one conversation: no terminals, and never none or several.
        let mut closing = empty.clone();
        closing.targets.push((
            crate::deletion::Kind::Pane,
            TerminalRef {
                server: "s".into(),
                target: "$1:@1.%1".into(),
            },
        ));
        for plan in [empty, closing] {
            let error = control
                .call("delete_history", json!({ "plan": plan }))
                .unwrap_err()
                .to_string();
            assert!(error.contains("one exited conversation"), "{error}");
        }
        assert!(
            control
                .call("delete_history", json!({"plan":{}, "id":"history-1"}))
                .is_err()
        );
    }

    #[test]
    fn deletion_transitions_validate_before_touching_the_journal() {
        let (_dir, mut control) = plugin_control(true);
        for arguments in [
            json!({"id":"../x","expected":"prepared","next":"ready"}),
            json!({"id":"1-2-3","expected":"deleted","next":"ready"}),
            json!({"id":"1-2-3","expected":"prepared","next":"deleted"}),
            json!({"id":"1-2-3","expected":"prepared","next":"ready","directory":"/tmp"}),
            json!({"id":"1-2-3","expected":"unknown","next":"ready"}),
        ] {
            assert!(
                control.call("deletions_transition", arguments).is_err(),
                "transition accepted"
            );
        }
        assert!(control.call("deletions_list", json!({"x":1})).is_err());
        assert!(
            control
                .call("deletions_recover_prepared", json!({"request":{}}))
                .is_err()
        );
    }

    #[test]
    fn final_reads_and_replacement_checks_validate_their_arguments() {
        let (dir, mut control) = plugin_control(false);
        let reference = json!({
            "provider":"omp","session_id":"s","conversation":"c",
            "path":dir.path().join("missing.jsonl"),"record_id":"r",
            "digest":"0".repeat(64),"offset":0,"device":0,"inode":0
        });
        let error = control
            .call("read_final", json!({"reference":reference}))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("Exact final transcript is unavailable"),
            "{error}"
        );
        let mut invalid = reference.clone();
        invalid["provider"] = json!("gemini");
        assert_eq!(
            control
                .call("read_final", json!({"reference":invalid}))
                .unwrap_err()
                .to_string(),
            "Unsupported final provider"
        );
        assert!(control.call("read_final", json!({})).is_err());
        assert_eq!(
            control
                .call(
                    "process_replaced",
                    json!({"previous":"not a key","current":"not a key"})
                )
                .unwrap(),
            json!({"replaced":false})
        );
        assert!(
            control
                .call("process_replaced", json!({"previous":"only"}))
                .is_err()
        );
        // Proven gone: a process of another boot, or a machine's whose project
        // is no longer recorded; never a key it cannot read.
        let earlier = muxscope_protocol::process_key(
            "00000000-0000-0000-0000-000000000000",
            "claude",
            1,
            "1",
        );
        assert_eq!(
            control
                .call("process_gone", json!({"process_key": earlier}))
                .unwrap(),
            json!({"gone": true, "project_removed": false})
        );
        let own = muxscope_protocol::process_key(
            muxscope_ui_common::process::boot_id(),
            "claude",
            std::process::id(),
            &crate::codex::process_start(std::process::id()),
        );
        assert_eq!(
            control
                .call("process_gone", json!({"process_key": own}))
                .unwrap(),
            json!({"gone": false, "project_removed": false})
        );
        let machine = muxscope_protocol::machine_key("muxscope-test-removed", &earlier).unwrap();
        assert_eq!(
            control
                .call("process_gone", json!({"process_key": machine}))
                .unwrap(),
            json!({"gone": true, "project_removed": true})
        );
        assert_eq!(
            control
                .call("process_gone", json!({"process_key": "not a key"}))
                .unwrap(),
            json!({"gone": false, "project_removed": false})
        );
    }

    #[test]
    fn replacement_recovery_requires_exact_live_and_exited_process_evidence() {
        let boot = muxscope_ui_common::process::boot_id();
        let pid = std::process::id();
        let start = codex::process_start(pid);
        let current = process_key(boot, "omp", pid, &start);
        let replaced = process_key(boot, "omp", pid, "1");
        assert!(replaced_process_exited(&replaced, &current));
        let other_boot = "00000000-0000-0000-0000-000000000000";
        assert!(replaced_process_exited(
            &process_key(other_boot, "omp", pid, &start),
            &current
        ));
        for invalid in [
            current.clone(),
            "muxscope:process:v1/999999:missing".into(),
            process_key("invalid-boot", "omp", pid, "1"),
            process_key(boot, "codex", pid, "1"),
            process_key(boot, "omp", pid, &format!("0{start}")),
            process_key(boot, "omp", pid, &format!("+{start}")),
            serialized_key("process", &[boot, "omp", &format!("0{pid}"), &start]),
        ] {
            assert!(!replaced_process_exited(&invalid, &current), "{invalid}");
        }
        assert!(!replaced_process_exited(
            &replaced,
            &process_key(boot, "omp", pid, "2")
        ));
        assert!(!replaced_process_exited(
            &replaced,
            &process_key(other_boot, "omp", pid, &start)
        ));
    }

    #[test]
    fn a_handle_whose_process_exec_d_since_it_was_listed_is_stale() {
        let (_dir, mut control) = plugin_control(false);
        let pid = std::process::id();
        // As listed while a wrapper ran, before it exec'd the provider: the
        // same pid and start, another executable.
        let id = control.handle(Identity {
            boot: muxscope_ui_common::process::boot_id().to_owned(),
            server: String::new(),
            pane: String::new(),
            pane_pid: 0,
            pane_start: String::new(),
            pid,
            start: codex::process_start(pid),
            provider: Provider::Omp,
            session_id: String::new(),
            executable: "/usr/bin/python3".into(),
        });
        let error = control
            .call(
                "read_agent",
                json!({"id": id, "lines": 1, "check_input": true}),
            )
            .unwrap_err();
        assert!(error.downcast_ref::<Stale>().is_some(), "{error:#}");
    }

    #[test]
    fn agent_info_reads_an_exact_listed_conversation() {
        let (dir, mut control) = plugin_control(false);
        let rollout = crate::providers::info::tests::codex_rollout(
            dir.path(),
            &[json!({"type":"turn_context","payload":{"model":"gpt-6-astra","effort":"high"}})],
        );
        let mut entry = crate::providers::sessions::tests::exited_entry(dir.path());
        entry.session_id = crate::providers::info::tests::codex_id().into();
        entry.session_file = rollout.to_string_lossy().into_owned();
        let key = crate::lifecycle::conversation(&entry);
        control.archives.insert("history-1".into(), entry);
        let info = control
            .call("agent_info", json!({"id":"history-1"}))
            .unwrap();
        assert_eq!(info["provider"], "codex");
        assert_eq!(info["id"], "history-1");
        assert_eq!(info["conversation_key"], key);
        assert_eq!(info["model"]["id"], "gpt-6-astra");
        assert_eq!(info["model"]["effort"], "high");
        assert!(info["context"].is_null() && info["session"].is_null());
        assert_eq!(
            control.transcript_paths["history-1"],
            fs::canonicalize(&rollout).unwrap()
        );
        for arguments in [
            json!({}),
            json!({"id":"history-1","conversation_key":key}),
            json!({"id":"history-1","lines":1}),
            json!({"id":"unknown"}),
        ] {
            assert!(
                control.call("agent_info", arguments.clone()).is_err(),
                "{arguments}"
            );
        }
    }

    #[test]
    fn agent_commands_lists_a_recorded_conversations_provider_commands() {
        let (dir, mut control) = plugin_control(false);
        let mut entry = crate::providers::sessions::tests::exited_entry(dir.path());
        entry.session_id = crate::providers::info::tests::codex_id().into();
        let key = crate::lifecycle::conversation(&entry);
        control.archives.insert("history-1".into(), entry);
        let listed = control
            .call("agent_commands", json!({"id":"history-1"}))
            .unwrap();
        assert_eq!(listed["provider"], "codex");
        assert_eq!(listed["id"], "history-1");
        assert_eq!(listed["conversation_key"], key);
        assert_eq!(listed["live"], false);
        let commands = listed["commands"].as_array().unwrap();
        let compact = commands
            .iter()
            .find(|command| command["name"] == "compact")
            .unwrap();
        assert_eq!(compact["source"], "builtin");
        assert!(compact["hint"].is_null() && compact["description"].is_string());
        assert!(!commands.iter().any(|command| command["name"] == "model"));
        for arguments in [
            json!({}),
            json!({"id":"history-1","conversation_key":key}),
            json!({"id":"history-1","lines":1}),
            json!({"id":"unknown"}),
        ] {
            assert!(
                control.call("agent_commands", arguments.clone()).is_err(),
                "{arguments}"
            );
        }
    }

    #[test]
    fn conversation_keys_name_live_agents_before_recorded_conversations() {
        let dir = crate::test_support::tempdir().unwrap();
        let live = Agent {
            provider: Provider::Claude,
            title: String::new(),
            pid: u32::MAX,
            session_id: crate::providers::sessions::tests::CLAUDE_ID.into(),
            state: State::Idle,
            question_pending: false,
            detail: String::new(),
            updated_ms: 0,
            source: String::new(),
            cwd: String::new(),
        };
        let mut recorded = crate::providers::sessions::tests::exited_entry(dir.path());
        recorded.session_file = "/saved/rollout.jsonl".into();
        let live_key = crate::names::key(live.provider, live.pid, &live.session_id);
        let hint = |_: &Agent| Some(PathBuf::from("/live/transcript.jsonl"));
        assert_eq!(
            conversation_target(&live_key, [&live].into_iter(), hint, || {
                panic!("history is read only when no live agent matches")
            }),
            Some((
                "claude".into(),
                live.session_id.clone(),
                Some("/live/transcript.jsonl".into())
            ))
        );
        let recorded_key = crate::lifecycle::conversation(&recorded);
        assert_eq!(
            conversation_target(&recorded_key, [&live].into_iter(), hint, || vec![
                recorded.clone()
            ]),
            Some((
                "codex".into(),
                "thread-123".into(),
                Some("/saved/rollout.jsonl".into())
            ))
        );
        assert!(
            conversation_target("unknown", [&live].into_iter(), hint, || vec![recorded]).is_none()
        );
    }

    #[test]
    fn conversation_keys_follow_the_session_not_the_process_or_terminal() {
        let before = conversation_key("boot-a", "omp", 20, "30", "thread");
        assert_eq!(
            before,
            conversation_key("boot-b", "omp", 50, "60", "thread")
        );
        assert_ne!(
            before,
            conversation_key("boot-b", "codex", 50, "60", "thread")
        );
        assert_ne!(before, conversation_key("boot-b", "omp", 50, "60", "other"));
    }

    #[test]
    fn process_keys_distinguish_restarts_and_supply_the_missing_session_fallback() {
        let process = process_key("boot-a", "omp", 20, "30");
        assert_eq!(process, conversation_key("boot-a", "omp", 20, "30", ""));
        assert_ne!(process, process_key("boot-a", "omp", 20, "31"));
        assert_ne!(process, process_key("boot-b", "omp", 20, "30"));
        assert_ne!(
            process,
            conversation_key("boot-a", "omp", 20, "30", "thread")
        );
    }
}
