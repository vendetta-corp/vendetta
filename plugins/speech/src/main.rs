//! Speech, supervised by the notification worker: transcription and reading
//! aloud with the services `[plugins.speech]` configures, served to the other
//! plugins, and to people through the admin's worker, as the `speech` service
//! (docs/protocol.md, "Speech"). Credentials come from their source on each
//! use and are never stored; audio and text are neither kept nor logged, and
//! only a transcription upload's transient failures are retried.
mod speech;

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, atomic::AtomicBool, atomic::Ordering},
    thread,
    time::Duration,
};
use vendetta_credentials::TokenSource;
use vendetta_plugin_rt::{control_socket, plugin_table};
use vendetta_protocol::{Event, ServiceCall, Topic, services::SPEECH};
use vendetta_protocol_rt::{Client, Heartbeat};

/// Marks the synthesized `provider` tag of a `oneOf` enum (possibly inside
/// `Option`'s `anyOf`) as `x-shared`.
fn mark_provider_shared(schema: &mut schemars::Schema) {
    fn walk(map: &mut serde_json::Map<String, serde_json::Value>) {
        if let Some(variants) = map.get_mut("oneOf").and_then(|v| v.as_array_mut()) {
            for variant in variants {
                if let Some(provider) = variant
                    .get_mut("properties")
                    .and_then(|p| p.get_mut("provider"))
                    .and_then(|p| p.as_object_mut())
                {
                    provider.insert("x-shared".into(), serde_json::Value::Bool(true));
                }
            }
        }
        if let Some(choices) = map.get_mut("anyOf").and_then(|v| v.as_array_mut()) {
            for choice in choices {
                if let Some(inner) = choice.as_object_mut() {
                    walk(inner);
                }
            }
        }
    }
    if let Some(map) = schema.as_object_mut() {
        walk(map);
    }
}

/// Transcription of voice notes and dictation, and the voice that reads replies
/// aloud, for the other plugins.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
    /// Speech to text: `provider` picks the service, the other keys are its.
    #[schemars(transform = mark_provider_shared)]
    transcription: Option<vendetta_transcription::Settings>,
    /// The voice that reads replies aloud.
    #[schemars(transform = mark_provider_shared)]
    narration: Option<NarrationSettings>,
}

/// The voice that reads replies aloud: `provider` picks it, the other keys are its own.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(tag = "provider", rename_all = "lowercase")]
enum NarrationSettings {
    /// A local program, such as Piper: text on stdin, MP3 out.
    Command(vendetta_voice::CommandSettings),
    /// A voice from your ElevenLabs account.
    ElevenLabs(ElevenLabsTable),
}

/// `provider = "elevenlabs"`.
// No Debug: the credential command may name sensitive references.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ElevenLabsTable {
    /// An ElevenLabs API key, read at the start of each reading.
    token: TokenSource,
    /// The ElevenLabs voice ID.
    #[schemars(extend("x-shared" = true))]
    voice: String,
    /// The ElevenLabs text-to-speech model.
    #[serde(default = "vendetta_voice::default_model")]
    #[schemars(extend("x-shared" = true))]
    model: String,
    /// How long each piece may take, in seconds, 5 to 300.
    #[serde(default = "vendetta_voice::default_timeout")]
    #[schemars(extend("x-shared" = true))]
    timeout_seconds: u64,
    /// For tests only: a stand-in voice service at an `http://` loopback address.
    endpoint: Option<String>,
}

fn build(settings: Settings) -> Result<speech::Speech> {
    let transcriber = settings
        .transcription
        .as_ref()
        .map(|table| -> Result<_> {
            let created =
                vendetta_transcription::create(table).context("plugins.speech.transcription")?;
            Ok((Arc::from(created), table.provider()))
        })
        .transpose()?;
    let narration = settings
        .narration
        .map(|table| -> Result<Box<dyn vendetta_voice::Voice>> {
            match table {
                NarrationSettings::Command(command) => {
                    command.validate().context("plugins.speech.narration")?;
                    Ok(Box::new(vendetta_voice::Command::new(&command)))
                }
                NarrationSettings::ElevenLabs(table) => {
                    let voice = vendetta_voice::ElevenLabsSettings {
                        token: table.token,
                        voice: table.voice,
                        model: table.model,
                        timeout_seconds: table.timeout_seconds,
                    };
                    voice.validate().context("plugins.speech.narration")?;
                    let endpoint = vendetta_voice::endpoint(table.endpoint.as_deref())?;
                    Ok(Box::new(vendetta_voice::ElevenLabs::new(&voice, &endpoint)))
                }
            }
        })
        .transpose()?;
    Ok(speech::Speech::new(transcriber, narration))
}

type Stops = Arc<Mutex<HashMap<u64, Arc<AtomicBool>>>>;

fn stops_left(stops: &Stops, call: u64) {
    stops.lock().unwrap().remove(&call);
}

