use crate::tmux::Pane;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    Input,
    Approval,
    Idle,
    #[default]
    Unknown,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "RUNNING",
            Self::Input => "WAITING",
            Self::Approval => "APPROVAL",
            Self::Idle => "IDLE",
            Self::Unknown => "DETECTED",
        }
    }
    pub fn priority(self) -> u8 {
        match self {
            Self::Approval => 0,
            Self::Input => 1,
            Self::Running => 2,
            Self::Idle => 3,
            Self::Unknown => 4,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Agent {
    pub provider: String,
    pub title: String,
    pub pid: u32,
    pub session_id: String,
    pub state: State,
    pub question_pending: bool,
    pub detail: String,
    pub updated_ms: i64,
    pub source: String,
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
    items.sort_by(|a, b| {
        (a.agent.state != State::Running)
            .cmp(&(b.agent.state != State::Running))
            .then_with(|| b.agent.updated_ms.cmp(&a.agent.updated_ms))
            .then_with(|| a.agent.pid.cmp(&b.agent.pid))
            .then_with(|| a.pane.session.cmp(&b.pane.session))
    });
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert((item.agent.provider.as_str(), item.agent.pid)));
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
}

// ps provides parent links without reading thousands of process environments.
pub fn processes() -> HashMap<u32, (u32, String)> {
    let Ok(output) = Command::new("ps")
        .args(["-eo", "pid=,ppid=,comm="])
        .output()
    else {
        return HashMap::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut p = line.split_whitespace();
            Some((
                p.next()?.parse().ok()?,
                (p.next()?.parse().ok()?, p.next()?.into()),
            ))
        })
        .collect()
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

fn is_omp_service(command_line: &[u8]) -> bool {
    let mut args = command_line.split(|byte| *byte == 0).skip(1).peekable();
    if args
        .peek()
        .is_some_and(|arg| arg.starts_with(b"__omp_worker_"))
    {
        return true;
    }
    while let Some(argument) = args.next() {
        let Ok(argument) = std::str::from_utf8(argument) else {
            return false;
        };
        if matches!(argument, "--" | "--help" | "-h" | "--version" | "-v") {
            return false;
        }
        if !argument.starts_with('-') {
            return matches!(argument, "browser-relay" | "auth-broker" | "auth-gateway");
        }
        // OMP routes the first positional argument, skipping flag values. Never
        // search later prompts, explicit `launch` arguments, or values for modes.
        if argument.starts_with("--") && argument.contains('=') {
            continue;
        }
        if matches!(
            argument,
            "--cwd"
                | "--config"
                | "--add-dir"
                | "--mode"
                | "--fork"
                | "--provider"
                | "--model"
                | "--smol"
                | "--slow"
                | "--plan"
                | "--prewalk-into"
                | "--plan-yolo-into"
                | "--max-time"
                | "--service-tier"
                | "--api-key"
                | "--system-prompt"
                | "--system-prompt-template"
                | "--append-system-prompt"
                | "--provider-session-id"
                | "--prompt-cache-key"
                | "--session-dir"
                | "--models"
                | "--tools"
                | "--thinking"
                | "--export"
                | "--hook"
                | "--extension"
                | "-e"
                | "--trusted-extension"
                | "--plugin-dir"
                | "--skills"
                | "--approval-mode"
                | "--profile"
                | "--alias"
        ) {
            args.next();
        } else if !matches!(
            argument,
            "--allow-home"
                | "--continue"
                | "--from-claude"
                | "--from-codex"
                | "--no-session"
                | "--no-tools"
                | "--no-lsp"
                | "--no-pty"
                | "--hide-thinking"
                | "--advisor"
                | "--external-thinking"
                | "--prewalk"
                | "--no-prewalk"
                | "--plan-yolo"
                | "--print"
                | "--print-thoughts"
                | "--no-extensions"
                | "--no-skills"
                | "--no-rules"
                | "--no-title"
                | "--auto-approve"
                | "--yolo"
        ) && (argument.starts_with("--") || argument == "-r")
            && args.peek().is_some_and(|value| !value.starts_with(b"-"))
        {
            // Optional values and unknown long options consume a non-flag
            // value in OMP's CLI dispatcher too.
            args.next();
        }
    }
    false
}

pub(crate) fn named_provider(name: &str) -> Option<&'static str> {
    match name {
        "codex" => Some("codex"),
        "omp" => Some("omp"),
        "claude" => Some("claude"),
        "opencode" => Some("opencode"),
        "gemini" => Some("gemini"),
        "aider" => Some("aider"),
        _ => None,
    }
}

