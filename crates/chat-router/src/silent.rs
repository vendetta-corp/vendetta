//! Other places, another worker, sandbox or person, that leave the tick's reads unanswered. The
//! router has one thread for every chat, so one that hangs is asked nothing more by the tick
//! until it shows itself again: a thread beside the router's asks it on, and the first answer, or
//! anything else that comes from it, ends its rest at once. Only what a tick reads by itself
//! waits so: what the owner sends or opens is always asked.
//!
//! A transcript or a file may take long to arrive, and holds up every other answer of its place
//! meanwhile. So the tick only asks for one where it heard from just now, if need be by a small
//! question first, and then gives it its time.

use super::{Agent, Router, is_observation};
use crate::backend::{Backend, CALL, place, there};
use crate::inbox::Inbox;
use anyhow::Result;
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_protocol::reach::STATE_READS;
use vendetta_protocol_rt::{Answered, unanswered};

/// A read that takes at least this long to fail was not answered.
const SLOW: Duration = Duration::from_secs(5);
/// A place heard from so lately is not asked whether it is there before a slow read.
const HEARD: Duration = Duration::from_secs(5);
/// How long the thread beside waits before it asks again.
fn pause() -> Duration {
    crate::timer("ROUTER_REST", Duration::from_secs(1))
}

/// Whom a call is about: an agent's process and its place, none on this worker.
type Whom = Option<(String, String)>;

/// The agent elsewhere whose reads the tick makes now.
struct Asking {
    id: String,
    conversation: String,
    process: String,
}

/// Ends with what it is kept in, or once its thread hears an answer.
struct Rest(Arc<AtomicBool>);

