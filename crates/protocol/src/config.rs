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

/// The configuration a worker runs with: its own `own` over the `shared`
/// layer while it is joined (`own` has `[coordinator]`), the [`ENFORCED`]
/// keys the shared layer's alone; else `own`.
pub fn layered(mut own: toml::Table, shared: Option<toml::Table>) -> toml::Table {
    let Some(mut shared) = shared.filter(|_| own.contains_key("coordinator")) else {
        return own;
    };
    for key in ENFORCED {
        own.remove(*key);
    }
    merge(&mut shared, own);
    shared
}

/// `raw`, the config file at `path`, with the shared layer beside it, as
/// text; `raw` itself when none applies, so its errors keep their lines.
pub fn layered_text(path: &std::path::Path, raw: &str) -> anyhow::Result<String> {
    use anyhow::Context;
    let shared_path = shared_path(path);
    let shared = match std::fs::read_to_string(&shared_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(raw.to_owned()),
        Err(error) => {
            return Err(error).with_context(|| format!("Read {}", shared_path.display()));
        }
    };
    let own: toml::Table =
        toml::from_str(raw).with_context(|| format!("Parse {}", path.display()))?;
    if !own.contains_key("coordinator") {
        return Ok(raw.to_owned());
    }
    let shared: toml::Table =
        toml::from_str(&shared).with_context(|| format!("Parse {}", shared_path.display()))?;
    Ok(toml::to_string(&layered(own, Some(shared)))?)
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
        assert_eq!(layered(own.clone(), None), own);
    }

    #[test]
    fn the_shared_file_applies_beside_the_config_while_joined() {
        let dir = std::env::temp_dir().join(format!("vendetta-layers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let raw = "[coordinator]\nurl = 'https://c'\n";
        assert_eq!(layered_text(&path, raw).unwrap(), raw);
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
