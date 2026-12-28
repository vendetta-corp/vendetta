//! What became of the chats the message log has nothing of: whether a worker still has their
//! conversations, so the log may get them, or none does (`app/histories.rs`).

use super::{CALL_TIMEOUT, Shared, connections::client};
use crate::app_wire::TopicLacks;
use anyhow::Result;
use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::rpc::agents::{HistoryList, ListHistory};
use vendetta_protocol::{on_its_worker, sandbox_identity, worker_identity};

/// How often it is asked again: a computer may be back, or have a conversation no more.
const AGAIN: Duration = Duration::from_secs(10 * 60);
/// Conversations one question names at most.
const ASKED: usize = 256;

#[derive(Default)]
pub(super) struct Unsaved {
    looked: Option<Instant>,
    looking: Option<thread::JoinHandle<()>>,
}

impl Unsaved {
    /// Asks, on a thread of its own, as a computer may take its time: now where a chat says that it
    /// loads. Those of a computer whose log could not be read (`failing`) say so instead, until it is.
    pub(super) fn look(
        &mut self,
        shared: &Arc<Shared>,
        failing: impl Fn(&str) -> bool,
    ) -> Result<()> {
        let runs = self.looking.as_ref().is_some_and(|it| !it.is_finished());
        let again = vendetta_protocol::timer("UNSAVED_AGAIN", AGAIN);
        let due = self.looked.is_none_or(|at| at.elapsed() >= again);
        let mut state = shared.hub.lock();
        if !due && !state.history_open() {
            return Ok(());
        }
        let (mut chats, own) = (state.unlogged(), state.log_worker());
        chats.retain(|chat| {
            let fails = failing(worker_of(&chat.key).unwrap_or(&own));
            if fails && chat.says == TopicLacks::Loading {
                state.history_says(&chat.topic, Some(TopicLacks::Unreadable));
            }
            !fails
        });
        drop(state);
        shared.hub.changed.notify_all();
        if runs || !due && !chats.iter().any(|chat| chat.says.is_open()) {
            return Ok(());
        }
        self.looked = Some(Instant::now());
        let shared = shared.clone();
        let asks = move || ask(&shared, chats);
        self.looking = Some(
            thread::Builder::new()
                .name("app-unsaved".into())
                .spawn(asks)?,
        );
        Ok(())
    }
}

/// A chat the log has nothing of.
pub(crate) struct Unlogged {
    pub topic: String,
    pub key: String,
    pub says: TopicLacks,
}

fn worker_of(key: &str) -> Option<&str> {
    worker_identity(key).map(|(worker, _)| worker)
}

fn ask(shared: &Shared, chats: Vec<Unlogged>) {
    // By computer, its sandboxes' by themselves: one that is stopped says nothing of the others.
    let mut places: BTreeMap<_, Vec<Unlogged>> = BTreeMap::new();
    for chat in chats {
        let worker = worker_of(&chat.key).map(str::to_owned);
        let boxed = sandbox_identity(on_its_worker(&chat.key)).is_some();
        places.entry((worker, boxed)).or_default().push(chat);
    }
    let places = places.iter().flat_map(|((worker, boxed), chats)| {
        let on_worker = worker.is_some() && !boxed;
        chats.chunks(ASKED).map(move |asked| (on_worker, asked))
    });
    for (on_worker, asked) in places {
        if shared.stop.load(Ordering::Acquire) {
            return;
        }
        // Its computer is not known, or no more one of the owner's.
        let (gone, asked): (Vec<_>, Vec<_>) = {
            let state = shared.hub.lock();
            asked
                .iter()
                .partition(|chat| state.names_no_worker(&chat.key))
        };
        let there = listed(shared, &asked);
        let mut state = shared.hub.lock();
        for chat in gone {
            state.history_says(&chat.topic, Some(TopicLacks::Missing));
        }
        for chat in asked {
            let says = match &there {
                Ok((there, _)) if there.contains(&chat.key) => TopicLacks::Unsaved,
                Ok((_, true)) => TopicLacks::Missing,
                // Not all could be asked: what is known of it stays.
                _ if matches!(chat.says, TopicLacks::Missing | TopicLacks::Unsaved) => continue,
                _ if on_worker => TopicLacks::Away,
                _ => TopicLacks::Unsaved,
            };
            state.history_says(&chat.topic, Some(says));
        }
        drop(state);
        shared.hub.changed.notify_all();
    }
}

/// Those of the conversations of `chats` that may still be read, and whether no other may.
fn listed(shared: &Shared, chats: &[&Unlogged]) -> Result<(HashSet<String>, bool)> {
    if chats.is_empty() {
        return Ok((HashSet::new(), true));
    }
    let asked = ListHistory {
        conversation_keys: chats.iter().map(|chat| chat.key.clone()).collect(),
        ..ListHistory::default()
    };
    let list: HistoryList = client(shared)?.request_timeout(&asked, CALL_TIMEOUT)?;
    let there = list.entries.into_iter();
    let there = there.map(|listing| listing.conversation_key);
    Ok((there.collect(), !list.incomplete))
}
