//! The one repair of the coordinator's app's chats (`chat-router`'s `names`):
//! run as the app starts, before its chats and the router load. Every key a
//! chat holds names its worker, `fleet_key` and the worker shown are read from
//! that key, and a chat opened by a Create that its agent never joined goes
//! into the agent's own chat. The files as they were are kept beside them once
//! (`.before-names`). Chats that are right already are not written.
use super::{ACCOUNT, OWNER, Persisted, TOPICS_FILE, TopicMeta, read_persisted, wire};
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::time::Duration;
use vendetta_chat_router::router::names::{Bound, Joined, Names, holders, only};
use vendetta_protocol::rpc::coordinator::ListWorkers;
use vendetta_protocol::{computers, on_its_worker, worker_identity};

/// Added to the name of the copy kept of a file as it was.
const COPY: &str = ".before-names";
const CALL: Duration = Duration::from_secs(10);

/// Each conversation's workers.
type Holders = HashMap<String, HashSet<String>>;

/// Repairs the chats in `directory`, with the worker at `control` for the
/// names of the fleet's workers and what the files do not say.
pub(super) fn repair(directory: &Path, control: &Path) -> Result<()> {
    let client = vendetta_protocol_rt::Client::connect(control, "messaging");
    let workers = client.as_ref().ok().and_then(|client| {
        let listed = client.request_timeout(&ListWorkers {}, CALL).ok()?;
        let workers = listed.workers.into_iter();
        let named = workers.map(|worker| wire::TopicWorker {
            id: worker.id,
            name: worker.name,
        });
        Some(named.collect())
    });
    repair_with(directory, workers, &mut |keys| match &client {
        Ok(client) => holders(
            &mut |method, args| client.call_timeout(method, args, CALL),
            keys,
        )
        .unwrap_or_default(),
        Err(_) => HashMap::new(),
    })
}

fn repair_with(
    directory: &Path,
    workers: Option<Vec<wire::TopicWorker>>,
    ask: &mut dyn FnMut(&[String]) -> Holders,
) -> Result<()> {
    let router = directory.join(format!("messaging-app-{ACCOUNT}-{OWNER}.json"));
    vendetta_protocol_rt::private_state_directory(directory)?;
    let Some(mut names) = Names::open(&router)? else {
        return Ok(());
    };
    // Named by a worker that left, a chat would go from the list.
    anyhow::ensure!(
        workers.is_some() || !names.unnamed(),
        "worker_unreachable: which workers there are is not known, so the chats saved without one wait"
    );
    let workers = workers.unwrap_or_default();
    let enrolled: HashSet<String> = workers.iter().map(|worker| worker.id.clone()).collect();
    let mut persisted = read_persisted(directory)?;
    let mut unknown = names.unknown(&enrolled);
    // An agent started just before may have no chat yet: its launch is asked for too.
    let mut started = false;
    for launch in persisted
        .topics
        .values()
        .filter_map(|meta| meta.launch.as_ref())
    {
        let plain = |key: &&String| worker_identity(key).is_none();
        let conversation = launch.conversation_key.as_ref().filter(plain);
        started |=
            conversation.is_some() || launch.process_key.as_ref().is_some_and(|key| plain(&key));
        unknown.extend(conversation.cloned());
    }
    let found = if enrolled.is_empty() || unknown.is_empty() && !started {
        HashMap::new()
    } else {
        only(ask(&unknown), &enrolled)
    };
    let joined = names.name(&enrolled, &found)?;
    let before = persisted.clone();
    rename(&mut persisted, &names.bound(), joined, &workers, &found)?;
    let topics = (persisted != before)
        .then(|| serde_json::to_vec(&persisted))
        .transpose()?;
    let router_changed = names.changed()?;
    if topics.is_none() && !router_changed {
        return Ok(());
    }
    let chats = directory.join(TOPICS_FILE);
    for file in names.files().iter().chain([&chats]) {
        keep_copy(file)?;
    }
    // The app's first: a stop in between leaves the router's to be named again,
    // which finds the same.
    if let Some(topics) = topics {
        vendetta_protocol_rt::write_private(&chats, &topics)?;
    }
    if router_changed {
        names.save()?;
    }
    eprintln!("app: the saved chats now name their workers; the files as they were end in {COPY}");
    Ok(())
}

