//! A live chat drawn from the message log (docs/app-protocol.md, "A live chat from the log"): its
//! rows, then what came live and is no row yet, as one list of messages, which `rows::chat_rows`
//! draws like any chat's. A piece goes when its row is here, by the row's `source`, never by its
//! words, and the row keeps the ID the piece was first drawn under, so nothing moves.

use crate::{
    live_edits,
    log::Stand,
    log_view::{self, LogLine},
    models::{Delivery, Format, Kind, Message, Sender},
    rows::ChatRows,
};
use std::collections::{HashMap, HashSet};
use vendetta_app_wire::{self as wire, ChatInLog, LogRow};

/// A chat that has not run for so long gets no more rows of what it said.
const SETTLED_MS: i64 = 60_000;

/// What one chat's drawings remember of the last.
#[derive(Clone, Debug, Default)]
pub struct Memory {
    /// The ID a piece was first drawn under, by its source.
    ids: HashMap<String, String>,
    /// Since when its agent runs no turn, by this device's clock.
    stopped_ms: Option<i64>,
}

/// What a chat draws from.
pub struct Source<'a> {
    pub log: &'a ChatInLog,
    /// The app's chat.
    pub topic: &'a str,
    /// In their order: `LogBook::rows`.
    pub rows: &'a [&'a LogRow],
    pub stand: &'a Stand,
    /// Its messages as they came.
    pub live: &'a [Message],
    pub running: bool,
    pub now_ms: i64,
}

/// What a chat draws.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Composed {
    pub messages: Vec<Message>,
    /// Lines between them, each by how many messages stand above it.
    lines: Vec<(usize, LogLine)>,
    /// It draws otherwise after so long, though nothing comes.
    pub again_ms: Option<i64>,
}

impl Composed {
    /// The lines between the rows `drawn` of its messages.
    pub fn lines(&self, drawn: &ChatRows) -> Vec<LogLine> {
        let mut rows: HashMap<&str, &str> = HashMap::new();
        for row in &drawn.rows {
            for &at in &row.messages {
                rows.insert(&drawn.shown[at].id, &row.id);
            }
        }
        for run in &drawn.routine {
            rows.extend(
                run.messages
                    .iter()
                    .map(|m| (m.id.as_str(), run.id.as_str())),
            );
        }
        for thread in &drawn.threads {
            rows.extend(
                thread
                    .run
                    .iter()
                    .map(|m| (m.id.as_str(), thread.id.as_str())),
            );
        }
        let mut lines = Vec::new();
        let mut after: Option<&str> = None;
        let mut next = self.lines.iter().peekable();
        for at in drawn.start..=self.messages.len() {
            while let Some((above, line)) = next.next_if(|(above, _)| *above <= at) {
                // One above the window goes with what it stands under.
                if *above == at && (after.is_some() || drawn.start == 0) {
                    lines.push(LogLine {
                        after: after.map(str::to_owned),
                        ..line.clone()
                    });
                }
            }
            let own = self.messages.get(at).and_then(|m| rows.get(m.id.as_str()));
            after = own.copied().or(after);
        }
        lines
    }
}

/// A part of the chat, in its order.
enum Unit {
    Message(Box<Message>),
    /// A tool line, which joins the agent's words above it.
    Tool(Box<Message>),
    Line(LogLine),
    /// What stands above it was interrupted.
    Interrupted,
}

/// A part of a live message that has a row of its own.
struct Piece {
    source: Option<String>,
    said_ms: i64,
    message: Message,
    is_tool: bool,
}

fn named(source: Option<&String>) -> Option<&String> {
    source.filter(|source| !source.is_empty())
}

