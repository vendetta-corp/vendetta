//! The coordinator's control socket's clients, the owner's and its proxy
//! plugins': each parked between its requests ([`vendetta_base::park`]),
//! answered on the call pool one request at a time, in order; its events
//! go out on the one events writer ([`vendetta_base::conduit`]), which no
//! slow reader holds up. The app's connections are `app.rs`'s.

use super::serve::Coordinator;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::BufReader,
    os::unix::net::UnixStream,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_agents::agents::owner::Gate;
use vendetta_base::{
    conduit::{Conduit, Outgoing, Reply, respond},
    park::{self, Frames, Park},
};
use vendetta_plugins::Supervision;
use vendetta_protocol::{
    Event, Frame, Subscribe, Topic, Welcome,
    rpc::coordinator::{
        CoordinatorInvite, CoordinatorRemove, ListReleases, ListReleasesReply, ListWorkers,
        ListWorkersReply, PluginRuns, RolloutStart, RolloutStatus, RolloutStatusReply,
        WorkerSetIcon,
    },
};

/// How long a client may take to send a frame it began.
const STALLED: Duration = Duration::from_secs(30);

/// Control connections subscribed to events.
#[derive(Default)]
pub(super) struct Subscribers(Mutex<Vec<(Weak<Conduit>, Vec<Topic>)>>);

impl Subscribers {
    /// What a client here asks to be told of. Of groups only the owner's app is, which has
    /// connections of its own (`app.rs`).
    fn add(&self, conduit: &Arc<Conduit>, params: Value) -> Result<Value> {
        let subscribe: Subscribe = serde_json::from_value(params)?;
        ensure!(
            !subscribe.topics.contains(&Topic::Groups),
            "owner_only: the topic of groups is for the owner's app"
        );
        self.follow(conduit, subscribe.topics);
        Ok(json!({}))
    }

    /// Has `conduit` told of the events of `topics`.
    pub(super) fn follow(&self, conduit: &Arc<Conduit>, topics: Vec<Topic>) {
        let subscriber = (Arc::downgrade(conduit), topics);
        self.0.lock().unwrap().push(subscriber);
    }

    pub(super) fn publish(&self, event: &Event) {
        let topic = event.topic();
        let mut subscribers = self.0.lock().unwrap();
        subscribers.retain(|(conduit, topics)| match conduit.upgrade() {
            Some(conduit) => !topics.contains(&topic) || conduit.queue(event),
            None => false,
        });
    }
}

/// Where the clients wait, and what they share.
pub(super) struct Clients {
    pub(super) park: Arc<Park<Client>>,
    pub(super) outgoing: Arc<Outgoing>,
    pub(super) subscribers: Arc<Subscribers>,
    /// Clients open now, parked or answered.
    pub(super) open: Arc<AtomicUsize>,
}

impl Clients {
    /// Parks `stream`, a client whose peer is `pid`: one of the proxy
    /// plugins `proxy` names, the `provider`, the plugin `served`, else the
    /// owner's or an agent's.
    pub(super) fn add(
        &self,
        stream: UnixStream,
        pid: u32,
        proxy: Option<String>,
        provider: Option<String>,
        served: Option<String>,
        coordinator: &Arc<Coordinator>,
    ) -> Result<()> {
        let stalled = vendetta_protocol::deadline("CONTROL_STALLED", STALLED);
        let conduit = Conduit::new(&stream, &self.outgoing)?;
        self.open.fetch_add(1, Ordering::AcqRel);
        self.park.add(Client {
            reader: BufReader::new(Frames {
                stream,
                stalled,
                deadline: Instant::now() + stalled,
            }),
            conduit,
            coordinator: coordinator.clone(),
            subscribers: self.subscribers.clone(),
            kind: match (proxy, provider, served) {
                (_, _, Some(plugin)) => Kind::Served {
                    plugin,
                    delivers: false,
                },
                (Some(plugin), _, _) => Kind::Proxy {
                    plugin,
                    watch: None,
                },
                (None, Some(plugin), _) => Kind::Provider {
                    plugin,
                    connection: NEXT_PROVIDER.fetch_add(1, Ordering::AcqRel),
                },
                (None, None, None) => Kind::Owner {
                    gate: Gate::new(pid),
                    pid,
                },
            },
            buf: Reply::default(),
            open: self.open.clone(),
        });
        Ok(())
    }
}

