//! What install.sh keeps beside the config (`install.toml`).

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// What install.sh kept: the groups chosen, the checkout, and its commit.
#[derive(Debug, Default, PartialEq)]
pub struct InstallRecord {
    pub plugins: Vec<String>,
    /// The checkout built from, or the release kit installed from.
    pub source: Option<PathBuf>,
    pub revision: Option<String>,
    /// The release installed, whose archives a plugin is downloaded from.
    pub release: Option<String>,
}

pub fn record_path() -> PathBuf {
    let (config, _) = vendetta_protocol::config_path(None);
    config.with_file_name("install.toml")
}

pub fn read_record(path: &Path) -> Result<InstallRecord> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(InstallRecord::default());
    };
    let table: toml::Table =
        toml::from_str(&text).with_context(|| format!("Read {}", path.display()))?;
    let string = |key: &str| {
        table
            .get(key)
            .and_then(|value| value.as_str())
            .map(str::to_owned)
    };
    Ok(InstallRecord {
        plugins: string("plugins")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect(),
        source: string("source").map(PathBuf::from),
        revision: string("revision"),
        release: string("release"),
    })
}

pub(crate) fn write_record(path: &Path, record: &InstallRecord) -> Result<()> {
    let mut table = toml::Table::new();
    table.insert("plugins".into(), record.plugins.join(",").into());
    if let Some(source) = &record.source {
        table.insert("source".into(), source.display().to_string().into());
    }
    if let Some(revision) = &record.revision {
        table.insert("revision".into(), revision.clone().into());
    }
    if let Some(release) = &record.release {
        table.insert("release".into(), release.clone().into());
    }
    let text = format!(
        "# What install.sh built, which a rerun builds again; `vendetta plugin install` and\n\
         # `remove` change `plugins`, and build from `source` while it is at `revision`.\n{}",
        toml::to_string(&table)?
    );
    let temporary = path.with_extension(format!("toml.tmp.{}", std::process::id()));
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, path).with_context(|| format!("Write {}", path.display()))
}
