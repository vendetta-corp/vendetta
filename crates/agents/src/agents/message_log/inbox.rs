//! The inbox is the log: a message sent under a request of its sender's is written as waiting before
//! the sender hears that it was taken, and goes from there to its agent, one at a time. Whoever
//! gives them (the worker's `control::inbox`) asks what is unsettled and notes what came of it, so a
//! crash anywhere leaves a row that says where it was. The same request again is the same row.

use super::{
    attached,
    copier::{self, lock},
    given::{ATTEMPT, attempt_of, data_with, message_of},
    sandboxes,
};
use crate::agents::{
    prompts::{Origin, Target},
    staged,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Condvar, Mutex, PoisonError, Weak},
    time::{Duration, Instant, SystemTime},
};
use vendetta_harness::Capabilities;
use vendetta_message_log::{Chat, Content, Entry, Kind, Log, Message as Sent, Read, Row, Source};
pub use vendetta_message_log::{Error, State};
use vendetta_protocol::{InputBlockReason, rpc::chat_log::QueuedRow};

/// How long a sender waits for a log that a worker just started has yet to open.
const OPENS: Duration = Duration::from_secs(5);
/// How long a log that does not open is waited for at all: past one more try (`AGAIN`), nobody can
/// say when it will.
const GIVEN_UP: Duration = Duration::from_secs(120);
/// The longest text a message can be given with.
pub const MAX_TEXT: usize = 64 * 1024;
/// Why a message is over here that waits at the computer its chat moved to.
pub const HANDED_ON: &str = "handed_on";
/// In a row's data: what giving it needs besides its words.
const KEPT: &str = "kept";
/// There too, of one that its chat does not show.
const UNSHOWN: &str = "unshown";

enum Open {
    /// No log is kept in this process, as in a sandbox's.
    Nowhere,
    /// Not yet, or not at this moment, since then.
    Soon(Instant),
    Yes(Weak<Mutex<Log>>),
    Full,
    /// Damaged, or a later release's.
    Never,
}

vendetta_instance::instance_local! {
    static OPEN: (Mutex<Open>, Condvar) = (Mutex::new(Open::Nowhere), Condvar::new());
}
vendetta_instance::instance_local! {
    static CHANGED: (Mutex<bool>, Condvar) = (Mutex::new(true), Condvar::new());
}

/// How many requests cancelled before their message came are remembered.
const NEVER: usize = 1024;
vendetta_instance::instance_local! {
    static CANCELLED: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
}

/// Whether the message of `request` was cancelled before it came, and is taken no more.
pub fn is_never_taken(request: &str) -> bool {
    let cancelled = CANCELLED.lock().unwrap_or_else(PoisonError::into_inner);
    cancelled.iter().any(|cancelled| cancelled == request)
}

fn is(open: Open) {
    *OPEN.0.lock().unwrap_or_else(PoisonError::into_inner) = open;
    OPEN.1.notify_all();
}

/// This process opens a log soon.
pub(super) fn expected() {
    is(Open::Soon(Instant::now()));
}

/// Whether a log expected since `since` may still open in a moment.
fn is_awaited(since: Instant) -> bool {
    since.elapsed() < vendetta_protocol::deadline("MESSAGE_LOG_GIVEN_UP", GIVEN_UP)
}

/// `log` takes messages.
pub(super) fn opened(log: &Arc<Mutex<Log>>) {
    is(Open::Yes(Arc::downgrade(log)));
    changed();
}

/// It takes none for now, as `error` says.
pub fn closed(error: &Error) {
    let mut open = OPEN.0.lock().unwrap_or_else(PoisonError::into_inner);
    *open = match (error, &*open) {
        (Error::DiskFull, _) => Open::Full,
        (Error::Damaged | Error::Newer(_), _) => Open::Never,
        (_, Open::Soon(since)) => Open::Soon(*since),
        _ => Open::Soon(Instant::now()),
    };
    OPEN.1.notify_all();
}

/// The open log, waited for a little while a worker just started opens it; where none is kept, not.
pub(super) fn log() -> Result<Arc<Mutex<Log>>, Error> {
    let wait = vendetta_protocol::deadline("MESSAGE_LOG_OPEN", OPENS);
    let open = OPEN.0.lock().unwrap_or_else(PoisonError::into_inner);
    let soon = |open: &mut Open| match open {
        Open::Soon(_) => true,
        Open::Yes(log) => log.strong_count() == 0,
        Open::Nowhere | Open::Full | Open::Never => false,
    };
    let waited = OPEN.1.wait_timeout_while(open, wait, soon);
    let (open, _) = waited.unwrap_or_else(PoisonError::into_inner);
    match &*open {
        Open::Yes(log) => log.upgrade().ok_or(Error::InUse),
        Open::Full => Err(Error::DiskFull),
        Open::Never => Err(Error::Damaged),
        Open::Nowhere | Open::Soon(_) => Err(Error::InUse),
    }
}

/// Whether this worker saves messages before it gives them to agents that can do `its`: those whose
/// harness says what became of each, where a log is kept that can be read, or may be in a moment.
pub fn saves(its: Capabilities) -> bool {
    its.saves_messages && !never_opens()
}

/// Whether, in a sandbox, its host may save them: they are given here under the host's ids.
pub fn host_saves(its: Capabilities) -> bool {
    vendetta_instance::var_os(vendetta_protocol::SANDBOX_ENV).is_some() && its.has_mod
}

/// Whether this process keeps a log.
pub fn is_kept() -> bool {
    !matches!(
        &*OPEN.0.lock().unwrap_or_else(PoisonError::into_inner),
        Open::Nowhere
    )
}

