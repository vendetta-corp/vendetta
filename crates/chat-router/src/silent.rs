//! Other places, another worker, sandbox or person, that leave the tick's reads unanswered. The
//! router has one thread for every chat, so one that hangs is asked nothing more by the tick
//! until it shows itself again: a thread beside the router's asks it on, and the first answer, or
//! anything else that comes from it, ends its rest at once. Only what a tick reads by itself
//! waits so: what the owner sends or opens is always asked.
//!
//! A transcript or a file may take long to arrive, and holds up every other answer of its place
//! meanwhile. So the tick only asks for one where it heard from just now, if need be by a small
//! question first, and then gives it its time. One that did not arrive, from a place that is
//! there, rests alone for a while: the agent's other reads go on.

use super::{Agent, Router, is_observation};
use crate::backend::{Backend, CALL, Whom, asks, place};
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
/// `VENDETTA_TEST_ROUTER_READ_MS` in a test.
const SLOW: Duration = Duration::from_secs(5);
/// A place heard from so lately is not asked whether it is there before a slow read.
const HEARD: Duration = Duration::from_secs(5);
/// What may take long to arrive, however well its place answers.
const TRANSCRIPTS: &[&str] = &[
    "prepare_agent_messages",
    "read_agent_history",
    "read_agent_messages",
];
/// How long the transcript of an agent rests that did not arrive: twice as long each time it
/// does not, up to [`LATE_MOST`].
const LATE: Duration = Duration::from_secs(60);
const LATE_MOST: Duration = Duration::from_secs(4 * 60);
/// How long the thread beside waits before it asks again. `VENDETTA_TEST_ROUTER_ASK_MS` in a test.
fn pause() -> Duration {
    crate::timer("ROUTER_ASK", Duration::from_secs(1))
}

/// The agent elsewhere whose reads the tick makes now.
struct Asking {
    id: String,
    whom: Whom,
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

/// A transcript that did not arrive: when it is asked for again, and how long it rested.
pub(super) struct Late {
    pub(super) until: Instant,
    pub(super) rest: Duration,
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
    /// By process.
    pub(super) late: HashMap<String, Late>,
}

impl Default for Silent {
    fn default() -> Self {
        Self {
            slow: crate::timer("ROUTER_READ", SLOW),
            lately: HEARD,
            asking: None,
            agents: HashMap::new(),
            places: HashMap::new(),
            heard: HashMap::new(),
            late: HashMap::new(),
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
            self.agents.remove(process);
            self.places.remove(&place);
            self.heard.insert(place, Instant::now());
        }
    }

    /// As if no place was heard from for long.
    #[cfg(test)]
    pub(super) fn forget(&mut self) {
        self.heard.clear();
    }

    fn is_late(&self, process: &str) -> bool {
        let late = self.late.get(process);
        late.is_some_and(|late| Instant::now() < late.until)
    }

    /// The transcript of `process` did not arrive.
    fn did_not_arrive(&mut self, process: String) {
        self.late
            .retain(|_, late| late.until.elapsed() < LATE_MOST * 2);
        let before = self.late.get(&process);
        let rest = before.map_or(LATE, |late| (late.rest * 2).min(LATE_MOST));
        let until = Instant::now() + rest;
        self.late.insert(process, Late { until, rest });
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
        let whom = self.whom(&args);
        let Some((whom, place)) = whom.filter(|(whom, _)| asks(&whom.process, name)) else {
            return self.control.call_within(name, args, timeout);
        };
        let process = whom.process.clone();
        if reads && self.silent.rests(&process, &place) {
            return Err(vendetta_protocol_rt::Uncertain(
                "Its worker left a read unanswered, and is asked again once it answers".into(),
            )
            .into());
        }
        let ticks = reads && self.silent.asking.is_some();
        let transcript = TRANSCRIPTS.contains(&name);
        if ticks && transcript && self.silent.is_late(&process) {
            return Err(vendetta_protocol_rt::Uncertain(
                "Its transcript did not arrive in time, and is asked for again later".into(),
            )
            .into());
        }
        if ticks && !STATE_READS.contains(&name) && !self.silent.heard_lately(&place) {
            let (small, args) = whom.there();
            if let Err(error) = self.heard(small, args, timeout)
                && unanswered(&error)
            {
                return Err(error);
            }
        }
        let small = STATE_READS.contains(&name).then(|| args.clone());
        let since = Instant::now();
        let answer = self.control.call_within(name, args, timeout);
        let hung = answer.as_ref().is_err_and(unanswered) && since.elapsed() >= self.silent.slow;
        if answers(&answer) {
            self.silent.alive(&process);
            if transcript {
                self.silent.late.remove(&process);
            }
        } else if hung && let Some(args) = small {
            self.silenced(whom, place, (name, args));
        } else if hung && ticks && transcript {
            // All of its place rests where it does not answer this either.
            let (there, args) = whom.there();
            if answers(&self.heard(there, args, timeout)) {
                self.silent.did_not_arrive(process);
            }
        }
        answer
    }

    /// `whom` left a small read unanswered: it rests until that is answered, and all of its
    /// place until that says that it is there.
    fn silenced(&mut self, whom: Whom, place: String, read: (&str, Value)) {
        let rest = |question| {
            let inbox = self.observed.inbox().cloned();
            rest(&self.control, inbox, self.silent.slow, question)
        };
        let there = whom.there();
        let alone = (read.0 != there.0).then(|| rest(read));
        let whole = rest(there);
        self.silent.places.insert(place, whole);
        let alone = alone.map(|rest| (whom.process, rest));
        self.silent.agents.extend(alone);
    }

    /// Whom a call with `args` is about, and its place, unless it is on this worker.
    fn whom(&self, args: &Value) -> Option<(Whom, String)> {
        let named = |field: &str| args[field].as_str();
        let (id, conversation) = (named("id"), named("conversation_key").or(named("agent")));
        let is = |its: &str, of: &str| Some(its) == id || Some(of) == conversation;
        let whom = if let Some(process) = named("process_key") {
            Whom::from((conversation.unwrap_or(process), process))
        } else if let Some(asking) = &self.silent.asking
            && is(&asking.id, &asking.whom.conversation)
        {
            asking.whom.clone()
        } else {
            let mut known = self.handles.values();
            let agent = known.find(|agent| is(&agent.id, &agent.conversation_key))?;
            Whom::from((agent.conversation_key.as_str(), agent.process_key.as_str()))
        };
        let place = whom.place()?;
        Some((whom, place))
    }

    /// Does `work`, the tick's reads of `agent`, leaving it alone while it rests.
    pub(super) fn reading<T>(&mut self, agent: &Agent, work: impl FnOnce(&mut Self) -> T) -> T {
        let asking = place(&agent.process_key).map(|_| Asking {
            id: agent.id.clone(),
            whom: Whom::from((agent.conversation_key.as_str(), agent.process_key.as_str())),
        });
        let outer = std::mem::replace(&mut self.silent.asking, asking);
        let done = work(self);
        self.silent.asking = outer;
        done
    }

    /// The owner acts in the chat `destination`: its agent's transcript is asked for at once.
    pub(super) fn asked_by_owner(&mut self, destination: &super::Destination) {
        for topic in &self.state.topics {
            if topic.destination.as_ref() == Some(destination) {
                self.silent.late.remove(&topic.process_key);
            }
        }
    }
}
