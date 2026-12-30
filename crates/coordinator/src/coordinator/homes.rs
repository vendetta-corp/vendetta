//! Where the conversations live that were moved, in `chat-homes.json`: keys and terms only. One
//! that never moved has no record, and lives where its key says.
//!
//! Only this changes a term, and it is on the disk before anybody hears of it. A worker is told
//! those it has or had, first on every link: one that comes back from an old disk, or after days,
//! gives and starts nothing of a conversation that lives elsewhere by now
//! (`agents::homes`). Whether its owner may move one is asked where the call is made.
//!
//! The project of one that moves is noted with it, as the coordinator knows the chat by: never by the
//! folder the chat names, which anything may say. Where that can't be told, the owner says it.
//!
//! While one moves, the copy of the computer it leaves goes to the one it moves to, and to no
//! other. A move given up, or one whose chat is deleted, ends where it began: that computer still
//! has all of it, and nobody else wrote.

use super::serve::Coordinator;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};
use vendetta_base::settings::placement::NO_AGENTS;
use vendetta_message_log::{SessionCopy, Standing, Whole};
use vendetta_protocol::{
    conversation_identity,
    rpc::{
        Request,
        coordinator::{FleetCall, WORKER_UNCERTAIN},
        homes::{
            self, CHAT_MOVED, COPY_CANNOT, COPY_LACKS, COPY_UNCLEAR, ChatFile, ChatHome,
            ChatLaunch, ChatMarks, ChatStands, ChatState, ChatStood, ChatTaken, ChatTakes,
            CopyKnown, HomeAbout, HomeAsked, HomeMove, HomeReady, HomeSettle, HomeStands,
            HomeState, HomeTrouble, HomeWaiting, MoveStop, MoveWaiting, PROJECT_UNKNOWN,
        },
        projects::CHATS_ID,
    },
    worker_identity, worker_key,
};
use vendetta_protocol_rt::deadline;

const LIMIT: usize = 8192;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct DiskSaved {
    version: u64,
    value: Vec<ChatHome>,
    /// The workers whose last link could move a chat: any other would go on with one that moved, or
    /// lose what goes along with it.
    movers: BTreeSet<String>,
    /// What goes along with each that moves now, by its key.
    leaving: BTreeMap<String, Leaving>,
    /// Chats waiting on their current computer before moving; kept out of `value` so an older
    /// coordinator (which knows only `moving` and `settled`) still loads `chat-homes.json`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    waiting: Vec<ChatHome>,
}

#[derive(Clone, Default)]
struct Saved {
    version: u64,
    /// All active and settled entries, including `Waiting`.
    value: Vec<ChatHome>,
    movers: BTreeSet<String>,
    leaving: BTreeMap<String, Leaving>,
    /// For each `Waiting` entry in `value`, its previous `Settled` entry if it had moved before.
    /// Kept so `chat-homes.json`'s `value` and older workers see the chat's last settled home.
    prior: BTreeMap<String, ChatHome>,
}

impl Saved {
    fn from_disk(disk: DiskSaved) -> Self {
        let mut value = disk.value;
        let mut prior = BTreeMap::new();
        for w in disk.waiting {
            if let Some(pos) = value
                .iter()
                .position(|one| one.conversation == w.conversation)
            {
                let prev = std::mem::replace(&mut value[pos], w);
                if prev.state == HomeState::Settled {
                    prior.insert(prev.conversation.clone(), prev);
                }
            } else {
                value.push(w);
            }
        }
        Self {
            version: disk.version,
            value,
            movers: disk.movers,
            leaving: disk.leaving,
            prior,
        }
    }

    fn to_disk(&self) -> DiskSaved {
        let mut value = Vec::with_capacity(self.value.len());
        let mut waiting = Vec::new();
        for one in &self.value {
            if one.state == HomeState::Waiting {
                waiting.push(one.clone());
                if let Some(settled) = self.prior.get(&one.conversation) {
                    value.push(settled.clone());
                }
            } else {
                value.push(one.clone());
            }
        }
        DiskSaved {
            version: self.version,
            value,
            movers: self.movers.clone(),
            leaving: self.leaving.clone(),
            waiting,
        }
    }
}

/// What the coordinator knew of a chat as its move began: the computer it leaves may be off, and this
/// one start again, before the other asks.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Leaving {
    project: String,
    marks: Option<ChatMarks>,
    launch: Option<ChatLaunch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    knowing: Option<CopyKnown>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    for_manager: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    waiting: Option<MoveWaiting>,
}

pub struct Homes {
    path: PathBuf,
    saved: Mutex<Saved>,
    /// Why a move does not go on, by its key and term, as the worker it goes to said last.
    troubles: Mutex<HashMap<String, (i64, String)>>,
}

/// The most of a worker's reason kept.
const WHY: usize = 400;