/// Whether nothing can be saved here, nor will be soon: messages go as they would without a log.
pub fn never_opens() -> bool {
    if vendetta_instance::var_os(vendetta_protocol::SANDBOX_ENV).is_some() {
        return true;
    }
    match &*OPEN.0.lock().unwrap_or_else(PoisonError::into_inner) {
        Open::Never => true,
        Open::Soon(since) => !is_awaited(*since),
        _ => false,
    }
}

/// A message changed, which the keeper tells the worker's clients.
pub fn changed() {
    super::wake();
    copier::changed(true);
    look();
}

/// One may go now.
pub fn look() {
    *CHANGED.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
    CHANGED.1.notify_all();
}

/// Rests until a message changed, or for `time`.
pub fn rest(time: Duration) {
    let changed = CHANGED.0.lock().unwrap_or_else(PoisonError::into_inner);
    let rested = CHANGED
        .1
        .wait_timeout_while(changed, time, |changed| !*changed);
    *rested.unwrap_or_else(PoisonError::into_inner).0 = false;
}

/// For which run a message starts its agent again, and how often it did: with the message, so that a
/// restart forgets no try.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Starts {
    /// The process key of the last run there was, as it was sent or last started: it had ended, or
    /// was being stopped.
    pub after: String,
    #[serde(default)]
    pub times: u8,
    #[serde(default)]
    pub at_ms: i64,
}

/// A message queued with "After this turn": it goes in a turn of its own, once the one it was
/// written in has ended. Until then its chat shows it in the queue alone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct AfterTurn {
    /// Its place among those of its chat.
    pub place: i64,
    /// Its chat's queue stands still until its owner has it go on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
}

/// What giving a message needs besides its words.
#[derive(Clone, Deserialize, Serialize)]
pub struct Kept {
    pub origin: Origin,
    /// The owner wrote it themselves, so it may go on from Escape.
    pub owners: bool,
    /// A slash command, which its harness runs.
    pub command: bool,
    /// The schedule that sent it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    /// How it names its session, when its sender says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub naming: Option<vendetta_harness::native::Naming>,
    /// The process it was last given to, by pid and start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<(u32, String)>,
    /// When it was given under the id it has, and not when it was asked for again: what was read
    /// before is not it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given_ms: Option<i64>,
    /// Of the first of its conversation: until when its agent may be started for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts_by: Option<i64>,
    /// Its agent did not run as its owner sent it, so it starts that. None for one that waited
    /// before: nothing is started for that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts: Option<Starts>,
    /// Its owner took it back from the harness it was given to.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancelled: bool,
    /// What the parts of a team update are about: what is over by the time it goes is left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub about: Vec<crate::agents::relay::About>,
    /// The files its text names ([`attached`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Those whose words its text lacks yet, and where they go: beside the text, which has no mark
    /// there. Until it has them it goes nowhere.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recordings: Vec<vendetta_protocol::rpc::conversation::Recording>,
    /// It is in the queue. One its harness has under its id is not any more, but any other message;
    /// one handed on past the inbox is until that took it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_turn: Option<AfterTurn>,
    /// It is a turn of a group its agent is a member of: it waits behind all else, and holds up
    /// nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<GroupTurn>,
}

impl Kept {
    /// Of a turn of a group.
    pub fn of_group(of: GroupTurn) -> Self {
        Self {
            origin: vendetta_protocol::prompt_lines::Own::Group.origin(),
            owners: false,
            command: false,
            schedule: None,
            naming: None,
            to: None,
            given_ms: None,
            starts_by: None,
            starts: None,
            cancelled: false,
            about: Vec::new(),
            files: Vec::new(),
            recordings: Vec::new(),
            after_turn: None,
            group: Some(of),
        }
    }
}

/// Whose turn a message is: member `no` of `group` (`crate::agents::group_members`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct GroupTurn {
    pub group: String,
    pub no: u32,
}

/// A message of the inbox, as its row was when it was read.
#[derive(Clone)]
pub struct Message {
    pub request: String,
    pub harness: String,
    pub session: String,
    /// As its agent gets it.
    pub text: String,
    pub at_ms: i64,
    pub state: State,
    /// Why it waits: an [`InputBlockReason`]; or why it was refused.
    pub why: Option<String>,
    pub kept: Kept,
    /// What it was last given under.
    pub attempt: Option<String>,
    pub(super) chat: String,
    pub(super) key: i64,
}

pub(super) fn kept_in(data: Option<&str>) -> Option<Kept> {
    let mut data: Value = serde_json::from_str(data?).ok()?;
    serde_json::from_value(data.get_mut(KEPT)?.take()).ok()
}

fn read(log: &Log, row: Row) -> Result<Option<Message>, Error> {
    let (Some(request), Some(state), Some(kept)) =
        (row.request, row.state, kept_in(row.data.as_deref()))
    else {
        return Ok(None);
    };
    let chat = log.chat(&row.chat)?;
    let Some(session) = chat.conversation else {
        return Ok(None);
    };
    Ok(Some(Message {
        request,
        harness: chat.harness,
        session,
        attempt: attempt_of(row.data.as_deref()),
        text: row.text,
        at_ms: row.at_ms,
        state,
        why: row.why,
        kept,
        chat: row.chat,
        key: row.key,
    }))
}

/// Takes a message to the conversation `key`, its harness and id, whether or not that began: once
/// this returns it is on the disk. One taken before under the same
/// request is answered as it is now, whatever `text` says; one cancelled before it came is refused.
pub fn accept(key: &super::Key, request: &str, text: &str, kept: &Kept) -> Result<Message, Error> {
    accept_as(key, request, text, kept, false)
}

