//! The computer a launch on `auto` runs on (docs/coordinator.md, "Auto"): the
//! owner's workers take turns, by name, whichever client or worker asks. Each
//! tells which harnesses start on it (`harnesses`), so none is asked for a pick;
//! the one picked checks again before it starts the agent. The owner's
//! `[plugins.places]` may name another of them.

use super::{joined::Joined, registry::Registry, serve::Coordinator};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Mutex, atomic::AtomicBool},
    time::Duration,
};
use vendetta_plugins::services;
use vendetta_protocol::rpc::{
    coordinator::{
        HARNESSES_PROTOCOL, HarnessHere, PICK_PLACE, PLACES, PickCandidate, PickNamed, PickOf,
        PickPlace, PickProject, PickedPlace, WorkerState,
    },
    projects::{CHATS_ID, HOST, ProjectRecord, refusals},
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

/// How long the plugin has to name a computer.
const NAMES_WITHIN: Duration = Duration::from_secs(2);

/// A computer in turn: the place on it, and what the plugin is told of it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Candidate {
    told: PickCandidate,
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

    /// One of `candidates`: that `named` names of them, asked in the order of
    /// their turns, else the first, by name, after the one whose turn was last.
    fn next(
        &self,
        mut candidates: Vec<Candidate>,
        named: impl FnOnce(&[Candidate]) -> Option<String>,
    ) -> Option<Candidate> {
        in_turn(&mut candidates, &self.turn.lock().unwrap().last);
        // Not under the lock: it may take its time.
        let named = match candidates.len() {
            0 | 1 => None,
            _ => named(&candidates),
        };
        let mut turn = self.turn.lock().unwrap();
        // Again: another launch may have had its turn meanwhile.
        in_turn(&mut candidates, &turn.last);
        let at = candidates
            .iter()
            .position(|candidate| Some(&candidate.told.computer) == named.as_ref());
        let picked = candidates.into_iter().nth(at.unwrap_or(0))?;
        turn.last.clone_from(&picked.told.computer);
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
        joined: &Joined,
        record: Option<&ProjectRecord>,
        asked: &PickPlace,
    ) -> Result<PickedPlace> {
        let of_project = asked.project_id.as_deref().filter(|id| *id != CHATS_ID);
        let clones = of_project.is_none_or(|id| id.starts_with("git:"));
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
                    None => continue,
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
                    told: PickCandidate {
                        agents: joined.agents(&worker.id),
                        has_project: of_project.is_none() || checkout(record, &worker.id).is_some(),
                        computer: worker.name,
                        os: worker.os,
                        tags: worker.tags,
                    },
                }),
            }
        }
        let Some(picked) = self.next(candidates, |of| named(record, asked, of)) else {
            let why: Vec<String> = why
                .into_iter()
                .map(|(worker, why)| format!("{worker}: {why}"))
                .collect();
            bail!(
                "{}: no computer can start {} here{}{}",
                refusals::HARNESS_NOT_READY,
                asked.harness,
                if why.is_empty() { "" } else { " (" },
                match why.is_empty() {
                    true => String::new(),
                    false => format!("{})", why.join("; ")),
                }
            );
        };
        Ok(PickedPlace {
            worker: picked.told.computer,
            place: picked.place,
            checks: picked.checks,
        })
    }
}

/// Puts `candidates` in the order of their turns, by name, after `last`.
fn in_turn(candidates: &mut [Candidate], last: &str) {
    candidates.sort_by(|a, b| {
        let of = |c: &Candidate| (c.told.computer.as_str() <= last, c.told.computer.clone());
        of(a).cmp(&of(b))
    });
}

