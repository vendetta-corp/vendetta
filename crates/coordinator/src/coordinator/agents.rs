//! Each linked worker's live agents, as it tells them ([`link::agents`]): a
//! worker that asks for the fleet's is answered from here, and hears of a
//! change only when a list did change. The list of one whose link ended stays,
//! with the time it was last right.

use super::{
    Line, Own,
    link::{
        Link,
        agents::{Copy, Entry, MOST_BYTES, Told, Took, quiet_after},
    },
    now_ms,
};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

/// The most bytes kept of the agents of a host that is not the owner's own.
const CONTAINED: usize = 1024 * 1024;

struct Worker {
    /// None once it ended.
    link: Option<Arc<Link>>,
    list: Copy,
    /// When `list` was last right, unless it is now or never was.
    until_ms: Option<i64>,
    /// When its last line was taken, or its link came.
    heard: (Instant, i64),
    /// None was for long: `list` may be wrong, though the link is up.
    quiet: bool,
    /// Processes of what it answered that it deleted, while `list` still has
    /// them.
    deleted: Vec<String>,
    /// Why it has no list.
    why: Option<&'static str>,
    /// What was told since its list changed last is not of people's agents alone.
    news: bool,
    /// Asking it for its whole list again was logged on this link.
    logged: bool,
}

/// A worker's agents as it last told them, each as [`Agents::listed`] has it.
pub struct Last {
    pub agents: Vec<Value>,
    /// When they were last right, unless they are now.
    pub until_ms: Option<i64>,
}

/// Whom what a worker told of its agents is news for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum News {
    Nobody,
    /// The coordinator's app alone: only people's agents changed.
    App,
    Everyone,
}

/// By worker id.
#[derive(Default)]
pub(super) struct Agents(
    Mutex<HashMap<String, Worker>>,
    /// A list was told, or a link came or ended ([`Agents::wait`]).
    Condvar,
);

