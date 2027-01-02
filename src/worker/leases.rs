//! The leases this worker holds from its coordinator (docs/coordinator.md,
//! "Leases"). A plugin with a `lease` asks [`gate`] each time its supervisor
//! looks, which also says the job is wanted here; the link
//! (`src/worker/coordinator.rs`) asks the coordinator for wanted jobs,
//! renews held ones every third of a TTL, and lets go of jobs no plugin
//! asks for. With no coordinator every gate is open: a worker alone runs its
//! plugins as it did.
//!
//! While the coordinator cannot be reached, a held job (`chat:*`, `forges`)
//! runs on with this worker; a strict one (`personal-hub`, `refresh:*`)
//! stops when its grant would have expired.

use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Mutex,
    time::{Duration, Instant},
};
use vendetta_coordinator::coordinator::leases::{LIBRARY, renew_every, ttl};
use vendetta_protocol::{
    Frame,
    rpc::coordinator::{Expiry, LEASE_HANDOVER, LEASE_STALE, Lease, LibraryClaim, lease_expiry},
};

/// A job its plugin stopped asking about this long is let go.
const UNWANTED: Duration = Duration::from_secs(3);

/// How often a wanted job another worker holds is asked for again.
fn retry() -> Duration {
    (renew_every() / 4).max(Duration::from_millis(100))
}

struct Held {
    lease: Lease,
    /// When the grant runs out, by this worker's clock: a TTL from asking.
    deadline: Instant,
    renewed: Instant,
}

enum Op {
    Acquire,
    Renew,
    Release,
}

#[derive(Default)]
struct State {
    /// This worker's id, while it has a coordinator.
    me: Option<String>,
    wanted: BTreeMap<String, Instant>,
    held: BTreeMap<String, Held>,
    /// Jobs handed over to the coordinator's worker: `gate` is closed and
    /// `lease_release` is sent only once no plugin process runs for the job.
    handover: BTreeMap<String, u64>,
    /// Live plugin processes currently running under each lease job.
    running: BTreeMap<String, usize>,
    asked: BTreeMap<String, Instant>,
    pending: HashMap<u64, (String, Op, Instant)>,
    next: u64,
}

vendetta_instance::instance_local! {
    static STATE: Mutex<Option<State>> = Mutex::new(None);
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    let mut state = STATE.lock().unwrap();
    f(state.get_or_insert_with(State::default))
}

/// Records that a plugin process running under `job`'s lease started (`true`)
/// or has exited (`false`).
pub fn plugin_running(job: &str, is_running: bool) {
    with(|state| {
        let count = state.running.entry(job.to_owned()).or_default();
        if is_running {
            *count += 1;
        } else {
            *count = count.saturating_sub(1);
            if *count == 0 {
                state.running.remove(job);
            }
        }
    })
}

/// Immediately stops wanting `job` (e.g. after repeated plugin startup failures),
/// so the link releases any held lease at once and stops asking for it.
pub fn unwant(job: &str) {
    with(|state| {
        state.wanted.remove(job);
        state.asked.remove(job);
    })
}

/// Whether this worker may run `job` now; asking says a plugin here runs it.
pub fn gate(job: &str) -> bool {
    with(|state| {
        let now = Instant::now();
        state.wanted.insert(job.to_owned(), now);
        if state.me.is_none() {
            return true;
        }
        if state.handover.contains_key(job) {
            return false;
        }
        state
            .held
            .get(job)
            .is_some_and(|held| match lease_expiry(job) {
                Some(Expiry::Held) => true,
                _ => now < held.deadline,
            })
    })
}

/// The epoch this worker holds `job` at for its coordinator; none while it
/// holds no grant, or has no coordinator.
pub fn epoch(job: &str) -> Option<u64> {
    with(|state| {
        state.me.as_ref()?;
        if state.handover.contains_key(job) {
            return None;
        }
        state.held.get(job).map(|held| held.lease.epoch)
    })
}

/// This worker's coordinator enrollment: `None` with no coordinator.
/// Another id forgets every lease.
pub fn enrolled(id: Option<&str>) {
    with(|state| {
        if state.me.as_deref() != id {
            state.me = id.map(str::to_owned);
            state.held.clear();
            state.handover.clear();
            state.pending.clear();
            state.asked.clear();
        }
    })
}

/// Refuses `lease_stale` unless this worker holds `job` now: with a
/// coordinator linked, as the coordinator says at the epoch held here; with
/// it down, while the grant has not run out by this worker's clock. A worker
/// alone holds every job.
pub fn fence(job: &str) -> anyhow::Result<()> {
    let held = with(|state| {
        state.me.as_ref()?;
        Some(
            state
                .held
                .get(job)
                .map(|held| (held.lease.epoch, Instant::now() < held.deadline)),
        )
    });
    let Some(held) = held else {
        return Ok(());
    };
    let Some((epoch, current)) = held else {
        anyhow::bail!("{LEASE_STALE}: this worker does not hold {job}");
    };
    match crate::worker::fleet::lease_fence(job, epoch) {
        Some(answer) => answer,
        None if current || lease_expiry(job) == Some(Expiry::Held) => Ok(()),
        None => anyhow::bail!("{LEASE_STALE}: {job} ran out while the coordinator is down"),
    }
}

