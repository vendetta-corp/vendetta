//! The coordinator's app's chats that name no worker ([`Router::unnamed`]), while the router
//! runs: once a worker that could not be asked links, or leaves the fleet, all are asked which
//! has these conversations, and a chat that one alone has gets its name (`names.rs`).

use super::names::{holder, holders, only};
use super::*;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use vendetta_protocol::on_its_worker;

/// One call of the question.
const CALL: Duration = Duration::from_secs(10);
/// How often the fleet is looked at while a chat names no worker.
const LOOK: Duration = Duration::from_secs(5);
/// When all are asked again though none is away: one did not answer in time.
const AGAIN: Duration = Duration::from_secs(60);
/// How long an agent waits for the answer, its chat being perhaps one of these.
const HELD: Duration = Duration::from_secs(15);

/// What the workers gave: the one each conversation has, or none as not all answered.
type Answer = Option<HashMap<String, String>>;

#[derive(Default)]
pub(super) struct Unnamed {
    pub(super) looked: Option<Instant>,
    /// The workers out of reach as of the last look; none before the first.
    away: Option<HashSet<String>>,
    asking: Option<(Instant, Receiver<Answer>)>,
    again: Option<Instant>,
    /// The one worker of each conversation asked for.
    found: HashMap<String, String>,
    enrolled: HashSet<String>,
    /// The opened chats that said their computer is not known, and those not known yet to be over
    /// or not.
    told: HashSet<String>,
    untold: Vec<String>,
}

impl Router {
    fn unnamed_keys(&self) -> HashSet<String> {
        let topics = (0..self.state.topics.len()).filter(|index| self.unnamed(*index));
        topics
            .map(|index| self.state.topics[index].conversation_key.clone())
            .collect()
    }

    /// Says in the chats an app opened that name no computer that theirs is not known.
    pub(super) fn tell_opened(&mut self) {
        for key in std::mem::take(&mut self.unnamed.untold) {
            self.tell_unnamed(key);
        }
        for destination in self.transport.unrecorded().opened_unnamed() {
            let mut topics = self.state.topics.iter();
            let topic = topics.find(|topic| {
                !topic.deleted
                    && !topic.superseded
                    && topic.destination.as_ref() == Some(&destination)
            });
            if let Some(key) = topic.map(|topic| topic.conversation_key.clone()) {
                self.tell_unnamed(key);
            }
        }
    }

    /// Says once, in the opened chat of conversation `key`, that its computer is not known;
    /// one that is over says that instead.
    pub(super) fn tell_unnamed(&mut self, key: String) {
        if self.unnamed.told.contains(&key) || self.ended_already(&key).is_some() {
            return;
        }
        if self.chats.unread.contains(&key) {
            self.unnamed.untold.push(key);
            return;
        }
        let mut topics = self.state.topics.iter();
        let chat = topics
            .position(|topic| topic.conversation_key == key && !topic.deleted && !topic.superseded);
        let Some(index) = chat.filter(|index| self.unnamed(*index)) else {
            return;
        };
        let Some(destination) = self.state.topics[index].destination.clone() else {
            return;
        };
        self.unnamed.told.insert(key);
        let sentence = self.unnamed_sentence();
        let _ = self.notice(&destination, &sentence);
    }

    /// Whether `agent`'s chat may be one that is about to get its name.
    pub(super) fn awaits_name(&self, agent: &Agent) -> bool {
        let asking = self.unnamed.asking.as_ref();
        asking.is_some_and(|(since, _)| since.elapsed() < HELD)
            && self
                .unnamed_keys()
                .contains(on_its_worker(&agent.conversation_key))
    }

    /// Settles the chats that name no worker, before the `agents` listed get theirs.
    pub(super) fn settle_unnamed(&mut self, agents: &[Agent]) -> Result<()> {
        if !self.transport.capabilities().away_from_worker {
            return Ok(());
        }
        let keys = self.unnamed_keys();
        if keys.is_empty() {
            self.unnamed = Unnamed::default();
            return Ok(());
        }
        self.take_answer();
        let news = agents.iter().any(|agent| {
            holder_of(&agent.conversation_key)
                && keys.contains(on_its_worker(&agent.conversation_key))
                && !self
                    .state
                    .topics
                    .iter()
                    .any(|topic| topic.conversation_key == agent.conversation_key)
        });
        if (news || self.unnamed.looked.is_none_or(|at| at.elapsed() >= LOOK)) && self.ask_due() {
            self.ask(keys);
            self.take_answer();
        }
        self.name_found()
    }

