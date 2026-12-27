//! The coordinator's own lists of what its workers have, joined from a copy of
//! each worker's last answer, in memory only. A read never asks a worker, so one
//! that is slow or off holds up no other's rows: its own show as they last were,
//! with the time. They decide nothing: a call about an agent goes to its worker,
//! which refuses or takes it. The live agents' copies are
//! `agents.rs`'s, told as they change; the other lists are asked for here, by
//! one reader a worker.
//!
//! Only `vendetta coordinator compare` reads them so far (`compare.rs`): it
//! starts the readers, which end [`READS_FOR`] after its last run, and rest
//! when a worker or the coordinator is loaded.

use super::{joins, link::Link, now_ms, route, serve::Coordinator};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Condvar, Mutex, MutexGuard, Weak},
    time::{Duration, Instant},
};
use vendetta_people::people::remote::{SECTIONS, sort_history, sort_overview, text};
use vendetta_protocol::{
    Event,
    rpc::{coordinator::ListReads, overview::Dashboard},
    worker_identity,
};
use vendetta_protocol_rt::deadline;

/// How long the readers go on after the lists were last wanted.
const READS_FOR: Duration = Duration::from_secs(600);

fn reads_for() -> Duration {
    vendetta_protocol::timer("JOINED_FOR", READS_FOR)
}

const ANSWER: Duration = Duration::from_secs(10);
/// One that took this long is loaded: it is asked nothing for [`RELIEF`].
const SLOW: Duration = Duration::from_secs(3);
/// How long a loaded worker, or every one when the coordinator is, is asked
/// nothing.
const RELIEF: Duration = Duration::from_secs(60);
/// A list is asked for again after so many times what its last answer took, so
/// a reader has its worker busy a tenth of the time at most.
const REST: u32 = 9;
/// How often the coordinator's own load is looked at.
const LOOK: Duration = Duration::from_secs(5);
/// The share of one core the whole coordinator may use while the readers run.
const MOST_CPU: f64 = 0.5;
/// The newest notes kept.
const NOTES: usize = 64;

/// How long a worker has for one list.
fn answer_time() -> Duration {
    vendetta_protocol::deadline("JOINED_ANSWER", ANSWER)
}

const NOT_LINKED: &str = "Not linked to the coordinator now";
const OLD: &str = "It needs the update: its Vendetta is older than the coordinator's";

/// Why worker `id` can't be asked now.
fn away(coordinator: &Coordinator, id: &str) -> Option<&'static str> {
    if coordinator.registry.current(id).is_err() {
        return Some(OLD);
    }
    coordinator.router.link(id).is_err().then_some(NOT_LINKED)
}

/// How often each list is read though no event came.
fn every() -> Duration {
    vendetta_protocol::timer("JOINED_EVERY", Duration::from_secs(30))
}

fn slow() -> Duration {
    vendetta_protocol::deadline("JOINED_SLOW", SLOW)
}

fn relief() -> Duration {
    vendetta_protocol::timer("JOINED_RELIEF", RELIEF)
}

/// Until when nothing is asked, and why.
#[derive(Clone, Copy)]
struct Resting {
    until: Instant,
    why: &'static str,
}

impl Resting {
    fn over(resting: Option<Self>, now: Instant) -> bool {
        resting.is_some_and(|resting| now >= resting.until)
    }
}

/// One list asked for: by which method, after which events, and how long after
/// its last answer at the soonest.
struct Source {
    method: &'static str,
    events: &'static [Event],
    least: Duration,
}

const SOON: Duration = Duration::from_millis(500);

const SOURCES: &[Source] = &[
    Source {
        method: "list_history",
        events: &[Event::History],
        least: SOON,
    },
    Source {
        method: "overview",
        events: &[Event::Agents, Event::History, Event::Alerts, Event::Live],
        least: Duration::from_secs(2),
    },
    Source {
        method: "list_projects",
        events: &[Event::Projects],
        least: SOON,
    },
    Source {
        method: "project_files",
        events: &[Event::ProjectFiles],
        least: SOON,
    },
    Source {
        method: "alerts",
        events: &[Event::Alerts],
        least: SOON,
    },
    Source {
        method: "agent_notes",
        events: &[Event::Notes],
        least: SOON,
    },
    Source {
        method: "live",
        events: &[Event::Live],
        least: SOON,
    },
];

