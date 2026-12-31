//! What an open chat draws of its messages, as iOS's chat drew it: the
//! window of its newest rows, each running turn's responses on their own
//! (thinking and tool calls as the device shows them), albums, question
//! threads, the running turn's status, and where "Interrupted" marks go.
use crate::markdown::without_tool_calls;
use crate::models::{Format, Kind, Message, Sender};
use crate::transcript::{self, ViewMode};
use serde::Serialize;
use vendetta_app_wire as wire;

/// How the chat shows its messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowsOptions {
    /// How many of the newest rows the window holds.
    pub rows: usize,
    pub show_thinking: bool,
    pub show_tool_calls: bool,
    /// A running turn's code changes show as diff cards where their tool
    /// lines were (`Message::edits`); off, those lines show as any tool line.
    pub show_live_diffs: bool,
    /// The chat's agent is running a turn.
    pub running: bool,
    /// How much of the agent's work shows (`transcript`); each device keeps its own.
    pub mode: ViewMode,
}

impl RowsOptions {
    fn thinking(&self) -> bool {
        self.show_thinking && self.mode != ViewMode::Reply
    }

    /// Tool-only responses and thoughts fold into the run before them.
    fn joins_runs(&self) -> bool {
        self.mode == ViewMode::Normal && (self.tools() || self.thinking())
    }

    fn tools(&self) -> bool {
        self.show_tool_calls && self.mode != ViewMode::Reply
    }

    fn diffs(&self) -> bool {
        self.show_live_diffs && self.mode != ViewMode::Reply
    }
}

/// One row: a shown message, by its index among them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Its message's ID.
    pub id: String,
    pub messages: Vec<usize>,
}

/// How a question ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Ending {
    /// The agent took the owner's answer.
    Answered,
    /// The owner cancelled it.
    Cancelled,
    /// It closed without an answer from the chat, as in the agent's terminal.
    Resolved,
}

/// Resolved question menus that sat together, the pages of one question,
/// shown as one card in place of its receipt or else its first menu.
#[derive(Clone, Debug, PartialEq)]
pub struct QuestionThread {
    /// The shown message it stands in for.
    pub id: String,
    /// Its menus, with the router's reply prompts between them and the
    /// owner's replies to those, in order.
    pub run: Vec<Message>,
    pub ending: Ending,
    /// The answer's receipt right after the menus, shown in their place.
    pub receipt: Option<Message>,
}

impl Ending {
    /// As a resolved question's line says it: "Question · answered".
    pub fn name(self) -> &'static str {
        match self {
            Ending::Answered => "answered",
            Ending::Cancelled => "cancelled",
            Ending::Resolved => "resolved",
        }
    }
}

/// Consecutive messages from one sender, a few minutes apart, on one
/// calendar day: a run the apps head once, by its first message. `day` is a
/// message time's calendar day in the reader's zone, which each app reads.
pub fn same_run(a: &Message, b: &Message, day: impl Fn(i64) -> i64) -> bool {
    a.from == b.from
        // A prompt someone or something else sent is its own run, and a
        // note apart from both, and from notes by someone else.
        && a.origin.as_ref().map(|o| (o.kind, &o.name)) == b.origin.as_ref().map(|o| (o.kind, &o.name))
        && a.note.as_ref().map(|n| &n.by) == b.note.as_ref().map(|n| &n.by)
        // Two members of a group are two senders.
        && a.in_group.as_ref().map(|m| m.by) == b.in_group.as_ref().map(|m| m.by)
        && (b.ts - a.ts).abs() < RUN_GAP_MS
        && day(a.ts) == day(b.ts)
        && a.format != Format::Progress
        && b.format != Format::Progress
}

/// The most between two messages of one run.
pub const RUN_GAP_MS: i64 = 5 * 60 * 1000;

impl QuestionThread {
    /// The menus, oldest first.
    pub fn menus(&self) -> impl Iterator<Item = &Message> {
        self.run.iter().filter(|m| is_resolved_question(m))
    }

