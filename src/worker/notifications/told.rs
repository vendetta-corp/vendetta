//! What the owner and managers were already told of, by the harness's own ids:
//! a turn's end, a question, or an approval that several terminals show, or
//! one shows again, is told once, by this worker or one after it.

use super::REPEAT;
use super::router::{Happened, held_by};
use anyhow::{Context, Result};
use std::{collections::HashMap, path::PathBuf};
use vendetta_agents::agents::{
    harness::terminals_record,
    history::{self, Activity, Entry},
};
use vendetta_base::worker_state::Paths;

pub(super) const FILE: &str = "told.json";
/// The most events kept, and for how long: the oldest go first.
const KEPT: usize = 4096;
const KEPT_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// More than [`KEPT`] events take.
const MAX_BYTES: u64 = 256 * 1024;

#[derive(Default)]
pub(super) struct Told {
    /// Where [`FILE`] is; none in a test of something else.
    dir: Option<PathBuf>,
    /// Each event told, hashed, and when it was last asked about.
    events: HashMap<String, i64>,
    /// The process that last told of each conversation's question or approval
    /// its harness named by no event, and when that was.
    unnamed: HashMap<(String, u8), (String, i64)>,
}

/// An event of the conversation `key`, hashed: nothing in it can be read back.
/// `early` is an end whose background work still ran, which is told again.
fn hashed(key: &str, activity: Activity, early: bool, id: &str) -> String {
    let mut hash =
        vendetta_protocol::reference::key_hash(&format!("{key}\n{activity:?}\n{early}\n{id}"));
    hash.truncate(16);
    hash
}

impl Told {
    /// What the workers before this one, started at `started_ms`, told. Read
    /// while it holds the worker's lock, after the last write of the one before.
    pub(super) fn open(paths: &Paths, started_ms: i64) -> Self {
        let read = || -> Result<Option<HashMap<String, i64>>> {
            vendetta_protocol_rt::read_state(&paths.dir, FILE, MAX_BYTES, "It is too large")?
                .map(|raw| serde_json::from_slice(&raw).context("It is damaged"))
                .transpose()
        };
        let kept = read().unwrap_or_else(|error| {
            eprintln!("What was told is taken from the history, not {FILE}: {error:#}");
            None
        });
        let missing = kept.is_none();
        let mut told = Self {
            dir: Some(paths.dir.clone()),
            events: kept.unwrap_or_default(),
            unnamed: HashMap::new(),
        };
        if missing {
            for entry in history::naming_events(started_ms) {
                for id in &entry.events {
                    let event = hashed(&entry.conversation(), entry.activity(), entry.early(), id);
                    told.events.insert(event, entry.updated_ms);
                }
            }
            told.save(started_ms);
        }
        told
    }

    /// Whether `happened` is news, which it then is no more. What names no
    /// event is, but for another terminal's word of the same moment.
    pub(super) fn news(&mut self, happened: &Happened) -> bool {
        self.news_at(happened, chrono::Utc::now().timestamp_millis())
    }

    fn news_at(&mut self, happened: &Happened, now_ms: i64) -> bool {
        if happened.events.is_empty() {
            // A sandbox's own worker told its terminals' apart, by their events.
            let shared = matches!(happened.activity, Activity::Input | Activity::Approval)
                && terminals_record(happened.provider)
                && vendetta_protocol::sandbox_identity(&happened.process).is_none();
            return !shared || self.unnamed_news(happened);
        }
        let mut news = false;
        for id in happened.events {
            let event = hashed(&happened.key, happened.activity, happened.early(), id);
            news |= self.events.insert(event, now_ms).is_none();
        }
        if news {
            self.save(now_ms);
        }
        news
    }

    /// Whether a worker heard of the end `entry` says while its background
    /// work still ran.
    pub(super) fn early(&self, entry: &Entry) -> bool {
        let key = entry.conversation();
        let known = |id: &String| hashed(&key, entry.activity(), true, id);
        entry
            .events
            .iter()
            .map(known)
            .any(|event| self.events.contains_key(&event))
    }

    fn unnamed_news(&mut self, happened: &Happened) -> bool {
        let at_ms = happened.updated_ms;
        let near = |at: i64| at.abs_diff(at_ms) < REPEAT.as_millis() as u64;
        self.unnamed.retain(|_, (_, at)| near(*at));
        let what = (held_by(&happened.key), happened.activity as u8);
        let teller = self
            .unnamed
            .entry(what)
            .or_insert_with(|| (happened.process.clone(), at_ms));
        let news = teller.0 == happened.process;
        if news {
            teller.1 = at_ms;
        }
        news
    }