/// The lists joined here, by the method that answers each today.
pub(super) const LISTS: &[&str] = &[
    "list_agents",
    "list_history",
    "overview",
    "list_projects",
    "project_files",
    "alerts",
    "agent_notes",
    "live",
];

/// What `method` is asked with: as many conversations as the app reads.
pub(super) fn arguments(method: &str) -> Value {
    match method {
        "list_history" => json!({"limit": 2000}),
        _ => json!({}),
    }
}

/// A worker's last answer to one method.
#[derive(Default)]
struct Kept {
    /// Its keys wrapped as that worker's.
    answer: Option<Arc<Value>>,
    /// When it came.
    at_ms: i64,
    /// When it was last asked for, answered or not, and how long that took.
    asked: Option<(Instant, Duration)>,
    /// It may be another by now.
    changed: bool,
    /// Why the last asking gave none.
    why: Option<&'static str>,
}

#[derive(Default)]
struct Worker {
    /// Its reader runs.
    reads: bool,
    resting: Option<Resting>,
    lists: BTreeMap<&'static str, Kept>,
    /// The number of its newest note filed.
    newest_note: Option<u64>,
    asked: u64,
    took: Duration,
}

#[derive(Default)]
struct State {
    /// Until when the lists are wanted.
    until: Option<Instant>,
    /// Nothing is asked of any.
    resting: Option<Resting>,
    workers: HashMap<String, Worker>,
    /// The workers' new notes in one numbering, the newest last.
    notes: Vec<Value>,
    last_note: u64,
    load: Load,
}

/// The coordinator's CPU time at a moment.
#[derive(Default)]
struct Load(Option<(Instant, Duration)>);

#[derive(Default)]
pub struct Joined {
    state: Mutex<State>,
    woken: Condvar,
    /// Held by the one comparison that runs.
    pub(super) comparing: Mutex<()>,
}

/// A worker's rows as they are kept, for one list.
struct Copy {
    id: String,
    name: String,
    /// None when it never answered.
    answer: Option<Arc<Value>>,
    at_ms: i64,
    /// Why they are not what it has now.
    why: Option<&'static str>,
}

enum Turn {
    Ask(&'static str),
    End,
}

impl Joined {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// The lists are wanted: every enrolled worker is read from now on.
    pub(super) fn want(&self, coordinator: &Arc<Coordinator>) {
        let mut state = self.lock();
        state.until = Some(Instant::now() + reads_for());
        state.resting = None;
        state.load = Load::default();
        for worker in state.workers.values_mut() {
            worker.resting = None;
        }
        self.start(&mut state, coordinator);
    }

    /// The coordinator's regular pass: while the lists are wanted, a worker
    /// that joined since is read too; after that no copy stays, whatever its
    /// reader does.
    pub(super) fn tick(&self, coordinator: &Arc<Coordinator>) {
        let mut state = self.lock();
        match state.until {
            Some(until) if Instant::now() < until => self.start(&mut state, coordinator),
            Some(_) => {
                state.clear();
                self.woken.notify_all();
            }
            None => {}
        }
    }

    /// A reader for every enrolled worker that has none.
    fn start(&self, state: &mut State, coordinator: &Arc<Coordinator>) {
        for record in coordinator.registry.records() {
            let worker = state.workers.entry(record.id.clone()).or_default();
            if std::mem::replace(&mut worker.reads, true) {
                continue;
            }
            let (joined, coordinator) = (coordinator.joined.clone(), Arc::downgrade(coordinator));
            let id = record.id;
            let reader = vendetta_instance::Builder::new().name("joined lists".into());
            let started = reader.spawn({
                let id = id.clone();
                move || joined.read(&coordinator, &id)
            });
            if started.is_err() {
                state.workers.entry(id).or_default().reads = false;
            }
        }
        self.woken.notify_all();
    }

    /// Every list of every worker is asked for anew, and waited for up to
    /// `within`.
    pub(super) fn fresh(&self, within: Duration) {
        let began = Instant::now();
        let mut state = self.lock();
        for kept in state.workers.values_mut() {
            for source in SOURCES {
                let kept = kept.lists.entry(source.method).or_default();
                (kept.changed, kept.asked) = (true, None);
            }
        }
        self.woken.notify_all();
        loop {
            let waits = state.resting.is_none()
                && state.workers.values().any(|worker| {
                    worker.reads
                        && worker.resting.is_none()
                        && worker.lists.values().any(|kept| kept.asked.is_none())
                });
            let left = within.saturating_sub(began.elapsed());
            if !waits || left.is_zero() {
                return;
            }
            state = self.wait(state, left);
        }
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>, time: Duration) -> MutexGuard<'a, State> {
        let woken = self.woken.wait_timeout(state, time);
        woken.unwrap_or_else(|poison| poison.into_inner()).0
    }

