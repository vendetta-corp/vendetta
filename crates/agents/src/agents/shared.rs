//! Teams and mutes while this worker has joined a coordinator
//! (docs/coordinator.md, "Teams and mutes"): the coordinator holds the one
//! copy, every key wrapped as its worker's (`worker:ID:inner`), and sends it
//! whole to every linked worker whenever it changes. A worker keeps it in its
//! own `teams.json` and `mutes.json`, its own keys unwrapped, so it reads as
//! before, the coordinator down too. A change is made to the copy last heard,
//! held in memory with its version (never the file, which a failed write or a
//! slower writer leaves behind), and sent with that version: the coordinator takes it only
//! when no other came first (else the worker hears the newer copy and makes
//! the change again), and refuses nothing it did not see. With the
//! coordinator down, changes are refused `coordinator_unreachable`. A worker
//! that joined no coordinator keeps its own files, as always.

use crate::agents::{
    kept::Store,
    mutes::Mutes,
    order::Order,
    pins::Pins,
    teams::{Team, Teams},
};
use anyhow::{Result, bail};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use vendetta_protocol::{rpc::coordinator::COORDINATOR_UNREACHABLE, worker_identity, worker_key};

/// The stores the coordinator holds, by the name the link carries.
pub const TEAMS: &str = "teams";
pub const MUTES: &str = "mutes";
pub const ORDER: &str = "order";
pub const PINS: &str = "pins";
/// The deletions that wait for a worker that is off, which only the coordinator changes
/// (`waiting_deletions.rs`).
pub const DELETIONS: &str = "deletions";
/// Where the chats live that were moved from or to this worker (`homes.rs`).
pub const HOMES: &str = "homes";

/// How often a change made from a stale copy is made again.
const TRIES: usize = 5;
const CALL: Duration = Duration::from_secs(20);

/// A value whose keys move between a worker's own and the coordinator's.
pub trait Shared: Clone + Default + PartialEq + Serialize + DeserializeOwned {
    /// The same value with each key `key` names mapped.
    fn mapped(&self, key: &dyn Fn(&str) -> String) -> Self;
    /// `other` folded in: what a worker held before its first link.
    fn merge(&mut self, other: Self);
    /// What `after` no longer holds of this, one line each, for the log.
    fn dropped(&self, after: &Self) -> Vec<String>;
    /// Why worker `by` may not make this `after`: never, unless a store says.
    /// `made` are the contained workers, whose agents are the owner's to change.
    fn refused(&self, _after: &Self, _by: &str, _made: &[String]) -> Option<String> {
        None
    }
    /// Why contained worker `by` may not make this `after`: it may change what
    /// is of its own agents alone (docs/dev/hosts.md). `joining` are the teams
    /// the owner's workers are having it start an agent for now.
    fn beyond(&self, after: &Self, by: &str, joining: &[String]) -> Option<String>;
    /// The most of one contained worker's agents it holds: a small part of
    /// what the store takes from them all.
    const CONTAINED: usize = 256;
    /// How many entries it holds of worker `by`'s agents, and their bytes.
    fn held(&self, by: &str) -> (usize, usize);
    /// Drops every entry of worker `by`'s agents.
    fn forget(&mut self, by: &str);
    /// Why contained worker `by` may not grow its part of this to `after`'s.
    fn crowded(&self, after: &Self, by: &str) -> Option<String> {
        let ((count, bytes), (more, larger)) = (self.held(by), after.held(by));
        ((more > Self::CONTAINED && more > count) || (larger > CONTAINED_BYTES && larger > bytes))
            .then(|| format!("a made host has at most {} agents in it", Self::CONTAINED))
    }
}

/// The most bytes of one contained worker's agents a store holds.
const CONTAINED_BYTES: usize = 128 * 1024;

fn held_keys<'a>(keys: impl IntoIterator<Item = &'a String>, by: &str) -> (usize, usize) {
    keys.into_iter()
        .filter(|key| of(by, key))
        .fold((0, 0), |(count, bytes), key| (count + 1, bytes + key.len()))
}

/// Whether `key`, in the coordinator's form, is of worker `by`'s agent.
fn of(by: &str, key: &str) -> bool {
    worker_identity(key).is_some_and(|(owner, _)| owner == by)
}

/// `keys` but worker `by`'s own.
fn others<'a>(keys: impl IntoIterator<Item = &'a String>, by: &str) -> Vec<&'a String> {
    keys.into_iter().filter(|key| !of(by, key)).collect()
}