fn is_runtime(name: &str) -> bool {
    matches!(name, "node" | "nodejs" | "bun" | "MainThread")
        || name == "python"
        || name.strip_prefix("python").is_some_and(|version| {
            !version.is_empty() && version.chars().all(|c| c.is_ascii_digit() || c == '.')
        })
}

pub(crate) fn python_entrypoint(command_line: &[u8]) -> Option<&str> {
    let mut args = command_line.split(|byte| *byte == 0).skip(1);
    let entry = loop {
        let arg = std::str::from_utf8(args.next()?).ok()?;
        if !matches!(arg, "-B" | "-E" | "-I" | "-O" | "-OO" | "-s" | "-S" | "-u") {
            break arg;
        }
    };
    if entry == "-m" {
        return (args.next()? == b"aider").then_some("aider");
    }
    (!entry.starts_with('-') && !entry.is_empty()).then_some(entry)
}

/// Match executable identities, never agent names buried in prompts or shell arguments.
pub fn process_provider(name: &str, command_line: &[u8]) -> Option<&'static str> {
    if name == "omp" && is_omp_service(command_line) {
        return None;
    }
    if let Some(provider) = named_provider(name) {
        return Some(provider);
    }
    if !is_runtime(name) {
        return None;
    }
    if name.starts_with("python") {
        return if Path::new(python_entrypoint(command_line)?)
            .file_name()
            .is_some_and(|s| s == "aider" || s == "muxscope-aider")
        {
            Some("aider")
        } else {
            None
        };
    }
    let mut args = command_line.split(|byte| *byte == 0);
    args.next()?;
    let script = std::str::from_utf8(args.next()?).ok()?;
    let path = Path::new(script);
    match path.file_name()?.to_str()? {
        "claude" => Some("claude"),
        "gemini" => Some("gemini"),
        "cli.js" if script.ends_with("/@anthropic-ai/claude-code/cli.js") => Some("claude"),
        "index.js" if script.ends_with("/@google/gemini-cli/dist/index.js") => Some("gemini"),
        _ => None,
    }
}

impl Monitor {
    pub fn refresh(&mut self, panes: &mut [Pane]) {
        let processes = processes();
        let by_pid: HashMap<_, _> = panes.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
        let hooks = crate::hooks::load();
        let default_index = std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".codex")
            })
            .join("session_index.jsonl");
        let mut used = Vec::new();
        let mut used_indexes = HashSet::new();
        for (&pid, (_, name)) in &processes {
            if named_provider(name).is_none() && !is_runtime(name) && !hooks.contains_key(&pid) {
                continue;
            }
            let mut parent = pid;
            let mut pane_index = None;
            for _ in 0..128 {
                if let Some(index) = by_pid.get(&parent) {
                    pane_index = Some(*index);
                    break;
                }
                let Some((next, _)) = processes.get(&parent) else {
                    break;
                };
                if parent == *next {
                    break;
                }
                parent = *next;
            }
            let Some(index) = pane_index else {
                continue;
            };
            let start = process_start(pid);
            if start.is_empty() {
                continue;
            }
            let command_line = if is_runtime(name) || name == "omp" {
                fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default()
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
                        && named_provider(&hook.provider).is_some()
                        && detected.is_none_or(|provider| hook.provider == provider)
                })
                .max_by_key(|hook| hook.updated_ms);
            let Some(provider) =
                detected.or_else(|| hook.and_then(|hook| named_provider(&hook.provider)))
            else {
                continue;
            };
            if name != "omp" && provider == "omp" && is_omp_service(&command_line) {
                continue;
            }
            let mut best: Option<(String, Signal)> = None;
            let mut index_path = default_index.clone();
            if provider == "codex"
                && let Ok(fds) = fs::read_dir(format!("/proc/{pid}/fd"))
            {
                for fd in fds.flatten() {
                    let Ok(path) = fs::read_link(fd.path()) else {
                        continue;
                    };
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
                    "omp" => "extension",
                    "opencode" => "plugin",
                    _ => "hook",
                };
            }
            let title = if provider == "codex" {
                let titles = self.titles.entry(index_path.clone()).or_default();
                if used_indexes.insert(index_path.clone()) {
                    let _ = titles.refresh(&index_path);
                }
                crate::titles::choose(
                    &panes[index].title,
                    titles.get(&session_id),
                    &panes[index].session_name,
                    &panes[index].cwd,
                )
            } else if provider == "omp" {
                crate::titles::omp(&panes[index].title)
            } else {
                panes[index].title.trim().to_owned()
            };
            panes[index].agents.push(Agent {
                provider: provider.into(),
                title,
                pid,
                session_id,
                state: signal.state,
                question_pending: signal.question_pending,
                detail: signal.detail,
                updated_ms: signal.updated_ms,
                source: source.into(),
            });
        }
        self.transcripts.retain(|path, _| used.contains(path));
        self.titles.retain(|path, _| used_indexes.contains(path));
    }
}