/// The candidate the coordinator's plugin names for `asked`; none when it runs
/// none, or it names none of them in time.
fn named(
    record: Option<&ProjectRecord>,
    asked: &PickPlace,
    candidates: &[Candidate],
) -> Option<String> {
    if !services::declares(PLACES, PICK_PLACE) {
        return None;
    }
    let of = PickOf {
        harness: asked.harness.clone(),
        project: asked
            .project_id
            .as_ref()
            .filter(|id| *id != CHATS_ID)
            .map(|id| PickProject {
                id: id.clone(),
                name: record.map(|record| record.name.clone()).unwrap_or_default(),
            }),
        candidates: candidates.iter().map(|c| c.told.clone()).collect(),
    };
    let answer = serde_json::to_value(of)
        .map_err(anyhow::Error::from)
        .and_then(|of| {
            let stop = AtomicBool::new(false);
            services::call_as_worker(PLACES, PICK_PLACE, of, None, Some(NAMES_WITHIN), &stop)
        })
        .and_then(|answer| Ok(serde_json::from_value::<PickNamed>(answer)?.computer));
    match answer {
        Ok(Some(name)) if !candidates.iter().any(|c| c.told.computer == name) => {
            eprintln!("Coordinator: Auto: the plugin named {name:?}, no computer it was given");
            None
        }
        Ok(named) => named,
        Err(error) => {
            eprintln!("Coordinator: Auto: the plugin named no computer: {error:#}");
            None
        }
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
    coordinator.auto.pick(
        &coordinator.registry,
        &coordinator.joined,
        record.as_ref(),
        asked,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn candidates(names: &[&str]) -> Vec<Candidate> {
        names
            .iter()
            .map(|name| Candidate {
                told: PickCandidate {
                    computer: (*name).to_owned(),
                    os: "linux".into(),
                    tags: Vec::new(),
                    agents: 0,
                    has_project: true,
                },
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
        let next = |auto: &Auto, names: &[&str]| {
            let picked = auto.next(candidates(names), |_| None);
            picked.unwrap().told.computer
        };
        assert_eq!(next(&auto, &["c", "a", "b"]), "a");
        assert_eq!(next(&auto, &["a", "b", "c"]), "b");
        let auto = Auto::open(path).unwrap();
        assert_eq!(next(&auto, &["a", "b", "c"]), "c");
        assert_eq!(next(&auto, &["a", "b", "c"]), "a");
        // B is away as its turn comes, and is not made up for it.
        assert_eq!(next(&auto, &["a", "c"]), "c");
        assert_eq!(next(&auto, &["a", "b", "c"]), "a");
        assert_eq!(auto.next(Vec::new(), |_| None), None);
        assert_eq!(next(&auto, &["b"]), "b");
        assert_eq!(next(&auto, &["b"]), "b");
    }

    #[test]
    fn a_plugin_names_one_of_them_and_the_turns_go_on_after_it() {
        let state = tempfile::tempdir().unwrap();
        let auto = Auto::open(state.path().join("auto.json")).unwrap();
        let next = |names: &[&str], says: Option<&str>| {
            let picked = auto.next(candidates(names), |_| says.map(str::to_owned));
            picked.unwrap().told.computer
        };
        assert_eq!(next(&["a", "b", "c"], Some("b")), "b");
        assert_eq!(next(&["a", "b", "c"], None), "c");
        assert_eq!(next(&["a", "b", "c"], Some("d")), "a");
        // It is told them in the order of their turns, and never one alone.
        let picked = auto.next(candidates(&["a", "b", "c"]), |of| {
            let of: Vec<&str> = of.iter().map(|c| c.told.computer.as_str()).collect();
            assert_eq!(of, ["b", "c", "a"]);
            // Another launch has its turn while the plugin thinks.
            assert_eq!(next(&["a", "b", "c"], None), "b");
            None
        });
        assert_eq!(picked.unwrap().told.computer, "c");
        let alone = auto.next(candidates(&["b"]), |_| panic!("asked"));
        assert_eq!(alone.unwrap().told.computer, "b");
    }

    #[test]
    fn the_owners_plugin_is_told_the_launch_and_only_a_computer_it_was_given_counts() {
        let asked = PickPlace {
            harness: "claude".into(),
            project_id: Some("git:x/y".into()),
            refused: Vec::new(),
        };
        let of = candidates(&["b", "a"]);
        assert_eq!(named(None, &asked, &of), None, "no plugin");
        let says: &'static Mutex<Result<Value, String>> =
            Box::leak(Box::new(Mutex::new(Ok(json!({"computer": "a"})))));
        services::install(Box::new(|event| {
            let vendetta_protocol::Event::ServiceCall { call, .. } = event else {
                return;
            };
            let args = services::take(1, *call).unwrap().args;
            assert_eq!(args["harness"], "claude");
            assert_eq!(args["project"]["id"], "git:x/y");
            assert_eq!(args["candidates"][0]["computer"], "b");
            services::reply(1, *call, says.lock().unwrap().clone()).unwrap();
        }));
        let declared = json!([{"name": PLACES, "methods": [{"name": PICK_PLACE}]}]);
        services::set(
            1,
            PLACES,
            &serde_json::from_value::<Vec<_>>(declared).unwrap(),
        )
        .unwrap();
        assert_eq!(named(None, &asked, &of).unwrap(), "a");
        for other in [
            Ok(json!({"computer": "c"})),
            Ok(json!({})),
            Ok(json!("a")),
            Err("no".to_owned()),
        ] {
            *says.lock().unwrap() = other;
            assert_eq!(named(None, &asked, &of), None);
        }
        services::forget(1);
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
