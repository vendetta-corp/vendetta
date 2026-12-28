//! The call record and its lifecycle: one call per owner, started on the
//! admin's device, served by the provider and brain `[plugins.app.voice]`
//! names, relayed to the device, and ended everywhere when any side goes.
use super::Calls;
use crate::app_wire as wire;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use vendetta_protocol_rt::Waker;

/// The most of one `voice_provider` event, either way, as JSON.
pub(crate) const MAX_EVENT: usize = 4096;
/// Provider events held until the device has its `voice_started`.
const MAX_HELD: usize = 8;
/// How long past the transport's expiry the provider's side may take to connect.
const CONNECT_GRACE: Duration = Duration::from_secs(10);
/// The longest a transport may stay unused, whatever the provider says.
const MAX_EXPIRY: Duration = Duration::from_secs(15 * 60);

/// Deadlines of the calls the hub makes (docs/protocol.md, "Voice calls").
const OFFER: Duration = Duration::from_secs(2);
const OPEN: Duration = Duration::from_secs(10);
const START: Duration = Duration::from_secs(15);
const CLIENT: Duration = Duration::from_secs(1);
const FOCUS: Duration = Duration::from_secs(2);
const STOP: Duration = Duration::from_secs(2);

/// What the hub needs of the app and the worker.
pub(crate) trait Ports: Send + Sync {
    /// Sends a frame to a device connection; false once it closed.
    fn send(&self, connection: u64, frame: Value) -> bool;
    /// Calls a plugin's service through the worker.
    fn call(&self, service: &str, method: &str, args: Value, deadline: Duration) -> Result<Value>;
    /// The plugin serving `service` now.
    fn serving(&self, service: &str) -> Option<String>;
    /// Whether `connection`'s device is the admin's.
    fn admin(&self, connection: u64) -> bool;
    /// The conversation a chat shows; `None` for the Master.
    fn conversation(&self, topic: Option<&str>) -> Result<Option<String>>;
    /// The chat that shows a conversation, or the Master's for `None`.
    fn chat(&self, conversation: Option<&str>) -> Option<String>;
    /// The state of a chat's agent, or the Master's for `None`.
    fn agent(&self, topic: Option<&str>) -> Option<wire::TopicState>;
    /// Runs work that may wait on the other sides, apart from the caller.
    fn detach(&self, work: Box<dyn FnOnce() + Send>);
}

/// Who ended a call, and how the hub reads a plugin's `ended`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Provider,
    Brain,
}

struct Call {
    id: String,
    connection: u64,
    provider: String,
    provider_plugin: String,
    brain: String,
    brain_plugin: String,
    phase: wire::VoiceCallPhase,
    /// The device has its `voice_started`; until then events wait in `held`.
    announced: bool,
    held: Vec<Value>,
    /// The focused chat; `None` for the Master.
    topic: Option<String>,
    agent: Option<wire::TopicState>,
    started: Instant,
    /// The provider's side must connect by then.
    connect_by: Option<Instant>,
    /// What the device was last told, so a change goes once.
    shown: Option<Value>,
}

impl Call {
    fn event(&self) -> Value {
        wire::frames::tagged(
            "voice",
            &wire::VoiceCall {
                session: self.id.clone(),
                phase: self.phase,
                topic: self.topic.clone(),
                agent: self.agent,
                reason: None,
            },
        )
    }

    fn side(&self, plugin: Option<&str>) -> Option<Side> {
        match plugin {
            Some(plugin) if plugin == self.provider_plugin => Some(Side::Provider),
            Some(plugin) if plugin == self.brain_plugin => Some(Side::Brain),
            _ => None,
        }
    }
}

pub(crate) struct Hub {
    ports: Arc<dyn Ports>,
    calls: Option<Calls>,
    call: Mutex<Option<Call>>,
    /// The service's thread, which ticks while there is a call.
    pub(super) started: Waker,
}

impl Hub {
    pub(crate) fn new(ports: Arc<dyn Ports>, calls: Option<Calls>) -> Self {
        Self {
            ports,
            calls,
            call: Mutex::new(None),
            started: Waker::default(),
        }
    }

