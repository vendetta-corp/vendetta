//! `[launch]`: where launches go, and the window agents outside a terminal open in.

use anyhow::{Result, ensure};
use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    /// The argv that opens a terminal window; the agent command is appended and
    /// `{cwd}` is replaced.
    pub(crate) window: Vec<String>,
    /// The terminal a launch goes to when nothing says where: `tmux`, `kitty`, ...
    pub(crate) terminal: String,
}

pub(crate) fn validate(settings: &Settings) -> Result<()> {
    ensure!(
        settings.window.is_empty()
            || (!settings.window[0].is_empty()
                && settings.window.iter().all(|arg| !arg.contains('\0'))),
        "launch.window must be a nonempty argv without NUL bytes"
    );
    Ok(())
}
