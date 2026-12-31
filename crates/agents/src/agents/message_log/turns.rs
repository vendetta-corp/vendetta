//! A group's turn, as the log has it: where its prompt stands in the member's chat, and the final
//! replies that came between that and the next message. A turn is quiet in the member's own chat: it
//! alerts in the group.

use super::{
    Key,
    copier::lock,
    given::attempt_of,
    inbox::{self, Kept, kept_in, log},
};
use crate::agents::{
    group_members::{self, Groups, Membership},
    harness_link, history, relay,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};
use vendetta_harness::wire::{LogRead, LogRecord, LogSaid, Noted, row_source};
use vendetta_message_log::{Error, Kind, Log, ReadTo, Row, Source, State};
use vendetta_protocol::{
    group_prompt, logged_identity, logged_key,
    prompt_lines::{self, Own},
    relayed::Record,
    rpc::groups::{TurnEnd, TurnReply},
};

/// Of one reply, and of one answer.
const REPLY: usize = 256 * 1024;
const REPLIES: usize = 512 * 1024;
/// How many rows are read at once.
const ROWS: usize = 500;
/// Among how many messages the last one given is looked for.
const LAST: usize = 20;

/// How long the alert of a turn that ended waits for its harness, and then until the log has read it.
/// `VENDETTA_TEST_GROUP_UNREAD_MS` and `VENDETTA_TEST_GROUP_QUIET_READS_MS` in a test.
const QUIET_READS: Duration = Duration::from_secs(2);

/// How long a read of an agent's replies waits for that.
/// `VENDETTA_TEST_GROUP_REPLY_READS_MS` in a test.
const REPLY_READS: Duration = Duration::from_millis(500);

/// How much of what the log lacks a harness reads for whose a turn was, in its parts of a megabyte.
const PARTS: usize = 4;

/// A turn's message.
#[derive(Debug)]
pub struct Turn {
    /// The conversation_key it went to, or waits for; none once that was deleted.
    pub conversation: Option<String>,
    /// [`State::Read`] once its prompt is in the chat; [`State::Given`] until then also where the
    /// harness has saved nothing under its id.
    pub state: State,
    pub why: Option<String>,
    /// Whose it is, while its row says so.
    pub of: Option<inbox::GroupTurn>,
    /// Its harness has it under no id: only its text can tell that it arrived.
    pub unnamed: bool,
    /// Its prompt has its place in the transcript: its agent has begun it.
    pub begun: bool,
    pub came: Came,
}

/// What came of a prompt so far.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Came {
    /// Its final replies, but for those the keeper has.
    pub replies: Vec<TurnReply>,
    pub more: bool,
    /// It has a final reply, handed over or not.
    pub replied: bool,
    /// The `part` of the last of those, which its harness may still send back to work.
    pub last: Option<String>,
    /// That has links, which are checked before its turn ends.
    pub links: bool,
    /// What it ended with after the last of them.
    pub end: Option<TurnEnd>,
    /// Another message came after it: nothing later is its.
    pub next: bool,
    /// That came before it answered, or in one prompt with it.
    pub own_chat: bool,
}

/// The turn `turn`, by its message, or by its prompt in `conversation`; none where there is neither.
pub fn find(turn: &str, conversation: &str, have: &[String]) -> Result<Option<Turn>, Error> {
    let log = log()?;
    let log = lock(&log);
    let row = log.sent(turn)?;
    let chat = match &row {
        Some(row) => Some(log.chat(&row.chat)?),
        None => match logged_identity(conversation) {
            Some((harness, session)) => log.chat_of(harness, session)?,
            None => None,
        },
    };
    let Some(chat) = chat else {
        return Ok(None);
    };
    let session = chat.conversation.as_deref();
    let conversation = session.map(|session| logged_key(&chat.harness, session));
    // What its row says is not the last word, unless that has it as read: its harness may save no
    // ids, and what nobody could say arrived may have.
    let is_read = |row: &Row| !row.erased && row.state.is_none_or(|state| state == State::Read);
    let prompt = match &row {
        Some(row) if is_read(row) => Some(row.clone()),
        row => {
            let own = row.as_ref().map(|row| row.key);
            log.first_with(&chat.id, &group_prompt::last_line(turn), own)?
        }
    };
    if row.is_none() && prompt.is_none() {
        return Ok(None);
    }
    let of = row.as_ref().and_then(|row| kept_in(row.data.as_deref()));
    let unread = row.as_ref().filter(|row| prompt.is_none() && !row.erased);
    let mut found = Turn {
        conversation,
        state: match (&prompt, unread) {
            (Some(_), _) => State::Read,
            (None, unread) => unread.and_then(|row| row.state).unwrap_or(State::Given),
        },
        why: unread.and_then(|row| row.why.clone()),
        of: of.and_then(|kept: Kept| kept.group),
        unnamed: row.as_ref().is_none_or(|row| row.erased),
        begun: prompt.as_ref().is_some_and(|prompt| prompt.n.is_some()),
        came: Came::default(),
    };
    if let Some(prompt) = prompt {
        found.came = came(&log, &prompt, turn, have)?;
    }
    Ok(Some(found))
}

