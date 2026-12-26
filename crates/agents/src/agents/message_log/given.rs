//! Messages given to agents: which of the harness's rows each one became.
//!
//! A message is in the log before its harness gets it, under an id made here. The harness's bridge
//! says which row that id was stored as, and the row takes the message's place once it is read from
//! the transcript: a bridge can name one that a crash kept from the disk. A row whose word was lost
//! has the bridge's mark, and is the message given with its text. What no row was found for may have
//! arrived.

use super::{HashMap, Instant, Keeper, Key, Target, session_key, stamp};
use crate::agents::{discovery::Agent, history, interactive::Told, prompts::Delivery};
use std::{
    sync::{Mutex, mpsc},
    time::Duration,
};
use vendetta_harness::{
    native::StoredRow,
    wire::{LogPart, LogRecord, LogSaid},
};
use vendetta_message_log::{Content, Error, Message, Source, State};

/// How long a message waits to be on the disk before it goes all the same: the transcript has it.
const WRITTEN: Duration = Duration::from_millis(250);
/// How long a row that seems to be a message waits for its bridge's word.
const WORD: Duration = Duration::from_secs(10);
/// How long a message its harness did not take may be given again, another way or once nobody types
/// there any more, and is still the same one. Its keeper waits longer than whoever gives it.
const AGAIN: Duration = Duration::from_secs(10 * 60);
/// Why such a one waits meanwhile.
const REFUSED_NOW: &str = "refused";
const DROPPED: &str = "dropped";

enum Word {
    Given {
        agent: Box<Agent>,
        start: String,
        id: String,
        text: String,
        at_ms: i64,
        written: mpsc::SyncSender<()>,
    },
    /// Its harness surely never got it.
    Refused { key: Key, id: String },
}

vendetta_instance::instance_local! {
    /// None while no log is kept here.
    static WORDS: Mutex<Option<Vec<Word>>> = const { Mutex::new(None) };
}

vendetta_instance::instance_local! {
    /// What was refused just now: the conversation, id and text.
    static REFUSED: Mutex<Vec<(Key, String, String, Instant)>> = const { Mutex::new(Vec::new()) };
}

fn words() -> std::sync::MutexGuard<'static, Option<Vec<Word>>> {
    WORDS.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Whether a log is open that takes messages.
pub(super) fn open(is: bool) {
    *words() = is.then(Vec::new);
}

fn say(word: Word) -> bool {
    let mut words = words();
    let Some(words) = words.as_mut() else {
        return false;
    };
    words.push(word);
    super::wake();
    true
}

/// The message an id is of: its last two digits count how often it was given, so that what a
/// harness says of one attempt is never taken for another.
fn message_of(id: &str) -> String {
    let message = id.get(..id.len().saturating_sub(2));
    format!("{}00", message.unwrap_or_default())
}

/// The first comes again after more attempts than a harness remembers.
fn next_attempt(id: &str) -> Option<String> {
    let (message, attempt) = id.split_at_checked(id.len().checked_sub(2)?)?;
    let next = u8::from_str_radix(attempt, 16).ok()?.wrapping_add(1);
    Some(format!("{message}{next:02x}"))
}

/// Notes a message about to be given to `agent`: the id to give it under, or none where no log is
/// kept. Text that starts with a slash is no message: its harness runs it, or refuses it.
pub(crate) fn give(agent: &Agent, start: &str, text: &str) -> Option<String> {
    if agent.session_id.is_empty() || text.trim_start().starts_with('/') {
        return None;
    }
    let again = given_again(&session_key(agent), text).and_then(|id| next_attempt(&id));
    let id = match again {
        Some(id) => id,
        None => message_of(&vendetta_protocol_rt::process::uuid().ok()?.replace('-', "")),
    };
    let (written, waits) = mpsc::sync_channel(1);
    let noted = say(Word::Given {
        agent: Box::new(agent.clone()),
        start: start.to_owned(),
        id: id.clone(),
        text: text.to_owned(),
        at_ms: chrono::Utc::now().timestamp_millis(),
        written,
    });
    if noted {
        let _ = waits.recv_timeout(WRITTEN);
    }
    noted.then_some(id)
}

