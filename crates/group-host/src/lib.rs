//! Keeps group chats (docs/dev/plans/groups.md): the engine of `vendetta-groups` with its rows in
//! the message log, a file a group and calls to the members' workers. Whoever keeps groups gives it
//! a [`Home`] and says what happens there: a listing, new rows, a chat that was deleted.
//!
//! One lock covers all groups. A step under it does nothing but reach the log and a file; a call to
//! a worker runs on a thread of its own, without it. What happens in the process is only noted
//! ([`noted`]), so it may be said with any lock held, and the thread `groups` takes it up. That
//! rests until the next thing is due, and for good while nothing is asked of anyone.
//!
//! No words of a group reach an error, a log line or an alert: only its and its members' names do.

mod calls;
mod error;
mod files;
mod follow;
mod moving;
mod noted;
mod open;
mod owner;
mod person;
mod step;
mod taking;
mod view;

pub use error::Error;
pub use follow::Retry;
pub use moving::{Bringer, Joined, not_over_in};
pub use owner::Message;
pub use vendetta_groups::PersonIs;

use follow::Follow;
use noted::Noted;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, Weak},
    time::{Duration, Instant},
};
use step::{SharedLog, Step, lock};
use vendetta_groups::{
    Answer, AskState, Call, Keeper, NoMember, OWNER, TurnIs, TurnState, Unreadable, What,
};
use vendetta_message_log::{Chat, Log, NewFile};
use vendetta_protocol::rpc::{
    group_chats::{GroupChat, HARNESS, OutOfUse, is_group_id},
    groups::GroupKept,
};

/// A call to a member's worker: longer than that worker takes to look a turn up.
const CALL: Duration = Duration::from_secs(20);
/// How many calls to one worker run at once.
const AT_ONCE: usize = 4;
const MAX_FILE: u64 = 16 * 1024 * 1024;

fn limit() -> Duration {
    vendetta_protocol::timer("GROUP_CALL", CALL)
}

/// The process that keeps the groups.
pub trait Home: Send + Sync + 'static {
    /// Whether the groups are kept here now. While they are not, nothing is asked of anyone and
    /// nothing is due; [`Groups::connected`] has them go on.
    fn keeps(&self) -> bool;
    /// The message log, or None while it is not open. Doesn't wait for it.
    fn log(&self) -> Option<SharedLog>;
    /// The log has new rows.
    fn wrote(&self);
    /// The name of the worker that runs an agent, or ran it last: calls to one go together.
    fn line(&self, agent: &str) -> String;
    /// The key that worker lists the agent by.
    fn listed_as(&self, agent: &str) -> String;
    /// Whether Vendetta made the host that a worker is on.
    fn is_made(&self, line: &str) -> bool;
    /// Whether the people of a worker can be in groups: it is the owner's own.
    fn has_people(&self, line: &str) -> bool;
    /// Whether a worker left for good: none of its agents is a member any more.
    fn has_left(&self, line: &str) -> bool;
    /// Makes a call to a worker. Back with an answer, or with an error once none can come any more
    /// and the call does nothing there after that, however long this takes.
    fn ask(&self, line: &str, method: &'static str, params: Value) -> Result<Value, String>;
    /// A group changed, came or went.
    fn changed(&self);
    /// Never of a group that the owner muted.
    fn alert(&self, alert: Alert);
}

/// What the owner is told outside a group. It has names, and nothing of what was said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub group: String,
    /// The group's.
    pub title: String,
    pub text: String,
}

pub struct Groups<H> {
    home: H,
    folder: PathBuf,
    state: Mutex<State>,
    noted: Mutex<Noted>,
    open: Mutex<open::Open>,
    wake: Condvar,
    me: Weak<Self>,
}

#[derive(Default)]
struct State {
    /// The folder was read: until then nobody can say which groups there are.
    read: bool,
    read_again: Option<Instant>,
    read_retry: Retry,
    /// When what workers brought before they left is let go of, after that failed.
    drop_left: Option<Instant>,
    drop_retry: Retry,
    groups: BTreeMap<String, Slot>,
    lines: HashMap<String, Line>,
    /// What is told once the lock is let go.
    wrote: bool,
    changed: bool,
    alerts: Vec<Alert>,
}

