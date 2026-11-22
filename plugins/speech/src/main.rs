//! Speech, supervised by the notification worker: transcription and reading
//! aloud with the services `[plugins.speech]` configures, served to the other
//! plugins, and to people through the admin's worker, as the `speech` service
//! (docs/protocol.md, "Speech"). Credentials come from their source on each
//! use and are never stored; audio and text are neither kept nor logged, and
//! only a transcription upload's transient failures are retried.
mod speech;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, atomic::AtomicBool, atomic::Ordering},
    thread,
    time::Duration,
};
use vendetta_credentials::TokenSource;
use vendetta_protocol::{Client, Event, Heartbeat, ServiceCall, Topic, services::SPEECH};
use vendetta_ui_common::plugin::{control_socket, load_config, terminating, watch_termination};

#[derive(Parser)]
#[command(
    name = "vendetta-speech",
    version,
    about = "Transcription and narration for Vendetta's plugins; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $VENDETTA_CONFIG, then the Vendetta config path.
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
    transcription: Option<vendetta_transcription::Settings>,
    /// The voice that reads replies aloud.
    narration: Option<NarrationSettings>,
}

/// `[plugins.speech.narration]`: `provider` picks the voice, the other keys are its.
#[derive(Deserialize)]
#[serde(tag = "provider", rename_all = "lowercase")]
enum NarrationSettings {
    /// A local program, such as Piper: text on stdin, MP3 out.
    Command(vendetta_voice::CommandSettings),
    ElevenLabs(ElevenLabsTable),
}

/// `provider = "elevenlabs"`.
// No Debug: the credential command may name sensitive references.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ElevenLabsTable {
    token: TokenSource,
    /// The provider's voice ID.
    voice: String,
    #[serde(default = "vendetta_voice::default_model")]
    model: String,
    #[serde(default = "vendetta_voice::default_timeout")]
    timeout_seconds: u64,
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
    if let Err(error) = run() {
        eprintln!("vendetta-speech: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    vendetta_protocol::exit_on_panic();
    watch_termination()?;
    let config: Config = load_config(cli.config.as_deref())?;
    let speech = Arc::new(build(config.plugins.speech)?);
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
    while !terminating() {
        heartbeat.beat();
        ensure!(!client.closed(), "Control connection closed");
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

    fn parse(text: &str) -> Result<speech::Speech> {
        let config: Config = toml::from_str(text)?;
        build(config.plugins.speech)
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
