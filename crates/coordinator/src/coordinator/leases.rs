//! Grants: which worker runs each job that runs once for all of them
//! (docs/coordinator.md, "Jobs that run once"). Each worker says on its link
//! every TTL/6 what it holds and wants (`leases_sync`), and [`who_runs`]
//! decides. Grants live in `leases.json` with the highest epoch each job
//! reached, so an epoch only rises, restarts included; a renewal writes
//! nothing. Every write a grant guards carries its epoch, checked by
//! [`Leases::fence`]: a stale one is refused `lease_stale`.

use super::who_runs::{Asked, Computer, Decision, Holds, Question};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use vendetta_base::settings::placement::Rule;
use vendetta_protocol::rpc::coordinator::{
    CannotRun, JobAnswer, LEASE_STALE, Lacks, Lease, LeasesSync, LeasesSynced, LibraryClaim,
    PluginRun, PluginRunsReply, job_plugin, valid_job,
};
use vendetta_protocol_rt::{boot_now, write_private};

/// How long a grant lasts unless renewed.
pub fn ttl() -> Duration {
    vendetta_protocol::deadline("LEASE_TTL", Duration::from_secs(60))
}

/// How often a worker says what it holds and wants.
pub fn sync_every() -> Duration {
    ttl() / 6
}

/// How long a computer the rules prefer is back before a job returns to it.
fn steady() -> Duration {
    vendetta_protocol::timer("LEASE_STEADY", Duration::from_secs(180))
}

/// The most jobs one call names.
const MAX_JOBS: usize = 256;

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    grants: Vec<Lease>,
    /// The last epoch each job was granted at, held or not.
    #[serde(default)]
    epochs: BTreeMap<String, u64>,
    /// The fleet's library, as a holder of its job last said it.
    #[serde(default)]
    library: Option<LibraryClaim>,
    /// The computer the owner named: until the owner names another, no other gets the
    /// library's job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    named: Option<String>,
}

/// What decides a grant, as it is now.
pub struct Facts<'a> {
    /// Every enrolled worker.
    pub fleet: Vec<Computer>,
    pub rules: &'a [Rule],
}

#[derive(Default)]
struct State {
    grants: BTreeMap<String, Lease>,
    epochs: BTreeMap<String, u64>,
    /// When each grant's holder was last heard to hold it.
    heard: HashMap<String, Duration>,
    /// What each worker last said of a job it would run.
    asked: HashMap<String, HashMap<String, Asked>>,
    library: Option<LibraryClaim>,
    named: Option<String>,
    /// The revision each worker asking for the library's job last had, and when.
    claims: HashMap<String, (u64, Duration)>,
}

impl State {
    /// Whether `worker`, having `claim`, may have the library's job: only with
    /// the fleet's library, not behind what a holder last said of it, so that
    /// it is never lost or replaced by an older one. While the fleet has none,
    /// any worker, but one without a library waits for one that has its own.
    fn may_keep(
        &mut self,
        worker: &str,
        claim: &LibraryClaim,
        now: Duration,
        ttl: Duration,
    ) -> bool {
        self.claims.insert(worker.to_owned(), (claim.revision, now));
        if self.named.as_ref().is_some_and(|named| named != worker) {
            return false;
        }
        match &self.library {
            Some(library) => claim.id == library.id && claim.revision >= library.revision,
            None => {
                self.named.is_some()
                    || claim.revision > 0
                    || !(self.claims.values())
                        .any(|(revision, at)| *revision > 0 && now.saturating_sub(*at) < ttl)
            }
        }
    }

    /// The holder's library is the fleet's from now. Whether that says more
    /// than before.
    fn library_is(&mut self, claim: LibraryClaim) -> bool {
        let newer = !claim.id.is_empty()
            && claim.revision > 0
            && self
                .library
                .as_ref()
                .is_none_or(|library| library.id == claim.id && library.revision < claim.revision);
        if newer {
            self.library = Some(claim);
        }
        newer
    }
}

