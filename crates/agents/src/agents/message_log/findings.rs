//! What the constant check ([`super::constant`]) found, until it is mended: said in the worker's log
//! once it stays, and to the owner once it stays long, once each. By ids and counts alone.
//!
//! Only the time this computer was awake counts, so a night's sleep makes nothing old.

use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    time::{Duration, Instant},
};
use vendetta_message_log::Position;

/// How long a finding lasts before it is said, and before the owner is told.
pub(super) const STAYS: Duration = Duration::from_secs(10 * 60);
const LONG: Duration = Duration::from_secs(30 * 60);
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// The first daily line comes after an hour: it says that the check runs.
const FIRST_LINE_MS: i64 = 60 * 60 * 1000;
/// The most ids a line names.
const NAMED: usize = 20;
const MAX_FILE: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kind {
    /// The log and the harness's own history differ.
    History,
    /// Records of the log lack their words.
    Words,
    /// The coordinator's copy and the log differ.
    Copy,
    /// A conversation that runs, and that the app has no chat of.
    NoChat,
    /// A chat of the app that waits for its history.
    Loading,
    /// A chat of the app whose conversation nothing here knows. Old transcripts are removed by their
    /// harness, so the owner is not told.
    NoConversation,
}

impl Kind {
    fn says(self) -> &'static str {
        match self {
            Self::History => "chats that differ from their history",
            Self::Words => "chats with records that lack their words",
            Self::Copy => "chats not whole in the coordinator's copy",
            Self::NoChat => "running conversations without a chat in the app",
            Self::Loading => "chats in the app still without their history",
            Self::NoConversation => "chats in the app whose conversation is gone",
        }
    }

    fn told(self) -> bool {
        self != Self::NoConversation
    }
}

type Name = (Kind, String);

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// When this computer's first check was: for a day the owner is told nothing.
    began_ms: i64,
    /// When the last daily line was.
    line_ms: i64,
    /// Up to where the coordinator's copy was compared.
    copied: Option<Position>,
    /// What the owner was told and is not mended.
    told: BTreeSet<Name>,
}

struct Open {
    since: Instant,
    last: Instant,
    said: bool,
}

pub(super) struct Findings {
    path: PathBuf,
    /// Whether there is an owner to tell.
    tells: bool,
    saved: Saved,
    open: BTreeMap<Name, Open>,
    /// What was compared since the last daily line.
    compared: BTreeSet<Name>,
}

/// Lines for the worker's log, and what to tell the owner.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Said {
    pub(super) lines: Vec<String>,
    pub(super) alert: Option<String>,
    told: Vec<Name>,
}

impl Findings {
    pub(super) fn open(path: PathBuf, now_ms: i64, tells: bool) -> Self {
        let mut saved: Saved =
            vendetta_protocol_rt::load_json(&path, MAX_FILE).unwrap_or_else(|error| {
                eprintln!("Message log: what the check found before is not known: {error:#}");
                Saved::default()
            });
        if saved.began_ms == 0 {
            saved.began_ms = now_ms;
            saved.line_ms = now_ms - DAY_MS + FIRST_LINE_MS;
        }
        Self {
            path,
            tells,
            saved,
            open: BTreeMap::new(),
            compared: BTreeSet::new(),
        }
    }

    pub(super) fn save(&self) {
        let saved = serde_json::to_vec(&self.saved).map_err(std::io::Error::from);
        let saved = saved.and_then(|saved| vendetta_safe_fs::write_private(&self.path, &saved));
        if let Err(error) = saved {
            eprintln!("Message log: what the check found was not saved: {error}");
        }
    }

    /// `id` was looked at `now`, and is `wrong` or not.
    pub(super) fn looked(&mut self, kind: Kind, id: &str, wrong: bool, now: Instant) {
        let name = (kind, id.to_owned());
        self.compared.insert(name.clone());
        if wrong {
            let new = Open {
                since: now,
                last: now,
                said: false,
            };
            self.open.entry(name).or_insert(new).last = now;
        } else {
            self.mended(&name);
        }
    }

    /// `all` there are of `kind` were looked at, each wrong or not.
    pub(super) fn looked_at_all(&mut self, kind: Kind, all: &BTreeMap<String, bool>, now: Instant) {
        for id in self.of(kind) {
            if !all.contains_key(&id) {
                self.mended(&(kind, id));
            }
        }
        for (id, wrong) in all {
            self.looked(kind, id, *wrong, now);
        }
    }