/// What a contained worker is refused for in a store of keys.
fn beyond_keys<'a>(
    before: impl IntoIterator<Item = &'a String>,
    after: impl IntoIterator<Item = &'a String>,
    by: &str,
) -> Option<String> {
    (others(before, by) != others(after, by))
        .then(|| "it changes more than its own agents'".to_owned())
}

/// `keys` mapped, each once: two may be of one agent, by where it was and where it is.
fn once(keys: &[String], key: &dyn Fn(&str) -> String) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mapped = keys.iter().map(|value| key(value));
    mapped.filter(|key| seen.insert(key.clone())).collect()
}

impl Shared for Order {
    fn mapped(&self, key: &dyn Fn(&str) -> String) -> Self {
        once(self, key)
    }

    fn merge(&mut self, other: Self) {
        for key in other {
            if !self.contains(&key) {
                self.push(key);
            }
        }
    }

    fn dropped(&self, after: &Self) -> Vec<String> {
        self.iter()
            .filter(|key| !after.contains(key))
            .map(|key| format!("unorders {key}"))
            .collect()
    }

    fn beyond(&self, after: &Self, by: &str, _joining: &[String]) -> Option<String> {
        beyond_keys(self, after, by)
    }

    fn held(&self, by: &str) -> (usize, usize) {
        held_keys(self, by)
    }

    fn forget(&mut self, by: &str) {
        self.retain(|key| !of(by, key));
    }
}

impl Shared for Pins {
    /// Agents are a worker's keys; project names are the same on every worker.
    fn mapped(&self, key: &dyn Fn(&str) -> String) -> Self {
        Self {
            agents: once(&self.agents, key),
            projects: self.projects.clone(),
        }
    }

    fn merge(&mut self, other: Self) {
        for key in other.agents {
            if self.agents.len() < crate::agents::pins::AGENTS && !self.agents.contains(&key) {
                self.agents.push(key);
            }
        }
        for name in other.projects {
            if self.projects.len() < crate::agents::pins::PROJECTS && !self.projects.contains(&name)
            {
                self.projects.push(name);
            }
        }
    }

    fn dropped(&self, after: &Self) -> Vec<String> {
        let agents = self
            .agents
            .iter()
            .filter(|key| !after.agents.contains(key))
            .map(|key| format!("unpins {key}"));
        let projects = self
            .projects
            .iter()
            .filter(|name| !after.projects.contains(name))
            .map(|name| format!("unpins project {name}"));
        agents.chain(projects).collect()
    }

    fn beyond(&self, after: &Self, by: &str, _joining: &[String]) -> Option<String> {
        if self.projects != after.projects {
            return Some("it changes the pinned projects".into());
        }
        beyond_keys(&self.agents, &after.agents, by)
    }

    const CONTAINED: usize = 16;

    fn held(&self, by: &str) -> (usize, usize) {
        held_keys(&self.agents, by)
    }

    fn forget(&mut self, by: &str) {
        self.agents.retain(|key| !of(by, key));
    }
}

impl Shared for Mutes {
    fn mapped(&self, key: &dyn Fn(&str) -> String) -> Self {
        self.iter().map(|value| key(value)).collect()
    }

    fn merge(&mut self, other: Self) {
        self.extend(other);
    }

    fn dropped(&self, after: &Self) -> Vec<String> {
        self.difference(after)
            .map(|key| format!("unmutes {key}"))
            .collect()
    }

    fn beyond(&self, after: &Self, by: &str, _joining: &[String]) -> Option<String> {
        beyond_keys(self, after, by)
    }

    fn held(&self, by: &str) -> (usize, usize) {
        held_keys(self, by)
    }

    fn forget(&mut self, by: &str) {
        self.retain(|key| !of(by, key));
    }
}

impl Shared for Teams {
    fn mapped(&self, key: &dyn Fn(&str) -> String) -> Self {
        let mut mapped = self.clone();
        mapped.managers = BTreeMap::new();
        for (manager, team) in &self.managers {
            let mut team = team.clone();
            team.members = once(&team.members, key);
            team.joined = team
                .joined
                .iter()
                .map(|(member, order)| (key(member), *order))
                .collect();
            let manager = key(manager);
            // A manager that moved may be named by its earlier key too: both are its team.
            match mapped.managers.remove(&manager) {
                None => _ = mapped.managers.insert(manager, team),
                Some(other) => {
                    let next = mapped.next;
                    mapped.managers.insert(manager.clone(), other);
                    mapped.next = 0;
                    mapped.merge(Self {
                        managers: BTreeMap::from([(manager, team)]),
                        ..Self::default()
                    });
                    mapped.next = next;
                }
            }
        }
        mapped
    }