    /// Looks at the fleet: whether a worker that was away is no more.
    fn ask_due(&mut self) -> bool {
        self.unnamed.looked = Some(Instant::now());
        let Ok(listed) = self.control.call("list_workers", json!({})) else {
            return false;
        };
        let workers = || listed["workers"].as_array().into_iter().flatten();
        let id = |worker: &Value| worker["id"].as_str().map(str::to_owned);
        self.unnamed.enrolled = workers().filter_map(id).collect();
        let away: HashSet<String> = workers()
            .filter(|worker| worker["state"] != "linked")
            .filter_map(id)
            .collect();
        let before = self.unnamed.away.replace(away);
        let away = self.unnamed.away.as_ref().expect("just set");
        let back = before.is_none_or(|before| before.difference(away).next().is_some());
        let again = self.unnamed.again.is_some_and(|at| at <= Instant::now());
        if back && self.unnamed.asking.is_some() {
            // What is being asked may miss the one just back.
            self.unnamed.again = Some(Instant::now());
            return false;
        }
        (back || again) && self.unnamed.asking.is_none()
    }

    /// Asks every worker for the conversations `keys`, on a thread of its own.
    fn ask(&mut self, keys: HashSet<String>) {
        self.unnamed.again = None;
        let keys: Vec<String> = keys.into_iter().collect();
        let enrolled = self.unnamed.enrolled.clone();
        let (sender, answer) = mpsc::channel();
        self.unnamed.asking = Some((Instant::now(), answer));
        let Some(client) = self.control.connection() else {
            // A scripted worker answers at once.
            let control = self.control.clone();
            let found = holders(&mut |method, args| control.call(method, args), &keys);
            let _ = sender.send(found.map(|found| only(found, &enrolled)));
            return;
        };
        let inbox = self.observed.inbox().cloned();
        // Not begun, it counts as unanswered: the sender goes with the thread.
        let _ = vendetta_instance::Builder::new()
            .name("chat names".into())
            .spawn(move || {
                let own = client.open_sibling().ok().flatten();
                let found = own.and_then(|client| {
                    let mut ask = |method: &str, args| client.call_timeout(method, args, CALL);
                    holders(&mut ask, &keys)
                });
                let _ = sender.send(found.map(|found| only(found, &enrolled)));
                if let Some(inbox) = inbox {
                    inbox.notify();
                }
            });
    }

    fn take_answer(&mut self) {
        let Some((_, answer)) = &self.unnamed.asking else {
            return;
        };
        let answer = match answer.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(answer) => answer,
            Err(TryRecvError::Disconnected) => None,
        };
        self.unnamed.asking = None;
        match answer {
            Some(found) => self.unnamed.found = found,
            // One away is asked once it is back.
            None if self.unnamed.away.as_ref().is_some_and(HashSet::is_empty) => {
                self.unnamed.again.get_or_insert(Instant::now() + AGAIN);
            }
            None => {}
        }
    }

    /// Names the chats whose worker was found. One that would go into its conversation's other
    /// chat waits until nothing of it is under way.
    fn name_found(&mut self) -> Result<()> {
        let found = std::mem::take(&mut self.unnamed.found);
        let ready = |topic: &Topic| {
            holder(topic).is_none() && found.contains_key(on_its_worker(&topic.conversation_key))
        };
        let held: Vec<(Destination, String)> = self
            .state
            .topics
            .iter()
            .filter(|topic| ready(topic))
            .filter_map(|topic| Some((topic.destination.clone()?, topic.conversation_key.clone())))
            .collect();
        if !self.state.topics.iter().any(ready) {
            return Ok(());
        }
        let before = self
            .state
            .topics
            .iter()
            .filter(|topic| ready(topic))
            .count();
        let busy = self
            .state
            .topics
            .iter()
            .map(|topic| &topic.conversation_key);
        let busy = busy
            .filter(|key| self.held_in_memory(key))
            .cloned()
            .collect();
        self.active()?;
        let joined = self
            .state
            .name(&self.unnamed.enrolled, &found, Some(&busy))?;
        let after = self
            .state
            .topics
            .iter()
            .filter(|topic| ready(topic))
            .count();
        self.unnamed.found = found;
        if after == before {
            return Ok(());
        }
        for (destination, old) in held {
            let topic = self.state.topics.iter();
            let now = topic
                .filter(|topic| topic.destination.as_ref() == Some(&destination))
                .map(|topic| topic.conversation_key.clone())
                .next();
            if now.as_ref() == Some(&old) {
                continue;
            }
            if let Some(key) = now {
                self.carry_waiting(&old, &key);
            }
            self.forget_conversation(&old);
        }
        let bound = self.state.bound();
        // The app's first, as at its start: a stop in between leaves the router's to name again.
        self.transport.unrecorded().chats_named(&bound, joined)?;
        self.save()
    }
}

/// Whether `key` names its worker.
fn holder_of(key: &str) -> bool {
    vendetta_protocol::worker_identity(key).is_some()
}
