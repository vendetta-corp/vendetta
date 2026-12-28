//! What a drawing of a chat keeps for its next: the rows' order and what they name, what each live
//! message becomes, and where the drawing can go on from.

use super::Mark;
use crate::{live_edits, log_view::LogLine, models::Format, models::Message};
use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use vendetta_app_wire::LogRow;

/// A drawing goes on from one of its rows in so many, or from its end.
const EVERY: usize = 16;

/// A row's place, and what tells that it changed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    pub key: u64,
    pub ts: i64,
    pub n: Option<u64>,
    rev: u64,
    /// What its message carries, which the server may know after the row: that brings no other `rev`.
    carries: u64,
}

/// Those of a message's keys that are of a file of a reply, the same live and in the reply's row;
/// the others, of words, are hex.
pub(super) fn file_keys(same: &[String]) -> impl Iterator<Item = &String> {
    same.iter().filter(|key| key.starts_with('r'))
}

/// Tells one row's files and recordings from others; 0 for none.
fn carries(row: &LogRow) -> u64 {
    let carrying = (row.message.as_ref())
        .filter(|message| !message.blobs.is_empty() || !message.spoken.is_empty());
    carrying.map_or(0, |message| {
        let mut hasher = DefaultHasher::new();
        format!("{:?}{:?}", message.blobs, message.spoken).hash(&mut hasher);
        hasher.finish()
    })
}

/// A chat's rows by their place, then those that wait for one.
#[derive(Clone, Debug, Default)]
pub(super) struct Places {
    /// `Source::stamp` of the rows these are of.
    stamp: u64,
    pub all: Vec<Place>,
    /// How many have a place.
    pub end: usize,
    /// Where the row of a `source` stands among those.
    pub by_source: HashMap<String, usize>,
    /// The same by the row's `request`, the `client_id` of what an app sent.
    pub by_request: HashMap<String, usize>,
    /// The replies' rows by the keys (`Message::same`) of the files they carry.
    pub by_file: HashMap<String, usize>,
    /// The first `decision` row of a call.
    pub decided: HashMap<String, usize>,
    /// The notices `interrupted`.
    pub interrupted: Vec<usize>,
}

impl Places {
    /// Takes the rows as they are now: how many of the first are as they were.
    pub fn take(&mut self, rows: &BTreeMap<u64, LogRow>, stamp: u64) -> usize {
        if stamp != 0 && self.stamp == stamp {
            return self.end;
        }
        let place = |row: &LogRow| Place {
            key: row.key,
            ts: row.ts,
            n: row.n,
            rev: row.rev,
            carries: carries(row),
        };
        let mut all: Vec<Place> = rows.values().map(place).collect();
        all.sort_unstable_by_key(|place| (place.n.is_none(), place.n, place.key));
        let end = all.partition_point(|place| place.n.is_some());
        let was = self.all[..self.end].iter().zip(&all[..end]);
        let same = was.take_while(|(was, is)| was == is).count();
        if same < self.end {
            self.by_source.retain(|_, at| *at < same);
            self.by_request.retain(|_, at| *at < same);
            self.by_file.retain(|_, at| *at < same);
            self.decided.retain(|_, at| *at < same);
            self.interrupted.retain(|at| *at < same);
        }
        for (at, place) in all.iter().enumerate().take(end).skip(same) {
            let row = &rows[&place.key];
            if let Some(source) = &row.source {
                self.by_source.entry(source.clone()).or_insert(at);
            }
            if let Some(request) = &row.request {
                self.by_request.entry(request.clone()).or_insert(at);
            }
            let carrying = row
                .message
                .iter()
                .filter(|message| !message.blobs.is_empty());
            for file in carrying.flat_map(|message| file_keys(&message.same)) {
                self.by_file.entry(file.clone()).or_insert(at);
            }
            if let Some(call) = row.decision.as_ref().and_then(|of| of.call.as_ref()) {
                self.decided.entry(call.clone()).or_insert(at);
            }
            if row.kind == "notice" && row.name.as_deref() == Some("interrupted") {
                self.interrupted.push(at);
            }
        }
        (self.stamp, self.all, self.end) = (stamp, all, end);
        same
    }

    /// The row of what an app sent as `request`.
    pub fn sent<'a>(&self, rows: &'a BTreeMap<u64, LogRow>, request: &str) -> Option<&'a LogRow> {
        let placed = self.by_request.get(request).map(|at| &self.all[*at]);
        let mut all = placed.into_iter().chain(&self.all[self.end..]);
        all.find_map(|place| {
            let row = &rows[&place.key];
            (row.request.as_deref() == Some(request)).then_some(row)
        })
    }

    /// Where what stood under the row of place `n` stands now; 0 is above them all.
    pub fn after(&self, n: u64) -> usize {
        self.all[..self.end].partition_point(|place| place.n <= Some(n))
    }

    /// The place of the row above `slot`.
    pub fn above(&self, slot: usize) -> u64 {
        let above = slot.checked_sub(1).and_then(|above| self.all[above].n);
        above.unwrap_or(0)
    }
}

