//! The coordinator's shared layer on a joined worker: `shared_settings` from
//! its link, resolved for this worker (its name there, OS, and own tags),
//! written whole to `shared.toml` beside its config, which the config
//! reload then applies. Kept while the coordinator is down and across
//! restarts; `coordinator leave` removes it. config.toml is never written.

use anyhow::{Context, Result};
use std::path::Path;
use vendetta_base::settings::{placement::Rule, shared::Entry};

/// The first lines of `shared.toml`.
pub(crate) const HEADER: &str = "# Generated from the coordinator's [[shared]] and [[placement]]; edits are overwritten.\n\
# Set a value in config.toml to override it on this worker.\n\n";

/// The coordinator's `shared_settings`, applied to this worker.
pub(crate) fn told(name: &str, entries: &[Entry], placement: &[Rule]) {
    let config = vendetta_base::config::running()
        .map(Path::to_owned)
        .unwrap_or_else(vendetta_base::config::default_path);
    match write(&config, name, entries, placement) {
        Ok(true) => eprintln!("Coordinator: shared settings updated"),
        Ok(false) => {}
        Err(error) => eprintln!("Coordinator: shared settings not applied: {error:#}"),
    }
}

/// This worker's tags, from its own config: `[worker] tags` is never shared.
fn own_tags(config: &Path) -> Vec<String> {
    std::fs::read_to_string(config)
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|table| table.get("worker")?.get("tags")?.clone().try_into().ok())
        .unwrap_or_default()
}

/// The `shared.toml` text `entries` and `placement` give this worker.
pub(crate) fn text(
    name: &str,
    os: &str,
    tags: &[String],
    entries: &[Entry],
    placement: &[Rule],
) -> Result<String> {
    let layer = vendetta_base::settings::shared::resolve(entries, name, os, tags);
    let (mut kept, ignored) = vendetta_base::settings::shared::keep_shareable(&layer);
    for reason in ignored {
        eprintln!("Coordinator: a shared setting ignored: {reason}");
    }
    if !placement.is_empty() {
        kept.insert("placement".into(), toml::Value::try_from(placement)?);
    }
    let body = toml::to_string(&kept)?;
    // A layer this worker cannot read would stop its config applying at all.
    vendetta_base::config::Config::parse(&body, Path::new("shared.toml"))?;
    Ok(format!("{HEADER}{body}"))
}

/// Writes the shared layer beside `config` when it changed; whether it did.
pub(crate) fn write(
    config: &Path,
    name: &str,
    entries: &[Entry],
    placement: &[Rule],
) -> Result<bool> {
    let text = text(
        name,
        std::env::consts::OS,
        &own_tags(config),
        entries,
        placement,
    )?;
    let path = vendetta_protocol::config::shared_path(config);
    if std::fs::read_to_string(&path).is_ok_and(|now| now == text) {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let staged = path.with_file_name(format!(".shared.toml.{}", std::process::id()));
    std::fs::write(&staged, &text).with_context(|| format!("Write {}", staged.display()))?;
    std::fs::rename(&staged, &path).with_context(|| format!("Write {}", path.display()))?;
    Ok(true)
}

/// Leaving the coordinator: its layer goes.
pub(crate) fn forget(config: &Path) -> Result<()> {
    let path = vendetta_protocol::config::shared_path(config);
    match std::fs::remove_file(&path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("Remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(text: &str) -> Vec<Entry> {
        text.parse::<toml::Table>().unwrap()["shared"]
            .clone()
            .try_into()
            .unwrap()
    }

    #[test]
    fn the_layer_is_written_whole_for_this_worker_and_read_under_its_config() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config.toml");
        std::fs::write(
            &config,
            "[coordinator]\nurl = 'https://c.example'\n[worker]\ntags = ['gpu']\n\
             [auto_delete]\nafter = '1d'\n[[placement]]\ndeny = '*'\n",
        )
        .unwrap();
        let shared = entries(
            "[[shared]]\nsettings.auto_delete.after = '3d'\nsettings.auto_delete.enabled = true\n\
             [[shared]]\non = { tag = 'gpu' }\nsettings.icons = 'nerd'\n\
             [[shared]]\non = { worker = 'other' }\nsettings.icons = 'text'\n\
             [[shared]]\nsettings.launch.window = ['ignored']\n",
        );
        assert!(write(&config, "box", &shared, &[]).unwrap());
        assert!(!write(&config, "box", &shared, &[]).unwrap());
        let path = vendetta_protocol::config::shared_path(&config);
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.starts_with(HEADER));
        assert!(!written.contains("ignored"));
        let loaded = vendetta_base::config::Config::load(Some(config.clone())).unwrap();
        // Its own wins; the shared layer fills the rest; its own rules go.
        assert_eq!(loaded.auto_delete.after, "1d");
        assert!(loaded.auto_delete.enabled);
        assert_eq!(loaded.icons, vendetta_protocol::Icons::Nerd);
        assert!(loaded.placement.is_empty());
        // A removed key leaves the file; rules come with it.
        let rules: Vec<Rule> = toml::from_str::<toml::Table>("[[r]]\ndeny = '*'\n").unwrap()["r"]
            .clone()
            .try_into()
            .unwrap();
        assert!(write(&config, "box", &shared[1..2], &rules).unwrap());
        let loaded = vendetta_base::config::Config::load(Some(config.clone())).unwrap();
        assert!(!loaded.auto_delete.enabled);
        assert_eq!(loaded.placement.len(), 1);
        forget(&config).unwrap();
        assert!(!path.exists());
        forget(&config).unwrap();
    }
}
