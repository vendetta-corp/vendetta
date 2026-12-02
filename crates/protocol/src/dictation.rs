//! What a dictation session shows. A session sends it to its desktop
//! frontend, and the dictation plugin reports it to the worker, which offers
//! it to any display, such as the HUD.
use serde::{Deserialize, Serialize};

/// The longest title or message a report may carry.
pub const MAX_DICTATION_TEXT: usize = 1024;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
pub enum Dictation {
    Listening {
        recording_ms: u64,
        /// The microphone's perceptual level, 0–1000.
        input_level: u16,
        message: Option<String>,
    },
    Transcribing,
    /// The transcript is on its way to this agent.
    Sending {
        agent: String,
    },
    Completed {
        title: String,
        message: String,
    },
    Error {
        message: String,
        /// The recording, kept to send again: its name in the dictation store.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kept: Option<String>,
    },
    Canceled,
}

impl Dictation {
    /// Whether the session is over, leaving only its ending to show.
    pub fn ended(&self) -> bool {
        matches!(
            self,
            Self::Completed { .. } | Self::Error { .. } | Self::Canceled
        )
    }

    /// Within the bounds a report must keep.
    pub fn valid(&self) -> bool {
        let short = |text: &str| text.len() <= MAX_DICTATION_TEXT;
        match self {
            Self::Listening {
                input_level,
                message,
                ..
            } => *input_level <= 1000 && message.as_deref().is_none_or(short),
            Self::Sending { agent } => short(agent),
            Self::Completed { title, message } => short(title) && short(message),
            Self::Error { message, kept } => {
                short(message) && kept.as_deref().is_none_or(|kept| kept.len() <= 64)
            }
            Self::Transcribing | Self::Canceled => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_keep_the_frontend_shape_and_bounds() {
        let listening = Dictation::Listening {
            recording_ms: 841,
            input_level: 618,
            message: None,
        };
        assert_eq!(
            serde_json::to_string(&listening).unwrap(),
            r#"{"phase":"listening","recording_ms":841,"input_level":618,"message":null}"#
        );
        assert!(listening.valid() && !listening.ended());
        assert!(Dictation::Canceled.ended());
        let sending = Dictation::Sending {
            agent: "Master".into(),
        };
        assert_eq!(
            serde_json::to_string(&sending).unwrap(),
            r#"{"phase":"sending","agent":"Master"}"#
        );
        assert!(sending.valid() && !sending.ended());
        assert!(
            !Dictation::Error {
                message: "x".repeat(MAX_DICTATION_TEXT + 1),
                kept: None,
            }
            .valid()
        );
        // A kept recording is named only when there is one.
        let failed = |kept: Option<&str>| Dictation::Error {
            message: "Transcription failed".into(),
            kept: kept.map(str::to_owned),
        };
        assert_eq!(
            serde_json::to_string(&failed(None)).unwrap(),
            r#"{"phase":"error","message":"Transcription failed"}"#
        );
        assert_eq!(
            serde_json::from_str::<Dictation>(
                r#"{"phase":"error","message":"Transcription failed","kept":"20261103-212805"}"#
            )
            .unwrap(),
            failed(Some("20261103-212805"))
        );
        assert!(
            !Dictation::Listening {
                recording_ms: 0,
                input_level: 1001,
                message: None
            }
            .valid()
        );
    }
}
