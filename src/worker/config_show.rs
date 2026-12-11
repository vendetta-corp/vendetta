//! `vendetta config show [KEY]`: each value this worker runs with and where
//! it comes from: `default`, `coordinator` (its shared layer),
//! `coordinator, enforced`, or `this worker` (config.toml).

use anyhow::{Result, bail};
use std::path::Path;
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
                line(&path.join("."), value, layers.source(&parts).label())
            })
            .collect());
    };
    let parts: Vec<&str> = key.split('.').collect();
    if let Some(value) = lookup(&effective, &parts) {
        let mut found = Vec::new();
        match value {
            toml::Value::Table(table) => {
                leaves(
                    table,
                    &mut parts.iter().map(|part| part.to_string()).collect(),
                    &mut found,
                );
            }
            value => found.push((parts.iter().map(|part| part.to_string()).collect(), value)),
        }
        return Ok(found
            .into_iter()
            .map(|(path, value)| {
                let at: Vec<&str> = path.iter().map(String::as_str).collect();
                line(&path.join("."), value, layers.source(&at).label())
            })
            .collect());
    }
    match crate::config_keys::default_of(key) {
        Some(default) => Ok(vec![format!("{key} = {default}  # default")]),
        None if crate::config_keys::known(key) => Ok(vec![format!("{key} is unset  # default")]),
        None => bail!("{key} is no config key (docs/configuration-keys.md lists them)"),
    }
}

fn line(key: &str, value: &toml::Value, source: &str) -> String {
    let value = match value {
        toml::Value::Table(table) if table.is_empty() => "{}".to_owned(),
        value => toml::Value::to_string(value),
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
        assert_eq!(lines(&config, Some("auto_delete")).unwrap().len(), 2);
        assert!(lines(&config, Some("no.such")).is_err());
    }
}