fn came(log: &Log, prompt: &Row, turn: &str, have: &[String]) -> Result<Came, Error> {
    let mut came = Came::default();
    let Some(n) = prompt.n else {
        return Ok(came);
    };
    let next = next(log, &prompt.chat, n, turn)?;
    came.next = next.is_some();
    let moved = next.as_ref().is_some_and(was_moved);
    // Its harness made one prompt of it and another message.
    if !group_prompt::is_whole(turn, &prompt.text) {
        came.own_chat = true;
        return Ok(came);
    }
    let before = next.and_then(|row| row.n).unwrap_or(i64::MAX);
    let finals = finals(log, &prompt.chat, (n, before), &mut came.end)?;
    came.replied = !finals.is_empty();
    if let Some(last) = finals.last() {
        came.last = Some(part(last));
        came.links = last.text.to_ascii_lowercase().contains("vendetta://");
    }
    if moved && !came.replied {
        came.end = came.end.or(Some(TurnEnd::Moved));
    }
    came.own_chat = came.next && !came.replied && came.end.is_none();
    let have: HashSet<&str> = have.iter().map(String::as_str).collect();
    let mut size = 0;
    for row in finals {
        let part = part(&row);
        if have.contains(part.as_str()) {
            continue;
        }
        let text = &row.text[..row.text.floor_char_boundary(REPLY)];
        size += text.len();
        if size > REPLIES {
            came.more = true;
            break;
        }
        came.replies.push(TurnReply {
            part,
            at_ms: row.at_ms,
            cut: text.len() < row.text.len(),
            text: text.to_owned(),
            files: row.files.len(),
        });
    }
    Ok(came)
}

/// Whether a turn is this message's: not of one that never went, nor of what Vendetta itself says to
/// have the agent go on.
fn begins(row: &Row) -> bool {
    went(row) && !goes_on(row)
}

fn went(row: &Row) -> bool {
    !matches!(row.state, Some(State::Cancelled | State::Refused))
}

fn goes_on(row: &Row) -> bool {
    says_go_on(&row.text)
}

fn says_go_on(text: &str) -> bool {
    let own = [Own::UsageLimit.origin(), Own::Moved.origin()];
    prompt_lines::read(text).is_some_and(|origin| own.contains(&origin))
}

/// Whether it says that the chat came to another computer. The answer is that it is there, and no
/// group's.
fn was_moved(row: &Row) -> bool {
    prompt_lines::read(&row.text).is_some_and(|origin| origin == Own::Moved.origin())
}

/// The id a harness has the message of `row` under: none of one it was not given by Vendetta.
fn given_as(row: &Row) -> Option<String> {
    let id = attempt_of(row.data.as_deref()).or_else(|| row.request.clone())?;
    (id.len() == 32).then_some(id)
}

/// Whether `row` came after what was said at `n` had its answer. A command such as `/model` is taken
/// in the middle of a turn, which goes on; any other message is another turn's wherever it stands.
fn is_after(log: &Log, row: &Row, n: i64) -> Result<bool, Error> {
    let data = row.data.as_deref().unwrap_or_default();
    let data: Value = serde_json::from_str(data).unwrap_or_default();
    let Some(at) = row.n.filter(|_| data["command"] == true) else {
        return Ok(true);
    };
    let mut end = None;
    let finals = finals(log, &row.chat, (n, at), &mut end)?;
    Ok(!finals.is_empty() || end.is_some())
}

