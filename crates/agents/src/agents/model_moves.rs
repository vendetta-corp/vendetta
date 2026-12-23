//! The chat note for a resumed conversation its harness moved to another
//! provider's model on its own ([`ModelMoved`]), once per move.

use std::{collections::HashSet, sync::Mutex};
use vendetta_harness::status::ModelMoved;

/// How long after a move a scan still tells it: a record outlives the worker
/// that told it, so an older one was told before a restart.
const FRESH_MS: i64 = 2 * 60_000;
/// How far ahead of this clock a move may read.
const AHEAD_MS: i64 = 5_000;
/// The most moves kept as told.
const MOST_TOLD: usize = 1024;

static TOLD: Mutex<Option<HashSet<(String, i64)>>> = Mutex::new(None);

fn fresh(at_ms: i64, now_ms: i64) -> bool {
    (-AHEAD_MS..FRESH_MS).contains(&now_ms.saturating_sub(at_ms))
}

/// Notes `moved` in the conversation's chat, unless it was told or is old.
pub(crate) fn tell(conversation_key: &str, moved: &ModelMoved, now_ms: i64) {
    let Some(text) = text(moved) else { return };
    if !fresh(moved.at_ms, now_ms) {
        return;
    }
    {
        let mut told = TOLD.lock().unwrap();
        let told = told.get_or_insert_default();
        if told.len() >= MOST_TOLD {
            told.retain(|(_, at)| fresh(*at, now_ms));
            if told.len() >= MOST_TOLD {
                told.clear();
            }
        }
        if !told.insert((conversation_key.to_owned(), moved.at_ms)) {
            return;
        }
    }
    super::annotations::worker_note(conversation_key, &text);
}

/// `None` when a model is not named as `provider/id`, in plain characters. Long
/// names give a shorter text: a note over the limit is cut.
fn text(moved: &ModelMoved) -> Option<String> {
    let named = |model: &str| {
        model.len() <= 100
            && model.bytes().all(|byte| byte.is_ascii_graphic())
            && model
                .split_once('/')
                .is_some_and(|(provider, id)| !provider.is_empty() && !id.is_empty())
    };
    if !named(&moved.from) || !named(&moved.to) {
        return None;
    }
    let (from, to) = (&moved.from, &moved.to);
    let (full, short) = if moved.login_expired {
        let provider = from.split_once('/')?.0;
        let why =
            format!("the {provider} login expired. Sign in again with /login, or pick a model");
        (
            format!("Resumed on {to}, not {from}: {why}"),
            format!("Resumed on another model: {why}"),
        )
    } else {
        (
            format!("Resumed on {to}: {from} was not available. Pick a model to change it"),
            format!("Resumed on {to}, another provider's model. Pick a model to change it"),
        )
    };
    Some(if super::annotations::one_line(&full) {
        full
    } else {
        short
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes(key: &str) -> Vec<String> {
        super::super::annotations::notes()
            .notes
            .into_iter()
            .filter(|note| note.conversation_key == key)
            .map(|note| note.text)
            .collect()
    }

    fn moved(login_expired: bool, at_ms: i64) -> ModelMoved {
        ModelMoved {
            from: "anthropic/claude-a".into(),
            to: "google/gemini-b".into(),
            login_expired,
            at_ms,
        }
    }

    #[test]
    fn a_move_is_told_once_however_often_it_is_read() {
        let now = 1_000_000;
        for _ in 0..3 {
            tell("move-once", &moved(true, now), now + 1_000);
        }
        let expired = "Resumed on google/gemini-b, not anthropic/claude-a: the anthropic login \
                       expired. Sign in again with /login, or pick a model";
        assert_eq!(notes("move-once"), [expired]);
        // Another move of the same conversation is news.
        tell("move-once", &moved(false, now + 5_000), now + 6_000);
        assert_eq!(
            notes("move-once"),
            [
                expired,
                "Resumed on google/gemini-b: anthropic/claude-a was not available. \
                 Pick a model to change it"
            ]
        );
    }

    #[test]
    fn an_old_move_or_an_unnamed_model_is_not_told() {
        tell("move-old", &moved(true, 0), FRESH_MS);
        tell("move-old", &moved(true, AHEAD_MS + 1), 0);
        assert!(notes("move-old").is_empty());
        for model in ["claude-a", "/a", "a/", "a/b c", "a/b\nc"] {
            let mut bad = moved(true, 0);
            bad.from = model.into();
            tell("move-bad", &bad, 1);
        }
        assert!(notes("move-bad").is_empty());
        // A clock slightly behind the harness's is no reason to miss one.
        tell("move-ahead", &moved(true, AHEAD_MS), 0);
        assert_eq!(notes("move-ahead").len(), 1);
    }

    #[test]
    fn the_longest_names_still_fit_a_note() {
        for login_expired in [true, false] {
            for model in [
                format!("{}/m", "p".repeat(98)),
                format!("p/{}", "m".repeat(98)),
            ] {
                let mut long = moved(login_expired, 0);
                long.from = model.clone();
                long.to = model;
                let text = text(&long).unwrap();
                assert!(super::super::annotations::one_line(&text), "{text}");
            }
        }
    }
}
