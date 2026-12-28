//! The computer a launch on `auto` runs on (docs/coordinator.md, "Auto"): the
//! owner's workers take turns, by name, whichever client or worker asks. Each
//! tells which harnesses start on it (`harnesses`), so none is asked for a pick;
//! the one picked checks again before it starts the agent.

use super::{registry::Registry, serve::Coordinator};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::Mutex,
};
use vendetta_protocol::rpc::{
    coordinator::{HARNESSES_PROTOCOL, HarnessHere, PickPlace, PickedPlace, WorkerState},
    launch::none_starts,
    projects::{CHATS_ID, HOST, ProjectRecord},
};

/// Whose turn was last, by name.
#[derive(Default, Serialize, Deserialize)]
struct Turn {
    #[serde(default)]
    last: String,
}

pub struct Auto {
    path: PathBuf,
    turn: Mutex<Turn>,
    /// Each worker's harnesses, by its id, as it last told them, and on which link session.
    told: Mutex<HashMap<String, (u64, Vec<HarnessHere>)>>,
}

/// A computer in turn: its worker's name, and the place on it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Candidate {
    worker: String,
    place: String,
    checks: bool,
}

impl Auto {
    pub fn open(path: PathBuf) -> Result<Self> {
        Ok(Self {
            turn: Mutex::new(vendetta_protocol_rt::load_json(&path, super::MAX_STATE)?),
            path,
            told: Mutex::default(),
        })
    }

    /// Worker `id` told its harnesses on its link `session`.
    pub fn told(&self, id: &str, session: u64, harnesses: Vec<HarnessHere>) {
        let mut told = self.told.lock().unwrap();
        told.insert(id.to_owned(), (session, harnesses));
    }

    /// Worker `id`'s link `session` ended: it tells them again once it links, or
    /// did already, on the link that took this one's place.
    pub fn left(&self, id: &str, session: u64) {
        let mut told = self.told.lock().unwrap();
        if told.get(id).is_some_and(|(on, _)| *on == session) {
            told.remove(id);
        }
    }

    /// Why `harness` does not start on worker `id`; none too while it has not told.
    fn refuses(&self, id: &str, harness: &str) -> Option<String> {
        let told = self.told.lock().unwrap();
        let (_, told) = told.get(id)?;
        match told.iter().find(|here| here.harness == harness) {
            Some(here) => here.refused.clone(),
            None => Some(format!("{harness} is not installed")),
        }
    }

    /// The first of `candidates`, in order of their names, after the one whose turn was last.
    fn next(&self, mut candidates: Vec<Candidate>) -> Option<Candidate> {
        candidates.sort_by(|a, b| a.worker.cmp(&b.worker));
        let mut turn = self.turn.lock().unwrap();
        let after = candidates
            .iter()
            .position(|candidate| candidate.worker > turn.last)
            .unwrap_or(0);
        let picked = candidates.into_iter().nth(after)?;
        turn.last.clone_from(&picked.worker);
        // Unsaved, a restart gives a computer its turn twice.
        let saved = serde_json::to_vec(&*turn)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| vendetta_protocol_rt::write_private(&self.path, &bytes));
        if let Err(error) = saved {
            eprintln!("Coordinator: whose turn it is: {error:#}");
        }
        Some(picked)
    }

    /// The computer whose turn it is for `asked`, of the owner's linked and up
    /// to date ones: one without the project clones it first.
    fn pick(
        &self,
        registry: &Registry,
        record: Option<&ProjectRecord>,
        asked: &PickPlace,
    ) -> Result<PickedPlace> {
        let of_project = asked.project_id.as_deref().filter(|id| *id != CHATS_ID);
        let clones = of_project.is_none_or(|id| id.starts_with("git:"));
        // A checkout is known here only once its computer told it, a moment after the
        // lists show it: while none known can start it, each is asked, and says itself.
        let known = clones
            || registry.list().iter().any(|worker| {
                registry.is_owner_worker(&worker.id)
                    && !asked.refused.contains(&worker.name)
                    && worker.state == WorkerState::Linked
                    && checkout(record, &worker.id).is_some_and(|place| {
                        place != HOST || self.refuses(&worker.id, &asked.harness).is_none()
                    })
            });
        let mut candidates = Vec::new();
        let mut why = BTreeMap::new();
        for worker in registry.list() {
            // Hosts that workers made, runs among them, take no turn.
            if !registry.is_owner_worker(&worker.id) || asked.refused.contains(&worker.name) {
                continue;
            }
            let place = match clones {
                true => HOST.to_owned(),
                // With no remote to clone, where it is.
                false => match checkout(record, &worker.id) {
                    Some(place) => place,
                    None if !known => HOST.to_owned(),
                    None => {
                        let here = "it lacks the project, which has no remote to clone";
                        why.insert(worker.name, here.to_owned());
                        continue;
                    }
                },
            };
            let refused = match worker.state {
                WorkerState::Unreachable => Some("it is not linked".to_owned()),
                WorkerState::NeedsUpdate => Some("it needs the update".to_owned()),
                // A sandbox's logins are what its Sharing gives it.
                WorkerState::Linked if place != HOST => None,
                WorkerState::Linked => self.refuses(&worker.id, &asked.harness),
            };
            match refused {
                Some(refused) => {
                    why.insert(worker.name, refused);
                }
                None => candidates.push(Candidate {
                    checks: place == HOST && registry.speaks(&worker.id, HARNESSES_PROTOCOL),
                    place: vendetta_projects::places::join(&worker.name, &place),
                    worker: worker.name,
                }),
            }
        }
        let Some(picked) = self.next(candidates) else {
            let why: Vec<(String, String)> = why.into_iter().collect();
            bail!("{}", none_starts(&asked.harness, &why));
        };
        Ok(PickedPlace {
            worker: picked.worker,
            place: picked.place,
            checks: picked.checks,
        })
    }
}

