//! The message log across a share: a shared chat is read from its sharer's log and kept nowhere
//! else. The sharer's worker decides at every call ([`serve`]): the share covers the chat, and the
//! chat is of the sandbox that is shared now, not of an earlier one of its name. The reader's
//! ([`read`]) passes a call on to whom its `worker` names.

use super::{
    link::{Link, State},
    route, shares,
};
use crate::people::sandboxes::chats;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{cell::OnceCell, sync::Arc, time::Duration};
use vendetta_agents::agents::message_log::{
    reading::{self, Position},
    shared::NOT_SHARED,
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

/// Whether `person` may read a conversation, by its key, as the shares say when first asked.
fn may(person: &str) -> impl Fn(&str) -> bool {
    let shares = OnceCell::new();
    move |key| {
        let shares = shares.get_or_init(shares::current);
        shares.covering(person, &[key]).is_some() && chats::is_of_todays(key)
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
    // Taken first: with a share that ends meanwhile, the next answer has another.
    let given = given(person);
    let mut answer = reading::shared(method, params, &may(person))?;
    match method {
        "chat_log" => answer["computers"][0]["earlier"] = given.into(),
        "chat_log_changes" if answer["earlier"].is_number() => answer["earlier"] = given.into(),
        _ => {}
    }
    Ok(answer)
}

/// A number for what is shared with `person`, another once that is: who reads this log lists its
/// chats again, as after one that was lost.
fn given(person: &str) -> u32 {
    let shares = shares::current();
    let projects = shares.shares.iter().filter(|share| share.person == person);
    let mut projects: Vec<_> = projects
        .map(|share| (&share.project, chats::todays(&share.project)))
        .collect();
    projects.sort_unstable();
    let hash = Sha256::digest(format!("{projects:?}"));
    u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]])
}

/// Whether `person` is to hear that this worker's log has something new: a chat shared with them
/// has, since `stood`.
pub(super) fn is_news(person: &str, stood: &mut Option<Position>) -> bool {
    if !has_shares(person) {
        *stood = None;
        return false;
    }
    // One that could not be read may have.
    reading::shared_changed(stood, &may(person)).unwrap_or(true)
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

/// Everyone who shares something with this person; one who is away, too.
fn listed() -> ChatLogs {
    let Some(peers) = super::peers() else {
        return ChatLogs::default();
    };
    let ask = |link: Arc<Link>| {
        if !link.gives() {
            return None;
        }
        let away = LogComputer {
            worker: person_log(&link.name()),
            failed: true,
            as_of_ms: link.left_ms(),
            ..LogComputer::default()
        };
        if link.state() != State::Linked {
            return Some(away);
        }
        let answer = link.call(&peers, "chat_log", json!({}), CALL);
        let answer = answer.and_then(|answer| Ok(serde_json::from_value::<ChatLogs>(answer)?));
        match answer {
            Ok(answer) => {
                let log = answer.computers.into_iter().next()?;
                Some(LogComputer {
                    at: log.at,
                    earlier: log.earlier,
                    worker: away.worker,
                    ..LogComputer::default()
                })
            }
            Err(_) => Some(away),
        }
    };
    ChatLogs {
        computers: peers.links.all().into_iter().filter_map(ask).collect(),
    }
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
