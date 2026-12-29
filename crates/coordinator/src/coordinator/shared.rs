//! Teams and mutes on the coordinator (docs/coordinator.md, "Teams and
//! mutes"): the one copy of each, every key wrapped as its worker's, kept in
//! `teams.json` and `mutes.json` in its state with the version each change
//! raises. A worker changes one by sending the whole new copy with the
//! version it made it from (`shared_set`); one made from an older copy is
//! answered with the newer, for the worker to make its change again. A
//! worker's first link folds in what it held alone (`shared_merge`). Every
//! link hears each store whole at its welcome and whenever its version rises.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use vendetta_agents::agents::shared::{MUTES, ORDER, PINS, Shared, TEAMS};
use vendetta_agents::agents::{mutes::Mutes, order::Order, pins::Pins, teams::Teams};

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved<T> {
    version: u64,
    value: T,
}

/// Whose change it is.
#[derive(Clone, Copy)]
enum Whose<'a> {
    /// An owner's worker's, with the contained workers there are.
    Owners(&'a [String]),
    /// A contained worker's, of its own agents alone, with the managers whose
    /// teams it is joining now.
    Made(&'a [String]),
}

/// How many changes a contained worker makes at once, and one more each
/// [`CHANGE_EVERY`]: each has the others make theirs again on the new copy.
const CHANGES: u32 = 120;
const CHANGE_EVERY: Duration = Duration::from_millis(500);
/// How long it takes to have [`CHANGES`] back, or
/// `VENDETTA_TEST_MADE_CHANGES_MS` in a test, for as many fewer.
fn all_back() -> Duration {
    vendetta_protocol::deadline("MADE_CHANGES", CHANGE_EVERY * CHANGES)
}

/// When a contained worker has all its [`CHANGES`] back.
#[derive(Default)]
struct Spent(Option<Instant>);

impl Spent {
    /// How long until it may make one more: none when it may now.
    fn wait(&self, now: Instant) -> Option<Duration> {
        let left = self.0?.saturating_duration_since(now);
        (left + CHANGE_EVERY)
            .checked_sub(all_back())
            .filter(|wait| !wait.is_zero())
    }

    fn spend(&mut self, now: Instant) {
        self.0 = Some(self.0.unwrap_or(now).max(now) + CHANGE_EVERY);
    }
}

struct One<T> {
    path: PathBuf,
    saved: Mutex<Saved<T>>,
}

impl<T: Shared> One<T> {
    fn open(path: PathBuf) -> Result<Self> {
        let saved = vendetta_protocol_rt::load_json::<Saved<T>>(&path, super::MAX_STATE)?;
        Ok(Self {
            path,
            saved: Mutex::new(saved),
        })
    }

    fn version(&self) -> u64 {
        self.saved.lock().unwrap().version
    }

    fn current(&self) -> (u64, Value) {
        let saved = self.saved.lock().unwrap();
        (
            saved.version,
            serde_json::to_value(&saved.value).unwrap_or(Value::Null),
        )
    }

    fn save(&self, saved: &Saved<T>) -> Result<()> {
        vendetta_protocol_rt::write_private(&self.path, &serde_json::to_vec(saved)?)
    }

    /// `value` from worker `by` (`name` in the log), made from version `base`:
    /// The answer, and the value this one replaced.
    fn set(
        &self,
        base: u64,
        value: T,
        by: &str,
        name: &str,
        whose: Whose,
    ) -> Result<(Value, Option<T>)> {
        let mut saved = self.saved.lock().unwrap();
        if base != saved.version {
            let newer = json!({"conflict": true, "version": saved.version, "value": saved.value});
            return Ok((newer, None));
        }
        let mut replaced = None;
        if value != saved.value {
            let refused = match whose {
                Whose::Made(joining) => (saved.value.beyond(&value, by, joining))
                    .or_else(|| saved.value.crowded(&value, by))
                    .or_else(|| saved.value.refused(&value, by, &[])),
                Whose::Owners(made) => saved.value.refused(&value, by, made),
            };
            if let Some(refused) = refused {
                eprintln!(
                    "Coordinator: refused {name}'s change to the {}: {refused}",
                    self.what()
                );
                let kept =
                    json!({"refused": refused, "version": saved.version, "value": saved.value});
                return Ok((kept, None));
            }
            for dropped in saved.value.dropped(&value) {
                eprintln!(
                    "Coordinator: {name}'s change to the {} {dropped}",
                    self.what()
                );
            }
            let next = Saved {
                version: saved.version + 1,
                value,
            };
            self.save(&next)?;
            replaced = Some(std::mem::replace(&mut *saved, next).value);
        }
        Ok((json!({"version": saved.version}), replaced))
    }

    /// The store's name, as its file has it.
    fn what(&self) -> String {
        self.path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn merge(&self, value: T, by: &str, contained: bool) -> Result<Value> {
        let beyond = contained.then(|| T::default().beyond(&value, by, &[]));
        let mut saved = self.saved.lock().unwrap();
        let mut merged = saved.value.clone();
        merged.merge(value);
        let refused = beyond.and_then(|beyond| beyond.or_else(|| saved.value.crowded(&merged, by)));
        if let Some(refused) = refused {
            bail!(
                "{}: the {} are the fleet's: {refused}",
                vendetta_protocol::rpc::hosts::PROVISIONED_HOST,
                self.what()
            );
        }
        if merged != saved.value {
            let next = Saved {
                version: saved.version + 1,
                value: merged,
            };
            self.save(&next)?;
            *saved = next;
        }
        Ok(json!({"version": saved.version}))
    }

    /// Names each agent as `present` does, where that is by another key.
    fn follow(&self, present: &dyn Fn(&str) -> Option<String>) -> Result<()> {
        let mut saved = self.saved.lock().unwrap();
        let value = (saved.value).mapped(&|key| present(key).unwrap_or_else(|| key.to_owned()));
        if value != saved.value {
            let next = Saved {
                version: saved.version + 1,
                value,
            };
            self.save(&next)?;
            *saved = next;
        }
        Ok(())
    }

    /// Worker `id` is gone, and every entry of its agents.
    fn drop_worker(&self, id: &str) -> Result<()> {
        let mut saved = self.saved.lock().unwrap();
        let mut value = saved.value.clone();
        value.forget(id);
        if value != saved.value {
            let next = Saved {
                version: saved.version + 1,
                value,
            };
            self.save(&next)?;
            *saved = next;
        }
        Ok(())
    }
}

pub struct Stores {
    teams: One<Teams>,
    mutes: One<Mutes>,
    order: One<Order>,
    pins: One<Pins>,
    /// The agents contained workers are starting for a team now.
    joining: Mutex<Vec<Start>>,
    /// What each contained worker spent of its changes, held while it makes one.
    spent: Mutex<HashMap<String, Spent>>,
}

struct Start {
    worker: String,
    manager: String,
    /// Its agent is in the team: it adds no other.
    joined: bool,
}

/// While held, its contained worker may add one agent to its manager's team.
pub struct Joining<'a> {
    stores: &'a Stores,
    worker: String,
    manager: String,
}

impl Drop for Joining<'_> {
    fn drop(&mut self) {
        let mut joining = self.stores.joining.lock().unwrap();
        // Of two alike, the one that joined.
        let at = (0..joining.len())
            .filter(|at| joining[*at].worker == self.worker && joining[*at].manager == self.manager)
            .max_by_key(|at| joining[*at].joined);
        if let Some(at) = at {
            joining.swap_remove(at);
        }
    }
}