/// Notes that `agent` surely never got the message.
pub(crate) fn refused(agent: &Agent, id: &str, text: &str) {
    let key = session_key(agent);
    let noted = say(Word::Refused {
        key: key.clone(),
        id: id.to_owned(),
    });
    if noted {
        let refused = (key, id.to_owned(), text.to_owned(), Instant::now());
        REFUSED
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push(refused);
    }
}

/// The id of the message refused just now that this is.
fn given_again(key: &Key, text: &str) -> Option<String> {
    let mut refused = REFUSED.lock().unwrap_or_else(|poison| poison.into_inner());
    refused.retain(|(.., at)| at.elapsed() < AGAIN);
    let at = refused
        .iter()
        .position(|(chat, _, words, _)| chat == key && words == text)?;
    Some(refused.remove(at).1)
}

/// A message given, and no word of what became of it.
pub(super) struct Open {
    pub(super) request: String,
    /// What it was last given under; the first, for one of the worker before.
    id: String,
    row: i64,
    at_ms: i64,
    text: String,
    /// The agent it was given to; none for one of the worker before this one.
    to: Option<(Agent, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Look {
    Named,
    Ended,
}

/// What is known of one conversation's messages.
#[derive(Default)]
pub(super) struct Messages {
    /// In the order they were given.
    pub(super) open: Vec<Open>,
    /// Those refused, until they are not given again.
    pub(super) refused: Vec<(Open, Instant)>,
    /// What its bridge last said, which outlives it.
    rows: Vec<StoredRow>,
    /// Why its transcript, unknown until then, was last looked for.
    looked: Option<Look>,
    /// Since when a row waits for the bridge's word.
    waits: Option<Instant>,
}

impl Keeper {
    /// The messages the worker before this one gave, with nothing said of them since.
    pub(super) fn find_given(&mut self) -> Result<(), Error> {
        for (key, chat) in &self.chats {
            let mut open = Vec::new();
            for row in self.log.page(&chat.id, None, 0)?.waiting {
                let Some(request) = row.request else {
                    continue;
                };
                if row.state == Some(State::Waiting) {
                    let refused = row.why.as_deref() == Some(REFUSED_NOW);
                    // It may have gone before that was written.
                    let to = if refused {
                        State::Refused
                    } else {
                        State::Given
                    };
                    self.log.settle(&chat.id, row.key, to, None)?;
                    if refused {
                        continue;
                    }
                }
                open.push(Open {
                    id: request.clone(),
                    request,
                    row: row.key,
                    at_ms: row.at_ms,
                    text: row.text,
                    to: None,
                });
            }
            if !open.is_empty() {
                let messages = Messages {
                    open,
                    ..Messages::default()
                };
                self.given.insert(key.clone(), messages);
            }
        }
        Ok(())
    }

    /// Writes the messages given since.
    pub(super) fn take_given(&mut self) -> Result<(), Error> {
        let said = words().as_mut().map(std::mem::take).unwrap_or_default();
        for word in said {
            match word {
                Word::Given {
                    agent,
                    start,
                    id,
                    text,
                    at_ms,
                    written,
                } => {
                    let key = session_key(&agent);
                    if self.without.contains(&key.0) {
                        continue;
                    }
                    let target = self.targets.entry(key.clone()).or_insert_with(|| Target {
                        path: None,
                        project: String::new(),
                        title: String::new(),
                        updated_ms: at_ms,
                        live: true,
                        process: None,
                    });
                    target.live = true;
                    let target = target.clone();
                    let chat = self.chat(&key, &target, target.path.as_deref())?;
                    let message = Message {
                        request: message_of(&id),
                        why: None,
                        content: super::part::prompt(at_ms, text),
                    };
                    let row = match self.log.accept(&chat, &message) {
                        // Its row is read from the transcript once there is room.
                        Err(Error::DiskFull) => continue,
                        row => row?,
                    };
                    match self.log.settle(&chat, row.key, State::Given, None) {
                        // Its fate came first; a row of its own is still it.
                        Ok(_) | Err(Error::Settled(_)) => {}
                        Err(error) => return Err(error),
                    }
                    let Message {
                        request, content, ..
                    } = message;
                    let Content { text, .. } = content;
                    let messages = self.given.entry(key).or_default();
                    messages.refused.retain(|(open, _)| open.request != request);
                    messages.open.push(Open {
                        request,
                        id,
                        row: row.key,
                        at_ms,
                        text,
                        to: Some((*agent, start)),
                    });
                    let _ = written.try_send(());
                }
                Word::Refused { key, id } => {
                    let (Some(messages), Some(chat)) =
                        (self.given.get_mut(&key), self.chats.get(&key))
                    else {
                        continue;
                    };
                    for open in messages.open.extract_if(.., |open| open.id == id) {
                        // Written at once: the worker after this one knows it never went.
                        let why = Some(REFUSED_NOW);
                        match self.log.settle(&chat.id, open.row, State::Waiting, why) {
                            Ok(_) => messages.refused.push((open, Instant::now())),
                            Err(Error::Settled(_)) => {}
                            Err(error) => return Err(error),
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Ends those `which` takes, which no row was read for.
    fn settle_given(
        &mut self,
        key: &Key,
        to: State,
        why: Option<&str>,
        which: impl Fn(&Open) -> bool,
    ) -> Result<(), Error> {
        let (Some(messages), Some(chat)) = (self.given.get_mut(key), self.chats.get(key)) else {
            return Ok(());
        };
        for open in messages.open.extract_if(.., |open| which(open)) {
            match self.log.settle(&chat.id, open.row, to, why) {
                Ok(_) | Err(Error::Settled(_)) => {}
                Err(error) => return Err(error),
            }
        }
        if messages.open.is_empty() && messages.refused.is_empty() {
            self.given.remove(key);
        }
        Ok(())
    }

    /// Whether the agent `open` was given to is gone.
    fn ended(&self, key: &Key, open: &Open) -> bool {
        match (&open.to, self.targets.get(key)) {
            (Some((agent, start)), _) => history::process_exited(agent.pid, start),
            (None, Some(target)) => !target.live,
            // Not listed yet.
            (None, None) => false,
        }
    }

    /// Asks the bridge of the conversation's agent what became of its messages.
    fn ask(&mut self, key: &Key) -> Result<(), Error> {
        let Some(messages) = self.given.get(key) else {
            return Ok(());
        };
        let target = self.targets.get(key);
        let running = target.and_then(|target| target.process.clone().filter(|_| target.live));
        let agent = messages.open.iter().rev().find_map(|open| open.to.clone());
        let agent = agent.or_else(|| {
            let (pid, start) = running?;
            Some((
                crate::agents::prompts::session_agent(&key.0, pid, &key.1)?,
                start,
            ))
        });
        let Some(Told { fates, rows }) =
            agent.and_then(|(agent, start)| (self.asks)(&agent, &start))
        else {
            return Ok(());
        };
        if let Some(messages) = self.given.get_mut(key) {
            // It keeps the newest alone, and a message may be read long after it was named.
            let mut told = std::mem::take(&mut messages.rows);
            told.retain(|row| messages.open.iter().any(|open| open.request == row.id));
            for mut row in rows {
                row.id = message_of(&row.id);
                if !told.contains(&row) {
                    told.push(row);
                }
            }
            messages.rows = told;
        }
        for (id, fate) in fates {
            let (to, why) = match fate {
                Delivery::Dropped => (State::Refused, Some(DROPPED)),
                Delivery::Cancelled => (State::Cancelled, None),
                Delivery::Read | Delivery::Waiting => continue,
            };
            self.settle_given(key, to, why, |open| open.id == id)?;
        }
        Ok(())
    }

    /// Follows the messages no row was read for yet.
    pub(super) fn follow_given(&mut self) -> Result<(), Error> {
        let keys: Vec<Key> = self.given.keys().cloned().collect();
        for key in keys {
            if let Some(messages) = self.given.get_mut(&key) {
                let over = |(_, at): &mut (Open, Instant)| at.elapsed() >= AGAIN * 2;
                let over: Vec<Open> = (messages.refused.extract_if(.., over))
                    .map(|(open, _)| open)
                    .collect();
                let requests: Vec<String> = over.iter().map(|open| open.request.clone()).collect();
                messages.open.extend(over);
                self.settle_given(&key, State::Refused, None, |open| {
                    requests.contains(&open.request)
                })?;
            }
            let has_open = |messages: &&Messages| !messages.open.is_empty();
            if self.given.get(&key).filter(has_open).is_none() {
                continue;
            }
            self.ask(&key)?;
            let Some(messages) = self.given.get(&key).filter(has_open) else {
                continue;
            };
            let ended = messages.open.iter().filter(|open| self.ended(&key, open));
            let ended: Vec<String> = ended.map(|open| open.request.clone()).collect();
            if self.queue.contains(&key) {
                continue;
            }
            // A new conversation is listed at once when it has a row, and again when its agent
            // ended: its next listing may be a minute away.
            let found = self
                .targets
                .get(&key)
                .is_none_or(|target| target.path.is_some());
            let why = match (found, ended.is_empty(), messages.rows.is_empty()) {
                (true, ..) | (false, true, true) => None,
                (false, false, _) => Some(Look::Ended),
                (false, true, false) => Some(Look::Named),
            };
            if why > messages.looked {
                self.given.entry(key.clone()).or_default().looked = why;
                self.read.remove(&key);
                self.next_list = Instant::now();
                continue;
            }
            if ended.is_empty() {
                continue;
            }
            // Nothing is written there for them after this look.
            let path = self
                .targets
                .get(&key)
                .and_then(|target| target.path.as_deref());
            if self.read.get(&key) == Some(&path.and_then(stamp).unwrap_or_default()) {
                self.settle_given(&key, State::MayHaveArrived, None, |open| {
                    ended.contains(&open.request)
                })?;
            } else {
                self.queue.push_back(key);
            }
        }
        Ok(())
    }

    /// Which messages given the prompts of `part` are, or none when a row's word is to be waited
    /// for.
    pub(super) fn tied(
        &mut self,
        key: &Key,
        part: &LogPart,
    ) -> Result<Option<Vec<StoredRow>>, Error> {
        // Whatever the part holds was given before it was read.
        self.take_given()?;
        self.ask(key)?;
        let Some(messages) = self.given.get(key) else {
            return Ok(Some(Vec::new()));
        };
        let known = |record: &&LogRecord| messages.rows.iter().any(|row| row.row == record.source);
        let mut unnamed: Vec<(&LogRecord, &str, bool)> = Vec::new();
        for record in part.records.iter().filter(|record| !known(record)) {
            if let LogSaid::Prompt {
                text,
                command: false,
                given,
                ..
            } = &record.said
            {
                unnamed.push((record, text, *given));
            }
        }
        let is_open = |row: &&StoredRow| messages.open.iter().any(|open| open.request == row.id);
        // One named before the transcript has it stays given.
        let is_here = |row: &&StoredRow| part.records.iter().any(|record| record.source == row.row);
        let named = messages.rows.iter().filter(is_open);
        let mut tied: Vec<StoredRow> = named.filter(is_here).cloned().collect();
        let untied: Vec<&Open> = messages
            .open
            .iter()
            .filter(|open| messages.rows.iter().all(|row| row.id != open.request))
            .collect();
        let mut waits = false;
        let mut left = &untied[..];
        for (record, text, given) in unnamed {
            let Some((at, count)) = named_by(text, record.ts_ms, left) else {
                continue;
            };
            waits |= left[at..at + count]
                .iter()
                .any(|open| !self.ended(key, open));
            // Only the mark tells it from the same words typed in the terminal.
            if given {
                tied.extend(
                    (record.part..)
                        .zip(&left[at..at + count])
                        .map(|(part, open)| StoredRow {
                            id: open.request.clone(),
                            row: record.source.clone(),
                            part,
                        }),
                );
                left = &left[at + count..];
            }
        }
        // A record already in the log keeps the row it has.
        let chat = self.chats.get(key).map(|chat| chat.id.clone());
        let mut kept = Vec::with_capacity(tied.len());
        for row in tied {
            let source = Source {
                id: row.row.clone(),
                part: row.part.into(),
            };
            if match &chat {
                Some(chat) => self.log.find(chat, &source)?.is_none(),
                None => true,
            } {
                kept.push(row);
            }
        }
        let Some(messages) = self.given.get_mut(key) else {
            return Ok(Some(kept));
        };
        if waits && messages.waits.get_or_insert_with(Instant::now).elapsed() < WORD {
            return Ok(None);
        }
        messages.waits = None;
        Ok(Some(kept))
    }

    /// The rows `read` were written. One given before them may still wait in its harness, and stays
    /// open as long as its agent runs.
    pub(super) fn given_read(&mut self, key: &Key, read: &[StoredRow]) {
        let Some(messages) = self.given.get_mut(key) else {
            return;
        };
        let is_read = |open: &Open| read.iter().any(|row| row.id == open.request);
        messages.open.retain(|open| !is_read(open));
        if messages.open.is_empty() && messages.refused.is_empty() {
            self.given.remove(key);
        }
    }
}

/// The messages, one after another in `open`, that a prompt's text is: where they begin, and how
/// many. Those held during a turn go to the harness as one, with blank lines between.
fn named_by(text: &str, at_ms: i64, open: &[&Open]) -> Option<(usize, usize)> {
    let text = text.trim();
    let is_alone = |open: &&Open| open.at_ms <= at_ms && open.text.trim() == text;
    if let Some(at) = open.iter().position(is_alone) {
        return Some((at, 1));
    }
    (0..open.len()).find_map(|at| {
        let mut whole = String::new();
        open[at..].iter().enumerate().find_map(|(count, open)| {
            if !whole.is_empty() {
                whole.push_str("\n\n");
            }
            whole.push_str(&open.text);
            let is = open.at_ms <= at_ms && whole.trim() == text;
            is.then_some((at, count + 1))
        })
    })
}

/// The records of `part` that are written, each with the message given that it is. A record can be
/// several, each then a row of its own.
pub(super) fn split(
    records: Vec<LogRecord>,
    tied: &[StoredRow],
) -> Vec<(LogRecord, Option<String>)> {
    let mut last: HashMap<String, usize> = HashMap::new();
    let is_prompt =
        |record: &LogRecord| matches!(record.said, LogSaid::Prompt { command: false, .. });
    for (at, record) in records
        .iter()
        .enumerate()
        .filter(|(_, record)| is_prompt(record))
    {
        last.insert(record.source.clone(), at);
    }
    let mut out = Vec::with_capacity(records.len());
    for (at, record) in records.into_iter().enumerate() {
        if !is_prompt(&record) {
            out.push((record, None));
            continue;
        }
        let mut rows: Vec<&StoredRow> =
            tied.iter().filter(|row| row.row == record.source).collect();
        rows.sort_by_key(|row| row.part);
        let own = rows.iter().find(|row| row.part == record.part);
        let more = rows
            .iter()
            .filter(|row| last[&record.source] == at && row.part > record.part);
        let more: Vec<_> = more
            .map(|row| {
                let part = LogRecord {
                    part: row.part,
                    ..record.clone()
                };
                (part, Some(row.id.clone()))
            })
            .collect();
        let request = own.map(|row| row.id.clone());
        out.push((record, request));
        out.extend(more);
    }
    out
}
