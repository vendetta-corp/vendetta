//! The TUI's settings: `[tui]` in config.toml, with the shared `icons` and
//! `[master]` every client reads (`config.example.toml` shows every key).

use anyhow::{Context, Result, ensure};
use muxscope_protocol::Provider;
pub use muxscope_ui_common::icons::Icons;
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub view: View,
    pub focus: Focus,
    pub expand: Expand,
    pub confirm_jumps: bool,
    pub relative_jumps: bool,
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
    /// The shared top-level `icons`.
    #[serde(skip)]
    pub icons: Icons,
    /// The shared `[master]`.
    #[serde(skip)]
    pub master: muxscope_protocol::Master,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            view: View::Agents,
            focus: Focus::Tree,
            expand: Expand::Tabs,
            confirm_jumps: true,
            relative_jumps: true,
            large_openai_icon: true,
            large_pi_icon: true,
            refresh_ms: 1000,
            sort: Sort::Activity,
            preview: Preview::default(),
            layout: crate::chooser_layout::Layout::default(),
            keys: crate::keys::Keys::default(),
            history: History::default(),
            compact: Compact::default(),
            icons: Icons::Auto,
            master: muxscope_protocol::Master::default(),
        }
    }
}

/// What the TUI reads of the whole file; every other section is the worker's.
#[derive(Deserialize)]
struct File {
    #[serde(default)]
    tui: Config,
    #[serde(default = "auto")]
    icons: Icons,
    #[serde(default)]
    master: muxscope_protocol::Master,
}

fn auto() -> Icons {
    Icons::Auto
}

impl Config {
    /// The config at `explicit`, else the default file, else the defaults.
    pub fn load(explicit: Option<PathBuf>) -> Result<Self> {
        let (path, named) = muxscope_protocol::config_path(explicit);
        if !named && !path.exists() {
            return Ok(Self::default());
        }
        let raw =
            std::fs::read_to_string(&path).with_context(|| format!("Read {}", path.display()))?;
        Self::parse(&raw, &path)
    }

    pub(crate) fn parse(raw: &str, path: &Path) -> Result<Self> {
        let file: File =
            toml::from_str(raw).with_context(|| format!("Parse {}", path.display()))?;
        let config = Config {
            icons: file.icons,
            master: file.master,
            ..file.tui
        };
        ensure!(
            (250..=60_000).contains(&config.refresh_ms),
            "tui.refresh_ms must be 250..60000"
        );
        ensure!(
            config.preview.min_width >= 60,
            "tui.preview.min_width must be at least 60"
        );
        ensure!(
            (1..=60).contains(&config.preview.fps),
            "tui.preview.fps must be 1..60"
        );
        ensure!(
            (1..=2000).contains(&config.history.max_entries),
            "tui.history.max_entries must be 1..2000"
        );
        ensure!(
            config.compact.width_threshold >= 35,
            "tui.compact.width_threshold must be at least 35"
        );
        ensure!(
            config.compact.height_threshold >= 8,
            "tui.compact.height_threshold must be at least 8"
        );
        Ok(config)
    }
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
pub struct History {
    pub enabled: bool,
    pub max_entries: usize,
    pub events: Vec<muxscope_protocol::history::Activity>,
}

impl Default for History {
    fn default() -> Self {
        use muxscope_protocol::history::Activity::*;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(raw: &str) -> Result<Config> {
        Config::parse(raw, Path::new("config.toml"))
    }

    #[test]
    fn compact_defaults_thresholds_and_overrides() {
        let config = parsed("").unwrap();
        assert!(config.compact.active(40, 60));
        assert!(config.compact.active(160, 20));
        assert!(!config.compact.active(100, 24));
        let config = parsed("[tui.compact]\nwidth_threshold = 60\nheight_threshold = 12").unwrap();
        assert!(!config.compact.active(60, 12));
        assert!(config.compact.active(59, 40));
        assert!(config.compact.active(160, 11));
        for (mode, expected) in [("always", true), ("never", false)] {
            let config = parsed(&format!("[tui.compact]\nmode = '{mode}'")).unwrap();
            assert_eq!(config.compact.active(40, 12), expected);
            assert_eq!(config.compact.active(160, 44), expected);
        }
        for invalid in [
            "mode = 'maybe'",
            "width_threshold = 20",
            "height_threshold = 0",
        ] {
            assert!(parsed(&format!("[tui.compact]\n{invalid}")).is_err());
        }
    }

    #[test]
    fn example_config_and_history_options_are_validated() {
        let config = parsed(include_str!("../../../config.example.toml")).unwrap();
        assert!(config.history.enabled);
        assert_eq!(config.layout, crate::chooser_layout::Layout::default());
        assert_eq!(config.keys.label(crate::keys::Action::FocusHistory), "g");
        assert_eq!(config.preview.fps, 30);
        assert_eq!(config.icons, Icons::Auto);
        for invalid in [
            "[tui.history]\nheight_percent = 50",
            "[tui.preview]\nwidth_percent = 40",
            "[tui.history]\nmax_entries = 0",
            "[tui.history]\nevents = ['typo']",
            "[tui.preview]\nfps = 0",
            "[tui.preview]\nfps = 61",
            "[tui]\ntypo = 1",
        ] {
            assert!(parsed(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn shared_sections_are_read_and_others_ignored() {
        let config =
            parsed("icons = 'text'\n[master]\nproject = 'boss'\n[plugins.hud]\nenabled = false\n")
                .unwrap();
        assert_eq!(config.icons, Icons::Text);
        assert_eq!(config.master.project, "boss");
    }

    #[test]
    fn dotted_keys_and_subtables_mix() {
        let config =
            parsed("tui.view = 'all'\nicons = 'text'\n[tui.history]\nenabled = false\n").unwrap();
        assert_eq!(config.view, View::All);
        assert!(!config.history.enabled);
    }

    #[test]
    fn jumps_default_on_and_can_be_disabled() {
        assert!(Config::default().relative_jumps && Config::default().confirm_jumps);
        assert!(parsed("[tui]\nview = 'all'").unwrap().confirm_jumps);
        assert!(
            !parsed("[tui]\nconfirm_jumps = false")
                .unwrap()
                .confirm_jumps
        );
        assert!(
            !parsed("[tui]\nrelative_jumps = false")
                .unwrap()
                .relative_jumps
        );
    }
}