    /// Worker `id` said `event`, or linked anew (`None`).
    pub(super) fn changed(&self, id: &str, event: Option<&Event>) {
        let mut state = self.lock();
        let Some(worker) = state.workers.get_mut(id) else {
            return;
        };
        for source in SOURCES {
            if event.is_none_or(|event| source.events.contains(event)) {
                worker.lists.entry(source.method).or_default().changed = true;
            }
        }
        if worker.reads {
            self.woken.notify_all();
        }
    }

    /// Worker `id` is no longer enrolled: its rows go, and its reader.
    pub(super) fn forget(&self, id: &str) {
        let mut state = self.lock();
        state.workers.remove(id);
        state.notes.retain(|note| note["worker"] != id);
        self.woken.notify_all();
    }

    /// Reads worker `id` until nobody wants its lists.
    fn read(&self, coordinator: &Weak<Coordinator>, id: &str) {
        loop {
            let Turn::Ask(method) = self.turn(id) else {
                return;
            };
            let Some(coordinator) = coordinator.upgrade() else {
                return;
            };
            let began = Instant::now();
            let answer = match coordinator.router.link(id) {
                Ok(link) => ask(&coordinator, &link, id, method),
                Err(_) => Err(away(&coordinator, id).unwrap_or(NOT_LINKED)),
            };
            self.keep(id, method, answer, began.elapsed());
        }
    }

    /// What to ask worker `id` next, once it is due.
    fn turn(&self, id: &str) -> Turn {
        let mut state = self.lock();
        loop {
            let now = Instant::now();
            if Resting::over(state.resting, now) {
                state.resting = None;
            }
            if state.resting.is_none()
                && let Some(why) = state.load.look(now)
            {
                state.rest(now + relief(), why);
                self.woken.notify_all();
            }
            let over = state.until.is_none_or(|until| now >= until);
            let loaded = state.resting;
            let Some(worker) = state.workers.get_mut(id) else {
                return Turn::End;
            };
            if over {
                // Kept while this one asked, after the others went.
                worker.lists.clear();
                worker.reads = false;
                self.woken.notify_all();
                return Turn::End;
            }
            if Resting::over(worker.resting, now) {
                worker.resting = None;
            }
            if let Some(resting) = loaded.or(worker.resting) {
                state = self.wait(state, (resting.until - now).min(LOOK));
                continue;
            }
            let due = SOURCES.iter().map(|source| {
                let kept = worker.lists.entry(source.method).or_default();
                (kept.due(source.least, now), source.method)
            });
            // The one waiting longest first, so none is starved.
            let (at, method) = due.min_by_key(|(at, _)| *at).expect("there are lists");
            if at <= now {
                worker.lists.entry(method).or_default().changed = false;
                return Turn::Ask(method);
            }
            state = self.wait(state, (at - now).min(LOOK));
        }
    }

    fn keep(
        &self,
        id: &str,
        method: &'static str,
        answer: Result<Value, &'static str>,
        took: Duration,
    ) {
        let mut state = self.lock();
        let state = &mut *state;
        let Some(worker) = state.workers.get_mut(id) else {
            return;
        };
        worker.asked += 1;
        worker.took += took;
        if let ("agent_notes", Ok(answer)) = (method, &answer) {
            let newest = file_notes(id, worker.newest_note, answer, |mut note| {
                state.last_note = (state.last_note + 1).max(now_ms().unsigned_abs());
                note["id"] = json!(state.last_note);
                state.notes.push(note);
            });
            worker.newest_note = Some(newest);
            let old = state.notes.len().saturating_sub(NOTES);
            state.notes.drain(..old);
        }
        let kept = worker.lists.entry(method).or_default();
        kept.asked = Some((Instant::now(), took));
        kept.why = answer.as_ref().err().copied();
        if let Ok(answer) = answer {
            (kept.answer, kept.at_ms) = (Some(Arc::new(answer)), now_ms());
        }
        if took >= slow() {
            let until = Instant::now() + relief().max(took * REST);
            let why = "It answers slowly, so it is asked seldom";
            worker.resting = Some(Resting { until, why });
            worker.outdate(why);
        }
        // Asked for before the rest began: old after it, as the others are.
        if let Some(resting) = state.resting {
            worker.outdate(resting.why);
        }
        self.woken.notify_all();
    }