/// Keeps `file` as it is beside it, once.
fn keep_copy(file: &Path) -> Result<()> {
    let mut copy = file.to_owned().into_os_string();
    copy.push(COPY);
    let copy = Path::new(&copy);
    if copy.try_exists()? {
        return Ok(());
    }
    match std::fs::read(file) {
        Ok(raw) => vendetta_protocol_rt::write_private(copy, &raw),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("Copy {}", file.display())),
    }
}

/// The app's side of the chats the router has `bound`.
pub(super) fn rename(
    persisted: &mut Persisted,
    bound: &[Bound],
    joined: Vec<Joined>,
    workers: &[wire::TopicWorker],
    found: &HashMap<String, String>,
) -> Result<()> {
    let named = |worker: &str| {
        let theirs = |known: &&wire::TopicWorker| known.id == worker;
        workers.iter().find(theirs).cloned().or_else(|| {
            // One that left: as a chat of its own last called it.
            let mut kept = persisted
                .topics
                .values()
                .filter_map(|meta| meta.worker.as_ref());
            kept.find(|known| known.id == worker).cloned()
        })
    };
    let mut right: Vec<(&str, String, Option<wire::TopicWorker>)> = Vec::new();
    // Each worker's own key for what a chat is bound to, and the key with its name.
    let mut full: HashMap<&str, &str> = HashMap::new();
    for chat in bound {
        let Some((worker, _)) = worker_identity(&chat.conversation) else {
            continue;
        };
        let key = vendetta_protocol::reference::place_hash(&chat.conversation, None);
        right.push((&chat.thread, key, named(worker)));
        for key in [&chat.conversation, &chat.process] {
            full.insert(on_its_worker(key), key);
        }
    }
    for (thread, key, worker) in right {
        if let Some(meta) = persisted.topics.get_mut(thread) {
            meta.fleet_key = Some(key);
            meta.worker = worker;
        }
    }
    let of = |key: &str| match full.get(key) {
        Some(full) => Some(worker_identity(full)?.0.to_owned()),
        None => found.get(key).cloned(),
    };
    for meta in persisted.topics.values_mut() {
        if let Some(launch) = &mut meta.launch {
            let mut value = serde_json::to_value(&*launch)?;
            computers::name_by(&mut |key| of(key), &mut value);
            *launch = serde_json::from_value(value)?;
        }
        if let Some(start) = &mut meta.start {
            computers::name_by(&mut |key| of(key), &mut start.choices);
        }
    }
    let pairs: Vec<(String, String)> = joined
        .into_iter()
        .map(|pair| (pair.gone, pair.into))
        .chain(orphans(&persisted.topics, bound))
        .collect();
    for (gone, into) in pairs {
        join(persisted, &gone, &into)?;
    }
    Ok(())
}

/// Each chat a Create opened that its agent never joined, with the agent's own.
fn orphans(topics: &BTreeMap<String, TopicMeta>, bound: &[Bound]) -> Vec<(String, String)> {
    let taken: HashSet<&str> = bound.iter().map(|chat| chat.thread.as_str()).collect();
    let own = |meta: &TopicMeta| {
        let launch = meta.launch.as_ref()?;
        let keys = [&launch.conversation_key, &launch.process_key];
        let chat = bound.iter().find(|chat| {
            let runs = [&chat.conversation, &chat.process];
            !chat.deleted
                && topics.get(&chat.thread).is_some_and(|meta| !meta.deleted)
                && keys
                    .iter()
                    .copied()
                    .flatten()
                    .any(|key| runs.contains(&key))
        })?;
        Some((meta.id.clone(), chat.thread.clone()))
    };
    topics
        .values()
        .filter(|meta| !meta.deleted && meta.start.is_none() && !taken.contains(meta.id.as_str()))
        .filter_map(own)
        .collect()
}

