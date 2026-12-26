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
const DROPPED: &str = "dropped";

enum Word {
    Given {
        agent: Agent,
        start: String,
        request: String,
        text: String,
        at_ms: i64,
        written: mpsc::SyncSender<()>,
    },
    /// Its harness surely never got it.
    Refused { key: Key, request: String },
}

vendetta_instance::instance_local! {
    /// None while no log is kept here.
    static WORDS: Mutex<Option<Vec<Word>>> = const { Mutex::new(None) };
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

/// Notes a message about to be given to `agent`: the id to give it under, or none where no log is
/// kept.
pub(crate) fn give(agent: &Agent, start: &str, text: &str) -> Option<String> {
    if agent.session_id.is_empty() || text.trim_start().starts_with('/') {
        return None;
    }
    let request = vendetta_protocol_rt::process::uuid().ok()?.replace('-', "");
    let (written, waits) = mpsc::sync_channel(1);
    let noted = say(Word::Given {
        agent: agent.clone(),
        start: start.to_owned(),
        request: request.clone(),
        text: text.to_owned(),
        at_ms: chrono::Utc::now().timestamp_millis(),
        written,
    });
    if noted {
        let _ = waits.recv_timeout(WRITTEN);
    }
    noted.then_some(request)
}

pub(crate) fn refused(agent: &Agent, request: &str) {
    say(Word::Refused {
        key: session_key(agent),
        request: request.to_owned(),
    });
}

/// A message given, and no word of what became of it.
pub(super) struct Open {
    request: String,
    row: i64,
    at_ms: i64,
    text: String,
    /// The agent it was given to; none for one of the worker before this one.
    to: Option<(Agent, String)>,
}

/// What is known of one conversation's messages.
#[derive(Default)]
pub(super) struct Messages {
    /// In the order they were given.
    open: Vec<Open>,
    /// What its bridge last said, which outlives it.
    rows: Vec<StoredRow>,
    /// Since when a row waits for the bridge's word.
    waits: Option<Instant>,
}

impl Keeper {
    /// The messages the worker before this one gave, with nothing said of them since.
    pub(super) fn find_given(&mut self) -> Result<(), Error> {
        for (key, chat) in &self.chats {
            let open: Vec<Open> = self
                .log
                .page(&chat.id, None, 0)?
                .waiting
                .into_iter()
                .filter_map(|row| {
                    Some(Open {
                        request: row.request?,
                        row: row.key,
                        at_ms: row.at_ms,
                        text: row.text,
                        to: None,
                    })
                })
                .collect();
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
                    request,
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
                        request,
                        why: None,
                        content: super::part::prompt(at_ms, text),
                    };
                    let row = match self.log.accept(&chat, &message) {
                        // Its row is read from the transcript once there is room.
                        Err(Error::DiskFull) => continue,
                        row => row?,
                    };
                    self.log.settle(&chat, row.key, State::Given, None)?;
                    let Message {
                        request, content, ..
                    } = message;
                    let Content { text, .. } = content;
                    self.given.entry(key).or_default().open.push(Open {
                        request,
                        row: row.key,
                        at_ms,
                        text,
                        to: Some((agent, start)),
                    });
                    let _ = written.try_send(());
                }
                Word::Refused { key, request } => {
                    self.settle_given(&key, State::Refused, None, |open| open.request == request)?;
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
            messages.rows = rows;
        }
        for (request, fate) in fates {
            let (to, why) = match fate {
                Delivery::Dropped => (State::Refused, Some(DROPPED)),
                Delivery::Cancelled => (State::Cancelled, None),
                Delivery::Read | Delivery::Waiting => continue,
            };
            self.settle_given(key, to, why, |open| open.request == request)?;
        }
        Ok(())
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
            if ended.is_empty() || self.queue.contains(&key) {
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
                    (0..)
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

    /// The rows `read` were written. Messages given before one of theirs come no more.
    pub(super) fn given_read(&mut self, key: &Key, read: &[StoredRow]) -> Result<(), Error> {
        let Some(messages) = self.given.get_mut(key) else {
            return Ok(());
        };
        let is_read = |open: &Open| read.iter().any(|row| row.id == open.request);
        let Some(last) = messages.open.iter().rposition(is_read) else {
            return Ok(());
        };
        let last = messages.open[last].row;
        messages.open.retain(|open| !is_read(open));
        let named: Vec<String> = messages.rows.iter().map(|row| row.id.clone()).collect();
        self.settle_given(key, State::MayHaveArrived, None, |open| {
            open.row < last && !named.contains(&open.request)
        })
    }
}

/// The messages, one after another in `open`, that a prompt's text is: where they begin, and how
/// many. Those held during a turn go to the harness as one, with blank lines between.
fn named_by(text: &str, at_ms: i64, open: &[&Open]) -> Option<(usize, usize)> {
    let text = text.trim();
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