    /// `[plugins.app.voice]` names a provider and a brain.
    pub(crate) fn configured(&self) -> bool {
        self.calls.is_some()
    }

    pub(super) fn in_call(&self) -> bool {
        self.lock().is_some()
    }

    fn lock(&self) -> MutexGuard<'_, Option<Call>> {
        self.call
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// `voice_start`: answers `voice_started`, then `voice` events. Blocks
    /// for the brain's `open` and the provider's `start`.
    pub(crate) fn start(&self, connection: u64, request: wire::VoiceCallStart) {
        let refuse = |message: &str| {
            self.ports.send(
                connection,
                started(&request.request, None, None, None, Some(message)),
            );
        };
        let Some(calls) = self.calls.clone() else {
            return refuse("Voice calls aren't set up");
        };
        if !self.ports.admin(connection) {
            return refuse("Only the admin's devices can call");
        }
        if request.transports.is_empty() || request.transports.len() > 8 {
            return refuse("No transports");
        }
        let (Some(provider_plugin), Some(brain_plugin)) = (
            self.ports.serving(&calls.provider),
            self.ports.serving(&calls.brain),
        ) else {
            return refuse("The voice provider or brain isn't running");
        };
        let conversation = match self.ports.conversation(request.topic.as_deref()) {
            Ok(conversation) => conversation,
            Err(error) => return refuse(&format!("{error:#}")),
        };
        let offered: Vec<String> = match self.ports.call(&calls.provider, "offer", json!({}), OFFER)
        {
            Ok(offer) => offer["transports"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|kind| kind.as_str().map(str::to_owned))
                .collect(),
            Err(_) => return refuse("The voice provider didn't answer"),
        };
        if offered.is_empty() {
            return refuse("No public address for voice");
        }
        if !request.transports.iter().any(|kind| offered.contains(kind)) {
            return refuse("This app can't reach the voice provider");
        }
        // One call per owner: a running one gives way.
        self.end(wire::VoiceCallEnd::Replaced, None);
        let id = random_id();
        let agent = self.ports.agent(request.topic.as_deref());
        *self.lock() = Some(Call {
            id: id.clone(),
            connection,
            provider: calls.provider.clone(),
            provider_plugin,
            brain: calls.brain.clone(),
            brain_plugin,
            phase: wire::VoiceCallPhase::Connecting,
            announced: false,
            held: Vec::new(),
            topic: request.topic.clone(),
            agent,
            started: Instant::now(),
            connect_by: None,
            shown: None,
        });
        self.started.wake();
        let (opened, transport) = std::thread::scope(|scope| {
            let open = scope.spawn(|| {
                self.ports.call(
                    &calls.brain,
                    "open",
                    json!({"call": id, "provider": calls.provider, "conversation_key": conversation}),
                    OPEN,
                )
            });
            let start = self.ports.call(
                &calls.provider,
                "start",
                json!({"call": id, "brain": calls.brain, "transports": request.transports,
                       "max_seconds": calls.max_seconds}),
                START,
            );
            let opened = open
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("failed")));
            (
                opened,
                start.and_then(|started| transport(&started, &request.transports)),
            )
        });
        let failed = match (&opened, &transport) {
            (Err(_), _) => Some(("The voice brain could not start", wire::VoiceCallEnd::Brain)),
            (_, Err(_)) => Some((
                "The voice provider could not start",
                wire::VoiceCallEnd::Provider,
            )),
            _ => None,
        };
        let mut guard = self.lock();
        let ours = guard.as_ref().is_some_and(|call| call.id == id);
        if !ours || failed.is_some() {
            if ours {
                *guard = None;
            }
            drop(guard);
            // Replaced or dropped meanwhile, the other side already ended it.
            if ours {
                self.close(&calls.provider, &calls.brain, &id, "refused", None);
            }
            let message = failed.map_or("The call ended as it started", |(message, _)| message);
            return refuse(message);
        }
        let Some(call) = guard.as_mut() else { return };
        let (transport, expires_ms) = transport.unwrap_or_default();
        let left = Duration::from_millis(expires_ms.saturating_sub(now_ms()).max(0) as u64);
        call.connect_by = Some(Instant::now() + left.min(MAX_EXPIRY) + CONNECT_GRACE);
        call.announced = true;
        self.ports.send(
            connection,
            started(
                &request.request,
                Some(&id),
                Some(transport),
                Some(expires_ms),
                None,
            ),
        );
        let held = std::mem::take(&mut call.held);
        Self::show(&*self.ports, call);
        for event in held {
            self.ports.send(connection, provider_event(&id, event));
        }
    }

    /// Sends the device the call's state when it changed.
    fn show(ports: &dyn Ports, call: &mut Call) {
        if !call.announced {
            return;
        }
        let event = call.event();
        if call.shown.as_ref() != Some(&event) {
            ports.send(call.connection, event.clone());
            call.shown = Some(event);
        }
    }

    /// Ends the call, if any (or only the one `id` names): tells its device
    /// why, calls `stop` and `close` on the sides that did not end it, and
    /// forgets it.
    fn end(&self, reason: wire::VoiceCallEnd, only: Option<(&str, Option<Side>)>) -> bool {
        let call = {
            let mut guard = self.lock();
            if let Some((id, _)) = only
                && guard.as_ref().is_none_or(|call| call.id != id)
            {
                return false;
            }
            guard.take()
        };
        let Some(call) = call else { return false };
        if call.announced {
            self.ports.send(
                call.connection,
                wire::frames::tagged(
                    "voice",
                    &wire::VoiceCall {
                        session: call.id.clone(),
                        phase: wire::VoiceCallPhase::Ended,
                        topic: call.topic.clone(),
                        agent: call.agent,
                        reason: Some(reason),
                    },
                ),
            );
        }
        let reason = serde_json::to_value(reason).unwrap_or_default();
        self.close(
            &call.provider,
            &call.brain,
            &call.id,
            reason.as_str().unwrap_or_default(),
            only.and_then(|(_, side)| side),
        );
        true
    }

    /// `stop` and `close`, at once, on the sides other than `except`,
    /// apart from the caller: a plugin's `ended` is answered first.
    fn close(&self, provider: &str, brain: &str, id: &str, reason: &str, except: Option<Side>) {
        let ports = self.ports.clone();
        let (provider, brain) = (provider.to_owned(), brain.to_owned());
        let (id, reason) = (id.to_owned(), reason.to_owned());
        self.ports.detach(Box::new(move || {
            std::thread::scope(|scope| {
                if except != Some(Side::Brain) {
                    scope.spawn(|| ports.call(&brain, "close", json!({"call": id}), STOP));
                }
                if except != Some(Side::Provider) {
                    let _ = ports.call(
                        &provider,
                        "stop",
                        json!({"call": id, "reason": reason}),
                        STOP,
                    );
                }
            });
        }));
    }

    /// The call `session` of `connection`, announced.
    fn mine(&self, connection: u64, session: &str) -> Result<(String, String, String)> {
        let guard = self.lock();
        let call = guard
            .as_ref()
            .filter(|call| call.id == session && call.connection == connection && call.announced)
            .context("No such voice call")?;
        Ok((call.id.clone(), call.provider.clone(), call.brain.clone()))
    }

    /// `voice_stop`.
    pub(crate) fn stop(&self, connection: u64, session: &str) -> Result<()> {
        let (id, _, _) = self.mine(connection, session)?;
        self.end(wire::VoiceCallEnd::Stopped, Some((&id, None)));
        Ok(())
    }

    /// `voice_focus`: the brain moves first, then the device hears of it.
    pub(crate) fn focus(
        &self,
        connection: u64,
        session: &str,
        topic: Option<String>,
    ) -> Result<()> {
        let (id, _, brain) = self.mine(connection, session)?;
        let conversation = self.ports.conversation(topic.as_deref())?;
        self.ports
            .call(
                &brain,
                "focus",
                json!({"call": id, "conversation_key": conversation}),
                FOCUS,
            )
            .context("The voice brain didn't switch")?;
        let agent = self.ports.agent(topic.as_deref());
        let mut guard = self.lock();
        if let Some(call) = guard.as_mut().filter(|call| call.id == id) {
            call.topic = topic;
            call.agent = agent;
            // Answered with the call's state, changed or not.
            call.shown = None;
            Self::show(&*self.ports, call);
        }
        Ok(())
    }

    /// `voice_provider` from the device, to the provider's `client`.
    pub(crate) fn client(
        &self,
        connection: u64,
        session: &str,
        event: Map<String, Value>,
    ) -> Result<()> {
        let (id, provider, _) = self.mine(connection, session)?;
        ensure!(
            serde_json::to_vec(&event).map_or(usize::MAX, |bytes| bytes.len()) <= MAX_EVENT,
            "A voice event must be at most 4 KiB"
        );
        self.ports
            .call(
                &provider,
                "client",
                json!({"call": id, "event": event}),
                CLIENT,
            )
            .context("The voice provider didn't take it")?;
        Ok(())
    }

    /// A device connection closed: its call ends.
    pub(crate) fn closed(&self, connection: u64) {
        let id = self
            .lock()
            .as_ref()
            .filter(|call| call.connection == connection)
            .map(|call| call.id.clone());
        if let Some(id) = id {
            self.end(wire::VoiceCallEnd::Connection, Some((&id, None)));
        }
    }

    /// The services changed: a call whose provider or brain went ends.
    pub(crate) fn services_changed(&self) {
        let Some((id, provider, provider_plugin, brain, brain_plugin)) =
            self.lock().as_ref().map(|call| {
                (
                    call.id.clone(),
                    call.provider.clone(),
                    call.provider_plugin.clone(),
                    call.brain.clone(),
                    call.brain_plugin.clone(),
                )
            })
        else {
            return;
        };
        if self.ports.serving(&provider).as_deref() != Some(&provider_plugin) {
            self.end(
                wire::VoiceCallEnd::Provider,
                Some((&id, Some(Side::Provider))),
            );
        } else if self.ports.serving(&brain).as_deref() != Some(&brain_plugin) {
            self.end(wire::VoiceCallEnd::Brain, Some((&id, Some(Side::Brain))));
        }
    }

    /// The worker's connection went: so did the services' calls to us.
    pub(crate) fn worker_gone(&self) {
        self.end(wire::VoiceCallEnd::Connection, None);
    }

    /// Ends a call at its limit or that never connected, and shows the
    /// focused agent's state when it changed. Called about once a second.
    pub(crate) fn tick(&self, now: Instant) {
        let (id, ending, topic) = {
            let guard = self.lock();
            let Some(call) = guard.as_ref() else { return };
            let limit = self.calls.as_ref().map_or(Duration::ZERO, |calls| {
                Duration::from_secs(calls.max_seconds)
            });
            let ending = if now.duration_since(call.started) >= limit {
                Some(wire::VoiceCallEnd::Limit)
            } else if call.phase == wire::VoiceCallPhase::Connecting
                && call.connect_by.is_some_and(|by| now >= by)
            {
                Some(wire::VoiceCallEnd::Connection)
            } else {
                None
            };
            (call.id.clone(), ending, call.topic.clone())
        };
        if let Some(reason) = ending {
            self.end(reason, Some((&id, None)));
            return;
        }
        let agent = self.ports.agent(topic.as_deref());
        let mut guard = self.lock();
        if let Some(call) = guard.as_mut().filter(|call| call.id == id) {
            call.agent = agent;
            Self::show(&*self.ports, call);
        }
    }

    /// One call to the `voice` service: `caller` is the calling plugin.
    pub(crate) fn serve(&self, method: &str, args: &Value, caller: Option<&str>) -> Result<Value> {
        let id = args["call"].as_str().unwrap_or_default();
        let side = {
            let guard = self.lock();
            let call = guard
                .as_ref()
                .filter(|call| !id.is_empty() && call.id == id)
                .context("unknown_call")?;
            call.side(caller).context("refused")?
        };
        match (method, side) {
            ("live", Side::Provider) => {
                self.update(id, |call| {
                    if call.phase == wire::VoiceCallPhase::Connecting {
                        call.phase = wire::VoiceCallPhase::Live;
                    }
                });
            }
            ("phase", Side::Provider) => {
                let thinking = args["thinking"].as_bool().context("invalid")?;
                self.update(id, |call| {
                    call.phase = if thinking {
                        wire::VoiceCallPhase::Thinking
                    } else {
                        wire::VoiceCallPhase::Live
                    };
                });
            }
            ("event", Side::Provider) => {
                let event = args["event"].as_object().context("invalid")?;
                ensure!(
                    serde_json::to_vec(event).map_or(usize::MAX, |bytes| bytes.len()) <= MAX_EVENT,
                    "too_large"
                );
                let mut guard = self.lock();
                let call = guard
                    .as_mut()
                    .filter(|call| call.id == id)
                    .context("unknown_call")?;
                if call.announced {
                    self.ports.send(
                        call.connection,
                        provider_event(id, Value::Object(event.clone())),
                    );
                } else if call.held.len() < MAX_HELD {
                    call.held.push(Value::Object(event.clone()));
                }
            }
            ("focus", Side::Brain) => {
                let conversation = match &args["conversation_key"] {
                    Value::Null => None,
                    Value::String(key) if !key.is_empty() && key.len() <= 256 => Some(key.as_str()),
                    _ => bail!("invalid"),
                };
                let topic = self.ports.chat(conversation).context("no_chat")?;
                // The Master's chat shows as no chat, as `voice_start` names it.
                let shown = conversation.map(|_| topic.clone());
                let agent = self.ports.agent(shown.as_deref());
                self.update(id, |call| {
                    call.topic = shown;
                    call.agent = agent;
                });
                return Ok(json!({"topic": topic}));
            }
            ("ended", side) => {
                let reason = match (args["reason"].as_str(), side) {
                    (Some("limit"), _) => wire::VoiceCallEnd::Limit,
                    (Some("hangup"), _) => wire::VoiceCallEnd::Hangup,
                    (Some("upstream" | "failed"), Side::Provider) => wire::VoiceCallEnd::Provider,
                    (Some("upstream" | "failed"), Side::Brain) => wire::VoiceCallEnd::Brain,
                    _ => bail!("invalid"),
                };
                self.end(reason, Some((id, Some(side))));
            }
            ("live" | "phase" | "event" | "focus", _) => bail!("refused"),
            _ => bail!("unknown_method"),
        }
        Ok(json!({}))
    }

    fn update(&self, id: &str, change: impl FnOnce(&mut Call)) {
        let mut guard = self.lock();
        if let Some(call) = guard.as_mut().filter(|call| call.id == id) {
            change(call);
            Self::show(&*self.ports, call);
        }
    }
}

