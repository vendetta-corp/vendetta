//! What `vendetta config check` says beyond what the worker refuses: a plugin's own
//! table checked against its settings' schema (the worker leaves it to the plugin, which
//! then does not start), and names that match nothing here.

use crate::config_keys::{self, Node, dotted, nearest};
use anyhow::Result;
use std::path::Path;
use vendetta_base::settings::shared::{Layers, lookup};

/// Each problem in `config`'s plugin tables, by plugin: one keeps a plugin that is on
/// from starting.
pub(crate) fn plugins(config: &toml::Table) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for (name, table) in tables(config, "plugins") {
        let mut problems = Vec::new();
        plugin(name, table, &mut problems);
        found.extend(problems.into_iter().map(|problem| (name.clone(), problem)));
    }
    found
}

/// What is wrong with the plugins that are on in the config at `path`, a line each: their
/// tables, and the settings one that is on needs and nothing sets, the shared layer counted.
pub(crate) fn broken(path: &Path) -> Result<Vec<String>> {
    let layers = Layers::read(path)?;
    let config = vendetta_base::config::Config::load(Some(path.to_owned()))?;
    let mut found: Vec<String> = plugins(&layers.own)
        .into_iter()
        .filter(|(name, _)| on(&config, name))
        .map(|(_, problem)| problem)
        .collect();
    if let Some(coordinator) = &layers.coordinator {
        let coord_name = vendetta_protocol::config::COORDINATOR_FILE;
        for (name, problem) in plugins(coordinator) {
            if on(&config, &name) {
                found.push(format!("{coord_name}: {problem}"));
            }
        }
    }
    let effective = layers.effective();
    for name in vendetta_plugins::shipped_with_settings() {
        if !on(&config, name) {
            continue;
        }
        for (parts, node) in lacks(name, &effective) {
            let key = dotted(&parts);
            let place = if node.is_table() {
                ".secret REFERENCE"
            } else {
                " VALUE"
            };
            found.push(format!(
                "{name} is on and needs {key}: vendetta config set {key}{place}"
            ));
        }
    }
    Ok(found)
}

fn on(config: &vendetta_base::config::Config, name: &str) -> bool {
    vendetta_plugins::configured(&config.plugins, name).is_some_and(|plugin| plugin.enabled)
}

/// The settings plugin `name` needs that the config `effective` does not set; an empty
/// text sets nothing.
pub(crate) fn lacks(name: &str, effective: &toml::Table) -> Vec<(Vec<String>, Node)> {
    let table = ["plugins", name];
    if vendetta_plugins::shipped_manifest(name).is_none() {
        return Vec::new();
    }
    config_keys::node(&table)
        .map(Node::needs)
        .unwrap_or_default()
        .into_iter()
        .filter(|key| {
            lookup(effective, &["plugins", name, key])
                .is_none_or(|value| value.as_str() == Some(""))
        })
        .filter_map(|key| {
            let parts = vec!["plugins".to_owned(), name.to_owned(), key.to_owned()];
            config_keys::node(&parts).map(|node| (parts, node))
        })
        .collect()
}

/// A line for each name in the config at `path` that matches nothing on this host, and
/// for what is wrong with a plugin that is off.
pub(crate) fn warnings(path: &Path) -> Result<Vec<String>> {
    let layers = Layers::read(path)?;
    let config = vendetta_base::config::Config::load(Some(path.to_owned()))?;
    let mut found: Vec<String> = plugins(&layers.own)
        .into_iter()
        .filter(|(name, _)| !on(&config, name))
        .map(|(_, problem)| format!("{problem} (it is off)"))
        .collect();
    if let Some(coordinator) = &layers.coordinator {
        let coord_name = vendetta_protocol::config::COORDINATOR_FILE;
        for (name, problem) in plugins(coordinator) {
            if !on(&config, &name) {
                found.push(format!("{coord_name}: {problem} (it is off)"));
            }
        }
    }
    let value =
        |table: &str, key: &str| layers.own.get(table)?.get(key)?.as_str().map(str::to_owned);
    if let Some(terminal) = value("launch", "terminal").filter(|name| !name.is_empty()) {
        let plugin = format!("terminal-{terminal}");
        let on = layers
            .effective()
            .get("plugins")
            .is_some_and(|plugins| plugins.get(&plugin).is_some());
        if !on {
            found.push(format!(
                "launch.terminal: no [plugins.{plugin}] is on for {terminal:?}; it takes tmux or kitty, or another terminal plugin's name"
            ));
        }
    }
    if let Some(runtime) = value("sandboxes", "runtime") {
        let program = format!("vendetta-provision-{runtime}");
        let here = vendetta_plugins::sibling(&program).is_ok_and(|path| path.exists())
            || vendetta_protocol_rt::programs::on_path(&program).is_ok();
        if !here {
            found.push(format!(
                "sandboxes.runtime: {program} is not installed; for docker, podman, vm, or microvm run `vendetta plugin install sandboxes`"
            ));
        }
    }
    Ok(found)
}

/// The tables in `[section]`, by name.
fn tables<'a>(
    config: &'a toml::Table,
    section: &str,
) -> impl Iterator<Item = (&'a String, &'a toml::Table)> {
    config
        .get(section)
        .and_then(toml::Value::as_table)
        .into_iter()
        .flatten()
        .filter_map(|(name, table)| Some((name, table.as_table()?)))
}