    /// Why nothing is read of any worker now.
    pub(super) fn loaded(&self) -> Option<&'static str> {
        self.lock().resting.map(|resting| resting.why)
    }

    /// What the reading cost each worker.
    pub(super) fn cost(&self) -> BTreeMap<String, (u64, Duration)> {
        let state = self.lock();
        let workers = state.workers.iter();
        workers
            .map(|(id, worker)| (id.clone(), (worker.asked, worker.took)))
            .collect()
    }

    /// Every enrolled worker's rows of `method`.
    fn copies(&self, coordinator: &Coordinator, method: &str) -> Vec<Copy> {
        let mut records = coordinator.registry.records();
        records.sort_by(|a, b| a.name.cmp(&b.name));
        let state = self.lock();
        let wanted = state.until.is_some_and(|until| Instant::now() < until);
        let ended = (!wanted).then_some("Not read any more");
        let copies = records.into_iter().map(|record| {
            let worker = state.workers.get(&record.id);
            let kept = worker.and_then(|worker| worker.lists.get(method));
            let why = match (away(coordinator, &record.id), kept) {
                (Some(why), _) => Some(why),
                (None, None) => Some("Not read yet"),
                (None, Some(kept)) => kept
                    .why
                    .or(worker
                        .and_then(|worker| worker.resting)
                        .map(|rest| rest.why))
                    .or(state.resting.map(|resting| resting.why))
                    .or(ended)
                    .or(kept.answer.is_none().then_some("Not read yet")),
            };
            Copy {
                answer: kept.and_then(|kept| kept.answer.clone()),
                at_ms: kept.map_or(0, |kept| kept.at_ms),
                id: record.id,
                name: record.name,
                why,
            }
        });
        copies.collect()
    }

    /// `method`'s list, joined: as today's answer has it but that every row is
    /// marked with its worker, and `computers` says of each whose rows are not
    /// its present ones since when, and why.
    pub(super) fn answer(&self, coordinator: &Coordinator, method: &str) -> Value {
        let mut copies = match method {
            "list_agents" => agents(coordinator),
            _ => self.copies(coordinator, method),
        };
        let mut listing = match method {
            "list_agents" => json!({"agents": entries(coordinator, &copies, "agents")}),
            "list_history" => {
                let mut listing = json!({"entries": entries(coordinator, &copies, "entries")});
                sort_history(&mut listing);
                listing
            }
            "overview" => {
                let files = self.copies(coordinator, "project_files");
                let board = overview(coordinator, &copies, &files);
                for copy in &mut copies {
                    if let Some(files) = files.iter().find(|files| files.id == copy.id) {
                        copy.with(files);
                    }
                }
                board
            }
            "list_projects" => projects(coordinator, &copies),
            "project_files" => json!({"files": files(coordinator, &copies)}),
            "alerts" => {
                let alerts = (answered(&copies))
                    .flat_map(|(copy, answer)| joins::numbered(&copy.id, "alerts", answer));
                json!({"alerts": alerts.collect::<Vec<_>>()})
            }
            "agent_notes" => json!({"notes": self.lock().notes}),
            "live" => {
                let live = (answered(&copies))
                    .flat_map(|(copy, answer)| joins::activities(&copy.id, answer));
                json!({"activities": live.collect::<Vec<_>>()})
            }
            _ => json!({}),
        };
        let computers = copies.into_iter().map(|copy| ListReads {
            as_of_ms: (copy.why.is_some() && copy.at_ms > 0).then_some(copy.at_ms),
            why: copy.why.map(str::to_owned),
            id: copy.id,
        });
        listing["computers"] = json!(computers.collect::<Vec<_>>());
        listing
    }
}