impl Agents {
    /// Worker `id` linked: its list comes.
    pub(super) fn linked(&self, id: &str, link: &Arc<Link>) {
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
            heard: (Instant::now(), now_ms()),
            quiet: false,
            deleted: Vec::new(),
            why: None,
            news: false,
            logged: false,
        };
        workers.insert(id.to_owned(), worker);
        self.1.notify_all();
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
        self.1.notify_all();
    }

    /// The processes worker `id` lists now in the conversation `key` names, by
    /// its own key or a process's: those a deletion asked for next ends.
    pub(super) fn processes(&self, id: &str, key: &str) -> Vec<String> {
        let workers = self.0.lock().unwrap();
        let Some(list) = workers.get(id).map(|worker| &worker.list) else {
            return Vec::new();
        };
        let named: Vec<_> = list.last().filter(|entry| is(entry, key)).collect();
        let its = |entry: &&Entry| {
            let conversation = entry.get("conversation_key");
            is(entry, key)
                || conversation.is_some()
                    && (named.iter()).any(|named| named.get("conversation_key") == conversation)
        };
        let its = list.last().filter(its).filter_map(process);
        its.map(str::to_owned).collect()
    }

    /// Worker `id` answered that it deleted the conversation `processes` ran
    /// when it was asked, which its list may say only after: whoever asked
    /// reads the list next. One that runs it again since is listed.
    pub(super) fn deleted(&self, id: &str, processes: Vec<String>) {
        if let Some(worker) = self.0.lock().unwrap().get_mut(id) {
            worker.deleted.extend(processes);
            worker.drop_told();
        }
    }

    /// The workers whose lists are no longer taken as right as of now: their
    /// links are up, but nothing was told on them for long, as by one that
    /// cannot read its own list.
    pub(super) fn quieted(&self) -> Vec<String> {
        let after = quiet_after();
        let mut quieted = Vec::new();
        for (id, worker) in self.0.lock().unwrap().iter_mut() {
            let right = worker.link.is_some() && worker.list.entries().is_some();
            if right && !worker.quiet && worker.heard.0.elapsed() >= after {
                worker.quiet = true;
                worker.until_ms = Some(worker.heard.1);
                quieted.push(id.clone());
            }
        }
        quieted
    }

    /// Worker `id` is no longer enrolled.
    pub(super) fn forget(&self, id: &str) {
        self.0.lock().unwrap().remove(id);
        self.1.notify_all();
    }

    /// Waits up to `most` while the list of a linked worker `of` takes is on its
    /// way: for an action that decides by it, right after a link.
    pub(super) fn wait(&self, most: Duration, of: impl Fn(&str) -> bool) {
        let comes = |(id, worker): (&String, &Worker)| {
            let told = worker.why.is_some() || worker.quiet || worker.list.entries().is_some();
            worker.link.is_some() && !told && of(id)
        };
        let coming = |workers: &mut HashMap<String, Worker>| workers.iter().any(comes);
        let workers = self.0.lock().unwrap();
        drop(self.1.wait_timeout_while(workers, most, coming).unwrap());
    }

    /// Worker `id`, one of the `owners`' or on a host one made, told its list,
    /// or what changed in it: whom that is news for.
    pub(super) fn told(
        &self,
        id: &str,
        name: &str,
        link: &Arc<Link>,
        told: Told,
        owners: bool,
    ) -> News {
        let mut workers = self.0.lock().unwrap();
        let Some(worker) = workers.get_mut(id).filter(|worker| worker.has(link)) else {
            return News::Nobody;
        };
        let others = |number: &u32| {
            worker
                .list
                .entry(*number)
                .is_some_and(|entry| !persons(entry))
        };
        worker.news |= told.whole
            || told.changed.iter().any(|(_, entry)| !persons(entry))
            || told.gone.iter().any(others);
        let most = if owners { MOST_BYTES } else { CONTAINED };
        let took = worker.list.take_within(told, most);
        worker.drop_told();
        self.1.notify_all();
        let mut back = false;
        if matches!(took, Took::Changed | Took::Same) {
            worker.heard = (Instant::now(), now_ms());
            back = std::mem::take(&mut worker.quiet);
        }
        match took {
            Took::Changed => {
                let news = std::mem::take(&mut worker.news);
                let right = worker.until_ms.take().is_none();
                if worker.why.take().is_none() && right && !news {
                    return News::App;
                }
            }
            Took::Same if back => worker.until_ms = None,
            Took::Same | Took::Waiting => return News::Nobody,
            Took::Again(why) => {
                if !std::mem::replace(&mut worker.logged, true) {
                    eprintln!("Coordinator: {name}'s agent list is asked for again: {why}");
                }
                // A link that stopped reading ends by itself.
                let _ = link.send(&Line::Other(Own::AgentsAgain {}));
                return News::Nobody;
            }
            Took::TooMuch => {
                let why = "it lists more agents than the coordinator keeps";
                if worker.why.replace(why).is_some() {
                    return News::Nobody;
                }
                eprintln!("Coordinator: {name}: {why}");
            }
        }
        News::Everyone
    }

    /// Worker `id`'s agents for another worker, as its `list_agents` answers
    /// them, but for their `id`s: a handle is its own connection's. Those of
    /// people who share with it are for the coordinator's own app alone.
    pub(super) fn listed(&self, id: &str) -> Result<Value> {
        let workers = self.0.lock().unwrap();
        let worker = workers.get(id).filter(|worker| worker.link.is_some());
        let worker = worker.context("it is not linked now")?;
        if let Some(why) = worker.why {
            bail!("{why}");
        }
        if worker.quiet {
            bail!("it told nothing of its agents for minutes: it may not be able to read them");
        }
        let entries = worker.list.entries();
        let entries = entries.context("it has not listed its agents yet")?;
        let entries = entries.filter(|entry| !persons(entry));
        Ok(json!({"agents": worker.answered(entries)}))
    }

    /// Worker `id`'s agents as it last told them, linked or not; none when it
    /// never did.
    pub(super) fn last(&self, id: &str) -> Option<Last> {
        let workers = self.0.lock().unwrap();
        let worker = workers.get(id)?;
        let told = worker.until_ms.is_some() || worker.list.entries().is_some();
        told.then(|| Last {
            agents: worker.answered(worker.list.last()),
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

    /// Forgets the deleted that its list no longer has.
    fn drop_told(&mut self) {
        let Self { list, deleted, .. } = self;
        deleted.retain(|gone| list.last().any(|entry| process(entry) == Some(gone)));
    }

    fn answered<'a>(&self, entries: impl Iterator<Item = &'a Entry>) -> Vec<Value> {
        entries
            .filter(|entry| !self.deleted.iter().any(|gone| process(entry) == Some(gone)))
            .map(|entry| {
                let mut entry = entry.clone();
                entry.insert("id".into(), json!(""));
                Value::Object(entry)
            })
            .collect()
    }
}

/// Whether a person shares `entry` with the worker that lists it.
fn persons(entry: &Entry) -> bool {
    let key = entry.get("conversation_key").and_then(Value::as_str);
    key.is_some_and(|key| vendetta_protocol::peer_identity(key).is_some())
}

fn process(entry: &Entry) -> Option<&str> {
    entry.get("process_key").and_then(Value::as_str)
}

/// Whether `entry` is of the conversation or process `key`.
fn is(entry: &Entry, key: &str) -> bool {
    ["conversation_key", "process_key"]
        .iter()
        .any(|field| entry.get(*field).and_then(Value::as_str) == Some(key))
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
    fn an_agent_deleted_is_listed_no_more_before_its_worker_tells_it() {
        let (agents, link, mut teller) = (Agents::default(), link(), Teller::default());
        let listed = || {
            agents.listed("lab").unwrap()["agents"]
                .as_array()
                .unwrap()
                .len()
        };
        let run = |process: &str, state: &str| json!([{"process_key": process, "conversation_key": "c", "state": state}]);
        let one = |state: &str| run("p", state);
        let asked = || agents.processes("lab", "c");
        agents.linked("lab", &link);
        agents.told(
            "lab",
            "lab",
            &link,
            teller.line(&one("1"), false).unwrap(),
            true,
        );
        assert_eq!(agents.processes("lab", "p"), ["p"]);
        assert!(agents.processes("lab", "other").is_empty());
        agents.deleted("lab", asked());
        assert_eq!(listed(), 0);
        // Looked at before it was deleted, told after.
        agents.told(
            "lab",
            "lab",
            &link,
            teller.line(&one("2"), false).unwrap(),
            true,
        );
        assert_eq!(listed(), 0);
        agents.told(
            "lab",
            "lab",
            &link,
            teller.line(&json!([]), true).unwrap(),
            true,
        );
        // The same again is another.
        agents.told(
            "lab",
            "lab",
            &link,
            teller.line(&one("3"), true).unwrap(),
            true,
        );
        assert_eq!(listed(), 1);
        // Resumed before its worker looked again: its list never lacked it.
        agents.deleted("lab", asked());
        assert_eq!(listed(), 0);
        let next = teller.line(&run("next", "4"), false).unwrap();
        agents.told("lab", "lab", &link, next, true);
        assert_eq!(listed(), 1);
        // Resumed, and told so, before the answer to the deletion is read.
        let ended = asked();
        let last = teller.line(&run("last", "5"), false).unwrap();
        agents.told("lab", "lab", &link, last, true);
        agents.deleted("lab", ended);
        assert_eq!(listed(), 1);
    }

    #[test]
    fn a_list_nothing_is_told_of_for_long_is_no_longer_taken_as_right() {
        let instance = vendetta_instance::Instance::new("quiet");
        let _entered = instance.enter();
        let quiet = |ms: &str| instance.set_var("VENDETTA_TEST_AGENTS_QUIET_MS", ms);
        let (agents, link, mut teller) = (Agents::default(), link(), Teller::default());
        let list = json!([{"process_key": "p", "state": "running"}]);
        let until = || agents.last("lab").unwrap().until_ms;
        let mut tell = |list: &Value, summed: bool| {
            agents.told(
                "lab",
                "lab",
                &link,
                teller.line(list, summed).unwrap(),
                true,
            )
        };
        quiet("0");
        agents.linked("lab", &link);
        assert!(agents.quieted().is_empty(), "it has listed nothing yet");
        let before = now_ms();
        tell(&list, false);
        let after = now_ms();
        quiet("60000");
        assert!(agents.quieted().is_empty());
        assert_eq!(until(), None);

        quiet("0");
        assert_eq!(agents.quieted(), ["lab"]);
        assert!(agents.quieted().is_empty(), "said once");
        let error = agents.listed("lab").unwrap_err().to_string();
        assert!(error.contains("told nothing"), "{error}");
        assert!((before..=after).contains(&until().unwrap()));

        // Its next line, the sum alone, is news: the list is right again.
        assert_eq!(tell(&list, true), News::Everyone);
        assert!(agents.listed("lab").is_ok());
        assert_eq!(until(), None);
        assert_eq!(tell(&list, true), News::Nobody);

        // Lines that are not taken say nothing of the list.
        assert_eq!(agents.quieted(), ["lab"]);
        let mut wrong = Teller::default();
        wrong.line(&json!([]), false);
        let lost = wrong.line(&json!([]), true).unwrap();
        assert_eq!(agents.told("lab", "lab", &link, lost, true), News::Nobody);
        assert!(agents.listed("lab").is_err());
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
        agents.linked("lab", &first);
        assert_eq!(titles(), None, "it told none yet");
        let news = agents.told(
            "lab",
            "lab",
            &first,
            teller.line(&list("1"), false).unwrap(),
            true,
        );
        assert_eq!(news, News::Everyone);
        assert_eq!(titles(), Some((vec![json!("1")], None)));
        let before = now_ms();
        agents.left("lab", &first, true);
        let (kept, until) = titles().unwrap();
        assert_eq!(kept, ["1"]);
        assert!((before..=now_ms()).contains(&until.unwrap()));
        assert!(agents.listed("lab").is_err(), "it is not linked");

        // Linked again it is as it was, until its whole list came.
        let (next, mut teller) = (link(), Teller::default());
        agents.linked("lab", &next);
        assert_eq!(titles(), Some((vec![json!("1")], until)));
        assert!(agents.listed("lab").is_err(), "it told none on this link");
        agents.left("lab", &first, true);
        let news = agents.told(
            "lab",
            "lab",
            &next,
            teller.line(&json!([]), false).unwrap(),
            true,
        );
        assert_eq!(news, News::Everyone);
        assert_eq!(titles(), Some((vec![], None)));
        agents.left("lab", &next, true);
        assert!(titles().unwrap().1.is_some(), "it had none");

        // One no longer enrolled has none, whichever goes first.
        agents.forget("lab");
        assert_eq!(titles(), None);
        agents.linked("lab", &next);
        agents.told(
            "lab",
            "lab",
            &next,
            Teller::default().line(&list("2"), false).unwrap(),
            true,
        );
        agents.left("lab", &next, false);
        assert_eq!(titles(), None);
    }

    #[test]
    fn a_change_in_a_persons_agents_is_news_for_the_app_alone() {
        let (agents, link, mut teller) = (Agents::default(), link(), Teller::default());
        let own = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "s");
        let theirs = vendetta_protocol::peer_key("ana", &own).unwrap();
        let mut tell = |own_state: &str, their_state: Option<&str>| {
            let mut list = vec![json!({"conversation_key": own, "state": own_state})];
            list.extend(
                their_state.map(|state| json!({"conversation_key": theirs, "state": state})),
            );
            let line = teller.line(&json!(list), false).unwrap();
            agents.told("lab", "lab", &link, line, true)
        };
        agents.linked("lab", &link);
        assert_eq!(tell("1", Some("1")), News::Everyone);
        assert_eq!(tell("1", Some("2")), News::App);
        assert_eq!(tell("1", None), News::App);
        assert_eq!(tell("2", Some("2")), News::Everyone);
        assert_eq!(tell("3", Some("2")), News::Everyone);
    }
}