/// What a live message becomes, in the order it was said.
fn pieces(message: &Message) -> Vec<Piece> {
    let responses = message.responses.as_ref().map_or(0, Vec::len);
    if responses == 0 {
        return vec![Piece {
            source: named(message.sources.first()).cloned(),
            said_ms: message.said_ms.first().copied().unwrap_or(0),
            message: Message {
                interrupted: false,
                ..message.clone()
            },
            is_tool: false,
        }];
    }
    let mut pieces = Vec::new();
    for (index, shown) in message.displayed().into_iter().take(responses).enumerate() {
        let source = named(message.sources.get(index)).cloned();
        let said_ms = message.said_ms.get(index).copied().unwrap_or(0);
        let shell = Message {
            text: String::new(),
            tool_keys: Vec::new(),
            edits: Vec::new(),
            edit_lines: Vec::new(),
            edits_link: None,
            interrupted: false,
            ..shown.clone()
        };
        if shown.is_thinking {
            pieces.push(Piece {
                source,
                said_ms,
                message: Message {
                    text: shown.text,
                    ..shell
                },
                is_tool: false,
            });
            continue;
        }
        let parts = live_edits::parts(&shown.text, &shown.tool_keys, &[], true, false);
        for (at, part) in parts.into_iter().enumerate() {
            let is_tool = part.key.is_some();
            let keys = part.key.iter().map(|key| (0, 0, key.clone())).collect();
            pieces.push(Piece {
                source: part.key.or_else(|| source.clone()),
                said_ms,
                message: Message {
                    id: match at {
                        0 => shown.id.clone(),
                        _ => format!("{}.{at}", shown.id),
                    },
                    text: part.text,
                    tool_keys: keys,
                    ..shell.clone()
                },
                is_tool,
            });
        }
    }
    pieces
}

fn is_open(message: &Message) -> bool {
    let undecided = |secret: &wire::SecretCard| secret.decision.is_none();
    message.is_open_approval()
        || message.is_terminal_approval()
        || message.is_open_question()
        || (message.secret.as_ref().is_some_and(undecided) && !message.buttons.is_empty())
}

/// This device's own message, which the server has yet to take.
fn is_local(message: &Message) -> bool {
    message.from == Sender::Owner && message.id.starts_with("local-")
}

struct Composer<'a> {
    of: &'a Source<'a>,
    /// The rows that have a place, and those that wait for one.
    placed: Vec<&'a LogRow>,
    waiting: Vec<&'a LogRow>,
    /// By `source`: a place among those, none for one that waits.
    held: HashMap<&'a str, Option<usize>>,
    /// Live messages of one row each, by its source.
    whole: HashMap<&'a str, Vec<&'a Message>>,
    edits: HashMap<&'a str, (&'a wire::LiveEdit, Option<&'a String>)>,
    /// The calls whose card is drawn.
    carded: HashSet<&'a str>,
    /// What stands before each row, and after the last.
    slots: Vec<Vec<Unit>>,
    /// Other IDs of what is drawn: what a reply names.
    aliases: HashMap<String, String>,
}

/// What a chat draws of its rows and what came live.
pub fn compose(memory: &mut Memory, of: &Source) -> Composed {
    let (placed, waiting): (Vec<&LogRow>, Vec<&LogRow>) =
        of.rows.iter().partition(|row| row.n.is_some());
    let mut held = HashMap::new();
    for (at, row) in placed.iter().enumerate() {
        held.extend(row.source.as_deref().map(|source| (source, Some(at))));
    }
    for row in &waiting {
        held.extend(row.source.as_deref().map(|source| (source, None)));
    }
    let slots = std::iter::repeat_with(Vec::new)
        .take(placed.len() + 1)
        .collect();
    let mut composer = Composer {
        of,
        placed,
        waiting,
        held,
        whole: HashMap::new(),
        edits: HashMap::new(),
        carded: HashSet::new(),
        slots,
        aliases: HashMap::new(),
    };
    let again_ms = composer.place(memory);
    composer.drawn(memory, again_ms)
}