fn overview(coordinator: &Coordinator, copies: &[Copy], files: &[Copy]) -> Value {
    let master = master(coordinator);
    let board = answered(copies).find(|(copy, _)| Some(&copy.id) == master.as_ref());
    // Its schedules and tasks are the Master's worker's.
    let board = board.filter(|(_, answer)| answer.is_object());
    let mut board = board.map_or_else(unknown_board, |(_, answer)| answer.clone());
    for section in SECTIONS {
        board[section] = json!(entries(coordinator, copies, section));
    }
    let files = self::files(coordinator, files);
    board["project_files"] = json!(vendetta_projects::projects::file::waiting(files));
    sort_overview(&mut board);
    board
}

impl Copy {
    /// Its rows are shown with those of `other`, of the same worker: old when
    /// either is.
    fn with(&mut self, other: &Copy) {
        if self.why.is_none() {
            (self.why, self.at_ms) = (other.why, other.at_ms);
        } else if other.why.is_some() {
            self.at_ms = self.at_ms.min(other.at_ms);
        }
    }
}

/// The overview while the Master's worker never answered: what it alone says
/// is unknown, not none.
fn unknown_board() -> Value {
    let mut board = Dashboard::default();
    board.tasks.message = Some("The Master's computer has not answered yet".into());
    json!(board)
}

impl Worker {
    /// It rests: each list is its present one again once it is next read, not
    /// once the rest is over.
    fn outdate(&mut self, why: &'static str) {
        for kept in self.lists.values_mut() {
            kept.why.get_or_insert(why);
        }
    }
}

impl State {
    /// Nothing is asked of any worker for now.
    fn rest(&mut self, until: Instant, why: &'static str) {
        self.resting = Some(Resting { until, why });
        for worker in self.workers.values_mut() {
            worker.outdate(why);
        }
    }

    /// Nobody reads the lists any more: their memory goes back.
    fn clear(&mut self) {
        self.until = None;
        self.notes = Vec::new();
        for worker in self.workers.values_mut() {
            worker.lists.clear();
            worker.newest_note = None;
        }
    }
}

impl Kept {
    /// When it is asked for next.
    fn due(&self, least: Duration, now: Instant) -> Instant {
        let Some((at, took)) = self.asked else {
            return now - every();
        };
        let rest = took * REST;
        match self.changed {
            true => at + least.max(rest),
            false => at + every().max(rest),
        }
    }
}

impl Load {
    /// Why the readers are to stop, looked at every [`LOOK`].
    fn look(&mut self, now: Instant) -> Option<&'static str> {
        if let Some((at, _)) = self.0
            && now - at < LOOK
        {
            return None;
        }
        let used = used();
        let before = self.0.replace((now, used));
        match vendetta_instance::var("VENDETTA_TEST_JOINED_LOAD").as_deref() {
            Ok("none") => return None,
            Ok("full") => return Some(LOADED),
            _ => {}
        }
        let mut load = [0.0];
        // SAFETY: getloadavg writes the one it is told of.
        let known = unsafe { libc::getloadavg(load.as_mut_ptr(), 1) } == 1;
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let busy = before.is_some_and(|(at, before)| {
            let share = used.saturating_sub(before).as_secs_f64() / (now - at).as_secs_f64();
            share > MOST_CPU
        });
        (busy || known && load[0] >= cores as f64).then_some(LOADED)
    }
}

const LOADED: &str = "The coordinator is loaded, so its lists are not read";

/// The CPU time this process has used.
pub(super) fn used() -> Duration {
    // SAFETY: getrusage writes one rusage.
    let usage = unsafe {
        let mut usage = std::mem::zeroed::<libc::rusage>();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        usage
    };
    let time = |time: libc::timeval| {
        Duration::from_secs(time.tv_sec.unsigned_abs())
            + Duration::from_micros(u64::try_from(time.tv_usec).unwrap_or(0))
    };
    time(usage.ru_utime) + time(usage.ru_stime)
}

fn ask(
    coordinator: &Coordinator,
    link: &Arc<Link>,
    id: &str,
    method: &str,
) -> Result<Value, &'static str> {
    let answer = deadline::by(Instant::now() + answer_time(), || {
        link.lease()?.call(method, arguments(method), answer_time())
    });
    let answer = answer.map_err(|_| "It did not answer")?;
    let owners = coordinator.registry.is_owner_worker(id);
    Ok(route::listed(id, owners, method, answer))
}

