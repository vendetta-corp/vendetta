//! What a chat says of its deletion that waits for a computer that is off: the note at its message
//! box, with its button, which every client draws alike. Its row's mark is `chat_row::look`'s, its
//! menu item `chat_menu`'s.
use serde::{Deserialize, Serialize};
use vendetta_app_wire::{DeletionState, TopicDeletion};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub state: DeletionState,
    pub text: String,
    /// Its button, which asks `agents take_back_deletion`; none once its computer was asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<String>,
    /// It stands in the message box's place, as anything said there would keep the chat; one that
    /// was refused stands above it.
    pub instead: bool,
}

/// `kept`: the owner keeps the chat, as far as is known here. Its computer looks again once it is
/// back, and never deletes a kept one.
pub fn note(deletion: &TopicDeletion, kept: bool) -> Note {
    let mut text = deletion.says();
    if kept && deletion.state == DeletionState::Waits {
        text += ", unless it is still kept";
    }
    let button = match deletion.state {
        DeletionState::Waits => Some("Take back"),
        DeletionState::Sent => None,
        DeletionState::Refused => Some("OK"),
    };
    Note {
        state: deletion.state,
        text,
        button: button.map(str::to_owned),
        instead: deletion.state != DeletionState::Refused,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_says_what_waits_and_what_its_button_does() {
        let of = |state, reason: Option<&str>, kept| {
            let deletion = TopicDeletion {
                state,
                computer: Some("mini".into()),
                reason: reason.map(str::to_owned),
            };
            let note = note(&deletion, kept);
            (note.text, note.button, note.instead)
        };
        let button = |text: &str| Some(text.to_owned());
        assert_eq!(
            of(DeletionState::Waits, None, false),
            (
                "Will be deleted when mini is back".into(),
                button("Take back"),
                true
            )
        );
        assert_eq!(
            of(DeletionState::Waits, None, true).0,
            "Will be deleted when mini is back, unless it is still kept"
        );
        assert_eq!(
            of(DeletionState::Sent, None, true),
            ("mini is deleting it".into(), None, true)
        );
        let why = Some("It is kept; stop keeping it first");
        assert_eq!(
            of(DeletionState::Refused, why, true),
            (
                "Not deleted: it is kept; stop keeping it first".into(),
                button("OK"),
                false
            )
        );
    }
}
