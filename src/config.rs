//! Configuration: `config.toml`, its defaults, and validation (`config.example.toml` shows every key).

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{path::PathBuf, sync::RwLock};

/// Settings the worker swaps when its config is reloaded. A reader gets the
/// value current when it asked, for as long as it runs: each replaced value
/// stays allocated, which a reload's few hundred bytes allow.
pub(crate) struct Live<T: 'static>(RwLock<Option<&'static T>>);

impl<T> Live<T> {
    pub(crate) const fn new() -> Self {
        Self(RwLock::new(None))
    }

    pub(crate) fn set(&self, value: T) {
        *self.0.write().unwrap() = Some(Box::leak(Box::new(value)));
    }

    pub(crate) fn get(&self) -> Option<&'static T> {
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
    pub notifications: crate::worker::notifications::Settings,
    pub master: vendetta_protocol::Master,
    /// Each plugin's table, `enabled` and its own keys (docs/plugins.md).
    #[schemars(
        with = "std::collections::BTreeMap<String, serde_json::Map<String, serde_json::Value>>"
    )]
    pub plugins: std::collections::BTreeMap<String, vendetta_plugins::Plugin>,
    /// Schedules the scheduler runs (docs/scheduling.md).
    pub schedules: Schedules,
    /// Deleting stopped conversations from Vendetta after a while.
    pub auto_delete: crate::agents::auto_delete::Settings,
    /// Following up the team updates the worker sends managers.
    pub teams: crate::agents::relay::Settings,
    /// How this host launches each harness (`[harnesses.NAME]`).
    #[schemars(with = "crate::agents::harnesses::Configuration")]
    pub(crate) harnesses: crate::agents::harnesses::Settings,
    /// Where launches go: the terminal, and the window for agents outside one.
    pub(crate) launch: crate::agents::terminal::Settings,
    /// Sandbox projects: projects whose agents run in their sandbox.
    pub sandboxes: crate::people::sandboxes::Settings,
    /// SSH hosts sandboxes run on (`[hosts.NAME]`), given to `sandboxes`
    /// once parsed.
    pub(crate) hosts: std::collections::BTreeMap<String, crate::people::sandboxes::HostSettings>,
    /// Both VM kinds, sandboxes and hosts (`[vms]`): given to `sandboxes`
    /// once parsed, and to each VM provisioner call as its settings.
    pub vms: vendetta_vm::settings::VmSettings,
    /// The people on this host: the admin's own display name.
    pub instances: Instances,
    /// This worker's person, when it is a person's: written by the admin.
    pub person: Option<crate::people::person::Settings>,
    /// What each person's sandboxes may use (the admin's).
    pub people: crate::people::person::Limits,
    /// Secrets: what agents see and may read without asking. It applies as
    /// far as the owner confirmed it (`vendetta secret confirm`).
    pub secrets: vendetta_protocol::secrets::Policy,
    /// This worker as a place agents run (#40): its owner's tags.
    pub worker: Worker,
    /// The coordinator this worker joined (`vendetta coordinator join`); none: it works alone.
    pub coordinator: Option<crate::worker::coordinator::Settings>,
    /// The releases `vendetta update apply` installs.
    pub updates: Updates,
    /// Where targets' Claude login comes from by default (`[claude] login`).
    pub claude: crate::claude_proxy::Settings,
    /// Workflows (`[workflows.NAME]`): instructions and team settings.
    pub workflows: std::collections::BTreeMap<String, crate::workflows::Configured>,
    /// What agents may do in the owner's place (`[owner]`).
    pub owner: crate::control::delegated::Settings,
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
            notifications: crate::worker::notifications::Settings::default(),
            master: vendetta_protocol::Master::default(),
            plugins: std::collections::BTreeMap::new(),
            schedules: Schedules::default(),
            auto_delete: crate::agents::auto_delete::Settings::default(),
            teams: crate::agents::relay::Settings::default(),
            harnesses: crate::agents::harnesses::Settings::default(),
            launch: crate::agents::terminal::Settings::default(),
            sandboxes: crate::people::sandboxes::Settings::default(),
            hosts: std::collections::BTreeMap::new(),
            vms: vendetta_vm::settings::VmSettings::default(),
            instances: Instances::default(),
            person: None,
            people: crate::people::person::Limits::default(),
            secrets: vendetta_protocol::secrets::Policy::default(),
            coordinator: None,
            worker: Worker::default(),
            updates: Updates::default(),
            claude: crate::claude_proxy::Settings::default(),
            workflows: std::collections::BTreeMap::new(),
            owner: crate::control::delegated::Settings::default(),
        }
    }
}

