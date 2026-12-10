//! Plugins' annotations on agents (`annotate_agents`), merged into
//! `list_agents` and `list_history` entries as `annotations.{PLUGIN}.{key}`,
//! and the one-line notes for agents' chats (`agent_note`, `agent_notes`).
//! Both live in memory only: annotations until the connection that set them
//! ends, notes as the newest `NOTES`.

use anyhow::{Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::{LazyLock, Mutex};
use vendetta_protocol::rpc::ui::{AgentNote, Note, NoteList};

/// Distinct keys one plugin may use, across all its agents.
pub const KEYS: usize = 4;
/// A text value's most characters.
const TEXT: usize = 120;
/// A key's most bytes: lowercase letters, digits, `_`, `-`.
const KEY: usize = 32;
/// Changes one call may carry.
const SET: usize = 512;
/// Conversations one plugin may annotate at once.
const CONVERSATIONS: usize = 4096;
const CONVERSATION_KEY: usize = 8192;
/// Notes kept for agents' chats, newest last.
const NOTES: usize = 64;
/// A note's most characters.
pub const NOTE: usize = 200;

type Values = BTreeMap<String, Value>;

struct Held {
    plugin: String,
    agents: BTreeMap<String, Values>,
}

vendetta_instance::instance_local! {
    static HELD: LazyLock<Mutex<HashMap<u64, Held>>> = LazyLock::new(Mutex::default);
}

struct Notes {
    next: u64,
    notes: VecDeque<Note>,
}

vendetta_instance::instance_local! {
    static NOTES_RING: Mutex<Notes> = Mutex::new(Notes {
        next: 0,
        notes: VecDeque::new(),
    });
}

fn value(value: &Value) -> Result<Option<Value>> {
    Ok(match value {
        Value::Null => None,
        Value::Bool(_) => Some(value.clone()),
        Value::Number(number) => match number.as_i64() {
            Some(n) => Some(json!(n)),
            None => bail!("an annotation's number is a whole i64, such as a time in ms"),
        },
        Value::String(text) => {
            ensure!(
                text.chars().count() <= TEXT && !text.chars().any(char::is_control),
                "an annotation's text is one line of at most {TEXT} characters"
            );
            Some(value.clone())
        }
        _ => bail!("an annotation's value is a bool, an i64, a text, or null to remove it"),
    })
}

fn key(key: &str) -> Result<()> {
    ensure!(
        !key.is_empty()
            && key.len() <= KEY
            && key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-'),
        "an annotation's key is 1 to {KEY} of a-z, 0-9, _ and -"
    );
    Ok(())
}

/// `annotate_agents {set: [{conversation_key, key, value}]}` from `plugin`
/// on `connection`: applied whole or not at all. Returns whether anything
/// changed.
pub fn set(connection: u64, plugin: &str, params: &Value) -> Result<bool> {
    let Some(changes) = params["set"].as_array() else {
        bail!("annotate_agents takes {{set: [{{conversation_key, key, value}}]}}");
    };
    ensure!(
        changes.len() <= SET,
        "annotate_agents takes at most {SET} changes"
    );
    let mut parsed = Vec::with_capacity(changes.len());
    for change in changes {
        let conversation = change["conversation_key"].as_str().unwrap_or_default();
        ensure!(
            !conversation.is_empty() && conversation.len() <= CONVERSATION_KEY,
            "conversation_key must be 1 to {CONVERSATION_KEY} bytes"
        );
        let name = change["key"].as_str().unwrap_or_default();
        key(name)?;
        parsed.push((conversation, name, value(&change["value"])?));
    }
    let mut held = HELD.lock().unwrap();
    let mut mine = held
        .get(&connection)
        .map_or_else(BTreeMap::new, |held| held.agents.clone());
    for (conversation, name, value) in parsed {
        match value {
            Some(value) => {
                mine.entry(conversation.to_owned())
                    .or_default()
                    .insert(name.to_owned(), value);
            }
            None => {
                if let Some(values) = mine.get_mut(conversation) {
                    values.remove(name);
                    if values.is_empty() {
                        mine.remove(conversation);
                    }
                }
            }
        }
    }
    let others = held
        .iter()
        .filter(|(id, held)| **id != connection && held.plugin == plugin);
    let keys: BTreeSet<&String> = mine
        .values()
        .chain(others.clone().flat_map(|(_, held)| held.agents.values()))
        .flat_map(Values::keys)
        .collect();
    ensure!(
        keys.len() <= KEYS,
        "{plugin} may use at most {KEYS} annotation keys; it would use {}",
        keys.len()
    );
    let conversations = mine.len() + others.map(|(_, held)| held.agents.len()).sum::<usize>();
    ensure!(
        conversations <= CONVERSATIONS,
        "{plugin} may annotate at most {CONVERSATIONS} conversations"
    );
    let before = held.get(&connection).map(|held| &held.agents);
    if before.map_or(mine.is_empty(), |before| *before == mine) {
        return Ok(false);
    }
    if mine.is_empty() {
        held.remove(&connection);
    } else {
        held.insert(
            connection,
            Held {
                plugin: plugin.to_owned(),
                agents: mine,
            },
        );
    }
    Ok(true)
}

/// The connection ended: its annotations go. Returns whether it held any.
pub fn forget(connection: u64) -> bool {
    HELD.lock().unwrap().remove(&connection).is_some()
}

/// Merges the annotations into listed entries by `conversation_key`.
pub fn mark(entries: &mut [Value]) {
    let held = HELD.lock().unwrap();
    if held.is_empty() {
        return;
    }
    for entry in entries {
        let Some(conversation) = entry["conversation_key"].as_str() else {
            continue;
        };
        let mut merged = Map::new();
        for held in held.values() {
            let Some(values) = held.agents.get(conversation) else {
                continue;
            };
            let plugin = merged
                .entry(held.plugin.clone())
                .or_insert_with(|| json!({}));
            for (name, value) in values {
                plugin[name] = value.clone();
            }
        }
        if !merged.is_empty() {
            entry["annotations"] = Value::Object(merged);
        }
    }
}

/// A conversation's current change, `(title, link)`, as any plugin annotates
/// it: [`CHANGE`](vendetta_protocol::agent::CHANGE), a `vendetta://` link,
/// and [`CHANGE_TITLE`](vendetta_protocol::agent::CHANGE_TITLE).
pub fn change(conversation_key: &str) -> Option<(String, String)> {
    use vendetta_protocol::agent::{CHANGE, CHANGE_TITLE};
    let held = HELD.lock().unwrap();
    held.values().find_map(|held| {
        let values = held.agents.get(conversation_key)?;
        let link = values.get(CHANGE)?.as_str()?;
        if !link.starts_with("vendetta://") || link.contains(char::is_whitespace) {
            return None;
        }
        let title = values
            .get(CHANGE_TITLE)
            .and_then(Value::as_str)
            .filter(|title| !title.trim().is_empty())
            .unwrap_or("change");
        Some((title.to_owned(), link.to_owned()))
    })
}

vendetta_instance::instance_local! {
    /// Tells the worker's subscribers of a note the worker wrote itself.
    static PUBLISH: std::sync::OnceLock<Publisher> = std::sync::OnceLock::new();
}

/// What publishes an event to the worker's subscribers.
pub(crate) type Publisher = Box<dyn Fn(&vendetta_protocol::Event) + Send + Sync>;

/// How the worker publishes its own notes; once per process.
pub fn publish_with(publisher: Publisher) {
    let _ = PUBLISH.set(publisher);
}

/// The worker's own one-line note for an agent's chat, published at once.
pub fn worker_note(conversation_key: &str, text: &str) {
    note(None, conversation_key, text);
    if let Some(publish) = PUBLISH.get() {
        publish(&vendetta_protocol::Event::Notes);
    }
}

/// Writes a one-line note for an agent's chat; `plugin` is absent for the
/// worker's own.
pub fn note(plugin: Option<&str>, conversation_key: &str, text: &str) {
    let mut ring = NOTES_RING.lock().unwrap();
    ring.next += 1;
    let note = Note {
        id: ring.next,
        conversation_key: conversation_key.to_owned(),
        text: text.to_owned(),
        plugin: plugin.map(str::to_owned),
    };
    ring.notes.push_back(note);
    while ring.notes.len() > NOTES {
        ring.notes.pop_front();
    }
}

/// `agent_note {conversation_key, text}` from a supervised plugin.
pub fn plugin_note(plugin: &str, params: &AgentNote) -> Result<()> {
    let conversation = params.conversation_key.as_str();
    ensure!(
        !conversation.is_empty() && conversation.len() <= CONVERSATION_KEY,
        "conversation_key must be 1 to {CONVERSATION_KEY} bytes"
    );
    let text = params.text.as_str();
    ensure!(
        !text.trim().is_empty()
            && text.chars().count() <= NOTE
            && !text.chars().any(char::is_control),
        "a note is one line of 1 to {NOTE} characters"
    );
    note(Some(plugin), conversation, text);
    Ok(())
}

/// `agent_notes`: the newest notes, oldest first.
pub fn notes() -> NoteList {
    NoteList {
        notes: NOTES_RING.lock().unwrap().notes.iter().cloned().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The stores are process-wide; each test uses its own connections and
    // conversation keys.
    fn listed(conversation: &str) -> Value {
        let mut entries = [json!({"conversation_key": conversation})];
        mark(&mut entries);
        entries[0]["annotations"].clone()
    }

    #[test]
    fn sets_merges_removes_and_forgets() {
        let set_one = json!({"set": [
            {"conversation_key": "c-merge", "key": "reload_pending", "value": true},
            {"conversation_key": "c-merge", "key": "since", "value": 1_700_000_000_000_i64},
        ]});
        assert!(set(9001, "alpha", &set_one).unwrap());
        assert!(!set(9001, "alpha", &set_one).unwrap(), "unchanged");
        assert!(
            set(
                9002,
                "beta",
                &json!({"set": [{"conversation_key": "c-merge", "key": "label", "value": "hi"}]})
            )
            .unwrap()
        );
        assert_eq!(
            listed("c-merge"),
            json!({"alpha": {"reload_pending": true, "since": 1_700_000_000_000_i64},
                   "beta": {"label": "hi"}})
        );
        assert!(
            set(
                9001,
                "alpha",
                &json!({"set": [{"conversation_key": "c-merge", "key": "since", "value": null}]})
            )
            .unwrap()
        );
        assert_eq!(listed("c-merge")["alpha"], json!({"reload_pending": true}));
        assert!(forget(9002));
        assert!(!forget(9002));
        assert_eq!(
            listed("c-merge"),
            json!({"alpha": {"reload_pending": true}})
        );
        assert!(forget(9001));
        assert_eq!(listed("c-merge"), Value::Null);
    }

    #[test]
    fn a_change_is_a_vendetta_link_with_its_title() {
        let annotate = |connection, key: &str, link: &str| {
            set(
                connection,
                "delta",
                &json!({"set": [
                    {"conversation_key": key, "key": "change", "value": link},
                    {"conversation_key": key, "key": "change_title", "value": "Retry fix"},
                ]}),
            )
            .unwrap()
        };
        annotate(9201, "c-change", "vendetta://page/diff/change-ab");
        assert_eq!(
            change("c-change"),
            Some(("Retry fix".into(), "vendetta://page/diff/change-ab".into()))
        );
        annotate(9202, "c-forge", "https://example.invalid/pr/1");
        assert_eq!(change("c-forge"), None, "only a vendetta:// link");
        assert_eq!(change("c-none"), None);
        forget(9201);
        forget(9202);
        assert_eq!(change("c-change"), None);
    }

    #[test]
    fn refuses_a_fifth_key_and_bad_values_whole() {
        let keys = |names: &[&str]| {
            json!({"set": names.iter().map(|name| json!({
                "conversation_key": "c-keys", "key": name, "value": true,
            })).collect::<Vec<_>>()})
        };
        assert!(set(9101, "gamma", &keys(&["a", "b", "c"])).unwrap());
        // The plugin's other connection counts toward the same four.
        let error = set(9102, "gamma", &keys(&["d", "e"])).unwrap_err();
        assert!(error.to_string().contains("at most 4"), "{error}");
        assert!(set(9102, "gamma", &keys(&["d"])).unwrap());
        for bad in [
            json!({"conversation_key": "c-keys", "key": "a", "value": 1.5}),
            json!({"conversation_key": "c-keys", "key": "a", "value": "x".repeat(121)}),
            json!({"conversation_key": "c-keys", "key": "a", "value": "two\nlines"}),
            json!({"conversation_key": "c-keys", "key": "a", "value": [1]}),
            json!({"conversation_key": "c-keys", "key": "Bad", "value": true}),
            json!({"conversation_key": "", "key": "a", "value": true}),
        ] {
            let ok = json!({"conversation_key": "c-keys", "key": "b", "value": false});
            assert!(set(9101, "gamma", &json!({"set": [ok, bad]})).is_err());
        }
        // Nothing of a refused call applied.
        assert_eq!(listed("c-keys")["gamma"]["b"], json!(true));
        forget(9101);
        forget(9102);
    }

    #[test]
    fn notes_keep_the_newest_and_name_the_plugin() {
        let note_of = |text: String| AgentNote {
            conversation_key: "c-note".into(),
            text,
        };
        plugin_note("delta", &note_of("Reloaded".into())).unwrap();
        assert!(plugin_note("delta", &note_of(String::new())).is_err());
        assert!(plugin_note("delta", &note_of("x".repeat(NOTE + 1))).is_err());
        let listed = serde_json::to_value(notes()).unwrap();
        let mine: Vec<&Value> = listed["notes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|note| note["conversation_key"] == "c-note")
            .collect();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0]["plugin"], "delta");
        for n in 0..NOTES + 5 {
            note(None, "c-ring", &format!("note {n}"));
        }
        let listed = serde_json::to_value(notes()).unwrap();
        let all = listed["notes"].as_array().unwrap();
        assert_eq!(all.len(), NOTES);
        assert_eq!(all.last().unwrap()["text"], format!("note {}", NOTES + 4));
        assert!(all.last().unwrap().get("plugin").is_none());
    }
}
