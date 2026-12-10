//! Noctalia's palette and general settings, followed live.
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use serde::Deserialize;

use vendetta_ui_common::safe_file;

const MAX_THEME_FILE_BYTES: u64 = 1024 * 1024;
const RELOAD_INTERVAL: Duration = Duration::from_secs(1);

/// Noctalia's colors and settings files.
pub fn noctalia_files() -> (PathBuf, PathBuf) {
    let noctalia = vendetta_instance::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            vendetta_instance::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
        })
        .unwrap_or_else(|| PathBuf::from(".config"))
        .join("noctalia");
    (noctalia.join("colors.json"), noctalia.join("settings.json"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HexColor {
    red: u8,
    green: u8,
    blue: u8,
}

impl HexColor {
    pub const fn new(red: u8, green: u8, blue: u8) -> Self {
        Self { red, green, blue }
    }

    fn parse(value: &str) -> Option<Self> {
        let value = value.strip_prefix('#')?;
        if value.len() != 6 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        Some(Self {
            red: u8::from_str_radix(&value[0..2], 16).ok()?,
            green: u8::from_str_radix(&value[2..4], 16).ok()?,
            blue: u8::from_str_radix(&value[4..6], 16).ok()?,
        })
    }

    pub fn css(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.red, self.green, self.blue)
    }

    /// The color with `alpha` of it covering what is beneath.
    pub fn css_alpha(self, alpha: f64) -> String {
        format!("rgba({}, {}, {}, {alpha})", self.red, self.green, self.blue)
    }

    #[cfg(test)]
    pub fn rgb(self) -> (u8, u8, u8) {
        (self.red, self.green, self.blue)
    }

    pub fn unit_rgb(self) -> (f64, f64, f64) {
        (
            f64::from(self.red) / 255.0,
            f64::from(self.green) / 255.0,
            f64::from(self.blue) / 255.0,
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub primary: HexColor,
    pub on_primary: HexColor,
    pub error: HexColor,
    pub surface: HexColor,
    pub surface_variant: HexColor,
    pub on_surface: HexColor,
    pub on_surface_variant: HexColor,
    pub outline: HexColor,
    pub shadow: HexColor,
    pub shadow_offset_x: f64,
    pub shadow_offset_y: f64,
    pub scale: f64,
    pub radius: f64,
    pub animation_ms: u32,
    pub shadows: bool,
}

impl Theme {
    pub fn load(colors_path: &Path, settings_path: &Path) -> Self {
        let mut theme = Self::default();
        if let Some(colors) = load_colors(colors_path) {
            theme.primary = colors.primary;
            theme.on_primary = colors.on_primary;
            theme.error = colors.error;
            theme.surface = colors.surface;
            theme.surface_variant = colors.surface_variant;
            theme.on_surface = colors.on_surface;
            theme.on_surface_variant = colors.on_surface_variant;
            theme.outline = colors.outline;
            theme.shadow = colors.shadow;
        }
        let settings = load_settings(settings_path).unwrap_or_default();
        let scale = finite_or(settings.scale_ratio, 1.0).clamp(0.75, 2.0);
        let radius_ratio = finite_or(settings.radius_ratio, 1.0).clamp(0.5, 1.6);
        let animation_speed = finite_or(settings.animation_speed, 1.0).clamp(0.5, 4.0);
        theme.shadow_offset_x = finite_or(settings.shadow_offset_x, 2.0).clamp(-8.0, 8.0);
        theme.shadow_offset_y = finite_or(settings.shadow_offset_y, 3.0).clamp(-8.0, 8.0);
        theme.scale = scale;
        theme.radius = 20.0 * radius_ratio;
        theme.animation_ms = if settings.animation_disabled {
            0
        } else {
            (300.0 / animation_speed).round() as u32
        };
        theme.shadows = settings.enable_shadows;
        theme
    }

    /// The shadow of a card whose background is `opacity` opaque, empty
    /// when Noctalia turns shadows off.
    pub fn shadow_css(&self, opacity: f64) -> String {
        if !self.shadows {
            return String::new();
        }
        format!(
            "box-shadow: {}px {}px {}px {};",
            self.px(self.shadow_offset_x),
            self.px(self.shadow_offset_y),
            self.px(22.0),
            self.shadow.css_alpha(0.85 * opacity),
        )
    }

    /// A length scaled like the rest of Noctalia.
    pub fn px(&self, value: f64) -> f64 {
        value * self.scale
    }
}

/// Stops following the theme when dropped.
pub struct Watch {
    running: Arc<AtomicBool>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
    }
}

/// The theme now, then again whenever Noctalia's files change it.
pub fn watch(colors_path: PathBuf, settings_path: PathBuf) -> Result<(Receiver<Theme>, Watch)> {
    let (updates, receiver) = mpsc::channel();
    let running = Arc::new(AtomicBool::new(true));
    let thread_running = Arc::clone(&running);
    vendetta_instance::Builder::new()
        .name("noctalia-theme".into())
        .spawn(move || {
            let mut previous = None;
            while thread_running.load(Ordering::Acquire) {
                let theme = Theme::load(&colors_path, &settings_path);
                if previous.as_ref() != Some(&theme) {
                    if updates.send(theme.clone()).is_err() {
                        return;
                    }
                    previous = Some(theme);
                }
                let deadline = Instant::now() + RELOAD_INTERVAL;
                while thread_running.load(Ordering::Acquire) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(50));
                }
            }
        })
        .context("could not start the Noctalia theme loader")?;
    Ok((receiver, Watch { running }))
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            primary: HexColor::parse("#fff59b").expect("valid built-in color"),
            on_primary: HexColor::parse("#0e0e43").expect("valid built-in color"),
            error: HexColor::parse("#fd4663").expect("valid built-in color"),
            surface: HexColor::parse("#070722").expect("valid built-in color"),
            surface_variant: HexColor::parse("#11112d").expect("valid built-in color"),
            on_surface: HexColor::parse("#f3edf7").expect("valid built-in color"),
            on_surface_variant: HexColor::parse("#7c80b4").expect("valid built-in color"),
            outline: HexColor::parse("#21215f").expect("valid built-in color"),
            shadow: HexColor::parse("#070722").expect("valid built-in color"),
            shadow_offset_x: 2.0,
            shadow_offset_y: 3.0,
            scale: 1.0,
            radius: 20.0,
            animation_ms: 300,
            shadows: true,
        }
    }
}

