//! Configuration: `config.toml`, its defaults, and validation (`config.example.toml` shows every key).

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{path::PathBuf, sync::RwLock};

/// Settings the worker swaps when its config is reloaded. A reader gets the
/// value current when it asked, for as long as it runs: each replaced value
/// stays allocated, which a reload's few hundred bytes allow.
pub struct Live<T: 'static>(RwLock<Option<&'static T>>);

impl<T> Default for Live<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Live<T> {
    pub const fn new() -> Self {
        Self(RwLock::new(None))
    }

    pub fn set(&self, value: T) {
        *self.0.write().unwrap() = Some(Box::leak(Box::new(value)));
    }

    pub fn get(&self) -> Option<&'static T> {
        *self.0.read().unwrap()
    }
}

#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub icons: Icons,
    /// The TUI's settings, which `vendetta tui` reads (docs/chooser.md, "Settings").
    #[schemars(with = "serde_json::Map<String, serde_json::Value>")]
    pub tui: toml::Table,
    /// Desktop and phone alerts: what they show (docs/notifications.md).
    pub notifications: crate::settings::notifications::Settings,
    pub master: vendetta_protocol::Master,
    /// Each plugin's table, `enabled` and its own keys (docs/plugins.md).
    #[schemars(
        with = "std::collections::BTreeMap<String, serde_json::Map<String, serde_json::Value>>"
    )]
    pub plugins: std::collections::BTreeMap<String, vendetta_plugins::Plugin>,
    /// Schedules the scheduler runs (docs/scheduling.md).
    pub schedules: Schedules,
    /// Deleting stopped conversations from Vendetta after a while.
    pub auto_delete: crate::settings::auto_delete::Settings,
    /// Following up the team updates the worker sends managers.
    pub teams: crate::settings::teams::Settings,
    /// How this host launches each harness (`[harnesses.NAME]`).
    #[schemars(with = "crate::settings::harnesses::Configuration")]
    pub harnesses: crate::settings::harnesses::Settings,
    /// Where launches go: the terminal, and the window for agents outside one.
    pub launch: crate::settings::launch::Settings,
    /// Sandbox projects: projects whose agents run in their sandbox.
    pub sandboxes: crate::settings::sandboxes::Settings,
    /// SSH hosts sandboxes run on (`[hosts.NAME]`), given to `sandboxes`
    /// once parsed.
    pub hosts: std::collections::BTreeMap<String, crate::settings::sandboxes::HostSettings>,
    /// Both VM kinds, sandboxes and hosts (`[vms]`): given to `sandboxes`
    /// once parsed, and to each VM provisioner call as its settings.
    pub vms: vendetta_provision::vm_settings::VmSettings,
    /// The people on this host: the admin's own display name.
    pub instances: Instances,
    /// This worker's person, when it is a person's: written by the admin.
    pub person: Option<crate::settings::person::Settings>,
    /// What each person's sandboxes may use (the admin's).
    pub people: crate::settings::person::Limits,
    /// Secrets: what agents see and may read without asking. It applies as
    /// far as the owner confirmed it (`vendetta secret confirm`).
    pub secrets: vendetta_protocol::secrets::Policy,
    /// This worker as a place agents run (#40): its owner's tags.
    pub worker: Worker,
    /// The coordinator this worker joined (`vendetta coordinator join`); none: it works alone.
    pub coordinator: Option<crate::settings::coordinator::Settings>,
    /// The releases `vendetta update apply` installs.
    pub updates: Updates,
    /// Where targets' Claude login comes from by default (`[claude] login`).
    pub claude: crate::settings::claude::Settings,
    /// Workflows (`[workflows.NAME]`): instructions and team settings.
    pub workflows: std::collections::BTreeMap<String, crate::settings::workflows::Configured>,
    /// What agents may do in the owner's place (`[owner]`).
    pub owner: crate::settings::owner::Settings,
    /// Which harness, with which logins, may start on which place
    /// (`[[placement]]`); a joined worker takes its coordinator's instead.
    pub placement: Vec<crate::settings::placement::Rule>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Updates {
    /// The Ed25519 keys (base64) whose releases this worker installs, beside
    /// its own (`vendetta release key` on the host that publishes them).
    pub release_keys: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Worker {
    /// What a project's agents select this worker by, beside its OS.
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Instances {
    /// What other people see this person called; the login name when absent.
    pub display_name: Option<String>,
}

pub use vendetta_protocol::Icons;

#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Schedules {
    /// Completed one-time schedules kept for browsing; older ones are removed.
    pub keep_finished: usize,
}

impl Default for Schedules {
    fn default() -> Self {
        Self { keep_finished: 20 }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            icons: Icons::Auto,
            tui: toml::Table::new(),
            notifications: crate::settings::notifications::Settings::default(),
            master: vendetta_protocol::Master::default(),
            plugins: std::collections::BTreeMap::new(),
            schedules: Schedules::default(),
            auto_delete: crate::settings::auto_delete::Settings::default(),
            teams: crate::settings::teams::Settings::default(),
            harnesses: crate::settings::harnesses::Settings::default(),
            launch: crate::settings::launch::Settings::default(),
            sandboxes: crate::settings::sandboxes::Settings::default(),
            hosts: std::collections::BTreeMap::new(),
            vms: vendetta_provision::vm_settings::VmSettings::default(),
            instances: Instances::default(),
            person: None,
            people: crate::settings::person::Limits::default(),
            secrets: vendetta_protocol::secrets::Policy::default(),
            coordinator: None,
            worker: Worker::default(),
            updates: Updates::default(),
            claude: crate::settings::claude::Settings::default(),
            workflows: std::collections::BTreeMap::new(),
            owner: crate::settings::owner::Settings::default(),
            placement: Vec::new(),
        }
    }
}