/// [`accept`], of one that another computer hands on: one that was handed on from here before waits
/// here again.
pub fn accept_back(
    key: &super::Key,
    request: &str,
    text: &str,
    kept: &Kept,
) -> Result<Message, Error> {
    accept_as(key, request, text, kept, true)
}

fn accept_as(
    key: &super::Key,
    request: &str,
    text: &str,
    kept: &Kept,
    back: bool,
) -> Result<Message, Error> {
    let log = log()?;
    let mut log = lock(&log);
    let before = log.sent(request)?;
    let left = |row: &Row| {
        back && row.state == Some(State::Cancelled) && row.why.as_deref() == Some(HANDED_ON)
    };
    if let Some(row) = &before
        && !left(row)
    {
        return read(&log, row.clone())?.ok_or(Error::Tied);
    }
    if is_never_taken(request) {
        return Err(Error::Settled(State::Cancelled));
    }
    let (named, saying) = name_files(key, text, kept);
    match accept_new(&mut log, key, request, saying, (before, back)) {
        Ok(row) => read(&log, row)?.ok_or(Error::NoRow),
        Err(error) => {
            named.undo();
            Err(error)
        }
    }
}

/// Whether the files of a message to `key` are there for [`accept`]: a try that ended before it was
/// saved, or that another connection still saves, has given them their names already.
pub fn has_files(key: &super::Key, kept: &Kept) -> bool {
    match is_named(kept) {
        true => staged::are_there(&staged::folder(), (&key.0, &key.1), &kept.files),
        false => attached::are_kept(&kept.files),
    }
}

/// Whether the files of a message get its agent's names.
fn is_named(kept: &Kept) -> bool {
    kept.owners || kept.group.is_some()
}

/// Gives the files of a message that its agent may read unasked, as the owner attached them, or a
/// group that they have the agent in, that agent's names, in what it says too. They keep their own
/// where its text would be too long to be given.
fn name_files(key: &super::Key, text: &str, kept: &Kept) -> (staged::Named, (String, Kept)) {
    let as_it_was = (text.to_owned(), kept.clone());
    if !is_named(kept) {
        return (Default::default(), as_it_was);
    }
    let mut kept = kept.clone();
    let (folder, key) = (staged::folder(), (&*key.0, &*key.1));
    let named = staged::name_for(&folder, key, &mut kept.files, SystemTime::now());
    let renamed = named.text(text);
    if renamed.len() > MAX_TEXT {
        named.undo();
        return (Default::default(), as_it_was);
    }
    for recording in &mut kept.recordings {
        if let Some(before) = text.get(..recording.at) {
            recording.at = named.text(before).len();
        }
    }
    (named, (renamed, kept))
}

/// Saves a message known to be a new one: its row. `before` is that where it was handed on.
fn accept_new(
    log: &mut Log,
    key: &super::Key,
    request: &str,
    (text, mut kept): (String, Kept),
    (before, back): (Option<Row>, bool),
) -> Result<Row, Error> {
    let at_ms = chrono::Utc::now().timestamp_millis();
    let chat = chat_in(log, key, at_ms)?;
    let origin = Some(&kept.origin).filter(|origin| super::part::another(origin));
    let mut content = super::part::prompt(at_ms, text, origin.cloned());
    if let Some(after_turn) = &mut kept.after_turn {
        let queue = queue_of(log, &chat)?;
        let last = queue.last().and_then(|last| last.kept.after_turn.as_ref());
        after_turn.place = last.map_or(0, |last| last.place + 1);
        // It stands or goes as those that wait; behind one alone that may have arrived it stands.
        let waits = queue.iter().find(|queued| queued.state == State::Waiting);
        // One that stood where it comes from goes on here only once its owner says so.
        let stood = back && after_turn.paused;
        if stood {
            arrange(log, &queue, true)?;
        }
        after_turn.paused = stood
            || match waits {
                Some(waits) => is_paused(&waits.kept),
                None => (queue.iter()).any(|queued| queued.state == State::MayHaveArrived),
            };
    }
    let mut data = data_with(content.data.as_deref(), KEPT, json!(kept));
    if kept.after_turn.is_some() {
        data = data_with(Some(&data), UNSHOWN, true.into());
    }
    if kept.command {
        data = data_with(Some(&data), "command", true.into());
    }
    content.data = Some(data);
    let message = Sent {
        request: request.to_owned(),
        why: None,
        content,
    };
    let row = match before {
        Some(before) => log.accept_again(&before.chat, before.key, &message)?,
        None => log.accept(&chat, &message)?,
    };
    attached::follow(State::Waiting, &kept.files);
    Ok(row)
}

/// Has the turn `request` of a group never be taken, over a restart too. False when it came before.
pub fn refuse_for_good(key: &super::Key, request: &str, of: GroupTurn) -> Result<bool, Error> {
    let log = log()?;
    let mut log = lock(&log);
    if log.sent(request)?.is_some() {
        return Ok(false);
    }
    let at_ms = chrono::Utc::now().timestamp_millis();
    let chat = chat_in(&mut log, key, at_ms)?;
    let kept = Kept::of_group(of);
    let mut content = super::part::prompt(at_ms, String::new(), Some(kept.origin.clone()));
    let data = data_with(content.data.as_deref(), KEPT, json!(kept));
    content.data = Some(data_with(Some(&data), UNSHOWN, true.into()));
    let message = Sent {
        request: request.to_owned(),
        why: None,
        content,
    };
    log.refuse(&chat, &message)?;
    Ok(true)
}

/// The message taken under `request`, for as long as its row exists.
pub fn find(request: &str) -> Result<Option<Message>, Error> {
    let log = log()?;
    let log = lock(&log);
    match log.sent(request)? {
        Some(row) => read(&log, row),
        None => Ok(None),
    }
}

