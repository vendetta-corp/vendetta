//! Whether a failed command is known not to have run: the one marker that says
//! "outcome unknown", typed here and carried on every wire that answers a
//! command (docs/protocol.md, "Answers").

use serde::{Deserialize, Serialize};
use std::fmt;

/// The command may have run, whole or in part: its connection was lost or timed
/// out after it was written, or what ran it cannot tell how it ended. Never a
/// refusal; asking again is safe only under the same `request_id`.
#[derive(Debug)]
pub struct Uncertain(pub String);

impl fmt::Display for Uncertain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Uncertain {}

/// Whether `error` leaves the outcome unknown.
pub fn uncertain(error: &anyhow::Error) -> bool {
    error.downcast_ref::<Uncertain>().is_some()
}

/// `error` of a step past the point of no return, its outcome unknown
/// whatever it says.
pub fn unknown(error: anyhow::Error) -> anyhow::Error {
    if uncertain(&error) {
        error
    } else {
        error.context(Uncertain("The outcome is unknown".into()))
    }
}

/// `error` of a step that acted on nothing, known however it failed.
pub fn certain(error: anyhow::Error) -> anyhow::Error {
    if uncertain(&error) {
        anyhow::anyhow!("{error:#}")
    } else {
        error
    }
}

/// Runs what may have acted when it fails: its every error is [`unknown`].
pub fn acting<T>(run: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    run().map_err(unknown)
}

pub(crate) fn is_false(flag: &bool) -> bool {
    !flag
}

/// A command's error as a wire carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Failed {
    pub error: String,
    /// It may have run; without it, it did not.
    #[serde(default, skip_serializing_if = "is_false")]
    pub uncertain: bool,
}

impl Failed {
    /// An outcome the wire itself lost.
    pub fn lost(error: &str) -> Self {
        Self {
            error: error.to_owned(),
            uncertain: true,
        }
    }

    /// `error` with every cause.
    pub fn of(error: &anyhow::Error) -> Self {
        Self {
            error: format!("{error:#}"),
            uncertain: uncertain(error),
        }
    }

    /// [`Uncertain`] again when it was; else `refused` of its text.
    pub fn into_error(self, refused: impl FnOnce(String) -> anyhow::Error) -> anyhow::Error {
        if self.uncertain {
            Uncertain(self.error).into()
        } else {
            refused(self.error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_outcome_stays_one_across_a_wire_and_keeps_its_cause() {
        let error = unknown(std::io::Error::other("the link ended").into());
        assert!(uncertain(&error));
        assert!(error.downcast_ref::<std::io::Error>().is_some());
        let sent = Failed::of(&error);
        assert_eq!(sent.error, "The outcome is unknown: the link ended");
        let line = serde_json::to_string(&sent).unwrap();
        let read: Failed = serde_json::from_str(&line).unwrap();
        assert!(uncertain(&read.into_error(anyhow::Error::msg)));
    }

    #[test]
    fn a_refusal_carries_no_flag_whatever_its_words() {
        let sent = Failed::of(&anyhow::anyhow!("The outcome is uncertain"));
        assert_eq!(
            serde_json::to_string(&sent).unwrap(),
            r#"{"error":"The outcome is uncertain"}"#
        );
        assert!(!uncertain(&sent.into_error(anyhow::Error::msg)));
    }
}