/// One client, parked between its requests.
pub(super) struct Client {
    reader: BufReader<Frames>,
    conduit: Arc<Conduit>,
    coordinator: Arc<Coordinator>,
    subscribers: Arc<Subscribers>,
    kind: Kind,
    buf: Reply,
    open: Arc<AtomicUsize>,
}

/// The services registry's number for each provider plugin's connection.
static NEXT_PROVIDER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

enum Kind {
    /// A password manager the coordinator runs, or the plugin that picks for
    /// Auto: it serves `secrets-SCHEME` or `places` through the services
    /// registry, as on a worker (`plugin_secrets.rs`).
    Provider {
        plugin: String,
        connection: u64,
    },
    Owner {
        gate: Gate,
        pid: u32,
    },
    /// Its ntfy or webhooks (`served.rs`).
    Served {
        plugin: String,
        /// Its ntfy delivers over this one, not another that reads its token.
        delivers: bool,
    },
    /// The coordinator's Claude or git proxy, answered here.
    Proxy {
        plugin: String,
        /// Once it subscribed: a change in the enrolled workers or in a
        /// worker's targets is told as `proxy_targets`, so a new target is
        /// served within a moment.
        watch: Option<Watch>,
    },
}

struct Watch {
    told: (BTreeSet<String>, u64),
    next: Instant,
}

impl park::Connection for Client {
    fn fd(&self) -> std::os::fd::BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.reader.get_ref().stream.as_fd()
    }

    fn serve(&mut self) -> bool {
        if let Kind::Proxy {
            watch: Some(watch), ..
        } = &mut self.kind
            && Instant::now() >= watch.next
        {
            watch.next = Instant::now() + super::proxies::WATCH;
            let now = super::proxies::watched(&self.coordinator);
            if now != watch.told {
                watch.told = now;
                self.conduit.queue(&Event::ProxyTargets);
            }
        }
        loop {
            // Due, or answered all it sent: parked again.
            if self.reader.buffer().is_empty() && !park::readable_now(self.fd()) {
                return true;
            }
            let frames = self.reader.get_mut();
            frames.deadline = Instant::now() + frames.stalled;
            let frame = match vendetta_protocol::read_frame(&mut self.reader) {
                Ok(Some(frame)) => frame,
                Ok(None) => return false,
                Err(error) => {
                    eprintln!("Coordinator: a client: {error:#}");
                    return false;
                }
            };
            let Frame::Request { id, method, params } = frame else {
                continue;
            };
            let result = match &mut self.kind {
                Kind::Owner { gate, pid } => control(
                    &self.coordinator,
                    &self.subscribers,
                    &self.conduit,
                    gate,
                    *pid,
                    &method,
                    params,
                ),
                Kind::Provider { plugin, connection } => {
                    if method == "hello" {
                        serde_json::to_value(Welcome {
                            protocol: vendetta_protocol::PROTOCOL,
                            tmux_socket: Default::default(),
                            build: self.coordinator.registry.build().clone(),
                        })
                        .map_err(Into::into)
                    } else if method == "subscribe" {
                        self.subscribers.add(&self.conduit, params)
                    } else {
                        super::plugin_secrets::provider_answer(*connection, plugin, &method, params)
                    }
                }
                Kind::Served { .. } if method == "subscribe" => {
                    self.subscribers.add(&self.conduit, params)
                }
                Kind::Served { plugin, delivers } => {
                    let answer = super::served::answer(&self.coordinator, plugin, &method, params);
                    if method == "deliver_notifications" && answer.is_ok() && !*delivers {
                        *delivers = true;
                        self.coordinator.delivering.begin(&self.coordinator);
                    }
                    answer
                }
                Kind::Proxy { plugin, watch } => {
                    let result = super::proxies::answer(&self.coordinator, plugin, &method, params);
                    if method == "subscribe" && watch.is_none() {
                        *watch = Some(Watch {
                            told: super::proxies::watched(&self.coordinator),
                            next: Instant::now() + super::proxies::WATCH,
                        });
                    }
                    result
                }
            };
            if respond(&self.conduit, &mut self.buf, id, result).is_err() {
                return false;
            }
        }
    }

    fn idle(&mut self) {}

    fn due(&self) -> Option<Instant> {
        match &self.kind {
            Kind::Proxy {
                watch: Some(watch), ..
            } => Some(watch.next),
            _ => None,
        }
    }

    fn end(self) {
        if let Kind::Provider { connection, .. } = &self.kind {
            vendetta_plugins::services::forget(*connection);
        }
        if matches!(&self.kind, Kind::Served { delivers: true, .. }) {
            self.coordinator.delivering.end();
        }
        self.conduit.close();
        // Its peer sees the end, though the events writer holds a clone.
        let _ = self
            .reader
            .get_ref()
            .stream
            .shutdown(std::net::Shutdown::Both);
        self.open.fetch_sub(1, Ordering::AcqRel);
    }
}