/// Hands `file` the notes of worker `id` that came after number `last`, and
/// says the newest. The first read files none: what was written before is not
/// news. Numbers that went back begin again the same way.
fn file_notes(id: &str, last: Option<u64>, answer: &Value, mut file: impl FnMut(Value)) -> u64 {
    let notes = joins::objects(answer, "notes");
    let number = |note: &Value| note["id"].as_u64().unwrap_or(0);
    let newest = notes.iter().map(number).max().unwrap_or(0);
    let Some(last) = last.filter(|last| *last <= newest) else {
        return newest;
    };
    for mut note in notes {
        let own = worker_identity(text(&note, "conversation_key"));
        if number(&note) > last && own.is_some_and(|(worker, _)| worker == id) {
            note["worker"] = json!(id);
            file(note);
        }
    }
    newest
}

/// Every worker's live agents, as it told them.
fn agents(coordinator: &Coordinator) -> Vec<Copy> {
    let mut records = coordinator.registry.records();
    records.sort_by(|a, b| a.name.cmp(&b.name));
    let copies = records.into_iter().map(|record| {
        let last = coordinator.router.last_agents(&record.id);
        let until_ms = last.as_ref().and_then(|last| last.until_ms);
        let why = away(coordinator, &record.id).or(match &last {
            None => Some("It has told no agents"),
            Some(_) => until_ms.map(|_| "It has not told its agents since it linked"),
        });
        let answer = last.map(|last| {
            let answer = json!({"agents": last.agents});
            Arc::new(route::listed(&record.id, true, "list_agents", answer))
        });
        Copy {
            answer,
            at_ms: until_ms.unwrap_or(0),
            id: record.id,
            name: record.name,
            why,
        }
    });
    copies.collect()
}

fn answered(copies: &[Copy]) -> impl Iterator<Item = (&Copy, &Value)> {
    copies
        .iter()
        .filter_map(|copy| Some((copy, &**copy.answer.as_ref()?)))
}

pub(super) fn master(coordinator: &Coordinator) -> Option<String> {
    let master = coordinator.master.resolve(&coordinator.registry);
    master.map(|master| master.id)
}

/// The agents or conversations in every copy's `list`, each marked as its
/// worker's. A handle is its own connection's, so they have none.
fn entries(coordinator: &Coordinator, copies: &[Copy], list: &str) -> Vec<Value> {
    let (teams, master) = (coordinator.shared.teams(), master(coordinator));
    let mut rows = Vec::new();
    for (copy, answer) in answered(copies) {
        let is_master = master.as_ref() == Some(&copy.id);
        for mut row in joins::objects(answer, list) {
            joins::entry(&mut row, &copy.id, &copy.name, is_master);
            joins::managed(&mut row, &teams);
            row["id"] = json!("");
            rows.push(row);
        }
    }
    rows
}

fn files(
    coordinator: &Coordinator,
    copies: &[Copy],
) -> Vec<vendetta_protocol::project_file::FileStatus> {
    let records = coordinator.registry.records().into_iter();
    let names: Vec<String> = records.map(|record| record.name).collect();
    joins::files(taken(copies), None, "", &names)
}

fn taken(copies: &[Copy]) -> Vec<(String, String, Value)> {
    answered(copies)
        .map(|(copy, answer)| (copy.id.clone(), copy.name.clone(), answer.clone()))
        .collect()
}

