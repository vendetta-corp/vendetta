//! A live chat drawn from the message log (docs/app-protocol.md, "A live chat from the log"): its
//! rows, then what came live and is no row yet, as one list of messages, which `rows::chat_rows`
//! draws like any chat's. A piece goes when its row is here, by the row's `source`, never by its
//! words, and the row keeps the ID the piece was first drawn under, so nothing moves.

mod kept;

use crate::chat::Written;
use crate::{
    log::Stand,
    log_view::{self, LogLine},
    models::{Delivery, Format, Kind, Message, Sender},
    rows::ChatRows,
};
use kept::{Kept, Live, Places, State, Stops};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};
use vendetta_app_wire::{self as wire, ChatInLog, LogRow};

/// How long a chat runs no turn until what it said gets no more rows.
const SETTLED_MS: i64 = 60_000;
/// Drawn so much later than asked for, the app slept meanwhile: nothing could come.
const LATE_MS: i64 = 5_000;

/// Another number each time, never 0.
pub(crate) fn stamp() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Relaxed) + 1
}

/// What one chat's drawings remember of the last.
#[derive(Clone, Debug, Default)]
pub struct Memory {
    /// Its own, once drawn from.
    of: u64,
    /// The ID a piece was first drawn under, by its source; and how many there were as those of
    /// nothing held any more were last let go.
    ids: HashMap<String, String>,
    kept: usize,
    /// Since when its agent runs no turn and the log could say all there is, by this device's clock.
    quiet_ms: Option<i64>,
    /// When it asked to be drawn again.
    due_ms: Option<i64>,
    waits: Waits,
    /// The messages their agent has whose rows have no place yet, by their source: the drawing each
    /// was first so in.
    taken: HashMap<String, u64>,
}

/// What came live and has no row.
#[derive(Clone, Debug, Default)]
struct Waits {
    /// By its source, else its ID.
    all: HashMap<String, Waited>,
    /// Counts the drawings.
    drawing: u64,
    now_ms: i64,
    /// Since when no more rows are to be expected, if they all were read.
    quiet_ms: Option<i64>,
    /// How long until the next of it gets none.
    again_ms: Option<i64>,
}

/// A piece without a row.
#[derive(Clone, Debug)]
struct Waited {
    seen_ms: i64,
    /// The first drawing that had it.
    first: u64,
    /// It gets none; and where it stays: under the row of this place.
    passed: Option<u64>,
    /// The last drawing that had it.
    drawing: u64,
    /// Of a block being written: the place of the newest row as it was first here.
    under: u64,
}

impl Waits {
    /// Whether what is named `key`, here still, gets no row: surely, where one after it is here.
    fn take(&mut self, key: &str, is_later_here: bool) -> (bool, &mut Waited) {
        if !self.all.contains_key(key) {
            let new = Waited {
                seen_ms: self.now_ms,
                first: self.drawing,
                passed: None,
                drawing: 0,
                under: 0,
            };
            self.all.insert(key.to_owned(), new);
        }
        let waited = self.all.get_mut(key).expect("just put there");
        waited.drawing = self.drawing;
        if is_later_here || waited.passed.is_some() {
            return (true, waited);
        }
        let since = self.quiet_ms.map(|quiet| quiet.max(waited.seen_ms));
        let left = since.map(|since| SETTLED_MS - (self.now_ms - since));
        if let Some(left) = left.filter(|left| *left > 0) {
            self.again_ms = Some(self.again_ms.map_or(left, |again| again.min(left)));
        }
        (left.is_some_and(|left| left <= 0), waited)
    }
}

/// What a chat draws from.
pub struct Source<'a> {
    pub log: &'a ChatInLog,
    /// The app's chat.
    pub topic: &'a str,
    /// By their key.
    pub rows: &'a BTreeMap<u64, LogRow>,
    /// Another one each time they change; 0 where that is not known.
    pub stamp: u64,
    pub stand: &'a Stand,
    /// What is new in the log was read since the connection opened.
    pub answered: bool,
    /// Its messages as they came.
    pub live: &'a [Message],
    /// Of those up to this one, what names no row has one (`Topic::unnamed`).
    pub unnamed: u64,
    /// What its agent writes now.
    pub written: &'a [Written],
    pub running: bool,
    pub now_ms: i64,
}

/// What a chat draws.
#[derive(Clone, Debug, Default)]
pub struct Composed {
    pub messages: Vec<Message>,
    /// Lines between them, each by how many messages stand above it.
    lines: Vec<(usize, LogLine)>,
    /// It draws otherwise after so long, though nothing comes.
    pub again_ms: Option<i64>,
    /// The blocks being written it draws.
    written: Vec<String>,
    /// `compose` draws anew only from the first that changed.
    kept: Kept,
}

