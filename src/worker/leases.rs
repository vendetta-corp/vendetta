//! The grants this worker has from its coordinator (docs/coordinator.md, "Jobs that run once").
//! A plugin that runs once for the fleet runs only while its job is granted here, and a synced
//! credential is refreshed under one ([`gate`]). The link (`src/worker/coordinator.rs`) says in one
//! call every TTL/6 what is held and wanted, and releases a job once no process of it runs.
//! With no coordinator every gate is open.
//!
//! A grant ends for this worker a sixth of a TTL before the coordinator may give it to
//! another, by the time the renewing call was sent and a clock that counts sleep. A plugin
//! still running then is killed a fifteenth of a TTL later, which leaves a tenth for a slow
//! computer to be late by. While the
//! coordinator is out of reach, a plugin's grant also runs on from each check that found the
//! internet ([`super::internet`]), if it had not run out by then. A coordinator that refuses
//! this worker was reached: the internet counts for nothing until it links again.

use super::internet;
use super::plugin_state;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
    time::{Duration, Instant},
};
use vendetta_coordinator::coordinator::leases::{sync_every, ttl};
use vendetta_protocol::{
    Frame,
    rpc::coordinator::{
        HeldJob, LEASE_STALE, LEASES_PROTOCOL, Lacks, Lease, LeasesSync, LeasesSynced,
        LibraryClaim, WantedJob, job_plugin,
    },
};
use vendetta_protocol_rt::boot_now;

/// A job nothing asked about this long is let go.
const UNWANTED: Duration = Duration::from_secs(3);

/// How often a missing program is looked for again: as often as a supervisor retries one
/// that keeps failing.
const PROGRAM_LOOK: Duration = Duration::from_secs(60);

/// How long a grant holds here from what last renewed it.
fn span() -> Duration {
    ttl() * 5 / 6
}

/// How long past [`span`] a process told to end has before it is killed. What is left of the
/// TTL then, a tenth, is how late this computer may be with it.
fn grace() -> Duration {
    ttl() / 15
}

struct Held {
    lease: Lease,
    /// When this worker stops using it, by [`boot_now`].
    until: Duration,
    /// When the last answered sync alone would have it stop.
    synced: Duration,
    /// It is to run elsewhere: stopped, then released.
    hand_over: bool,
    /// Another has it, or nobody: kept only while a process of it still runs.
    lost: bool,
}

impl Held {
    fn current(&self, now: Duration) -> bool {
        !self.lost && now < self.until
    }
}

enum Call {
    /// Sent at, by [`boot_now`].
    Sync(Duration),
    Release,
}

#[derive(Default)]
struct State {
    /// This worker's id, while it has a coordinator.
    me: Option<String>,
    /// The link speaks [`LEASES_PROTOCOL`].
    can: bool,
    /// A link is up.
    linked: bool,
    /// The coordinator refused this worker, and has not taken it since.
    refused: bool,
    /// Jobs asked about, and when last.
    wanted: BTreeMap<String, Instant>,
    /// What the config says this computer lacks for a job.
    found: BTreeMap<String, Lacks>,
    /// The programs of jobs that are not installed, and when they were last looked for.
    absent: BTreeMap<String, String>,
    looked: Option<Instant>,
    /// Jobs whose plugin does not start here, until when.
    failed: BTreeMap<String, Instant>,
    held: BTreeMap<String, Held>,
    /// Processes of each job that have not ended.
    running: BTreeMap<String, usize>,
    /// Plugins that need no grant which a rule keeps off this computer.
    barred: BTreeSet<String>,
    /// The call in flight: one at a time.
    call: Option<(u64, Call)>,
    sent: Option<Instant>,
    /// Something changed: the next call goes now.
    soon: bool,
    /// What is held, or who holds what, changed since the link last looked.
    changed: bool,
    /// Every grant as the coordinator last said: job, holder, epoch.
    grants: Vec<(String, String, u64)>,
    next: u64,
}

impl State {
    fn running(&self, job: &str) -> bool {
        self.running.get(job).is_some_and(|count| *count > 0)
    }

    fn lacking(&self, job: &str) -> Option<Lacks> {
        if self.failed.contains_key(job) {
            return Some(Lacks::NotSetUp("it did not start".into()));
        }
        if self.absent.contains_key(job) {
            let says = "its program is not installed".into();
            return Some(Lacks::MissingProgram(says));
        }
        self.found.get(job).cloned().or_else(|| {
            let missing = super::plugin_keys::missing(job_plugin(job)?)?;
            Some(Lacks::MissingKey(missing.brief()))
        })
    }