fn plugin(name: &str, table: &toml::Table, found: &mut Vec<String>) {
    if vendetta_plugins::shipped_manifest(name).is_none() {
        let installed = crate::plugins::install::record(name).is_ok_and(|record| record.is_some());
        if !installed && !table.contains_key("command") && !table.contains_key("source") {
            let near = nearest(name, vendetta_plugins::shipped_with_settings())
                .map(|near| format!("; did you mean [plugins.{near}]?"))
                .unwrap_or_default();
            found.push(format!(
                "[plugins.{name}]: Vendetta ships no plugin {name}, and none is installed{near}"
            ));
        }
        return;
    }
    let base = ["plugins".to_owned(), name.to_owned()];
    let mut whole = true;
    for key in table.keys() {
        let parts = [base[0].clone(), base[1].clone(), key.clone()];
        let Some(node) = config_keys::node(&parts) else {
            whole = false;
            found.push(config_keys::unknown(&parts));
            continue;
        };
        let before = found.len();
        sources(&parts, node, &table[key], found);
        if found.len() > before {
            whole = false;
        } else if let Some(problem) = node.problem(&table[key]) {
            whole = false;
            found.push(format!("{}: {problem}", dotted(&parts)));
        }
    }
    // What its keys together lack, once each is right alone.
    if whole
        && let Some(problem) = config_keys::node(&base)
            .and_then(|node| node.problem(&toml::Value::Table(table.clone())))
    {
        found.push(format!("{}: {problem}", dotted(&base)));
    }
}

/// A line for each place in `value` that holds a token where it should say where one is.
fn sources(parts: &[String], node: Node, value: &toml::Value, found: &mut Vec<String>) {
    let at = || dotted(parts);
    match value {
        toml::Value::Table(table) if node.is_source() => {
            found.extend(no_reference(table).map(|problem| format!("{}.{problem}", at())));
        }
        _ if node.is_source() => found.push(format!(
            "{}: it takes a table with env, command, or secret, not the token itself",
            at()
        )),
        toml::Value::Table(table) => {
            for (key, value) in table {
                let mut parts = parts.to_vec();
                parts.push(key.clone());
                if let Some(node) = node.child(key) {
                    sources(&parts, node, value, found);
                }
            }
        }
        toml::Value::Array(items) => {
            for item in items {
                if let Some(node) = node.items() {
                    sources(parts, node, item, found);
                }
            }
        }
        _ => {}
    }
}

/// Why a token's `{ secret }` or `{ env }` names no place one is kept; never its text,
/// which may be the token.
pub(crate) fn no_reference(source: &toml::Table) -> Option<&'static str> {
    let text = |key: &str| source.get(key).and_then(toml::Value::as_str);
    if text("secret").is_some_and(|secret| !secret.contains("://")) {
        return Some(
            "secret: it takes where the token is kept, as SCHEME://VAULT/ITEM, not the token itself",
        );
    }
    let name = |env: &str| {
        !env.starts_with(|first: char| first.is_ascii_digit())
            && env
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    };
    if text("env").is_some_and(|env| env.is_empty() || !name(env)) {
        return Some(
            "env: it takes the name of the environment variable the token is in, not the token itself",
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn warned(text: &str) -> Vec<String> {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        std::fs::write(&path, text).unwrap();
        let mut found = broken(&path).unwrap();
        found.extend(warnings(&path).unwrap());
        found
    }

    #[test]
    fn a_plugins_table_is_checked_as_its_settings_are() {
        let one = |text: &str, says: &str| {
            let found = warned(text);
            assert_eq!(found.len(), 1, "{text}: {found:?}");
            assert!(found[0].contains(says), "{found:?}");
        };
        one("[plugins.telegrm]\n", "did you mean [plugins.telegram]?");
        one(
            "[plugins.telegram]\nenabled = false\ntokn = 'x'\n",
            "did you mean plugins.telegram.token?",
        );
        one("[plugins.ntfy]\nurl = 5\n", "plugins.ntfy.url");
        one(
            "[plugins.ntfy]\nurl = 'https://n/t'\ntoken = { secret = 'tk_1' }\n",
            "not the token itself",
        );
        for text in [
            "[plugins.git-proxy.hosts.h]\ntoken = 'ghp_x'\n",
            "[[plugins.forges.hosts]]\nkind = 'gitlab'\ntoken = 'ghp_x'\n",
            "[plugins.webhooks.hooks.h]\nsecret = { secret = 'ghp_x' }\n",
        ] {
            let found = warned(text).join("\n");
            assert!(found.contains("not the token itself"), "{text}: {found}");
            assert!(!found.contains("ghp_x"), "{text}: {found}");
        }
        one("[launch]\nterminal = 'ghostty'\n", "terminal-ghostty");
        assert_eq!(
            warned(
                "[plugins.mine]\ncommand = ['x']\nany = 1\n[plugins.ntfy]\nurl = 'https://n/t'\n"
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_plugin_that_is_on_without_what_it_needs_is_named_with_the_command() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        let broken = |text: &str| {
            std::fs::write(&path, text).unwrap();
            broken(&path).unwrap()
        };
        assert_eq!(
            broken("[plugins.ntfy]\n"),
            ["ntfy is on and needs plugins.ntfy.url: vendetta config set plugins.ntfy.url VALUE"]
        );
        assert_eq!(broken("[plugins.ntfy]\nurl = ''\n").len(), 1);
        // One that is off keeps nothing from working: its mistakes are warnings.
        assert!(broken("[plugins.ntfy]\nenabled = false\nurll = 1\n").is_empty());
        assert_eq!(warnings(&path).unwrap().len(), 1);
    }

    /// The example config and the one an install starts from have nothing wrong.
    #[test]
    fn the_example_config_has_no_warning() {
        let root = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
        for file in ["config.example.toml", "integrations/config.toml"] {
            let path = root.join(file);
            let config = std::fs::read_to_string(&path).unwrap().parse().unwrap();
            assert_eq!(plugins(&config), Vec::new(), "{file}");
            assert_eq!(warnings(&path).unwrap(), Vec::<String>::new(), "{file}");
        }
    }
}
