//! The TUI's settings: `[tui]` in config.toml, with the shared `icons` and
//! `[master]` every client reads (`config.example.toml` shows every key).

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::path::{Path, PathBuf};
pub use vendetta_ui_common::icons::Icons;

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The view it opens on: the agents (`switcher`) or the chats.
    pub start: Start,
    /// Whether a jump closes the chooser, as the popup does; off, it shows
    /// the agent and stays, and only Abort closes it.
    pub exit_on_jump: bool,
    /// What Enter on an agent does in the full chooser.
    pub enter: Enter,
    /// What Enter on an agent does when it runs as a picker (`--picker`, as
    /// the popup binding runs it).
    pub picker_enter: Enter,
    pub view: View,
    pub focus: Focus,
    pub expand: Expand,
    pub confirm_jumps: bool,
    pub relative_jumps: bool,
    /// Draw each provider's glyph two columns wide through Kitty graphics.
    pub large_icons: bool,
    pub refresh_ms: u64,
    /// The widest an open chat's transcript runs, in columns, centered in a
    /// wider panel; 0 runs it the panel's whole width.
    pub chat_width: u16,
    /// Show a running agent's file edits as collapsible diff cards in chat;
    /// off also asks the app server not to send diff bodies.
    pub show_live_diffs: bool,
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
    pub master: vendetta_protocol::Master,
    /// The profile applied over `[tui]`, by name.
    #[serde(skip)]
    pub profile: Option<String>,
    /// What Chats connects to, by `--host` or its picker; none, the
    /// coordinator, or this computer without one.
    #[serde(skip)]
    pub host: Option<crate::chat::hosts::Chosen>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            start: Start::Switcher,
            exit_on_jump: true,
            enter: Enter::Chat,
            picker_enter: Enter::Pane,
            view: View::Agents,
            focus: Focus::Tree,
            expand: Expand::Tabs,
            confirm_jumps: true,
            relative_jumps: true,
            large_icons: true,
            refresh_ms: 1000,
            chat_width: 0,
            show_live_diffs: true,
            sort: Sort::Steady,
            preview: Preview::default(),
            layout: crate::chooser_layout::Layout::default(),
            keys: crate::keys::Keys::default(),
            history: History::default(),
            compact: Compact::default(),
            icons: Icons::Auto,
            master: vendetta_protocol::Master::default(),
            profile: None,
            host: None,
        }
    }
}

/// The shared sections the TUI reads besides `[tui]`; every other is the worker's.
#[derive(Deserialize)]
struct Shared {
    #[serde(default = "auto")]
    icons: Icons,
    #[serde(default)]
    master: vendetta_protocol::Master,
}

fn auto() -> Icons {
    Icons::Auto
}

/// `over`'s keys over `base`'s, tables merged key by key.
fn merged(base: &toml::Table, over: &toml::Table) -> toml::Table {
    let mut out = base.clone();
    for (key, value) in over {
        let value = match (out.get(key), value) {
            (Some(toml::Value::Table(base)), toml::Value::Table(over)) => {
                toml::Value::Table(merged(base, over))
            }
            _ => value.clone(),
        };
        out.insert(key.clone(), value);
    }
    out
}

impl Config {
    /// The config at `explicit`, else the default file, else the defaults,
    /// with `profile`, else `[tui] profile`, over `[tui]`.
    pub fn load(explicit: Option<PathBuf>, profile: Option<&str>) -> Result<Self> {
        let (path, named) = vendetta_protocol_rt::config_path(explicit);
        if !named && !path.exists() {
            anyhow::ensure!(
                profile.is_none(),
                "No profile {:?}: {} does not exist",
                profile.unwrap_or_default(),
                path.display()
            );
            return Ok(Self::default());
        }
        let raw =
            std::fs::read_to_string(&path).with_context(|| format!("Read {}", path.display()))?;
        vendetta_protocol_rt::config::read_plugin(&path, &raw, "", |text| {
            Self::parse_profile(text, &path, profile)
        })
    }