    /// The reply prompts and the owner's replies between the menus.
    pub fn replies(&self) -> impl Iterator<Item = &Message> {
        self.run.iter().filter(|m| !is_resolved_question(m))
    }
}

/// Turns a manager's quiet team updates started, which it answered only in
/// routine replies: the Team update cards, what the manager did between, and
/// its routine replies, adjacent, shown as one collapsed row.
#[derive(Clone, Debug, PartialEq)]
pub struct RoutineRun {
    /// The shown message it stands in for: the run's first card, so its ID is
    /// the run's, which a client keys its expanded state by.
    pub id: String,
    /// How many team updates it holds.
    pub updates: usize,
    /// Every message of the run, in order, as an expanded run shows them.
    pub messages: Vec<Message>,
}

impl RoutineRun {
    /// The row's words: "3 routine team updates".
    pub fn title(&self) -> String {
        match self.updates {
            1 => "1 routine team update".to_owned(),
            n => format!("{n} routine team updates"),
        }
    }
}

/// What the chat draws.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatRows {
    /// Where the window starts among the chat's messages.
    pub start: usize,
    /// Earlier messages exist: "Show earlier" shows.
    pub earlier: bool,
    /// The messages shown, in order.
    pub shown: Vec<Message>,
    pub rows: Vec<Row>,
    /// The running turn's status and plan, shown in the working bar.
    pub status: Option<Message>,
    /// Question threads, each by the shown message it stands in for.
    pub threads: Vec<QuestionThread>,
    /// Routine team updates, each run by the shown message it stands in for.
    pub routine: Vec<RoutineRun>,
    /// The shown messages an "Interrupted" mark goes under.
    pub interrupted: Vec<String>,
}

/// What the chat draws of `messages`, a chat's whole list.
pub fn chat_rows(messages: &[Message], options: &RowsOptions) -> ChatRows {
    let start = whole_runs(messages, window_start(messages, options));
    let mut expanded: Vec<Message> = messages[start..]
        .iter()
        .flat_map(|m| shown_of(m, options))
        .collect();
    match options.mode {
        ViewMode::Reply => expanded.retain(transcript::reply_keeps),
        ViewMode::Normal => expanded = transcript::fold_runs(expanded, options.running),
        ViewMode::All => {}
    }
    // A finished turn's empty status says nothing; a running one's shows in the working bar.
    let status = options
        .running
        .then(|| expanded.iter().rfind(|m| m.is_status()).cloned())
        .flatten();
    let albums = grouping_images(expanded.iter().filter(|m| !m.is_status()));
    let (albums, routine) = routine_runs(albums);
    let (shown, threads) = question_threads(albums);
    let rows = (0..shown.len())
        .map(|index| Row {
            id: shown[index].id.clone(),
            messages: vec![index],
        })
        .collect();
    let interrupted = interrupted_at(&messages[start..], &shown);
    ChatRows {
        start,
        earlier: start > 0,
        shown,
        rows,
        status,
        threads,
        routine,
        interrupted,
    }
}

/// What a message is to a routine run.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    /// A Team update card: it starts a turn.
    Card,
    /// A manager's routine reply: it ends one.
    Reply,
    /// What an agent does within a turn: responses, steps, Progress.
    Between,
    /// Anything else: an owner's message, a flagged reply, a question, an
    /// approval, a note. It ends a run, and a turn that holds it is not routine.
    Other,
}

fn part(message: &Message) -> Part {
    if message.from == Sender::Owner {
        return match &message.origin {
            Some(origin)
                if origin.kind == wire::OriginKind::Worker
                    && origin.name.as_deref() == Some("Team update") =>
            {
                Part::Card
            }
            _ => Part::Other,
        };
    }
    if message.from != Sender::Agent {
        return Part::Other;
    }
    if message.routine && message.format == Format::Markdown {
        Part::Reply
    } else if message.is_in_between()
        || message.is_status()
        || matches!(
            message.format,
            Format::ProgressCard | Format::ProgressUpdate
        )
    {
        Part::Between
    } else {
        Part::Other
    }
}

