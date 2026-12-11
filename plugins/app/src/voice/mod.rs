//! Voice calls: the hub that holds each call and relays it between the
//! owner's device, the voice provider, and the brain (docs/protocol.md,
//! "Voice calls"). No audio, turns, or model pass through here.
pub(crate) mod hub;
pub(crate) mod service;

use anyhow::{Result, ensure};
use serde::Deserialize;

pub(crate) use hub::{Hub, Ports};

/// `[plugins.app.voice]`: voice notes' longest, and which services serve calls.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceSettings {
    /// The longest voice note, or all of one send's voice notes together, in
    /// seconds: 60 to 1800. The app stops recording there.
    #[schemars(range(min = 60, max = 1800))]
    pub max_seconds: u32,
    /// The service that holds a call's voice; with `brain`, it turns calls on.
    pub provider: Option<String>,
    /// The service that answers in a call.
    pub brain: Option<String>,
    /// The longest call, in minutes: 1 to 120.
    #[schemars(range(min = 1, max = 120))]
    pub max_minutes: u32,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            max_seconds: vendetta_chat_router::VoiceSettings::default().max_seconds,
            provider: None,
            brain: None,
            max_minutes: 60,
        }
    }
}

/// What a call is served by and how long it may run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Calls {
    pub provider: String,
    pub brain: String,
    pub max_seconds: u64,
}

impl VoiceSettings {
    /// What every chat platform shares: voice notes.
    pub(crate) fn notes(&self) -> vendetta_chat_router::VoiceSettings {
        vendetta_chat_router::VoiceSettings {
            max_seconds: self.max_seconds,
        }
    }

    /// Calls, when both services are named.
    pub(crate) fn calls(&self) -> Option<Calls> {
        Some(Calls {
            provider: self.provider.clone()?,
            brain: self.brain.clone()?,
            max_seconds: u64::from(self.max_minutes) * 60,
        })
    }

    pub(crate) fn validate(&self) -> Result<()> {
        for (name, service) in [("provider", &self.provider), ("brain", &self.brain)] {
            if let Some(service) = service {
                ensure!(
                    vendetta_protocol::services::valid_service_name(service),
                    "plugins.app.voice.{name} must be a service name"
                );
            }
        }
        ensure!(
            self.provider.is_some() == self.brain.is_some(),
            "plugins.app.voice needs both provider and brain, or neither"
        );
        ensure!(
            (1..=120).contains(&self.max_minutes),
            "plugins.app.voice.max_minutes must be 1 to 120"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_voice_table_takes_notes_and_calls() {
        let parse = |text: &str| -> Result<VoiceSettings> {
            let settings: VoiceSettings = toml::from_str(text)?;
            settings.validate()?;
            Ok(settings)
        };
        let settings = parse("").unwrap();
        assert_eq!(settings.max_seconds, 900);
        assert_eq!(settings.calls(), None);
        let settings = parse(
            "max_seconds = 120\nprovider = 'voice-elevenlabs'\nbrain = 'voice-brain'\nmax_minutes = 5\n",
        )
        .unwrap();
        assert_eq!(settings.notes().max_seconds, 120);
        assert_eq!(
            settings.calls(),
            Some(Calls {
                provider: "voice-elevenlabs".into(),
                brain: "voice-brain".into(),
                max_seconds: 300,
            })
        );
        for bad in [
            "provider = 'voice-elevenlabs'",
            "brain = 'voice-brain'",
            "provider = 'Voice'\nbrain = 'b'",
            "provider = 'p'\nbrain = 'b'\nmax_minutes = 0",
            "provider = 'p'\nbrain = 'b'\nmax_minutes = 121",
            "listen = '127.0.0.1:8749'",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