    fn merge(&mut self, other: Self) {
        let offset = self.next;
        for (manager, theirs) in other.managers {
            let team: &mut Team = self.managers.entry(manager).or_default();
            for member in theirs.members {
                if !team.members.contains(&member) {
                    let order = theirs.joined.get(&member).copied().unwrap_or(0) + offset;
                    team.joined.insert(member.clone(), order);
                    team.members.push(member);
                }
            }
            team.briefed |= theirs.briefed;
            team.unnamed |= theirs.unnamed;
            team.team_updates = team.team_updates.or(theirs.team_updates);
            for (provider, choice) in theirs.choices {
                team.choices.entry(provider).or_insert(choice);
            }
        }
        self.next = offset + other.next;
        self.team_updates |= other.team_updates;
    }

    fn dropped(&self, after: &Self) -> Vec<String> {
        let mut dropped = Vec::new();
        for (manager, team) in &self.managers {
            match after.managers.get(manager) {
                None => dropped.push(format!(
                    "drops manager {manager} and its team of {}",
                    team.members.len()
                )),
                Some(kept) => dropped.extend(
                    team.members
                        .iter()
                        .filter(|member| !kept.members.contains(member))
                        .map(|member| format!("drops {member} from {manager}'s team")),
                ),
            }
        }
        dropped
    }

    /// A team managed on another worker changes there (`team_update`): this
    /// worker may only take its own members out of it, never the team or
    /// another worker's members. A copy that does is stale, and would lose them.
    /// One managed on a made host is the owner's workers' to change too.
    fn refused(&self, after: &Self, by: &str, made: &[String]) -> Option<String> {
        let others = |key: &str| worker_identity(key).is_some_and(|(owner, _)| owner != by);
        let elsewhere = |manager: &str| others(manager) && !made.iter().any(|id| of(id, manager));
        for (manager, team) in (self.managers.iter()).filter(|(manager, _)| elsewhere(manager)) {
            let Some(kept) = after.managers.get(manager) else {
                return Some(format!(
                    "it drops {manager}'s team, managed on another worker"
                ));
            };
            if let Some(member) = team
                .members
                .iter()
                .find(|member| others(member) && !kept.members.contains(member))
            {
                return Some(format!(
                    "it drops {member}, on another worker, from {manager}'s team, managed on another worker"
                ));
            }
        }
        None
    }

    /// A team all its own changes freely. One with another worker's agent
    /// in it changes only as its own agents there are renamed or end.
    fn beyond(&self, after: &Self, by: &str, joining: &[String]) -> Option<String> {
        if self.team_updates != after.team_updates {
            return Some("it changes the fleet's team updates".into());
        }
        // The orders others' joins are counted from: no further than it needs.
        let orders = self.next..=self.next.saturating_add(crate::agents::teams::LIMIT as u64);
        let mut joined = after
            .managers
            .values()
            .flat_map(|team| team.joined.values());
        if !orders.contains(&after.next) || joined.any(|order| *order > after.next) {
            return Some("it changes the order of every team's members".into());
        }
        let own =
            |manager: &str, team: &Team| of(by, manager) && others(&team.members, by).is_empty();
        // Its managers that ended, whose teams went or moved to a new key.
        let mut gone: Vec<(&String, &Team)> = Vec::new();
        for (manager, team) in &self.managers {
            if !after.managers.contains_key(manager) {
                if !of(by, manager) {
                    return Some(format!("it drops {manager}'s team"));
                }
                gone.push((manager, team));
            }
        }
        for (manager, team) in &after.managers {
            let joins = usize::from(joining.contains(manager));
            // The manager's first agent makes its team.
            let first = Team::default();
            let before = self.managers.get(manager).or((joins > 0).then_some(&first));
            if before == Some(team)
                || (own(manager, team) && before.is_none_or(|before| own(manager, before)))
            {
                continue;
            }
            let kept = match before {
                Some(before) => before.kept_by(team, by, of(by, manager), joins),
                None => {
                    let moved = gone.iter().position(|(process, before)| {
                        is_process(process)
                            && !is_process(manager)
                            && before.kept_by(team, by, true, 0)
                    });
                    if of(by, manager)
                        && let Some(at) = moved
                    {
                        gone.remove(at);
                        true
                    } else {
                        false
                    }
                }
            };
            if !kept {
                return Some(format!(
                    "it changes {manager}'s team, which has another worker's agent"
                ));
            }
        }
        None
    }