impl<'a> Composer<'a> {
    /// Puts what came live where it belongs among the rows; how long until some of it goes.
    fn place(&mut self, memory: &mut Memory) -> Option<i64> {
        let of = self.of;
        if of.running {
            memory.stopped_ms = None;
        } else {
            memory.stopped_ms.get_or_insert(of.now_ms);
        }
        let stand = of.stand;
        let is_whole = stand.read && !stand.catching_up && !stand.failed && stand.as_of.is_none();
        let quiet_ms = memory.stopped_ms.map_or(0, |since| of.now_ms - since);
        let is_settled = is_whole && quiet_ms >= SETTLED_MS;
        // What has a row further up is left out, not said to have none.
        let further_up = (self.placed.first())
            .filter(|_| stand.more)
            .map(|row| row.ts);

        let here = |message: &&Message| {
            let log_chat = message.log_chat.as_ref();
            let is_of_it = log_chat.is_none_or(|chat| *chat == of.log.chat);
            !message.history && (is_open(message) || (is_of_it && stand.read) || is_local(message))
        };
        let live: Vec<&Message> = of.live.iter().filter(here).collect();
        let live: Vec<(&Message, Vec<Piece>)> = live
            .into_iter()
            .map(|message| (message, pieces(message)))
            .collect();
        let sources = live.iter().flat_map(|(_, pieces)| pieces);
        let sources: HashSet<&str> = sources
            .filter_map(|piece| piece.source.as_deref())
            .collect();
        let held = &self.held;
        (memory.ids).retain(|source, _| {
            held.contains_key(source.as_str()) || sources.contains(source.as_str())
        });
        for (message, _) in &live {
            if message.responses.is_none()
                && let Some(source) = named(message.sources.first())
            {
                self.whole.entry(source).or_default().push(*message);
            }
            for edit in &message.edits {
                let link = message.edits_link.as_ref();
                self.edits.insert(&edit.key, (edit, link));
            }
        }
        // The first row held of each message's own after it that the agent said.
        let mut first_later = vec![None; live.len() + 1];
        for (at, (message, pieces)) in live.iter().enumerate().rev() {
            let own = pieces.iter().filter_map(|piece| self.row_at(piece)).min();
            let own = own.filter(|_| message.from == Sender::Agent);
            first_later[at] = own.or(first_later[at + 1]);
        }

        let end = self.placed.len();
        let mut last_held = None;
        let mut is_waited_for = false;
        let mut last = Vec::new();
        let mut own = Vec::new();
        for (at, (message, pieces)) in live.iter().enumerate() {
            if is_local(message) {
                own.push(Unit::Message(Box::new((*message).clone())));
                continue;
            }
            let is_card = message.question.is_some()
                || message.approval.is_some()
                || message.answered.is_some()
                || message.secret.is_some();
            if is_card && (message.call.is_some() || is_open(message)) {
                let call = message.call.as_deref();
                let row = call.and_then(|call| self.held.get(call).copied().flatten());
                if let (Some(row), true) = (row, message.log_chat_is(&of.log.chat)) {
                    let has_ended = self.placed[row].failed.is_some() || self.is_decided(call);
                    if is_open(message) || !has_ended {
                        self.carded.extend(call);
                        self.slots[row + 1].push(Unit::Message(Box::new((*message).clone())));
                    }
                } else if is_open(message) {
                    self.carded.extend(call);
                    last.push(Unit::Message(Box::new((*message).clone())));
                } else if !self.is_decided(call) && !stand.more {
                    // As a piece whose row never comes.
                    if first_later[at + 1].is_none() && !is_settled {
                        is_waited_for = true;
                        self.slots[end].push(Unit::Message(Box::new((*message).clone())));
                    }
                }
                continue;
            }
            if message.is_status() && message.responses.is_none() {
                continue;
            }
            let is_step = message.format == Format::Progress;
            if pieces.iter().all(|piece| piece.source.is_none()) && !is_step {
                // It never has a row.
                let row = self.placed.iter().rposition(|row| row.ts <= message.ts);
                let slot = &mut self.slots[row.map_or(0, |row| row + 1)];
                slot.push(Unit::Message(Box::new((*message).clone())));
                continue;
            }
            for (index, piece) in pieces.iter().enumerate() {
                if let Some(source) = &piece.source
                    && let Some(row) = self.held.get(source.as_str()).copied()
                {
                    last_held = row.or(last_held).max(last_held);
                    self.beside(message, source, row);
                    let drawn = memory.ids.get(source).cloned();
                    let drawn = drawn.or_else(|| Some(self.name(source)?.to_owned()));
                    if let Some(drawn) = drawn.filter(|drawn| *drawn != piece.message.id) {
                        self.aliases.insert(piece.message.id.clone(), drawn);
                    }
                    continue;
                }
                if piece.said_ms != 0 && further_up.is_some_and(|oldest| piece.said_ms <= oldest) {
                    continue;
                }
                let own_later = pieces[index + 1..].iter().find_map(|p| self.row_at(p));
                let own_later = own_later.filter(|_| message.from == Sender::Agent);
                let later = own_later.or(first_later[at + 1]);
                let mut shown = piece.message.clone();
                let slot = if later.is_none() && !is_settled {
                    is_waited_for = true;
                    if let Some(source) = &piece.source {
                        let id = shown.id.clone();
                        memory.ids.entry(source.clone()).or_insert(id);
                    }
                    end
                } else if is_step {
                    continue;
                } else {
                    let is_further_up = stand.more && piece.said_ms == 0;
                    let waits = shown.receipt == Some(wire::Receipt::Waiting);
                    shown.unlogged = !is_further_up && !waits;
                    last_held.map(|row| row + 1).or(later).unwrap_or(end)
                };
                if piece.is_tool {
                    self.edited(&mut shown);
                }
                self.slots[slot].push(match piece.is_tool {
                    true => Unit::Tool(Box::new(shown)),
                    false => Unit::Message(Box::new(shown)),
                });
            }
            if message.interrupted {
                let own = pieces.iter().filter_map(|piece| self.row_at(piece)).max();
                let since = pieces.last().map_or(0, |piece| piece.said_ms);
                let mut rows = self.placed.iter().enumerate();
                let is_said = rows.any(|(at, row)| {
                    let is_after = own.map_or(row.ts >= since, |own| at > own);
                    is_after && row.kind == "notice" && row.name.as_deref() == Some("interrupted")
                });
                let is_all_held = pieces.iter().all(|piece| self.row_at(piece).is_some());
                if !is_said {
                    let slot = own.filter(|_| is_all_held).map_or(end, |own| own + 1);
                    self.slots[slot].push(Unit::Interrupted);
                }
            }
        }
        self.slots[end].extend(last);
        let waiting = self.waiting.clone();
        for row in waiting {
            let units = self.waiting_row(row, memory);
            self.slots[end].extend(units);
        }
        self.slots[end].extend(own);
        let left = SETTLED_MS - quiet_ms;
        (is_waited_for && !of.running && is_whole).then_some(left.max(1))
    }

