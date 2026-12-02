//! A key press in terms any terminal can type.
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
    /// A character with Ctrl, as Ctrl+C.
    pub fn ctrl(character: char) -> Self {
        Self {
            key: character.to_string(),
            ctrl: true,
            alt: false,
            shift: false,
        }
    }
}
