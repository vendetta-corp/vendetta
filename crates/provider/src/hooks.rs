//! Observer hooks: a harness that reports its agents' status by running
//! `vendetta hook --provider ID` from its own hook settings.

use serde_json::Value;
use vendetta_protocol::{State, history::Activity};

/// What one hook event says of its agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookStatus {
    pub state: State,
    /// Worded for the owner; never the prompt's or a tool's content.
    pub detail: String,
    pub activity: Activity,
}

impl HookStatus {
    pub fn new(state: State, detail: impl Into<String>, activity: Activity) -> Self {
        Self {
            state,
            detail: detail.into(),
            activity,
        }
    }
}

/// Where a harness's hook settings live and what Vendetta adds to them.
#[derive(Clone, Copy, Debug)]
pub struct HookSettings {
    /// An environment variable naming the settings folder, over `folder`.
    pub variable: Option<&'static str>,
    /// The settings folder, under the home directory.
    pub folder: &'static str,
    /// The settings file in it: strict JSON with a `hooks` object.
    pub file: &'static str,
    /// The events that each run the hook.
    pub events: &'static [&'static str],
    /// What follows the quoted executable in the hook's command.
    pub arguments: &'static str,
    /// The handler entry for a command.
    pub handler: fn(&str) -> Value,
    /// What the owner does next, shown after an install.
    pub next: &'static str,
}