/// The leases held now.
pub fn held() -> Vec<Lease> {
    with(|state| {
        let now = Instant::now();
        state
            .held
            .iter()
            .filter(|(job, held)| lease_expiry(job) == Some(Expiry::Held) || now < held.deadline)
            .map(|(_, held)| held.lease.clone())
            .collect()
    })
}

/// The calls the link sends now: acquire what is wanted, renew what is
/// held, release what no plugin asks about. Whether the held set changed.
pub fn calls() -> (Vec<Frame>, bool) {
    with(|state| {
        let now = Instant::now();
        let mut calls = Vec::new();
        let mut changed = false;
        state
            .wanted
            .retain(|_, asked| now.duration_since(*asked) < UNWANTED);
        let busy = |state: &State, job: &str| state.pending.values().any(|(j, ..)| j == job);
        let unwanted: Vec<String> = state
            .held
            .keys()
            .filter(|job| !state.wanted.contains_key(*job) && !state.running.contains_key(*job))
            .cloned()
            .collect();
        for job in unwanted {
            let held = state.held.remove(&job).expect("held");
            changed = true;
            let params = json!({"job": job, "epoch": held.lease.epoch});
            calls.push(state.call(job, Op::Release, "lease_release", params, now));
        }
        // Handed-over jobs release only once their plugin process has exited.
        let ready_handover: Vec<(String, u64)> = state
            .handover
            .iter()
            .filter(|(job, _)| {
                state.running.get(*job).copied().unwrap_or(0) == 0 && !busy(state, job)
            })
            .map(|(job, epoch)| (job.clone(), *epoch))
            .collect();
        for (job, epoch) in ready_handover {
            state.handover.remove(&job);
            state.asked.remove(&job);
            let params = json!({"job": job, "epoch": epoch});
            calls.push(state.call(job, Op::Release, "lease_release", params, now));
        }
        // A held job whose plugin, or its last put, is not done is renewed too.
        let running = state
            .running
            .keys()
            .filter(|job| state.held.contains_key(*job) && !state.wanted.contains_key(*job));
        let wanted: Vec<String> = state.wanted.keys().chain(running).cloned().collect();
        for job in wanted {
            if busy(state, &job) || state.handover.contains_key(&job) {
                continue;
            }
            if let Some(held) = state.held.get(&job) {
                if now.duration_since(held.renewed) >= renew_every() {
                    let params = claimed(json!({"job": job, "epoch": held.lease.epoch}), &job);
                    calls.push(state.call(job, Op::Renew, "lease_renew", params, now));
                }
            } else if state
                .asked
                .get(&job)
                .is_none_or(|asked| now.duration_since(*asked) >= retry())
            {
                state.asked.insert(job.clone(), now);
                let params = claimed(json!({ "job": job }), &job);
                calls.push(state.call(job, Op::Acquire, "lease_acquire", params, now));
            }
        }
        (calls, changed)
    })
}

/// `params`, and for the `library` which one this computer has (`{}` before
/// it has one): the coordinator grants it to the current one alone.
fn claimed(mut params: Value, job: &str) -> Value {
    if job == LIBRARY {
        let kept = vendetta_protocol_rt::state_directory().join("tools/library.json");
        // One that cannot be read claims nothing it could lose another by.
        if let Ok(library) = vendetta_library::entries::Library::load(&kept) {
            params["library"] = json!(LibraryClaim {
                id: library.id,
                revision: library.revision,
            });
        }
    }
    params
}

impl State {
    fn call(&mut self, job: String, op: Op, method: &str, params: Value, now: Instant) -> Frame {
        self.next += 1;
        self.pending.insert(self.next, (job, op, now));
        Frame::Request {
            id: self.next,
            method: method.to_owned(),
            params,
        }
    }
}

/// The coordinator answered call `id`. Whether the held set changed.
pub fn answered(id: u64, result: Option<Value>, error: Option<String>) -> bool {
    with(|state| {
        let Some((job, op, sent)) = state.pending.remove(&id) else {
            return false;
        };
        if matches!(op, Op::Release) {
            return false;
        }
        let grant = match (result, error) {
            (_, Some(error)) => {
                if error.starts_with(LEASE_HANDOVER) {
                    if let Some(held) = state.held.remove(&job) {
                        state.handover.insert(job, held.lease.epoch);
                        return true;
                    }
                    return false;
                }
                if error.starts_with(LEASE_STALE) {
                    state.handover.remove(&job);
                    return state.held.remove(&job).is_some();
                }
                eprintln!("Coordinator: lease {job}: {error}");
                return false;
            }
            (Some(result), None) => serde_json::from_value::<Lease>(result).ok(),
            (None, None) => None,
        };
        match grant {
            Some(lease) if state.me.as_deref() == Some(lease.holder.as_str()) => {
                let before = state.held.get(&job).map(|held| held.lease.epoch);
                let epoch = lease.epoch;
                state.held.insert(
                    job,
                    Held {
                        lease,
                        deadline: sent + ttl(),
                        renewed: sent,
                    },
                );
                before != Some(epoch)
            }
            _ => state.held.remove(&job).is_some(),
        }
    })
}

