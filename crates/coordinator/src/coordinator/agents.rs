//! Each linked worker's live agents, as it tells them ([`link::agents`]),
//! passed on to the owner's other workers, their keys wrapped as its. A line
//! goes on with the number it came with, so a worker that links gets each
//! list whole and then the same lines as the rest. Everything is sent under
//! one lock, in one order for all; sending only queues.

use super::{
    Line, Own,
    link::{
        Link,
        agents::{self, Copy, Lister, PROTOCOL, Told, Took},
    },
    registry::Registry,
    route::WRAPPING,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

/// Why a worker of another build has no list here.
const OLD: &str = "It needs the update: it runs another build than the coordinator";
const TOO_MUCH: &str = "It lists more agents than the coordinator keeps";

struct Linked {
    name: String,
    link: Arc<Link>,
    list: Copy,
    /// Why it has no list; it is told none either when it is [`OLD`].
    why: Option<&'static str>,
    /// Asking it for its whole list again was logged on this link.
    logged: bool,
}

pub(super) struct Agents {
    registry: Arc<Registry>,
    linked: Mutex<BTreeMap<String, Linked>>,
}

impl Agents {
    pub(super) fn new(registry: Arc<Registry>) -> Self {
        Self {
            registry,
            linked: Mutex::default(),
        }
    }

    /// Whether worker `id` hears of others' agents: not one on a host another
    /// made, nor one that does not know these lines.
    fn hears(&self, id: &str, worker: &Linked) -> bool {
        worker.why != Some(OLD) && self.registry.is_owner_worker(id)
    }

    /// Worker `id` linked: it is told every other's list, and they of it.
    pub(super) fn linked(&self, id: &str, name: &str, link: &Arc<Link>, protocol: u32) {
        let mut linked = self.linked.lock().unwrap();
        let worker = Linked {
            name: name.to_owned(),
            link: link.clone(),
            list: Copy::default(),
            why: (protocol < PROTOCOL).then_some(OLD),
            logged: false,
        };
        let hears = self.hears(id, &worker);
        let old = worker.why.is_some();
        linked.insert(id.to_owned(), worker);
        self.from(&linked);
        if hears {
            for (other, worker) in linked.iter().filter(|(other, _)| *other != id) {
                if let Some(whole) = worker.list.whole() {
                    send(link, wrapped(other, whole));
                }
            }
        } else if !old {
            // One on a host another made is told that no other is there.
            send(link, Own::AgentsFrom { workers: vec![] });
        }
    }

    /// Worker `id`'s `link` ended, unless a newer one replaced it.
    pub(super) fn left(&self, id: &str, link: &Arc<Link>) {
        let mut linked = self.linked.lock().unwrap();
        if linked
            .get(id)
            .is_some_and(|worker| Arc::ptr_eq(&worker.link, link))
        {
            linked.remove(id);
            self.from(&linked);
        }
    }

    /// Tells each worker which others are linked.
    fn from(&self, linked: &BTreeMap<String, Linked>) {
        for (id, worker) in linked {
            if !self.hears(id, worker) {
                continue;
            }
            let others = linked.iter().filter(|(other, _)| *other != id);
            let workers = others
                .map(|(id, worker)| Lister {
                    id: id.clone(),
                    name: worker.name.clone(),
                    why: worker.why.map(str::to_owned),
                })
                .collect();
            send(&worker.link, Own::AgentsFrom { workers });
        }
    }

    /// Worker `id` told its list, or what changed in it.
    pub(super) fn told(&self, id: &str, link: &Arc<Link>, told: Told) {
        let mut linked = self.linked.lock().unwrap();
        let Some(worker) = linked
            .get_mut(id)
            .filter(|worker| Arc::ptr_eq(&worker.link, link) && worker.why != Some(OLD))
        else {
            return;
        };
        match worker.list.take(&told) {
            Took::Changed | Took::Same => {}
            Took::Waiting => return,
            Took::Again(why) => {
                if !std::mem::replace(&mut worker.logged, true) {
                    eprintln!(
                        "Coordinator: {}'s agent list is asked for again: {why}",
                        worker.name
                    );
                }
                send(link, Own::AgentsAgain { worker: None });
                return;
            }
            Took::TooMuch => {
                if worker.why.replace(TOO_MUCH).is_none() {
                    eprintln!("Coordinator: {}: {TOO_MUCH}", worker.name);
                    self.from(&linked);
                }
                return;
            }
        }
        // Short enough again.
        if worker.why.take().is_some() {
            self.from(&linked);
        }
        let mut own = wrapped(id, told);
        if let Own::Agents(told) = &mut own
            && told.sum.is_some()
        {
            // The others keep it wrapped, which sums to something else.
            told.sum = linked[id].list.whole().map(|mut whole| {
                wrap(id, &mut whole);
                agents::sum(whole.changed.iter().map(|(number, entry)| (number, entry)))
            });
        }
        for (other, worker) in &*linked {
            if other != id && self.hears(other, worker) {
                send(&worker.link, own.clone());
            }
        }
    }

    /// Worker `id` asks for `worker`'s whole list again.
    pub(super) fn again(&self, id: &str, worker: Option<&str>) {
        let linked = self.linked.lock().unwrap();
        let of = worker.and_then(|worker| Some((worker, linked.get(worker)?.list.whole()?)));
        if let (Some(asking), Some((worker, whole))) = (linked.get(id), of)
            && self.hears(id, asking)
        {
            send(&asking.link, wrapped(worker, whole));
        }
    }
}

/// `told` as the others read it: worker `id`'s, its keys wrapped.
fn wrapped(id: &str, mut told: Told) -> Own {
    wrap(id, &mut told);
    told.worker = Some(id.to_owned());
    Own::Agents(told)
}

fn wrap(id: &str, told: &mut Told) {
    for (_, entry) in &mut told.changed {
        let mut whole = Value::Object(std::mem::take(entry));
        WRAPPING.wrap_answer(id, "list_agents", &mut whole);
        if let Value::Object(whole) = whole {
            *entry = whole;
        }
    }
}

/// A link that stopped reading ends by itself, and its worker links again.
fn send(link: &Arc<Link>, own: Own) {
    let _ = link.send(&Line::Other(own));
}
