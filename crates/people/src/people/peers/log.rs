//! The message log across a share: a shared chat is read from its sharer's log and kept nowhere
//! else. The sharer's worker decides at every call ([`serve`]): the share covers the chat, and the
//! chat is of the sandbox that is shared now, not of an earlier one of its name. The reader's
//! ([`read`]) passes a call on to whom its `worker` names.

use super::{
    link::{Link, State},
    route,
    shares::{self, Shares},
};
use crate::people::sandboxes::chats;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    cell::OnceCell,
    collections::BTreeSet,
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_agents::agents::message_log::{
    reading::{self, Position},
    shared::{self, NOT_SHARED},
};
use vendetta_protocol::{
    Event, peer_key, prompt_lines,
    rpc::chat_log::{
        ChatLog, ChatLogChanges, ChatLogChats, ChatLogs, LogChanges, LogChat, LogChats,
        LogComputer, LogPage, LogRow, OneLogRow, log_person, person_log,
    },
    sandbox_identity,
};
use vendetta_protocol_rt::deadline;

pub(super) const METHODS: [&str; 6] = [
    "chat_log",
    "chat_log_changes",
    "chat_log_chats",
    "chat_log_file",
    "chat_log_page",
    "chat_log_row",
];

/// How long a call to the sharer may take: longer than it waits for its log.
const CALL: Duration = Duration::from_secs(15);
/// How long each of them may take to say where their log stands.
const LIST: Duration = Duration::from_secs(3);
/// The chats one answer of theirs has at most, and the rows of a page.
const PAGE_CHATS: usize = 500;
const PAGE_ROWS: usize = 200;

/// The entries and bytes of text a full page of history has: a reader takes one with fewer for the
/// transcript's beginning.
const PAGE: usize = 60;
const PAGE_BYTES: usize = 480 * 1024;

/// What `person` may read, as the shares say when first asked.
struct Given<'a> {
    person: &'a str,
    shares: OnceCell<Arc<Shares>>,
}

impl<'a> Given<'a> {
    fn to(person: &'a str) -> Self {
        Self {
            person,
            shares: OnceCell::new(),
        }
    }

    fn shares(&self) -> &Shares {
        self.shares.get_or_init(shares::current)
    }
}

