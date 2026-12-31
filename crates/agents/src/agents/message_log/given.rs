//! Messages given to agents: which of the harness's rows each one became.
//!
//! A message is in the log before its harness gets it, under an id made here. The harness's bridge
//! says which row that id was stored as, and the row takes the message's place once it is read from
//! the transcript: a bridge can name one that a crash kept from the disk. A row whose word was lost
//! has the bridge's mark, and is the message given with its text. What no row was found for may have
//! arrived.

use super::{
    HashMap, Instant, Keeper, Key, Target, attached, copier, inbox, is_sandboxes, sandboxes,
    session_key, stamp,
};
use crate::agents::{
    discovery::Agent,
    history,
    interactive::Told,
    prompts::{Delivery, Origin, session_agent},
};
use anyhow::{Result as Anyhow, ensure};
use serde_json::{Map, Value};
use std::{
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use vendetta_harness::{
    Capabilities,
    native::{DialogEnd, StoredRow},
    wire::{LogPart, LogRecord, LogSaid},
};
use vendetta_message_log::{Content, Entry, Error, Kind, Log, Read, Source, State};
use vendetta_protocol::given_source;
use vendetta_protocol::rpc::conversation::GivenRow;

/// How long a row that seems to be a message waits for its bridge's word.
const WORD: Duration = Duration::from_secs(10);
const DROPPED: &str = "dropped";
/// How long the copy of a sandbox's transcript has to come once its agent ended: a sandbox that is
/// stopped sends none.
const COPIED: Duration = Duration::from_secs(60);
/// How far a sandbox's clock may be from this one's.
const CLOCKS_MS: i64 = 2 * 60 * 1000;
/// The notice a stopped turn leaves (`Noted::Interrupted`).
const INTERRUPTED: &str = "interrupted";
/// In a row's data: the id it was last given under.
pub(super) const ATTEMPT: &str = "attempt";

enum Word {
    Given {
        agent: Box<Agent>,
        start: String,
        id: String,
        text: String,
        at_ms: i64,
        send: Weak<()>,
        /// Its row, which says so already.
        row: i64,
        /// It is in the inbox.
        kept: Option<Box<inbox::Message>>,
    },
    /// Its harness surely never got it; `waits` when its sender tries again.
    Refused { key: Key, id: String, waits: bool },
    /// Its sender does not try the message of this name again after all.
    GivenUp(String),
    /// The rows that messages of the conversation were stored as, by the bridge of an agent that ended.
    Stored(Key, Vec<StoredRow>),
}

vendetta_instance::instance_local! {
    /// None while no log is kept here.
    static WORDS: Mutex<Option<Vec<Word>>> = const { Mutex::new(None) };
}

vendetta_instance::instance_local! {
    /// What each sandbox last said became of the messages given it, by their ids: also before the
    /// log is open, and before it knows of the message.
    static TOLD: Mutex<HashMap<String, Vec<(String, Delivery)>>> = Mutex::new(HashMap::new());
}

vendetta_instance::instance_local! {
    /// The names of messages on their way, which are noted once their harness has them.
    static GOING: Mutex<Vec<(String, Weak<()>)>> = const { Mutex::new(Vec::new()) };
}

fn words() -> std::sync::MutexGuard<'static, Option<Vec<Word>>> {
    WORDS.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn going() -> std::sync::MutexGuard<'static, Vec<(String, Weak<()>)>> {
    GOING.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Whether the message `name` is on its way, and not noted yet.
fn is_going(name: &str) -> bool {
    let mut going = going();
    going.retain(|(_, send)| send.strong_count() > 0);
    going.iter().any(|(known, _)| known == name)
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

/// The conversation `key` ended without reading the message given as `id`: it waits for the next
/// run. Whether that was heard: not while no log is open.
pub fn waits_again(key: Key, id: String) -> bool {
    say(Word::Refused {
        key,
        id,
        waits: true,
    })
}

/// The agent of the conversation `key` ended, and its messages are these rows. Whether that was
/// heard: not while no log is open.
pub fn were_stored(key: Key, rows: Vec<StoredRow>) -> bool {
    say(Word::Stored(key, rows))
}

/// Whether the row of the message `name` was just said, and is not taken yet.
fn said_to_be_stored(name: &str) -> bool {
    let words = words();
    words.iter().flatten().any(|word| {
        matches!(word, Word::Stored(_, rows) if rows.iter().any(|row| message_of(&row.id) == name))
    })
}

/// Whether a send just said that the message given as `given` waits again.
fn said_to_wait(given: &str) -> bool {
    let words = words();
    words
        .iter()
        .flatten()
        .any(|word| matches!(word, Word::Refused { id, waits: true, .. } if id == given))
}

/// What `sandbox` says of all the messages its host gave it, each time it is asked.
pub fn told(sandbox: &str, fates: Vec<(String, Delivery)>) {
    let mut told = TOLD.lock().unwrap_or_else(|poison| poison.into_inner());
    told.insert(sandbox.to_owned(), fates);
    drop(told);
    super::wake();
}

fn untold(error: &Error) {
    eprintln!("Message log: a message could not be noted: {error}");
}

/// The message its sender names `request` is not tried again: what waits of it is refused.
pub fn give_up(request: &str) {
    say(Word::GivenUp(given_source(request)));
}

/// The message an id is of: its last two digits count how often it was given, so that what a
/// harness says of one attempt is never taken for another.
pub(super) fn message_of(id: &str) -> String {
    let message = id.get(..id.len().saturating_sub(2));
    format!("{}00", message.unwrap_or_default())
}

/// The first comes again after more attempts than a harness remembers.
fn next_attempt(id: &str) -> Option<String> {
    let (message, attempt) = id.split_at_checked(id.len().checked_sub(2)?)?;
    let next = u8::from_str_radix(attempt, 16).ok()?.wrapping_add(1);
    Some(format!("{message}{next:02x}"))
}

/// The id a row was last given under, when that is not its first.
pub(super) fn attempt_of(data: Option<&str>) -> Option<String> {
    let data: Value = serde_json::from_str(data?).ok()?;
    Some(data[ATTEMPT].as_str()?.to_owned())
}

/// A row's data with `value` under `name`.
pub(super) fn data_with(data: Option<&str>, name: &str, value: Value) -> String {
    let known = data.and_then(|data| serde_json::from_str(data).ok());
    let mut data: Map<String, Value> = known.unwrap_or_default();
    data.insert(name.into(), value);
    Value::Object(data).to_string()
}

fn new_id() -> Option<String> {
    let id = vendetta_protocol_rt::process::uuid().ok()?;
    Some(message_of(&id.replace('-', "")))
}

/// One send of one message. What it gives again, another way, is still that message; every other
/// send's is its own, whatever its words. Dropped, it tells the log when the message surely never went.
#[derive(Default)]
pub struct Sending {
    /// The conversation it was given to, and the id it was last given under.
    given: Option<(Key, String)>,
    refused: bool,
    /// It was a command, whose own dialog waits in the terminal.
    opened: bool,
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
    /// The message of the inbox it is, and whether that is given once more under the id it has: a
    /// harness that got it then does nothing.
    kept: Option<(inbox::Message, bool)>,
    /// In a sandbox: the id its host's log gave it, which no log here has.
    under: Option<String>,
}

/// What a message goes under, and since when.
pub struct Name {
    pub id: String,
    at_ms: i64,
    /// While this is held, the log waits with a record of that name.
    _going: Arc<()>,
}

/// What came of a send that is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Went {
    /// Nothing was given to the harness.
    No,
    /// The harness surely never got it.
    Refused,
    /// It has it, or may.
    Yes,
}

impl Sending {
    /// A send past the inbox of the message its sender names `request`, for the first time or again.
    pub fn of(request: Option<String>) -> Self {
        let mut send = Self::default();
        send.request = request;
        send
    }

    /// Who sends it.
    pub fn from(&mut self, origin: &Origin) {
        self.origin = super::part::another(origin).then(|| origin.clone());
    }

    /// Refused for now: its sender tries it again.
    pub fn waits(&mut self) {
        self.waits = self.request.is_some();
    }

    /// A send of `message` of the inbox, `again` under the id it was last given under.
    pub fn kept(message: inbox::Message, again: bool) -> Self {
        let mut send = Self::default();
        send.kept = Some((message, again));
        send
    }

    /// A send, in a sandbox, of a message its host has in its log and gives under the id `under`.
    pub fn under(id: String) -> Self {
        let mut send = Self::default();
        send.under = Some(id);
        send
    }

    /// Whether it may be given again under one id: only a bridge that knows it by that may have it.
    pub(crate) fn comes_again(&self) -> bool {
        self.kept.is_some() || self.under.is_some()
    }

    pub fn went(&self) -> Went {
        match &self.given {
            None => Went::No,
            Some(_) if self.refused => Went::Refused,
            Some(_) => Went::Yes,
        }
    }

    /// Its row in the log, once it was given and the log took it.
    pub fn row(&self) -> Option<&GivenRow> {
        self.row.as_ref()
    }

    /// Notes the message as about to be given to `agent`: the id to give it under, or none where no
    /// log is kept. Text that starts with a slash is no message: its harness runs it, or refuses it.
    /// One of the inbox is not given when that cannot be noted.
    pub fn give(&mut self, agent: &Agent, start: &str, text: &str) -> Anyhow<Option<String>> {
        if self.kept.is_some() {
            return self.give_kept(agent, start).map(Some);
        }
        if let Some(id) = &self.under {
            self.refused = false;
            self.given = Some((session_key(agent), id.clone()));
            return Ok(Some(id.clone()));
        }
        Ok(self.give_noted(agent, start, text))
    }

    fn give_kept(&mut self, agent: &Agent, start: &str) -> Anyhow<String> {
        let (message, again) = self.kept.as_mut().expect("a message of the inbox");
        let key = session_key(agent);
        ensure!(
            (&key.0, &key.1) == (&message.harness, &message.session),
            "The conversation changed"
        );
        let id = match &message.attempt {
            Some(last) if std::mem::take(again) => Some(last.clone()),
            Some(last) => next_attempt(last),
            None => new_id(),
        };
        let id = id.ok_or_else(|| anyhow::anyhow!("No id for the message"))?;
        inbox::give(message, (agent.pid, start), &id)?;
        message.attempt = Some(id.clone());
        message.state = State::Given;
        // Its place is found by this, and found again after a crash without it.
        say(Word::Given {
            agent: Box::new(agent.clone()),
            start: start.to_owned(),
            id: id.clone(),
            text: message.text.clone(),
            at_ms: message.at_ms,
            send: Arc::downgrade(&self.going),
            row: message.key,
            kept: Some(Box::new(message.clone())),
        });
        self.given = Some((key, id.clone()));
        self.refused = false;
        Ok(id)
    }

    fn give_noted(&mut self, agent: &Agent, start: &str, text: &str) -> Option<String> {
        let name = self.name(agent, text)?;
        self.note(agent, start, text, name)
    }

    /// The id to give the message under, with nothing noted yet: for a harness that may leave it to
    /// be typed, whose record then names no message. [`note`](Self::note) follows once it has it.
    pub fn name(&mut self, agent: &Agent, text: &str) -> Option<Name> {
        // Whatever comes of this try, the one before it no longer says how the message went.
        self.refused = false;
        if agent.session_id.is_empty() || text.trim_start().starts_with('/') {
            return None;
        }
        let key = session_key(agent);
        if self.given.as_ref().is_some_and(|(chat, _)| *chat != key) {
            let origin = self.origin.take();
            *self = Self::of(self.request.take());
            self.origin = origin;
        }
        let id = match (&self.given, &self.request) {
            (Some((_, last)), _) => next_attempt(last)?,
            (None, Some(request)) => {
                let name = given_source(request);
                match inbox::last_given(&key, &name).inspect_err(untold).ok()? {
                    Some(last) => next_attempt(&last)?,
                    None => name,
                }
            }
            (None, None) => new_id()?,
        };
        let held = Arc::new(());
        going().push((message_of(&id), Arc::downgrade(&held)));
        Some(Name {
            id,
            at_ms: chrono::Utc::now().timestamp_millis(),
            _going: held,
        })
    }

    /// Notes the message as given to `agent` under `name`: that, or none where no log took it.
    pub fn note(&mut self, agent: &Agent, start: &str, text: &str, name: Name) -> Option<String> {
        let key = session_key(agent);
        let (id, at_ms) = (name.id.clone(), name.at_ms);
        // Where that fails it goes all the same: the transcript has it.
        let row = inbox::note_given(&key, &id, (at_ms, text, self.origin.clone()))
            .inspect_err(untold)
            .ok()??;
        say(Word::Given {
            agent: Box::new(agent.clone()),
            start: start.to_owned(),
            id: id.clone(),
            text: text.to_owned(),
            at_ms,
            send: Arc::downgrade(&self.going),
            row: row.key,
            kept: None,
        });
        self.given = Some((key, id.clone()));
        self.row = Some(GivenRow {
            source: message_of(&id),
            ts_ms: row.at_ms,
        });
        Some(id)
    }

    /// The command given ran, and opened a dialog.
    pub(crate) fn opened(&mut self) {
        self.opened = true;
    }

    pub fn opened_dialog(&self) -> bool {
        self.opened
    }

    /// The harness surely never got what was last given.
    pub fn refused(&mut self) {
        self.refused = true;
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        let waits = self.waits;
        // One that waits says so before it is over, any other after: until then neither is
        // taken for settled.
        if !waits {
            self.going = Arc::default();
        }
        if let Some((key, id)) = self.given.take().filter(|_| self.refused) {
            say(Word::Refused { key, id, waits });
        }
    }
}

/// A message given, and no word of what became of it.
pub(super) struct Open {
    pub(super) request: String,
    /// What its bridge's ids are of: the request itself, for one that is not in the inbox.
    pub(super) name: String,
    /// The inbox's, and a slash command of it; when its harness ran that.
    kept: bool,
    command: bool,
    ran: Option<Instant>,
    /// Since when its agent in a sandbox is known to have ended.
    gone: Option<Instant>,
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
    /// When a turn was seen stopped after it was given, before it was read.
    pub(super) stopped: Option<Instant>,
}

impl Open {
    /// Whether its row still stands as this try left it: it may have been given again since, or, of
    /// the inbox, taken back.
    fn is_last(&self, log: &Log) -> Result<bool, Error> {
        Ok(log.sent(&self.request)?.is_some_and(|row| {
            let last = attempt_of(row.data.as_deref());
            last.as_ref().unwrap_or(&self.request) == &self.id
                && (!self.kept || row.state == Some(State::Given))
        }))
    }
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

impl Messages {
    /// Takes the rows its bridge said. It keeps the newest alone, and a message may be read long
    /// after it was named.
    fn stored(&mut self, rows: Vec<StoredRow>) {
        self.rows
            .retain(|row| self.open.iter().any(|open| open.name == row.id));
        for mut row in rows {
            row.id = message_of(&row.id);
            if !self.rows.contains(&row) {
                self.rows.push(row);
            }
        }
    }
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
                let kept = inbox::kept_in(row.data.as_deref());
                if row.state == Some(State::Waiting) {
                    if kept.is_some() {
                        continue;
                    }
                    // It may have gone before that was written.
                    self.log().give(&chat.id, row.key, None)?;
                }
                // One of the inbox names its process as it is given: an older worker, which knows
                // no inbox, only marked this one, or gave it in a row of its own.
                if kept.as_ref().is_some_and(|kept| kept.to.is_none()) {
                    let own = self.log().sent(&given_source(&request))?;
                    // One of the queue, or a group's, may have been handed on, and is not again by
                    // itself.
                    let queued = kept.as_ref().is_some_and(|kept| kept.after_turn.is_some());
                    let went = queued
                        || kept.is_some_and(|kept| kept.group.is_some())
                        || own.is_some_and(|own| {
                            !matches!(own.state, Some(State::Waiting | State::Refused))
                        });
                    let to = if went {
                        State::MayHaveArrived
                    } else {
                        State::Waiting
                    };
                    self.log().settle(&chat.id, row.key, to, None)?;
                    if queued {
                        inbox::pause_in(&mut self.log(), &chat.id, true)?;
                    }
                    continue;
                }
                let id = attempt_of(row.data.as_deref()).unwrap_or_else(|| request.clone());
                let to = kept.as_ref().and_then(|kept| kept.to.clone());
                open.push(Open {
                    name: message_of(&id),
                    id,
                    request,
                    kept: kept.is_some(),
                    command: kept.is_some_and(|kept| kept.command),
                    ran: None,
                    gone: None,
                    row: row.key,
                    at_ms: row.at_ms,
                    text: row.text,
                    to: to.and_then(|(pid, start)| {
                        let mut agent = session_agent(&key.0, pid, &key.1)?;
                        // Its keeper says which row each is, and what it can't say stays unsure.
                        agent.headless =
                            crate::terminals::headless::is_noted(key, Some((pid, &start)));
                        Some((agent, start))
                    }),
                    send: Weak::new(),
                    waits: false,
                    stopped: None,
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

    /// Follows the messages given since.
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
                    send,
                    row,
                    kept,
                } => {
                    let key = session_key(&agent);
                    if self.without.contains(&key.0) {
                        continue;
                    }
                    if is_sandboxes(&key) {
                        sandboxes::given(&key.1);
                    }
                    let target = self.targets.entry(key.clone());
                    let target = target.or_insert_with(|| Target::unlisted(at_ms, true));
                    target.live = true;
                    let target = target.clone();
                    self.chat(&key, &target, target.path.as_deref())?;
                    let name = message_of(&id);
                    let (kept, command, request) = match kept {
                        Some(message) => (true, message.kept.command, message.request),
                        None => (false, false, name.clone()),
                    };
                    let messages = self.given.entry(key).or_default();
                    messages.open.retain(|open| open.request != request);
                    messages.open.push(Open {
                        request,
                        name,
                        kept,
                        command,
                        ran: None,
                        gone: None,
                        id,
                        row,
                        at_ms,
                        text,
                        to: Some((*agent, start)),
                        send,
                        waits: false,
                        stopped: None,
                    });
                }
                Word::Refused {
                    key,
                    id,
                    waits: true,
                } => self.wait_given(&key, &id)?,
                Word::Refused { key, id, .. } => {
                    // One of the inbox is settled by who gave it: it waits, and goes later.
                    if let Some(messages) = self.given.get_mut(&key) {
                        messages.open.retain(|open| !(open.kept && open.id == id));
                    }
                    self.settle_given(&key, State::Refused, None, |open| open.id == id)?;
                }
                Word::Stored(key, rows) => {
                    if let Some(messages) = self.given.get_mut(&key) {
                        messages.stored(rows);
                    }
                }
                Word::GivenUp(name) => {
                    let keys: Vec<Key> = self.given.keys().cloned().collect();
                    for key in keys {
                        self.settle_given(&key, State::Refused, None, |open| {
                            open.request == name && open.waits
                        })?;
                    }
                }
            }
        }
        self.hear_sandboxes()
    }

    /// Takes what the sandboxes last said of the messages still open.
    fn hear_sandboxes(&mut self) -> Result<(), Error> {
        let mut heard = Vec::new();
        {
            let told = TOLD.lock().unwrap_or_else(|poison| poison.into_inner());
            for (key, messages) in &self.given {
                let of = vendetta_protocol::sandbox_identity(&key.1);
                let Some(fates) = of.and_then(|(sandbox, _)| told.get(sandbox)) else {
                    continue;
                };
                let is_open = |id: &String| messages.open.iter().any(|open| &open.id == id);
                let fates = fates.iter().filter(|(id, _)| is_open(id));
                heard.extend(fates.map(|(id, fate)| (key.clone(), id.clone(), *fate)));
            }
        }
        for (key, id, fate) in heard {
            if fate == Delivery::Read
                && let Some(prompts) = crate::agents::prompts::installed()
                && let Some(messages) = self.given.get(&key)
            {
                let now = chrono::Utc::now().timestamp_millis();
                let mut prompts = prompts.lock().unwrap_or_else(|poison| poison.into_inner());
                for open in messages.open.iter().filter(|open| open.id == id) {
                    // What waits behind it may go now.
                    if prompts.still_waits(&open.request) == Some(true) {
                        prompts.was_read(&open.request, now);
                        inbox::changed();
                    }
                }
            }
            self.fate(&key, id, fate)?;
        }
        Ok(())
    }

    /// Notes what the harness of `key` says of the message last given as `id`.
    fn fate(&mut self, key: &Key, id: String, fate: Delivery) -> Result<(), Error> {
        let (to, why) = match fate {
            Delivery::Dropped => (State::Refused, Some(DROPPED)),
            Delivery::Cancelled => (State::Cancelled, None),
            Delivery::Read => {
                let open = self.given.get_mut(key).into_iter();
                for open in open.flat_map(|messages| &mut messages.open) {
                    if open.command && open.id == id {
                        open.ran.get_or_insert_with(Instant::now);
                    }
                }
                return Ok(());
            }
            Delivery::Waiting => return Ok(()),
        };
        // One taken back for now is dropped there too.
        self.settle_given(key, to, why, |open| {
            open.id == id && !open.waits && !said_to_wait(&id)
        })
    }

    /// The message last given as `id` waits again.
    fn wait_given(&mut self, key: &Key, id: &str) -> Result<(), Error> {
        let (Some(messages), Some(chat)) = (self.given.get_mut(key), self.chats.get(key)) else {
            return Ok(());
        };
        for open in messages.open.iter_mut().filter(|open| open.id == id) {
            open.waits = true;
            let mut log = copier::lock(&self.log);
            if !open.is_last(&log)? {
                continue;
            }
            match log.settle(&chat.id, open.row, State::Waiting, None) {
                Ok(_) if open.kept => inbox::changed(),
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
            let mut log = copier::lock(&self.log);
            if !open.is_last(&log)? {
                continue;
            }
            if open.kept {
                inbox::changed();
            }
            // An older worker may have read it, and wrote it as a row of its own.
            if open.kept && to == State::MayHaveArrived && inbox::was_read(&mut log, &open.request)?
            {
                continue;
            }
            // Its harness says that it was taken back, not by whom.
            let to = match log.sent(&open.request)? {
                Some(row) if open.kept && to == State::Cancelled => inbox::given_back(&row),
                _ => to,
            };
            match log.settle(&chat.id, open.row, to, why) {
                Ok(row) => {
                    if let Some(kept) = inbox::kept_in(row.data.as_deref()) {
                        attached::follow(to, &kept.files);
                    }
                }
                Err(Error::Settled(_)) => {}
                Err(error) => return Err(error),
            }
        }
        if messages.open.is_empty() {
            self.given.remove(key);
        }
        Ok(())
    }

    /// Whether the agent `open` was given to is gone. One in a sandbox is once all it wrote is here,
    /// or will not come.
    fn ended(&self, key: &Key, open: &Open) -> bool {
        if is_sandboxes(key) {
            let limit = vendetta_protocol::deadline("SANDBOX_COPIED", COPIED);
            return open
                .gone
                .is_some_and(|gone| sandboxes::is_whole(&key.1) || gone.elapsed() >= limit);
        }
        let to = open.to.as_ref().map(|(agent, start)| (agent.pid, &**start));
        let exited = match (to, self.targets.get(key)) {
            (Some((pid, start)), _) => history::process_exited(pid, start),
            (None, Some(target)) => !target.live,
            // Not listed yet.
            (None, None) => false,
        };
        // What its keeper noted says first which it never read and which rows the others are, and is
        // gone only once that is said.
        exited
            && !crate::terminals::headless::is_noted(key, to)
            && !said_to_wait(&open.id)
            && !said_to_be_stored(&open.name)
    }

    /// Asks the bridge of the conversation's agent what became of its messages.
    pub(super) fn ask(&mut self, key: &Key) -> Result<(), Error> {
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
        // One given again since it was asked goes by its new id.
        self.take_given()?;
        if let Some(messages) = self.given.get_mut(key) {
            messages.stored(rows);
        }
        for (id, fate) in fates {
            self.fate(key, id, fate)?;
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
        // A sandbox's says so through its worker (`told`).
        if is_sandboxes(key) || self.silent.contains(key) {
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
            self.join_named(&key)?;
            self.place_ran(&key)?;
            self.drop_unread(&key)?;
            let Some(messages) = self.given.get_mut(&key) else {
                continue;
            };
            if is_sandboxes(&key) {
                for open in &mut messages.open {
                    if let Some((agent, start)) = &open.to
                        && sandboxes::has_ended(&key.1, agent.pid, start)
                    {
                        open.gone.get_or_insert_with(Instant::now);
                    }
                }
            }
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
            let nothing = is_sandboxes(&key) && path.is_none();
            if nothing || self.read.get(&key) == Some(&path.and_then(stamp).unwrap_or_default()) {
                self.settle_given(&key, State::MayHaveArrived, None, |open| {
                    ended.contains(&open.request)
                })?;
            } else {
                self.queue.push_back(key);
            }
        }
        Ok(())
    }

    /// What the agent can do that the conversation's messages were given to last.
    fn its(&self, key: &Key) -> Capabilities {
        let open = self.given.get(key).map(|messages| &messages.open);
        let to = open.and_then(|open| open.iter().rev().find_map(|open| open.to.as_ref()));
        match to {
            Some((agent, _)) => crate::agents::harness::of(agent),
            None => crate::agents::harness::of_conversation(&key.0, &key.1),
        }
    }

    /// Settles what a stopped turn had not read, where no bridge tells of it: the harness forgets
    /// that. One given just as the turn ended can still begin the next, and has a while to. One
    /// that is matched may be back in its harness's own prompt, and go from there: [`Self::matched`]
    /// settles it.
    fn drop_unread(&mut self, key: &Key) -> Result<(), Error> {
        let harness = self.its(key);
        if harness.native_interaction || harness.matches_messages {
            return Ok(());
        }
        let path = self.targets.get(key).and_then(|target| target.path.clone());
        let is_read =
            self.read.get(key) == Some(&path.as_deref().and_then(stamp).unwrap_or_default());
        let (Some(messages), Some(chat)) = (self.given.get_mut(key), self.chats.get(key)) else {
            return Ok(());
        };
        let log = copier::lock(&self.log);
        for open in messages
            .open
            .iter_mut()
            .filter(|open| open.stopped.is_none())
        {
            if log.noticed_after(&chat.id, INTERRUPTED, open.at_ms)? {
                open.stopped = Some(Instant::now());
            }
        }
        drop(log);
        // What is not read yet may name it.
        if !is_read {
            return Ok(());
        }
        self.settle_given(key, State::Refused, Some(DROPPED), |open| {
            !open.waits && open.stopped.is_some_and(|at| at.elapsed() >= WORD)
        })
    }

    /// A message of the inbox whose record was written before it was known as that: an older worker
    /// knows no inbox. Its bridge names the record all the same.
    fn join_named(&mut self, key: &Key) -> Result<(), Error> {
        let (Some(messages), Some(chat)) = (self.given.get_mut(key), self.chats.get(key)) else {
            return Ok(());
        };
        let mut log = copier::lock(&self.log);
        let mut joined = Vec::new();
        for open in messages.open.iter().filter(|open| open.kept) {
            let Some(row) = messages.rows.iter().find(|row| row.id == open.name) else {
                continue;
            };
            let source = |part: u32| Source {
                id: row.row.clone(),
                part: part.into(),
            };
            let own = source(row.part);
            if log.find(&chat.id, &own)?.is_some() {
                if log.join(&chat.id, open.row, Read::As(&own))?.is_none() {
                    continue;
                }
            } else if log.find(&chat.id, &source(0))?.is_some() {
                // Several went as one record, written as one row.
                let part = Entry {
                    source: own,
                    kind: Kind::Message,
                    request: Some(open.request.clone()),
                    content: Content::default(),
                };
                log.append(&chat.id, &[part], None)?;
            } else {
                continue;
            }
            joined.push(open.request.clone());
        }
        drop(log);
        if !joined.is_empty() {
            messages.open.retain(|open| !joined.contains(&open.request));
            inbox::changed();
        }
        if messages.open.is_empty() {
            self.given.remove(key);
        }
        Ok(())
    }

    /// A command that ran, and that its transcript has no word of, has a place of its own.
    fn place_ran(&mut self, key: &Key) -> Result<(), Error> {
        let (Some(messages), Some(chat)) = (self.given.get_mut(key), self.chats.get(key)) else {
            return Ok(());
        };
        let is_over = |open: &mut Open| open.ran.is_some_and(|ran| ran.elapsed() >= WORD);
        for open in messages.open.extract_if(.., is_over) {
            inbox::ran(&mut copier::lock(&self.log), &chat.id, &open.request)?;
            inbox::changed();
        }
        if messages.open.is_empty() {
            self.given.remove(key);
        }
        Ok(())
    }

    /// The prompts of `part` whose own records name the message they are. Asked of the log: its
    /// agent may be gone, and this worker another.
    fn named(&self, key: &Key, part: &LogPart) -> Result<Vec<StoredRow>, Error> {
        let mut named = Vec::new();
        let chat = self.chats.get(key).map(|chat| &chat.id);
        for (record, id) in names(part) {
            if let Some(sent) = self.log().sent(&id)?
                && Some(&sent.chat) == chat
            {
                named.push(StoredRow {
                    id,
                    row: record.source.clone(),
                    part: record.part,
                });
            }
        }
        Ok(named)
    }

    /// Which messages given the prompts of `part` are, or none when a row's word is to be waited
    /// for.
    pub(super) fn tied(
        &mut self,
        key: &Key,
        part: &LogPart,
    ) -> Result<Option<Vec<StoredRow>>, Error> {
        // First: once it is not on its way, what is noted of it is here to take.
        if names(part).any(|(_, id)| is_going(&id)) {
            return Ok(None);
        }
        // Whatever the part holds was given before it was read.
        self.take_given()?;
        if self.its(key).matches_messages {
            return self.matched(key, part).map(Some);
        }
        self.ask(key)?;
        let by_record = self.named(key, part)?;
        let Some(messages) = self.given.get(key) else {
            return Ok(Some(self.without_rows(key, by_record)?));
        };
        let known = |record: &&LogRecord| {
            let mut rows = messages.rows.iter().chain(&by_record);
            rows.any(|row| row.row == record.source)
        };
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
        let is_open = |row: &&StoredRow| messages.open.iter().any(|open| open.name == row.id);
        // One named before the transcript has it stays given.
        let is_here = |row: &&StoredRow| part.records.iter().any(|record| record.source == row.row);
        let named = messages.rows.iter().filter(is_open);
        let mut tied: Vec<StoredRow> = named.filter(is_here).cloned().collect();
        let untied: Vec<&Open> = messages
            .open
            .iter()
            .filter(|open| !open.command && !open.waits)
            .filter(|open| {
                let mut rows = messages.rows.iter().chain(&by_record);
                rows.all(|row| row.id != open.name)
            })
            .collect();
        // Nobody says which record a sandbox's was: its text alone tells, by another clock.
        let (told_later, clocks) = match is_sandboxes(key) {
            true => (false, CLOCKS_MS),
            false => (true, 0),
        };
        let mut waits = false;
        let mut left = &untied[..];
        for (record, text, given) in unnamed {
            let Some((at, count)) = named_by(text, record.ts_ms + clocks, left) else {
                continue;
            };
            waits |= told_later
                && left[at..at + count]
                    .iter()
                    .any(|open| !self.ended(key, open));
            // Only the mark tells it from the same words typed in the terminal.
            if given {
                tied.extend(
                    (record.part..)
                        .zip(&left[at..at + count])
                        .map(|(part, open)| StoredRow {
                            id: open.name.clone(),
                            row: record.source.clone(),
                            part,
                        }),
                );
                left = &left[at + count..];
            }
        }
        // A bridge names no command: its record is the first given in those words. Nor does anyone
        // name a sandbox's `/word` that Claude doesn't know and takes as text.
        let mut commands: Vec<&Open> = messages.open.iter().filter(|open| open.command).collect();
        for record in &part.records {
            if let LogSaid::Prompt {
                text,
                command,
                given,
                ..
            } = &record.said
                && (*command || *given && is_sandboxes(key))
                && let Some(at) = commands.iter().position(|open| {
                    open.at_ms <= record.ts_ms + clocks && open.text.trim() == text.trim()
                })
            {
                tied.push(StoredRow {
                    id: commands.remove(at).name.clone(),
                    row: record.source.clone(),
                    part: record.part,
                });
            }
        }
        // A harness that logs a command as words: its keeper names the row, if a moment later.
        waits |= told_later
            && commands.iter().any(|open| {
                let mut said = part.records.iter().filter(|record| !known(record));
                !self.ended(key, open)
                    && said.any(|record| {
                        matches!(&record.said, LogSaid::Prompt { text, command: false, .. }
                            if open.at_ms <= record.ts_ms && open.text.trim() == text.trim())
                    })
            });
        for row in &mut tied {
            if let Some(open) = messages.open.iter().find(|open| open.name == row.id) {
                row.id.clone_from(&open.request);
            }
        }
        tied.extend(by_record);
        let kept = self.without_rows(key, tied)?;
        let Some(messages) = self.given.get_mut(key) else {
            return Ok(Some(kept));
        };
        if waits && messages.waits.get_or_insert_with(Instant::now).elapsed() < WORD {
            return Ok(None);
        }
        messages.waits = None;
        Ok(Some(kept))
    }

    /// Those of `tied` whose record and message have no row yet: each keeps the one it has. Of
    /// several records that name one message, it is the first.
    fn without_rows(&self, key: &Key, tied: Vec<StoredRow>) -> Result<Vec<StoredRow>, Error> {
        let chat = self.chats.get(key).map(|chat| chat.id.clone());
        let mut kept: Vec<StoredRow> = Vec::with_capacity(tied.len());
        for row in tied {
            if kept.iter().any(|first| first.id == row.id) {
                continue;
            }
            let source = Source {
                id: row.row.clone(),
                part: row.part.into(),
            };
            let sent = self.log().sent(&row.id)?;
            let has_row = sent.is_some_and(|sent| sent.source.is_some());
            if !has_row
                && match &chat {
                    Some(chat) => self.log().find(chat, &source)?.is_none(),
                    None => true,
                }
            {
                kept.push(row);
            }
        }
        Ok(kept)
    }

    /// Which messages the prompts of `part` are where nothing names them: those of its words, in
    /// the order given, before it. Where more than one could be meant none is said to be. Whatever
    /// waits there is taken in with the next prompt: a message that is in none of a later one may
    /// have been taken back, as an interrupt does, and is no longer waited for.
    fn matched(&mut self, key: &Key, part: &LogPart) -> Result<Vec<StoredRow>, Error> {
        let Some(messages) = self.given.get(key) else {
            return Ok(Vec::new());
        };
        let chat = self.chats.get(key).map(|chat| chat.id.clone());
        let open = messages.open.iter();
        let mut left: Vec<&Open> = open.filter(|open| !open.command && !open.waits).collect();
        let mut tied = Vec::new();
        let mut passed = Vec::new();
        for record in &part.records {
            let LogSaid::Prompt {
                text,
                command: false,
                ..
            } = &record.said
            else {
                continue;
            };
            let source = Source {
                id: record.source.clone(),
                part: record.part.into(),
            };
            // One in the log already stays as it was told then.
            if let Some(chat) = &chat
                && self.log().find(chat, &source)?.is_some()
            {
                continue;
            }
            if let Some(run) = only_run(text, record.ts_ms, &left) {
                let rows = (record.part..).zip(left.drain(run));
                tied.extend(rows.map(|(part, open)| StoredRow {
                    id: open.request.clone(),
                    row: record.source.clone(),
                    part,
                }));
            }
            // It may be typed for a while after it was noted.
            let is_passed = |open: &&Open| open.at_ms + WORD.as_millis() as i64 <= record.ts_ms;
            passed.extend(
                left.extract_if(.., |open| is_passed(open))
                    .map(|open| open.request.clone()),
            );
        }
        self.settle_given(key, State::MayHaveArrived, None, |open| {
            passed.contains(&open.request)
        })?;
        Ok(tied)
    }

    /// The rows `read` were written. One given before them may still wait in its harness, and stays
    /// open as long as its agent runs.
    pub(super) fn given_read(&mut self, key: &Key, read: &[StoredRow]) {
        let Some(messages) = self.given.get_mut(key) else {
            return;
        };
        let is_read = |open: &Open| read.iter().any(|row| row.id == open.request);
        if messages.open.iter().any(|open| open.kept && is_read(open)) {
            inbox::changed();
        }
        messages.open.retain(|open| !is_read(open));
        if messages.open.is_empty() {
            self.given.remove(key);
        }
    }
}

/// The messages, one after another in `open`, that a prompt's text is; none when others of them
/// could be it as well. Its harness stamps it to the second, so one of that second counts.
fn only_run(text: &str, at_ms: i64, open: &[&Open]) -> Option<std::ops::Range<usize>> {
    let text = without_spaces(text);
    if text.is_empty() {
        return None;
    }
    let given = open.partition_point(|open| open.at_ms / 1000 <= at_ms / 1000);
    let given: Vec<String> = open[..given]
        .iter()
        .map(|open| without_spaces(&open.text))
        .collect();
    let mut found = None;
    for from in 0..given.len() {
        let mut left = &text[..];
        for (at, one) in given.iter().enumerate().skip(from) {
            let Some(rest) = left.strip_prefix(&one[..]) else {
                break;
            };
            left = rest;
            if left.is_empty() {
                if found.replace(from..at + 1).is_some() {
                    return None;
                }
                break;
            }
        }
    }
    found
}

/// A message as it can be told again: its harness may write a tab as spaces, and put no line break
/// between two it joins.
pub(super) fn without_spaces(text: &str) -> String {
    let is_space = |one: char| one.is_whitespace() || one.is_control();
    text.replace(is_space, "")
}

/// The prompts of `part` that name the message they are, each with its name.
fn names(part: &LogPart) -> impl Iterator<Item = (&LogRecord, String)> {
    part.records.iter().filter_map(|record| match &record.said {
        LogSaid::Prompt {
            name: Some(name), ..
        } => Some((record, message_of(name))),
        _ => None,
    })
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
    let is_prompt = |record: &LogRecord| matches!(record.said, LogSaid::Prompt { .. });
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