    /// `job`'s grant, while it may start or go on here.
    fn usable(&self, job: &str) -> Option<&Held> {
        let held = self.held.get(job)?;
        let usable = held.current(boot_now()) && !held.hand_over && self.lacking(job).is_none();
        usable.then_some(held)
    }

    /// Whether the coordinator is out of reach, for a grant to run on with the internet.
    fn alone(&self) -> bool {
        !self.linked && !self.refused
    }

    /// Whether a plugin's grant `held` under `job` runs on with the internet.
    fn runs_on(job: &str, held: &Held, now: Duration) -> bool {
        job_plugin(job).is_some() && !held.hand_over && held.current(now)
    }

    /// Looks for the internet while the coordinator is out of reach and a plugin's grant is
    /// held.
    fn look(&self) {
        let now = boot_now();
        let mut held = self.held.iter();
        let wanted = self.alone() && held.any(|(job, held)| Self::runs_on(job, held, now));
        internet::watch(wanted, checked);
    }

    fn lose(&mut self, job: &str) -> bool {
        let Some(held) = self.held.get_mut(job).filter(|held| !held.lost) else {
            return false;
        };
        held.lost = true;
        held.until = held.until.min(boot_now());
        self.changed = true;
        true
    }

    fn frame(&mut self, call: Call, method: &str, params: Value) -> Frame {
        self.next += 1;
        self.call = Some((self.next, call));
        Frame::Request {
            id: self.next,
            method: method.to_owned(),
            params,
        }
    }
}

vendetta_instance::instance_local! {
    static STATE: Mutex<Option<State>> = Mutex::new(None);
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    let mut state = STATE.lock().unwrap();
    f(state.get_or_insert_with(State::default))
}

/// A check for the internet ended.
fn checked() {
    with(|state| {
        if let Some(seen) = internet::seen().filter(|_| state.alone()) {
            let now = boot_now();
            for (job, held) in &mut state.held {
                // One that has run out stays so, until granted again.
                if State::runs_on(job, held, now) {
                    held.until = held.until.max(seen + span());
                }
            }
        }
        state.look();
    })
}

/// Has the supervising threads of `jobs`' plugins look again now.
fn ring(jobs: impl IntoIterator<Item = String>) {
    let names: BTreeSet<String> = jobs
        .into_iter()
        .filter_map(|job| job_plugin(&job).map(str::to_owned))
        .collect();
    if !names.is_empty() {
        vendetta_plugins::ring(&names);
    }
}

/// How long `job` may still run here without another word; none: not now. Asking says it is
/// wanted here. [`Duration::MAX`] with no coordinator.
fn left(job: &str) -> Option<Duration> {
    with(|state| {
        let asked = state.wanted.insert(job.to_owned(), Instant::now());
        if state.me.is_none() {
            return Some(Duration::MAX);
        }
        state.soon |= asked.is_none();
        state
            .usable(job)
            .map(|held| held.until.saturating_sub(boot_now()))
    })
}

/// Whether this worker may run `job` now; asking says something here wants it.
pub fn gate(job: &str) -> bool {
    left(job).is_some()
}

/// The epoch `job` is held at here now; none for a grant that is to be handed over or has run
/// out.
pub fn epoch(job: &str) -> Option<u64> {
    with(|state| {
        let held = state.held.get(job)?;
        (held.current(boot_now()) && !held.hand_over).then_some(held.lease.epoch)
    })
}

/// A process of `job` starts or has ended, as `plugin_state` tells it: after an exit only once
/// the files it saved are out. The job is released only once none runs.
pub(super) fn plugin_running(job: &str, running: bool) {
    with(|state| {
        let count = state.running.entry(job.to_owned()).or_default();
        if running {
            *count += 1;
        } else {
            *count = count.saturating_sub(1);
            if *count == 0 {
                state.running.remove(job);
                state.soon = true;
            }
        }
    })
}

/// What the config says of this computer: what it lacks for each job, the jobs' programs
/// that are not installed, and the plugins needing no grant which a rule keeps off it.
pub fn judged(
    found: BTreeMap<String, Lacks>,
    absent: BTreeMap<String, String>,
    barred: BTreeSet<String>,
) {
    let moved = with(|state| {
        let moved = state.found != found || state.absent != absent || state.barred != barred;
        state.soon |= moved;
        state.absent = absent;
        state.found = found;
        state.barred = barred;
        moved
    });
    if moved {
        ring(with(|state| {
            state.wanted.keys().cloned().collect::<Vec<_>>()
        }));
    }
}

