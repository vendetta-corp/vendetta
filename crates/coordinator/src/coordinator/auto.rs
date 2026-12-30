//! The computer a launch on `auto` runs on (docs/coordinator.md, "Auto"): the
//! owner's workers take turns, by name, whichever client or worker asks. Each
//! tells which harnesses start on it (`harnesses`), so none is asked for a pick;
//! the one picked checks again before it starts the agent. The owner's
//! `[plugins.places]` may name another of them.

use super::{registry::Registry, route::Router, serve::Coordinator};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};
use vendetta_base::settings::placement::NO_AGENTS;
use vendetta_plugins::services;
use vendetta_protocol::rpc::{
    coordinator::{
        HARNESSES_PROTOCOL, HarnessHere, PICK_PLACE, PLACES, PickCandidate, PickNamed, PickOf,
        PickPlace, PickProject, PickedPlace, WorkerState,
    },
    launch::none_starts,
    projects::{CHATS_ID, HOST, ProjectRecord, refusals::HARNESS_DENIED},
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
    /// Whether `coordinator.toml` runs the owner's plugin.
    asks: bool,
    late: Mutex<Late>,
}

/// How often in a row the plugin was too late, and until when it is not asked.
#[derive(Default)]
struct Late {
    times: u32,
    until: Option<Instant>,
}

/// Too late this often in a row, the plugin is not asked for [`PAUSE`]: each
/// start would wait for it.
const MOST_LATE: u32 = 3;
const PAUSE: Duration = Duration::from_secs(60);

/// How long the plugin has to name a computer.
const NAMES_WITHIN: Duration = Duration::from_secs(2);

/// A computer in turn: the place on it, and what the plugin is told of it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Candidate {
    told: PickCandidate,
    /// Why its agents are not known now: `told` counts none then.
    unlisted: Option<String>,
    place: String,
    checks: bool,
}

