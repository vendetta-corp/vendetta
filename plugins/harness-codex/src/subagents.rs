//! The sub-agents a Codex session runs now, from their own rollouts: Codex
//! writes each spawned agent's thread beside its parent's, its header naming
//! the parent. Read on from where each read ended; held in memory only.

use crate::status::Rollout;
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, SystemTime},
};
use vendetta_harness::{
    Plugin, StatusRecords,
    native::{MAX_SUBAGENTS, Subagent, SubagentStatus},
    wire::ToolCall,
};
use vendetta_protocol::State;

/// A rollout untouched this long is no running sub-agent's.
const QUIET: Duration = Duration::from_secs(6 * 60 * 60);
/// Bytes one read takes in of one rollout; the rest waits for the next.
const READ: u64 = 8 * 1024 * 1024;
/// Rollouts remembered at most.
const KEPT: usize = 512;
/// Calls in flight remembered of one sub-agent.
const CALLS: usize = 64;

/// What one rollout said so far.
#[derive(Default)]
struct Thread {
    offset: u64,
    /// The parent thread its header names; none for one that is no sub-agent's.
    parent: Option<String>,
    read_header: bool,
    name: Option<String>,
    kind: Option<String>,
    model: Option<String>,
    started_ms: Option<i64>,
    description: Option<String>,
    status: Rollout,
    open: Vec<(String, ToolCall)>,
    last: Option<ToolCall>,
}

static THREADS: LazyLock<Mutex<HashMap<PathBuf, Thread>>> = LazyLock::new(Default::default);

fn first_line(text: &str, chars: usize) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let words = line.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(if words.chars().count() <= chars {
        words
    } else {
        let mut cut: String = words.chars().take(chars - 1).collect();
        cut.push('…');
        cut
    })
}

impl Thread {
    fn header(&mut self, record: &Value) {
        let payload = &record["payload"];
        let spawn = &payload["source"]["subagent"]["thread_spawn"];
        self.parent = spawn["parent_thread_id"].as_str().map(String::from);
        self.name = spawn["agent_nickname"]
            .as_str()
            .and_then(|text| first_line(text, 64));
        self.kind = spawn["agent_role"]
            .as_str()
            .and_then(|text| first_line(text, 64));
        self.started_ms = payload["timestamp"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .map(|at| at.timestamp_millis());
    }

    fn observe(&mut self, plugin: &dyn Plugin, record: &Value) {
        self.status.observe(record);
        let payload = &record["payload"];
        match (record["type"].as_str(), payload["type"].as_str()) {
            (Some("turn_context"), _) => {
                if let Some(model) = payload["model"]
                    .as_str()
                    .and_then(|text| first_line(text, 64))
                {
                    self.model = Some(model);
                }
            }
            (Some("event_msg"), Some("user_message")) if self.description.is_none() => {
                self.description = payload["message"]
                    .as_str()
                    .and_then(|text| first_line(text, 300));
            }
            _ => {}
        }
        for (id, name, input) in plugin.calls(record) {
            let (name, detail) = vendetta_harness::tool_call(name, &plugin.call_input(input));
            let call = ToolCall {
                name,
                detail,
                done: false,
            };
            if let Some(id) = id {
                if self.open.len() >= CALLS {
                    self.open.remove(0);
                }
                self.open.push((id.to_owned(), call));
            }
        }
        for id in plugin.answered(record) {
            if let Some(index) = self.open.iter().position(|(open, _)| open == id) {
                let (_, mut call) = self.open.remove(index);
                call.done = true;
                self.last = Some(call);
            }
        }
    }

    /// Reads on from where the last read ended, whole lines only.
    fn read(&mut self, plugin: &dyn Plugin, path: &Path) -> std::io::Result<()> {
        let mut file = File::open(path)?;
        if file.metadata()?.len() < self.offset {
            *self = Thread::default();
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::new(file).take(READ);
        let mut line = Vec::new();
        loop {
            line.clear();
            let read = reader.read_until(b'\n', &mut line)?;
            if read == 0 || line.last() != Some(&b'\n') {
                return Ok(());
            }
            self.offset += read as u64;
            let Ok(record) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            if !self.read_header {
                self.read_header = true;
                self.header(&record);
                if self.parent.is_none() {
                    return Ok(());
                }
                continue;
            }
            self.observe(plugin, &record);
        }
    }

    /// As the apps list it while it works; none once its turn ended.
    fn shown(&self, id: String) -> Option<Subagent> {
        let status = match self.status.status()?.state {
            State::Running => SubagentStatus::Running,
            State::Approval => SubagentStatus::Waiting,
            _ => return None,
        };
        let open: Vec<ToolCall> = self
            .open
            .iter()
            .rev()
            .take(4)
            .rev()
            .map(|(_, call)| call.clone())
            .collect();
        Some(Subagent {
            id,
            description: self
                .description
                .clone()
                .or_else(|| self.name.clone())
                .unwrap_or_else(|| "Sub-agent".into()),
            status,
            kind: self.kind.clone(),
            name: self.name.clone(),
            model: self.model.clone(),
            started_ms: self.started_ms,
            activity: None,
            tools: if open.is_empty() {
                self.last.clone().into_iter().collect()
            } else {
                open
            },
        })
    }
}

/// The day folders a running sub-agent's rollout can be in: its parent's, and
/// the newest two under the sessions root.
fn folders(transcript: &Path) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = transcript
        .parent()
        .into_iter()
        .map(Path::to_path_buf)
        .collect();
    let root = transcript.ancestors().nth(4);
    let newest = |dir: &Path| -> Vec<PathBuf> {
        let mut names: Vec<PathBuf> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path())
            .collect();
        names.sort();
        names
    };
    if let Some(root) = root {
        let days: Vec<PathBuf> = newest(root)
            .iter()
            .rev()
            .take(2)
            .flat_map(|year| newest(year).into_iter().rev().take(2))
            .flat_map(|month| newest(&month).into_iter().rev().take(2))
            .collect();
        let mut days = days;
        days.sort();
        for day in days.into_iter().rev().take(2) {
            if !folders.contains(&day) {
                folders.push(day);
            }
        }
    }
    folders
}

/// The sub-agents session `session_id` runs now, oldest started first.
pub(crate) fn running(plugin: &dyn Plugin, session_id: &str, transcript: &Path) -> Vec<Subagent> {
    let now = SystemTime::now();
    let mut threads = THREADS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut seen = Vec::new();
    let mut shown = Vec::new();
    for folder in folders(transcript) {
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path == transcript || path.extension().is_none_or(|ext| ext != "jsonl") {
                continue;
            }
            let fresh = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .is_ok_and(|at| now.duration_since(at).unwrap_or_default() < QUIET);
            if !fresh {
                continue;
            }
            seen.push(path.clone());
            let thread = threads.entry(path.clone()).or_default();
            if thread.read_header && thread.parent.is_none() {
                continue;
            }
            if thread.read(plugin, &path).is_err() || thread.parent.as_deref() != Some(session_id) {
                continue;
            }
            let id = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| stem.get(stem.len().saturating_sub(36)..))
                .unwrap_or_default()
                .to_owned();
            if let Some(subagent) = thread.shown(id) {
                shown.push(subagent);
            }
        }
    }
    if threads.len() > KEPT {
        threads.retain(|path, _| seen.contains(path));
    }
    shown.sort_by_key(|subagent| subagent.started_ms.unwrap_or_default());
    shown.truncate(MAX_SUBAGENTS);
    shown
}
