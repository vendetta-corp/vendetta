//! The manager relay. A muted team member's finished turns, questions,
//! approvals, errors, and exit reach every one of its managers instead of the
//! owner: events close together go in one prompt per manager, through
//! `send_message`'s guards, so the managers can tell the owner what matters.
//! An event no manager takes goes back to be the owner's alert. One for a
//! manager on another worker waits for that worker (`away.rs`). A muted manager
//! in others' teams is a member like any: its events reach its own managers
//! only, never one further up. A finished turn, a question, or an error a
//! manager was told of and has not acted on since is told again once,
//! `[teams] remind_after` later.

mod away;
mod moot;
mod notice;
mod quiet;
mod reminders;
#[cfg(test)]
mod tests;

pub use away::{KEEP, Told};
pub(in crate::agents) use moot::untold;
pub use moot::{About, Left, Part, joined, left, let_go};
#[cfg(test)]
pub(in crate::agents) use notice::notice;
pub use notice::{from_host, limited, line, quoted};
pub use quiet::{
    begin_quiet, begin_scheduled_quiet, end_quiet, end_scheduled_quiet, end_update_quiet, flag,
    marked_after, observe_quiet, prompted, quiet, update_alerts,
};
pub use reminders::{acted, configure, hold_ms, names};

use away::{Update, Updates, reread, unread_reply};
use notice::{notice as build_notice, reach, reminder};
use reminders::{arm, take_due, waiting};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
    },
    time::{Duration, Instant},
};

/// How long a manager's first event waits for others to share its notice.
pub(in crate::agents) const WINDOW: Duration = Duration::from_secs(20);
/// How often members idle with nothing to do are looked for.
const IDLE_POLL: Duration = Duration::from_secs(60);
/// Events waiting for the relay, beyond which they go to the owner.
const QUEUE: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Finished,
    Question,
    Approval,
    Error,
    /// It hit its provider's usage limit; `text` says when it resets.
    Limited,
    Exited,
}

/// One member's event, and what the owner gets if no manager takes it.
pub struct Event<T> {
    /// The member's managers, each told.
    pub managers: Vec<String>,
    /// The member's conversation and process keys.
    pub member: String,
    pub process: String,
    pub title: String,
    pub provider: String,
    pub project: String,
    pub kind: Kind,
    /// A finished turn's reply, or what a question or error says.
    pub text: String,
    /// A finished turn's reply anchor, over all its text.
    pub anchor: String,
    /// When the agent's state changed, in Unix milliseconds.
    pub at_ms: i64,
    /// Its current change, `(title, link)`, read as its notice goes.
    pub change: Option<(String, String)>,
    /// A finished turn's background work still running, servers aside.
    pub background: usize,
    /// Held up to `[teams] hold_background` for the member's next event,
    /// which replaces it: a turn that ended with that work running.
    pub hold: bool,
    /// The member's earlier finished turns this one replaced, never told.
    pub superseded: usize,
    /// An exited manager's members still in its team.
    pub members_left: usize,
    pub fallback: Option<T>,
}

/// What the owner is alerted of: an event no manager took.
pub enum Returned<T> {
    Alert(T),
    /// One kept before a restart, whose alert is made anew.
    Kept(Box<Event<()>>),
    /// What was kept before a restart could not be read ([`UNREAD`]).
    Unread,
}

/// What the owner is told of updates that could not be read after a restart.
pub const UNREAD: &str = "Updates that waited for managers on other computers could not be read \
    after a restart: a manager there may not know what its members did last.";

/// The relay's thread: takes events, gives back the owner's alerts for
/// those no manager took.
pub struct Relay<T> {
    events: SyncSender<Event<T>>,
    returned: Receiver<Returned<T>>,
    open: Arc<Mutex<Open>>,
    /// Whether an alert of the owner's goes anywhere now.
    owner_hears: Arc<AtomicBool>,
}

/// The processes whose event no manager was told of yet, which a restart
/// would lose: those sent to the relay, and those it holds.
#[derive(Default)]
struct Open {
    sent: Vec<String>,
    held: HashSet<String>,
    /// What `held` owes, and what the last worker's relay still owed.
    owed: BTreeMap<String, Owed>,
    left: BTreeMap<String, Owed>,
}

