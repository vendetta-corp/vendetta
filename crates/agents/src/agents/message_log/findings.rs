//! What the constant check ([`super::constant`]) found, until it is mended: said in the worker's log
//! once it stays, and to the owner once it stays long, once each. By ids and counts alone. It is
//! kept over a restart, and so is what could not be compared, which is not said to be well.
//!
//! Only the time this computer was awake counts, so a night's sleep makes nothing old.

use super::check::Lost;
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
/// What was not looked at for this long is not waited for.
const LEFT: Duration = Duration::from_secs(60 * 60);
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
    /// A conversation with a transcript, and no chat in the log.
    NotKept,
    /// The coordinator's copy and the log differ.
    Copy,
    /// The copy as a whole does not go on.
    Stuck,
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
            Self::NotKept => "conversations missing from the log",
            Self::Copy => "chats not whole in the coordinator's copy",
            Self::Stuck => "the coordinator's copy has not gone on for a day",
            Self::NoChat => "running conversations without a chat in the app",
            Self::Loading => "chats in the app still without their history",
            Self::NoConversation => "chats in the app whose conversation is gone",
        }
    }

    fn told(self) -> bool {
        self != Self::NoConversation
    }

    /// Whether its ids are the log's own chats.
    fn of_chats(self) -> bool {
        matches!(self, Self::History | Self::Words | Self::Copy)
    }
}

/// What a look saw of one thing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Look {
    Right,
    Wrong,
    /// It cannot be said now. What was found before stays found, and grows no older.
    Unknown,
}