fn parse<T: DeserializeOwned>(params: &Value) -> Result<T> {
    serde_json::from_value(params["value"].clone()).context("Not a copy of the store")
}

impl Stores {
    pub fn open(state: &Path) -> Result<Self> {
        Ok(Self {
            teams: One::open(state.join("teams.json"))?,
            mutes: One::open(state.join("mutes.json"))?,
            order: One::open(state.join("order.json"))?,
            pins: One::open(state.join("pins.json"))?,
            joining: Mutex::default(),
            spent: Mutex::default(),
        })
    }

    /// Contained worker `id` was removed, or left: nothing of its agents stays.
    pub fn drop_worker(&self, id: &str) -> Result<()> {
        self.spent.lock().unwrap().remove(id);
        self.teams.drop_worker(id)?;
        self.mutes.drop_worker(id)?;
        self.order.drop_worker(id)?;
        self.pins.drop_worker(id)
    }

    /// Has every store name a chat that moved by where it is now, as `present` says.
    pub fn follow(&self, present: &dyn Fn(&str) -> Option<String>) -> Result<()> {
        self.teams.follow(present)?;
        self.mutes.follow(present)?;
        self.order.follow(present)?;
        self.pins.follow(present)
    }

    pub(super) fn teams(&self) -> Teams {
        self.teams.saved.lock().unwrap().value.clone()
    }

    /// Whether an agent of worker `worker`'s is in `manager`'s team.
    pub fn has_member_on(&self, manager: &str, worker: &str) -> bool {
        let teams = self.teams.saved.lock().unwrap();
        teams.value.members_on(manager, worker) > 0
    }

