//! Each linked worker's live agents, as it tells them ([`link::agents`]): a
//! worker that asks for the fleet's is answered from here, and hears of a
//! change only when a list did change.

use super::{
    Line, Own,
    link::{
        Link,
        agents::{Copy, PROTOCOL, Told, Took},
    },
};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

struct Linked {
    link: Arc<Link>,
    list: Copy,
    /// Why it has no list.
    why: Option<&'static str>,
    /// Asking it for its whole list again was logged on this link.
    logged: bool,
}

/// By worker id.
#[derive(Default)]
pub(super) struct Agents(Mutex<HashMap<String, Linked>>);

impl Agents {
    /// Worker `id` linked, speaking `protocol`: its list comes.
    pub(super) fn linked(&self, id: &str, link: &Arc<Link>, protocol: u32) {
        let old = "it needs the update: its Vendetta is older than the coordinator's";
        let worker = Linked {
            link: link.clone(),
            list: Copy::default(),
            why: (protocol < PROTOCOL).then_some(old),
            logged: false,
        };
        self.0.lock().unwrap().insert(id.to_owned(), worker);
    }

    /// Worker `id`'s `link` ended, unless a newer one replaced it.
    pub(super) fn left(&self, id: &str, link: &Arc<Link>) {
        let mut linked = self.0.lock().unwrap();
        if (linked.get(id)).is_some_and(|worker| Arc::ptr_eq(&worker.link, link)) {
            linked.remove(id);
        }
    }

    /// Worker `id` told its list, or what changed in it: whether it is another
    /// now.
    pub(super) fn told(&self, id: &str, name: &str, link: &Arc<Link>, told: Told) -> bool {
        let mut linked = self.0.lock().unwrap();
        let worker = linked.get_mut(id);
        let Some(worker) = worker.filter(|worker| Arc::ptr_eq(&worker.link, link)) else {
            return false;
        };
        match worker.list.take(told) {
            Took::Changed => worker.why = None,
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
        let linked = self.0.lock().unwrap();
        let worker = linked.get(id).context("it is not linked now")?;
        if let Some(why) = worker.why {
            bail!("{why}");
        }
        let entries = worker.list.entries();
        let entries = entries.context("it has not listed its agents yet")?;
        let agents: Vec<Value> = entries
            .map(|entry| {
                let mut entry = entry.clone();
                entry.insert("id".into(), json!(""));
                Value::Object(entry)
            })
            .collect();
        Ok(json!({"agents": agents}))
    }
}
