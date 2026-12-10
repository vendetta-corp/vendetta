//! Teams and mutes on the coordinator (docs/coordinator.md, "Teams and
//! mutes"): the one copy of each, every key wrapped as its worker's, kept in
//! `teams.json` and `mutes.json` in its state with the version each change
//! raises. A worker changes one by sending the whole new copy with the
//! version it made it from (`shared_set`); one made from an older copy is
//! answered with the newer, for the worker to make its change again. A
//! worker's first link folds in what it held alone (`shared_merge`). Every
//! link hears each store whole at its welcome and whenever its version rises.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};
use vendetta_agents::agents::shared::{MUTES, Shared, TEAMS};
use vendetta_agents::agents::{mutes::Mutes, teams::Teams};

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved<T> {
    version: u64,
    value: T,
}

struct One<T> {
    path: PathBuf,
    saved: Mutex<Saved<T>>,
}

impl<T: Shared> One<T> {
    fn open(path: PathBuf) -> Result<Self> {
        let saved = vendetta_protocol::load_json::<Saved<T>>(&path, super::MAX_STATE)?;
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
        vendetta_protocol::write_private(&self.path, &serde_json::to_vec(saved)?)
    }

    /// `value` from worker `by` (`name` in the log), made from version `base`.
    fn set(&self, base: u64, value: T, by: &str, name: &str) -> Result<Value> {
        let mut saved = self.saved.lock().unwrap();
        if base != saved.version {
            return Ok(json!({"conflict": true, "version": saved.version, "value": saved.value}));
        }
        if value != saved.value {
            if let Some(refused) = saved.value.refused(&value, by) {
                eprintln!(
                    "Coordinator: refused {name}'s change to the {}: {refused}",
                    self.what()
                );
                return Ok(
                    json!({"refused": refused, "version": saved.version, "value": saved.value}),
                );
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
            *saved = next;
        }
        Ok(json!({"version": saved.version}))
    }

    /// The store's name, as its file has it.
    fn what(&self) -> String {
        self.path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn merge(&self, value: T) -> Result<Value> {
        let mut saved = self.saved.lock().unwrap();
        let mut merged = saved.value.clone();
        merged.merge(value);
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
}

pub struct Stores {
    teams: One<Teams>,
    mutes: One<Mutes>,
}

fn parse<T: DeserializeOwned>(params: &Value) -> Result<T> {
    serde_json::from_value(params["value"].clone()).context("Not a copy of the store")
}

impl Stores {
    pub fn open(state: &Path) -> Result<Self> {
        Ok(Self {
            teams: One::open(state.join("teams.json"))?,
            mutes: One::open(state.join("mutes.json"))?,
        })
    }

    /// Each store's version, for a link to tell when it changed.
    pub fn versions(&self) -> [u64; 2] {
        [self.teams.version(), self.mutes.version()]
    }

    /// The store at `index` of [`Stores::versions`], whole: `(name, version, value)`.
    pub fn whole(&self, index: usize) -> (&'static str, u64, Value) {
        let (name, (version, value)) = match index {
            0 => (TEAMS, self.teams.current()),
            _ => (MUTES, self.mutes.current()),
        };
        (name, version, value)
    }

    /// `shared_set` and `shared_merge` from worker `by`'s link, `name` in the log.
    pub fn serve(&self, by: &str, name: &str, method: &str, params: &Value) -> Result<Value> {
        let store = params["store"].as_str().unwrap_or_default();
        match (method, store) {
            ("shared_set", _) => {
                let base = params["base"]
                    .as_u64()
                    .context("shared_set names its base")?;
                match store {
                    TEAMS => self.teams.set(base, parse(params)?, by, name),
                    MUTES => self.mutes.set(base, parse(params)?, by, name),
                    _ => bail!("No store {store}"),
                }
            }
            ("shared_merge", TEAMS) => self.teams.merge(parse(params)?),
            ("shared_merge", MUTES) => self.mutes.merge(parse(params)?),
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
    fn a_change_from_an_older_copy_gets_the_newer_and_versions_rise() {
        let dir = tempfile::tempdir().unwrap();
        let stores = Stores::open(dir.path()).unwrap();
        let set = |base: u64, keys: &[&str]| {
            stores
                .serve(
                    A,
                    "a",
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
                "shared_merge",
                &json!({"store": "mutes", "value": ["c"]}),
            )
            .unwrap();
        assert_eq!(merged, json!({"version": 3}));
        assert_eq!(stores.whole(1), ("mutes", 3, json!(["a", "b", "c"])));
        // Kept across a restart.
        let again = Stores::open(dir.path()).unwrap();
        assert_eq!(again.versions(), [0, 3]);
        assert!(
            stores
                .serve(
                    A,
                    "a",
                    "shared_set",
                    &json!({"store": "x", "base": 0, "value": []})
                )
                .is_err()
        );
    }
}