    fn save(&mut self, now_ms: i64) {
        self.events
            .retain(|_, at| now_ms.saturating_sub(*at) < KEPT_MS);
        if self.events.len() > KEPT {
            let mut events: Vec<_> = self.events.drain().collect();
            events.sort_unstable_by_key(|(_, at)| std::cmp::Reverse(*at));
            events.truncate(KEPT);
            self.events.extend(events);
        }
        let Some(dir) = &self.dir else {
            return;
        };
        let written = serde_json::to_vec(&self.events)
            .map_err(anyhow::Error::from)
            .and_then(|raw| {
                vendetta_protocol_rt::write_state(dir, FILE, &format!(".{FILE}.tmp"), &raw)
            });
        if let Err(error) = written {
            eprintln!("What was told is not kept: {error:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::EXPIRY;
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const DAY: i64 = 24 * 60 * 60 * 1000;

    fn happened<'a>(
        session: &'a str,
        activity: Activity,
        events: &'a [String],
        background: usize,
    ) -> Happened<'a> {
        Happened {
            process: String::new(),
            key: vendetta_protocol::conversation_key("boot", "fixture", 7, "70", session),
            provider: "fixture",
            activity,
            title: "",
            project: "",
            master: false,
            pane: "",
            session,
            session_file: None,
            detail: "",
            updated_ms: 100,
            expiry: EXPIRY,
            turn_started_ms: None,
            events,
            background,
            muted: false,
            quiet: false,
        }
    }

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    fn ends(told: &mut Told, session: &str, id: &str, at: i64) -> bool {
        told.news_at(&happened(session, Activity::Completed, &ids(&[id]), 0), at)
    }

    fn state() -> (tempfile::TempDir, Paths) {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::at(folder.path().join("notifications")).unwrap();
        (folder, paths)
    }

    #[test]
    fn each_event_its_harness_names_is_told_once_and_one_unnamed_always() {
        use Activity::{Approval, Completed, Error, Input};
        let mut told = Told::default();
        for (session, activity, events, background, news) in [
            ("one", Completed, ids(&["a"]), 0, true),
            ("one", Completed, ids(&["a"]), 0, false),
            ("two", Completed, ids(&["a"]), 0, true),
            ("one", Error, ids(&["a"]), 0, true),
            // Its managers hear of it while its background work runs, the owner after.
            ("one", Completed, ids(&["b"]), 2, true),
            ("one", Completed, ids(&["b"]), 1, false),
            ("one", Completed, ids(&["b"]), 0, true),
            ("one", Completed, ids(&["b"]), 0, false),
            // A second question while the first waits, which is then answered.
            ("one", Input, ids(&["q1"]), 0, true),
            ("one", Input, ids(&["q1", "q2"]), 0, true),
            ("one", Input, ids(&["q2"]), 0, false),
            ("one", Approval, ids(&["p1"]), 0, true),
            ("one", Input, ids(&["q2"]), 0, false),
            ("one", Input, ids(&["q3"]), 0, true),
            ("one", Completed, ids(&[]), 0, true),
            ("one", Completed, ids(&[]), 0, true),
        ] {
            assert_eq!(
                told.news(&happened(session, activity, &events, background)),
                news,
                "{session} {activity:?} {events:?} {background}"
            );
        }
    }

    #[test]
    fn the_next_worker_knows_what_was_told_from_a_private_file_with_no_id_in_it() {
        let _instance = vendetta_instance::Instance::new("told-next").enter();
        let (_folder, paths) = state();
        let mut told = Told::open(&paths, DAY);
        let early = ids(&["early"]);
        assert!(ends(&mut told, "one", "plain-id", DAY));
        assert!(told.news_at(&happened("one", Activity::Completed, &early, 1), DAY));
        // The one it replaces told this after the file was first written.
        let mut next = Told::open(&paths, DAY + 1);
        assert!(!ends(&mut next, "one", "plain-id", DAY + 1));
        // Its background work ended across the restart: the owner heard nothing yet.
        assert!(ends(&mut next, "one", "early", DAY + 1));
        assert!(ends(&mut next, "one", "new", DAY + 1));

        let file = paths.dir.join(FILE);
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let raw = std::fs::read_to_string(&file).unwrap();
        for word in ["plain", "early", "one", "fixture"] {
            assert!(!raw.contains(word), "{word}: {raw}");
        }
        let only = std::fs::read_dir(&paths.dir).unwrap().count();
        assert_eq!(only, 1, "a temporary is left");
    }

    #[test]
    fn the_oldest_go_first_and_none_stays_for_good() {
        let _instance = vendetta_instance::Instance::new("told-bounds").enter();
        let (_folder, paths) = state();
        let mut told = Told::open(&paths, DAY);
        for n in 0..KEPT as i64 {
            told.events.insert(format!("{n:016x}"), DAY + n);
        }
        assert!(ends(&mut told, "one", "newest", 2 * DAY));
        assert_eq!(told.events.len(), KEPT);
        assert!(!told.events.contains_key(&format!("{:016x}", 0)));
        assert!(told.events.contains_key(&format!("{:016x}", 1)));
        let size = std::fs::metadata(paths.dir.join(FILE)).unwrap().len();
        assert!(size < MAX_BYTES, "{size}");
        assert_eq!(Told::open(&paths, 2 * DAY).events.len(), KEPT);
        // One asked about stays.
        assert!(!ends(&mut told, "one", "newest", 20 * DAY));
        assert!(ends(&mut told, "one", "later", 40 * DAY));
        assert_eq!(told.events.len(), 2);
    }

    #[test]
    fn a_missing_or_damaged_file_is_made_from_the_history() {
        let _instance = vendetta_instance::Instance::new("told-damaged").enter();
        let directory = history::directory();
        std::fs::create_dir_all(&directory).unwrap();
        let entry = |id: &str, updated_ms: i64| {
            serde_json::json!({
                "boot": "boot", "server": "", "pane": "", "tmux_session": "",
                "provider": "fixture", "pid": 7, "process_start": "70", "session_id": "one",
                "state": "input", "activity": "completed", "updated_ms": updated_ms, "title": "",
                "project": "", "tab": "", "events": [id],
            })
        };
        let journal = serde_json::to_vec(&[entry("old", 10), entry("since", 60)]).unwrap();
        std::fs::write(directory.join("hook-fixture-7-70.json"), journal).unwrap();
        let too_large = " ".repeat(MAX_BYTES as usize + 1);
        for damage in [
            None,
            Some(""),
            Some("{\"a\":"),
            Some("[1]"),
            Some(&too_large),
        ] {
            let (_folder, paths) = state();
            if let Some(damage) = damage {
                std::fs::write(paths.dir.join(FILE), damage).unwrap();
            }
            let mut told = Told::open(&paths, 50);
            assert!(!ends(&mut told, "one", "old", 50));
            // Written after this worker started: its own to tell.
            assert!(ends(&mut told, "one", "since", 60));
            // It is whole again, and the history no longer asked.
            assert_eq!(Told::open(&paths, 100).events.len(), 2);
        }
        // One it cannot write stops nothing.
        let (_folder, paths) = state();
        std::fs::create_dir(paths.dir.join(FILE)).unwrap();
        let mut told = Told::open(&paths, 50);
        assert!(ends(&mut told, "one", "since", 60));
        assert!(!ends(&mut told, "one", "since", 60));
    }

    #[test]
    fn what_a_shared_harness_leaves_unnamed_is_told_by_one_terminal_a_moment() {
        use vendetta_layers_testing::{SELF_SHOWN, fixture};
        vendetta_layers_testing::serve();
        let mut told = Told::default();
        let repeat = REPEAT.as_millis() as i64;
        let mut news = |provider, process: &str, session, activity, updated_ms| {
            told.news(&Happened {
                provider,
                process: process.into(),
                updated_ms,
                ..happened(session, activity, &[], 0)
            })
        };
        let mut asks =
            |process, updated_ms| news(SELF_SHOWN, process, "one", Activity::Input, updated_ms);
        assert!(asks("a", 1000));
        assert!(!asks("b", 1010));
        // Another question, a moment later.
        assert!(asks("a", 1500));
        assert!(!asks("b", 1500));
        // The first terminal is gone.
        assert!(asks("b", 1500 + repeat));
        assert!(news(SELF_SHOWN, "a", "two", Activity::Input, 1010));
        assert!(news(SELF_SHOWN, "b", "two", Activity::Approval, 1010));
        // What no plugin names, and what a sandbox's own worker told once already.
        let boxed = |process| {
            let own = vendetta_protocol::process_key("boot", SELF_SHOWN, 7, process);
            vendetta_protocol::sandbox_key("box", &own).unwrap()
        };
        for (process, activity) in [
            ("a".to_owned(), Activity::Stopped),
            ("b".into(), Activity::Stopped),
            (boxed("1"), Activity::Input),
            (boxed("2"), Activity::Input),
        ] {
            assert!(news(SELF_SHOWN, &process, "three", activity, 1000));
        }
        for process in ["a", "b"] {
            assert!(news(fixture::ID, process, "one", Activity::Input, 1000));
        }
    }
}