struct ThemeColors {
    primary: HexColor,
    on_primary: HexColor,
    error: HexColor,
    surface: HexColor,
    surface_variant: HexColor,
    on_surface: HexColor,
    on_surface_variant: HexColor,
    outline: HexColor,
    shadow: HexColor,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ColorFile {
    #[serde(rename = "mPrimary")]
    primary: String,
    #[serde(rename = "mOnPrimary")]
    on_primary: String,
    #[serde(rename = "mError")]
    error: String,
    #[serde(rename = "mSurface")]
    surface: String,
    #[serde(rename = "mSurfaceVariant")]
    surface_variant: String,
    #[serde(rename = "mOnSurface")]
    on_surface: String,
    #[serde(rename = "mOnSurfaceVariant")]
    on_surface_variant: String,
    #[serde(rename = "mOutline")]
    outline: String,
    #[serde(rename = "mShadow")]
    shadow: String,
}

fn load_colors(path: &Path) -> Option<ThemeColors> {
    let file = serde_json::from_str::<ColorFile>(&read_bounded_text(path)?).ok()?;
    Some(ThemeColors {
        primary: HexColor::parse(&file.primary)?,
        on_primary: HexColor::parse(&file.on_primary)?,
        error: HexColor::parse(&file.error)?,
        surface: HexColor::parse(&file.surface)?,
        surface_variant: HexColor::parse(&file.surface_variant)?,
        on_surface: HexColor::parse(&file.on_surface)?,
        on_surface_variant: HexColor::parse(&file.on_surface_variant)?,
        outline: HexColor::parse(&file.outline)?,
        shadow: HexColor::parse(&file.shadow)?,
    })
}

#[derive(Debug, Default, Deserialize)]
struct SettingsFile {
    #[serde(default)]
    general: GeneralSettings,
}

#[derive(Debug, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct GeneralSettings {
    scale_ratio: f64,
    radius_ratio: f64,
    animation_speed: f64,
    animation_disabled: bool,
    enable_shadows: bool,
    shadow_offset_x: f64,
    shadow_offset_y: f64,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            scale_ratio: 1.0,
            radius_ratio: 1.0,
            animation_speed: 1.0,
            animation_disabled: false,
            enable_shadows: true,
            shadow_offset_x: 2.0,
            shadow_offset_y: 3.0,
        }
    }
}