/// The runs of `messages` that fold, as `(first, end, updates)` indexes: each
/// turn is a Team update card and what follows it up to the next card or a
/// message that is not the manager's work; it folds when it holds a routine
/// reply and nothing else of the manager's, and adjacent turns that fold are
/// one run. A turn without a routine reply stays open: it is still running,
/// or the manager flagged its reply.
pub(crate) fn routine_spans(messages: &[Message]) -> Vec<(usize, usize, usize)> {
    let mut spans: Vec<(usize, usize, usize)> = Vec::new();
    let mut at = 0;
    while at < messages.len() {
        if part(&messages[at]) != Part::Card {
            at += 1;
            continue;
        }
        let mut end = at + 1;
        let mut replies = 0;
        while end < messages.len() {
            match part(&messages[end]) {
                Part::Card | Part::Other => break,
                Part::Reply => replies += 1,
                // After the reply, work belongs to what comes next: a turn
                // with no card, or one still running.
                Part::Between if replies > 0 => break,
                Part::Between => {}
            }
            end += 1;
        }
        // A turn that ended on something else, a flagged reply or a question,
        // still holds it out of the run; the loop ends it there.
        if replies > 0 {
            match spans.last_mut() {
                Some(last) if last.1 == at => {
                    last.1 = end;
                    last.2 += 1;
                }
                _ => spans.push((at, end, 1)),
            }
        }
        at = end;
    }
    spans
}

/// Where a window starting at `start` begins instead so no run is cut: a
/// run reaching past the start comes whole.
fn whole_runs(messages: &[Message], start: usize) -> usize {
    if start == 0 {
        return 0;
    }
    routine_spans(messages)
        .into_iter()
        .find(|&(first, end, _)| first < start && start < end)
        .map_or(start, |(first, _, _)| first)
}

/// Folds each run of routine team updates into its first message, which
/// stands in for the run.
pub fn routine_runs(messages: Vec<Message>) -> (Vec<Message>, Vec<RoutineRun>) {
    let spans = routine_spans(&messages);
    if spans.is_empty() {
        return (messages, Vec::new());
    }
    let mut shown = Vec::new();
    let mut runs = Vec::new();
    let mut next = spans.iter().peekable();
    let mut index = 0;
    while index < messages.len() {
        match next.peek() {
            Some(&&(first, end, updates)) if first == index => {
                runs.push(RoutineRun {
                    id: messages[first].id.clone(),
                    updates,
                    messages: messages[first..end].to_vec(),
                });
                shown.push(messages[first].clone());
                index = end;
                next.next();
            }
            _ => {
                shown.push(messages[index].clone());
                index += 1;
            }
        }
    }
    (shown, runs)
}

/// What the chat shows of one message: `Message::displayed`, without
/// thinking when it is hidden, and with tool calls hidden, each response
/// without its tool lines, or none when it held only those.
pub fn shown_of(message: &Message, options: &RowsOptions) -> Vec<Message> {
    message
        .displayed()
        .into_iter()
        .filter_map(|mut shown| {
            if shown.is_thinking {
                return options.thinking().then_some(shown);
            }
            if !shown.step {
                return Some(shown);
            }
            shown.parts = crate::live_edits::parts(
                &shown.text,
                &shown.tool_keys,
                &shown.edits,
                options.tools(),
                options.diffs(),
            );
            if options.diffs() {
                shown.text = crate::live_edits::without_lines(&shown.text, &shown.edit_lines);
            } else {
                shown.edits.clear();
            }
            shown.edit_lines.clear();
            shown.tool_keys.clear();
            if options.tools() {
                return Some(shown);
            }
            shown.text = without_tool_calls(&shown.text);
            (!shown.text.is_empty() || !shown.edits.is_empty()).then_some(shown)
        })
        .collect()
}

