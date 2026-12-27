//! Team updates for managers on other workers. Each is kept under a request ID
//! from before it is first sent until that worker answers: out of reach, it is
//! asked again, a restart of either worker between or not, and tells the
//! manager once. `updates.json` holds which member, its project and provider,
//! what happened and when, never a word of it: a reply is read again from its
//! transcript.

use super::{Event, Kind, SAME_EVENT_MS, Share};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    time::{Duration, Instant},
};

const FILE: &str = "updates.json";
const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// The most events kept; past them the oldest go to the owner.
const LIMIT: usize = 1024;
/// How long an update waits for its manager's worker before the owner is
/// alerted instead: less than that worker remembers a request ID.
pub const KEEP: Duration = Duration::from_secs(20 * 60 * 60);
/// How long a question or an error waits so: its agent stands still for it.
const STANDS: Duration = Duration::from_secs(60 * 60);
/// How soon one is asked again, twice as long each time up to [`SLOWEST`].
const FIRST: Duration = Duration::from_secs(2);
const SLOWEST: Duration = Duration::from_secs(60);
/// How long a reply's transcript has to be read again.
const READ: Duration = Duration::from_secs(20);
/// How far back in it a reply is looked for.
const REPLIES: usize = 400;

/// What became of an update sent to a manager on another worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    Taken,
    /// Its worker answered that the manager did not take it, or is no more.
    Refused(String),
    /// Its worker did not answer: to be asked again.
    Away {
        why: String,
        /// Whether the manager may have been told.
        may_have_run: bool,
    },
}

/// One event for one manager, as the file has it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Line {
    member: String,
    process: String,
    provider: String,
    project: String,
    kind: Kind,
    anchor: String,
    at_ms: i64,
    kept_ms: i64,
    background: usize,
    superseded: usize,
    members_left: usize,
    /// Another manager took it: the owner needs no alert.
    taken: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Lines {
    manager: String,
    id: String,
    events: Vec<Line>,
}

/// One notice to one manager, under one request ID.
pub(super) struct Update {
    pub(super) manager: String,
    pub(super) id: String,
    pub(super) events: Vec<Share>,
    /// When its first event was kept.
    kept_ms: i64,
    /// Nothing of it was sent: later events may join it.
    pub(super) unsent: bool,
}

/// When a manager's worker is asked again.
struct Pace {
    next: Instant,
    delay: Duration,
}

/// An event the last worker kept for `manager`.
struct Known {
    manager: String,
    member: String,
    kind: Kind,
    at_ms: i64,
    anchor: String,
}

/// The updates kept, oldest first.
#[derive(Default)]
pub(super) struct Updates {
    list: Vec<Update>,
    paces: HashMap<String, Pace>,
    /// What the last worker kept, for each manager: a listing may show this
    /// one the same events as new.
    known: Vec<Known>,
    /// The questions and errors, by process and time, that kept their member
    /// for [`STANDS`] no longer: it was answered, and went on.
    went_on: HashSet<(String, i64)>,
    /// Events for the owner that a restart left without their alert, and when
    /// each came to be: kept until the owner's alerts go out, for [`KEEP`].
    owner: Vec<(Event<()>, i64)>,
    /// What the last worker kept could not be read.
    pub(super) unread: bool,
}

impl Updates {
    /// What the last worker kept, each event given its place by `place`, which
    /// also hears whether another manager took it.
    pub(super) fn load(dir: &Path, mut place: impl FnMut(&Event<()>, bool) -> u64) -> Self {
        let mut updates = Self::default();
        let kept: Vec<Lines> = vendetta_protocol_rt::load_json(&dir.join(FILE), MAX_BYTES)
            .unwrap_or_else(|error| {
                eprintln!("Manager relay: updates kept before a restart are not known: {error:#}");
                updates.unread = true;
                Vec::new()
            });
        for lines in kept {
            if lines.manager.is_empty() {
                let events = lines.events.into_iter();
                updates.owner.extend(events.map(|line| {
                    let at_ms = line.kept_ms;
                    (line.event(), at_ms)
                }));
                continue;
            }
            let kept_ms = lines.events.iter().map(|line| line.kept_ms).min();
            let events: Vec<Share> = lines
                .events
                .into_iter()
                .map(|line| {
                    let taken = line.taken;
                    let event = line.event();
                    updates.known.push(Known {
                        manager: lines.manager.clone(),
                        member: event.member.clone(),
                        kind: event.kind,
                        at_ms: event.at_ms,
                        anchor: event.anchor.clone(),
                    });
                    let id = place(&event, taken);
                    Share { id, event }
                })
                .collect();
            updates.list.push(Update {
                manager: lines.manager,
                id: lines.id,
                events,
                kept_ms: kept_ms.unwrap_or_default(),
                unsent: false,
            });
        }
        updates
    }

