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
    teams::{Team, Teams},
};
use anyhow::{Result, bail};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Mutex, time::Duration};
use vendetta_protocol::{rpc::coordinator::COORDINATOR_UNREACHABLE, worker_identity, worker_key};

/// The stores the coordinator holds, by the name the link carries.
pub const TEAMS: &str = "teams";
pub const MUTES: &str = "mutes";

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
    fn refused(&self, _after: &Self, _by: &str) -> Option<String> {
        None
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
}

impl Shared for Teams {
    fn mapped(&self, key: &dyn Fn(&str) -> String) -> Self {
        let mut mapped = self.clone();
        mapped.managers = self
            .managers
            .iter()
            .map(|(manager, team)| {
                let mut team = team.clone();
                team.members = team.members.iter().map(|member| key(member)).collect();
                team.joined = team
                    .joined
                    .iter()
                    .map(|(member, order)| (key(member), *order))
                    .collect();
                (key(manager), team)
            })
            .collect();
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
            for (provider, choice) in theirs.choices {
                team.choices.entry(provider).or_insert(choice);
            }
        }
        self.next = offset + other.next;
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
    fn refused(&self, after: &Self, by: &str) -> Option<String> {
        let others = |key: &str| worker_identity(key).is_some_and(|(owner, _)| owner != by);
        for (manager, team) in self.managers.iter().filter(|(manager, _)| others(manager)) {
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

/// Changes `store` (`name` on the link): this worker's own file, or the
/// coordinator's copy while it has joined one. `change` may run again, on a
/// newer copy, when another worker's change came first.
pub fn update<T: Shared, R>(
    store: &Store<T>,
    name: &'static str,
    mut change: impl FnMut(&mut T) -> Result<R>,
) -> Result<R> {
    let Some(id) = vendetta_base::enrollment::worker_id() else {
        return store.update(change);
    };
    for _ in 0..TRIES {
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
    let marker = vendetta_protocol::state_directory().join("coordinator/shared-merged");
    if marker.exists() {
        return None;
    }
    let dir = vendetta_protocol::state_directory();
    let teams = crate::agents::teams::store().read(&dir).unwrap_or_default();
    let mutes = crate::agents::mutes::store().read(&dir).unwrap_or_default();
    Some(vec![
        (
            TEAMS,
            serde_json::to_value(teams.mapped(&|key| up(&id, key))).ok()?,
        ),
        (
            MUTES,
            serde_json::to_value(mutes.mapped(&|key| up(&id, key))).ok()?,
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
    let marker = vendetta_protocol::state_directory().join("coordinator/shared-merged");
    match vendetta_protocol::write_private(&marker, b"") {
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
        let mut mutes = Mutes::from(["a".to_owned()]);
        mutes.merge(Mutes::from(["b".to_owned()]));
        assert_eq!(mutes.len(), 2);
    }
}
