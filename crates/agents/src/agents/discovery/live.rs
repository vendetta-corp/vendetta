//! What the scan asks live agents' harnesses, which it never waits on: the
//! transcripts each harness watches for its agents' status, and
//! conversations' titles from a title index. Both go to the `harness-calls`
//! thread; the scan reads what came back on a later pass.

use crate::agents::harness_link;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    sync::Mutex,
    time::SystemTime,
};
use vendetta_harness::wire::{TitleQuery, Watched};

vendetta_instance::instance_local! {
    /// The watch set each harness was last sent.
    static WATCHED: Mutex<BTreeMap<String, Vec<Watched>>> = Mutex::new(BTreeMap::new());
}

/// Sends each harness the agents it watches when that set changed. Only
/// the worker watches: a command that lists agents reads their records.
pub(super) fn watch(mut sets: BTreeMap<String, Vec<Watched>>) {
    if !vendetta_base::in_worker() {
        return;
    }
    let mut watched = WATCHED.lock().unwrap();
    let ids: HashSet<String> = sets.keys().chain(watched.keys()).cloned().collect();
    for id in ids {
        let mut set = sets.remove(&id).unwrap_or_default();
        set.sort_by(|left, right| (left.pid, &left.path).cmp(&(right.pid, &right.path)));
        if watched.get(&id) == Some(&set) {
            continue;
        }
        let sent = set.clone();
        let harness = id.clone();
        let queued = harness_link::later(move || {
            let answer = harness_link::link(&harness).and_then(|link| link.get().watch(&sent));
            if answer.is_err() {
                // Asked again on the next pass.
                WATCHED.lock().unwrap().remove(&harness);
            }
        });
        if queued {
            if set.is_empty() {
                watched.remove(&id);
            } else {
                watched.insert(id, set);
            }
        }
    }
}

/// Harness `id`'s plugin started serving it again: the next pass sends it
/// its watch set whatever it was sent before.
pub fn rewatch(id: &str) {
    WATCHED.lock().unwrap().remove(id);
}

type Stamp = Option<(u64, SystemTime)>;

fn stamp(path: &PathBuf) -> Stamp {
    std::fs::metadata(path)
        .ok()
        .and_then(|metadata| Some((metadata.len(), metadata.modified().ok()?)))
}

/// What a harness last said of a conversation's title.
#[derive(Default)]
struct Known {
    title: Option<String>,
    /// The files whose change asks again, as they were then.
    watch: Vec<(PathBuf, Stamp)>,
    asking: bool,
    answered: bool,
}

vendetta_instance::instance_local! {
    /// Titles by harness and conversation.
    static TITLES: Mutex<Option<HashMap<(String, String), Known>>> = Mutex::new(None);
}

/// Conversation `session_id`'s title as harness `id` keeps it in a title
/// index, from one of its transcripts `paths`; asked again when a file the
/// harness named changed.
pub(super) fn title(id: &str, session_id: &str, paths: &[PathBuf]) -> Option<String> {
    if !vendetta_base::in_worker() || paths.is_empty() {
        return None;
    }
    let key = (id.to_owned(), session_id.to_owned());
    let mut titles = TITLES.lock().unwrap();
    let known = titles
        .get_or_insert_with(HashMap::new)
        .entry(key.clone())
        .or_default();
    let stale = !known.answered || known.watch.iter().any(|(path, was)| stamp(path) != *was);
    if stale && !known.asking {
        known.asking = true;
        let queries: Vec<TitleQuery> = paths
            .iter()
            .map(|path| TitleQuery {
                session_id: session_id.to_owned(),
                path: path.clone(),
            })
            .collect();
        let queued = harness_link::later(move || {
            let answer = harness_link::link(&key.0).and_then(|link| link.get().titles(&queries));
            let mut titles = TITLES.lock().unwrap();
            let Some(known) = titles.get_or_insert_with(HashMap::new).get_mut(&key) else {
                return;
            };
            known.asking = false;
            if let Ok(mut answer) = answer {
                known.title = answer.titles.remove(&key.1);
                known.watch = answer
                    .watch
                    .into_iter()
                    .map(|path| (path.clone(), stamp(&path)))
                    .collect();
                known.answered = true;
            }
        });
        if !queued {
            known.asking = false;
        }
    }
    known.title.clone()
}

/// Forgets the titles of conversations no live agent holds.
pub(super) fn keep_titles(live: &HashSet<(String, String)>) {
    if let Some(titles) = TITLES.lock().unwrap().as_mut() {
        titles.retain(|key, known| known.asking || live.contains(key));
    }
}
