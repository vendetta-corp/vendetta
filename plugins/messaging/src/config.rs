//! The plugin reads the same `config.toml` as the core: the shared `[master]`
//! table, its own `[plugins.messaging]` table, whether `[plugins.personal-hub]`
//! runs, and the default harness.
use crate::{Settings, validate};
use anyhow::{Context, Result};
use muxscope_protocol::{Master, Provider};
use serde::Deserialize;
use std::path::PathBuf;

pub use muxscope_protocol::CONFIG_ENV;

pub struct Loaded {
    pub master: Master,
    pub settings: Settings,
    pub personal_hub: bool,
    pub default_provider: Provider,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct File {
    master: Master,
    plugins: Plugins,
    harnesses: Harnesses,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    messaging: Settings,
    #[serde(rename = "personal-hub")]
    personal_hub: Option<toml::Table>,
    #[serde(flatten)]
    _others: toml::Table,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Harnesses {
    default: Option<String>,
}

pub use muxscope_protocol::config_path as path;

pub fn load(explicit: Option<PathBuf>) -> Result<Loaded> {
    let (path, explicit) = path(explicit);
    if !explicit && !path.exists() {
        return parse("");
    }
    let raw = std::fs::read_to_string(&path).with_context(|| format!("Read {}", path.display()))?;
    parse(&raw).with_context(|| format!("Parse {}", path.display()))
}

fn parse(raw: &str) -> Result<Loaded> {
    let file: File = toml::from_str(raw)?;
    validate(&file.plugins.messaging, &file.master)?;
    Ok(Loaded {
        master: file.master,
        settings: file.plugins.messaging,
        personal_hub: file
            .plugins
            .personal_hub
            .is_some_and(|table| table.get("enabled") != Some(&toml::Value::Boolean(false))),
        default_provider: file
            .harnesses
            .default
            .as_deref()
            .and_then(Provider::parse)
            .unwrap_or(Provider::Claude),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_and_master_tables_load_while_core_tables_are_ignored() {
        let loaded = parse(
            r#"
view = "agents"
[notifications]
desktop = true
[master]
project = "master"
[[master.sessions.profiles]]
name = "reader"
[plugins.messaging]
command = ["muxscope-messaging"]
enabled = true
[plugins.messaging.telegram]
owner_id = 42
token = { env = "TEST_TOKEN" }
[plugins.hud-kitty]
command = ["hud-kitty"]
[plugins.personal-hub]
vault = "/tmp/vault"
[harnesses]
default = "omp"
"#,
        )
        .unwrap();
        assert_eq!(loaded.master.project, "master");
        assert_eq!(loaded.master.sessions.profiles.len(), 1);
        assert!(loaded.settings.telegram.is_some());
        assert!(loaded.personal_hub);
        assert_eq!(loaded.default_provider, Provider::Omp);
    }

    #[test]
    fn voice_limit_defaults_to_fifteen_minutes_within_bounds() {
        assert_eq!(parse("").unwrap().settings.voice.max_seconds, 900);
        let voice = |seconds: u32| {
            parse(&format!(
                "[plugins.messaging.voice]\nmax_seconds = {seconds}\n"
            ))
        };
        assert_eq!(voice(60).unwrap().settings.voice.max_seconds, 60);
        assert_eq!(voice(1800).unwrap().settings.voice.max_seconds, 1800);
        for seconds in [0, 59, 1801] {
            assert!(voice(seconds).is_err(), "{seconds}");
        }
        assert!(parse("[plugins.messaging.voice]\nseconds = 900\n").is_err());
    }

    #[test]
    fn plugin_table_rejects_unknown_keys() {
        for raw in [
            "[plugins.messaging]\ntelegramm = {}\n",
            "[master]\nproject = \"x\"\nunknown = 1\n",
        ] {
            assert!(parse(raw).is_err(), "{raw}");
        }
        parse("").unwrap();
    }
}
