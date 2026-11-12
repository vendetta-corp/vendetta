//! Speech, supervised by the notification worker: transcription and reading
//! aloud with the services `[plugins.speech]` configures, served to the other
//! plugins, and to people through the admin's worker, as the `speech` service
//! (docs/protocol.md, "Speech"). Credentials come from their source on each
//! use and are never stored; audio and text are neither kept nor logged, and
//! nothing is retried.
mod speech;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use muxscope_credentials::TokenSource;
use muxscope_protocol::{Client, Event, Heartbeat, ServiceCall, Topic, services::SPEECH};
use muxscope_ui_common::plugin::{control_socket, load_config, terminating, watch_termination};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, atomic::AtomicBool, atomic::Ordering},
    thread,
    time::Duration,
};

#[derive(Parser)]
#[command(
    name = "muxscope-speech",
    version,
    about = "Transcription and narration for Muxscope's plugins; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $MUXSCOPE_CONFIG, then the Muxscope config path.
    #[arg(long)]
    config: Option<PathBuf>,
}

/// `[plugins.speech]`.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    _enabled: Option<bool>,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    /// Speech to text: `provider` picks the service, the other keys are its.
    transcription: Option<muxscope_transcription::Settings>,
    /// The voice that reads replies aloud.
    narration: Option<NarrationSettings>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum VoiceProvider {
    ElevenLabs,
}

/// `[plugins.speech.narration]`.
// No Debug: the credential command may name sensitive references.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NarrationSettings {
    provider: VoiceProvider,
    token: TokenSource,
    /// The provider's voice ID.
    voice: String,
    #[serde(default = "muxscope_voice::default_model")]
    model: String,
    #[serde(default = "muxscope_voice::default_timeout")]
    timeout_seconds: u64,
    /// A small model that first turns a reply into something made for
    /// listening; the messaging plugin runs it.
    rewrite: Option<speech::Rewrite>,
    /// Tests only: a stand-in voice service at an `http://` loopback address.
    endpoint: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    plugins: Plugins,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    speech: Settings,
    #[serde(flatten)]
    _others: toml::Table,
}

fn build(settings: Settings) -> Result<speech::Speech> {
    let transcriber = settings
        .transcription
        .as_ref()
        .map(|table| -> Result<_> {
            let created =
                muxscope_transcription::create(table).context("plugins.speech.transcription")?;
            Ok((Arc::from(created), table.provider()))
        })
        .transpose()?;
    let narration = settings
        .narration
        .map(|table| -> Result<_> {
            let VoiceProvider::ElevenLabs = table.provider;
            let voice = muxscope_voice::ElevenLabsSettings {
                token: table.token,
                voice: table.voice,
                model: table.model,
                timeout_seconds: table.timeout_seconds,
            };
            voice.validate().context("plugins.speech.narration")?;
            let endpoint = muxscope_voice::endpoint(table.endpoint.as_deref())?;
            if let Some(rewrite) = &table.rewrite {
                rewrite.validate()?;
            }
            Ok(speech::Narration {
                voice: Box::new(muxscope_voice::ElevenLabs::new(&voice, &endpoint)),
                rewrite: table.rewrite,
            })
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
    if let Err(error) = run() {
        eprintln!("muxscope-speech: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    muxscope_protocol::exit_on_panic();
    watch_termination()?;
    let config: Config = load_config(cli.config.as_deref())?;
    let speech = Arc::new(build(config.plugins.speech)?);
    let client = Arc::new(Client::connect(&control_socket()?, "speech")?);
    // Subscribed before declaring, so no call is missed.
    client.subscribe(&[Topic::ServiceCalls])?;
    client.call(
        "set_services",
        json!({"services": [serde_json::to_value(speech::declaration())?]}),
    )?;
    client.call("report_health", json!({"state": "running"}))?;
    let stops: Stops = Arc::default();
    let heartbeat = Heartbeat::new("Speech", Duration::from_secs(120));
    while !terminating() {
        heartbeat.beat();
        ensure!(!client.closed(), "Control connection closed");
        match client.next_event(Duration::from_secs(1))? {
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

    fn parse(text: &str) -> Result<speech::Speech> {
        let config: Config = toml::from_str(text)?;
        build(config.plugins.speech)
    }

    #[test]
    fn its_table_is_checked_whole() {
        assert!(parse("").is_ok());
        assert!(parse("[plugins.speech]\nenabled = true\n[plugins.messaging]\nx = 1\n").is_ok());
        let both = "[plugins.speech.transcription]\nprovider = 'command'\ncommand = ['/bin/cat']\n\
            [plugins.speech.narration]\nprovider = 'elevenlabs'\ntoken = { env = 'KEY' }\nvoice = 'abc'\n\
            [plugins.speech.narration.rewrite]\nprovider = 'claude'\nmodel = 'haiku'\n";
        let speech = parse(both).unwrap();
        let offer = speech
            .handle(
                "offer",
                serde_json::Value::Null,
                &muxscope_protocol::Caller {
                    kind: muxscope_protocol::CallerKind::Plugin,
                    plugin: Some("messaging".into()),
                    on_behalf: None,
                },
                &AtomicBool::new(false),
            )
            .unwrap();
        assert_eq!(offer["transcription"], "command");
        assert_eq!(offer["rewrite"]["model"], "haiku");
        for bad in [
            "[plugins.speech]\nunknown = 1\n",
            "[plugins.speech.transcription]\nprovider = 'openai'\n",
            "[plugins.speech.narration]\nprovider = 'elevenlabs'\ntoken = { env = 'KEY' }\nvoice = 'a b'\n",
            "[plugins.speech.narration]\nprovider = 'elevenlabs'\ntoken = { env = 'KEY' }\nvoice = 'abc'\nendpoint = 'https://example.com'\n",
            "[plugins.speech.narration]\nprovider = 'elevenlabs'\ntoken = { env = 'KEY' }\nvoice = 'abc'\n[plugins.speech.narration.rewrite]\ncommand = []\n",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
