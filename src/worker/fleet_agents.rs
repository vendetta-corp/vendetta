//! Live agents between this worker and its coordinator, as they change
//! (`vendetta_base::link::agents`): a thread per link that tells its own, and
//! its copy of each other worker's, which its listings read. While the
//! coordinator has not said who is linked nobody's are known, which is an
//! error, never an empty list.

use super::fleet::{Hooks, Listed, Unanswered, delivered};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};
use vendetta_base::link::{
    Link,
    agents::{self, Copy, Lister, PROTOCOL, Teller, Told, Took},
    wire::{Line, Own},
};
use vendetta_protocol::Event;
use vendetta_protocol_rt::Client;

/// How long this worker has for its own list.
const LISTING_TIME: Duration = Duration::from_secs(10);
/// When a list that could not be read is read again.
const RETRY: Duration = Duration::from_secs(1);

const UNTOLD: &str = "the coordinator has not said yet which workers are linked";
const OLD: &str =
    "the coordinator needs the update: it runs another build, which tells no agents here";

struct Other {
    name: String,
    why: Option<String>,
    list: Copy,
}

vendetta_instance::instance_local! {
    /// Every other linked worker by its id, or why that is not known.
    static OTHERS: Mutex<Result<BTreeMap<String, Other>, &'static str>> = Mutex::new(Err(UNTOLD));
}

/// Tells this worker's own list on one link, until dropped.
pub(super) struct Telling {
    wake: Option<SyncSender<Wake>>,
}

pub(crate) enum Wake {
    /// It may have changed.
    Look,
    /// The whole list is asked for.
    Whole,
}

impl Telling {
    /// Starts on `link`, which speaks `protocol`. Nothing is known of the
    /// others from here until the coordinator says it.
    pub(super) fn start(link: &Arc<Link>, hooks: &Arc<Hooks>, protocol: u32) -> Result<Self> {
        let old = protocol < PROTOCOL;
        *OTHERS.lock().unwrap() = Err(if old { OLD } else { UNTOLD });
        if old {
            return Ok(Self { wake: None });
        }
        let (wake, woken) = mpsc::sync_channel(8);
        let (link, hooks) = (link.clone(), hooks.clone());
        let mut client = None;
        let mut list = move || -> Result<Value> {
            if client.as_ref().is_none_or(Client::closed) {
                client = Some(Client::over((hooks.connect)()?, "coordinator-link")?);
            }
            let answer =
                (client.as_ref().unwrap()).call_timeout("list_agents", json!({}), LISTING_TIME);
            if answer.is_err() {
                client = None;
            }
            answer
        };
        vendetta_instance::Builder::new()
            .name("fleet agents".into())
            .spawn(move || tell(&link, &woken, &mut list))?;
        Ok(Self { wake: Some(wake) })
    }

    /// This worker's agents changed.
    pub(super) fn changed(&self) {
        self.wake(Wake::Look);
    }

    /// The coordinator asks for the whole list.
    pub(super) fn again(&self) {
        self.wake(Wake::Whole);
    }

    fn wake(&self, wake: Wake) {
        if let Some(sender) = &self.wake {
            // Full, it is awake already.
            let _ = sender.try_send(wake);
        }
    }
}

impl Drop for Telling {
    fn drop(&mut self) {
        *OTHERS.lock().unwrap() = Err(UNTOLD);
    }
}