/// The first message after `n`, the prompt of `turn`, that is another's: the turn's own row may have
/// its place there.
fn next(log: &Log, chat: &str, n: i64, turn: &str) -> Result<Option<Row>, Error> {
    let is_another = |row: &Row| {
        begins(row) && row.request.as_deref() != Some(turn) || went(row) && was_moved(row)
    };
    let mut after = n;
    loop {
        let rows = log.between(chat, &[Kind::Message], (after, i64::MAX), 20)?;
        let Some(last) = rows.last().and_then(|row| row.n) else {
            return Ok(None);
        };
        for row in rows {
            if is_another(&row) && is_after(log, &row, n)? {
                return Ok(Some(row));
            }
        }
        after = last;
    }
}

/// The final replies between two places, and what came after the last.
fn finals(
    log: &Log,
    chat: &str,
    (mut after, before): (i64, i64),
    end: &mut Option<TurnEnd>,
) -> Result<Vec<Row>, Error> {
    let mut finals: Vec<Row> = Vec::new();
    loop {
        let kinds = [Kind::Reply, Kind::Notice];
        let rows = log.between(chat, &kinds, (after, before), ROWS)?;
        let Some(last) = rows.last().and_then(|row| row.n) else {
            return Ok(finals);
        };
        after = last;
        for row in rows {
            let data = row.data.as_deref();
            let data: Value = data
                .and_then(|data| serde_json::from_str(data).ok())
                .unwrap_or_default();
            match (row.kind, data["what"].as_str()) {
                (Kind::Notice, Some("interrupted")) => *end = Some(TurnEnd::Interrupted),
                (Kind::Notice, Some("sent_back")) => {
                    finals.pop();
                }
                (Kind::Notice, Some("continued")) => *end = None,
                (Kind::Reply, _) if data["error"] == true => *end = Some(TurnEnd::Error),
                (Kind::Reply, _) if data["interim"] != true => {
                    *end = None;
                    finals.push(row);
                }
                _ => (),
            }
        }
    }
}

/// A reply's name: its harness's own, which a log read anew has too.
fn part(row: &Row) -> String {
    match &row.source {
        Some(source) => format!("{}/{}", source.id, source.part),
        None => row.key.to_string(),
    }
}

/// Marks the agents of a listing quiet whose turn is a group's. Where the log may not have the prompt
/// of the turn yet, the agent is not marked: a turn of the owner's must alert. Nothing is waited for:
/// a later listing has what the harness reads meanwhile. One quiet already is so for a team update or
/// a schedule, and stays that.
pub fn mark_quiet(agents: &mut [Value]) {
    let keys: Vec<String> = (agents.iter())
        .filter_map(|agent| Some(agent["conversation_key"].as_str()?.to_owned()))
        .collect();
    // One look for all of them, and none where nobody has a group's turn.
    let files = std::cell::LazyCell::new(|| {
        history::session_files_now(keys.iter().filter_map(|key| logged_identity(key)))
    });
    let now = |key: &Key| there(files.get(key).cloned());
    for agent in agents {
        let updated_ms = agent["updated_ms"].as_i64().unwrap_or_default();
        // One that left work in the background is over too.
        let runs = agent["state"] == "running" && agent["background"].is_null();
        if agent["flagged"] != true
            && agent["quiet"] != true
            && let Some(key) = agent["conversation_key"].as_str()
            && match runs {
                true => runs_quiet(key, updated_ms, &now),
                false => ended_quiet(key, updated_ms, Duration::ZERO, Duration::ZERO, &now),
            }
        {
            agent["quiet"] = true.into();
            agent["quiet_group"] = true.into();
        }
    }
}

/// As [`is_quiet`], of a turn that runs: its transcript grows ahead of the log, which is no matter
/// while the group's prompt has no answer. After that it may be the next turn that runs.
fn runs_quiet(conversation: &str, updated_ms: i64, now: Now) -> bool {
    let Some(prompt) = groups_prompt(conversation, Until::Ms(updated_ms)) else {
        return false;
    };
    // Asked first: what the log reads after that is only more.
    is_read_until(conversation, updated_ms, Duration::ZERO, now)
        && is_quiet(conversation, updated_ms)
        || is_unanswered(&prompt).unwrap_or(false)
}

