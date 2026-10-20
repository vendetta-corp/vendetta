use crate::providers::detect::{is_omp_service, is_runtime, process_provider};
use crate::tmux::Pane;
use muxscope_protocol::Provider;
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
    pub provider: Provider,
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
            if Provider::parse(name).is_none() && !is_runtime(name) && !hooks.contains_key(&pid) {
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
                        && Provider::parse(&hook.provider).is_some()
                        && detected.is_none_or(|provider| hook.provider == provider.as_str())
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
            let mut best: Option<(String, Signal)> = None;
            let mut index_path = default_index.clone();
            if provider == Provider::Codex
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
                hook.provider == provider.as_str()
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
            let title = if provider == Provider::Codex {
                let titles = self.titles.entry(index_path.clone()).or_default();
                if used_indexes.insert(index_path.clone()) {
                    let _ = titles.refresh(&index_path);
                }
                crate::titles::choose(
                    &panes[index].title,
                    titles.get(&session_id),
                    panes[index].project(),
                    &panes[index].cwd,
                )
            } else if provider == Provider::Omp {
                crate::titles::omp(&panes[index].title)
            } else {
                panes[index].title.trim().to_owned()
            };
            panes[index].agents.push(Agent {
                provider,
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
