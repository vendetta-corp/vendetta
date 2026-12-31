//! `[features]`: parts of Vendetta that are not ready for everyone yet.

use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Group chats: one chat with several agents. Not ready yet.
    pub groups: bool,
}
