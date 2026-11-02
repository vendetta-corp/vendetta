//! Desktop-wide keys: a plugin asks the worker for some, and the shortcuts
//! plugin binds every plugin's on the desktop.
use serde::{Deserialize, Serialize};

/// At most this many keys for one plugin.
pub const MAX_SHORTCUTS: usize = 32;

/// A desktop-wide key: `run` starts, without a shell, whenever it is pressed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shortcut {
    /// As `alt+s` or `super+shift+ctrl+alt+g`: modifiers, then the key.
    pub key: String,
    pub run: Vec<String>,
    /// What it does, for the desktop's list of keys.
    pub description: String,
}

impl Shortcut {
    pub fn valid(&self) -> bool {
        valid_key(&self.key)
            && !self.run.is_empty()
            && self.run.len() <= 64
            && !self.run[0].is_empty()
            && self
                .run
                .iter()
                .all(|word| word.len() <= 4096 && !word.contains('\0'))
            && self.description.chars().count() <= 80
            && !self.description.chars().any(char::is_control)
    }
}

/// A key as `alt+shift+a`: lowercase modifiers among ctrl, alt, shift, and
/// super, each once, then one key name.
pub fn valid_key(key: &str) -> bool {
    let mut parts: Vec<&str> = key.split('+').collect();
    let Some(name) = parts.pop() else {
        return false;
    };
    let mut seen = Vec::new();
    key.len() <= 64
        && !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        && parts.into_iter().all(|modifier| {
            matches!(modifier, "ctrl" | "alt" | "shift" | "super") && {
                let fresh = !seen.contains(&modifier);
                seen.push(modifier);
                fresh
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_name_modifiers_once_then_a_key() {
        assert!(valid_key("alt+s"));
        assert!(valid_key("super+shift+ctrl+alt+g"));
        assert!(valid_key("escape"));
        assert!(valid_key("f12"));
        assert!(!valid_key("alt+alt+s"));
        assert!(!valid_key("meta+s"));
        assert!(!valid_key("alt+"));
        assert!(!valid_key("Alt+S"));
        assert!(!valid_key("alt+s\") os.execute(\"x"));
        let shortcut = |run: Vec<&str>, description: &str| Shortcut {
            key: "alt+s".into(),
            run: run.into_iter().map(str::to_owned).collect(),
            description: description.into(),
        };
        assert!(shortcut(vec!["/bin/x", "toggle"], "Toggle").valid());
        assert!(!shortcut(vec![], "Toggle").valid());
        assert!(!shortcut(vec!["/bin/x"], "a\nb").valid());
    }
}