/// What a restart leaves untold of a member, kept for the next worker: never
/// its text.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Owed {
    /// Its finished turns no manager was told of, and when the last one ended.
    pub turns: usize,
    pub ended_ms: i64,
    /// When an approval asked that its managers were not told of yet: the
    /// owner was.
    pub approval_ms: i64,
}

/// How far apart a hook and a listing may date one event.
const SAME_EVENT_MS: u64 = 2_000;

impl Owed {
    /// What `events` owe, by process: one held for several managers once.
    fn of<'a>(events: impl Iterator<Item = &'a Event<()>>) -> BTreeMap<String, Self> {
        let mut owed: BTreeMap<String, Self> = BTreeMap::new();
        let mut seen = HashSet::new();
        for event in events {
            match event.kind {
                Kind::Finished if seen.insert((&event.process, event.at_ms)) => {
                    let owed = owed.entry(event.process.clone()).or_default();
                    owed.turns += event.superseded + 1;
                    owed.ended_ms = owed.ended_ms.max(event.at_ms);
                }
                Kind::Approval => {
                    owed.entry(event.process.clone()).or_default().approval_ms = event.at_ms;
                }
                _ => {}
            }
        }
        owed
    }

    /// The turns before the one that ended at `at_ms`, which may be the last of these.
    fn before(&self, at_ms: i64) -> usize {
        let same = self.ended_ms.abs_diff(at_ms) < SAME_EVENT_MS;
        self.turns.saturating_sub(usize::from(same))
    }
}

impl<T: Send + 'static> Relay<T> {
    pub fn start(tmux_socket: PathBuf) -> std::io::Result<Self> {
        let (events, incoming) = mpsc::sync_channel(QUEUE);
        let (giveback, returned) = mpsc::channel();
        let open = Arc::<Mutex<Open>>::default();
        let kept = open.clone();
        let owner_hears = Arc::<AtomicBool>::default();
        let hears = owner_hears.clone();
        vendetta_instance::Builder::new()
            .name("manager-relay".into())
            .spawn(move || run(&tmux_socket, &incoming, &giveback, &kept, &hears))?;
        Ok(Self {
            events,
            returned,
            open,
            owner_hears,
        })
    }

    /// Hands an event to its manager's next notice; gives back the owner's
    /// alert when the relay cannot take it.
    pub fn relay(&self, event: Event<T>) -> Option<T> {
        // Its managers hear of it from the computer it lives at; one waiting to move still runs here.
        if super::homes::elsewhere(&event.member)
            .is_some_and(|home| home.state != vendetta_protocol::rpc::homes::HomeState::Waiting)
        {
            return event.fallback;
        }
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        let process = event.process.clone();
        match self.events.try_send(event) {
            Ok(()) => {
                open.sent.push(process);
                None
            }
            Err(TrySendError::Full(event) | TrySendError::Disconnected(event)) => event.fallback,
        }
    }

    /// The processes whose event waits for its managers' notice.
    pub fn waiting(&self) -> HashSet<String> {
        let open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        open.held.iter().chain(&open.sent).cloned().collect()
    }

    /// What the next worker's relay takes up ([`Self::resume`]).
    pub fn owed(&self) -> BTreeMap<String, Owed> {
        let open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        let mut owed = open.left.clone();
        owed.extend(open.owed.clone());
        owed
    }

    /// Takes up what the last worker's relay owed of agents still running: a
    /// member's next finished turn says how many before it went untold.
    pub fn resume(&self, owed: BTreeMap<String, Owed>) {
        let runs = |process: &String| {
            vendetta_protocol::process_identity(process).is_some_and(|(_, _, pid, start)| {
                !crate::agents::history::process_exited(pid, start)
            })
        };
        let left = owed.into_iter().filter(|(process, _)| runs(process));
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        open.left = left.collect();
    }

    /// Whether the last worker told the owner of the approval `process` asked
    /// for at `at_ms`, its managers not yet. One that never reported dates
    /// nothing (0): what it is owed for is what it still waits on. Said once.
    pub fn owner_heard(&self, process: &str, at_ms: i64) -> bool {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        let Some(owed) = open.left.get_mut(process) else {
            return false;
        };
        let heard = owed.approval_ms > 0
            && (at_ms == 0 || owed.approval_ms.abs_diff(at_ms) < SAME_EVENT_MS);
        if heard {
            owed.approval_ms = 0;
        }
        heard
    }

    /// Says whether an alert of the owner's goes anywhere now. What a restart
    /// left without its alert is kept until then.
    pub fn owner_hears(&self, hears: bool) {
        self.owner_hears.store(hears, Ordering::Relaxed);
    }

    /// The owner's alerts for events no manager took, since the last call.
    pub fn returned(&self) -> impl Iterator<Item = Returned<T>> + '_ {
        self.returned.try_iter()
    }
}