impl Composed {
    /// The place of the newest row.
    pub fn newest(&self) -> Option<u64> {
        let places = &self.kept.places;
        places.all[..places.end].last()?.n
    }

    /// Whether it draws this block of what is being written; one it doesn't is over.
    pub fn is_written(&self, block: &str) -> bool {
        self.written.iter().any(|drawn| drawn == block)
    }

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
        let above = self
            .lines
            .partition_point(|(above, _)| *above < drawn.start);
        let mut next = self.lines[above..].iter().peekable();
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

fn is_open(message: &Message) -> bool {
    let undecided = |secret: &wire::SecretCard| secret.decision.is_none();
    message.is_open_approval()
        || message.is_terminal_approval()
        || message.is_open_question()
        || (message.secret.as_ref().is_some_and(undecided) && !message.buttons.is_empty())
}

fn is_card(message: &Message) -> bool {
    message.question.is_some() || message.approval.is_some() || message.answered.is_some()
}

/// Whether a message that names no row, as none did then, is of a kind that gets one: what the agent
/// said or asked, and what the owner sent it, unless that waits or never came to it.
fn is_of_a_row(message: &Message) -> bool {
    if message.from == Sender::Owner {
        use wire::Receipt::{Cancelled, Dropped, Waiting};
        let is_kept = matches!(message.receipt, Some(Waiting | Dropped | Cancelled))
            || matches!(
                message.delivery,
                Some(Delivery::Rejected | Delivery::Failed)
            )
            // Whether its agent gets it is not said yet.
            || message.delivery == Some(Delivery::Queued) && message.receipt.is_none();
        return message.note.is_none() && !is_kept;
    }
    let is_said = matches!(message.format, Format::Markdown | Format::Progress);
    is_card(message) || is_said && message.alert.is_none() && message.timer.is_none()
}

/// The agent's file that is on a reply's row too, once the log has it there.
fn is_replys_file(message: &Message) -> bool {
    let same = message.same.as_deref().unwrap_or_default();
    message.from == Sender::Agent
        && !message.blobs.is_empty()
        && kept::file_keys(same).next().is_some()
}

/// The ID a block being written is drawn under, and its row after it.
fn written_id(block: &Written) -> String {
    format!("written~{}", block.block)
}

/// This device's own message, which the server has yet to take.
fn is_local(message: &Message) -> bool {
    message.from == Sender::Owner && message.id.starts_with("local-")
}

/// What stands before a row, or after the last, of a live message (by where it is among them).
#[derive(Clone, Copy)]
enum Put {
    Whole(usize),
    Piece {
        live: usize,
        piece: usize,
        unlogged: bool,
    },
    /// Its pictures, after those of the one drawn as the row.
    Beside(usize),
    Interrupted,
    /// The row of this key, which its agent has and the log gave no place yet.
    Taken(u64),
    /// A block being written.
    Written(usize),
}

/// What a drawing took from the live messages for a row or before it, by their stamps.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mark {
    Whole(u64),
    Piece(u64, usize, bool),
    Beside(u64),
    Interrupted,
    /// The row has a part of this message, which a reply may name.
    Named(u64),
    /// The row is drawn with this message.
    Filled(u64),
    Edited(u64),
    /// Its card is drawn.
    Carded,
}

/// Where a piece's row is.
#[derive(Clone, Copy, PartialEq)]
enum Row {
    None,
    Waits,
    At(usize),
}

impl Row {
    fn at(self) -> Option<usize> {
        match self {
            Self::At(at) => Some(at),
            _ => None,
        }
    }
}

struct Composer<'a> {
    of: &'a Source<'a>,
    places: &'a Places,
    live: &'a [Live],
    /// The rows that wait for a place, by `source`.
    waiting: HashMap<&'a str, &'a LogRow>,
    /// Live messages of one row each, by its source.
    whole: HashMap<&'a str, Vec<usize>>,
    /// The live message with a call's code change, and which of its own that is.
    edits: HashMap<&'a str, (usize, usize)>,
    /// The calls whose card is drawn.
    carded: HashSet<&'a str>,
    /// What stands before each row, and after the last.
    slots: BTreeMap<usize, Vec<Put>>,
    /// The rows the drawn blocks being written are to become.
    becoming: HashSet<&'a str>,
    /// The first row that is drawn under another ID now.
    renamed: Option<usize>,
    /// After all those: cards with no row, then the rows their agent does not have yet, then this
    /// device's own.
    last: Vec<usize>,
    own: Vec<usize>,
    marks: Vec<(usize, Mark)>,
}

