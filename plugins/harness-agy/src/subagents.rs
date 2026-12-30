//! The sub-agents a conversation runs now, and what each does, from their own transcripts. Read on
//! from where each read ended; held in memory only.

use crate::{
    Agy,
    jobs::{Asked, Job, Jobs, data_of, rests},
    tail::calls,
    transcript,
};
use serde_json::Value;
use std::{
    collections::HashMap,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};
use vendetta_harness::{
    Plugin,
    native::{Subagent, SubagentStatus},
    status::BackgroundKind,
    wire::ToolCall,
};
use vendetta_safe_fs::open_regular;

/// How far back a sub-agent's transcript is read for what it does.
const TAIL: u64 = 256 * 1024;
/// A transcript untouched this long is no running sub-agent's.
const QUIET: Duration = Duration::from_secs(6 * 60 * 60);
/// The most conversations remembered.
const KEPT: usize = 16;
/// The most calls in flight shown of one.
const OPEN: usize = 4;

struct Parent {
    /// Read up to here.
    at: u64,
    jobs: Jobs,
    children: HashMap<String, Child>,
    used: Instant,
}

/// What a sub-agent's transcript of this length says of the work it was given.
struct Child {
    length: u64,
    asked: Asked,
    does: Option<Does>,
}

#[derive(Clone, Default)]
struct Does {
    model: Option<String>,
    tools: Vec<ToolCall>,
}

static PARENTS: LazyLock<Mutex<HashMap<PathBuf, Parent>>> = LazyLock::new(Default::default);

pub(crate) fn read(path: &Path) -> Vec<Subagent> {
    let (Some(data), Ok(found)) = (data_of(path), path.metadata()) else {
        return Vec::new();
    };
    let lock = || {
        PARENTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    };
    // Read outside the lock: another conversation waits for none of it.
    let known = lock()
        .remove(path)
        .filter(|parent| parent.at <= found.len());
    let mut parent = known.unwrap_or_else(|| Parent {
        at: 0,
        jobs: Jobs::default(),
        children: HashMap::new(),
        used: Instant::now(),
    });
    if parent.at < found.len() {
        match parent.jobs.follow(path, parent.at) {
            Ok(at) => parent.at = at,
            Err(_) => return Vec::new(),
        }
    }
    let shown = parent.shown(&data);
    parent.used = Instant::now();
    let mut kept = lock();
    kept.insert(path.to_owned(), parent);
    if kept.len() > KEPT {
        let oldest = kept.iter().min_by_key(|(_, parent)| parent.used);
        if let Some(oldest) = oldest.map(|(path, _)| path.clone()) {
            kept.remove(&oldest);
        }
    }
    shown
}

impl Parent {
    fn shown(&mut self, data: &Path) -> Vec<Subagent> {
        let running = self.jobs.running().iter();
        let running: Vec<&Job> = running
            .filter(|job| job.kind == BackgroundKind::Subagent)
            .collect();
        self.children
            .retain(|id, _| running.iter().any(|job| job.id == *id));
        let mut shown = Vec::new();
        for job in running {
            let asked = self.jobs.asked(&job.id).unwrap_or_default();
            let found = transcript(data, &job.id).symlink_metadata().ok();
            let length = found.as_ref().map_or(0, |found| found.len());
            let quiet = found.and_then(|found| found.modified().ok()?.elapsed().ok());
            if quiet.is_some_and(|quiet| quiet > QUIET) {
                continue;
            }
            let known = self.children.get(&job.id);
            let known = known.filter(|child| child.length == length && child.asked == asked);
            let does = match known {
                Some(child) => child.does.clone(),
                None => {
                    let does = (!rests(data, &job.id, &asked))
                        .then(|| does(&transcript(data, &job.id)).unwrap_or_default());
                    let child = Child {
                        length,
                        asked: asked.clone(),
                        does: does.clone(),
                    };
                    self.children.insert(job.id.clone(), child);
                    does
                }
            };
            if let Some(does) = does {
                shown.push(subagent(job, &asked.since, does));
            }
        }
        shown
    }
}

fn subagent(job: &Job, since: &str, does: Does) -> Subagent {
    let line = |text: &Option<String>, chars| text.as_deref().and_then(|text| line(text, chars));
    let since = chrono::DateTime::parse_from_rfc3339(since).ok();
    Subagent {
        id: job.id.clone(),
        description: line(&job.role, 250).unwrap_or_else(|| "Sub-agent".into()),
        status: SubagentStatus::Running,
        kind: line(&job.sort, 64),
        name: None,
        model: line(&does.model, 64),
        started_ms: since.map(|since| since.timestamp_millis()),
        activity: None,
        tools: does.tools,
    }
}

/// `text` on one line of at most `chars`; none where it is empty.
fn line(text: &str, chars: usize) -> Option<String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut = match line.char_indices().nth(chars - 1) {
        Some((at, last)) if at + last.len_utf8() < line.len() => format!("{}…", &line[..at]),
        _ => line,
    };
    (!cut.is_empty()).then_some(cut)
}

/// The model, and the calls in flight, else the last one, by the transcript's end.
fn does(path: &Path) -> std::io::Result<Does> {
    let mut file = open_regular(path)?;
    let from = file.metadata()?.len().saturating_sub(TAIL);
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::new();
    file.take(TAIL).read_to_end(&mut bytes)?;
    let mut does = Does::default();
    let (mut open, mut last) = (Vec::<(u64, ToolCall)>::new(), None);
    // A line cut at its start does not parse.
    for line in bytes.split(|byte| *byte == b'\n') {
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if let Some(model) = record["model"].as_str() {
            does.model = Some(model.to_owned());
        }
        let step = record["step_index"].as_u64();
        if let Some(at) = open.iter().position(|(answers, _)| Some(*answers) == step) {
            let (_, mut call) = open.remove(at);
            call.done = true;
            last = Some(call);
        }
        let made = calls(&record);
        if !made.is_empty() || Agy.is_final_record(&record) {
            open.clear();
        }
        open.extend(made.into_iter().map(|call| {
            let (name, detail) = vendetta_harness::tool_call(&call.name, &call.input);
            let done = false;
            (call.step, ToolCall { name, detail, done })
        }));
    }
    let in_flight = open.drain(open.len().saturating_sub(OPEN)..);
    does.tools = in_flight.map(|(_, call)| call).collect();
    if does.tools.is_empty() {
        does.tools.extend(last);
    }
    Ok(does)
}