    /// An owner's worker has worker `worker` start an agent for `manager`'s team.
    pub fn joining(&self, worker: &str, manager: &str) -> Joining<'_> {
        let (worker, manager) = (worker.to_owned(), manager.to_owned());
        self.joining.lock().unwrap().push(Start {
            worker: worker.clone(),
            manager: manager.clone(),
            joined: false,
        });
        Joining {
            stores: self,
            worker,
            manager,
        }
    }

    /// Each store's version, for a link to tell when it changed.
    pub fn versions(&self) -> [u64; 4] {
        [
            self.teams.version(),
            self.mutes.version(),
            self.order.version(),
            self.pins.version(),
        ]
    }

    /// The store at `index` of [`Stores::versions`], whole: `(name, version, value)`.
    pub fn whole(&self, index: usize) -> (&'static str, u64, Value) {
        let (name, (version, value)) = match index {
            0 => (TEAMS, self.teams.current()),
            1 => (MUTES, self.mutes.current()),
            2 => (ORDER, self.order.current()),
            _ => (PINS, self.pins.current()),
        };
        (name, version, value)
    }

    /// The teams from contained worker `by`, each agent it adds to another's
    /// team one of those it is starting now.
    fn set_joining(&self, base: u64, value: Teams, by: &str, name: &str) -> Result<Value> {
        let mut joining = self.joining.lock().unwrap();
        let open: Vec<String> = joining
            .iter()
            .filter(|one| one.worker == by && !one.joined)
            .map(|one| one.manager.clone())
            .collect();
        let (answer, replaced) =
            self.teams
                .set(base, value.clone(), by, name, Whose::Made(&open))?;
        if let Some(before) = replaced {
            for manager in open.iter().collect::<BTreeSet<_>>() {
                if value.members_on(manager, by) > before.members_on(manager, by)
                    && let Some(one) = joining
                        .iter_mut()
                        .find(|one| one.worker == by && one.manager == *manager && !one.joined)
                {
                    one.joined = true;
                }
            }
        }
        Ok(answer)
    }

    /// `shared_set` and `shared_merge` from contained worker `by`'s link: its
    /// own agents' alone, and so many in a while. One over them is told when to
    /// make it again.
    pub fn serve_made(&self, by: &str, name: &str, method: &str, params: &Value) -> Result<Value> {
        let mut spent = self.spent.lock().unwrap();
        let spent = spent.entry(by.to_owned()).or_default();
        if let Some(wait) = spent.wait(Instant::now()) {
            let store = params["store"].as_str().unwrap_or_default();
            let (_, version, value) = (0..self.versions().len())
                .map(|index| self.whole(index))
                .find(|(name, ..)| *name == store)
                .with_context(|| format!("No store {store}"))?;
            ensure!(
                method == "shared_set",
                "{}: worker {by} changes the {store} too often; try again in a moment",
                vendetta_protocol::rpc::hosts::PROVISIONED_HOST
            );
            if params["base"] == version && params["value"] == value {
                return Ok(json!({"version": version}));
            }
            let wait = wait.as_millis().max(1) as u64;
            return Ok(
                json!({"conflict": true, "version": version, "value": value, "wait_ms": wait}),
            );
        }
        let answer = self.serve(by, name, None, method, params)?;
        // One not taken, or that changes nothing, costs the others nothing.
        let taken = answer["conflict"].is_null() && answer["refused"].is_null();
        if taken && answer["version"] != params["base"] {
            spent.spend(Instant::now());
        }
        Ok(answer)
    }

    /// `shared_set` and `shared_merge` from worker `by`'s link, `name` in the
    /// log: an owner's, with the contained workers there are, or none for a
    /// contained one's own.
    pub fn serve(
        &self,
        by: &str,
        name: &str,
        made: Option<&[String]>,
        method: &str,
        params: &Value,
    ) -> Result<Value> {
        let contained = made.is_none();
        let store = params["store"].as_str().unwrap_or_default();
        match (method, store) {
            ("shared_set", _) => {
                let base = params["base"]
                    .as_u64()
                    .context("shared_set names its base")?;
                if contained && store == TEAMS {
                    return self.set_joining(base, parse(params)?, by, name);
                }
                let whose = made.map_or(Whose::Made(&[]), Whose::Owners);
                Ok(match store {
                    TEAMS => self.teams.set(base, parse(params)?, by, name, whose)?.0,
                    MUTES => self.mutes.set(base, parse(params)?, by, name, whose)?.0,
                    ORDER => self.order.set(base, parse(params)?, by, name, whose)?.0,
                    PINS => self.pins.set(base, parse(params)?, by, name, whose)?.0,
                    _ => bail!("No store {store}"),
                })
            }
            ("shared_merge", TEAMS) => self.teams.merge(parse(params)?, by, contained),
            ("shared_merge", MUTES) => self.mutes.merge(parse(params)?, by, contained),
            ("shared_merge", ORDER) => self.order.merge(parse(params)?, by, contained),
            ("shared_merge", PINS) => self.pins.merge(parse(params)?, by, contained),
            _ => bail!("No store {store}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "00112233aabbccdd";
    const B: &str = "ffeeddccbbaa9988";

    fn key(worker: &str, session: &str) -> String {
        vendetta_protocol::worker_key(
            worker,
            &vendetta_protocol::conversation_key("boot", "claude", 7, "11", session),
        )
        .unwrap()
    }

    #[test]
    fn a_worker_never_drops_a_team_managed_on_another() {
        let dir = tempfile::tempdir().unwrap();
        let stores = Stores::open(dir.path()).unwrap();
        let set = |by: &str, base: u64, teams: &Teams| {
            stores
                .serve(
                    by,
                    by,
                    Some(&[]),
                    "shared_set",
                    &json!({"store": "teams", "base": base, "value": teams}),
                )
                .unwrap()
        };
        let (lead, ours, theirs) = (key(A, "lead"), key(A, "ours"), key(B, "theirs"));
        let mut teams = Teams::default();
        teams
            .assign(&lead, &[ours.clone(), theirs.clone()])
            .unwrap();
        assert_eq!(set(A, 0, &teams), json!({"version": 1}));
        // B's stale copy, which lacks A's team, is refused and changes nothing.
        let mut stale = Teams::default();
        stale
            .assign(&key(B, "other"), std::slice::from_ref(&theirs))
            .unwrap();
        let refused = set(B, 1, &stale);
        assert!(
            refused["refused"]
                .as_str()
                .unwrap()
                .contains("managed on another worker"),
            "{refused}"
        );
        assert_eq!(refused["version"], 1);
        // Nor may B take A's member out of A's team.
        let mut fewer = teams.clone();
        fewer.forget(|member| member == ours);
        assert!(set(B, 1, &fewer)["refused"].is_string());
        // B takes its own member out, and A its team whole.
        let mut left = teams.clone();
        left.forget(|member| member == theirs);
        assert_eq!(set(B, 1, &left), json!({"version": 2}));
        assert_eq!(set(A, 2, &Teams::default()), json!({"version": 3}));
    }

    #[test]
    fn pins_are_one_more_store_set_and_merged_whole() {
        let dir = tempfile::tempdir().unwrap();
        let stores = Stores::open(dir.path()).unwrap();
        let agent = key(A, "pinned");
        let pins = json!({"agents": [agent], "projects": ["web"]});
        let set = stores
            .serve(
                A,
                "a",
                Some(&[]),
                "shared_set",
                &json!({"store": "pins", "base": 0, "value": pins}),
            )
            .unwrap();
        assert_eq!(set, json!({"version": 1}));
        let merged = stores
            .serve(
                B,
                "b",
                Some(&[]),
                "shared_merge",
                &json!({"store": "pins", "value": {"agents": [key(B, "theirs")], "projects": ["web", "ios"]}}),
            )
            .unwrap();
        assert_eq!(merged, json!({"version": 2}));
        let (name, version, value) = stores.whole(3);
        assert_eq!((name, version), ("pins", 2));
        assert_eq!(value["agents"], json!([agent, key(B, "theirs")]));
        assert_eq!(value["projects"], json!(["web", "ios"]));
        assert_eq!(Stores::open(dir.path()).unwrap().versions(), [0, 0, 0, 2]);
    }

    #[test]
    fn a_change_from_an_older_copy_gets_the_newer_and_versions_rise() {
        let dir = tempfile::tempdir().unwrap();
        let stores = Stores::open(dir.path()).unwrap();
        let set = |base: u64, keys: &[&str]| {
            stores
                .serve(
                    A,
                    "a",
                    Some(&[]),
                    "shared_set",
                    &json!({"store": "mutes", "base": base, "value": keys}),
                )
                .unwrap()
        };
        assert_eq!(set(0, &["a"]), json!({"version": 1}));
        assert_eq!(
            set(0, &["b"]),
            json!({"conflict": true, "version": 1, "value": ["a"]})
        );
        assert_eq!(set(1, &["a", "b"]), json!({"version": 2}));
        let merged = stores
            .serve(
                A,
                "a",
                Some(&[]),
                "shared_merge",
                &json!({"store": "mutes", "value": ["c"]}),
            )
            .unwrap();
        assert_eq!(merged, json!({"version": 3}));
        assert_eq!(stores.whole(1), ("mutes", 3, json!(["a", "b", "c"])));
        // Kept across a restart.
        let again = Stores::open(dir.path()).unwrap();
        assert_eq!(again.versions(), [0, 3, 0, 0]);
        assert!(
            stores
                .serve(
                    A,
                    "a",
                    Some(&[]),
                    "shared_set",
                    &json!({"store": "x", "base": 0, "value": []})
                )
                .is_err()
        );
    }
}