/// Of each message `shown_of` gives, whether it draws (not a status) and
/// whether it is in between, without making them. `newest`: nothing follows it.
fn drawn(
    message: &Message,
    newest: bool,
    options: &RowsOptions,
    mut each: impl FnMut(bool, Shape),
) {
    if message.step {
        // One response on its own, as a chat of the message log has them (`live_log`).
        let cards = options.diffs() && !message.edits.is_empty();
        let shows = match message.is_thinking {
            true => options.thinking(),
            false => options.tools() || cards || !without_tool_calls(&message.text).is_empty(),
        };
        if shows && options.mode != ViewMode::Reply {
            let shape = match message.is_thinking {
                true if newest && options.running || !options.joins_runs() => Shape::PLAIN,
                true => Shape::FOLDED,
                false => shape(&message.text, cards, options),
            };
            each(true, shape);
        }
        return;
    }
    let Some(responses) = message.responses.as_ref().filter(|list| !list.is_empty()) else {
        if !message.is_status() && (options.mode != ViewMode::Reply || !message.is_in_between()) {
            each(message.is_in_between(), Shape::PLAIN);
        }
        return;
    };
    let thought = |index: usize| {
        let thinking = message.thinking.as_ref();
        thinking.is_some_and(|list| list.contains(&(index as u32)))
    };
    let cards = |index: usize| {
        !thought(index)
            && options.diffs()
            && message.tool_keys.iter().any(|(response, _, key)| {
                *response as usize == index && message.edits.iter().any(|e| &e.key == key)
            })
    };
    let shows = |index: usize| {
        options.mode != ViewMode::Reply
            && if thought(index) {
                options.thinking()
            } else {
                options.tools() || cards(index) || !without_tool_calls(&responses[index]).is_empty()
            }
    };
    // The thought a running turn is at stays in view, as `fold_runs` has it: the last response shown.
    let last = (newest && options.running)
        .then(|| (0..responses.len()).rev().find(|index| shows(*index)))
        .flatten();
    for (index, text) in responses.iter().enumerate() {
        if shows(index) {
            let shape = match thought(index) {
                true if last == Some(index) || !options.joins_runs() => Shape::PLAIN,
                true => Shape::FOLDED,
                false => shape(text, cards(index), options),
            };
            each(true, shape);
        }
    }
    // The status left of a turn: drawn unless it is progress.
    if message.format != Format::Progress {
        each(false, Shape::PLAIN);
    }
}

/// What a response's tool lines, or a thought, do to the rows around it in Normal mode.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Shape {
    /// It begins with a tool call or a live edit card: it goes on the run before it.
    starts: bool,
    /// It ends with one: a run goes on after it.
    ends: bool,
    /// Nothing but tool lines, or a thought: it joins the run before it, else starts one.
    only: bool,
}

impl Shape {
    const PLAIN: Shape = Shape {
        starts: false,
        ends: false,
        only: false,
    };
    /// Nothing of its own: it goes into a run whole, as a thought does.
    const FOLDED: Shape = Shape {
        starts: true,
        ends: true,
        only: true,
    };
}

fn shape(text: &str, cards: bool, options: &RowsOptions) -> Shape {
    if !options.joins_runs() || !options.tools() {
        return Shape::PLAIN;
    }
    let (clean, _) = crate::live_edits::split(text);
    let is_tool = |line: &str| crate::markdown::tool_call(line).is_some();
    let mut lines = clean.lines().filter(|line| !line.trim().is_empty());
    let first = lines.next();
    let last = lines.next_back().or(first);
    let starts = first.is_some_and(is_tool);
    let ends = last.is_some_and(is_tool);
    if !(starts || ends || cards) {
        return Shape::PLAIN;
    }
    Shape {
        starts: starts || cards,
        ends: ends || cards,
        // A card keeps its message, so such a response counts its own row.
        only: !cards && without_tool_calls(&clean).trim().is_empty(),
    }
}

/// Whether nothing follows a message; of a chat of the message log the running turn's status, which
/// stands by itself there, does not count.
fn is_newest(messages: &[Message], index: usize) -> bool {
    let after = &messages[index + 1..];
    after.is_empty() || (messages[index].step && after.iter().all(Message::is_bare_status))
}

/// Counts rows as the chat draws them, going forward: a status none; in
/// Normal mode a response of tool lines alone joins the run before it.
struct Counter {
    rows: usize,
    open: bool,
}

