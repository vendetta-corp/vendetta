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
use std::{cell::OnceCell, collections::BTreeSet, sync::Arc, time::Duration};
use vendetta_agents::agents::message_log::{
    reading::{self, Position},
    shared::{self, NOT_SHARED},
};
use vendetta_protocol::{
    Event, peer_key, prompt_lines,
    rpc::chat_log::{
        ChatLog, ChatLogs, LogChanges, LogChat, LogChats, LogComputer, log_person, person_log,
    },
    sandbox_identity,
};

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
            let mut answer: LogChats = serde_json::from_value(answer)?;
            answer.chats = named(person, answer.chats);
            serde_json::to_value(answer)?
        }
        "chat_log_changes" => {
            let mut answer: LogChanges = serde_json::from_value(answer)?;
            answer.chats = named(person, answer.chats);
            serde_json::to_value(answer)?
        }
        _ => answer,
    }))
}

/// The chats with their conversations as this worker lists them; one that names none of a sandbox
/// is left out.
fn named(person: &str, chats: Vec<LogChat>) -> Vec<LogChat> {
    let named = |mut chat: LogChat| {
        let key = chat.conversation.take()?;
        sandbox_identity(&key)?;
        chat.conversation = Some(peer_key(person, &key)?);
        Some(chat)
    };
    chats.into_iter().filter_map(named).collect()
}

/// Everyone who shares something with this person, and everyone who can't be asked now: they may.
/// Each is asked at the same time, for a moment: one who is slow is as away.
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
        let answer = link.call(&peers, "chat_log", json!({}), limit);
        let answer = answer.and_then(|answer| Ok(serde_json::from_value::<ChatLogs>(answer)?));
        match answer {
            Ok(answer) => Some(LogComputer {
                at: answer.computers.into_iter().next()?.at,
                worker: away.worker,
                ..LogComputer::default()
            }),
            // One too old to answer, as far as is known with nothing to say.
            Err(_) if !link.gives() => None,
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