fn is_unanswered(prompt: &Row) -> Result<bool, Error> {
    let Some(n) = prompt.n else {
        return Ok(true);
    };
    let log = log()?;
    let mut end = None;
    let finals = finals(&lock(&log), &prompt.chat, (n, i64::MAX), &mut end)?;
    Ok(finals.is_empty() && end.is_none())
}

/// Whether the turn of the agent in `conversation` that ran until `updated_ms`, or runs, is one of a
/// group that it is a member of: then nothing but that was said to it last. Not where that can't be
/// read.
pub fn is_quiet(conversation: &str, updated_ms: i64) -> bool {
    groups_prompt(conversation, Until::Ms(updated_ms)).is_some()
}

/// The prompt of the turn that [`is_quiet`].
fn groups_prompt(conversation: &str, until: Until) -> Option<Row> {
    let groups = members_of(conversation)?;
    let row = last_until(conversation, until).ok()??.row;
    is_its(&groups, conversation, of_group(&row)?).then_some(row)
}

/// The groups, where the agent in `conversation` is a member of one.
fn members_of(conversation: &str) -> Option<Arc<Groups>> {
    let groups = group_members::checked().ok()?;
    let is_member = |member: &Membership| member.conversation == conversation;
    groups.members.iter().any(is_member).then_some(groups)
}

/// Whether the agent in `conversation` is the member `of`, as far as that is known.
fn is_its(groups: &Groups, conversation: &str, of: Option<inbox::GroupTurn>) -> bool {
    of.is_none_or(|of| {
        let is = |member: &Membership| {
            member.conversation == conversation && member.group == of.group && member.no == of.no
        };
        groups.members.iter().any(is)
    })
}

/// What a conversation's transcript says past what the log has read of it, as its harness reads it.
/// Whose a turn is then waits for no log, however far behind that is.
#[derive(Debug)]
struct Unread(Vec<Said>);

/// What one of its records is to that: no words are kept.
#[derive(Debug)]
struct Said {
    source: String,
    at_ms: i64,
    prompt: Option<Prompt>,
}

#[derive(Debug)]
enum Prompt {
    /// It may be a turn of its own, or taken in the middle of one.
    Command,
    /// The prompt of this turn of a group.
    Turn(String),
    /// Anybody else's, or nobody can say.
    Other,
}

impl From<LogRecord> for Said {
    fn from(record: LogRecord) -> Self {
        let prompt = match &record.said {
            LogSaid::Prompt { command: true, .. } => Some(Prompt::Command),
            LogSaid::Prompt { text, .. } if says_go_on(text) => None,
            LogSaid::Prompt { text, .. } => {
                Some(turn_in(text).map_or(Prompt::Other, |turn| Prompt::Turn(turn.into())))
            }
            // It may be what the owner said.
            LogSaid::Notice {
                what: Noted::Unreadable | Noted::TooLong | Noted::UnknownForm,
                ..
            } => Some(Prompt::Other),
            _ => None,
        };
        Self {
            source: row_source(&record.source, record.part),
            at_ms: record.ts_ms,
            prompt,
        }
    }
}

/// The last [`Unread`] of a conversation: read once for each state of its transcript, whoever asks
/// and however often. Where nobody could be asked there is none, and the next one asks again.
#[derive(Default)]
struct Reading {
    under_way: bool,
    /// The transcript, and how it was when that began.
    file: Option<(PathBuf, super::Stamp)>,
    /// None where it can't be told.
    unread: Option<Arc<Unread>>,
}

vendetta_instance::instance_local! {
    static READINGS: (Mutex<HashMap<Key, Reading>>, Condvar) = Default::default();
}

/// The transcript a conversation uses now, as the history has it: by a look for that one
/// ([`file_now`]), or for all of a listing.
type Now<'a> = &'a dyn Fn(&Key) -> Option<PathBuf>;

fn file_now((harness, session): &Key) -> Option<PathBuf> {
    there(history::session_file_of(harness, session))
}

fn there(file: Option<String>) -> Option<PathBuf> {
    file.map(PathBuf::from).filter(|file| file.is_file())
}