/// Chat `gone` goes into chat `into`, of the same agent: its pins, picture and
/// unread messages with it, and what names it names the other.
fn join(persisted: &mut Persisted, gone: &str, into: &str) -> Result<()> {
    if gone == into || !persisted.topics.contains_key(into) {
        return Ok(());
    }
    let Some(from) = persisted.topics.get_mut(gone) else {
        return Ok(());
    };
    from.deleted = true;
    from.launch = None;
    from.start = None;
    let avatar = from.avatar.take();
    let pins = std::mem::take(&mut from.pins);
    let unread = std::mem::take(&mut from.unread);
    let (master, created_ms) = (from.master, from.created_ms);
    let kept = persisted.topics.get_mut(into).expect("checked above");
    kept.avatar = kept.avatar.take().or(avatar);
    for page in pins {
        if kept.pins.len() < super::pins_pages::MAX_PINS && !kept.pins.contains(&page) {
            kept.pins.push(page);
        }
    }
    kept.master |= master;
    kept.created_ms = kept.created_ms.min(created_ms);
    if let Some(first) = unread.iter().min() {
        // What the badge counts is past what was read.
        kept.read = kept.read.min(first.saturating_sub(1));
        kept.unread.extend(unread);
        kept.unread.sort_unstable();
        kept.unread.dedup();
        let excess = kept.unread.len().saturating_sub(super::MAX_TOPIC_MESSAGES);
        kept.unread.drain(..excess);
    }
    let mut topics = std::mem::take(&mut persisted.topics);
    let mut rest = serde_json::to_value(&*persisted)?;
    renamed(&mut rest, gone, into);
    *persisted = serde_json::from_value(rest)?;
    for place in topics.values_mut().filter_map(|meta| meta.place.as_mut()) {
        let mut managers: Vec<String> = Vec::new();
        for manager in std::mem::take(&mut place.managers) {
            let manager = if manager == gone {
                into.to_owned()
            } else {
                manager
            };
            if !managers.contains(&manager) {
                managers.push(manager);
            }
        }
        place.managers = managers;
    }
    persisted.topics = topics;
    Ok(())
}

impl super::State {
    /// The router named chats that had no computer, and `joined` some with their conversation's
    /// other chat, while the app runs: as [`repair`] does, and every device hears of it.
    pub(super) fn chats_named(&mut self, bound: &[Bound], joined: Vec<Joined>) -> Result<()> {
        let workers = self.workers.iter().map(|worker| wire::TopicWorker {
            id: worker.id.clone(),
            name: worker.name.clone(),
        });
        let workers: Vec<_> = workers.collect();
        let mut persisted = self.persisted.clone();
        rename(&mut persisted, bound, joined, &workers, &HashMap::new())?;
        let before = std::mem::replace(&mut self.persisted, persisted);
        if let Err(error) = self.save() {
            self.persisted = before;
            return Err(error);
        }
        for (id, was) in before.topics {
            let now = &self.persisted.topics[&id];
            if was.deleted || *now == was {
                continue;
            }
            if now.deleted {
                self.forget_avatar(was.avatar.as_ref());
                self.drop_topic(&id);
            } else {
                let now = now.clone();
                self.emit_topic(&now);
            }
        }
        Ok(())
    }
}

/// Every `topic` field that names chat `gone` names `into`.
fn renamed(value: &mut Value, gone: &str, into: &str) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| renamed(item, gone, into)),
        Value::Object(map) => {
            for (field, item) in map {
                if field == "topic" && item == gone {
                    *item = into.into();
                } else {
                    renamed(item, gone, into);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
