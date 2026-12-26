//! `vendetta config show [KEY]`: each value this worker runs with and where
//! it comes from: `default`, `coordinator` (its shared layer),
//! `coordinator, enforced`, or `this worker` (config.toml).

use crate::config_keys::{Node, dotted};
use anyhow::{Result, bail};
use std::path::Path;
use vendetta_base::project_identity::without_login;
use vendetta_base::settings::shared::{Layers, leaves, lookup};

/// The lines `config show` prints for the config at `config`.
pub(crate) fn lines(config: &Path, key: Option<&str>) -> Result<Vec<String>> {
    let layers = Layers::read(config)?;
    let effective = layers.effective();
    let Some(key) = key else {
        let mut found = Vec::new();
        leaves(&effective, &mut Vec::new(), &mut found);
        return Ok(found
            .into_iter()
            .map(|(path, value)| {
                let parts: Vec<&str> = path.iter().map(String::as_str).collect();
                line(&dotted(&path), value, layers.source(&parts).label())
            })
            .collect());
    };
    let names = crate::config_keys::parts(key)?;
    let parts: Vec<&str> = names.iter().map(String::as_str).collect();
    let node = crate::config_keys::node(&names);
    let set = lookup(&effective, &parts);
    if set.is_none() && node.is_none() {
        // A plugin Vendetta does not ship names its own keys.
        if matches!(parts.as_slice(), ["plugins", name, ..] if vendetta_plugins::shipped_manifest(name).is_none())
        {
            return Ok(vec![format!("{key} is unset")]);
        }
        bail!("{}", crate::config_keys::unknown(&names));
    }
    let mut lines = Vec::new();
    match set {
        Some(toml::Value::Table(table)) => {
            let mut found = Vec::new();
            leaves(table, &mut names.clone(), &mut found);
            // An empty table is itself a leaf: its keys below say more.
            found.retain(|(path, _)| path.len() > names.len());
            for (path, value) in found {
                let at: Vec<&str> = path.iter().map(String::as_str).collect();
                lines.push(line(&dotted(&path), value, layers.source(&at).label()));
            }
        }
        Some(value) => return Ok(vec![line(key, value, layers.source(&parts).label())]),
        None => {}
    }
    // The table's keys that nothing sets, with their defaults.
    let children = node.map(Node::children).unwrap_or_default();
    for (name, child) in &children {
        let mut path = names.clone();
        path.push((*name).to_owned());
        let at: Vec<&str> = path.iter().map(String::as_str).collect();
        if lookup(&effective, &at).is_none() {
            lines.push(unset(&dotted(&path), *child));
        }
    }
    if lines.is_empty() {
        lines.push(match (set, node) {
            (None, Some(node)) => unset(key, node),
            _ => format!("[{key}] is set, and empty"),
        });
    }
    Ok(lines)
}

/// The line for a key nothing sets.
fn unset(key: &str, node: Node) -> String {
    match node.default() {
        Some(default) => format!("{key} = {default}  # default"),
        None => format!("{key} is unset"),
    }
}

/// `KEY = VALUE  # SOURCE`; a password or token is said to be set, never printed,
/// and a URL is printed without its login.
fn line(key: &str, value: &toml::Value, source: &str) -> String {
    let parts = crate::config_keys::parts(key).unwrap_or_default();
    let node = crate::config_keys::node(&parts);
    if crate::worker::config_edit::credential(&parts, node, value) {
        return format!("{key} is set, hidden  # {source}");
    }
    let value = match value {
        toml::Value::Table(table) if table.is_empty() => "{}".to_owned(),
        value => without_login(&value.to_string()),
    };
    format!("{key} = {value}  # {source}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_name_their_layer_and_unset_keys_their_default() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config.toml");
        std::fs::write(
            &config,
            "[coordinator]\nurl = 'https://c'\n[auto_delete]\nafter = '1d'\n",
        )
        .unwrap();
        std::fs::write(
            temp.path().join("shared.toml"),
            "[auto_delete]\nafter = '3d'\nenabled = true\n[[placement]]\ndeny = '*'\n",
        )
        .unwrap();
        let all = lines(&config, None).unwrap();
        assert!(
            all.contains(&"auto_delete.after = \"1d\"  # this worker".to_owned()),
            "{all:?}"
        );
        assert!(
            all.contains(&"auto_delete.enabled = true  # coordinator".to_owned()),
            "{all:?}"
        );
        assert!(
            all.iter().any(|line| line.starts_with("placement = ")
                && line.ends_with("# coordinator, enforced")),
            "{all:?}"
        );
        assert_eq!(
            lines(&config, Some("auto_delete.enabled")).unwrap(),
            ["auto_delete.enabled = true  # coordinator"]
        );
        assert_eq!(
            lines(&config, Some("teams.remind_after")).unwrap(),
            ["teams.remind_after = \"15m\"  # default"]
        );
        let table = lines(&config, Some("auto_delete")).unwrap();
        assert!(
            table.contains(&"auto_delete.ephemeral_after = \"30m\"  # default".to_owned()),
            "{table:?}"
        );
        assert!(lines(&config, Some("no.such")).is_err());
        // A URL without its login.
        std::fs::write(
            &config,
            "[plugins.notes]\nsource = 'https://me:invented-pw@h.dev/o/notes'\n\
             mirrors = ['https://t@h.dev/a', 'git@h.dev:o/b']\n",
        )
        .unwrap();
        assert_eq!(
            lines(&config, Some("plugins.notes")).unwrap()[..2],
            [
                "plugins.notes.mirrors = [\"https://h.dev/a\", \"git@h.dev:o/b\"]  # this worker",
                "plugins.notes.source = \"https://h.dev/o/notes\"  # this worker",
            ]
        );
        for text in [
            "[harnesses.claude.env]\nAPI_KEY = 'sk-1'\n",
            // A token where a reference belongs, or in a list of tables.
            "[plugins.telegram]\ntoken = { secret = 'sk-1' }\n",
            "[plugins.telegram]\ntoken = { env = 'sk-1' }\n",
            "[[plugins.mine.accounts]]\ntoken = 'sk-1'\n",
            // White space in a URL's login.
            "[plugins.mine]\nurl = 'https://me:a sk-1@h.dev/o'\n",
        ] {
            std::fs::write(&config, text).unwrap();
            let shown = lines(&config, None).unwrap().join("\n");
            assert!(shown.contains("is set, hidden"), "{shown}");
            assert!(!shown.contains("sk-1"), "{shown}");
        }
    }
}