    /// Keeps `event` for the owner until [`Self::for_owner`].
    pub(super) fn owe(&mut self, event: Event<()>, now_ms: i64) {
        self.owner.push((event, now_ms));
    }

    pub(super) fn owes(&self) -> bool {
        !self.owner.is_empty()
    }

    /// The events kept for the owner, taken; one kept too long says nothing any more.
    pub(super) fn for_owner(&mut self, now_ms: i64) -> impl Iterator<Item = Event<()>> + use<> {
        let keep = i64::try_from(KEEP.as_millis()).unwrap_or(i64::MAX);
        let events = std::mem::take(&mut self.owner).into_iter();
        events
            .filter(move |(_, at_ms)| now_ms.saturating_sub(*at_ms) < keep)
            .map(|(event, _)| event)
    }

    /// Whether the last worker kept `event` for `manager`. Two turns may end
    /// within the time one event is dated apart: their replies tell them apart.
    pub(super) fn knows<T>(&self, manager: &str, event: &Event<T>) -> bool {
        self.known.iter().any(|known| {
            known.manager == manager
                && known.member == event.member
                && known.kind == event.kind
                && known.at_ms.abs_diff(event.at_ms) < SAME_EVENT_MS
                && (known.anchor.is_empty()
                    || event.anchor.is_empty()
                    || known.anchor == event.anchor)
        })
    }

    /// Keeps `events` for `manager`, with those of an update none of which was
    /// sent. What is over [`LIMIT`] is given back.
    pub(super) fn keep(&mut self, manager: String, events: Vec<Share>, now_ms: i64) -> Vec<Update> {
        let open = |update: &&mut Update| update.unsent && update.manager == manager;
        match self.list.iter_mut().find(open) {
            Some(update) => update.events.extend(events),
            None => {
                let id = vendetta_protocol_rt::process::uuid().unwrap_or_else(|_| {
                    format!("{now_ms}-{}", events.first().map_or(0, |event| event.id))
                });
                self.list.push(Update {
                    manager,
                    id,
                    events,
                    kept_ms: now_ms,
                    unsent: true,
                });
            }
        }
        let mut over = Vec::new();
        while self.list.len() > 1
            && self
                .list
                .iter()
                .map(|update| update.events.len())
                .sum::<usize>()
                > LIMIT
        {
            over.push(self.list.remove(0));
        }
        over
    }

    /// The events that waited too long, taken: all of an update kept for
    /// [`KEEP`], and each question or error of a manager out of reach that its
    /// member has stood still for since [`STANDS`], as `stands_still` says once.
    pub(super) fn expired(
        &mut self,
        now_ms: i64,
        mut stands_still: impl FnMut(&Event<()>) -> bool,
    ) -> Vec<Share> {
        let since = |at_ms: i64| u128::from(now_ms.saturating_sub(at_ms).unsigned_abs());
        let keep = vendetta_protocol::deadline("RELAY_KEEP", KEEP).as_millis();
        let stands = vendetta_protocol::deadline("RELAY_STANDS", STANDS).as_millis();
        // When each member last did anything a manager waits to hear.
        let mut last: HashMap<String, i64> = HashMap::new();
        for Share { event, .. } in self.list.iter().flat_map(|update| &update.events) {
            let at_ms = last.entry(event.process.clone()).or_default();
            *at_ms = event.at_ms.max(*at_ms);
        }
        let went_on = &mut self.went_on;
        let mut late = |event: &Event<()>| {
            let named = (event.process.clone(), event.at_ms);
            if since(event.at_ms) < stands || went_on.contains(&named) {
                return false;
            }
            let still = stands_still(event);
            if !still {
                went_on.insert(named);
            }
            still
        };
        let mut gone = Vec::new();
        for update in &mut self.list {
            let old = since(update.kept_ms) >= keep;
            let away = self.paces.contains_key(&update.manager);
            let (over, left) = std::mem::take(&mut update.events).into_iter().partition(
                |Share { event, .. }| {
                    old || away
                        && matches!(event.kind, Kind::Question | Kind::Error)
                        && last.get(&event.process) == Some(&event.at_ms)
                        && late(event)
                },
            );
            update.events = left;
            gone.extend::<Vec<Share>>(over);
        }
        self.list.retain(|update| !update.events.is_empty());
        if self.list.is_empty() {
            self.went_on.clear();
        }
        gone
    }