/// Whether the log has all that the conversation's transcript says: of the one it uses now, as it may
/// have another than the log read last.
fn has_all(conversation: &str, now: Now) -> bool {
    let Some((harness, session)) = logged_identity(conversation).filter(|_| is_read(conversation))
    else {
        return false;
    };
    let key: Key = (harness.to_owned(), session.to_owned());
    let read = super::ENDS.lock().unwrap().get(&key).cloned();
    let whole = |path: &Path| std::fs::canonicalize(path).ok();
    let is_it =
        |now: PathBuf| read.is_some_and(|(read, _)| read == now || whole(&read) == whole(&now));
    vendetta_protocol::sandbox_identity(conversation).is_some() || now(&key).is_none_or(is_it)
}

impl Unread {
    /// None where nothing is unread, where it can't be told or is not known within `limit`, and for a
    /// sandbox, whose transcript is not here.
    fn of(conversation: &str, limit: Duration, now: Now) -> Option<Arc<Self>> {
        let (harness, session) = logged_identity(conversation)?;
        if vendetta_protocol::sandbox_identity(conversation).is_some() || has_all(conversation, now)
        {
            return None;
        }
        let key: Key = (harness.to_owned(), session.to_owned());
        let read_last = || super::ENDS.lock().unwrap().get(&key).cloned();
        let now = now(&key).or_else(|| {
            read_last()
                .map(|(path, _)| path)
                .filter(|path| path.is_file())
        });
        let wanted = now.as_deref().and_then(super::stamp);
        let started = Instant::now();
        let mut asked = false;
        let mut readings = READINGS.0.lock().unwrap();
        loop {
            let reading = readings.entry(key.clone()).or_default();
            if let Some((path, read)) = &reading.file
                && now.as_ref().is_none_or(|now| now == path)
                && let Some(wanted) = wanted.or_else(|| super::stamp(path))
                // Read since, it has what was there then.
                && (*read == wanted || read.1 > wanted.1)
            {
                return reading.unread.clone();
            }
            if !reading.under_way {
                if std::mem::replace(&mut asked, true) {
                    return None;
                }
                let (key, now) = (key.clone(), now.clone());
                // An alert's thread may call no harness itself, and no other call waits for this one.
                reading.under_way =
                    harness_link::aside("group-reads", move || Self::read(key, now));
            }
            let left = limit.saturating_sub(started.elapsed());
            if left.is_zero() || !reading.under_way {
                return None;
            }
            readings = READINGS.1.wait_timeout(readings, left).unwrap().0;
        }
    }

    /// Has the harness read it, and keeps that.
    fn read(key: Key, now: Option<PathBuf>) {
        let before = now.and_then(|now| super::stamp(&now).map(|stamp| (now, stamp)));
        let read = Self::parts(&key, before.as_ref().map(|(path, _)| &**path));
        let read = read.map(|parts| match parts {
            Some((path, to, records)) => {
                let file = before.or_else(|| super::stamp(&path).map(|stamp| (path, stamp)));
                // A line still being written may be the owner's.
                let is_whole = file.as_ref().is_some_and(|(_, (len, _))| to >= *len);
                (file, is_whole.then(|| Arc::new(Self(records))))
            }
            None => (before, None),
        });
        let mut readings = READINGS.0.lock().unwrap();
        let reading = readings.entry(key).or_default();
        reading.under_way = false;
        if let Ok((file, unread)) = read {
            (reading.file, reading.unread) = (file, unread);
        }
        drop(readings);
        READINGS.1.notify_all();
    }

    /// The transcript, how far it was read, and what it says from where the log is; none where that is
    /// too much or can't be read. An error where nobody could be asked.
    fn parts(key: &Key, now: Option<&Path>) -> anyhow::Result<Option<(PathBuf, u64, Vec<Said>)>> {
        let mut files = lock(&*log()?).session_files(&key.0, &key.1)?;
        let is_now = |(path, _): &(String, ReadTo)| now == Some(Path::new(path));
        // Of another the mark says whether this one begins with it: else it is read from its start.
        let at = files.iter().position(is_now);
        let to = match at {
            Some(at) => Some(files.swap_remove(at)),
            None => files.pop(),
        };
        let to = to.map(|(_, to)| to).unwrap_or_default();
        let mut read = LogRead {
            session: super::session(key, now),
            offset: to.offset.cast_unsigned(),
            mark: to.mark.cast_unsigned(),
        };
        let started = Instant::now();
        let harness = harness_link::link(&key.0)?;
        let mut said = Vec::new();
        for nth in 0..PARTS {
            let part = match harness.get().log_part(&read) {
                Ok(Some(part)) => part,
                Err(error) if vendetta_harness::rpc::unavailable(&error) => return Err(error),
                Ok(None) | Err(_) => return Ok(None),
            };
            // Written anew meanwhile.
            if nth > 0 && part.from != read.offset {
                return Ok(None);
            }
            said.extend(part.records.into_iter().map(Said::from));
            if !part.more {
                return Ok(Some((part.path, part.to, said)));
            }
            // Its thread's watch ends the worker over calls that take long together.
            if started.elapsed() >= QUIET_READS {
                break;
            }
            (read.offset, read.mark) = (part.to, part.mark);
        }
        Ok(None)
    }

