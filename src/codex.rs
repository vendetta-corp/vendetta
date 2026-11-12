//! Agent discovery from `/proc`, placement into panes, logical projects, transcript fallback, and shared live ranking.

use crate::host::Pane;
use crate::providers::detect::{is_omp_service, is_runtime, process_provider};
use muxscope_protocol::Provider;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub use muxscope_protocol::State;
pub use muxscope_ui_common::process::process_start;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Agent {
    pub provider: Provider,
    pub title: String,
    pub pid: u32,
    pub session_id: String,
    pub state: State,
    pub question_pending: bool,
    pub detail: String,
    pub updated_ms: i64,
    pub source: String,
    pub cwd: String,
}

/// How long after its process started an agent whose provider has said
/// nothing yet counts as starting rather than unknown.
const STARTING_MS: i64 = 5 * 60 * 1000;

/// Whether an agent is still starting: its provider has reported nothing
/// since its process started, at most a few minutes ago.
pub fn starting(updated_ms: i64, process_start: &str) -> bool {
    updated_ms == 0
        && muxscope_protocol::process::started_ms(process_start)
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
    fn key<'a>(item: &'a RankedAgent<'_>) -> muxscope_ui_common::rank::Key<'a> {
        muxscope_ui_common::rank::Key {
            state: item.agent.state,
            updated_ms: item.agent.updated_ms,
            pid: item.agent.pid,
            session: &item.pane.session,
        }
    }
    items.sort_by(|a, b| muxscope_ui_common::rank::compare(&key(a), &key(b)));
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert((item.agent.provider, item.agent.pid)));
    items.truncate(count);
    items
}

#[derive(Clone, Debug, Default)]
pub struct Signal {
    pub state: State,
    pub question_pending: bool,
    pub detail: String,
    pub updated_ms: i64,
    pending_input: Option<String>,
}

impl Signal {
    pub fn event(&mut self, value: &Value) {
        let p = &value["payload"];
        let kind = p["type"].as_str().unwrap_or_default();
        let mut next = None;
        let mut question_pending = false;
        match value["type"].as_str().unwrap_or_default() {
            "event_msg" => match kind {
                "task_started" | "user_message" => {
                    self.pending_input = None;
                    next = Some((State::Running, "Working".into()));
                }
                "task_complete" | "task_completed" => {
                    self.pending_input = None;
                    next = Some((State::Input, "Turn complete · ready for you".into()));
                }
                "turn_aborted" => {
                    self.pending_input = None;
                    next = Some((State::Idle, "Interrupted".into()));
                }
                "request_user_input" => {
                    question_pending = true;
                    next = Some((State::Input, "Question needs an answer".into()))
                }
                "exec_approval_request" | "apply_patch_approval_request" => {
                    next = Some((State::Approval, "Permission requested".into()))
                }
                _ => {}
            },
            "response_item" => match kind {
                "function_call" | "custom_tool_call" => {
                    let name = p["name"].as_str().unwrap_or("tool");
                    let input = p["input"]
                        .as_str()
                        .or_else(|| p["arguments"].as_str())
                        .unwrap_or_default();
                    if name.contains("request_user_input")
                        || input.contains("functions.request_user_input")
                    {
                        self.pending_input = p["call_id"].as_str().map(String::from);
                        question_pending = true;
                        next = Some((State::Input, "Question needs an answer".into()));
                    } else {
                        next = Some((State::Running, format!("Tool: {name}")));
                    }
                }
                "function_call_output" | "custom_tool_call_output" => {
                    if self.pending_input.as_deref() == p["call_id"].as_str() {
                        self.pending_input = None;
                    }
                    if self.pending_input.is_none() {
                        next = Some((State::Running, "Working".into()));
                    }
                }
                "reasoning" if self.pending_input.is_none() => {
                    next = Some((State::Running, "Thinking".into()));
                }
                _ => {}
            },
            _ => {}
        }
        if let Some((state, detail)) = next {
            self.state = state;
            self.question_pending = question_pending;
            self.detail = detail;
            self.updated_ms = value["timestamp"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|t| t.timestamp_millis())
                .unwrap_or(self.updated_ms);
        }
    }
}