    /// Where a piece's row stands among the placed ones, if it is here.
    fn row_at(&self, piece: &Piece) -> Option<usize> {
        self.held.get(piece.source.as_deref()?).copied().flatten()
    }

    fn row_of(&self, source: &str) -> Option<&'a LogRow> {
        match self.held.get(source)? {
            Some(at) => Some(self.placed[*at]),
            None => {
                (self.waiting.iter().copied()).find(|row| row.source.as_deref() == Some(source))
            }
        }
    }

    /// The ID of a source's row.
    fn name(&self, source: &str) -> Option<String> {
        self.row_of(source).map(log_view::id)
    }

    fn is_decided(&self, call: Option<&str>) -> bool {
        let mut decided = self.placed.iter().filter_map(|row| row.decision.as_ref());
        call.is_some() && decided.any(|decision| decision.call.as_deref() == call)
    }

    /// Several live messages may be one row, as an album's: the first is drawn as the row, and the
    /// pictures of the others after it.
    fn beside(&mut self, message: &Message, source: &str, row: Option<usize>) {
        let is_other = self
            .whole
            .get(source)
            .is_some_and(|all| all[0].id != message.id);
        if let Some(row) = row
            && is_other
            && !message.blobs.is_empty()
        {
            let other = Message {
                text: String::new(),
                interrupted: false,
                row: self.name(source),
                ..message.clone()
            };
            self.slots[row + 1].push(Unit::Message(Box::new(other)));
        }
    }

    /// Gives a tool line its live code change.
    fn edited(&self, message: &mut Message) {
        let key = message.tool_keys.first().map(|(_, _, key)| key.as_str());
        if let Some((edit, link)) = key.and_then(|key| self.edits.get(key)) {
            message.edits = vec![(*edit).clone()];
            message.edit_lines = vec![0];
            message.edits_link = link.cloned();
        }
    }

    /// A message that waits for its agent: as it came live, with what can be done about it.
    fn waiting_row(&mut self, row: &LogRow, memory: &mut Memory) -> Vec<Unit> {
        let source = row.source.as_deref().unwrap_or_default();
        let Some(live) = self.whole.get(source).cloned() else {
            return self.row(row, memory);
        };
        memory
            .ids
            .entry(source.to_owned())
            .or_insert(live[0].id.clone());
        live.into_iter()
            .map(|message| {
                Unit::Message(Box::new(Message {
                    row: Some(log_view::id(row)),
                    interrupted: false,
                    ..message.clone()
                }))
            })
            .collect()
    }

    /// What a row draws.
    fn row(&mut self, row: &LogRow, memory: &Memory) -> Vec<Unit> {
        let name = log_view::id(row);
        let source = row.source.as_deref();
        let id = source.and_then(|source| memory.ids.get(source)).cloned();
        let id = id.unwrap_or_else(|| name.clone());
        if id != name {
            self.aliases.insert(name.clone(), id.clone());
        }
        let own = |mut message: Message| {
            message.id = id.clone();
            message.topic = Some(self.of.topic.to_owned());
            message.row = Some(name.clone());
            message
        };
        if row.erased {
            return self.line(row).into_iter().collect();
        }
        if row.kind == "tool" {
            let line = row.line.clone().unwrap_or_else(|| {
                format!(
                    "⏺ {}",
                    row.name.as_deref().unwrap_or("tool").replace(' ', "_")
                )
            });
            let (from, kind) = (wire::Sender::Agent, wire::Kind::Text);
            let message = wire::Message::new(String::new(), None, from, row.ts, kind, line);
            let mut message = own(Message::from_wire(message));
            (message.step, message.format) = (true, Format::Markdown);
            message.tool_keys = source
                .map(|key| (0, 0, key.to_owned()))
                .into_iter()
                .collect();
            self.edited(&mut message);
            return vec![Unit::Tool(Box::new(message))];
        }
        if let Some(message) = log_view::message(&self.of.log.worker, row) {
            // One response of a turn, said between its calls.
            let mut message = match message
                .responses
                .as_ref()
                .is_some_and(|all| !all.is_empty())
            {
                true => message.displayed().swap_remove(0),
                false => message,
            };
            let live = source.and_then(|source| self.whole.get(source));
            if let Some(live) = live.and_then(|all| all.first()) {
                fill(&mut message, live);
            } else if row.n.is_some() && message.receipt.is_none() {
                message.delivery = None;
            }
            message = own(message);
            return match message.is_hidden() {
                true => Vec::new(),
                false => vec![Unit::Message(Box::new(message))],
            };
        }
        if row.kind == "notice" && row.name.as_deref() == Some("interrupted") {
            return vec![Unit::Interrupted];
        }
        // Its card says it.
        if source.is_some_and(|source| self.carded.contains(source)) {
            return Vec::new();
        }
        self.line(row).into_iter().collect()
    }

    fn line(&self, row: &LogRow) -> Option<Unit> {
        let about = row.about.and_then(|key| {
            let mut rows = self.of.rows.iter();
            rows.find(|other| other.key == key).copied()
        });
        let (kind, lead, what) = log_view::noted_of(row, about)?;
        Some(Unit::Line(LogLine {
            id: log_view::id(row),
            after: None,
            kind,
            lead: lead.to_owned(),
            what,
        }))
    }

    fn drawn(mut self, memory: &Memory, again_ms: Option<i64>) -> Composed {
        let mut out = Composed {
            again_ms,
            ..Composed::default()
        };
        let mut joins = false;
        // Said once the agent does something: a command the owner ran starts the same way.
        let mut woken: Option<LogLine> = None;
        let slots = std::mem::take(&mut self.slots);
        for (at, slot) in slots.into_iter().enumerate() {
            let mut units = slot;
            let next = self.placed.get(at).copied();
            if let Some(row) = next {
                let is_woken = row.kind == "notice" && row.name.as_deref() == Some("woken");
                match self.row(row, memory) {
                    lines if is_woken => {
                        for line in lines {
                            if let Unit::Line(line) = line {
                                woken = Some(line);
                            }
                        }
                    }
                    more => units.extend(more),
                }
            }
            for unit in units {
                match unit {
                    Unit::Message(message) => {
                        let woken = woken.take().filter(|_| message.from == Sender::Agent);
                        out.lines
                            .extend(woken.map(|line| (out.messages.len(), line)));
                        joins = message.step && !message.is_thinking;
                        out.messages.push(*message);
                    }
                    Unit::Tool(tool) => {
                        if let Some(line) = woken.take() {
                            out.lines.push((out.messages.len(), line));
                            joins = false;
                        }
                        match out.messages.last_mut().filter(|_| joins) {
                            Some(above) => join(above, *tool),
                            None => out.messages.push(*tool),
                        }
                        joins = true;
                    }
                    Unit::Line(line) => {
                        let above = out.messages.len();
                        let is_deleted =
                            |line: &LogLine| line.what.is_empty() && line.lead == log_view::DELETED;
                        let said = out.lines.last().filter(|(at, _)| *at == above);
                        // Several deleted in a row say so once.
                        if !(is_deleted(&line) && said.is_some_and(|(_, last)| is_deleted(last))) {
                            out.lines.push((above, line));
                        }
                        joins = false;
                    }
                    Unit::Interrupted => {
                        if let Some(above) = out.messages.last_mut() {
                            above.interrupted = true;
                        }
                        joins = false;
                    }
                }
            }
        }
        for message in &mut out.messages {
            let drawn = message
                .reply_to
                .as_ref()
                .and_then(|id| self.aliases.get(id));
            if let Some(drawn) = drawn {
                message.reply_to = Some(drawn.clone());
            }
        }
        // A running turn's status, which lives in a bar of its own.
        let turn = self
            .of
            .live
            .iter()
            .rev()
            .find(|message| message.format == Format::Progress);
        if self.of.running
            && let Some(status) = turn.filter(|turn| !turn.history)
            && let Some(status) = status.displayed().pop()
            && status.is_status()
        {
            out.messages.push(status);
        }
        out
    }
}

