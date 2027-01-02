//! Leases: which worker runs each job that must run once for all of them
//! (docs/coordinator.md, "Leases"). Grants live in `leases.json` with the
//! highest epoch each job reached, so an epoch only rises, restarts included.
//! Workers ask on a channel of their link (`lease_acquire`, `lease_renew`,
//! `lease_release`), and each link is told the grants whenever they change
//! (the `leases` line). Every write a lease guards carries its epoch, checked
//! by [`Leases::fence`]: a stale one is refused `lease_stale`.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use vendetta_protocol::rpc::coordinator::{LEASE_HANDOVER, LEASE_STALE, Lease, lease_expiry};
use vendetta_protocol_rt::write_private;

/// How long a grant lasts unless renewed.
pub fn ttl() -> Duration {
    vendetta_protocol::deadline("LEASE_TTL", Duration::from_secs(60))
}

/// How often a holder renews: three times a TTL.
pub fn renew_every() -> Duration {
    ttl() / 3
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    grants: Vec<Lease>,
    /// The last epoch each job was granted at, held or not.
    #[serde(default)]
    epochs: BTreeMap<String, u64>,
}

/// What the registry says of the workers when a lease is asked for.
#[derive(Clone, Debug, Default)]
pub struct Fleet {
    /// Workers linked now.
    pub linked: HashSet<String>,
    /// When each linked worker's link began.
    pub linked_since_ms: HashMap<String, i64>,
    /// When each unlinked worker's link ended, or the coordinator started,
    /// whichever is later.
    pub gone_since_ms: HashMap<String, i64>,
    /// The worker a job goes to first: the Master's.
    pub preferred: Option<String>,
    /// The worker on the coordinator's own computer, if any.
    pub local_worker: Option<String>,
    /// Lease jobs whose plugin table is enabled in `coordinator.toml`:
    /// they belong on `local_worker` whenever it is linked and wants them.
    pub local_jobs: HashSet<String>,
}

impl Fleet {
    /// The worker `job` belongs to first: `local_worker` when `job` is
    /// configured in `coordinator.toml`, else `preferred` (the Master's).
    fn preferred_for(&self, job: &str) -> Option<&str> {
        if self.local_jobs.contains(job)
            && let Some(local) = &self.local_worker
        {
            return Some(local.as_str());
        }
        self.preferred.as_deref()
    }

    /// The coordinator's local worker when `job` is configured in `coordinator.toml`.
    fn local_home(&self, job: &str) -> Option<&str> {
        self.local_jobs
            .contains(job)
            .then_some(self.local_worker.as_deref())
            .flatten()
    }
}

#[derive(Default)]
struct State {
    grants: BTreeMap<String, Lease>,
    epochs: BTreeMap<String, u64>,
    /// Who asked for each job, and when last: a worker that runs its plugin.
    wanted: BTreeMap<String, HashMap<String, i64>>,
}

pub struct Leases {
    path: PathBuf,
    state: Mutex<State>,
    /// Nothing is granted anew until a TTL after this, so holders renew first.
    started_ms: i64,
    ttl_ms: i64,
    /// Rises with every change of the grants, for links to tell their worker.
    version: AtomicU64,
}

