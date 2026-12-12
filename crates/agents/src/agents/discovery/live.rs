//! What the scan asks live agents' harnesses, which it never waits on: the
//! transcripts each harness watches for its agents' status, and
//! conversations' titles from their transcripts or a title index. Both go to
//! the `harness-calls` thread; the scan reads what came back on a later pass.

use crate::agents::harness_link;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};
use vendetta_harness::wire::{TitleQuery, Titles, Watched};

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
    // A harness whose plugin runs only while asked for runs while it has agents.
    for (id, set) in &sets {
        if !set.is_empty() {
            crate::agents::harness_plugins::wake(id);
        }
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
    /// The files whose change asks again, as they were then: the
    /// transcripts asked about and any the harness named, such as a title
    /// index. omp rewrites its transcript's title slot in place once it names
    /// the conversation, after the first ask. Empty while no transcript was
    /// open to ask of: listed again each [`RECHECK`].
    watch: Vec<(PathBuf, Stamp)>,
    asking: bool,
    /// When it was last asked; a transcript that changes on every streamed
    /// record asks again at most each [`RECHECK`].
    asked: Option<Instant>,
}

/// The shortest time between two asks for one conversation's title.
const RECHECK: Duration = Duration::from_secs(5);

impl Known {
    /// Whether to ask the harness again at `now`.
    fn due(&self, now: Instant) -> bool {
        let Some(asked) = self.asked else {
            return !self.asking;
        };
        !self.asking
            && now.saturating_duration_since(asked) >= RECHECK
            && (self.watch.is_empty() || self.watch.iter().any(|(path, was)| stamp(path) != *was))
    }

    /// The harness's `answer` about `session_id`, asked of the transcripts
    /// `asked` as they were stamped before it read them.
    fn answered(&mut self, mut answer: Titles, session_id: &str, asked: Vec<(PathBuf, Stamp)>) {
        self.title = answer.titles.remove(session_id);
        self.watch = asked;
        for path in answer.watch {
            if !self.watch.iter().any(|(watched, _)| *watched == path) {
                let stamp = stamp(&path);
                self.watch.push((path, stamp));
            }
        }
    }
}

vendetta_instance::instance_local! {
    /// Titles by harness and conversation.
    static TITLES: Mutex<Option<HashMap<(String, String), Known>>> = Mutex::new(None);
}

/// Conversation `session_id`'s title as harness `id` keeps it, in a title
/// index or the transcript itself, from one of the transcripts `paths` lists,
/// called only when it is time to ask; asked again when one of them or a
/// file the harness named changed.
pub(super) fn title(
    id: &str,
    session_id: &str,
    paths: impl FnOnce() -> Vec<PathBuf>,
) -> Option<String> {
    if !vendetta_base::in_worker() {
        return None;
    }
    let key = (id.to_owned(), session_id.to_owned());
    let mut titles = TITLES.lock().unwrap();
    let known = titles
        .get_or_insert_with(HashMap::new)
        .entry(key.clone())
        .or_default();
    let now = Instant::now();
    if known.due(now) {
        known.asked = Some(now);
        let paths = paths();
        if paths.is_empty() {
            known.watch.clear();
            return known.title.clone();
        }
        known.asking = true;
        let queries: Vec<TitleQuery> = paths
            .iter()
            .map(|path| TitleQuery {
                session_id: session_id.to_owned(),
                path: path.clone(),
            })
            .collect();
        let queued = harness_link::later(move || {
            // Stamped before the read: a write while it reads asks again.
            let before: Vec<(PathBuf, Stamp)> = paths
                .iter()
                .map(|path| (path.clone(), stamp(path)))
                .collect();
            let answer = harness_link::link(&key.0).and_then(|link| link.get().titles(&queries));
            let mut titles = TITLES.lock().unwrap();
            let Some(known) = titles.get_or_insert_with(HashMap::new).get_mut(&key) else {
                return;
            };
            known.asking = false;
            match answer {
                Ok(answer) => known.answered(answer, &key.1, before),
                // Asked again on a later pass.
                Err(_) => known.asked = None,
            }
        });
        if !queued {
            known.asking = false;
            known.asked = None;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// omp names a conversation after its first ask, rewriting the title slot
    /// at its transcript's head in place: that rewrite asks again, once
    /// [`RECHECK`] has passed, with no title index to watch.
    #[test]
    fn a_title_written_into_the_transcript_after_the_first_ask_is_asked_for_again() {
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let transcript = directory.path().join("session.jsonl");
        let header = |title: &str| {
            format!(
                "{{\"type\":\"title\",\"v\":1,\"title\":\"{title:<24}\"}}\n{{\"type\":\"session\",\"id\":\"first\"}}\n"
            )
        };
        std::fs::write(&transcript, header("")).unwrap();
        let mut known = Known::default();
        let asked = Instant::now();
        assert!(known.due(asked), "never asked");
        known.asking = true;
        known.asked = Some(asked);
        assert!(!known.due(asked), "one ask at a time");
        let before = vec![(transcript.clone(), stamp(&transcript))];
        known.asking = false;
        known.answered(Titles::default(), "first", before);
        assert_eq!(known.title, None);
        let later = asked + RECHECK;
        assert!(!known.due(later), "nothing changed");

        // The same length: only its modification time tells.
        std::fs::write(&transcript, header("Fix titles")).unwrap();
        let file = std::fs::File::options()
            .write(true)
            .open(&transcript)
            .unwrap();
        file.set_modified(SystemTime::now() + Duration::from_secs(1))
            .unwrap();
        assert!(!known.due(asked), "asked again only after RECHECK");
        assert!(known.due(later), "the rewritten title slot asks again");

        let answer = Titles {
            titles: [("first".to_owned(), "Fix titles".to_owned())].into(),
            watch: vec![directory.path().join("index.jsonl")],
        };
        known.answered(
            answer,
            "first",
            vec![(transcript.clone(), stamp(&transcript))],
        );
        assert_eq!(known.title.as_deref(), Some("Fix titles"));
        assert_eq!(known.watch.len(), 2, "the transcript and the index");
        assert!(!known.due(later + RECHECK));
    }
}
