//! `[notifications]`: what alerts show.

use anyhow::{Result, ensure};
use serde::Deserialize;

#[derive(Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    /// A host name shown in each alert; empty for none.
    pub(crate) label: String,
    /// Alerts name the agent by its title, which may hold private text.
    pub(crate) include_title: bool,
    /// Finished-turn alerts show the start of the agent's final reply.
    pub(crate) include_reply: bool,
}

pub(crate) fn visible(character: char) -> bool {
    !character.is_control()
        && !matches!(character, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

pub(crate) fn validate(settings: &Settings) -> Result<()> {
    ensure!(
        (settings.label.is_empty() || !settings.label.trim().is_empty())
            && settings.label.chars().count() <= 64
            && settings.label.chars().all(visible),
        "notifications.label must be empty or contain at most 64 visible characters, without control characters"
    );
    Ok(())
}
