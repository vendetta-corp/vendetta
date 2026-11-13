//! Desktop-wide keys, supervised by the notification worker. The worker and
//! its plugins offer actions by name, such as `muxscope:chooser` or
//! `dictation:toggle`, and `[plugins.shortcuts.keys]` gives them keys. A key is
//! bound while its action is offered, again within a second of a change to
//! either, and the keys end with this plugin: on Hyprland in its Lua state, and
//! again after Hyprland reloads its config; on macOS by the Muxscope app.
//! It also serves the `desktop` service the worker asks to bring a window
//! forward (`focus_window`) and to say which has focus (`focused_window`).
mod hyprland;
mod macos;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use muxscope_host::keys::Applied;
use muxscope_protocol::{
    Action, Client, Event, Heartbeat, KEY, ServiceCall, Topic,
    rpc::desktop::{FOCUS_WINDOW, FOCUSED_WINDOW},
};
use muxscope_ui_common::plugin::{load_config, terminating, watch_termination};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::Duration,
};

/// How often Hyprland hears that the binds are still wanted, and the config is
/// checked for changes.
const KEEP: Duration = Duration::from_millis(400);
/// How soon a key the Mac app says was pressed runs its action.
const PRESS: Duration = Duration::from_millis(30);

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
    /// `auto`, `hyprland`, or `macos`.
    platform: Option<Platform>,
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

/// One key and the action it runs, as both desktops get it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bind {
    /// As `alt+s`.
    pub key: String,
    pub run: Vec<String>,
    pub description: String,
}

/// The desktop that binds the keys.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Platform {
    Auto,
    Hyprland,
    Macos,
}

impl Platform {
    fn resolve(self) -> Self {
        match self {
            Self::Auto if cfg!(target_os = "macos") => Self::Macos,
            Self::Auto => Self::Hyprland,
            chosen => chosen,
        }
    }

    /// The binds as this desktop keeps them, in its state file.
    fn encode(self, binds: &[Bind]) -> Result<String> {
        match self {
            Self::Macos => macos::encode(binds),
            _ => hyprland::encode(binds),
        }
    }
}

/// The keys on one desktop, while this plugin runs.
enum Desktop {
    Hyprland,
    Macos(macos::Hotkeys),
}

impl Desktop {
    fn start(platform: Platform) -> Result<Self> {
        Ok(match platform {
            Platform::Macos => Self::Macos(macos::Hotkeys::bind(macos::socket()?)?),
            _ => Self::Hyprland,
        })
    }

    /// Whether the desktop still holds what it was last given. On macOS, apps
    /// that connect get the keys, and the keys they say were pressed run.
    fn alive(&mut self) -> Result<bool> {
        match self {
            Self::Hyprland => Ok(hyprland::alive()),
            Self::Macos(hotkeys) => hotkeys.tick().map(|()| true),
        }
    }

    /// Whether this desktop can hold keys now, and if not, why.
    fn ready(&self) -> Result<()> {
        match self {
            Self::Hyprland => hyprland::ready(),
            Self::Macos(_) => Ok(()),
        }
    }

    fn load(&mut self, text: &str) -> Result<()> {
        match self {
            Self::Hyprland => hyprland::load(text),
            Self::Macos(hotkeys) => hotkeys.load(text),
        }
    }

    fn stop(&mut self) {
        match self {
            Self::Hyprland => {
                let _ = hyprland::stop();
            }
            Self::Macos(hotkeys) => hotkeys.stop(),
        }
    }

    /// Bring forward the window that holds process `pid`.
    fn focus(&mut self, pid: u32) -> Result<()> {
        match self {
            Self::Hyprland => hyprland::focus(pid),
            Self::Macos(hotkeys) => hotkeys.activate(pid),
        }
    }

    /// The process of the focused window; 0 with none.
    fn focused(&self) -> Result<u32> {
        match self {
            Self::Hyprland => hyprland::focused(),
            Self::Macos(_) => anyhow::bail!("macOS says which app is in front only with a key"),
        }
    }