/// A part of a live message that has a row of its own.
#[derive(Clone, Debug)]
pub(super) struct Piece {
    pub source: Option<String>,
    pub said_ms: i64,
    pub id: String,
    text: String,
    pub is_tool: bool,
}

/// A live message and what it becomes, in the order it was said.
#[derive(Clone, Debug)]
pub(super) struct Live {
    pub message: Message,
    /// Another one each time the message changes, and for each of its edits, when that does.
    pub stamp: u64,
    pub edits: Vec<u64>,
    /// What all its responses have in common.
    shell: Option<Box<Message>>,
    pub pieces: Vec<Piece>,
    /// Where the pieces of each response start.
    starts: Vec<usize>,
}

fn named(source: Option<&String>) -> Option<&String> {
    source.filter(|source| !source.is_empty())
}

/// The lines with a tool call, `(line, key)`, of each of `count` responses.
fn keys_of(message: &Message, count: usize) -> Vec<Vec<(u32, &str)>> {
    let mut keys = vec![Vec::new(); count];
    for (response, line, key) in &message.tool_keys {
        if let Some(keys) = keys.get_mut(*response as usize) {
            keys.push((*line, key.as_str()));
        }
    }
    keys
}

impl Live {
    fn new(message: &Message, was: Option<Live>, stamp: &mut u64) -> Self {
        *stamp += 1;
        let own = *stamp;
        let edits = message.edits.iter().enumerate().map(|(at, edit)| {
            let was = was.as_ref().filter(|was| {
                was.message.edits.get(at) == Some(edit)
                    && was.message.edits_link == message.edits_link
            });
            was.map_or(own, |was| was.edits[at])
        });
        let mut live = Self {
            stamp: own,
            edits: edits.collect(),
            shell: None,
            pieces: Vec::new(),
            starts: Vec::new(),
            message: message.clone(),
        };
        match message.responses.as_deref() {
            None | Some([]) => live.pieces.push(Piece {
                source: named(message.sources.first()).cloned(),
                said_ms: message.said_ms.first().copied().unwrap_or(0),
                id: message.id.clone(),
                text: String::new(),
                is_tool: false,
            }),
            Some(responses) => live.split(responses, was.as_ref()),
        }
        live
    }

    /// What an app sent is of the row with its request, also before the server names that row.
    pub fn name(&mut self, row: Option<&LogRow>, stamp: &mut u64) {
        if self.shell.is_some() {
            return;
        }
        let source = row.and_then(|row| row.source.as_ref());
        let source = source.or(named(self.message.sources.first()));
        if self.pieces[0].source.as_ref() != source {
            self.pieces[0].source = source.cloned();
            *stamp += 1;
            self.stamp = *stamp;
        }
    }

    /// The pieces of each of `responses`: as they were, where it is what it was.
    fn split(&mut self, responses: &[String], was: Option<&Live>) {
        let message = &self.message;
        let count = responses.len();
        let was = was.filter(|was| was.shell.is_some());
        let old = was.map(|was| (was, keys_of(&was.message, was.starts.len())));
        for (index, keys) in keys_of(message, count).into_iter().enumerate() {
            self.starts.push(self.pieces.len());
            let same = old.as_ref().filter(|(was, old)| {
                let before = &was.message;
                old.get(index) == Some(&keys)
                    && before.responses.as_ref().and_then(|all| all.get(index))
                        == responses.get(index)
                    && before.sources.get(index) == message.sources.get(index)
                    && before.said_ms.get(index) == message.said_ms.get(index)
                    && before.is_thought(index) == message.is_thought(index)
            });
            if let Some((was, _)) = same {
                let to = was.starts.get(index + 1).copied();
                let pieces = &was.pieces[was.starts[index]..to.unwrap_or(was.pieces.len())];
                self.pieces.extend_from_slice(pieces);
                continue;
            }
            let source = named(message.sources.get(index));
            let said_ms = message.said_ms.get(index).copied().unwrap_or(0);
            let id = format!("{}~{index}", message.id);
            if message.is_thought(index) {
                self.pieces.push(Piece {
                    source: source.cloned(),
                    said_ms,
                    id,
                    text: responses[index].clone(),
                    is_tool: false,
                });
                continue;
            }
            let keys: Vec<_> = keys
                .iter()
                .map(|(line, key)| (0, *line, (*key).to_owned()))
                .collect();
            let parts = live_edits::parts(&responses[index], &keys, &[], true, false);
            for (at, part) in parts.into_iter().enumerate() {
                self.pieces.push(Piece {
                    is_tool: part.key.is_some(),
                    source: part.key.or_else(|| source.cloned()),
                    said_ms,
                    id: match at {
                        0 => id.clone(),
                        _ => format!("{id}.{at}"),
                    },
                    text: part.text,
                });
            }
        }
        self.shell = Some(Box::new(shell(message)));
    }