pub(crate) fn default_path() -> PathBuf {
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
pub(crate) fn path(explicit: Option<PathBuf>) -> Result<Option<PathBuf>> {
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
        Self::parse(&raw, &path)
    }

    /// The configuration `raw`, read from `path`, parsed and validated whole.
    pub(crate) fn parse(raw: &str, path: &std::path::Path) -> Result<Self> {
        let mut config: Self =
            toml::from_str(raw).with_context(|| format!("Parse {}", path.display()))?;
        config.sandboxes.hosts = config.hosts.clone();
        crate::people::sandboxes::validate_vms(&config.vms)?;
        config.sandboxes.vms = config.vms.clone();
        ensure!(
            config.schedules.keep_finished <= 1000,
            "schedules.keep_finished must be 0..1000"
        );
        crate::worker::notifications::validate(&config.notifications)?;
        config.master.validate()?;
        if let Some(person) = &config.person {
            person.validate()?;
        }
        config.people.validate()?;
        vendetta_plugins::validate(&config.plugins, config.person.is_some())?;
        crate::agents::harnesses::validate(
            &config.harnesses,
            &crate::plugins::harness_plugin_names(&config),
        )?;
        crate::agents::terminal::validate(&config.launch)?;
        crate::agents::auto_delete::validate(&config.auto_delete)?;
        crate::agents::relay::validate(&config.teams)?;
        crate::people::sandboxes::validate(&config.sandboxes)?;
        crate::people::sandboxes::validate_tags("worker.tags", &config.worker.tags)?;
        crate::worker::coordinator::validate(&config.coordinator)?;
        crate::workflows::validate(&config.workflows)?;
        crate::control::delegated::validate(&config.owner)?;
        Ok(config)
    }
}

