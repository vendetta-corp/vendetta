//! This endpoint and the coordinator (docs/coordinator.md): a worker's own
//! app sends no push while the worker is linked, since the coordinator's app
//! pushes for every worker; once unlinked, it pushes again. The
//! coordinator's own app (started with `VENDETTA_COORDINATOR_PLUGIN`) always
//! pushes, and gives devices the workers' app endpoints to fall back to.
use super::*;
use vendetta_protocol::rpc::coordinator::{CoordinatorStatus, LinkState, ListWorkers};

/// The coordinator's own app: the linked workers' app endpoints, the worker
/// it is relayed through, as chats name it, and every worker's name; none
/// when they cannot be read, as just after a restart.
fn fleet(
    connected: &vendetta_protocol::Client,
) -> Option<(
    Vec<wire::WorkerAddress>,
    Option<wire::TopicWorker>,
    Vec<String>,
)> {
    let listed = connected
        .request_timeout(&ListWorkers {}, CALL_TIMEOUT)
        .ok()?;
    let names = listed
        .workers
        .iter()
        .map(|worker| worker.name.clone())
        .collect();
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
        .filter_map(|worker| {
            Some(wire::WorkerAddress {
                url: worker.app_url?,
                id: worker.id,
                name: worker.name,
            })
        })
        .collect();
    Some((addresses, own, names))
}

/// Set for the coordinator's own plugins.
const COORDINATOR_PLUGIN: &str = "VENDETTA_COORDINATOR_PLUGIN";

#[cfg_attr(test, allow(dead_code))]
pub(super) fn watch_coordinator(shared: Arc<Shared>) -> Result<()> {
    let own = std::env::var_os(COORDINATOR_PLUGIN).is_some();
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
                        Some((Vec::new(), None, Vec::new()))
                    };
                    let mut state = shared.hub.lock();
                    state.quiet = quiet;
                    // Its chats' `fleet_key`s name this worker by its id; a
                    // status not read keeps the one known.
                    if let Some(status) = status {
                        state.set_worker_id(status.worker_id);
                    }
                    if let Some((workers, relay, names)) = fleet {
                        state.workers = workers;
                        state.worker_names = names;
                        state.set_own_worker(relay);
                    }
                }
                thread::sleep(every);
            }
        })?;
    Ok(())
}