/// One group.
#[derive(Default)]
struct Slot {
    keeper: Option<Keeper>,
    /// Why it is out of use.
    out_of_use: Option<OutOfUse>,
    /// Its file is noted as handed over: the id by which the coordinator knew this worker then.
    over: Option<String>,
    /// The coordinator that knows this worker by this id keeps a group of the same id: this one is a
    /// copy, and stays here.
    there: Option<String>,
    /// Why it can't go to the coordinator, as the owner was told.
    rests: Option<String>,
    /// Its chat in the log that is open now, once the two were compared.
    chat: Option<String>,
    follow: HashMap<u32, Follow>,
    /// The files that members have of turns that are still to be given.
    given: files::Given,
    /// After a failure of the keeper's own, and at the start.
    again: Option<Instant>,
    retry: Retry,
    /// A reply came that the owner was not told of: they are once the group is at rest.
    untold: Option<u32>,
    /// As the apps saw it last.
    shown: GroupChat,
    /// Its newest row then, while people are in it: what they are told of it is no more than this.
    told_people: Option<i64>,
}

/// The calls to one worker.
#[derive(Default)]
struct Line {
    waiting: VecDeque<(String, Call)>,
    running: usize,
    /// When it is told which groups there are, so that every other membership there ends. Nothing
    /// else goes until that call is over, also one that nobody waits for any more: a member that
    /// joins just then would be left out.
    kept: Option<Instant>,
    kept_goes: bool,
    kept_retry: Retry,
}

impl<H: Home> Groups<H> {
    /// Opens the groups whose files are in `folder`, and has them go on.
    pub fn start(home: H, folder: PathBuf) -> std::io::Result<Arc<Self>> {
        let groups = Arc::new_cyclic(|me| Self {
            home,
            folder,
            state: Mutex::default(),
            noted: Mutex::default(),
            open: Mutex::default(),
            wake: Condvar::new(),
            me: me.clone(),
        });
        {
            let mut state = groups.state();
            groups.read_folder(&mut state);
            groups.done(state);
        }
        let it = Arc::clone(&groups);
        vendetta_instance::Builder::new()
            .name("groups".into())
            .spawn(move || {
                while !vendetta_instance::ended() {
                    it.wait();
                    if !vendetta_instance::ended() {
                        it.work();
                    }
                }
            })?;
        Ok(groups)
    }

