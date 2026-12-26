//! The one repair of the coordinator's app's saved chats: a chat saved while
//! the worker the app was relayed to went by plain keys gets that worker's name
//! in each key it holds. Made offline before the router opens, on the file it
//! opens; a state whose every key names a worker is not written.

use super::{State, Topic, state::StateFile};
use anyhow::Result;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use vendetta_protocol::{computers, on_its_worker, worker_identity};

/// The saved chats of one router, being named.
pub struct Names {
    path: PathBuf,
    store: StateFile,
    state: State,
    before: Value,
}

/// A chat the router holds: its app chat's id, and what it is bound to.
pub struct Bound {
    pub thread: String,
    pub conversation: String,
    pub process: String,
    pub deleted: bool,
}

/// A second chat of one conversation, whose router topic went.
#[derive(Debug, PartialEq, Eq)]
pub struct Joined {
    pub gone: String,
    pub into: String,
}

impl Names {
    /// The saved chats at `path`, none when nothing is saved.
    pub fn open(path: &Path) -> Result<Option<Self>> {
        let (store, state) = StateFile::open(path.to_owned())?;
        let Some(state) = state else {
            return Ok(None);
        };
        Ok(Some(Self {
            path: path.to_owned(),
            before: serde_json::to_value(&state)?,
            store,
            state,
        }))
    }

    /// Whether a chat's key names no worker: the enrolled ones are needed.
    pub fn unnamed(&self) -> bool {
        self.state
            .topics
            .iter()
            .any(|topic| holder(topic).is_none())
    }

    /// The conversations whose worker the file does not say, or is not one of
    /// `enrolled`, by the keys their own worker has for them.
    pub fn unknown(&self, enrolled: &HashSet<String>) -> Vec<String> {
        let mut keys: Vec<String> = self
            .state
            .topics
            .iter()
            .filter(|topic| {
                !holder(topic)
                    .or(topic.worker.as_deref())
                    .is_some_and(|worker| enrolled.contains(worker))
            })
            .map(|topic| on_its_worker(&topic.conversation_key).to_owned())
            .collect();
        keys.sort();
        keys.dedup();
        keys
    }

    /// Names every chat by its worker: the one it says, else the one `found`
    /// gives for its conversation. One of neither stays as it is, as does a
    /// second chat of a conversation with something under way. The chats that
    /// went, a conversation's second ones.
    pub fn name(
        &mut self,
        enrolled: &HashSet<String>,
        found: &HashMap<String, String>,
    ) -> Result<Vec<Joined>> {
        // Each plain key's worker, for what is kept apart from the topics.
        let mut of: HashMap<String, String> = HashMap::new();
        let mut joined = Vec::new();
        let mut gone = HashSet::new();
        for index in 0..self.state.topics.len() {
            let topic = &self.state.topics[index];
            let held = holder(topic).map(str::to_owned);
            let known = held
                .as_deref()
                .or(topic.worker.as_deref())
                .filter(|worker| enrolled.contains(*worker))
                .map(str::to_owned)
                .or_else(|| found.get(on_its_worker(&topic.conversation_key)).cloned());
            let Some(worker) = known.filter(|worker| held.as_ref() != Some(worker)) else {
                continue;
            };
            let mut named: Topic = changed(topic, |value| {
                if let Some(held) = &held {
                    computers::plain(held, value);
                }
                computers::name(&worker, value);
            })?;
            named.worker = None;
            let other = self
                .state
                .topics
                .iter()
                .enumerate()
                .position(|(at, other)| {
                    at != index
                        && !gone.contains(&at)
                        && other.conversation_key == named.conversation_key
                });
            if let Some(other) = other {
                let Some((kept, lost)) = self.choose(index, other) else {
                    continue;
                };
                let thread = |at: usize| {
                    let topic = &self.state.topics[at];
                    let destination = topic.destination.as_ref().filter(|_| !topic.deleted)?;
                    destination.thread.clone()
                };
                if let (Some(gone), Some(into)) = (thread(lost), thread(kept)) {
                    joined.push(Joined { gone, into });
                }
                gone.insert(lost);
                if lost == index {
                    continue;
                }
            }
            let topic = &self.state.topics[index];
            for (old, new) in [
                (&topic.conversation_key, &named.conversation_key),
                (&topic.process_key, &named.process_key),
            ] {
                if old != new {
                    of.insert(old.clone(), worker.clone());
                }
            }
            self.state.topics[index] = named;
        }
        self.name_records(&of, &gone)?;
        Ok(joined)
    }

    /// Of two topics of one conversation, the one that stays and the one that
    /// goes: a deleted one goes, else the one last heard of stays. None while
    /// the one to go has something under way.
    fn choose(&self, one: usize, other: usize) -> Option<(usize, usize)> {
        let rank = |at: usize| {
            let topic = &self.state.topics[at];
            (
                !topic.deleted,
                !topic.superseded,
                self.busy(at),
                topic.observed_ms,
                at,
            )
        };
        let (kept, lost) = if rank(one) > rank(other) {
            (one, other)
        } else {
            (other, one)
        };
        (self.state.topics[lost].deleted || !self.busy(lost)).then_some((kept, lost))
    }