pub struct Leases {
    path: PathBuf,
    state: Mutex<State>,
    /// When this coordinator started: nothing is granted anew until a TTL after, so holders
    /// renew first.
    started: Duration,
    ttl: Duration,
    /// Rises with every change of the grants, for links to tell their worker.
    version: AtomicU64,
}

impl Leases {
    pub fn open(path: PathBuf, started: Duration) -> Result<Self> {
        let file = vendetta_protocol_rt::load_json::<File>(&path, super::MAX_STATE)?;
        let mut state = State {
            epochs: file.epochs,
            library: file.library,
            named: file.named,
            ..State::default()
        };
        for grant in file.grants {
            let epoch = state.epochs.entry(grant.job.clone()).or_default();
            *epoch = (*epoch).max(grant.epoch);
            state.grants.insert(grant.job.clone(), grant);
        }
        Ok(Self {
            path,
            state: Mutex::new(state),
            started,
            ttl: ttl(),
            version: AtomicU64::new(1),
        })
    }

    fn changed(&self, state: &State) -> Result<()> {
        self.version.fetch_add(1, Ordering::AcqRel);
        let file = File {
            grants: state.grants.values().cloned().collect(),
            epochs: state.epochs.clone(),
            library: state.library.clone(),
            named: state.named.clone(),
        };
        write_private(&self.path, &serde_json::to_vec_pretty(&file)?)
    }