    /// Answers one call of the `desktop` service.
    fn answer(&mut self, call: &ServiceCall) -> Result<Value> {
        match call.method.as_str() {
            FOCUS_WINDOW => {
                let pid = call.args["pid"]
                    .as_u64()
                    .and_then(|pid| u32::try_from(pid).ok())
                    .filter(|pid| *pid > 1)
                    .context("focus_window takes a process, pid")?;
                self.focus(pid)?;
                Ok(json!({}))
            }
            FOCUSED_WINDOW => Ok(json!({ "pid": self.focused()? })),
            other => anyhow::bail!("desktop has no method {other}"),
        }
    }
}

/// The `desktop` service: the worker alone calls it.
fn declaration() -> Value {
    json!([{"name": "desktop", "methods": [
        {"name": FOCUS_WINDOW, "deadline_ms": 5000, "max_calls": 2},
        {"name": FOCUSED_WINDOW, "deadline_ms": 5000, "max_calls": 2},
    ]}])
}

/// Takes call `call` and answers it once.
fn serve_call(client: &Client, desktop: &mut Desktop, call: u64) {
    let Ok(taken) = client
        .call("service_take", json!({ "call": call }))
        .and_then(|taken| Ok(serde_json::from_value::<ServiceCall>(taken)?))
    else {
        return;
    };
    let reply = match desktop.answer(&taken) {
        Ok(result) => json!({"call": call, "result": result}),
        Err(error) => json!({"call": call, "error": format!("{error:#}")}),
    };
    // A caller gone by now is no fault of this plugin's.
    if let Err(error) = client.call("service_reply", reply) {
        eprintln!("muxscope-shortcuts: reply to {}: {error:#}", taken.method);
    }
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
    let config: Config = load_config(cli.config.as_deref())?;
    let platform = config
        .plugins
        .shortcuts
        .platform
        .unwrap_or(Platform::Auto)
        .resolve();
    muxscope_protocol::exit_on_panic();
    watch_termination()?;
    let mut desktop = Desktop::start(platform)?;
    let client = Client::from_env("shortcuts")?;
    client.subscribe(&[Topic::Actions, Topic::ServiceCalls, Topic::Resync])?;
    client.call("set_services", json!({ "services": declaration() }))?;
    let saved = muxscope_protocol::state_directory().join(match platform {
        Platform::Macos => "shortcuts/macos.json",
        _ => "shortcuts/hyprland.lua",
    });
    let mut applied = Applied::new(saved, path);
    let heartbeat = Heartbeat::new("Shortcuts", Duration::from_secs(120));
    let wait = match platform {
        Platform::Macos => PRESS,
        _ => KEEP,
    };
    let mut offered = offered(&client)?;
    let mut again = true;
    let mut reported = String::new();
    let mut absent = BTreeSet::new();
    let mut health = Health::default();
    let result = (|| -> Result<()> {
        while !terminating() {
            heartbeat.beat();
            let mut events = Vec::new();
            if let Some(event) = client.next_event(wait)? {
                events.push(event);
                events.extend(client.drain_events()?);
            }
            let mut changed = false;
            for event in events {
                match event {
                    Event::ServiceCall { call, .. } => serve_call(&client, &mut desktop, call),
                    Event::ServiceCancelled { .. } => {}
                    _ => changed = true,
                }
            }
            if changed {
                offered = self::offered(&client)?;
                applied.stale();
            }
            ensure!(!client.closed(), "Control connection closed");
            // Hyprland reloading its config drops the binds; with no Hyprland
            // at all, or one without Lua binds, this plugin is unavailable
            // until one is there.
            let lost = !desktop.alive()?;
            if lost && let Err(error) = desktop.ready() {
                health.report(&client, Some(format!("{error:#}")))?;
                continue;
            }
            health.report(&client, None)?;
            again |= lost;
            let outcome = applied.refresh(
                again,
                || {
                    let binds = render(cli.config.as_deref(), &offered, &mut absent)?;
                    platform.encode(&binds)
                },
                |_, text| desktop.load(text),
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
    desktop.stop();
    result
}

/// The health last reported, so each change is reported, and logged, once.
#[derive(Default)]
struct Health(Option<Option<String>>);

impl Health {
    /// Running, or unavailable for `reason`.
    fn report(&mut self, client: &Client, reason: Option<String>) -> Result<()> {
        if self.0.as_ref() == Some(&reason) {
            return Ok(());
        }
        let state = match &reason {
            Some(reason) => {
                eprintln!("muxscope-shortcuts: unavailable: {reason}");
                "unavailable"
            }
            None => "running",
        };
        client.call("report_health", serde_json::json!({ "state": state }))?;
        self.0 = Some(reason);
        Ok(())
    }
}

/// The actions the worker and its plugins offer.
fn offered(client: &Client) -> Result<Vec<Offered>> {
    let listed = client.call("actions", serde_json::json!({}))?;
    Ok(serde_json::from_value(listed["actions"].clone())?)
}

/// A key for each action the config names, while it is offered. A key set for
/// two names is refused, keeping the keys as they were. A name offered twice
/// goes to the first that offers it; the log says so, and names what nothing
/// has offered yet, once each in `absent`.
fn render(
    config: Option<&Path>,
    offered: &[Offered],
    absent: &mut BTreeSet<String>,
) -> Result<Vec<Bind>> {
    let config: Config = load_config(config)?;
    let keys = &config.plugins.shortcuts.keys;
    let mut binds = Vec::new();
    let mut missing = Vec::new();
    for (name, key) in keys {
        ensure!(
            muxscope_protocol::valid_name(name),
            "plugins.shortcuts.keys names actions as namespace:action, not {name}"
        );
        ensure!(
            muxscope_protocol::valid_key(key),
            "plugins.shortcuts.keys.\"{name}\" names keys as alt+s or super+shift+g, not {key}"
        );
        if let Some((other, _)) = keys
            .iter()
            .find(|(other, other_key)| *other < name && *other_key == key)
        {
            anyhow::bail!("plugins.shortcuts.keys sets {key} for both {other} and {name}");
        }
        let mut offering = offered.iter().filter(|offer| offer.action.name == *name);
        let Some(offer) = offering.next() else {
            if absent.insert(name.clone()) {
                missing.push(name.as_str());
            }
            continue;
        };
        if let Some(other) = offering.next() {
            eprintln!(
                "muxscope-shortcuts: {name} is {}'s; {} offers it too",
                offer.plugin, other.plugin
            );
        }
        let run = offer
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
        binds.push(Bind {
            key: key.clone(),
            run,
            description: offer.action.description.clone(),
        });
    }
    if !missing.is_empty() {
        eprintln!(
            "muxscope-shortcuts: nothing offers {} yet",
            missing.join(", ")
        );
    }
    Ok(binds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_go_to_offered_actions_by_name() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("config.toml");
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
        let mut absent = BTreeSet::new();
        let binds = render(Some(&config), &offered, &mut absent).unwrap();
        let lua = Platform::Hyprland.encode(&binds).unwrap();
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
        // Not offered now: no key, and noted once.
        assert!(!lua.contains("Escape"), "{lua}");
        assert!(absent.contains("dictation:cancel"));
        // The Mac app gets the same keys, as Muxscope writes them.
        let mac = Platform::Macos.encode(&binds).unwrap();
        assert_eq!(
            serde_json::from_str::<Vec<Bind>>(&mac).unwrap(),
            binds,
            "{mac}"
        );
        for bad in [
            "\"muxscope:chooser\" = 'alt+s'\n\"kitty:chooser\" = 'alt+s'",
            "\"chooser\" = 'alt+s'",
            "\"muxscope:chooser\" = 'Alt+S'",
            "togle = 1",
        ] {
            std::fs::write(&config, format!("[plugins.shortcuts.keys]\n{bad}\n")).unwrap();
            assert!(
                render(Some(&config), &offered, &mut absent).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn the_platform_is_this_desktop_unless_named() {
        let expected = if cfg!(target_os = "macos") {
            Platform::Macos
        } else {
            Platform::Hyprland
        };
        assert_eq!(Platform::Auto.resolve(), expected);
        assert_eq!(Platform::Macos.resolve(), Platform::Macos);
        let config: Config = toml::from_str("[plugins.shortcuts]\nplatform = 'macos'\n").unwrap();
        assert_eq!(config.plugins.shortcuts.platform, Some(Platform::Macos));
        assert!(toml::from_str::<Config>("[plugins.shortcuts]\nplatform = 'gnome'\n").is_err());
    }
}