fn projects(coordinator: &Coordinator, copies: &[Copy]) -> Value {
    let records = coordinator.registry.records();
    let mut answered = taken(copies);
    // A project's record is taken as the first lists it: one that is up to
    // date, the Master's worker before the others.
    let master = master(coordinator);
    answered.sort_by_key(|(id, _, _)| {
        let behind = copies
            .iter()
            .any(|copy| copy.id == *id && copy.why.is_some());
        (behind, Some(id) != master.as_ref())
    });
    for (id, _, listing) in &mut answered {
        // A host another worker made makes no runs.
        if records
            .iter()
            .any(|record| record.id == *id && record.made())
        {
            joins::leave_out_made_runs(listing);
        }
        if let Some(why) = copies
            .iter()
            .find(|copy| copy.id == *id)
            .and_then(|copy| copy.why)
            && coordinator.router.link(id).is_err()
        {
            joins::unreachable(listing, why);
        }
    }
    let unanswered = copies.iter().filter(|copy| copy.answer.is_none());
    let unanswered = unanswered.map(|copy| joins::Unanswered {
        id: copy.id.clone(),
        name: copy.name.clone(),
        why: copy.why.unwrap_or(NOT_LINKED).to_owned(),
        linked: coordinator.router.link(&copy.id).is_ok(),
    });
    let runs = records.iter().filter(|record| record.run.is_some());
    let runs: Vec<String> = runs.map(|record| record.id.clone()).collect();
    let known = coordinator.projects.places(&coordinator.registry.list());
    let mut listing = json!({"projects": [], "runs": []});
    joins::projects(&mut listing, answered, unanswered.collect(), &known, &runs);
    listing
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_rests_nine_times_what_its_answer_took() {
        let now = Instant::now();
        let kept = |took: u64, changed| Kept {
            asked: Some((now, Duration::from_millis(took))),
            changed,
            ..Kept::default()
        };
        let due = |kept: Kept| kept.due(SOON, now) - now;
        assert_eq!(due(kept(10, true)), SOON);
        assert_eq!(due(kept(1_000, true)), Duration::from_secs(9));
        assert_eq!(due(kept(10, false)), Duration::from_secs(30));
        assert!(Kept::default().due(SOON, now) <= now, "at once at first");
    }

    #[test]
    fn no_copy_stays_once_the_lists_are_not_wanted() {
        let mut state = State {
            until: Some(Instant::now()),
            notes: vec![json!({"id": 1})],
            ..State::default()
        };
        // Its reader rests: it is not there to clear them.
        let worker = state.workers.entry("one".into()).or_default();
        worker.newest_note = Some(1);
        worker.lists.insert("list_history", Kept::default());
        state.clear();
        assert!(state.until.is_none() && state.notes.is_empty());
        let worker = &state.workers["one"];
        assert!(worker.lists.is_empty() && worker.newest_note.is_none());
    }

    #[test]
    fn a_list_read_before_a_rest_is_old_until_it_is_read_again() {
        let joined = Joined::default();
        for id in ["slow", "other"] {
            joined.lock().workers.insert(id.into(), Worker::default());
        }
        let quick = Duration::from_millis(1);
        let read = |id: &str, method, took| joined.keep(id, method, Ok(json!({})), took);
        let old = |id: &str, method: &str| joined.lock().workers[id].lists[method].why.is_some();
        for id in ["slow", "other"] {
            read(id, "alerts", quick);
            read(id, "live", quick);
            assert!(!old(id, "alerts") && !old(id, "live"));
        }
        // Slow for one list: all of its own are old, the other worker's not.
        read("slow", "live", SLOW);
        joined.lock().workers.get_mut("slow").unwrap().resting = None;
        assert!(old("slow", "alerts") && old("slow", "live"));
        assert!(!old("other", "alerts"));
        read("slow", "live", quick);
        assert!(old("slow", "alerts") && !old("slow", "live"));

        joined.lock().rest(Instant::now(), LOADED);
        joined.lock().resting = None;
        assert!(old("other", "alerts") && old("other", "live") && old("slow", "live"));
        read("other", "alerts", quick);
        assert!(!old("other", "alerts") && old("other", "live"));

        // Its answer was on its way as the rest began.
        joined.lock().rest(Instant::now(), LOADED);
        read("other", "alerts", quick);
        joined.lock().resting = None;
        assert!(old("other", "alerts"));
    }

    #[test]
    fn an_overview_without_the_masters_answer_says_what_is_unknown() {
        let board: Dashboard = serde_json::from_value(unknown_board()).unwrap();
        assert!(!board.schedules.available && !board.tasks.available);
        assert!(board.tasks.message.is_some());
    }

    #[test]
    fn a_workers_notes_are_news_after_its_first_read() {
        const WORKER: &str = "00112233aabbccdd";
        let key = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "a");
        let key = vendetta_protocol::worker_key(WORKER, &key).unwrap();
        let note = |id: u64| json!({"id": id, "conversation_key": key, "text": id.to_string()});
        let mut filed = Vec::new();
        let mut read = |last, notes: Value| {
            file_notes(WORKER, last, &json!({"notes": notes}), |note| {
                filed.push(note["id"].as_u64().unwrap())
            })
        };
        assert_eq!(read(None, json!([note(1), note(2)])), 2);
        assert_eq!(read(Some(2), json!([note(1), note(2), note(3)])), 3);
        // Its worker restarted: its numbers begin again.
        assert_eq!(read(Some(3), json!([note(1)])), 1);
        assert_eq!(read(Some(1), json!([note(1), note(2)])), 2);
        assert_eq!(filed, [3, 2]);
    }
}