    /// When the next update is to be sent.
    pub(super) fn next(&self, now: Instant) -> Option<Instant> {
        let due = |update: &Update| {
            self.paces
                .get(&update.manager)
                .map_or(now, |pace| pace.next)
        };
        self.list.iter().map(due).min()
    }

    /// The oldest update of a manager whose time to be asked came, taken: to be
    /// put back ([`Self::back`]) while its worker is away.
    pub(super) fn due(&mut self, now: Instant) -> Option<Update> {
        let at = self.list.iter().position(|update| {
            self.paces
                .get(&update.manager)
                .is_none_or(|pace| now >= pace.next)
        })?;
        Some(self.list.remove(at))
    }

    /// `update`, whose worker is away, waits for its manager's next time.
    /// Whether this is the first time in a row.
    pub(super) fn back(&mut self, update: Update) -> bool {
        let slowest = vendetta_protocol::timer("RELAY_AGAIN", SLOWEST);
        let first = FIRST.min(slowest);
        let pace = self.paces.get(&update.manager);
        let new = pace.is_none();
        let delay = pace.map_or(first, |pace| (pace.delay * 2).min(slowest));
        let next = Instant::now() + delay;
        self.paces
            .insert(update.manager.clone(), Pace { next, delay });
        let at = |kept: &Update| kept.manager == update.manager;
        let at = self.list.iter().position(at).unwrap_or(self.list.len());
        self.list.insert(at, update);
        new
    }

    /// `manager`'s worker answered: its next update goes at once.
    pub(super) fn reached(&mut self, manager: &str) {
        self.paces.remove(manager);
    }

    /// Writes what is kept, and of which events another manager took each.
    pub(super) fn save(&self, dir: &Path, taken: impl Fn(u64) -> bool) {
        // The owner's name no manager.
        let owed = (!self.owner.is_empty()).then(|| Lines {
            manager: String::new(),
            id: String::new(),
            events: (self.owner.iter())
                .map(|(event, at_ms)| Line::of(event, *at_ms, false))
                .collect(),
        });
        let lines: Vec<Lines> = self
            .list
            .iter()
            .map(|update| Lines {
                manager: update.manager.clone(),
                id: update.id.clone(),
                events: update
                    .events
                    .iter()
                    .map(|told| Line::of(&told.event, update.kept_ms, taken(told.id)))
                    .collect(),
            })
            .chain(owed)
            .collect();
        let written = serde_json::to_vec(&lines)
            .map_err(anyhow::Error::from)
            .and_then(|raw| vendetta_protocol_rt::write_private(&dir.join(FILE), &raw));
        if let Err(error) = written {
            eprintln!("Manager relay: kept updates are in memory alone: {error:#}");
        }
    }
}

impl Line {
    fn of(event: &Event<()>, kept_ms: i64, taken: bool) -> Self {
        Self {
            member: event.member.clone(),
            process: event.process.clone(),
            provider: event.provider.clone(),
            project: event.project.clone(),
            kind: event.kind,
            anchor: event.anchor.clone(),
            at_ms: event.at_ms,
            kept_ms,
            background: event.background,
            superseded: event.superseded,
            members_left: event.members_left,
            taken,
        }
    }

    /// The event without its words, which [`reread`] finds.
    fn event(self) -> Event<()> {
        Event {
            managers: Vec::new(),
            member: self.member,
            process: self.process,
            title: String::new(),
            provider: self.provider,
            project: self.project,
            kind: self.kind,
            text: String::new(),
            anchor: self.anchor,
            at_ms: self.at_ms,
            change: None,
            background: self.background,
            hold: false,
            superseded: self.superseded,
            members_left: self.members_left,
            fallback: None,
        }
    }
}

/// Whether `event`'s reply, left out by a restart, is still to be read again.
pub(super) fn unread_reply(event: &Event<()>) -> bool {
    event.kind == Kind::Finished && event.text.is_empty() && !event.anchor.is_empty()
}