impl Auto {
    pub fn open(path: PathBuf, asks: bool) -> Result<Self> {
        Ok(Self {
            turn: Mutex::new(vendetta_protocol_rt::load_json(&path, super::MAX_STATE)?),
            path,
            told: Mutex::default(),
            asks,
            late: Mutex::default(),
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

    /// The computer the plugin names of `candidates`, asked `now`; none, and
    /// the log says why, when it names none of them.
    fn named(
        &self,
        record: Option<&ProjectRecord>,
        asked: &PickPlace,
        candidates: &[Candidate],
        now: Instant,
    ) -> Option<String> {
        if !self.asks {
            return None;
        }
        let unlisted = candidates
            .iter()
            .find_map(|c| Some((&c.told.computer, c.unlisted.as_ref()?)));
        if let Some((computer, why)) = unlisted {
            eprintln!("Coordinator: Auto: the plugin was not asked: {computer}'s agents: {why}");
            return None;
        }
        // Logged as the pause began.
        if (self.late.lock().unwrap().until).is_some_and(|until| now < until) {
            return None;
        }
        let named = named(record, asked, candidates);
        let mut late = self.late.lock().unwrap();
        match &named {
            Err(error) if error.to_string().starts_with("service_timeout") => late.times += 1,
            _ => *late = Late::default(),
        }
        let error = match named {
            Ok(name) => return Some(name),
            Err(error) => error,
        };
        eprintln!("Coordinator: Auto: the plugin named no computer: {error:#}");
        if late.times >= MOST_LATE {
            late.until = Some(now + PAUSE);
            eprintln!(
                "Coordinator: Auto: the plugin was too late {} times in a row, and is not asked for a minute",
                late.times
            );
        }
        None
    }

    /// The computers that can take `asked`, of the owner's linked and up to
    /// date ones, and why each other one cannot.
    fn candidates(
        &self,
        registry: &Registry,
        router: &Router,
        record: Option<&ProjectRecord>,
        asked: &PickPlace,
    ) -> (Vec<Candidate>, BTreeMap<String, String>) {
        let of_project = asked.project_id.as_deref().filter(|id| *id != CHATS_ID);
        let clones = of_project.is_none_or(|id| id.starts_with("git:"));
        // A checkout is known here only once its computer told it, a moment after the
        // lists show it: while none known can start it, each is asked, and says itself.
        let known = clones
            || registry.list().iter().any(|worker| {
                registry.is_owner_worker(&worker.id)
                    && !worker.no_agents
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
            if worker.no_agents {
                why.insert(worker.name, format!("{HARNESS_DENIED}: {NO_AGENTS}"));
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
                None => {
                    let agents = router.agents_now(&worker.id);
                    // A launch on its host clones what only a sandbox there has.
                    let has_project = of_project.is_none()
                        || checkout(record, &worker.id).as_ref() == Some(&place);
                    candidates.push(Candidate {
                        checks: place == HOST && registry.speaks(&worker.id, HARNESSES_PROTOCOL),
                        place: vendetta_projects::places::join(&worker.name, &place),
                        told: PickCandidate {
                            agents: *agents.as_ref().unwrap_or(&0),
                            has_project,
                            computer: worker.name,
                            os: worker.os,
                            tags: worker.tags,
                        },
                        unlisted: agents.err().map(|error| format!("{error:#}")),
                    });
                }
            }
        }
        (candidates, why)
    }

    /// The computer whose turn it is for `asked`, or that the plugin names: one
    /// without the project clones it first.
    fn pick(
        &self,
        registry: &Registry,
        router: &Router,
        record: Option<&ProjectRecord>,
        asked: &PickPlace,
    ) -> Result<PickedPlace> {
        let (candidates, why) = self.candidates(registry, router, record, asked);
        let named = |of: &[Candidate]| self.named(record, asked, of, Instant::now());
        let Some(picked) = self.next(candidates, named) else {
            let why: Vec<(String, String)> = why.into_iter().collect();
            bail!("{}", none_starts(&asked.harness, &why));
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

/// The candidate the coordinator's plugin names for `asked`, or why it names none
/// of them.
fn named(
    record: Option<&ProjectRecord>,
    asked: &PickPlace,
    candidates: &[Candidate],
) -> Result<String> {
    if !services::declares(PLACES, PICK_PLACE) {
        bail!("it is not running, or does not serve {PICK_PLACE}");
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
    let stop = AtomicBool::new(false);
    let of = serde_json::to_value(of)?;
    let answer = services::call_as_worker(PLACES, PICK_PLACE, of, None, Some(NAMES_WITHIN), &stop)?;
    let answer: Option<PickNamed> = serde_json::from_value(answer)?;
    let Some(name) = answer.and_then(|answer| answer.computer) else {
        bail!("its answer names none");
    };
    if !candidates.iter().any(|c| c.told.computer == name) {
        bail!("it named {name:?}, which it was not given");
    }
    Ok(name)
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
        &coordinator.router,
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
                unlisted: None,
                place: (*name).to_owned(),
                checks: true,
            })
            .collect()
    }

    #[test]
    fn computers_take_turns_past_a_restart_and_one_that_is_away() {
        let state = tempfile::tempdir().unwrap();
        let path = state.path().join("auto.json");
        let auto = Auto::open(path.clone(), false).unwrap();
        let next = |auto: &Auto, names: &[&str]| {
            let picked = auto.next(candidates(names), |_| None);
            picked.unwrap().told.computer
        };
        assert_eq!(next(&auto, &["c", "a", "b"]), "a");
        assert_eq!(next(&auto, &["a", "b", "c"]), "b");
        let auto = Auto::open(path, false).unwrap();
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
        let auto = Auto::open(state.path().join("auto.json"), false).unwrap();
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
        let state = tempfile::tempdir().unwrap();
        let auto = Auto::open(state.path().join("auto.json"), true).unwrap();
        let now = Instant::now();
        let named = |of: &[Candidate], after| {
            auto.named(None, &asked, of, now + Duration::from_secs(after))
        };
        let mut of = candidates(&["b", "a"]);
        assert_eq!(named(&of, 0), None, "it does not run yet");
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
        assert_eq!(named(&of, 0).unwrap(), "a");
        for other in [
            Ok(json!({"computer": "c"})),
            Ok(json!({})),
            Ok(Value::Null),
            Ok(json!("a")),
            Err("no".to_owned()),
        ] {
            *says.lock().unwrap() = other;
            assert_eq!(named(&of, 0), None);
        }
        // Too late three times in a row, it is not asked for a minute, and too
        // late again, for another.
        let answers = || *says.lock().unwrap() = Ok(json!({"computer": "a"}));
        let late = || *says.lock().unwrap() = Err("service_timeout: it did not answer".into());
        for times in [2, 3] {
            late();
            for _ in 0..times {
                assert_eq!(named(&of, 0), None);
            }
            answers();
            assert_eq!(named(&of, 0).is_some(), times == 2);
        }
        assert_eq!(named(&of, 59), None);
        late();
        assert_eq!(named(&of, 60), None);
        answers();
        assert_eq!(named(&of, 119), None);
        assert_eq!(named(&of, 120).unwrap(), "a");
        // Not while it would be told a computer is idle that may be busy.
        of[1].unlisted = Some("not listed yet".into());
        assert_eq!(named(&of, 120), None);
        services::forget(1);
    }

    /// Two linked computers: what the plugin would be told of them.
    #[test]
    fn a_candidate_tells_its_own_agents_and_whether_its_host_has_the_project() {
        use super::super::registry::tests::{hello, record as worker};
        use std::sync::Arc;
        use vendetta_base::link::agents::Teller;
        use vendetta_protocol::rpc::projects::Checkout;
        let state = tempfile::tempdir().unwrap();
        let build = vendetta_protocol::BuildInfo {
            version: "1".into(),
            revision: None,
            build: "b1".into(),
        };
        let registry = Arc::new(
            Registry::open(state.path().join("workers.json"), build, Box::new(|_| {})).unwrap(),
        );
        let router = Router::new(registry.clone());
        let auto = Auto::open(state.path().join("auto.json"), true).unwrap();
        let ids = ["0000000000000001", "0000000000000002"];
        let links = [("a", ids[0]), ("b", ids[1])].map(|(name, id)| {
            registry.enroll(worker(id, name), "token").unwrap();
            registry.link(&hello(id, "token", "b1")).unwrap();
            let accept = Box::new(|| bail!("Nothing asks here"));
            let side = vendetta_link::Side::Listener;
            let (link, lines) = super::super::link::Link::new(side, accept, Box::new(|_| ()));
            router.add(id, name, link.clone());
            (link, lines)
        });
        let own = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
        let shared = vendetta_protocol::peer_key("ana", &own).unwrap();
        let list = json!([
            {"process_key": "p", "conversation_key": own},
            {"process_key": "q", "conversation_key": shared},
        ]);
        let told = Teller::default().line(&list, true).unwrap();
        router.told(ids[0], "a", &links[0].0, told);
        let at = |id: &str, place: &str| Checkout {
            worker: id.into(),
            place: place.into(),
            ..Checkout::default()
        };
        let project = |id: &str| ProjectRecord {
            checkouts: vec![at(ids[0], HOST), at(ids[1], "box")],
            ..serde_json::from_value(json!({"id": id, "name": "y"})).unwrap()
        };
        let of = |id: &str| {
            let asked = PickPlace {
                harness: "claude".into(),
                project_id: Some(id.into()),
                refused: Vec::new(),
            };
            let (of, _) = auto.candidates(&registry, &router, Some(&project(id)), &asked);
            assert_eq!(of.len(), 2);
            of
        };
        let cloned = of("git:x/y");
        assert_eq!(cloned[0].told.agents, 1, "the shared one runs elsewhere");
        assert_eq!(cloned[0].unlisted, None);
        assert!(cloned[1].unlisted.is_some(), "b has not told its agents");
        // B's sandbox has it, and its host, where the launch goes, does not.
        assert!(cloned[0].told.has_project);
        assert!(!cloned[1].told.has_project);
        // With no remote, the launch goes to the sandbox.
        let local = of("local:x");
        assert_eq!(local[1].place, "b/box");
        assert!(local[1].told.has_project);
    }

    #[test]
    fn the_coordinators_own_computer_without_agents_takes_no_turn_and_says_why() {
        use super::super::registry::{Record, tests::record as worker};
        use vendetta_base::enrollment::{Enrollment, directory};
        let state = tempfile::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("auto-closed");
        instance.set_var("XDG_STATE_HOME", state.path());
        instance.run(|| {
            let build = vendetta_protocol::BuildInfo::default();
            let path = state.path().join("workers.json");
            let registry =
                std::sync::Arc::new(Registry::open(path, build, Box::new(|_| {})).unwrap());
            let router = Router::new(registry.clone());
            let auto = Auto::open(state.path().join("auto.json"), false).unwrap();
            let id = "0000000000000001";
            registry
                .enroll(
                    Record {
                        token_sha256: super::super::digest("token"),
                        ..worker(id, "hub")
                    },
                    "token",
                )
                .unwrap();
            let kept = Enrollment {
                worker_id: id.into(),
                token: "token".into(),
            };
            let path = directory().join("enrollment.json");
            vendetta_protocol_rt::write_private(&path, &serde_json::to_vec(&kept).unwrap())
                .unwrap();
            let mut asked = PickPlace {
                harness: "claude".into(),
                project_id: None,
                refused: Vec::new(),
            };
            let error = |asked: &PickPlace| {
                let picked = auto.pick(&registry, &router, None, asked);
                format!("{:#}", picked.unwrap_err())
            };
            assert_eq!(
                error(&asked),
                format!("harness_denied: No computer can start claude now. On hub: {NO_AGENTS}.")
            );
            assert!(NO_AGENTS.contains("[coordinator] agents = true"));
            assert_eq!(auto.turn.lock().unwrap().last, "", "it took no turn");
            asked.refused.push("hub".into());
            assert!(!error(&asked).contains("On hub"), "it said why itself");
            asked.refused.clear();
            registry.let_agents_here(true);
            assert!(error(&asked).contains("On hub: it is not linked"));
        });
    }

    #[test]
    fn a_harness_is_passed_over_only_where_it_is_told_not_to_start() {
        let state = tempfile::tempdir().unwrap();
        let auto = Auto::open(state.path().join("auto.json"), false).unwrap();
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
