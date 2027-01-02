//! The `[plugins.tools]` and `[plugins.library]` tables.
use serde::Deserialize;

/// The skills and MCP servers `vendetta skill` and `vendetta mcp` keep, given to the agents, sandboxes and people on this computer.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
}

/// The library those skills and servers are kept in and the gateway that calls the servers, on one computer of the fleet.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Library {
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
    /// Where the sign-ins `vendetta mcp login` makes are kept: a vault of a
    /// provider that runs on the library's computer and can update an item.
    /// Only `local://` does this release.
    #[schemars(extend("default" = "local://Library"))]
    pub tokens: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("tools");
        vendetta_protocol::plugin_settings::check_settings_schema::<Library>("library");
    }
}