impl shared::Shares for Given<'_> {
    fn lets(&self, key: &str) -> bool {
        self.shares().covering(self.person, &[key]).is_some() && chats::is_of_todays(key)
    }

    /// The projects shared with them, and which sandbox each is now.
    fn given(&self) -> String {
        let shares = self.shares().shares.iter();
        let shares = shares.filter(|share| share.person == self.person);
        let projects = shares.map(|share| (&share.project, chats::todays(&share.project)));
        let projects: BTreeSet<_> = projects.collect();
        let hash = Sha256::digest(format!("{projects:?}"));
        hash[..8].iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

fn has_shares(person: &str) -> bool {
    let shares = shares::current();
    shares.shares.iter().any(|share| share.person == person)
}

/// Answers `person` from this worker's log, whichever worker they name.
pub(super) fn serve(person: &str, method: &str, mut params: Value) -> Result<Value> {
    if let Some(params) = params.as_object_mut() {
        params.remove("worker");
    }
    if method == "chat_log" && !has_shares(person) {
        return Ok(serde_json::to_value(ChatLogs::default())?);
    }
    reading::shared(method, params, &Given::to(person))
}

/// Whether `person` is to hear that this worker's log has something new: a chat shared with them
/// has, since `stood`.
pub(super) fn is_news(person: &str, stood: &mut Option<Position>) -> bool {
    if !has_shares(person) {
        *stood = None;
        return false;
    }
    // One that could not be read may have.
    reading::shared_changed(stood, &Given::to(person)).unwrap_or(true)
}

/// What apps are told when what `person` shares may have something new in their log.
pub(super) fn event(person: &str) -> Event {
    Event::ChatLog {
        worker: person_log(person),
    }
}

/// Answers a `chat_log*` call about others' logs; none for one about this worker's own. The caller
/// was checked to be the owner, or their app.
pub fn read(method: &str, params: &Value) -> Result<Option<Value>> {
    if method == "chat_log" {
        let ChatLog { people } = serde_json::from_value(params.clone())?;
        return match people {
            true => Ok(Some(serde_json::to_value(listed())?)),
            false => Ok(None),
        };
    }
    let Some(person) = log_person(reading::worker(params)) else {
        return Ok(None);
    };
    let peers = super::peers().context(NOT_SHARED)?;
    let link = route::link_of(&peers, person)?;
    let mut forwarded = params.clone();
    forwarded["worker"] = json!("");
    let answer = link.call(&peers, method, forwarded, CALL)?;
    Ok(Some(match method {
        "chat_log_chats" => {
            let asked: ChatLogChats = serde_json::from_value(params.clone())?;
            let mut answer: LogChats = serde_json::from_value(answer)?;
            answer.chats = named(person, answer.chats);
            serde_json::to_value(further(&asked, answer))?
        }
        "chat_log_changes" => {
            let asked: ChatLogChanges = serde_json::from_value(params.clone())?;
            let mut answer = forward(&asked, serde_json::from_value(answer)?);
            answer.chats = named(person, answer.chats);
            answer.rows.iter_mut().for_each(pictures);
            serde_json::to_value(answer)?
        }
        "chat_log_page" => {
            let mut answer: LogPage = serde_json::from_value(answer)?;
            answer.rows.truncate(PAGE_ROWS);
            answer.rows.iter_mut().for_each(pictures);
            serde_json::to_value(answer)?
        }
        "chat_log_row" => {
            let mut answer: OneLogRow = serde_json::from_value(answer)?;
            answer.row.iter_mut().for_each(pictures);
            serde_json::to_value(answer)?
        }
        _ => answer,
    }))
}

/// A page of chats, each further on than the last one asked after, and no more to come where none is.
fn further(asked: &ChatLogChats, mut answer: LogChats) -> LogChats {
    answer.chats.truncate(PAGE_CHATS);
    if let Some(after) = &asked.after {
        (answer.chats).retain(|chat| (chat.at_ms, &chat.id) < (after.0, &after.1));
    }
    // The next page is asked for after the last.
    (answer.chats).sort_by(|one, other| (other.at_ms, &other.id).cmp(&(one.at_ms, &one.id)));
    answer.more &= !answer.chats.is_empty();
    answer
}

/// Changes with more to come only where their place is further on than the one asked after.
fn forward(asked: &ChatLogChanges, mut answer: LogChanges) -> LogChanges {
    answer.chats.truncate(PAGE_CHATS);
    // Of logs they lost their place tells.
    answer.earlier = None;
    answer.more &= (answer.at.as_ref()).is_some_and(|at| match at.epoch == asked.after.epoch {
        true => at.rev > asked.after.rev,
        false => true,
    });
    answer
}

/// Only pictures cross.
fn pictures(row: &mut LogRow) {
    (row.files).retain(|file| file.media_type.starts_with("image/"));
}

/// The chats with their conversations as this worker lists them; one that names none of a sandbox
/// is left out.
fn named(person: &str, chats: Vec<LogChat>) -> Vec<LogChat> {
    let named = |mut chat: LogChat| {
        let key = chat.conversation.take()?;
        sandbox_identity(&key)?;
        chat.conversation = Some(peer_key(person, &key)?);
        chat.said.iter_mut().for_each(pictures);
        Some(chat)
    };
    chats.into_iter().filter_map(named).collect()
}

/// Everyone who shares something with this person, and everyone who can't be asked now: they may.
/// Each is asked at the same time, for a moment, with what it takes to reach them: one who is slow
/// is as away.
fn listed() -> ChatLogs {
    let Some(peers) = super::peers() else {
        return ChatLogs::default();
    };
    let ask = |link: &Link| {
        let away = LogComputer {
            worker: person_log(&link.name()),
            failed: true,
            as_of_ms: link.left_ms(),
            ..LogComputer::default()
        };
        if link.state() != State::Linked {
            return Some(away);
        }
        let limit = vendetta_protocol::scaled(LIST);
        let answer = deadline::by(Instant::now() + limit, || {
            link.call(&peers, "chat_log", json!({}), limit)
        });
        let answer = answer.and_then(|answer| Ok(serde_json::from_value::<ChatLogs>(answer)?));
        match answer {
            Ok(answer) => Some(LogComputer {
                at: answer.computers.into_iter().next()?.at,
                worker: away.worker,
                ..LogComputer::default()
            }),
            // Too old to have it for anyone.
            Err(error) if format!("{error:#}").starts_with("peer_unsupported") => None,
            Err(_) => Some(away),
        }
    };
    let links = peers.links.all();
    let computers = std::thread::scope(|scope| {
        let asked = links.iter();
        let asked = asked.map(|link| vendetta_instance::scoped(scope, || ask(link)));
        let asked: Vec<_> = asked.collect();
        let answers = asked.into_iter().filter_map(|asked| asked.join().ok());
        answers.flatten().collect()
    });
    ChatLogs { computers }
}

/// A page of a shared chat's history, as `ask` reads one: without its notices, and for each of those
/// with an entry from before, so that only the transcript's beginning is a short page.
pub(super) fn history(params: Value, ask: &mut dyn FnMut(Value) -> Result<Value>) -> Result<Value> {
    let limit = params["limit"].as_u64().unwrap_or(PAGE as u64);
    let limit = limit.clamp(1, PAGE as u64) as usize;
    let bytes = |entries: &[Value]| -> usize {
        let texts = entries.iter().filter_map(|entry| entry["text"].as_str());
        texts.map(str::len).sum()
    };
    let is_full = |entries: &[Value]| entries.len() >= limit || bytes(entries) >= PAGE_BYTES;
    let entries = |answer: &mut Value| match answer["messages"].take() {
        Value::Array(entries) => entries,
        _ => Vec::new(),
    };
    let id = |entry: &Value| (entry["ts_ms"].clone(), entry["key"].clone());
    let mut answer = ask(params.clone())?;
    if !answer["messages"].is_array() {
        return Ok(answer);
    }
    let mut read = entries(&mut answer);
    let mut goes_on = is_full(&read);
    let mut kept: Vec<Value> = Vec::new();
    loop {
        let oldest = read.first().map(id);
        let mut page = Value::Array(std::mem::take(&mut read));
        keep_notices(&mut page);
        if let Value::Array(mut page) = page {
            page.append(&mut kept);
            kept = page;
        }
        let Some(oldest) = oldest.filter(|_| goes_on && !is_full(&kept)) else {
            break;
        };
        let mut before = params.clone();
        before["before_ms"] = oldest.0.clone();
        read = match ask(before) {
            Ok(mut answer) => entries(&mut answer),
            // Its sandbox is older and reads no page before another.
            Err(error) if format!("{error:#}").contains("before_ms") => break,
            Err(error) => return Err(error),
        };
        goes_on = is_full(&read);
        // It ends with what the one after it began with.
        let had = read.iter().position(|entry| id(entry) == oldest);
        read.truncate(had.unwrap_or(read.len()));
    }
    kept.drain(..kept.len().saturating_sub(limit));
    answer["messages"] = kept.into();
    Ok(answer)
}

/// Takes the notices to a shared agent, and its team updates, out of `answer`: they stay with their
/// owner. Of a prompt it is the text, of a listed agent what it is called and says.
pub(super) fn keep_notices(answer: &mut Value) {
    match answer {
        Value::Array(items) => {
            // A prompt that was nothing else draws nothing.
            items.retain(|item| {
                let text = item["text"].as_str().filter(|_| item["owner"] == true);
                text.and_then(prompt_lines::without_notices).as_deref() != Some("")
            });
            items.iter_mut().for_each(keep_notices);
        }
        Value::Object(fields) => {
            let is_prompt = fields.get("owner") == Some(&true.into());
            for (name, value) in fields {
                match value {
                    Value::String(text)
                        if is_prompt && name == "text"
                            || ["title", "detail"].contains(&name.as_str()) =>
                    {
                        if let Some(rest) = prompt_lines::without_notices(text) {
                            *text = rest;
                        }
                    }
                    value => keep_notices(value),
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::rpc::chat_log::{LogFile, LogPlace};

    fn chat(at_ms: i64, id: &str) -> LogChat {
        let id = id.to_owned();
        LogChat {
            id,
            at_ms,
            ..LogChat::default()
        }
    }

    #[test]
    fn each_page_of_chats_goes_further_and_has_no_more_than_a_page() {
        let asked = |after: Option<(i64, &str)>| ChatLogChats {
            after: after.map(|(at, id)| (at, id.to_owned())),
            ..ChatLogChats::default()
        };
        let page = |chats| LogChats { chats, more: true };
        let ids = |page: &LogChats| -> Vec<String> {
            page.chats.iter().map(|chat| chat.id.clone()).collect()
        };
        let next = further(
            &asked(Some((5, "b"))),
            page(vec![chat(5, "a"), chat(4, "c")]),
        );
        assert_eq!(
            (ids(&next), next.more),
            (vec!["a".into(), "c".into()], true)
        );
        // The same ones again, or later ones, are no next page.
        let same = further(
            &asked(Some((5, "b"))),
            page(vec![chat(5, "b"), chat(9, "a")]),
        );
        assert_eq!((ids(&same), same.more), (vec![], false));
        let many = (0..2_000).map(|at| chat(at, "c")).collect();
        assert_eq!(further(&asked(None), page(many)).chats.len(), PAGE_CHATS);
    }

    #[test]
    fn changes_have_more_only_where_they_moved_on() {
        let place = |epoch: &str, rev| LogPlace {
            epoch: epoch.into(),
            rev,
            ..LogPlace::default()
        };
        let asked = ChatLogChanges {
            after: place("e", 5),
            ..ChatLogChanges::default()
        };
        let cases = [
            (Some(place("e", 6)), true),
            (Some(place("e", 5)), false),
            (Some(place("e", 4)), false),
            (Some(place("f", 1)), true),
            (None, false),
        ];
        for (at, more) in cases {
            let answer = LogChanges {
                at,
                more: true,
                ..LogChanges::default()
            };
            assert_eq!(forward(&asked, answer).more, more);
        }
    }

    #[test]
    fn only_pictures_come_with_a_row() {
        let file = |media_type: &str| LogFile {
            media_type: media_type.into(),
            ..LogFile::default()
        };
        let mut row = LogRow {
            files: vec![file("image/png"), file("text/html")],
            ..LogRow::default()
        };
        pictures(&mut row);
        assert_eq!(row.files, [file("image/png")]);
    }
}
