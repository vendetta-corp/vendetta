//! The plugin's `[plugins.dictation]` table and the core's Master project in
//! the shared config, and the standalone file a session reads when it
//! transcribes by itself.
use anyhow::{Context, Result, ensure};
use muxscope_dictation::Recording;
use muxscope_ui_common::plugin::load_config;
use serde::Deserialize;
use std::path::Path;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Dictation {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    _enabled: Option<bool>,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    pub delivery: Delivery,
    pub recording: Recording,
    pub frontend: Option<Frontend>,
    pub keys: Keys,
    /// `[master] project`, for `--master`.
    #[serde(skip)]
    pub master: String,
}

/// `[plugins.dictation.keys]`: desktop-wide keys, which the shortcuts plugin
/// binds; empty leaves one unbound.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Keys {
    /// Start recording, or stop and transcribe.
    pub toggle: String,
    /// The same, for Master whatever has focus.
    pub master: String,
    /// Discard the recording; bound only while one records or transcribes.
    pub cancel: String,
}

impl Default for Keys {
    fn default() -> Self {
        Self {
            toggle: String::new(),
            master: String::new(),
            cancel: "escape".into(),
        }
    }
}

/// Where a transcript goes. Either way it is also copied to the clipboard.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    /// Submitted as a prompt to the agent shown in the window that had focus
    /// as recording began, or pasted when that window shows no agent.
    #[default]
    Agent,
    /// Pasted into the window that had focus.
    Paste,
}
/// The desktop frontend started for each session. Keys besides `command`
/// are the frontend's own settings, passed to it as JSON.
#[derive(Deserialize)]
pub struct Frontend {
    pub command: Vec<String>,
    #[serde(flatten)]
    pub settings: toml::Table,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct File {
    plugins: Plugins,
    master: Master,
}

/// The core validates the rest of `[master]`.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Master {
    project: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    dictation: Dictation,
    #[serde(flatten)]
    _others: toml::Table,
}

impl Dictation {
    pub fn load(explicit: Option<&Path>) -> Result<Self> {
        let file: File = load_config(explicit)?;
        let mut dictation = file.plugins.dictation;
        dictation.master = file.master.project;
        dictation
            .recording
            .validate()
            .context("Invalid [plugins.dictation.recording]")?;
        if let Some(frontend) = &dictation.frontend {
            ensure!(
                frontend
                    .command
                    .first()
                    .is_some_and(|program| !program.is_empty())
                    && frontend
                        .command
                        .iter()
                        .all(|argument| !argument.contains('\0')),
                "plugins.dictation.frontend.command must name a program"
            );
        }
        let keys = &dictation.keys;
        for key in [&keys.toggle, &keys.master, &keys.cancel] {
            ensure!(
                key.is_empty() || muxscope_protocol::valid_key(key),
                "plugins.dictation.keys names keys as alt+s or super+shift+g, not {key}"
            );
        }
        Ok(dictation)
    }
}

/// A session that transcribes by itself, as the macOS app runs it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Standalone {
    pub transcription: muxscope_transcription::Settings,
    #[serde(default)]
    pub recording: Recording,
}

impl Standalone {
    pub fn load(path: &Path) -> Result<Self> {
        let raw =
            std::fs::read_to_string(path).with_context(|| format!("Read {}", path.display()))?;
        let config: Self =
            toml::from_str(&raw).with_context(|| format!("Parse {}", path.display()))?;
        config.transcription.validate()?;
        config.recording.validate()?;
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontend_keys_belong_to_the_frontend() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(
            &path,
            "[master]\nproject = 'muxscope-master'\n\
             [plugins.dictation]\n[plugins.dictation.recording]\nmax_seconds = 60\n\
             [plugins.dictation.frontend]\ncommand = ['muxscope-dictation-hyprland']\n\
             paste_delay_ms = 20\n[plugins.hud-kitty]\nmax_agents = 3\n",
        )
        .unwrap();
        let loaded = Dictation::load(Some(&path)).unwrap();
        assert_eq!(loaded.recording.max_seconds, 60);
        assert_eq!(loaded.delivery, Delivery::Agent);
        assert_eq!(loaded.master, "muxscope-master");
        let frontend = loaded.frontend.unwrap();
        assert_eq!(frontend.command, ["muxscope-dictation-hyprland"]);
        assert_eq!(frontend.settings["paste_delay_ms"].as_integer(), Some(20));
        assert_eq!(loaded.keys, Keys::default());
        assert_eq!(loaded.keys.cancel, "escape");
        std::fs::write(
            &path,
            "[plugins.dictation.keys]\ntoggle = 'super+shift+ctrl+alt+g'\ncancel = ''\n",
        )
        .unwrap();
        let keys = Dictation::load(Some(&path)).unwrap().keys;
        assert_eq!(keys.toggle, "super+shift+ctrl+alt+g");
        assert!(keys.cancel.is_empty() && keys.master.is_empty());
        for bad in ["toggle = 'Hyper + G'", "togle = 'alt+g'"] {
            std::fs::write(&path, format!("[plugins.dictation.keys]\n{bad}\n")).unwrap();
            assert!(Dictation::load(Some(&path)).is_err(), "{bad}");
        }
        std::fs::write(&path, "[plugins.dictation]\ndelivery = 'paste'\n").unwrap();
        assert_eq!(
            Dictation::load(Some(&path)).unwrap().delivery,
            Delivery::Paste
        );
        for bad in [
            "[plugins.dictation]\ndelivery = 'type'\n",
            "[plugins.dictation]\ndevice = 'x'\n",
            "[plugins.dictation.recording]\nmax_seconds = 7201\n",
            "[plugins.dictation.frontend]\ncommand = []\n",
        ] {
            std::fs::write(&path, bad).unwrap();
            assert!(Dictation::load(Some(&path)).is_err(), "{bad}");
        }
    }
}