    /// Whether something of topic `at`'s chat is uncertain or waiting.
    fn busy(&self, at: usize) -> bool {
        let topic = &self.state.topics[at];
        let here = |destination| topic.destination.as_ref() == Some(destination);
        topic.pending.is_some()
            || !topic.progress.is_empty()
            || self.state.holds_input(&topic.conversation_key)
            || self
                .state
                .update
                .as_ref()
                .is_some_and(|update| here(&update.destination))
            || self
                .state
                .notices
                .iter()
                .any(|notice| here(&notice.destination))
            || self.state.spoken.iter().any(|send| here(&send.destination))
            || self
                .state
                .waiting
                .iter()
                .any(|send| here(send.destination()))
    }

    /// What is kept beside the topics follows their keys: `of` has the worker of
    /// each plain key, and topics `gone` take theirs with them.
    fn name_records(&mut self, of: &HashMap<String, String>, gone: &HashSet<usize>) -> Result<()> {
        let mut index = 0;
        let mut lost = Vec::new();
        self.state.topics.retain_mut(|topic| {
            index += 1;
            let goes = gone.contains(&(index - 1));
            if goes {
                lost.extend(
                    topic
                        .destination
                        .take()
                        .map(|at| (at, topic.conversation_key.clone())),
                );
            }
            !goes
        });
        for (destination, key) in lost {
            // A deleted topic may name the chat another holds.
            if self
                .state
                .topics
                .iter()
                .any(|topic| topic.destination.as_ref() == Some(&destination))
            {
                continue;
            }
            self.state
                .history
                .retain(|cursor| cursor.destination != destination);
            self.state.drop_idle_records(&destination, &key);
        }
        let topics = std::mem::take(&mut self.state.topics);
        let mut state: State = changed(&self.state, |value| {
            computers::name_by(&mut |key| of.get(key).cloned(), value);
            for (list, id) in [("waiting", "prompt"), ("secret_cards", "request")] {
                for entry in value
                    .get_mut(list)
                    .and_then(Value::as_array_mut)
                    .into_iter()
                    .flatten()
                {
                    name_request(&topics, entry, id);
                }
            }
        })?;
        state.topics = topics;
        self.state = state;
        self.state.drop_retired();
        Ok(())
    }

    /// The chats bound now.
    pub fn bound(&self) -> Vec<Bound> {
        let bound = |topic: &Topic| {
            Some(Bound {
                thread: topic.destination.as_ref()?.thread.clone()?,
                conversation: topic.conversation_key.clone(),
                process: topic.process_key.clone(),
                deleted: topic.deleted,
            })
        };
        self.state.topics.iter().filter_map(bound).collect()
    }

    /// The state file, and the one beside it that holds its latest cursors.
    pub fn files(&self) -> [PathBuf; 2] {
        let mut cursors = self.path.clone().into_os_string();
        cursors.push(".cursors");
        [self.path.clone(), cursors.into()]
    }

    pub fn changed(&self) -> Result<bool> {
        Ok(serde_json::to_value(&self.state)? != self.before)
    }

    /// Writes the state, synced.
    pub fn save(mut self) -> Result<()> {
        self.store.save(&mut self.state, true)
    }
}

/// What a chat needs whose computer is not known, `away` being those that can't
/// be asked: the app's start looks for it, once every computer answers.
pub fn unnamed_sentence(away: &[&str]) -> String {
    if away.is_empty() {
        return "Which computer this chat's agent runs on isn't known. Vendetta looks for it \
            when it restarts on the coordinator. If this chat still says so then, no single \
            computer has its conversation: start a new chat"
            .into();
    }
    format!(
        "Which computer this chat's agent runs on isn't known, and {} can't be asked. Bring \
         each of them back or remove it from the coordinator, then restart Vendetta there, \
         which looks for this chat's computer again",
        away.join(", ")
    )
}

/// The worker `topic`'s key names.
fn holder(topic: &Topic) -> Option<&str> {
    worker_identity(&topic.conversation_key).map(|(worker, _)| worker)
}

/// The prompt or request `entry` names in field `id` is its chat's worker's.
fn name_request(topics: &[Topic], entry: &mut Value, id: &str) {
    let worker = topics.iter().find_map(|topic| {
        let destination = serde_json::to_value(topic.destination.as_ref()?).ok()?;
        (destination == entry["destination"])
            .then(|| holder(topic))
            .flatten()
    });
    if let (Some(worker), Some(own)) = (worker, entry[id].as_str())
        && vendetta_protocol::prompt_worker(own).is_none()
    {
        entry[id] = vendetta_protocol::worker_prompt(worker, own).into();
    }
}

/// `what` as saved, after `change`.
fn changed<T: Serialize + DeserializeOwned>(
    what: &T,
    change: impl FnOnce(&mut Value),
) -> Result<T> {
    let mut value = serde_json::to_value(what)?;
    change(&mut value);
    Ok(serde_json::from_value(value)?)
}
