//! The plugin's `[plugins.dictation]` table and the core's Master project in
//! the shared config, and the standalone file a session reads when it
//! transcribes by itself.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::path::Path;
use vendetta_dictation::Recording;
use vendetta_ui_common::plugin::load_config;

/// Push-to-talk dictation: a shortcut records you, and the transcript goes to the
/// agent in the window you were in, or is pasted.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Dictation {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
    #[serde(rename = "command")]
    #[schemars(skip)]
    _command: Option<Vec<String>>,
    /// Where a transcript goes: `agent` submits it to the agent in the window
    /// you were in, pasting it where there is none; `paste` always pastes.
    #[schemars(extend("x-shared" = true))]
    pub delivery: Delivery,
    /// The microphone, and how long one recording may run.
    pub recording: Recording,
    /// The desktop frontend each dictation starts, which shows it and pastes.
    pub frontend: Option<Frontend>,
    /// There is a Master (`[master.start]`), for `--master`.
    #[serde(skip)]
    pub master: bool,
}

/// Where a transcript goes. Either way it is also copied to the clipboard.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, serde::Serialize, schemars::JsonSchema,
)]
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
#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(extend("additionalProperties" = true))]
pub struct Frontend {
    /// The frontend's program and arguments, such as
    /// `["vendetta-dictation-hyprland"]`; never a shell line.
    pub command: Vec<String>,
    #[serde(flatten)]
    #[schemars(with = "HyprlandFrontend")]
    pub settings: toml::Table,
}

/// The Hyprland frontend's own keys in `[plugins.dictation.frontend]`, as
/// `vendetta-dictation-hyprland` reads them; documented here, since the plugin
/// passes them on unread. That frontend's test checks the two agree.
#[derive(schemars::JsonSchema)]
#[serde(default)]
#[allow(dead_code)]
struct HyprlandFrontend {
    /// Paste only into the window that had focus when recording began.
    require_same_window: bool,
    /// Paste a transcript of several lines; otherwise it stays on the clipboard.
    allow_multiline_paste: bool,
    /// Hyprland window classes, matched case-insensitively, that never get a paste.
    blocked_window_classes: Vec<String>,
    /// How long to wait after copying before pasting, in milliseconds, up to 1000.
    paste_delay_ms: u64,
    /// How long `hyprctl` and `wl-copy` may take before they are stopped, in
    /// milliseconds, 100 to 10000.
    command_timeout_ms: u64,
    /// The paste shortcut's modifiers in most windows.
    paste_modifiers: String,
    /// The paste shortcut's modifiers in a terminal, which reads Ctrl+V itself.
    terminal_paste_modifiers: String,
    /// Hyprland window classes, matched case-insensitively, that are terminals;
    /// replaces the built-in list of common terminals.
    terminal_window_classes: Vec<String>,
    /// The paste shortcut's key.
    paste_key: String,
    /// The `hyprctl` program to run.
    hyprctl_command: String,
    /// The `wl-copy` program to run.
    wl_copy_command: String,
}

impl Default for HyprlandFrontend {
    fn default() -> Self {
        Self {
            require_same_window: true,
            allow_multiline_paste: false,
            blocked_window_classes: Vec::new(),
            paste_delay_ms: 20,
            command_timeout_ms: 2_000,
            paste_modifiers: "CTRL".into(),
            terminal_paste_modifiers: "CTRL SHIFT".into(),
            terminal_window_classes: [
                "kitty",
                "Alacritty",
                "foot",
                "footclient",
                "org.wezfurlong.wezterm",
                "com.mitchellh.ghostty",
                "org.gnome.Ptyxis",
                "org.gnome.Console",
                "org.gnome.Terminal",
                "gnome-terminal-server",
                "org.kde.konsole",
                "konsole",
                "xterm",
                "XTerm",
                "URxvt",
                "st-256color",
                "com.gexperts.Tilix",
                "terminator",
                "Rio",
            ]
            .map(String::from)
            .to_vec(),
            paste_key: "V".into(),
            hyprctl_command: "hyprctl".into(),
            wl_copy_command: "wl-copy".into(),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct File {
    plugins: Plugins,
    master: vendetta_protocol::Master,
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
        dictation.master = file.master.on();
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
        Ok(dictation)
    }
}

/// A session that transcribes by itself, as the macOS app runs it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Standalone {
    pub transcription: vendetta_transcription::Settings,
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
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Dictation>(
            "dictation",
            env!("CARGO_MANIFEST_DIR"),
        );
    }

    #[test]
    fn frontend_keys_belong_to_the_frontend() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(
            &path,
            "[master.start]\nharness = 'claude'\n\
             [plugins.dictation]\n[plugins.dictation.recording]\nmax_seconds = 60\n\
             [plugins.dictation.frontend]\ncommand = ['vendetta-dictation-hyprland']\n\
             paste_delay_ms = 20\n[plugins.hud-kitty]\nmax_agents = 3\n",
        )
        .unwrap();
        let loaded = Dictation::load(Some(&path)).unwrap();
        assert_eq!(loaded.recording.max_seconds, 60);
        assert_eq!(loaded.delivery, Delivery::Agent);
        assert!(loaded.master);
        let frontend = loaded.frontend.unwrap();
        assert_eq!(frontend.command, ["vendetta-dictation-hyprland"]);
        assert_eq!(frontend.settings["paste_delay_ms"].as_integer(), Some(20));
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