impl Counter {
    fn add(&mut self, in_between: bool, shape: Shape) {
        if in_between && shape.only && self.open {
            return;
        }
        self.rows += 1;
        self.open = in_between && shape.ends;
    }
}

/// Where a chat showing its newest `options.rows` rows starts among
/// `messages`. A run reaching past the start comes whole, and the start is
/// 0 when nothing earlier would show.
pub fn window_start(messages: &[Message], options: &RowsOptions) -> usize {
    if options.joins_runs() {
        return window_start_joining(messages, options);
    }
    let mut counter = Counter {
        rows: 0,
        open: false,
    };
    for index in (0..messages.len()).rev() {
        let mut parts = Vec::new();
        let newest = is_newest(messages, index);
        drawn(&messages[index], newest, options, |between, shape| {
            parts.push((between, shape))
        });
        for (between, shape) in parts.into_iter().rev() {
            counter.add(between, shape);
        }
        if counter.rows > options.rows {
            return index + 1;
        }
    }
    0
}

/// `window_start` in Normal mode, where tool-only responses join the run
/// before them: going back, a run waits for what comes before to say whether
/// it stands alone, and a run is never cut: the window starts where the last
/// whole row group began.
fn window_start_joining(messages: &[Message], options: &RowsOptions) -> usize {
    let mut rows = 0;
    // Tool lines waiting to learn whether they join a run before them: whether
    // they need a row of their own if not, and the message they began at.
    let mut waiting: Option<(bool, usize)> = None;
    // Where the window starts if the rows counted so far are all it holds.
    let mut safe = messages.len();
    for index in (0..messages.len()).rev() {
        let mut parts = Vec::new();
        let newest = is_newest(messages, index);
        drawn(&messages[index], newest, options, |between, shape| {
            parts.push((between, shape))
        });
        for (between, shape) in parts.into_iter().rev() {
            let shape = if between { shape } else { Shape::PLAIN };
            if let Some((alone, from)) = waiting
                && !shape.ends
            {
                // The run stands alone.
                waiting = None;
                if alone {
                    rows += 1;
                    if rows > options.rows {
                        return kept(safe, messages.len(), from.min(index));
                    }
                }
                // Within this very message the rows before it are not counted yet.
                if from > index {
                    safe = from;
                }
            }
            if shape.only {
                let from = waiting.map_or(index, |(_, from)| from.min(index));
                waiting = Some((true, from));
                continue;
            }
            // It ends a run: the calls waiting on it join its row.
            let from = waiting.take().map_or(index, |(_, from)| from.min(index));
            rows += 1;
            if rows > options.rows {
                return kept(safe, messages.len(), from);
            }
            if shape.starts {
                waiting = Some((false, from));
            }
        }
        if waiting.is_none() {
            safe = index;
        }
    }
    // Tool lines still waiting on an earlier run are a row of their own.
    if matches!(waiting, Some((true, _))) && rows + 1 > options.rows && safe < messages.len() {
        return safe;
    }
    0
}

/// Where a window starts when the next group would not fit: after the groups
/// that fit, or at the newest group itself when even it is more than the
/// window holds, so a chat never shows nothing.
fn kept(safe: usize, len: usize, newest: usize) -> usize {
    if safe < len { safe } else { newest }
}

/// How many rows `messages` from `from` on draw, as `window_start` counts them.
pub fn row_count(messages: &[Message], from: usize, options: &RowsOptions) -> usize {
    let mut counter = Counter {
        rows: 0,
        open: false,
    };
    for (index, message) in messages.iter().enumerate().skip(from) {
        let newest = is_newest(messages, index);
        drawn(message, newest, options, |between, shape| {
            counter.add(between, shape)
        });
    }
    counter.rows
}

/// A question menu that takes no more answers: answered, cancelled, or
/// resolved in the agent's terminal. A menu without buttons takes none.
pub fn is_resolved_question(message: &Message) -> bool {
    message.format == Format::Question
        && message
            .question
            .as_ref()
            .is_some_and(|question| question.resolved || message.buttons.is_empty())
}

