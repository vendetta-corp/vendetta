//! The hub's `voice` service on a worker connection of its own: the
//! provider's and brain's calls, the `services` event that tells when one
//! goes, and the tick that ends calls at their limit.
use super::Hub;
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::{Event, ServiceCall, Topic};
use vendetta_protocol_rt::{Client, Heartbeat, QUIET};

pub(crate) const SERVICE: &str = "voice";
const TICK: Duration = Duration::from_millis(500);

/// The service's methods (docs/protocol.md, "Voice calls").
fn declaration() -> Value {
    let method = |name: &str, deadline_ms: u64, max_args: usize| {
        json!({"name": name, "callers": ["plugin"], "deadline_ms": deadline_ms,
               "max_args": max_args, "max_calls": 8})
    };
    json!([{"name": SERVICE, "methods": [
        method("live", 2000, 1024),
        method("phase", 1000, 1024),
        method("event", 1000, super::hub::MAX_EVENT + 1024),
        method("focus", 2000, 1024),
        method("ended", 2000, 1024),
    ]}])
}

/// Serves `voice` until `stop`, connecting again when the worker's
/// connection drops; a call in progress ends then.
pub(crate) fn start(control: PathBuf, hub: Arc<Hub>, stop: Arc<AtomicBool>) -> Result<()> {
    thread::Builder::new()
        .name("app-voice-calls".into())
        .spawn(move || {
            let heartbeat = Heartbeat::new("app voice calls", Duration::from_secs(60));
            // Said once for each reason, not every second no worker is linked.
            let mut said = String::new();
            while !stop.load(Ordering::Acquire) {
                heartbeat.beat();
                match connect(&control) {
                    Ok(client) => {
                        said.clear();
                        serve(client, &hub, &stop, &heartbeat);
                    }
                    Err(error) => {
                        let why = format!("{error:#}");
                        if said != why {
                            eprintln!("voice calls: {why}");
                            said = why;
                        }
                    }
                }
                hub.worker_gone();
                thread::sleep(Duration::from_secs(1));
            }
        })?;
    Ok(())
}

fn connect(control: &std::path::Path) -> Result<Client> {
    let client = Client::connect(control, "app-voice")?;
    client.subscribe(&[Topic::ServiceCalls, Topic::Services])?;
    client.call("set_services", json!({"services": declaration()}))?;
    Ok(client)
}

fn serve(client: Client, hub: &Arc<Hub>, stop: &AtomicBool, heartbeat: &Heartbeat) {
    let client = Arc::new(client);
    hub.started.follow(&client);
    let mut ticked = Instant::now();
    while !stop.load(Ordering::Acquire) && !client.closed() {
        heartbeat.beat();
        // A call that starts wakes it.
        let wait = if hub.in_call() { TICK } else { QUIET };
        let event = client.next_event(wait);
        // The wait counts against no call to the worker.
        heartbeat.beat();
        match event {
            Ok(Some(Event::ServiceCall { call, service })) if service == SERVICE => {
                let Ok(taken) = client
                    .call("service_take", json!({"call": call}))
                    .and_then(|taken| Ok(serde_json::from_value::<ServiceCall>(taken)?))
                else {
                    continue;
                };
                // The worker bounds the calls in flight; none waits on another.
                let (client, hub) = (client.clone(), hub.clone());
                let _ = thread::Builder::new()
                    .name("app-voice-call".into())
                    .spawn(move || {
                        let plugin = taken.caller.plugin.as_deref();
                        let reply = match hub.serve(&taken.method, &taken.args, plugin) {
                            Ok(result) => json!({"call": call, "result": result}),
                            Err(error) => json!({"call": call, "error": format!("{error:#}")}),
                        };
                        let _ = client.call("service_reply", reply);
                    });
            }
            Ok(Some(Event::Services)) => hub.services_changed(),
            Ok(_) => {}
            Err(_) => break,
        }
        if ticked.elapsed() >= TICK {
            ticked = Instant::now();
            hub.tick(ticked);
        }
    }
}