    pub fn home(&self) -> &H {
        &self.home
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn file(&self, group: &str) -> PathBuf {
        self.folder.join(format!("{group}.json"))
    }

    fn read_folder(&self, state: &mut State) {
        let now = Instant::now();
        let read = kept_in(&self.folder).and_then(|ids| Ok((ids, moving::noted_in(&self.folder)?)));
        let (ids, noted) = match read {
            Ok(read) => read,
            Err(error) => {
                eprintln!("The folder of the groups can't be read: {error}");
                state.read_again = Some(state.read_retry.after(now));
                return;
            }
        };
        state.read = true;
        state.read_again = None;
        // What a worker brought is told from a group only now.
        state.drop_left = Some(now);
        for (id, worker) in noted {
            let slot = self.over(&id, worker);
            state.groups.insert(id, slot);
        }
        for id in ids {
            let slot = self.read_group(&id, now);
            state.groups.insert(id, slot);
        }
    }

    fn read_group(&self, id: &str, now: Instant) -> Slot {
        let file = vendetta_safe_fs::read_regular_bytes(&self.file(id), MAX_FILE);
        let opened = match &file {
            Ok(file) => Keeper::open(file).map_err(|why| match why {
                Unreadable::Newer(version) => {
                    eprintln!("Group {id} is of a later Vendetta, version {version}");
                    OutOfUse::Newer
                }
                Unreadable::Damaged { line, column } => {
                    eprintln!("The file of group {id} is damaged at {line}:{column}");
                    OutOfUse::Damaged
                }
            }),
            Err(error) => {
                eprintln!("The file of group {id} can't be read: {error}");
                Err(OutOfUse::Damaged)
            }
        };
        let mut slot = Slot::default();
        match opened {
            Ok(keeper) if keeper.group().id == id => {
                slot.keeper = Some(keeper);
                slot.out_of_use = Some(OutOfUse::Log);
            }
            Ok(_) => slot.out_of_use = Some(OutOfUse::Damaged),
            Err(why) => slot.out_of_use = Some(why),
        }
        slot.again = Some(now);
        slot
    }

    /// Compares a group with the log as it is open now. False when it is out of use, and then
    /// `again` says when it is tried once more. One that was deleted goes for good.
    fn is_in_use(&self, state: &mut State, id: &str) -> bool {
        let Some(slot) = state.groups.get_mut(id) else {
            return false;
        };
        if slot.chat.is_some() {
            return slot.out_of_use.is_none();
        }
        let stands = self.home.log().map(|log| {
            let mut log = lock(&log);
            if log.was_deleted(HARNESS, id)? {
                return Ok(None);
            }
            let Some(keeper) = &slot.keeper else {
                // Out of use whatever the log says: only its title is asked for.
                let chat = log.chat_of(HARNESS, id)?;
                if let Some(title) = chat.and_then(|chat| chat.title) {
                    slot.shown.title = title;
                }
                return Ok(Some((String::new(), false)));
            };
            fit_chat(&mut log, keeper).map(Some)
        });
        match stands {
            Some(Ok(Some((chat, whole)))) => {
                if slot.keeper.is_some() {
                    slot.out_of_use = (!whole).then_some(OutOfUse::Log);
                }
                slot.chat = Some(chat);
                slot.out_of_use.is_none()
            }
            // Its file outlived a crash.
            Some(Ok(None)) => {
                self.drop_group(state, id);
                false
            }
            Some(Err(_)) | None => {
                if slot.keeper.is_some() {
                    slot.out_of_use = Some(OutOfUse::Log);
                }
                slot.failed(Instant::now());
                false
            }
        }
    }

    /// Lets go of a group whose rows were deleted.
    fn drop_group(&self, state: &mut State, id: &str) {
        let over = state.groups.get(id).and_then(|slot| slot.over.as_deref());
        let over = over.map(|worker| self.note_of(id, worker));
        for file in [self.file(id), self.told(id)].into_iter().chain(over) {
            if let Err(error) = std::fs::remove_file(file)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                // The log knows it as deleted, at the next start too.
                eprintln!("A file of a deleted group stays for now: {error}");
            }
        }
        state.changed = true;
        let Some(slot) = state.groups.remove(id) else {
            return;
        };
        let group = slot.keeper.as_ref().map(Keeper::group);
        for member in group.iter().flat_map(|group| &group.members) {
            let line = state.lines.entry(self.home.line(&member.agent));
            line.or_default().kept = Some(Instant::now());
        }
        // Nobody can tell where the members of a damaged one are.
        if group.is_none() {
            for line in state.lines.values_mut() {
                line.kept = Some(Instant::now());
            }
        }
        for line in state.lines.values_mut() {
            line.waiting.retain(|(group, _)| group != id);
        }
    }

    /// One step of a group's keeper. None when the group is not there or out of use.
    fn step<T>(
        &self,
        state: &mut State,
        id: &str,
        files: Vec<NewFile>,
        act: impl FnOnce(&mut Keeper, &mut Step) -> T,
    ) -> Option<T> {
        self.is_in_use(state, id)
            .then(|| self.step_in(state, id, files, act))?
    }

    /// Such a step also while the group is out of use: all that it would write fails then.
    fn step_in<T>(
        &self,
        state: &mut State,
        id: &str,
        files: Vec<NewFile>,
        act: impl FnOnce(&mut Keeper, &mut Step) -> T,
    ) -> Option<T> {
        let slot = state.groups.get_mut(id)?;
        let keeper = slot.keeper.as_mut()?;
        let log = slot.out_of_use.is_none().then(|| self.home.log()).flatten();
        let chat = slot.chat.clone().unwrap_or_default();
        let file = self.file(id);
        let mut step = Step::new(log, &chat, &file);
        step.files = files;
        let held = held(keeper);
        let came = act(keeper, &mut step);
        let now = Instant::now();

        let failed = step.failed;
        if !failed && (step.wrote || step.saved) {
            // One that wrote nothing tells nothing of what failed before.
            slot.retry.went_well();
        }
        state.wrote |= step.wrote;
        for said in &step.said {
            slot.untold = tell_said(keeper, said, &mut state.alerts).or(slot.untold);
        }
        for (row, no) in held_since(keeper, &held) {
            let group = keeper.group();
            let from = group.ask(row, no).map_or(OWNER, |ask| ask.from);
            let text = format!(
                "{} asks {}. That waits for you.",
                name(keeper, from),
                name(keeper, no)
            );
            state.alerts.push(alert(keeper, text));
        }
        let group = keeper.group();
        if group.is_at_rest()
            && let Some(no) = slot.untold.take()
        {
            let text = format!("{} replied. Nothing else runs.", name(keeper, no));
            state.alerts.push(alert(keeper, text));
        }
        for call in step.calls {
            let line = self.home.line(&call.agent);
            let line = state.lines.entry(line).or_default();
            line.waiting.push_back((id.to_owned(), call));
        }
        for member in &group.members {
            let follow = slot.follow.entry(member.no).or_default();
            follow.stands(group.waits_on(member.no), group.follows(member.no), now);
        }
        let made = |turn: &String| group.turn(turn).is_some_and(|turn| turn.is == TurnIs::Made);
        slot.given.retain(|turn, _| made(turn));
        if failed {
            slot.failed(now);
        }
        Some(came)
    }

