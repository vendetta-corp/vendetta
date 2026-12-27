//! Whether each chat still has its agent, by what the router binds and lists: one that has none
//! says so instead of reading as empty, and once a day the agents and the chats are compared.
use super::*;
use std::time::{Duration, Instant};
use vendetta_protocol::services::AppChat;

/// How long a chat's agent is missing before the chat says so.
const GRACE: Duration = Duration::from_secs(10);
/// How often the agents and the chats are compared, first [`FIRST_CHECK`] after a start.
const CHECK: Duration = Duration::from_secs(24 * 60 * 60);
const FIRST_CHECK: Duration = Duration::from_secs(10 * 60);
/// What a comparison finds counts once it is still so this much later.
const CHECK_AGAIN: Duration = Duration::from_secs(60);
/// Differences one line of the log names.
const NAMED: usize = 20;

#[derive(Default)]
pub(crate) struct Connections {
    /// The router said which chats it has bound, since this process started.
    pub(super) reported: bool,
    /// Chats without an agent, since when.
    since: HashMap<String, Instant>,
    /// Those for longer than [`GRACE`].
    lost: HashSet<String>,
    /// When the agents and the chats are compared next, and what the last look found.
    next_check: Option<Instant>,
    found: Vec<String>,
}

impl State {
    /// Whether a chat has no agent and no conversation: Create opened it and its agent is
    /// gone, or the router lost it.
    pub(super) fn unconnected(&self, topic: &TopicMeta) -> bool {
        topic.start.is_none()
            && !self.conversation_keys.contains_key(&topic.id)
            && (self.connections.lost.contains(&topic.id)
                || topic.launch.as_ref().is_some_and(|launch| launch.exited))
    }

    /// What a chat says of its history.
    pub(super) fn topic_history(&self, topic: &TopicMeta) -> Option<wire::TopicHistory> {
        if self.unconnected(topic) {
            return Some(wire::TopicHistory::Unconnected);
        }
        let messages = self.messages.get(&Some(topic.id.clone()));
        self.histories.state(&topic.id).or_else(|| {
            (messages.is_none_or(VecDeque::is_empty) && self.lost_history(topic))
                .then_some(wire::TopicHistory::Missing)
        })
    }

    /// Whether a chat with nothing to show had something: no worker has its conversation any
    /// more, or it ended and its transcript is gone.
    fn lost_history(&self, topic: &TopicMeta) -> bool {
        self.histories.missing(&topic.id)
            || self.histories.was_read(&topic.id)
                && (topic.read > 0 || !topic.unread.is_empty())
                && self.topic_state(topic) == TopicState::Exited
    }

    /// Whether the worker a chat's agent was started on is out of reach.
    fn launched_away(&self, topic: &TopicMeta) -> bool {
        let keys = topic.launch.iter().flat_map(|launch| {
            [&launch.process_key, &launch.conversation_key]
                .into_iter()
                .flatten()
        });
        let mut workers = keys.filter_map(|key| vendetta_protocol::worker_identity(key));
        workers.any(|(worker, _)| {
            self.own_id() != Some(worker)
                && !self
                    .workers
                    .iter()
                    .any(|at| at.id == worker && at.state == wire::WorkerState::Linked)
        })
    }

    /// The `agents` just listed: a chat whose agent is not among them, and which the router
    /// never bound, says so after [`GRACE`], and no more once it is back.
    pub(super) fn agents_listed(&mut self, agents: &[crate::router::Agent], now: Instant) {
        if !self.connections.reported {
            return;
        }
        let processes: HashSet<&str> = agents.iter().map(|it| it.process_key.as_str()).collect();
        // One with a chat of its own is what another chat's agent started.
        let bound: HashSet<&String> = self.conversation_keys.values().collect();
        let chats: HashSet<&str> = agents
            .iter()
            .filter(|agent| !bound.contains(&agent.conversation_key))
            .filter_map(|agent| agent.chat.as_deref())
            .collect();
        let grace = vendetta_protocol::timer("UNCONNECTED", GRACE);
        let mut since = std::mem::take(&mut self.connections.since);
        let mut waiting = HashMap::new();
        let mut changed = Vec::new();
        for meta in self.persisted.topics.values() {
            if meta.deleted || meta.start.is_some() || self.conversation_keys.contains_key(&meta.id)
            {
                continue;
            }
            // Its worker out of reach, nothing is known: it stays as it is.
            if self.away(meta) || self.launched_away(meta) {
                continue;
            }
            let here = meta.launch.as_ref().is_some_and(|launch| {
                let started = launch.process_key.as_deref();
                started.is_some_and(|key| processes.contains(key))
                    || meta.chat.as_deref().is_some_and(|id| chats.contains(id))
            });
            let lost = !here && {
                let at = since.remove(&meta.id).unwrap_or(now);
                waiting.insert(meta.id.clone(), at);
                now.duration_since(at) >= grace
            };
            // One still within its grace changes nothing.
            if lost != self.unconnected(meta) && (lost || here) {
                changed.push((meta.id.clone(), lost));
            }
        }
        self.connections.since = waiting;
        let bound = &self.conversation_keys;
        self.connections.lost.retain(|id| !bound.contains_key(id));
        for (id, lost) in changed {
            if lost {
                self.connections.lost.insert(id.clone());
            } else {
                self.connections.lost.remove(&id);
            }
            let said = self.update_topic(&id, |meta| {
                if let Some(launch) = meta.launch.as_mut() {
                    launch.exited = lost;
                }
            });
            if let Err(error) = said {
                eprintln!("app: a chat without its agent was not saved: {error:#}");
            }
        }
    }

