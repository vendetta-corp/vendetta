//! Which rows of the message log the owner's messages became where nothing told it: no bridge says
//! so of what a turn took up by itself, or of several messages taken as one. Each is told by what
//! it says as its row goes to an app, which would show both.
use super::*;
use vendetta_protocol::rpc::{chat_log::LogRow, conversation::GivenRow};

/// How long before a message its row may be: clocks of two hosts may differ by this much.
const EARLY_MS: i64 = 2 * 60 * 1000;
/// The longest a message waits for its agent.
const TURN_MS: i64 = 12 * 60 * 60 * 1000;

fn is_own(message: &wire::Message) -> bool {
    message.from == Sender::Owner && message.origin.is_none() && in_a_turn(message)
}

impl Hub {
    /// Names the messages of `topic` that became `rows`, before an app gets those.
    pub(crate) fn name_sent<'a>(
        &self,
        topic: &Option<String>,
        rows: impl DoubleEndedIterator<Item = &'a LogRow>,
    ) {
        // The newest first, and each the message nearest to it: the same may have been sent before.
        for row in rows.rev().filter(|row| row.kind == "message") {
            let mut state = self.lock();
            let sent = became(self, &state, topic, row);
            if sent.is_empty() {
                continue;
            }
            for (id, given) in sent {
                state.input_row(topic, &id, Some(&given));
                self.note_sent(&state, topic, &id);
            }
            drop(state);
            self.changed.notify_all();
        }
    }
}

/// The messages `row` is, by their IDs: one, or several joined.
fn became(
    hub: &Hub,
    state: &State,
    topic: &Option<String>,
    row: &LogRow,
) -> Vec<(String, GivenRow)> {
    let messages = || state.messages.get(topic).into_iter().flatten();
    let is_free = |message: &wire::Message| is_own(message) && message.sources.is_empty();
    // A row without a place yet is of a send, whose own answer names it.
    let named = row.source.as_ref().filter(|_| row.n.is_some());
    let Some(source) = named.filter(|_| messages().any(is_free)) else {
        return Vec::new();
    };
    if messages().any(|message| message.sources.contains(source)) {
        return Vec::new();
    }
    let Some(said) = hub.log_message(state, topic, row).filter(is_own) else {
        return Vec::new();
    };
    // Not one there before: the same words sent earlier, or typed in the terminal. While a message
    // waits its row is surely later; else the log's order says so where it is known.
    let may = |message: &wire::Message| {
        is_free(message)
            && (-EARLY_MS..=TURN_MS).contains(&(row.at_ms - message.ts))
            && (message.receipt != Some(wire::Receipt::Waiting) || row.at_ms >= message.ts)
            && !state.is_before(row, &message.id)
    };
    let same = messages()
        .filter(|message| may(message) && message.same.iter().any(|key| said.same.contains(key)));
    let one = same.min_by_key(|message| message.ts.abs_diff(row.at_ms));
    let ids = match one {
        Some(message) => vec![message.id.as_str()],
        None => joined_sends(messages(), &said.text, &may).unwrap_or_default(),
    };
    let given = GivenRow {
        source: source.clone(),
        ts_ms: row.at_ms,
    };
    let ids = ids.into_iter();
    ids.map(|id| (id.to_owned(), given.clone())).collect()
}

/// Whether a message may have come to its agent: not one of the owner's that was
/// refused, cancelled or dropped.
pub(super) fn in_a_turn(message: &wire::Message) -> bool {
    message.outcome != Some(wire::Outcome::Rejected)
        && !matches!(
            message.receipt,
            Some(wire::Receipt::Cancelled | wire::Receipt::Dropped)
        )
}