/// The rules changed: ask the coordinator now.
pub fn soon() {
    with(|state| state.soon = true)
}

/// The grants as the plugins' supervising threads read them.
pub struct Grants;

impl vendetta_plugins::Grants for Grants {
    fn left(&self, job: &str) -> Option<Duration> {
        let left = left(job);
        // Asked even with no grant yet, so its files are looked after.
        let ready = plugin_state::ready(job);
        left.filter(|_| ready)
    }

    fn placed(&self, plugin: &str) -> bool {
        // A host another computer made sends no alerts of its own: they come in the app.
        let alerts = || {
            vendetta_plugins::shipped_manifest(plugin).is_some_and(|it| it.delivers_alerts)
                && vendetta_projects::projects::registry::contained()
        };
        with(|state| state.me.is_none() || !state.barred.contains(plugin)) && !alerts()
    }

    fn starts(&self, job: &str) -> bool {
        let ready = plugin_state::ready(job);
        // One step with the look, so nothing is released in between.
        with(|state| {
            let may = ready && (state.me.is_none() || state.usable(job).is_some());
            // One that ended but whose files are not out yet is this one now.
            let free = may && (!state.running(job) || plugin_state::owed(job));
            if free && !plugin_state::started(job) {
                *state.running.entry(job.to_owned()).or_default() += 1;
            }
            free
        })
    }

    fn ended(&self, job: &str) {
        plugin_state::ended(job)
    }

    fn to_end(&self, job: &str) -> Duration {
        with(|state| {
            if state.me.is_none() {
                return Duration::MAX;
            }
            state.held.get(job).map_or(Duration::ZERO, |held| {
                (held.until + grace()).saturating_sub(boot_now())
            })
        })
    }

    fn failed(&self, job: &str, span: Duration) -> bool {
        with(|state| {
            if state.me.is_none() {
                return false;
            }
            if span.is_zero() {
                state.failed.remove(job);
            } else {
                state.failed.insert(job.to_owned(), Instant::now() + span);
            }
            state.soon = true;
            true
        })
    }
}

/// This worker's id while it has a coordinator; none and it is alone.
pub fn me() -> Option<String> {
    with(|state| state.me.clone())
}

/// This worker's coordinator enrollment: `None` with no coordinator.
/// Another id forgets every grant.
pub fn enrolled(id: Option<&str>) {
    with(|state| {
        if state.me.as_deref() != id {
            state.me = id.map(str::to_owned);
            state.refused = false;
            state.held.clear();
            state.call = None;
            state.sent = None;
            state.changed = true;
            state.look();
        }
    })
}

/// A link of `protocol` is up.
pub fn linked(protocol: u32) {
    with(|state| {
        state.can = protocol >= LEASES_PROTOCOL;
        state.linked = true;
        state.refused = false;
        state.soon = true;
        state.look();
    })
}

/// The link ended: its call goes unanswered, and the grants run out, a plugin's only
/// without internet.
pub fn unlinked() {
    with(|state| {
        state.can = false;
        state.linked = false;
        state.call = None;
        state.look();
    })
}

/// The coordinator answered and refused this worker: removed, or of a version that does not
/// fit. What the internet added to a grant is taken back.
pub fn refused() {
    let cut = with(|state| {
        state.refused = true;
        let mut cut = Vec::new();
        for (job, held) in &mut state.held {
            if held.synced < held.until {
                held.until = held.synced;
                cut.push(job.clone());
            }
        }
        state.changed |= !cut.is_empty();
        state.look();
        cut
    });
    ring(cut);
}

/// Refuses `lease_stale` unless this worker holds `job` now: with a coordinator linked, as
/// the coordinator says at the epoch held here; with it down, while the grant has not run
/// out here. A worker alone holds every job.
pub fn fence(job: &str) -> anyhow::Result<()> {
    if with(|state| state.me.is_none()) {
        return Ok(());
    }
    let now = boot_now();
    let held = with(|state| {
        let held = state.held.get(job).filter(|held| held.current(now))?;
        Some(held.lease.epoch)
    });
    let Some(epoch) = held else {
        anyhow::bail!("{LEASE_STALE}: this worker does not hold {job}");
    };
    crate::worker::fleet::lease_fence(job, epoch).unwrap_or(Ok(()))
}

