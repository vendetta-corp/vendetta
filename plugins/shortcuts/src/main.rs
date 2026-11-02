//! Desktop-wide keys, supervised by the notification worker. The worker and
//! its plugins offer actions by name, such as `muxscope:chooser` or
//! `dictation:toggle`, and `[plugins.shortcuts.keys]` gives them keys. A key is
//! bound on Hyprland while its action is offered, again within a second of a
//! change to either and after Hyprland reloads its config, and the keys end
//! with this plugin.
mod hyprland;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use muxscope_host::keys::Applied;
use muxscope_protocol::{Action, Client, Heartbeat, KEY, Topic};
use muxscope_ui_common::plugin::{load_config, terminating, watch_termination};
use serde::Deserialize;
use std::{collections::BTreeMap, path::PathBuf, time::Duration};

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
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    _enabled: Option<bool>,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    /// Each action's key, by the action's name.
    keys: BTreeMap<String, String>,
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

/// An action the worker or a plugin offers.
#[derive(Deserialize)]
struct Offered {
    plugin: String,
    #[serde(flatten)]
    action: Action,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let (path, _) = muxscope_protocol::config_path(cli.config.clone());
    let _: Config = load_config(cli.config.as_deref())?;
    muxscope_protocol::exit_on_panic();
    watch_termination()?;
    let client = Client::from_env("shortcuts")?;
    client.subscribe(&[Topic::Actions, Topic::Resync])?;
    client.call("report_health", serde_json::json!({"state": "running"}))?;
    let lua = muxscope_protocol::state_directory().join("shortcuts/hyprland.lua");
    let mut applied = Applied::new(lua, path);
    let heartbeat = Heartbeat::new("Shortcuts", Duration::from_secs(120));
    let mut offered = offered(&client)?;
    let mut again = true;
    let mut reported = String::new();
    let result = (|| -> Result<()> {
        while !terminating() {
            heartbeat.beat();
            if client.next_event(KEEP)?.is_some() {
                client.drain_events()?;
                offered = self::offered(&client)?;
                applied.stale();
            }
            ensure!(!client.closed(), "Control connection closed");
            // Hyprland reloading its config drops the binds.
            again |= !hyprland::alive();
            let outcome = applied.refresh(
                again,
                || render(cli.config.as_deref(), &offered),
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

/// The actions the worker and its plugins offer.
fn offered(client: &Client) -> Result<Vec<Offered>> {
    let listed = client.call("actions", serde_json::json!({}))?;
    Ok(serde_json::from_value(listed["actions"].clone())?)
}

/// A key for each action the config names, while it is offered. A key set for
/// two names is refused, keeping the keys as they were. A name offered twice
/// goes to the first that offers it; the log says so, and names what nothing
/// offers now.
fn render(config: Option<&std::path::Path>, offered: &[Offered]) -> Result<String> {
    let config: Config = load_config(config)?;
    let mut binds: Vec<hyprland::Bind> = Vec::new();
    let mut absent = Vec::new();
    for (name, key) in &config.plugins.shortcuts.keys {
        ensure!(
            muxscope_protocol::valid_name(name),
            "plugins.shortcuts.keys names actions as namespace:action, not {name}"
        );
        let bound =
            hyprland::key(key).with_context(|| format!("plugins.shortcuts.keys.\"{name}\""))?;
        if let Some((other, _)) = config
            .plugins
            .shortcuts
            .keys
            .iter()
            .find(|(other, other_key)| *other < name && *other_key == key)
        {
            anyhow::bail!("plugins.shortcuts.keys sets {key} for both {other} and {name}");
        }
        let mut offering = offered.iter().filter(|offer| offer.action.name == *name);
        let Some(offer) = offering.next() else {
            absent.push(name.as_str());
            continue;
        };
        if let Some(other) = offering.next() {
            eprintln!(
                "muxscope-shortcuts: {name} is {}'s; {} offers it too",
                offer.plugin, other.plugin
            );
        }
        let run: Vec<String> = offer
            .action
            .run
            .iter()
            .map(|word| {
                if word == KEY {
                    key.clone()
                } else {
                    word.clone()
                }
            })
            .collect();
        binds.push(hyprland::Bind {
            key: bound,
            command: hyprland::command(&run),
            description: offer.action.description.clone(),
        });
    }
    if !absent.is_empty() {
        eprintln!(
            "muxscope-shortcuts: nothing offers {} now",
            absent.join(", ")
        );
    }
    Ok(hyprland::arm(&binds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_go_to_offered_actions_by_name() {
        let directory =
            std::env::temp_dir().join(format!("muxscope-shortcuts-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let config = directory.join("config.toml");
        std::fs::write(
            &config,
            "[plugins.shortcuts.keys]\n\"muxscope:chooser\" = 'alt+s'\n\
             \"dictation:toggle\" = 'super+shift+ctrl+alt+g'\n\"dictation:cancel\" = 'escape'\n\
             \"kitty:chooser\" = 'super+s'\n",
        )
        .unwrap();
        let offer = |plugin: &str, name: &str, run: &[&str]| Offered {
            plugin: plugin.into(),
            action: Action {
                name: name.into(),
                run: run.iter().map(|word| (*word).to_owned()).collect(),
                description: name.into(),
            },
        };
        let offered = [
            offer(
                "muxscope",
                "muxscope:chooser",
                &["/bin/muxscope", "shortcut", "chooser", "--key", KEY],
            ),
            offer(
                "dictation",
                "dictation:toggle",
                &["/bin/muxscope-dictation", "toggle"],
            ),
            offer(
                "host-kitty",
                "kitty:chooser",
                &["/bin/muxscope", "--host", "kitty"],
            ),
        ];
        let lua = render(Some(&config), &offered).unwrap();
        assert!(
            lua.contains(r#"hl.bind("ALT + S", hl.dsp.exec_cmd("'/bin/muxscope' 'shortcut' 'chooser' '--key' 'alt+s'")"#),
            "{lua}"
        );
        assert!(lua.contains(
            r#"hl.bind("SUPER + SHIFT + CTRL + ALT + G", hl.dsp.exec_cmd("'/bin/muxscope-dictation' 'toggle'")"#
        ));
        assert!(lua.contains(
            r#"hl.bind("SUPER + S", hl.dsp.exec_cmd("'/bin/muxscope' '--host' 'kitty'")"#
        ));
        // Not offered now: no key.
        assert!(!lua.contains("Escape"), "{lua}");
        for bad in [
            "\"muxscope:chooser\" = 'alt+s'\n\"kitty:chooser\" = 'alt+s'",
            "\"chooser\" = 'alt+s'",
            "\"muxscope:chooser\" = 'Alt+S'",
            "togle = 1",
        ] {
            std::fs::write(&config, format!("[plugins.shortcuts.keys]\n{bad}\n")).unwrap();
            assert!(render(Some(&config), &offered).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