/// Reads again what a restart left out of `events`: their members' titles, as
/// `titles` lists them, and finished turns' replies, for at most [`READ`].
pub(super) fn reread(events: &mut [Share], titles: &HashMap<String, String>) {
    let names = crate::agents::names::current();
    let until = Instant::now() + READ;
    for Share { event, .. } in events {
        if event.title.is_empty()
            && let Some(title) = names.get(&event.member).or(titles.get(&event.member))
        {
            event.title.clone_from(title);
        }
        if !unread_reply(event) {
            continue;
        }
        let Some((provider, session)) = vendetta_protocol::conversation_identity(&event.member)
        else {
            continue;
        };
        let (provider, session) = (provider.to_owned(), session.to_owned());
        let anchor = event.anchor.clone();
        let left = until.saturating_duration_since(Instant::now());
        let read =
            crate::agents::harness_link::within(left, move || reply(&provider, &session, &anchor));
        event.text = read.flatten().unwrap_or_default();
    }
}

/// The reply of a conversation that `anchor` names.
fn reply(provider: &str, session: &str, anchor: &str) -> Option<String> {
    // As a worker starts, so do its harnesses.
    crate::agents::harness_link::held(provider).ok()?;
    let entries =
        crate::agents::transcripts::history(provider, session, None, REPLIES, false).ok()??;
    let named = |entry: &crate::agents::transcripts::HistoryEntry| match &entry.anchor {
        Some(own) => own == anchor,
        None => vendetta_protocol::reference::reply_anchor(&entry.text) == anchor,
    };
    let mut replies = entries.into_iter().rev().filter(|entry| !entry.owner);
    replies.find(named).map(|entry| entry.text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(member: &str, at_ms: i64) -> Event<()> {
        Line {
            member: member.into(),
            process: "p".into(),
            provider: "fixture".into(),
            project: "web".into(),
            kind: Kind::Finished,
            anchor: "a".into(),
            at_ms,
            kept_ms: 0,
            background: 0,
            superseded: 0,
            members_left: 0,
            taken: false,
        }
        .event()
    }

    fn share(id: u64, member: &str, at_ms: i64) -> Share {
        Share {
            id,
            event: Event {
                title: "Private title".into(),
                text: "private words".into(),
                ..event(member, at_ms)
            },
        }
    }

    #[test]
    fn a_restart_keeps_an_update_under_its_id_and_never_its_words() {
        let dir = tempfile::tempdir().unwrap();
        let mut updates = Updates::default();
        updates.keep("m".into(), vec![share(1, "a", 10), share(2, "b", 20)], 5);
        let id = updates.list[0].id.clone();
        updates.save(dir.path(), |id| id == 2);
        let raw = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(!raw.to_lowercase().contains("private"), "{raw}");

        let mut taken = Vec::new();
        let mut left = Updates::load(dir.path(), |event, other| {
            taken.push((event.member.clone(), other));
            7
        });
        assert_eq!(taken, [("a".to_owned(), false), ("b".to_owned(), true)]);
        assert!(left.knows("m", &event("a", 11)) && !left.knows("other", &event("a", 11)));
        assert!(!left.knows("m", &event("a", 10_000)), "a later turn");
        let turn = |anchor: &str| Event {
            anchor: anchor.into(),
            ..event("a", 11)
        };
        assert!(!left.knows("m", &turn("b")), "another turn as it ended");
        assert!(left.knows("m", &turn("")), "its reply is not read yet");
        let update = left.due(Instant::now()).unwrap();
        assert_eq!((update.id, update.unsent), (id, false));
        assert!(left.due(Instant::now()).is_none());
        // One nobody knows how far it got is told as it was.
        left.keep("m".into(), vec![share(3, "c", 30)], 5);
        assert_eq!(left.list.len(), 1);
    }

    #[test]
    fn what_was_not_sent_goes_in_one_update_and_what_may_have_been_goes_first() {
        let mut updates = Updates::default();
        updates.keep("m".into(), vec![share(1, "a", 10)], 0);
        updates.keep("m".into(), vec![share(2, "b", 20)], 1);
        assert_eq!(updates.list.len(), 1, "one notice for both");
        let mut sent = updates.due(Instant::now()).unwrap();
        sent.unsent = false;
        assert!(updates.back(sent), "said once");
        updates.keep("m".into(), vec![share(3, "c", 30)], 2);
        assert_eq!(updates.list.len(), 2, "it may have been told without this");
        assert!(updates.due(Instant::now()).is_none(), "both wait");
        updates.keep("other".into(), vec![share(4, "d", 30)], 2);
        assert_eq!(updates.due(Instant::now()).unwrap().manager, "other");
        updates.reached("m");
        assert_eq!(updates.due(Instant::now()).unwrap().events.len(), 2);
    }

    #[test]
    fn a_question_its_agent_stands_still_for_waits_an_hour() {
        let asked = |id, member: &str, kind, at_ms| {
            let mut share = share(id, member, at_ms);
            share.event.kind = kind;
            share.event.process = member.into();
            share
        };
        let mut updates = Updates::default();
        let events = vec![
            asked(1, "asks", Kind::Question, 0),
            asked(2, "failed", Kind::Error, 10),
            asked(3, "done", Kind::Finished, 0),
            asked(4, "answered", Kind::Question, 0),
            asked(5, "answered", Kind::Finished, 5),
        ];
        updates.keep("m".into(), events, 0);
        let hour = i64::try_from(STANDS.as_millis()).unwrap();
        let ids = |gone: Vec<Share>| gone.iter().map(|share| share.id).collect::<Vec<_>>();
        assert!(
            updates.expired(hour, |_| true).is_empty(),
            "not asked for yet"
        );
        let update = updates.due(Instant::now()).unwrap();
        updates.back(update);
        assert!(updates.expired(hour - 1, |_| true).is_empty());
        assert_eq!(ids(updates.expired(hour, |_| true)), [1]);
        assert_eq!(ids(updates.expired(hour + 10, |_| true)), [2]);
        let keep = i64::try_from(KEEP.as_millis()).unwrap();
        assert_eq!(ids(updates.expired(keep, |_| true)), [3, 4, 5]);
    }

    /// Its answered agent is at work: no later event of its is kept yet.
    #[test]
    fn a_question_answered_meanwhile_is_no_alert_after_the_hour() {
        let mut updates = Updates::default();
        let mut asked = share(1, "a", 0);
        asked.event.kind = Kind::Question;
        updates.keep("m".into(), vec![asked], 0);
        let update = updates.due(Instant::now()).unwrap();
        updates.back(update);
        let hour = i64::try_from(STANDS.as_millis()).unwrap();
        let mut looked = 0;
        for at in [hour - 1, hour, hour + 1] {
            let gone = updates.expired(at, |_| {
                looked += 1;
                false
            });
            assert!(gone.is_empty());
        }
        assert_eq!(looked, 1, "asked once, at the hour");
        let keep = i64::try_from(KEEP.as_millis()).unwrap();
        assert_eq!(updates.expired(keep, |_| true).len(), 1);
    }

    /// No plugin takes the owner's alerts yet, and the worker may restart again.
    #[test]
    fn what_the_owner_is_owed_is_kept_across_a_restart_until_it_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let mut updates = Updates::default();
        updates.keep("m".into(), vec![share(1, "a", 10)], 5);
        updates.owe(share(2, "b", 20).event, 7);
        updates.save(dir.path(), |_| false);
        let raw = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(!raw.to_lowercase().contains("private"), "{raw}");
        let mut managers = 0;
        let mut left = Updates::load(dir.path(), |_, _| {
            managers += 1;
            1
        });
        assert_eq!((managers, left.list.len()), (1, 1), "no manager's");
        assert!(left.owes());
        let owed: Vec<_> = left.for_owner(8).collect();
        assert_eq!(owed.len(), 1);
        assert_eq!((&*owed[0].member, owed[0].at_ms), ("b", 20));
        assert!(!left.owes(), "told once");
        left.owe(event("b", 20), 7);
        let keep = i64::try_from(KEEP.as_millis()).unwrap();
        assert_eq!(left.for_owner(7 + keep).count(), 0, "nobody listened");
    }

    #[test]
    fn a_file_that_cannot_be_read_says_so() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!Updates::load(dir.path(), |_, _| 1).unread, "none yet");
        std::fs::write(dir.path().join(FILE), "[{").unwrap();
        assert!(Updates::load(dir.path(), |_, _| 1).unread);
    }

    #[test]
    fn one_that_waited_too_long_is_given_back() {
        let mut updates = Updates::default();
        updates.keep("m".into(), vec![share(1, "a", 10)], 0);
        let keep = i64::try_from(KEEP.as_millis()).unwrap();
        assert!(updates.expired(keep - 1, |_| true).is_empty());
        assert_eq!(updates.expired(keep, |_| true).len(), 1);
        assert!(updates.list.is_empty());
        for at in 0..=LIMIT {
            let manager = format!("m{at}");
            let over = updates.keep(manager, vec![share(1, "a", 10)], 0);
            assert_eq!(over.len(), usize::from(at == LIMIT), "{at}");
        }
    }
}