    /// Ends what was done under the lock: calls go out, and whoever follows is told.
    fn done(&self, mut state: MutexGuard<'_, State>) {
        let now = Instant::now();
        let state_read = state.read;
        let keeps = self.home.keeps();
        let State { groups, lines, .. } = &mut *state;
        for (name, line) in lines.iter_mut().filter(|_| keeps) {
            let is_made = self.home.is_made(name);
            // One that can't be read is named everywhere, by its id alone: nobody can tell where its
            // members are, and a worker ends each membership in a group that it is not told of.
            let told = |slot: &Slot| {
                let members = slot.keeper.iter().flat_map(|of| &of.group().members);
                slot.keeper.is_none()
                    || (members.into_iter()).any(|member| self.home.line(&member.agent) == *name)
            };
            let kept = || {
                let named = groups.iter().filter(|(_, slot)| !is_made || told(slot));
                named.map(|(id, _)| id.clone()).collect()
            };
            self.go_on(name, line, state_read.then_some(&kept), now);
        }
        let mut changed = std::mem::take(&mut state.changed);
        for (id, slot) in &mut state.groups {
            let shown = slot.view(id);
            let group = slot.keeper.as_ref().map(Keeper::group);
            let told_people = group
                .filter(|group| group.people().next().is_some())
                .map(|group| group.taken);
            changed |= slot.told_people != told_people;
            slot.told_people = told_people;
            if shown != slot.shown {
                slot.shown = shown;
                changed = true;
            }
        }
        self.note(|noted| {
            noted.watch(if keeps {
                state.watched()
            } else {
                Default::default()
            });
            noted.due = keeps.then(|| state.next_due(now)).flatten();
        });
        let wrote = std::mem::take(&mut state.wrote);
        let mut alerts = std::mem::take(&mut state.alerts);
        alerts.retain(|alert| !state.is_muted(&alert.group));
        drop(state);
        if wrote {
            self.home.wrote();
        }
        if changed {
            self.home.changed();
        }
        for alert in alerts {
            self.home.alert(alert);
        }
    }

    /// Makes as many of a line's calls as may run at once. `groups` says which there are, where
    /// that is known: a host that Vendetta made hears of its own agents' alone.
    fn go_on(
        &self,
        name: &str,
        line: &mut Line,
        groups: Option<&dyn Fn() -> Vec<String>>,
        now: Instant,
    ) {
        while line.running < AT_ONCE && !line.kept_goes && !self.open().lists(name) {
            if let Some(groups) = groups
                && line.kept.is_some_and(|kept| kept <= now)
            {
                if line.running == 0 {
                    line.kept = None;
                    line.kept_goes = true;
                    line.running += 1;
                    let (method, params) = calls::typed(&GroupKept { groups: groups() });
                    self.on_a_thread(name, move |it, line| {
                        let came = it.ask(line, None, method, params, limit());
                        it.told_kept(line, came.is_ok());
                    });
                }
                return;
            }
            // What gives, stops or joins goes ahead of what only asks.
            let first = |(_, call): &(String, Call)| !matches!(call.what, What::Read { .. });
            let at = {
                let open = self.open();
                let free = |(group, call): &(String, Call)| !open.elsewhere(name, group, call.no);
                let mut all = line.waiting.iter();
                let ahead = all.position(|one| first(one) && free(one));
                ahead.or_else(|| line.waiting.iter().position(free))
            };
            let Some((group, call)) = at.and_then(|at| line.waiting.remove(at)) else {
                return;
            };
            line.running += 1;
            self.on_a_thread(name, move |it, line| {
                let came = it.ask_member(line, &group, &call);
                it.came(line, &group, &call, came);
            });
        }
    }

