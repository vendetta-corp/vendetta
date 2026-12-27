//! The coordinator's shared layer on a joined worker: `shared_settings` from
//! its link, resolved for this worker (its name there, OS, and own tags),
//! written whole to `shared.toml` beside its config, which the config
//! reload then applies. Kept while the coordinator is down and across
//! restarts; `coordinator leave` removes it. config.toml is never written.
//! A setting this worker can't take (a plugin or harness not installed here)
//! is left out and logged; the rest applies; every load of the config checks
//! it again (`vendetta_base::config::layered`). A layer whose write failed is
//! retried until it is written or the next arrives.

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

/// Writes `told`; whether it is done with: written, or refused as it will
/// be on every try. Only a failed write is tried again.
fn apply((name, entries, placement): &Told) -> bool {
    let config = vendetta_base::config::running()
        .map(Path::to_owned)
        .unwrap_or_else(vendetta_base::config::default_path);
    let text = match text(&config, name, std::env::consts::OS, entries, placement) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("Coordinator: shared settings not applied: {error:#}");
            return true;
        }
    };
    match put(&config, &text) {
        Ok(true) => {
            eprintln!("Coordinator: shared settings updated");
            crate::worker::config_reload::written();
            true
        }
        Ok(false) => true,
        Err(error) => {
            eprintln!("Coordinator: shared settings not written, tried again: {error:#}");
            false
        }
    }
}

/// This worker's own config as a table; empty while it has none, or one that
/// doesn't read.
fn own(config: &Path) -> toml::Table {
    std::fs::read_to_string(config)
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .unwrap_or_default()
}

/// The `shared.toml` text `entries` and `placement` give the worker whose
/// config is at `config`: each setting its config loads with, every other
/// left out and logged, so one it can't take never stops the rest. Refused
/// only for rules of the wrong shape.
pub(crate) fn text(
    config: &Path,
    name: &str,
    os: &str,
    entries: &[Entry],
    placement: &[Rule],
) -> Result<String> {
    let mut own = own(config);
    let tags: Vec<String> = own
        .get("worker")
        .and_then(|worker| worker.get("tags"))
        .and_then(|tags| tags.clone().try_into().ok())
        .unwrap_or_default();
    // Its own config as it loads alone: one that doesn't is no measure.
    if vendetta_base::config::loads(&own, &toml::Table::new()).is_err() {
        own = toml::Table::new();
    }
    let layer = vendetta_base::settings::shared::resolve(entries, name, os, &tags);
    let (kept, ignored) = vendetta_base::settings::shared::keep_shareable(&layer);
    for reason in ignored {
        eprintln!("Coordinator: a shared setting ignored: {reason}");
    }
    let (mut kept, ignored) = vendetta_base::config::fitting(&own, kept);
    for reason in ignored {
        eprintln!("Coordinator: a shared setting ignored: {reason}");
    }
    // The rules by shape alone: a harness unknown here never matches.
    vendetta_base::settings::placement::shape(placement)?;
    if !placement.is_empty() {
        kept.insert("placement".into(), toml::Value::try_from(placement)?);
    }
    Ok(format!("{HEADER}{}", toml::to_string(&kept)?))
}

/// Writes the shared layer beside `config` when it changed; whether it did.
#[cfg(test)]
pub(crate) fn write(
    config: &Path,
    name: &str,
    entries: &[Entry],
    placement: &[Rule],
) -> Result<bool> {
    let text = text(config, name, std::env::consts::OS, entries, placement)?;
    put(config, &text)
}