impl Homes {
    pub fn open(path: PathBuf) -> Result<Self> {
        let disk: DiskSaved = vendetta_protocol_rt::load_json(&path, super::MAX_STATE)?;
        Ok(Self {
            path,
            saved: Mutex::new(Saved::from_disk(disk)),
            troubles: Mutex::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Saved> {
        self.saved.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn change<T>(&self, change: impl FnOnce(&mut Vec<ChatHome>) -> Result<T>) -> Result<T> {
        self.change_with(None, change)
    }

    /// [`Self::change`], with what goes along with a conversation that is to move by it.
    fn change_with<T>(
        &self,
        leaves: Option<(&str, Leaving)>,
        change: impl FnOnce(&mut Vec<ChatHome>) -> Result<T>,
    ) -> Result<T> {
        let mut saved = self.lock();
        let mut value = saved.value.clone();
        let answer = change(&mut value)?;
        if value != saved.value {
            let mut leaving = saved.leaving.clone();
            if let Some((conversation, leaves)) = leaves {
                leaving.insert(conversation.to_owned(), leaves);
            }
            leaving.retain(|key, _| {
                let mut active = value.iter().filter(|one| one.state != HomeState::Settled);
                active.any(|one| one.conversation == *key)
            });
            let mut prior = saved.prior.clone();
            for one in &value {
                if one.state == HomeState::Waiting
                    && !prior.contains_key(&one.conversation)
                    && let Some(prev) = saved.value.iter().find(|p| {
                        p.conversation == one.conversation && p.state == HomeState::Settled
                    })
                {
                    prior.insert(one.conversation.clone(), prev.clone());
                }
            }
            prior.retain(|key, _| {
                value
                    .iter()
                    .any(|one| one.conversation == *key && one.state == HomeState::Waiting)
            });
            let next = Saved {
                version: saved.version + 1,
                value,
                movers: saved.movers.clone(),
                leaving,
                prior,
            };
            self.save(&mut saved, next)?;
        }
        Ok(answer)
    }

    fn of(&self, conversation: &str) -> Option<ChatHome> {
        let saved = self.lock();
        let mut list = saved.value.iter();
        list.find(|one| one.conversation == conversation).cloned()
    }

    /// The move of the conversation to worker `id` by `term`, while it goes on.
    fn moving(&self, conversation: &str, id: &str, term: i64) -> Result<ChatHome> {
        self.of(conversation)
            .filter(|one| one.state == HomeState::Moving && one.home == id && one.term == term)
            .with_context(|| format!("{CHAT_MOVED}: The chat is not moving to this computer"))
    }

    fn trouble(&self, home: &ChatHome) -> Option<String> {
        let troubles = self.troubles.lock().unwrap_or_else(|p| p.into_inner());
        let (term, why) = troubles.get(&home.conversation)?;
        (home.state != HomeState::Settled && *term == home.term).then(|| why.clone())
    }

    fn waiting(&self, home: &ChatHome) -> Option<MoveWaiting> {
        if home.state != HomeState::Waiting {
            return None;
        }
        self.lock()
            .leaving
            .get(&home.conversation)
            .and_then(|leaves| leaves.waiting)
    }

    fn clear_trouble(&self, conversation: &str) {
        self.troubles
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(conversation);
    }

    /// The move of the conversation leaving worker `id` by `term`, while it waits.
    fn waiting_from(&self, conversation: &str, id: &str, term: i64) -> Result<(ChatHome, Leaving)> {
        let saved = self.lock();
        let one = saved
            .value
            .iter()
            .find(|one| {
                one.conversation == conversation
                    && one.state == HomeState::Waiting
                    && one.term == term
                    && one.past.last().is_some_and(|from| from == id)
            })
            .cloned()
            .with_context(|| {
                format!("{CHAT_MOVED}: The chat is not waiting to leave this computer")
            })?;
        let leaves = saved.leaving.get(conversation).cloned().unwrap_or_default();
        Ok((one, leaves))
    }

    fn set_waiting(&self, id: &str, asked: &HomeWaiting) -> Result<()> {
        let mut saved = self.lock();
        let matches = saved.value.iter().any(|one| {
            one.conversation == asked.conversation
                && one.state == HomeState::Waiting
                && one.term == asked.term
                && one.past.last().is_some_and(|from| from == id)
        });
        ensure!(
            matches,
            "{CHAT_MOVED}: The chat is not waiting to leave this computer"
        );
        let cur = saved
            .leaving
            .get(&asked.conversation)
            .and_then(|leaves| leaves.waiting);
        if cur == asked.waiting {
            return Ok(());
        }
        let mut next = saved.clone();
        next.leaving
            .entry(asked.conversation.clone())
            .or_default()
            .waiting = asked.waiting;
        self.save(&mut saved, next)
    }

    fn update_waiting(
        &self,
        conversation: &str,
        to: &str,
        term: i64,
        now: bool,
        knowing: Option<CopyKnown>,
        for_manager: bool,
    ) -> Result<ChatHome> {
        let mut saved = self.lock();
        let mut next = saved.clone();
        let one = next
            .value
            .iter_mut()
            .find(|one| {
                one.conversation == conversation
                    && one.state == HomeState::Waiting
                    && one.home == to
                    && one.term == term
            })
            .context("chat_moved: The chat was moved meanwhile")?;
        if now {
            one.now = true;
        }
        if !for_manager {
            one.for_manager = false;
        }
        let result = one.clone();
        let entry = next.leaving.entry(conversation.to_owned()).or_default();
        if let Some(knowing) = knowing {
            entry.knowing = Some(knowing);
        }
        if now {
            entry.waiting = None;
        }
        if !for_manager {
            entry.for_manager = false;
        }
        next.version += 1;
        self.save(&mut saved, next)?;
        Ok(result)
    }

    fn ready(&self, id: &str, conversation: &str, term: i64, leaves: Leaving) -> Result<ChatHome> {
        let moved = self.change_with(Some((conversation, leaves)), |list| {
            let one = list
                .iter_mut()
                .find(|one| {
                    one.conversation == conversation
                        && one.state == HomeState::Waiting
                        && one.term == term
                        && one.past.last().is_some_and(|from| from == id)
                })
                .context("chat_moved: The chat is not waiting to leave this computer")?;
            one.state = HomeState::Moving;
            one.now = false;
            one.for_manager = false;
            Ok(one.clone())
        })?;
        self.clear_trouble(conversation);
        Ok(moved)
    }

    fn noted(&self, home: &ChatHome, why: &str) {
        let mut troubles = self.troubles.lock().unwrap_or_else(|p| p.into_inner());
        let why = why.chars().take(WHY).collect();
        troubles.insert(home.conversation.clone(), (home.term, why));
    }

    fn save(&self, saved: &mut Saved, next: Saved) -> Result<()> {
        vendetta_protocol_rt::write_private(&self.path, &serde_json::to_vec(&next.to_disk())?)
            .context("Keep where a chat lives")?;
        *saved = next;
        Ok(())
    }

    /// Worker `id` linked; whether it `moves` chats is noted for when it is off.
    pub fn linked(&self, id: &str, moves: bool) -> Result<()> {
        let mut saved = self.lock();
        if saved.movers.contains(id) == moves {
            return Ok(());
        }
        let mut next = saved.clone();
        match moves {
            true => next.movers.insert(id.to_owned()),
            false => next.movers.remove(id),
        };
        self.save(&mut saved, next)
    }

    fn moves(&self, id: &str) -> bool {
        self.lock().movers.contains(id)
    }

    pub fn version(&self) -> u64 {
        self.lock().version
    }

    /// The version, and those worker `id` has or had.
    #[cfg(test)]
    pub fn of_worker(&self, id: &str) -> (u64, Vec<ChatHome>) {
        self.of_worker_for(id, true)
    }

    /// The version, and those worker `id` has or had. An older worker (`!supports_waiting`)
    /// receives waiting entries as settled where they are, so it never rejects the whole update.
    pub fn of_worker_for(&self, id: &str, supports_waiting: bool) -> (u64, Vec<ChatHome>) {
        let saved = self.lock();
        let own = |one: &ChatHome| one.home == id || one.past.iter().any(|past| past == id);
        let list = saved
            .value
            .iter()
            .filter_map(|one| {
                if !supports_waiting && one.state == HomeState::Waiting {
                    saved.prior.get(&one.conversation).cloned()
                } else {
                    Some(one.clone())
                }
            })
            .filter(own)
            .collect();
        (saved.version, list)
    }

    /// What `key` is of the computer that has its conversation now; none where it names that one.
    pub fn present(&self, key: &str) -> Option<String> {
        let (_, own) = worker_identity(key)?;
        let saved = self.lock();
        let mut list = saved.value.iter();
        list.find(|one| one.conversation == own)?.present(key)
    }

    /// Has a listing's `rows`, their keys as the coordinator's, show each conversation once: where
    /// it is now, by the keys it had before too.
    pub(super) fn arrange(&self, rows: &mut Vec<Value>) {
        let moved: HashMap<String, ChatHome> = {
            let saved = self.lock();
            let moved = saved.value.iter().filter(|one| !one.past.is_empty());
            moved
                .map(|one| (one.conversation.clone(), one.clone()))
                .collect()
        };
        rows.retain_mut(|row| {
            let key = row["conversation_key"].as_str().unwrap_or_default();
            let Some(home) = worker_identity(key).and_then(|(_, own)| moved.get(own)) else {
                return true;
            };
            if home.present(key).is_some() {
                return false;
            }
            if worker_identity(key).is_some_and(|(worker, _)| worker == home.place()) {
                homes::note_early(row, home.earlier());
            }
            true
        });
    }

    /// The worker whose copy of the conversation goes to worker `id`: the one it leaves, while it
    /// moves there.
    pub fn source(&self, conversation: &str, id: &str) -> Option<String> {
        let saved = self.lock();
        let mut list = saved.value.iter();
        let one = list.find(|one| one.conversation == conversation)?;
        let moves = one.state == HomeState::Moving && one.home == id;
        moves.then(|| one.past.last().cloned())?
    }

    /// The worker the conversation is leaving, while it waits or moves.
    fn leaves(&self, conversation: &str) -> Option<String> {
        let one = self.of(conversation)?;
        let moves = one.state != HomeState::Settled;
        moves.then(|| one.past.last().cloned())?
    }

    /// The worker the conversation lives at, which is `at` with no record; none while it moves.
    fn settled_at(&self, conversation: &str, at: &str) -> Option<String> {
        let saved = self.lock();
        let mut list = saved.value.iter();
        match list.find(|one| one.conversation == conversation) {
            None => Some(at.to_owned()),
            Some(one) => (one.state == HomeState::Settled).then(|| one.home.clone()),
        }
    }

    /// Worker `id` deletes the conversation: it moves from there no more.
    pub fn deleted(&self, conversation: &str, id: &str) -> Result<()> {
        self.change(|list| {
            let mut list = list.iter_mut();
            if let Some(one) = list.find(|one| one.conversation == conversation)
                && one.state != HomeState::Settled
                && one.past.last().is_some_and(|from| from == id)
            {
                give_up(one);
            }
            Ok(())
        })
    }

    /// Worker `id` has the conversation no more. Where it lived there, what is left of it goes
    /// everywhere: its keys at the others. The record stays until the last of those is gone, so that
    /// one that comes back late learns first that it is not its.
    pub(super) fn gone(&self, conversation: &str, id: &str) -> Result<Vec<String>> {
        self.deleted(conversation, id)?;
        self.change(|list| {
            let at = list.iter().position(|one| one.conversation == conversation);
            let Some(one) = at.map(|at| &mut list[at]) else {
                return Ok(Vec::new());
            };
            let mut left = Vec::new();
            if one.home != id {
                // Only then: its terms count on for one that may move there again.
                one.past.retain(|past| past != id || !one.deleted);
            } else if one.state == HomeState::Settled {
                one.deleted = true;
                left.extend(one.earlier());
            }
            over(list);
            Ok(left)
        })
    }

    /// Whether what worker `id` has of the conversation is only left there: it was deleted where it
    /// lived last.
    pub(super) fn left_over(&self, conversation: &str, id: &str) -> bool {
        self.of(conversation)
            .is_some_and(|one| one.deleted && one.home != id)
    }

    /// The worker that fires a schedule of the conversation: none while it moves; nothing of one
    /// that never moved.
    pub(super) fn fires(&self) -> HashMap<String, Option<String>> {
        let saved = self.lock();
        let fires = saved.value.iter().map(|one| {
            let home = (one.state == HomeState::Settled).then(|| one.home.clone());
            (one.conversation.clone(), home)
        });
        fires.collect()
    }

    /// Has the conversation that lives at `from` live at `to`, starting as `Moving` or `Waiting`
    /// (`now: true` stops immediately). Asked again before that is settled, it is the same move;
    /// back to where it came from gives that up.
    fn begin(
        &self,
        conversation: &str,
        from: &str,
        to: &str,
        term: i64,
        start: (HomeState, bool),
        leaves: Leaving,
    ) -> Result<ChatHome> {
        let (state, now) = start;
        let for_manager = leaves.for_manager;
        self.change_with(Some((conversation, leaves)), |list| {
            let at = match list.iter().position(|one| one.conversation == conversation) {
                Some(at) => at,
                None => {
                    ensure!(list.len() < LIMIT, "Too many chats were moved");
                    list.push(ChatHome {
                        conversation: conversation.to_owned(),
                        home: from.to_owned(),
                        term: 1,
                        state: HomeState::Settled,
                        past: Vec::new(),
                        deleted: false,
                        now: false,
                        for_manager: false,
                    });
                    list.len() - 1
                }
            };
            let one = &mut list[at];
            // Its answer may have been lost, also of one that is settled or was given up by now.
            let again = term == one.term && one.state != HomeState::Settled;
            if one.home == to && (again || term + 1 == one.term) {
                return Ok(one.clone());
            }
            ensure!(
                term == one.term && (from == one.home || one.past.iter().any(|past| past == from)),
                "chat_moved: The chat was moved meanwhile"
            );
            ensure!(one.home != to, "The chat is on that computer already");
            if one.state != HomeState::Settled {
                ensure!(
                    one.past.last().is_some_and(|from| from == to),
                    "chat_moved: The chat is moving to another computer"
                );
                give_up(one);
                return Ok(one.clone());
            }
            let left = std::mem::replace(&mut one.home, to.to_owned());
            one.past.retain(|past| *past != left && past != to);
            one.past.push(left);
            one.term += 1;
            one.state = state;
            one.deleted = false;
            one.now = state == HomeState::Waiting && now;
            one.for_manager = state == HomeState::Waiting && for_manager;
            Ok(one.clone())
        })
    }

    /// Worker `id` has all of it: from here on it writes.
    fn settle(&self, id: &str, asked: &HomeSettle) -> Result<ChatHome> {
        self.change(|list| {
            let mut list = list.iter_mut();
            let one = list
                .find(|one| one.conversation == asked.conversation)
                .filter(|one| one.home == id && one.term == asked.term)
                .context("chat_moved: The chat is not moving to this computer")?;
            one.state = HomeState::Settled;
            Ok(one.clone())
        })
    }

    /// Worker `id` was removed: nothing comes back from it. What moves from there goes on, from its
    /// copy, and what moves there does not.
    pub fn worker_removed(&self, id: &str) -> Result<()> {
        self.change(|list| {
            for one in list.iter_mut() {
                let active = one.state != HomeState::Settled;
                let leaves = one.past.last().is_some_and(|from| from == id);
                if (active && one.home == id) || (one.state == HomeState::Waiting && leaves) {
                    give_up(one);
                } else if one.state == HomeState::Moving && leaves {
                    continue;
                }
                one.past.retain(|past| past != id);
            }
            list.retain(|one| one.home != id || !one.past.is_empty());
            over(list);
            Ok(())
        })
    }
}

/// Forgets those that were deleted, once nothing of them is left anywhere.
fn over(list: &mut Vec<ChatHome>) {
    list.retain(|one| !one.deleted || !one.past.is_empty());
}

/// Ends the move of `one` where it began. The worker it was to go to hears of it as of a former
/// home, and drops what it has.
fn give_up(one: &mut ChatHome) {
    if let Some(from) = one.past.pop() {
        let to = std::mem::replace(&mut one.home, from);
        one.past.push(to);
        one.term += 1;
    }
    one.state = HomeState::Settled;
    one.now = false;
    one.for_manager = false;
}

/// How long `ready_move` waits after stopping an agent for its last writes to reach the
/// coordinator's copy before checking `whole_enough`.
const COPY_WAIT: Duration = Duration::from_secs(5);

/// `home_move`: only between the owner's own workers, that both know what it means.
/// Any move of a chat whose agent runs begins as `Waiting`, told to its computer first; that
/// computer stops the agent when it may (at once if idle or `now`), brings the log up to date,
/// and says `home_ready`.
fn begin(coordinator: &Coordinator, params: Value) -> Result<Value> {
    let asked: HomeMove = serde_json::from_value(params)?;
    let (from, conversation) =
        worker_identity(&asked.chat).context("It names no computer's chat")?;
    ensure!(
        conversation_identity(conversation).is_some(),
        "It names no conversation"
    );
    // One that is given up needs nothing of the computer it did not come to.
    if coordinator.homes.leaves(conversation).as_ref() != Some(&asked.to) {
        for id in [from, &asked.to] {
            can(coordinator, id)?;
        }
        if coordinator.registry.without_agents().as_ref() == Some(&asked.to) {
            let name = coordinator.registry.name(&asked.to).unwrap_or_default();
            bail!(
                "{}: No chat moves to {name}: {NO_AGENTS}",
                vendetta_protocol::rpc::projects::refusals::HARNESS_DENIED
            );
        }
    }
    let stop = asked.stop.unwrap_or_default();
    let mut leaves = Leaving::default();
    let mut state = HomeState::Moving;
    let mut now_flag = false;
    let existing = coordinator.homes.of(conversation);
    // Updating an existing `waiting` move (upgrading to `--now` and/or supplying `--knowing`).
    if let Some(one) = &existing
        && one.state == HomeState::Waiting
        && one.home == asked.to
        && let Some(home) = one.past.last().cloned()
    {
        ensure!(
            asked.term == one.term || asked.term + 1 == one.term,
            "chat_moved: The chat was moved meanwhile"
        );
        let want_now = stop == MoveStop::Now;
        let want_knowing = asked.knowing.is_some();
        if want_now || want_knowing {
            // An owner sending `--now` or `--knowing` on a move a manager began is judged as the
            // owner.
            let stood = stood(coordinator, &home, conversation)?;
            may(
                coordinator,
                &home,
                conversation,
                stood.as_ref(),
                asked.for_manager,
            )?;
            let updated = coordinator.homes.update_waiting(
                conversation,
                &asked.to,
                one.term,
                want_now,
                asked.knowing,
                asked.for_manager,
            )?;
            coordinator.homes.clear_trouble(conversation);
            follow(coordinator)?;
            return Ok(serde_json::to_value(updated)?);
        }
        return Ok(serde_json::to_value(one)?);
    } else if let Some(home) = coordinator.homes.settled_at(conversation, from)
        && home != asked.to
    {
        let stood_now = stood(coordinator, &home, conversation)?;
        may(
            coordinator,
            &home,
            conversation,
            stood_now.as_ref(),
            asked.for_manager,
        )?;
        let project = project_of(coordinator, &home, conversation, asked.project.as_deref())?;
        (coordinator.projects).can_start_at(&project, &asked.to)?;
        // Before anything is stopped, or waits to be.
        let raw = match &stood_now {
            Some(_) => None,
            None => coordinator.message_logs.whole_of(&home, conversation)?,
        };
        let goes_on = match (&stood_now, &raw) {
            (Some(stood), _) => stood.state.clone(),
            (None, Some(copy)) => state_of(copy)?,
            (None, None) => None,
        };
        takes(coordinator, &asked.to, conversation, goes_on)?;
        if let Some(stood_ref) = stood_now.as_ref()
            && stood_ref.runs
        {
            state = HomeState::Waiting;
            now_flag = stop == MoveStop::Now;
            let (marks, _, launch) = leaving_from(coordinator, &home, conversation, None);
            leaves = Leaving {
                project,
                marks: Some(ChatMarks {
                    kept: stood_ref.kept,
                    ..marks.unwrap_or_default()
                }),
                launch: stood_ref.launch.clone().or(launch),
                knowing: asked.knowing,
                for_manager: asked.for_manager,
                waiting: if now_flag { None } else { stood_ref.waiting },
            };
        } else {
            let (marks, now, launch) = leaving_from(coordinator, &home, conversation, stood_now);
            let copy = coordinator.message_logs.whole_of(&home, conversation)?;
            copy.as_ref().map_or(Ok(()), can_go_on)?;
            let copy = copy.map(|copy| as_of(copy, now));
            whole_enough(copy, asked.knowing)?;
            leaves = Leaving {
                project,
                marks,
                launch,
                knowing: asked.knowing,
                for_manager: asked.for_manager,
                waiting: None,
            };
        }
    } else if asked.for_manager
        && coordinator.homes.source(conversation, &asked.to).is_none()
        && let Some(home) = coordinator.homes.leaves(conversation)
    {
        if let Some(one) = &existing {
            ensure!(
                asked.term == one.term,
                "chat_moved: The chat was moved meanwhile"
            );
        }
        // It ends a move that may be the owner's.
        let stood = stood(coordinator, &home, conversation)?;
        may(coordinator, &home, conversation, stood.as_ref(), true)?;
    }
    let home = (coordinator.homes).begin(
        conversation,
        from,
        &asked.to,
        asked.term,
        (state, now_flag),
        leaves,
    )?;
    coordinator.homes.clear_trouble(conversation);
    // Nothing fires while it waits or moves; given up, it does where it was.
    follow(coordinator)?;
    Ok(serde_json::to_value(home)?)
}

fn leaving_from(
    coordinator: &Coordinator,
    home: &str,
    conversation: &str,
    stood: Option<ChatStood>,
) -> (Option<ChatMarks>, Option<Vec<ChatFile>>, Option<ChatLaunch>) {
    let mut marks = marks(coordinator, home, conversation);
    match stood {
        Some(stood) => {
            marks = Some(ChatMarks {
                kept: stood.kept,
                ..marks.unwrap_or_default()
            });
            (marks, Some(stood.files), stood.launch)
        }
        None => {
            // Nobody can say whether it is kept: so that nothing deletes it by itself, it is.
            marks = marks.or_else(|| {
                Some(ChatMarks {
                    kept: true,
                    ..ChatMarks::default()
                })
            });
            (marks, None, None)
        }
    }
}

/// Whether every file reported on the source computer has reached the coordinator's copy at its
/// current size and modification time.
fn files_caught_up(copy: &Whole, now: Option<&[ChatFile]>) -> bool {
    let Some(now) = now else {
        return true;
    };
    now.iter().all(|file| {
        copy.files.iter().any(|one| {
            one.name == file.name && one.size == file.size && one.modified == Some(file.modified)
        })
    })
}

/// Waits briefly after an agent stopped for its last writes to reach the coordinator's copy.
/// Always waits for the files the stopped agent just wrote (`now`), even with `knowing`.
fn wait_for_copy(
    coordinator: &Coordinator,
    home: &str,
    conversation: &str,
    now: Option<&[ChatFile]>,
    knowing: Option<CopyKnown>,
) -> Result<Option<Whole>> {
    let limit = Instant::now() + vendetta_protocol::deadline("CHAT_MOVES_COPY_WAIT", COPY_WAIT);
    loop {
        let raw = coordinator.message_logs.whole_of(home, conversation)?;
        let caught_up = raw
            .as_ref()
            .is_some_and(|copy| !copy.files.is_empty() && files_caught_up(copy, now));
        let goes_on = raw.as_ref().map_or(Ok(()), can_go_on);
        let copy = raw.map(|copy| as_of(copy, now.map(ToOwned::to_owned)));
        let waiting = if !caught_up || goes_on.is_err() {
            true
        } else {
            match copy.as_ref() {
                None => true,
                Some(copy) if copy.files.is_empty() => true,
                Some(copy) => match copy.standing() {
                    Standing::Whole => false,
                    Standing::Unclear => knowing != Some(CopyKnown::CopyUnclear),
                    Standing::Lacks { .. } => knowing != Some(CopyKnown::CopyLacks),
                },
            }
        };
        if !waiting || Instant::now() >= limit || coordinator.router.linked(home).is_none() {
            return goes_on.map(|()| copy);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// What the chat goes on from, as its copy has it.
fn state_of(copy: &Whole) -> Result<Option<ChatState>> {
    Ok(copy.state.clone().map(serde_json::from_value).transpose()?)
}

/// Refuses a copy without the file that the chat goes on from: that alone can't be missing, whatever
/// the owner knows. One a little older is a copy that lacks its last messages.
fn can_go_on(copy: &Whole) -> Result<()> {
    let Some(state) = state_of(copy)? else {
        return Ok(());
    };
    let mut files = copy.files.iter();
    ensure!(
        files.any(|file| file.name == state.name && file.modified.is_some()),
        "{COPY_CANNOT}: The copy of this chat lacks what it goes on from"
    );
    Ok(())
}

/// How long a computer may take to say how a chat of its stands, or whether it takes one, for which
/// it may have to end an agent first. A move asks both, and whoever asked for it waits 30 s.
const STANDS: Duration = Duration::from_secs(14);

/// How the chat stands at its computer now, by that one's own word: an agent that runs would go on
/// writing there until it heard of the move, and what it says meanwhile is not in the copy. Nothing of
/// one that is not linked, which goes by its copy.
fn stood(coordinator: &Coordinator, home: &str, conversation: &str) -> Result<Option<ChatStood>> {
    if coordinator.router.linked(home).is_none() {
        return Ok(None);
    }
    let asked = ChatStands {
        agent: conversation.to_owned(),
    };
    ask(coordinator, home, &asked, "how the chat stands").map(Some)
}

/// Has the computer the chat is to go to refuse one that its harness can't go on with. One that goes
/// on from its transcript is refused there, if at all.
fn takes(
    coordinator: &Coordinator,
    to: &str,
    conversation: &str,
    state: Option<ChatState>,
) -> Result<()> {
    let Some(state) = state else {
        return Ok(());
    };
    let name = || coordinator.registry.name(to).unwrap_or_default();
    ensure!(
        !state.too_large,
        "unsupported: What the chat goes on from is too large to be copied, so it stays where it is"
    );
    ensure!(
        coordinator.router.linked(to).is_some(),
        "worker_unreachable: {} is not connected, and only it can say whether it can go on with \
         this chat",
        name()
    );
    let asked = ChatTakes {
        agent: conversation.to_owned(),
        state,
    };
    let taken: ChatTaken = ask(coordinator, to, &asked, "whether it can take the chat")?;
    ensure!(taken.takes, "unsupported: {} can't take the chat", name());
    Ok(())
}

/// Asks worker `id` something that begins no move there and may be asked again: `what` it does not
/// say when it is slow. The most it does is to end an outdated agent of the chat.
fn ask<R: Request>(coordinator: &Coordinator, id: &str, asked: &R, what: &str) -> Result<R::Reply> {
    let call = FleetCall {
        method: R::METHOD.to_owned(),
        params: asked.params()?,
        ..Default::default()
    };
    let name = coordinator.registry.name(id).unwrap_or_default();
    // Within what the asker waits for its own answer.
    let answer = deadline::by(Instant::now() + STANDS, || {
        coordinator.router.call("coordinator", true, id, call)
    })
    .map_err(
        |error| match error.to_string().starts_with(WORKER_UNCERTAIN) {
            // Whatever it did there, asking again is right.
            true => anyhow::anyhow!("worker_unreachable: {name} does not say {what}"),
            false => error,
        },
    )?;
    Ok(serde_json::from_value(answer)?)
}

/// `copy`, in which each file that is not as its computer has it `now` is one still to come: a last
/// word may have been written since that looked.
fn as_of(mut copy: Whole, now: Option<Vec<ChatFile>>) -> Whole {
    // With none at all there is nothing to go on with, whatever the owner heard.
    if copy.files.is_empty() {
        return copy;
    }
    for file in now.into_iter().flatten() {
        match copy.files.iter_mut().find(|one| one.name == file.name) {
            Some(one) if one.size == file.size && one.modified == Some(file.modified) => {}
            Some(one) => one.modified = None,
            None => copy.files.push(SessionCopy {
                name: file.name,
                size: 0,
                modified: None,
            }),
        }
    }
    copy
}

/// What the owner set for the chat, as its computer listed it last.
fn marks(coordinator: &Coordinator, home: &str, conversation: &str) -> Option<ChatMarks> {
    let of = |field: &str| listed(coordinator, home, conversation, field);
    // One of the running agents does not say whether it was named.
    let chat = worker_key(home, conversation)?;
    let past = coordinator.joined.past(coordinator, home, &chat);
    let named = past.filter(|entry| entry["named"] == true);
    of("conversation_key")?;
    Some(ChatMarks {
        name: named.and_then(|entry| entry["title"].as_str().map(str::to_owned)),
        kept: of("kept") == Some(Value::Bool(true)),
        ephemeral: of("ephemeral") == Some(Value::Bool(true)),
    })
}

/// Refuses a chat that stays where it is, whoever asks, or, `for_manager`, that only its owner moves.
/// A list says none of this for sure: a chat may be missing from it.
fn may(
    coordinator: &Coordinator,
    home: &str,
    conversation: &str,
    stood: Option<&ChatStood>,
    for_manager: bool,
) -> Result<()> {
    let name = coordinator.registry.name(home).unwrap_or_default();
    let (master, declared) = match stood {
        Some(stood) => (stood.master, stood.declared),
        None => {
            ensure!(
                !for_manager,
                "worker_unreachable: Only {name} can tell whether the owner keeps this chat, and it \
                 can't be reached: the owner can move it"
            );
            let known = |field: &str| listed(coordinator, home, conversation, field);
            let runs_master = super::joined::master(coordinator).as_deref() == Some(home);
            ensure!(
                !runs_master || known("conversation_key").is_some(),
                "worker_unreachable: Only {name} can tell whether this chat is the Master's, and it \
                 can't be reached"
            );
            (
                known("master") == Some(Value::Bool(true)),
                known("declared").is_some_and(|declared| !declared.is_null()),
            )
        }
    };
    ensure!(!master, "The Master is never moved");
    ensure!(
        !declared,
        "declared: its project's vendetta.toml says where it runs"
    );
    ensure!(
        !for_manager || !stood.is_some_and(|stood| stood.kept),
        "owner_only: The owner keeps this chat, so only they move it"
    );
    Ok(())
}

/// The `field` of the chat as its computer listed it last, running or past.
fn listed(coordinator: &Coordinator, home: &str, conversation: &str, field: &str) -> Option<Value> {
    let agents = coordinator.router.last_agents(home);
    let agents = agents.map(|last| last.agents).unwrap_or_default();
    let mut agents = agents.into_iter();
    agents
        .find(|agent| agent["conversation_key"] == conversation)
        .or_else(|| {
            let chat = worker_key(home, conversation)?;
            coordinator.joined.past(coordinator, home, &chat)
        })
        .and_then(|entry| entry.get(field).cloned())
}

/// The project the coordinator knows the chat by: as its computer listed it last, else the one
/// project of the name in the copy of its log, else the one the owner `says`.
fn project_of(
    coordinator: &Coordinator,
    home: &str,
    conversation: &str,
    says: Option<&str>,
) -> Result<String> {
    if let Some(Value::String(id)) = listed(coordinator, home, conversation, "project_id")
        && !id.is_empty()
    {
        return Ok(id);
    }
    let copied = coordinator.message_logs.chat(home, conversation)?;
    let named = copied.and_then(|chat| coordinator.projects.id_of(&chat.project?));
    if let Some(named) = named {
        return Ok(named);
    }
    match says {
        Some(id) if coordinator.projects.has(id) => Ok(id.to_owned()),
        Some(id) => bail!("{PROJECT_UNKNOWN}: There is no project {id}"),
        None => bail!("{PROJECT_UNKNOWN}: Which project this chat is of can't be told: name it"),
    }
}

/// `home_about`: what worker `id`, which it moves to, needs to know of the conversation.
fn about(coordinator: &Coordinator, id: &str, asked: &HomeSettle) -> Result<HomeAbout> {
    let home = (coordinator.homes).moving(&asked.conversation, id, asked.term)?;
    can(coordinator, id)?;
    let from = home.past.last().map(String::as_str).unwrap_or_default();
    let leaving = coordinator.homes.lock().leaving.clone();
    // An older coordinator, which began the move, kept less.
    let leaves = leaving.get(&asked.conversation).cloned().context(
        "What goes along with this chat was not noted: move it back, and then here again",
    )?;
    let project = Some(leaves.project);
    let chat = coordinator.message_logs.chat(from, &asked.conversation)?;
    Ok(HomeAbout {
        project: project.filter(|id| !id.is_empty() && id != CHATS_ID),
        title: chat.and_then(|chat| chat.title),
        from: coordinator.registry.name(from).unwrap_or_default(),
        marks: leaves.marks,
        launch: leaves.launch,
    })
}

/// `home_stands`: where a conversation lives by now, for the owner to see.
fn stands(coordinator: &Coordinator, asked: &HomeAsked) -> Result<HomeStands> {
    let (from, conversation) =
        worker_identity(&asked.chat).context("It names no computer's chat")?;
    let home = coordinator.homes.of(conversation);
    let at = home.as_ref().map_or(from, |home| &home.home);
    Ok(HomeStands {
        name: coordinator.registry.name(at).unwrap_or_default(),
        waiting: home
            .as_ref()
            .and_then(|home| coordinator.homes.waiting(home)),
        trouble: home
            .as_ref()
            .and_then(|home| coordinator.homes.trouble(home)),
        home,
    })
}

/// `home_ready`, asked by the worker `id` the chat is leaving once its agent has exited.
fn ready_move(coordinator: &Coordinator, id: &str, params: Value) -> Result<Value> {
    let asked: HomeReady = serde_json::from_value(params)?;
    let (one, mut leaves) =
        (coordinator.homes).waiting_from(&asked.conversation, id, asked.term)?;
    can(coordinator, &one.home)?;
    ensure!(
        !asked.stood.runs,
        "chat_runs: Its agent still runs on this computer"
    );
    let finish = || -> Result<ChatHome> {
        may(
            coordinator,
            id,
            &asked.conversation,
            Some(&asked.stood),
            leaves.for_manager,
        )?;
        let (marks, now, launch) =
            leaving_from(coordinator, id, &asked.conversation, Some(asked.stood));
        let copy = wait_for_copy(
            coordinator,
            id,
            &asked.conversation,
            now.as_deref(),
            leaves.knowing,
        )?;
        whole_enough(copy, leaves.knowing)?;
        leaves.marks = marks;
        leaves.launch = launch;
        leaves.waiting = None;
        let moved = (coordinator.homes).ready(id, &asked.conversation, asked.term, leaves)?;
        follow(coordinator)?;
        Ok(moved)
    };
    match finish() {
        Ok(moved) => Ok(serde_json::to_value(moved)?),
        Err(error) => {
            // The agent has already exited: clear `waiting` so apps don't keep saying
            // "when this turn ends". Keep those about the copy (`copy_…`) quiet on the
            // coordinator so the worker can retry slow uploads or a late look and report
            // `home_trouble` only if it persists.
            let _ = coordinator.homes.set_waiting(
                id,
                &HomeWaiting {
                    conversation: asked.conversation.clone(),
                    term: asked.term,
                    waiting: None,
                },
            );
            let why = format!("{error:#}");
            if ![COPY_LACKS, COPY_UNCLEAR, COPY_CANNOT]
                .iter()
                .any(|copy| why.contains(&format!("{copy}:")))
            {
                coordinator.homes.noted(&one, &why);
            }
            Err(error)
        }
    }
}

/// A `home_…` call of worker `id`, an owner's own (`policy.rs`).
pub(super) fn call(
    coordinator: &Coordinator,
    id: &str,
    method: &str,
    params: Value,
) -> Result<Value> {
    match method {
        "home_move" => begin(coordinator, params),
        "home_ready" => ready_move(coordinator, id, params),
        "home_waiting" => {
            let told: HomeWaiting = serde_json::from_value(params)?;
            coordinator.homes.set_waiting(id, &told)?;
            Ok(Value::Null)
        }
        "home_settle" => settle(coordinator, id, params),
        "home_about" => {
            let about = about(coordinator, id, &serde_json::from_value(params)?)?;
            Ok(serde_json::to_value(about)?)
        }
        "home_trouble" => {
            let told: HomeTrouble = serde_json::from_value(params)?;
            let home = match (coordinator.homes).moving(&told.conversation, id, told.term) {
                Ok(home) => home,
                Err(_) => {
                    (coordinator.homes)
                        .waiting_from(&told.conversation, id, told.term)?
                        .0
                }
            };
            coordinator.homes.noted(&home, &told.why);
            Ok(Value::Null)
        }
        "home_stands" => {
            let stands = stands(coordinator, &serde_json::from_value(params)?)?;
            Ok(serde_json::to_value(stands)?)
        }
        _ => bail!("Unknown method {method} on the coordinator's link"),
    }
}

/// Refuses a copy that is not known to be whole, unless the owner heard just that of it.
fn whole_enough(copy: Option<Whole>, knowing: Option<CopyKnown>) -> Result<()> {
    let Some(copy) = copy.filter(|copy| !copy.files.is_empty()) else {
        bail!("The coordinator has no copy of this chat yet");
    };
    let count = |count: u64, what: &str| match count {
        0 => None,
        1 => Some(format!("1 {what}")),
        more => Some(format!("{more} {what}s")),
    };
    match copy.standing() {
        Standing::Whole => Ok(()),
        Standing::Lacks { .. } if knowing == Some(CopyKnown::CopyLacks) => Ok(()),
        Standing::Unclear if knowing == Some(CopyKnown::CopyUnclear) => Ok(()),
        Standing::Lacks {
            files,
            messages,
            all,
        } => {
            let lacks = [count(files, "file"), count(messages, "message")];
            let lacks = lacks
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" and ");
            let more = match all {
                true => "",
                false => ". Whether that is all can't be told",
            };
            bail!("{COPY_LACKS}: The copy of this chat lacks {lacks}{more}")
        }
        Standing::Unclear => {
            bail!("{COPY_UNCLEAR}: Whether the copy of this chat is whole can't be told")
        }
    }
}

fn can(coordinator: &Coordinator, id: &str) -> Result<()> {
    let registry = &coordinator.registry;
    let Some(name) = registry.name(id).filter(|_| registry.is_owner_worker(id)) else {
        bail!("It is not one of the owner's computers");
    };
    ensure!(
        coordinator.homes.moves(id),
        "worker_unreachable: Update Vendetta on {name} first: the one it has moves no chats"
    );
    Ok(())
}

/// Has teams, mutes, the order and pins name each chat where it is now. Done as often as anything of
/// that changes, it comes to the same.
pub(super) fn follow_shared(coordinator: &Coordinator) -> Result<()> {
    (coordinator.shared).follow(&|key| coordinator.homes.present(key))
}

/// [`follow_shared`], and has its schedules fire where a chat is.
pub(super) fn follow(coordinator: &Coordinator) -> Result<()> {
    follow_shared(coordinator)?;
    (coordinator.schedules).retarget(&coordinator.schedule_fleet())?;
    Ok(())
}

/// `home_settle`, asked by the worker `id` itself.
fn settle(coordinator: &Coordinator, id: &str, params: Value) -> Result<Value> {
    let home = (coordinator.homes).settle(id, &serde_json::from_value(params)?)?;
    follow(coordinator)?;
    Ok(serde_json::to_value(home)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHAT: &str = "vendetta:conversation:v1/3:one/3:two";

    fn open(dir: &tempfile::TempDir) -> Homes {
        Homes::open(dir.path().join("chat-homes.json")).unwrap()
    }

    fn settle(homes: &Homes, id: &str, term: i64) -> Result<ChatHome> {
        let conversation = CHAT.to_owned();
        homes.settle(id, &HomeSettle { conversation, term })
    }

    #[test]
    fn a_move_has_one_term_however_often_it_is_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let homes = open(&dir);
        let moved = homes
            .begin(
                CHAT,
                "a",
                "b",
                1,
                (HomeState::Moving, false),
                Leaving::default(),
            )
            .unwrap();
        assert_eq!((moved.term, moved.state), (2, HomeState::Moving));
        assert!(moved.is_not_at("a") && moved.is_not_at("b") && !moved.is_not_at("c"));
        let version = homes.version();
        // Its answer was lost, or the owner tries again: by the old term, or the new.
        for term in [1, 2] {
            assert_eq!(
                homes
                    .begin(
                        CHAT,
                        "a",
                        "b",
                        term,
                        (HomeState::Moving, false),
                        Leaving::default()
                    )
                    .unwrap(),
                moved
            );
        }
        assert_eq!(homes.version(), version);
        // Another move by the old term knows nothing of this one.
        assert!(
            homes
                .begin(
                    CHAT,
                    "a",
                    "c",
                    1,
                    (HomeState::Moving, false),
                    Leaving::default()
                )
                .is_err()
        );

        assert!(settle(&homes, "a", 2).is_err());
        assert!(settle(&homes, "b", 1).is_err());
        let settled = settle(&homes, "b", 2).unwrap();
        assert!(settled.is_not_at("a") && !settled.is_not_at("b"));
        assert_eq!(settle(&homes, "b", 2).unwrap(), settled);
        assert!(
            homes
                .begin(
                    CHAT,
                    "a",
                    "b",
                    2,
                    (HomeState::Moving, false),
                    Leaving::default()
                )
                .is_err()
        );

        // As it was, for a coordinator that restarts.
        let again = open(&dir);
        assert_eq!(again.of_worker("a"), homes.of_worker("a"));
        assert_eq!(again.of_worker("b").1, [settled]);
        assert_eq!(again.of_worker("c").1, []);
    }

    #[test]
    fn a_move_back_is_a_move_too() {
        let dir = tempfile::tempdir().unwrap();
        let homes = open(&dir);
        homes
            .begin(
                CHAT,
                "a",
                "b",
                1,
                (HomeState::Moving, false),
                Leaving::default(),
            )
            .unwrap();
        let back = homes
            .begin(
                CHAT,
                "a",
                "a",
                2,
                (HomeState::Moving, false),
                Leaving::default(),
            )
            .unwrap();
        // It never left: nothing is to be fetched, and nobody to say that it is there.
        assert_eq!((back.term, back.state), (3, HomeState::Settled));
        assert!(!back.is_not_at("a") && back.is_not_at("b"));
        // B has all of it only now: too late.
        assert!(settle(&homes, "b", 2).is_err());

        // Once it lived at B, it goes back as it went.
        homes
            .begin(
                CHAT,
                "a",
                "b",
                3,
                (HomeState::Moving, false),
                Leaving::default(),
            )
            .unwrap();
        settle(&homes, "b", 4).unwrap();
        let back = homes
            .begin(
                CHAT,
                "a",
                "a",
                4,
                (HomeState::Moving, false),
                Leaving::default(),
            )
            .unwrap();
        assert_eq!((back.term, back.state), (5, HomeState::Moving));
        assert_eq!(back.past, ["b"]);
        assert!(!settle(&homes, "a", 5).unwrap().is_not_at("a"));
    }

    #[test]
    fn only_the_computer_it_moves_to_gets_the_copy() {
        let dir = tempfile::tempdir().unwrap();
        let homes = open(&dir);
        let gets = || ["a", "b", "c"].map(|id| homes.source(CHAT, id));
        let from = |id: &str| Some(id.to_owned());
        assert_eq!(gets(), [None, None, None]);
        homes
            .begin(
                CHAT,
                "a",
                "b",
                1,
                (HomeState::Moving, false),
                Leaving::default(),
            )
            .unwrap();
        assert_eq!(gets(), [None, from("a"), None]);
        assert_eq!(homes.source("another", "b"), None);
        // Not on to a third, which would get B's, that is not whole.
        assert!(
            homes
                .begin(
                    CHAT,
                    "a",
                    "c",
                    2,
                    (HomeState::Moving, false),
                    Leaving::default()
                )
                .is_err()
        );
        settle(&homes, "b", 2).unwrap();
        assert_eq!(gets(), [None, None, None]);
        homes
            .begin(
                CHAT,
                "b",
                "c",
                2,
                (HomeState::Moving, false),
                Leaving::default(),
            )
            .unwrap();
        assert_eq!(gets(), [None, None, from("b")]);
    }

    #[test]
    fn a_chat_deleted_where_it_moves_from_moves_no_more() {
        let dir = tempfile::tempdir().unwrap();
        let homes = open(&dir);
        homes
            .begin(
                CHAT,
                "a",
                "b",
                1,
                (HomeState::Moving, false),
                Leaving::default(),
            )
            .unwrap();
        for (conversation, id) in [("another", "a"), (CHAT, "b"), (CHAT, "c")] {
            homes.deleted(conversation, id).unwrap();
            assert_eq!(homes.source(CHAT, "b").as_deref(), Some("a"));
        }
        homes.deleted(CHAT, "a").unwrap();
        assert_eq!(homes.source(CHAT, "b"), None);
        let (_, told) = homes.of_worker("b");
        assert_eq!((told[0].home.as_str(), told[0].term), ("a", 3));
        // Of one that lives elsewhere by now its former home says nothing.
        homes
            .begin(
                CHAT,
                "a",
                "b",
                3,
                (HomeState::Moving, false),
                Leaving::default(),
            )
            .unwrap();
        let settled = settle(&homes, "b", 4).unwrap();
        homes.deleted(CHAT, "a").unwrap();
        assert_eq!(homes.of_worker("b").1, [settled]);
    }

    #[test]
    fn what_the_copy_lacks_is_told_as_such() {
        let copy = |left_out, missing| {
            Some(Whole {
                files: vec![vendetta_message_log::SessionCopy {
                    name: "one".into(),
                    size: 1,
                    modified: Some(1),
                }],
                left_out,
                missing,
                ..Default::default()
            })
        };
        let (lacks, unclear) = (Some(CopyKnown::CopyLacks), Some(CopyKnown::CopyUnclear));
        let whole = || copy(Some(0), Some(Vec::new()));
        whole_enough(whole(), None).unwrap();
        for (copy, says, knows, other) in [
            (
                copy(Some(2), Some(vec![4])),
                "copy_lacks: The copy of this chat lacks 2 files and 1 message",
                lacks,
                unclear,
            ),
            (
                copy(None, Some(vec![4])),
                "copy_lacks: The copy of this chat lacks 1 message. Whether that is all can't be told",
                lacks,
                unclear,
            ),
            (
                copy(None, Some(Vec::new())),
                "copy_unclear: Whether the copy of this chat is whole can't be told",
                unclear,
                lacks,
            ),
            (
                copy(Some(0), None),
                "copy_unclear: Whether the copy of this chat is whole can't be told",
                unclear,
                lacks,
            ),
        ] {
            for knowing in [None, other] {
                let error = whole_enough(copy.clone(), knowing).unwrap_err();
                assert_eq!(error.to_string(), says);
            }
            whole_enough(copy, knows).unwrap();
        }
        // Without any file there is nothing to go on with, whatever the owner heard.
        for none in [None, Some(Whole::default())] {
            assert!(whole_enough(none, unclear).is_err());
        }
    }

    #[test]
    fn a_copy_without_what_the_chat_goes_on_from_is_no_copy() {
        let file = |name: &str, modified| SessionCopy {
            name: name.into(),
            size: 1,
            modified,
        };
        let copy = |files: Vec<SessionCopy>| Whole {
            files,
            state: Some(serde_json::json!({"name": "it.db", "format": 1, "version": "1.2.3"})),
            ..Default::default()
        };
        let transcript = || file("it.jsonl", Some(1));
        for files in [
            vec![transcript()],
            // Cut off halfway.
            vec![transcript(), file("it.db", None)],
        ] {
            let refused = can_go_on(&copy(files)).unwrap_err().to_string();
            assert!(refused.starts_with("copy_cannot: "), "{refused}");
        }
        can_go_on(&copy(vec![file("it.db", Some(1))])).unwrap();
        can_go_on(&Whole::default()).unwrap();
    }

    /// Its computer sleeps while it sends what a turn changed: the copy is as it was before that turn.
    #[test]
    fn a_chat_goes_on_from_its_copy_while_a_newer_one_is_still_to_come() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use serde_json::json;
        use vendetta_message_log::{Chat, Log, Room, hash, pack};
        let dir = tempfile::tempdir().unwrap();
        let room = Room {
            accept: 0,
            delete: 0,
        };
        let mut log = Log::open(&dir.path().join("log"), room).unwrap();
        log.put_chat(&Chat {
            id: "a".into(),
            home: "home".into(),
            term: 1,
            harness: "one".into(),
            conversation: Some("two".into()),
            project: None,
            title: None,
            created_ms: 0,
            read_n: 0,
            muted: false,
            moved_from: None,
        })
        .unwrap();
        let logs = super::super::message_logs::MessageLogs::open(dir.path().join("logs")).unwrap();
        let call = |method: &str, params| logs.call("home", method, params).unwrap();
        let changes = log.changes(None, 9, usize::MAX).unwrap();
        call("log_copy", json!({ "changes": changes }));
        let put = |from: u64, bytes: &[u8], modified: Option<i64>| {
            let put = json!({"chat": "a", "name": "it.db", "from": from, "modified": modified,
                "hash": hash(bytes), "data": STANDARD.encode(pack(bytes).unwrap())});
            assert_eq!(call("log_session_put", put)["taken"], true);
        };
        let copy = || logs.whole_of("home", CHAT).unwrap().unwrap();
        let state = json!({"name": "it.db", "format": 1, "version": "1.2.3"});
        let looked = json!({"chat": "a", "files": 1, "left_out": 0, "state": state, "said": 0});
        put(0, b"old", None);
        call("log_session_looked", looked);
        assert!(can_go_on(&copy()).is_err());
        put(3, b" one", Some(1));
        can_go_on(&copy()).unwrap();
        let whole = copy();
        put(0, b"new", None);
        assert_eq!(copy(), whole);
        can_go_on(&copy()).unwrap();
        // Its own computer is told where to go on.
        let sent = call("log_session_at", json!({"chat": "a"}));
        assert_eq!(sent["files"][0]["size"], 3);
        let pieces = call("log_session_pieces", json!({"chat": "a", "name": "it.db"}));
        assert_eq!(pieces["pieces"][0]["hash"], hash(b"new"));
        put(3, b"er", Some(2));
        assert_eq!(
            (copy().files[0].size, copy().files[0].modified),
            (5, Some(2))
        );
        can_go_on(&copy()).unwrap();
    }

    /// The copy was whole at its computer's last look, and that has more by now.
    #[test]
    fn a_word_written_since_the_last_look_is_missing() {
        let file = |name: &str, size, modified| ChatFile {
            name: name.into(),
            size,
            modified,
        };
        let copied = |file: &ChatFile| SessionCopy {
            name: file.name.clone(),
            size: file.size,
            modified: Some(file.modified),
        };
        let (talk, large) = (file("one.jsonl", 10, 5), file("one/large.txt", 3, 4));
        let copy = Whole {
            files: vec![copied(&talk), copied(&large)],
            missing: Some(Vec::new()),
            left_out: Some(0),
            ..Whole::default()
        };
        let lacks = |now: Option<Vec<ChatFile>>| {
            let known = whole_enough(Some(as_of(copy.clone(), now)), None);
            known.err().map(|error| error.to_string())
        };
        // One its harness removed stays in the copy; a computer that is off can't be asked.
        for now in [None, Some(vec![talk.clone(), large]), Some(vec![talk])] {
            assert_eq!(lacks(now), None);
        }
        for more in [
            file("one.jsonl", 12, 5),
            file("one.jsonl", 10, 6),
            file("one/new.txt", 1, 1),
        ] {
            let says = "copy_lacks: The copy of this chat lacks 1 file";
            assert_eq!(lacks(Some(vec![more])).as_deref(), Some(says));
        }
        // Nor does it count as a copy when only that computer has any.
        let none = as_of(Whole::default(), Some(vec![file("one.jsonl", 1, 1)]));
        assert!(whole_enough(Some(none), Some(CopyKnown::CopyLacks)).is_err());
    }

    #[test]
    fn a_removed_worker_is_no_former_home() {
        let dir = tempfile::tempdir().unwrap();
        let homes = open(&dir);
        homes
            .begin(
                CHAT,
                "a",
                "b",
                1,
                (HomeState::Moving, false),
                Leaving::default(),
            )
            .unwrap();
        homes.worker_removed("c").unwrap();
        // Its copy is still what B gets.
        homes.worker_removed("a").unwrap();
        assert_eq!(homes.source(CHAT, "b").as_deref(), Some("a"));
        settle(&homes, "b", 2).unwrap();
        homes.worker_removed("a").unwrap();
        assert_eq!(homes.of_worker("a").1, []);
        assert_eq!(homes.of_worker("b").1.len(), 1);
        // One it moves to: it stays where it is.
        homes
            .begin(
                CHAT,
                "b",
                "c",
                2,
                (HomeState::Moving, false),
                Leaving::default(),
            )
            .unwrap();
        homes.worker_removed("c").unwrap();
        assert!(!homes.of_worker("b").1[0].is_not_at("b"));
        homes.worker_removed("b").unwrap();
        assert_eq!(homes.of_worker("b").1, []);
    }

    #[test]
    fn a_worker_is_known_by_its_last_link() {
        let dir = tempfile::tempdir().unwrap();
        let homes = open(&dir);
        assert!(!homes.moves("a"));
        homes.linked("a", true).unwrap();
        assert!(open(&dir).moves("a"));
        homes.linked("a", false).unwrap();
        assert!(!open(&dir).moves("a"));
    }

    #[test]
    fn older_coordinator_loads_chat_homes_with_waiting_moves() {
        #[derive(Debug, PartialEq, Eq, Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum OldState {
            Moving,
            Settled,
        }
        #[derive(Debug, Deserialize)]
        struct OldHome {
            conversation: String,
            home: String,
            term: i64,
            state: OldState,
        }
        #[derive(Debug, Default, Deserialize)]
        #[serde(default)]
        struct OldSaved {
            version: u64,
            value: Vec<OldHome>,
        }

        const SECOND: &str = "vendetta:conversation:v1/3:one/5:three";
        let dir = tempfile::tempdir().unwrap();
        let homes = open(&dir);
        // First chat: never moved before, now waiting a -> b.
        homes
            .begin(
                CHAT,
                "a",
                "b",
                1,
                (HomeState::Waiting, false),
                Leaving::default(),
            )
            .unwrap();
        // Second chat: previously moved a -> b (settled), now waiting b -> c.
        homes
            .begin(
                SECOND,
                "a",
                "b",
                1,
                (HomeState::Moving, false),
                Leaving::default(),
            )
            .unwrap();
        homes
            .settle(
                "b",
                &HomeSettle {
                    conversation: SECOND.into(),
                    term: 2,
                },
            )
            .unwrap();
        homes
            .begin(
                SECOND,
                "b",
                "c",
                2,
                (HomeState::Waiting, true),
                Leaving::default(),
            )
            .unwrap();

        // An older coordinator without `HomeState::Waiting` loads `chat-homes.json` cleanly:
        // CHAT is absent (stays on `a`), SECOND is `Settled` on `b`.
        let raw = std::fs::read(dir.path().join("chat-homes.json")).unwrap();
        let old: OldSaved = serde_json::from_slice(&raw).unwrap();
        assert!(old.version > 0);
        assert_eq!(old.value.len(), 1);
        assert_eq!(old.value[0].conversation, SECOND);
        assert_eq!(old.value[0].home, "b");
        assert_eq!(old.value[0].term, 2);
        assert_eq!(old.value[0].state, OldState::Settled);

        // Reopening with the current coordinator restores both waiting moves (including `now`).
        let reopened = open(&dir);
        let c1 = reopened.of(CHAT).unwrap();
        assert_eq!(
            (c1.state, c1.home.as_str(), c1.now),
            (HomeState::Waiting, "b", false)
        );
        let c2 = reopened.of(SECOND).unwrap();
        assert_eq!(
            (c2.state, c2.home.as_str(), c2.now),
            (HomeState::Waiting, "c", true)
        );
    }

    #[test]
    fn older_worker_receives_waiting_moves_as_settled() {
        const SECOND: &str = "vendetta:conversation:v1/3:one/5:three";
        let dir = tempfile::tempdir().unwrap();
        let homes = open(&dir);
        // Never-moved waiting chat a -> b.
        homes
            .begin(
                CHAT,
                "a",
                "b",
                1,
                (HomeState::Waiting, false),
                Leaving::default(),
            )
            .unwrap();
        // Previously-settled chat on b, now waiting b -> c.
        homes
            .begin(
                SECOND,
                "a",
                "b",
                1,
                (HomeState::Moving, false),
                Leaving::default(),
            )
            .unwrap();
        homes
            .settle(
                "b",
                &HomeSettle {
                    conversation: SECOND.into(),
                    term: 2,
                },
            )
            .unwrap();
        homes
            .begin(
                SECOND,
                "b",
                "c",
                2,
                (HomeState::Waiting, false),
                Leaving::default(),
            )
            .unwrap();

        // A worker supporting waiting sees the waiting moves.
        let (_, modern_a) = homes.of_worker_for("a", true);
        assert!(
            modern_a
                .iter()
                .any(|h| h.conversation == CHAT && h.state == HomeState::Waiting)
        );
        let (_, modern_b) = homes.of_worker_for("b", true);
        assert!(
            modern_b
                .iter()
                .any(|h| h.conversation == SECOND && h.state == HomeState::Waiting)
        );

        // An older worker never sees `Waiting`: never-moved is omitted, previously-settled stays Settled at b.
        let (_, old_a) = homes.of_worker_for("a", false);
        assert!(old_a.iter().all(|h| h.state != HomeState::Waiting));
        assert!(old_a.iter().all(|h| h.conversation != CHAT));
        assert_eq!(old_a.len(), 1);
        assert_eq!(
            (
                old_a[0].conversation.as_str(),
                old_a[0].home.as_str(),
                old_a[0].state
            ),
            (SECOND, "b", HomeState::Settled)
        );

        let (_, old_b) = homes.of_worker_for("b", false);
        assert!(old_b.iter().all(|h| h.state != HomeState::Waiting));
        assert_eq!(old_b.len(), 1);
        assert_eq!(
            (
                old_b[0].conversation.as_str(),
                old_b[0].home.as_str(),
                old_b[0].state
            ),
            (SECOND, "b", HomeState::Settled)
        );

        let (_, old_c) = homes.of_worker_for("c", false);
        assert!(old_c.is_empty());
    }
}
