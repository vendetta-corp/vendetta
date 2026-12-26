//! Which chats' earlier messages are read from their transcripts: messages live in memory, so
//! after a restart every chat says its history is not read yet, until the router read it.
use super::*;

/// How recently a chat was active for its history to be read before an app opens it.
const RECENT_MS: i64 = 24 * 60 * 60 * 1000;
/// Chats opened and still waiting, the latest.
const MAX_OPENED: usize = 32;

#[derive(Default)]
pub(crate) struct Histories {
    /// Chats without their history: not read yet or being read (`retrying`), or unreadable.
    unread: HashMap<String, wire::TopicHistory>,
    /// Chats whose history was read since this process started.
    pub(super) read: HashSet<String>,
    /// The chats whose Retry the router has not taken yet.
    retries: Vec<String>,
    /// The chats without their history that an app opened, the latest last.
    opened: Vec<String>,
}

impl Histories {
    /// As a process starts: no chat of the last one's has its history.
    pub(super) fn restarted(topics: &BTreeMap<String, TopicMeta>) -> Self {
        let unread = topics
            .values()
            .filter(|topic| !topic.deleted && topic.start.is_none())
            .map(|topic| (topic.id.clone(), wire::TopicHistory::Retrying))
            .collect();
        Self {
            unread,
            ..Self::default()
        }
    }

    pub(super) fn state(&self, topic: &str) -> Option<wire::TopicHistory> {
        self.unread.get(topic).copied()
    }
}

impl State {
    /// The owner's Retry on a chat whose history could not be read: it reads
    /// `retrying` until the router reads it again. Whether the chat changed.
    pub(crate) fn retry_history(&mut self, topic: &str) -> bool {
        if self.histories.state(topic) != Some(wire::TopicHistory::Failed) {
            return false;
        }
        self.histories.retries.push(topic.to_owned());
        self.open_history(topic);
        self.show_history_state(topic, Some(wire::TopicHistory::Retrying))
    }

    /// The router's word on a chat's history read: failed, or read. Whether it changed.
    pub(crate) fn set_history_failed(&mut self, topic: &str, failed: bool) -> bool {
        if !failed {
            self.histories.read.insert(topic.to_owned());
        }
        self.show_history_state(topic, failed.then_some(wire::TopicHistory::Failed))
    }

    /// The router reads a chat's history: one with nothing to show says so.
    pub(crate) fn set_history_reading(&mut self, topic: &str) -> bool {
        let shows = self
            .messages
            .get(&Some(topic.to_owned()))
            .is_some_and(|messages| !messages.is_empty());
        !shows
            && self.histories.state(topic).is_none()
            && self.show_history_state(topic, Some(wire::TopicHistory::Retrying))
    }

    /// Only the chats `waiting` have a history still to be read.
    pub(crate) fn set_histories_waiting(&mut self, waiting: &HashSet<&str>) {
        let settled: Vec<String> = self
            .histories
            .unread
            .keys()
            .filter(|topic| !waiting.contains(topic.as_str()))
            .cloned()
            .collect();
        for topic in settled {
            self.show_history_state(&topic, None);
        }
    }

    fn show_history_state(&mut self, topic: &str, state: Option<wire::TopicHistory>) -> bool {
        if self.histories.state(topic) == state {
            return false;
        }
        match state {
            Some(state) => self.histories.unread.insert(topic.to_owned(), state),
            None => self.histories.unread.remove(topic),
        };
        let Some(meta) = self.persisted.topics.get(topic).cloned() else {
            return false;
        };
        self.emit_topic(&meta);
        true
    }

    /// An app shows `topic`: its history is read before any other's. Whether it waits for it.
    pub(crate) fn open_history(&mut self, topic: &str) -> bool {
        if self.histories.state(topic).is_none() {
            return false;
        }
        let opened = &mut self.histories.opened;
        if opened.last().is_some_and(|last| last == topic) {
            return true;
        }
        opened.retain(|open| open != topic);
        opened.push(topic.to_owned());
        if opened.len() > MAX_OPENED {
            opened.remove(0);
        }
        true
    }

    /// The chats an app opened that still wait for their history, the latest first.
    pub(crate) fn opened_histories(&mut self) -> Vec<Destination> {
        let Histories { opened, unread, .. } = &mut self.histories;
        opened.retain(|topic| unread.contains_key(topic));
        let opened = self.histories.opened.iter().rev();
        opened
            .filter_map(|topic| self.destination(Some(topic)))
            .collect()
    }

    /// The chats to read before an app opens them, the last active first: the unread ones,
    /// and those active within `RECENT_MS`.
    pub(crate) fn recent_histories(&self, now_ms: i64) -> Vec<Destination> {
        let active = |topic: &TopicMeta| topic.last_active_ms.unwrap_or(topic.created_ms);
        let mut recent: Vec<&TopicMeta> = self
            .histories
            .unread
            .keys()
            .filter_map(|topic| self.persisted.topics.get(topic))
            .filter(|topic| {
                topic.unread.iter().any(|id| *id > topic.read) || active(topic) > now_ms - RECENT_MS
            })
            .collect();
        recent.sort_by_key(|topic| std::cmp::Reverse(active(topic)));
        recent
            .into_iter()
            .filter_map(|topic| self.destination(Some(&topic.id)))
            .collect()
    }

    /// The chats whose Retry the router takes now.
    pub(crate) fn take_history_retries(&mut self) -> Vec<Destination> {
        std::mem::take(&mut self.histories.retries)
            .into_iter()
            .filter_map(|topic| self.destination(Some(&topic)))
            .collect()
    }

    /// `events` for a device that listed `known` in its hello: without the transcript history
    /// it holds, which a chat read after a restart would send it again.
    pub(crate) fn without_known(
        &self,
        events: Vec<Arc<String>>,
        known: &HashSet<String>,
    ) -> Vec<Arc<String>> {
        if known.is_empty() {
            return events;
        }
        events
            .into_iter()
            .filter_map(|event| self.lacked(event, known))
            .collect()
    }

    fn lacked(&self, event: Arc<String>, known: &HashSet<String>) -> Option<Arc<String>> {
        // A quote within a message's text is escaped, so this is the frame's own type.
        if !event.contains("\"type\":\"messages\"") {
            return Some(event);
        }
        let Ok(mut frame) = serde_json::from_str::<Value>(&event) else {
            return Some(event);
        };
        let Some(messages) = frame["messages"].as_array_mut() else {
            return Some(event);
        };
        let conversation = messages
            .first()
            .map(|message| self.known_conversation(message["topic"].as_str()))
            .unwrap_or_default();
        let sent = messages.len();
        messages.retain(|message| {
            let keys = message["same"].as_array().map_or(&[][..], Vec::as_slice);
            let holds = |key: &Value| {
                let key = key.as_str().unwrap_or_default();
                known.contains(&wire::known_key(&conversation, key))
            };
            message["history"] != true || keys.is_empty() || !keys.iter().all(holds)
        });
        match messages.len() {
            0 => None,
            left if left == sent => Some(event),
            _ => Some(Arc::new(frame.to_string())),
        }
    }
}
