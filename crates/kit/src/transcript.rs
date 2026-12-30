//! What a chat shows of an agent's work, decided once for iOS and web: the view
//! modes (Reply, Normal, All) and the folded runs of tool calls and thoughts
//! between two pieces of agent text, with the line each says ("Worked 9m",
//! then how much it read, edited, ran and thought).
use crate::markdown::{ToolKind, tool_call, tool_kind};
use crate::models::Message;
use serde::{Deserialize, Serialize};
use vendetta_app_wire::{Part, PartKind, ToolRun, WorkCount, WorkKind};

/// How much of the agent's work a chat shows. Each device keeps its own choice
/// and hands it to the kit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "lowercase")]
pub enum ViewMode {
    /// The owner's prompts, final replies, questions and approvals only.
    Reply,
    /// Agent text, tool calls and thoughts folded into runs, live edits as cards.
    #[default]
    Normal,
    /// Everything, every tool call expanded (`opens_tools`).
    All,
}

impl ViewMode {
    /// A stored name; anything else is Normal.
    pub fn parse(name: &str) -> ViewMode {
        match name {
            "reply" => ViewMode::Reply,
            "all" => ViewMode::All,
            _ => ViewMode::Normal,
        }
    }

    /// Every tool call shows expanded, its input and output (`tool_detail`).
    pub fn opens_tools(self) -> bool {
        self == ViewMode::All
    }

    pub fn name(self) -> &'static str {
        match self {
            ViewMode::Reply => "reply",
            ViewMode::Normal => "normal",
            ViewMode::All => "all",
        }
    }
}

/// Whether Reply keeps a message: the agent's in-between responses, thinking
/// and progress go; everything else stays.
pub fn reply_keeps(message: &Message) -> bool {
    !message.is_in_between()
}

/// A run's time as its line says it: `45s`, `9m`, `1h 05m`, `2h`.
pub fn duration(seconds: u32) -> String {
    match seconds {
        0..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m", seconds / 60),
        _ => {
            let (hours, minutes) = (seconds / 3600, seconds % 3600 / 60);
            if minutes == 0 {
                format!("{hours}h")
            } else {
                format!("{hours}h {minutes:02}m")
            }
        }
    }
}

/// How a run's line starts.
pub fn label(calls: u32, seconds: Option<u32>, working: bool) -> String {
    let word = match (calls, working) {
        (0, true) => "Thinking",
        (0, false) => "Thought",
        (_, true) => "Working",
        (_, false) => "Worked",
    };
    match seconds.filter(|s| *s > 0) {
        Some(seconds) => format!("{word} {}", duration(seconds)),
        None => word.to_owned(),
    }
}

/// What a tool call counts as on a run's line.
fn work_kind(line: &str) -> WorkKind {
    let Some(call) = tool_call(line) else {
        return WorkKind::Other;
    };
    match tool_kind(&call.name) {
        ToolKind::Read | ToolKind::Search => WorkKind::Read,
        ToolKind::Edit => WorkKind::Edit,
        ToolKind::Terminal => WorkKind::Run,
        ToolKind::Web => WorkKind::Web,
        ToolKind::Agent => WorkKind::Agent,
        ToolKind::Todo | ToolKind::Other => WorkKind::Other,
    }
}

/// The order a line shows its work in, each with its words: one, and more.
const WORK: [(WorkKind, &str, &str); 7] = [
    (WorkKind::Read, "read", "reads"),
    (WorkKind::Edit, "edit", "edits"),
    (WorkKind::Run, "command", "commands"),
    (WorkKind::Web, "web page", "web pages"),
    (WorkKind::Agent, "agent", "agents"),
    (WorkKind::Other, "other step", "other steps"),
    (WorkKind::Think, "thought", "thoughts"),
];

fn work(parts: &[Part], edits: u32) -> Vec<WorkCount> {
    let mut by = [0u32; WORK.len()];
    let mut add = |kind: WorkKind, n: u32| {
        if let Some(at) = WORK.iter().position(|(k, ..)| *k == kind) {
            by[at] += n;
        }
    };
    add(WorkKind::Edit, edits);
    for part in parts {
        add(
            match part.kind {
                PartKind::Thinking => WorkKind::Think,
                _ => work_kind(&part.text),
            },
            1,
        );
    }
    WORK.iter()
        .zip(by)
        .filter(|(_, count)| *count > 0)
        .map(|((kind, ..), count)| WorkCount { kind: *kind, count })
        .collect()
}

