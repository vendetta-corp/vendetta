//! `[claude]`: where targets' Claude login comes from by default.

use serde::{Deserialize, Serialize};

/// `[claude]`: where this worker's targets' Claude login comes from when
/// their entry names no source.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// `auto`: the coordinator's while joined to one that runs it, else this
    /// worker's own, which its own agents also take where the coordinator has
    /// no such login; `own` or `coordinator` always.
    pub login: Default,
}

/// `[claude] login`.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Default {
    /// The coordinator's proxy while joined to one that runs it, else this
    /// worker's; its own agents, this worker's too where the coordinator has none.
    #[default]
    Auto,
    Own,
    Coordinator,
}