/// Draws what a chat has in its rows and what came live, as `drawn` has it of the last time.
pub fn compose(memory: &mut Memory, drawn: &mut Composed, of: &Source) {
    if memory.of == 0 {
        memory.of = stamp();
    }
    if drawn.kept.of.0 != memory.of || drawn.kept.of.1 != of.topic {
        drawn.kept = Kept {
            of: (memory.of, of.topic.to_owned()),
            ..Kept::default()
        };
    }
    let kept = &mut drawn.kept;
    let same = kept.places.take(of.rows, of.stamp);
    let here = |message: &&Message| {
        let is_of_it = message.log_chat_is(&of.log.chat);
        let is_here = is_of_it && (of.stand.read || is_local(message));
        // A note between people has no row, so one a restarted server read back is drawn too.
        let is_live = !message.history || message.note.is_some();
        is_live && (is_open(message) || is_here)
    };
    let live = of.live.iter().filter(here);
    kept.live = kept::refreshed(std::mem::take(&mut kept.live), live, &mut kept.stamp);
    let places = &kept.places;
    for one in kept.live.iter_mut().filter(|one| !is_local(&one.message)) {
        let request = one.message.client_id.as_ref();
        let row = request.and_then(|request| places.sent(of.rows, request));
        one.name(row, &mut kept.stamp);
    }
    let waiting = places.all[places.end..].iter();
    let waiting = waiting.filter_map(|place| {
        let row = &of.rows[&place.key];
        Some((row.source.as_deref()?, row))
    });
    let mut composer = Composer {
        of,
        places,
        live: &kept.live,
        waiting: waiting.collect(),
        whole: HashMap::new(),
        edits: HashMap::new(),
        carded: HashSet::new(),
        slots: BTreeMap::new(),
        becoming: HashSet::new(),
        renamed: None,
        last: Vec::new(),
        own: Vec::new(),
        marks: Vec::new(),
    };
    drawn.again_ms = composer.place(memory);
    let written = composer
        .slots
        .values()
        .flatten()
        .filter_map(|put| match put {
            Put::Written(at) => Some(of.written[*at].block.clone()),
            _ => None,
        });
    drawn.written = written.collect();
    memory.due_ms = drawn.again_ms.map(|ms| of.now_ms + ms);
    let mut marks = std::mem::take(&mut composer.marks);
    marks.retain(|(at, _)| *at < places.end);
    marks.sort_by_key(|(at, _)| *at);
    let both = marks.iter().zip(&kept.marks);
    let alike = both.take_while(|(is, was)| is == was).count();
    let differ = [marks.get(alike), kept.marks.get(alike)];
    let differ = differ.into_iter().flatten().map(|(at, _)| *at).min();
    let from = [differ, composer.renamed].into_iter().flatten().min();
    let from = from.unwrap_or(same).min(same);
    let (messages, lines) = (&mut drawn.messages, &mut drawn.lines);
    let (from, state) = kept.stops.back(from, messages, lines);
    let mut stops = std::mem::take(&mut kept.stops);
    composer.draw(memory, from, state, &mut stops, messages, lines);
    (kept.stops, kept.marks) = (stops, marks);
}

impl<'a> Composer<'a> {
    fn row_of(&self, source: &str) -> Row {
        if self.waiting.contains_key(source) {
            return Row::Waits;
        }
        let at = self.places.by_source.get(source);
        at.map_or(Row::None, |at| Row::At(*at))
    }