/// The grants held now.
pub fn held() -> Vec<Lease> {
    with(|state| {
        let now = boot_now();
        state
            .held
            .values()
            .filter(|held| held.current(now))
            .map(|held| held.lease.clone())
            .collect()
    })
}

/// The call the link sends now, and whether what is held changed.
pub fn calls() -> (Option<Frame>, bool) {
    with(|state| {
        let frame = next_call(state);
        (frame, std::mem::take(&mut state.changed))
    })
}

fn next_call(state: &mut State) -> Option<Frame> {
    let now = Instant::now();
    state
        .wanted
        .retain(|_, asked| now.duration_since(*asked) < UNWANTED);
    let before = state.failed.len();
    state.failed.retain(|_, until| *until > now);
    state.soon |= state.failed.len() != before;
    let every = vendetta_protocol::timer("PROGRAM_LOOK", PROGRAM_LOOK);
    if !state.absent.is_empty()
        && state
            .looked
            .is_none_or(|at| now.duration_since(at) >= every)
    {
        state.looked = Some(now);
        let before = state.absent.len();
        state
            .absent
            .retain(|_, program| !crate::plugins::installed(program));
        state.soon |= state.absent.len() != before;
    }
    let running = &state.running;
    state
        .held
        .retain(|job, held| !held.lost || running.contains_key(job));
    if !state.can || state.me.is_none() || state.call.is_some() {
        return None;
    }
    // Only once nothing of it runs is a job given up.
    let release = state.held.iter().find(|(job, held)| {
        !held.lost
            && !state.running(job)
            && (held.hand_over || !state.wanted.contains_key(*job) || state.lacking(job).is_some())
    });
    if let Some((job, held)) = release {
        let (job, epoch) = (job.clone(), held.lease.epoch);
        state.held.remove(&job);
        state.changed = true;
        state.soon = true;
        let params = json!({"job": job, "epoch": epoch});
        return Some(state.frame(Call::Release, "lease_release", params));
    }
    let due = state.soon
        || state
            .sent
            .is_none_or(|sent| now.duration_since(sent) >= sync_every());
    if !due {
        return None;
    }
    state.soon = false;
    let at = boot_now();
    let mut said = LeasesSync::default();
    for (job, held) in &state.held {
        if held.current(at) {
            said.held.push(HeldJob {
                job: job.clone(),
                epoch: held.lease.epoch,
                library: claim(job),
            });
        }
    }
    let wanted: BTreeSet<&String> = state.wanted.keys().chain(state.failed.keys()).collect();
    for job in wanted {
        let holds = state.held.get(job).is_some_and(|held| held.current(at));
        if !holds && !state.running(job) {
            said.wants.push(WantedJob {
                job: job.clone(),
                lacks: state.lacking(job),
                library: claim(job),
            });
        }
    }
    if said.held.is_empty() && said.wants.is_empty() {
        return None;
    }
    state.sent = Some(now);
    let params = serde_json::to_value(said).expect("serializable");
    Some(state.frame(Call::Sync(at), "leases_sync", params))
}

/// For the library's job, which library this computer has: the coordinator grants it to
/// the fleet's current one alone.
fn claim(job: &str) -> Option<LibraryClaim> {
    if !vendetta_coordinator::coordinator::who_runs::keeps_library(job) {
        return None;
    }
    let kept = vendetta_protocol_rt::state_directory().join("tools/library.json");
    // One that cannot be read claims nothing it could lose another by.
    let library = vendetta_library::entries::Library::load(&kept).unwrap_or_default();
    Some(LibraryClaim {
        id: library.id,
        revision: library.revision,
    })
}

/// How long a call may take.
pub fn call_within() -> Duration {
    sync_every().max(Duration::from_secs(1))
}