    #[cfg(test)]
    pub(crate) fn parse(raw: &str, path: &Path) -> Result<Self> {
        Self::parse_profile(raw, path, None)
    }

    /// The file's `[tui]` with `profile`, else its `profile`, over it; every
    /// profile is checked, chosen or not.
    pub(crate) fn parse_profile(raw: &str, path: &Path, profile: Option<&str>) -> Result<Self> {
        let parse = || format!("Parse {}", path.display());
        let file = vendetta_protocol_rt::config::table(raw).with_context(parse)?;
        let shared: Shared = toml::Value::Table(file.clone())
            .try_into()
            .with_context(parse)?;
        let mut tui = match file.get("tui") {
            None => toml::Table::new(),
            Some(toml::Value::Table(tui)) => tui.clone(),
            Some(_) => anyhow::bail!("{}: tui must be a table", path.display()),
        };
        let profiles = match tui.remove("profiles") {
            None => toml::Table::new(),
            Some(toml::Value::Table(profiles)) => profiles,
            Some(_) => anyhow::bail!("{}: tui.profiles must be a table", path.display()),
        };
        let default = match tui.remove("profile") {
            None => None,
            Some(toml::Value::String(name)) => Some(name),
            Some(_) => anyhow::bail!("{}: tui.profile must be a profile's name", path.display()),
        };
        let mut chosen = None;
        let name = profile.map(str::to_owned).or(default);
        for (each, over) in &profiles {
            let toml::Value::Table(over) = over else {
                anyhow::bail!("{}: tui.profiles.{each} must be a table", path.display());
            };
            ensure!(
                !over.contains_key("profile") && !over.contains_key("profiles"),
                "{}: tui.profiles.{each} cannot set profile or profiles",
                path.display()
            );
            let config = Self::build(&shared, merged(&tui, over), path)
                .with_context(|| format!("tui.profiles.{each}"))?;
            if name.as_deref() == Some(each.as_str()) {
                chosen = Some(config);
            }
        }
        let mut config = match (&name, chosen) {
            (Some(_), Some(config)) => config,
            (Some(name), None) => {
                anyhow::bail!("{}: no profile {name:?} in [tui.profiles]", path.display())
            }
            (None, _) => Self::build(&shared, tui, path)?,
        };
        config.profile = name;
        Ok(config)
    }

    fn build(shared: &Shared, tui: toml::Table, path: &Path) -> Result<Self> {
        let tui: Config = toml::Value::Table(tui)
            .try_into()
            .with_context(|| format!("Parse {} [tui]", path.display()))?;
        let config = Config {
            icons: shared.icons,
            master: shared.master.clone(),
            ..tui
        };
        ensure!(
            (250..=60_000).contains(&config.refresh_ms),
            "tui.refresh_ms must be 250..60000"
        );
        ensure!(
            config.chat_width == 0 || config.chat_width >= 40,
            "tui.chat_width must be 0 (the panel's width) or at least 40"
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

/// The view the chooser opens on.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Start {
    /// The agents, by project.
    Switcher,
    /// The chats, as the apps show them.
    Chats,
}

/// What Enter on an agent does.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Enter {
    /// Its chat opens in the preview, its message box taking the keys.
    Chat,
    /// Its own terminal pane is shown, as a jump.
    Pane,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Focus {
    Tree,
    History,
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    /// The apps' order: pinned projects, then the newest; a project's agents
    /// pinned, declared, live, exited, each in the manual order. Nothing a
    /// message or activity does moves a row.
    Steady,
    Name,
    Activity,
    Status,
}

/// Which agents the tree shows: every row, only rows with agents, or one
/// provider's agents, by its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    All,
    Agents,
    Provider(String),
}

impl<'de> Deserialize<'de> for View {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let view = String::deserialize(deserializer)?;
        Ok(match view.as_str() {
            "all" => Self::All,
            "agents" => Self::Agents,
            provider if vendetta_protocol::ProviderId::valid(provider) => {
                Self::Provider(provider.to_owned())
            }
            _ => {
                return Err(serde::de::Error::custom(format!(
                    "unknown view {view:?}: all, agents, or a provider's id"
                )));
            }
        })
    }
}

