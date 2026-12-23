//! Desktop-wide keys, supervised by the notification worker. The worker and
//! its plugins offer actions by name, such as `vendetta:chooser` or
//! `dictation:toggle`, and `[plugins.shortcuts.keys]` gives them keys. A key is
//! bound while its action is offered, again within a second of a change to
//! either, and the keys end with this plugin: on Hyprland in its Lua state, and
//! again after Hyprland reloads its config; on macOS by the Vendetta app.
//! It also serves the `desktop` service the worker asks to bring a window
//! forward (`focus_window`) and to say which has focus (`focused_window`).
mod hyprland;
mod macos;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};
use vendetta_plugin_rt::{checked_table, plugin_table, terminating};
use vendetta_protocol::{
    Action, Event, KEY, ServiceCall, Topic,
    rpc::desktop::{FOCUS_WINDOW, FOCUSED_WINDOW},
};
use vendetta_protocol_rt::{Client, Heartbeat};
use vendetta_terminal::keys::{Applied, combination};

/// How often Hyprland hears that the binds are still wanted, and the config is
/// checked for changes.
const KEEP: Duration = Duration::from_millis(400);
/// How soon a key the Mac app says was pressed runs its action.
const PRESS: Duration = Duration::from_millis(30);

/// Desktop-wide keys for the actions Vendetta and its plugins offer, on Hyprland
/// or macOS.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
    /// The desktop that holds the keys: `hyprland` or `macos`; `auto` picks this
    /// system's.
    #[schemars(extend("default" = "auto"))]
    platform: Option<Platform>,
    /// Each action's key, by the action's name, such as
    /// `"dictation:toggle" = "super+d"`.
    #[schemars(extend("x-shared" = true))]
    keys: BTreeMap<String, String>,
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
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Platform {
    /// macOS on a Mac, Hyprland elsewhere.
    Auto,
    /// Hyprland.
    Hyprland,
    /// The Vendetta macOS app.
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

    /// `key` written one way: two keys that read the same are one here.
    fn combination(self, key: &str) -> String {
        let one = combination(key);
        match one.strip_suffix("+BACKSPACE") {
            // A Mac's Delete is what others call Backspace.
            Some(held) if self == Self::Macos => format!("{held}+DELETE"),
            _ => one,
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
        eprintln!("vendetta-shortcuts: reply to {}: {error:#}", taken.method);
    }
}

fn main() {
    vendetta_protocol_rt::run_main("Error", run);
}

fn run() -> Result<()> {
    let explicit = vendetta_plugin_rt::config_flag(
        "vendetta-shortcuts",
        env!("CARGO_PKG_VERSION"),
        "Desktop-wide keys for Vendetta; started by the notification worker",
    );
    let (path, _) = vendetta_protocol_rt::config_path(explicit.clone());
    let config = plugin_table::<Settings>(explicit.as_deref(), "shortcuts")?;
    let platform = config
        .settings
        .unwrap_or_default()
        .platform
        .unwrap_or(Platform::Auto)
        .resolve();
    vendetta_protocol_rt::supervise()?;
    let mut desktop = Desktop::start(platform)?;
    let client = Client::from_env("shortcuts")?;
    client.subscribe(&[Topic::Actions, Topic::ServiceCalls, Topic::Resync])?;
    client.call("set_services", json!({ "services": declaration() }))?;
    let saved = vendetta_protocol_rt::state_directory().join(match platform {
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
                    let binds = render(explicit.as_deref(), &offered, &mut absent)?;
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
                eprintln!("vendetta-shortcuts: {message}");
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
                eprintln!("vendetta-shortcuts: unavailable: {reason}");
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

/// The `keys` table's rules: an action's name and a key each, and no key set for
/// two names, however each writes it.
fn check(settings: &Settings) -> Result<()> {
    let keys = &settings.keys;
    let platform = settings.platform.unwrap_or(Platform::Auto).resolve();
    let mut taken = BTreeMap::new();
    for (name, key) in keys {
        ensure!(
            vendetta_protocol::valid_name(name),
            "plugins.shortcuts.keys names actions as namespace:action, not {name}"
        );
        ensure!(
            vendetta_protocol::valid_key(key),
            "plugins.shortcuts.keys.\"{name}\" names keys as alt+s or super+shift+g, not {key}"
        );
        if let Some((other, same)) = taken.insert(platform.combination(key), (name, key)) {
            ensure!(
                same == key,
                "plugins.shortcuts.keys sets one key twice: {same} for {other} and {key} for {name}"
            );
            anyhow::bail!("plugins.shortcuts.keys sets {key} for both {other} and {name}");
        }
    }
    Ok(())
}

/// A key for each action the config names, while it is offered. A table
/// [`check`] refuses keeps the keys as they were. A name offered twice
/// goes to the first that offers it; the log says so, and names what nothing
/// has offered yet, once each in `absent`.
fn render(
    config: Option<&Path>,
    offered: &[Offered],
    absent: &mut BTreeSet<String>,
) -> Result<Vec<Bind>> {
    let config = checked_table(config, "shortcuts", check)?;
    let keys = &config.settings.unwrap_or_default().keys;
    let mut binds = Vec::new();
    let mut missing = Vec::new();
    for (name, key) in keys {
        let mut offering = offered.iter().filter(|offer| offer.action.name == *name);
        let Some(offer) = offering.next() else {
            if absent.insert(name.clone()) {
                missing.push(name.as_str());
            }
            continue;
        };
        if let Some(other) = offering.next() {
            eprintln!(
                "vendetta-shortcuts: {name} is {}'s; {} offers it too",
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
            "vendetta-shortcuts: nothing offers {} yet",
            missing.join(", ")
        );
    }
    Ok(binds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("shortcuts");
    }

    #[test]
    fn keys_go_to_offered_actions_by_name() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("config.toml");
        std::fs::write(
            &config,
            "[plugins.shortcuts.keys]\n\"vendetta:chooser\" = 'alt+s'\n\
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
                "vendetta",
                "vendetta:chooser",
                &["/bin/vendetta", "shortcut", "chooser", "--key", KEY],
            ),
            offer(
                "dictation",
                "dictation:toggle",
                &["/bin/vendetta-dictation", "toggle"],
            ),
            offer(
                "terminal-kitty",
                "kitty:chooser",
                &["/bin/vendetta", "--terminal", "kitty"],
            ),
        ];
        let mut absent = BTreeSet::new();
        let binds = render(Some(&config), &offered, &mut absent).unwrap();
        let lua = Platform::Hyprland.encode(&binds).unwrap();
        assert!(
            lua.contains(r#"hl.bind("ALT + S", hl.dsp.exec_cmd("'/bin/vendetta' 'shortcut' 'chooser' '--key' 'alt+s'")"#),
            "{lua}"
        );
        assert!(lua.contains(
            r#"hl.bind("SUPER + SHIFT + CTRL + ALT + G", hl.dsp.exec_cmd("'/bin/vendetta-dictation' 'toggle'")"#
        ));
        assert!(lua.contains(
            r#"hl.bind("SUPER + S", hl.dsp.exec_cmd("'/bin/vendetta' '--terminal' 'kitty'")"#
        ));
        // Not offered now: no key, and noted once.
        assert!(!lua.contains("Escape"), "{lua}");
        assert!(absent.contains("dictation:cancel"));
        // The Mac app gets the same keys, as Vendetta writes them.
        let mac = Platform::Macos.encode(&binds).unwrap();
        assert_eq!(
            serde_json::from_str::<Vec<Bind>>(&mac).unwrap(),
            binds,
            "{mac}"
        );
        for bad in [
            "\"vendetta:chooser\" = 'alt+s'\n\"kitty:chooser\" = 'alt+s'",
            "\"chooser\" = 'alt+s'",
            "\"vendetta:chooser\" = 'Alt+S'",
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
    fn a_shared_key_that_breaks_a_rule_costs_no_other() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("config.toml");
        std::fs::write(
            &config,
            "[coordinator]\nurl = 'https://c.example'\n[plugins.shortcuts.keys]\n\"mine:go\" = 'alt+g'\n",
        )
        .unwrap();
        // A bad key, a bad name, one this worker's own has, and a good one.
        std::fs::write(
            directory.path().join("shared.toml"),
            "[plugins.shortcuts.keys]\n\"a:bad\" = 'Alt+S'\nchooser = 'alt+c'\n\
             \"a:taken\" = 'alt+g'\n\"a:good\" = 'alt+s'\n",
        )
        .unwrap();
        let settings = checked_table(Some(&config), "shortcuts", check)
            .unwrap()
            .settings
            .unwrap();
        let keys: Vec<_> = settings.keys.iter().map(|(a, k)| (&**a, &**k)).collect();
        assert_eq!(keys, [("a:good", "alt+s"), ("mine:go", "alt+g")]);
    }

    #[test]
    fn a_key_set_twice_is_named_as_each_action_writes_it() {
        let refused = |keys: &str| {
            let text = format!(
                "[plugins.shortcuts]\nplatform = 'macos'\n[plugins.shortcuts.keys]\n{keys}"
            );
            let table = vendetta_plugin_rt::parse_plugin_table::<Settings>(&text, "shortcuts");
            check(&table.unwrap().settings.unwrap())
                .unwrap_err()
                .to_string()
        };
        let error = refused("\"a:x\" = 'alt+backspace'\n\"b:y\" = 'alt+delete'\n");
        assert!(
            error.contains("alt+backspace for a:x and alt+delete for b:y"),
            "{error}"
        );
        let error = refused("\"a:x\" = 'alt+s'\n\"b:y\" = 'alt+s'\n");
        assert!(error.contains("sets alt+s for both a:x and b:y"), "{error}");
    }

    /// A key is one however it is written, so a shared one never takes the
    /// worker's own.
    #[test]
    fn a_shared_key_written_another_way_gives_way() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("config.toml");
        let kept = |platform: &str, own: &str, shared: &str| {
            std::fs::write(
                &config,
                format!(
                    "[coordinator]\nurl = 'https://c.example'\n[plugins.shortcuts]\n\
                     platform = '{platform}'\n[plugins.shortcuts.keys]\n\"mine:go\" = '{own}'\n"
                ),
            )
            .unwrap();
            std::fs::write(
                directory.path().join("shared.toml"),
                format!("[plugins.shortcuts.keys]\n\"a:taken\" = '{shared}'\n"),
            )
            .unwrap();
            let settings = checked_table(Some(&config), "shortcuts", check).unwrap();
            settings
                .settings
                .unwrap()
                .keys
                .into_keys()
                .collect::<Vec<_>>()
        };
        for (own, shared) in [
            ("super+shift+g", "shift+super+g"),
            ("super+enter", "super+return"),
            ("super+page_up", "super+prior"),
        ] {
            assert_eq!(kept("hyprland", own, shared), ["mine:go"], "{own} {shared}");
        }
        assert_eq!(kept("macos", "alt+backspace", "alt+delete"), ["mine:go"]);
        assert_eq!(
            kept("hyprland", "alt+backspace", "alt+delete"),
            ["a:taken", "mine:go"]
        );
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
        let config = vendetta_plugin_rt::parse_plugin_table::<Settings>(
            "[plugins.shortcuts]\nplatform = 'macos'\n",
            "shortcuts",
        )
        .unwrap();
        assert_eq!(
            config.settings.unwrap_or_default().platform,
            Some(Platform::Macos)
        );
        assert!(
            vendetta_plugin_rt::parse_plugin_table::<Settings>(
                "[plugins.shortcuts]\nplatform = 'gnome'\n",
                "shortcuts"
            )
            .is_err()
        );
    }
}
