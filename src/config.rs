use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub view: View,
    pub expand: Expand,
    pub confirm_jumps: bool,
    pub relative_jumps: bool,
    pub icons: Icons,
    pub large_openai_icon: bool,
    pub large_pi_icon: bool,
    pub refresh_ms: u64,
    pub sort: Sort,
    pub preview: Preview,
    pub keys: crate::keys::Keys,
    pub history: History,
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
}

impl View {
    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Agents,
            Self::Agents => Self::Codex,
            Self::Codex => Self::Omp,
            Self::Omp => Self::All,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Agents => "AGENTS",
            Self::Codex => "CODEX",
            Self::Omp => "OMP",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Expand {
    Sessions,
    Tabs,
    Panes,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Icons {
    Auto,
    Nerd,
    Text,
}

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preview {
    pub enabled: bool,
    pub min_width: u16,
    pub width_percent: u16,
}

impl Default for Preview {
    fn default() -> Self {
        Self {
            enabled: true,
            min_width: 120,
            width_percent: 40,
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct History {
    pub enabled: bool,
    pub height_percent: u16,
    pub max_entries: usize,
    pub events: Vec<crate::history::Activity>,
}

impl Default for History {
    fn default() -> Self {
        use crate::history::Activity::*;
        Self {
            enabled: true,
            height_percent: 50,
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

impl Default for Config {
    fn default() -> Self {
        Self {
            view: View::Agents,
            expand: Expand::Tabs,
            confirm_jumps: true,
            relative_jumps: true,
            icons: Icons::Auto,
            large_openai_icon: true,
            large_pi_icon: true,
            refresh_ms: 1000,
            sort: Sort::Activity,
            preview: Preview::default(),
            keys: crate::keys::Keys::default(),
            history: History::default(),
        }
    }
}

impl Config {
    pub fn load(path: Option<PathBuf>) -> Result<Self> {
        let explicit = path.is_some();
        let path = path.unwrap_or_else(|| {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
                })
                .join("muxscope/config.toml")
        });
        if !explicit && !path.exists() {
            return Ok(Self::default());
        }
        let raw =
            std::fs::read_to_string(&path).with_context(|| format!("Read {}", path.display()))?;
        let config: Self =
            toml::from_str(&raw).with_context(|| format!("Parse {}", path.display()))?;
        ensure!(
            (250..=60_000).contains(&config.refresh_ms),
            "refresh_ms must be 250..60000"
        );
        ensure!(
            (20..=65).contains(&config.preview.width_percent),
            "preview.width_percent must be 20..65"
        );
        ensure!(
            config.preview.min_width >= 60,
            "preview.min_width must be at least 60"
        );
        ensure!(
            (20..=80).contains(&config.history.height_percent),
            "history.height_percent must be 20..80"
        );
        ensure!(
            (1..=2000).contains(&config.history.max_entries),
            "history.max_entries must be 1..2000"
        );
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_config_and_history_options_are_validated() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), include_str!("../config.example.toml")).unwrap();
        let config = Config::load(Some(file.path().into())).unwrap();
        assert!(config.history.enabled);
        assert_eq!(config.history.height_percent, 50);
        assert_eq!(config.keys.label(crate::keys::Action::FocusHistory), "g");
        for invalid in [
            "[history]\nheight_percent = 0",
            "[history]\nmax_entries = 0",
            "[history]\nevents = ['typo']",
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
