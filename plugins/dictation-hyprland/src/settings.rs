//! The frontend's settings: the keys of `[plugins.dictation.frontend]` besides
//! `command`, which the plugin passes as JSON.
use anyhow::{Context, Result, bail};
use serde::Deserialize;

const SETTINGS_ENV: &str = "MUXSCOPE_DICTATION_SETTINGS";
const MAX_WINDOW_CLASSES: usize = 128;
const MAX_WINDOW_CLASS_BYTES: usize = 256;
const MAX_COMMAND_BYTES: usize = 4_096;

/// The usual terminals' Hyprland classes.
const TERMINALS: &[&str] = &[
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
];

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Paste only into the window that had focus when recording began.
    pub require_same_window: bool,
    pub allow_multiline_paste: bool,
    /// Hyprland classes, matched case-insensitively, that never get a paste.
    pub blocked_window_classes: Vec<String>,
    pub paste_delay_ms: u64,
    /// Desktop tools are killed past this deadline.
    pub command_timeout_ms: u64,
    /// The paste shortcut's modifiers in most windows.
    pub paste_modifiers: String,
    /// The paste shortcut's modifiers in a terminal, which reads Ctrl+V itself.
    pub terminal_paste_modifiers: String,
    /// Hyprland classes, matched case-insensitively, that are terminals.
    pub terminal_window_classes: Vec<String>,
    pub paste_key: String,
    pub hyprctl_command: String,
    pub wl_copy_command: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            require_same_window: true,
            allow_multiline_paste: false,
            blocked_window_classes: Vec::new(),
            paste_delay_ms: 20,
            command_timeout_ms: 2_000,
            paste_modifiers: "CTRL".into(),
            terminal_paste_modifiers: "CTRL SHIFT".into(),
            terminal_window_classes: TERMINALS.iter().map(|class| (*class).into()).collect(),
            paste_key: "V".into(),
            hyprctl_command: "hyprctl".into(),
            wl_copy_command: "wl-copy".into(),
        }
    }
}

impl Settings {
    /// The plugin's settings, or the defaults when started by hand.
    pub fn load() -> Result<Self> {
        let settings: Self = match std::env::var(SETTINGS_ENV) {
            Ok(json) => serde_json::from_str(&json)
                .context("Invalid [plugins.dictation.frontend] settings")?,
            Err(_) => Self::default(),
        };
        settings.validate()?;
        Ok(settings)
    }

    fn validate(&self) -> Result<()> {
        if !crate::delivery::valid_paste_modifiers(&self.paste_modifiers) {
            bail!("paste_modifiers contains an unsupported value");
        }
        if !crate::delivery::valid_paste_modifiers(&self.terminal_paste_modifiers) {
            bail!("terminal_paste_modifiers contains an unsupported value");
        }
        if !crate::delivery::valid_paste_key(&self.paste_key) {
            bail!("paste_key contains an unsupported value");
        }
        if !(100..=10_000).contains(&self.command_timeout_ms) {
            bail!("command_timeout_ms must be between 100 and 10000");
        }
        if self.paste_delay_ms > 1_000 {
            bail!("paste_delay_ms must not exceed 1000");
        }
        for (name, classes) in [
            ("blocked_window_classes", &self.blocked_window_classes),
            ("terminal_window_classes", &self.terminal_window_classes),
        ] {
            if classes.len() > MAX_WINDOW_CLASSES
                || classes.iter().any(|value| {
                    value.is_empty()
                        || value.len() > MAX_WINDOW_CLASS_BYTES
                        || value.chars().any(char::is_control)
                })
            {
                bail!(
                    "{name} must contain at most {MAX_WINDOW_CLASSES} non-empty values of at most {MAX_WINDOW_CLASS_BYTES} bytes"
                );
            }
        }
        for (name, command) in [
            ("hyprctl_command", &self.hyprctl_command),
            ("wl_copy_command", &self.wl_copy_command),
        ] {
            if command.is_empty()
                || command.len() > MAX_COMMAND_BYTES
                || command.chars().any(char::is_control)
            {
                bail!("{name} must name a program");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_or_unsafe_settings_are_rejected() {
        let parse = |json: &str| {
            serde_json::from_str::<Settings>(json)
                .map_err(anyhow::Error::from)
                .and_then(|settings| settings.validate().map(|()| settings))
        };
        assert_eq!(
            parse(r#"{"paste_modifiers":"CTRL SHIFT"}"#)
                .unwrap()
                .paste_modifiers,
            "CTRL SHIFT"
        );
        for bad in [
            r#"{"paste_key":"V\" }) os.execute(\"x\")"}"#,
            r#"{"command_timeout_ms":5}"#,
            r#"{"paste_delay_ms":5000}"#,
            r#"{"blocked_window_classes":[""]}"#,
            r#"{"width_px":234}"#,
            r#"{"unknown":1}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