/// The coordinator's shared layer this worker applies (`shared.toml` beside
/// the config it runs with).
pub fn shared_path() -> PathBuf {
    vendetta_protocol::config::shared_path(running().unwrap_or(&default_path()))
}

pub fn default_path() -> PathBuf {
    vendetta_protocol::dirs::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(vendetta_protocol::dirs::var_os("HOME").unwrap_or_default())
                .join(".config")
        })
        .join("vendetta/config.toml")
}

/// The absolute config file a worker passes to its plugins: the explicit
/// path, else the default location when it exists, else none.
pub fn path(explicit: Option<PathBuf>) -> Result<Option<PathBuf>> {
    let Some(path) = explicit.or_else(|| Some(default_path()).filter(|path| path.exists())) else {
        return Ok(None);
    };
    Ok(Some(std::path::absolute(path)?))
}

impl Config {
    /// What the core reads of `[plugins.terminal-tmux]`, which `load` validated.
    pub fn terminal_tmux(&self) -> vendetta_protocol::TerminalTmux {
        self.plugins
            .get(vendetta_protocol::TERMINAL_TMUX)
            .and_then(|plugin| plugin.settings().ok())
            .unwrap_or_default()
    }

    /// The tmux server Vendetta uses: `[plugins.terminal-tmux] socket`, else tmux's default.
    pub fn tmux_socket(&self) -> PathBuf {
        self.terminal_tmux().tmux_socket()
    }

    pub fn load(path: Option<PathBuf>) -> Result<Self> {
        let explicit = path.is_some();
        let path = path.unwrap_or_else(default_path);
        if !explicit && !path.exists() {
            return Ok(Self::default());
        }
        let raw =
            std::fs::read_to_string(&path).with_context(|| format!("Read {}", path.display()))?;
        Self::parse(
            &vendetta_protocol::config::layered_text(&path, &raw)?,
            &path,
        )
    }

    /// The configuration `raw`, read from `path`, parsed and validated whole.
    pub fn parse(raw: &str, path: &std::path::Path) -> Result<Self> {
        let mut config: Self =
            toml::from_str(raw).with_context(|| format!("Parse {}", path.display()))?;
        config.sandboxes.hosts = config.hosts.clone();
        crate::settings::sandboxes::validate_vms(&config.vms)?;
        config.sandboxes.vms = config.vms.clone();
        ensure!(
            config.schedules.keep_finished <= 1000,
            "schedules.keep_finished must be 0..1000"
        );
        crate::settings::notifications::validate(&config.notifications)?;
        config.master.validate()?;
        if let Some(person) = &config.person {
            person.validate()?;
        }
        config.people.validate()?;
        vendetta_plugins::validate(&config.plugins, config.person.is_some())?;
        crate::settings::harnesses::validate(
            &config.harnesses,
            &vendetta_plugins::harness_plugin_names(&config.plugins),
        )?;
        crate::settings::launch::validate(&config.launch)?;
        crate::settings::auto_delete::validate(&config.auto_delete)?;
        crate::settings::teams::validate(&config.teams)?;
        crate::settings::sandboxes::validate(&config.sandboxes)?;
        crate::settings::sandboxes::validate_tags("worker.tags", &config.worker.tags)?;
        crate::settings::coordinator::validate(&config.coordinator)?;
        crate::settings::workflows::validate(&config.workflows)?;
        crate::settings::owner::validate(&config.owner)?;
        let plugins = vendetta_plugins::harness_plugin_names(&config.plugins);
        crate::settings::placement::validate(
            &config.placement,
            crate::settings::placement::known_here(&plugins),
        )?;
        Ok(config)
    }
}

vendetta_instance::instance_local! {
    /// The config file the worker runs with, as its command line chose it: set
    /// at start and on each reload; none for the default location.
    static RUNNING: Live<Option<PathBuf>> = Live::new();
}

pub fn set_running(path: Option<PathBuf>) {
    RUNNING.set(path);
}

/// The config file the worker runs with, when its command line chose one.
pub fn running() -> Option<&'static std::path::Path> {
    RUNNING.get().and_then(Option::as_deref)
}

/// The configuration the worker and its commands run with now.
pub fn load_current() -> Result<Config> {
    Config::load(running().map(ToOwned::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> Result<Config> {
        Config::parse(source, std::path::Path::new("config.toml"))
    }

    #[test]
    fn the_worker_is_tagged_as_a_place() {
        assert_eq!(
            parse("[worker]\ntags = [\"gpu\"]").unwrap().worker.tags,
            ["gpu"]
        );
        assert!(parse("[worker]\ntags = [\"GPU\"]").is_err());
        assert!(parse("[worker]\nname = \"x\"").is_err());
    }

    #[test]
    fn example_config_is_valid_and_tui_settings_live_under_tui() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), include_str!("../../../config.example.toml")).unwrap();
        let config = Config::load(Some(file.path().into())).unwrap();
        assert!(config.tui.contains_key("layout"));
        for invalid in [
            "[preview]\nfps = 30",
            "refresh_ms = 1000",
            "[keys]\nup = ['k']",
        ] {
            std::fs::write(file.path(), invalid).unwrap();
            assert!(Config::load(Some(file.path().into())).is_err());
        }
    }
}
