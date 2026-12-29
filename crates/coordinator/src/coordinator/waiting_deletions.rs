//! The deletions the owner asked for while the agents' workers were off, or
//! needed their update, one for each conversation, in `waiting-deletions.json`.
//! Keys and a worker's own reasons only: never a title or a word of a
//! conversation. An agent's own Delete never waits.
//!
//! - Nothing is deleted, here either, before the worker says so: only it knows
//!   whether the agent is at work. It is asked whenever it is linked by a version
//!   that keeps a chat started again, by one
//!   whole call under one request ID, which its ledger answers after a restart
//!   too. The ID changes only when the first ask's end is unknown there, another
//!   Delete had the conversation's turn, or it changed meanwhile: asked anew, it is deleted, or
//!   known to have been.
//! - One is `sent` before it is sent, and can be taken back until then. It goes
//!   back to `waits` only when nothing can have reached the worker, now or before.
//! - The time the owner asked goes with it: a conversation used or started again
//!   since is kept. So is one the owner keeps there, an exited one too: a mark
//!   has no time, so it may be their later word.
//! - A refused one stays, for the owner to see why, until it is deleted, asked
//!   for again, or put away. Its alert is told once, under a request ID of its own.
//! - `coordinator remove` confirms a worker's, `coordinator leave` does not. Then,
//!   and on `unknown_agent`, the copy here is deleted here. Otherwise the worker's
//!   deletion takes it (`log_delete`), and one is over once the copy went, before
//!   the answer or after it: the answer deletes nothing itself, as it may be late
//!   and the chat may run there again.
//! - Every worker of the owner's keeps the list as last told
//!   (`agents::waiting_deletions`); only the coordinator changes it.

use super::serve::Coordinator;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use vendetta_base::link::settled::{cut_off, settles, still_runs};
use vendetta_message_log::Gone;
use vendetta_protocol::{
    logged_identity,
    rpc::{
        coordinator::{FleetCall, WORKER_REMOVED},
        deletions::{
            DELETE_GOES_ON, DeletedConversation, DeletionAsked, DeletionTakenBack,
            STOPPED_NOT_DELETED, TakeBackDeletion, WaitingDeletion, WaitingState,
        },
        teams::{AgentDeleted, DeleteAgent},
    },
    sandbox_not_ready, worker_identity,
};

/// The most kept; the oldest refused ones go for another.
const LIMIT: usize = 1024;
/// How long after a linked worker gave no answer it is asked again.
const AGAIN: Duration = Duration::from_secs(10);
/// How long a worker is linked before it is given an alert: one just started has
/// no plugin yet that would sound it.
const LISTENS: Duration = Duration::from_secs(10);
/// The most of a worker's reason kept: an alert holds it with its own words.
const REASON: usize = 160;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Deletion {
    /// Its conversation, wrapped as its worker's.
    agent: String,
    /// The owner deleted it from the exited ones.
    exited: bool,
    asked_ms: i64,
    /// The request ID its worker knows it by.
    id: String,
    state: WaitingState,
    /// Why its worker kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    /// The owner is still to be told that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    untold: bool,
    /// Its worker has it no more, or was removed: what is here is to go.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    only_here: bool,
    /// Its worker deleted it: it ends once the copy here is gone too, by that
    /// worker's own word, as the chat may run there again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    deleted: bool,
    /// Its worker took it out of the copy here, once asked: what is there now came later.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    copy_gone: bool,
}

impl Deletion {
    fn worker(&self) -> &str {
        worker_identity(&self.agent).map_or("", |(worker, _)| worker)
    }

    /// Whether anything is left to do but for the owner.
    fn open(&self) -> bool {
        self.only_here || !self.deleted && (self.state != WaitingState::Refused || self.untold)
    }

