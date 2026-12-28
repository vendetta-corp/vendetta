//! The coordinator's ntfy and webhooks (docs/dev/coordinator-apps.md,
//! "ntfy and webhooks"): their calls answered here. The alerts are the joined
//! lists' (`joined.rs`). What a worker does is asked of it on a channel with the
//! plugin's rights there, never the owner's.

use super::{
    link::Link,
    plugins::{self, Channel},
    serve::Coordinator,
};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    time::{Duration, Instant},
};
use vendetta_people::people::remote::run_time;
use vendetta_protocol::{
    Welcome,
    rpc::{
        coordinator::{COORDINATOR_UNREACHABLE, WORKER_UNCERTAIN},
        plugins::{DeliverNotifications, ListNotifications, NotificationDelivered},
        schedules::TriggerSchedule,
    },
};

const NTFY: &str = "ntfy";
const WEBHOOKS: &str = "webhooks";

/// How long a worker has to take what is only told it.
const TOLD: Duration = Duration::from_secs(10);

pub(super) fn serves(plugin: &str) -> bool {
    [NTFY, WEBHOOKS].contains(&plugin)
}

/// How long opening them holds up ntfy: a slow worker's comes after.
const OPENS: Duration = Duration::from_secs(1);

/// How long after a worker did not take one it is tried again.
const AGAIN: Duration = Duration::from_secs(30);

/// The channels on which the coordinator's ntfy delivers each worker's alerts,
/// by worker: a worker keeps its alerts, and a test there waits for ntfy, while
/// one is open.
#[derive(Default)]
pub struct Delivering(Mutex<Held>);

#[derive(Default)]
struct Held {
    /// The connections of ntfy's that deliver.
    connections: usize,
    channels: HashMap<String, Delivery>,
}

/// A worker's, on a thread of its own, so that a slow one holds up no other's.
struct Delivery {
    link: Arc<Link>,
    since: Instant,
    /// What was delivered, for the worker to hear; closed when it did not
    /// take the channel, or it broke.
    reports: Sender<Value>,
    ended: Arc<AtomicBool>,
}

impl Delivery {
    fn open(worker: &str, link: &Arc<Link>, opened: Sender<()>) -> Result<Self> {
        let (reports, told) = mpsc::channel();
        let ended = Arc::<AtomicBool>::default();
        let (id, over, ending) = (worker.to_owned(), link.clone(), ended.clone());
        vendetta_instance::Builder::new()
            .name("coord-ntfy".into())
            .spawn(move || {
                let delivers = || -> Result<()> {
                    let mut channel = Channel::open(&over, &id, NTFY)?;
                    channel.call("deliver_notifications", json!({}), TOLD)?;
                    drop(opened);
                    for report in told {
                        let answer = channel.call("notification_delivered", report, TOLD);
                        if channel.broken() {
                            answer?;
                        }
                    }
                    Ok(())
                };
                if let Err(error) = delivers() {
                    eprintln!("Coordinator: ntfy at worker {id}: {error:#}");
                }
                ending.store(true, Ordering::Release);
            })?;
        Ok(Self {
            link: link.clone(),
            since: Instant::now(),
            reports,
            ended,
        })
    }

    /// Whether it is to be opened anew.
    fn over(&self) -> bool {
        self.ended.load(Ordering::Acquire) && self.since.elapsed() >= AGAIN
    }
}

impl Delivering {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    /// One more connection of ntfy's delivers, until [`Self::end`].
    pub(super) fn begin(&self, coordinator: &Coordinator) {
        self.held().connections += 1;
        self.open(coordinator);
    }

    /// Opens one to every linked worker that has none on its link, while ntfy
    /// delivers.
    fn open(&self, coordinator: &Coordinator) {
        let linked = plugins::linked(coordinator);
        let (opened, all) = mpsc::channel();
        {
            let mut held = self.held();
            if held.connections == 0 {
                return;
            }
            held.channels.retain(|id, delivery| {
                let same = |(worker, now): &(String, Arc<Link>)| {
                    worker == id && Arc::ptr_eq(now, &delivery.link)
                };
                !delivery.over() && linked.iter().any(same)
            });
            for (id, link) in linked {
                if held.channels.contains_key(&id) || link.hangs() {
                    continue;
                }
                match Delivery::open(&id, &link, opened.clone()) {
                    Ok(delivery) => {
                        held.channels.insert(id, delivery);
                    }
                    Err(error) => eprintln!("Coordinator: ntfy at worker {id}: {error:#}"),
                }
            }
        }
        // It ends once each let go of its end, open or not.
        drop(opened);
        let _ = all.recv_timeout(OPENS);
    }