/// One request of a client's, the owner's or an agent's.
fn control(
    coordinator: &Arc<Coordinator>,
    subscribers: &Subscribers,
    conduit: &Arc<Conduit>,
    gate: &Gate,
    pid: u32,
    method: &str,
    params: Value,
) -> Result<Value> {
    match method {
        "hello" => Ok(serde_json::to_value(Welcome {
            protocol: vendetta_protocol::PROTOCOL,
            tmux_socket: Default::default(),
            build: coordinator.registry.build().clone(),
        })?),
        // Another plugin of the coordinator's reading a `{ secret }` its table names.
        vendetta_protocol::secrets::SECRET_CONFIG => {
            let plugin = coordinator
                .supervision
                .plugin(pid)
                .context("secret_config is a plugin's")?;
            super::plugins::secret_config(coordinator, &plugin, params)
        }
        "subscribe" => subscribers.add(conduit, params),
        "list_workers" => {
            let _: ListWorkers = serde_json::from_value(params)?;
            let mut workers = coordinator.registry.list();
            let sandboxes = super::serve::linked_sandboxes(coordinator);
            for worker in &mut workers {
                worker.leases = coordinator.leases.held_by(&worker.id);
                worker.sandboxes = sandboxes.get(&worker.id).cloned().unwrap_or_default();
            }
            Ok(serde_json::to_value(ListWorkersReply { workers })?)
        }
        "plugin_runs" => {
            owner(&coordinator.supervision, gate, pid, method)?;
            let _: PluginRuns = serde_json::from_value(params)?;
            Ok(serde_json::to_value(super::leases::runs(coordinator))?)
        }
        "coordinator_invite" => {
            owner(&coordinator.supervision, gate, pid, method)?;
            let invite: CoordinatorInvite = serde_json::from_value(params)?;
            Ok(serde_json::to_value(
                coordinator.invites.invite(invite.name)?,
            )?)
        }
        "list_releases" => {
            owner(&coordinator.supervision, gate, pid, method)?;
            let _: ListReleases = serde_json::from_value(params)?;
            Ok(serde_json::to_value(ListReleasesReply {
                releases: coordinator.rollouts.list(),
            })?)
        }
        "rollout_start" => {
            owner(&coordinator.supervision, gate, pid, method)?;
            let start: RolloutStart = serde_json::from_value(params)?;
            Ok(serde_json::to_value(
                coordinator
                    .rollouts
                    .start(&coordinator.registry, &start.revision)?,
            )?)
        }
        "rollout_status" => {
            let _: RolloutStatus = serde_json::from_value(params)?;
            Ok(serde_json::to_value(RolloutStatusReply {
                rollout: coordinator.rollouts.status(),
            })?)
        }
        "worker_set_icon" => {
            owner(&coordinator.supervision, gate, pid, method)?;
            let set: WorkerSetIcon = serde_json::from_value(params)?;
            coordinator.registry.set_icon(&set.id, set.icon)?;
            Ok(json!({}))
        }
        "coordinator_remove" => {
            owner(&coordinator.supervision, gate, pid, method)?;
            let remove: CoordinatorRemove = serde_json::from_value(params)?;
            super::serve::remove_worker(coordinator, &remove.id, true)?;
            Ok(serde_json::to_value(
                vendetta_protocol::rpc::control::Done {},
            )?)
        }
        _ => bail!(
            "Unknown method {method}: this is a coordinator, which serves list_workers, worker_set_icon, coordinator_invite, coordinator_remove, list_releases, rollout_start, and rollout_status"
        ),
    }
}

fn worker_supervised_path() -> std::path::PathBuf {
    vendetta_protocol_rt::state_directory()
        .join("plugins")
        .join("supervised.json")
}