    fn shown(&self) -> DeletionAsked {
        DeletionAsked {
            asked_ms: self.asked_ms,
            state: self.state,
            computer: None,
            reason: self.reason.clone(),
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u64,
    value: Vec<Deletion>,
}

pub struct WaitingDeletions {
    path: PathBuf,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    saved: Saved,
    /// The workers being asked now.
    asking: HashSet<String>,
    /// When one that gave no answer is asked again.
    again: HashMap<String, Instant>,
    /// When each linked last.
    linked: HashMap<String, Instant>,
}

/// What a worker answered.
enum Answer {
    Deleted,
    /// It has no such conversation.
    Unknown,
    Refused(String),
    /// It began, and a restart left it unknown whether it ended; or another
    /// Delete of it went on there; or it changed there meanwhile.
    Uncertain,
    /// It did not answer; whether it may be deleting it.
    None {
        may_run: bool,
    },
}

impl WaitingDeletions {
    pub fn open(path: PathBuf) -> Result<Self> {
        let saved = vendetta_protocol_rt::load_json(&path, super::MAX_STATE)?;
        Ok(Self {
            path,
            state: Mutex::new(State {
                saved,
                ..State::default()
            }),
            changed: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Changes the list, saved before it counts.
    fn change<T>(&self, change: impl FnOnce(&mut Vec<Deletion>) -> Result<T>) -> Result<T> {
        let mut state = self.lock();
        let mut value = state.saved.value.clone();
        let answer = change(&mut value)?;
        if value != state.saved.value {
            let next = Saved {
                version: state.saved.version + 1,
                value,
            };
            vendetta_protocol_rt::write_private(&self.path, &serde_json::to_vec(&next)?)
                .context("Keep the deletions that wait")?;
            state.saved = next;
            self.changed.notify_all();
        }
        Ok(answer)
    }

    /// Changes `one` as it stands now, if it is still kept.
    fn change_one(&self, one: &Deletion, change: impl FnOnce(&mut Deletion)) -> Result<bool> {
        self.change(|list| {
            let kept = list.iter_mut().find(|kept| kept.id == one.id);
            Ok(kept.map(change).is_some())
        })
    }

    /// Raised by every change of [`Self::shown`].
    pub fn version(&self) -> u64 {
        self.lock().saved.version
    }

    /// The version, and each deletion as the owner's apps show it, but for the
    /// workers' names.
    fn shown(&self) -> (u64, Vec<WaitingDeletion>) {
        let state = self.lock();
        let shown = |one: &Deletion| WaitingDeletion {
            conversation_key: one.agent.clone(),
            deletion: one.shown(),
        };
        let shown = state.saved.value.iter().map(shown).collect();
        (state.saved.version, shown)
    }

    /// The deletion of conversation `key`, wrapped as its worker's.
    pub fn of(&self, key: &str) -> Option<DeletionAsked> {
        let state = self.lock();
        let mut kept = state.saved.value.iter();
        kept.find(|one| one.agent == key).map(Deletion::shown)
    }

    /// Keeps the owner's deletion of `agent`, asked for at `now`. One that waits
    /// already is that one; one that was refused is asked anew, as is one its
    /// worker deleted, as the chat may have run there again. `enrolled`: whether
    /// its worker is one, looked at as it is kept, or [`Self::worker_removed`]
    /// could pass between.
    fn ask(
        &self,
        agent: &str,
        exited: bool,
        now: i64,
        enrolled: impl FnOnce() -> bool,
    ) -> Result<DeletionAsked> {
        let id = vendetta_protocol_rt::process::uuid()?;
        self.change(|list| {
            ensure!(enrolled(), "Its worker is not one of the owner's");
            if let Some(at) = list.iter().position(|one| one.agent == agent) {
                let one = &list[at];
                let over = one.state == WaitingState::Refused || one.deleted;
                if one.only_here || !over {
                    return Ok(one.shown());
                }
                list.remove(at);
            }
            if list.len() >= LIMIT {
                let told = |one: &Deletion| one.state == WaitingState::Refused && !one.untold;
                let over = list.iter().position(told);
                list.remove(over.context("Too many deletions wait for their computers")?);
            }
            let one = Deletion {
                agent: agent.to_owned(),
                exited,
                asked_ms: now,
                id,
                state: WaitingState::Waits,
                reason: None,
                untold: false,
                only_here: false,
                deleted: false,
                copy_gone: false,
            };
            let shown = one.shown();
            list.push(one);
            Ok(shown)
        })
    }

    /// Whether no deletion of `agent` is under way any more: one its worker was
    /// asked for goes on.
    fn take_back(&self, agent: &str) -> Result<bool> {
        self.change(|list| {
            list.retain(|one| one.agent != agent || one.state == WaitingState::Sent);
            Ok(list.iter().all(|one| one.agent != agent))
        })
    }

    /// Their worker deleted these: one it had refused before is done.
    pub fn deleted_since(&self, keys: &[String]) -> Result<()> {
        self.change(|list| {
            list.retain(|one| one.state != WaitingState::Refused || !keys.contains(&one.agent));
            Ok(())
        })
    }

    /// Worker `id` was removed for good, which confirms its deletions.
    pub fn worker_removed(&self, id: &str) -> Result<()> {
        self.change(|list| {
            list.retain(|one| one.worker() != id || one.state != WaitingState::Refused);
            for one in list.iter_mut().filter(|one| one.worker() == id) {
                (one.state, one.only_here) = (WaitingState::Sent, true);
            }
            Ok(())
        })
    }

    /// Those that end with the copy here, of worker `id` or of any.
    fn deleted(&self, id: Option<&str>) -> Vec<Deletion> {
        let state = self.lock();
        let list = state.saved.value.iter();
        list.filter(|one| one.deleted && id.is_none_or(|id| one.worker() == id))
            .cloned()
            .collect()
    }

    /// Worker `id`'s that it was asked for, and has not said how it went.
    fn sent_to(&self, id: &str) -> Vec<Deletion> {
        let state = self.lock();
        let list = state.saved.value.iter();
        list.filter(|one| one.worker() == id && one.state == WaitingState::Sent && !one.deleted)
            .cloned()
            .collect()
    }

    /// Nothing is left of `one`; `everywhere`, not on its worker alone.
    fn done(&self, one: &Deletion, everywhere: bool) -> Result<()> {
        self.change(|list| {
            // Its worker was removed meanwhile: all that is here goes first.
            list.retain(|kept| kept.id != one.id || kept.only_here && !everywhere);
            Ok(())
        })
    }

    /// The workers it has any of.
    fn workers(&self) -> HashSet<String> {
        let state = self.lock();
        let list = state.saved.value.iter();
        list.map(|one| one.worker().to_owned()).collect()
    }

    /// Worker `id` linked: it is asked now.
    pub fn linked(&self, id: &str) {
        let mut state = self.lock();
        state.again.remove(id);
        state.linked.insert(id.to_owned(), Instant::now());
        self.changed.notify_all();
    }

    /// Whether an alert given to worker `id` now sounds.
    fn listens(&self, id: &str) -> bool {
        let listens = vendetta_protocol::timer("DELETION_ALERT", LISTENS);
        let state = self.lock();
        state
            .linked
            .get(id)
            .is_none_or(|at| at.elapsed() >= listens)
    }

    /// The next worker with anything to do, once `reached` says it can be asked;
    /// it is being asked until [`Self::asked`].
    fn next(&self, reached: impl Fn(&str) -> bool) -> String {
        let mut state = self.lock();
        loop {
            let now = Instant::now();
            let mut until = None;
            let mut due = None;
            for one in state.saved.value.iter().filter(|one| one.open()) {
                let worker = one.worker();
                if state.asking.contains(worker) || !(one.only_here || reached(worker)) {
                    continue;
                }
                match state.again.get(worker) {
                    Some(again) if *again > now => {
                        until = Some(until.map_or(*again, |until: Instant| until.min(*again)));
                    }
                    _ => {
                        due = Some(worker.to_owned());
                        break;
                    }
                }
            }
            if let Some(worker) = due {
                state.asking.insert(worker.clone());
                return worker;
            }
            state = match until {
                Some(until) => {
                    let left = until.saturating_duration_since(now);
                    let waited = self.changed.wait_timeout(state, left);
                    waited.unwrap_or_else(|p| p.into_inner()).0
                }
                None => self.changed.wait(state).unwrap_or_else(|p| p.into_inner()),
            };
        }
    }

    /// Worker `id` was asked for all it had, `done` when it answered each.
    fn asked(&self, id: &str, done: bool) {
        let mut state = self.lock();
        state.asking.remove(id);
        if done {
            state.again.remove(id);
        } else {
            let again = vendetta_protocol::timer("DELETION_AGAIN", AGAIN);
            state.again.insert(id.to_owned(), Instant::now() + again);
        }
        self.changed.notify_all();
    }

    /// Worker `id`'s oldest with anything to do that is not among `tried`.
    fn open_of(&self, id: &str, tried: &HashSet<String>) -> Option<Deletion> {
        let state = self.lock();
        let mut list = state.saved.value.iter();
        list.find(|one| one.worker() == id && one.open() && !tried.contains(&one.agent))
            .cloned()
    }

    /// Whether `one` may be sent now: said before it is, as from then on it
    /// can't be taken back.
    fn sent(&self, one: &Deletion) -> Result<bool> {
        self.change_one(one, |kept| kept.state = WaitingState::Sent)
    }

    fn answered(&self, one: &Deletion, answer: Answer) -> Result<()> {
        let anew = vendetta_protocol_rt::process::uuid()?;
        self.change(|list| {
            let Some(at) = list.iter().position(|kept| kept.id == one.id) else {
                return Ok(());
            };
            let kept = &mut list[at];
            match answer {
                // Its worker was removed meanwhile, which confirmed it.
                _ if kept.only_here => {}
                Answer::Deleted if kept.copy_gone => {
                    list.remove(at);
                }
                Answer::Deleted => kept.deleted = true,
                Answer::Unknown => kept.only_here = true,
                Answer::Refused(reason) => {
                    kept.state = WaitingState::Refused;
                    kept.reason = Some(reason);
                    kept.untold = true;
                }
                // Asked anew it is deleted, or known to have been.
                Answer::Uncertain => kept.id = anew,
                // Nothing of it was sent, now or before: it can be taken back again.
                Answer::None { may_run: false } if one.state == WaitingState::Waits => {
                    kept.state = WaitingState::Waits;
                    kept.copy_gone = false;
                }
                Answer::None { .. } => {}
            }
            Ok(())
        })
    }
}

/// `fleet_delete_later {agent, exited}`: the owner deletes an agent whose worker
/// is off.
pub(super) fn ask(coordinator: &Coordinator, asked: &DeleteAgent) -> Result<DeletionAsked> {
    let (worker, agent) = worker_identity(&asked.agent).context("It names no worker's agent")?;
    logged_identity(agent).context("It names no agent's conversation")?;
    let enrolled = || coordinator.registry.is_owner_worker(worker);
    let now = super::now_ms();
    let kept = (coordinator.deletions).ask(&asked.agent, asked.exited, now, enrolled)?;
    coordinator.homes.deleted(agent, worker)?;
    // Of a move that ends so, its schedules fire where it stays.
    super::homes::follow(coordinator)?;
    Ok(DeletionAsked {
        computer: coordinator.registry.name(worker),
        ..kept
    })
}

/// What is left of a deleted chat at a computer it lived at before goes too, once that is linked:
/// `agent` is its key there.
pub(super) fn leave(coordinator: &Coordinator, agent: &str) -> Result<()> {
    let (worker, ..) = named(agent)?;
    let enrolled = || coordinator.registry.is_owner_worker(worker);
    (coordinator.deletions).ask(agent, true, super::now_ms(), enrolled)?;
    Ok(())
}

/// The version, and what each of the owner's workers is told of the deletions.
pub(super) fn told(coordinator: &Coordinator) -> (u64, Vec<WaitingDeletion>) {
    let (version, mut told) = coordinator.deletions.shown();
    for one in &mut told {
        let worker = worker_identity(&one.conversation_key);
        one.deletion.computer = worker.and_then(|(id, _)| coordinator.registry.name(id));
    }
    (version, told)
}

/// `fleet_take_back_deletion {agent}`: the owner wants it kept after all.
pub(super) fn take_back(coordinator: &Coordinator, params: Value) -> Result<Value> {
    let back: TakeBackDeletion = serde_json::from_value(params)?;
    // It may have been carried out a moment ago: nobody says then that the chat stays.
    let why = if coordinator.deletions.of(&back.agent).is_none() {
        Some("No deletion of it waits any more")
    } else if !coordinator.deletions.take_back(&back.agent)? {
        Some("Its computer is deleting it now")
    } else {
        None
    };
    Ok(serde_json::to_value(DeletionTakenBack {
        taken_back: why.is_none(),
        reason: why.map(str::to_owned),
    })?)
}

/// Ends what a cut left open: the deletions of a worker that was removed, and those
/// whose copy went.
fn settle(coordinator: &Coordinator) -> Result<()> {
    let deletions = &coordinator.deletions;
    for worker in deletions.workers() {
        let former = coordinator.registry.former(&worker);
        if former.is_some_and(|former| former.removed) {
            deletions.worker_removed(&worker)?;
        }
    }
    let deleted = deletions.deleted(None);
    deleted.iter().try_for_each(|one| copied(coordinator, one))
}

/// Worker `id`'s copy changed: its deletions whose chat went with that end.
pub(super) fn copy_changed(coordinator: &Coordinator, id: &str) -> Result<()> {
    let deleted = coordinator.deletions.deleted(Some(id));
    deleted.iter().try_for_each(|one| copied(coordinator, one))
}

/// Worker `id` took `gone` out of its copy: noted for those it was asked for, as the chat may run
/// there again, and be copied here, before the worker's answer is heard.
pub(super) fn copy_deleted(coordinator: &Coordinator, id: &str, gone: &[Gone]) -> Result<()> {
    for one in coordinator.deletions.sent_to(id) {
        let (worker, harness, session) = named(&one.agent)?;
        let its = |gone: &Gone| {
            (gone.harness.as_deref(), gone.conversation.as_deref())
                == (Some(harness), Some(session))
        };
        if gone.iter().any(its) && !coordinator.message_logs.holds(worker, harness, session)? {
            (coordinator.deletions).change_one(&one, |kept| kept.copy_gone = true)?;
        }
    }
    Ok(())
}

/// Ends `one`, which its worker deleted, unless the copy here still has it.
fn copied(coordinator: &Coordinator, one: &Deletion) -> Result<()> {
    let (worker, harness, session) = named(&one.agent)?;
    if !coordinator.message_logs.holds(worker, harness, session)? {
        coordinator.deletions.done(one, false)?;
    }
    Ok(())
}

/// Whether `worker` can be asked now: one that needs the update cannot, and would delete a chat
/// that was started again.
fn takes(coordinator: &Coordinator, worker: &str) -> bool {
    coordinator.router.link(worker).is_ok()
}

/// Asks each worker for what waits for it once it is linked, for as long as the
/// coordinator runs: each on a thread of its own, as one may have to stop the
/// agent first.
pub(super) fn run(coordinator: &Arc<Coordinator>) {
    let deletions = &coordinator.deletions;
    if let Err(error) = settle(coordinator) {
        eprintln!("Coordinator: some deletions stay until it starts again: {error:#}");
    }
    loop {
        let worker = deletions.next(|worker| takes(coordinator, worker));
        let spawned = vendetta_instance::Builder::new()
            .name("coordinator deletion".into())
            .spawn({
                let (coordinator, worker) = (coordinator.clone(), worker.clone());
                move || {
                    let done = ask_worker(&coordinator, &worker);
                    coordinator.deletions.asked(&worker, done);
                }
            });
        if let Err(error) = spawned {
            eprintln!("Coordinator: worker {worker}'s deletions wait: {error}");
            deletions.asked(&worker, false);
        }
    }
}

/// Whether worker `id` answered for each that waits for it.
fn ask_worker(coordinator: &Coordinator, id: &str) -> bool {
    // Those to be asked again later.
    let mut tried = HashSet::new();
    while let Some(one) = coordinator.deletions.open_of(id, &tried) {
        let went_on = step(coordinator, id, &one).unwrap_or_else(|error| {
            eprintln!("Coordinator: a deletion on worker {id} waits: {error:#}");
            false
        });
        if !went_on {
            tried.insert(one.agent);
        }
    }
    tried.is_empty()
}

/// Does what is next to do of `one`; whether it went on.
fn step(coordinator: &Coordinator, worker: &str, one: &Deletion) -> Result<bool> {
    let deletions = &coordinator.deletions;
    if one.only_here {
        forget(coordinator, &one.agent)?;
        deletions.done(one, true)?;
        return Ok(true);
    }
    if one.state == WaitingState::Refused {
        let told = deletions.listens(worker) && alert(coordinator, worker, one);
        if told {
            deletions.change_one(one, |kept| kept.untold = false)?;
        }
        return Ok(told);
    }
    // Another link of it, by its older version, may have come meanwhile.
    if !takes(coordinator, worker) {
        return Ok(false);
    }
    // Taken back meanwhile, it is not among them any more.
    if !deletions.sent(one)? {
        return Ok(true);
    }
    let answer = delete(coordinator, worker, one);
    let went_on = !matches!(answer, Answer::None { .. } | Answer::Uncertain);
    let deleted = matches!(answer, Answer::Deleted);
    deletions.answered(one, answer)?;
    if deleted {
        // Its worker may have said so of the copy before it answered.
        copied(coordinator, one)?;
    }
    Ok(went_on)
}

/// Has `worker` delete `one`, unless it was used since the owner asked, or is kept
/// there: a mark says not when it was set, so it may be the owner's later word. Of a chat that moved
/// it is an older one, and the chat is deleted where it lived.
fn delete(coordinator: &Coordinator, worker: &str, one: &Deletion) -> Answer {
    // Its clock may differ, and so may this one from what it was then: the earlier counts.
    let ago = super::now_ms().saturating_sub(one.asked_ms).max(0);
    let (_, conversation) = worker_identity(&one.agent).unwrap_or_default();
    let unless_kept = !coordinator.homes.left_over(conversation, worker);
    let asked = json!({"agent": one.agent, "exited": one.exited, "asked_ms_ago": ago,
        "unused_since_ms": one.asked_ms, "unless_kept": unless_kept});
    let answer = call(coordinator, worker, "delete_agent", asked, one.id.clone())
        .and_then(|answer| Ok(serde_json::from_value::<AgentDeleted>(answer)?));
    match answer {
        Ok(answer) if answer.deleted => Answer::Deleted,
        // What the owner would do: asked anew, one used or started again since is kept still.
        Ok(answer) if answer.reason.as_deref() == Some(STOPPED_NOT_DELETED) => Answer::Uncertain,
        Ok(answer) => Answer::Refused(match answer.reason {
            Some(reason) => reason.chars().take(REASON).collect(),
            None => "It was refused".into(),
        }),
        Err(error) if !settles(&error) => Answer::None {
            may_run: cut_off(&error) || still_runs(&error),
        },
        Err(error) => {
            let said = format!("{error:#}");
            if said.starts_with("unknown_agent") {
                return Answer::Unknown;
            }
            // Removed for good, `worker_removed` ends it; one that left may be back.
            if said.starts_with(WORKER_REMOVED) {
                return Answer::None { may_run: false };
            }
            // It answers this until its sandbox runs again, and remembers none of it.
            if sandbox_not_ready(&said) {
                return Answer::None { may_run: false };
            }
            if said.contains("is uncertain") || said.starts_with(DELETE_GOES_ON) {
                return Answer::Uncertain;
            }
            // Its sandbox is stopped: what the owner can do about it.
            if let Some(why) = said.strip_prefix("sandbox_stopped: ") {
                return Answer::Refused(why.chars().take(REASON).collect());
            }
            // Why may name files, and stays here.
            eprintln!("Coordinator: worker {worker} could not delete an agent: {said}");
            Answer::Refused("It could not be deleted there".into())
        }
    }
}

/// Alerts the owner in the chat `worker` kept; whether that is done with.
fn alert(coordinator: &Coordinator, worker: &str, one: &Deletion) -> bool {
    let reason = one.reason.as_deref().unwrap_or("It was refused");
    let reason = match reason.strip_prefix("It ") {
        Some(rest) => format!("it {rest}"),
        None => reason.to_owned(),
    };
    let text = format!("Not deleted: {reason}. You deleted this chat while its computer was off.");
    let params = json!({"text": text, "agent": one.agent});
    match call(
        coordinator,
        worker,
        "alert",
        params,
        format!("{}-alert", one.id),
    ) {
        Ok(_) => true,
        Err(error) if !settles(&error) => false,
        Err(error) => {
            eprintln!("Coordinator: that worker {worker} kept a chat was not told: {error:#}");
            true
        }
    }
}

/// One whole call of the owner's to `worker`, which runs it once under `id`.
fn call(
    coordinator: &Coordinator,
    worker: &str,
    method: &str,
    params: Value,
    id: String,
) -> Result<Value> {
    let call = FleetCall {
        method: method.to_owned(),
        params,
        request_id: Some(id),
        ..Default::default()
    };
    // Its own request IDs, apart from every worker's.
    coordinator.router.call("coordinator", true, worker, call)
}

/// The worker, harness and session of `key`, a worker's conversation.
fn named(key: &str) -> Result<(&str, &str, &str)> {
    let (worker, agent) = worker_identity(key).context("Not a worker's key")?;
    let (harness, session) = logged_identity(agent).context("Not a conversation's")?;
    Ok((worker, harness, session))
}

/// Deletes what is here of conversation `key`, which its worker can't say: its
/// copied chat, and the app's.
pub(super) fn forget(coordinator: &Coordinator, key: &str) -> Result<()> {
    let (worker, harness, session) = named(key)?;
    coordinator.message_logs.forget(worker, harness, session)?;
    coordinator.deletions.deleted_since(&[key.to_owned()])?;
    coordinator.deleted_chats.add(vec![DeletedConversation {
        conversation: key.to_owned(),
        processes: Vec::new(),
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "00112233aabbccdd";
    const B: &str = "ffeeddccbbaa9988";

    fn key(worker: &str, session: &str) -> String {
        let conversation = vendetta_protocol::conversation_key("", "claude", 0, "", session);
        vendetta_protocol::worker_key(worker, &conversation).unwrap()
    }

    fn open(folder: &tempfile::TempDir) -> WaitingDeletions {
        WaitingDeletions::open(folder.path().join("waiting-deletions.json")).unwrap()
    }

    fn kept(deletions: &WaitingDeletions) -> Vec<Deletion> {
        deletions.lock().saved.value.clone()
    }

    #[test]
    fn a_deletion_asked_for_twice_is_one_and_waits_across_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let deletions = open(&folder);
        let one = key(B, "one");
        let first = deletions.ask(&one, false, 1000, || true).unwrap();
        assert_eq!((first.asked_ms, first.state), (1000, WaitingState::Waits));
        assert_eq!(deletions.ask(&one, true, 2000, || true).unwrap(), first);
        let before = (kept(&deletions), deletions.version());
        assert_eq!(before.0.len(), 1);
        let again = open(&folder);
        assert_eq!((kept(&again), again.version()), before);
        assert_eq!(again.of(&one), Some(first));
        // Asked for once its worker was, it is that one still.
        again.sent(&kept(&again)[0]).unwrap();
        let sent = again.ask(&one, false, 3000, || true).unwrap();
        assert_eq!((sent.asked_ms, sent.state), (1000, WaitingState::Sent));
        assert_eq!(kept(&again)[0].id, before.0[0].id);
    }

    #[test]
    fn a_deletion_is_taken_back_until_it_is_sent() {
        let folder = tempfile::tempdir().unwrap();
        let deletions = open(&folder);
        let one = key(B, "one");
        deletions.ask(&one, false, 1, || true).unwrap();
        let waits = kept(&deletions)[0].clone();
        assert!(deletions.take_back(&one).unwrap());
        assert!(kept(&deletions).is_empty());
        assert!(!deletions.sent(&waits).unwrap(), "sent all the same");
        assert!(deletions.take_back(&one).unwrap(), "none waits");

        deletions.ask(&one, false, 2, || true).unwrap();
        let waits = kept(&deletions)[0].clone();
        assert!(deletions.sent(&waits).unwrap());
        assert!(!deletions.take_back(&one).unwrap());
        // Nothing of it reached its worker: it waits again, and can be.
        (deletions.answered(&waits, Answer::None { may_run: false })).unwrap();
        assert_eq!(kept(&deletions), std::slice::from_ref(&waits));
        // Cut off, it may be deleting it, also once it is asked again.
        deletions.sent(&waits).unwrap();
        (deletions.answered(&waits, Answer::None { may_run: true })).unwrap();
        let cut = kept(&deletions)[0].clone();
        assert_eq!((cut.state, &cut.id), (WaitingState::Sent, &waits.id));
        (deletions.answered(&cut, Answer::None { may_run: false })).unwrap();
        assert!(!deletions.take_back(&one).unwrap());
        // It began, and nobody knows how it went: it is asked for anew.
        deletions.answered(&cut, Answer::Uncertain).unwrap();
        let anew = kept(&deletions)[0].clone();
        assert!(anew.id != cut.id && anew.asked_ms == cut.asked_ms);
        // Deleted there, it stays until its copy here went, and is asked no more.
        deletions.answered(&anew, Answer::Deleted).unwrap();
        assert!(deletions.open_of(B, &HashSet::new()).is_none());
        assert!(!deletions.take_back(&one).unwrap());
        let [deleted] = &deletions.deleted(Some(B))[..] else {
            panic!("{:?}", kept(&deletions));
        };
        deletions.done(deleted, false).unwrap();
        assert!(kept(&deletions).is_empty());

        // Its copy went before the answer was heard: nothing is left to wait for.
        deletions.ask(&one, false, 3, || true).unwrap();
        let asked = kept(&deletions)[0].clone();
        deletions.sent(&asked).unwrap();
        (deletions.change_one(&asked, |kept| kept.copy_gone = true)).unwrap();
        deletions.answered(&asked, Answer::Deleted).unwrap();
        assert!(kept(&deletions).is_empty());

        // Deleted there, it ran again: the owner's next Delete is another.
        deletions.ask(&one, false, 4, || true).unwrap();
        let asked = kept(&deletions)[0].clone();
        deletions.sent(&asked).unwrap();
        deletions.answered(&asked, Answer::Deleted).unwrap();
        let next = deletions.ask(&one, false, 5, || true).unwrap();
        assert_eq!((next.asked_ms, next.state), (5, WaitingState::Waits));
        assert!(kept(&deletions).len() == 1 && kept(&deletions)[0].id != asked.id);
    }

    #[test]
    fn a_refused_deletion_stays_until_the_owner_acts_or_its_chat_goes() {
        let folder = tempfile::tempdir().unwrap();
        let deletions = open(&folder);
        let one = key(B, "one");
        let refused = |deletions: &WaitingDeletions| {
            deletions.ask(&one, false, 1, || true).unwrap();
            let asked = kept(deletions)[0].clone();
            deletions.sent(&asked).unwrap();
            (deletions.answered(&asked, Answer::Refused("It is kept".into()))).unwrap();
        };
        refused(&deletions);
        let shown = deletions.of(&one).unwrap();
        assert_eq!(shown.state, WaitingState::Refused);
        assert_eq!(shown.reason.as_deref(), Some("It is kept"));
        // Told once, nothing of it is left to do.
        let none = HashSet::new();
        let told = deletions.open_of(B, &none).unwrap();
        (deletions.change_one(&told, |kept| kept.untold = false)).unwrap();
        assert!(open(&folder).open_of(B, &none).is_none());

        let anew = deletions.ask(&one, true, 5, || true).unwrap();
        assert_eq!((anew.asked_ms, anew.state), (5, WaitingState::Waits));
        assert!(anew.reason.is_none() && kept(&deletions)[0].id != told.id);
        // It waits for its worker's own word, whatever that deleted before.
        let gone = std::slice::from_ref(&one);
        deletions.deleted_since(gone).unwrap();
        assert_eq!(kept(&deletions).len(), 1);
        assert!(deletions.take_back(&one).unwrap());

        refused(&deletions);
        assert!(deletions.take_back(&one).unwrap());
        refused(&deletions);
        deletions.deleted_since(gone).unwrap();
        assert!(kept(&deletions).is_empty());
    }

    #[test]
    fn a_removed_worker_confirms_what_waited_for_it() {
        let folder = tempfile::tempdir().unwrap();
        let deletions = open(&folder);
        let (of_a, waits, sent, refused) = (key(A, "a"), key(B, "w"), key(B, "s"), key(B, "r"));
        for one in [&of_a, &waits, &sent, &refused] {
            deletions.ask(one, false, 1, || true).unwrap();
        }
        let list = kept(&deletions);
        deletions.sent(&list[2]).unwrap();
        (deletions.answered(&list[3], Answer::Refused("It is kept".into()))).unwrap();
        deletions.worker_removed(B).unwrap();
        // What it was asked before says nothing any more.
        (deletions.answered(&list[1], Answer::None { may_run: false })).unwrap();
        (deletions.answered(&list[2], Answer::Refused("It is kept".into()))).unwrap();
        (deletions.answered(&list[2], Answer::Deleted)).unwrap();
        deletions.done(&list[2], false).unwrap();
        let left = kept(&deletions);
        assert_eq!(left.len(), 3);
        assert!(!left[0].only_here && left[0].agent == of_a);
        assert!(left[1..].iter().all(|one| one.only_here));
        // Due though no link to it is left; A's waits for A.
        assert_eq!(deletions.next(|_| false), B);
    }

    #[test]
    fn none_waits_for_a_worker_that_is_gone_as_it_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        let deletions = open(&folder);
        assert!(deletions.ask(&key(B, "one"), false, 1, || false).is_err());
        assert!(kept(&deletions).is_empty());
    }

    #[test]
    fn a_worker_that_gave_no_answer_is_asked_again_later_and_at_once_when_it_links() {
        // SAFETY: each test runs in a process of its own, set before its threads.
        unsafe { std::env::set_var("VENDETTA_TEST_DELETION_AGAIN_MS", "3600000") };
        let folder = tempfile::tempdir().unwrap();
        let deletions = open(&folder);
        deletions.ask(&key(B, "one"), false, 1, || true).unwrap();
        assert_eq!(deletions.next(|_| true), B);
        deletions.asked(B, false);
        deletions.ask(&key(A, "one"), false, 1, || true).unwrap();
        assert_eq!(deletions.next(|_| true), A, "B is asked again at once");
        assert!(deletions.listens(B));
        deletions.linked(B);
        assert_eq!(deletions.next(|_| true), B);
        assert!(!deletions.listens(B), "nothing there sounds an alert yet");
    }

    #[test]
    fn the_oldest_refused_goes_for_another_and_one_that_waits_never_does() {
        let folder = tempfile::tempdir().unwrap();
        let deletions = open(&folder);
        let waiting = |n: usize| Deletion {
            agent: key(B, &n.to_string()),
            exited: false,
            asked_ms: 1,
            id: n.to_string(),
            state: WaitingState::Waits,
            reason: None,
            untold: false,
            only_here: false,
            deleted: false,
            copy_gone: false,
        };
        let all = deletions.change(|list| {
            list.extend((0..LIMIT).map(waiting));
            Ok(())
        });
        all.unwrap();
        // Nor one that only its copy here still keeps.
        (deletions.change_one(&waiting(5), |kept| {
            (kept.state, kept.deleted) = (WaitingState::Sent, true);
        }))
        .unwrap();
        assert!(deletions.ask(&key(A, "more"), false, 2, || true).is_err());
        let third = waiting(3);
        (deletions.change_one(&third, |kept| kept.state = WaitingState::Refused)).unwrap();
        deletions.ask(&key(A, "more"), false, 2, || true).unwrap();
        assert_eq!(kept(&deletions).len(), LIMIT);
        assert!(deletions.of(&third.agent).is_none());
    }
}
