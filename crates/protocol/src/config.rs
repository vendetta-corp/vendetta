use serde::Deserialize;
use std::path::PathBuf;

/// The core's selection of the config file for the plugins it supervises.
pub const CONFIG_ENV: &str = "VENDETTA_CONFIG";

/// The config file a plugin reads and whether it was named explicitly. An
/// explicit path wins; otherwise `VENDETTA_CONFIG`, then the core's default
/// location, which may be absent.
pub fn config_path(explicit: Option<PathBuf>) -> (PathBuf, bool) {
    if let Some(path) = explicit.or_else(|| crate::dirs::var_os(CONFIG_ENV).map(PathBuf::from)) {
        return (path, true);
    }
    let base = crate::dirs::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(crate::dirs::var_os("HOME").unwrap_or_default()).join(".config")
        });
    (base.join("vendetta/config.toml"), false)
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

/// The keys only the shared layer sets while the worker is joined: the
/// worker's own are ignored then.
pub const ENFORCED: &[&str] = &["placement"];

/// The shared layer beside the config file at `config`.
pub fn shared_path(config: &std::path::Path) -> PathBuf {
    config.with_file_name(SHARED_FILE)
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

/// `shared`, a `shared.toml` as read, with only what the shared layer may
/// set ([`crate::shared_keys`]) and its enforced keys: a stale or edited
/// file never sets a host-only key.
pub fn shareable(mut shared: toml::Table) -> toml::Table {
    let enforced: Vec<(String, toml::Value)> = ENFORCED
        .iter()
        .filter_map(|key| Some((key.to_string(), shared.remove(*key)?)))
        .collect();
    let (mut kept, _ignored) = crate::shared_keys::keep_shareable(&shared);
    kept.extend(enforced);
    kept
}

/// The effective config of a worker whose own file is `own`: alone, or,
/// joined, over its shared layer (`shared`, none read yet counting as
/// empty), per key, the enforced keys the shared layer's alone.
pub fn layered(mut own: toml::Table, shared: Option<toml::Table>) -> toml::Table {
    if !joined(&own) {
        return own;
    }
    for key in ENFORCED {
        own.remove(*key);
    }
    let mut shared = shared.map(shareable).unwrap_or_default();
    off_unless_enabled(&mut shared, &own);
    merge(&mut shared, own);
    shared
}

/// A plugin's table only the shared layer gives, without its `enabled`, is
/// off: a shared preference never starts a plugin this worker does not run.
/// A shipped harness, on without a table, is left as it is.
fn off_unless_enabled(shared: &mut toml::Table, own: &toml::Table) {
    let Some(plugins) = shared
        .get_mut("plugins")
        .and_then(toml::Value::as_table_mut)
    else {
        return;
    };
    let own = own.get("plugins").and_then(toml::Value::as_table);
    for (name, table) in plugins.iter_mut() {
        if name.starts_with("harness-") || own.is_some_and(|own| own.contains_key(name)) {
            continue;
        }
        if let Some(table) = table.as_table_mut() {
            table
                .entry("enabled")
                .or_insert(toml::Value::Boolean(false));
        }
    }
}

/// `raw`, the config file at `path`, with the shared layer beside it, as
/// text; `raw` itself when nothing changes it, so its errors keep their lines.
pub fn layered_text(path: &std::path::Path, raw: &str) -> anyhow::Result<String> {
    use anyhow::Context;
    let Ok(own) = toml::from_str::<toml::Table>(raw) else {
        return Ok(raw.to_owned());
    };
    if !joined(&own) {
        return Ok(raw.to_owned());
    }
    let shared_path = shared_path(path);
    let shared = match std::fs::read_to_string(&shared_path) {
        Ok(text) => Some(
            toml::from_str::<toml::Table>(&text)
                .with_context(|| format!("Parse {}", shared_path.display()))?,
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(error).with_context(|| format!("Read {}", shared_path.display()));
        }
    };
    if shared.is_none() && !ENFORCED.iter().any(|key| own.contains_key(*key)) {
        return Ok(raw.to_owned());
    }
    Ok(toml::to_string(&layered(own, shared))?)
}

#[cfg(test)]
mod layer_tests {
    use super::*;

    fn table(text: &str) -> toml::Table {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn the_own_config_wins_per_key_and_the_shared_layer_alone_sets_enforced_keys() {
        let shared = table(
            "icons = 'nerd'\n[auto_delete]\nenabled = true\nafter = '3d'\n\
             [launch]\nwindow = ['a', 'b']\n[[placement]]\ndeny = 'claude'\n",
        );
        let own = table(
            "[coordinator]\nurl = 'https://c'\n[auto_delete]\nafter = '1d'\n\
             [launch]\nwindow = ['c']\n[[placement]]\ndeny = 'omp'\n",
        );
        let merged = layered(own.clone(), Some(shared.clone()));
        assert_eq!(
            merged,
            table(
                "icons = 'nerd'\n[coordinator]\nurl = 'https://c'\n\
                 [auto_delete]\nenabled = true\nafter = '1d'\n[launch]\nwindow = ['c']\n\
                 [[placement]]\ndeny = 'claude'\n"
            )
        );
        // Not joined: its own alone, its own rules.
        let alone = table("[[placement]]\ndeny = 'omp'\n");
        assert_eq!(layered(alone.clone(), Some(shared)), alone);
        // Joined with no shared layer read yet: still never its own rules.
        let mut without_rules = own.clone();
        without_rules.remove("placement");
        assert_eq!(layered(own.clone(), None), without_rules);
    }

    #[test]
    fn a_shared_plugin_preference_never_starts_a_plugin() {
        let own = table("[coordinator]\nurl = 'https://c'\n[plugins.hud]\nmonitor = 'DP-1'\n");
        let shared = table(
            "[plugins.hud]\nfont_size = 12.0\n[plugins.terminal-tmux]\ntab_labels = true\n\
             [plugins.ntfy]\nenabled = true\napp_links = false\n",
        );
        let merged = layered(own, Some(shared));
        // Its own table: the plugin runs as its own says.
        assert_eq!(
            merged["plugins"]["hud"],
            toml::Value::Table(table("monitor = 'DP-1'\nfont_size = 12.0\n"))
        );
        // The shared layer's alone: off, unless it turns the plugin on.
        assert_eq!(
            merged["plugins"]["terminal-tmux"],
            toml::Value::Table(table("tab_labels = true\nenabled = false\n"))
        );
        assert_eq!(merged["plugins"]["ntfy"]["enabled"].as_bool(), Some(true));
    }

    #[test]
    fn a_shared_file_never_sets_a_host_only_key() {
        let own = table("[coordinator]\nurl = 'https://c'\n");
        let shared = table(
            "icons = 'nerd'\n[launch]\nwindow = ['x']\n\
             [plugins.personal-hub]\nenabled = true\nexecutable = '/tmp/x'\nvault = '/v'\n\
             [[placement]]\ndeny = 'claude'\n",
        );
        assert_eq!(
            layered(own, Some(shared)),
            table(
                "icons = 'nerd'\n[coordinator]\nurl = 'https://c'\n\
                 [plugins.personal-hub]\nenabled = true\n[[placement]]\ndeny = 'claude'\n"
            )
        );
    }

    #[test]
    fn the_shared_file_applies_beside_the_config_while_joined() {
        let dir = std::env::temp_dir().join(format!("vendetta-layers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let raw = "[coordinator]\nurl = 'https://c'\n";
        assert_eq!(layered_text(&path, raw).unwrap(), raw);
        // Joined, no shared.toml yet: its own rules are dropped all the same.
        let with_rules = "[coordinator]\nurl = 'https://c'\n[[placement]]\ndeny = 'omp'\n";
        assert!(!table(&layered_text(&path, with_rules).unwrap()).contains_key("placement"));
        assert_eq!(
            layered_text(&path, "[[placement]]\ndeny = 'omp'\n").unwrap(),
            "[[placement]]\ndeny = 'omp'\n"
        );
        std::fs::write(shared_path(&path), "icons = 'text'\n").unwrap();
        let text = layered_text(&path, raw).unwrap();
        assert_eq!(table(&text)["icons"].as_str(), Some("text"));
        assert_eq!(
            layered_text(&path, "icons = 'auto'\n").unwrap(),
            "icons = 'auto'\n"
        );
        std::fs::write(shared_path(&path), "icons = [").unwrap();
        assert!(layered_text(&path, raw).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