    /// As [`is_quiet`], of what was said by `until`. None where that can't be told.
    fn is_quiet(&self, conversation: &str, until: Until) -> Option<bool> {
        let place = |reply: &Record| {
            let is = |said: &Said| reply.source.as_ref() == Some(&said.source);
            self.0.iter().position(is)
        };
        let is_by = |(at, said): &(usize, &Said)| match until {
            Until::Ms(until_ms) => said.at_ms <= until_ms,
            Until::Reply(reply) => {
                place(reply).map_or(said.at_ms <= reply.ts_ms, |place| *at < place)
            }
        };
        let mut last = None;
        let said = self.0.iter().enumerate().filter(is_by);
        for prompt in said.filter_map(|(_, said)| said.prompt.as_ref()) {
            match prompt {
                Prompt::Command => return None,
                prompt => last = Some(prompt),
            }
        }
        let groups = members_of(conversation)?;
        let of = match last {
            Some(Prompt::Turn(turn)) => {
                let log = log().ok()?;
                let row = lock(&log).sent(turn).ok()?;
                row.and_then(|row| kept_in(row.data.as_deref()))
                    .and_then(|kept: Kept| kept.group)
            }
            Some(_) => return Some(false),
            // Nobody said anything in it: the log has what was said last.
            None => match last_among(conversation, until, false).ok()? {
                Some(last) => match of_group(&last.row) {
                    Some(of) => of,
                    None => return Some(false),
                },
                None => return Some(false),
            },
        };
        Some(is_its(&groups, conversation, of))
    }
}

/// As [`is_quiet`], of a turn that has just ended, by its transcript to the end: what the owner typed
/// in its terminal, or an app sent into its sandbox, may not be in the log yet. Where that can't be
/// told it is not.
pub fn was_quiet(conversation: &str, updated_ms: i64) -> bool {
    let reads = vendetta_protocol::timer("GROUP_UNREAD", QUIET_READS);
    let limit = vendetta_protocol::timer("GROUP_QUIET_READS", QUIET_READS);
    ended_quiet(conversation, updated_ms, reads, limit, &file_now)
}

/// Whether each reply that a member of a group gave is quiet, whatever its agent does by now; none
/// of an agent that is no member. The log is waited for once.
pub fn are_replies_quiet(conversation: &str, replies: &[Option<Record>]) -> Vec<Option<bool>> {
    if members_of(conversation).is_none() {
        return vec![None; replies.len()];
    }
    let newest = replies.iter().flatten().map(|reply| reply.ts_ms).max();
    let is_read = std::cell::LazyCell::new(|| {
        let limit = vendetta_protocol::timer("GROUP_REPLY_READS", REPLY_READS);
        is_read_until(conversation, newest.unwrap_or_default(), limit, &file_now)
    });
    let unread = std::cell::LazyCell::new(|| Unread::of(conversation, REPLY_READS, &file_now));
    let its_quiet = |reply: &Record| {
        relay::quiet(conversation, chrono::Utc::now().timestamp_millis())
            && !relay::marked_after(conversation, reply.ts_ms)
            || answers_group(conversation, reply)
                && match unread.as_ref() {
                    Some(unread) => unread.is_quiet(conversation, Until::Reply(reply)),
                    None => None,
                }
                .unwrap_or_else(|| *is_read && answers_group(conversation, reply))
    };
    let replies = replies.iter();
    replies.map(|reply| reply.as_ref().map(its_quiet)).collect()
}