/// Sends what is new in `list` over `link` until it ends: the first change
/// at once, those that follow it gathered.
pub(crate) fn tell(link: &Link, woken: &Receiver<Wake>, list: &mut dyn FnMut() -> Result<Value>) {
    let (gather, look, sum_every) = (agents::gather(), agents::look(), agents::sum_every());
    let mut teller = Teller::default();
    let mut summed = Instant::now();
    let mut failing = false;
    loop {
        let looked = Instant::now();
        let mut due = looked + look;
        match list() {
            Ok(answer) => {
                failing = false;
                let sum = summed.elapsed() >= sum_every;
                if sum {
                    summed = Instant::now();
                }
                if let Some(told) = teller.line(&answer["agents"], sum)
                    && link.send(&Line::Other(Own::Agents(told))).is_err()
                {
                    return;
                }
            }
            Err(error) => {
                if !std::mem::replace(&mut failing, true) {
                    eprintln!("Coordinator link: this worker's agents: {error:#}");
                }
                due = looked + RETRY.min(look);
            }
        }
        if link.closed() {
            return;
        }
        loop {
            match woken.recv_timeout(due.saturating_duration_since(Instant::now())) {
                Ok(Wake::Look) => due = due.min(looked + gather),
                Ok(Wake::Whole) => {
                    teller.again();
                    due = Instant::now();
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

/// The coordinator said which other workers are linked.
pub(super) fn from(hooks: &Hooks, workers: Vec<Lister>) {
    {
        let mut others = OTHERS.lock().unwrap();
        let mut known = std::mem::replace(&mut *others, Err(UNTOLD)).unwrap_or_default();
        *others = Ok(workers
            .into_iter()
            .map(|Lister { id, name, why }| {
                let kept = known.remove(&id).filter(|_| why.is_none());
                let list = kept.map(|other| other.list).unwrap_or_default();
                (id, Other { name, why, list })
            })
            .collect());
    }
    delivered(hooks, Event::Agents);
}

/// The coordinator told a line of another worker's list.
pub(super) fn told(link: &Link, hooks: &Hooks, line: &Told) {
    let took = {
        let mut others = OTHERS.lock().unwrap();
        let Some((id, other)) = (others.as_mut().ok())
            .zip(line.worker.as_ref())
            .and_then(|(others, id)| Some((id, others.get_mut(id)?)))
        else {
            return;
        };
        let took = other.list.take(line);
        if let Took::Again(why) = took {
            eprintln!(
                "Coordinator link: {}'s agent list is asked for again: {why}",
                other.name
            );
            let worker = Some(id.clone());
            let _ = link.send(&Line::Other(Own::AgentsAgain { worker }));
        }
        took
    };
    if matches!(took, Took::Changed | Took::TooMuch) {
        delivered(hooks, Event::Agents);
    }
}

/// Every other linked worker's agents, as `list_agents` answers them, and
/// those whose list is not here.
pub(super) fn listed() -> Result<Listed> {
    let others = OTHERS.lock().unwrap();
    let others = match &*others {
        Ok(others) => others,
        Err(why) => bail!("{why}"),
    };
    let (mut answered, mut unanswered) = (Vec::new(), Vec::new());
    for (id, other) in others {
        let entries = other.list.entries();
        let Some(entries) = entries.filter(|_| other.why.is_none()) else {
            let why = other.why.clone();
            unanswered.push(Unanswered {
                id: id.clone(),
                name: other.name.clone(),
                why: why.unwrap_or_else(|| "It has not listed its agents yet".into()),
                linked: true,
            });
            continue;
        };
        let agents: Vec<Value> = entries
            .map(|entry| {
                let mut entry = entry.clone();
                // Replaced by each connection's own handle.
                entry.insert("id".into(), json!(""));
                Value::Object(entry)
            })
            .collect();
        answered.push((id.clone(), other.name.clone(), json!({"agents": agents})));
    }
    Ok((answered, unanswered))
}

/// Another worker deleted its agent `key`: not listed here any more, before
/// that worker says so.
pub(super) fn deleted(key: &str) {
    if let Ok(others) = &mut *OTHERS.lock().unwrap() {
        let named = |entry: &agents::Entry, field: &str| {
            entry.get(field).and_then(Value::as_str) == Some(key)
        };
        for other in others.values_mut() {
            (other.list)
                .leave_out(|entry| named(entry, "conversation_key") || named(entry, "process_key"));
        }
    }
}

/// The number of the last line heard of worker `id`'s list.
#[cfg(test)]
pub(crate) fn heard(id: &str) -> Option<u64> {
    let others = OTHERS.lock().unwrap();
    others.as_ref().ok()?.get(id)?.list.seq()
}
