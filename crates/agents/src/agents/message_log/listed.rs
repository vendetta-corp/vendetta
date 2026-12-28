//! What the worker's list of its running agents says of their conversations, which the history has
//! only a minute later; and which chat of the log each conversation is, for that list.

use super::Key;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, MutexGuard},
};

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Named {
    pub project: String,
    pub title: String,
}

#[derive(Default)]
struct Listed {
    agents: HashMap<Key, Named>,
    /// Those of them in no turn, and when each last did something; none before the first listing.
    rest: Option<HashMap<Key, i64>>,
    /// Those new or named otherwise since the keeper looked.
    changed: HashSet<Key>,
    /// The log's chats, by conversation.
    chats: HashMap<Key, String>,
}

vendetta_instance::instance_local! {
    static LISTED: Mutex<Option<Listed>> = const { Mutex::new(None) };
}

fn with<T>(does: impl FnOnce(&mut Listed) -> T) -> T {
    let mut listed: MutexGuard<Option<Listed>> =
        LISTED.lock().unwrap_or_else(|poison| poison.into_inner());
    does(listed.get_or_insert_default())
}

fn key(entry: &Value) -> Option<Key> {
    let text = |name: &str| entry[name].as_str().filter(|text| !text.is_empty());
    // A sandbox's conversations are kept by another key.
    let own = entry["sandbox"].is_null() && entry["worker"].is_null();
    own.then_some((text("provider")?.into(), text("session_id")?.into()))
}

/// The worker's own agents, as `list_agents` has them now. What one said last is read as its turn
/// ends.
pub fn listed(agents: &[Value]) {
    let rest: HashMap<Key, i64> = agents
        .iter()
        .filter(|agent| agent["state"] != "running")
        .filter_map(|agent| Some((key(agent)?, agent["updated_ms"].as_i64()?)))
        .collect();
    // By when it last did something: a short turn may be over before any listing.
    if let Some(before) = with(|listed| listed.rest.replace(rest.clone())) {
        let ended = rest.iter().filter(|(key, at)| before.get(*key) != Some(at));
        ended.for_each(|((harness, session), _)| super::said(harness, session));
    }
    let agents: HashMap<Key, Named> = agents
        .iter()
        .filter_map(|agent| {
            let text = |name: &str| agent[name].as_str().unwrap_or_default().to_owned();
            let named = Named {
                project: text("project"),
                title: text("title"),
            };
            Some((key(agent)?, named))
        })
        .collect();
    let any = with(|listed| {
        let changed = agents
            .iter()
            .filter(|(key, named)| listed.agents.get(*key) != Some(*named));
        let changed: Vec<Key> = changed.map(|(key, _)| key.clone()).collect();
        listed.agents = agents;
        listed.changed.extend(changed);
        !listed.changed.is_empty()
    });
    if any {
        super::wake();
    }
}

pub(super) fn named(key: &Key) -> Option<Named> {
    with(|listed| listed.agents.get(key).cloned())
}

pub(super) fn take_changed() -> HashSet<Key> {
    with(|listed| std::mem::take(&mut listed.changed))
}

/// The log was opened, with these chats.
pub(super) fn opened(chats: impl Iterator<Item = (Key, String)>) {
    with(|listed| listed.chats = chats.collect());
    super::publish(&vendetta_protocol::Event::Agents);
}

/// The log has `chat` of this conversation now, or none.
pub(super) fn kept(key: &Key, chat: Option<&str>) {
    let shown = with(|listed| {
        let before = match chat {
            Some(chat) => listed.chats.insert(key.clone(), chat.to_owned()),
            None => listed.chats.remove(key),
        };
        before.as_deref() != chat && listed.agents.contains_key(key)
    });
    if shown {
        super::publish(&vendetta_protocol::Event::Agents);
    }
}

/// Sets `log_chat`, the log's name of its chat, on this worker's entries of a listing.
pub fn mark(entries: &mut [Value]) {
    with(|listed| {
        for entry in entries {
            if let Some(chat) = key(entry).and_then(|key| listed.chats.get(&key)) {
                entry["log_chat"] = chat.as_str().into();
            }
        }
    });
}