/// Whether what `reply` answers is a group's prompt.
fn answers_group(conversation: &str, reply: &Record) -> bool {
    groups_prompt(conversation, Until::Reply(reply)).is_some()
}

/// The place of `reply` in `chat`, where the log has it.
fn place(log: &Log, chat: &str, reply: &Record) -> Result<Option<i64>, Error> {
    let source = reply.source.as_deref().and_then(|of| of.rsplit_once('/'));
    let source = source.and_then(|(id, part)| {
        let (id, part) = (id.to_owned(), part.parse().ok()?);
        Some(Source { id, part })
    });
    let Some(source) = source else {
        return Ok(None);
    };
    Ok(log.find(chat, &source)?.and_then(|row| row.n))
}

/// Whether the turn that ended at `updated_ms` was a group's: by what the log lacks of it, which its
/// harness has `reads` to read, else by the log once that has read it, which it waits `limit` for.
fn ended_quiet(
    conversation: &str,
    updated_ms: i64,
    reads: Duration,
    limit: Duration,
    now: Now,
) -> bool {
    if !is_quiet(conversation, updated_ms) {
        return false;
    }
    let unread = Unread::of(conversation, reads, now);
    unread
        .and_then(|unread| unread.is_quiet(conversation, Until::Ms(updated_ms)))
        .unwrap_or_else(|| {
            is_read_until(conversation, updated_ms, limit, now)
                && is_quiet(conversation, updated_ms)
        })
}

/// What was said last.
pub struct Last {
    row: Row,
    /// The id its harness has that under, or what Vendetta said since to have it go on. None where
    /// that is not known.
    pub id: Option<String>,
}

/// Up to where the messages of a chat are looked at: a time, or a reply. That is by its place, where
/// it has one: a message that its harness held came before it by its time, and is answered after it.
#[derive(Clone, Copy)]
enum Until<'a> {
    Ms(i64),
    Reply(&'a Record),
}

/// The last message the agent in `conversation` was given by `until`. One without a place in the
/// transcript counts only while the log has not read all of that: its harness may hold it until the
/// turn that runs is over.
fn last_until(conversation: &str, until: Until) -> Result<Option<Last>, Error> {
    last_among(conversation, until, !is_read(conversation))
}

/// As [`last_until`]: with `unplaced`, among those without a place too.
fn last_among(conversation: &str, until: Until, unplaced: bool) -> Result<Option<Last>, Error> {
    let Some((harness, session)) = logged_identity(conversation) else {
        return Ok(None);
    };
    let log = log()?;
    let log = lock(&log);
    let Some(chat) = log.chat_of(harness, session)? else {
        return Ok(None);
    };
    let at = |row: &Row| {
        let kept = kept_in(row.data.as_deref());
        kept.and_then(|kept| kept.given_ms).unwrap_or(row.at_ms)
    };
    let mut rows = log.last_messages(&chat.id, LAST)?;
    let place = match until {
        Until::Ms(_) => None,
        Until::Reply(reply) => place(&log, &chat.id, reply)?,
    };
    if unplaced && place.is_none() {
        let mut given = log.open_messages(&chat.id)?;
        given.retain(|row| row.n.is_none() && row.state == Some(State::Given));
        for row in given {
            let before = rows.iter().position(|before| at(before) <= at(&row));
            rows.insert(before.unwrap_or(rows.len()), row);
        }
    }
    let until_ms = match until {
        Until::Ms(until_ms) => until_ms,
        Until::Reply(reply) => reply.ts_ms,
    };
    let is_by = |row: &Row| match place {
        Some(place) => row.n.is_some_and(|n| n < place),
        None => at(row) <= until_ms,
    };
    rows.retain(|row| !row.erased && went(row) && is_by(row));
    let is_command = |row: &Row| {
        let data = row.data.as_deref().unwrap_or_default();
        serde_json::from_str::<Value>(data).is_ok_and(|data| data["command"] == true)
    };
    let newest = rows.iter().find(|row| !is_command(row));
    let ours = newest.filter(|row| goes_on(row)).map(given_as);
    rows.retain(begins);
    let mut rows = rows.into_iter().peekable();
    while let Some(row) = rows.next() {
        let before = rows.peek().and_then(|before| before.n);
        if before.is_none_or(|n| is_after(&log, &row, n).unwrap_or(true)) {
            let id = ours.unwrap_or_else(|| given_as(&row));
            return Ok(Some(Last { row, id }));
        }
    }
    Ok(None)
}

