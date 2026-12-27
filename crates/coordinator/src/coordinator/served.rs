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
    sync::{Arc, Mutex},
    time::Duration,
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

/// The channels on which the coordinator's ntfy delivers each worker's alerts,
/// by worker: a worker keeps its alerts, and a test there waits for ntfy, while
/// one is open.
#[derive(Default)]
pub struct Delivering(Mutex<HashMap<String, (Arc<Link>, Channel)>>);

impl Delivering {
    /// Opens one to every linked worker that has none on its link.
    fn open(&self, coordinator: &Coordinator) {
        let mut held = self.0.lock().unwrap();
        let linked = plugins::linked(coordinator);
        held.retain(|id, (link, channel)| {
            let same = |(worker, now): &(String, Arc<Link>)| worker == id && Arc::ptr_eq(now, link);
            !channel.broken() && linked.iter().any(same)
        });
        for (id, link) in linked {
            if held.contains_key(&id) || link.hangs() {
                continue;
            }
            let opened = Channel::open(&link, &id, NTFY).and_then(|mut channel| {
                channel.call("deliver_notifications", json!({}), TOLD)?;
                Ok(channel)
            });
            match opened {
                Ok(channel) => {
                    held.insert(id, (link, channel));
                }
                Err(error) => eprintln!("Coordinator: ntfy at worker {id}: {error:#}"),
            }
        }
    }

    /// Its ntfy ended.
    pub(super) fn end(&self) {
        self.0.lock().unwrap().clear();
    }
}

/// One call of `plugin`'s.
pub(super) fn answer(
    coordinator: &Coordinator,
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
            coordinator.delivering.open(coordinator);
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

/// Tells the worker whose alert it is.
fn delivered(coordinator: &Coordinator, report: NotificationDelivered) -> Value {
    let own = (coordinator.joined).own_number(coordinator, "notifications", report.id);
    let mut held = coordinator.delivering.0.lock().unwrap();
    // One off now is not told, and lists it as due: only a coordinator that
    // starts anew before it expires sends it again.
    if let Some((worker, id)) = own
        && let Some((_, channel)) = held.get_mut(&worker)
    {
        let report = json!({"id": id, "delivered": report.delivered});
        if let Err(error) = channel.call("notification_delivered", report, TOLD) {
            eprintln!("Coordinator: ntfy at worker {worker}: {error:#}");
        }
    }
    json!({})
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