/// The coordinator's `leases` line: every grant. A held job granted to
/// another, or at another epoch, is lost; a wanted job no one holds is
/// asked for at once. Whether the held set changed.
pub fn told(grants: &[Lease]) -> bool {
    with(|state| {
        let me = state.me.clone();
        let before = state.held.len();
        state.held.retain(|job, held| {
            grants.iter().any(|grant| {
                &grant.job == job
                    && Some(&grant.holder) == me.as_ref()
                    && grant.epoch == held.lease.epoch
            })
        });
        state.handover.retain(|job, epoch| {
            grants.iter().any(|grant| {
                &grant.job == job && Some(&grant.holder) == me.as_ref() && grant.epoch == *epoch
            })
        });
        let wanted: Vec<String> = state.wanted.keys().cloned().collect();
        for job in wanted {
            if !grants.iter().any(|grant| grant.job == job) {
                state.asked.remove(&job);
            }
        }
        state.held.len() != before
    })
}

/// The link ended: its calls go unanswered. What is held stays held, and
/// strict jobs run out at their deadline.
pub fn unlinked() {
    with(|state| state.pending.clear())
}

#[cfg(test)]
mod tests {
    use super::*;

    // One test: the state is the process's.
    #[test]
    fn wanted_jobs_are_asked_for_renewed_and_let_go() {
        enrolled(None);
        assert!(gate("personal-hub"), "a worker alone runs every plugin");
        enrolled(Some("00112233aabbccdd"));
        assert!(!gate("personal-hub") && !gate("forges"));
        let (calls, _) = calls();
        let ids: Vec<(u64, String)> = calls
            .iter()
            .map(|frame| match frame {
                Frame::Request { id, method, params } => {
                    assert_eq!(method, "lease_acquire");
                    (*id, params["job"].as_str().unwrap().to_owned())
                }
                _ => panic!("{frame:?}"),
            })
            .collect();
        assert_eq!(ids.len(), 2);
        // Asked for already: nothing more until an answer or the retry.
        assert!(super::calls().0.is_empty());
        for (id, job) in &ids {
            let holder = if job == "forges" {
                "00112233aabbccdd"
            } else {
                "ffeeddccbbaa9988"
            };
            let grant = json!({"job": job, "holder": holder, "epoch": 4, "expires_ms": 0});
            answered(*id, Some(grant), None);
        }
        assert!(gate("forges") && !gate("personal-hub"));
        assert_eq!(held().len(), 1);
        // Granted to another at the next push: lost.
        let other = Lease {
            job: "forges".into(),
            holder: "ffeeddccbbaa9988".into(),
            epoch: 5,
            expires_ms: 0,
        };
        assert!(told(&[other]));
        assert!(!gate("forges"));
        // A stale answer drops the job, and a worker leaving forgets all.
        enrolled(None);
        assert!(gate("forges"));
    }

    #[test]
    fn handover_waits_for_the_plugin_to_exit_before_releasing() {
        let instance = vendetta_instance::Instance::new("lease-handover-wait");
        instance.run(|| {
            enrolled(Some("00112233aabbccdd"));
            assert!(!gate("forges"));
            let (asked, _) = calls();
            let id = match &asked[0] {
                Frame::Request { id, .. } => *id,
                other => panic!("{other:?}"),
            };
            answered(
                id,
                Some(json!({"job": "forges", "holder": "00112233aabbccdd", "epoch": 1, "expires_ms": 0})),
                None,
            );
            assert!(gate("forges"));
            // Plugin starts running under the lease.
            plugin_running("forges", true);
            // Force a renewal call and simulate `lease_handover` refusal.
            let renew_id = with(|state| {
                state
                    .held
                    .get_mut("forges")
                    .unwrap()
                    .renewed = Instant::now() - renew_every() - Duration::from_secs(1);
                0u64
            });
            let _ = renew_id;
            let (renew_calls, _) = calls();
            assert_eq!(renew_calls.len(), 1);
            let renew_id = match &renew_calls[0] {
                Frame::Request { id, method, .. } => {
                    assert_eq!(method, "lease_renew");
                    *id
                }
                other => panic!("{other:?}"),
            };
            assert!(answered(
                renew_id,
                None,
                Some(format!("{LEASE_HANDOVER}: forges belongs on the coordinator's worker"))
            ));
            // Gate closes at once so the supervisor begins stopping the plugin,
            // but NO lease_release is sent while the plugin is still running!
            assert!(!gate("forges"));
            assert!(calls().0.is_empty(), "must not release while plugin still runs");
            // Once the plugin exits, lease_release is sent for epoch 1.
            plugin_running("forges", false);
            let (release_calls, _) = calls();
            assert_eq!(release_calls.len(), 1);
            match &release_calls[0] {
                Frame::Request { method, params, .. } => {
                    assert_eq!(method, "lease_release");
                    assert_eq!(params["job"], "forges");
                    assert_eq!(params["epoch"], 1);
                }
                other => panic!("{other:?}"),
            }
        });
    }
}