    /// Its managers' teams whole, and its agents in the others'.
    fn held(&self, by: &str) -> (usize, usize) {
        let mut held = (0, 0);
        for (manager, team) in &self.managers {
            let (count, bytes) = if of(by, manager) {
                let team = serde_json::to_vec(team).map_or(usize::MAX, |team| team.len());
                (1 + self.members(manager).len(), team)
            } else {
                let (count, bytes) = held_keys(&team.members, by);
                (count, bytes + held_keys(team.joined.keys(), by).1)
            };
            held = (held.0 + count, bytes.saturating_add(held.1));
        }
        held
    }

    fn forget(&mut self, by: &str) {
        self.managers.retain(|manager, _| !of(by, manager));
        for team in self.managers.values_mut() {
            team.members.retain(|member| !of(by, member));
            team.joined.retain(|member, _| !of(by, member));
        }
    }
}

impl Teams {
    /// How many of `manager`'s members, in the coordinator's form, are worker
    /// `by`'s agents.
    pub fn members_on(&self, manager: &str, by: &str) -> usize {
        let members = self.members(manager).iter();
        members.filter(|member| of(by, member)).count()
    }
}

/// Whether `key`, in the coordinator's form, is a process's, in a sandbox or
/// not: the only one that changes, once its provider names its conversation.
fn is_process(key: &str) -> bool {
    worker_identity(key).is_some_and(|(_, inner)| {
        let inner = vendetta_protocol::sandbox_identity(inner).map_or(inner, |(_, inner)| inner);
        vendetta_protocol::process_identity(inner).is_some()
    })
}

impl Team {
    /// Whether `after` is this team with worker `by`'s own members gone, or
    /// named, a process by its conversation, `joins` of them new at most;
    /// `leads` when `by` runs its manager, which alone takes its brief. No other
    /// key changes: a member that took a new one at will would dodge its release.
    fn kept_by(&self, after: &Self, by: &str, leads: bool, joins: usize) -> bool {
        let others_joined = |team: &Self| -> Vec<(String, u64)> {
            team.joined
                .iter()
                .filter(|(member, _)| !of(by, member))
                .map(|(member, order)| (member.clone(), *order))
                .collect()
        };
        // Its own members of `one` that `other` has not: processes, or the rest.
        let without = |one: &Self, other: &Self, processes: bool| {
            one.members
                .iter()
                .filter(|member| {
                    of(by, member)
                        && !other.members.contains(member)
                        && is_process(member) == processes
                })
                .count()
        };
        let (started, named) = (without(after, self, true), without(after, self, false));
        others(&self.members, by) == others(&after.members, by)
            && others_joined(self) == others_joined(after)
            && started <= joins
            && started + named <= without(self, after, true) + joins
            && self.choices == after.choices
            && self.team_updates == after.team_updates
            && (leads || (self.briefed == after.briefed && self.unnamed == after.unnamed))
    }
}

/// A worker's own key as the coordinator holds it.
pub fn up(id: &str, key: &str) -> String {
    if worker_identity(key).is_some() {
        return key.to_owned();
    }
    worker_key(id, key).unwrap_or_else(|| key.to_owned())
}

/// A key the coordinator holds as worker `id` keeps it: its own unwrapped.
pub fn down(id: &str, key: &str) -> String {
    match worker_identity(key) {
        Some((owner, inner)) if owner == id => inner.to_owned(),
        _ => key.to_owned(),
    }
}

vendetta_instance::instance_local! {
    /// Each store's copy this worker last heard, in the coordinator's form, and
    /// its version: what every change is made from.
    static HEARD: Mutex<BTreeMap<&'static str, (u64, Value)>> = Mutex::new(BTreeMap::new());
}

fn heard(store: &'static str) -> Option<(u64, Value)> {
    HEARD.lock().unwrap().get(store).cloned()
}

/// Whether this worker's `store` is the coordinator's as it stands, not as an
/// earlier link left it; always without a coordinator.
pub fn is_current(store: &'static str) -> bool {
    vendetta_base::enrollment::worker_id().is_none() || heard(store).is_some()
}