/// Where on worker `id` the project of `record` is: its host's checkout first.
fn checkout(record: Option<&ProjectRecord>, id: &str) -> Option<String> {
    use vendetta_protocol::rpc::projects::CheckoutState;
    record?
        .checkouts
        .iter()
        .filter(|checkout| checkout.worker == id && checkout.state == CheckoutState::Present)
        .min_by_key(|checkout| checkout.place != HOST)
        .map(|checkout| checkout.place.clone())
}

/// `fleet_pick_place` of one of the owner's workers.
pub(super) fn pick(coordinator: &Coordinator, asked: &PickPlace) -> Result<PickedPlace> {
    let record = asked
        .project_id
        .as_deref()
        .and_then(|id| coordinator.projects.record(id));
    coordinator
        .auto
        .pick(&coordinator.registry, record.as_ref(), asked)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidates(names: &[&str]) -> Vec<Candidate> {
        names
            .iter()
            .map(|name| Candidate {
                worker: (*name).to_owned(),
                place: (*name).to_owned(),
                checks: true,
            })
            .collect()
    }

    #[test]
    fn computers_take_turns_past_a_restart_and_one_that_is_away() {
        let state = tempfile::tempdir().unwrap();
        let path = state.path().join("auto.json");
        let auto = Auto::open(path.clone()).unwrap();
        let next = |auto: &Auto, names: &[&str]| auto.next(candidates(names)).unwrap().worker;
        assert_eq!(next(&auto, &["c", "a", "b"]), "a");
        assert_eq!(next(&auto, &["a", "b", "c"]), "b");
        let auto = Auto::open(path).unwrap();
        assert_eq!(next(&auto, &["a", "b", "c"]), "c");
        assert_eq!(next(&auto, &["a", "b", "c"]), "a");
        // B is away as its turn comes, and is not made up for it.
        assert_eq!(next(&auto, &["a", "c"]), "c");
        assert_eq!(next(&auto, &["a", "b", "c"]), "a");
        assert_eq!(auto.next(Vec::new()), None);
        assert_eq!(next(&auto, &["b"]), "b");
        assert_eq!(next(&auto, &["b"]), "b");
    }

    #[test]
    fn a_harness_is_passed_over_only_where_it_is_told_not_to_start() {
        let state = tempfile::tempdir().unwrap();
        let auto = Auto::open(state.path().join("auto.json")).unwrap();
        assert_eq!(auto.refuses("a", "claude"), None);
        auto.told(
            "a",
            2,
            vec![
                HarnessHere {
                    harness: "claude".into(),
                    refused: None,
                },
                HarnessHere {
                    harness: "codex".into(),
                    refused: Some("codex is signed out".into()),
                },
            ],
        );
        assert_eq!(auto.refuses("a", "claude"), None);
        assert_eq!(auto.refuses("a", "codex").unwrap(), "codex is signed out");
        assert_eq!(auto.refuses("a", "omp").unwrap(), "omp is not installed");
        // The link before this one ends late.
        auto.left("a", 1);
        assert_eq!(auto.refuses("a", "omp").unwrap(), "omp is not installed");
        auto.left("a", 2);
        assert_eq!(auto.refuses("a", "omp"), None);
    }
}
