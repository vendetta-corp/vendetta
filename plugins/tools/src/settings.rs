//! The plugin's `[plugins.tools]` table.
use serde::Deserialize;
use std::{collections::BTreeMap, path::PathBuf};

/// Shares the skills and MCP tools you pick with your sandboxes, people, and other workers, through one MCP gateway each.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
    #[serde(rename = "command")]
    #[schemars(skip)]
    _command: Option<Vec<String>>,
    /// Your Claude's credentials file, which holds your sign-ins to HTTP servers.
    #[schemars(extend("default" = "~/.claude/.credentials.json"))]
    pub credentials: Option<PathBuf>,
    /// Your Claude's folder, whose skills, plugins, and settings are read.
    #[schemars(extend("default" = "~/.claude"))]
    pub claude_dir: Option<PathBuf>,
    /// The folder whose `skills` are read besides Claude's.
    #[schemars(extend("default" = "~/.agents"))]
    pub agents_dir: Option<PathBuf>,
    /// Your Claude's user config, whose MCP servers are read.
    #[schemars(extend("default" = "~/.claude.json"))]
    pub claude_json: Option<PathBuf>,
    /// Files the secret scan flagged that you checked, each `SKILL/PATH:SHA256`;
    /// any change to a file flags it again.
    pub reviewed: Vec<String>,
    /// MCP servers added by hand, each under its name
    /// (`[plugins.tools.upstreams.NAME]`), such as another MCP gateway.
    pub upstreams: BTreeMap<String, crate::share::added::Added>,
    /// Whether your own servers and skills are offered to your other workers'
    /// gateways; nothing reaches their agents until picked there.
    #[schemars(extend("default" = true))]
    pub offer: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>(
            "tools",
            env!("CARGO_MANIFEST_DIR"),
        );
    }
}