/// One manager's copy of an event: its fallback stays with the relay.
struct Share {
    /// The event's place in `Pending`.
    id: u64,
    event: Event<()>,
}

struct Batch {
    manager: String,
    first: Instant,
    events: Vec<Share>,
}

/// An event's owner alert while its managers' notices are out: given back
/// once the last of them is, unless one took it.
struct Pending<T> {
    fallback: Option<Returned<T>>,
    waiting: usize,
    taken: bool,
}

fn run<T>(
    tmux_socket: &std::path::Path,
    incoming: &Receiver<Event<T>>,
    giveback: &mpsc::Sender<Returned<T>>,
    open: &Mutex<Open>,
    owner_hears: &AtomicBool,
) {
    let heartbeat = vendetta_protocol_rt::Heartbeat::new("Manager relay", Duration::from_secs(120));
    let mut control: Option<Box<dyn crate::agents::handle::Handle>> = None;
    let mut batches: Vec<Batch> = Vec::new();
    let mut pending: HashMap<u64, Pending<T>> = HashMap::new();
    let mut next: u64 = 0;
    let state = vendetta_protocol_rt::state_directory();
    // Of one event kept for several managers, the owner hears once.
    let mut placed: HashMap<(String, Kind, i64), u64> = HashMap::new();
    let mut away = Updates::load(&state, |event, taken| {
        let same = (event.member.clone(), event.kind, event.at_ms);
        let id = *placed.entry(same).or_insert_with(|| {
            next += 1;
            next
        });
        let entry = pending.entry(id).or_insert_with(|| Pending {
            fallback: Some(Returned::Kept(Box::new(event.copy()))),
            waiting: 0,
            taken: false,
        });
        entry.waiting += 1;
        entry.taken |= taken;
        id
    });
    drop(placed);
    // Events taken since `open` was last told of them.
    let mut received = 0;
    let window = vendetta_protocol::timer("RELAY_WINDOW", WINDOW);
    // Turns that ended with background work running, each waiting for its
    // member's next event or its time (`hold_background`).
    let mut held: Vec<(String, Share, Instant)> = Vec::new();
    let idle_poll = vendetta_protocol::timer("RELAY_IDLE_POLL", IDLE_POLL);
    let mut polled = Instant::now();
    // How often held turns and the idle poll are looked at, with no batch due sooner.
    let tick = vendetta_protocol::scaled(Duration::from_secs(1));
    loop {
        heartbeat.beat();
        {
            let batched = batches.iter().flat_map(|batch| &batch.events);
            let told = held.iter().map(|(_, told, _)| told).chain(batched);
            let events: Vec<&Event<()>> = told.map(|told| &told.event).collect();
            let mut open = open.lock().unwrap_or_else(|e| e.into_inner());
            open.held = events.iter().map(|event| event.process.clone()).collect();
            open.owed = Owed::of(events.into_iter());
            // Events come in the order they were sent.
            open.sent.drain(..std::mem::take(&mut received));
        }
        // One at a time: the heartbeat and the other notices go between.
        for (events, taken) in tell_away(tmux_socket, &mut control, &mut away) {
            settle(&mut pending, giveback, &mut away, &events, &taken);
            save(&away, &state, &pending);
        }
        if owner_hears.load(Ordering::Relaxed) {
            if std::mem::take(&mut away.unread) {
                let _ = giveback.send(Returned::Unread);
            }
            if away.owes() {
                for event in away.for_owner(chrono::Utc::now().timestamp_millis()) {
                    let _ = giveback.send(Returned::Kept(Box::new(event)));
                }
                save(&away, &state, &pending);
            }
        }
        let now = Instant::now();
        let wait = batches
            .iter()
            .map(|batch| batch.first + window)
            .chain(away.next(now))
            .map(|due| due.saturating_duration_since(now))
            .min()
            .unwrap_or(tick)
            .min(tick);
        match incoming.recv_timeout(wait) {
            Ok(mut event) => {
                received = 1;
                let mut managers = std::mem::take(&mut event.managers);
                managers.dedup();
                // Kept before a restart, which made a listing show it as new.
                let named = managers.len();
                managers.retain(|manager| !away.knows(manager, &event));
                if named > 0 && managers.is_empty() {
                    continue;
                }
                // A member's newer event replaces its held turn, untold.
                let mut superseded = 0;
                held.retain(|(manager, told, _)| {
                    let replaced = managers.contains(manager)
                        && told.event.member == event.member
                        && told.event.process == event.process;
                    if replaced {
                        // Its own turn said again, as when its work ended, is no other.
                        let other = !same_turn(&told.event, &event);
                        superseded = superseded.max(told.event.superseded + usize::from(other));
                    }
                    !replaced
                });
                event.superseded += superseded;
                if matches!(event.kind, Kind::Finished | Kind::Exited) {
                    let mut open = open.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(left) = open.left.remove(&event.process) {
                        event.superseded += left.before(event.at_ms);
                        // Owed until this round's end counts the event itself.
                        open.owed.insert(event.process.clone(), left);
                    }
                }
                if event.hold && !managers.is_empty() {
                    // From the turn's end, so that a restart holds it no longer.
                    let hold = hold_ms().max(0);
                    let since = chrono::Utc::now().timestamp_millis() - event.at_ms;
                    let left = hold - since.clamp(0, hold);
                    let due = Instant::now() + Duration::from_millis(left.unsigned_abs());
                    for manager in managers {
                        let told = Share {
                            id: 0,
                            event: event.copy(),
                        };
                        held.push((manager, told, due));
                    }
                    continue;
                }
                if managers.is_empty() {
                    if let Some(fallback) = event.fallback {
                        let _ = giveback.send(Returned::Alert(fallback));
                    }
                    continue;
                }
                next += 1;
                pending.insert(
                    next,
                    Pending {
                        fallback: event.fallback.take().map(Returned::Alert),
                        waiting: managers.len(),
                        taken: false,
                    },
                );
                for manager in managers {
                    let told = Share {
                        id: next,
                        event: event.copy(),
                    };
                    match batches.iter_mut().find(|batch| batch.manager == manager) {
                        Some(batch) => batch.events.push(told),
                        None => batches.push(Batch {
                            manager,
                            first: Instant::now(),
                            events: vec![told],
                        }),
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        // A held turn whose time came is told as it is, and never again
        // when its work ends.
        let now = Instant::now();
        let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut held)
            .into_iter()
            .partition(|(_, _, due)| now >= *due);
        held = waiting;
        for (manager, told, _) in due {
            let event = &told.event;
            first_telling(&event.member, event.at_ms, &event.anchor, &event.text);
            match batches.iter_mut().find(|batch| batch.manager == manager) {
                Some(batch) => batch.events.push(told),
                None => batches.push(Batch {
                    manager,
                    first: now,
                    events: vec![told],
                }),
            }
        }
        for (manager, events) in take_due(chrono::Utc::now().timestamp_millis()) {
            remind(tmux_socket, &mut control, &manager, events);
        }
        if now.duration_since(polled) >= idle_poll {
            polled = now;
            tell_idle(tmux_socket, &mut control);
        }
        let now = Instant::now();
        let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut batches)
            .into_iter()
            .partition(|batch| now >= batch.first + window);
        batches = waiting;
        for batch in due {
            // A manager on another worker: sent next round, once it is kept.
            if vendetta_protocol::worker_identity(&batch.manager).is_some() {
                let now_ms = chrono::Utc::now().timestamp_millis();
                for over in away.keep(batch.manager, batch.events, now_ms) {
                    settle(&mut pending, giveback, &mut away, &ids(&over.events), &[]);
                }
                save(&away, &state, &pending);
                continue;
            }
            let ids = ids(&batch.events);
            let taken = deliver(tmux_socket, &mut control, batch);
            settle(&mut pending, giveback, &mut away, &ids, &taken);
        }
    }
}

fn ids(events: &[Share]) -> Vec<u64> {
    events.iter().map(|share| share.id).collect()
}

fn save<T>(away: &Updates, state: &std::path::Path, pending: &HashMap<u64, Pending<T>>) {
    away.save(state, |id| {
        pending.get(&id).is_some_and(|entry| entry.taken)
    });
}

/// One manager's notice of the events `ids` is done with, of which it took
/// `taken`: the owner hears of each that was the last of and none took, of one
/// kept before a restart once their alerts go out.
fn settle<T>(
    pending: &mut HashMap<u64, Pending<T>>,
    giveback: &mpsc::Sender<Returned<T>>,
    away: &mut Updates,
    ids: &[u64],
    taken: &[u64],
) {
    for id in ids {
        let Some(entry) = pending.get_mut(id) else {
            continue;
        };
        entry.taken |= taken.contains(id);
        entry.waiting = entry.waiting.saturating_sub(1);
        if entry.waiting == 0 {
            let entry = pending.remove(id).expect("listed");
            match entry.fallback.filter(|_| !entry.taken) {
                Some(Returned::Kept(event)) => {
                    away.owe(*event, chrono::Utc::now().timestamp_millis());
                }
                Some(fallback) => {
                    let _ = giveback.send(fallback);
                }
                None => {}
            }
        }
    }
}

/// Whether two events of one member tell of the same turn: its end's time stays
/// while the work it left comes and goes.
fn same_turn<A, B>(one: &Event<A>, other: &Event<B>) -> bool {
    one.kind == other.kind && one.at_ms == other.at_ms
}

impl<T> Event<T> {
    /// The event as a later update repeats it: its background work may have ended.
    fn later(&self) -> Event<()> {
        Event {
            background: 0,
            ..self.copy()
        }
    }

    /// The event without its fallback, for one manager's notice.
    fn copy(&self) -> Event<()> {
        Event {
            managers: Vec::new(),
            member: self.member.clone(),
            process: self.process.clone(),
            title: self.title.clone(),
            provider: self.provider.clone(),
            project: self.project.clone(),
            kind: self.kind,
            text: self.text.clone(),
            anchor: self.anchor.clone(),
            at_ms: self.at_ms,
            change: self.change.clone(),
            background: self.background,
            hold: self.hold,
            superseded: self.superseded,
            members_left: self.members_left,
            fallback: None,
        }
    }
}

/// Sends a manager its notice once. The events it took: those it read
/// already count as taken; those whose member left its team meanwhile, or
/// in a notice it did not take, do not.
fn deliver(
    tmux_socket: &std::path::Path,
    control: &mut Option<Box<dyn crate::agents::handle::Handle>>,
    batch: Batch,
) -> Vec<u64> {
    let (mut taken, events) = unread(&batch.manager, batch.events);
    if events.is_empty() {
        return taken;
    }
    let told = send(
        tmux_socket,
        control,
        &batch.manager,
        &events,
        |control, text, about| {
            control
                .tell_team_update(&batch.manager, text, about)
                .map_or(Told::Taken, Told::Refused)
        },
    );
    if told == Told::Taken {
        taken.extend(ids(&events));
    }
    taken
}

/// Sends one update kept for a manager on another worker whose time came: the
/// events of those done with, and which of them were taken.
fn tell_away(
    tmux_socket: &std::path::Path,
    control: &mut Option<Box<dyn crate::agents::handle::Handle>>,
    away: &mut Updates,
) -> Vec<(Vec<u64>, Vec<u64>)> {
    let mut done = Vec::new();
    let mut listed = None;
    let expired = away.expired(chrono::Utc::now().timestamp_millis(), |event| {
        let agents = listed.get_or_insert_with(|| match open(tmux_socket, control) {
            Some(control) => agents(control),
            None => Vec::new(),
        });
        stands_still(event, agents)
    });
    if !expired.is_empty() {
        eprintln!(
            "Manager relay: {} events waited too long for a manager's worker",
            expired.len()
        );
        done.push((ids(&expired), Vec::new()));
    }
    let Some(mut update) = away.due(Instant::now()) else {
        return done;
    };
    // As an earlier link left them, they may name a manager it has no more.
    if !crate::agents::shared::is_current(crate::agents::shared::TEAMS) {
        let events = update.events.len();
        if away.back(update) {
            eprintln!("Manager relay: {events} events wait for the coordinator's teams");
        }
        return done;
    }
    // Each time, as its manager may have changed while it waited. One that may
    // have been told keeps its request ID: only that worker knows.
    let all = ids(&update.events);
    let (read, events) = unread(&update.manager, std::mem::take(&mut update.events));
    let left = ids(&events);
    update.events = events;
    let gone: Vec<u64> = all.into_iter().filter(|id| !left.contains(id)).collect();
    if !gone.is_empty() {
        done.push((gone, read));
    }
    if update.events.is_empty() {
        return done;
    }
    if update
        .events
        .iter()
        .any(|share| share.event.title.is_empty() || unread_reply(&share.event))
    {
        let listed = match open(tmux_socket, control) {
            Some(control) => titles(control),
            None => HashMap::new(),
        };
        reread(&mut update.events, &listed);
    }
    let Update { manager, id, .. } = &update;
    let told = send(
        tmux_socket,
        control,
        manager,
        &update.events,
        |control, text, _| control.tell_elsewhere(manager, text, id),
    );
    match told {
        Told::Away { why, may_have_run } => {
            update.unsent &= !may_have_run;
            let events = update.events.len();
            if away.back(update) {
                eprintln!("Manager relay: {events} events wait for a manager: {why}");
            }
        }
        told => {
            away.reached(manager);
            let all = ids(&update.events);
            let taken = if told == Told::Taken {
                all.clone()
            } else {
                Vec::new()
            };
            done.push((all, taken));
        }
    }
    done
}

/// Of `manager`'s `events`, those it read already, by place, and those it is to
/// be told of: what it read needs no notice, and a member that left its team
/// is in neither.
fn unread(manager: &str, events: Vec<Share>) -> (Vec<u64>, Vec<Share>) {
    let teams = crate::agents::teams::current();
    let (read, events): (Vec<Share>, Vec<Share>) = events
        .into_iter()
        .filter(|told| {
            [&told.event.member, &told.event.process]
                .iter()
                .any(|key| teams.manages(manager, key))
        })
        .partition(|told| {
            told.event.kind == Kind::Finished
                && already_read(
                    manager,
                    &told.event.member,
                    &told.event.anchor,
                    told.event.at_ms,
                )
        });
    (ids(&read), events)
}

/// The relay's control handle, opened when first needed.
fn open<'a>(
    tmux_socket: &std::path::Path,
    control: &'a mut Option<Box<dyn crate::agents::handle::Handle>>,
) -> Option<&'a mut (dyn crate::agents::handle::Handle + 'static)> {
    if control.is_none() {
        *control = crate::terminals::terminal::open(Some(tmux_socket.to_path_buf()))
            .ok()
            .map(|host| {
                crate::agents::handle::open(
                    host,
                    crate::agents::handle::Open {
                        local_only: true,
                        for_relay: true,
                        ..Default::default()
                    },
                )
            });
    }
    control.as_deref_mut()
}