    fn mended(&mut self, name: &Name) {
        self.open.remove(name);
        self.saved.told.remove(name);
    }

    /// Those of `kind` found and not mended, to be looked at again.
    pub(super) fn of(&self, kind: Kind) -> BTreeSet<String> {
        let found = self.open.keys().chain(&self.saved.told);
        let found = found.filter(|(of, _)| *of == kind);
        found.map(|(_, id)| id.clone()).collect()
    }

    /// The chat `id` was deleted.
    pub(super) fn forget(&mut self, id: &str) {
        self.open.retain(|(_, of), _| of != id);
        self.saved.told.retain(|(_, of)| of != id);
    }

    pub(super) fn copied(&self) -> Option<&Position> {
        self.saved.copied.as_ref()
    }

    pub(super) fn copied_to(&mut self, at: Position) {
        self.saved.copied = Some(at);
        self.save();
    }

    fn tells(&self, now_ms: i64) -> bool {
        self.tells && now_ms - self.saved.began_ms >= DAY_MS
    }

    /// Whether something found is still to be said or told: it is looked at again sooner.
    pub(super) fn waits(&self, now_ms: i64) -> bool {
        self.open.iter().any(|(name, open)| {
            !open.said || self.tells(now_ms) && name.0.told() && !self.saved.told.contains(name)
        })
    }

    /// What is to be said now. The owner is told once [`Self::told`] says so.
    pub(super) fn say(&mut self, now_ms: i64) -> Said {
        let mut said = Said::default();
        let daily = now_ms - self.saved.line_ms >= DAY_MS;
        let tells = self.tells(now_ms);
        let mut new: BTreeMap<Kind, Vec<&str>> = BTreeMap::new();
        let mut long: BTreeMap<Kind, usize> = BTreeMap::new();
        for (name, open) in &mut self.open {
            let lasted = open.last.duration_since(open.since);
            if lasted >= STAYS && (daily || !open.said) {
                open.said = true;
                new.entry(name.0).or_default().push(&name.1);
            }
            if lasted >= LONG && tells && name.0.told() && !self.saved.told.contains(name) {
                *long.entry(name.0).or_default() += 1;
                said.told.push(name.clone());
            }
        }
        for (kind, ids) in &new {
            let more = match ids.len().saturating_sub(NAMED) {
                0 => String::new(),
                more => format!(" and {more} more"),
            };
            let named = ids[..ids.len().min(NAMED)].join(", ");
            let (says, count) = (kind.says(), ids.len());
            said.lines.push(format!(
                "Message log check: {says}: {count} ({named}{more})"
            ));
        }
        if daily {
            let count = |kind| self.compared.iter().filter(|(of, _)| *of == kind).count();
            let what = if new.is_empty() {
                "all is well"
            } else {
                "the above differ"
            };
            said.lines.push(format!(
                "Message log check: {what}; compared since the last such line: {} chats with their \
                 history, {} with the coordinator's copy, {} of the app",
                count(Kind::History),
                count(Kind::Copy),
                count(Kind::Loading)
            ));
            self.compared.clear();
            self.saved.line_ms = now_ms;
        }
        if !long.is_empty() {
            let found = long
                .iter()
                .map(|(kind, count)| format!("{}: {count}", kind.says()));
            let found: Vec<String> = found.collect();
            said.alert = Some(found.join("; "));
        }
        said
    }

    /// The owner was told of these.
    pub(super) fn told(&mut self, said: Said) {
        self.saved.told.extend(said.told);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR_MS: i64 = 60 * 60 * 1000;

    struct Clock {
        folder: tempfile::TempDir,
        began: Instant,
        findings: Findings,
    }

    impl Clock {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let findings = Findings::open(folder.path().join("check.json"), 1, true);
            Self {
                folder,
                began: Instant::now(),
                findings,
            }
        }

        fn at(&self, minutes: u64) -> Instant {
            self.began + Duration::from_secs(minutes * 60)
        }

        fn wrong(&mut self, kind: Kind, id: &str, minutes: u64) {
            let now = self.at(minutes);
            self.findings.looked(kind, id, true, now);
        }

        fn restart(&mut self) {
            self.findings.save();
            self.findings = Findings::open(self.folder.path().join("check.json"), 5, true);
        }

        /// Says and tells, as the check does; the lines but for the daily one, and the alert.
        fn say(&mut self, now_ms: i64) -> (Vec<String>, Option<String>) {
            let mut said = self.findings.say(now_ms);
            let lines = std::mem::take(&mut said.lines);
            let alert = said.alert.clone();
            self.findings.told(said);
            let lines = lines.into_iter().filter(|line| !line.contains("since"));
            (lines.collect(), alert)
        }
    }

