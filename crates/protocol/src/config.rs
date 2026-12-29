//! Configuration file layering, key filtering, and shared settings helpers.

use serde::Deserialize;
use std::path::PathBuf;

/// The core's selection of the config file for the plugins it supervises.
pub const CONFIG_ENV: &str = "VENDETTA_CONFIG";

/// Set by `vendetta person NAME` to the person's name: a worker enrolled as a
/// person's, and the plugins it supervises, know what they are by it.
pub const PERSON_ENV: &str = "VENDETTA_PERSON";

/// A test's own home for what Vendetta reads and removes of the owner's harness
/// configs and skills folders (`tools_register`, `tools_import`, `skill import`).
pub const TEST_HARNESS_HOME_ENV: &str = "VENDETTA_TEST_HARNESS_HOME";

/// The folder named by `VENDETTA_TEST_HARNESS_HOME`, when set and not empty:
/// the one place every harness plugin and every import path takes that home from.
pub fn test_harness_home() -> Option<PathBuf> {
    std::env::var_os(TEST_HARNESS_HOME_ENV)
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

/// Whether a plugin never sees `key` of its `[plugins.NAME]` table: the core's
/// ([`crate::shared_keys::PLUGIN_CORE_KEYS`], which a coordinator may share or
/// `vendetta plugin install` write) but `enabled`, which a plugin may read to
/// know whether it is on, and `secret_approvals` but for a chat plugin.
pub fn hidden_from_plugin(key: &str, chat: bool) -> bool {
    (key != "enabled" && crate::shared_keys::PLUGIN_CORE_KEYS.contains(&key))
        || (!chat && key == "secret_approvals")
}

/// Removes from `table`, a `[plugins.NAME]` table, the keys its plugin never
/// sees ([`hidden_from_plugin`]); whether it held any.
pub fn strip_core_keys(table: &mut toml::Table, chat: bool) -> bool {
    let before = table.len();
    table.retain(|key, _| !hidden_from_plugin(key, chat));
    table.len() != before
}

/// `raw`, a config file's text, as a plugin reads it: without the keys it never
/// sees in `[plugins.NAME]`, or in every plugin's table when `name` is none.
/// None when there are none, so the caller parses `raw` and its errors keep
/// their lines.
pub fn plugin_view(raw: &str, name: Option<&str>) -> Result<Option<toml::Table>, toml::de::Error> {
    let mut file: toml::Table = toml::from_str(raw)?;
    let Some(plugins) = file.get_mut("plugins").and_then(toml::Value::as_table_mut) else {
        return Ok(None);
    };
    let mut stripped = false;
    for (plugin, table) in plugins.iter_mut() {
        if name.is_none_or(|name| name == plugin)
            && let Some(table) = table.as_table_mut()
        {
            stripped |= strip_core_keys(table, false);
        }
    }
    Ok(stripped.then_some(file))
}

/// The top-level `icons`: how the clients choose glyphs, by local Nerd Font
/// coverage, always Nerd, or text. The worker only checks it.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Icons {
    #[default]
    Auto,
    Nerd,
    Text,
}

/// The coordinator's shared layer, beside the config file it applies under
/// (`~/.config/vendetta/shared.toml`): written by the worker from what its
/// coordinator shares, never by hand.
pub const SHARED_FILE: &str = "shared.toml";

/// The coordinator's own config, beside `config.toml`
/// (`~/.config/vendetta/coordinator.toml`).
pub const COORDINATOR_FILE: &str = "coordinator.toml";

/// The plugins a coordinator's own process serves; every other `[plugins.NAME]`
/// table in `coordinator.toml` runs on the worker of the coordinator's computer.
pub const COORDINATOR_PLUGINS: &[&str] = &[
    "app",
    "ntfy",
    "claude-proxy",
    "git-proxy",
    "tools",
    "local-secrets",
    "webhooks",
    crate::rpc::coordinator::PLACES,
];

/// Whether `name` is one of the plugins the coordinator's own process serves.
pub fn is_coordinator_plugin(name: &str) -> bool {
    COORDINATOR_PLUGINS.contains(&name)
}

/// The keys only the shared layer sets while the worker is joined: the
/// worker's own are ignored then.
pub const ENFORCED: &[&str] = &["placement"];

/// The shared layer beside the config file at `config`.
pub fn shared_path(config: &std::path::Path) -> PathBuf {
    config.with_file_name(SHARED_FILE)
}

/// `coordinator.toml` beside the config file at `config`.
pub fn coordinator_path(config: &std::path::Path) -> PathBuf {
    config.with_file_name(COORDINATOR_FILE)
}

/// The `[plugins.*]` tables of `coordinator` (a parsed `coordinator.toml`)
/// that belong to the worker on the coordinator's computer: every plugin
/// outside [`COORDINATOR_PLUGINS`], wrapped as `{ plugins = { ... } }`.
/// Returns an empty table when there are none.
pub fn worker_plugins_from_coordinator(coordinator: &toml::Table) -> toml::Table {
    let Some(plugins) = coordinator.get("plugins").and_then(toml::Value::as_table) else {
        return toml::Table::new();
    };
    let worker: toml::Table = plugins
        .iter()
        .filter(|(name, _)| !is_coordinator_plugin(name))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    if worker.is_empty() {
        return toml::Table::new();
    }
    toml::Table::from_iter([("plugins".to_owned(), toml::Value::Table(worker))])
}

/// `over` laid over `base`: tables merged key by key, any other value
/// (an array too) replaced whole.
pub fn merge(base: &mut toml::Table, over: toml::Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(below)), toml::Value::Table(above)) => merge(below, above),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

/// Whether the config `own` is a joined worker's: it names its coordinator
/// (`[coordinator]`, which `vendetta coordinator join` writes and `leave`
/// removes). The one test of joined for the shared layer and placement.
pub fn joined(own: &toml::Table) -> bool {
    own.contains_key("coordinator")
}
