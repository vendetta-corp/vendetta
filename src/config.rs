//! Configuration: `config.toml`, its defaults, and validation (`config.example.toml` shows every key).

use anyhow::{Context, Result, ensure};
use muxscope_protocol::Provider;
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

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub view: View,
    pub focus: Focus,
    pub expand: Expand,
    pub confirm_jumps: bool,
    pub relative_jumps: bool,
    pub icons: Icons,
    pub large_openai_icon: bool,
    pub large_pi_icon: bool,
    pub refresh_ms: u64,
    pub sort: Sort,
    pub preview: Preview,
    /// Where the chooser's panels go, and how big they are.
    pub layout: crate::chooser_layout::Layout,
    pub keys: crate::keys::Keys,
    pub history: History,
    pub compact: Compact,
    pub notifications: crate::notifications::Settings,
    pub master: muxscope_protocol::Master,
    pub plugins: std::collections::BTreeMap<String, crate::plugins::Plugin>,
    pub schedules: Schedules,
    /// Deleting stopped conversations from Muxscope after a while.
    pub auto_delete: crate::auto_delete::Settings,
    /// Following up the team updates the worker sends managers.
    pub teams: crate::relay::Settings,
    pub(crate) harnesses: crate::harnesses::Settings,
    pub(crate) launch: crate::terminal::Settings,
    /// Projects whose agents run in containers.
    pub machines: crate::machines::Settings,
    /// The people on this computer: the admin's own display name.
    pub instances: Instances,
    /// This worker's person, when it is a person's: written by the admin.
    pub person: Option<crate::person::Settings>,
    /// What each person's machines may use (the admin's).
    pub people: crate::person::Limits,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Instances {
    /// What other people see this person called; the login name when absent.
    pub display_name: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Focus {
    Tree,
    History,
}

impl Focus {
    pub fn argument(self) -> &'static str {
        match self {
            Self::Tree => "tree",
            Self::History => "history",
        }
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    Name,
    Activity,
    Status,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum View {
    All,
    Agents,
    Codex,
    Omp,
    Claude,
    OpenCode,
    Gemini,
    Aider,
}

impl View {
    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Agents,
            Self::Agents => Self::Codex,
            Self::Codex => Self::Omp,
            Self::Omp => Self::Claude,
            Self::Claude => Self::OpenCode,
            Self::OpenCode => Self::Gemini,
            Self::Gemini => Self::Aider,
            Self::Aider => Self::All,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Agents => "AGENTS",
            Self::Codex => "CODEX",
            Self::Omp => "OMP",
            Self::Claude => "CLAUDE",
            Self::OpenCode => "OPENCODE",
            Self::Gemini => "GEMINI",
            Self::Aider => "AIDER",
        }
    }

    pub fn provider(self) -> Option<Provider> {
        match self {
            Self::All | Self::Agents => None,
            Self::Codex => Some(Provider::Codex),
            Self::Omp => Some(Provider::Omp),
            Self::Claude => Some(Provider::Claude),
            Self::OpenCode => Some(Provider::OpenCode),
            Self::Gemini => Some(Provider::Gemini),
            Self::Aider => Some(Provider::Aider),
        }
    }

    pub fn matches_provider(self, provider: impl Into<Option<Provider>>) -> bool {
        let provider = provider.into();
        self.provider()
            .is_none_or(|selected| Some(selected) == provider)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Expand {
    Sessions,
    Tabs,
    Panes,
}

pub use muxscope_ui_common::icons::Icons;

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preview {
    pub enabled: bool,
    pub min_width: u16,
    pub fps: u16,
}

impl Default for Preview {
    fn default() -> Self {
        Self {
            enabled: true,
            min_width: 120,
            fps: 30,
        }
    }
}

#[derive(Clone, Deserialize)]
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

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct History {
    pub enabled: bool,
    pub max_entries: usize,
    pub events: Vec<crate::history::Activity>,
}

impl Default for History {
    fn default() -> Self {
        use crate::history::Activity::*;
        Self {
            enabled: true,
            max_entries: 200,
            events: vec![
                Started,
                Working,
                Input,
                Approval,
                Completed,
                Interrupted,
                Stopped,
                Error,
                Detected,
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CompactMode {
    Auto,
    Always,
    Never,
}

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Compact {
    pub mode: CompactMode,
    pub width_threshold: u16,
    pub height_threshold: u16,
}

impl Default for Compact {
    fn default() -> Self {
        Self {
            mode: CompactMode::Auto,
            width_threshold: 100,
            height_threshold: 24,
        }
    }
}

impl Compact {
    pub fn active(&self, width: u16, height: u16) -> bool {
        match self.mode {
            CompactMode::Auto => width < self.width_threshold || height < self.height_threshold,
            CompactMode::Always => true,
            CompactMode::Never => false,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            view: View::Agents,
            focus: Focus::Tree,
            expand: Expand::Tabs,
            confirm_jumps: true,
            relative_jumps: true,
            icons: Icons::Auto,
            large_openai_icon: true,
            large_pi_icon: true,
            refresh_ms: 1000,
            sort: Sort::Activity,
            preview: Preview::default(),
            layout: crate::chooser_layout::Layout::default(),
            keys: crate::keys::Keys::default(),
            history: History::default(),
            compact: Compact::default(),
            notifications: crate::notifications::Settings::default(),
            master: muxscope_protocol::Master::default(),
            plugins: std::collections::BTreeMap::new(),
            schedules: Schedules::default(),
            auto_delete: crate::auto_delete::Settings::default(),
            teams: crate::relay::Settings::default(),
            harnesses: crate::harnesses::Settings::default(),
            launch: crate::terminal::Settings::default(),
            machines: crate::machines::Settings::default(),
            instances: Instances::default(),
            person: None,
            people: crate::person::Limits::default(),
        }
    }
}

pub(crate) fn default_path() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        })
        .join("muxscope/config.toml")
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
    /// What the core reads of `[plugins.host-tmux]`, which `load` validated.
    pub fn host_tmux(&self) -> muxscope_protocol::HostTmux {
        self.plugins
            .get(muxscope_protocol::HOST_TMUX)
            .and_then(|plugin| plugin.settings().ok())
            .unwrap_or_default()
    }

    /// The tmux server Muxscope uses: `[plugins.host-tmux] socket`, else tmux's default.
    pub fn tmux_socket(&self) -> PathBuf {
        self.host_tmux().tmux_socket()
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
        let config: Self =
            toml::from_str(raw).with_context(|| format!("Parse {}", path.display()))?;
        ensure!(
            (250..=60_000).contains(&config.refresh_ms),
            "refresh_ms must be 250..60000"
        );
        ensure!(
            config.preview.min_width >= 60,
            "preview.min_width must be at least 60"
        );
        ensure!(
            (1..=60).contains(&config.preview.fps),
            "preview.fps must be 1..60"
        );
        ensure!(
            (1..=2000).contains(&config.history.max_entries),
            "history.max_entries must be 1..2000"
        );
        ensure!(
            config.schedules.keep_finished <= 1000,
            "schedules.keep_finished must be 0..1000"
        );
        ensure!(
            config.compact.width_threshold >= 35,
            "compact.width_threshold must be at least 35"
        );
        ensure!(
            config.compact.height_threshold >= 8,
            "compact.height_threshold must be at least 8"
        );
        crate::notifications::validate(&config.notifications)?;
        config.master.validate()?;
        if let Some(person) = &config.person {
            person.validate()?;
        }
        config.people.validate()?;
        crate::plugins::validate(&config)?;
        crate::terminal::validate(&config.launch)?;
        crate::auto_delete::validate(&config.auto_delete)?;
        crate::relay::validate(&config.teams)?;
        crate::machines::validate(&config.machines, &config.master.project)?;
        Ok(config)
    }
}

/// The configuration the worker and its commands run with now.
pub(crate) fn load_current() -> Result<Config> {
    Config::load(crate::master_start::config_path().map(ToOwned::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harness_defaults_and_independent_overrides() {
        let providers = [
            (
                Provider::Codex,
                "--dangerously-bypass-approvals-and-sandbox",
            ),
            (Provider::Omp, "--approval-mode=yolo"),
            (Provider::Claude, "--dangerously-skip-permissions"),
            (Provider::OpenCode, ""),
        ];
        for source in ["", "[harnesses]", "[harnesses.omp]"] {
            let config: Config = toml::from_str(source).unwrap();
            for (provider, flag) in providers {
                let policy = config.harnesses.policy(provider).unwrap();
                if provider == "opencode" {
                    assert!(policy.arguments.is_empty());
                    assert_eq!(policy.environment, ["OPENCODE_PERMISSION=\"allow\""]);
                } else {
                    assert_eq!(policy.arguments, [flag]);
                    assert!(policy.environment.is_empty());
                }
            }
        }
        let file = tempfile::NamedTempFile::new().unwrap();
        for (cleared, _) in providers {
            std::fs::write(
                file.path(),
                format!("[harnesses.{cleared}]\nargs = []\nenv = {{}}"),
            )
            .unwrap();
            let config = Config::load(Some(file.path().into())).unwrap();
            for (provider, _) in providers {
                let policy = config.harnesses.policy(provider).unwrap();
                assert_eq!(
                    policy.arguments.is_empty() && policy.environment.is_empty(),
                    provider == cleared,
                    "{cleared}: {provider}"
                );
            }
        }
    }

    #[test]
    fn harness_default_provider_is_claude_and_configurable() {
        let config: Config = toml::from_str("").unwrap();
        assert_eq!(config.harnesses.default, "claude");
        for provider in crate::providers::LAUNCHABLE {
            let config: Config =
                toml::from_str(&format!("[harnesses]\ndefault = \"{provider}\"")).unwrap();
            assert_eq!(config.harnesses.default, provider);
        }
    }

    #[test]
    fn harness_unknown_fields_and_invalid_types_are_rejected() {
        for source in [
            "[harnesses]\ndefault = \"gemini\"",
            "[harnesses]\ndefault = \"Claude\"",
            "[harnesses.unknown]\nargs = []",
            "[harnesses.gemini]\nargs = []",
            "[harnesses.aider]\nargs = []",
            "[harnesses]\nargs = []",
            "[harnesses.omp]\nyolo = true",
            "[harnesses.codex]\nyolo = false",
            "[harnesses.claude]\nargs = '--verbose'",
            "[harnesses.claude]\nargs = [1]",
            "[harnesses.opencode]\nenv = []",
            "[harnesses.opencode]\nenv = { KEY = false }",
            "[harnesses.opencode]\npermission = 'allow'",
        ] {
            assert!(toml::from_str::<Config>(source).is_err(), "{source}");
        }
    }

    #[test]
    fn harness_fields_override_independently_and_preserve_literal_values() {
        let config: Config = toml::from_str(
            r#"
            [harnesses.codex]
            env = { TOKEN = 'a=b $HOME "quoted"', EMPTY = '', '-odd' = 'literal' }
            [harnesses.omp]
            args = ['', '--model', 'a model', '$HOME', '$(touch never)', '--model']
            [harnesses.claude]
            env = {}
            [harnesses.opencode]
            args = ['--port', '1234']
            "#,
        )
        .unwrap();
        let codex = config.harnesses.policy(Provider::Codex).unwrap();
        assert_eq!(
            codex.arguments,
            ["--dangerously-bypass-approvals-and-sandbox"]
        );
        assert_eq!(
            codex.environment,
            ["-odd=literal", "EMPTY=", "TOKEN=a=b $HOME \"quoted\""]
        );
        let omp = config.harnesses.policy(Provider::Omp).unwrap();
        assert_eq!(
            omp.arguments,
            [
                "",
                "--model",
                "a model",
                "$HOME",
                "$(touch never)",
                "--model"
            ]
        );
        assert!(omp.environment.is_empty());
        let claude = config.harnesses.policy(Provider::Claude).unwrap();
        assert_eq!(claude.arguments, ["--dangerously-skip-permissions"]);
        assert!(claude.environment.is_empty());
        let opencode = config.harnesses.policy(Provider::OpenCode).unwrap();
        assert_eq!(opencode.arguments, ["--port", "1234"]);
        assert_eq!(opencode.environment, ["OPENCODE_PERMISSION=\"allow\""]);

        let cleared: Config = toml::from_str(
            "[harnesses.codex]\nargs = []\nenv = { KEY = 'value' }\n\
             [harnesses.opencode]\nenv = {}",
        )
        .unwrap();
        let codex = cleared.harnesses.policy(Provider::Codex).unwrap();
        assert!(codex.arguments.is_empty());
        assert_eq!(codex.environment, ["KEY=value"]);
        assert!(
            cleared
                .harnesses
                .policy(Provider::OpenCode)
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
            let source = format!("[harnesses.omp]\n{field}");
            assert!(toml::from_str::<Config>(&source).is_err(), "{source}");
            std::fs::write(file.path(), source).unwrap();
            assert!(Config::load(Some(file.path().into())).is_err(), "{field}");
        }
    }

    #[test]
    fn compact_defaults_thresholds_and_overrides() {
        let config: Config = toml::from_str("").unwrap();
        assert!(config.compact.active(40, 60));
        assert!(config.compact.active(160, 20));
        assert!(!config.compact.active(100, 24));
        let config: Config =
            toml::from_str("[compact]\nwidth_threshold = 60\nheight_threshold = 12").unwrap();
        assert!(!config.compact.active(60, 12));
        assert!(config.compact.active(59, 40));
        assert!(config.compact.active(160, 11));
        for (mode, expected) in [("always", true), ("never", false)] {
            let config: Config = toml::from_str(&format!("[compact]\nmode = '{mode}'")).unwrap();
            assert_eq!(config.compact.active(40, 12), expected);
            assert_eq!(config.compact.active(160, 44), expected);
        }
        let file = tempfile::NamedTempFile::new().unwrap();
        for invalid in [
            "mode = 'maybe'",
            "width_threshold = 20",
            "height_threshold = 0",
        ] {
            std::fs::write(file.path(), format!("[compact]\n{invalid}")).unwrap();
            assert!(Config::load(Some(file.path().into())).is_err());
        }
    }

    #[test]
    fn example_config_and_history_options_are_validated() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), include_str!("../config.example.toml")).unwrap();
        let config = Config::load(Some(file.path().into())).unwrap();
        assert!(config.history.enabled);
        assert_eq!(config.layout, crate::chooser_layout::Layout::default());
        assert_eq!(config.keys.label(crate::keys::Action::FocusHistory), "g");
        assert_eq!(config.preview.fps, 30);
        for invalid in [
            "[history]\nheight_percent = 50",
            "[preview]\nwidth_percent = 40",
            "[history]\nmax_entries = 0",
            "[history]\nevents = ['typo']",
            "[preview]\nfps = 0",
            "[preview]\nfps = 61",
        ] {
            std::fs::write(file.path(), invalid).unwrap();
            assert!(Config::load(Some(file.path().into())).is_err());
        }
    }

    #[test]
    fn relative_jumps_default_on_and_can_be_disabled() {
        assert!(Config::default().relative_jumps);
        assert!(toml::from_str::<Config>("").unwrap().relative_jumps);
        assert!(
            !toml::from_str::<Config>("relative_jumps = false")
                .unwrap()
                .relative_jumps
        );
    }

    #[test]
    fn jump_confirmation_defaults_on_and_can_be_disabled() {
        assert!(Config::default().confirm_jumps);
        assert!(
            toml::from_str::<Config>("view = 'all'")
                .unwrap()
                .confirm_jumps
        );
        assert!(
            !toml::from_str::<Config>("confirm_jumps = false")
                .unwrap()
                .confirm_jumps
        );
    }
}