/// [`find`] for a cancel: where there is none, one that is still coming is not taken any more.
pub fn find_or_refuse(request: &str) -> Result<Option<Message>, Error> {
    let log = log()?;
    // Held until it is noted, so that none is taken in between.
    let log = lock(&log);
    if let Some(row) = log.sent(request)? {
        return read(&log, row);
    }
    if !is_never_taken(request) {
        let mut cancelled = CANCELLED.lock().unwrap_or_else(PoisonError::into_inner);
        cancelled.truncate(NEVER - 1);
        cancelled.push_front(request.to_owned());
    }
    Ok(None)
}

/// As [`find`], waiting for no log that is not open yet.
pub fn peek(request: &str) -> Result<Option<Message>, Error> {
    let soon = matches!(
        &*OPEN.0.lock().unwrap_or_else(PoisonError::into_inner),
        Open::Nowhere | Open::Soon(_)
    );
    if soon {
        Err(Error::InUse)
    } else {
        find(request)
    }
}

/// Whether the log is not open now, as after a start or on a full disk: what it holds is not known.
/// Not for one that did not open for long: nobody can wait for that.
pub fn hidden() -> bool {
    match &*OPEN.0.lock().unwrap_or_else(PoisonError::into_inner) {
        Open::Yes(log) => log.strong_count() == 0,
        Open::Soon(since) => is_awaited(*since),
        Open::Full => true,
        Open::Nowhere | Open::Never => false,
    }
}

/// [`log`] for a message that goes past the inbox: none where none is kept, or opens.
fn log_to_note() -> Result<Option<Arc<Mutex<Log>>>, Error> {
    let none = match &*OPEN.0.lock().unwrap_or_else(PoisonError::into_inner) {
        Open::Nowhere => true,
        Open::Soon(since) => !is_awaited(*since),
        _ => false,
    };
    if none {
        return Ok(None);
    }
    match log() {
        Err(Error::DiskFull | Error::Damaged) => Ok(None),
        log => log.map(Some),
    }
}

/// Whether the message sent under `request` waits here, and its agent was not given it.
pub fn waits(request: &str) -> bool {
    peek(request).is_ok_and(|message| message.is_some_and(|sent| sent.state == State::Waiting))
}

/// What becomes of a message of the inbox that `row` has as given and its harness surely gave back
/// unread, whoever hears of it first: it goes later, unless its owner took it back.
pub(super) fn given_back(row: &Row) -> State {
    match kept_in(row.data.as_deref()) {
        Some(kept) if kept.cancelled => State::Cancelled,
        _ => State::Waiting,
    }
}

/// Whether a row has the words of the message sent under `request` since it was given: then that is
/// its row.
pub(super) fn was_read(log: &mut Log, request: &str) -> Result<bool, Error> {
    let Some(row) = log.sent(request)? else {
        return Ok(false);
    };
    let Some(given_ms) = kept_in(row.data.as_deref()).and_then(|kept| kept.given_ms) else {
        return Ok(false);
    };
    let joined = log.join(&row.chat, row.key, Read::Since(given_ms))?;
    Ok(joined.is_some())
}

/// Whether a full disk is why.
pub fn is_full() -> bool {
    matches!(
        &*OPEN.0.lock().unwrap_or_else(PoisonError::into_inner),
        Open::Full
    )
}

/// Whether the log has messages of the conversation `chat` other than its own first.
pub fn has_others(provider: &str, chat: &str) -> Result<bool, Error> {
    if never_opens() {
        return Ok(false);
    }
    let log = log()?;
    let log = lock(&log);
    let Some(kept) = log.chat_of(provider, chat)? else {
        return Ok(false);
    };
    let page = log.page(&kept.id, None, 2)?;
    let mut rows = page.rows.iter().chain(&page.waiting);
    Ok(rows.any(|row| row.request.as_deref() != Some(chat)))
}

/// The messages whose fate is still open, in the order they were taken.
pub fn unsettled() -> Result<Vec<Message>, Error> {
    let log = log()?;
    let log = lock(&log);
    let rows = log.unsettled()?.into_iter();
    let read = rows.map(|row| read(&log, row));
    read.filter_map(Result::transpose).collect()
}

/// Has the files of all messages last as long as those need them. Also of one that ended and left
/// its files, as the worker stopped in between or they could not be removed.
pub fn keep_files() -> Result<(), Error> {
    let messages = unsettled()?;
    for message in &messages {
        attached::follow(message.state, &message.kept.files);
    }
    let named = |file: &String| {
        messages
            .iter()
            .any(|message| message.kept.files.contains(file))
    };
    for file in attached::ahead(&staged::folder()) {
        let Some(name) = Path::new(&file).file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if named(&file) {
            continue;
        }
        let log = log()?;
        let log = lock(&log);
        let mut rows = log.with_data(name)?;
        rows.retain(|row| {
            kept_in(row.data.as_deref()).is_some_and(|kept| kept.files.contains(&file))
        });
        let ended = |row: &Row| matches!(row.state, Some(State::Cancelled | State::Refused));
        if !rows.is_empty() && rows.iter().all(ended) {
            attached::follow(State::Cancelled, &[file]);
        }
    }
    Ok(())
}

/// `why` as a row has it.
pub fn code(why: InputBlockReason) -> String {
    let code = serde_json::to_value(why).unwrap_or_default();
    code.as_str().unwrap_or_default().to_owned()
}

impl Message {
    pub fn conversation_key(&self) -> String {
        vendetta_protocol::logged_key(&self.harness, &self.session)
    }

    /// Whether its agent runs in a sandbox of this host's.
    pub fn in_sandbox(&self) -> bool {
        vendetta_protocol::sandbox_identity(&self.session).is_some()
    }

