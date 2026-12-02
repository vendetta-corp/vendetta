//! Actions for desktop-wide keys: the worker and its plugins say what they can
//! do, by name, and the shortcuts plugin binds the keys its config gives those
//! names. Nothing that offers an action knows its key.
use serde::{Deserialize, Serialize};

/// At most this many actions for one plugin.
pub const MAX_ACTIONS: usize = 32;
/// In an action's `run`, the key that ran it.
pub const KEY: &str = "{key}";

/// Something a key can do, named `namespace:action`, as `dictation:toggle`:
/// `run` starts, without a shell, whenever its key is pressed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub name: String,
    pub run: Vec<String>,
    /// What it does, for the desktop's list of keys.
    pub description: String,
}

impl Action {
    pub fn valid(&self) -> bool {
        valid_name(&self.name)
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

/// `namespace:action`, each lowercase letters, digits, and hyphens.
pub fn valid_name(name: &str) -> bool {
    let part = |part: &str| {
        !part.is_empty()
            && part.starts_with(|c: char| c.is_ascii_lowercase())
            && part
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    };
    name.len() <= 64
        && name
            .split_once(':')
            .is_some_and(|(namespace, action)| part(namespace) && part(action))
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
    }

    #[test]
    fn actions_are_named_by_namespace_and_run_without_a_shell() {
        assert!(valid_name("dictation:toggle"));
        assert!(valid_name("vendetta:chooser"));
        assert!(valid_name("terminal-kitty:open-2"));
        for bad in [
            "toggle",
            ":toggle",
            "dictation:",
            "Dictation:toggle",
            "a:b:c",
            "a:-b",
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
        let action = |run: Vec<&str>, description: &str| Action {
            name: "dictation:toggle".into(),
            run: run.into_iter().map(str::to_owned).collect(),
            description: description.into(),
        };
        assert!(action(vec!["/bin/x", "toggle", KEY], "Toggle").valid());
        assert!(!action(vec![], "Toggle").valid());
        assert!(!action(vec!["/bin/x"], "a\nb").valid());
    }
}