impl Message {
    fn log_chat_is(&self, chat: &str) -> bool {
        self.log_chat.as_deref().is_none_or(|own| own == chat)
    }
}

/// Adds a tool line to the words, or the tool lines, above it.
fn join(above: &mut Message, tool: Message) {
    let ends_in_tool = (above.tool_keys.last())
        .is_some_and(|(_, line, _)| *line as usize + 1 == above.text.split('\n').count());
    above
        .text
        .push_str(if ends_in_tool { "\n" } else { "\n\n" });
    let line = above.text.split('\n').count() as u32 - 1;
    above.text.push_str(&tool.text);
    let keys = tool.tool_keys.into_iter();
    above
        .tool_keys
        .extend(keys.map(|(response, _, key)| (response, line, key)));
    if !tool.edits.is_empty() {
        above.edits.extend(tool.edits);
        above.edit_lines.push(line);
        above.edits_link = tool.edits_link.or(above.edits_link.take());
    }
    if tool.said_ms > above.said_ms {
        above.said_ms = tool.said_ms;
    }
}

/// Gives a row's `message` what the log lacks of it and `live`, the one that became it, has.
fn fill(message: &mut Message, live: &Message) {
    fn or<T: Clone>(own: &mut Option<T>, live: &Option<T>) {
        if own.is_none() {
            own.clone_from(live);
        }
    }
    message.routine |= live.routine;
    message.quiet |= live.quiet;
    // A voice note, whose words are the row's, or a picture as it is on this device already.
    if live.blobs.len() >= message.blobs.len() && live.kind != Kind::Text {
        message.kind = live.kind;
        message.blobs.clone_from(&live.blobs);
        message.transcript.clone_from(&live.transcript);
        if live.transcript.is_some() {
            message.text.clone_from(&live.text);
        }
    }
    or(&mut message.progress_item, &live.progress_item);
    or(&mut message.edits_link, &live.edits_link);
    or(&mut message.reply_to, &live.reply_to);
    or(&mut message.client_id, &live.client_id);
    or(&mut message.receipt, &live.receipt);
    or(&mut message.links, &live.links);
    or(&mut message.refs, &live.refs);
    or(&mut message.mentions, &live.mentions);
    or(&mut message.marks, &live.marks);
    or(&mut message.marked, &live.marked);
    or(&mut message.spoken, &live.spoken);
    or(&mut message.page_marks, &live.page_marks);
    or(&mut message.anchor, &live.anchor);
    or(&mut message.origin, &live.origin);
    message.delivery = live.delivery.or(match message.receipt {
        Some(_) => message.delivery,
        None => None::<Delivery>,
    });
    message.reason.clone_from(&live.reason);
    message.refusal = live.refusal;
}

#[cfg(test)]
#[path = "live_log_tests.rs"]
mod tests;
