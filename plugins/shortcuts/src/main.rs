//! Desktop-wide keys, supervised by the notification worker: Muxscope's own,
//! from `[plugins.shortcuts.keys]`, which run `muxscope shortcut` where the
//! owner is, and those other plugins ask the worker for, such as dictation's.
//! They are bound on Hyprland, again within a second of a change to either and
//! after Hyprland reloads its config, and they end with this plugin.
mod hyprland;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use muxscope_host::keys::{Applied, GlobalKeys};
use muxscope_protocol::{Client, Heartbeat, Shortcut, Topic};
use muxscope_ui_common::plugin::{load_config, terminating, watch_termination};
use serde::Deserialize;
use std::{path::PathBuf, time::Duration};

/// How often Hyprland hears that the binds are still wanted, and the config is
/// checked for changes.
const KEEP: Duration = Duration::from_millis(400);

#[derive(Parser)]
#[command(
    name = "muxscope-shortcuts",
    version,
    about = "Desktop-wide keys for Muxscope; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $MUXSCOPE_CONFIG, then the Muxscope config path.
    #[arg(long)]
    config: Option<PathBuf>,
}

/// `[plugins.shortcuts]`.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    _enabled: bool,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    /// Muxscope's own keys, anywhere on the desktop.
    keys: GlobalKeys,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            _enabled: true,
            _command: None,
            keys: GlobalKeys::default(),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    plugins: Plugins,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    shortcuts: Settings,
    #[serde(flatten)]
    _others: toml::Table,
}

/// A key another plugin asked for.
#[derive(Deserialize)]
struct Asked {
    plugin: String,
    #[serde(flatten)]
    shortcut: Shortcut,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let (path, named) = muxscope_protocol::config_path(cli.config.clone());
    let _: Config = load_config(cli.config.as_deref())?;
    muxscope_protocol::exit_on_panic();
    watch_termination()?;
    let client = Client::from_env("shortcuts")?;
    client.subscribe(&[Topic::Shortcuts, Topic::Resync])?;
    client.call("report_health", serde_json::json!({"state": "running"}))?;
    let mut program = vec![
        std::env::current_exe()?
            .with_file_name("muxscope")
            .to_string_lossy()
            .into_owned(),
    ];
    if named {
        program.extend(["--config".to_owned(), path.to_string_lossy().into_owned()]);
    }
    let lua = muxscope_protocol::state_directory().join("shortcuts/hyprland.lua");
    let mut applied = Applied::new(lua, path);
    let heartbeat = Heartbeat::new("Shortcuts", Duration::from_secs(120));
    let mut asked = asked(&client)?;
    let mut again = true;
    let mut reported = String::new();
    let result = (|| -> Result<()> {
        while !terminating() {
            heartbeat.beat();
            if client.next_event(KEEP)?.is_some() {
                client.drain_events()?;
                asked = self::asked(&client)?;
                applied.stale();
            }
            ensure!(!client.closed(), "Control connection closed");
            // Hyprland reloading its config drops the binds.
            again |= !hyprland::alive();
            let outcome = applied.refresh(
                again,
                || render(cli.config.as_deref(), &program, &asked),
                |_, lua| hyprland::load(lua),
            );
            again = false;
            let message = outcome
                .err()
                .map(|error| format!("{error:#}"))
                .unwrap_or_default();
            if !message.is_empty() && message != reported {
                eprintln!("muxscope-shortcuts: {message}");
            }
            reported = message;
        }
        Ok(())
    })();
    let _ = hyprland::stop();
    result
}

/// The keys other plugins asked the worker for.
fn asked(client: &Client) -> Result<Vec<Asked>> {
    let listed = client.call("shortcuts", serde_json::json!({}))?;
    Ok(serde_json::from_value(listed["shortcuts"].clone())?)
}

/// Every key: Muxscope's first, then other plugins'. A key asked for twice
/// keeps the first, and says so.
fn render(config: Option<&std::path::Path>, program: &[String], asked: &[Asked]) -> Result<String> {
    let config: Config = load_config(config)?;
    let mut binds: Vec<hyprland::Bind> = Vec::new();
    let mut add = |key: &str, run: Vec<String>, description: String, by: &str| -> Result<()> {
        let key = hyprland::key(key).with_context(|| format!("{by}: {key}"))?;
        if binds.iter().any(|bind| bind.key == key) {
            eprintln!("muxscope-shortcuts: {key} is taken; {by} does not get it");
            return Ok(());
        }
        binds.push(hyprland::Bind {
            key,
            command: hyprland::command(&run),
            description,
        });
        Ok(())
    };
    for (action, key) in config.plugins.shortcuts.keys.bindings() {
        let mut run = program.to_vec();
        run.extend(["shortcut", action, "--key", key].map(str::to_owned));
        add(
            key,
            run,
            format!("Muxscope: {action}"),
            "plugins.shortcuts.keys",
        )?;
    }
    for asked in asked {
        add(
            &asked.shortcut.key,
            asked.shortcut.run.clone(),
            asked.shortcut.description.clone(),
            &asked.plugin,
        )?;
    }
    Ok(hyprland::arm(&binds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muxscope_keys_come_first_and_a_taken_key_is_not_given_twice() {
        let directory =
            std::env::temp_dir().join(format!("muxscope-shortcuts-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let config = directory.join("config.toml");
        std::fs::write(&config, "[plugins.shortcuts.keys]\nagents = ''\n").unwrap();
        let asked = |key: &str| Asked {
            plugin: "dictation".into(),
            shortcut: Shortcut {
                key: key.into(),
                run: vec!["/bin/muxscope-dictation".into(), "toggle".into()],
                description: "Toggle dictation".into(),
            },
        };
        let lua = render(
            Some(&config),
            &["/bin/muxscope".into()],
            &[asked("super+shift+ctrl+alt+g"), asked("alt+s")],
        )
        .unwrap();
        assert!(lua.contains(r#"hl.bind("ALT + S", hl.dsp.exec_cmd("'/bin/muxscope' 'shortcut' 'chooser' '--key' 'alt+s'")"#), "{lua}");
        assert!(lua.contains(r#"hl.bind("SUPER + SHIFT + CTRL + ALT + G", hl.dsp.exec_cmd("'/bin/muxscope-dictation' 'toggle'")"#));
        assert_eq!(lua.matches(r#"hl.bind("ALT + S""#).count(), 1);
        assert!(!lua.contains("'agents'"));
        std::fs::write(&config, "[plugins.shortcuts.keys]\nchoser = 'alt+s'\n").unwrap();
        assert!(render(Some(&config), &[], &[]).is_err());
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