/// The router's prompt for a typed answer, which a thread folds away.
fn is_reply_prompt(message: &Message) -> bool {
    message.from == Sender::Agent
        && message.reply_prompt
        && message.question.is_none()
        && message.buttons.is_empty()
}

/// Folds each run of resolved question menus into one thread: with the
/// router's prompts for typed answers between them and the owner's replies
/// to those or to the menus, and the answer's receipt right after them. A thread ends at
/// anything else; a live menu stays a menu. Its ending is the first answer
/// receipt after it, before the next question. Returns the messages to
/// show, each thread as its receipt or else its first menu, and the threads.
pub fn question_threads(messages: Vec<Message>) -> (Vec<Message>, Vec<QuestionThread>) {
    if !messages.iter().any(is_resolved_question) {
        return (messages, Vec::new());
    }
    let mut shown = Vec::new();
    let mut threads = Vec::new();
    let mut index = 0;
    while index < messages.len() {
        if !is_resolved_question(&messages[index]) {
            shown.push(messages[index].clone());
            index += 1;
            continue;
        }
        // Prompts and replies join only once a menu follows them.
        let mut joined = index + 1;
        let mut next = index + 1;
        while next < messages.len() {
            let message = &messages[next];
            if is_resolved_question(message) {
                joined = next + 1;
            } else if !(is_reply_prompt(message)
                || (message.from == Sender::Owner
                    && message.reply_to.as_ref().is_some_and(|target| {
                        // A reply to the last menu, or to a prompt or reply since.
                        messages[joined - 1..next].iter().any(|m| &m.id == target)
                    })))
            {
                break;
            }
            next += 1;
        }
        let end = joined;
        let receipt = messages.get(end).filter(|m| m.answered.is_some()).cloned();
        let thread = QuestionThread {
            id: receipt.as_ref().unwrap_or(&messages[index]).id.clone(),
            run: messages[index..end].to_vec(),
            ending: ending(&messages[end..]),
            receipt,
        };
        shown.push(
            thread
                .receipt
                .clone()
                .unwrap_or_else(|| messages[index].clone()),
        );
        index = end + usize::from(thread.receipt.is_some());
        threads.push(thread);
    }
    (shown, threads)
}

/// How the question before these messages ended: the first answer receipt
/// among them, before another question.
fn ending(after: &[Message]) -> Ending {
    for message in after {
        if let Some(answered) = &message.answered {
            return if answered.cancelled {
                Ending::Cancelled
            } else {
                Ending::Answered
            };
        }
        if message.question.is_some() {
            break;
        }
    }
    Ending::Resolved
}

/// Runs of image-only messages from one sender become one album.
fn grouping_images<'a>(messages: impl Iterator<Item = &'a Message>) -> Vec<Message> {
    let mut grouped: Vec<Message> = Vec::new();
    for message in messages {
        if let Some(last) = grouped.last_mut()
            && message.is_images_only()
            && last.is_images_only()
            && last.from == message.from
            && last.delivery.is_none()
            && message.delivery.is_none()
        {
            last.kind = Kind::Album;
            last.blobs.extend(message.blobs.iter().cloned());
            last.ts = message.ts;
        } else {
            grouped.push(message.clone());
        }
    }
    grouped
}

/// The shown messages an "Interrupted" mark goes under: each interrupted
/// message's own place (a running turn's last response's), or, for one not
/// shown (a status, or a response thinking or tool calls hide), the last
/// shown at or before it.
fn interrupted_at(window: &[Message], shown: &[Message]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for message in window.iter().filter(|message| message.interrupted) {
        // As `Message::displayed` marks it.
        let id = match message.responses.as_ref().filter(|list| !list.is_empty()) {
            Some(responses) => format!("{}~{}", message.id, responses.len() - 1),
            None => message.id.clone(),
        };
        if let Some(at) = shown
            .iter()
            .rev()
            .find(|m| m.id == id || m.ts <= message.ts)
            && !ids.contains(&at.id)
        {
            ids.push(at.id.clone());
        }
    }
    ids
}
