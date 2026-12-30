//! What an open dialog of the program shows the owner, whole or marked as cut, and its answer noted.

use super::MAX_FATES;
use super::host::{Harness, Host};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use vendetta_harness::edits::key_of;
use vendetta_harness::native::{Approval, DialogEnd, MAX_APPROVAL_ARGUMENTS, MAX_APPROVAL_BYTES};

/// `text` as one line of at most `most` characters.
pub fn one_line(text: &str, most: usize) -> String {
    let first = text.lines().map(str::trim).find(|line| !line.is_empty());
    first
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(most)
        .collect()
}

/// An argument as the owner reads it: a text with its lines, anything else as JSON, a control
/// character by its code.
pub fn argument(value: &Value) -> String {
    let text = match value.as_str() {
        Some(text) => text.replace("\r\n", "\n"),
        None => value.to_string(),
    };
    let mut said = String::with_capacity(text.len());
    for c in text.chars() {
        match c.is_control() && !matches!(c, '\n' | '\t') {
            true => said += &format!("\\x{:02x}", c as u32),
            false => said.push(c),
        }
    }
    said
}

/// Every argument as far as they fit, the shortest first, and whether that is all of them.
fn arguments(input: &Map<String, Value>) -> (BTreeMap<String, String>, bool) {
    let mut said: Vec<_> = input
        .iter()
        .map(|(name, value)| (name, argument(value)))
        .collect();
    said.sort_by_key(|(_, text)| text.len());
    let (mut full, mut whole, mut left) = (BTreeMap::new(), true, MAX_APPROVAL_BYTES);
    for (name, mut text) in said {
        let nameable =
            !name.is_empty() && name.chars().count() <= 64 && !name.contains(char::is_control);
        // Room for the name, and for the mark of a cut.
        let room = left.saturating_sub(name.len());
        if !nameable || full.len() >= MAX_APPROVAL_ARGUMENTS || room <= 3 {
            whole = false;
            continue;
        }
        if text.len() > room {
            whole = false;
            text.truncate(text.floor_char_boundary(room - 3));
            text.push('…');
        }
        left -= name.len() + text.len();
        full.insert(name.clone(), text);
    }
    (full, whole)
}

/// The card for `tool` asking to run with `input`; `call` is the program's id of the call.
pub fn approval(id: String, tool: &str, input: &Value, call: Option<&str>) -> Approval {
    let none = Map::new();
    let input = input.as_object().unwrap_or(&none);
    let (full, whole) = arguments(input);
    let lines = input.iter().filter_map(|(name, value)| {
        let plain = full.contains_key(name);
        Some((
            name.clone(),
            one_line(value.as_str().filter(|_| plain)?, 200),
        ))
    });
    Approval {
        id,
        tool: tool.to_owned(),
        input: lines.take(16).collect(),
        full,
        whole,
        plan: None,
        reason: None,
        agent: None,
        terminal: false,
        typed: None,
        always: None,
        words: true,
        call: call.map(key_of),
    }
}

impl<H: Harness> Host<H> {
    /// The owner answered the dialog of `call`; `subagent`: one asked for it.
    pub fn dialog_ended(&mut self, call: String, tool: String, allowed: bool, subagent: bool) {
        if self.dialog_ends.len() >= MAX_FATES {
            self.dialog_ends.pop_front();
        }
        self.dialog_ends.push_back(DialogEnd {
            call,
            tool,
            allowed,
            at_ms: chrono::Utc::now().timestamp_millis(),
            subagent,
            owner: true,
        });
    }
}