    #[test]
    fn what_stays_is_said_once_and_told_once_until_it_is_mended() {
        let mut clock = Clock::new();
        let later = 3 * DAY_MS;
        clock.say(later);
        clock.wrong(Kind::Copy, "a", 0);
        clock.wrong(Kind::Copy, "passing", 0);
        assert_eq!(clock.say(later), (vec![], None));
        assert!(clock.findings.waits(later));
        let now = clock.at(10);
        clock.findings.looked(Kind::Copy, "passing", false, now);
        clock.wrong(Kind::Copy, "a", 10);
        let line = "Message log check: chats not whole in the coordinator's copy: 1 (a)";
        assert_eq!(clock.say(later), (vec![line.into()], None));
        clock.wrong(Kind::Copy, "a", 20);
        assert_eq!(clock.say(later), (vec![], None));
        clock.wrong(Kind::Copy, "a", 30);
        let alert = "chats not whole in the coordinator's copy: 1";
        assert_eq!(clock.say(later), (vec![], Some(alert.into())));
        assert!(!clock.findings.waits(later));

        // Not again, after a restart either, and it is still looked at.
        clock.restart();
        assert_eq!(clock.findings.of(Kind::Copy), ["a".into()].into());
        clock.wrong(Kind::Copy, "a", 40);
        clock.wrong(Kind::Copy, "a", 90);
        assert_eq!(clock.say(later).1, None);
        // Mended, it may be told anew.
        let now = clock.at(100);
        clock.findings.looked(Kind::Copy, "a", false, now);
        assert!(clock.findings.of(Kind::Copy).is_empty());
        clock.wrong(Kind::Copy, "a", 110);
        clock.wrong(Kind::Copy, "a", 140);
        assert_eq!(clock.say(later).1, Some(alert.into()));
    }

    #[test]
    fn on_the_first_day_the_owner_is_told_nothing() {
        let mut clock = Clock::new();
        clock.wrong(Kind::Loading, "7", 0);
        clock.wrong(Kind::Loading, "7", 60);
        let (lines, alert) = clock.say(HOUR_MS);
        assert_eq!((lines.len(), alert), (1, None));
        assert!(!clock.findings.waits(HOUR_MS));
        assert!(clock.findings.waits(2 * DAY_MS));
        assert!(clock.say(2 * DAY_MS).1.is_some());
    }

    #[test]
    fn a_chat_whose_conversation_is_gone_is_said_and_never_told() {
        let mut clock = Clock::new();
        let gone = BTreeMap::from([("7".to_owned(), true)]);
        for minutes in [0, 60] {
            let now = clock.at(minutes);
            clock
                .findings
                .looked_at_all(Kind::NoConversation, &gone, now);
        }
        let (lines, alert) = clock.say(2 * DAY_MS);
        assert_eq!((lines.len(), alert), (1, None));
        assert!(!clock.findings.waits(2 * DAY_MS));
        let now = clock.at(70);
        clock
            .findings
            .looked_at_all(Kind::NoConversation, &BTreeMap::new(), now);
        assert!(clock.findings.of(Kind::NoConversation).is_empty());
    }

    #[test]
    fn once_a_day_a_line_says_what_was_compared() {
        let mut clock = Clock::new();
        let now = clock.at(0);
        for id in ["a", "b", "a"] {
            clock.findings.looked(Kind::History, id, false, now);
        }
        assert_eq!(clock.findings.say(HOUR_MS / 2), Said::default());
        let said = clock.findings.say(HOUR_MS + 1).lines;
        assert_eq!(said.len(), 1);
        assert!(said[0].contains("all is well") && said[0].contains(": 2 chats with their"));
        clock.restart();
        assert_eq!(clock.findings.say(DAY_MS), Said::default());
        // What stays wrong is named again.
        clock.wrong(Kind::Words, "a", 0);
        clock.wrong(Kind::Words, "a", 20);
        assert_eq!(clock.findings.say(DAY_MS).lines.len(), 1);
        assert_eq!(clock.findings.say(DAY_MS), Said::default());
        let said = clock.findings.say(2 * DAY_MS + HOUR_MS).lines;
        assert_eq!(said.len(), 2);
        assert!(said[0].ends_with("lack their words: 1 (a)") && said[1].contains("the above"));
    }
}