/// Changes `store` (`name` on the link): this worker's own file, or the
/// coordinator's copy while it has joined one. `change` may run again, on a
/// newer copy, when another worker's change came first. A made host's worker
/// told to wait (docs/dev/hosts.md) does, and makes it then.
pub fn update<T: Shared, R>(
    store: &Store<T>,
    name: &'static str,
    change: impl FnMut(&mut T) -> Result<R>,
) -> Result<R> {
    update_within(store, name, CALL, change)
}

/// [`update`] that waits `patience` at most: none for a change its caller
/// makes again later.
pub fn update_within<T: Shared, R>(
    store: &Store<T>,
    name: &'static str,
    patience: Duration,
    mut change: impl FnMut(&mut T) -> Result<R>,
) -> Result<R> {
    let Some(id) = vendetta_base::enrollment::worker_id() else {
        return store.update(change);
    };
    let until = Instant::now() + patience;
    let mut tries = 0;
    while tries < TRIES {
        let Some((base, copy)) = heard(name) else {
            bail!(
                "{COORDINATOR_UNREACHABLE}: this worker has not heard its coordinator's {name} yet"
            );
        };
        let before = serde_json::from_value::<T>(copy)?.mapped(&|key| down(&id, key));
        let mut value = before.clone();
        let result = change(&mut value)?;
        if value == before {
            return Ok(result);
        }
        let shared = value.mapped(&|key| up(&id, key));
        let answer = vendetta_base::link::ask_coordinator(
            "shared_set",
            json!({"store": name, "base": base, "value": shared}),
            CALL,
        )
        .map_err(|error| {
            anyhow::anyhow!("{COORDINATOR_UNREACHABLE}: the {name} change was not taken: {error:#}")
        })?;
        if let Some(refused) = answer["refused"].as_str() {
            bail!("shared_refused: the coordinator refused the {name} change: {refused}");
        }
        let version = answer["version"].as_u64().unwrap_or(base + 1);
        if answer["conflict"] == true {
            // Another change came first: make this one again on its copy.
            let newer: T = serde_json::from_value(answer["value"].clone())?;
            received_as(store, name, &id, version, &newer);
            match answer["wait_ms"].as_u64() {
                Some(_) if Instant::now() >= until => break,
                Some(wait) => std::thread::sleep(Duration::from_millis(wait.min(1000))),
                None => tries += 1,
            }
            continue;
        }
        received_as(store, name, &id, version, &shared);
        return Ok(result);
    }
    bail!("shared_conflict: the {name} kept changing; try again")
}

/// The coordinator's copy of `name`, version `version`, as the link brought it.
pub fn received(name: &str, version: u64, value: &Value) {
    let Some(id) = vendetta_base::enrollment::worker_id() else {
        return;
    };
    let parsed = match name {
        TEAMS => serde_json::from_value::<Teams>(value.clone())
            .map(|teams| received_as(crate::agents::teams::store(), TEAMS, &id, version, &teams)),
        MUTES => serde_json::from_value::<Mutes>(value.clone())
            .map(|mutes| received_as(crate::agents::mutes::store(), MUTES, &id, version, &mutes)),
        ORDER => serde_json::from_value::<Order>(value.clone())
            .map(|order| received_as(crate::agents::order::store(), ORDER, &id, version, &order)),
        PINS => serde_json::from_value::<Pins>(value.clone())
            .map(|pins| received_as(crate::agents::pins::store(), PINS, &id, version, &pins)),
        DELETIONS => serde_json::from_value(value.clone())
            .map(|told| crate::agents::waiting_deletions::received(&id, told)),
        HOMES => serde_json::from_value(value.clone()).map(crate::agents::homes::received),
        _ => return,
    };
    if let Err(error) = parsed {
        eprintln!("Coordinator link: the coordinator's {name} could not be read: {error:#}");
    }
}

/// Takes the coordinator's copy `shared` as the one heard, unless a newer was,
/// and saves it as this worker keeps it. The file only shows it: a write that
/// fails is told, and the next copy writes it again.
fn received_as<T: Shared>(
    store: &Store<T>,
    name: &'static str,
    id: &str,
    version: u64,
    shared: &T,
) {
    let mut heard = HEARD.lock().unwrap();
    if heard.get(name).is_some_and(|(known, _)| *known > version) {
        return;
    }
    let value = match serde_json::to_value(shared) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("Coordinator link: the {name}: {error:#}");
            return;
        }
    };
    if let Some((_, before)) = heard.get(name)
        && let Ok(before) = serde_json::from_value::<T>(before.clone())
    {
        for dropped in before.dropped(shared) {
            eprintln!("Coordinator link: the {name}, version {version}, {dropped}");
        }
    }
    heard.insert(name, (version, value));
    // Written under the lock: an older copy never lands after a newer one.
    if let Err(error) = store.replace(&shared.mapped(&|key| down(id, key))) {
        eprintln!("Coordinator link: saving the {name}, version {version}: {error:#}");
    }
}