impl View {
    /// The next view: all, agents, then each of the worker's harnesses in its order.
    pub fn next(&self) -> Self {
        let providers = crate::harnesses::ids();
        let after = match self {
            Self::All => return Self::Agents,
            Self::Agents => 0,
            Self::Provider(provider) => providers
                .iter()
                .position(|id| id == provider)
                .map_or(providers.len(), |index| index + 1),
        };
        providers
            .into_iter()
            .nth(after)
            .map_or(Self::All, Self::Provider)
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Agents | Self::Provider(_) => "AGENTS",
        }
    }

    pub fn provider(&self) -> Option<&str> {
        match self {
            Self::All | Self::Agents => None,
            Self::Provider(provider) => Some(provider),
        }
    }

    pub fn matches_provider(&self, provider: &str) -> bool {
        self.provider().is_none_or(|selected| selected == provider)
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
    /// What the panel shows of an agent at first: its terminal or its chat.
    pub show: PreviewShow,
}

impl Default for Preview {
    fn default() -> Self {
        Self {
            enabled: true,
            min_width: 120,
            fps: 30,
            show: PreviewShow::Terminal,
        }
    }
}

/// What the preview panel shows of the selected agent.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PreviewShow {
    /// Its terminal, live.
    Terminal,
    /// Its chat: the transcript and the message box.
    Chat,
}

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct History {
    pub enabled: bool,
    pub max_entries: usize,
    pub events: Vec<vendetta_protocol::history::Activity>,
}

