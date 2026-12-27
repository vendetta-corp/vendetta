//! The voice notes of saved messages: transcribed here, on the agent's computer, through the speech
//! service, so one that a restart cut short is transcribed again from the disk.

use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::sync::atomic::AtomicBool;
use vendetta_plugins::services;
use vendetta_protocol::{
    rpc::conversation::{Heard, ReadTranscript, Transcribed},
    services::SPEECH,
};

/// Why there is no transcript.
pub(super) enum Unheard {
    /// The service is not there this moment, or went away meanwhile.
    Later,
    Failed(String),
}

/// Whether this worker's own speech service transcribes, or will once its plugin has started.
pub(in crate::control::methods) fn transcribes() -> bool {
    services::declares(SPEECH, "transcribe")
        || !services::declares(SPEECH, "offer")
            && vendetta_base::config::load_current().is_ok_and(|config| {
                vendetta_plugins::enabled_plugins(&config.plugins).any(|(name, plugin)| {
                    name == SPEECH
                        && plugin
                            .settings::<Value>()
                            .is_ok_and(|settings| settings["transcription"].is_object())
                })
            })
}

/// The first `max_seconds` of `audio` as text.
pub(super) fn transcribe(audio: &[u8], max_seconds: u32) -> Result<Heard, Unheard> {
    let stop = AtomicBool::new(false);
    let call = |method: &str, args: Value| {
        services::call_as_worker(SPEECH, method, args, None, None, &stop).map_err(|error| {
            let gone = [
                "service_unknown",
                "service_gone",
                "service_busy",
                "service_cancelled",
            ];
            let text = format!("{error:#}");
            if gone.iter().any(|code| text.starts_with(code)) {
                Unheard::Later
            } else {
                Unheard::Failed(text)
            }
        })
    };
    let offer = call("offer", json!({}))?;
    let most = offer["max_seconds"].as_u64().ok_or(Unheard::Later)?;
    let args =
        json!({"audio": STANDARD.encode(audio), "max_seconds": most.min(max_seconds.into())});
    let heard: Heard = serde_json::from_value(call("transcribe", args)?)
        .map_err(|_| Unheard::Failed("The speech service returned no transcript".into()))?;
    if !vendetta_protocol::text_ok(&heard.text, 64 * 1024) {
        return Err(Unheard::Failed(
            "The speech service returned empty, oversized, or invalid text".into(),
        ));
    }
    Ok(heard)
}

/// `read_transcript`: what the voice note of a saved message said.
pub(super) fn read_transcript(
    control: &mut Control,
    name: &str,
    arguments: Value,
) -> Result<Value> {
    let args: ReadTranscript = serde_json::from_value(arguments)?;
    control.require_owner_or_worker(name)?;
    let message = vendetta_agents::agents::message_log::inbox::find(&args.prompt)?;
    Ok(serde_json::to_value(Transcribed {
        heard: message.and_then(|message| message.kept.heard),
        prompt: args.prompt,
    })?)
}