/// What a run did, in words: `6 reads`, `3 edits`. Nothing for a lone thought, which "Thought" says.
fn work_words(work: &[WorkCount]) -> Vec<String> {
    if matches!(work, [only] if only.kind == WorkKind::Think && only.count == 1) {
        return Vec::new();
    }
    let words = |item: &WorkCount| {
        let (_, one, more) = WORK.iter().find(|(kind, ..)| *kind == item.kind)?;
        let word = if item.count == 1 { one } else { more };
        Some(format!("{} {word}", item.count))
    };
    work.iter().filter_map(words).collect()
}

/// A run's whole line, read aloud.
fn spoken(label: &str, work: &[WorkCount], added: u32, removed: u32) -> String {
    let mut said = vec![label.to_owned()];
    said.extend(work_words(work));
    if added + removed > 0 {
        said.push(format!("{added} lines added, {removed} removed"));
    }
    said.join(", ")
}

/// A run's line where no icons are drawn: `Worked 9m · 6 reads · 3 edits · +14 −2`.
pub fn line(run: &ToolRun) -> String {
    let mut said = vec![run.label.clone()];
    said.extend(work_words(&run.work));
    if run.added + run.removed > 0 {
        said.push(format!("+{} −{}", run.added, run.removed));
    }
    said.join(" · ")
}

fn text_part(text: String) -> Part {
    Part {
        kind: PartKind::Text,
        text,
        key: None,
        edit: None,
        run: None,
    }
}

/// A shown response's parts with each unkeyed tool line of its text a `Tool`
/// part of its own, as a keyed one already is.
fn expand(parts: &[Part]) -> Vec<Part> {
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        if part.kind != PartKind::Text {
            out.push(part.clone());
            continue;
        }
        for piece in crate::markdown::split_tool_lines(&part.text) {
            out.push(match piece {
                Ok(line) => Part {
                    kind: PartKind::Tool,
                    text: line,
                    key: None,
                    edit: None,
                    run: None,
                },
                Err(text) => text_part(text),
            });
        }
    }
    out
}

/// Tool lines left unfolded are text again; neighbouring text joins.
fn settle(parts: Vec<Part>) -> Vec<Part> {
    let mut out: Vec<Part> = Vec::with_capacity(parts.len());
    for mut part in parts {
        if part.kind == PartKind::Tool && part.key.is_none() {
            part = text_part(part.text);
        }
        match out.last_mut() {
            Some(last) if last.kind == PartKind::Text && part.kind == PartKind::Text => {
                last.text.push_str("\n\n");
                last.text.push_str(&part.text);
            }
            _ => out.push(part),
        }
    }
    out
}

/// A run being gathered: where its line goes, and what it folds.
struct Open {
    /// The message and place of its placeholder.
    at: (usize, usize),
    /// Its calls and thoughts, in order.
    folded: Vec<Part>,
    calls: u32,
    /// Edit cards met while it was open stay where they are; they count.
    edits: u32,
    added: u32,
    removed: u32,
    /// The message holding its newest call or thought.
    last: usize,
}

impl Open {
    fn new(at: (usize, usize)) -> Open {
        Open {
            at,
            folded: Vec::new(),
            calls: 0,
            edits: 0,
            added: 0,
            removed: 0,
            last: at.0,
        }
    }
}

fn eligible(message: &Message) -> bool {
    message.step && !message.is_thinking
}