    /// Why it waits, as a client is told.
    pub fn reason(&self) -> Option<InputBlockReason> {
        serde_json::from_value(self.why.as_deref()?.into()).ok()
    }

    /// The process it was last given to; none in a sandbox, whose processes are not this host's.
    pub fn target(&self) -> Option<Target> {
        let (pid, start) = self.kept.to.clone().filter(|_| !self.in_sandbox())?;
        Some(Target {
            boot: vendetta_ui_common::process::boot_id().to_owned(),
            provider: self.harness.parse().ok()?,
            pid,
            start,
            session_id: self.session.clone(),
            conversation_key: self.conversation_key(),
        })
    }

    /// Whether the chat it was sent to was deleted, also where its conversation has another since.
    pub fn chat_deleted(&self) -> Result<bool, Error> {
        let log = log()?;
        let log = lock(&log);
        Ok(log.was_deleted(&self.harness, &self.session)?
            && matches!(log.chat(&self.chat), Err(Error::Gone)))
    }

    /// Whether the process it was last given to still runs.
    pub fn its_process_runs(&self) -> bool {
        let to = self.kept.to.as_ref();
        to.is_some_and(|(pid, start)| match self.in_sandbox() {
            true => !sandboxes::has_ended(&self.session, *pid, start),
            false => !crate::agents::history::process_exited(*pid, start),
        })
    }

    /// Whether it was last given to this process.
    pub fn went_to(&self, pid: u32, start: &str) -> bool {
        let to = self.kept.to.as_ref();
        to.is_some_and(|(its, began)| *its == pid && began == start)
    }

    /// Notes what came of it, unless its row went on since it was read; whether it was noted.
    pub fn settle(&self, to: State, why: Option<&str>) -> Result<bool, Error> {
        let log = log()?;
        let mut log = lock(&log);
        let Some(row) = log.sent(&self.request)? else {
            return Ok(false);
        };
        if row.state != Some(self.state) || attempt_of(row.data.as_deref()) != self.attempt {
            return Ok(false);
        }
        let (to, why) = match to {
            State::Waiting if given_back(&row) == State::Cancelled => (State::Cancelled, None),
            to => (to, why),
        };
        if self.state != to || self.why.as_deref() != why {
            log.settle(&self.chat, self.key, to, why)?;
            drop(log);
            attached::follow(to, &self.kept.files);
            changed();
        }
        Ok(true)
    }

    /// Whether its agent read it under an older worker, which wrote it as a row of its own: then
    /// that row is it.
    pub fn was_read(&self) -> Result<bool, Error> {
        let log = log()?;
        let mut log = lock(&log);
        let is_last = log.sent(&self.request)?.is_some_and(|row| {
            row.key == self.key && attempt_of(row.data.as_deref()) == self.attempt
        });
        let read = is_last && was_read(&mut log, &self.request)?;
        drop(log);
        if read {
            changed();
        }
        Ok(read)
    }

    /// Notes that its owner takes it back, before its harness is asked to: that says only that it
    /// was taken back, and a restart does so too. Whether its row still stood as it was read.
    pub fn cancels(&self) -> Result<bool, Error> {
        let log = log()?;
        let mut log = lock(&log);
        let Some(row) = log.sent(&self.request)? else {
            return Ok(false);
        };
        let data = row.data.as_deref();
        if row.state != Some(State::Given) || attempt_of(data) != self.attempt {
            return Ok(false);
        }
        let Some(kept) = kept_in(data) else {
            return Ok(false);
        };
        let kept = Kept {
            cancelled: true,
            ..kept
        };
        log.give(
            &self.chat,
            self.key,
            Some(&data_with(data, KEPT, json!(kept))),
        )?;
        Ok(true)
    }

