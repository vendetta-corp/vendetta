//! The next chat that needs the owner, for the "Next needing you" keys: a
//! question or an approval first, then an unread reply to a finished turn,
//! then any unread reply, each searched from the open chat in the list's order.
use crate::models::AgentState;

/// A chat as the list shows it, in the list's order.
#[derive(Clone, Debug, PartialEq)]
pub struct Waiting {
    pub id: String,
    pub state: AgentState,
    pub unread: usize,
    /// A muted chat's unread replies wait; its questions still count.
    pub muted: bool,
}

/// How much `chat` waits on the owner: 0 most, `None` not at all.
fn tier(chat: &Waiting) -> Option<u8> {
    if chat.state.needs_attention() {
        Some(0)
    } else if chat.unread == 0 || chat.muted {
        None
    } else if chat.state.working() {
        Some(2)
    } else {
        Some(1)
    }
}

/// The chat after `current` (before it, `forward` false) of the most waiting
/// kind, wrapping; never `current` itself, so `None` when nothing else waits.
pub fn next<'a>(chats: &'a [Waiting], current: Option<&str>, forward: bool) -> Option<&'a str> {
    let len = chats.len();
    let at = current.and_then(|id| chats.iter().position(|c| c.id == id));
    let best = chats
        .iter()
        .enumerate()
        .filter(|(index, _)| Some(*index) != at)
        .filter_map(|(_, chat)| tier(chat))
        .min()?;
    (1..=len)
        .map(|step| match (at, forward) {
            (Some(at), true) => (at + step) % len,
            (Some(at), false) => (at + len - step % len) % len,
            (None, true) => step - 1,
            (None, false) => len - step,
        })
        .filter(|index| Some(*index) != at)
        .map(|index| &chats[index])
        .find(|chat| tier(chat) == Some(best))
        .map(|chat| chat.id.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str, state: AgentState, unread: usize) -> Waiting {
        Waiting {
            id: id.into(),
            state,
            unread,
            muted: false,
        }
    }

    fn list() -> Vec<Waiting> {
        vec![
            chat("a", AgentState::Idle, 2),
            chat("b", AgentState::Question, 0),
            chat("c", AgentState::Running, 1),
            chat("d", AgentState::Approval, 0),
            chat("e", AgentState::Idle, 0),
        ]
    }

    #[test]
    fn questions_and_approvals_come_first_in_list_order() {
        let chats = list();
        assert_eq!(next(&chats, None, true), Some("b"));
        assert_eq!(next(&chats, Some("b"), true), Some("d"));
        // Wraps past the end.
        assert_eq!(next(&chats, Some("d"), true), Some("b"));
        assert_eq!(next(&chats, Some("e"), false), Some("d"));
        assert_eq!(next(&chats, None, false), Some("d"));
    }

    #[test]
    fn then_a_finished_turns_unread_reply_then_a_working_one() {
        let mut chats = list();
        chats[1].state = AgentState::Idle;
        chats[3].state = AgentState::Idle;
        assert_eq!(next(&chats, Some("e"), true), Some("a"));
        chats[0].unread = 0;
        assert_eq!(next(&chats, Some("e"), true), Some("c"));
    }

    #[test]
    fn muted_unread_waits_and_the_open_chat_is_never_next() {
        let mut chats = vec![
            chat("a", AgentState::Idle, 3),
            chat("b", AgentState::Question, 0),
        ];
        chats[0].muted = true;
        assert_eq!(next(&chats, Some("b"), true), None);
        chats[0].state = AgentState::Approval;
        assert_eq!(next(&chats, Some("b"), true), Some("a"));
        assert_eq!(next(&[], None, true), None);
    }
}
