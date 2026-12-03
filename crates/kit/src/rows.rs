//! What an open chat draws of its messages, as iOS's chat drew it: the
//! window of its newest rows, each running turn's responses on their own
//! (thinking and tool calls as the device shows them), albums, question
//! threads, folded in-between responses, the running turn's status and
//! working row, and where "Interrupted" marks go.
use crate::markdown::without_tool_calls;
use crate::models::{Format, Kind, Message, Sender};
use serde::Serialize;

/// How the chat shows its messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowsOptions {
    /// How many of the newest rows the window holds.
    pub rows: usize,
    pub show_thinking: bool,
    pub show_tool_calls: bool,
    /// Runs of in-between responses fold into one row; off while searching.
    pub fold_responses: bool,
    /// The chat's agent is running a turn.
    pub running: bool,
}

/// One row: a message, or a run of in-between responses shown folded, as
/// indexes into the shown messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub folded: bool,
    /// Its message's ID, or `responses-` and its first's.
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

/// A folded run of in-between responses, as its row says it: "3 in-between responses".
pub fn folded_label(count: usize) -> String {
    match count {
        1 => "1 in-between response".to_owned(),
        count => format!("{count} in-between responses"),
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
    /// The shown messages an "Interrupted" mark goes under.
    pub interrupted: Vec<String>,
    /// The running turn's folded run.
    pub working: Option<usize>,
}

/// What the chat draws of `messages`, a chat's whole list.
pub fn chat_rows(messages: &[Message], options: &RowsOptions) -> ChatRows {
    let start = window_start(messages, options);
    let expanded: Vec<Message> = messages[start..]
        .iter()
        .flat_map(|m| shown_of(m, options))
        .collect();
    // A finished turn's empty status says nothing; a running one's shows in the working bar.
    let status = options
        .running
        .then(|| expanded.iter().rfind(|m| m.is_status()).cloned())
        .flatten();
    let albums = grouping_images(expanded.iter().filter(|m| !m.is_status()));
    let (shown, threads) = question_threads(albums);
    let rows = if options.fold_responses {
        folding_responses(&shown)
    } else {
        (0..shown.len())
            .map(|index| Row {
                folded: false,
                id: shown[index].id.clone(),
                messages: vec![index],
            })
            .collect()
    };
    // The running turn's run: nothing the owner or a final reply said follows it.
    let turn = rows
        .iter()
        .rposition(|row| {
            row.messages
                .iter()
                .any(|&i| shown[i].from == Sender::Owner || shown[i].is_final())
        })
        .map_or(-1, |index| index as isize);
    let working = options
        .running
        .then(|| {
            rows.iter()
                .enumerate()
                .rfind(|(index, row)| *index as isize > turn && row.folded)
                .map(|(index, _)| index)
        })
        .flatten();
    let interrupted = interrupted_at(&messages[start..], &shown);
    ChatRows {
        start,
        earlier: start > 0,
        shown,
        rows,
        status,
        threads,
        interrupted,
        working,
    }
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
                return options.show_thinking.then_some(shown);
            }
            if options.show_tool_calls || !shown.step {
                return Some(shown);
            }
            shown.text = without_tool_calls(&shown.text);
            (!shown.text.is_empty()).then_some(shown)
        })
        .collect()
}

/// Of each message `shown_of` gives, whether it draws (not a status) and
/// whether it is in between, without making them.
fn drawn(message: &Message, options: &RowsOptions, mut each: impl FnMut(bool)) {
    let Some(responses) = message.responses.as_ref().filter(|list| !list.is_empty()) else {
        if !message.is_status() {
            each(message.is_in_between());
        }
        return;
    };
    for (index, text) in responses.iter().enumerate() {
        let thought = message
            .thinking
            .as_ref()
            .is_some_and(|list| list.contains(&(index as u32)));
        let shows = if thought {
            options.show_thinking
        } else {
            options.show_tool_calls || !without_tool_calls(text).is_empty()
        };
        if shows {
            each(true);
        }
    }
    // The status left of a turn: drawn unless it is progress.
    if message.format != Format::Progress {
        each(false);
    }
}

/// Counts rows as the chat draws them, in either direction: each run of
/// in-between responses one when folding, a status none.
struct Counter {
    folding: bool,
    rows: usize,
    in_run: bool,
}

impl Counter {
    fn add(&mut self, in_between: bool) {
        let joins = self.folding && in_between;
        if !(joins && self.in_run) {
            self.rows += 1;
        }
        self.in_run = joins;
    }
}

/// Where a chat showing its newest `options.rows` rows starts among
/// `messages`. A run reaching past the start comes whole, and the start is
/// 0 when nothing earlier would show.
pub fn window_start(messages: &[Message], options: &RowsOptions) -> usize {
    let mut counter = Counter {
        folding: options.fold_responses,
        rows: 0,
        in_run: false,
    };
    for index in (0..messages.len()).rev() {
        let mut parts = Vec::new();
        drawn(&messages[index], options, |between| parts.push(between));
        for between in parts.into_iter().rev() {
            counter.add(between);
        }
        if counter.rows > options.rows {
            return index + 1;
        }
    }
    0
}

/// How many rows `messages` from `from` on draw, as `window_start` counts them.
pub fn row_count(messages: &[Message], from: usize, options: &RowsOptions) -> usize {
    let mut counter = Counter {
        folding: options.fold_responses,
        rows: 0,
        in_run: false,
    };
    for message in &messages[from.min(messages.len())..] {
        drawn(message, options, |between| counter.add(between));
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

/// Runs of in-between responses fold into one row; everything else stays a message.
fn folding_responses(messages: &[Message]) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        match rows.last_mut() {
            Some(row) if row.folded && message.is_in_between() => row.messages.push(index),
            _ if message.is_in_between() => rows.push(Row {
                folded: true,
                id: format!("responses-{}", message.id),
                messages: vec![index],
            }),
            _ => rows.push(Row {
                folded: false,
                id: message.id.clone(),
                messages: vec![index],
            }),
        }
    }
    rows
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