/// The owner, on a coordinator: a caller no agent runs (docs/dev/coordinator.md), and of its
/// plugins or this computer's worker's plugins, only one that speaks for them.
fn owner(supervision: &Supervision, gate: &Gate, pid: u32, method: &str) -> Result<()> {
    owner_with_worker_plugins(supervision, &worker_supervised_path(), gate, pid, method)
}

fn owner_with_worker_plugins(
    supervision: &Supervision,
    worker_plugins: &std::path::Path,
    gate: &Gate,
    pid: u32,
    method: &str,
) -> Result<()> {
    if let Some((plugin, manifest)) = supervision.supervised(pid) {
        ensure!(
            manifest.approves_secrets,
            "owner_only: {method} is the owner's, not the plugin {plugin}'s"
        );
    } else if let Some((plugin, approves_secrets)) =
        vendetta_plugins::supervised_in_file(worker_plugins, pid)
    {
        ensure!(
            approves_secrets,
            "owner_only: {method} is the owner's, not the plugin {plugin}'s"
        );
    }
    gate.not_agent()
        .map_err(|refusal| anyhow::anyhow!("{method} is the owner's: {refusal}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_is_told_of_no_group() {
        let (stream, _peer) = UnixStream::pair().unwrap();
        let conduit = Conduit::new(&stream, &Arc::new(Outgoing::default())).unwrap();
        let subscribers = Subscribers::default();
        let asks = |topics: &[Topic]| subscribers.add(&conduit, json!({"topics": topics}));
        let refused = asks(&[Topic::Agents, Topic::Groups]).unwrap_err();
        assert!(refused.to_string().starts_with("owner_only: "));
        assert!(subscribers.0.lock().unwrap().is_empty());
        asks(&[Topic::Agents]).unwrap();
        assert_eq!(subscribers.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn of_its_plugins_only_one_that_speaks_for_the_owner_is_taken_for_them() {
        let pid = std::process::id();
        let asked = |plugin: Option<&str>| {
            let supervision = Supervision::default();
            if let Some(name) = plugin {
                let manifest = vendetta_plugins::shipped_manifest(name).unwrap();
                let start = vendetta_protocol_rt::process::process_start(pid);
                supervision.trust(name, manifest, pid, start);
            }
            // Whether an agent runs this test is the gate's to say, in other words.
            let answer = owner(&supervision, &Gate::new(pid), pid, "coordinator_remove");
            answer.is_err_and(|error| error.to_string().starts_with("owner_only: "))
        };
        for (plugin, refused) in [
            (None, false),
            (Some("app"), false),
            (Some("telegram"), false),
            (Some("discord"), false),
            (Some("ntfy"), true),
            (Some("tools"), true),
            (Some("git-proxy"), true),
        ] {
            assert_eq!(asked(plugin), refused, "{plugin:?}");
        }
    }

    #[test]
    fn worker_supervised_plugins_are_treated_as_plugins() {
        let dir = tempfile::tempdir().unwrap();
        let state_file = dir.path().join("supervised.json");
        let pid = std::process::id();
        let start = vendetta_protocol_rt::process::process_start(pid);
        let worker_supervision = Supervision::default().with_state_file(state_file.clone());
        let coord_supervision = Supervision::default();

        vendetta_instance::Instance::new("coord-worker-plugins-test").run(|| {
            for (plugin, refused) in [
                ("speech", true),
                ("forges", true),
                ("telegram", false),
                ("discord", false),
            ] {
                let manifest = vendetta_plugins::shipped_manifest(plugin).unwrap();
                worker_supervision.trust(plugin, manifest, pid, start.clone());
                let answer = owner_with_worker_plugins(
                    &coord_supervision,
                    &state_file,
                    &Gate::new(pid),
                    pid,
                    "coordinator_remove",
                );
                assert_eq!(
                    answer.is_err_and(|error| error.to_string().starts_with("owner_only: ")),
                    refused,
                    "{plugin}"
                );
                worker_supervision.revoke(pid, &start);
            }

            let answer = owner_with_worker_plugins(
                &coord_supervision,
                &state_file,
                &Gate::new(pid),
                pid,
                "coordinator_remove",
            );
            assert!(!answer.is_err_and(|error| error.to_string().starts_with("owner_only: ")));
        });
    }
}
