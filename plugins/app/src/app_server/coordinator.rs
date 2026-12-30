//! This endpoint and the coordinator (docs/coordinator.md): a worker's own
//! app sends no push while the worker is linked, since the coordinator's app
//! pushes for every worker; once unlinked, it pushes again. The
//! coordinator's own app (started with `VENDETTA_COORDINATOR_PLUGIN`) always
//! pushes, and gives devices the workers' app endpoints for the owner to
//! choose among; a worker's names the fleet's workers as the coordinator last told it.
use super::*;
use vendetta_protocol::rpc::coordinator::{CoordinatorStatus, LinkState, ListWorkers, WorkerState};

/// What the coordinator's own app reads of its fleet.
#[derive(Default)]
pub(super) struct Fleet {
    /// Every enrolled worker, whether it is linked, and its app endpoint
    /// when it has one.
    workers: Vec<wire::WorkerAddress>,
    /// The coordinator just started and some may be about to link again: which
    /// are in reach is not known yet.
    pub(super) settling: bool,
    /// The worker the app is relayed through, as chats name it.
    relay: Option<wire::TopicWorker>,
}

/// The fleet, from one registry read: on the coordinator's own app
/// its registry's, on a worker's what the coordinator last told it, with no
/// endpoint to choose (docs/app-protocol.md, "Workers"). None when it
/// cannot be read, as just after a restart.
pub(super) fn fleet(connected: &vendetta_protocol_rt::Client, coordinator: bool) -> Option<Fleet> {
    let listed = connected
        .request_timeout(&ListWorkers {}, CALL_TIMEOUT)
        .ok()?;
    let relay = coordinator
        .then(|| {
            connected
                .request_timeout(&CoordinatorStatus {}, CALL_TIMEOUT)
                .ok()
                .and_then(|status| status.worker_id)
        })
        .flatten();
    let own = listed
        .workers
        .iter()
        .find(|worker| relay.as_deref() == Some(worker.id.as_str()))
        .map(|worker| wire::TopicWorker {
            id: worker.id.clone(),
            name: worker.name.clone(),
        });
    let settling = coordinator && listed.workers.iter().any(|worker| worker.awaited);
    let addresses = listed
        .workers
        .into_iter()
        .map(|worker| wire::WorkerAddress {
            needs_update: worker.state == WorkerState::NeedsUpdate,
            state: match worker.state {
                WorkerState::Linked => wire::WorkerState::Linked,
                // Its chats take no input until it is updated.
                WorkerState::NeedsUpdate | WorkerState::Unreachable => {
                    wire::WorkerState::Unreachable
                }
            },
            url: worker.app_url.filter(|_| coordinator),
            id: worker.id,
            name: worker.name,
            os: worker.os,
            icon: worker.icon,
            run: worker.run,
            no_agents: worker.no_agents,
        })
        .collect();
    Some(Fleet {
        workers: addresses,
        settling,
        relay: own,
    })
}

/// Set for the coordinator's own plugins.
const COORDINATOR_PLUGIN: &str = "VENDETTA_COORDINATOR_PLUGIN";

/// Whether this is the coordinator's own app.
pub(crate) fn own_app() -> bool {
    std::env::var_os(COORDINATOR_PLUGIN).is_some()
}

/// The Master as the app serves it: the coordinator's own app serves the
/// fleet's, which its config never names (`[master]` is a worker's). Its calls
/// go to the Master's worker, whose `launch_options` say whether it starts there.
pub(crate) fn fleet_master(
    master: vendetta_protocol::Master,
    own: bool,
) -> vendetta_protocol::Master {
    if !own || master.on() {
        return master;
    }
    vendetta_protocol::Master {
        start: Some(Default::default()),
        ..master
    }
}

/// A linked worker's app: its read markers, written whenever they change, for
/// the worker to pass on to the coordinator's app. Whole each time, so one the
/// coordinator missed goes again with the next.
#[cfg_attr(test, allow(dead_code))]
fn tell_reads(
    state: &crate::app::State,
    told: &mut Option<vendetta_protocol_rt::app_reads::Reads>,
) {
    use vendetta_protocol_rt::app_reads::{OWN, write};
    let Some(reads) = state.fleet_reads() else {
        return;
    };
    if told.as_ref() == Some(&reads) {
        return;
    }
    match write(&state.beside(OWN), &reads) {
        Ok(()) => *told = Some(reads),
        Err(error) => {
            eprintln!("app: the read markers for the coordinator were not written: {error:#}")
        }
    }
}