impl From<bool> for Look {
    fn from(wrong: bool) -> Self {
        if wrong { Self::Wrong } else { Self::Right }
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
    /// Up to where the coordinator's copy was compared, and when that and the app last were.
    copied: Option<Position>,
    copied_ms: i64,
    app_ms: i64,
    /// For how long the copy was asked for on a link that was up, and did not go on.
    stood_ms: i64,
    /// When the owner was last told of records without words.
    words_ms: i64,
    /// What is not mended, and what of that the owner was told.
    found: BTreeSet<Name>,
    told: BTreeSet<Name>,
    /// Which entry a chat's log lacks.
    lost: BTreeMap<String, Lost>,
    /// What could not be compared since it last was.
    missed: BTreeSet<Name>,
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
    /// Those found since the start, and since when.
    open: BTreeMap<Name, Open>,
    /// What was compared since the last daily line.
    compared: BTreeSet<Name>,
    /// The chats of the app that waited for their history at the last look.
    pub(super) waited: BTreeSet<String>,
    copy: Copy,
}

/// What the copier and the check tell each other.
#[derive(Default)]
struct Copy {
    /// It is to be compared.
    asked: bool,
    /// The coordinator takes no log from this computer.
    refused: bool,
    looked: Option<Instant>,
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
            waited: BTreeSet::new(),
            copy: Copy::default(),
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
        self.saved.missed.remove(&name);
        self.compared.insert(name.clone());
        if wrong {
            self.saved.found.insert(name.clone());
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

    /// `id` could not be compared.
    pub(super) fn missed(&mut self, kind: Kind, id: &str) {
        self.saved.missed.insert((kind, id.to_owned()));
    }

    /// There is nothing any more to compare `id` with.
    pub(super) fn let_go(&mut self, kind: Kind, id: &str) {
        let name = (kind, id.to_owned());
        self.saved.missed.remove(&name);
        self.mended(&name);
    }

    /// `all` there are of `kind` were looked at.
    pub(super) fn looked_at_all(&mut self, kind: Kind, all: &BTreeMap<String, Look>, now: Instant) {
        let there = |(of, id): &Name| *of != kind || all.contains_key(id);
        self.keep(there);
        for (id, look) in all {
            match look {
                Look::Unknown => {
                    self.open.remove(&(kind, id.clone()));
                    self.missed(kind, id);
                }
                look => self.looked(kind, id, *look == Look::Wrong, now),
            }
        }
    }

    fn mended(&mut self, name: &Name) {
        self.open.remove(name);
        self.saved.found.remove(name);
        self.saved.told.remove(name);
        if name.0 == Kind::History {
            self.saved.lost.remove(&name.1);
        }
    }

    fn keep(&mut self, which: impl Fn(&Name) -> bool) {
        self.open.retain(|name, _| which(name));
        self.saved.found.retain(&which);
        self.saved.told.retain(&which);
        self.saved.missed.retain(&which);
    }

    /// Those of `kind` found and not mended, to be looked at again.
    pub(super) fn of(&self, kind: Kind) -> BTreeSet<String> {
        let found = self.saved.found.iter().filter(|(of, _)| *of == kind);
        found.map(|(_, id)| id.clone()).collect()
    }

    /// Those of `kind` that could not be compared when they last were to be.
    pub(super) fn missed_of(&self, kind: Kind) -> BTreeSet<String> {
        let missed = self.saved.missed.iter().filter(|(of, _)| *of == kind);
        missed.map(|(_, id)| id.clone()).collect()
    }

    pub(super) fn lost(&self, chat: &str) -> Option<Lost> {
        self.saved.lost.get(chat).copied()
    }

    /// The log lacks this of `chat`, over a restart too.
    pub(super) fn loses(&mut self, chat: &str, lost: Lost) {
        if self.saved.lost.insert(chat.to_owned(), lost) != Some(lost) {
            self.save();
        }
    }

    /// The chat `id` was deleted.
    pub(super) fn forget(&mut self, id: &str) {
        self.keep(|(_, of)| of != id);
        self.saved.lost.remove(id);
    }

    /// The log has these chats alone: one deleted as the worker ended is among none.
    pub(super) fn only_chats(&mut self, chats: &BTreeSet<&str>) {
        self.keep(|(kind, id)| !kind.of_chats() || chats.contains(id.as_str()));
        self.saved.lost.retain(|id, _| chats.contains(id.as_str()));
    }

    pub(super) fn copied(&self) -> Option<&Position> {
        self.saved.copied.as_ref()
    }

    /// The copy, which stands at `at`, is being compared: those of `chats` it does not come to have
    /// their turn the next time, and of the others only what changes after `at`.
    pub(super) fn copy_compares(&mut self, at: Position, chats: &[String]) {
        for chat in chats {
            self.missed(Kind::Copy, chat);
        }
        self.saved.copied = Some(at);
    }

    /// The copy was compared as a whole.
    pub(super) fn copy_compared(&mut self, now_ms: i64) {
        self.saved.copied_ms = now_ms;
        self.save();
    }

    /// The copy went on, or has all there is; or its coordinator refuses this computer's.
    pub(super) fn copy_goes(&mut self, refused: bool) {
        self.saved.stood_ms = 0;
        self.copy.refused = refused;
    }

    /// The copy is to be compared once it has caught up. `wanted` where there is a coordinator; one
    /// that is not `linked`, as while its computer is off, takes none, and that is not wrong.
    pub(super) fn ask_copy(&mut self, wanted: bool, linked: bool, now: Instant) {
        self.copy.asked = true;
        let before = self.copy.looked.replace(now);
        if !wanted || self.copy.refused {
            self.saved.stood_ms = 0;
        } else if let Some(before) = before.filter(|_| linked) {
            let stood = now.saturating_duration_since(before).as_millis();
            self.saved.stood_ms += i64::try_from(stood).unwrap_or(DAY_MS);
        }
        let stuck = self.saved.stood_ms >= DAY_MS;
        self.looked(Kind::Stuck, "all", stuck, now);
    }

    /// Whether the copy is still to be compared, once.
    pub(super) fn copy_asked(&mut self) -> bool {
        std::mem::take(&mut self.copy.asked)
    }

    pub(super) fn app_compared(&mut self, now_ms: i64) {
        self.saved.app_ms = now_ms;
    }

    /// Whether the owner is to be told of `name` once it lasted.
    fn tells(&self, name: &Name, now_ms: i64) -> bool {
        self.tells
            && now_ms - self.saved.began_ms >= DAY_MS
            && name.0.told()
            && !self.saved.told.contains(name)
            // A new form of record may come up in one chat after another.
            && (name.0 != Kind::Words || now_ms - self.saved.words_ms >= DAY_MS)
    }

    /// Whether something found is still to be said or told: it is looked at again sooner.
    pub(super) fn waits(&self, now_ms: i64, now: Instant) -> bool {
        self.open.iter().any(|(name, open)| {
            now.saturating_duration_since(open.last) < LEFT
                && (!open.said || self.tells(name, now_ms))
        })
    }

    /// What is to be said now. The owner is told once [`Self::told`] says so.
    pub(super) fn say(&mut self, now_ms: i64) -> Said {
        let mut said = Said::default();
        let daily = now_ms - self.saved.line_ms >= DAY_MS;
        let mut new: BTreeMap<Kind, Vec<&str>> = BTreeMap::new();
        let mut long: BTreeMap<Kind, usize> = BTreeMap::new();
        let lasted = |open: &Open| open.last.duration_since(open.since);
        for (name, open) in &self.open {
            if lasted(open) >= STAYS && (daily || !open.said) {
                new.entry(name.0).or_default().push(&name.1);
            }
            if lasted(open) >= LONG && self.tells(name, now_ms) {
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
            said.lines.push(self.daily(!new.is_empty()));
            self.compared.clear();
            self.saved.line_ms = now_ms;
        }
        for open in self.open.values_mut() {
            open.said |= lasted(open) >= STAYS;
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

    /// The daily line: what was compared, what was not, and that all is well only if all was.
    fn daily(&self, above: bool) -> String {
        let count = |kind| self.compared.iter().filter(|(of, _)| *of == kind).count();
        // Never compared is 0.
        let since = self.saved.line_ms.max(1);
        let mut missed = Vec::new();
        for (kind, what) in [
            (Kind::History, "chats with their history"),
            (Kind::NotKept, "conversations with the log"),
            (Kind::Copy, "chats with the coordinator's copy"),
            (Kind::Loading, "chats the app is still to read"),
            (Kind::NoConversation, "chats of the app with the history"),
        ] {
            let of = self.saved.missed.iter().filter(|name| name.0 == kind);
            match of.filter(|name| !self.compared.contains(name)).count() {
                0 => {}
                count => missed.push(format!("{count} {what}")),
            }
        }
        if self.saved.copied_ms < since {
            missed.push("the coordinator's copy as a whole".into());
        }
        if self.saved.app_ms < since {
            missed.push("the app".into());
        }
        let what = if above {
            "the above differ"
        } else if self.saved.found.is_empty() && missed.is_empty() {
            "all is well"
        } else {
            "nothing is known to stay wrong"
        };
        let missed = match missed.is_empty() {
            true => String::new(),
            false => format!("; not compared: {}", missed.join(", ")),
        };
        format!(
            "Message log check: {what}; compared since the last such line: {} chats with their \
             history, {} with the coordinator's copy, {} of the app{missed}",
            count(Kind::History),
            count(Kind::Copy),
            count(Kind::Loading)
        )
    }

    /// The owner was told of these.
    pub(super) fn told(&mut self, said: Said, now_ms: i64) {
        if said.told.iter().any(|name| name.0 == Kind::Words) {
            self.saved.words_ms = now_ms;
        }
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

        fn everything_compared(&mut self, now_ms: i64) {
            self.findings.copy_compared(now_ms);
            self.findings.app_compared(now_ms);
        }

        /// Says and tells, as the check does; the lines but for the daily one, and the alert.
        fn say(&mut self, now_ms: i64) -> (Vec<String>, Option<String>) {
            let mut said = self.findings.say(now_ms);
            let lines = std::mem::take(&mut said.lines);
            let alert = said.alert.clone();
            self.findings.told(said, now_ms);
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
        assert!(clock.findings.waits(later, clock.at(1)));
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
        assert!(!clock.findings.waits(later, clock.at(30)));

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
        assert!(!clock.findings.waits(HOUR_MS, clock.at(60)));
        assert!(clock.findings.waits(2 * DAY_MS, clock.at(60)));
        // Not looked at for long, it is not waited for.
        assert!(!clock.findings.waits(2 * DAY_MS, clock.at(130)));
        assert!(clock.say(2 * DAY_MS).1.is_some());
    }

    #[test]
    fn a_chat_whose_conversation_is_gone_is_said_and_never_told() {
        let mut clock = Clock::new();
        let gone = BTreeMap::from([("7".to_owned(), Look::Wrong)]);
        for minutes in [0, 60] {
            let now = clock.at(minutes);
            clock
                .findings
                .looked_at_all(Kind::NoConversation, &gone, now);
        }
        let (lines, alert) = clock.say(2 * DAY_MS);
        assert_eq!((lines.len(), alert), (1, None));
        assert!(!clock.findings.waits(2 * DAY_MS, clock.at(60)));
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
        clock.everything_compared(HOUR_MS / 2);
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

    #[test]
    fn all_is_well_only_when_all_was_compared() {
        let mut clock = Clock::new();
        let line = |clock: &mut Clock, day: i64| {
            let said = clock.findings.say(day * DAY_MS + HOUR_MS + 1).lines;
            assert_eq!(said.len(), 1);
            said.into_iter().next().unwrap()
        };
        let said = line(&mut clock, 0);
        assert!(!said.contains("all is well"));
        assert!(said.ends_with("not compared: the coordinator's copy as a whole, the app"));

        // One that could not be compared is named by number, over a restart too, until it was.
        clock.everything_compared(DAY_MS);
        clock.findings.missed(Kind::History, "a");
        let now = clock.at(0);
        let app = BTreeMap::from([("7".to_owned(), Look::Unknown), ("8".into(), Look::Right)]);
        clock.findings.looked_at_all(Kind::Loading, &app, now);
        clock.restart();
        assert_eq!(clock.findings.missed_of(Kind::History), ["a".into()].into());
        let said = line(&mut clock, 1);
        let missed = "not compared: 1 chats with their history, 1 chats the app is still to read";
        assert!(
            !said.contains("all is well") && said.ends_with(missed),
            "{said}"
        );
        clock.everything_compared(2 * DAY_MS);
        let now = clock.at(10);
        clock.findings.looked(Kind::History, "a", false, now);
        clock
            .findings
            .looked_at_all(Kind::Loading, &BTreeMap::new(), now);
        assert!(line(&mut clock, 2).contains("all is well"));
        // Nor with something wrong that is too new to be named.
        clock.everything_compared(3 * DAY_MS);
        clock.wrong(Kind::Copy, "a", 20);
        assert!(line(&mut clock, 3).contains("nothing is known to stay wrong"));
    }

    #[test]
    fn what_was_found_is_known_after_a_restart_with_the_entry_missing() {
        let mut clock = Clock::new();
        let lost: Lost = serde_json::from_str(r#"{"ts_ms": 5, "kind": "reply"}"#).unwrap();
        clock.wrong(Kind::History, "a", 0);
        clock.findings.loses("a", lost);
        // Saved as it was found, not at the next look.
        let path = clock.folder.path().join("check.json");
        clock.findings = Findings::open(path, 5, true);
        assert_eq!(clock.findings.of(Kind::History), ["a".into()].into());
        assert_eq!(clock.findings.lost("a"), Some(lost));
        // What cannot be looked at stays found, and grows no older.
        clock.wrong(Kind::History, "a", 0);
        clock.wrong(Kind::Loading, "7", 0);
        let unknown = BTreeMap::from([("7".to_owned(), Look::Unknown)]);
        let now = clock.at(20);
        clock.findings.looked_at_all(Kind::Loading, &unknown, now);
        clock.wrong(Kind::Loading, "7", 40);
        assert_eq!(clock.say(3 * DAY_MS), (vec![], None));
        assert_eq!(clock.findings.of(Kind::Loading), ["7".into()].into());

        clock.findings.only_chats(&["b"].into());
        assert!(clock.findings.of(Kind::History).is_empty());
        assert_eq!(clock.findings.lost("a"), None);
        assert_eq!(clock.findings.of(Kind::Loading).len(), 1);
    }

    #[test]
    fn records_without_words_are_told_once_a_day_at_most() {
        let mut clock = Clock::new();
        let mut found = |id: &str, minutes: u64, now_ms: i64| {
            clock.wrong(Kind::Words, id, minutes);
            clock.wrong(Kind::Words, id, minutes + 30);
            let told = clock.say(now_ms).1.is_some();
            (told, clock.findings.waits(now_ms, clock.at(minutes + 30)))
        };
        let day = 3 * DAY_MS;
        assert_eq!(found("a", 0, day), (true, false));
        // Another chat's wait for the next day, and nothing is looked at sooner for them.
        assert_eq!(found("b", 60, day + HOUR_MS), (false, false));
        assert_eq!(found("b", 120, day + DAY_MS), (true, false));
    }

    #[test]
    fn a_copy_that_stands_still_for_a_day_is_found() {
        let mut clock = Clock::new();
        let looks = |clock: &mut Clock, hour: u64, wanted: bool, linked: bool| {
            let now = clock.at(hour * 60);
            clock.findings.ask_copy(wanted, linked, now);
            !clock.findings.of(Kind::Stuck).is_empty()
        };
        let hour = |clock: &mut Clock, hour: u64, wanted| looks(clock, hour, wanted, true);
        assert!(!(0..24).any(|n| hour(&mut clock, n, true)));
        assert!(hour(&mut clock, 24, true));
        clock.findings.copy_goes(false);
        assert!(!hour(&mut clock, 25, true));
        // Never without a coordinator, or with one that takes none.
        assert!(!(26..80).any(|n| hour(&mut clock, n, false)));
        clock.findings.copy_goes(true);
        assert!(!(80..130).any(|n| hour(&mut clock, n, true)));
        // Nor while its computer is off, however long.
        clock.findings.copy_goes(false);
        assert!(!(130..200).any(|n| looks(&mut clock, n, true, false)));
    }
}