    /// A piece as it is drawn.
    pub fn drawn(&self, at: usize) -> Message {
        let piece = &self.pieces[at];
        let Some(shell) = &self.shell else {
            return self.whole();
        };
        let response = self.starts.partition_point(|start| *start <= at) - 1;
        let key = piece.source.iter().filter(|_| piece.is_tool);
        Message {
            id: piece.id.clone(),
            text: piece.text.clone(),
            is_thinking: self.message.is_thought(response),
            tool_keys: key.map(|key| (0, 0, key.clone())).collect(),
            ..(**shell).clone()
        }
    }

    /// The message as it is; an interruption is said by itself.
    pub fn whole(&self) -> Message {
        Message {
            interrupted: false,
            ..self.message.clone()
        }
    }
}

/// `message` without what each of its responses has of its own.
fn shell(message: &Message) -> Message {
    Message {
        text: String::new(),
        responses: None,
        thinking: None,
        same: None,
        sources: Vec::new(),
        said_ms: Vec::new(),
        tool_keys: Vec::new(),
        edits: Vec::new(),
        edit_lines: Vec::new(),
        edits_link: None,
        buttons: Vec::new(),
        interrupted: false,
        format: Format::Markdown,
        step: true,
        ..message.clone()
    }
}

/// The live messages as `now` has them, each as it was where it did not change.
pub(super) fn refreshed<'a>(
    was: Vec<Live>,
    now: impl Iterator<Item = &'a Message>,
    stamp: &mut u64,
) -> Vec<Live> {
    let mut was: Vec<Option<Live>> = was.into_iter().map(Some).collect();
    let mut next = 0;
    now.map(|message| {
        let is_it = |at: &usize| {
            was[*at]
                .as_ref()
                .is_some_and(|l| l.message.id == message.id)
        };
        let at = (next..was.len()).chain(0..next).find(is_it);
        let held = at.and_then(|at| {
            next = at + 1;
            was[at].take()
        });
        match held {
            Some(held) if held.message == *message => held,
            held => Live::new(message, held, stamp),
        }
    })
    .collect()
}

/// The last message before a row, which later rows add to: how much of it there was.
#[derive(Clone, Debug)]
struct Above {
    text: usize,
    keys: usize,
    edits: usize,
    edit_lines: usize,
    edits_link: Option<String>,
    interrupted: bool,
}

/// How a drawing stands before a row.
#[derive(Clone, Debug, Default)]
pub(super) struct State {
    /// Tool lines join the message above.
    pub joins: bool,
    /// Said once the agent does something: a command the owner ran starts the same way.
    pub woken: Option<LogLine>,
}

#[derive(Clone, Debug)]
struct Stop {
    row: usize,
    messages: usize,
    lines: usize,
    above: Option<Above>,
    state: State,
}

/// The rows a drawing can go on from.
#[derive(Clone, Debug, Default)]
pub(super) struct Stops(Vec<Stop>);

impl Stops {
    /// Before `row`, the last where `is_end`.
    pub fn note(
        &mut self,
        row: usize,
        is_end: bool,
        state: &State,
        messages: &[Message],
        lines: usize,
    ) {
        if !is_end && !row.is_multiple_of(EVERY) {
            return;
        }
        while (self.0.last()).is_some_and(|l| l.row >= row || !l.row.is_multiple_of(EVERY)) {
            self.0.pop();
        }
        self.0.push(Stop {
            row,
            messages: messages.len(),
            lines,
            above: messages.last().map(|above| Above {
                text: above.text.len(),
                keys: above.tool_keys.len(),
                edits: above.edits.len(),
                edit_lines: above.edit_lines.len(),
                edits_link: above.edits_link.clone(),
                interrupted: above.interrupted,
            }),
            state: state.clone(),
        });
    }

    /// Takes a drawing back to where the rows before `row` were drawn, or fewer: how many, and how
    /// it stood.
    pub fn back(
        &mut self,
        row: usize,
        messages: &mut Vec<Message>,
        lines: &mut Vec<(usize, LogLine)>,
    ) -> (usize, State) {
        while self.0.last().is_some_and(|last| last.row > row) {
            self.0.pop();
        }
        let Some(stop) = self.0.last() else {
            messages.clear();
            lines.clear();
            return Default::default();
        };
        messages.truncate(stop.messages);
        lines.truncate(stop.lines);
        if let Some((above, was)) = messages.last_mut().zip(stop.above.as_ref()) {
            above.text.truncate(was.text);
            above.tool_keys.truncate(was.keys);
            above.edits.truncate(was.edits);
            above.edit_lines.truncate(was.edit_lines);
            above.edits_link.clone_from(&was.edits_link);
            above.interrupted = was.interrupted;
        }
        (stop.row, stop.state.clone())
    }
}

/// All a drawing keeps.
#[derive(Clone, Debug, Default)]
pub(super) struct Kept {
    /// Of which memory and topic it is.
    pub of: (u64, String),
    pub places: Places,
    pub live: Vec<Live>,
    /// The last stamp given.
    pub stamp: u64,
    /// What came live and changed how a row, or what stands before it, is drawn.
    pub marks: Vec<(usize, Mark)>,
    pub stops: Stops,
}