    /// Makes a call to `line` on a thread of its own, which takes in what came of it.
    fn on_a_thread(&self, line: &str, call: impl FnOnce(&Self, &str) + Send + 'static) {
        let Some(it) = self.me.upgrade() else { return };
        let line = line.to_owned();
        vendetta_instance::Builder::new()
            .name("group-call".into())
            .spawn(move || call(&it, &line))
            .expect("the system gives a thread");
    }

    /// Gives a member its files before the turn that names them.
    fn ask_member(&self, line: &str, group: &str, call: &Call) -> Result<Value, String> {
        let mut call = call.clone();
        self.give_files(line, group, &mut call)?;
        let (method, params) = calls::request(group, &call);
        let of = Some((group.to_owned(), call.no));
        let came = self.ask(line, of, method, params, limit());
        if let (Err(said), What::Turn { turn, .. }) = (&came, &call.what)
            && said.starts_with("group_files:")
        {
            self.files_went(group, turn);
        }
        came
    }

    fn told_kept(&self, line: &str, well: bool) {
        if vendetta_instance::ended() {
            return;
        }
        let mut state = self.state();
        if let Some(line) = state.lines.get_mut(line) {
            line.running -= 1;
            line.kept_goes = false;
            if well {
                line.kept_retry.went_well();
            } else if line.kept.is_none() {
                line.kept = Some(line.kept_retry.after(Instant::now()));
            }
        }
        self.done(state);
    }

    fn came(&self, line: &str, group: &str, call: &Call, came: Result<Value, String>) {
        // One that found the state of an ended worker gone says nothing of the member.
        if vendetta_instance::ended() {
            return;
        }
        let answer = calls::answer(call, came);
        // It says nothing, or nothing that lets the member go on.
        let any = match &answer {
            Answer::Nothing | Answer::NotMember => false,
            Answer::Turn(read) => {
                !(read.state == TurnState::Unknown && matches!(call.what, What::Turn { .. }))
            }
            _ => true,
        };
        let mut state = self.state();
        if let Some(line) = state.lines.get_mut(line) {
            line.running -= 1;
        }
        if let Some(slot) = state.groups.get_mut(group) {
            let follow = slot.follow.entry(call.no).or_default();
            follow.answered(any, Instant::now());
        }
        // Also while it is out of use: the call is over, and is made again after that.
        self.is_in_use(&mut state, group);
        let _ = self.step_in(&mut state, group, Vec::new(), |keeper, step| {
            keeper.answered(step, call.id, answer)
        });
        self.done(state);
    }

    /// Takes up what was noted and what is due.
    fn work(&self) {
        let came = self.take_noted();
        let mut state = self.state();
        let now = Instant::now();
        if !state.read && (state.read_again).is_some_and(|again| again <= now) {
            self.read_folder(&mut state);
        }
        if came.log_opened {
            for slot in state.groups.values_mut() {
                slot.chat = None;
                slot.again = Some(now);
                slot.retry.went_well();
            }
        }
        if came.log_opened || state.drop_left.is_some_and(|again| again <= now) {
            self.drop_left(&mut state);
        }
        for line in &came.connected {
            let line = state.lines.entry(line.clone()).or_default();
            line.kept = Some(now);
            line.kept_retry.went_well();
        }
        self.wake_members(&mut state, now, |agent| {
            came.woken.contains(agent) || came.connected.contains(&self.home.line(agent))
        });
        self.take_out(&mut state, NoMember::Gone, |agent| {
            let gone = came.gone.get(&self.home.line(agent));
            gone.is_some_and(|gone| gone.contains(&self.home.listed_as(agent)))
        });
        self.take_out_left(&mut state);
        // Its calls would only pile up.
        if !self.home.keeps() {
            return self.done(state);
        }

        let ids: Vec<String> = state.groups.keys().cloned().collect();
        for id in ids {
            self.look(&mut state, &id, now);
        }
        self.done(state);
    }

