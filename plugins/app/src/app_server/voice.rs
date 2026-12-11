//! A device's voice call frames, and the app's side of the hub: its
//! devices, its chats, and the worker's services.
use super::*;
use std::sync::Weak;

/// Starts the hub: the `voice` service when `[plugins.app.voice]` names
/// both services, and the device frames either way.
pub(super) fn start_hub(shared: &Arc<Shared>, calls: Option<crate::voice::Calls>) -> Result<()> {
    let configured = calls.is_some();
    let ports: Arc<dyn crate::voice::Ports> = Arc::new(AppPorts {
        shared: Arc::downgrade(shared),
    });
    let hub = Arc::new(crate::voice::Hub::new(ports, calls));
    let _ = shared.voice.set(hub.clone());
    if configured {
        crate::voice::service::start(shared.control.clone(), hub, shared.stop.clone())?;
    }
    Ok(())
}

pub(super) fn voice_configured(shared: &Shared) -> bool {
    shared.voice.get().is_some_and(|hub| hub.configured())
}

/// A device's connection ended: so does its call.
pub(super) fn voice_closed(shared: &Shared, connection: u64) {
    if let Some(hub) = shared.voice.get() {
        hub.closed(connection);
    }
}

fn hub(shared: &Shared) -> Result<Arc<crate::voice::Hub>> {
    shared
        .voice
        .get()
        .cloned()
        .context("Voice calls aren't set up")
}

fn id_field(value: &str, what: &'static str) -> Result<()> {
    ensure!(!value.is_empty() && value.len() <= 64, "{what}");
    Ok(())
}

pub(super) fn handle_voice(
    shared: &Arc<Shared>,
    connection: u64,
    kind: &str,
    value: &Value,
) -> Result<Option<Value>> {
    let hub = hub(shared)?;
    match kind {
        "voice_start" => {
            let request: wire::VoiceCallStart = read_frame(value, "Invalid voice request")?;
            id_field(&request.request, "Missing request ID")?;
            if let Some(topic) = &request.topic {
                id_field(topic, "Invalid chat")?;
            }
            ensure!(
                request
                    .transports
                    .iter()
                    .all(|kind| !kind.is_empty() && kind.len() <= 64),
                "Invalid transport"
            );
            spawn_reply(shared, connection, move |_| {
                hub.start(connection, request);
                Value::Null
            })?;
            Ok(None)
        }
        "voice_focus" => {
            let request: wire::VoiceCallFocus = read_frame(value, "Invalid voice request")?;
            if let Some(topic) = &request.topic {
                id_field(topic, "Invalid chat")?;
            }
            spawn_reply(shared, connection, move |_| {
                match hub.focus(connection, &request.session, request.topic) {
                    Ok(()) => Value::Null,
                    Err(error) => refusal("voice_focus", &error),
                }
            })?;
            Ok(None)
        }
        "voice_provider" => {
            let request: wire::VoiceCallProvider = read_frame(value, "Invalid voice request")?;
            spawn_reply(shared, connection, move |_| {
                match hub.client(connection, &request.session, request.event) {
                    Ok(()) => Value::Null,
                    Err(error) => refusal("voice_provider", &error),
                }
            })?;
            Ok(None)
        }
        "voice_stop" => {
            let request: wire::VoiceCallStop = read_frame(value, "Invalid voice request")?;
            hub.stop(connection, &request.session)?;
            Ok(None)
        }
        _ => bail!("Unsupported request"),
    }
}

fn refusal(kind: &str, error: &anyhow::Error) -> Value {
    wire::tagged(
        "error",
        &wire::ErrorFrame {
            code: wire::ErrorCode::Request,
            request: Some(kind.to_owned()),
            id: None,
            reason: None,
            message: format!("{error:#}"),
        },
    )
}

/// The hub's way to the devices, the chats, and the worker.
struct AppPorts {
    shared: Weak<Shared>,
}

impl AppPorts {
    fn shared(&self) -> Result<Arc<Shared>> {
        self.shared.upgrade().context("The app is stopping")
    }
}

impl crate::voice::Ports for AppPorts {
    fn send(&self, connection: u64, frame: Value) -> bool {
        let Ok(shared) = self.shared() else {
            return false;
        };
        let sent = shared.hub.lock().reply(connection, frame);
        shared.hub.changed.notify_all();
        sent
    }

    fn call(&self, service: &str, method: &str, args: Value, deadline: Duration) -> Result<Value> {
        let shared = self.shared()?;
        let client = client(&shared)?;
        client.call_timeout(
            "service_call",
            json!({"service": service, "method": method, "args": args,
                   "deadline_ms": deadline.as_millis() as u64}),
            deadline + Duration::from_secs(1),
        )
    }

    fn serving(&self, service: &str) -> Option<String> {
        let shared = self.shared().ok()?;
        let listed = client(&shared)
            .ok()?
            .call_timeout("services", json!({}), Duration::from_secs(2))
            .ok()?;
        listed["services"]
            .as_array()?
            .iter()
            .find(|listed| listed["name"] == service)?["plugin"]
            .as_str()
            .map(str::to_owned)
    }

    fn admin(&self, connection: u64) -> bool {
        self.shared().is_ok_and(|shared| {
            shared.admin.load(Ordering::Acquire) && shared.hub.lock().is_open(connection)
        })
    }

    fn conversation(&self, topic: Option<&str>) -> Result<Option<String>> {
        let Some(topic) = topic else { return Ok(None) };
        let shared = self.shared()?;
        let binding = chat_binding(&shared, topic).context("That chat has no agent")?;
        Ok(binding["conversation_key"].as_str().map(str::to_owned))
    }

    fn chat(&self, conversation: Option<&str>) -> Option<String> {
        let shared = self.shared().ok()?;
        match conversation {
            Some(key) => chats(&shared).remove(key),
            None => shared.hub.lock().voice_master(),
        }
    }

    fn agent(&self, topic: Option<&str>) -> Option<wire::TopicState> {
        self.shared().ok()?.hub.lock().voice_agent(topic)
    }

    fn detach(&self, work: Box<dyn FnOnce() + Send>) {
        if let Err(error) = thread::Builder::new()
            .name("app-voice-end".into())
            .spawn(work)
        {
            eprintln!("voice calls: {error}");
        }
    }
}