    /// Rises whenever the grants change.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    /// The library of computer `worker` is the fleet's from now, whatever its id and
    /// revision. Another's live grant is not renewed, and runs out.
    pub fn library_to(&self, worker: &str) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        state.library = None;
        state.named = Some(worker.to_owned());
        self.changed(&state)
    }

    /// Every grant.
    pub fn all(&self) -> Vec<Lease> {
        let state = self.state.lock().unwrap();
        state.grants.values().cloned().collect()
    }

    /// The grants worker `id` holds.
    pub(crate) fn held_by(&self, id: &str) -> Vec<Lease> {
        let mut grants = self.all();
        grants.retain(|grant| grant.holder == id);
        grants
    }

    /// The worker whose grant of `plugin`'s job has not run out.
    pub(crate) fn holder_of(&self, plugin: &str) -> Option<String> {
        let state = self.state.lock().unwrap();
        let now = boot_now();
        state
            .grants
            .values()
            .find(|grant| {
                job_plugin(&grant.job) == Some(plugin)
                    && now < self.heard(&state, &grant.job) + self.ttl
            })
            .map(|grant| grant.holder.clone())
    }

    /// When `job`'s holder was last heard of: a coordinator that just started counts from then.
    fn heard(&self, state: &State, job: &str) -> Duration {
        state.heard.get(job).copied().unwrap_or(self.started)
    }

    /// Renews what `worker` says it holds and grants what of the rest is its to run.
    pub fn sync(
        &self,
        worker: &str,
        said: LeasesSync,
        facts: &Facts,
        now: Duration,
        now_ms: i64,
    ) -> Result<LeasesSynced> {
        ensure!(
            said.held.len() + said.wants.len() <= MAX_JOBS,
            "leases_sync names at most {MAX_JOBS} jobs"
        );
        let made = (facts.fleet.iter()).any(|computer| computer.id == worker && computer.made);
        let expires_ms = now_ms + self.ttl.as_millis() as i64;
        let mut state = self.state.lock().unwrap();
        let held = (said.held.into_iter()).map(|held| (held.job, Ok(held.epoch), held.library));
        let wants =
            (said.wants.into_iter()).map(|wanted| (wanted.job, Err(wanted.lacks), wanted.library));
        let all: Vec<_> = held.chain(wants).collect();
        let mut jobs = Vec::new();
        let mut granted = false;
        for (job, mut says, claim) in all {
            ensure!(valid_job(&job), "No job {job:?}");
            let library = super::who_runs::keeps_library(&job);
            let claim = claim.filter(|_| library).unwrap_or_default();
            // One whose library is not the fleet's runs it no more, and is
            // granted none.
            let older = library
                && !made
                && !matches!(says, Err(Some(_)))
                && !state.may_keep(worker, &claim, now, self.ttl);
            if let (true, Err(lacks)) = (older, &mut says) {
                let name = (facts.fleet.iter())
                    .find(|computer| computer.id == worker)
                    .map_or(worker, |computer| &computer.place.name);
                let mut why = "its library is not the fleet's".to_owned();
                // Naming a computer whose library is empty would empty the fleet's skills.
                if claim.revision > 0 && !claim.id.is_empty() {
                    why += &format!(" (`vendetta coordinator library {name}` makes it so)");
                }
                *lacks = Some(Lacks::NotSetUp(why));
            }
            // Whether it holds the grant it says it does.
            let renews = !older
                && matches!(says, Ok(epoch) if state
                .grants
                .get(&job)
                .is_some_and(|grant| grant.holder == worker && grant.epoch == epoch));
            if renews {
                state.heard.insert(job.clone(), now);
                let grant = state.grants.get_mut(&job).expect("renewed");
                grant.expires_ms = expires_ms;
                granted |= library && state.library_is(claim.clone());
            }
            let lacks = says.as_ref().err().cloned().flatten();
            let wanted = says.is_err();
            if !made && (renews || wanted) {
                let asked = state.asked.entry(job.clone()).or_default();
                let since = asked
                    .get(worker)
                    .filter(|last| {
                        now.saturating_sub(last.at) < self.ttl
                            && last.lacks.is_none() == lacks.is_none()
                    })
                    .map_or(now, |last| last.since);
                asked.insert(
                    worker.to_owned(),
                    Asked {
                        at: now,
                        since,
                        lacks: lacks.clone(),
                    },
                );
            }
            let grant = state.grants.get(&job).cloned();
            let heard = self.heard(&state, &job);
            let nobody = HashMap::new();
            let decided = Question {
                job: &job,
                rules: facts.rules,
                fleet: &facts.fleet,
                asked: state.asked.get(&job).unwrap_or(&nobody),
                holds: grant.as_ref().map(|grant| Holds {
                    id: &grant.holder,
                    heard,
                }),
                named: state.named.as_deref(),
                started: self.started,
                now,
                ttl: self.ttl,
                steady: steady(),
            }
            .decide(Some(worker));
            let epoch = state.epochs.get(&job).copied().unwrap_or(0);
            // A want of the recorded holder means it restarted or lost the answer: a new
            // epoch, never a release.
            let gets = wanted
                && lacks.is_none()
                && !decided.hand_over
                && decided.holder.as_deref() == Some(worker);
            let answer = if gets {
                let grant = Lease {
                    job: job.clone(),
                    holder: worker.to_owned(),
                    epoch: epoch + 1,
                    expires_ms,
                };
                state.epochs.insert(job.clone(), grant.epoch);
                state.heard.insert(job.clone(), now);
                state.grants.insert(job.clone(), grant.clone());
                if library {
                    state.library_is(claim);
                }
                granted = true;
                JobAnswer {
                    lease: grant,
                    hand_over: false,
                }
            } else {
                let lease = grant
                    .filter(|grant| {
                        renews
                            || (grant.holder != worker
                                && decided.holder.as_deref() == Some(&grant.holder))
                    })
                    .unwrap_or_else(|| Lease {
                        job: job.clone(),
                        holder: String::new(),
                        epoch,
                        expires_ms: 0,
                    });
                JobAnswer {
                    lease,
                    hand_over: renews && decided.hand_over,
                }
            };
            jobs.push(answer);
        }
        if granted {
            self.changed(&state)?;
        }
        Ok(LeasesSynced { jobs })
    }

    /// The decision for every plugin's job it knows: granted or asked for.
    fn decisions(&self, facts: &Facts, now: Duration) -> Vec<(String, Decision)> {
        let state = self.state.lock().unwrap();
        let jobs: BTreeSet<&String> = state.grants.keys().chain(state.asked.keys()).collect();
        let nobody = HashMap::new();
        jobs.into_iter()
            .filter(|job| job_plugin(job).is_some())
            .map(|job| {
                let decided = Question {
                    job,
                    rules: facts.rules,
                    fleet: &facts.fleet,
                    asked: state.asked.get(job).unwrap_or(&nobody),
                    holds: state.grants.get(job).map(|grant| Holds {
                        id: &grant.holder,
                        heard: self.heard(&state, job),
                    }),
                    named: state.named.as_deref(),
                    started: self.started,
                    now,
                    ttl: self.ttl,
                    steady: steady(),
                }
                .decide(None);
                (job.clone(), decided)
            })
            .collect()
    }

    /// [`Self::decisions`] by the computers' names, as `plugin_runs` answers. A host
    /// another worker made is never granted anything, and is left out.
    pub fn runs(&self, facts: &Facts, now: Duration) -> Vec<PluginRun> {
        let named = |id: &str| {
            let computer = facts.fleet.iter().find(|computer| computer.id == id)?;
            (!computer.made).then(|| computer.place.name.clone())
        };
        let runs = self
            .decisions(facts, now)
            .into_iter()
            .map(|(job, decided)| {
                let plugin = job_plugin(&job).unwrap_or_default().to_owned();
                let mut cannot: Vec<CannotRun> = decided
                    .others
                    .iter()
                    .filter_map(|(id, why)| {
                        Some(CannotRun {
                            computer: named(id)?,
                            why: why.clone()?,
                        })
                    })
                    .collect();
                cannot.sort_by(|a, b| a.computer.cmp(&b.computer));
                PluginRun {
                    plugin,
                    job,
                    runs_on: decided.holder.as_deref().and_then(named),
                    next: decided.next.as_deref().and_then(named),
                    cannot,
                }
            });
        runs.collect()
    }

    /// Refuses a write under `job`'s grant unless `holder` holds it at `epoch`.
    pub fn fence(&self, job: &str, holder: &str, epoch: u64) -> Result<()> {
        Self::fenced(&self.state.lock().unwrap(), job, holder, epoch)
    }

    fn fenced(state: &State, job: &str, holder: &str, epoch: u64) -> Result<()> {
        match state.grants.get(job) {
            Some(grant) if grant.holder == holder && grant.epoch == epoch => Ok(()),
            Some(grant) => bail!(
                "{LEASE_STALE}: {job} is at epoch {} held by {}, not {epoch}",
                grant.epoch,
                if grant.holder == holder {
                    "this worker"
                } else {
                    "another worker"
                }
            ),
            None => bail!("{LEASE_STALE}: no worker holds {job}"),
        }
    }

    /// The holder gives its grant up, its process having ended.
    pub fn release(&self, worker: &str, job: &str, epoch: u64) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        Self::fenced(&state, job, worker, epoch)?;
        state.grants.remove(job);
        state.heard.remove(job);
        if let Some(asked) = state.asked.get_mut(job) {
            asked.remove(worker);
        }
        self.changed(&state)
    }

    /// A removed worker asks no more. Its grants run out by themselves: it may still run
    /// what it held.
    pub(crate) fn drop_worker(&self, id: &str) {
        let mut state = self.state.lock().unwrap();
        for asked in state.asked.values_mut() {
            asked.remove(id);
        }
    }
}