/// The coordinator's own app: the fleet's read markers, taken whenever their
/// file changes.
#[cfg_attr(test, allow(dead_code))]
fn take_fleet_reads(
    state: &mut crate::app::State,
    taken: &mut Option<(std::time::SystemTime, u64)>,
) {
    use vendetta_protocol_rt::app_reads::{FLEET, read, stamp};
    let path = state.beside(FLEET);
    let now = stamp(&path);
    if now.is_none() || now == *taken {
        return;
    }
    match state.take_fleet_reads(&read(&path)) {
        Ok(()) => *taken = now,
        Err(error) => eprintln!("app: the fleet's read markers were not taken: {error:#}"),
    }
}

#[cfg_attr(test, allow(dead_code))]
pub(super) fn watch_coordinator(shared: Arc<Shared>) -> Result<()> {
    let own = own_app();
    let every = vendetta_protocol::timer("COORDINATOR_POLL", Duration::from_secs(2));
    thread::Builder::new()
        .name("app-coordinator".into())
        .spawn(move || {
            let mut client: Option<vendetta_protocol_rt::Client> = None;
            // The read markers last written for the worker to pass on, and the
            // fleet's file as last taken.
            let mut reads_told: Option<vendetta_protocol_rt::app_reads::Reads> = None;
            let mut fleet_taken = None;
            while !shared.stop.load(Ordering::Acquire) {
                if client
                    .as_ref()
                    .is_none_or(vendetta_protocol_rt::Client::closed)
                {
                    client =
                        vendetta_protocol_rt::Client::connect(&shared.control, "messaging").ok();
                }
                if let Some(connected) = &client {
                    let status = (!own)
                        .then(|| {
                            connected
                                .request_timeout(&CoordinatorStatus {}, CALL_TIMEOUT)
                                .ok()
                        })
                        .flatten();
                    let quiet = status
                        .as_ref()
                        .is_some_and(|status| status.state == LinkState::Linked);
                    // Workers not read keep the ones known: a device that hears
                    // none forgets where to fall back to.
                    let fleet = fleet(connected, own);
                    let mut state = shared.hub.lock();
                    state.quiet = quiet;
                    // Its chats' `fleet_key`s name this worker by its id; a
                    // status not read keeps the one known.
                    if let Some(status) = status {
                        // Its own chats name it once the coordinator has said
                        // its name, as the coordinator's app names them.
                        let named = status.worker_id.clone().zip(status.worker_name.clone());
                        state.set_self_worker(
                            named.map(|(id, name)| wire::TopicWorker { id, name }),
                        );
                        state.set_worker_id(status.worker_id);
                        state.coordinator_web = status.web_address;
                        state.coordinator_app = status.app_url;
                    }
                    if let Some(fleet) = fleet {
                        state.set_worker_names(
                            fleet
                                .workers
                                .iter()
                                .map(|worker| worker.id.clone())
                                .collect(),
                            fleet
                                .workers
                                .iter()
                                .map(|worker| worker.name.clone())
                                .collect(),
                        );
                        // Devices keep what they know until it is.
                        if !fleet.settling {
                            state.set_workers(fleet.workers);
                        }
                        state.set_own_worker(fleet.relay);
                    }
                    if own {
                        take_fleet_reads(&mut state, &mut fleet_taken);
                    } else if quiet {
                        tell_reads(&state, &mut reads_told);
                    }
                }
                thread::sleep(every);
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::fleet_master;

    #[test]
    fn the_coordinators_own_app_serves_the_fleets_master() {
        let none = vendetta_protocol::Master::default();
        assert!(fleet_master(none.clone(), true).on());
        // A worker's app has one only as its `[master]` says.
        assert!(!fleet_master(none, false).on());
        let named = vendetta_protocol::Master {
            start: Some(vendetta_protocol::MasterStart {
                harness: Some("codex".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let kept = fleet_master(named, true);
        assert_eq!(kept.start.unwrap().harness.as_deref(), Some("codex"));
    }
}
