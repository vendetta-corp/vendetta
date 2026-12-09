use serde::Deserialize;
use std::path::PathBuf;

/// The core's selection of the config file for the plugins it supervises.
pub const CONFIG_ENV: &str = "VENDETTA_CONFIG";

/// The config file a plugin reads and whether it was named explicitly. An
/// explicit path wins; otherwise `VENDETTA_CONFIG`, then the core's default
/// location, which may be absent.
pub fn config_path(explicit: Option<PathBuf>) -> (PathBuf, bool) {
    if let Some(path) = explicit.or_else(|| crate::dirs::var_os(CONFIG_ENV).map(PathBuf::from)) {
        return (path, true);
    }
    let base = crate::dirs::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(crate::dirs::var_os("HOME").unwrap_or_default()).join(".config")
        });
    (base.join("vendetta/config.toml"), false)
}

/// The top-level `icons`: how the clients choose glyphs, by local Nerd Font
/// coverage, always Nerd, or text. The worker only checks it.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Icons {
    #[default]
    Auto,
    Nerd,
    Text,
}
