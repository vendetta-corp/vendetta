//! The coordinator's shared layer on a joined worker: `shared_settings` from
//! its link, resolved for this worker (its name there, OS, and own tags),
//! written whole to `shared.toml` beside its config, which the config
//! reload then applies. Kept while the coordinator is down and across
//! restarts; `coordinator leave` removes it. config.toml is never written.
//! A layer that failed to apply is retried until it does or the next arrives.

use anyhow::{Context, Result};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use vendetta_base::settings::{placement::Rule, shared::Entry};

/// What the coordinator last told, while it is not applied, and when it was
/// last tried.
type Told = (String, Vec<Entry>, Vec<Rule>);

vendetta_instance::instance_local! {
    static PENDING: Mutex<Option<(Told, Instant)>> = Mutex::new(None);
}

/// The first lines of `shared.toml`.
pub(crate) const HEADER: &str = "# Generated from the coordinator's [[shared]] and [[placement]]; edits are overwritten.\n\
# Set a value in config.toml to override it on this worker.\n\n";

/// The coordinator's `shared_settings`, applied to this worker.
pub(crate) fn told(name: &str, entries: &[Entry], placement: &[Rule]) {
    let told = (name.to_owned(), entries.to_vec(), placement.to_vec());
    let failed = !apply(&told);
    *PENDING.lock().unwrap() = failed.then(|| (told, Instant::now()));
}

/// Retries a layer that failed to apply, at most every `SHARED_RETRY`; called
/// from the link's loop.
pub(crate) fn retry() {
    let every = vendetta_protocol::timer("SHARED_RETRY", Duration::from_secs(30));
    let mut pending = PENDING.lock().unwrap();
    let Some((told, tried)) = pending.as_mut() else {
        return;
    };
    if tried.elapsed() < every {
        return;
    }
    if apply(told) {
        *pending = None;
    } else {
        *tried = Instant::now();
    }
}

/// Writes `told`; whether it is in place.
fn apply((name, entries, placement): &Told) -> bool {
    let config = vendetta_base::config::running()
        .map(Path::to_owned)
        .unwrap_or_else(vendetta_base::config::default_path);
    match write(&config, name, entries, placement) {
        Ok(true) => {
            eprintln!("Coordinator: shared settings updated");
            true
        }
        Ok(false) => true,
        Err(error) => {
            eprintln!("Coordinator: shared settings not applied: {error:#}");
            false
        }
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
    // A layer this worker cannot read would stop its config applying at all.
    vendetta_base::config::Config::parse(&toml::to_string(&kept)?, Path::new("shared.toml"))?;
    // The rules by shape alone: a harness unknown here never matches.
    vendetta_base::settings::placement::shape(placement)?;
    if !placement.is_empty() {
        kept.insert("placement".into(), toml::Value::try_from(placement)?);
    }
    Ok(format!("{HEADER}{}", toml::to_string(&kept)?))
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
    let written = stage(&staged, &text).and_then(|()| {
        std::fs::rename(&staged, &path).with_context(|| format!("Write {}", path.display()))
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    written.map(|()| true)
}

/// `text` in `staged`, on disk before it replaces the layer.
fn stage(staged: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    let mut file =
        std::fs::File::create(staged).with_context(|| format!("Write {}", staged.display()))?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .with_context(|| format!("Write {}", staged.display()))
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

    fn rules(text: &str) -> Vec<Rule> {
        text.parse::<toml::Table>().unwrap()["placement"]
            .clone()
            .try_into()
            .unwrap()
    }

    /// A rule naming a harness unknown here still applies, with the rest of
    /// the layer; it never matches here.
    #[test]
    fn a_harness_unknown_here_never_blocks_the_layer() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config.toml");
        std::fs::write(&config, "[coordinator]\nurl = 'https://c.example'\n").unwrap();
        let shared = entries("[[shared]]\nsettings.icons = 'nerd'\n");
        let placement =
            rules("[[placement]]\ndeny = 'not-installed-here'\n[[placement]]\ndeny = 'omp'\n");
        assert!(write(&config, "box", &shared, &placement).unwrap());
        let loaded = vendetta_base::config::Config::load(Some(config)).unwrap();
        assert_eq!(loaded.icons, vendetta_protocol::Icons::Nerd);
        assert_eq!(loaded.placement.len(), 2);
        // A malformed rule still refuses the layer.
        assert!(
            text(
                "box",
                "linux",
                &[],
                &shared,
                &rules("[[placement]]\nreason = 'x'\n")
            )
            .is_err()
        );
    }

    /// A layer that fails to apply is kept and applied by a later retry; the
    /// staged file never stays behind.
    #[test]
    fn a_failed_layer_is_retried() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("conf");
        std::fs::create_dir_all(&folder).unwrap();
        let config = folder.join("config.toml");
        std::fs::write(&config, "[coordinator]\nurl = 'https://c.example'\n").unwrap();
        vendetta_base::config::set_running(Some(config.clone()));
        // shared.toml can't be replaced while a folder holds its name.
        let path = vendetta_protocol::config::shared_path(&config);
        std::fs::create_dir_all(path.join("blocked")).unwrap();
        told(
            "box",
            &entries("[[shared]]\nsettings.icons = 'nerd'\n"),
            &[],
        );
        assert!(PENDING.lock().unwrap().is_some());
        let names = || {
            std::fs::read_dir(&folder)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect::<Vec<_>>()
        };
        assert!(
            names().iter().all(|name| !name.starts_with(".shared")),
            "{:?}",
            names()
        );
        std::fs::remove_dir_all(&path).unwrap();
        PENDING.lock().unwrap().as_mut().unwrap().1 = Instant::now() - Duration::from_secs(3600);
        retry();
        assert!(PENDING.lock().unwrap().is_none());
        let loaded = vendetta_base::config::Config::load(Some(config)).unwrap();
        assert_eq!(loaded.icons, vendetta_protocol::Icons::Nerd);
        vendetta_base::config::set_running(None);
    }
}
