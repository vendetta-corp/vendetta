//! What a chat from before this process started says of its messages, which are in the message log
//! alone: nothing once the log has it, and which chats an app opened that name no computer.
//!
//! | The log | The chat says |
//! |---|---|
//! | is not listed yet | `loading` |
//! | lacks it, and its conversation may still be read | `unsaved` |
//! | lacks it, and its computer is away | `away` |
//! | lacks it, and no worker has its conversation | `missing` |
use super::*;
use crate::app_server::Unlogged;
use vendetta_protocol::services::AppHistory;

/// Opened chats the router has not taken yet, the latest.
const MAX_OPENED: usize = 32;

#[derive(Default)]
pub(crate) struct Histories {
    /// Only of the chats there were as this process started.
    says: HashMap<String, wire::TopicHistory>,
    /// The chats without a computer's name an app opened, for the router.
    opened: Vec<String>,
}

impl Histories {
    pub(super) fn restarted(topics: &BTreeMap<String, TopicMeta>) -> Self {
        let there = topics.values().filter(|topic| !topic.deleted);
        let says = there
            .filter(|topic| topic.start.is_none())
            .map(|topic| (topic.id.clone(), wire::TopicHistory::Loading));
        Self {
            says: says.collect(),
            opened: Vec::new(),
        }
    }
}

impl State {
    /// What a chat says of its history.
    pub(super) fn topic_history(&self, topic: &TopicMeta) -> Option<wire::TopicHistory> {
        if self.unconnected(topic) {
            return Some(wire::TopicHistory::Unconnected);
        }
        let says = self.lacks(&topic.id)?;
        let shows = (self.messages.get(&Some(topic.id.clone()))).is_some_and(|all| !all.is_empty());
        // Gone, it is nothing its running agent said.
        let said = says != wire::TopicHistory::Missing
            || !shows && self.topic_state(topic) == TopicState::Exited;
        said.then_some(says)
    }

    /// Why the log has nothing of a chat; none for one it has.
    fn lacks(&self, topic: &str) -> Option<wire::TopicHistory> {
        let says = self.histories.says.get(topic).copied();
        says.filter(|_| self.topic_log(topic).is_none())
    }

    /// The same, as the worker's check hears of it.
    pub(super) fn history_stands(&self, topic: &str) -> AppHistory {
        match self.lacks(topic) {
            None | Some(wire::TopicHistory::Missing) => AppHistory::Shown,
            Some(wire::TopicHistory::Loading) => AppHistory::Waits,
            Some(_) => AppHistory::Lacks,
        }
    }

    /// Whether a chat says that it loads, though all is known of which conversations there are.
    pub(crate) fn history_loads(&self) -> bool {
        let mut says = self.histories.says.iter();
        self.connections.reported
            && says.any(|(topic, says)| {
                *says == wire::TopicHistory::Loading
                    && self.topic_log(topic).is_none()
                    && !self.hidden(topic)
            })
    }

    /// The chats the log has nothing of, but the hidden. One that never had a conversation says nothing any more.
    pub(crate) fn unlogged(&mut self) -> Vec<Unlogged> {
        if !self.connections.reported {
            return Vec::new();
        }
        let all = self.histories.says.keys();
        let all: Vec<String> = all.filter(|topic| !self.hidden(topic)).cloned().collect();
        let mut unlogged = Vec::new();
        for topic in all {
            match (self.lacks(&topic), self.conversation_keys.get(&topic)) {
                (None, _) => {}
                (Some(says), Some(key)) => {
                    let key = key.clone();
                    unlogged.push(Unlogged { topic, key, says });
                }
                (Some(_), None) => self.history_says(&topic, None),
            }
        }
        unlogged
    }

    /// On the coordinator's own app: whether no worker of its fleet is the one of conversation `key`.
    pub(crate) fn names_no_worker(&self, key: &str) -> bool {
        let named = vendetta_protocol::worker_identity(key).is_some();
        !self.worker_ids.is_empty() && !named || !self.own_alone && self.key_hidden(key)
    }

    pub(crate) fn history_says(&mut self, topic: &str, says: Option<wire::TopicHistory>) {
        let before = match says {
            Some(says) => self.histories.says.insert(topic.to_owned(), says),
            None => self.histories.says.remove(topic),
        };
        if before != says
            && let Some(meta) = self.topic(topic).cloned()
        {
            self.emit_topic(&meta);
        }
    }

    /// An app shows `topic`. Whether the router has something to say in it.
    pub(crate) fn open_history(&mut self, topic: &str) -> bool {
        let key = self.conversation_keys.get(topic);
        let unnamed = key.is_some_and(|key| self.names_no_worker(key));
        let opened = &mut self.histories.opened;
        if !unnamed || opened.iter().any(|open| open == topic) {
            return false;
        }
        opened.push(topic.to_owned());
        if opened.len() > MAX_OPENED {
            opened.remove(0);
        }
        true
    }

    pub(crate) fn opened_unnamed(&mut self) -> Vec<Destination> {
        let opened = std::mem::take(&mut self.histories.opened);
        opened
            .iter()
            .filter_map(|topic| self.destination(Some(topic)))
            .collect()
    }

    /// Lets go of a deleted chat's messages.
    pub(crate) fn drop_messages(&mut self, topic: &str) {
        let gone = self.messages.remove(&Some(topic.to_owned()));
        for message in gone.into_iter().flatten() {
            self.went_again.retain(|_, last| *last != message.id);
        }
        self.histories.says.remove(topic);
    }

    /// Whether the chat has something unread, or words of the owner that wait here: queued for
    /// after the turn, or not taken by the router yet.
    pub(crate) fn owner_not_done(&self, chat: &Destination) -> bool {
        let topic = chat.thread.as_deref().and_then(|topic| self.topic(topic));
        topic.is_some_and(|topic| {
            let mut incoming = self.incoming.iter();
            topic.unread.iter().any(|id| *id > topic.read)
                || (self.queues.get(&topic.id)).is_some_and(|queue| !queue.is_empty())
                || self.flights.contains_key(&topic.id)
                || incoming
                    .any(|update| self.topic_key_of(update).flatten().as_ref() == Some(&topic.id))
        })
    }
}