    /// Notes that its agent is about to be started for it. Whether it still waits, as it was read.
    pub fn starts(&self, starts: Starts) -> Result<bool, Error> {
        let log = log()?;
        let mut log = lock(&log);
        let Some(row) = log.sent(&self.request)? else {
            return Ok(false);
        };
        let data = row.data.as_deref();
        let Some(kept) = kept_in(data).filter(|kept| kept.starts == self.kept.starts) else {
            return Ok(false);
        };
        let kept = Kept {
            starts: Some(starts),
            ..kept
        };
        match log.note(&self.chat, self.key, &data_with(data, KEPT, json!(kept))) {
            Ok(_) => Ok(true),
            Err(Error::Settled(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// It surely did not reach its agent, and goes once `why` is over; not when its owner took it
    /// back ([`given_back`]).
    pub fn wait(&self, why: InputBlockReason) -> Result<bool, Error> {
        self.settle(State::Waiting, Some(&code(why)))
    }

    /// It has all its words now, `text`: both are written at once. Whether it still waited for them.
    pub fn heard(&self, text: &str) -> Result<bool, Error> {
        let log = log()?;
        let mut log = lock(&log);
        let Some(row) = log.sent(&self.request)? else {
            return Ok(false);
        };
        let data = row.data.as_deref();
        let Some(kept) = kept_in(data).filter(|kept| !kept.recordings.is_empty()) else {
            return Ok(false);
        };
        let kept = Kept {
            recordings: Vec::new(),
            ..kept
        };
        let data = data_with(data, KEPT, json!(kept));
        match log.complete(&self.chat, self.key, text, &data) {
            Ok(_) => Ok(true),
            Err(Error::Settled(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Whether it is in its chat's queue.
    pub fn is_queued(&self) -> bool {
        self.kept.after_turn.is_some()
    }

    /// Whether it is a group's.
    pub fn is_groups(&self) -> bool {
        self.kept.group.is_some()
    }

    /// Whether its agent is still the member it is for: that may have gone on to another
    /// conversation since. So it is for any that is no group's, and for no group's while groups are
    /// switched off.
    pub fn is_its_members(&self) -> bool {
        use crate::agents::group_members::{are_off, is_in};
        (self.kept.group.as_ref())
            .is_none_or(|turn| !are_off() && is_in(&turn.group, turn.no, &self.conversation_key()))
    }

    fn key(&self) -> super::Key {
        (self.harness.clone(), self.session.clone())
    }

    /// Stops its chat's queue, or has it go on.
    pub fn pause_queue(&self, paused: bool) -> Result<(), Error> {
        pause(&self.key(), paused)
    }

    /// Moves it to the place `to` of its queue, while it waits.
    pub fn move_to(&self, to: usize) -> Result<(), Error> {
        let log = log()?;
        let mut log = lock(&log);
        let mut queue = queue_of(&log, &self.chat)?;
        // One on its way is shown in no place.
        queue.retain(|queued| queued.state != State::Given);
        let is_it = |queued: &Message| queued.request == self.request;
        let from = queue.iter().position(is_it).ok_or(Error::NoRow)?;
        let moved = queue.remove(from);
        if moved.state != State::Waiting {
            return Err(Error::Settled(moved.state));
        }
        let paused = is_paused(&moved.kept);
        queue.insert(to.min(queue.len()), moved);
        arrange(&mut log, &queue, paused)?;
        drop(log);
        changed();
        Ok(())
    }

    /// Notes that it is about to be handed on past the inbox: from here on nobody can say that it
    /// never arrived, but that way itself. False when it is not to go any more as it was read.
    pub fn hands_on(&self) -> Result<bool, Error> {
        let log = log()?;
        let mut log = lock(&log);
        let row = log.sent(&self.request)?.ok_or(Error::NoRow)?;
        let goes =
            row.state == Some(State::Waiting) && row.text == self.text && !is_paused_now(&row);
        if goes {
            log.give(&self.chat, self.key, None)?;
        }
        Ok(goes)
    }

    /// Has it wait in the queue again, as `queued`, when its harness gave it back at once.
    pub fn is_queued_again(&self, queued: &AfterTurn) -> Result<(), Error> {
        let log = log()?;
        let mut log = lock(&log);
        let row = log.sent(&self.request)?.ok_or(Error::NoRow)?;
        let kept = Kept {
            after_turn: Some(queued.clone()),
            ..self.kept.clone()
        };
        let data = data_with(row.data.as_deref(), KEPT, json!(kept));
        let data = data_with(Some(&data), UNSHOWN, true.into());
        log.settle_as(&self.chat, self.key, State::Waiting, None, Some(&data))?;
        Ok(())
    }

    /// Takes it out of the queue, unless it went on since it was read; whether it did.
    pub fn leaves_queue(&self) -> Result<bool, Error> {
        let log = log()?;
        let mut log = lock(&log);
        let row = log.sent(&self.request)?.ok_or(Error::NoRow)?;
        let same = row.state == Some(self.state) && !row.erased;
        if same {
            log.remove(&self.chat, self.key, chrono::Utc::now().timestamp_millis())?;
            drop(log);
            changed();
        }
        Ok(same)
    }

    /// Queues again, in its place, what nobody can say arrived. Its new row is there before the old
    /// one goes, and once however often this is asked for.
    pub fn send_again(&self) -> Result<(), Error> {
        let request = format!("{}-again", self.request);
        // Asked for before, it may have gone since.
        if !is_over(&request)? {
            let new = accept(&self.key(), &request, &self.text, &self.kept)?;
            if let (State::Waiting, Some(own), Some(queued)) =
                (new.state, &self.kept.after_turn, &new.kept.after_turn)
            {
                let place = own.place;
                let log = log()?;
                stand(&mut lock(&log), &new, AfterTurn { place, ..*queued })?;
            }
        }
        self.leaves_queue()?;
        self.pause_queue(false)
    }

    /// Its harness ran it, and wrote nothing of it: a panel's answer, which only Vendetta gave.
    pub fn ran(&self) -> Result<(), Error> {
        let log = log()?;
        ran(&mut lock(&log), &self.chat, &self.request)
    }
}

/// The queue of a chat in its order: what waits for a turn of its own, what is being handed on, and
/// what nobody can say arrived.
fn queue_of(log: &Log, chat: &str) -> Result<Vec<Message>, Error> {
    let rows = log.open_messages(chat)?.into_iter();
    let read = rows.map(|row| read(log, row)).filter_map(Result::transpose);
    let mut queue = read.collect::<Result<Vec<_>, _>>()?;
    queue.retain(|message| message.kept.after_turn.is_some());
    queue.sort_by_key(|message| message.kept.after_turn.as_ref().map(|queued| queued.place));
    Ok(queue)
}

/// Whether `row` is of its chat's queue.
pub(super) fn is_queued(row: &Row) -> bool {
    kept_in(row.data.as_deref()).is_some_and(|kept| kept.after_turn.is_some())
}

/// The queue among the `rows` of one chat, in its order.
pub(super) fn queued(rows: Vec<Row>) -> Vec<QueuedRow> {
    let rows = rows.into_iter();
    let queued = |row: Row| {
        let queued = kept_in(row.data.as_deref())?.after_turn?;
        let shown = QueuedRow {
            prompt: row.request?,
            text: row.text,
            state: row.state?.as_str().to_owned(),
            paused: queued.paused && row.state == Some(State::Waiting),
        };
        Some((queued.place, shown))
    };
    let mut queue: Vec<_> = rows.filter_map(queued).collect();
    queue.sort_by_key(|(place, _)| *place);
    queue.into_iter().map(|(_, shown)| shown).collect()
}

/// The queue of the conversation `key`.
pub fn queue(key: &super::Key) -> Result<Vec<Message>, Error> {
    let log = log()?;
    let log = lock(&log);
    match log.chat_of(&key.0, &key.1)? {
        Some(chat) => queue_of(&log, &chat.id),
        None => Ok(Vec::new()),
    }
}

/// Whether the message sent under `request` left the queue: handed on, or removed.
pub fn is_over(request: &str) -> Result<bool, Error> {
    let log = log()?;
    let row = lock(&log).sent(request)?;
    Ok(row.is_some_and(|row| row.erased))
}

/// Has those of `queue` that wait stand in its order, `paused` or not.
fn arrange(log: &mut Log, queue: &[Message], paused: bool) -> Result<(), Error> {
    let waits = |message: &&Message| message.state == State::Waiting;
    let places = queue.iter().filter(waits);
    let places = places.filter_map(|message| Some(message.kept.after_turn.as_ref()?.place));
    let mut places: Vec<i64> = places.collect();
    places.sort_unstable();
    for (message, place) in queue.iter().filter(waits).zip(places) {
        stand(log, message, AfterTurn { place, paused })?;
    }
    Ok(())
}

/// Has `message`, which waits, stand in its queue as `queued`.
fn stand(log: &mut Log, message: &Message, queued: AfterTurn) -> Result<(), Error> {
    if message.kept.after_turn.as_ref() == Some(&queued) {
        return Ok(());
    }
    let row = log.sent(&message.request)?.ok_or(Error::NoRow)?;
    let kept = Kept {
        after_turn: Some(queued),
        ..message.kept.clone()
    };
    let data = data_with(row.data.as_deref(), KEPT, json!(kept));
    log.note(&message.chat, message.key, &data)?;
    Ok(())
}

fn is_paused(kept: &Kept) -> bool {
    kept.after_turn.as_ref().is_some_and(|queued| queued.paused)
}

/// Whether `row` is of a queue that stands still.
fn is_paused_now(row: &Row) -> bool {
    kept_in(row.data.as_deref()).is_some_and(|kept| is_paused(&kept))
}

/// Stops the queue of the conversation `key`, or has it go on.
pub fn pause(key: &super::Key, paused: bool) -> Result<(), Error> {
    let log = log()?;
    let mut log = lock(&log);
    if let Some(chat) = log.chat_of(&key.0, &key.1)? {
        pause_in(&mut log, &chat.id, paused)?;
    }
    drop(log);
    changed();
    Ok(())
}

pub(super) fn pause_in(log: &mut Log, chat: &str, paused: bool) -> Result<(), Error> {
    let queue = queue_of(log, chat)?;
    arrange(log, &queue, paused)
}

/// A command its harness has no record of has its place by a source of its own.
pub(super) fn ran(log: &mut Log, chat: &str, request: &str) -> Result<(), Error> {
    let entry = Entry {
        source: Source {
            id: format!("vendetta:{request}"),
            part: 0,
        },
        kind: Kind::Message,
        request: Some(request.to_owned()),
        content: Content::default(),
    };
    match log.append(chat, &[entry], None) {
        // The harness has it after all.
        Err(Error::Tied) => Ok(()),
        done => done,
    }
}

/// Changes the words of a message that still waits here; none when it no longer does.
pub fn edit(request: &str, text: &str) -> Result<Option<Message>, Error> {
    let log = log()?;
    let mut log = lock(&log);
    let Some(row) = log.sent(request)? else {
        return Ok(None);
    };
    let row = match log.edit(&row.chat, row.key, text) {
        Err(Error::Settled(_)) => return Ok(None),
        row => row?,
    };
    let edited = read(&log, row);
    drop(log);
    changed();
    edited
}

/// How many of a manager's latest rows are looked through for what it was told.
const TOLD: usize = 64;

/// What of a team update for the conversation `key` its log does not have yet.
pub fn untold(
    key: &super::Key,
    text: &str,
    about: &[crate::agents::relay::About],
) -> Result<crate::agents::relay::Left, Error> {
    let log = log()?;
    let log = lock(&log);
    let mut told = Vec::new();
    if let Some(chat) = log.chat_of(&key.0, &key.1)? {
        let page = log.page(&chat.id, None, TOLD)?;
        for row in page.rows.iter().chain(&page.waiting) {
            if !matches!(row.state, Some(State::Refused | State::Cancelled))
                && let Some(kept) = kept_in(row.data.as_deref())
            {
                told.push(kept.about);
            }
        }
    }
    Ok(crate::agents::relay::untold(text, about, &told))
}

/// Adds a team update to the one that waits for the conversation `key`, when that is the last there:
/// the row they share. None when one of its own is due, as when that one is being given.
pub fn join(key: &super::Key, text: &str, kept: &Kept) -> Result<Option<Message>, Error> {
    let log = log()?;
    let mut log = lock(&log);
    let mut last = None;
    for row in log.unsettled()? {
        if let Some(message) = read(&log, row)?
            && !message.is_queued()
            && !message.is_groups()
            && (&message.harness, &message.session) == (&key.0, &key.1)
        {
            last = Some(message);
        }
    }
    let Some(last) = last.filter(|last| {
        last.state == State::Waiting && last.kept.origin == kept.origin && !last.kept.cancelled
    }) else {
        return Ok(None);
    };
    let both = crate::agents::relay::joined((&last.text, &last.kept.about), (text, &kept.about));
    match both {
        Some((text, about)) => write_again(&mut log, &last, &text, about),
        None => Ok(None),
    }
}

/// Has an update that waits say `text`, and `about` what. None when it changed since it was read, or
/// is on its way.
pub fn rewrite(
    message: &Message,
    text: &str,
    about: Vec<crate::agents::relay::About>,
) -> Result<Option<Message>, Error> {
    let log = log()?;
    write_again(&mut lock(&log), message, text, about)
}

/// Ends an update that waits and says nothing that still stands. False when it changed since it was
/// read, or is on its way.
pub fn over(message: &Message) -> Result<bool, Error> {
    let log = log()?;
    let mut log = lock(&log);
    let row = log.sent(&message.request)?.ok_or(Error::NoRow)?;
    let same = row.state == Some(State::Waiting) && row.text == message.text;
    if same {
        log.settle(&row.chat, row.key, State::Cancelled, Some("over"))?;
        drop(log);
        changed();
    }
    Ok(same)
}

fn write_again(
    log: &mut Log,
    message: &Message,
    text: &str,
    about: Vec<crate::agents::relay::About>,
) -> Result<Option<Message>, Error> {
    let row = log.sent(&message.request)?.ok_or(Error::NoRow)?;
    let data = row.data.as_deref();
    let Some(kept) = kept_in(data).filter(|_| row.text == message.text) else {
        return Ok(None);
    };
    let data = data_with(data, KEPT, json!(Kept { about, ..kept }));
    match log.rewrite(&row.chat, row.key, text, &data) {
        Ok(row) => read(log, row),
        Err(Error::Settled(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Notes that `message` is about to be given to `agent` under `attempt`: from here on only its
/// harness can say that it never arrived.
pub(super) fn give(
    message: &Message,
    (pid, start): (u32, &str),
    attempt: &str,
) -> Result<(), Error> {
    let log = log()?;
    let mut log = lock(&log);
    let row = log.sent(&message.request)?.ok_or(Error::NoRow)?;
    // Cancelled, edited, given by another, or its queue paused since it was read.
    let same = row.text == message.text
        && !is_paused_now(&row)
        && (attempt_of(row.data.as_deref()) == message.attempt || row.state != Some(State::Given));
    if let Some(state) = row.state.filter(|_| !same) {
        return Err(Error::Settled(state));
    }
    let again = attempt_of(row.data.as_deref()).as_deref() == Some(attempt);
    let cancelled = row.state == Some(State::Given) && given_back(&row) == State::Cancelled;
    // Its owner took it back between two ways of one send.
    if cancelled && !again {
        return Err(Error::Settled(State::Cancelled));
    }
    let before = kept_in(row.data.as_deref()).filter(|_| again);
    let kept = Kept {
        cancelled,
        to: Some((pid, start.to_owned())),
        given_ms: match before {
            Some(before) => before.given_ms,
            None => Some(chrono::Utc::now().timestamp_millis()),
        },
        after_turn: None,
        ..message.kept.clone()
    };
    let mut data = data_with(row.data.as_deref(), KEPT, json!(kept));
    if message.kept.after_turn.is_some() {
        data = data_with(Some(&data), UNSHOWN, false.into());
    }
    let data = data_with(Some(&data), ATTEMPT, attempt.into());
    log.give(&message.chat, message.key, Some(&data))?;
    Ok(())
}

/// What the message that goes past the inbox as `name` was last given to `key` under.
pub(super) fn last_given(key: &super::Key, name: &str) -> Result<Option<String>, Error> {
    let Some(log) = log_to_note()? else {
        return Ok(None);
    };
    let log = lock(&log);
    let (Some(row), Some(chat)) = (log.sent(name)?, log.chat_of(&key.0, &key.1)?) else {
        return Ok(None);
    };
    let last = attempt_of(row.data.as_deref()).unwrap_or_else(|| name.to_owned());
    Ok((row.chat == chat.id).then_some(last))
}

/// Writes a message that goes past the inbox as about to be given under `id`: its row, or none where
/// no log is open or it has no room.
pub(super) fn note_given(
    key: &super::Key,
    id: &str,
    (at_ms, text, origin): (i64, &str, Option<Origin>),
) -> Result<Option<Row>, Error> {
    let Some(log) = log_to_note()? else {
        return Ok(None);
    };
    let mut log = lock(&log);
    let chat = chat_in(&mut log, key, at_ms)?;
    let message = Sent {
        request: message_of(id),
        why: None,
        content: super::part::prompt(at_ms, text.to_owned(), origin),
    };
    let row = match log.accept(&chat, &message) {
        Err(Error::DiskFull) => return Ok(None),
        row => row?,
    };
    // The worker after this one asks for the attempt that counts.
    let again = (id != message.request || attempt_of(row.data.as_deref()).is_some())
        .then(|| data_with(row.data.as_deref(), ATTEMPT, id.into()));
    match log.give(&chat, row.key, again.as_deref()) {
        // Its fate came first; a row of its own is still it.
        Ok(_) | Err(Error::Settled(_)) => Ok(Some(row)),
        Err(error) => Err(error),
    }
}

/// The conversation's chat, made when it has none.
fn chat_in(log: &mut Log, key: &super::Key, at_ms: i64) -> Result<String, Error> {
    if let Some(chat) = log.chat_of(&key.0, &key.1)? {
        return Ok(chat.id);
    }
    let chat = chat_for(key, at_ms)?;
    log.put_chat(&chat)?;
    Ok(chat.id)
}

/// A chat of the log for a conversation that has none.
pub(super) fn chat_for((harness, session): &super::Key, at_ms: i64) -> Result<Chat, Error> {
    Ok(Chat {
        id: vendetta_protocol_rt::process::uuid()
            .map_err(|error| std::io::Error::other(error.to_string()))?,
        home: vendetta_protocol_rt::programs::host_name(),
        term: 1,
        harness: harness.clone(),
        conversation: Some(session.clone()),
        project: None,
        title: None,
        created_ms: at_ms,
        read_n: 0,
        muted: false,
        moved_from: None,
    })
}
