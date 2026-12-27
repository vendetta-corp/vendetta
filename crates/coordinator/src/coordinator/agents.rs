//! Each linked worker's live agents, as it tells them ([`link::agents`]): a
//! worker that asks for the fleet's is answered from here, and hears of a
//! change only when a list did change. The list of one whose link ended stays,
//! with the time it was last right.

use super::{
    Line, Own,
    link::{
        Link,
        agents::{Copy, Entry, PROTOCOL, Told, Took},
    },
    now_ms,
};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

struct Worker {
    /// None once it ended.
    link: Option<Arc<Link>>,
    list: Copy,
    /// When `list` was last right, unless it is now or never was.
    until_ms: Option<i64>,
    /// Why it has no list.
    why: Option<&'static str>,
    /// Asking it for its whole list again was logged on this link.
    logged: bool,
}

/// A worker's agents as it last told them, each as [`Agents::listed`] has it.
pub struct Last {
    pub agents: Vec<Value>,
    /// When they were last right, unless they are now.
    pub until_ms: Option<i64>,
}

/// By worker id.
#[derive(Default)]
pub(super) struct Agents(Mutex<HashMap<String, Worker>>);

impl Agents {
    /// Worker `id` linked, speaking `protocol`: its list comes.
    pub(super) fn linked(&self, id: &str, link: &Arc<Link>, protocol: u32) {
        let old = "it needs the update: its Vendetta is older than the coordinator's";
        let mut workers = self.0.lock().unwrap();
        let known = workers.remove(id);
        // One whose link this replaces was right until now.
        let until_ms = known.as_ref().and_then(Worker::ended_ms);
        let mut list = known.map(|known| known.list).unwrap_or_default();
        list.linked_again();
        let worker = Worker {
            link: Some(link.clone()),
            list,
            until_ms,
            why: (protocol < PROTOCOL).then_some(old),
            logged: false,
        };
        workers.insert(id.to_owned(), worker);
    }

    /// Worker `id`'s `link` ended, unless a newer one replaced it. Its list
    /// stays while it is `enrolled`.
    pub(super) fn left(&self, id: &str, link: &Arc<Link>, enrolled: bool) {
        let mut workers = self.0.lock().unwrap();
        let Some(worker) = workers.get_mut(id).filter(|worker| worker.has(link)) else {
            return;
        };
        worker.link = None;
        worker.until_ms = worker.ended_ms();
        if !enrolled {
            workers.remove(id);
        }
    }

    /// Worker `id` is no longer enrolled.
    pub(super) fn forget(&self, id: &str) {
        self.0.lock().unwrap().remove(id);
    }

    /// Worker `id` told its list, or what changed in it: whether it is another
    /// now.
    pub(super) fn told(&self, id: &str, name: &str, link: &Arc<Link>, told: Told) -> bool {
        let mut workers = self.0.lock().unwrap();
        let Some(worker) = workers.get_mut(id).filter(|worker| worker.has(link)) else {
            return false;
        };
        match worker.list.take(told) {
            Took::Changed => (worker.why, worker.until_ms) = (None, None),
            Took::Same | Took::Waiting => return false,
            Took::Again(why) => {
                if !std::mem::replace(&mut worker.logged, true) {
                    eprintln!("Coordinator: {name}'s agent list is asked for again: {why}");
                }
                // A link that stopped reading ends by itself.
                let _ = link.send(&Line::Other(Own::AgentsAgain {}));
                return false;
            }
            Took::TooMuch => {
                let why = "it lists more agents than the coordinator keeps";
                if worker.why.replace(why).is_some() {
                    return false;
                }
                eprintln!("Coordinator: {name}: {why}");
            }
        }
        true
    }

    /// Worker `id`'s agents, as its `list_agents` answers them, but for their
    /// `id`s: a handle is its own connection's.
    pub(super) fn listed(&self, id: &str) -> Result<Value> {
        let workers = self.0.lock().unwrap();
        let worker = workers.get(id).filter(|worker| worker.link.is_some());
        let worker = worker.context("it is not linked now")?;
        if let Some(why) = worker.why {
            bail!("{why}");
        }
        let entries = worker.list.entries();
        let entries = entries.context("it has not listed its agents yet")?;
        Ok(json!({"agents": answered(entries)}))
    }

    /// Worker `id`'s agents as it last told them, linked or not; none when it
    /// never did.
    pub(super) fn last(&self, id: &str) -> Option<Last> {
        let workers = self.0.lock().unwrap();
        let worker = workers.get(id)?;
        let told = worker.until_ms.is_some() || worker.list.entries().is_some();
        told.then(|| Last {
            agents: answered(worker.list.last()),
            until_ms: worker.until_ms,
        })
    }
}

impl Worker {
    /// When its list was last right, its link ending now.
    fn ended_ms(&self) -> Option<i64> {
        let right = self.until_ms.is_none() && self.list.entries().is_some();
        right.then(now_ms).or(self.until_ms)
    }

    fn has(&self, link: &Arc<Link>) -> bool {
        (self.link.as_ref()).is_some_and(|own| Arc::ptr_eq(own, link))
    }
}

fn answered<'a>(entries: impl Iterator<Item = &'a Entry>) -> Vec<Value> {
    entries
        .map(|entry| {
            let mut entry = entry.clone();
            entry.insert("id".into(), json!(""));
            Value::Object(entry)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_base::link::agents::Teller;

    fn link() -> Arc<Link> {
        let accept = Box::new(|| bail!("Nothing asks here"));
        Link::new(vendetta_link::Side::Listener, accept, Box::new(|_| ())).0
    }

    #[test]
    fn a_list_outlives_its_link_with_the_time_until_the_next_whole_one() {
        let agents = Agents::default();
        let titles = || {
            let last = agents.last("lab")?;
            let titles = last.agents.iter().map(|agent| agent["title"].clone());
            Some((titles.collect::<Vec<_>>(), last.until_ms))
        };
        let list = |title: &str| json!([{"process_key": "p", "title": title}]);
        let (first, mut teller) = (link(), Teller::default());
        agents.linked("lab", &first, PROTOCOL);
        assert_eq!(titles(), None, "it told none yet");
        assert!(agents.told(
            "lab",
            "lab",
            &first,
            teller.line(&list("1"), false).unwrap()
        ));
        assert_eq!(titles(), Some((vec![json!("1")], None)));
        let before = now_ms();
        agents.left("lab", &first, true);
        let (kept, until) = titles().unwrap();
        assert_eq!(kept, ["1"]);
        assert!((before..=now_ms()).contains(&until.unwrap()));
        assert!(agents.listed("lab").is_err(), "it is not linked");

        // Linked again it is as it was, until its whole list came.
        let (next, mut teller) = (link(), Teller::default());
        agents.linked("lab", &next, PROTOCOL);
        assert_eq!(titles(), Some((vec![json!("1")], until)));
        assert!(agents.listed("lab").is_err(), "it told none on this link");
        agents.left("lab", &first, true);
        assert!(agents.told("lab", "lab", &next, teller.line(&json!([]), false).unwrap()));
        assert_eq!(titles(), Some((vec![], None)));
        agents.left("lab", &next, true);
        assert!(titles().unwrap().1.is_some(), "it had none");

        // One no longer enrolled has none, whichever goes first.
        agents.forget("lab");
        assert_eq!(titles(), None);
        agents.linked("lab", &next, PROTOCOL);
        agents.told(
            "lab",
            "lab",
            &next,
            Teller::default().line(&list("2"), false).unwrap(),
        );
        agents.left("lab", &next, false);
        assert_eq!(titles(), None);
    }
}