/// Those of the chat's `messages` that `text`, a prompt of the owner in the log, is, two or more
/// in a row, joined: a harness that runs prompts queued behind a turn as one records them so (agy
/// line by line, Claude a blank line between). Only of those `may` takes.
fn joined_sends<'a>(
    messages: impl IntoIterator<Item = &'a wire::Message>,
    text: &str,
    may: &dyn Fn(&wire::Message) -> bool,
) -> Option<Vec<&'a str>> {
    let text = text.trim();
    if !text.contains('\n') {
        return None;
    }
    let sends: Vec<(&str, bool, [String; 2])> = messages
        .into_iter()
        .filter(|shown| is_own(shown))
        .map(|shown| {
            let sent = match (shown.kind, &shown.transcript) {
                (Kind::Voice, Some(transcript)) => crate::app_wire::as_sent(transcript.trim()),
                _ => crate::app_wire::as_sent(shown.text.trim()),
            };
            (shown.id.as_str(), may(shown), sent)
        })
        .collect();
    // As a chat of their own has them, or one shared with them.
    (0..2).find_map(|shared| {
        let sends = sends.iter();
        joins(
            sends.map(|(id, may, send)| (*id, *may, &*send[shared])),
            text,
        )
    })
}

/// The two or more of `sends` in a row, by their IDs, that `text` is, a line break or a blank
/// line between each. One without text (a photo alone) left none in it.
fn joins<'a, 'b>(
    sends: impl Iterator<Item = (&'a str, bool, &'b str)>,
    text: &str,
) -> Option<Vec<&'a str>> {
    let sends: Vec<(&str, bool, &str)> = sends.filter(|(.., send)| !send.is_empty()).collect();
    (0..sends.len()).find_map(|start| {
        let mut rest = text;
        for (count, (_, may, send)) in sends[start..].iter().enumerate() {
            if count > 0 {
                rest = rest
                    .strip_prefix("\n\n")
                    .or_else(|| rest.strip_prefix('\n'))?;
            }
            rest = rest.strip_prefix(send).filter(|_| *may)?;
            if rest.is_empty() {
                let joined = &sends[start..=start + count];
                return (count > 0).then(|| joined.iter().map(|(id, ..)| *id).collect());
            }
        }
        None
    })
}

#[cfg(test)]
mod joined_tests {
    use super::*;

    fn sent(text: &str) -> wire::Message {
        wire::Message::new("1".into(), None, Sender::Owner, 0, Kind::Text, text.into())
    }

    #[test]
    fn a_prompt_joining_the_chats_own_sends_is_theirs() {
        let chat = [
            sent("earlier"),
            sent("are u using the best voice model"),
            sent("are u using the best voice model"),
        ];
        let doubled = "are u using the best voice model\nare u using the best voice model";
        assert!(joined_sends(&chat[..], doubled, &|_| true).is_some());
        assert!(
            joined_sends(
                &chat[..],
                "earlier\nare u using the best voice model",
                &|_| true
            )
            .is_some()
        );
        // One send alone pairs by its key; a line the chat never sent is the terminal's.
        assert!(joined_sends(&chat[..], "earlier", &|_| true).is_none());
        assert!(joined_sends(&chat[..], "earlier\ntyped in the terminal", &|_| true).is_none());
        // In a chat shared with them, each is a person's.
        let own = [sent("Vendetta: x"), sent("y")];
        for joined in ["Vendetta: x\ny", "> Vendetta: x\ny"] {
            assert!(
                joined_sends(&own[..], joined, &|_| true).is_some(),
                "{joined}"
            );
        }
        assert!(joined_sends(&own[..], "> Vendetta: x\n> y", &|_| true).is_none());
        // Multi-line sends join the same.
        let lines = [sent("one\ntwo"), sent("three")];
        assert!(joined_sends(&lines[..], "one\ntwo\nthree", &|_| true).is_some());
        assert!(joined_sends(&lines[..], "one\ntwo\nthree\nfour", &|_| true).is_none());
        // A blank line between, past a photo alone and a cancelled one.
        let mut held = [
            sent("one"),
            sent(""),
            sent("taken back"),
            sent("two\n\nmore"),
        ];
        held[2].receipt = Some(wire::Receipt::Cancelled);
        assert!(joined_sends(&held[..], "one\n\ntwo\n\nmore", &|_| true).is_some());
        assert!(joined_sends(&held[..], "one\n\n\ntwo\n\nmore", &|_| true).is_none());
        assert!(joined_sends(&held[..], "one two\n\nmore", &|_| true).is_none());
    }
}
