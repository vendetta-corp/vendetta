//! Live edits on the wire (docs/app-protocol.md, "Live edits"): which
//! connections get them, and a frame as a connection without them reads it.
//! The edits themselves are in memory only, on the running turn's message.

use super::*;

impl State {
    /// Connection `connection` takes live edits (the default) or none.
    pub(crate) fn set_live_diffs(&mut self, connection: u64, on: bool) {
        if on {
            self.no_diffs.remove(&connection);
        } else {
            self.no_diffs.insert(connection);
        }
    }

    pub(crate) fn live_diffs(&self, connection: u64) -> bool {
        !self.no_diffs.contains(&connection)
    }

    /// The running turns' messages that hold edits, as the `edit` frames that
    /// give a connection which has just turned them on what it missed.
    pub(crate) fn held_edit_frames(&self) -> Vec<Value> {
        self.messages
            .values()
            .flatten()
            .filter(|message| message.format == TextFormat::Progress && !message.edits.is_empty())
            .map(|message| {
                let mut message = message.clone();
                self.link_refs(&mut message);
                json!({"type": "edit", "message": message})
            })
            .collect()
    }
}

/// A frame's text without any live edits, or `None` when it holds none.
pub(crate) fn without_edits(text: &str) -> Option<String> {
    if !text.contains("\"edits\":") && !text.contains("\"edits_link\":") {
        return None;
    }
    let mut value: Value = serde_json::from_str(text).ok()?;
    strip(&mut value).then(|| value.to_string())
}

/// Removes the live edits from every message in `value`; whether it did.
pub(crate) fn strip(value: &mut Value) -> bool {
    match value {
        Value::Object(fields) => {
            let mut changed = false;
            if fields.get("edits").is_some_and(live) {
                fields.remove("edits");
                changed = true;
            }
            // The link goes with them, held edits or none.
            changed |= fields.remove("edits_link").is_some();
            for inner in fields.values_mut() {
                changed |= strip(inner);
            }
            changed
        }
        Value::Array(items) => items
            .iter_mut()
            .fold(false, |changed, item| strip(item) | changed),
        _ => false,
    }
}

/// Whether `edits` is a list of live edits: other `edits` keys are not ours.
fn live(edits: &Value) -> bool {
    edits.as_array().is_some_and(|list| {
        list.iter()
            .all(|edit| edit.get("key").is_some() && edit.get("status").is_some())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_without_them_reads_no_edits() {
        let text = json!({"type": "events", "events": [
            {"type": "progress", "id": "1", "edits": [{"key": "a", "status": "applied"}], "edits_link": "vendetta://page/diff/work-1"},
            {"type": "edit", "message": {"id": "2", "edits": [{"key": "b", "status": "pending", "files": []}]}},
            {"type": "cue", "edits": [{"at": 1}]},
        ]})
        .to_string();
        let stripped = without_edits(&text).unwrap();
        assert!(!stripped.contains("\"key\""));
        assert!(!stripped.contains("work-1"));
        assert!(stripped.contains("\"at\":1"));
        assert_eq!(without_edits("{\"type\":\"ping\"}"), None);
    }

    #[test]
    fn the_marks_in_a_response_stay_as_tool_keys() {
        let text = json!({"type": "message_copy", "edits_link": "vendetta://page/diff/work-1",
            "message": {"id": "1", "responses": ["⏺ Bash(ls)\u{FDD1}kone\u{FDD1}"]}})
        .to_string();
        let stripped = without_edits(&text).unwrap();
        assert!(
            stripped.contains("kone") && stripped.contains('\u{FDD1}'),
            "{stripped}"
        );
        assert!(!stripped.contains("work-1"), "{stripped}");
    }

    #[test]
    fn the_link_goes_even_when_the_edits_are_gone() {
        let text =
            json!({"type": "progress", "id": "1", "edits_link": "vendetta://page/diff/work-1"})
                .to_string();
        let stripped = without_edits(&text).unwrap();
        assert!(!stripped.contains("work-1"), "{stripped}");
    }
}

#[cfg(test)]
mod delta_tests {
    use super::super::state::progress_delta;
    use super::*;
    use wire::{EditFile, EditStatus, LiveEdit};

    fn turn(rev: u64, edits: Vec<LiveEdit>) -> wire::Message {
        let mut message = wire::Message::new(
            "1".into(),
            Some("t".into()),
            Sender::Agent,
            1,
            Kind::Text,
            String::new(),
        );
        message.format = TextFormat::Progress;
        message.responses = vec!["a".into()];
        message.same = vec!["k".into()];
        message.edits = edits;
        message.rev = rev;
        message
    }

    fn edit(key: &str, status: EditStatus, lines: &[&str]) -> LiveEdit {
        LiveEdit {
            key: key.into(),
            status,
            files: vec![EditFile {
                path: "a.rs".into(),
                added: 1,
                removed: 0,
                new_file: false,
                truncated: false,
                lines: lines.iter().map(|line| (*line).into()).collect(),
            }],
        }
    }

    #[test]
    fn a_delta_carries_only_the_edits_that_changed() {
        let before = turn(1, vec![edit("a", EditStatus::Pending, &["+x"])]);
        let after = turn(
            2,
            vec![
                edit("a", EditStatus::Applied, &["+x"]),
                edit("b", EditStatus::Pending, &["+y"]),
            ],
        );
        let delta = progress_delta(&before, &after).unwrap();
        assert_eq!(delta.edits.len(), 2);
        // Its status moved, its files are held already.
        assert!(delta.edits[0].files.is_empty());
        assert_eq!(delta.edits[0].status, EditStatus::Applied);
        assert_eq!(delta.edits[1].files.len(), 1);
    }

    #[test]
    fn edits_that_went_need_the_whole_message() {
        let before = turn(1, vec![edit("a", EditStatus::Pending, &["+x"])]);
        assert!(progress_delta(&before, &turn(2, Vec::new())).is_none());
    }

    #[test]
    fn a_row_named_later_is_told_and_stays_with_its_response() {
        let said = |rev, sources: &[&str], said: &[i64]| {
            let mut message = turn(rev, Vec::new());
            message.responses = vec!["a".into(), "b".into(), "c".into()];
            message.same = vec!["k".into(), "l".into(), "m".into()];
            message.sources = sources.iter().map(|source| (*source).into()).collect();
            message.said = said.to_vec();
            message
        };
        let before = said(1, &["1", "", ""], &[5, 0, 0]);
        let delta = progress_delta(&before, &said(2, &["1", "2", "3"], &[5, 6, 7])).unwrap();
        assert_eq!((delta.from, delta.responses.len()), (1, 2));
        assert_eq!(
            (delta.sources, delta.said),
            (vec!["2".into(), "3".into()], vec![6, 7])
        );
        // Its time alone.
        let delta = progress_delta(&before, &said(2, &["1", "", ""], &[5, 0, 9])).unwrap();
        assert_eq!((delta.from, delta.said), (2, vec![9]));
        // With none before, no part would stand at its place: the whole message goes.
        let none = said(1, &[], &[]);
        assert!(progress_delta(&none, &said(2, &["", "2", ""], &[0, 6, 0])).is_none());
        assert!(progress_delta(&before, &said(2, &[], &[])).is_none());
        // Nor can an update say of which chat in the log the first ones are.
        let mut empty = said(1, &[], &[]);
        (empty.responses, empty.same) = (Vec::new(), Vec::new());
        let mut first = said(2, &["1", "2", "3"], &[5, 6, 7]);
        assert!(progress_delta(&empty, &first).is_some());
        first.log_chat = Some("c".into());
        assert!(progress_delta(&empty, &first).is_none());
    }
}