/// The coordinator answered call `id`.
pub fn answered(id: u64, result: Option<Value>, error: Option<String>) {
    let moved = with(|state| {
        if state.call.as_ref().is_none_or(|(call, _)| *call != id) {
            return Vec::new();
        }
        let (_, call) = state.call.take().expect("the call");
        if let Some(error) = error {
            if !error.starts_with(LEASE_STALE) {
                eprintln!("Coordinator: grants: {error}");
            }
            return Vec::new();
        }
        let Call::Sync(sent) = call else {
            return Vec::new();
        };
        let synced = result.and_then(|result| serde_json::from_value::<LeasesSynced>(result).ok());
        let mut moved = Vec::new();
        for answer in synced.unwrap_or_default().jobs {
            let job = answer.lease.job.clone();
            if state.me.as_deref() != Some(answer.lease.holder.as_str()) {
                if state.lose(&job) {
                    moved.push(job);
                }
                continue;
            }
            let new = state.held.get(&job).is_none_or(|held| {
                held.lost
                    || held.lease.epoch != answer.lease.epoch
                    || held.hand_over != answer.hand_over
            });
            state.held.insert(
                job.clone(),
                Held {
                    lease: answer.lease,
                    until: sent + span(),
                    synced: sent + span(),
                    hand_over: answer.hand_over,
                    lost: false,
                },
            );
            if new {
                state.changed = true;
                state.soon |= answer.hand_over;
                moved.push(job);
            }
        }
        moved
    });
    ring(moved);
}