/// Sends `manager` the notice of `events` by `tell`, and waits for it to act
/// on what it took.
fn send(
    tmux_socket: &std::path::Path,
    control: &mut Option<Box<dyn crate::agents::handle::Handle>>,
    manager: &str,
    events: &[Share],
    tell: impl FnOnce(&mut dyn crate::agents::handle::Handle, &str, &[About]) -> Told,
) -> Told {
    // A muted sub-manager's flagged reply reaches the managers above it.
    let above = reach(&crate::agents::teams::current(), manager);
    let shown: Vec<Event<()>> = events
        .iter()
        .map(|told| with_change(told.event.copy()))
        .collect();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let told = match open(tmux_socket, control) {
        Some(control) => {
            let waiting = waiting(manager, &idle(control), &shown);
            let (text, about) = build_notice(&shown, &waiting, above, now_ms);
            tell(control, &text, &about)
        }
        None => Told::Refused("No terminal".into()),
    };
    match &told {
        Told::Refused(why) => eprintln!(
            "Manager relay: {} events not taken by a manager: {why}",
            events.len()
        ),
        Told::Taken => arm(manager, &shown, chrono::Utc::now().timestamp_millis()),
        Told::Away { .. } => {}
    }
    told
}

/// Reminds a manager, once, of members' events it was told of and has not
/// acted on since: those still in its team.
fn remind(
    tmux_socket: &std::path::Path,
    control: &mut Option<Box<dyn crate::agents::handle::Handle>>,
    manager: &str,
    events: Vec<Event<()>>,
) {
    let teams = crate::agents::teams::current();
    let events: Vec<Event<()>> = events
        .into_iter()
        .filter(|event| {
            [&event.member, &event.process]
                .iter()
                .any(|key| teams.manages(manager, key))
        })
        .map(with_change)
        .collect();
    if events.is_empty() {
        return;
    }
    let above = reach(&teams, manager);
    let refused = match open(tmux_socket, control) {
        Some(control) => {
            let now_ms = chrono::Utc::now().timestamp_millis();
            let (text, about) = reminder(&events, above, now_ms);
            control.tell_team_update(manager, &text, &about)
        }
        None => Some("No terminal".into()),
    };
    if let Some(reason) = refused {
        eprintln!(
            "Manager relay: a reminder of {} events not taken: {reason}",
            events.len()
        );
    }
}

