//! Messages given to agents: which of the harness's rows each one became.
//!
//! A message is in the log before its harness gets it, under an id made here. The harness's bridge
//! says which row that id was stored as, and the row takes the message's place once it is read from
//! the transcript: a bridge can name one that a crash kept from the disk. A row whose word was lost
//! has the bridge's mark, and is the message given with its text. What no row was found for may have
//! arrived.

use super::{HashMap, Instant, Keeper, Key, Target, copier, session_key, stamp};
use crate::agents::{
    discovery::Agent,
    history,
    interactive::Told,
    prompts::{Delivery, Origin, session_agent},
};
use serde_json::{Map, Value};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, Weak, mpsc},
    time::Duration,
};
use vendetta_harness::{
    native::{DialogEnd, StoredRow},
    wire::{LogPart, LogRecord, LogSaid},
};
use vendetta_message_log::{Content, Error, Message, Source, State};
use vendetta_protocol::rpc::conversation::GivenRow;

/// How long a message waits to be on the disk before it goes all the same: the transcript has it.
const WRITTEN: Duration = Duration::from_millis(250);
/// How long a row that seems to be a message waits for its bridge's word.
const WORD: Duration = Duration::from_secs(10);
const DROPPED: &str = "dropped";
/// In a row's data: the id it was last given under.
const ATTEMPT: &str = "attempt";

enum Word {
    Given {
        agent: Box<Agent>,
        start: String,
        id: String,
        text: String,
        origin: Option<Origin>,
        at_ms: i64,
        send: Weak<()>,
        written: mpsc::SyncSender<i64>,
    },
    /// Its harness surely never got it; `waits` when its sender tries again.
    Refused { key: Key, id: String, waits: bool },
    /// Its sender does not try it again after all.
    GivenUp { key: Key, id: String },
}

vendetta_instance::instance_local! {
    /// None while no log is kept here.
    static WORDS: Mutex<Option<Vec<Word>>> = const { Mutex::new(None) };
}

vendetta_instance::instance_local! {
    /// The messages last given under their sender's own id, and what each was last given under.
    static TRIED: Mutex<VecDeque<(String, Key, String)>> = const { Mutex::new(VecDeque::new()) };
}
/// How many of those are remembered.
const TRIED_MAX: usize = 256;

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

/// Whether a send just said that the message given as `given` waits again.
fn said_to_wait(given: &str) -> bool {
    let words = words();
    words
        .iter()
        .flatten()
        .any(|word| matches!(word, Word::Refused { id, waits: true, .. } if id == given))
}