    fn placed(&self, at: usize) -> &'a LogRow {
        &self.of.rows[&self.places.all[at].key]
    }

    fn put(&mut self, slot: usize, put: Put) {
        let stamp = |live: usize| self.live[live].stamp;
        self.marks.push((
            slot,
            match put {
                Put::Whole(live) => Mark::Whole(stamp(live)),
                Put::Piece {
                    live,
                    piece,
                    unlogged,
                } => Mark::Piece(stamp(live), piece, unlogged),
                Put::Beside(live) => Mark::Beside(stamp(live)),
                Put::Interrupted => Mark::Interrupted,
                Put::Taken(_) | Put::Written(_) => unreachable!("put at the end, unmarked"),
            },
        ));
        self.slots.entry(slot).or_default().push(put);
    }

    /// Puts what came live where it belongs among the rows; how long until some of it goes.
    fn place(&mut self, memory: &mut Memory) -> Option<i64> {
        let (of, places, live) = (self.of, self.places, self.live);
        let (stand, end, now) = (of.stand, places.end, of.now_ms);
        let is_late = memory.due_ms.is_some_and(|due| now > due + LATE_MS);
        // Nothing is waited for before the connection's first changes are answered.
        let waits = !of.running && of.answered;
        if !waits {
            memory.quiet_ms = None;
        } else if is_late {
            memory.quiet_ms = Some(now);
        }
        let is_whole = stand.read && !stand.catching_up && !stand.failed && stand.as_of.is_none();
        let since = waits.then(|| *memory.quiet_ms.get_or_insert(now));
        let quiet_ms = since.filter(|_| is_whole);
        memory.waits = Waits {
            all: std::mem::take(&mut memory.waits.all),
            drawing: memory.waits.drawing + 1,
            now_ms: now,
            quiet_ms,
            again_ms: None,
        };
        // What has a row further up is left out, not said to have none.
        let further_up = places.all[..end].first().filter(|_| stand.more);
        let further_up = further_up.map(|row| row.ts);

        for (at, one) in live.iter().enumerate() {
            let source = one.pieces.first().and_then(|piece| piece.source.as_deref());
            // One not confirmed names no row; what its row can't tell, this device can.
            let of_own = || {
                let own = is_local(&one.message) && one.message.is_unconfirmed();
                let request = one.message.client_id.as_ref().filter(|_| own)?;
                places.sent(of.rows, request)?.source.as_deref()
            };
            let source = source.or_else(of_own);
            if one.message.responses.is_none()
                && let Some(source) = source
            {
                let all = self.whole.entry(source).or_default();
                all.push(at);
                if let (1, Row::At(row)) = (all.len(), self.row_of(source)) {
                    self.marks.push((row, Mark::Filled(one.stamp)));
                }
            }
            for (index, edit) in one.message.edits.iter().enumerate() {
                self.edits.insert(&edit.key, (at, index));
                if let Row::At(row) = self.row_of(&edit.key) {
                    self.marks.push((row, Mark::Edited(one.edits[index])));
                }
            }
        }
        let rows = live.iter().map(|one| {
            let sources = one.pieces.iter().map(|piece| piece.source.as_deref());
            sources
                .map(|source| source.map_or(Row::None, |source| self.row_of(source)))
                .collect()
        });
        let rows: Vec<Vec<Row>> = rows.collect();
        let later = self.later(&rows);

        let written = self.written(memory);
        let mut last_held = None;
        for (at, one) in live.iter().enumerate() {
            let message = &one.message;
            if is_local(message) {
                if !self.is_sent(message) {
                    self.own.push(at);
                }
                continue;
            }
            if is_card(message) && (message.call.is_some() || is_open(message)) {
                let call = message.call.as_deref();
                let row = call.and_then(|call| self.row_of(call).at());
                let is_decided = call.is_some_and(|call| places.decided.contains_key(call));
                if let (Some(row), true) = (row, message.log_chat_is(&of.log.chat)) {
                    let has_ended = self.placed(row).failed.is_some() || is_decided;
                    if is_open(message) || !has_ended {
                        self.carded.extend(call);
                        self.marks.push((row, Mark::Carded));
                        self.put(row + 1, Put::Whole(at));
                    }
                } else if is_open(message) {
                    self.carded.extend(call);
                    if let Some(row) = row {
                        self.marks.push((row, Mark::Carded));
                    }
                    self.last.push(at);
                } else if !is_decided && !stand.more {
                    // As a piece whose row never comes.
                    let (is_passed, waited) = memory.waits.take(&message.id, later[at].is_some());
                    match is_passed {
                        true => waited.passed = Some(0),
                        false => self.put(end, Put::Whole(at)),
                    }
                }
                continue;
            }
            if message.is_bare_status() {
                continue;
            }
            let is_before = (1..=of.unnamed).contains(&message.numeric_id());
            if is_before && !message.names_row() {
                // Whose reply a file is of is not told: it may be further up.
                if is_of_a_row(message) || stand.more && is_replys_file(message) {
                    continue;
                }
            }
            let is_step = message.format == Format::Progress;
            if one.pieces.iter().all(|piece| piece.source.is_none()) && !is_step {
                // It never has a row.
                let same = message.same.as_deref().unwrap_or_default();
                if is_replys_file(message)
                    && kept::file_keys(same).all(|file| places.by_file.contains_key(file))
                {
                    continue;
                }
                if message.note.is_some() && further_up.is_some_and(|oldest| message.ts < oldest) {
                    continue;
                }
                let row = places.all[..end]
                    .iter()
                    .rposition(|row| row.ts <= message.ts);
                self.put(row.map_or(0, |row| row + 1), Put::Whole(at));
                continue;
            }
            if let Some(row) = rows[at].iter().filter_map(|row| row.at()).min() {
                self.marks.push((row, Mark::Named(message.numeric_id())));
            }
            let mut own_later = vec![None; one.pieces.len()];
            if message.from == Sender::Agent {
                let mut next = None;
                for (piece, row) in rows[at].iter().enumerate().rev() {
                    own_later[piece] = next;
                    next = row.at().or(next);
                }
            }
            for (index, piece) in one.pieces.iter().enumerate() {
                if let (Some(source), true) = (&piece.source, rows[at][index] != Row::None) {
                    let row = rows[at][index].at();
                    last_held = row.max(last_held);
                    let is_other = |all: &Vec<usize>| all[0] != at;
                    if let Some(row) = row
                        && self.whole.get(source.as_str()).is_some_and(is_other)
                        && !message.blobs.is_empty()
                    {
                        self.put(row + 1, Put::Beside(at));
                    }
                    continue;
                }
                // Said as its block was written, which stands until the row does.
                if (piece.source.as_deref()).is_some_and(|source| self.becoming.contains(source)) {
                    continue;
                }
                if piece.said_ms != 0 && further_up.is_some_and(|oldest| piece.said_ms <= oldest) {
                    continue;
                }
                let later = own_later[index].or(later[at]);
                let key = piece.source.as_ref().unwrap_or(&piece.id);
                let (is_passed, waited) = memory.waits.take(key, later.is_some());
                let mut unlogged = false;
                let slot = if !is_passed {
                    if let Some(source) = &piece.source
                        && !memory.ids.contains_key(source)
                    {
                        memory.ids.insert(source.clone(), piece.id.clone());
                    }
                    end
                } else if is_step {
                    waited.passed = Some(0);
                    continue;
                } else {
                    let under = last_held.map(|row: usize| row + 1);
                    let slot = match waited.passed {
                        Some(above) => places.after(above).max(under.unwrap_or(0)),
                        None => under.or(later).unwrap_or(end),
                    };
                    let is_further_up = stand.more && piece.said_ms == 0;
                    let waits = message.receipt == Some(wire::Receipt::Waiting);
                    unlogged = !is_further_up && !waits;
                    if !waits {
                        waited.passed = Some(places.above(slot));
                    }
                    slot
                };
                self.put(
                    slot,
                    Put::Piece {
                        live: at,
                        piece: index,
                        unlogged,
                    },
                );
            }
            if message.interrupted {
                let own = rows[at].iter().filter_map(|row| row.at()).max();
                let since = one.pieces.last().map_or(0, |piece| piece.said_ms);
                let is_said = places.interrupted.iter().any(|&row| match own {
                    Some(own) => row > own,
                    None => places.all[row].ts >= since,
                });
                if !is_said {
                    let is_all_held = rows[at].iter().all(|row| row.at().is_some());
                    let slot = own.filter(|_| is_all_held).map_or(end, |own| own + 1);
                    self.put(slot, Put::Interrupted);
                }
            }
        }
        if !written.is_empty() {
            let slot = self.slots.entry(end).or_default();
            // An interruption is of what stands above it.
            let interrupted = matches!(slot.last(), Some(Put::Interrupted));
            let at = slot.len() - usize::from(interrupted);
            slot.splice(at..at, written.into_iter().map(Put::Written));
        }
        self.take_places(memory);
        let drawing = memory.waits.drawing;
        (memory.waits.all).retain(|_, waited| waited.drawing == drawing);
        if memory.ids.len() > 2 * memory.kept + 64 {
            let pieces = live.iter().flat_map(|one| &one.pieces);
            let named: HashSet<&str> = pieces.filter_map(|p| p.source.as_deref()).collect();
            let is_here = |source: &str| named.contains(source) || self.row_of(source) != Row::None;
            memory.ids.retain(|source, _| is_here(source));
            memory.kept = memory.ids.len();
        }
        memory.waits.again_ms
    }

    /// The blocks being written that are no row yet, in their order. One is over once its row, or that
    /// of a later one, is here; or, whatever became of it, a while after its agent stopped.
    fn written(&mut self, memory: &mut Memory) -> Vec<usize> {
        if !self.of.stand.read {
            return Vec::new();
        }
        let (mut drawn, mut is_later_here) = (Vec::new(), false);
        let unnamed = self.of.written.iter().position(|b| b.source.is_none());
        for (at, block) in self.of.written.iter().enumerate().rev() {
            let under = memory.waits.all.get(&block.block).map(|w| w.under);
            let is_known = under.is_some();
            let mut source = block.source.as_deref();
            if let Some(under) = under.filter(|_| unnamed == Some(at)) {
                source = self.came_before_its_name(block, under, &memory.ids);
            }
            if let Some(source) = source
                && (is_known || self.row_of(source) == Row::None)
                && !memory.ids.contains_key(source)
            {
                // Its row stays where it is, under the same ID.
                (memory.ids).insert(source.to_owned(), written_id(block));
                if let Row::At(at) = self.row_of(source) {
                    self.renamed = Some(self.renamed.map_or(at, |first| first.min(at)));
                }
            }
            if source.is_some_and(|source| self.row_of(source) != Row::None) {
                is_later_here = true;
                continue;
            }
            let (is_over, waited) = memory.waits.take(&block.block, is_later_here);
            if !is_known {
                waited.under = self.places.above(self.places.end);
            }
            if !is_over {
                self.becoming.extend(source);
                drawn.push(at);
            }
        }
        drawn.reverse();
        drawn
    }

    /// The source of a row that came since `block` did, `under` the newest then, and says what it does
    /// so far, but is not told yet to be that row: the log may be faster.
    fn came_before_its_name(
        &self,
        block: &Written,
        under: u64,
        ids: &HashMap<String, String>,
    ) -> Option<&'a str> {
        let text = block.text.trim();
        let new = (self.places.after(under)..self.places.end).map(|at| self.placed(at));
        let mut new = new.filter(|row| row.kind == "reply" && !text.is_empty());
        new.find_map(|row| {
            let source = row.source.as_deref()?;
            let message = row.message.as_ref()?;
            let said = message.responses.first().unwrap_or(&message.text);
            let mut named = self.of.written.iter().filter_map(|b| b.source.as_deref());
            let is_anothers = ids.contains_key(source) || named.any(|named| named == source);
            (said.starts_with(text) && !is_anothers).then_some(source)
        })
    }

    /// Puts the messages their agent has, but the log gave no place yet, among what else has none:
    /// above all that came after it had them. One it does not have yet stays last.
    fn take_places(&mut self, memory: &mut Memory) {
        let (places, live) = (self.places, self.live);
        let drawing = memory.waits.drawing;
        let was = std::mem::take(&mut memory.taken);
        let mut from = 0;
        for place in &places.all[places.end..] {
            let source = self.of.rows[&place.key].source.as_deref();
            let Some(source) = source else { continue };
            let sent = self.whole.get(source).map(|all| all[0]);
            let is_read = |at: &usize| live[*at].message.receipt == Some(wire::Receipt::Read);
            let Some(sent) = sent.filter(is_read) else {
                continue;
            };
            let taken = was.get(source).copied().unwrap_or(drawing);
            memory.taken.insert(source.to_owned(), taken);
            let said_ms = live[sent].pieces[0].said_ms;
            let is_after = |put: &Put| {
                let (at, key, piece_ms) = match *put {
                    Put::Whole(at) => (at, &live[at].message.id, 0),
                    Put::Piece {
                        live: at, piece, ..
                    } => {
                        let piece = &live[at].pieces[piece];
                        (
                            at,
                            piece.source.as_ref().unwrap_or(&piece.id),
                            piece.said_ms,
                        )
                    }
                    Put::Written(at) => (usize::MAX, &self.of.written[at].block, 0),
                    Put::Beside(_) | Put::Interrupted | Put::Taken(_) => return false,
                };
                let first = memory
                    .waits
                    .all
                    .get(key)
                    .map_or(taken, |waited| waited.first);
                // Both by the clock of the chat's own computer.
                match piece_ms != 0 && said_ms != 0 {
                    true => piece_ms > said_ms && first >= taken,
                    false => (first, at) > (taken, sent),
                }
            };
            let slot = self.slots.entry(places.end).or_default();
            let at = slot[from..].iter().position(is_after);
            let at = at.map_or(slot.len(), |at| from + at);
            slot.insert(at, Put::Taken(place.key));
            from = at + 1;
        }
    }

    /// For each live message a row that comes later in the log, if one is here: of what the agent
    /// said after it. The owner's messages count from a final reply on, and for what was said before
    /// that: only after it are they in the order they were sent.
    fn later(&self, rows: &[Vec<Row>]) -> Vec<Option<usize>> {
        let mut later = vec![None; rows.len()];
        let (mut of_agent, mut of_any) = (None, None);
        for (at, one) in self.live.iter().enumerate().rev() {
            let message = &one.message;
            if message.is_final() && !is_card(message) && one.pieces[0].source.is_some() {
                if rows[at][0] == Row::None {
                    of_any = of_any.or_else(|| self.sent_after(one.pieces[0].said_ms));
                }
                of_agent = of_agent.min(of_any).or(of_agent).or(of_any);
            }
            later[at] = of_agent;
            let own = rows[at].iter().filter_map(|row| row.at()).min();
            of_any = own.or(of_any);
            if message.from == Sender::Agent {
                of_agent = own.or(of_agent);
            }
        }
        later
    }

    /// Whether the log has a row of what this device sent, before the server said so.
    fn is_sent(&self, message: &Message) -> bool {
        let request = message.client_id.as_ref();
        request.is_some_and(|request| self.places.sent(self.of.rows, request).is_some())
    }

    /// The first row the owner sent after `said_ms`, both by the clock of the chat's own computer:
    /// one no live message names yet.
    fn sent_after(&self, said_ms: i64) -> Option<usize> {
        let rows = self.places.all[..self.places.end].iter().enumerate().rev();
        let after = rows.take_while(|(_, row)| said_ms != 0 && row.ts > said_ms);
        let sent = after.filter(|(at, _)| self.placed(*at).kind == "message");
        sent.last().map(|(at, _)| at)
    }

    /// The live message a source is one row of, or the first of them.
    fn filled(&self, source: Option<&str>) -> Option<&'a Message> {
        let all = self.whole.get(source?)?;
        Some(&self.live[*all.first()?].message)
    }

    /// The ID that is drawn of what a reply names by `id`.
    fn drawn_as(&self, memory: &Memory, id: &str) -> Option<String> {
        let key = id
            .strip_prefix(&self.of.log.chat)
            .and_then(|key| key.strip_prefix('.'));
        let source = match key.and_then(|key| key.parse().ok()) {
            Some(key) => self.of.rows.get::<u64>(&key)?.source.as_deref()?,
            None => {
                let mut pieces = self.live.iter().flat_map(|one| &one.pieces);
                pieces.find(|piece| piece.id == id)?.source.as_deref()?
            }
        };
        if let Some(drawn) = memory.ids.get(source) {
            return Some(drawn.clone());
        }
        let row = match self.row_of(source) {
            Row::None => return None,
            Row::Waits => self.waiting[source],
            Row::At(at) => self.placed(at),
        };
        Some(log_view::id(row))
    }

    /// What was put before a row, as it is drawn.
    fn unit(&self, put: Put, memory: &Memory) -> Unit {
        match put {
            Put::Whole(live) => Unit::Message(Box::new(self.live[live].message.clone())),
            Put::Piece {
                live,
                piece,
                unlogged,
            } => {
                let mut message = self.live[live].drawn(piece);
                message.unlogged = unlogged;
                if !self.live[live].pieces[piece].is_tool {
                    return Unit::Message(Box::new(message));
                }
                self.edited(&mut message);
                Unit::Tool(Box::new(message))
            }
            Put::Beside(live) => {
                let source = self.live[live].pieces[0].source.as_deref();
                let row = source.and_then(|source| self.row_of(source).at());
                Unit::Message(Box::new(Message {
                    text: String::new(),
                    row: row.map(|row| log_view::id(self.placed(row))),
                    ..self.live[live].whole()
                }))
            }
            Put::Interrupted => Unit::Interrupted,
            Put::Written(at) => Unit::Message(Box::new(self.writing(&self.of.written[at], memory))),
            Put::Taken(_) => unreachable!("drawn as a row"),
        }
    }

    /// A block being written, as one of a turn's responses is drawn.
    fn writing(&self, block: &Written, memory: &Memory) -> Message {
        let seen_ms = memory.waits.all.get(&block.block).map(|w| w.seen_ms);
        let newest = self.places.all[..self.places.end].last();
        // By this device's clock, but never above what it stands under.
        let ts = seen_ms.unwrap_or(self.of.now_ms);
        let ts = ts.max(newest.map_or(0, |row| row.ts));
        let (from, kind) = (wire::Sender::Agent, wire::Kind::Text);
        let topic = Some(self.of.topic.to_owned());
        let message =
            wire::Message::new(written_id(block), topic, from, ts, kind, block.text.clone());
        let mut message = Message::from_wire(message);
        (message.step, message.format, message.writing) = (true, Format::Markdown, true);
        message.writing_settled = u32::try_from(block.settled).unwrap_or(u32::MAX);
        message.writing_done = block.source.is_some();
        message
    }

    /// Gives a tool line its live code change.
    fn edited(&self, message: &mut Message) {
        let key = message.tool_keys.first().map(|(_, _, key)| key.as_str());
        if let Some((live, edit)) = key.and_then(|key| self.edits.get(key)) {
            let live = &self.live[*live].message;
            message.edits = vec![live.edits[*edit].clone()];
            message.edit_lines = vec![0];
            message.edits_link.clone_from(&live.edits_link);
        }
    }

    /// A message whose row has no place yet: as it came live, with what can be done about it.
    fn waiting_row(&self, row: &LogRow, memory: &mut Memory) -> Vec<Unit> {
        let source = row.source.as_deref().unwrap_or_default();
        let Some(live) = self.whole.get(source) else {
            return self.row(row, memory);
        };
        if !memory.ids.contains_key(source) {
            let id = self.live[live[0]].message.id.clone();
            memory.ids.insert(source.to_owned(), id);
        }
        let drawn = live.iter().map(|live| {
            Unit::Message(Box::new(Message {
                row: Some(log_view::id(row)),
                ..self.live[*live].whole()
            }))
        });
        drawn.collect()
    }

    /// What a row draws.
    fn row(&self, row: &LogRow, memory: &Memory) -> Vec<Unit> {
        #[cfg(test)]
        tests::DRAWN.with(|drawn| drawn.set(drawn.get() + 1));
        let name = log_view::id(row);
        let source = row.source.as_deref();
        let id = source.and_then(|source| memory.ids.get(source)).cloned();
        let id = id.unwrap_or_else(|| name.clone());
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
        // Its card says what it asks.
        if source.is_some_and(|source| self.carded.contains(source)) {
            return Vec::new();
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
            if let Some(live) = self.filled(source) {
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
        self.line(row).into_iter().collect()
    }

    fn line(&self, row: &LogRow) -> Option<Unit> {
        let about = row.about.and_then(|key| self.of.rows.get(&key));
        let (kind, lead, what) = log_view::noted_of(row, about)?;
        Some(Unit::Line(LogLine {
            id: log_view::id(row),
            after: None,
            kind,
            lead: lead.to_owned(),
            what,
        }))
    }

    /// Draws all from row `from` on after what `messages` and `lines` have of those before it.
    fn draw(
        &self,
        memory: &mut Memory,
        from: usize,
        state: State,
        stops: &mut Stops,
        messages: &mut Vec<Message>,
        lines: &mut Vec<(usize, LogLine)>,
    ) {
        let end = self.places.end;
        let mut out = Drawing {
            composer: self,
            state,
            messages,
            lines,
        };
        let mut taken = HashSet::new();
        for at in from..=end {
            stops.note(at, at == end, &out.state, out.messages, out.lines.len());
            for put in self.slots.get(&at).into_iter().flatten() {
                if let Put::Taken(row) = put {
                    taken.insert(*row);
                    for unit in self.waiting_row(&self.of.rows[row], memory) {
                        out.add(unit, memory);
                    }
                    continue;
                }
                out.add(self.unit(*put, memory), memory);
            }
            if at == end {
                break;
            }
            let row = self.placed(at);
            let is_woken = row.kind == "notice" && row.name.as_deref() == Some("woken");
            for unit in self.row(row, memory) {
                match unit {
                    Unit::Line(line) if is_woken => out.state.woken = Some(line),
                    _ if is_woken => {}
                    unit => out.add(unit, memory),
                }
            }
        }
        for live in &self.last {
            out.add(self.unit(Put::Whole(*live), memory), memory);
        }
        let waiting = self.places.all[end..].iter();
        for place in waiting.filter(|place| !taken.contains(&place.key)) {
            for unit in self.waiting_row(&self.of.rows[&place.key], memory) {
                out.add(unit, memory);
            }
        }
        for live in &self.own {
            out.add(self.unit(Put::Whole(*live), memory), memory);
        }
        // A running turn's status, which lives in a bar of its own.
        let mut live = self.of.live.iter().rev();
        let turn = live.find(|message| message.format == Format::Progress);
        if self.of.running
            && let Some(turn) = turn.filter(|turn| !turn.history)
            && let Some(status) = turn.status()
        {
            out.messages.push(status);
        }
    }
}

/// A drawing under way.
struct Drawing<'a> {
    composer: &'a Composer<'a>,
    state: State,
    messages: &'a mut Vec<Message>,
    lines: &'a mut Vec<(usize, LogLine)>,
}