/// The configuration the worker and its commands run with now.
pub(crate) fn load_current() -> Result<Config> {
    Config::load(crate::agents::master_start::config_path().map(ToOwned::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harness_defaults_ask_and_yolo_is_opt_in_per_provider() {
        let providers = [("fixture", "args = [\"--approval-mode=yolo\"]")];
        for source in ["", "[harnesses]", "[harnesses.fixture]"] {
            let config: Config = toml::from_str(source).unwrap();
            for (provider, _) in providers {
                let policy = config.harnesses.policy(provider).unwrap();
                assert!(policy.arguments.is_empty(), "{provider}");
                assert!(policy.environment.is_empty(), "{provider}");
            }
        }
        let file = tempfile::NamedTempFile::new().unwrap();
        for (chosen, yolo) in providers {
            std::fs::write(file.path(), format!("[harnesses.{chosen}]\n{yolo}")).unwrap();
            let config = Config::load(Some(file.path().into())).unwrap();
            for (provider, _) in providers {
                let policy = config.harnesses.policy(provider).unwrap();
                assert_eq!(
                    !policy.arguments.is_empty() || !policy.environment.is_empty(),
                    provider == chosen,
                    "{chosen}: {provider}"
                );
            }
        }
    }

    #[test]
    fn harness_default_is_the_first_launchable_and_configurable() {
        let config: Config = toml::from_str("").unwrap();
        let mut launchable = crate::agents::harness::registry::launchable();
        assert_eq!(
            config.harnesses.default_provider().unwrap(),
            launchable.next().unwrap().id().as_str()
        );
        for harness in crate::agents::harness::registry::launchable() {
            let id = harness.id();
            let config = parse(&format!("[harnesses]\ndefault = \"{id}\"")).unwrap();
            assert_eq!(config.harnesses.default_provider().unwrap(), id.as_str());
        }
    }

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
    fn harness_unknown_fields_and_invalid_types_are_rejected() {
        for source in [
            "[harnesses]\ndefault = \"Claude\"",
            "[harnesses.unknown]\nargs = []",
            "[harnesses]\nargs = []",
            "[harnesses.fixture]\nyolo = true",
            "[harnesses.codex]\nyolo = false",
            "[harnesses.fixture]\nargs = '--verbose'",
            "[harnesses.fixture]\nargs = [1]",
            "[harnesses.codex]\nenv = []",
            "[harnesses.codex]\nenv = { KEY = false }",
            "[harnesses.codex]\npermission = 'allow'",
            "[harnesses.fixture]\nteam = { effort = 'sideways' }",
        ] {
            assert!(parse(source).is_err(), "{source}");
        }
    }

    #[test]
    fn a_harness_a_plugin_serves_is_configured_before_it_declares_itself() {
        // Antigravity's plugin is on without a table; what its harness can do
        // only its declaration says.
        parse("[harnesses.agy]\nargs = []").unwrap();
        parse("[harnesses]\ndefault = \"agy\"").unwrap();
        // Turned off, its id names nothing.
        let off = "[plugins.harness-agy]\nenabled = false\n";
        assert!(parse(&format!("{off}[harnesses.agy]\nargs = []")).is_err());
        assert!(parse(&format!("{off}[harnesses]\ndefault = \"agy\"")).is_err());
    }

    #[test]
    fn harness_fields_override_independently_and_preserve_literal_values() {
        let config: Config = toml::from_str(
            r#"
            [harnesses.fixture]
            env = { TOKEN = 'a=b $HOME "quoted"', EMPTY = '', '-odd' = 'literal' }
            "#,
        )
        .unwrap();
        let fixture = config.harnesses.policy("fixture").unwrap();
        assert!(fixture.arguments.is_empty());
        assert_eq!(
            fixture.environment,
            ["-odd=literal", "EMPTY=", "TOKEN=a=b $HOME \"quoted\""]
        );
        let config: Config = toml::from_str(
            r#"
            [harnesses.fixture]
            args = ['', '--model', 'a model', '$HOME', '$(touch never)', '--model']
            "#,
        )
        .unwrap();
        let fixture = config.harnesses.policy("fixture").unwrap();
        assert_eq!(
            fixture.arguments,
            [
                "",
                "--model",
                "a model",
                "$HOME",
                "$(touch never)",
                "--model"
            ]
        );
        assert!(fixture.environment.is_empty());

        let cleared: Config =
            toml::from_str("[harnesses.fixture]\nargs = []\nenv = { KEY = 'value' }\n").unwrap();
        let fixture = cleared.harnesses.policy("fixture").unwrap();
        assert!(fixture.arguments.is_empty());
        assert_eq!(fixture.environment, ["KEY=value"]);
        let empty: Config = toml::from_str("[harnesses.fixture]\nenv = {}").unwrap();
        assert!(
            empty
                .harnesses
                .policy("fixture")
                .unwrap()
                .environment
                .is_empty()
        );
    }

    #[test]
    fn malformed_launch_environment_and_nul_arguments_fail_at_configuration() {
        let file = tempfile::NamedTempFile::new().unwrap();
        for field in [
            r#"env = { "" = "value" }"#,
            r#"env = { "A=B" = "value" }"#,
            r#"env = { "A\u0000B" = "value" }"#,
            r#"env = { KEY = "a\u0000b" }"#,
            r#"args = ["a\u0000b"]"#,
        ] {
            let source = format!("[harnesses.fixture]\n{field}");
            assert!(toml::from_str::<Config>(&source).is_err(), "{source}");
            std::fs::write(file.path(), source).unwrap();
            assert!(Config::load(Some(file.path().into())).is_err(), "{field}");
        }
    }

    #[test]
    fn example_config_is_valid_and_tui_settings_live_under_tui() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), include_str!("../config.example.toml")).unwrap();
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