#[derive(Default)]
struct Transcript {
    offset: u64,
    partial: Vec<u8>,
    signal: Signal,
    session_id: String,
    root: bool,
}

impl Transcript {
    fn read(&mut self, path: &Path) -> std::io::Result<()> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        if self.offset == 0 || len < self.offset {
            *self = Self::default();
            // Read metadata separately even if the tail starts mid-turn.
            let mut header = Vec::new();
            BufReader::new((&mut file).take(2 * 1024 * 1024)).read_until(b'\n', &mut header)?;
            if let Ok(value) = serde_json::from_slice::<Value>(&header) {
                self.session_id = value["payload"]["id"].as_str().unwrap_or_default().into();
                self.root = value["payload"]["source"]
                    .as_str()
                    .is_some_and(|s| matches!(s, "cli" | "exec"));
            }
            self.offset = len.saturating_sub(2 * 1024 * 1024);
            if self.offset > 0 {
                file.seek(SeekFrom::Start(self.offset))?;
                // Discard the first incomplete line below.
                self.partial.push(0);
            }
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = Vec::new();
        file.take(8 * 1024 * 1024).read_to_end(&mut bytes)?;
        self.offset += bytes.len() as u64;
        self.partial.extend(bytes);
        let mut consumed = 0;
        for (i, byte) in self.partial.iter().enumerate() {
            if *byte == b'\n' {
                if let Ok(value) = serde_json::from_slice::<Value>(&self.partial[consumed..i]) {
                    self.signal.event(&value);
                }
                consumed = i + 1;
            }
        }
        self.partial.drain(..consumed);
        if self.partial.len() > 16 * 1024 * 1024 {
            self.partial.clear();
            self.partial.push(0);
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Monitor {
    transcripts: HashMap<PathBuf, Transcript>,
    titles: HashMap<PathBuf, crate::titles::Titles>,
    /// The process table of the last discovery.
    processes: std::sync::Arc<HashMap<u32, (u32, String)>>,
}

/// Parent and command name of every process, read from /proc in-process:
/// spawning `ps` for this dominated the worker's CPU.
use muxscope_protocol::INTERNAL_ENV;

/// Whether a process's environment carries [`INTERNAL_ENV`]=1, inherited by
/// its children.
fn internal(environment: &[u8]) -> bool {
    let marker = format!("{INTERNAL_ENV}=1");
    environment
        .split(|byte| *byte == 0)
        .any(|entry| entry == marker.as_bytes())
}

/// Whether a process's environment names another Muxscope state directory
/// than this one, as an owned test's does: its hooks report to another worker.
fn elsewhere(environment: &[u8], state: &Path) -> bool {
    muxscope_protocol::state_directory_of(environment).is_some_and(|theirs| theirs != state)
}

pub fn processes() -> HashMap<u32, (u32, String)> {
    muxscope_protocol::process::table()
}

pub fn ancestor(mut pid: u32, processes: &HashMap<u32, (u32, String)>, name: &str) -> Option<u32> {
    for _ in 0..128 {
        let (parent, command) = processes.get(&pid)?;
        if command == name {
            return Some(pid);
        }
        if *parent == pid {
            break;
        }
        pid = *parent;
    }
    None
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
    /// Reports to another Muxscope's state directory; see [`elsewhere`].
    elsewhere: bool,
    conversation_title: Option<String>,
}

impl Discovered {
    /// An agent the worker listed outside every tmux pane, for display.
    pub(crate) fn listed(agent: Agent) -> Self {
        Self {
            agent,
            ancestry: Vec::new(),
            terminal: true,
            multiplexed: false,
            elsewhere: false,
            conversation_title: None,
        }
    }
}

#[cfg(test)]
impl Discovered {
    /// An agent in a terminal of its own, outside every tmux server.
    pub fn outside_tmux(agent: Agent) -> Self {
        Self {
            ancestry: vec![agent.pid],
            agent,
            terminal: true,
            multiplexed: false,
            elsewhere: false,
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

/// The logical project of a directory: its git root's name, else its own.
pub fn project(cwd: &str) -> String {
    let path = Path::new(cwd);
    path.ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_owned()
}

/// An agent started by another agent's tool, such as `claude -p` from a Bash
/// call, belongs to that agent's turn: it is never an agent of its own.
fn without_nested(discovered: Vec<Discovered>) -> Vec<Discovered> {
    let pids: HashSet<u32> = discovered.iter().map(|found| found.agent.pid).collect();
    discovered
        .into_iter()
        .filter(|found| !found.ancestry.iter().skip(1).any(|pid| pids.contains(pid)))
        .collect()
}

/// Attach agents to the nearest pane in their ancestry, titled from the
/// terminal. Agents outside every pane come back if they have a terminal of
/// their own; one inside another tmux server belongs to that server, and one
/// that reports to another state directory to that directory's worker.
pub fn place(discovered: Vec<Discovered>, panes: &mut [Pane]) -> Vec<Discovered> {
    let by_pid: HashMap<_, _> = panes.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
    let mut unplaced = Vec::new();
    for mut found in discovered {
        let Some(&index) = found.ancestry.iter().find_map(|pid| by_pid.get(pid)) else {
            if found.terminal && !found.multiplexed && !found.elsewhere {
                unplaced.push(found);
            }
            continue;
        };
        let pane = &mut panes[index];
        let terminal = crate::titles::terminal(&pane.title);
        found.agent.title = match found.agent.provider {
            Provider::Codex => crate::titles::choose(
                terminal,
                found.conversation_title.as_deref(),
                pane.project(),
                &pane.cwd,
            ),
            Provider::Omp => crate::titles::omp(terminal),
            Provider::Claude => crate::titles::claude(terminal),
            _ => terminal.trim().to_owned(),
        };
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
        for pane in panes.iter_mut() {
            // A conversation Muxscope resumed is known before its provider
            // reports it, from the launch that resumed it in this pane.
            for agent in &mut pane.agents {
                if agent.session_id.is_empty()
                    && agent.pid == pane.pid
                    && let Some(id) = crate::launch::resumed_session(
                        &pane.server,
                        agent.provider,
                        pane.pid,
                        &process_start(pane.pid),
                    )
                {
                    agent.session_id = id;
                }
            }
        }
        let names = crate::names::current();
        if !names.is_empty() {
            let placed = panes.iter_mut().flat_map(|pane| pane.agents.iter_mut());
            for agent in placed.chain(unplaced.iter_mut().map(|found| &mut found.agent)) {
                let key = crate::names::key(agent.provider, agent.pid, &agent.session_id);
                if let Some(name) = names.get(&key) {
                    agent.title.clone_from(name);
                }
            }
        }
        unplaced
    }

    /// Every agent process of this user, wherever it runs.
    pub fn discover(&mut self) -> Vec<Discovered> {
        without_nested(self.all_agents())
    }

    /// Every agent process, including those another agent started.
    fn all_agents(&mut self) -> Vec<Discovered> {
        let processes = processes();
        let uid = Some(muxscope_protocol::process::uid());
        let hooks = crate::hooks::load();
        let state = muxscope_protocol::state_directory();
        let default_index = std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".codex")
            })
            .join("session_index.jsonl");
        let mut used = Vec::new();
        let mut used_indexes = HashSet::new();
        let mut discovered = Vec::new();
        for (&pid, (_, name)) in &processes {
            if Provider::parse(name).is_none() && !is_runtime(name) && !hooks.contains_key(&pid) {
                continue;
            }
            if uid.is_none() || muxscope_protocol::process::owner(pid) != uid {
                continue;
            }
            // A container's processes are the owner's too, with their own
            // PIDs: its worker lists them, never this one.
            if !muxscope_protocol::process::same_pid_namespace(pid) {
                continue;
            }
            let start = process_start(pid);
            if start.is_empty() {
                continue;
            }
            let command_line = if is_runtime(name) || name == "omp" {
                muxscope_protocol::process::command_line(pid).unwrap_or_default()
            } else {
                Vec::new()
            };
            let detected = process_provider(name, &command_line);
            // Exclude services before hook fallback: old hook records must not
            // turn an explicitly non-conversational OMP process into an agent.
            if name == "omp" && detected.is_none() {
                continue;
            }
            let hook = hooks
                .get(&pid)
                .into_iter()
                .flatten()
                .filter(|hook| {
                    hook.pid == pid
                        && hook.process_start == start
                        && Provider::parse(&hook.provider).is_some()
                        && detected.is_none_or(|provider| hook.provider == provider)
                })
                .max_by_key(|hook| hook.updated_ms);
            let Some(provider) =
                detected.or_else(|| hook.and_then(|hook| Provider::parse(&hook.provider)))
            else {
                continue;
            };
            if name != "omp" && provider == Provider::Omp && is_omp_service(&command_line) {
                continue;
            }
            // Bounded: an environment larger than this is not ours. Read only
            // for agents: most runtimes on a machine are not one.
            let environment = muxscope_protocol::process::environment(pid).unwrap_or_default();
            if internal(&environment) {
                continue;
            }
            let mut best: Option<(String, Signal)> = None;
            let mut index_path = default_index.clone();
            if provider == Provider::Codex {
                for path in muxscope_protocol::process::open_files(pid) {
                    if !path
                        .file_name()
                        .is_some_and(|s| s.to_string_lossy().starts_with("rollout-"))
                    {
                        continue;
                    }
                    let transcript = self.transcripts.entry(path.clone()).or_default();
                    if transcript.read(&path).is_err() {
                        continue;
                    }
                    used.push(path.clone());
                    if transcript.root
                        && best
                            .as_ref()
                            .is_none_or(|(_, s)| transcript.signal.updated_ms >= s.updated_ms)
                    {
                        if let Some(home) = path
                            .ancestors()
                            .find(|p| p.file_name().is_some_and(|s| s == "sessions"))
                            .and_then(|p| p.parent())
                        {
                            index_path = home.join("session_index.jsonl");
                        }
                        best = Some((transcript.session_id.clone(), transcript.signal.clone()));
                    }
                }
            }
            let (mut session_id, mut signal) = best.unwrap_or_default();
            let mut source = if signal.updated_ms > 0 {
                "transcript"
            } else {
                "process"
            };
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
                        .unwrap_or(hook.activity == Some(crate::history::Activity::Input));
                signal.detail = hook.detail.clone();
                signal.updated_ms = hook.updated_ms;
                source = match provider {
                    Provider::Omp => "extension",
                    Provider::OpenCode => "plugin",
                    _ => "hook",
                };
            }
            let conversation_title = (provider == Provider::Codex)
                .then(|| {
                    let titles = self.titles.entry(index_path.clone()).or_default();
                    if used_indexes.insert(index_path.clone()) {
                        let _ = titles.refresh(&index_path);
                    }
                    titles.get(&session_id).map(String::from)
                })
                .flatten();
            let cwd = muxscope_protocol::process::cwd(pid)
                .and_then(|path| path.to_str().map(String::from))
                .unwrap_or_default();
            let terminal = muxscope_protocol::process::terminal(pid);
            let title = conversation_title.clone().unwrap_or_else(|| project(&cwd));
            let ancestry = ancestry(pid, &processes);
            let multiplexed = ancestry
                .iter()
                // Linux names tmux's server `tmux: server`; macOS keeps `tmux`.
                .any(|pid| {
                    processes
                        .get(pid)
                        .is_some_and(|(_, name)| matches!(name.as_str(), "tmux:" | "tmux"))
                });
            discovered.push(Discovered {
                agent: Agent {
                    provider,
                    title,
                    pid,
                    session_id,
                    state: signal.state,
                    question_pending: signal.question_pending,
                    detail: signal.detail,
                    updated_ms: signal.updated_ms,
                    source: source.into(),
                    cwd,
                },
                ancestry,
                terminal,
                multiplexed,
                elsewhere: elsewhere(&environment, &state),
                conversation_title,
            });
        }
        self.transcripts.retain(|path, _| used.contains(path));
        self.titles.retain(|path, _| used_indexes.contains(path));
        self.processes = std::sync::Arc::new(processes);
        discovered
    }

    /// The process table the last discovery read.
    pub fn processes(&self) -> std::sync::Arc<HashMap<u32, (u32, String)>> {
        self.processes.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    /// Not a test: what [`idler`] runs on macOS, idling until killed.
    #[test]
    #[ignore]
    fn idle_until_killed() {
        if std::env::var_os("MUXSCOPE_TEST_IDLE").is_some() {
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
    }

    /// A harmless child that idles: `sleep`, or on macOS, which kills copies
    /// of its own programs and hides their environment, this test binary in
    /// [`idle_until_killed`]. With a `name`, a copy by that name in `dir` runs.
    fn idler(dir: &std::path::Path, name: Option<&str>) -> std::process::Command {
        let program = if cfg!(target_os = "macos") {
            std::env::current_exe().unwrap()
        } else {
            PathBuf::from("/bin/sleep")
        };
        let program = match name {
            Some(name) => {
                let copy = dir.join(name);
                fs::copy(&program, &copy).unwrap();
                copy
            }
            None => program,
        };
        let mut command = std::process::Command::new(program);
        if cfg!(target_os = "macos") {
            command
                .args(["--exact", "codex::tests::idle_until_killed", "--ignored"])
                .env("MUXSCOPE_TEST_IDLE", "1")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
        } else {
            command.arg("30");
        }
        command
    }

    /// A spawned process's environment, once the kernel has finished its
    /// exec: just after spawn returns it can still read as empty.
    fn environment(child: &std::process::Child) -> Vec<u8> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match muxscope_protocol::process::environment(child.id()) {
                Some(environment) if !environment.is_empty() => return environment,
                _ => {
                    assert!(std::time::Instant::now() < deadline, "the child never ran");
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        }
    }

    #[test]
    fn processes_marked_internal_are_recognized_by_their_environment() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut child = idler(dir.path(), None)
            .env(INTERNAL_ENV, "1")
            .spawn()
            .unwrap();
        let mut plain = idler(dir.path(), None).spawn().unwrap();
        assert!(internal(&environment(&child)));
        assert!(!internal(&environment(&plain)));
        let _ = child.kill();
        let _ = plain.kill();
        let _ = child.wait();
        let _ = plain.wait();
    }

    #[test]
    fn processes_reporting_to_another_state_directory_are_recognized_by_their_environment() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut other = idler(dir.path(), None)
            .env("XDG_STATE_HOME", dir.path())
            .spawn()
            .unwrap();
        let mut plain = idler(dir.path(), None).spawn().unwrap();
        let state = muxscope_protocol::state_directory();
        assert!(elsewhere(&environment(&other), &state));
        assert!(!elsewhere(&environment(&plain), &state));
        // An environment that names no state directory is this worker's.
        assert!(!elsewhere(b"PATH=/bin\0", &state));
        let _ = other.kill();
        let _ = plain.kill();
        let _ = other.wait();
        let _ = plain.wait();
    }

    #[test]
    fn every_process_is_listed_with_its_parent() {
        let all = processes();
        let me = all.get(&std::process::id()).unwrap();
        assert_eq!(me.0, std::os::unix::process::parent_id());
    }
    #[test]
    fn projects_are_git_roots_or_directories() {
        let dir = crate::test_support::tempdir().unwrap();
        let nested = dir.path().join("repo/src/deep");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir(dir.path().join("repo/.git")).unwrap();
        assert_eq!(project(nested.to_str().unwrap()), "repo");
        let plain = dir.path().join("plain");
        fs::create_dir(&plain).unwrap();
        assert_eq!(project(plain.to_str().unwrap()), "plain");
    }

    #[test]
    fn an_agent_is_starting_until_its_provider_reports_for_a_few_minutes() {
        let start = process_start(std::process::id());
        assert!(starting(0, &start));
        assert!(!starting(1, &start));
        // A process started at boot, or one the clock cannot place.
        let old = if cfg!(target_os = "macos") {
            "1000000"
        } else {
            "1"
        };
        assert!(!starting(0, old));
        assert!(!starting(0, ""));
    }

    #[test]
    fn agents_are_discovered_before_any_pane_places_them() {
        let dir = crate::test_support::tempdir().unwrap();
        // A new session has no controlling terminal, like a headless agent.
        let mut command = idler(dir.path(), Some("claude"));
        command.current_dir(dir.path());
        // SAFETY: setsid takes no arguments and allocates nothing.
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut command, || {
                libc::setsid();
                Ok(())
            });
        }
        let mut child = command.spawn().unwrap();
        let pid = child.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let found = loop {
            // Tests may themselves run under an agent, which discover() omits.
            let found = Monitor::default()
                .all_agents()
                .into_iter()
                .find(|found| found.agent.pid == pid);
            if found.is_some() || std::time::Instant::now() > deadline {
                break found;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        child.kill().unwrap();
        child.wait().unwrap();
        let found = found.expect("discovered without a pane");
        assert_eq!(found.agent.provider, Provider::Claude);
        assert_eq!(
            found.agent.cwd,
            dir.path().canonicalize().unwrap().to_str().unwrap()
        );
        assert!(!found.terminal);
        let mut panes = crate::host::tests::panes();
        assert!(place(vec![found.clone()], &mut panes).is_empty());
        assert!(panes.iter().all(|pane| pane.agents.is_empty()));
        panes[1].pid = std::process::id();
        assert!(place(vec![found.clone()], &mut panes).is_empty());
        assert_eq!(panes[1].agents[0].pid, pid);
        assert_eq!(panes[1].agents[0].title, "Terminal title");
        let mut panes = crate::host::tests::panes();
        let terminal = Discovered {
            terminal: true,
            multiplexed: false,
            ..found
        };
        let unplaced = place(vec![terminal.clone()], &mut panes);
        assert_eq!(
            unplaced[0].agent.title,
            dir.path().file_name().unwrap().to_str().unwrap()
        );
        let other_worker = Discovered {
            elsewhere: true,
            ..terminal.clone()
        };
        assert!(place(vec![other_worker], &mut panes).is_empty());
        let other_server = Discovered {
            multiplexed: true,
            ..terminal
        };
        assert!(place(vec![other_server], &mut panes).is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn agents_in_another_pid_namespace_are_not_listed() {
        let dir = crate::test_support::tempdir().unwrap();
        let claude = idler(dir.path(), Some("claude"));
        let program = claude.get_program().to_owned();
        let spawn = |isolated: bool| {
            let mut command = std::process::Command::new("unshare");
            command.arg("--user");
            if isolated {
                command.args(["--pid", "--fork", "--kill-child"]);
            }
            command.arg(&program).arg("30").current_dir(dir.path());
            command.spawn()
        };
        let find = || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let found = Monitor::default().all_agents().into_iter().any(|found| {
                    muxscope_protocol::process::cwd(found.agent.pid)
                        .is_some_and(|cwd| cwd == dir.path().canonicalize().unwrap())
                        && found.agent.provider == Provider::Claude
                });
                if found || std::time::Instant::now() > deadline {
                    return found;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        };
        let Ok(mut shared) = spawn(false) else {
            eprintln!("skipped: no unshare");
            return;
        };
        let listed = find();
        shared.kill().unwrap();
        shared.wait().unwrap();
        if !listed {
            eprintln!("skipped: this kernel refuses unprivileged user namespaces");
            return;
        }
        let mut isolated = spawn(true).unwrap();
        // The namespace's process exists before discovery looks.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !muxscope_protocol::process::table()
            .iter()
            .any(|(_, (parent, name))| *parent == isolated.id() && name == "claude")
        {
            assert!(
                std::time::Instant::now() < deadline,
                "isolated agent never started"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let listed = find();
        isolated.kill().unwrap();
        isolated.wait().unwrap();
        assert!(!listed, "an agent in another PID namespace was listed");
    }

    #[test]
    fn agents_started_by_another_agent_are_not_listed() {
        let found = |pid: u32, ancestry: Vec<u32>| Discovered {
            ancestry,
            ..Discovered::outside_tmux(Agent {
                provider: Provider::Claude,
                title: String::new(),
                pid,
                session_id: String::new(),
                state: State::Unknown,
                question_pending: false,
                detail: String::new(),
                updated_ms: 0,
                source: "process".into(),
                cwd: "/project".into(),
            })
        };
        // 30 runs `claude -p` (50) from a Bash tool shell (40); 60 is separate.
        let kept = without_nested(vec![
            found(50, vec![50, 40, 30, 20, 1]),
            found(30, vec![30, 20, 1]),
            found(60, vec![60, 20, 1]),
        ]);
        let pids: Vec<_> = kept.iter().map(|found| found.agent.pid).collect();
        assert_eq!(pids, [30, 60]);
    }

    #[test]
    fn completed_turn_and_interrupt_do_not_stay_running() {
        let mut s = Signal::default();
        for kind in ["task_started", "task_complete"] {
            s.event(&json!({"type":"event_msg","payload":{"type":kind}}));
        }
        assert_eq!(s.state, State::Input);
        s.event(&json!({"type":"event_msg","payload":{"type":"turn_aborted"}}));
        assert_eq!(s.state, State::Idle);
    }
    #[test]
    fn unrelated_tool_output_does_not_clear_pending_question() {
        let mut s = Signal::default();
        s.event(&json!({"type":"response_item","payload":{"type":"function_call","name":"request_user_input","call_id":"q"}}));
        s.event(&json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"other"}}));
        assert_eq!(s.state, State::Input);
        s.event(&json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"q"}}));
        assert_eq!(s.state, State::Running);
    }
    #[test]
    fn large_session_metadata_still_identifies_root_thread() {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, "{}", json!({"type":"session_meta","payload":{"id":"root","source":"cli","base_instructions":"x".repeat(25000)}})).unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"event_msg","payload":{"type":"task_complete"}})
        )
        .unwrap();
        let mut transcript = Transcript::default();
        transcript.read(file.path()).unwrap();
        assert!(transcript.root);
        assert_eq!(transcript.signal.state, State::Input);
    }

    #[test]
    fn partial_json_is_read_on_next_refresh() {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"session_meta","payload":{"id":"root","source":"cli"}})
        )
        .unwrap();
        write!(file, "{{\"type\":\"event_msg\",\"payload\":").unwrap();
        let mut t = Transcript::default();
        t.read(file.path()).unwrap();
        assert!(t.root);
        assert_eq!(t.signal.state, State::Unknown);
        writeln!(file, "{{\"type\":\"task_complete\"}}}}").unwrap();
        t.read(file.path()).unwrap();
        assert_eq!(t.signal.state, State::Input);
    }
}