pub fn process_start(pid: u32) -> String {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| {
            s.rsplit_once(')').map(|(_, tail)| {
                tail.split_whitespace()
                    .nth(19)
                    .unwrap_or_default()
                    .to_string()
            })
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn omp_service_entrypoints_are_not_conversational_agents() {
        for args in [
            b"/home/me/.local/bin/omp\0browser-relay\0--port\09224\0".as_slice(),
            b"omp\0auth-broker\0serve\0",
            b"omp\0auth-gateway\0serve\0",
            b"omp\0__omp_worker_mnemopi_embed\0",
            b"omp\0--profile\0master\0browser-relay\0--port\09224\0",
            b"omp\0--cwd=/tmp\0--no-session\0auth-broker\0serve\0",
        ] {
            assert_eq!(process_provider("omp", args), None, "{args:?}");
        }
    }
    #[test]
    fn omp_service_words_in_prompts_and_flag_values_remain_agents() {
        for args in [
            b"omp\0".as_slice(),
            b"omp\0--continue\0",
            b"omp\0--model\0openai-codex/gpt-6-astra\0",
            b"omp\0launch\0browser-relay\0",
            b"omp\0--\0browser-relay\0",
            b"omp\0Explain browser-relay\0",
            b"omp\0Explain\0auth-broker\0",
            b"omp\0--prompt\0auth-gateway\0",
            b"omp\0--model\0browser-relay\0",
            b"omp\0--system-prompt\0--no-session\0Explain\0auth-gateway\0",
            b"omp\0--resume\0auth-broker\0",
            b"omp\0--prompt\0Explain __omp_worker_embed\0",
            b"/tmp/__omp_worker_test/omp\0",
        ] {
            assert_eq!(process_provider("omp", args), Some("omp"), "{args:?}");
        }
        for provider in ["codex", "claude", "opencode", "gemini", "aider"] {
            assert_eq!(
                process_provider(provider, b"agent\0browser-relay\0"),
                Some(provider)
            );
        }
    }
    #[test]
    fn runtime_detection_uses_entry_points_not_prompt_contents() {
        assert_eq!(
            process_provider(
                "node",
                b"node\0/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js\0"
            ),
            Some("claude")
        );
        assert_eq!(
            process_provider(
                "node",
                b"node\0/usr/lib/node_modules/@google/gemini-cli/dist/index.js\0"
            ),
            Some("gemini")
        );
        assert_eq!(
            process_provider("python3.13", b"python3\0-m\0aider\0"),
            Some("aider")
        );
        assert_eq!(
            process_provider("python3", b"python3\0/home/me/.local/bin/aider\0"),
            Some("aider")
        );
        assert_eq!(
            process_provider("python3", b"python3\0/home/me/.local/bin/muxscope-aider\0"),
            Some("aider")
        );
        assert_eq!(
            process_provider(
                "python3",
                b"python3\0-I\0-B\0/home/me/.local/bin/muxscope-aider\0"
            ),
            Some("aider")
        );
        for (name, args) in [
            ("node", b"node\0/tmp/tool.js\0claude\0".as_slice()),
            ("node", b"node\0-e\0require('gemini')\0".as_slice()),
            ("bash", b"bash\0-c\0claude\0".as_slice()),
            ("python3", b"python3\0-c\0aider\0".as_slice()),
            ("python3", b"python3\0-c\0muxscope-aider\0".as_slice()),
            (
                "python3",
                b"python3\0/tmp/tool.py\0muxscope-aider\0".as_slice(),
            ),
            ("python3", b"python3\0/tmp/muxscope-aider.py\0".as_slice()),
            ("python3", b"python3\0-I\0-c\0muxscope-aider\0".as_slice()),
            ("python3", b"python3\0-B\0-m\0muxscope-aider\0".as_slice()),
            ("node", b"node\0/tmp/claude-code/cli.js\0".as_slice()),
        ] {
            assert_eq!(process_provider(name, args), None);
        }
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
