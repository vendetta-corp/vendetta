//! Keys that always say their computer. A worker names its own agents by plain
//! keys, which mean something on that worker alone. What it tells a plugin of
//! the coordinator, or that plugin saved, has every one of them wrapped with
//! the worker's id ([`crate::relayed_key`]), so it reads the same whichever
//! worker a connection goes to.
//!
//! A key is known by its form, wherever it stands: a whole string, a field's
//! name, or a Live Activity's `agent:KEY`.

use crate::{relayed_key, worker_identity};
use serde_json::{Map, Value};

/// Fields that hold words, never a key.
const WORDS: [&str; 2] = ["text", "prompt"];
const ACTIVITY: &str = "agent:";
/// The field that names the worker a final reference is read on.
const READ_ON: &str = "worker";

/// Each plain key in `value` wrapped as worker `id`'s; a key that names a
/// worker already keeps it.
pub fn name(id: &str, value: &mut Value) {
    name_by(&mut |_| Some(id.to_owned()), value);
}

/// [`name`], each key as that of the worker `of` gives for it, if any.
pub fn name_by(of: &mut dyn FnMut(&str) -> Option<String>, value: &mut Value) {
    rename(
        &mut |key| {
            // Anything else is no plain key: it is not even asked about.
            relayed_key("0000000000000000", key)?;
            relayed_key(&of(key)?, key)
        },
        value,
    );
    mark(of, value);
}

/// Each key in `value` that names worker `id` as that worker's own again.
pub fn plain(id: &str, value: &mut Value) {
    rename(
        &mut |key| {
            let (worker, own) = worker_identity(key)?;
            (worker == id).then(|| own.to_owned())
        },
        value,
    );
    unmark(id, value);
}

fn rename(to: &mut dyn FnMut(&str) -> Option<String>, value: &mut Value) {
    match value {
        Value::String(text) => {
            if let Some(key) = renamed(to, text) {
                *text = key;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| rename(to, item)),
        // Its conversation stays its worker's own, which its marker names.
        Value::Object(map) if is_final(map) => {}
        Value::Object(map) => {
            let named: Vec<(String, String)> = map
                .keys()
                .filter_map(|field| Some((field.clone(), renamed(to, field)?)))
                .collect();
            for (field, key) in named {
                if let Some(item) = map.remove(&field) {
                    map.entry(key).or_insert(item);
                }
            }
            for (field, item) in map.iter_mut() {
                if !(item.is_string() && WORDS.contains(&field.as_str())) {
                    rename(to, item);
                }
            }
        }
        _ => {}
    }
}

fn renamed(to: &mut dyn FnMut(&str) -> Option<String>, text: &str) -> Option<String> {
    match text.strip_prefix(ACTIVITY) {
        Some(key) if key.starts_with("vendetta:") => Some(format!("{ACTIVITY}{}", to(key)?)),
        _ if text.starts_with("vendetta:") => to(text),
        _ => None,
    }
}

/// Whether `map` is a [`crate::FinalReference`].
fn is_final(map: &Map<String, Value>) -> bool {
    ["record_id", "digest", "inode"]
        .iter()
        .all(|field| map.contains_key(*field))
}

/// Calls `change` on each final reference in `value`.
fn finals(value: &mut Value, change: &mut dyn FnMut(&mut Map<String, Value>)) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| finals(item, change)),
        Value::Object(map) if is_final(map) => change(map),
        Value::Object(map) => map.values_mut().for_each(|item| finals(item, change)),
        _ => {}
    }
}

fn mark(of: &mut dyn FnMut(&str) -> Option<String>, value: &mut Value) {
    finals(value, &mut |reference| {
        if reference.get(READ_ON).is_none_or(Value::is_null)
            && let Some(id) = reference
                .get("conversation")
                .and_then(Value::as_str)
                .and_then(&mut *of)
        {
            reference.insert(READ_ON.into(), id.into());
        }
    });
}

fn unmark(id: &str, value: &mut Value) {
    finals(value, &mut |reference| {
        if reference.get(READ_ON).and_then(Value::as_str) == Some(id) {
            reference.remove(READ_ON);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{peer_key, sandbox_key, serialized_key, worker_key};
    use serde_json::json;

    const A: &str = "00112233aabbccdd";
    const B: &str = "ffeeddccbbaa9988";

    #[test]
    fn every_key_says_its_computer_and_is_its_own_there_again() {
        let own = serialized_key("conversation", &["claude", "s"]);
        let process = serialized_key("process", &["boot", "claude", "7", "1"]);
        let sandbox = sandbox_key("shop", &own).unwrap();
        let peer = peer_key("ana", &sandbox).unwrap();
        let theirs = worker_key(B, &own).unwrap();
        let on_a = |key: &str| relayed_key(A, key).unwrap();
        let reference = |worker: Option<&str>| {
            let mut reference =
                json!({"record_id": "r", "digest": "d", "inode": 1, "conversation": own});
            if let Some(worker) = worker {
                reference["worker"] = worker.into();
            }
            reference
        };
        let said = |own: &str, process: &str, sandbox: &str, peer: &str, mark: Option<&str>| {
            json!({
                "agents": [{"conversation_key": own, "process_key": process, "early_keys": [process]},
                    {"conversation_key": sandbox}, {"conversation_key": peer},
                    {"conversation_key": theirs}],
                "managers": {own: [theirs, sandbox]},
                "activities": [{"id": format!("agent:{own}")}],
                "messages": [{"final_reference": reference(mark)},
                    {"final_reference": reference(Some(B))}],
                "other": ["vendetta://conversation/abc", "plain", 7, null],
            })
        };
        let plainly = said(&own, &process, &sandbox, &peer, None);
        let named = said(
            &on_a(&own),
            &on_a(&process),
            &on_a(&sandbox),
            &on_a(&peer),
            Some(A),
        );
        let mut value = plainly.clone();
        name(A, &mut value);
        assert_eq!(value, named);
        // Named once, it stays: also for another worker.
        name(B, &mut value);
        assert_eq!(value, named);
        plain(B, &mut value["agents"][0]);
        assert_eq!(value, named);
        // B's own come out of A's answer as B's still.
        plain(A, &mut value);
        assert_eq!(value, plainly);
    }

    #[test]
    fn what_someone_wrote_is_left_as_written() {
        let own = serialized_key("conversation", &["claude", "s"]);
        let mut value = json!({"text": own, "prompt": own, "messages": [{"text": own}]});
        let before = value.clone();
        name(A, &mut value);
        assert_eq!(value, before);
    }
}