/// The fence a guarded call carries: the grant it writes under.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Guard {
    job: String,
    epoch: u64,
}

/// `plugin_runs`, as the fleet is now.
pub(super) fn runs(coordinator: &super::serve::Coordinator) -> PluginRunsReply {
    with_facts(coordinator, |facts| PluginRunsReply {
        away: false,
        jobs: coordinator.leases.runs(facts, boot_now()),
    })
}

fn with_facts<T>(coordinator: &super::serve::Coordinator, f: impl FnOnce(&Facts) -> T) -> T {
    let master = coordinator.master.resolve(&coordinator.registry);
    let rules = coordinator.settings.held().placement;
    f(&Facts {
        fleet: coordinator
            .registry
            .computers(master.as_ref().map(|master| master.id.as_str())),
        rules: &rules,
    })
}

/// A linked worker's call on its link, as worker `id`: `leases_sync`,
/// `lease_release`, or `lease_fence`. A write a grant guards carries
/// `lease: {job, epoch}`, and is refused `lease_stale` unless `id` holds
/// that job at that epoch, before it does anything.
pub fn serve(
    coordinator: &super::serve::Coordinator,
    id: &str,
    method: &str,
    mut params: serde_json::Value,
) -> Result<serde_json::Value> {
    use vendetta_protocol::rpc::coordinator::LeaseRelease;
    let leases = &coordinator.leases;
    let guard = params
        .as_object_mut()
        .and_then(|params| params.remove("lease"));
    ensure!(
        guard.is_some() || method != "lease_fence",
        "lease_fence carries lease: {{job, epoch}}"
    );
    if let Some(guard) = guard {
        let Guard { job, epoch } = serde_json::from_value(guard).context("lease")?;
        leases.fence(&job, id, epoch)?;
    }
    Ok(match method {
        "leases_sync" => {
            let said: LeasesSync = serde_json::from_value(params)?;
            let synced = with_facts(coordinator, |facts| {
                leases.sync(id, said, facts, boot_now(), super::now_ms())
            })?;
            serde_json::to_value(synced)?
        }
        "lease_release" => {
            let LeaseRelease { job, epoch } = serde_json::from_value(params)?;
            leases.release(id, &job, epoch)?;
            serde_json::json!({})
        }
        // A write elsewhere, such as the Personal Hub's acknowledgement,
        // asks first: the fence above answered.
        "lease_fence" => serde_json::json!({}),
        // A worker too old to ask for jobs: stale, so it stops what it holds.
        "lease_acquire" | "lease_renew" => {
            bail!("{LEASE_STALE}: update this computer to run plugins that run once")
        }
        _ => bail!(
            "Unknown method {method}: a coordinator's link serves leases_sync, lease_release, and lease_fence"
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_base::placement::Place;
    use vendetta_base::settings::placement::{Kind, Os};
    use vendetta_protocol::rpc::coordinator::{HeldJob, WantedJob};

    const A: &str = "00112233aabbccdd";
    const B: &str = "ffeeddccbbaa9988";

    fn facts() -> Facts<'static> {
        let computer = |(index, id): (usize, &str)| Computer {
            id: id.into(),
            place: Place {
                name: id.into(),
                worker: id.into(),
                os: Os::Linux,
                tags: Vec::new(),
                kind: Kind::Host,
            },
            made: false,
            old: false,
            master: index == 0,
            enrolled_ms: index as i64,
            link: super::super::who_runs::Linked::Since(Duration::ZERO),
        };
        Facts {
            fleet: [A, B].into_iter().enumerate().map(computer).collect(),
            rules: &[],
        }
    }

    fn sync(leases: &Leases, worker: &str, held: Option<u64>, now: Duration) -> (String, u64) {
        let job = "forges".to_owned();
        let said = match held {
            Some(epoch) => LeasesSync {
                held: vec![HeldJob {
                    job,
                    epoch,
                    library: None,
                }],
                wants: Vec::new(),
            },
            None => LeasesSync {
                held: Vec::new(),
                wants: vec![WantedJob {
                    job,
                    lacks: None,
                    library: None,
                }],
            },
        };
        let answer = leases.sync(worker, said, &facts(), now, 0).unwrap();
        let lease = &answer.jobs[0].lease;
        (lease.holder.clone(), lease.epoch)
    }

    #[test]
    fn a_grant_is_renewed_moves_only_a_ttl_after_and_keeps_its_epochs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("leases.json");
        let ttl = ttl();
        let leases = Leases::open(path.clone(), Duration::ZERO).unwrap();
        assert_eq!(sync(&leases, A, None, ttl), (A.into(), 1));
        assert_eq!(sync(&leases, B, None, ttl), (A.into(), 1));
        assert!(leases.fence("forges", A, 1).is_ok());
        assert!(leases.fence("forges", A, 0).is_err());
        // A renewal writes nothing.
        let written = std::fs::read(&path).unwrap();
        assert_eq!(sync(&leases, A, Some(1), ttl * 3 / 2), (A.into(), 1));
        assert_eq!(std::fs::read(&path).unwrap(), written);
        assert_eq!(sync(&leases, B, None, ttl * 2), (A.into(), 1));
        // It wants what it is recorded to hold: it restarted.
        assert_eq!(sync(&leases, A, None, ttl * 2), (A.into(), 2));
        // Removed, its grant lapses by itself.
        leases.drop_worker(A);
        assert_eq!(sync(&leases, B, None, ttl * 5 / 2), (A.into(), 2));
        assert_eq!(sync(&leases, B, None, ttl * 3), (B.into(), 3));
        assert_eq!(sync(&leases, A, Some(2), ttl * 3), (B.into(), 3));
        // Restarted, the coordinator counts from then, and the epochs stay.
        let again = Leases::open(path, ttl * 10).unwrap();
        assert_eq!(sync(&again, A, None, ttl * 10), (B.into(), 3));
        again.release(B, "forges", 3).unwrap();
        assert_eq!(sync(&again, A, None, ttl * 10), (String::new(), 3));
        assert_eq!(sync(&again, A, None, ttl * 11), (A.into(), 4));
    }

    /// The fleet's library is never lost to an older or another one.
    #[test]
    fn only_the_fleets_library_has_the_grant() {
        let claim = |id: &str, revision: u64| LibraryClaim {
            id: id.into(),
            revision,
        };
        let (ttl, now) = (ttl(), ttl());
        let mut state = State::default();
        // With no library yet, one that has its own goes before one without.
        assert!(state.may_keep(B, &claim("", 0), now, ttl));
        assert!(state.may_keep(A, &claim("one", 3), now, ttl));
        assert!(!state.may_keep(B, &claim("", 0), now, ttl));
        assert!(state.library_is(claim("one", 3)));
        for (kept, may) in [
            (claim("one", 3), true),
            (claim("one", 4), true),
            (claim("one", 2), false),
            (claim("two", 9), false),
            (claim("", 0), false),
        ] {
            assert_eq!(state.may_keep(B, &kept, now, ttl), may, "{kept:?}");
        }
        // Only forward.
        assert!(state.library_is(claim("one", 5)));
        assert!(!state.library_is(claim("one", 4)));
        assert!(!state.library_is(claim("two", 9)));
        assert!(!state.may_keep(A, &claim("one", 4), now, ttl));
    }

    /// The owner names whose library is the fleet's: that one alone, whatever it has, even
    /// none, until it says one with entries; and it is saved at once.
    #[test]
    fn the_owner_names_whose_library_is_the_fleets() {
        let claim = |id: &str, revision: u64| LibraryClaim {
            id: id.into(),
            revision,
        };
        let (ttl, now) = (ttl(), ttl());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("leases.json");
        let leases = Leases::open(path.clone(), now).unwrap();
        assert!(leases.state.lock().unwrap().library_is(claim("one", 9)));
        leases.library_to(B).unwrap();
        let leases = Leases::open(path, now).unwrap();
        let mut state = leases.state.lock().unwrap();
        for kept in [claim("", 0), claim("one", 38), claim("two", 1)] {
            assert!(state.may_keep(B, &kept, now, ttl), "{kept:?}");
            assert!(!state.may_keep(A, &claim("one", 9), now, ttl));
        }
        assert!(!state.library_is(claim("", 0)), "an empty one is no record");
        assert!(!state.may_keep(A, &claim("one", 9), now, ttl));
        assert!(state.library_is(claim("one", 38)));
        // Another computer stays out with the same library at a higher revision, and the
        // named one with an older or another one, after a restart of the coordinator too.
        leases.changed(&state).unwrap();
        drop(state);
        let leases = Leases::open(leases.path.clone(), now).unwrap();
        let mut state = leases.state.lock().unwrap();
        assert!(!state.may_keep(A, &claim("one", 40), now, ttl));
        assert!(state.may_keep(B, &claim("one", 38), now, ttl));
        for older in [claim("one", 37), claim("two", 38), claim("", 0)] {
            assert!(!state.may_keep(B, &older, now, ttl), "{older:?}");
        }
    }
}
