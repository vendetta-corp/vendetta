//! The shortcuts that work anywhere: one table that each terminal and
//! multiplexer turns into its own bindings.
use serde::Deserialize;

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
