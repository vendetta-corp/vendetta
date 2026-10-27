//! The frontend's settings: the keys of `[plugins.dictation.frontend]` besides
//! `command`, which the plugin passes as JSON.
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::path::PathBuf;

const SETTINGS_ENV: &str = "MUXSCOPE_DICTATION_SETTINGS";
const MAX_BLOCKED_WINDOW_CLASSES: usize = 128;
const MAX_WINDOW_CLASS_BYTES: usize = 256;
const MAX_COMMAND_BYTES: usize = 4_096;
const MAX_PATH_BYTES: usize = 4_096;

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
    /// For terminals, use "CTRL SHIFT".
    pub paste_modifiers: String,
    pub paste_key: String,
    pub hyprctl_command: String,
    pub wl_copy_command: String,
    /// Noctalia's palette and settings, followed live while the overlay shows.
    pub colors_file: PathBuf,
    pub settings_file: PathBuf,
    /// The overlay's width, in Noctalia-scaled pixels; the rest follows it.
    pub width_px: u32,
    /// How opaque the overlay's background is, from 0 to 1; its text and
    /// waveform stay solid.
    pub opacity: f64,
    /// A Hyprland key, such as "Escape", that cancels while the overlay
    /// shows; empty for none.
    pub cancel_key: String,
}

impl Default for Settings {
    fn default() -> Self {
        let (colors_file, settings_file) = muxscope_hyprland_ui::theme::noctalia_files();
        Self {
            require_same_window: true,
            allow_multiline_paste: false,
            blocked_window_classes: Vec::new(),
            paste_delay_ms: 20,
            command_timeout_ms: 2_000,
            paste_modifiers: "CTRL".into(),
            paste_key: "V".into(),
            hyprctl_command: "hyprctl".into(),
            wl_copy_command: "wl-copy".into(),
            colors_file,
            settings_file,
            width_px: 234,
            opacity: 0.75,
            cancel_key: "Escape".into(),
        }
    }
}

impl Settings {
    /// The plugin's settings, or the defaults when started by hand.
    pub fn load() -> Result<Self> {
        let mut settings = match std::env::var(SETTINGS_ENV) {
            Ok(json) => serde_json::from_str(&json)
                .context("Invalid [plugins.dictation.frontend] settings")?,
            Err(_) => Self::default(),
        };
        settings.colors_file = expand_home(settings.colors_file);
        settings.settings_file = expand_home(settings.settings_file);
        settings.validate()?;
        Ok(settings)
    }

    fn validate(&self) -> Result<()> {
        if !crate::delivery::valid_paste_modifiers(&self.paste_modifiers) {
            bail!("paste_modifiers contains an unsupported value");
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
        if self.blocked_window_classes.len() > MAX_BLOCKED_WINDOW_CLASSES
            || self.blocked_window_classes.iter().any(|value| {
                value.is_empty()
                    || value.len() > MAX_WINDOW_CLASS_BYTES
                    || value.chars().any(char::is_control)
            })
        {
            bail!(
                "blocked_window_classes must contain at most {MAX_BLOCKED_WINDOW_CLASSES} non-empty values of at most {MAX_WINDOW_CLASS_BYTES} bytes"
            );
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
        if !(120..=1_200).contains(&self.width_px) {
            bail!("width_px must be between 120 and 1200");
        }
        if !(0.0..=1.0).contains(&self.opacity) {
            bail!("opacity must be between 0 and 1");
        }
        if !crate::cancel::valid_key(&self.cancel_key) {
            bail!(
                "cancel_key must be a Hyprland key such as \"Escape\" or \"SUPER + C\", or empty"
            );
        }
        for (name, path) in [
            ("colors_file", &self.colors_file),
            ("settings_file", &self.settings_file),
        ] {
            if path.as_os_str().len() > MAX_PATH_BYTES {
                bail!("{name} is too long");
            }
        }
        Ok(())
    }
}

fn expand_home(path: PathBuf) -> PathBuf {
    match (path.strip_prefix("~"), std::env::var_os("HOME")) {
        (Ok(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => path,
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
            r#"{"width_px":40}"#,
            r#"{"opacity":1.5}"#,
            r#"{"cancel_key":"Escape\") os.execute(\"x"}"#,
            r#"{"unknown":1}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert_eq!(
            expand_home(PathBuf::from("~/x")),
            PathBuf::from(std::env::var("HOME").unwrap()).join("x")
        );
    }
}