    /// Has the members in the conversations that `which` names looked at now.
    fn wake_members(&self, state: &mut State, now: Instant, which: impl Fn(&str) -> bool) {
        for slot in state.groups.values_mut() {
            let Some(keeper) = &slot.keeper else { continue };
            for member in &keeper.group().members {
                if keeper.group().follows(member.no) && which(&member.agent) {
                    slot.follow.entry(member.no).or_default().wake(now);
                }
            }
        }
    }

    /// Takes the members out whose workers left, before this is back: afterwards nothing may tell
    /// any more where they ran.
    pub fn workers_left(&self) {
        let mut state = self.state();
        self.take_out_left(&mut state);
        self.drop_left(&mut state);
        self.done(state);
    }

    fn take_out_left(&self, state: &mut State) {
        self.take_out(state, NoMember::Computer, |agent| {
            self.home.has_left(&self.home.line(agent))
        });
        // Asked at every look: what failed is done by the next.
        let _ = self.take_out_people(state, |person| self.home.has_left(&person.worker));
    }

    /// Takes the members out whose conversations `which` names.
    fn take_out(&self, state: &mut State, why: NoMember, which: impl Fn(&str) -> bool) {
        let mut out = Vec::new();
        for (id, slot) in &state.groups {
            let group = slot.keeper.as_ref().map(Keeper::group);
            let agents = group.into_iter().flat_map(|group| group.agents());
            let agents = agents.filter(|member| which(&member.agent));
            out.extend(agents.map(|member| (id.clone(), member.no)));
        }
        for (id, no) in out {
            // One that fails is told so by its worker when it is asked next.
            let _ = self.step(state, &id, Vec::new(), |keeper, step| {
                keeper.remove(step, no, Some(why))
            });
        }
    }

    /// Looks at a group, or at those of its members, that are due.
    fn look(&self, state: &mut State, id: &str, now: Instant) {
        let Some(slot) = state.groups.get_mut(id) else {
            return;
        };
        if slot.again.is_some_and(|again| again <= now) {
            slot.again = None;
            let _ = self.step(state, id, Vec::new(), |keeper, step| {
                keeper.look(step, None)
            });
            return;
        }
        if slot.out_of_use.is_some() {
            return;
        }
        let mut due = Vec::new();
        for (no, follow) in &mut slot.follow {
            if follow.next.is_some_and(|next| next <= now) {
                follow.looked(now);
                due.push(*no);
            }
        }
        for no in due {
            let _ = self.step(state, id, Vec::new(), |keeper, step| {
                keeper.look(step, Some(no))
            });
        }
    }
}

impl State {
    fn is_muted(&self, id: &str) -> bool {
        let keeper = self.groups.get(id).and_then(|slot| slot.keeper.as_ref());
        keeper.is_some_and(|keeper| keeper.group().muted)
    }

    /// When the next thing is due by itself.
    fn next_due(&self, now: Instant) -> Option<Instant> {
        let again = self.groups.values().filter_map(|slot| slot.again);
        let used = self
            .groups
            .values()
            .filter(|slot| slot.out_of_use.is_none());
        let follow = used.flat_map(|slot| slot.follow.values().filter_map(|follow| follow.next));
        // One that is due already goes once the calls before it are back.
        let kept = self.lines.values().filter_map(|line| line.kept);
        let kept = kept.filter(|kept| *kept > now);
        let own = self.read_again.into_iter().chain(self.drop_left);
        again.chain(follow).chain(kept).chain(own).min()
    }

    /// The conversations in which something may happen that a group waits for.
    fn watched(&self) -> HashSet<String> {
        let used = self
            .groups
            .values()
            .filter(|slot| slot.out_of_use.is_none());
        let groups = used.filter_map(|slot| slot.keeper.as_ref().map(Keeper::group));
        let members = groups.flat_map(|group| {
            let members = group.members.iter();
            members.filter(|member| group.follows(member.no))
        });
        members.map(|member| member.agent.clone()).collect()
    }
}

impl Slot {
    /// Something of it could not be written or read: it is compared with the log anew before
    /// anything else is done with it, and by itself soon.
    fn failed(&mut self, now: Instant) {
        self.chat = None;
        self.again = Some(self.retry.after(now));
    }

    fn view(&self, id: &str) -> GroupChat {
        let mut shown = match &self.keeper {
            Some(keeper) => view::view(keeper),
            None => GroupChat {
                id: id.to_owned(),
                title: self.shown.title.clone(),
                ..GroupChat::default()
            },
        };
        shown.out_of_use = self.out_of_use;
        shown
    }
}

