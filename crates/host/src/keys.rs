//! The shortcuts that work anywhere: one table that each terminal and
//! multiplexer turns into its own bindings.
use serde::Deserialize;
use std::collections::BTreeMap;

/// Each action's key, as `alt+s` or `alt+shift+a`.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GlobalKeys {
    /// The chooser.
    pub chooser: String,
    /// The chooser with its history in focus.
    pub history: String,
    pub overview: String,
    /// Open the Master agent.
    pub master: String,
    /// Open the previously focused agent.
    pub previous: String,
    /// This project's Agents.
    pub agents: String,
}

impl Default for GlobalKeys {
    fn default() -> Self {
        Self {
            chooser: "alt+s".into(),
            history: "alt+d".into(),
            overview: "alt+w".into(),
            master: "alt+shift+a".into(),
            previous: "alt+shift+d".into(),
            agents: "alt+a".into(),
        }
    }
}

impl GlobalKeys {
    /// Every action and its key; an empty key leaves that action unbound.
    pub fn bindings(&self) -> Vec<(&'static str, &str)> {
        [
            ("chooser", self.chooser.as_str()),
            ("history", self.history.as_str()),
            ("overview", self.overview.as_str()),
            ("master", self.master.as_str()),
            ("previous", self.previous.as_str()),
            ("agents", self.agents.as_str()),
        ]
        .into_iter()
        .filter(|(_, key)| !key.is_empty())
        .collect()
    }
}

/// A terminal's own tabs, panes, and sessions, on the keys a multiplexer gives them.
/// A terminal binds these and passes them on when a multiplexer or another machine
/// is in front of it; a multiplexer keeps its own.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerminalKeys {
    /// What `prefixed` follows, as tmux's prefix. Empty leaves that table out.
    pub prefix: String,
    /// Key to action.
    pub direct: BTreeMap<String, String>,
    /// Key to action, after the prefix.
    pub prefixed: BTreeMap<String, String>,
}

impl Default for TerminalKeys {
    fn default() -> Self {
        let mut direct: BTreeMap<String, String> = [
            ("alt+h", "tab-previous"),
            ("alt+l", "tab-next"),
            ("alt+shift+h", "pane-left"),
            ("alt+shift+j", "pane-down"),
            ("alt+shift+k", "pane-up"),
            ("alt+shift+l", "pane-right"),
            ("alt+shift+s", "session-previous"),
            ("alt+t", "session-new"),
        ]
        .into_iter()
        .map(|(key, action)| (key.to_owned(), action.to_owned()))
        .collect();
        let mut prefixed: BTreeMap<String, String> = [
            ("minus", "split-down"),
            ("backslash", "split-right"),
            ("h", "pane-left"),
            ("j", "pane-down"),
            ("k", "pane-up"),
            ("l", "pane-right"),
            ("shift+h", "resize-left"),
            ("shift+j", "resize-down"),
            ("shift+k", "resize-up"),
            ("shift+l", "resize-right"),
            ("n", "tab-new"),
            ("c", "tab-new"),
            ("w", "tab-close"),
            ("p", "tab-last"),
            ("comma", "tab-rename"),
            ("x", "pane-close"),
            ("z", "pane-zoom"),
            ("o", "pane-next"),
            ("semicolon", "pane-last"),
            ("shift+c", "session-close"),
            ("s", "session-list"),
            ("v", "scrollback"),
            ("left_bracket", "scrollback"),
            ("shift+r", "reload"),
        ]
        .into_iter()
        .map(|(key, action)| (key.to_owned(), action.to_owned()))
        .collect();
        for number in 1..=9 {
            direct.insert(format!("alt+{number}"), format!("tab-{number}"));
            prefixed.insert(number.to_string(), format!("tab-{number}"));
        }
        Self {
            prefix: "ctrl+a".into(),
            direct,
            prefixed,
        }
    }
}

/// Whether the same key again repeats an action without the prefix, as tmux's `bind -r`.
pub fn repeats(action: &str) -> bool {
    action == "tab-last"
        || ["pane-left", "pane-down", "pane-up", "pane-right"].contains(&action)
        || action.starts_with("resize-")
        || action
            .strip_prefix("tab-")
            .is_some_and(|number| number.parse::<u8>().is_ok())
}

/// `alt+shift+a` as tmux writes it: `M-A`. `None` when tmux has no such key.
pub fn tmux_key(key: &str) -> Option<String> {
    let mut parts: Vec<&str> = key.split('+').collect();
    let name = parts.pop()?;
    let (mut ctrl, mut alt, mut shift) = (false, false, false);
    for modifier in parts {
        match modifier {
            "ctrl" => ctrl = true,
            "alt" => alt = true,
            "shift" => shift = true,
            _ => return None,
        }
    }
    let mut out = String::new();
    if ctrl {
        out.push_str("C-");
    }
    if alt {
        out.push_str("M-");
    }
    let mut characters = name.chars();
    match (characters.next(), characters.next()) {
        (Some(character), None) if shift => out.extend(character.to_uppercase()),
        (Some(character), None) => out.push(character),
        _ => {
            if shift {
                out.push_str("S-");
            }
            out.push_str(name);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_read_as_tmux_writes_them() {
        assert_eq!(tmux_key("alt+s").as_deref(), Some("M-s"));
        assert_eq!(tmux_key("alt+shift+a").as_deref(), Some("M-A"));
        assert_eq!(tmux_key("ctrl+alt+x").as_deref(), Some("C-M-x"));
        assert_eq!(tmux_key("super+s"), None);
    }

    #[test]
    fn terminal_keys_cover_tabs_panes_and_sessions() {
        let keys = TerminalKeys::default();
        assert_eq!(keys.direct["alt+9"], "tab-9");
        assert_eq!(keys.prefixed["backslash"], "split-right");
        assert!(repeats("tab-3") && repeats("resize-left") && repeats("pane-up"));
        assert!(!repeats("tab-new") && !repeats("tab-close") && !repeats("pane-zoom"));
    }

    #[test]
    fn an_empty_key_is_unbound() {
        let keys = GlobalKeys {
            agents: String::new(),
            ..GlobalKeys::default()
        };
        assert_eq!(keys.bindings().len(), 5);
        assert!(
            !keys
                .bindings()
                .iter()
                .any(|(action, _)| *action == "agents")
        );
    }
}