impl Default for History {
    fn default() -> Self {
        use vendetta_protocol::history::Activity::*;
        Self {
            enabled: true,
            max_entries: 200,
            events: vec![
                Started,
                Working,
                Input,
                Approval,
                Completed,
                Limited,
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
        assert_eq!(config.chat_width, 0);
        assert!(config.show_live_diffs);
        let config = parsed("[tui]\nshow_live_diffs = false").unwrap();
        assert!(!config.show_live_diffs);
        let config = Config::parse_profile(
            "[tui.profiles.reading]\nchat_width = 104\nshow_live_diffs = false",
            Path::new("config.toml"),
            Some("reading"),
        )
        .unwrap();
        assert_eq!(config.chat_width, 104);
        assert!(!config.show_live_diffs);
        for invalid in [
            "[tui.history]\nheight_percent = 50",
            "[tui.preview]\nwidth_percent = 40",
            "[tui.history]\nmax_entries = 0",
            "[tui.history]\nevents = ['typo']",
            "[tui.preview]\nfps = 0",
            "[tui.preview]\nfps = 61",
            "[tui]\ntypo = 1",
            "[tui]\nchat_width = 20",
            "[tui.profiles.narrow]\nchat_width = 39",
        ] {
            assert!(parsed(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn shared_sections_are_read_and_others_ignored() {
        let config = parsed(
            "icons = 'text'\n[master.start]\nharness = 'claude'\n[plugins.hud]\nenabled = false\n",
        )
        .unwrap();
        assert_eq!(config.icons, Icons::Text);
        assert!(config.master.on());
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

    #[test]
    fn profiles_override_tui_and_each_is_checked() {
        let file = "[tui]\nprofile = 'picker'\nsort = 'name'\n[tui.preview]\nfps = 20\n\
                    [tui.profiles.picker]\n\
                    [tui.profiles.chats]\nstart = 'chats'\nexit_on_jump = false\n\
                    preview.show = 'chat'\nkeys.preview_chat = ['Alt+c']\n";
        let path = Path::new("config.toml");
        let picker = Config::parse(file, path).unwrap();
        assert_eq!(picker.profile.as_deref(), Some("picker"));
        assert!(picker.exit_on_jump);
        assert_eq!(picker.start, Start::Switcher);
        assert_eq!(picker.preview.show, PreviewShow::Terminal);
        let chats = Config::parse_profile(file, path, Some("chats")).unwrap();
        assert_eq!(chats.start, Start::Chats);
        assert!(!chats.exit_on_jump);
        // Tables merge key by key: the profile's show beside [tui]'s fps.
        assert_eq!(chats.preview.show, PreviewShow::Chat);
        assert_eq!(chats.preview.fps, 20);
        assert!(chats.sort == Sort::Name);
        assert_eq!(chats.keys.label(crate::keys::Action::PreviewChat), "Alt+c");
        assert_eq!(picker.keys.label(crate::keys::Action::PreviewChat), "Alt+v");
        // The chat's keys too, and a clash in a profile is refused.
        let file = "[tui.keys.chat]\nhalfPageUp = ['Ctrl+u']\n\
                    [tui.profiles.vi]\nkeys.chat.halfPageDown = ['Ctrl+d']\n";
        use crate::chat::keymap::ChatAction;
        let vi = Config::parse_profile(file, path, Some("vi")).unwrap();
        assert_eq!(
            vi.keys.chat.label(ChatAction::HalfPageUp).as_deref(),
            Some("Ctrl+U")
        );
        assert_eq!(
            vi.keys.chat.label(ChatAction::HalfPageDown).as_deref(),
            Some("Ctrl+D")
        );
        let plain = Config::parse(file, path).unwrap();
        assert_eq!(plain.keys.chat.label(ChatAction::HalfPageDown), None);
        let bad = format!("{file}[tui.profiles.bad]\nkeys.chat.lineDown = ['Ctrl+o']\n");
        let Err(bad) = Config::parse_profile(&bad, path, Some("bad")) else {
            panic!("a clash in a profile was taken");
        };
        assert!(
            format!("{bad:#}").contains("openPane and lineDown"),
            "{bad:#}"
        );
        // No profile named: [tui] alone.
        let plain = Config::parse("[tui.profiles.chats]\nstart = 'chats'", path).unwrap();
        assert_eq!(plain.start, Start::Switcher);
        assert_eq!(plain.profile, None);

        let Err(unknown) = Config::parse_profile(file, path, Some("nope")) else {
            panic!("no profile nope")
        };
        assert!(
            format!("{unknown:#}").contains("no profile \"nope\""),
            "{unknown:#}"
        );
        for invalid in [
            "[tui.profiles.bad]\ntypo = 1",
            "[tui.profiles.bad]\npreview.fps = 0",
            "[tui.profiles.bad]\nprofile = 'x'",
            "[tui.profiles.bad.profiles.x]",
            "[tui]\nprofile = 'missing'",
            "[tui]\nprofiles = 1",
            "[tui.preview]\nshow = 'both'",
            "[tui]\nexit_on_jump = 'no'",
        ] {
            assert!(Config::parse(invalid, path).is_err(), "{invalid}");
        }
        // A bad profile names itself, though another is chosen.
        let Err(error) = Config::parse("[tui.profiles.bad]\ntypo = 1", path) else {
            panic!("bad profile")
        };
        assert!(
            format!("{error:#}").contains("tui.profiles.bad"),
            "{error:#}"
        );
    }

    #[test]
    fn load_layers_shared_toml_under_config_toml_when_joined() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        std::fs::write(
            &config,
            "[coordinator]\nurl = 'https://c.example'\n[tui]\nrefresh_ms = 500\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("shared.toml"),
            "icons = 'nerd'\n[tui]\nrefresh_ms = 2000\nexit_on_jump = false\n",
        )
        .unwrap();
        let loaded = Config::load(Some(config), None).unwrap();
        assert_eq!(loaded.icons, Icons::Nerd);
        assert_eq!(loaded.refresh_ms, 500);
        assert!(!loaded.exit_on_jump);
    }

    #[test]
    fn load_ignores_unknown_tui_key_in_shared_toml() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        std::fs::write(&config, "[coordinator]\nurl = 'https://c.example'\n").unwrap();
        std::fs::write(
            dir.path().join("shared.toml"),
            "[tui]\nexit_on_jump = false\nfuture_unknown_option = true\n",
        )
        .unwrap();
        let loaded = Config::load(Some(config), None).unwrap();
        assert!(!loaded.exit_on_jump);
    }
}
