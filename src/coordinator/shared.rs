//! Teams and mutes on the coordinator (docs/coordinator.md, "Teams and
//! mutes"): the one copy of each, every key wrapped as its worker's, kept in
//! `teams.json` and `mutes.json` in its state with the version each change
//! raises. A worker changes one by sending the whole new copy with the
//! version it made it from (`shared_set`); one made from an older copy is
//! answered with the newer, for the worker to make its change again. A
//! worker's first link folds in what it held alone (`shared_merge`). Every
//! link hears each store whole at its welcome and whenever its version rises.

use crate::agents::{mutes::Mutes, teams::Teams};
use crate::worker::shared::{MUTES, Shared, TEAMS};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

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
        let saved = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("Read {}", path.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Saved::default(),
            Err(error) => return Err(error).with_context(|| format!("Read {}", path.display())),
        };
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
        super::write_private(&self.path, &serde_json::to_vec(saved)?)
    }

    fn set(&self, base: u64, value: T) -> Result<Value> {
        let mut saved = self.saved.lock().unwrap();
        if base != saved.version {
            return Ok(json!({"conflict": true, "version": saved.version, "value": saved.value}));
        }
        if value != saved.value {
            let next = Saved {
                version: saved.version + 1,
                value,
            };
            self.save(&next)?;
            *saved = next;
        }
        Ok(json!({"version": saved.version}))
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

    /// `shared_set` and `shared_merge` from a worker's link.
    pub fn serve(&self, method: &str, params: &Value) -> Result<Value> {
        let store = params["store"].as_str().unwrap_or_default();
        match (method, store) {
            ("shared_set", _) => {
                let base = params["base"]
                    .as_u64()
                    .context("shared_set names its base")?;
                match store {
                    TEAMS => self.teams.set(base, parse(params)?),
                    MUTES => self.mutes.set(base, parse(params)?),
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

    #[test]
    fn a_change_from_an_older_copy_gets_the_newer_and_versions_rise() {
        let dir = tempfile::tempdir().unwrap();
        let stores = Stores::open(dir.path()).unwrap();
        let set = |base: u64, keys: &[&str]| {
            stores
                .serve(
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
            .serve("shared_merge", &json!({"store": "mutes", "value": ["c"]}))
            .unwrap();
        assert_eq!(merged, json!({"version": 3}));
        assert_eq!(stores.whole(1), ("mutes", 3, json!(["a", "b", "c"])));
        // Kept across a restart.
        let again = Stores::open(dir.path()).unwrap();
        assert_eq!(again.versions(), [0, 3]);
        assert!(
            stores
                .serve("shared_set", &json!({"store": "x", "base": 0, "value": []}))
                .is_err()
        );
    }
}