/// `text` as the shared layer beside `config`, when it differs; whether it did.
fn put(config: &Path, text: &str) -> Result<bool> {
    let path = vendetta_protocol::config::shared_path(config);
    if std::fs::read_to_string(&path).is_ok_and(|now| now == text) {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let staged = path.with_file_name(format!(".shared.toml.{}", std::process::id()));
    let written = stage(&staged, text).and_then(|()| {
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

    /// A harness's launch settings under this worker's own: its `args` replace
    /// the shared list whole, its `env` wins by variable, `on` selects, and
    /// its `command` is never shared.
    #[test]
    fn launch_settings_lie_under_the_workers_own() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config.toml");
        let joined = "[coordinator]\nurl = 'https://c.example'\n[worker]\ntags = ['gpu']\n";
        std::fs::write(&config, joined).unwrap();
        let shared = entries(
            "[[shared]]\nsettings.harnesses.claude.args = ['--dangerously-skip-permissions']\n\
             settings.harnesses.claude.env = { A = 'shared', B = 'shared' }\n\
             settings.harnesses.claude.command = ['elsewhere']\n\
             [[shared]]\non = { tag = 'gpu' }\nsettings.harnesses.codex.args = ['--gpu']\n\
             [[shared]]\non = { worker = 'other' }\nsettings.harnesses.claude.args = ['--other']\n",
        );
        assert!(write(&config, "box", &shared, &[]).unwrap());
        let show = |key: &str| crate::worker::config_show::lines(&config, Some(key)).unwrap();
        let harness = |name: &str| {
            let loaded = vendetta_base::config::Config::load(Some(config.clone())).unwrap();
            loaded.harnesses.harnesses.get(name).cloned().unwrap()
        };
        assert_eq!(harness("claude").args, ["--dangerously-skip-permissions"]);
        assert_eq!(harness("claude").environment, ["A=shared", "B=shared"]);
        assert!(harness("claude").command.is_none());
        assert_eq!(harness("codex").args, ["--gpu"]);
        assert_eq!(
            show("harnesses.claude.args"),
            ["harnesses.claude.args = [\"--dangerously-skip-permissions\"]  # coordinator"]
        );
        std::fs::write(
            &config,
            format!(
                "{joined}[harnesses.claude]\nargs = ['--own']\nenv = {{ B = 'own', C = 'own' }}\n"
            ),
        )
        .unwrap();
        assert_eq!(harness("claude").args, ["--own"]);
        assert_eq!(
            harness("claude").environment,
            ["A=shared", "B=own", "C=own"]
        );
        assert_eq!(
            show("harnesses.claude.env"),
            [
                "harnesses.claude.env.A = \"shared\"  # coordinator",
                "harnesses.claude.env.B = \"own\"  # this worker",
                "harnesses.claude.env.C = \"own\"  # this worker",
            ]
        );
        // Its own empty list drops the shared arguments.
        std::fs::write(&config, format!("{joined}[harnesses.claude]\nargs = []\n")).unwrap();
        assert!(harness("claude").args.is_empty());
        // A sandbox's worker and a person's have joined none: the layer beside
        // their config gives them nothing (their launches: `world::shared_launch`).
        std::fs::write(&config, "[harnesses.claude]\nmodels = ['opus']\n").unwrap();
        assert!(harness("claude").args.is_empty());
        assert!(harness("claude").environment.is_empty());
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
        let loaded = vendetta_base::config::Config::load(Some(config.clone())).unwrap();
        assert_eq!(loaded.icons, vendetta_protocol::Icons::Nerd);
        assert_eq!(loaded.placement.len(), 2);
        // A malformed rule still refuses the layer, once: it is never retried.
        let malformed = rules("[[placement]]\nreason = 'x'\n");
        assert!(text(&config, "box", "linux", &shared, &malformed).is_err());
        vendetta_base::config::set_running(Some(config));
        told("box", &shared, &malformed);
        assert!(PENDING.lock().unwrap().is_none());
        vendetta_base::config::set_running(None);
    }

    /// A setting this worker can't take is left out alone: a plugin not
    /// installed here, a default harness it doesn't run. The rest applies,
    /// and one installed here is taken.
    #[test]
    fn a_setting_unknown_here_is_left_out_alone_and_a_plugin_waits_to_install() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config.toml");
        std::fs::write(&config, "[coordinator]\nurl = 'https://c.example'\n").unwrap();
        let shared = entries(
            "[[shared]]\nsettings.icons = 'nerd'\n\
             settings.plugins.not-installed-here.enabled = true\n\
             settings.harnesses.default = 'not-installed-here'\n",
        );
        assert!(write(&config, "box", &shared, &[]).unwrap());
        let written =
            std::fs::read_to_string(vendetta_protocol::config::shared_path(&config)).unwrap();
        // A plugin turned on and not installed here waits to be installed; a
        // default harness this worker lacks is left out.
        assert!(
            written.contains("[plugins.not-installed-here]\nenabled = true"),
            "{written}"
        );
        assert!(!written.contains("default"), "{written}");
        let loaded = vendetta_base::config::Config::load(Some(config.clone())).unwrap();
        assert_eq!(loaded.icons, vendetta_protocol::Icons::Nerd);
        // The worker's own table makes the plugin one it can take.
        let installed = temp.path().join("plugin");
        std::fs::write(&installed, "").unwrap();
        std::fs::write(
            &config,
            format!(
                "[coordinator]\nurl = 'https://c.example'\n\
                 [plugins.not-installed-here]\ncommand = [{:?}]\nenabled = false\n",
                installed.display().to_string()
            ),
        )
        .unwrap();
        write(&config, "box", &shared, &[]).unwrap();
        let written =
            std::fs::read_to_string(vendetta_protocol::config::shared_path(&config)).unwrap();
        assert!(
            written.contains("[plugins.not-installed-here]"),
            "{written}"
        );
        assert!(!written.contains("default"), "{written}");
    }

    /// The layer was checked against the config as it was when written: an
    /// edit of the config afterwards that a shared setting no longer loads
    /// with leaves that setting out on every read, and the rest still applies.
    #[test]
    fn a_shared_setting_the_config_no_longer_takes_is_left_out_when_read() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config.toml");
        let installed = temp.path().join("plugin");
        std::fs::write(&installed, "").unwrap();
        std::fs::write(
            &config,
            format!(
                "[coordinator]\nurl = 'https://c.example'\n\
                 [plugins.harness-mine]\ncommand = [{:?}]\nharness = true\n",
                installed.display().to_string()
            ),
        )
        .unwrap();
        let shared =
            entries("[[shared]]\nsettings.icons = 'nerd'\nsettings.harnesses.default = 'mine'\n");
        assert!(write(&config, "box", &shared, &[]).unwrap());
        let written =
            std::fs::read_to_string(vendetta_protocol::config::shared_path(&config)).unwrap();
        assert!(written.contains("default = \"mine\""), "{written}");
        // The owner removes the harness; the layer stays as written.
        std::fs::write(&config, "[coordinator]\nurl = 'https://c.example'\n").unwrap();
        let loaded = vendetta_base::config::Config::load(Some(config.clone())).unwrap();
        assert_eq!(loaded.icons, vendetta_protocol::Icons::Nerd);
        assert!(loaded.harnesses.default.is_none());
        let reloaded = crate::worker::config_reload::Loaded::read(&config).unwrap();
        assert_eq!(reloaded.config.icons, vendetta_protocol::Icons::Nerd);
        // A config broken on its own is no measure of the layer: its own
        // error comes back, and no shared setting is tried or blamed.
        std::fs::write(
            &config,
            "[coordinator]\nurl = 'https://c.example'\nicons = 5\n",
        )
        .unwrap();
        let Err(error) = vendetta_base::config::Config::load(Some(config.clone())) else {
            panic!("a broken config loaded");
        };
        let error = format!("{error:#}");
        assert!(error.contains("config.toml"), "{error}");
        // Its line, as the owner's file reads: the third.
        assert!(error.contains("line 3"), "{error}");
        assert!(!error.contains("shared"), "{error}");
    }

    /// A plugin's own keys reach this worker as it declares them: a shipped
    /// plugin's marked ones, an installed one's manifest `shared`; the rest of
    /// its table, and the never-list, stay each worker's.
    #[test]
    fn a_plugins_declared_keys_are_kept() {
        let temp = tempfile::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("plugin-keys");
        instance.set_var("XDG_DATA_HOME", temp.path().join("data"));
        instance.run(|| {
            let folder = vendetta_protocol_rt::data_directory().join("plugins/notes");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(
                folder.join("install.json"),
                r#"{"name": "notes", "shared": ["theme"]}"#,
            )
            .unwrap();
            let program = temp.path().join("notes");
            std::fs::write(&program, "").unwrap();
            let config = temp.path().join("config.toml");
            std::fs::write(
                &config,
                format!(
                    "[coordinator]\nurl = 'https://c.example'\n\
                     [plugins.notes]\ncommand = [{:?}]\nenabled = false\n",
                    program.display().to_string()
                ),
            )
            .unwrap();
            let shared = entries(
                "[[shared]]\nsettings.plugins.notes.theme = 'dark'\n\
                 settings.plugins.notes.width = 3\n\
                 settings.plugins.notes.enabled = true\n\
                 settings.plugins.terminal-tmux.tab_labels = true\n\
                 settings.plugins.terminal-tmux.socket = '/tmp/s'\n",
            );
            assert!(write(&config, "box", &shared, &[]).unwrap());
            let written =
                std::fs::read_to_string(vendetta_protocol::config::shared_path(&config)).unwrap();
            let layer: toml::Table = written.parse().unwrap();
            assert_eq!(layer["plugins"]["notes"]["theme"].as_str(), Some("dark"));
            assert_eq!(layer["plugins"]["notes"]["enabled"].as_bool(), Some(true));
            assert!(
                layer["plugins"]["notes"].get("width").is_none(),
                "{written}"
            );
            assert_eq!(
                layer["plugins"]["terminal-tmux"]["tab_labels"].as_bool(),
                Some(true)
            );
            assert!(!written.contains("socket"), "{written}");
            // Its own command and switch win; the declared key applies.
            let layers = vendetta_base::settings::shared::Layers::read(&config).unwrap();
            let effective = layers.effective();
            assert_eq!(
                effective["plugins"]["notes"]["theme"].as_str(),
                Some("dark")
            );
            assert_eq!(
                effective["plugins"]["notes"]["enabled"].as_bool(),
                Some(false)
            );
            assert_eq!(
                layers.source(&["plugins", "notes", "theme"]),
                vendetta_base::settings::shared::Source::Coordinator
            );
            let shown = crate::worker::config_show::lines(&config, Some("plugins.notes")).unwrap();
            assert!(
                shown.contains(&"plugins.notes.theme = \"dark\"  # coordinator".to_owned()),
                "{shown:?}"
            );
            // Uninstalled, a stale layer's key is dropped on load.
            std::fs::remove_file(folder.join("install.json")).unwrap();
            let effective = vendetta_base::settings::shared::Layers::read(&config)
                .unwrap()
                .effective();
            assert!(effective["plugins"]["notes"].get("theme").is_none());
        });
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
