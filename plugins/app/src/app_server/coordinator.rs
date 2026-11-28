//! This endpoint and the coordinator (docs/coordinator.md): a worker's own
//! app sends no push while the worker is linked, since the coordinator's app
//! pushes for every worker; once unlinked, it pushes again. The
//! coordinator's own app (started with `VENDETTA_COORDINATOR_PLUGIN`) always
//! pushes, and gives devices the workers' app endpoints to fall back to.
use super::*;
use vendetta_protocol::rpc::coordinator::{CoordinatorStatus, LinkState, ListWorkers};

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
                    let quiet = !own
                        && connected
                            .request_timeout(&CoordinatorStatus {}, CALL_TIMEOUT)
                            .is_ok_and(|status| status.state == LinkState::Linked);
                    let workers: Vec<wire::WorkerAddress> = if own {
                        connected
                            .request_timeout(&ListWorkers {}, CALL_TIMEOUT)
                            .map(|listed| {
                                listed
                                    .workers
                                    .into_iter()
                                    .filter_map(|worker| {
                                        Some(wire::WorkerAddress {
                                            url: worker.app_url?,
                                            id: worker.id,
                                            name: worker.name,
                                        })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    let mut state = shared.hub.lock();
                    state.quiet = quiet;
                    state.workers = workers;
                }
                thread::sleep(every);
            }
        })?;
    Ok(())
}