/// Folds each run of tool calls and thoughts between two pieces of agent text
/// into one `Run` part, over all of a turn's responses and the in-between
/// messages of history; a message left with nothing drops. A single call
/// without a thought stays as it is. Live edit cards stay visible, after their
/// run's line. `running`: the newest run, when nothing follows it, is still
/// going, and the thought a turn is at stays in view.
pub fn fold_runs(shown: Vec<Message>, running: bool) -> Vec<Message> {
    let mut parts: Vec<Vec<Part>> = shown.iter().map(|m| expand(&m.parts)).collect();
    let mut touched = vec![0u32; shown.len()];
    let mut open: Option<Open> = None;
    // Where a run's time starts: the message before its first.
    let mut before: Option<i64> = None;
    let mut start_ts: Option<i64> = None;
    let thinks_now = running
        .then(|| shown.iter().rposition(|m| !m.is_status()))
        .flatten()
        .filter(|at| shown[*at].is_thinking);
    let close = |open: &mut Option<Open>,
                 parts: &mut Vec<Vec<Part>>,
                 touched: &mut Vec<u32>,
                 start_ts: Option<i64>,
                 working: bool| {
        let Some(run) = open.take() else { return };
        let calls = run.calls + run.edits;
        let (msg, at) = run.at;
        if run.folded.len() as u32 == run.calls && (calls < 2 || run.calls == 0) {
            touched[msg] -= run.calls;
            parts[msg].splice(at..=at, run.folded);
            return;
        }
        // Only a transcript's times tell: a running turn's responses share one.
        let seconds = start_ts
            .filter(|_| shown[run.last].history)
            .map(|start| (shown[run.last].ts - start) / 1000)
            .filter(|s| *s > 0)
            .map(|s| s.min(i64::from(u32::MAX)) as u32);
        let label = label(calls, seconds, working);
        let work = work(&run.folded, run.edits);
        parts[msg][at] = Part {
            kind: PartKind::Run,
            text: String::new(),
            key: None,
            edit: None,
            run: Some(ToolRun {
                spoken: spoken(&label, &work, run.added, run.removed),
                label,
                work,
                seconds,
                added: run.added,
                removed: run.removed,
                working,
                parts: run.folded,
            }),
        };
        // Its line stands in this message, whatever message its calls were in.
        touched[msg] += 1;
    };
    for (index, message) in shown.iter().enumerate() {
        if message.is_status() {
            continue;
        }
        if message.is_thinking && Some(index) != thinks_now {
            let gathering = open.get_or_insert_with(|| {
                start_ts = Some(before.unwrap_or(message.ts));
                parts[index] = vec![text_part(String::new())];
                Open::new((index, 0))
            });
            gathering.last = index;
            gathering.folded.push(Part {
                kind: PartKind::Thinking,
                ..text_part(message.text.clone())
            });
            touched[index] += 1;
            before = Some(message.ts);
            continue;
        }
        if !eligible(message) {
            // A run right before the thought the turn is at goes on after it.
            let working = Some(index) == thinks_now;
            close(&mut open, &mut parts, &mut touched, start_ts, working);
            before = Some(message.ts);
            continue;
        }
        let own = std::mem::take(&mut parts[index]);
        let mut kept: Vec<Part> = Vec::with_capacity(own.len());
        for part in own {
            match part.kind {
                PartKind::Tool | PartKind::Edit => {
                    let gathering = open.get_or_insert_with(|| {
                        // The run began after this message's own text, or after the message before.
                        let after_text = kept.iter().any(|p| p.kind == PartKind::Text);
                        start_ts = Some(if after_text {
                            message.ts
                        } else {
                            before.unwrap_or(message.ts)
                        });
                        kept.push(text_part(String::new()));
                        Open::new((index, kept.len() - 1))
                    });
                    gathering.last = index;
                    if part.kind == PartKind::Tool {
                        gathering.folded.push(part);
                        gathering.calls += 1;
                        touched[index] += 1;
                    } else {
                        // A live edit's card stays where it is, after the run's line.
                        gathering.edits += 1;
                        for file in part.edit.iter().flat_map(|e| e.files.iter()) {
                            gathering.added += file.added;
                            gathering.removed += file.removed;
                        }
                        kept.push(part);
                    }
                }
                _ => {
                    if open.is_some() {
                        // Closing writes into `parts`: this message is there first.
                        parts[index] = std::mem::take(&mut kept);
                        close(&mut open, &mut parts, &mut touched, start_ts, false);
                        kept = std::mem::take(&mut parts[index]);
                    }
                    kept.push(part);
                }
            }
        }
        parts[index] = kept;
        before = Some(message.ts);
    }
    if open.is_some() {
        close(&mut open, &mut parts, &mut touched, start_ts, running);
    }
    let mut out = Vec::with_capacity(shown.len());
    for (index, mut message) in shown.into_iter().enumerate() {
        let emptied = eligible(&message) && parts[index].is_empty() && !message.parts.is_empty();
        if touched[index] == 0 && !emptied {
            out.push(message);
            continue;
        }
        let settled = settle(std::mem::take(&mut parts[index]));
        if settled.is_empty() {
            continue;
        }
        // A thought's message that holds a run's line is that line now.
        message.is_thinking = false;
        message.text = settled
            .iter()
            .filter(|p| p.kind == PartKind::Text)
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        message.parts = settled;
        out.push(message);
    }
    out
}