/// The link ended: what this worker heard may be stale, so no change is made
/// from it until it hears again.
pub fn unlinked() {
    HEARD.lock().unwrap().clear();
}

/// What this worker held before it ever linked, its keys the coordinator's
/// form: sent once, on its first link, to be merged.
pub fn first_upload() -> Option<Vec<(&'static str, Value)>> {
    let id = vendetta_base::enrollment::worker_id()?;
    let marker = vendetta_protocol_rt::state_directory().join("coordinator/shared-merged");
    if marker.exists() {
        return None;
    }
    let dir = vendetta_protocol_rt::state_directory();
    let teams = crate::agents::teams::store().read(&dir).unwrap_or_default();
    let mutes = crate::agents::mutes::store().read(&dir).unwrap_or_default();
    let order = crate::agents::order::store().read(&dir).unwrap_or_default();
    let pins = crate::agents::pins::store().read(&dir).unwrap_or_default();
    Some(vec![
        (
            TEAMS,
            serde_json::to_value(teams.mapped(&|key| up(&id, key))).ok()?,
        ),
        (
            MUTES,
            serde_json::to_value(mutes.mapped(&|key| up(&id, key))).ok()?,
        ),
        (
            ORDER,
            serde_json::to_value(order.mapped(&|key| up(&id, key))).ok()?,
        ),
        (
            PINS,
            serde_json::to_value(pins.mapped(&|key| up(&id, key))).ok()?,
        ),
    ])
}