    /// Every chat with a conversation, for the worker's check of what the apps have.
    pub(crate) fn app_chats(&self) -> Result<Vec<AppChat>> {
        ensure!(self.connections.reported, "The chats are not known yet");
        let bound = self.conversation_keys.iter();
        let chats = bound.filter_map(|(topic, key)| {
            let meta = self.persisted.topics.get(topic)?;
            (!meta.deleted).then(|| AppChat {
                topic: topic.clone(),
                conversation_key: key.clone(),
                history: self.histories.stands(topic),
            })
        });
        Ok(chats.collect())
    }

    /// Compares the `agents` listed with the chats, once a day: what differs, for the log.
    pub(super) fn daily_check(
        &mut self,
        agents: &[crate::router::Agent],
        now: Instant,
    ) -> Option<String> {
        if !self.connections.reported {
            return None;
        }
        let every = vendetta_protocol::timer("CHAT_CHECK", CHECK);
        let due = *self
            .connections
            .next_check
            .get_or_insert(now + every.min(FIRST_CHECK));
        if now < due {
            return None;
        }
        let found = self.differences(agents);
        let before = std::mem::take(&mut self.connections.found);
        // A chat being opened or closed as it looked is no difference.
        let stay: Vec<&String> = found.iter().filter(|it| before.contains(it)).collect();
        if before.is_empty() && !found.is_empty() {
            self.connections.found = found;
            self.connections.next_check =
                Some(now + vendetta_protocol::timer("CHAT_CHECK_AGAIN", CHECK_AGAIN));
            return None;
        }
        self.connections.next_check = Some(now + every);
        if stay.is_empty() {
            return None;
        }
        let named: Vec<&str> = stay.iter().take(NAMED).map(|it| it.as_str()).collect();
        Some(format!(
            "The daily check of agents and chats found {} differing: {}",
            stay.len(),
            named.join("; ")
        ))
    }

    /// Where the agents and the chats disagree, by their ids alone.
    fn differences(&self, agents: &[crate::router::Agent]) -> Vec<String> {
        let mut found = Vec::new();
        let mut chats: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (topic, key) in &self.conversation_keys {
            chats.entry(key).or_default().push(topic);
        }
        for topics in chats.values_mut().filter(|topics| topics.len() > 1) {
            topics.sort_unstable();
            found.push(format!("chats {} are of one agent", topics.join(", ")));
        }
        for agent in agents.iter().filter(|agent| !agent.session_id.is_empty()) {
            if !chats.contains_key(agent.conversation_key.as_str()) {
                found.push(format!("agent {} has no chat", agent.id));
            }
        }
        for meta in self.persisted.topics.values().filter(|meta| !meta.deleted) {
            let id = &meta.id;
            if self.unconnected(meta) {
                found.push(format!("chat {id} has no agent"));
                continue;
            }
            let Some(key) = self.conversation_keys.get(id) else {
                continue;
            };
            let worker = vendetta_protocol::worker_identity(key).map(|(worker, _)| worker);
            let shown = meta.worker.as_ref().map(|worker| worker.id.as_str());
            if worker.is_some() && shown.is_some() && worker != shown {
                found.push(format!("chat {id} names another computer than its agent's"));
            }
            let shared = self.place_hash(key);
            if shared.is_some() && meta.fleet_key.is_some() && shared != meta.fleet_key {
                found.push(format!("chat {id} has another shared name than its agent"));
            }
        }
        found
    }
}