/// The ids of the groups whose files are in `folder`.
pub fn kept_in(folder: &Path) -> std::io::Result<Vec<String>> {
    let names = names_in(folder)?;
    let ids = names.iter().filter_map(|name| name.strip_suffix(".json"));
    Ok(ids
        .filter(|id| is_group_id(id))
        .map(str::to_owned)
        .collect())
}

fn names_in(folder: &Path) -> std::io::Result<Vec<String>> {
    let entries = match std::fs::read_dir(folder) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut names = Vec::new();
    for entry in entries {
        names.extend(entry?.file_name().into_string());
    }
    Ok(names)
}

/// The group's chat in the log: its own, or the one that a worker brought its rows into, or a new
/// one. And whether the log has all rows that the group's file tells of.
fn fit_chat(log: &mut Log, keeper: &Keeper) -> vendetta_message_log::Result<(String, bool)> {
    let group = keeper.group();
    let mut chat = match log.chat_of(HARNESS, &group.id)? {
        Some(chat) => chat,
        None if let Some(brought) = log.chat_of(taking::JOINING, &group.id)? => {
            let chat = Chat {
                home: vendetta_protocol_rt::programs::host_name(),
                harness: HARNESS.to_owned(),
                title: Some(group.title.clone()),
                ..brought
            };
            log.put_chat(&chat)?;
            chat
        }
        None if group.taken > 0 => return Ok((String::new(), false)),
        None => Chat {
            id: vendetta_protocol_rt::process::uuid()
                .map_err(|error| std::io::Error::other(error.to_string()))?,
            home: vendetta_protocol_rt::programs::host_name(),
            term: 1,
            harness: HARNESS.to_owned(),
            conversation: Some(group.id.clone()),
            project: None,
            title: None,
            created_ms: group.created_ms,
            read_n: 0,
            muted: false,
            moved_from: None,
        },
    };
    if chat.title.as_deref() != Some(&group.title) {
        chat.title = Some(group.title.clone());
        log.put_chat(&chat)?;
    }
    let whole = taking::last_row(log, &chat.id)? >= group.taken;
    Ok((chat.id, whole))
}

fn name(keeper: &Keeper, no: u32) -> &str {
    keeper.group().name_of(no).unwrap_or("You")
}

fn alert(keeper: &Keeper, text: String) -> Alert {
    let group = keeper.group();
    Alert {
        group: group.id.clone(),
        title: group.title.clone(),
        text,
    }
}

/// The asks that wait for the owner.
fn held(keeper: &Keeper) -> HashSet<(i64, u32)> {
    let asks = keeper.group().asks.iter();
    asks.filter(|ask| ask.state == AskState::Held)
        .map(|ask| (ask.row, ask.member))
        .collect()
}

fn held_since(keeper: &Keeper, before: &HashSet<(i64, u32)>) -> Vec<(i64, u32)> {
    let mut new: Vec<_> = held(keeper).difference(before).copied().collect();
    new.sort_unstable();
    new
}

/// Tells the owner of a reply that is to them, of a person's message to them, and of a person who
/// stopped what they had asked. Of another reply it gives the member: they are told once nothing
/// else runs.
fn tell_said(
    keeper: &Keeper,
    said: &vendetta_groups::Data,
    alerts: &mut Vec<Alert>,
) -> Option<u32> {
    let group = keeper.group();
    if said.by.is_some() && said.to.contains(&OWNER) {
        let text = format!("{}.", said.notice()?);
        alerts.push(alert(keeper, text));
        return None;
    }
    let from = said.from?;
    if group.person(from).is_some() {
        if said.to.contains(&OWNER) {
            let text = format!("{} wrote to you.", name(keeper, from));
            alerts.push(alert(keeper, text));
        }
        return None;
    }
    let turn = said.turn.as_deref().unwrap_or_default();
    // They stopped it, or were told who did.
    if group.turn(turn).is_some_and(|turn| turn.stopped) {
        return None;
    }
    let answers = group.asks_in(turn).any(|ask| ask.from == OWNER);
    if !answers && !said.to.contains(&OWNER) {
        return Some(from);
    }
    let text = match answers {
        true => format!("{} replied to you.", name(keeper, from)),
        false => format!("{} named you.", name(keeper, from)),
    };
    alerts.push(alert(keeper, text));
    None
}