/// The coordinator's `leases` line: every grant. One of this worker's that is not in it is
/// lost; a wanted job nobody holds is asked for at once.
pub fn told(grants: &[Lease]) {
    let lost = with(|state| {
        let said = grants
            .iter()
            .map(|grant| (grant.job.clone(), grant.holder.clone(), grant.epoch));
        let said: Vec<_> = said.collect();
        state.changed |= state.grants != said;
        state.grants = said;
        let lost: Vec<String> = state
            .held
            .iter()
            .filter(|(job, held)| {
                !grants.iter().any(|grant| {
                    &grant.job == *job
                        && Some(&grant.holder) == state.me.as_ref()
                        && grant.epoch == held.lease.epoch
                })
            })
            .map(|(job, _)| job.clone())
            .collect();
        for job in &lost {
            state.lose(job);
        }
        state.soon |= state
            .wanted
            .keys()
            .any(|job| !grants.iter().any(|grant| &grant.job == job));
        lost
    });
    ring(lost);
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_plugins::Grants as _;

    const ME: &str = "00112233aabbccdd";

    fn sync_call() -> (u64, LeasesSync) {
        match calls().0 {
            Some(Frame::Request { id, method, params }) if method == "leases_sync" => {
                (id, serde_json::from_value(params).unwrap())
            }
            other => panic!("{other:?}"),
        }
    }

    fn grant(id: u64, epoch: u64, hand_over: bool) {
        let answer = json!({"jobs": [{
            "lease": {"job": "forges", "holder": ME, "epoch": epoch, "expires_ms": 0},
            "hand_over": hand_over,
        }]});
        answered(id, Some(answer), None);
    }

    #[test]
    fn a_missing_program_is_looked_for_again() {
        vendetta_instance::Instance::new("grants-program").run(|| {
            // SAFETY: each test runs in a process of its own, set before its threads.
            unsafe { std::env::set_var("VENDETTA_TEST_PROGRAM_LOOK_MS", "0") };
            let directory = tempfile::tempdir().unwrap();
            let program = directory.path().join("pager");
            let absent = [("forges".to_owned(), program.display().to_string())];
            judged(Default::default(), absent.into(), Default::default());
            enrolled(Some(ME));
            linked(LEASES_PROTOCOL);
            assert!(!gate("forges"));
            let (id, said) = sync_call();
            assert!(matches!(
                said.wants[0].lacks,
                Some(Lacks::MissingProgram(_))
            ));
            answered(id, Some(json!({"jobs": []})), None);
            std::fs::write(&program, "").unwrap();
            let (_, said) = sync_call();
            assert_eq!(said.wants[0].lacks, None);
        });
    }

    #[test]
    fn a_job_is_released_only_once_its_process_has_ended() {
        vendetta_instance::Instance::new("grants-release").run(|| {
            assert!(gate("forges"), "a worker alone runs every plugin");
            enrolled(Some(ME));
            assert!(!gate("forges"));
            assert!(calls().0.is_none(), "no link");
            linked(LEASES_PROTOCOL);
            let (id, said) = sync_call();
            assert_eq!(said.wants.len(), 1);
            assert!(calls().0.is_none(), "one call at a time");
            grant(id, 1, false);
            assert!(gate("forges") && Grants.starts("forges"));
            assert!(!Grants.starts("forges"), "its process has not ended");
            soon();
            let (id, said) = sync_call();
            assert_eq!(said.held.len(), 1);
            grant(id, 1, true);
            assert!(!gate("forges"));
            let (id, said) = sync_call();
            assert_eq!(said.held.len(), 1, "renewed while it stops");
            assert!(Grants.to_end("forges") > ttl() / 2);
            grant(id, 1, true);
            Grants.ended("forges");
            match calls().0 {
                Some(Frame::Request { method, params, .. }) => {
                    assert_eq!(method, "lease_release");
                    assert_eq!(params, json!({"job": "forges", "epoch": 1}));
                }
                other => panic!("{other:?}"),
            }
        });
    }

    #[test]
    fn a_grant_ends_here_before_the_coordinator_may_give_it_away() {
        vendetta_instance::Instance::new("grants-margin").run(|| {
            enrolled(Some(ME));
            linked(LEASES_PROTOCOL);
            assert!(!gate("forges"));
            let (id, _) = sync_call();
            grant(id, 1, false);
            let usable = Grants.left("forges").unwrap();
            assert!(usable <= ttl() * 5 / 6, "{usable:?}");
            let dead = Grants.to_end("forges");
            assert!(dead <= ttl() * 9 / 10, "{dead:?}");
            // Lost, it is not given longer than it had.
            told(&[]);
            assert!(!gate("forges"));
            assert!(Grants.to_end("forges") <= grace());
        });
    }

    const JOBS: [&str; 2] = ["forges", "refresh:claude"];

    /// `then` on a linked worker granted [`JOBS`] under a TTL of 1200 ms, with internet to find.
    fn with_internet(name: &str, then: impl FnOnce()) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let instance = vendetta_instance::Instance::new(name);
        let address = listener.local_addr().unwrap().to_string();
        instance.set_var("VENDETTA_TEST_INTERNET_ADDRESSES", address);
        instance.set_var("VENDETTA_TEST_INTERNET_CHECK_MS", "50");
        instance.set_var("VENDETTA_TEST_LEASE_TTL_MS", "1200");
        instance.run(|| {
            enrolled(Some(ME));
            linked(LEASES_PROTOCOL);
            assert!(JOBS.iter().all(|job| !gate(job)));
            let (id, _) = sync_call();
            let granted = JOBS.map(|job| {
                json!({"lease": {"job": job, "holder": ME, "epoch": 1, "expires_ms": 0},
                    "hand_over": false})
            });
            answered(id, Some(json!({"jobs": granted})), None);
            assert!(JOBS.iter().all(|job| gate(job)));
            then();
            internet::watch(false, checked);
        });
    }

    /// Past what a grant was given without another word.
    fn outlast() {
        // sleep-ok: a whole LEASE_TTL, longer than a grant holds by itself
        std::thread::sleep(ttl());
    }

    #[test]
    fn the_internet_prolongs_a_plugins_grant_alone_and_no_refresh() {
        with_internet("grants-internet", || {
            unlinked();
            outlast();
            assert!(gate("forges"));
            assert!(!gate("refresh:claude"), "a login's refresh stays strict");
        });
    }

    #[test]
    fn a_refusal_takes_back_what_the_internet_added() {
        with_internet("grants-refused", || {
            unlinked();
            outlast();
            assert!(gate("forges"));
            // Long past as the sync's own end is.
            refused();
            assert!(!gate("forges"));
        });
    }

    #[test]
    fn refused_and_then_out_of_reach_the_internet_counts_for_nothing() {
        with_internet("grants-refused-first", || {
            refused();
            unlinked();
            assert!(gate("forges"), "its present deadline is left it");
            outlast();
            assert!(
                !gate("forges"),
                "the internet counts for nothing once refused"
            );
        });
    }

    #[test]
    fn a_grant_that_ran_out_stays_so_though_the_internet_is_seen() {
        with_internet("grants-run-out", || {
            // Linked, nothing prolongs it.
            outlast();
            unlinked();
            let before = internet::seen();
            internet::watch(true, checked);
            while internet::seen() == before {
                std::thread::yield_now();
            }
            checked();
            assert!(!gate("forges"));
        });
    }

    #[test]
    fn an_old_link_gets_no_call() {
        vendetta_instance::Instance::new("grants-old").run(|| {
            enrolled(Some(ME));
            linked(LEASES_PROTOCOL - 1);
            assert!(!gate("forges"));
            assert!(calls().0.is_none());
        });
    }
}