/// The message its sender names `request` is not tried again: what waits of it is refused.
pub fn give_up(request: &str) {
    let tried = TRIED.lock().unwrap_or_else(|poison| poison.into_inner());
    let tries = tried.iter().filter(|(known, ..)| known == request);
    let tries: Vec<(Key, String)> = tries
        .map(|(_, key, id)| (key.clone(), id.clone()))
        .collect();
    drop(tried);
    for (key, id) in tries {
        say(Word::GivenUp { key, id });
    }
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

/// The first id of the message its sender names `request`: after another worker's tries it is
/// another attempt of the same.
fn first_of(request: &str) -> String {
    let row = vendetta_protocol::given_source(request);
    format!("{}{:02x}", &row[..row.len() - 2], std::process::id() as u8)
}

/// The id a row was last given under, when that is not its first.
fn attempt_of(data: Option<&str>) -> Option<String> {
    let data: Value = serde_json::from_str(data?).ok()?;
    Some(data[ATTEMPT].as_str()?.to_owned())
}

fn with_attempt(data: Option<&str>, id: &str) -> String {
    let known = data.and_then(|data| serde_json::from_str(data).ok());
    let mut data: Map<String, Value> = known.unwrap_or_default();
    data.insert(ATTEMPT.into(), id.into());
    Value::Object(data).to_string()
}

/// One send of one message. What it gives again, another way, is still that message; every other
/// send's is its own, whatever its words. Dropped, it tells the log when the message surely never went.
#[derive(Default)]
pub struct Sending {
    /// The conversation it was given to, and the id it was last given under.
    given: Option<(Key, String)>,
    refused: bool,
    /// Its sender's own id of it, the same with every try.
    request: Option<String>,
    /// Who sent it, when not the owner.
    origin: Option<Origin>,
    /// Its sender tries again.
    waits: bool,
    /// Its row, where the log took it.
    row: Option<GivenRow>,
    /// Kept by nobody else: the log sees by it that the send goes on.
    going: Arc<()>,
}

impl Sending {
    /// A send of the message its sender names `request`, for the first time or again.
    pub fn of(request: Option<String>) -> Self {
        let mut sending = Self::default();
        sending.request = request;
        sending
    }

    /// Who sends it.
    pub fn from(&mut self, origin: &Origin) {
        self.origin = super::part::another(origin).then(|| origin.clone());
    }

    /// Refused for now: its sender tries it again.
    pub fn waits(&mut self) {
        self.waits = self.request.is_some();
    }

    /// Its row in the log, once it was given and the log took it.
    pub fn row(&self) -> Option<&GivenRow> {
        self.row.as_ref()
    }

    /// Notes the message as about to be given to `agent`: the id to give it under, or none where no
    /// log is kept. Text that starts with a slash is no message: its harness runs it, or refuses it.
    pub(crate) fn give(&mut self, agent: &Agent, start: &str, text: &str) -> Option<String> {
        if agent.session_id.is_empty() || text.trim_start().starts_with('/') {
            return None;
        }
        let key = session_key(agent);
        if self.given.as_ref().is_some_and(|(chat, _)| *chat != key) {
            let origin = self.origin.take();
            *self = Self::of(self.request.take());
            self.origin = origin;
        }
        let last = self.given.as_ref().map(|(_, last)| last.clone());
        let id = match (last.or_else(|| self.tried(&key)), &self.request) {
            (Some(last), _) => next_attempt(&last)?,
            (None, Some(request)) => first_of(request),
            (None, None) => {
                message_of(&vendetta_protocol_rt::process::uuid().ok()?.replace('-', ""))
            }
        };
        let (written, waits) = mpsc::sync_channel(1);
        let noted = say(Word::Given {
            agent: Box::new(agent.clone()),
            start: start.to_owned(),
            id: id.clone(),
            text: text.to_owned(),
            origin: self.origin.clone(),
            at_ms: chrono::Utc::now().timestamp_millis(),
            send: Arc::downgrade(&self.going),
            written,
        });
        if !noted {
            return None;
        }
        if let Some(request) = &self.request {
            let mut tried = TRIED.lock().unwrap_or_else(|poison| poison.into_inner());
            tried.retain(|(known, chat, _)| (known, chat) != (request, &key));
            tried.push_back((request.clone(), key.clone(), id.clone()));
            let over = tried.len().saturating_sub(TRIED_MAX);
            tried.drain(..over);
        }
        self.given = Some((key, id.clone()));
        self.refused = false;
        let ts_ms = match waits.recv_timeout(WRITTEN) {
            Ok(at_ms) => Some(at_ms),
            Err(mpsc::RecvTimeoutError::Timeout) => Some(0),
            // The log did not take it.
            Err(mpsc::RecvTimeoutError::Disconnected) => None,
        };
        self.row = ts_ms.map(|ts_ms| GivenRow {
            source: message_of(&id),
            ts_ms,
        });
        Some(id)
    }

    /// What the message was last given to `key` under, by an earlier send.
    fn tried(&self, key: &Key) -> Option<String> {
        let request = self.request.as_ref()?;
        let tried = TRIED.lock().unwrap_or_else(|poison| poison.into_inner());
        let known = (tried.iter()).find(|(known, chat, _)| (known, chat) == (request, key));
        known.map(|(.., id)| id.clone())
    }

    /// The harness surely never got what was last given.
    pub(crate) fn refused(&mut self) {
        self.refused = true;
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        let given = self.given.take().filter(|_| self.refused);
        let waits = self.waits;
        // One that waits says so before it is over, any other after: until then neither is
        // taken for settled.
        if !waits {
            self.going = Arc::default();
        }
        if let Some((key, id)) = given {
            say(Word::Refused { key, id, waits });
        }
    }
}

/// A message given, and no word of what became of it.
pub(super) struct Open {
    pub(super) request: String,
    /// What it was last given under.
    id: String,
    row: i64,
    at_ms: i64,
    text: String,
    /// The agent it was given to; none for one of the worker before this one.
    pub(super) to: Option<(Agent, String)>,
    /// The send that gave it: while that goes on, it may give it again.
    send: Weak<()>,
    /// Its harness surely has not got it, and its sender tries again.
    waits: bool,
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
            let waiting = self.log().page(&chat.id, None, 0)?.waiting;
            for row in waiting {
                let Some(request) = row.request else {
                    continue;
                };
                if row.state == Some(State::Waiting) {
                    // It may have gone before that was written.
                    self.log().give(&chat.id, row.key, None)?;
                }
                open.push(Open {
                    id: attempt_of(row.data.as_deref()).unwrap_or_else(|| request.clone()),
                    request,
                    row: row.key,
                    at_ms: row.at_ms,
                    text: row.text,
                    to: None,
                    send: Weak::new(),
                    waits: false,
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
                    origin,
                    at_ms,
                    send,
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
                        created_ms: None,
                        later: false,
                        process: None,
                    });
                    target.live = true;
                    let target = target.clone();
                    let chat = self.chat(&key, &target, target.path.as_deref())?;
                    let message = Message {
                        request: message_of(&id),
                        why: None,
                        content: super::part::prompt(at_ms, text, origin),
                    };
                    let accepted = self.log().accept(&chat, &message);
                    let row = match accepted {
                        // Its row is read from the transcript once there is room.
                        Err(Error::DiskFull) => continue,
                        row => row?,
                    };
                    // The worker after this one asks for the attempt that counts.
                    let again =
                        (id != message.request).then(|| with_attempt(row.data.as_deref(), &id));
                    match self.log().give(&chat, row.key, again.as_deref()) {
                        // Its fate came first; a row of its own is still it.
                        Ok(_) | Err(Error::Settled(_)) => {}
                        Err(error) => return Err(error),
                    }
                    let Message {
                        request, content, ..
                    } = message;
                    let Content { text, .. } = content;
                    let messages = self.given.entry(key).or_default();
                    messages.open.retain(|open| open.request != request);
                    messages.open.push(Open {
                        request,
                        id,
                        row: row.key,
                        at_ms,
                        text,
                        to: Some((*agent, start)),
                        send,
                        waits: false,
                    });
                    let _ = written.try_send(row.at_ms);
                }
                Word::Refused {
                    key,
                    id,
                    waits: true,
                } => self.wait_given(&key, &id)?,
                Word::Refused { key, id, .. } => {
                    self.settle_given(&key, State::Refused, None, |open| open.id == id)?;
                }
                Word::GivenUp { key, id } => {
                    self.settle_given(&key, State::Refused, None, |open| {
                        open.id == id && open.waits
                    })?;
                }
            }
        }
        Ok(())
    }

    /// The message last given as `id` waits again.
    fn wait_given(&mut self, key: &Key, id: &str) -> Result<(), Error> {
        let (Some(messages), Some(chat)) = (self.given.get_mut(key), self.chats.get(key)) else {
            return Ok(());
        };
        for open in messages.open.iter_mut().filter(|open| open.id == id) {
            open.waits = true;
            match copier::lock(&self.log).settle(&chat.id, open.row, State::Waiting, None) {
                Ok(_) | Err(Error::Settled(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Ends those `which` takes, which no row was read for and no send still gives.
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
        let is_over = |open: &Open| open.send.strong_count() == 0;
        for open in messages
            .open
            .extract_if(.., |open| is_over(open) && which(open))
        {
            match copier::lock(&self.log).settle(&chat.id, open.row, to, why) {
                Ok(_) | Err(Error::Settled(_)) => {}
                Err(error) => return Err(error),
            }
        }
        if messages.open.is_empty() {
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
            Some((session_agent(&key.0, pid, &key.1)?, start))
        });
        let Some(Told { fates, rows, .. }) =
            agent.and_then(|(agent, start)| self.tells(key, &agent, &start))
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
            // One taken back for now is dropped there too.
            self.settle_given(key, to, why, |open| {
                open.id == id && !open.waits && !said_to_wait(&id)
            })?;
        }
        Ok(())
    }

    /// The permission dialogs the owner answered in the conversation, as its bridge remembers them.
    /// The transcript says nothing of most.
    pub(super) fn dialog_ends(&mut self, key: &Key) -> Vec<DialogEnd> {
        let target = self.targets.get(key).filter(|target| target.live);
        let running = target.and_then(|target| target.process.clone());
        let told = running.and_then(|(pid, start)| {
            let agent = session_agent(&key.0, pid, &key.1)?;
            self.tells(key, &agent, &start)
        });
        told.map(|told| told.dialog_ends).unwrap_or_default()
    }

    /// What the bridge of the conversation's agent tells. One that hangs is waited for once in a
    /// transcript's reading, not at each of its parts: every chat waits with it.
    fn tells(&mut self, key: &Key, agent: &Agent, start: &str) -> Option<Told> {
        if self.silent.contains(key) {
            return None;
        }
        let told = (self.asks)(agent, start);
        if told.is_none() && self.queue.contains(key) {
            self.silent.insert(key.clone());
        }
        told
    }

    /// Follows the messages no row was read for yet.
    pub(super) fn follow_given(&mut self) -> Result<(), Error> {
        let keys: Vec<Key> = self.given.keys().cloned().collect();
        for key in keys {
            self.ask(&key)?;
            let Some(messages) = self.given.get(&key) else {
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
            // Its agent never got these.
            self.settle_given(&key, State::Refused, None, |open| {
                open.waits && ended.contains(&open.request)
            })?;
            if !self.given.contains_key(&key) {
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
            .filter(|open| !open.waits)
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
                Some(chat) => self.log().find(chat, &source)?.is_none(),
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
        if messages.open.is_empty() {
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