impl Drawing<'_> {
    fn add(&mut self, unit: Unit, memory: &Memory) {
        let above = self.messages.len();
        match unit {
            Unit::Message(mut message) => {
                let woken = self.state.woken.take();
                let woken = woken.filter(|_| message.from == Sender::Agent);
                self.lines.extend(woken.map(|line| (above, line)));
                self.state.joins = message.step && !message.is_thinking;
                let named = message.reply_to.as_deref();
                if let Some(drawn) = named.and_then(|id| self.composer.drawn_as(memory, id)) {
                    message.reply_to = Some(drawn);
                }
                self.messages.push(*message);
            }
            Unit::Tool(tool) => {
                if let Some(line) = self.state.woken.take() {
                    self.lines.push((above, line));
                    self.state.joins = false;
                }
                match self.messages.last_mut().filter(|_| self.state.joins) {
                    Some(above) => join(above, *tool),
                    None => self.messages.push(*tool),
                }
                self.state.joins = true;
            }
            Unit::Line(line) => {
                let is_deleted =
                    |line: &LogLine| line.what.is_empty() && line.lead == log_view::DELETED;
                let said = self.lines.last().filter(|(at, _)| *at == above);
                // Several deleted in a row say so once.
                if !(is_deleted(&line) && said.is_some_and(|(_, last)| is_deleted(last))) {
                    self.lines.push((above, line));
                }
                self.state.joins = false;
            }
            Unit::Interrupted => {
                if let Some(above) = self.messages.last_mut() {
                    above.interrupted = true;
                }
                self.state.joins = false;
            }
        }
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
    message.error.clone_from(&live.error);
    message.went_to.clone_from(&live.went_to);
    message.first_ms = live.first_ms;
    message.refusal = live.refusal;
}

#[cfg(test)]
#[path = "live_log_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "live_log_walk_tests.rs"]
mod walk_tests;
