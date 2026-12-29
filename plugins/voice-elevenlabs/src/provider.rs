//! The provider's service: what the hub and the brain call. Each method
//! hears only its own side: the hub, the plugin serving `voice`, and the
//! brain the hub named for the call.
use crate::{
    call::{Call, Calls, HUB, New, Worker},
    engine::{Engine, MINTED_FOR},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    sync::{Arc, atomic::AtomicBool},
    thread,
    time::{Duration, Instant},
};

/// The one transport kind this provider serves.
pub(crate) const KIND: &str = "elevenlabs-websocket";

/// The service's methods (docs/protocol.md, "Voice calls").
pub(crate) fn declaration() -> Value {
    let method = |name: &str, deadline_ms: u64, max_calls: u64, session: Option<bool>| {
        let mut decl = json!({"name": name, "callers": ["plugin"], "deadline_ms": deadline_ms,
               "max_calls": max_calls});
        if let Some(end) = session {
            decl["session_key"] = json!("call");
            if end {
                decl["session_end"] = json!(true);
            }
        }
        decl
    };
    json!({"name": crate::PLUGIN, "methods": [
        method("offer", 2000, 4, None),
        method("start", 15000, 2, Some(false)),
        method("client", 1000, 8, Some(false)),
        method("say", 1000, 16, Some(false)),
        method("speak", 1000, 4, Some(false)),
        method("stop", 2000, 4, Some(true)),
    ]})
}

pub(crate) struct Provider {
    public_url: Option<String>,
    engine: Arc<dyn Engine>,
    calls: Arc<Calls>,
    worker: Arc<dyn Worker>,
}

fn call_id(args: &Value) -> Result<&str> {
    args["call"]
        .as_str()
        .filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("invalid")
}

impl Provider {
    pub(crate) fn new(
        settings: &crate::settings::Settings,
        engine: Arc<dyn Engine>,
        calls: Arc<Calls>,
        worker: Arc<dyn Worker>,
    ) -> Self {
        Self {
            public_url: settings.public_url.clone(),
            engine,
            calls,
            worker,
        }
    }

    /// Where ElevenLabs calls: `public_url`, else the exposing plugin's address.
    fn address(&self) -> Option<String> {
        self.public_url
            .clone()
            .or_else(|| self.worker.public_address())
            .filter(|url| crate::settings::public_url(url))
    }

    /// Keeps the engine to the settings now, so the first call only mints.
    pub(crate) fn provision_soon(self: &Arc<Self>, stop: Arc<AtomicBool>) {
        let provider = self.clone();
        let _ = thread::Builder::new()
            .name("voice-provision".into())
            .spawn(move || {
                if let Some(url) = provider.address()
                    && let Err(error) = provider.engine.provision(&url, &stop)
                {
                    eprintln!("Voice engine not kept: {error:#}");
                }
            });
    }

    fn hub(&self, caller: Option<&str>) -> Result<String> {
        let hub = self.worker.serving(HUB);
        match (caller, hub) {
            (Some(caller), Some(hub)) if caller == hub => Ok(hub),
            _ => bail!("refused"),
        }
    }

    pub(crate) fn serve(&self, method: &str, args: &Value, caller: Option<&str>) -> Result<Value> {
        let now = Instant::now();
        match method {
            "offer" => {
                self.hub(caller)?;
                let kinds: Vec<&str> = self.address().map(|_| KIND).into_iter().collect();
                Ok(json!({"transports": kinds}))
            }
            "start" => self.start(args, caller),
            "client" | "stop" => {
                let call = self.calls.get(call_id(args)?)?;
                ensure!(caller == Some(call.hub.as_str()), "refused");
                if method == "client" {
                    let event = args["event"].as_object().context("invalid")?;
                    call.client(&Value::Object(event.clone()), now);
                } else {
                    call.end(None);
                    self.calls.remove(&call.id);
                }
                Ok(json!({}))
            }
            "say" | "speak" => {
                let call = self.calls.get(call_id(args)?)?;
                ensure!(caller == Some(call.brain_plugin.as_str()), "refused");
                if method == "speak" {
                    call.speak(now, args["continue"] == true);
                    return Ok(json!({}));
                }
                let turn = args["turn"].as_u64().context("invalid")?;
                let text = args["text"].as_str().unwrap_or_default();
                Ok(call.say(turn, text, args["final"] == true))
            }
            _ => bail!("unknown_method"),
        }
    }

    fn start(&self, args: &Value, caller: Option<&str>) -> Result<Value> {
        let hub = self.hub(caller)?;
        let id = call_id(args)?.to_owned();
        let brain = args["brain"]
            .as_str()
            .filter(|name| vendetta_protocol::services::valid_service_name(name))
            .context("invalid")?;
        let kinds = args["transports"].as_array().context("invalid")?;
        ensure!(kinds.iter().any(|kind| kind == KIND), "no_transport");
        let max_seconds = args["max_seconds"]
            .as_u64()
            .filter(|seconds| (60..=7200).contains(seconds))
            .context("invalid")?;
        let brain_plugin = self.worker.serving(brain).context("no_brain")?;
        let url = self.address().context("no_public_address")?;
        let stop = AtomicBool::new(false);
        let minted = self.engine.mint(&url, &stop).map_err(|error| {
            eprintln!("Voice call not minted: {error:#}");
            anyhow::anyhow!("mint_failed")
        })?;
        let call = Arc::new(Call::new(
            New {
                id,
                hub,
                brain: brain.to_owned(),
                brain_plugin,
                conversation: minted.conversation,
                key: minted.upstream_key,
                max: Duration::from_secs(max_seconds),
                claim_within: MINTED_FOR,
            },
            self.worker.clone(),
        ));
        self.calls.add(call)?;
        Ok(json!({"transport": {"kind": KIND, "url": minted.url}, "expires_ms": minted.expires_ms}))
    }
}

#[cfg(test)]
mod tests;
