//! A slash command as clients offer it, and as a running agent reports it.

use serde::{Deserialize, Serialize};

/// The most commands one list carries.
pub const MAX_COMMANDS: usize = 512;
pub const MAX_NAME_BYTES: usize = 128;
pub const MAX_DESCRIPTION_CHARS: usize = 240;

/// One command as a client offers it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Command {
    /// Exactly what follows the `/`.
    pub name: String,
    pub description: String,
    /// The argument hint, when the provider has one.
    pub hint: Option<String>,
    /// `builtin`, `user`, `project`, `plugin`, `skill`, `mcp`, `extension`,
    /// or `prompt`.
    pub source: &'static str,
}

/// One command as the running agent reports it, over its private bridge.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reported {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub source: String,
}

impl Reported {
    /// A bounded name the bridge can run.
    pub fn validate(list: &[Self]) -> anyhow::Result<()> {
        anyhow::ensure!(list.len() <= MAX_COMMANDS, "Too many native commands");
        for command in list {
            anyhow::ensure!(
                valid_name(&command.name)
                    && command.description.chars().count() <= MAX_DESCRIPTION_CHARS + 1
                    && command.source.len() <= 32,
                "Invalid native command"
            );
        }
        Ok(())
    }
}

/// A name typed after `/` as one word.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && !name.starts_with('/')
        && !name.chars().any(|c| c.is_whitespace() || c.is_control())
}