/// Sends what [`first_upload`] gave, once the link answers calls.
pub fn merge(upload: Vec<(&'static str, Value)>) {
    for (name, value) in upload {
        if let Err(error) = vendetta_base::link::ask_coordinator(
            "shared_merge",
            json!({"store": name, "value": value}),
            CALL,
        ) {
            eprintln!("Coordinator link: merging this worker's {name}: {error:#}");
            return;
        }
    }
    let marker = vendetta_protocol_rt::state_directory().join("coordinator/shared-merged");
    match vendetta_protocol_rt::write_private(&marker, b"") {
        Ok(()) => eprintln!("Coordinator link: merged the teams and mutes this worker held alone"),
        Err(error) => eprintln!("Coordinator link: {error:#}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "00112233aabbccdd";
    const B: &str = "ffeeddccbbaa9988";

    fn conversation(session: &str) -> String {
        vendetta_protocol::conversation_key("boot", "claude", 7, "11", session)
    }

    #[test]
    fn keys_go_up_wrapped_and_come_down_as_each_workers_own() {
        let own = conversation("own");
        let theirs = worker_key(B, &conversation("theirs")).unwrap();
        assert_eq!(down(A, &up(A, &own)), own);
        assert_eq!(up(A, &theirs), theirs);
        assert_eq!(down(A, &theirs), theirs);
        assert_eq!(down(B, &theirs), conversation("theirs"));
        // What cannot be wrapped stays as it is.
        assert_eq!(up(A, "plain"), "plain");
    }

    #[test]
    fn a_merge_keeps_each_sides_overrides_and_ors_the_global_value() {
        let mut a = Teams::default();
        a.assign("m", &["a".into()]).unwrap();
        a.set_team_updates(None, true).unwrap();
        let mut b = Teams::default();
        b.assign("m", &["a".into()]).unwrap();
        b.assign("n", &["c".into()]).unwrap();
        b.set_team_updates(Some("m"), true).unwrap();
        b.set_team_updates(Some("n"), false).unwrap();
        a.merge(b);
        assert!(a.team_updates);
        assert_eq!(a.managers["m"].team_updates, Some(true));
        assert_eq!(a.managers["n"].team_updates, Some(false));
        // Turning the global value off leaves the overrides as they are.
        a.set_team_updates(None, false).unwrap();
        assert!(a.alerts("m") && !a.alerts("n"));
        // Both sides' own: this side's wins.
        let mut c = Teams::default();
        c.assign("m", &["a".into()]).unwrap();
        c.set_team_updates(Some("m"), false).unwrap();
        a.merge(c);
        assert_eq!(a.managers["m"].team_updates, Some(true));
    }

    #[test]
    fn teams_map_every_key_and_merge_members_in_order() {
        let mut teams = Teams::default();
        teams.assign("m", &["a".into(), "b".into()]).unwrap();
        let mapped = teams.mapped(&|key| format!("x{key}"));
        assert_eq!(mapped.members("xm"), ["xa", "xb"]);
        let mut other = Teams::default();
        other.assign("m", &["b".into(), "c".into()]).unwrap();
        other.assign("n", &["d".into()]).unwrap();
        teams.merge(other);
        assert_eq!(teams.members("m"), ["a", "b", "c"]);
        assert_eq!(teams.members("n"), ["d"]);
        assert_eq!(teams.managers_of("c"), ["m"]);
        // The global setting is no key: mapping keeps it, a merge ORs it.
        let mut on = Teams::default();
        on.assign("m", &["a".into()]).unwrap();
        on.set_team_updates(None, true).unwrap();
        on.set_team_updates(Some("m"), false).unwrap();
        let mapped = on.mapped(&|key| format!("x{key}"));
        assert!(mapped.team_updates);
        assert_eq!(mapped.managers["xm"].team_updates, Some(false));
        teams.merge(on);
        assert!(teams.team_updates);
        assert_eq!(teams.managers["m"].team_updates, Some(false));
        let mut pins = Pins {
            agents: vec!["a".into()],
            projects: vec!["web".into()],
        };
        let up = pins.mapped(&|key| format!("x{key}"));
        assert_eq!(
            (up.agents, up.projects),
            (vec!["xa".into()], vec!["web".into()])
        );
        pins.merge(Pins {
            agents: vec!["b".into(), "a".into()],
            projects: vec!["ios".into(), "web".into()],
        });
        assert_eq!(pins.agents, ["a", "b"]);
        assert_eq!(pins.projects, ["web", "ios"]);
        let mut mutes = Mutes::from(["a".to_owned()]);
        mutes.merge(Mutes::from(["b".to_owned()]));
        assert_eq!(mutes.len(), 2);
    }

    /// A computer that has not heard of the move adds to its team by the manager's earlier key.
    #[test]
    fn a_manager_named_by_two_keys_has_the_members_of_both() {
        for (first, second) in [("m1", "m2"), ("m2", "m1")] {
            let mut teams = Teams::default();
            teams.assign(first, &["a".into(), "b".into()]).unwrap();
            teams.set_team_updates(Some(first), true).unwrap();
            teams.managers.get_mut(first).unwrap().briefed = true;
            teams.assign(second, &["b".into(), "c".into()]).unwrap();
            let present = |key: &str| match key {
                "m1" => "m2".to_owned(),
                key => key.to_owned(),
            };
            let mapped = teams.mapped(&present);
            assert_eq!(mapped.managers.len(), 1);
            let team = &mapped.managers["m2"];
            let mut members = team.members.clone();
            members.sort();
            assert_eq!(members, ["a", "b", "c"]);
            assert_eq!((team.briefed, team.team_updates), (true, Some(true)));
            assert_eq!(mapped.next, teams.next);
            assert_eq!(mapped.mapped(&present), mapped);
        }
    }

    /// Worker `B`, contained, and `A`'s agents: what it may make of the teams.
    #[test]
    fn a_contained_worker_changes_teams_of_its_own_agents_alone() {
        let key = |worker: &str, name: &str| worker_key(worker, &conversation(name)).unwrap();
        let (lead, theirs) = (key(A, "lead"), key(A, "theirs"));
        let (own, renamed, boss) = (key(B, "own"), key(B, "renamed"), key(B, "boss"));
        let process = |inner: &dyn Fn(String) -> String| {
            let process = vendetta_protocol::process_key("boot", "claude", 7, "11");
            worker_key(B, &inner(process)).unwrap()
        };
        let sandboxed = |key: String| vendetta_protocol::sandbox_key("shop", &key).unwrap();
        let (process, sandboxed) = (process(&|key| key), process(&sandboxed));
        let mut teams = Teams::default();
        teams.assign(&lead, &[theirs.clone(), own.clone()]).unwrap();
        teams.assign(&boss, std::slice::from_ref(&own)).unwrap();
        let after = |change: &dyn Fn(&mut Teams)| {
            let mut after = teams.clone();
            change(&mut after);
            after
        };
        let may = |after: &Teams| teams.beyond(after, B, &[]).is_none();
        let one = |key: &String| std::slice::from_ref(key).to_vec();

        // Its own team, whole; and its agents ended, or named, in any.
        assert!(may(&after(&|teams| {
            teams.assign(&boss, &one(&key(B, "more"))).unwrap();
        })));
        assert!(may(&after(&|teams| {
            teams.assign(&key(B, "new boss"), &one(&own)).unwrap();
        })));
        assert!(may(&after(&|teams| {
            teams.managers.remove(&boss);
        })));
        for unnamed in [&process, &sandboxed] {
            for led in [&lead, unnamed] {
                let member = if led == unnamed { &theirs } else { unnamed };
                let mut before = teams.clone();
                before.assign(led, &one(member)).unwrap();
                let beyond = |from: &String, to: &String| {
                    let mut after = before.clone();
                    after.rename(&[(from.clone(), to.clone())]);
                    before.beyond(&after, B, &[])
                };
                assert_eq!(beyond(unnamed, &renamed), None);
                let other = vendetta_protocol::process_key("boot", "claude", 8, "12");
                let other = worker_key(B, &other).unwrap();
                assert!(beyond(unnamed, &other).is_some());
            }
        }
        assert!(may(&after(&|teams| {
            teams.forget(|key| key == own);
        })));

        // A named one keeps its key, a manager of another's agent too.
        let mut led = teams.clone();
        led.assign(&boss, &one(&theirs)).unwrap();
        let mut moved = led.clone();
        moved.rename(&[(boss.clone(), key(B, "new boss"))]);
        assert!(led.beyond(&moved, B, &[]).is_some());

        // Nothing of another's: joining or taking, dropping, or how it is run.
        for (what, change) in [
            (
                "renames",
                after(&|teams| {
                    teams.rename(&[(own.clone(), renamed.clone())]);
                }),
            ),
            (
                "joins",
                after(&|teams| {
                    teams.assign(&lead, &one(&renamed)).unwrap();
                }),
            ),
            (
                "takes",
                after(&|teams| {
                    teams.assign(&boss, &one(&theirs)).unwrap();
                }),
            ),
            (
                "makes one for another",
                after(&|teams| {
                    teams.assign(&theirs, &one(&own)).unwrap();
                }),
            ),
            (
                "drops a member",
                after(&|teams| {
                    teams.forget(|key| key == theirs);
                }),
            ),
            (
                "drops a manager",
                after(&|teams| {
                    teams.managers.remove(&lead);
                }),
            ),
            (
                "briefs",
                after(&|teams| teams.managers.get_mut(&lead).unwrap().briefed = true),
            ),
            (
                "dates a member past the others",
                after(&|teams| {
                    teams.managers.get_mut(&boss).unwrap().joined =
                        BTreeMap::from([(own.clone(), u64::MAX)])
                }),
            ),
            ("runs out the orders", after(&|teams| teams.next = u64::MAX)),
            ("turns back the orders", after(&|teams| teams.next = 0)),
            (
                "sets the default",
                after(&|teams| teams.team_updates = true),
            ),
        ] {
            assert!(!may(&change), "it {what}");
        }

        // While an owner's worker has it start an agent for `lead`: one, there.
        let started = after(&|teams| {
            teams.assign(&lead, &one(&renamed)).unwrap();
        });
        let joining = one(&lead);
        assert_eq!(teams.beyond(&started, B, &joining), None);
        assert_eq!(
            Teams::default().beyond(
                &{
                    let mut first = Teams::default();
                    first.assign(&lead, &one(&own)).unwrap();
                    first
                },
                B,
                &joining,
            ),
            None
        );
        let two = after(&|teams| {
            teams
                .assign(&lead, &[renamed.clone(), key(B, "two")])
                .unwrap();
        });
        assert!(teams.beyond(&two, B, &joining).is_some());

        // A team its agent leads with `A`'s in it: named whole, never copied.
        let mut mixed = Teams::default();
        mixed.assign(&process, &one(&theirs)).unwrap();
        let moved = |to: &[&str]| {
            let mut after = mixed.clone();
            let team = after.managers.remove(&process).unwrap();
            for name in to {
                after.managers.insert(key(B, name), team.clone());
            }
            after
        };
        assert_eq!(mixed.beyond(&moved(&["b2"]), B, &[]), None);
        assert_eq!(mixed.beyond(&moved(&[]), B, &[]), None);
        assert!(mixed.beyond(&moved(&["b2", "b3"]), B, &[]).is_some());
    }
}