/// Tells each manager, once per idle stretch, of its members idle with
/// nothing to do past `[teams] idle_after`: a listing first, which follows them.
fn tell_idle(
    tmux_socket: &std::path::Path,
    control: &mut Option<Box<dyn crate::agents::handle::Handle>>,
) {
    let Some(control) = open(tmux_socket, control) else {
        return;
    };
    if control.call("list_agents", serde_json::json!({})).is_err() {
        return;
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    let teams = crate::agents::teams::current();
    for (manager, idle) in crate::agents::idle_members::due(now_ms) {
        let idle: Vec<_> = idle
            .into_iter()
            .filter(|stretch| teams.manages(&manager, &stretch.member))
            .collect();
        if idle.is_empty() {
            continue;
        }
        let above = reach(&teams, &manager);
        let (text, about) = notice::idle_notice(&idle, above, now_ms);
        if let Some(reason) = control.tell_team_update(&manager, &text, &about) {
            eprintln!("Manager relay: idle members not told: {reason}");
        }
    }
}

/// A finished turn with its member's current change, as a plugin annotates it.
fn with_change(mut event: Event<()>) -> Event<()> {
    if event.kind == Kind::Finished {
        event.change = crate::agents::annotations::change(&event.member);
    }
    event
}

/// The titles of the conversations listed, for events kept before a restart.
fn titles(control: &mut dyn crate::agents::handle::Handle) -> HashMap<String, String> {
    agents(control)
        .iter()
        .filter_map(|agent| {
            let key = agent["conversation_key"].as_str()?;
            Some((key.to_owned(), agent["title"].as_str()?.to_owned()))
        })
        .collect()
}

/// The agents listed; none when the listing fails.
fn agents(control: &mut dyn crate::agents::handle::Handle) -> Vec<serde_json::Value> {
    let mut listing = control
        .call("list_agents", serde_json::json!({}))
        .unwrap_or_default();
    match listing["agents"].take() {
        serde_json::Value::Array(agents) => agents,
        _ => Vec::new(),
    }
}

/// Whether the member of `event`, a question or an error, still stands at it,
/// as `agents` lists it: the owner may have answered. One not listed does.
fn stands_still(event: &Event<()>, agents: &[serde_json::Value]) -> bool {
    let Some(agent) = agents.iter().find(|agent| {
        agent["process_key"] == event.process.as_str()
            || agent["conversation_key"] == event.member.as_str()
    }) else {
        return true;
    };
    let state = agent["state"].as_str().unwrap_or("unknown");
    match event.kind {
        Kind::Question => matches!(state, "input" | "unknown") || agent["question_pending"] == true,
        // Work a failed turn left in the background is not its member's going on.
        _ => {
            !(matches!(state, "input" | "approval")
                || state == "running" && agent["background"].is_null())
        }
    }
}

/// The conversations listed idle, for the members still waiting.
fn idle(control: &mut dyn crate::agents::handle::Handle) -> HashSet<String> {
    let Ok(listing) = control.call("list_agents", serde_json::json!({})) else {
        return HashSet::new();
    };
    listing["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|agent| agent["state"] == "idle" && agent["team_member"].is_null())
        .filter_map(|agent| agent["conversation_key"].as_str().map(str::to_owned))
        .collect()
}

vendetta_instance::instance_local! {
    /// The last finished turn relayed of each member.
    static TOLD: Mutex<Option<HashMap<String, Heard>>> = Mutex::new(None);
}
/// A relayed turn: a hash of its reply, and when it ended (0 when unknown).
pub type Heard = (u64, i64);
/// How far apart a hook and a listing may date one event that is no failure.
pub const SAME_EVENT: Duration = Duration::from_secs(2);
/// The most members whose last relayed turn is remembered.
const TOLD_MEMBERS: usize = 1024;

/// Whether `member`'s turn that ended at `at_ms` with this reply is new to its
/// managers, now taken as told: a turn they heard of while its background work
/// ran is not told again when that work ends. The next one is news with the
/// same reply too, or with one that could not be read either.
pub fn first_telling(member: &str, at_ms: i64, anchor: &str, text: &str) -> bool {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (anchor, text).hash(&mut hasher);
    let reply = hasher.finish();
    let mut told = TOLD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let told = told.get_or_insert_with(HashMap::new);
    let same = |&(known, ended): &Heard| {
        known == reply
            && (ended == 0 || at_ms == 0 || ended.abs_diff(at_ms) < SAME_EVENT.as_millis() as u64)
    };
    if told.get(member).is_some_and(same) {
        return false;
    }
    if told.len() >= TOLD_MEMBERS && !told.contains_key(member) {
        told.clear();
    }
    told.insert(member.to_owned(), (reply, at_ms));
    true
}

/// The turn `member`'s managers last heard of, for the next worker's
/// [`resume_told`].
pub fn last_told(member: &str) -> Option<Heard> {
    let told = TOLD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    told.as_ref()?.get(member).copied()
}

/// Takes the turns the last worker's managers heard of as told.
pub fn resume_told(kept: &BTreeMap<String, Heard>) {
    let mut told = TOLD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let told = told.get_or_insert_with(HashMap::new);
    told.extend(kept.iter().map(|(member, turn)| (member.clone(), *turn)));
}

/// The final replies, by anchor and when, each manager read of each member.
type Reads = HashMap<(String, String), Vec<(String, i64)>>;
vendetta_instance::instance_local! {
    static READS: Mutex<Option<Reads>> = Mutex::new(None);
}
/// The most member conversations, and replies of each, remembered as read.
const READ_PAIRS: usize = 1024;
const READ_REPLIES: usize = 32;

/// Records that `manager` read the final replies of `member` with these
/// anchors just now.
pub fn read(manager: &str, member: &str, anchors: impl IntoIterator<Item = String>) {
    read_at(
        manager,
        member,
        anchors,
        chrono::Utc::now().timestamp_millis(),
    );
}

fn read_at(manager: &str, member: &str, anchors: impl IntoIterator<Item = String>, at_ms: i64) {
    let mut reads = READS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let reads = reads.get_or_insert_with(HashMap::new);
    let pair = (manager.to_owned(), member.to_owned());
    if !reads.contains_key(&pair) && reads.len() >= READ_PAIRS {
        reads.clear();
    }
    let seen = reads.entry(pair).or_default();
    for anchor in anchors {
        seen.retain(|(known, _)| *known != anchor);
        seen.push((anchor, at_ms));
    }
    let excess = seen.len().saturating_sub(READ_REPLIES);
    seen.drain(..excess);
}

/// Whether `manager` read this reply of `member` since the turn that wrote
/// it ended at `at_ms`.
fn already_read(manager: &str, member: &str, anchor: &str, at_ms: i64) -> bool {
    READS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .and_then(|reads| reads.get(&(manager.to_owned(), member.to_owned())))
        .is_some_and(|seen| {
            seen.iter()
                .any(|(known, read_ms)| known == anchor && *read_ms >= at_ms)
        })
}