impl Leases {
    pub fn open(path: PathBuf, started_ms: i64) -> Result<Self> {
        let file = vendetta_protocol_rt::load_json::<File>(&path, super::MAX_STATE)?;
        let mut state = State {
            epochs: file.epochs,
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
            started_ms,
            ttl_ms: ttl().as_millis() as i64,
            version: AtomicU64::new(1),
        })
    }

    fn save(&self, state: &State) -> Result<()> {
        let file = File {
            grants: state.grants.values().cloned().collect(),
            epochs: state.epochs.clone(),
        };
        write_private(&self.path, &serde_json::to_vec_pretty(&file)?)
    }

    fn changed(&self, state: &State) -> Result<()> {
        self.version.fetch_add(1, Ordering::AcqRel);
        self.save(state)
    }

    /// Rises whenever the grants change.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    /// Every grant.
    pub fn all(&self) -> Vec<Lease> {
        self.state
            .lock()
            .unwrap()
            .grants
            .values()
            .cloned()
            .collect()
    }

    /// The grants worker `id` holds.
    pub(crate) fn held_by(&self, id: &str) -> Vec<Lease> {
        let state = self.state.lock().unwrap();
        state
            .grants
            .values()
            .filter(|grant| grant.holder == id)
            .cloned()
            .collect()
    }

    /// `worker` asks for `job`'s lease: the grant, its own or the holder's.
    /// A grant with an empty `holder` means no worker holds it yet.
    /// Who holds `job` now, granting nothing: what a worker that may hold
    /// none (a made host's) is answered, so it stays on standby.
    pub fn holder(&self, job: &str) -> Result<Lease> {
        ensure!(lease_expiry(job).is_some(), "No lease job {job:?}");
        let state = self.state.lock().unwrap();
        Ok(state.grants.get(job).cloned().unwrap_or_else(|| Lease {
            job: job.to_owned(),
            holder: String::new(),
            epoch: state.epochs.get(job).copied().unwrap_or(0),
            expires_ms: 0,
        }))
    }

    pub fn acquire(&self, worker: &str, job: &str, fleet: &Fleet, now: i64) -> Result<Lease> {
        ensure!(lease_expiry(job).is_some(), "No lease job {job:?}");
        let mut state = self.state.lock().unwrap();
        state
            .wanted
            .entry(job.to_owned())
            .or_default()
            .insert(worker.to_owned(), now);
        let epoch = state.epochs.get(job).copied().unwrap_or(0);
        let none = |expires_ms| Lease {
            job: job.to_owned(),
            holder: String::new(),
            epoch,
            expires_ms,
        };
        if let Some(grant) = state.grants.get_mut(job) {
            if grant.holder == worker {
                // It asks again for what it holds: a renewal.
                grant.expires_ms = now + self.ttl_ms;
                let grant = grant.clone();
                self.save(&state)?;
                return Ok(grant);
            }
            if !self.free(grant, fleet, now) {
                return Ok(grant.clone());
            }
        }
        if now < self.started_ms + self.ttl_ms {
            // Just restarted: the holders it forgot get one TTL to renew.
            return Ok(state
                .grants
                .get(job)
                .cloned()
                .unwrap_or_else(|| none(self.started_ms + self.ttl_ms)));
        }
        // The job's preferred worker (the coordinator's local worker for a
        // coordinator.toml job, else the Master's) goes first while it is
        // linked and runs the plugin, and for a third of a TTL after it links,
        // so it can ask first.
        if let Some(preferred) = fleet.preferred_for(job)
            && preferred != worker
            && fleet.linked.contains(preferred)
            && (state
                .wanted
                .get(job)
                .and_then(|wanted| wanted.get(preferred))
                .is_some_and(|asked| now - asked < self.ttl_ms)
                || fleet
                    .linked_since_ms
                    .get(preferred)
                    .is_some_and(|since| now - since < self.ttl_ms / 3))
        {
            return Ok(state.grants.get(job).cloned().unwrap_or_else(|| none(0)));
        }
        let epoch = epoch + 1;
        let grant = Lease {
            job: job.to_owned(),
            holder: worker.to_owned(),
            epoch,
            expires_ms: now + self.ttl_ms,
        };
        state.epochs.insert(job.to_owned(), epoch);
        state.grants.insert(job.to_owned(), grant.clone());
        self.changed(&state)?;
        Ok(grant)
    }

    /// Whether `grant` may go to another worker: it expired, and its holder
    /// is linked (and let it lapse) or has been gone a TTL.
    fn free(&self, grant: &Lease, fleet: &Fleet, now: i64) -> bool {
        if grant.expires_ms > now {
            return false;
        }
        if fleet.linked.contains(&grant.holder) {
            return true;
        }
        let gone = fleet
            .gone_since_ms
            .get(&grant.holder)
            .copied()
            .unwrap_or(self.started_ms)
            .max(self.started_ms);
        now - gone >= self.ttl_ms
    }

    /// Refuses a write under `job`'s lease unless `holder` holds it at `epoch`.
    pub fn fence(&self, job: &str, holder: &str, epoch: u64) -> Result<()> {
        let state = self.state.lock().unwrap();
        Self::fenced(&state, job, holder, epoch).map(drop)
    }

    fn fenced<'a>(state: &'a State, job: &str, holder: &str, epoch: u64) -> Result<&'a Lease> {
        match state.grants.get(job) {
            Some(grant) if grant.holder == holder && grant.epoch == epoch => Ok(grant),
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

    /// The holder renews its grant: it lasts a TTL from now. A grant that
    /// lapsed but went to no one else renews too. When `job` belongs on the
    /// coordinator's local worker and that worker is linked and wants it, the
    /// renewal is refused `lease_handover` without extending `expires_ms` or
    /// dropping the grant yet: the holder stops its plugin first and releases
    /// once it has exited (or the old grant expires), so two never run at once.
    pub fn renew(
        &self,
        worker: &str,
        job: &str,
        epoch: u64,
        fleet: &Fleet,
        now: i64,
    ) -> Result<Lease> {
        let mut state = self.state.lock().unwrap();
        Self::fenced(&state, job, worker, epoch)?;
        if let Some(local) = fleet.local_home(job)
            && local != worker
            && fleet.linked.contains(local)
            && state
                .wanted
                .get(job)
                .and_then(|wanted| wanted.get(local))
                .is_some_and(|asked| now - asked < self.ttl_ms)
        {
            bail!("{LEASE_HANDOVER}: {job} belongs on the coordinator's worker");
        }
        state
            .wanted
            .entry(job.to_owned())
            .or_default()
            .insert(worker.to_owned(), now);
        let grant = state.grants.get_mut(job).expect("fenced");
        grant.expires_ms = now + self.ttl_ms;
        let grant = grant.clone();
        self.save(&state)?;
        Ok(grant)
    }

    /// The holder gives its grant up.
    pub fn release(&self, worker: &str, job: &str, epoch: u64) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        Self::fenced(&state, job, worker, epoch)?;
        state.grants.remove(job);
        if let Some(wanted) = state.wanted.get_mut(job) {
            wanted.remove(worker);
        }
        self.changed(&state)
    }

    /// A removed worker's grants end at once.
    pub(crate) fn drop_worker(&self, id: &str) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let before = state.grants.len();
        state.grants.retain(|_, grant| grant.holder != id);
        for wanted in state.wanted.values_mut() {
            wanted.remove(id);
        }
        if state.grants.len() != before {
            self.changed(&state)?;
        }
        Ok(())
    }
}