/// The provider's `start` answer, checked: its transport, one of the
/// client's kinds, and when it expires.
fn transport(started: &Value, kinds: &[String]) -> Result<(Map<String, Value>, i64)> {
    let transport = started["transport"]
        .as_object()
        .context("No transport")?
        .clone();
    let kind = transport["kind"].as_str().context("No transport kind")?;
    ensure!(
        kinds.iter().any(|offered| offered == kind),
        "A transport the client did not offer"
    );
    ensure!(
        serde_json::to_vec(&transport).map_or(usize::MAX, |bytes| bytes.len()) <= MAX_EVENT,
        "Transport too large"
    );
    let expires_ms = started["expires_ms"].as_i64().context("No expiry")?;
    Ok((transport, expires_ms))
}

fn started(
    request: &str,
    session: Option<&str>,
    transport: Option<Map<String, Value>>,
    expires_ms: Option<i64>,
    message: Option<&str>,
) -> Value {
    wire::frames::tagged(
        "voice_started",
        &wire::VoiceCallStarted {
            request: request.to_owned(),
            ok: session.is_some(),
            session: session.map(str::to_owned),
            transport,
            expires_ms,
            message: message.map(str::to_owned),
        },
    )
}

fn provider_event(session: &str, event: Value) -> Value {
    json!({"type": "voice_provider", "session": session, "event": event})
}

fn now_ms() -> i64 {
    vendetta_protocol::now_ms_i64()
}

/// A call's id: 32 lowercase hex characters.
fn random_id() -> String {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 16];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .expect("the system's random source");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests;