impl Rest {
    fn over(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

impl Drop for Rest {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Whether the place asked answered, be it with a refusal.
fn answers(answer: &Result<Value>) -> bool {
    match answer {
        Ok(_) => true,
        Err(error) => error.is::<Answered>() && !unanswered(error),
    }
}

pub(super) struct Silent {
    pub(super) slow: Duration,
    pub(super) lately: Duration,
    asking: Option<Asking>,
    /// By process, and by place.
    agents: HashMap<String, Rest>,
    places: HashMap<String, Rest>,
    /// When each place last answered, or told of something.
    heard: HashMap<String, Instant>,
}

impl Default for Silent {
    fn default() -> Self {
        Self {
            slow: SLOW,
            lately: HEARD,
            asking: None,
            agents: HashMap::new(),
            places: HashMap::new(),
            heard: HashMap::new(),
        }
    }
}

impl Silent {
    /// Whether the tick leaves that agent alone for the moment.
    fn rests(&self, agent: &str, place: &str) -> bool {
        if self.asking.is_none() {
            return false;
        }
        let rests = |rest: Option<&Rest>| rest.is_some_and(|rest| !rest.over());
        rests(self.agents.get(agent)) || rests(self.places.get(place))
    }

    fn heard_lately(&self, place: &str) -> bool {
        let heard = self.heard.get(place);
        heard.is_some_and(|at| at.elapsed() < self.lately)
    }

    /// `process` answered, wrote, or changed: it and its place are asked again.
    pub(super) fn alive(&mut self, process: &str) {
        if let Some(place) = place(process) {
            self.asked_again(process, &place);
            self.heard.insert(place, Instant::now());
        }
    }

    /// As if no place was heard from for long.
    #[cfg(test)]
    pub(super) fn forget(&mut self) {
        self.heard.clear();
    }

    fn asked_again(&mut self, process: &str, place: &str) {
        self.agents.remove(process);
        self.places.remove(place);
    }
}

/// A rest until the read `question` is answered, or refused at once, on a connection beside the
/// router's.
fn rest(
    control: &Backend,
    inbox: Option<Arc<Inbox>>,
    slow: Duration,
    (name, args): (&str, Value),
) -> Rest {
    let over = Arc::new(AtomicBool::new(false));
    let (control, told, name) = (control.clone(), over.clone(), name.to_owned());
    let started = vendetta_instance::Builder::new()
        .name("messaging-rest".into())
        .spawn(move || {
            while !told.load(Ordering::Acquire) {
                std::thread::sleep(pause());
                let asked = Instant::now();
                let answered = control.answers(&name, args.clone(), CALL);
                // Refused at once, by a link that went down say, its reads hold up nothing either.
                if answered != Some(false) || asked.elapsed() < slow {
                    break;
                }
            }
            told.store(true, Ordering::Release);
            if let Some(inbox) = inbox {
                inbox.notify();
            }
        });
    if started.is_err() {
        over.store(true, Ordering::Release);
    }
    Rest(over)
}

impl Router {
    /// Makes a call, for `timeout` at most, and learns from it whether whom it is about still
    /// answers. The tick's own reads of one that rests are refused unasked.
    pub(super) fn heard(&mut self, name: &str, args: Value, timeout: Duration) -> Result<Value> {
        // It only sets where replies are read from.
        let reads = is_observation(name) || name == "prepare_agent_messages";
        let Some((process, place)) = self.whom(&args) else {
            return self.control.call_within(name, args, timeout);
        };
        if reads && self.silent.rests(&process, &place) {
            return Err(vendetta_protocol_rt::Uncertain(
                "Its worker left a read unanswered, and is asked again once it answers".into(),
            )
            .into());
        }
        let ticks = reads && self.silent.asking.is_some();
        if ticks && !STATE_READS.contains(&name) && !self.silent.heard_lately(&place) {
            let (small, args) = there(&process);
            if let Err(error) = self.heard(small, args, timeout)
                && unanswered(&error)
            {
                return Err(error);
            }
        }
        let small = STATE_READS.contains(&name).then(|| args.clone());
        let since = Instant::now();
        let answer = self.control.call_within(name, args, timeout);
        if answers(&answer) {
            self.silent.alive(&process);
        } else if let Some(args) = small
            && answer.as_ref().is_err_and(unanswered)
            && since.elapsed() >= self.silent.slow
        {
            self.silenced(process, place, (name, args));
        }
        answer
    }

    /// `process` left a small read unanswered: it rests until that is answered, and all of its
    /// place until that says that it is there.
    fn silenced(&mut self, process: String, place: String, read: (&str, Value)) {
        let rest = |question| {
            let inbox = self.observed.inbox().cloned();
            rest(&self.control, inbox, self.silent.slow, question)
        };
        let there = there(&process);
        let alone = (read.0 != there.0).then(|| rest(read));
        let whole = rest(there);
        self.silent.places.insert(place, whole);
        self.silent.agents.extend(alone.map(|rest| (process, rest)));
    }

    /// Whom a call with `args` is about, unless it is on this worker.
    fn whom(&self, args: &Value) -> Whom {
        let named = |field: &str| args[field].as_str();
        let (id, conversation) = (named("id"), named("conversation_key").or(named("agent")));
        let is = |its: &str, of: &str| Some(its) == id || Some(of) == conversation;
        let asking = self.silent.asking.as_ref();
        let process = named("process_key")
            .or_else(|| {
                let asking = asking.filter(|agent| is(&agent.id, &agent.conversation))?;
                Some(asking.process.as_str())
            })
            .or_else(|| {
                let mut known = self.handles.values();
                let agent = known.find(|agent| is(&agent.id, &agent.conversation_key))?;
                Some(agent.process_key.as_str())
            })?;
        Some((process.to_owned(), place(process)?))
    }

    /// Does `work`, the tick's reads of `agent`, leaving it alone while it rests.
    pub(super) fn reading<T>(&mut self, agent: &Agent, work: impl FnOnce(&mut Self) -> T) -> T {
        let asking = place(&agent.process_key).map(|_| Asking {
            id: agent.id.clone(),
            conversation: agent.conversation_key.clone(),
            process: agent.process_key.clone(),
        });
        let outer = std::mem::replace(&mut self.silent.asking, asking);
        let done = work(self);
        self.silent.asking = outer;
        done
    }

    /// The owner acts in the chat `destination`: whom it is with is asked again at once.
    pub(super) fn asked_by_owner(&mut self, destination: &super::Destination) {
        for topic in &self.state.topics {
            if topic.destination.as_ref() == Some(destination)
                && let Some(place) = place(&topic.process_key)
            {
                self.silent.asked_again(&topic.process_key, &place);
            }
        }
    }
}
