//! This endpoint and the coordinator (docs/coordinator.md): a worker's own
//! app sends no push while the worker is linked, since the coordinator's app
//! pushes for every worker; once unlinked, it pushes again. The
//! coordinator's own app (started with `VENDETTA_COORDINATOR_PLUGIN`) always
//! pushes, and gives devices the workers' app endpoints to fall back to.
use super::*;
use vendetta_protocol::rpc::coordinator::{CoordinatorStatus, LinkState, ListWorkers, WorkerState};

/// What the coordinator's own app reads of its fleet.
#[derive(Default)]
struct Fleet {
    /// Every enrolled worker, whether it is linked, and its app endpoint
    /// when it has one.
    workers: Vec<wire::WorkerAddress>,
    /// The worker the app is relayed through, as chats name it.
    relay: Option<wire::TopicWorker>,
}

/// The coordinator's own app: its fleet, from one registry read; none when it
/// cannot be read, as just after a restart.
fn fleet(connected: &vendetta_protocol::Client) -> Option<Fleet> {
    let listed = connected
        .request_timeout(&ListWorkers {}, CALL_TIMEOUT)
        .ok()?;
    let relay = connected
        .request_timeout(&CoordinatorStatus {}, CALL_TIMEOUT)
        .ok()
        .and_then(|status| status.worker_id);
    let own = listed
        .workers
        .iter()
        .find(|worker| relay.as_deref() == Some(worker.id.as_str()))
        .map(|worker| wire::TopicWorker {
            id: worker.id.clone(),
            name: worker.name.clone(),
        });
    let addresses = listed
        .workers
        .into_iter()
        .map(|worker| wire::WorkerAddress {
            state: match worker.state {
                WorkerState::Linked => wire::WorkerState::Linked,
                WorkerState::Unreachable => wire::WorkerState::Unreachable,
            },
            url: worker.app_url,
            id: worker.id,
            name: worker.name,
        })
        .collect();
    Some(Fleet {
        workers: addresses,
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

#[cfg_attr(test, allow(dead_code))]
pub(super) fn watch_coordinator(shared: Arc<Shared>) -> Result<()> {
    let own = own_app();
    let every = vendetta_protocol::timer("COORDINATOR_POLL", Duration::from_secs(2));
    thread::Builder::new()
        .name("app-coordinator".into())
        .spawn(move || {
            let mut client: Option<vendetta_protocol::Client> = None;
            while !shared.stop.load(Ordering::Acquire) {
                if client
                    .as_ref()
                    .is_none_or(vendetta_protocol::Client::closed)
                {
                    client = vendetta_protocol::Client::connect(&shared.control, "messaging").ok();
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
                    let fleet = if own {
                        fleet(connected)
                    } else {
                        Some(Fleet::default())
                    };
                    let mut state = shared.hub.lock();
                    state.quiet = quiet;
                    // Its chats' `fleet_key`s name this worker by its id; a
                    // status not read keeps the one known.
                    if let Some(status) = status {
                        state.set_worker_id(status.worker_id);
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
                        state.set_workers(fleet.workers);
                        state.set_own_worker(fleet.relay);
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
