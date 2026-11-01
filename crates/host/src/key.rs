//! A key press in terms any host can type.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};

/// `key` is one character, or `enter`, `backspace`, `left`, `right`, `up`,
/// `down`, `home`, `end`, `page_up`, `page_down`, `tab`, `backtab`, `delete`,
/// `insert`, `escape`, `null`, or `f1` to `f63`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct KeyPress {
    pub key: String,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
}

impl KeyPress {
    /// A terminal's event; `None` for a key no terminal can be sent.
    pub fn from_event(event: KeyEvent) -> Option<Self> {
        let modifiers = event.modifiers;
        if modifiers.intersects(KeyModifiers::SUPER | KeyModifiers::HYPER | KeyModifiers::META) {
            return None;
        }
        let key = match event.code {
            KeyCode::Char(character) => character.to_string(),
            KeyCode::Enter => "enter".into(),
            KeyCode::Backspace => "backspace".into(),
            KeyCode::Left => "left".into(),
            KeyCode::Right => "right".into(),
            KeyCode::Up => "up".into(),
            KeyCode::Down => "down".into(),
            KeyCode::Home => "home".into(),
            KeyCode::End => "end".into(),
            KeyCode::PageUp => "page_up".into(),
            KeyCode::PageDown => "page_down".into(),
            KeyCode::Tab => "tab".into(),
            KeyCode::BackTab => "backtab".into(),
            KeyCode::Delete => "delete".into(),
            KeyCode::Insert => "insert".into(),
            KeyCode::F(number) => format!("f{number}"),
            KeyCode::Esc => "escape".into(),
            KeyCode::Null => "null".into(),
            _ => return None,
        };
        Some(Self {
            key,
            ctrl: modifiers.contains(KeyModifiers::CONTROL),
            alt: modifiers.contains(KeyModifiers::ALT),
            shift: modifiers.contains(KeyModifiers::SHIFT),
        })
    }

    /// The terminal event this names; `None` for a name that names no key.
    pub fn to_event(&self) -> Option<KeyEvent> {
        let mut characters = self.key.chars();
        let code = match (characters.next(), characters.next()) {
            (Some(character), None) => KeyCode::Char(character),
            _ => match self.key.as_str() {
                "enter" => KeyCode::Enter,
                "backspace" => KeyCode::Backspace,
                "left" => KeyCode::Left,
                "right" => KeyCode::Right,
                "up" => KeyCode::Up,
                "down" => KeyCode::Down,
                "home" => KeyCode::Home,
                "end" => KeyCode::End,
                "page_up" => KeyCode::PageUp,
                "page_down" => KeyCode::PageDown,
                "tab" => KeyCode::Tab,
                "backtab" => KeyCode::BackTab,
                "delete" => KeyCode::Delete,
                "insert" => KeyCode::Insert,
                "escape" => KeyCode::Esc,
                "null" => KeyCode::Null,
                name => KeyCode::F(name.strip_prefix('f')?.parse().ok()?),
            },
        };
        let mut modifiers = KeyModifiers::NONE;
        modifiers.set(KeyModifiers::CONTROL, self.ctrl);
        modifiers.set(KeyModifiers::ALT, self.alt);
        modifiers.set(KeyModifiers::SHIFT, self.shift);
        Some(KeyEvent::new(code, modifiers))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_survive_the_neutral_form() {
        for (code, modifiers) in [
            (KeyCode::Char('a'), KeyModifiers::CONTROL),
            (KeyCode::Char('界'), KeyModifiers::NONE),
            (KeyCode::Enter, KeyModifiers::SHIFT),
            (KeyCode::Left, KeyModifiers::ALT | KeyModifiers::CONTROL),
            (KeyCode::F(12), KeyModifiers::NONE),
            (KeyCode::BackTab, KeyModifiers::SHIFT),
        ] {
            let event = KeyEvent::new(code, modifiers);
            let press = KeyPress::from_event(event).unwrap();
            assert_eq!(press.to_event().unwrap(), event);
        }
    }

    #[test]
    fn keys_no_terminal_gets_are_dropped() {
        assert!(
            KeyPress::from_event(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::SUPER)).is_none()
        );
        let unknown = KeyPress {
            key: "hyper".into(),
            ctrl: false,
            alt: false,
            shift: false,
        };
        assert!(unknown.to_event().is_none());
    }
}