fn load_settings(path: &Path) -> Option<GeneralSettings> {
    serde_json::from_str::<SettingsFile>(&read_bounded_text(path)?)
        .ok()
        .map(|settings| settings.general)
}

fn read_bounded_text(path: &Path) -> Option<String> {
    safe_file::read_regular_text(path, MAX_THEME_FILE_BYTES).ok()
}

fn finite_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() { value } else { fallback }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn active_noctalia_roles_and_general_settings_are_loaded() {
        let directory = tempdir().unwrap();
        let colors = directory.path().join("colors.json");
        let settings = directory.path().join("settings.json");
        fs::write(
            &colors,
            r##"{
                "mPrimary": "#cba6f7",
                "mOnPrimary": "#11111b",
                "mError": "#f38ba8",
                "mSurface": "#1e1e2e",
                "mSurfaceVariant": "#313244",
                "mOnSurface": "#cdd6f4",
                "mOnSurfaceVariant": "#a3b4eb",
                "mOutline": "#4c4f69",
                "mShadow": "#11111b"
            }"##,
        )
        .unwrap();
        fs::write(
            &settings,
            r#"{
                "general": {
                    "animationDisabled": true,
                    "animationSpeed": 2,
                    "enableShadows": false,
                    "radiusRatio": 1.25,
                    "scaleRatio": 1.5,
                    "shadowOffsetX": -2,
                    "shadowOffsetY": 2
                }
            }"#,
        )
        .unwrap();

        let theme = Theme::load(&colors, &settings);

        assert_eq!(theme.primary.css(), "#cba6f7");
        assert_eq!(theme.surface.rgb(), (30, 30, 46));
        assert_eq!(theme.scale, 1.5);
        assert_eq!(theme.radius, 25.0);
        assert_eq!(theme.animation_ms, 0);
        assert!(!theme.shadows);
        assert_eq!(theme.shadow_offset_x, -2.0);
        assert_eq!(theme.shadow_offset_y, 2.0);
        assert!(theme.shadow_css(1.0).is_empty());
    }

    #[test]
    fn live_shadow_direction_uses_noctalia_offsets_and_scale() {
        let mut theme = Theme {
            scale: 1.5,
            shadow_offset_x: -2.0,
            shadow_offset_y: 2.0,
            ..Theme::default()
        };

        assert_eq!(
            theme.shadow_css(1.0),
            "box-shadow: -3px 3px 33px rgba(7, 7, 34, 0.85);"
        );
        assert!(theme.shadow_css(0.5).ends_with("rgba(7, 7, 34, 0.425);"));

        theme.shadows = false;
        assert!(theme.shadow_css(1.0).is_empty());
    }

    #[test]
    fn invalid_files_fall_back_and_numeric_settings_are_clamped() {
        let directory = tempdir().unwrap();
        let colors = directory.path().join("colors.json");
        let settings = directory.path().join("settings.json");
        fs::write(&colors, r#"{"mPrimary":"not-a-color"}"#).unwrap();
        fs::write(
            &settings,
            r#"{"general":{"animationSpeed":0,"radiusRatio":99,"scaleRatio":0}}"#,
        )
        .unwrap();

        let theme = Theme::load(&colors, &settings);

        assert_eq!(theme.primary.css(), "#fff59b");
        assert_eq!(theme.scale, 0.75);
        assert_eq!(theme.radius, 32.0);
        assert_eq!(theme.animation_ms, 600);
    }
}
