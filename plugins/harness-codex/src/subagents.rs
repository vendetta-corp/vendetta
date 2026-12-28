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
            _ if self.description.is_none() => {
                self.description = crate::prompt(record)
                    .and_then(crate::prompt_text)
                    .and_then(|text| first_line(&text, 300));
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

/// The parents of rollouts known by their first line, which never changes.
static PARENTS: LazyLock<Mutex<HashMap<PathBuf, Option<String>>>> = LazyLock::new(Default::default);
/// The most of them remembered.
const PARENTS_KEPT: usize = 20_000;
/// The sub-agents' rollouts of a day's folder by their parent, as of the folder's time.
type Day = (SystemTime, HashMap<String, Vec<PathBuf>>);
static DAYS: LazyLock<Mutex<HashMap<PathBuf, Day>>> = LazyLock::new(Default::default);
/// A folder that changed this recently may change again within the same tick of its time.
const SETTLED: Duration = Duration::from_secs(2);
/// The longest first line read: it has the model's instructions.
const HEADER: u64 = 4 * 1024 * 1024;

/// The parent thread the rollout `path` names; none for no sub-agent's. An error where its first
/// line is not written yet.
fn parent(path: &Path) -> std::io::Result<Option<String>> {
    let mut line = Vec::new();
    BufReader::new(File::open(path)?.take(HEADER)).read_until(b'\n', &mut line)?;
    if !line.ends_with(b"\n") && line.len() < HEADER as usize {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    let mut thread = Thread::default();
    thread.header(&serde_json::from_slice(&line).unwrap_or_default());
    Ok(thread.parent)
}

/// `CODEX_HOME`, and in it the rollouts of all sub-agents of session `id`, theirs too: Codex
/// writes them into the folder of the day each began, never before their parent.
pub(crate) fn files(transcript: &Path, id: &str) -> (PathBuf, Vec<PathBuf>) {
    let named = |name: &str| {
        let is = |folder: &&Path| folder.file_name().is_some_and(|own| own == name);
        transcript.ancestors().find(is)
    };
    let sessions = named("sessions").or_else(|| named("archived_sessions"));
    let Some(home) = sessions.and_then(Path::parent) else {
        let folder = transcript.parent().unwrap_or(transcript);
        return (folder.to_owned(), Vec::new());
    };
    // `rollout-2026-10-13T…`
    let began = transcript.file_name().and_then(|name| name.to_str());
    let began = began.and_then(|name| name.strip_prefix("rollout-")?.get(..10));
    let Some(began) = began else {
        return (home.to_owned(), Vec::new());
    };
    let inside = |folder: PathBuf| {
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        entries.map(|entry| entry.path())
    };
    let days = inside(home.join("sessions"))
        .flat_map(inside)
        .flat_map(inside)
        .filter(|day| {
            let parts: Vec<_> = day
                .iter()
                .rev()
                .take(3)
                .filter_map(|part| part.to_str())
                .collect();
            matches!(&parts[..], [day, month, year] if *format!("{year}-{month}-{day}") >= *began)
        });
    let days: Vec<PathBuf> = days.collect();
    let mut known = DAYS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    for day in &days {
        let changed = fs::metadata(day).and_then(|day| day.modified());
        let changed = changed.unwrap_or(SystemTime::UNIX_EPOCH);
        if known.get(day).is_some_and(|(then, _)| *then == changed) {
            continue;
        }
        let (whole, children) = children(day);
        let is_settled = changed.elapsed().is_ok_and(|since| since > SETTLED);
        let then = match whole && is_settled {
            true => changed,
            // Listed again next time.
            false => SystemTime::UNIX_EPOCH,
        };
        known.insert(day.clone(), (then, children));
    }
    let mut files = Vec::new();
    let mut parents = vec![id.to_owned()];
    while let Some(id) = parents.pop() {
        for path in days
            .iter()
            .filter_map(|day| known[day].1.get(&id))
            .flatten()
        {
            if !files.contains(path) {
                parents.extend(thread_of(path));
                files.push(path.clone());
            }
        }
    }
    files.sort();
    (home.to_owned(), files)
}

/// The rollouts of `day` that are sub-agents', by their parent; and whether every one said its own.
fn children(day: &Path) -> (bool, HashMap<String, Vec<PathBuf>>) {
    let mut known = PARENTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if known.len() > PARENTS_KEPT {
        known.clear();
    }
    let mut whole = true;
    let mut children: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for entry in fs::read_dir(day).into_iter().flatten().flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_none_or(|extension| extension != "jsonl")
        {
            continue;
        }
        let of = match known.get(&path) {
            Some(of) => of.clone(),
            None => {
                let Ok(of) = parent(&path) else {
                    whole = false;
                    continue;
                };
                known.insert(path.clone(), of.clone());
                of
            }
        };
        if let Some(of) = of {
            children.entry(of).or_default().push(path);
        }
    }
    (whole, children)
}

/// The thread a rollout is of, by its name.
fn thread_of(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    Some(stem.get(stem.len().checked_sub(36)?..)?.to_owned())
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
            let id = thread_of(&path).unwrap_or_default();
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