/// Whether `turn`, and nothing else, was said last to the agent in `conversation`, which has begun it.
pub fn is_last(conversation: &str, turn: &str) -> Result<bool, Error> {
    Ok(last(conversation, turn)?.is_some())
}

/// Whether what was said last to the agent in `conversation` is a turn of the member `of`; not where
/// its harness saves no ids, which leaves unsaid whose it is.
pub fn is_at(conversation: &str, of: &inbox::GroupTurn) -> Result<bool, Error> {
    let last = last_until(conversation, Until::Ms(i64::MAX))?;
    Ok(last.is_some_and(|last| of_group(&last.row).flatten().as_ref() == Some(of)))
}

/// Whether a message that the agent in `conversation` was given is not in its transcript yet.
pub fn is_on_its_way(conversation: &str) -> Result<bool, Error> {
    let Some((harness, session)) = logged_identity(conversation) else {
        return Ok(false);
    };
    let log = log()?;
    let log = lock(&log);
    let Some(chat) = log.chat_of(harness, session)? else {
        return Ok(false);
    };
    let open = log.open_messages(&chat.id)?;
    let is = |row: &Row| row.n.is_none() && row.state == Some(State::Given);
    Ok(open.iter().any(is))
}

/// As [`is_last`], with the id its harness has what it runs on under.
pub fn last(conversation: &str, turn: &str) -> Result<Option<Last>, Error> {
    let last = last_until(conversation, Until::Ms(i64::MAX))?;
    let is_its = |row: &Row| row.n.is_some() && group_prompt::is_whole(turn, &row.text);
    Ok(last.filter(|last| is_its(&last.row)))
}

/// Whether `row` is the prompt of a group's turn and nothing more, and whose that is while its row
/// says so.
#[expect(
    clippy::option_option,
    reason = "a prompt known by its words alone is one too"
)]
fn of_group(row: &Row) -> Option<Option<inbox::GroupTurn>> {
    turn_in(&row.text)?;
    Some(kept_in(row.data.as_deref()).and_then(|kept: Kept| kept.group))
}

/// The turn that `text` is the prompt of, where it is nothing more.
fn turn_in(text: &str) -> Option<&str> {
    let turn = text.trim().lines().next().and_then(group_prompt::turn_of)?;
    group_prompt::is_whole(turn, text).then_some(turn)
}

/// Whether the log has what the conversation's transcript said when that came here, or when the log
/// was opened: else a turn that is not found may still be in it. The log is told to read it.
pub fn is_whole(conversation: &str) -> bool {
    logged_identity(conversation).is_none_or(|(harness, session)| {
        let whole = super::is_whole(&(harness.to_owned(), session.to_owned()));
        if !whole {
            super::said(harness, session);
        }
        whole
    })
}

/// Whether all that the conversation's transcript says now is in the log.
pub fn is_read(conversation: &str) -> bool {
    logged_identity(conversation).is_some_and(|(harness, session)| {
        let key: Key = (harness.to_owned(), session.to_owned());
        super::is_read(&key)
    })
}

/// As [`is_read`], once the log was asked to read it now, which takes up to `limit`.
pub fn is_read_within(conversation: &str, limit: Duration) -> bool {
    comes_within(conversation, limit, || is_read(conversation))
}

/// As [`is_read_within`], and all that was said by `at_ms` is among it: of a sandbox's transcript
/// the log has a copy, which comes behind.
fn is_read_until(conversation: &str, at_ms: i64, limit: Duration, now: Now) -> bool {
    let is_whole = || {
        vendetta_protocol::sandbox_identity(conversation).is_none()
            || super::sandboxes::has_until(conversation, at_ms)
    };
    comes_within(conversation, limit, || {
        is_whole() && has_all(conversation, now)
    })
}

fn comes_within(conversation: &str, limit: Duration, is_here: impl Fn() -> bool) -> bool {
    if is_here() {
        return true;
    }
    if let Some((harness, session)) = logged_identity(conversation) {
        super::said(harness, session);
    }
    let started = Instant::now();
    while !is_here() {
        if started.elapsed() >= limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}
