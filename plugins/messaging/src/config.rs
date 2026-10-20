//! The plugin reads the same `config.toml` as the core: the shared `[master]`
//! table, its own `[plugins.messaging]` table, and two facts it must not guess.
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
    personal_hub: Hub,
    harnesses: Harnesses,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    messaging: Settings,
    #[serde(flatten)]
    _others: toml::Table,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Hub {
    enabled: bool,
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
        personal_hub: file.personal_hub.enabled,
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
socket = "/tmp/muxscope-test.sock"
project = "master"
[[master.sessions.profiles]]
name = "reader"
[plugins.messaging]
command = ["muxscope-messaging"]
enabled = true
[plugins.messaging.telegram]
owner_id = 42
token = { env = "TEST_TOKEN" }
[plugins.hud]
command = ["hud"]
[personal_hub]
enabled = true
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
    fn plugin_table_rejects_unknown_keys_and_missing_socket() {
        for raw in [
            "[plugins.messaging]\ntelegramm = {}\n",
            "[master]\nsocket = \"/tmp/x.sock\"\nunknown = 1\n",
            "[plugins.messaging.telegram]\nowner_id = 42\ntoken = { env = \"TEST_TOKEN\" }\n",
            "[master]\nsocket = \"relative.sock\"\n[plugins.messaging.telegram]\nowner_id = 42\ntoken = { env = \"TEST_TOKEN\" }\n",
        ] {
            assert!(parse(raw).is_err(), "{raw}");
        }
        parse("").unwrap();
    }
}