    /// A connection of ntfy's that delivered ended.
    pub(super) fn end(&self) {
        let mut held = self.held();
        held.connections = held.connections.saturating_sub(1);
        if held.connections == 0 {
            held.channels.clear();
        }
    }
}

/// One call of `plugin`'s.
pub(super) fn answer(
    coordinator: &Arc<Coordinator>,
    plugin: &str,
    method: &str,
    params: Value,
) -> Result<Value> {
    Ok(match (plugin, method) {
        (_, "hello") => serde_json::to_value(Welcome {
            protocol: vendetta_protocol::PROTOCOL,
            tmux_socket: Default::default(),
            build: coordinator.registry.build().clone(),
        })?,
        (_, "report_health") => json!({}),
        (_, vendetta_protocol::secrets::SECRET_CONFIG) => {
            plugins::secret_config(coordinator, plugin, params)?
        }
        (_, method) if vendetta_secrets::plugin_api::serves(method) => {
            super::plugin_secrets::serve(coordinator, plugin, method, params)?
        }
        (NTFY, "deliver_notifications") => {
            let _: DeliverNotifications = serde_json::from_value(params)?;
            json!({})
        }
        // Read again when a worker links, so its channel is opened then.
        (NTFY, "notifications") => {
            let _: ListNotifications = serde_json::from_value(params)?;
            coordinator.delivering.open(coordinator);
            let mut listed = coordinator.joined.answer(coordinator, "notifications");
            json!({"notifications": listed["notifications"].take()})
        }
        (NTFY, "notification_delivered") => delivered(coordinator, serde_json::from_value(params)?),
        (WEBHOOKS, "trigger_schedule") => trigger(coordinator, serde_json::from_value(params)?)?,
        _ => bail!("{method} is not served to a coordinator's {plugin}"),
    })
}

/// Tells the worker whose alert it is: once its list has come, when that is on
/// its way, while ntfy goes on.
fn delivered(coordinator: &Arc<Coordinator>, report: NotificationDelivered) -> Value {
    let (joined, id) = (&coordinator.joined, report.id);
    let its = move |worker: &str| super::joins::alert_id(worker, id) == id;
    let comes = |most| joined.wait(coordinator, "notifications", most, its);
    if joined
        .own_number(coordinator, "notifications", id)
        .is_some()
        || comes(Duration::ZERO).is_none()
    {
        tell_delivered(coordinator, &report);
        return json!({});
    }
    let coordinator = coordinator.clone();
    let waits = vendetta_instance::Builder::new().name("coord-delivered".into());
    let waits = waits.spawn(move || {
        let most = super::joined::longest_wait();
        (coordinator.joined).wait(&coordinator, "notifications", most, its);
        coordinator.delivering.open(&coordinator);
        tell_delivered(&coordinator, &report);
    });
    if let Err(error) = waits {
        eprintln!("Coordinator: a delivery was not reported: {error}");
    }
    json!({})
}

fn tell_delivered(coordinator: &Coordinator, report: &NotificationDelivered) {
    let own = (coordinator.joined).own_number(coordinator, "notifications", report.id);
    let held = coordinator.delivering.held();
    // One off now is not told, and lists it as due: only a coordinator that
    // starts anew before it expires sends it again.
    if let Some((worker, id)) = own
        && let Some(delivery) = held.channels.get(&worker)
    {
        let report = json!({"id": id, "delivered": report.delivered});
        let _ = delivery.reports.send(report);
    }
}

/// Runs a schedule through the first worker that answers, the Master's first:
/// it knows which one the schedule runs on. `coordinator_unreachable` while
/// none was given it.
fn trigger(coordinator: &Coordinator, run: TriggerSchedule) -> Result<Value> {
    let run = serde_json::to_value(run)?;
    let within = run_time("trigger_schedule", &run);
    let mut why = "no worker is linked".to_owned();
    for (worker, link) in plugins::linked(coordinator) {
        let mut channel = match Channel::open(&link, &worker, WEBHOOKS) {
            Ok(channel) => channel,
            Err(error) => {
                why = format!("worker {worker} did not answer: {error:#}");
                continue;
            }
        };
        let answer = channel.call("trigger_schedule", run, within);
        return match answer {
            // Given it: whatever it did not reach, some of it may have run.
            Err(error)
                if channel.broken()
                    || format!("{error:#}").starts_with(COORDINATOR_UNREACHABLE) =>
            {
                Err(error).context(WORKER_UNCERTAIN)
            }
            answer => answer,
        };
    }
    bail!("{COORDINATOR_UNREACHABLE}: {why}; try again")
}