/// Reads one call, runs it, and answers it, once.
fn serve(client: &Client, speech: &speech::Speech, call: u64, stop: &AtomicBool) {
    let taken = client
        .call("service_take", json!({"call": call}))
        .and_then(|taken| Ok(serde_json::from_value::<ServiceCall>(taken)?));
    let Ok(taken) = taken else {
        // Cancelled before it was read, or another's.
        return;
    };
    let reply = match speech.handle(&taken.method, taken.args, &taken.caller, stop) {
        Ok(result) => json!({"call": call, "result": result}),
        Err(error) => json!({"call": call, "error": format!("{error:#}")}),
    };
    // A late or lost answer is the caller's to report; it is never sent again.
    let _ = client.call("service_reply", reply);
}

fn main() {
    vendetta_protocol_rt::run_main("vendetta-speech", run);
}

fn run() -> Result<()> {
    let explicit = vendetta_plugin_rt::config_flag(
        "vendetta-speech",
        env!("CARGO_PKG_VERSION"),
        "Transcription and narration for Vendetta's plugins; started by the notification worker",
    );
    vendetta_protocol_rt::supervise()?;
    let config = plugin_table::<Settings>(explicit.as_deref(), "speech")?;
    let speech = Arc::new(build(config.settings.unwrap_or_default())?);
    let client = Arc::new(Client::connect(&control_socket()?, "speech")?);
    // Subscribed before declaring, so no call is missed.
    client.subscribe(&[Topic::ServiceCalls])?;
    client.call(
        "set_services",
        json!({"services": [serde_json::to_value(speech.declaration())?]}),
    )?;
    client.call("report_health", json!({"state": "running"}))?;
    let stops: Stops = Arc::default();
    let heartbeat = Heartbeat::new("Speech", Duration::from_secs(120));
    while heartbeat.running(&client)? {
        // Short, so the worker's SIGTERM ends it within a quarter second.
        match client.next_event(Duration::from_millis(250))? {
            Some(Event::ServiceCall { call, service }) if service == SPEECH => {
                let stop = Arc::new(AtomicBool::new(false));
                stops.lock().unwrap().insert(call, stop.clone());
                let (client, speech, done) = (client.clone(), speech.clone(), stops.clone());
                let spawned = thread::Builder::new()
                    .name("speech-call".into())
                    .spawn(move || {
                        serve(&client, &speech, call, &stop);
                        stops_left(&done, call);
                    });
                if spawned.is_err() {
                    stops_left(&stops, call);
                }
            }
            Some(Event::ServiceCancelled { call }) => {
                if let Some(stop) = stops.lock().unwrap().get(&call) {
                    stop.store(true, Ordering::Release);
                }
            }
            _ => {}
        }
    }
    for stop in stops.lock().unwrap().values() {
        stop.store(true, Ordering::Release);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("speech");
    }

    fn parse(text: &str) -> Result<speech::Speech> {
        let config = vendetta_plugin_rt::parse_plugin_table::<Settings>(text, "speech")?;
        build(config.settings.unwrap_or_default())
    }

    #[test]
    fn its_table_is_checked_whole() {
        assert!(parse("").is_ok());
        assert!(parse("[plugins.speech]\nenabled = true\n[plugins.app]\nx = 1\n").is_ok());
        let both = "[plugins.speech.transcription]\nprovider = 'command'\ncommand = ['/bin/cat']\n\
            [plugins.speech.narration]\nprovider = 'elevenlabs'\ntoken = { env = 'KEY' }\nvoice = 'abc'\n";
        let speech = parse(both).unwrap();
        let offer = speech
            .handle(
                "offer",
                serde_json::Value::Null,
                &vendetta_protocol::Caller {
                    kind: vendetta_protocol::CallerKind::Plugin,
                    plugin: Some("messaging".into()),
                    on_behalf: None,
                },
                &AtomicBool::new(false),
            )
            .unwrap();
        assert_eq!(offer["transcription"], "command");
        assert_eq!(offer["narration"], true);
        let piper = "[plugins.speech.narration]\nprovider = 'command'\n\
            command = ['/usr/local/bin/speak', '{output}']\ntimeout_seconds = 20\n";
        assert!(parse(piper).is_ok());
        for bad in [
            "[plugins.speech.narration]\nprovider = 'command'\ncommand = []\n",
            "[plugins.speech.narration]\nprovider = 'command'\ncommand = ['x']\nvoice = 'abc'\n",
            "[plugins.speech.narration]\nprovider = 'command'\ncommand = ['x']\ntimeout_seconds = 900\n",
            "[plugins.speech.narration]\nprovider = 'piper'\ncommand = ['x']\n",
            "[plugins.speech]\nunknown = 1\n",
            "[plugins.speech.transcription]\nprovider = 'openai'\n",
            "[plugins.speech.narration]\nprovider = 'elevenlabs'\ntoken = { env = 'KEY' }\nvoice = 'a b'\n",
            "[plugins.speech.narration]\nprovider = 'elevenlabs'\ntoken = { env = 'KEY' }\nvoice = 'abc'\nendpoint = 'https://example.com'\n",
            "[plugins.speech.narration]\nprovider = 'elevenlabs'\ntoken = { env = 'KEY' }\nvoice = 'abc'\n[plugins.speech.narration.rewrite]\nprovider = 'claude'\n",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
