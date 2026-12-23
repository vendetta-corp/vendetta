//! Voice calls' provider (docs/protocol.md, "Voice calls"): ElevenLabs'
//! Speech Engine hears the owner and speaks. It keeps the engine, mints each
//! call's signed URL, takes ElevenLabs' upstream connection, and carries
//! turns between it and the brain. Audio never passes through here; nothing
//! said is kept or logged.
mod call;
mod engine;
mod jwt;
mod provider;
mod settings;
mod upstream;

use anyhow::Result;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::AtomicBool,
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_plugin_rt::{checked_table, control_socket};
use vendetta_protocol::{Event, ServiceCall, Topic};
use vendetta_protocol_rt::{Client, Heartbeat};

/// This plugin's name, and its service's.
pub(crate) const PLUGIN: &str = "voice-elevenlabs";
/// How long a call this plugin makes to the hub or the brain waits.
const CALL_WAIT: Duration = Duration::from_secs(2);

/// The worker connection the provider calls the hub and brain on: posted
/// calls go in order on a thread of their own.
struct ClientWorker {
    client: Arc<Client>,
    posted: std::sync::Mutex<Sender<(String, String, Value)>>,
}

fn service_call(client: &Client, service: &str, method: &str, args: Value) -> Result<Value> {
    client.call_timeout(
        "service_call",
        json!({"service": service, "method": method, "args": args,
               "deadline_ms": CALL_WAIT.as_millis() as u64}),
        CALL_WAIT + Duration::from_secs(1),
    )
}

impl ClientWorker {
    fn start(client: Arc<Client>) -> Result<Self> {
        let (posted, queue): (_, Receiver<(String, String, Value)>) = channel();
        let sender = client.clone();
        thread::Builder::new()
            .name("voice-posted".into())
            .spawn(move || {
                for (service, method, args) in queue {
                    // Never resent: a lost call is the other side's to notice.
                    if service_call(&sender, &service, &method, args).is_err() {
                        eprintln!("Voice call: {service} {method} failed");
                    }
                }
            })?;
        Ok(Self {
            client,
            posted: std::sync::Mutex::new(posted),
        })
    }
}

impl call::Worker for ClientWorker {
    fn post(&self, service: &str, method: &str, args: Value) {
        let _ = self.posted.lock().unwrap_or_else(|p| p.into_inner()).send((
            service.into(),
            method.into(),
            args,
        ));
    }

    fn serving(&self, service: &str) -> Option<String> {
        let listed = self
            .client
            .call_timeout("services", json!({}), CALL_WAIT)
            .ok()?;
        listed["services"]
            .as_array()?
            .iter()
            .find(|listed| listed["name"] == service)?["plugin"]
            .as_str()
            .map(str::to_owned)
    }

    fn public_address(&self) -> Option<String> {
        let address = self
            .client
            .call_timeout("public_address", json!({"name": "voice"}), CALL_WAIT)
            .ok()?;
        address["url"].as_str().map(str::to_owned)
    }
}

fn main() {
    vendetta_protocol_rt::run_main("vendetta-voice-elevenlabs", run);
}

fn run() -> Result<()> {
    let explicit = vendetta_plugin_rt::config_flag(
        "vendetta-voice-elevenlabs",
        env!("CARGO_PKG_VERSION"),
        "Voice calls' provider for Vendetta; started by the notification worker",
    );
    vendetta_protocol_rt::supervise()?;
    let settings = checked_table(explicit.as_deref(), PLUGIN, settings::Settings::validate)?
        .settings
        .ok_or_else(|| anyhow::anyhow!("[plugins.{PLUGIN}] needs token and voice"))?;
    let stop = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(call::Calls::new());
    let listen = upstream::start(settings.listen, calls.clone(), stop.clone())?;
    let client = Arc::new(Client::connect(&control_socket()?, PLUGIN)?);
    // Subscribed before declaring, so no call is missed.
    client.subscribe(&[Topic::ServiceCalls])?;
    client.call(
        "set_services",
        json!({"services": [provider::declaration()]}),
    )?;
    if settings.public_url.is_none() {
        // Held while this connection lives; the exposing plugin serves it.
        let asked = client.call(
            "expose_public",
            json!({"name": "voice", "port": listen.port(), "path": upstream::PATH}),
        );
        if let Err(error) = asked {
            eprintln!("Voice calls have no public address yet: {error:#}");
        }
    }
    let worker = Arc::new(ClientWorker::start(client.clone())?);
    let provider = Arc::new(provider::Provider::new(
        &settings,
        Arc::new(engine::ElevenLabs::new(&settings)?),
        calls.clone(),
        worker,
    ));
    provider.provision_soon(stop.clone());
    client.call("report_health", json!({"state": "running"}))?;
    let heartbeat = Heartbeat::new("Voice provider", Duration::from_secs(120));
    while heartbeat.running(&client)? {
        // Short, so the worker's SIGTERM ends it within a quarter second.
        if let Some(Event::ServiceCall { call, service }) =
            client.next_event(Duration::from_millis(250))?
            && service == PLUGIN
        {
            let (client, provider) = (client.clone(), provider.clone());
            let _ = thread::Builder::new()
                .name("voice-call".into())
                .spawn(move || serve(&client, &provider, call));
        }
        calls.tick(Instant::now());
    }
    for call in calls.all() {
        call.end(Some("failed"));
    }
    stop.store(true, std::sync::atomic::Ordering::Release);
    Ok(())
}

/// Reads one call and answers it, once.
fn serve(client: &Client, provider: &provider::Provider, call: u64) {
    let Ok(taken) = client
        .call("service_take", json!({"call": call}))
        .and_then(|taken| Ok(serde_json::from_value::<ServiceCall>(taken)?))
    else {
        return;
    };
    let reply = match provider.serve(&taken.method, &taken.args, taken.caller.plugin.as_deref()) {
        Ok(result) => json!({"call": call, "result": result}),
        Err(error) => json!({"call": call, "error": format!("{error:#}")}),
    };
    let _ = client.call("service_reply", reply);
}
