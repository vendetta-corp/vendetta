//! Conversations that began and ended while the router had no link to their computer. No list of
//! running agents has them any more, only the history: each gets its chat from there, as any that
//! ended has, and its messages as every chat's history is read (`histories.rs`). Not one that
//! another person shares: a project shared later brings all that ended in it before.
//!
//! Until when each computer was seen is in a file beside the state file, `<state>.seen`, which an
//! older build does not look at; without it, or with one that can't be read, a chat may be missed.

use super::*;
use crate::backend::persons;
use std::collections::VecDeque;

/// How far behind what is saved of a computer may be: its conversations go on all the time.
const BEHIND_MS: i64 = 10 * 60 * 1000;

/// What did nothing for longer gets no chat: a computer back after weeks would fill the list.
const LATELY_MS: i64 = 24 * 60 * 60 * 1000;

/// Each conversation's last activity, as the history has it.
type Updated = Arc<HashMap<String, i64>>;

#[derive(Default)]
pub(super) struct Missed {
    /// Until when, by its own clock, each computer's conversations have their chats.
    seen: BTreeMap<String, i64>,
    /// The history last looked through.
    looked: Option<Updated>,
    /// Those found in it whose chats are still to be opened.
    left: VecDeque<(String, Value)>,
    /// Computers with one that could not be opened: it is found again when the history changes.
    failed: HashSet<String>,
}

impl Missed {
    /// As saved beside `store`, whose state is `known`: a new one has seen nothing yet.
    pub(super) fn of(store: &StateFile, known: bool) -> Self {
        let saved = private_file(&seen_path(store)).ok().flatten();
        let seen = saved
            .filter(|_| known)
            .and_then(|file| serde_json::from_reader(std::io::BufReader::new(file)).ok());
        Self {
            seen: seen.unwrap_or_default(),
            ..Self::default()
        }
    }
}

/// Whether the history's `entry` may be of a conversation that was missed: over, listed running by
/// its worker once, and nobody else's.
pub(super) fn ended_lately(entry: &Value) -> bool {
    let since = chrono::Utc::now().timestamp_millis() - LATELY_MS;
    entry["exited"] == true
        && entry["observed"] == true
        && entry["updated_ms"].as_i64().is_some_and(|at| at > since)
        && !entry["conversation_key"].as_str().is_none_or(persons)
}

fn seen_path(store: &StateFile) -> PathBuf {
    let mut name = store.path.as_os_str().to_owned();
    name.push(".seen");
    PathBuf::from(name)
}

impl Router {
    /// Looks for them once per change of the history; whether [`Self::open_missed`] has to go on.
    pub(super) fn find_missed(&mut self) -> bool {
        if !self.transport.capabilities().opens_missed || !self.looked {
            return false;
        }
        if !self.missed.left.is_empty() {
            return true;
        }
        let (Some(updated), Some(ended)) = (self.history_updated(), self.history_ended()) else {
            return false;
        };
        let looked = self.missed.looked.as_ref();
        if looked.is_some_and(|looked| Arc::ptr_eq(looked, &updated)) {
            return false;
        }
        let mut missed: Vec<(i64, &String)> = ended
            .keys()
            .filter_map(|key| Some((*updated.get(key)?, key)))
            // Of a computer seen for the first time, nothing was missed.
            .filter(|(at, key)| {
                let seen = self.missed.seen.get(&computer_of(key));
                seen.is_some_and(|seen| at > seen)
            })
            .filter(|(_, key)| !self.has_topic(key))
            .collect();
        missed.sort_unstable();
        let entry = |(_, key): (_, &String)| (key.clone(), ended[key].clone());
        self.missed.left = missed.into_iter().map(entry).collect();
        self.missed.failed.clear();
        self.missed.looked = Some(updated);
        true
    }

    /// Whether any chat is to be opened: that needs the lock on new bindings.
    pub(super) fn opens_missed(&self) -> bool {
        !self.missed.left.is_empty()
    }

    /// Opens the chats of those found, a few a tick.
    pub(super) fn open_missed(&mut self, missed: bool) -> Result<()> {
        if !missed {
            return Ok(());
        }
        for _ in 0..TOPICS_PER_TICK {
            self.active()?;
            let Some((key, entry)) = self.missed.left.pop_front() else {
                break;
            };
            if self.has_topic(&key) || self.deletion_names(&key) {
                continue;
            }
            let opened = self.open_ended(&key, &entry);
            self.trouble(&key, opened.as_ref().err());
            if opened.is_err() {
                self.missed.failed.insert(computer_of(&key));
            }
        }
        if self.missed.left.is_empty() {
            self.note_seen()?;
        }
        Ok(())
    }

    /// Every conversation of the history last looked through has its chat, but the `failed`.
    fn note_seen(&mut self) -> Result<()> {
        let mut changed = false;
        let mut newest: BTreeMap<String, i64> = BTreeMap::new();
        let looked = self.missed.looked.iter().flat_map(|looked| looked.iter());
        for (key, at) in looked.filter(|(key, _)| !persons(key)) {
            let last = newest.entry(computer_of(key)).or_insert(*at);
            *last = (*last).max(*at);
        }
        for (computer, at) in newest {
            let seen = self.missed.seen.get(&computer);
            if !self.missed.failed.contains(&computer)
                && seen.is_none_or(|seen| at - seen >= BEHIND_MS)
            {
                self.missed.seen.insert(computer, at);
                changed = true;
            }
        }
        if !changed {
            return Ok(());
        }
        let raw = serde_json::to_vec(&self.missed.seen)?;
        self.store.write(&seen_path(&self.store), &raw, false)
    }

    /// Whether the conversation `key` has a chat, or had one that was deleted:
    /// not one whose chat is still to be made good.
    pub(super) fn has_topic(&self, key: &str) -> bool {
        let mut topics = self.state.topics.iter();
        topics.any(|topic| topic.conversation_key == key && !self.remakes(topic))
    }

    /// From its `entry` alone: its computer may hang by now, and is asked nothing for it.
    fn open_ended(&mut self, key: &str, entry: &Value) -> Result<()> {
        let Some(mut agent) = targets::listed_agent(entry)? else {
            return Ok(());
        };
        let harness = self.harnesses().get(agent.provider.as_str());
        let harness = harness.context("The conversation's harness is not listed yet")?;
        if !harness.has(Capability::Transcripts) || self.awaits_name(&agent) {
            return Ok(());
        }
        // It is over, whatever it was doing.
        agent.state = AgentState::Idle;
        agent.question_pending = false;
        let master = agent.master;
        self.reading(&agent, |router| router.adopt(&agent, master))?;
        let mut topics = self.state.topics.iter_mut();
        let topic = topics.find(|topic| topic.conversation_key == key && topic.pending.is_none());
        if let Some(topic) = topic
            && topic.destination.is_some()
        {
            // As `archive` leaves one that has no more to say, which asks its computer first.
            topic.closing = true;
            topic.closed = true;
            self.save()?;
        }
        Ok(())
    }
}

/// The worker whose clock dates the conversation `key`, none for the router's own.
fn computer_of(key: &str) -> String {
    let worker = vendetta_protocol::worker_identity(key);
    worker.map_or_else(String::new, |(worker, _)| worker.to_owned())
}