/// The fence a guarded call carries: the lease it writes under.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Guard {
    job: String,
    epoch: u64,
}

/// A linked worker's call on its link, as worker `id`: `lease_acquire`,
/// `lease_renew`, or `lease_release`. A write a lease guards carries
/// `lease: {job, epoch}`, and is refused `lease_stale` unless `id` holds
/// that job at that epoch, before it does anything.
pub fn serve(
    coordinator: &super::serve::Coordinator,
    id: &str,
    method: &str,
    mut params: serde_json::Value,
) -> Result<serde_json::Value> {
    use vendetta_protocol::rpc::coordinator::{LeaseAcquire, LeaseRelease, LeaseRenew};
    let now = super::now_ms();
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
    let fleet = || {
        let master = coordinator.master.resolve(&coordinator.registry);
        let mut fleet = coordinator
            .registry
            .fleet(master.as_ref().map(|master| master.id.as_str()));
        fleet.local_worker = super::local_worker(&coordinator.registry);
        fleet.local_jobs = coordinator.settings.worker_lease_jobs();
        fleet
    };
    Ok(match method {
        "lease_acquire" => {
            let LeaseAcquire { job } = serde_json::from_value(params)?;
            let serves_logins = super::proxies::HELD.contains(&job.as_str())
                && !coordinator.registry.is_owner_worker(id);
            if coordinator.registry.provisioned(id) || serves_logins {
                // A made host's worker holds no lease, and only the owner's
                // own serve the logins: it reads standby.
                return Ok(serde_json::to_value(leases.holder(&job)?)?);
            }
            serde_json::to_value(leases.acquire(id, &job, &fleet(), now)?)?
        }
        "lease_renew" => {
            let LeaseRenew { job, epoch } = serde_json::from_value(params)?;
            serde_json::to_value(leases.renew(id, &job, epoch, &fleet(), now)?)?
        }
        "lease_release" => {
            let LeaseRelease { job, epoch } = serde_json::from_value(params)?;
            leases.release(id, &job, epoch)?;
            serde_json::json!({})
        }
        // A write elsewhere, such as the Personal Hub's acknowledgement,
        // asks first: the fence above answered.
        "lease_fence" => serde_json::json!({}),
        _ => bail!(
            "Unknown method {method}: a coordinator's link serves lease_acquire, lease_renew, lease_release, and lease_fence"
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TTL: i64 = 60_000;
    const A: &str = "00112233aabbccdd";
    const B: &str = "ffeeddccbbaa9988";

    fn fleet(linked: &[&str], preferred: Option<&str>) -> Fleet {
        Fleet {
            linked: linked.iter().map(|id| (*id).to_owned()).collect(),
            linked_since_ms: HashMap::new(),
            gone_since_ms: HashMap::new(),
            preferred: preferred.map(str::to_owned),
            local_worker: None,
            local_jobs: HashSet::new(),
        }
    }

    fn open(dir: &std::path::Path, started: i64) -> Leases {
        Leases::open(dir.join("leases.json"), started).unwrap()
    }

    #[test]
    fn one_worker_holds_a_job_and_the_epoch_rises_with_each_grant() {
        let dir = tempfile::tempdir().unwrap();
        let leases = open(dir.path(), 0);
        let both = fleet(&[A, B], None);
        // Nothing is granted for a TTL after a start.
        let early = leases.acquire(A, "forges", &both, 10).unwrap();
        assert_eq!(early.holder, "");
        let now = TTL;
        let a = leases.acquire(A, "forges", &both, now).unwrap();
        assert_eq!((a.holder.as_str(), a.epoch), (A, 1));
        assert_eq!(leases.acquire(B, "forges", &both, now).unwrap().holder, A);
        assert!(leases.acquire(A, "schedules", &both, now).is_err());
        // Renewed, it stays; a renewal of another epoch or holder is stale.
        let renewed = leases.renew(A, "forges", 1, &both, now + 30_000).unwrap();
        assert_eq!(renewed.expires_ms, now + 30_000 + TTL);
        for (worker, epoch) in [(A, 2), (B, 1)] {
            let error = leases
                .renew(worker, "forges", epoch, &both, now)
                .unwrap_err();
            assert!(format!("{error:#}").starts_with(LEASE_STALE), "{error:#}");
        }
        assert!(leases.fence("forges", A, 1).is_ok());
        assert!(leases.fence("forges", A, 0).is_err());
        // Linked but lapsed, it goes to the next who asks, at a higher epoch.
        let later = now + 30_000 + TTL;
        let b = leases.acquire(B, "forges", &both, later).unwrap();
        assert_eq!((b.holder.as_str(), b.epoch), (B, 2));
        assert!(leases.fence("forges", A, 1).is_err());
        assert_eq!(leases.held_by(B), std::slice::from_ref(&b));
        leases.release(B, "forges", 2).unwrap();
        assert!(leases.all().is_empty());
        // The epoch survives a restart.
        let again = open(dir.path(), later);
        let c = again.acquire(A, "forges", &both, later + TTL).unwrap();
        assert_eq!(c.epoch, 3);
    }

    #[test]
    fn a_worker_that_holds_none_reads_the_holder_and_is_granted_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let leases = open(dir.path(), 0);
        assert_eq!(leases.holder("forges").unwrap().holder, "");
        let a = leases
            .acquire(A, "forges", &fleet(&[A], None), TTL)
            .unwrap();
        assert_eq!(leases.holder("forges").unwrap(), a);
        assert!(leases.holder("nothing").is_err());
        assert!(leases.held_by(B).is_empty());
    }

    #[test]
    fn a_gone_holders_job_moves_only_after_a_ttl_and_a_restart_waits_for_renewals() {
        let dir = tempfile::tempdir().unwrap();
        let leases = open(dir.path(), 0);
        let now = TTL;
        leases
            .acquire(A, "chat:telegram:1", &fleet(&[A, B], None), now)
            .unwrap();
        // A's link ended just as its grant lapsed: B waits a TTL from the end.
        let mut gone = fleet(&[B], None);
        gone.gone_since_ms.insert(A.into(), now + TTL - 1);
        let held = leases
            .acquire(B, "chat:telegram:1", &gone, now + TTL)
            .unwrap();
        assert_eq!(held.holder, A);
        let moved = leases
            .acquire(B, "chat:telegram:1", &gone, now + 2 * TTL)
            .unwrap();
        assert_eq!((moved.holder.as_str(), moved.epoch), (B, 2));
        // Restarted, the coordinator lets the holder renew before anyone else.
        let restart = now + 2 * TTL + 5;
        let again = open(dir.path(), restart);
        let only_a = fleet(&[A], None);
        let quiet = again
            .acquire(A, "chat:telegram:1", &only_a, restart + 10)
            .unwrap();
        assert_eq!(quiet.holder, B);
        again
            .renew(B, "chat:telegram:1", 2, &only_a, restart + 20)
            .unwrap();
        let after = again
            .acquire(A, "chat:telegram:1", &only_a, restart + TTL + 1)
            .unwrap();
        assert_eq!(after.holder, B);
        again.drop_worker(B).unwrap();
        assert!(again.held_by(B).is_empty());
    }

    #[test]
    fn the_masters_worker_goes_first_while_it_runs_the_plugin() {
        let dir = tempfile::tempdir().unwrap();
        let leases = open(dir.path(), 0);
        let now = TTL;
        let both = fleet(&[A, B], Some(A));
        // A has not asked: B gets it.
        assert_eq!(leases.acquire(B, "forges", &both, now).unwrap().holder, B);
        // A asks for another job first; B then waits for it.
        assert_eq!(
            leases
                .acquire(A, "personal-hub", &both, now)
                .unwrap()
                .holder,
            A
        );
        assert_eq!(
            leases
                .acquire(B, "personal-hub", &both, now)
                .unwrap()
                .holder,
            A
        );
        leases.release(A, "personal-hub", 1).unwrap();
        leases.acquire(A, "personal-hub", &both, now + 1).unwrap();
        // Just linked, A has not asked yet: B waits a third of a TTL for it.
        let job = "chat:discord:9";
        let mut fresh = fleet(&[A, B], Some(A));
        fresh.linked_since_ms.insert(A.into(), now);
        assert_eq!(leases.acquire(B, job, &fresh, now + 10).unwrap().holder, "");
        let b = leases.acquire(B, job, &fresh, now + TTL / 3).unwrap();
        assert_eq!(b.holder, B);
        // A waits on B's forges; once B lets go, B gets it back only while A is unlinked.
        assert_eq!(leases.acquire(A, "forges", &both, now).unwrap().holder, B);
        leases.release(B, "forges", 1).unwrap();
        assert_eq!(leases.acquire(B, "forges", &both, now).unwrap().holder, "");
        let mut unlinked = fleet(&[B], Some(A));
        unlinked.gone_since_ms.insert(A.into(), now);
        let b = leases.acquire(B, "forges", &unlinked, now).unwrap();
        assert_eq!((b.holder.as_str(), b.epoch), (B, 2));
    }

    #[test]
    fn a_coordinator_toml_job_hands_over_to_the_local_worker_only_after_release_or_expiry() {
        let dir = tempfile::tempdir().unwrap();
        let leases = open(dir.path(), 0);
        let now = TTL;
        // B (the Master's worker) acquires `forges` while local worker A is away.
        let mut away = fleet(&[B], Some(B));
        away.local_worker = Some(A.into());
        away.local_jobs.insert("forges".into());
        let b = leases.acquire(B, "forges", &away, now).unwrap();
        assert_eq!((b.holder.as_str(), b.epoch), (B, 1));

        // Local worker A links and asks for `forges`: still held by B while B's grant is live.
        let mut both = fleet(&[A, B], Some(B));
        both.local_worker = Some(A.into());
        both.local_jobs.insert("forges".into());
        let wait = leases.acquire(A, "forges", &both, now + 10_000).unwrap();
        assert_eq!((wait.holder.as_str(), wait.epoch), (B, 1));

        // At B's next renewal, it is refused `lease_handover` without extending or dropping the grant.
        let err = leases
            .renew(B, "forges", 1, &both, now + 20_000)
            .unwrap_err();
        assert!(format!("{err:#}").starts_with(LEASE_HANDOVER), "{err:#}");
        // While B is still stopping its plugin, A STILL does not get it (never two at once!).
        let still_b = leases.acquire(A, "forges", &both, now + 25_000).unwrap();
        assert_eq!((still_b.holder.as_str(), still_b.epoch), (B, 1));

        // Once B releases after its plugin exits, A gets epoch 2, and B cannot steal it back.
        leases.release(B, "forges", 1).unwrap();
        assert_eq!(
            leases
                .acquire(B, "forges", &both, now + 26_000)
                .unwrap()
                .holder,
            ""
        );
        let a = leases.acquire(A, "forges", &both, now + 26_000).unwrap();
        assert_eq!((a.holder.as_str(), a.epoch), (A, 2));
        // A renews cleanly with no back-and-forth.
        assert_eq!(
            leases
                .renew(A, "forges", 2, &both, now + 46_000)
                .unwrap()
                .holder,
            A
        );

        // If a holder never releases after handover refusal, the old grant expires at its original TTL.
        let mut gone = fleet(&[B], Some(B));
        gone.local_worker = Some(A.into());
        gone.local_jobs.insert("forges".into());
        gone.gone_since_ms.insert(A.into(), now + 50_000);
        let b2 = leases
            .acquire(B, "forges", &gone, now + 50_000 + TTL)
            .unwrap();
        assert_eq!((b2.holder.as_str(), b2.epoch), (B, 3));
        let back_at = now + 50_000 + TTL + 10_000;
        assert_eq!(
            leases.acquire(A, "forges", &both, back_at).unwrap().holder,
            B
        );
        assert!(
            leases
                .renew(B, "forges", 3, &both, back_at + 10_000)
                .is_err()
        );
        // Still held by B before expiry, then goes to A at epoch 4 once original grant expires.
        assert_eq!(
            leases
                .acquire(A, "forges", &both, b2.expires_ms - 1)
                .unwrap()
                .holder,
            B
        );
        let a2 = leases.acquire(A, "forges", &both, b2.expires_ms).unwrap();
        assert_eq!((a2.holder.as_str(), a2.epoch), (A, 4));
    }
}
