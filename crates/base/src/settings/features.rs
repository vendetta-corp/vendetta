//! `[features]`: parts of Vendetta that can be turned off.

use serde::Deserialize;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Group chats: one chat with several agents.
    pub groups: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { groups: true }
    }
}
